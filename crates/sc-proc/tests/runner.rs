//! The session runner (TODO-security-monitoring SM5): sessions started through
//! it keep their stdio, exit status and terminal, the runner refuses a peer
//! with another uid and an unknown kind, and a session's processes are gone
//! after it ends and after the server's connection drops.
//!
//! The runner here is `sc_proc::runner::serve_listener` on a thread of the test
//! process; `feldspar runner` is that function on a socket (sc-cli's tests run
//! the binary). Every test that goes through `HostCommand` points the
//! process-wide runner at the same socket, so they can run in parallel.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![allow(unsafe_code, reason = "`kill(pid, 0)` to see whether a process is there")]

use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use sc_proc::runner::{RunnerOptions, recv_frame, send_frame};
use sc_proc::{AdminProof, HostCommand, Redirect, Runner, SessionKind, Timeout};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

fn socket_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "feldspar-runner-test-{}-{name}.sock",
        std::process::id()
    ))
}

/// The runner every `HostCommand` test uses, started once.
fn shared_runner() -> PathBuf {
    static SOCKET: OnceLock<PathBuf> = OnceLock::new();
    SOCKET
        .get_or_init(|| {
            let path = socket_path("shared");
            let listener = sc_proc::runner::bind(&path).unwrap();
            std::thread::spawn(move || {
                sc_proc::runner::serve_listener(
                    listener,
                    RunnerOptions {
                        grace: Duration::from_millis(200),
                        ..RunnerOptions::default()
                    },
                )
            });
            path
        })
        .clone()
}

fn use_runner() {
    sc_proc::set_runner(Runner::Socket(shared_runner()));
}

fn admin() -> AdminProof {
    AdminProof::vouched(Some("7".into()), "the runner tests")
}

fn session(script: &str) -> HostCommand {
    let who = admin();
    let mut cmd = HostCommand::new("sh", &who, Timeout::secs(20));
    cmd.flag_value("-c", script).session(SessionKind::Agent, &who);
    cmd
}

/// Whether `pid` is gone: no such process, or a zombie waiting to be reaped.
fn gone(pid: i32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat
            .rsplit_once(") ")
            .is_some_and(|(_, rest)| rest.starts_with('Z')),
        Err(_) => {
            // Off Linux: `kill(pid, 0)` says whether it is there.
            // SAFETY: `kill` with signal 0 only checks.
            unsafe { libc::kill(pid, 0) != 0 }
        }
    }
}

fn wait_gone(pid: i32) {
    let until = Instant::now() + Duration::from_secs(5);
    while !gone(pid) {
        assert!(Instant::now() < until, "process {pid} is still running");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[tokio::test]
async fn a_session_in_the_runner_keeps_its_environment_output_and_status() {
    use_runner();
    let mut cmd = session("echo out; echo err >&2; echo \"$FELDSPAR_GIVEN\"; pwd; exit 3");
    cmd.env(sc_proc::env_name!("FELDSPAR_GIVEN"), "given")
        .cwd(std::env::temp_dir());
    let out = cmd.output().await.unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(3));
    let tmp = std::env::temp_dir().canonicalize().unwrap();
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        ["out", "given", tmp.to_str().unwrap()],
        "{stdout}"
    );
    assert_eq!(String::from_utf8_lossy(&out.stderr), "err\n");
}

#[tokio::test]
async fn a_piped_stdin_and_a_file_for_output_reach_the_runners_process() {
    use_runner();
    let path = std::env::temp_dir().join(format!("feldspar-runner-out-{}", std::process::id()));
    let file = std::fs::File::create(&path).unwrap();
    let mut cmd = session("cat");
    cmd.stdin_piped().stdout(Redirect::File(file));
    let mut child = cmd.spawn().unwrap();
    {
        use tokio::io::AsyncWriteExt;
        let mut stdin = child.take_stdin().unwrap();
        stdin.write_all(b"through the runner\n").await.unwrap();
    }
    assert!(child.wait().await.unwrap().success());
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "through the runner\n"
    );
    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn what_a_session_left_in_its_group_is_gone_once_it_has_ended() {
    use_runner();
    let out = session("sleep 300 & echo $!").output().await.unwrap();
    let pid: i32 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
    wait_gone(pid);
}

#[tokio::test]
async fn a_dropped_connection_ends_the_session_and_what_it_started() {
    use_runner();
    // `setsid` takes the second sleep out of the session's group and session:
    // the runner finds it as a descendant.
    let mut cmd = session("sleep 300 & echo $!; setsid sleep 300 & echo $!; wait");
    cmd.stdout(Redirect::Piped);
    let mut child = cmd.spawn().unwrap();
    let leader = i32::try_from(child.id().unwrap()).unwrap();
    let mut lines = BufReader::new(child.take_stdout().unwrap()).lines();
    let first: i32 = lines.next_line().await.unwrap().unwrap().parse().unwrap();
    let second: i32 = lines.next_line().await.unwrap().unwrap().parse().unwrap();
    assert!(!gone(first) && !gone(second));
    // What the server does when it stops, or its socket to the browser goes:
    // the connection closes.
    drop(child);
    for pid in [leader, first, second] {
        wait_gone(pid);
    }
}

#[tokio::test]
async fn a_timeout_stops_a_session_in_the_runner() {
    use_runner();
    let who = admin();
    let mut cmd = HostCommand::new("sleep", &who, Timeout::after(Duration::from_millis(300)));
    cmd.arg("30").session(SessionKind::UnsafeModule, &who);
    let started = Instant::now();
    assert!(cmd.output_bounded().await.unwrap().is_none());
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[cfg(feature = "pty")]
#[tokio::test]
async fn a_terminal_session_runs_on_the_terminal_it_was_given() {
    use_runner();
    let (mut pty, pts) = pty_process::open().unwrap();
    let env = [(
        sc_proc::env_name!("PATH"),
        std::env::var("PATH").unwrap_or_default(),
    )];
    let mut child = sc_proc::spawn_on_pty(
        std::path::Path::new("/bin/sh"),
        &admin(),
        // `/dev/tty` opens only for a process with a controlling terminal.
        &["-c".into(), "tty; (: </dev/tty) 2>/dev/null && echo controlling".into()],
        &std::env::temp_dir(),
        &env,
        pts,
    )
    .unwrap();
    let mut seen = Vec::new();
    let mut buf = [0u8; 1024];
    // A pty reports the far end closing as `EIO`.
    while let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(10), pty.read(&mut buf)).await {
        if n == 0 {
            break;
        }
        seen.extend_from_slice(&buf[..n]);
    }
    let seen = String::from_utf8_lossy(&seen);
    assert!(seen.contains("/dev/"), "{seen}");
    assert!(seen.contains("controlling"), "{seen}");
    assert!(child.wait().await.unwrap().success());
}

/// Talk the protocol by hand: `fds` as stdin, stdout and stderr.
fn raw_request(socket: &std::path::Path, body: serde_json::Value) -> serde_json::Value {
    let stream = UnixStream::connect(socket).unwrap();
    let null = std::fs::File::options()
        .read(true)
        .write(true)
        .open("/dev/null")
        .unwrap();
    let fd = null.as_raw_fd();
    send_frame(&stream, &body, &[fd, fd, fd]).unwrap();
    recv_frame(&stream).unwrap().unwrap().0
}

fn request_body(kind: &str) -> serde_json::Value {
    json!({
        "feldspar_runner": sc_proc::runner::PROTOCOL,
        "kind": kind,
        "program": "true",
        "env": [["PATH", "/usr/bin:/bin"]],
    })
}

#[test]
fn the_runner_refuses_a_peer_with_another_uid() {
    let path = socket_path("other-uid");
    let listener = sc_proc::runner::bind(&path).unwrap();
    std::thread::spawn(move || {
        sc_proc::runner::serve_listener(
            listener,
            RunnerOptions {
                // Not this process's: as if another account had connected.
                allowed_uid: sc_proc::runner::own_uid().wrapping_add(1),
                ..RunnerOptions::default()
            },
        )
    });
    let answer = raw_request(&path, request_body("agent"));
    let why = answer["error"].as_str().unwrap();
    assert!(why.contains("may not use this runner"), "{why}");
    assert!(answer.get("started").is_none());
    let _ = std::fs::remove_file(path);
}

#[test]
fn the_runner_refuses_an_unknown_kind_and_another_protocol() {
    let socket = shared_runner();
    let answer = raw_request(&socket, request_body("chromium"));
    assert_eq!(answer["error"], "unknown session kind `chromium`");

    let mut body = request_body("agent");
    body["feldspar_runner"] = json!(99);
    let answer = raw_request(&socket, body);
    assert!(answer["error"].as_str().unwrap().contains("protocol"), "{answer}");

    let answer = raw_request(&socket, request_body("agent"));
    assert!(answer["started"].as_u64().is_some(), "{answer}");
}

#[test]
fn the_runner_socket_is_its_owners_alone_and_replaces_a_stale_one() {
    use std::os::unix::fs::PermissionsExt;
    let path = socket_path("mode");
    drop(sc_proc::runner::bind(&path).unwrap());
    // A socket left by a runner that died is replaced, not an error.
    let _listener = sc_proc::runner::bind(&path).unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let _ = std::fs::remove_file(&path);
    // Anything else in its place is left alone.
    std::fs::write(&path, "not a socket").unwrap();
    assert!(sc_proc::runner::bind(&path).is_err());
    let _ = std::fs::remove_file(path);
}
