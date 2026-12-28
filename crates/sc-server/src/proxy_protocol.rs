//! The PROXY protocol, v1 and v2, on accepted connections
//! (TODO-security-monitoring SM3.2–SM3.4).
//!
//! A load balancer that passes TLS through (HAProxy in `mode tcp`, an AWS NLB,
//! feldspar-hosted's router) cannot add `X-Forwarded-For`: it never sees the
//! HTTP. It can put a short header **before** the TLS handshake instead, naming
//! the client's address. That header is read here, on the accepted TCP stream,
//! before TLS and before HTTP, and the address it names becomes the
//! connection's peer for everything downstream: `ConnectInfo`, therefore the
//! throttle, the security events, the MCP loopback check, webhooks.
//!
//! Who may send one is the same list that may send `X-Forwarded-For`:
//! `trusted_proxies`. Anybody else's bytes are never read as a header.
//!
//! - `required`: a connection from an untrusted peer is closed, and so is a
//!   trusted one whose first bytes are not a valid header.
//! - `optional`: a trusted peer's first bytes decide — a header if they are
//!   one, none otherwise (a TLS ClientHello starts `0x16`, an HTTP request with
//!   a method). For switching a proxy over without every instance changing at
//!   the same second; not a setting to stay on.
//! - `off` (the default): nothing here runs.
//!
//! A `LOCAL` command (a proxy's own health check) and a v1 `UNKNOWN` keep the
//! socket's peer address. The header is bounded — v1 at 107 bytes, v2 at 16
//! bytes plus [`MAX_V2_PAYLOAD`] — and must arrive within [`HEADER_TIMEOUT`].

use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use sc_error::{Error, Result};
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;

/// The v2 header's first twelve bytes.
pub const V2_SIGNATURE: [u8; 12] = *b"\r\n\r\n\0\r\nQUIT\n";

/// The longest v1 header, CRLF included, the specification allows.
pub const MAX_V1_LEN: usize = 107;

/// The most a v2 header may carry after its 16 fixed bytes: the largest
/// address block (216 bytes, for `AF_UNIX`) and 4 KiB of TLVs. Anything longer
/// is refused rather than buffered.
pub const MAX_V2_PAYLOAD: usize = 216 + 4096;

/// How long a trusted proxy has to send its header.
pub const HEADER_TIMEOUT: Duration = Duration::from_secs(5);

/// Whether, and how, connections begin with a PROXY header
/// (`proxy_protocol` in feldspar.toml, `--proxy-protocol`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ProxyProtocol {
    /// No header is read.
    #[default]
    Off,
    /// Every connection must come from a trusted proxy and begin with one.
    Required,
    /// A trusted proxy's connection may begin with one.
    Optional,
}

impl ProxyProtocol {
    /// `off`, `required` or `optional`.
    pub fn parse(raw: &str) -> Result<ProxyProtocol> {
        match raw.trim() {
            "off" => Ok(ProxyProtocol::Off),
            "required" => Ok(ProxyProtocol::Required),
            "optional" => Ok(ProxyProtocol::Optional),
            other => Err(Error::config(format!(
                "proxy_protocol is `off`, `required` or `optional`, not `{other}`"
            ))),
        }
    }

    /// The setting's own word.
    pub fn as_str(self) -> &'static str {
        match self {
            ProxyProtocol::Off => "off",
            ProxyProtocol::Required => "required",
            ProxyProtocol::Optional => "optional",
        }
    }
}

/// What the first bytes of a connection are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed {
    /// A complete header of `len` bytes, naming `source` (none for `LOCAL`
    /// and `UNKNOWN`: the socket's peer stands).
    Header {
        len: usize,
        source: Option<SocketAddr>,
    },
    /// The start of a header, or too few bytes to tell: read more.
    Incomplete,
    /// Not a header at all (only meaningful to `optional`).
    NotAHeader,
    /// A header, but a malformed or oversized one.
    Invalid(&'static str),
}

/// Read `buf`, the first bytes of a connection, as a PROXY header. Pure: the
/// whole protocol is decided here, and [`read_header`] only feeds it bytes.
pub fn parse(buf: &[u8]) -> Parsed {
    const V1: &[u8] = b"PROXY ";
    let v2_prefix = buf.len().min(V2_SIGNATURE.len());
    let v1_prefix = buf.len().min(V1.len());
    if buf.len() >= V2_SIGNATURE.len() && buf[..12] == V2_SIGNATURE {
        return parse_v2(buf);
    }
    if buf.len() >= V1.len() && &buf[..6] == V1 {
        return parse_v1(buf);
    }
    if buf[..v2_prefix] == V2_SIGNATURE[..v2_prefix] || buf[..v1_prefix] == V1[..v1_prefix] {
        return Parsed::Incomplete;
    }
    Parsed::NotAHeader
}

fn parse_v1(buf: &[u8]) -> Parsed {
    let window = &buf[..buf.len().min(MAX_V1_LEN)];
    let Some(end) = window.windows(2).position(|w| w == b"\r\n") else {
        return if buf.len() >= MAX_V1_LEN {
            Parsed::Invalid("a v1 header longer than 107 bytes")
        } else {
            Parsed::Incomplete
        };
    };
    let len = end + 2;
    let Ok(line) = std::str::from_utf8(&buf[6..end]) else {
        return Parsed::Invalid("a v1 header that is not ASCII");
    };
    let parts: Vec<&str> = line.split(' ').collect();
    match parts.as_slice() {
        ["UNKNOWN", ..] => Parsed::Header { len, source: None },
        [family @ ("TCP4" | "TCP6"), src, _dst, sport, _dport] => {
            let Ok(ip) = src.parse::<IpAddr>() else {
                return Parsed::Invalid("a v1 header whose source is not an address");
            };
            if (*family == "TCP4") != ip.is_ipv4() {
                return Parsed::Invalid("a v1 header whose address is not of its family");
            }
            // A port is 1–5 digits, with no sign and no leading zero.
            let port_ok = |p: &str| {
                !p.is_empty()
                    && p.len() <= 5
                    && p.bytes().all(|b| b.is_ascii_digit())
                    && (p == "0" || !p.starts_with('0'))
            };
            match (port_ok(sport), sport.parse::<u16>()) {
                (true, Ok(port)) => Parsed::Header {
                    len,
                    source: Some(SocketAddr::new(ip, port)),
                },
                _ => Parsed::Invalid("a v1 header whose source port is not a port"),
            }
        }
        _ => Parsed::Invalid("a v1 header of an unknown shape"),
    }
}

fn parse_v2(buf: &[u8]) -> Parsed {
    if buf.len() < 16 {
        return Parsed::Incomplete;
    }
    let version_command = buf[12];
    if version_command >> 4 != 2 {
        return Parsed::Invalid("a v2 header of another version");
    }
    let command = version_command & 0x0f;
    let family = buf[13];
    let payload = usize::from(u16::from_be_bytes([buf[14], buf[15]]));
    if payload > MAX_V2_PAYLOAD {
        return Parsed::Invalid("a v2 header longer than its bound");
    }
    let len = 16 + payload;
    if buf.len() < len {
        return Parsed::Incomplete;
    }
    let body = &buf[16..len];
    match command {
        // LOCAL: the proxy speaking for itself.
        0 => return Parsed::Header { len, source: None },
        1 => {}
        _ => return Parsed::Invalid("a v2 header with an unknown command"),
    }
    // The high nibble is the address family; the low one the transport
    // (1 stream, 2 datagram). Only the source address matters here.
    let source = match family >> 4 {
        0 => None,
        1 => {
            if body.len() < 12 {
                return Parsed::Invalid("a v2 IPv4 header too short for its addresses");
            }
            let ip = Ipv4Addr::new(body[0], body[1], body[2], body[3]);
            Some(SocketAddr::new(
                IpAddr::V4(ip),
                u16::from_be_bytes([body[8], body[9]]),
            ))
        }
        2 => {
            if body.len() < 36 {
                return Parsed::Invalid("a v2 IPv6 header too short for its addresses");
            }
            let mut octets = [0u8; 16];
            octets.copy_from_slice(&body[..16]);
            Some(SocketAddr::new(
                IpAddr::V6(Ipv6Addr::from(octets)),
                u16::from_be_bytes([body[32], body[33]]),
            ))
        }
        // AF_UNIX: no address this server can use; the peer stands.
        3 => None,
        _ => return Parsed::Invalid("a v2 header with an unknown address family"),
    };
    Parsed::Header { len, source }
}

/// Read the header from the start of `stream`, consuming exactly its bytes
/// and no more: what follows is the TLS handshake or the HTTP request, and
/// belongs to whoever reads next. `None` means no header (`optional` only) or
/// one that keeps the socket's peer.
///
/// Peeks until [`parse`] can decide, then reads what it decided on.
pub async fn read_header(stream: &mut TcpStream, required: bool) -> io::Result<Option<SocketAddr>> {
    let mut buf = vec![0u8; 16 + MAX_V2_PAYLOAD];
    let mut seen = 0usize;
    loop {
        let n = stream.peek(&mut buf).await?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "closed before a PROXY header",
            ));
        }
        match parse(&buf[..n]) {
            Parsed::Header { len, source } => {
                let mut header = vec![0u8; len];
                stream.read_exact(&mut header).await?;
                return Ok(source);
            }
            Parsed::NotAHeader if !required => return Ok(None),
            Parsed::NotAHeader => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "a connection without the PROXY header proxy_protocol = \"required\" asks for",
                ));
            }
            Parsed::Invalid(why) => return Err(io::Error::new(io::ErrorKind::InvalidData, why)),
            Parsed::Incomplete => {
                // `peek` returns at once while bytes are waiting; when no new
                // ones came, wait a little rather than spin.
                if n == seen {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                seen = n;
            }
        }
    }
}

/// What a connection's requests carry when a PROXY header named their client:
/// the address [`crate::logging::log_requests_with`] puts into `ConnectInfo`
/// before anything reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProxiedPeer(pub SocketAddr);

/// The acceptor that reads the header before anything else does: before the
/// TLS one on the HTTPS listener (`RustlsAcceptor::acceptor`), alone on the
/// HTTP one. It runs in the connection's own task, so a slow proxy holds up
/// only its own connection.
#[derive(Debug, Clone)]
pub struct ProxyAcceptor {
    mode: ProxyProtocol,
    trusted: Arc<sc_ratelimit::TrustedProxies>,
}

impl ProxyAcceptor {
    /// The acceptor for `mode`, or none when it is off.
    pub fn new(
        mode: ProxyProtocol,
        trusted: sc_ratelimit::TrustedProxies,
    ) -> Option<ProxyAcceptor> {
        (mode != ProxyProtocol::Off).then(|| ProxyAcceptor {
            mode,
            trusted: Arc::new(trusted),
        })
    }

    /// The client address for a connection from `peer` on `stream`, or the
    /// reason it is closed.
    async fn source(
        &self,
        stream: &mut TcpStream,
        peer: SocketAddr,
    ) -> io::Result<Option<SocketAddr>> {
        let trusted = self.trusted.contains(peer.ip());
        match (self.mode, trusted) {
            (ProxyProtocol::Off, _) | (ProxyProtocol::Optional, false) => Ok(None),
            (ProxyProtocol::Required, false) => Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "a connection from a peer that is not a trusted proxy",
            )),
            (ProxyProtocol::Required, true) => read_header(stream, true).await,
            (ProxyProtocol::Optional, true) => read_header(stream, false).await,
        }
    }
}

impl<S: Send + 'static> axum_server::accept::Accept<TcpStream, S> for ProxyAcceptor {
    type Stream = TcpStream;
    type Service = WithPeer<S>;
    type Future = Pin<Box<dyn Future<Output = io::Result<(TcpStream, WithPeer<S>)>> + Send>>;

    fn accept(&self, mut stream: TcpStream, service: S) -> Self::Future {
        let acceptor = self.clone();
        Box::pin(async move {
            let peer = stream.peer_addr()?;
            let source = match tokio::time::timeout(
                HEADER_TIMEOUT,
                acceptor.source(&mut stream, peer),
            )
            .await
            {
                Ok(Ok(source)) => source,
                Ok(Err(e)) => {
                    sc_log::log_verbose!("closing a connection from {peer}: {e}");
                    return Err(e);
                }
                Err(_) => {
                    sc_log::log_verbose!(
                        "closing a connection from {peer}: no PROXY header in time"
                    );
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "no PROXY header in time",
                    ));
                }
            };
            Ok((
                stream,
                WithPeer {
                    inner: service,
                    source,
                },
            ))
        })
    }
}

/// A connection's service, marking each of its requests with the client the
/// PROXY header named.
#[derive(Debug, Clone)]
pub struct WithPeer<S> {
    inner: S,
    source: Option<SocketAddr>,
}

impl<S, B> tower::Service<axum::http::Request<B>> for WithPeer<S>
where
    S: tower::Service<axum::http::Request<B>>,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = S::Future;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<std::result::Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, mut request: axum::http::Request<B>) -> Self::Future {
        if let Some(source) = self.source {
            request.extensions_mut().insert(ProxiedPeer(source));
        }
        self.inner.call(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v2(command: u8, family: u8, body: &[u8]) -> Vec<u8> {
        let mut out = V2_SIGNATURE.to_vec();
        out.push(0x20 | command);
        out.push(family);
        out.extend_from_slice(&u16::try_from(body.len()).unwrap().to_be_bytes());
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn v1_names_the_client() {
        let header = b"PROXY TCP4 203.0.113.7 10.0.0.1 51234 443\r\n\x16\x03\x01";
        assert_eq!(
            parse(header),
            Parsed::Header {
                len: 43,
                source: Some("203.0.113.7:51234".parse().unwrap())
            }
        );
        let six = b"PROXY TCP6 2001:db8::7 2001:db8::1 4000 443\r\n";
        assert!(matches!(parse(six), Parsed::Header { source: Some(a), .. } if a.port() == 4000));
        assert_eq!(
            parse(b"PROXY UNKNOWN\r\n"),
            Parsed::Header {
                len: 15,
                source: None
            }
        );
        assert_eq!(parse(b"PROXY TCP4 203.0"), Parsed::Incomplete);
        assert_eq!(parse(b"PRO"), Parsed::Incomplete);
        assert!(matches!(
            parse(b"PROXY TCP4 2001:db8::7 10.0.0.1 1 2\r\n"),
            Parsed::Invalid(_)
        ));
        assert!(matches!(
            parse(b"PROXY TCP4 1.2.3.4 10.0.0.1 +1 2\r\n"),
            Parsed::Invalid(_)
        ));
        let long = [b"PROXY TCP4 ".as_slice(), &[b'1'; 120]].concat();
        assert!(matches!(parse(&long), Parsed::Invalid(_)));
    }

    #[test]
    fn v2_names_the_client_and_local_keeps_the_peer() {
        let mut body = vec![198, 51, 100, 9, 10, 0, 0, 1];
        body.extend_from_slice(&40000u16.to_be_bytes());
        body.extend_from_slice(&443u16.to_be_bytes());
        let header = v2(1, 0x11, &body);
        assert_eq!(
            parse(&header),
            Parsed::Header {
                len: 28,
                source: Some("198.51.100.9:40000".parse().unwrap())
            }
        );
        // A TLV after the addresses is skipped by length.
        let with_tlv = v2(1, 0x11, &[body.clone(), vec![0x04, 0, 1, 0xaa]].concat());
        assert!(matches!(parse(&with_tlv), Parsed::Header { len: 32, .. }));
        assert_eq!(
            parse(&v2(0, 0x00, &[])),
            Parsed::Header {
                len: 16,
                source: None
            }
        );
        assert_eq!(parse(&header[..20]), Parsed::Incomplete);
        let mut huge = V2_SIGNATURE.to_vec();
        huge.extend_from_slice(&[0x21, 0x11, 0xff, 0xff]);
        assert!(matches!(parse(&huge), Parsed::Invalid(_)));
        assert!(matches!(parse(&v2(1, 0x11, &[1, 2])), Parsed::Invalid(_)));
    }

    #[test]
    fn a_tls_hello_or_an_http_request_is_no_header() {
        assert_eq!(parse(b"\x16\x03\x01\x02\x00"), Parsed::NotAHeader);
        assert_eq!(parse(b"GET / HTTP/1.1\r\n"), Parsed::NotAHeader);
        assert_eq!(parse(b"\r\nX"), Parsed::NotAHeader);
    }

    /// The parser over many random and mutated inputs (no fuzzer is set up
    /// in the workspace): it never panics, never claims more bytes than it
    /// was given, and never reads past its bounds.
    #[test]
    fn the_parser_survives_arbitrary_bytes() {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        // A random byte, and a random index below `n`.
        let byte = |x: u64| x.to_le_bytes()[0];
        let below = |x: u64, n: usize| usize::try_from(x % u64::try_from(n).unwrap()).unwrap();
        let seeds: Vec<Vec<u8>> = vec![
            b"PROXY TCP4 203.0.113.7 10.0.0.1 51234 443\r\n".to_vec(),
            v2(1, 0x21, &[0u8; 36]),
            v2(1, 0x11, &[0u8; 12]),
        ];
        for round in 0..20_000 {
            let mut input = if round % 2 == 0 {
                seeds[round % seeds.len()].clone()
            } else {
                (0..below(next(), 64)).map(|_| byte(next())).collect()
            };
            for _ in 0..(next() % 4) {
                if input.is_empty() {
                    break;
                }
                let at = below(next(), input.len());
                input[at] = byte(next());
            }
            let cut = if input.is_empty() {
                0
            } else {
                below(next(), input.len() + 1)
            };
            match parse(&input[..cut]) {
                Parsed::Header { len, .. } => assert!(len <= cut, "{input:?}"),
                Parsed::Incomplete | Parsed::NotAHeader | Parsed::Invalid(_) => {}
            }
        }
    }

    /// A served listener, end to end over a socket: the peer a handler sees
    /// is the one the header names, a trusted peer without one is closed when
    /// it is required, and an untrusted peer's header is never read as one.
    #[tokio::test]
    #[allow(
        clippy::disallowed_methods,
        reason = "tokio::spawn: the test's listener; it writes no rows, so there is no task scope to carry"
    )]
    async fn a_listener_takes_its_client_from_the_header() {
        use axum::extract::ConnectInfo;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        async fn serve(mode: ProxyProtocol, trusted: &str) -> SocketAddr {
            let app = axum::Router::new()
                .route(
                    "/",
                    axum::routing::get(|ConnectInfo(peer): ConnectInfo<SocketAddr>| async move {
                        peer.to_string()
                    }),
                )
                .layer(axum::middleware::from_fn(crate::logging::log_requests));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let proxy =
                ProxyAcceptor::new(mode, sc_ratelimit::TrustedProxies::parse(trusted).unwrap())
                    .unwrap();
            tokio::spawn(crate::serve::serve_plain_proxied(
                listener,
                app,
                proxy,
                std::future::pending(),
            ));
            addr
        }
        async fn ask(addr: SocketAddr, prefix: &[u8]) -> String {
            let mut stream = TcpStream::connect(addr).await.unwrap();
            stream.write_all(prefix).await.unwrap();
            stream
                .write_all(b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
            let mut out = String::new();
            let _ = stream.read_to_string(&mut out).await;
            out
        }

        let required = serve(ProxyProtocol::Required, "127.0.0.1").await;
        let answer = ask(required, b"PROXY TCP4 203.0.113.7 10.0.0.1 51234 80\r\n").await;
        assert!(answer.ends_with("203.0.113.7:51234"), "{answer}");
        // Byte by byte: a header split over several packets is still one.
        let mut stream = TcpStream::connect(required).await.unwrap();
        for b in b"PROXY TCP4 198.51.100.1 10.0.0.1 1000 80\r\n" {
            stream.write_all(&[*b]).await.unwrap();
        }
        stream
            .write_all(b"GET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut out = String::new();
        let _ = stream.read_to_string(&mut out).await;
        assert!(out.ends_with("198.51.100.1:1000"), "{out}");
        assert_eq!(ask(required, b"").await, "", "no header, no answer");
        let local = ask(required, &v2(0, 0, &[])).await;
        assert!(
            local.contains("\r\n\r\n127.0.0.1:"),
            "LOCAL keeps the peer: {local}"
        );

        let optional = serve(ProxyProtocol::Optional, "127.0.0.1").await;
        assert!(ask(optional, b"").await.contains("127.0.0.1:"));
        assert!(
            ask(optional, b"PROXY TCP4 203.0.113.9 10.0.0.1 7 80\r\n")
                .await
                .ends_with("203.0.113.9:7")
        );

        // Loopback is not trusted here: the header is not read, so it is
        // the start of a request that is no HTTP, and the peer is never it.
        let untrusted = serve(ProxyProtocol::Optional, "10.0.0.0/8").await;
        let answer = ask(untrusted, b"PROXY TCP4 203.0.113.7 10.0.0.1 51234 80\r\n").await;
        assert!(!answer.contains("203.0.113.7"), "{answer}");
        let refused = serve(ProxyProtocol::Required, "10.0.0.0/8").await;
        assert_eq!(
            ask(refused, b"PROXY TCP4 203.0.113.7 10.0.0.1 1 80\r\n").await,
            ""
        );
    }

    #[test]
    fn the_setting_reads_its_three_words() {
        assert_eq!(ProxyProtocol::parse("off").unwrap(), ProxyProtocol::Off);
        assert_eq!(
            ProxyProtocol::parse("required").unwrap(),
            ProxyProtocol::Required
        );
        assert_eq!(
            ProxyProtocol::parse("optional").unwrap(),
            ProxyProtocol::Optional
        );
        assert!(ProxyProtocol::parse("on").is_err());
        assert!(ProxyAcceptor::new(ProxyProtocol::Off, Default::default()).is_none());
    }
}
