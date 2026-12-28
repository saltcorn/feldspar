//! `feldspar runner --socket PATH`, the **real binary**
//! (TODO-security-monitoring SM5): it binds the socket as its owner's alone,
//! starts a session on the descriptors it is handed, says when it exited, and
//! ends what the session left when the connection closes.
#![cfg(unix)]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixture: starts the binary under test directly"
)]

use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use sc_proc::runner::{PROTOCOL, recv_frame, send_frame};
use serde_json::json;

struct Runner {
    child: Child,
    socket: std::path::PathBuf,
}

impl Drop for Runner {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.socket);
    }
}

fn start(name: &str) -> Runner {
    let socket = std::env::temp_dir().join(format!(
        "feldspar-cli-runner-{}-{name}.sock",
        std::process::id()
    ));
    let child = Command::new(env!("CARGO_BIN_EXE_feldspar"))
        .args(["runner", "--socket"])
        .arg(&socket)
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while UnixStream::connect(&socket).is_err() {
        assert!(Instant::now() < until, "the runner never listened");
        std::thread::sleep(Duration::from_millis(20));
    }
    Runner { child, socket }
}

#[test]
fn the_runner_binary_starts_a_session_and_reports_its_exit() {
    let runner = start("exit");
    let mode = std::fs::metadata(&runner.socket).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600, "the socket is its owner's alone");

    let (mut read, write) = std::io::pipe().unwrap();
    let null = std::fs::File::open("/dev/null").unwrap();
    let stream = UnixStream::connect(&runner.socket).unwrap();
    send_frame(
        &stream,
        &json!({
            "feldspar_runner": PROTOCOL,
            "kind": "agent",
            "program": "sh",
            "args": ["-c", "echo from the runner; exit 4"],
            "env": [["PATH", "/usr/bin:/bin"]],
        }),
        &[null.as_raw_fd(), write.as_raw_fd(), write.as_raw_fd()],
    )
    .unwrap();
    drop(write);
    let (started, _) = recv_frame(&stream).unwrap().unwrap();
    assert!(started["started"].as_i64().unwrap() > 0, "{started}");
    let mut out = String::new();
    read.read_to_string(&mut out).unwrap();
    assert_eq!(out, "from the runner\n");
    let (exited, _) = recv_frame(&stream).unwrap().unwrap();
    let raw = i32::try_from(exited["exited"].as_i64().unwrap()).unwrap();
    assert!(libc::WIFEXITED(raw) && libc::WEXITSTATUS(raw) == 4, "{exited}");
}

#[test]
fn the_runner_binary_ends_a_session_whose_connection_closed() {
    let runner = start("closed");
    let (mut read, write) = std::io::pipe().unwrap();
    let null = std::fs::File::open("/dev/null").unwrap();
    let stream = UnixStream::connect(&runner.socket).unwrap();
    send_frame(
        &stream,
        &json!({
            "feldspar_runner": PROTOCOL,
            "kind": "terminal",
            "program": "sh",
            "args": ["-c", "sleep 300 & echo $!; wait"],
            "env": [["PATH", "/usr/bin:/bin"]],
        }),
        &[null.as_raw_fd(), write.as_raw_fd(), null.as_raw_fd()],
    )
    .unwrap();
    drop(write);
    let (started, _) = recv_frame(&stream).unwrap().unwrap();
    let leader = i32::try_from(started["started"].as_i64().unwrap()).unwrap();
    let mut line = [0u8; 16];
    let n = read.read(&mut line).unwrap();
    let sleeper: i32 = String::from_utf8_lossy(&line[..n]).trim().parse().unwrap();
    drop(stream);
    let until = Instant::now() + Duration::from_secs(5);
    for pid in [leader, sleeper] {
        // SAFETY: signal 0 only asks whether the process is there.
        #[allow(unsafe_code, reason = "`kill(pid, 0)` to see whether a process is there")]
        while unsafe { libc::kill(pid, 0) } == 0 && !zombie(pid) {
            assert!(Instant::now() < until, "process {pid} outlived its session");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn zombie(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| s.rsplit_once(") ").map(|(_, rest)| rest.starts_with('Z')))
        .unwrap_or(false)
}

#[test]
fn the_runner_binary_wants_an_absolute_socket() {
    let out = Command::new(env!("CARGO_BIN_EXE_feldspar"))
        .args(["runner", "--socket", "runner.sock"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("absolute path"));
}
