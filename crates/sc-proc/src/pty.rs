//! The IDE terminal's program on a pseudo-terminal (`pty` feature): the one
//! spawn that is not a pipe, and an administrator's alone.

use std::ffi::OsString;
use std::path::Path;

use crate::authority::{AdminProof, SpawnAuthority};
use crate::command::{Child, Inner, ProcError};
use crate::session::{InProcessSession, SessionInfo, SessionKind};
use crate::words::{EnvName, Program, Timeout};

/// Start `program` with `args` in `dir` on the terminal `pts`, with exactly
/// `env` — not even [`BASE_ENV`](crate::BASE_ENV): the terminal says what an
/// interactive session gets. The program leads a new session with `pts` as
/// its controlling terminal; ending it, and what it started, is the caller's
/// (it outlives no socket: its group is killed on drop as well).
///
/// A [terminal session](SessionKind::Terminal): started by the session runner
/// when one is configured ([`set_runner`](crate::set_runner)), which is given
/// `pts` and nothing else; the master stays with the caller.
///
/// `args` is configured as a whole by the server (the coding agent's flags),
/// as [`HostCommand::configured_args`](crate::HostCommand::configured_args) is.
pub fn spawn_on_pty(
    program: &Path,
    who: &AdminProof,
    args: &[OsString],
    dir: &Path,
    env: &[(EnvName, String)],
    pts: pty_process::Pts,
) -> Result<Child, ProcError> {
    let label = Program::path(program).to_string();
    sc_log::log_verbose!(
        "spawn `{label}` on a terminal in {} on {}, {}",
        dir.display(),
        who.audit(),
        Timeout::unbounded("an IDE terminal lives as long as its socket")
    );
    let info = SessionInfo::new(SessionKind::Terminal, who);
    #[cfg(unix)]
    if let crate::session::Runner::Socket(socket) = crate::session::runner() {
        use std::os::fd::AsFd;
        let fd = pts.as_fd().try_clone_to_owned().map_err(|source| ProcError::Spawn {
            program: label.clone(),
            source,
        })?;
        // The runner gets the terminal; this process keeps no copy of it, so
        // reading the master ends once the session lets go.
        drop(pts);
        let request = crate::runner::Request {
            info,
            program: program.as_os_str().to_owned(),
            args: args.to_vec(),
            env: env
                .iter()
                .map(|(k, v)| (k.as_str().into(), v.into()))
                .collect(),
            cwd: Some(dir.to_owned()),
            audit: who.audit(),
            pty: true,
            fds: vec![fd],
        };
        let remote = crate::runner::request(&socket, request)
            .map_err(|e| crate::command::runner_error(e, &label, &socket))?;
        return Ok(Child::on_terminal(Inner::Remote(remote), label, None));
    }
    #[allow(
        clippy::disallowed_methods,
        reason = "sc-proc is the one place a process is started; this is the terminal's"
    )]
    let command = pty_process::Command::new(program);
    let child = command
        .args(args)
        .current_dir(dir)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k.as_str(), v)))
        .kill_on_drop(true)
        .spawn(pts)
        .map_err(|e| ProcError::Spawn {
            program: label.clone(),
            source: std::io::Error::other(e.to_string()),
        })?;
    let session = InProcessSession::start(info, child.id());
    Ok(Child::on_terminal(Inner::Local(child), label, Some(session)))
}
