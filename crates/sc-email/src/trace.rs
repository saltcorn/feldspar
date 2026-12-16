//! A test message sent **step by step**, telling a watcher each step as it
//! happens: the lookup, the TCP connection, the TLS handshake, every line the
//! server says and every command sent to it, the sign-in and the send.
//!
//! [`SmtpMailer`](crate::SmtpMailer) is one call that either succeeds or fails,
//! and lettre bounds only the TCP connect: a server that accepts the connection
//! and then says nothing — STARTTLS spoken to an implicit-TLS port, a firewall
//! that swallows the traffic — leaves a send waiting for ever, and the admin
//! pressing Send test email looking at "Sending…" with no idea where it is
//! stuck. This is the same conversation, driven a step at a time on lettre's
//! own pieces (its TLS parameters, its commands, its `AUTH` and its envelope)
//! so that what it tests is what the transport does, with each step bounded by
//! [`STEP_TIMEOUT`] and named when it fails.
//!
//! The order is the transport's: connect; implicit TLS for `tls`; the
//! greeting; for `starttls`, `EHLO` and `STARTTLS` in the clear and then the
//! handshake; `EHLO`; `AUTH` when a username is set; `MAIL FROM`, `RCPT TO`,
//! `DATA`; `QUIT`.
//!
//! **Nothing secret is reported.** A client line after a `334` challenge (the
//! `LOGIN` username and password, base64) and the arguments of an `AUTH` line
//! (`PLAIN`'s credentials, `XOAUTH2`'s token) are shown as `********`; the
//! message itself is shown as its size.

use std::fmt;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use lettre::transport::smtp::authentication::{Credentials, Mechanism};
#[allow(deprecated)]
use lettre::transport::smtp::client::AsyncNetworkStream;
use lettre::transport::smtp::client::{AsyncSmtpConnection, AsyncTokioStream};
use lettre::transport::smtp::commands::{Ehlo, Starttls};
use lettre::transport::smtp::extension::ClientId;
use sc_catalog::Catalog;
use sc_config::{EmailSettings, SmtpAuth, SmtpSecurity};
use sc_error::{Error, Result};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, ReadBuf};

use crate::{
    Email, GraphMailer, Mailer, build_message, oauth, tls_parameters, with_certificate_hint,
};

/// The longest any one step may take: a lookup, a connection, a handshake, a
/// reply. Long enough for a slow server, short enough that an admin is told
/// which step it was before they give up.
pub const STEP_TIMEOUT: Duration = Duration::from_secs(30);

/// What kind of line a [`Step`] is, which is how a screen colours it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    /// Something is about to happen ("Connecting to …").
    Info,
    /// Something finished well ("TLS established").
    Ok,
    /// Something failed. The last step of a failed send is one of these.
    Error,
    /// A line this client sent the server, secrets masked.
    Sent,
    /// A line the server sent.
    Received,
}

impl StepKind {
    /// The kind as a frame carries it.
    pub fn as_str(self) -> &'static str {
        match self {
            StepKind::Info => "info",
            StepKind::Ok => "ok",
            StepKind::Error => "error",
            StepKind::Sent => "client",
            StepKind::Received => "server",
        }
    }
}

/// One line of the account of a send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub kind: StepKind,
    pub text: String,
}

/// Where the steps go, as they happen.
pub type Reporter = Arc<dyn Fn(Step) + Send + Sync>;

fn say(report: &Reporter, kind: StepKind, text: impl Into<String>) {
    report(Step {
        kind,
        text: text.into(),
    });
}

/// Send `email` through `settings`, reporting each step to `report`.
///
/// The result is the send's; a failure is also the last step reported, as an
/// [`StepKind::Error`], so a watcher that only reads the steps sees it.
pub async fn send_traced(
    catalog: &Catalog,
    settings: &EmailSettings,
    email: &Email,
    report: Reporter,
) -> Result<()> {
    let result = send_inner(catalog, settings, email, &report).await;
    if let Err(e) = &result {
        say(&report, StepKind::Error, e.to_string());
    }
    result
}

/// [`send_traced`] over SMTP without a catalog: signing in with the password,
/// or with `access_token` (`XOAUTH2`) when one is given.
pub async fn send_smtp_traced(
    settings: &EmailSettings,
    access_token: Option<String>,
    email: &Email,
    report: Reporter,
) -> Result<()> {
    let result = smtp(settings, access_token, email, &report).await;
    if let Err(e) = &result {
        say(&report, StepKind::Error, e.to_string());
    }
    result
}

async fn send_inner(
    catalog: &Catalog,
    settings: &EmailSettings,
    email: &Email,
    report: &Reporter,
) -> Result<()> {
    match &settings.auth {
        SmtpAuth::Password => smtp(settings, None, email, report).await,
        SmtpAuth::OAuth2(client) => {
            say(report, StepKind::Info, "Getting an OAuth 2.0 access token…");
            let token = within(
                "getting an OAuth 2.0 access token",
                oauth::access_token(catalog, client),
            )
            .await?;
            say(report, StepKind::Ok, "Got an access token");
            smtp(settings, Some(token), email, report).await
        }
        SmtpAuth::MicrosoftGraph(client) => {
            say(report, StepKind::Info, "Getting an OAuth 2.0 access token…");
            let token = within(
                "getting an OAuth 2.0 access token",
                oauth::access_token(catalog, client),
            )
            .await?;
            say(report, StepKind::Ok, "Got an access token");
            say(
                report,
                StepKind::Info,
                "Sending through Microsoft Graph (sendMail)…",
            );
            let mailer = GraphMailer::new(token, settings.from.clone());
            within("sending through Microsoft Graph", mailer.send(email)).await?;
            say(report, StepKind::Ok, "Microsoft Graph accepted the message");
            Ok(())
        }
    }
}

/// `fut`, bounded by [`STEP_TIMEOUT`], its failure saying what was being
/// waited for and `hint`.
async fn bounded<T, E: fmt::Display>(
    doing: &str,
    hint: &str,
    fut: impl Future<Output = std::result::Result<T, E>>,
) -> Result<T> {
    match tokio::time::timeout(STEP_TIMEOUT, fut).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(e)) => Err(Error::msg(with_certificate_hint(format!(
            "{doing} failed: {e}{hint}"
        )))),
        Err(_) => Err(Error::msg(format!(
            "the server did not answer within {} seconds while {doing}{hint}",
            STEP_TIMEOUT.as_secs()
        ))),
    }
}

/// `fut`, an operation with errors of its own (kept as they are: "not
/// authorized yet" is the admin's to fix, not the server's), bounded by
/// [`STEP_TIMEOUT`].
async fn within<T>(doing: &str, fut: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(STEP_TIMEOUT, fut).await.map_err(|_| {
        Error::msg(format!(
            "no answer within {} seconds while {doing}",
            STEP_TIMEOUT.as_secs()
        ))
    })?
}

/// The conversation over SMTP, signing in with the password or, given one,
/// `access_token` (`XOAUTH2`).
#[allow(deprecated)]
async fn smtp(
    settings: &EmailSettings,
    access_token: Option<String>,
    email: &Email,
    report: &Reporter,
) -> Result<()> {
    let host = settings.host.trim_start_matches('[').trim_end_matches(']');
    let port = settings.port;
    // Built first: a message that cannot be built is not the server's fault.
    let message = build_message(email)?;
    // What to try when the server says nothing: the other kind of TLS.
    let tls_hint = match settings.security {
        SmtpSecurity::Tls => format!(
            ". Security is TLS (implicit, from the first byte, usual on port 465); if port \
             {port} expects STARTTLS (usual on 587) or no encryption, change Security in \
             Settings → Email"
        ),
        _ => format!(
            ". If port {port} expects implicit TLS (usual on 465), set Security to TLS in \
             Settings → Email"
        ),
    };

    let tcp = connect(host, port, report).await?;

    let tls = match settings.security {
        SmtpSecurity::None => None,
        _ => Some(tls_parameters(settings)?),
    };
    let checking = |name: &str| {
        if settings.accept_any_certificate {
            "not checking the certificate: any certificate is accepted".to_owned()
        } else {
            format!("checking the certificate against `{name}`")
        }
    };

    let established = |name: &str| {
        if settings.accept_any_certificate {
            "TLS established (the certificate was not checked)".to_owned()
        } else {
            format!("TLS established; the certificate is valid for `{name}`")
        }
    };

    let mut net = AsyncNetworkStream::use_existing_tokio1(Box::new(tcp));
    if settings.security == SmtpSecurity::Tls
        && let Some((parameters, name)) = tls.clone()
    {
        say(
            report,
            StepKind::Info,
            format!(
                "Starting TLS (implicit, from the first byte); {}…",
                checking(&name)
            ),
        );
        bounded("starting TLS", &tls_hint, net.upgrade_tls(parameters)).await?;
        say(report, StepKind::Ok, established(&name));
    }

    // The greeting, and for STARTTLS the clear-text half, read here line by
    // line, so a server that says nothing is caught saying nothing.
    let hello = ClientId::default();
    let mut io = BufReader::new(Compat(net));
    say(report, StepKind::Info, "Waiting for the server's greeting…");
    let greeting = reply(
        &mut io,
        report,
        "waiting for the server's greeting",
        &tls_hint,
    )
    .await?;
    expect(&greeting, 220, "the server's greeting")?;
    if settings.security == SmtpSecurity::StartTls
        && let Some((parameters, name)) = tls
    {
        command(&mut io, report, &Ehlo::new(hello.clone()).to_string()).await?;
        let ehlo = reply(&mut io, report, "waiting for the answer to EHLO", "").await?;
        expect(&ehlo, 250, "EHLO")?;
        if !ehlo.lines.iter().any(|l| {
            l.get(4..)
                .is_some_and(|c| c.eq_ignore_ascii_case("STARTTLS"))
        }) {
            return Err(Error::msg(format!(
                "the server does not offer STARTTLS on port {port}{tls_hint}"
            )));
        }
        command(&mut io, report, &Starttls.to_string()).await?;
        let starttls = reply(&mut io, report, "waiting for the answer to STARTTLS", "").await?;
        expect(&starttls, 220, "STARTTLS")?;
        say(
            report,
            StepKind::Info,
            format!("Starting TLS (STARTTLS); {}…", checking(&name)),
        );
        let mut net = io.into_inner().0;
        bounded(
            "starting TLS after STARTTLS",
            "",
            net.upgrade_tls(parameters),
        )
        .await?;
        say(report, StepKind::Ok, established(&name));
        io = BufReader::new(Compat(net));
    }
    let Compat(net) = io.into_inner();

    // lettre takes it from here: it reads a greeting first, so it is handed
    // one (not reported — the real one was), and then says EHLO itself.
    let stream = Tap::new(net, report.clone(), b"220 already greeted\r\n");
    let mut conn = bounded(
        "saying EHLO",
        "",
        AsyncSmtpConnection::connect_with_transport(Box::new(stream), &hello),
    )
    .await?;

    if access_token.is_some() || settings.authenticates() {
        sign_in(&mut conn, settings, access_token, report).await?;
    } else {
        say(
            report,
            StepKind::Info,
            "No username is set, so not signing in",
        );
    }

    let envelope = message.envelope().clone();
    let to = envelope
        .to()
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    say(
        report,
        StepKind::Info,
        format!(
            "Sending the message from {} to {}…",
            envelope
                .from()
                .map_or_else(|| "<>".to_owned(), ToString::to_string),
            to.join(", ")
        ),
    );
    let accepted = bounded(
        "sending the message",
        "",
        conn.send(&envelope, &message.formatted()),
    )
    .await?;
    say(
        report,
        StepKind::Ok,
        format!(
            "The server accepted the message ({})",
            accepted.first_line().unwrap_or("no message")
        ),
    );
    // Nothing more to learn: a server that hangs up rather than answer QUIT
    // has still queued the message.
    let _ = tokio::time::timeout(Duration::from_secs(5), conn.quit()).await;
    Ok(())
}

/// Look `host` up and connect to its addresses in turn, reporting each.
async fn connect(host: &str, port: u16, report: &Reporter) -> Result<tokio::net::TcpStream> {
    say(report, StepKind::Info, format!("Looking up {host}…"));
    let addrs: Vec<SocketAddr> = bounded(
        &format!("looking up `{host}`"),
        "",
        tokio::net::lookup_host((host, port)),
    )
    .await?
    .collect();
    if addrs.is_empty() {
        return Err(Error::msg(format!(
            "`{host}` did not resolve to any address"
        )));
    }
    let ips = addrs.iter().map(|a| a.ip().to_string()).collect::<Vec<_>>();
    say(
        report,
        StepKind::Ok,
        format!("{host} is {}", ips.join(", ")),
    );

    let mut tcp = None;
    let mut last = String::new();
    for addr in &addrs {
        say(
            report,
            StepKind::Info,
            format!("Connecting to {addr} (TCP)…"),
        );
        let started = Instant::now();
        match tokio::time::timeout(STEP_TIMEOUT, tokio::net::TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => {
                say(
                    report,
                    StepKind::Ok,
                    format!(
                        "Connected to {addr} in {} ms",
                        started.elapsed().as_millis()
                    ),
                );
                tcp = Some(stream);
                break;
            }
            Ok(Err(e)) => last = e.to_string(),
            Err(_) => last = format!("no answer within {} seconds", STEP_TIMEOUT.as_secs()),
        }
        if addrs.len() > 1 {
            say(
                report,
                StepKind::Error,
                format!("Could not connect to {addr}: {last}"),
            );
        }
    }
    tcp.ok_or_else(|| {
        Error::msg(format!(
            "could not connect to the mail server `{host}` on port {port}: {last}. Check the host and the port, \
             and that this server may make outgoing connections to that port (many hosting \
             providers block port 25)"
        ))
    })
}

/// `AUTH`, with the password or, given one, `access_token` (`XOAUTH2`).
async fn sign_in(
    conn: &mut AsyncSmtpConnection,
    settings: &EmailSettings,
    access_token: Option<String>,
    report: &Reporter,
) -> Result<()> {
    let (credentials, mechanisms) = match access_token {
        Some(token) => (
            Credentials::new(settings.username.clone(), token),
            vec![Mechanism::Xoauth2],
        ),
        None => (
            Credentials::new(
                settings.username.clone(),
                settings.password.expose().clone(),
            ),
            vec![Mechanism::Plain, Mechanism::Login],
        ),
    };
    let Some(mechanism) = conn.server_info().get_auth_mechanism(&mechanisms) else {
        let offered = mechanisms
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        return Err(Error::msg(format!(
            "the server offers no way to sign in that this client speaks ({}), so the \
             username cannot be used{}",
            offered.join(", "),
            if conn.is_encrypted() {
                ""
            } else {
                ": many servers only offer AUTH over an encrypted connection; set Security \
                 to STARTTLS or TLS"
            }
        )));
    };
    say(
        report,
        StepKind::Info,
        format!("Signing in as `{}` ({mechanism})…", settings.username),
    );
    bounded(
        "signing in",
        ". Check the username and password (some providers need an app password)",
        conn.auth(&[mechanism], &credentials),
    )
    .await?;
    say(
        report,
        StepKind::Ok,
        format!("Signed in as `{}`", settings.username),
    );
    Ok(())
}

/// One reply as it came: its code and its lines.
struct Reply {
    code: u16,
    lines: Vec<String>,
}

/// Read one (possibly multi-line) reply, reporting each line.
async fn reply<R: AsyncRead + Unpin>(
    io: &mut BufReader<R>,
    report: &Reporter,
    doing: &str,
    hint: &str,
) -> Result<Reply> {
    let mut lines = Vec::new();
    loop {
        let mut line = String::new();
        let read = bounded(doing, hint, io.read_line(&mut line)).await?;
        if read == 0 {
            return Err(Error::msg(format!(
                "the server closed the connection while {doing}{hint}"
            )));
        }
        let line = line.trim_end_matches(['\r', '\n']).to_owned();
        say(report, StepKind::Received, &line);
        let code = line.get(..3).and_then(|c| c.parse::<u16>().ok());
        let last = line.as_bytes().get(3) != Some(&b'-');
        lines.push(line);
        if let Some(code) = code
            && last
        {
            return Ok(Reply { code, lines });
        }
        if code.is_none() {
            return Err(Error::msg(format!(
                "the server's answer is not SMTP while {doing}{hint}"
            )));
        }
    }
}

fn expect(reply: &Reply, code: u16, what: &str) -> Result<()> {
    if reply.code == code {
        Ok(())
    } else {
        Err(Error::msg(format!(
            "the server refused {what}: {}",
            reply.lines.join(" ")
        )))
    }
}

/// Send one command line (with its CRLF), reporting it.
async fn command<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut BufReader<S>,
    report: &Reporter,
    line: &str,
) -> Result<()> {
    say(report, StepKind::Sent, line.trim_end());
    bounded("sending a command", "", async {
        io.get_mut().write_all(line.as_bytes()).await?;
        io.get_mut().flush().await
    })
    .await
}

/// lettre's TLS stream speaks `futures`' I/O traits; tokio's line reader and
/// lettre's own transport hook want tokio's.
#[allow(deprecated)]
#[derive(Debug)]
struct Compat(AsyncNetworkStream);

#[allow(deprecated)]
impl AsyncRead for Compat {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let slice = buf.initialize_unfilled();
        match futures::io::AsyncRead::poll_read(Pin::new(&mut self.get_mut().0), cx, slice) {
            Poll::Ready(Ok(n)) => {
                buf.advance(n);
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
            Poll::Pending => Poll::Pending,
        }
    }
}

#[allow(deprecated)]
impl AsyncWrite for Compat {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        futures::io::AsyncWrite::poll_write(Pin::new(&mut self.get_mut().0), cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        futures::io::AsyncWrite::poll_flush(Pin::new(&mut self.get_mut().0), cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        futures::io::AsyncWrite::poll_close(Pin::new(&mut self.get_mut().0), cx)
    }
}

/// The stream lettre's connection runs over, reporting each line each way as
/// it passes — in the clear, because the TLS is underneath it.
///
/// It first serves `prefix` (the greeting already read and reported) unreported.
struct Tap {
    inner: Compat,
    report: Reporter,
    prefix: Vec<u8>,
    /// Partial lines, each way.
    heard: Vec<u8>,
    said: Vec<u8>,
    /// The server's last line was a `334` challenge: the next client line is a
    /// credential.
    challenged: bool,
    /// Between `354` and the lone `.`: the message itself, counted not shown.
    data: Option<usize>,
}

impl fmt::Debug for Tap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tap").finish_non_exhaustive()
    }
}

impl Tap {
    #[allow(deprecated)]
    fn new(inner: AsyncNetworkStream, report: Reporter, prefix: &[u8]) -> Tap {
        Tap {
            inner: Compat(inner),
            report,
            prefix: prefix.to_vec(),
            heard: Vec::new(),
            said: Vec::new(),
            challenged: false,
            data: None,
        }
    }

    fn heard(&mut self, bytes: &[u8]) {
        self.heard.extend_from_slice(bytes);
        while let Some(end) = self.heard.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.heard.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line)
                .trim_end_matches(['\r', '\n'])
                .to_owned();
            self.challenged = line.starts_with("334");
            if line.starts_with("354") {
                self.data = Some(0);
            }
            say(&self.report, StepKind::Received, line);
        }
    }

    fn said(&mut self, bytes: &[u8]) {
        if let Some(count) = self.data.as_mut() {
            *count += bytes.len();
            self.said.extend_from_slice(bytes);
            if self.said.ends_with(b"\r\n.\r\n") {
                let size = count.saturating_sub(5);
                self.data = None;
                self.said.clear();
                say(
                    &self.report,
                    StepKind::Sent,
                    format!("[the message, {size} bytes]"),
                );
                say(&self.report, StepKind::Sent, ".");
            } else if self.said.len() > 8 {
                // Only the tail matters for spotting the end.
                let keep = self.said.split_off(self.said.len() - 8);
                self.said = keep;
            }
            return;
        }
        self.said.extend_from_slice(bytes);
        while let Some(end) = self.said.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.said.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line)
                .trim_end_matches(['\r', '\n'])
                .to_owned();
            let shown = if std::mem::take(&mut self.challenged) {
                "********".to_owned()
            } else {
                mask_auth(&line)
            };
            say(&self.report, StepKind::Sent, shown);
        }
    }
}

/// An `AUTH` line with its credentials hidden: `AUTH PLAIN ********`.
fn mask_auth(line: &str) -> String {
    let mut words = line.splitn(3, ' ');
    match (words.next(), words.next(), words.next()) {
        (Some(auth), Some(mechanism), Some(_)) if auth.eq_ignore_ascii_case("AUTH") => {
            format!("{auth} {mechanism} ********")
        }
        _ => line.to_owned(),
    }
}

impl AsyncRead for Tap {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if !this.prefix.is_empty() {
            let n = this.prefix.len().min(buf.remaining());
            buf.put_slice(&this.prefix[..n]);
            this.prefix.drain(..n);
            return Poll::Ready(Ok(()));
        }
        let before = buf.filled().len();
        let polled = Pin::new(&mut this.inner).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = polled {
            let fresh = buf.filled()[before..].to_vec();
            this.heard(&fresh);
        }
        polled
    }
}

impl AsyncWrite for Tap {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let polled = Pin::new(&mut this.inner).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = polled {
            this.said(&buf[..n]);
        }
        polled
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

impl AsyncTokioStream for Tap {
    fn peer_addr(&self) -> io::Result<SocketAddr> {
        #[allow(deprecated)]
        self.inner.0.peer_addr()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_lines_hide_their_credentials() {
        assert_eq!(
            mask_auth("AUTH PLAIN AGFkYQBzZWNyZXQ="),
            "AUTH PLAIN ********"
        );
        assert_eq!(mask_auth("AUTH LOGIN"), "AUTH LOGIN");
        assert_eq!(mask_auth("MAIL FROM:<a@b.c>"), "MAIL FROM:<a@b.c>");
    }
}
