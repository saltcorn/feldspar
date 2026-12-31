//! The feldspar binary: serve and management commands (layer 10).
//!
//! The entry point runs on the **tokio** runtime (the workspace-wide runtime
//! decision), since the server it launches is async top to bottom. It exposes
//! the `serve` command, which connects the primary database, initialises the
//! [`Catalog`](sc_catalog::Catalog), and starts the HTTP server with the admin
//! API mounted. The database connection is configured by [`DbConfig`](sc_cli::DbConfig) — flags,
//! the environment, or the environment selected with `--environment` out of the
//! `feldspar.toml` configuration file; the remaining flags configure the HTTP
//! server itself ([`ServerConfig`](sc_server::ServerConfig)). The reusable boot logic lives in the crate
//! library ([`sc_cli`]); each subcommand is a module of [`commands`].

mod commands;
mod help;

use std::process::ExitCode;

use commands::agent::{agent_command, build_agent_command};
use commands::api::{api_command, build_app_command};
use commands::api_token::api_token_command;
use commands::app::{app_command, route_command};
use commands::auth::auth_command;
use commands::backup::{backup_command, restore_command};
use commands::check::check_command;
use commands::cmdstan::cmdstan_command;
use commands::config::{get_cfg_command, send_email_command, set_cfg_command};
use commands::demo::demo_command;
use commands::i18n::i18n_command;
use commands::llm::llm_command;
use commands::mcp_token::mcp_token_command;
use commands::migrate::migrate_command;
use commands::module::module_command;
use commands::python::python_command;
use commands::registry::registry_command;
use commands::report::report_command;
use commands::serve::serve_command;
use commands::sync::sync_command;
use commands::trigger::trigger_command;
use commands::users::{
    add_user_command, delete_user_command, modify_user_command, role_command, user_command,
};
use sc_error::Result;

/// The stack each tokio worker thread gets: 8 MiB rather than tokio's 2 MiB.
///
/// A trigger cascade nests on the stack of the task that started it, and the
/// cascade bound (`sc_action::MAX_DEPTH`, 10) lets a trigger that starts an
/// agent whose tool runs that trigger again nest ten agent runs deep before it
/// is refused. That loop is the deepest nesting there is, and in a debug build
/// it needs more than 2 MiB. Overflowing aborts the whole process, so the
/// margin is kept generous. Only the pages a thread touches are committed, so
/// the cost is address space.
const WORKER_STACK_BYTES: usize = 8 * 1024 * 1024;

fn main() -> ExitCode {
    // The PDF worker child (TODO-pdf §9) runs before anything else starts: no
    // runtime, no threads, no panic hook that writes to a log. Its address
    // space is limited (`RLIMIT_AS`), and every thread's stack and every
    // allocator arena counts against that.
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some(sc_pdf::SUBCOMMAND) {
        let rest: Vec<String> = args.collect();
        return ExitCode::from(u8::try_from(sc_pdf::worker_main(&rest)).unwrap_or(1));
    }
    // Every panic is one line in the log, saying where (TODO-type-hardening
    // H5.2): a request's is answered with a 500 and a background loop's is
    // restarted, and this is what says that it happened.
    sc_log::install_panic_hook();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(WORKER_STACK_BYTES)
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("error: could not start the async runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    let code = runtime.block_on(async {
        let code = main_async().await;
        // A hint a command published after its commit (a session ended, a
        // setting written) goes out before the process does (TODO-bus B0.5).
        if !sc_bus::flush(std::time::Duration::from_secs(2)).await {
            eprintln!(
                "feldspar: a message to running servers was not sent in time; \
                 they pick the change up at their next re-read"
            );
        }
        code
    });
    // The security events a command raised (a user made an administrator, a
    // module installed) are written by a thread of their own: give it a moment
    // to finish before the process goes.
    sc_events::flush(std::time::Duration::from_secs(2));
    code
}

async fn main_async() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // The **chain**, not just the outermost context: every boot step
            // wraps its failure in a sentence saying what it was doing, and
            // printing only that one ("ensuring the triggers table exists")
            // throws away the sentence that says what actually went wrong.
            eprintln!("error: {}", sc_error::format_chain(&e));
            ExitCode::FAILURE
        }
    }
}

/// The help `args` ask for, if they do: `--help`, `-h` or `help [COMMAND]`, or
/// `--help` anywhere after a command. `setup` answers its own.
fn help_asked(args: &[String]) -> Option<String> {
    let (command, rest) = args.split_first()?;
    match command.as_str() {
        "--help" | "-h" => Some(help::usage()),
        "help" => Some(
            rest.first()
                .and_then(|name| help::command_help(name))
                .unwrap_or_else(help::usage),
        ),
        "setup" => None,
        name => (rest.first().is_some_and(|arg| arg == "-h")
            || rest.iter().any(|arg| arg == "--help"))
        .then(|| help::command_help(name))
        .flatten(),
    }
}

/// Dispatch a subcommand.
async fn run(args: &[String]) -> Result<()> {
    if let Some(text) = help_asked(args) {
        println!("{}", text.trim_end());
        return Ok(());
    }
    match args.first().map(String::as_str) {
        Some("serve") => serve_command(&args[1..]).await,
        Some("build-app") => build_app_command(&args[1..]).await,
        Some("api") => api_command(&args[1..]).await,
        Some("get-cfg") => get_cfg_command(&args[1..]).await,
        Some("migrate") => migrate_command(&args[1..]).await,
        Some("set-cfg") => set_cfg_command(&args[1..]).await,
        Some("auth") => auth_command(&args[1..]).await,
        Some("mcp-token") => mcp_token_command(&args[1..]).await,
        Some("api-token") => api_token_command(&args[1..]).await,
        Some("build-agent") => build_agent_command(&args[1..]).await,
        Some("add-user") => add_user_command(&args[1..]).await,
        Some("modify-user") => modify_user_command(&args[1..]).await,
        Some("delete-user") => delete_user_command(&args[1..]).await,
        Some("user") => user_command(&args[1..]).await,
        Some("role") => role_command(&args[1..]).await,
        Some("backup") => backup_command(&args[1..]).await,
        Some("restore") => restore_command(&args[1..]).await,
        Some("registry") => registry_command(&args[1..]).await,
        Some("report") => report_command(&args[1..]).await,
        Some("sync") => sync_command(&args[1..]).await,
        Some("app") => app_command(&args[1..]).await,
        Some("route") => route_command(&args[1..]).await,
        Some("check") => check_command(&args[1..]).await,
        Some("module") => module_command(&args[1..]).await,
        Some("send-email") => send_email_command(&args[1..]).await,
        Some("agent") => agent_command(&args[1..]).await,
        Some("i18n") => i18n_command(&args[1..]).await,
        Some("llm") => llm_command(&args[1..]).await,
        Some("cmdstan" | "stan") => cmdstan_command(&args[1..]).await,
        Some("python") => python_command(&args[1..]).await,
        Some("demo") => demo_command(&args[1..]).await,
        Some("trigger") => trigger_command(&args[1..]).await,
        // The profile is the file the binary was built with, so the one a
        // container is run under always matches the image it runs.
        // The build's version, commit and build time — the System tab's line.
        // `--json`: the same as data, and the schema it brings (SM4.5), as a
        // release tree's RELEASE.json has it.
        Some("version") if args.get(1).map(String::as_str) == Some("--json") => {
            println!("{}", sc_cli::release::version_json());
            Ok(())
        }
        Some("--version" | "-V" | "version") => {
            println!("{}", sc_server::version_line());
            Ok(())
        }
        Some("seccomp-profile") => {
            print!("{}", sc_cli::SECCOMP_PROFILE);
            Ok(())
        }
        // Synchronous: it runs package managers and writes files, and touches
        // no database.
        Some("setup") => sc_cli::setup::run_setup(&args[1..]),
        // Synchronous too: a thread per session, no database, no runtime.
        Some("runner") => sc_cli::runner::run(&args[1..]),
        Some(other) => Err(sc_error::Error::config(format!(
            "unknown command `{other}`; `feldspar --help` lists them"
        ))),
        None => {
            eprint!("{}", help::usage());
            Ok(())
        }
    }
}
