//! `feldspar runner --socket PATH`: the session runner (TODO-security-monitoring
//! SM5).
//!
//! A small process beside the server, run by the `feldspar-runner` service
//! `feldspar setup` installs, that starts the sessions an administrator
//! controls directly — IDE terminals, the coding agent's commands, unsafe
//! modules' scripts — so that they live in the runner's cgroup, with its
//! memory and task limits, rather than the server's. Nothing else moves: the
//! server keeps the terminal, the pipes and everything about the request; the
//! runner is handed descriptors, starts the program on them, and reports its
//! exit. See `sc_proc::runner` for the protocol.

use std::path::PathBuf;

use sc_error::{Error, Result};

/// Parse the arguments and serve until killed.
pub fn run(args: &[String]) -> Result<()> {
    let socket = socket_of(args)?;
    #[cfg(unix)]
    {
        sc_proc::runner::serve(&socket, sc_proc::runner::RunnerOptions::default())
            .map_err(|e| Error::config(format!("the session runner on {}: {e}", socket.display())))
    }
    #[cfg(not(unix))]
    {
        let _ = socket;
        Err(Error::config(
            "the session runner needs Unix: leave `runner` out of feldspar.toml and sessions run in the server",
        ))
    }
}

fn socket_of(args: &[String]) -> Result<PathBuf> {
    match args {
        [flag, path] if flag == "--socket" => {
            let path = PathBuf::from(path);
            if path.is_absolute() {
                Ok(path)
            } else {
                Err(Error::config(format!(
                    "feldspar runner --socket needs an absolute path, not `{}`",
                    path.display()
                )))
            }
        }
        [help] if help == "--help" || help == "-h" => Err(Error::config(USAGE)),
        _ => Err(Error::config(USAGE)),
    }
}

const USAGE: &str =
    "usage: feldspar runner --socket PATH (the socket `runner` in feldspar.toml names)";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_socket_is_an_absolute_path() {
        let ok = socket_of(&["--socket".into(), "/run/feldspar/runner.sock".into()]).unwrap();
        assert_eq!(ok, PathBuf::from("/run/feldspar/runner.sock"));
        assert!(socket_of(&["--socket".into(), "runner.sock".into()]).is_err());
        assert!(socket_of(&[]).unwrap_err().to_string().contains("--socket"));
    }
}
