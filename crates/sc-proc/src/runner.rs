//! The session runner (TODO-security-monitoring SM5): `feldspar runner`'s
//! server, and the client a [`HostCommand`](crate::HostCommand) for a
//! [session](crate::SessionKind) uses when `runner` names its socket.
//!
//! The runner starts processes and does nothing else. It runs as the same
//! service user as the server, in its own systemd unit, so a terminal, an
//! agent's commands and an unsafe module's scripts are in the runner's cgroup,
//! under its `MemoryMax` and `TasksMax`, and not in the server's.
//!
//! # The protocol
//!
//! One connection per session, on a Unix stream socket. Each message is a
//! **frame**: a 4-byte big-endian length, then that many bytes of JSON.
//!
//! 1. The server sends the **request**, with the session's stdio attached as
//!    `SCM_RIGHTS` file descriptors: stdin, stdout and stderr, or the one
//!    terminal (`pts`) a terminal session runs on. The server keeps the other
//!    ends (the pipes' and the terminal's master), so reading, writing and
//!    resizing never pass through the runner.
//!
//!    ```json
//!    {"feldspar_runner":1,"kind":"terminal","program":"/bin/bash","args":["-l"],
//!     "env":[["PATH","/usr/bin:/bin"]],"cwd":"/var/lib/feldspar/ide/shop","pty":true,
//!     "account":"h:…","app":"shop","audit":"admin 7 (console)"}
//!    ```
//!
//! 2. The runner answers `{"started":PID}` or `{"error":"…"}`. The process
//!    leads a new session (`setsid`), so its pid is its process group's id.
//! 3. When it exits, the runner sends `{"exited":STATUS}`, the raw wait status,
//!    ends what it left in its session, and closes.
//!
//! The server sends nothing after the request. The connection closing is how
//! a session is ended early: the runner then ends the process and everything it
//! started (`SIGHUP`, then `SIGKILL`). A server that dies ends its sessions the
//! same way.
//!
//! Only the service user may connect (`SO_PEERCRED`, `getpeereid` off Linux):
//! not root, not another account. A kind the runner does not know is refused.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::session::{SessionInfo, SessionKind, describe_exit, end_session};

/// The protocol's version, the request's `feldspar_runner`.
pub const PROTOCOL: u64 = 1;

/// The largest frame either side accepts.
const MAX_FRAME: usize = 1 << 20;

/// The most descriptors a request carries: stdin, stdout and stderr.
const MAX_FDS: usize = 3;

/// How long the runner waits for a request once a connection is open.
const REQUEST_WAIT: Duration = Duration::from_secs(30);

/// How long the server waits for the runner to answer a request.
const ANSWER_WAIT: Duration = Duration::from_secs(30);

/// Between `SIGHUP` and `SIGKILL` when a session is ended.
pub const DEFAULT_GRACE: Duration = Duration::from_millis(500);

// ---------------------------------------------------------------------------
// Frames and descriptors.

/// Send `value` as one frame, with `fds` attached to its first byte.
pub fn send_frame(stream: &UnixStream, value: &Value, fds: &[RawFd]) -> io::Result<()> {
    let body = value.to_string().into_bytes();
    if body.len() > MAX_FRAME {
        return Err(io::Error::other("runner frame too large"));
    }
    let len = u32::try_from(body.len()).map_err(|_| io::Error::other("runner frame too large"))?;
    let mut frame = len.to_be_bytes().to_vec();
    frame.extend_from_slice(&body);
    if fds.is_empty() {
        return (&*stream).write_all(&frame);
    }
    assert!(fds.len() <= MAX_FDS, "at most {MAX_FDS} descriptors");
    let mut space = [0u64; 16];
    let mut iov = libc::iovec {
        iov_base: frame.as_mut_ptr().cast(),
        iov_len: frame.len(),
    };
    // SAFETY: `msg` points at `iov` and `space`, which outlive the call;
    // `space` (128 bytes, 8-aligned) holds `CMSG_SPACE` of three ints; the
    // header is written through `CMSG_FIRSTHDR` of that buffer.
    let sent = unsafe {
        // At most three descriptors: a dozen bytes.
        #[allow(clippy::cast_possible_truncation, reason = "at most 12 bytes")]
        let bytes = std::mem::size_of_val(fds) as libc::c_uint;
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = space.as_mut_ptr().cast();
        msg.msg_controllen = libc::CMSG_SPACE(bytes) as _;
        let cmsg = libc::CMSG_FIRSTHDR(&msg);
        (*cmsg).cmsg_level = libc::SOL_SOCKET;
        (*cmsg).cmsg_type = libc::SCM_RIGHTS;
        (*cmsg).cmsg_len = libc::CMSG_LEN(bytes) as _;
        std::ptr::copy_nonoverlapping(
            fds.as_ptr(),
            libc::CMSG_DATA(cmsg).cast::<RawFd>(),
            fds.len(),
        );
        libc::sendmsg(stream.as_raw_fd(), &msg, send_flags())
    };
    let sent = usize::try_from(sent).map_err(|_| io::Error::last_os_error())?;
    (&*stream).write_all(&frame[sent..])
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn send_flags() -> libc::c_int {
    libc::MSG_NOSIGNAL
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn send_flags() -> libc::c_int {
    0
}

/// Read one frame, and the descriptors attached to it. `None` at end of file
/// before the frame began.
pub fn recv_frame(stream: &UnixStream) -> io::Result<Option<(Value, Vec<OwnedFd>)>> {
    let mut head = [0u8; 4];
    let mut space = [0u64; 16];
    let mut iov = libc::iovec {
        iov_base: head.as_mut_ptr().cast(),
        iov_len: head.len(),
    };
    let mut fds = Vec::new();
    // SAFETY: `msg` points at `iov` and `space`, which outlive the call. The
    // control messages are walked with the CMSG macros within
    // `msg_controllen`, and each descriptor read out of one is new to this
    // process (the kernel installed it), so owning it is right.
    let got = unsafe {
        let mut msg: libc::msghdr = std::mem::zeroed();
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = space.as_mut_ptr().cast();
        msg.msg_controllen = std::mem::size_of_val(&space) as _;
        let got = libc::recvmsg(stream.as_raw_fd(), &mut msg, recv_flags());
        if got < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut cmsg = libc::CMSG_FIRSTHDR(&msg);
        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                let data = libc::CMSG_DATA(cmsg).cast::<RawFd>();
                let header = libc::CMSG_LEN(0) as usize;
                let count = ((*cmsg).cmsg_len as usize - header) / std::mem::size_of::<RawFd>();
                for i in 0..count {
                    let fd = std::ptr::read_unaligned(data.add(i));
                    fds.push(OwnedFd::from_raw_fd(fd));
                }
            }
            cmsg = libc::CMSG_NXTHDR(&msg, cmsg);
        }
        if msg.msg_flags & libc::MSG_CTRUNC != 0 {
            return Err(io::Error::other("too many descriptors in a runner frame"));
        }
        got as usize
    };
    for fd in &fds {
        set_cloexec(fd)?;
    }
    if got == 0 {
        return Ok(None);
    }
    (&*stream).read_exact(&mut head[got..])?;
    let len = u32::from_be_bytes(head) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::other("runner frame too large"));
    }
    let mut body = vec![0u8; len];
    (&*stream).read_exact(&mut body)?;
    let value = serde_json::from_slice(&body)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(Some((value, fds)))
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd"))]
fn recv_flags() -> libc::c_int {
    libc::MSG_CMSG_CLOEXEC
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "freebsd")))]
fn recv_flags() -> libc::c_int {
    0
}

fn set_cloexec(fd: &OwnedFd) -> io::Result<()> {
    // SAFETY: `fcntl` on a descriptor this process owns.
    let ok = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
    if ok < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The uid of the process on the other end of `stream`.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    // SAFETY: `getsockopt` writes at most `len` bytes into `cred`.
    unsafe {
        let mut cred: libc::ucred = std::mem::zeroed();
        #[allow(clippy::cast_possible_truncation, reason = "a dozen bytes")]
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let ok = libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &mut len,
        );
        if ok < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(cred.uid)
    }
}

/// The uid of the process on the other end of `stream`.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    let mut uid: libc::uid_t = 0;
    let mut gid: libc::gid_t = 0;
    // SAFETY: `getpeereid` writes two integers.
    let ok = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
    if ok < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(uid)
}

/// This process's uid.
pub fn own_uid() -> u32 {
    // SAFETY: `getuid` cannot fail.
    unsafe { libc::getuid() }
}

// ---------------------------------------------------------------------------
// The server: `feldspar runner`.

/// How a runner serves.
#[derive(Debug, Clone)]
pub struct RunnerOptions {
    /// The one uid that may connect: the service user, which is the runner's
    /// own.
    pub allowed_uid: u32,
    /// Between `SIGHUP` and `SIGKILL` when a session is ended.
    pub grace: Duration,
}

impl Default for RunnerOptions {
    fn default() -> RunnerOptions {
        RunnerOptions {
            allowed_uid: own_uid(),
            grace: DEFAULT_GRACE,
        }
    }
}

/// Listen on `socket` (a stale socket file there is replaced; anything else is
/// an error) with only its owner able to connect, and serve until the process
/// is stopped.
pub fn serve(socket: &Path, options: RunnerOptions) -> io::Result<()> {
    let listener = bind(socket)?;
    sc_log::log_info!(
        "feldspar runner: listening on {} for uid {}",
        socket.display(),
        options.allowed_uid
    );
    serve_listener(listener, options)
}

/// Bind `socket`, mode 0600.
pub fn bind(socket: &Path) -> io::Result<UnixListener> {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    match std::fs::symlink_metadata(socket) {
        Ok(meta) if meta.file_type().is_socket() => std::fs::remove_file(socket)?,
        Ok(_) => {
            return Err(io::Error::other(format!(
                "{} is there and is not a socket",
                socket.display()
            )));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let listener = UnixListener::bind(socket)?;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// Serve the connections `listener` accepts, a thread each, forever.
pub fn serve_listener(listener: UnixListener, options: RunnerOptions) -> io::Result<()> {
    let options = Arc::new(options);
    loop {
        let (stream, _) = match listener.accept() {
            Ok(accepted) => accepted,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let options = Arc::clone(&options);
        std::thread::Builder::new()
            .name("feldspar-session".into())
            .spawn(move || serve_session(stream, &options))?;
    }
}

/// How a session the runner started is going: running, exited, or ended
/// because the server's connection went.
const RUNNING: u8 = 0;
const EXITED: u8 = 1;
const DISCONNECTED: u8 = 2;

fn refuse(stream: &UnixStream, why: &str) {
    sc_log::log_info!("feldspar runner: refused: {why}");
    let _ = send_frame(stream, &json!({ "error": why }), &[]);
}

/// One connection: check the peer, read the request, start the process, and
/// watch both the process and the connection until the session is over.
fn serve_session(stream: UnixStream, options: &RunnerOptions) {
    match peer_uid(&stream) {
        Ok(uid) if uid == options.allowed_uid => {}
        Ok(uid) => {
            return refuse(
                &stream,
                &format!(
                    "uid {uid} may not use this runner; only uid {} (the service user) may",
                    options.allowed_uid
                ),
            );
        }
        Err(e) => return refuse(&stream, &format!("could not tell who connected: {e}")),
    }
    let _ = stream.set_read_timeout(Some(REQUEST_WAIT));
    let (request, fds) = match recv_frame(&stream) {
        Ok(Some(got)) => got,
        Ok(None) => return,
        Err(e) => return refuse(&stream, &format!("could not read the request: {e}")),
    };
    let _ = stream.set_read_timeout(None);
    let (mut child, info) = match start(&request, fds) {
        Ok(started) => started,
        Err(why) => return refuse(&stream, &why),
    };
    let pid = child.id();
    let leader = i32::try_from(pid).unwrap_or(0);
    if send_frame(&stream, &json!({ "started": pid }), &[]).is_err() {
        end_session(leader, Duration::ZERO);
        let _ = child.wait();
        return;
    }
    info.started(Some(pid), "runner");
    let since = Instant::now();

    // The connection: the server sends nothing more, so a read returning is
    // the server closing it (or dying), which ends the session.
    let state = Arc::new(AtomicU8::new(RUNNING));
    if let Ok(watch) = stream.try_clone() {
        let state = Arc::clone(&state);
        let grace = options.grace;
        let _ = std::thread::Builder::new()
            .name("feldspar-session-watch".into())
            .spawn(move || {
                let mut byte = [0u8; 1];
                let _ = (&watch).read(&mut byte);
                if state
                    .compare_exchange(RUNNING, DISCONNECTED, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
                {
                    end_session(leader, grace);
                }
            });
    }

    let status = child.wait();
    let disconnected = state
        .compare_exchange(RUNNING, EXITED, Ordering::SeqCst, Ordering::SeqCst)
        .is_err();
    let how = match (&status, disconnected) {
        (_, true) => "disconnected".to_owned(),
        (Ok(status), false) => describe_exit(*status),
        (Err(e), false) => format!("lost: {e}"),
    };
    // Recorded before the server hears of it, so the record is there whatever
    // the server does next (stops the runner, say).
    info.ended(Some(pid), "runner", since, &how);
    if let Ok(status) = status {
        use std::os::unix::process::ExitStatusExt;
        let _ = send_frame(&stream, &json!({ "exited": status.into_raw() }), &[]);
    }
    // What it left in its session goes with it, as a closed terminal's does.
    if !disconnected {
        end_session(leader, options.grace);
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

fn strings(value: &Value, key: &str) -> Result<Vec<String>, String> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("`{key}` holds a non-string"))
            })
            .collect(),
        Some(_) => Err(format!("`{key}` is not a list")),
    }
}

/// Start the process a request asks for.
fn start(request: &Value, mut fds: Vec<OwnedFd>) -> Result<(std::process::Child, SessionInfo), String> {
    use std::os::unix::process::CommandExt;

    let version = request.get("feldspar_runner").and_then(Value::as_u64);
    if version != Some(PROTOCOL) {
        return Err(format!(
            "this runner speaks protocol {PROTOCOL}, and the request is {}: restart the server and the runner on the same version",
            version.map_or("not one".to_owned(), |v| v.to_string())
        ));
    }
    let kind_name = request.get("kind").and_then(Value::as_str).unwrap_or("");
    let kind = SessionKind::parse(kind_name)
        .ok_or_else(|| format!("unknown session kind `{kind_name}`"))?;
    let program = request
        .get("program")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty())
        .ok_or("the request names no program")?;
    let args = strings(request, "args")?;
    let mut env = Vec::new();
    if let Some(pairs) = request.get("env").and_then(Value::as_array) {
        for pair in pairs {
            match pair.as_array().map(Vec::as_slice) {
                Some([Value::String(k), Value::String(v)]) => env.push((k.clone(), v.clone())),
                _ => return Err("`env` holds something that is not a [name, value] pair".into()),
            }
        }
    }
    let pty = request.get("pty").and_then(Value::as_bool).unwrap_or(false);
    let (stdin, stdout, stderr) = match (pty, fds.len()) {
        (true, 1) => {
            let pts = fds.remove(0);
            let out = pts.try_clone().map_err(|e| e.to_string())?;
            let err = pts.try_clone().map_err(|e| e.to_string())?;
            (pts, out, err)
        }
        (false, 3) => {
            let err = fds.remove(2);
            let out = fds.remove(1);
            (fds.remove(0), out, err)
        }
        (true, n) => return Err(format!("a terminal session carries its terminal, not {n} descriptors")),
        (false, n) => return Err(format!("a session carries stdin, stdout and stderr, not {n} descriptors")),
    };
    let info = SessionInfo {
        kind,
        admin: request.get("account").and_then(Value::as_str).map(str::to_owned),
        app: request.get("app").and_then(Value::as_str).map(str::to_owned),
    };
    let audit = request.get("audit").and_then(Value::as_str).unwrap_or("?");

    #[allow(
        clippy::disallowed_methods,
        reason = "sc-proc is the one place a process is started; this is the runner's"
    )]
    let mut command = std::process::Command::new(program);
    command
        .args(&args)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(stdin)
        .stdout(stdout)
        .stderr(stderr);
    if let Some(dir) = request.get("cwd").and_then(Value::as_str) {
        command.current_dir(dir);
    }
    // SAFETY: `setsid`, `ioctl` and `prctl` are async-signal-safe, which is
    // all a `pre_exec` closure may call.
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            // The terminal on stdin becomes the session's controlling one,
            // which is what turns Ctrl-C into `SIGINT`.
            if pty && libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            #[cfg(target_os = "linux")]
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
    let child = command
        .spawn()
        .map_err(|e| format!("could not run `{program}`: {e}"))?;
    // The command held the runner's copies of the descriptors; they go now,
    // so the server sees end of file once the process lets go of its ends.
    drop(command);
    sc_log::log_info!(
        "feldspar runner: {} session, pid {}, `{program}` on {audit}",
        kind.as_str(),
        child.id()
    );
    Ok((child, info))
}

// ---------------------------------------------------------------------------
// The client: the server asking for a session.

/// What a server sends for one session.
pub(crate) struct Request {
    pub(crate) info: SessionInfo,
    pub(crate) program: OsString,
    pub(crate) args: Vec<OsString>,
    pub(crate) env: Vec<(OsString, OsString)>,
    pub(crate) cwd: Option<PathBuf>,
    pub(crate) audit: String,
    /// The terminal (one descriptor), or stdin, stdout and stderr.
    pub(crate) pty: bool,
    pub(crate) fds: Vec<OwnedFd>,
}

/// How a remote session stands, as the reader thread last heard.
#[derive(Debug, Clone)]
enum Remote {
    Running,
    Exited(ExitStatus),
    Lost(String),
}

/// A session the runner started for this process. Dropping it closes the
/// connection, which ends the session.
#[derive(Debug)]
pub(crate) struct RemoteChild {
    pid: u32,
    stream: UnixStream,
    status: tokio::sync::watch::Receiver<Remote>,
}

/// Why a session could not be had from the runner.
#[derive(Debug)]
pub(crate) enum RunnerError {
    /// The runner is not there: the socket is missing or nobody listens.
    Unreachable(io::Error),
    /// It answered with a refusal, or could not start the program.
    Refused(String),
    /// The conversation itself failed.
    Io(io::Error),
}

fn text(value: &OsString, what: &str) -> Result<String, RunnerError> {
    value
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| RunnerError::Refused(format!("the {what} is not UTF-8, which the runner protocol needs")))
}

/// Ask the runner at `socket` for the session `request` describes.
pub(crate) fn request(socket: &Path, request: Request) -> Result<RemoteChild, RunnerError> {
    let stream = UnixStream::connect(socket).map_err(RunnerError::Unreachable)?;
    let env = request
        .env
        .iter()
        .map(|(k, v)| Ok(json!([text(k, "environment")?, text(v, "environment")?])))
        .collect::<Result<Vec<_>, RunnerError>>()?;
    let args = request
        .args
        .iter()
        .map(|a| text(a, "argument"))
        .collect::<Result<Vec<_>, _>>()?;
    let cwd = match &request.cwd {
        Some(dir) => Some(text(&dir.clone().into_os_string(), "directory")?),
        None => None,
    };
    let body = json!({
        "feldspar_runner": PROTOCOL,
        "kind": request.info.kind.as_str(),
        "program": text(&request.program, "program")?,
        "args": args,
        "env": env,
        "cwd": cwd,
        "pty": request.pty,
        "account": request.info.admin,
        "app": request.info.app,
        "audit": request.audit,
    });
    let raw: Vec<RawFd> = request.fds.iter().map(AsRawFd::as_raw_fd).collect();
    send_frame(&stream, &body, &raw).map_err(RunnerError::Io)?;
    // Sent: the runner holds its own copies now, and the process will.
    drop(request.fds);
    stream
        .set_read_timeout(Some(ANSWER_WAIT))
        .map_err(RunnerError::Io)?;
    let answer = match recv_frame(&stream).map_err(RunnerError::Io)? {
        Some((answer, _)) => answer,
        None => {
            return Err(RunnerError::Io(io::Error::other(
                "the session runner closed the connection without answering",
            )));
        }
    };
    if let Some(why) = answer.get("error").and_then(Value::as_str) {
        return Err(RunnerError::Refused(why.to_owned()));
    }
    let pid = answer
        .get("started")
        .and_then(Value::as_u64)
        .and_then(|p| u32::try_from(p).ok())
        .ok_or_else(|| RunnerError::Io(io::Error::other("the session runner's answer names no pid")))?;
    stream.set_read_timeout(None).map_err(RunnerError::Io)?;

    let (tx, rx) = tokio::sync::watch::channel(Remote::Running);
    let reader = stream.try_clone().map_err(RunnerError::Io)?;
    std::thread::Builder::new()
        .name("feldspar-session-client".into())
        .spawn(move || {
            use std::os::unix::process::ExitStatusExt;
            let heard = match recv_frame(&reader) {
                Ok(Some((frame, _))) => match frame
                    .get("exited")
                    .and_then(Value::as_i64)
                    .and_then(|raw| i32::try_from(raw).ok())
                {
                    Some(raw) => Remote::Exited(ExitStatus::from_raw(raw)),
                    None => Remote::Lost(format!("the session runner sent {frame}")),
                },
                Ok(None) => Remote::Lost("the session runner closed the connection".into()),
                Err(e) => Remote::Lost(format!("the session runner's connection failed: {e}")),
            };
            let _ = tx.send(heard);
        })
        .map_err(RunnerError::Io)?;
    Ok(RemoteChild {
        pid,
        stream,
        status: rx,
    })
}

impl RemoteChild {
    pub(crate) fn id(&self) -> u32 {
        self.pid
    }

    pub(crate) async fn wait(&mut self) -> io::Result<ExitStatus> {
        let seen = self
            .status
            .wait_for(|s| !matches!(s, Remote::Running))
            .await
            .map_err(|_| io::Error::other("the session runner's reader stopped"))?
            .clone();
        match seen {
            Remote::Exited(status) => Ok(status),
            Remote::Lost(why) => Err(io::Error::other(why)),
            Remote::Running => unreachable!("waited for it to stop running"),
        }
    }

    pub(crate) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        match &*self.status.borrow() {
            Remote::Running => Ok(None),
            Remote::Exited(status) => Ok(Some(*status)),
            Remote::Lost(why) => Err(io::Error::other(why.clone())),
        }
    }

    /// End the session: the runner ends the process and what it started when
    /// the connection closes.
    pub(crate) fn close(&self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

impl Drop for RemoteChild {
    fn drop(&mut self) {
        self.close();
    }
}

/// A pipe, both ends close-on-exec: (read, write).
pub(crate) fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as RawFd; 2];
    // SAFETY: `pipe` writes two descriptors into `fds`, which this process
    // then owns.
    unsafe {
        if libc::pipe(fds.as_mut_ptr()) < 0 {
            return Err(io::Error::last_os_error());
        }
        let (read, write) = (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]));
        set_cloexec(&read)?;
        set_cloexec(&write)?;
        Ok((read, write))
    }
}
