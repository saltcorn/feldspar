//! Sessions: the processes an administrator starts that are not one command
//! with an answer: an IDE terminal, a coding agent's commands, an unsafe
//! module's script. They are the ones the session runner exists for
//! (TODO-security-monitoring SM5): with `runner` set to a socket in
//! `feldspar.toml`, they are started by `feldspar runner`, in its own cgroup,
//! and not by the server.
//!
//! Every session is a security event, `session_started` and `session_ended`,
//! wherever it runs.

use std::path::PathBuf;
use std::sync::{OnceLock, RwLock};
use std::time::Instant;

use serde_json::{Map, Value};

use crate::authority::AdminProof;

/// What a session is: the three kinds a server may ask the runner for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    /// An IDE terminal: a shell, or a coding agent's own program, on a
    /// pseudo-terminal.
    Terminal,
    /// A command a coding agent ran (`shell`, `process`).
    Agent,
    /// A script an unsafe module ran (`shell.bash`, `shell.ssh`).
    UnsafeModule,
}

impl SessionKind {
    /// The kind as the events and the runner protocol spell it.
    pub fn as_str(self) -> &'static str {
        match self {
            SessionKind::Terminal => "terminal",
            SessionKind::Agent => "agent",
            SessionKind::UnsafeModule => "unsafe_module",
        }
    }

    /// The kind `name` spells; `None` for one this build does not know.
    pub fn parse(name: &str) -> Option<SessionKind> {
        [
            SessionKind::Terminal,
            SessionKind::Agent,
            SessionKind::UnsafeModule,
        ]
        .into_iter()
        .find(|kind| kind.as_str() == name)
    }
}

/// Where sessions are started.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Runner {
    /// By the server itself, in its own cgroup: the default, and the only
    /// choice off Unix and in the Docker image (no separation).
    #[default]
    InProcess,
    /// By `feldspar runner` listening on this socket.
    Socket(PathBuf),
}

impl Runner {
    /// The `runner` setting of `feldspar.toml`: `"in-process"`, or the path of
    /// the runner's socket. A socket needs Unix.
    pub fn parse(setting: &str) -> Result<Runner, String> {
        let setting = setting.trim();
        if setting == "in-process" {
            return Ok(Runner::InProcess);
        }
        if !setting.starts_with('/') {
            return Err(format!(
                "`runner` is \"in-process\" or the absolute path of the session runner's socket, not `{setting}`"
            ));
        }
        if !cfg!(unix) {
            return Err(
                "`runner` names a socket, but the session runner needs Unix: set `runner = \"in-process\"`"
                    .to_owned(),
            );
        }
        Ok(Runner::Socket(PathBuf::from(setting)))
    }
}

fn runner_slot() -> &'static RwLock<Runner> {
    static RUNNER: OnceLock<RwLock<Runner>> = OnceLock::new();
    RUNNER.get_or_init(|| RwLock::new(Runner::InProcess))
}

/// Make `runner` where this process starts its sessions. `feldspar serve`
/// calls it once, from `feldspar.toml`, before it serves.
pub fn set_runner(runner: Runner) {
    *runner_slot().write().unwrap_or_else(|p| p.into_inner()) = runner;
}

/// Where this process starts its sessions.
pub fn runner() -> Runner {
    runner_slot()
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
}

/// What a session carries into its events: the kind, the administrator's
/// pseudonym and the application, all known when it is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionInfo {
    pub(crate) kind: SessionKind,
    /// The administrator, as a pseudonym (`h:…`); `None` without a key, or for
    /// a proof that names nobody.
    pub(crate) admin: Option<String>,
    /// The application's subdomain, when the session was asked for inside a
    /// request to one.
    pub(crate) app: Option<String>,
}

impl SessionInfo {
    /// The session `kind` asked for on `who`'s authority, in the request being
    /// served now.
    pub(crate) fn new(kind: SessionKind, who: &AdminProof) -> SessionInfo {
        SessionInfo {
            kind,
            admin: who
                .user()
                .and_then(|id| sc_events::pseudonym(&sc_events::Subject::User(id))),
            app: sc_events::request_app(),
        }
    }

    fn fields(&self, pid: Option<u32>) -> Map<String, Value> {
        let mut fields = Map::new();
        fields.insert("kind".into(), Value::from(self.kind.as_str()));
        if let Some(admin) = &self.admin {
            fields.insert("account".into(), Value::from(admin.as_str()));
        }
        if let Some(app) = &self.app {
            fields.insert("app".into(), Value::from(app.as_str()));
        }
        if let Some(pid) = pid {
            fields.insert("pid".into(), Value::from(pid));
        }
        fields
    }

    /// Write `session_started`, by whichever process started it: `runner` says
    /// which ("in-process" or "runner").
    pub(crate) fn started(&self, pid: Option<u32>, runner: &str) {
        let mut fields = self.fields(pid);
        fields.insert("runner".into(), Value::from(runner));
        // Not limited: one per session, and each is wanted.
        sc_events::emit_unlimited("session_started", fields);
    }

    /// Write `session_ended`: how long it ran and how it ended.
    pub(crate) fn ended(&self, pid: Option<u32>, runner: &str, since: Instant, how: &str) {
        let mut fields = self.fields(pid);
        fields.insert("runner".into(), Value::from(runner));
        fields.insert(
            "duration_ms".into(),
            Value::from(u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)),
        );
        fields.insert("ended".into(), Value::from(how));
        sc_events::emit_unlimited("session_ended", fields);
    }
}

/// A session running in this process, which writes its `session_ended` once:
/// when it is seen to exit, or when it is dropped.
#[derive(Debug)]
pub(crate) struct InProcessSession {
    info: SessionInfo,
    pid: Option<u32>,
    since: Instant,
    ended: Option<String>,
}

impl InProcessSession {
    pub(crate) fn start(info: SessionInfo, pid: Option<u32>) -> InProcessSession {
        info.started(pid, "in-process");
        InProcessSession {
            info,
            pid,
            since: Instant::now(),
            ended: None,
        }
    }

    /// Record how it ended, for the event its drop writes. The first wins.
    pub(crate) fn ended(&mut self, how: impl Into<String>) {
        if self.ended.is_none() {
            self.ended = Some(how.into());
        }
    }
}

impl Drop for InProcessSession {
    fn drop(&mut self) {
        let how = self.ended.take().unwrap_or_else(|| "stopped".to_owned());
        self.info.ended(self.pid, "in-process", self.since, &how);
    }
}

/// How an exit status reads in `session_ended`'s `ended`.
pub(crate) fn describe_exit(status: std::process::ExitStatus) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return format!("signal {signal}");
        }
    }
    match status.code() {
        Some(code) => format!("exit {code}"),
        None => "exited".to_owned(),
    }
}

/// End the session `leader` leads, and everything it started: `SIGHUP` to its
/// group, its session and its descendants (what closing a terminal sends),
/// then, after `grace`, `SIGKILL` to whatever is left.
///
/// "Everything it started" is not its process group: a shell with job control
/// puts each job in a group of its own, and a program can `setsid` a child
/// (Node's `detached: true` does). The walk in [`session_members`] finds both.
#[cfg(unix)]
pub fn end_session(leader: i32, grace: std::time::Duration) {
    let first = session_members(leader);
    signal_all(leader, &first, libc::SIGHUP);
    std::thread::sleep(grace);
    let mut last = session_members(leader);
    last.extend(first);
    signal_all(leader, &last, libc::SIGKILL);
}

/// Send `signal` to the leader's group and to each of `pids`.
#[cfg(unix)]
pub fn signal_all(leader: i32, pids: &[i32], signal: i32) {
    if leader <= 0 {
        return;
    }
    // SAFETY: `killpg` and `kill` take plain integers and touch no memory.
    unsafe {
        libc::killpg(leader, signal);
        for &pid in pids {
            if pid > 0 {
                libc::kill(pid, signal);
            }
        }
    }
}

/// The processes in the session `leader` leads, and its descendants wherever
/// they moved to.
///
/// Read from `/proc`, which is Linux's. Elsewhere this is empty and the
/// leader's process group is all that is signalled.
#[cfg(target_os = "linux")]
pub fn session_members(leader: i32) -> Vec<i32> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    // pid → (parent, session), for every process this user can read.
    let table: Vec<(i32, i32, i32)> = entries
        .flatten()
        .filter_map(|entry| {
            let pid: i32 = entry.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(entry.path().join("stat")).ok()?;
            let (parent, session) = parse_stat(&stat)?;
            Some((pid, parent, session))
        })
        .collect();
    let mut found: Vec<i32> = table
        .iter()
        .filter(|(pid, _, session)| *session == leader && *pid != leader)
        .map(|(pid, _, _)| *pid)
        .collect();
    // The walk keeps its own visited set rather than consulting `found`: a
    // session member is already in `found`, and its children (which may have
    // left the session) must still be walked.
    let mut visited = vec![leader];
    let mut frontier = vec![leader];
    while let Some(parent) = frontier.pop() {
        for (pid, ppid, _) in &table {
            if *ppid == parent && !visited.contains(pid) {
                visited.push(*pid);
                frontier.push(*pid);
                if !found.contains(pid) {
                    found.push(*pid);
                }
            }
        }
    }
    found
}

/// [`session_members`] off Linux: nothing beyond the leader's group.
#[cfg(all(unix, not(target_os = "linux")))]
pub fn session_members(_leader: i32) -> Vec<i32> {
    Vec::new()
}

/// The parent and session ids out of a `/proc/<pid>/stat` line.
///
/// The command name is in parentheses and may itself contain spaces and
/// parentheses, so the fields are counted from the **last** `)`: state,
/// parent, process group, session.
pub fn parse_stat(stat: &str) -> Option<(i32, i32)> {
    let mut fields = stat.get(stat.rfind(')')? + 1..)?.split_whitespace();
    let _state = fields.next()?;
    let parent = fields.next()?.parse().ok()?;
    let _group = fields.next()?;
    let session = fields.next()?.parse().ok()?;
    Some((parent, session))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session started here writes `session_started` and `session_ended`,
    /// naming the administrator only by pseudonym.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_in_process_session_is_recorded_from_start_to_end() {
        let _log = sc_log::capture::guard(sc_log::Verbosity::Error);
        sc_events::set_pseudonym_key(b"the session tests".to_vec());
        let who = crate::AdminProof::vouched(Some("42".into()), "the session tests");
        let mut cmd = crate::HostCommand::new("sh", &who, crate::Timeout::secs(10));
        cmd.flag_value("-c", "exit 5").session(SessionKind::Agent, &who);
        let out = cmd.output().await.unwrap();
        assert_eq!(out.status.code(), Some(5));
        let events: Vec<serde_json::Value> = sc_log::capture::take()
            .iter()
            .filter_map(|l| serde_json::from_str(l).ok())
            .filter(|e: &serde_json::Value| e["type"].as_str().is_some_and(|t| t.starts_with("session_")))
            .collect();
        assert_eq!(events.len(), 2, "{events:?}");
        let (started, ended) = (&events[0], &events[1]);
        assert_eq!(started["type"], "session_started");
        assert_eq!(started["kind"], "agent");
        assert_eq!(started["runner"], "in-process");
        let account = started["account"].as_str().unwrap();
        assert_ne!(account, "42", "the account is a pseudonym");
        assert_eq!(ended["type"], "session_ended");
        assert_eq!(ended["account"], account);
        assert_eq!(ended["pid"], started["pid"]);
        assert_eq!(ended["ended"], "exit 5");
        assert!(ended["duration_ms"].as_u64().is_some());
    }

    #[test]
    fn the_runner_setting_reads_in_process_or_an_absolute_socket() {
        assert_eq!(Runner::parse("in-process"), Ok(Runner::InProcess));
        assert!(Runner::parse("runner.sock").is_err());
        #[cfg(unix)]
        assert_eq!(
            Runner::parse("/run/feldspar/runner.sock"),
            Ok(Runner::Socket("/run/feldspar/runner.sock".into()))
        );
        #[cfg(not(unix))]
        assert!(
            Runner::parse("/run/feldspar/runner.sock")
                .unwrap_err()
                .contains("needs Unix")
        );
    }

    #[test]
    fn a_kind_reads_back_as_itself_and_an_unknown_one_is_none() {
        for kind in [
            SessionKind::Terminal,
            SessionKind::Agent,
            SessionKind::UnsafeModule,
        ] {
            assert_eq!(SessionKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(SessionKind::parse("chromium"), None);
    }

    #[test]
    fn a_stat_line_is_read_from_its_last_parenthesis() {
        let stat = "4242 (a (weird) name) S 4100 4242 4100 34816 4242 4194304";
        assert_eq!(parse_stat(stat), Some((4100, 4100)));
    }
}
