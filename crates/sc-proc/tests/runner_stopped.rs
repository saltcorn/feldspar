//! With `runner` naming a socket nobody listens on, a session is an error that
//! says what to do (TODO-security-monitoring SM5.4), and the process is not
//! started here instead. Its own test binary: it points the process-wide
//! runner at a dead socket.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use sc_proc::{AdminProof, HostCommand, Runner, SessionKind, Timeout};

const MESSAGE: &str = "the session runner is not running: `systemctl status feldspar-runner`";

fn stopped() {
    sc_proc::set_runner(Runner::Socket(
        std::env::temp_dir().join(format!("feldspar-no-runner-{}.sock", std::process::id())),
    ));
}

#[tokio::test]
async fn a_session_with_the_runner_stopped_fails_with_the_message() {
    stopped();
    let who = AdminProof::vouched(None, "the runner tests");
    let marker = std::env::temp_dir().join(format!("feldspar-ran-anyway-{}", std::process::id()));
    let mut cmd = HostCommand::new("touch", &who, Timeout::secs(5));
    cmd.positional(sc_proc::Operand::path(&marker))
        .session(SessionKind::Agent, &who);
    let e = cmd.output().await.unwrap_err();
    assert!(e.is_runner_unreachable(), "{e}");
    assert!(e.to_string().starts_with(MESSAGE), "{e}");
    assert!(!marker.exists(), "the command ran in-process instead");

    // What is not a session does not need the runner.
    let mut plain = HostCommand::new("true", &sc_proc::SystemTask::new("test"), Timeout::secs(5));
    plain.arg("x");
    assert!(plain.output().await.unwrap().status.success());
}

#[cfg(feature = "pty")]
#[tokio::test]
async fn a_terminal_with_the_runner_stopped_fails_with_the_message() {
    stopped();
    let (_pty, pts) = pty_process::open().unwrap();
    let e = sc_proc::spawn_on_pty(
        std::path::Path::new("/bin/sh"),
        &AdminProof::vouched(None, "the runner tests"),
        &[],
        &std::env::temp_dir(),
        &[],
        pts,
    )
    .unwrap_err();
    assert!(e.to_string().starts_with(MESSAGE), "{e}");
}
