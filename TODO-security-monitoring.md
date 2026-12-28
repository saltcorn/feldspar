# Saltcorn Feldspar — Security monitoring, containment and verifiable releases (milestones SM0–SM9)

Work items from the recommendations the BoxKeeper project wrote on 28 December 2026
(`~/FELDSPAR-RECOMMENDATIONS.md`, from its design document `~/boxkeeper/docs/boxkeeper_design_document.md`
§9.4–§9.6 and its 0.2.1 test round). BoxKeeper is an agent on the server that watches, hardens
and upgrades what runs there. Its findings for feldspar-hosted are in that repository's
`TODO-security.md`; this file also takes over the parts of those findings that Feldspar can solve
for every installation (Part I §1). The recommendations were checked against the code at
`a70d9026`; the paths below were confirmed there.

Part I is the design and the decisions taken. Part II is the plan: each milestone is prefixed
**SM** and its tasks are numbered SM1.1, SM1.2, …. Work through them in this order: SM0–SM4 are small and
useful without BoxKeeper, SM5 (the runner) next, then SM6 (telemetry) in its stages with SM7
alongside. SM8 can be picked up at any point. Later milestones say what they need.

**Compatibility rule for every item:** Feldspar is in production. Nothing here changes how an
existing app behaves, its wire format or its stored data unless the task says so and says how
the change is introduced (changelog entry, a setting, a release of logging before enforcing).
Changes the bootstrap cannot make go through `crates/sc-migrate`.

Legend: `[ ]` todo · `[~]` in progress · `[x]` done.

---

# Part I — Design

## 1. What belongs in Feldspar and what in feldspar-hosted

Many Feldspar installations are a single server set up with `feldspar setup --server` (systemd
or OpenRC), or the Docker image, with no feldspar-hosted. A secure installation must be possible
without feldspar-hosted, so the rule is:

1. **Feldspar by default.** Anything a single-server operator needs to see, stop or recover from
   an attack is built in Feldspar, even when feldspar-hosted asked for it first.
2. **feldspar-hosted only for what exists only there:** the firewall rules it writes, nginx's
   `stream` block, network namespaces, the shared PostgreSQL server, hostd, worker nodes, its own
   update path, upgrades across many instances.
3. **feldspar-hosted for protection *against* an instance's own administrators.** Feldspar runs
   with its administrators' authority: a tenant admin can run code, open a terminal and connect
   to the database as the instance's role. A limit enforced inside Feldspar protects an app from
   its *users*; a limit that must hold against the *tenant* (shared Postgres, outbound traffic,
   quarantine) is enforced outside the instance, by feldspar-hosted.
4. **feldspar-hosted switches Feldspar's features on and wires them up** (trusted proxies, the
   PROXY protocol, the runner unit, signature checks) rather than reimplementing them.
5. **Stable interfaces for monitoring.** Events, commands and unit names that BoxKeeper (or any
   other monitor) relies on are documented as stable, versioned and tested, not left as
   incidental log text.

What this moves into Feldspar from the feldspar-hosted findings:

| feldspar-hosted finding | Feldspar's part (here) | feldspar-hosted's part (there) |
|---|---|---|
| Backups the host can delete (its #4) | Scheduled backups that never delete off-host copies; last off-host success in health and the security check (SM8.4–SM8.6) | restic append-only for the host backup; pruning from another machine |
| 2FA for admins of main (its #12) | A security self-check that warns about admins without a second factor, among others (SM8.1) | `setup-host.sh` turns the role requirement on for main |
| Changed backup destinations (its #12) | Changing a scheduled backup's destination needs a fresh login and emails every admin (SM8.7) | The same for the customer settings in main's `user_settings` |
| Outbound traffic (its #6) | Count outbound requests from code, webhooks and email per app (SM6.9) | Count and limit everything per `fs-*` interface |
| Quarantine, watchdog (its #5) | A frozen `feldspar.service` survives `WatchdogSec` (SM7.8); app-level switches (SM7) | The namespace-level hold |
| Staged upgrades (its #8) | A relocatable install prefix and `RELEASE.json` (SM4.2, SM4.7) | Rings, side-by-side units, rehearsals on copies |
| Health per instance (its #12) | `/health/ready` and a loopback/Unix health endpoint (SM8.2, SM8.3) | Its probes use them |
| Terminals in their own cgroup (its #11) | The runner service and protocol (SM5) | A per-instance runner unit in the instance's namespace and slice |
| Real client address (its #10) | `trusted_proxies` key and the PROXY protocol (SM3) | nginx `proxy_protocol on`, per-instance trusted address |

## 2. Decisions taken

These settle the recommendations' "Decisions needed" for Feldspar. Each is revisable; a task
that depends on one names it.

- **D1. Separate cgroup by a helper service, `feldspar-runner`** (recommendation option A). Not
  called `feldspar-worker`: feldspar-hosted already uses "worker" for worker nodes. No
  `Delegate=yes` (conflicts with `ProtectControlGroups=true`) and no transient units (needs a
  polkit rule a hijacked server could use as well).

  **Scope: the runner is a remote `fork`/`exec` and nothing more.** It is the same `feldspar`
  binary in a `runner` mode, a few hundred lines. The server sends it a spawn request (session
  kind, program and arguments, working directory, environment, pty or pipes, limits); the runner
  starts the process in its own cgroup, passes the pty master or the stdio pipes back over the
  socket (`SCM_RIGHTS`), and reports the exit status. Everything else stays in the server:
  - the terminal's WebSocket protocol, flow control and file watching (`sc-server/src/terminal.rs`);
  - the agent loop, its LLM calls and every tool but the spawn itself; the `shell` tool's
    timeout, output truncation and process-group kill (`sc-agent-builtins/src/coding/shell.rs`)
    and named processes (`coding/process.rs`) keep working on the returned fds and pid;
  - unsafe modules: the module worker (its V8 isolate, permissions, the `ALLOW_UNSAFE_MODULES`
    checks) stays in the server; only the `bash` child of `run_bash_script` moves;
  - app builds (npm, `node`), the language server, git, Python, CmdStan and Chromium stay spawned
    by the server as today.

  The runner holds no database connection, no catalog, no configuration beyond its socket path
  and limits, and makes no decisions: authorisation (`AdminProof`, the grants) is checked in the
  server before the request is sent. The session kind (`terminal`, `agent_shell`,
  `agent_process`, `module_script`) labels the cgroup and the log; it is not a security boundary,
  because the program is arbitrary anyway.

  **Platforms.** The runner is a Linux service feature. Everywhere else (macOS development
  builds, Docker, `feldspar serve` outside a service) the default stays `runner = "in-process"`,
  i.e. today's behaviour; nothing that runs today stops running. Only `feldspar setup --server`
  on Linux (systemd or OpenRC) writes a runner configuration.
- **D2. No silent fallback.** Where the runner is configured and not running, terminals and
  agents say so and refuse. Running sessions inside the server is an explicit setting
  (`runner = "in-process"`), the default only for `feldspar serve` outside a service (development)
  and for the Docker image, where it is documented as giving no separation.
- **D3. Security events are JSON lines on stderr first** (so in the journal for systemd, in the
  container log for Docker), with a marker and schema version. OTLP logs over a local Unix
  socket come later (SM6.8) and carry the same schema. Telemetry is off by default; the security
  log of SM1 is on by default, because it contains no more than today's logs except addresses.
- **D4. The request log (`access_log`) is on for installations created by `feldspar setup` from
  this release, and off for upgraded ones** until an admin switches it on: an upgrade must not
  start recording visitors' addresses unannounced. Retention is the journal's; OPERATIONS.md
  documents how to set it (`SystemMaxUse` / `MaxRetentionSec`), suggesting 14 days.
- **D5. Database error text.** The response *shape* (status, JSON keys) stays; only the message
  changes for `Audience::App`. A per-app setting `detailed_database_errors` (default off) restores
  the old text for one or two releases, and is listed in the changelog as going away.
- **D6. Releases are signed with plain Ed25519, as BoxKeeper signs its own** (its design §13.4.2):
  a signed manifest carries each file's SHA-256, verified by `openssl pkeyutl -verify -pubin
  -rawin` (OpenSSL 3), which Debian 12+ has already. Not minisign: it would be an extra package on
  every host before the first install. Two public keys are embedded (current and standby) so the
  key can be replaced. The private key lives on a release machine, never on the download server
  or in CI.
- **D7. Pseudonyms for people** are HMAC-SHA-256 of the user's id (or of the typed email, for a
  failed login) with a random per-installation key stored in the database
  (`_fd_config`, never exported in a backup without the admin asking). `feldspar user find
  PSEUDONYM` maps one back for an admin.
- **D8. Access records: an option, off by default** (decided 2026-12-28). Feldspar can store
  which user saw which row, for the operator, for BoxKeeper and as an ordinary feature: an admin,
  or an app's own administrators, can see who has seen a row and what a user has seen. It is off
  until an admin turns it on for a table, and an upgrade never turns it on. SM10 builds it;
  `report access` (SM7.6) is part of SM10.
- Whether feldspar-hosted instances send telemetry, and to whom: not until single servers
  work (feldspar-hosted's TODO).

## 3. The security event schema

One JSON object per line, on stderr, written through one function (`sc_log::security_event` or a
new small crate if `sc-log` is the wrong home), never through the ordinary `tracing` formatter, so
the verbosity cannot switch it off:

```json
{"feldspar_event":1,"type":"login_failed","time":"2026-12-28T10:15:02.120Z","client":"203.0.113.7","app":"shop","route":"/api/login","status":401,"account":"h:5b1e…","request_id":"…"}
```

- `feldspar_event` is the schema version; a field is never renamed or retyped within a version.
  The schema is documented in `docs/SECURITY_EVENTS.md`, which BoxKeeper reads, with a test that
  every event type the code can emit is listed there.
- `client` is what `sc_ratelimit::client_ip()` (`crates/sc-ratelimit/src/lib.rs:433`) returns:
  the address the throttle uses, through trusted proxies and the PROXY protocol.
- `route` is the matched pattern (`/api/orders/{id}`); for no match, the path without its query,
  cut to 200 bytes, so scanners can be recognised.
- `account` is the pseudonym of D7, prefixed `h:`. Never the email: people type passwords into it.
- **Never** a password, token, cookie, query string, body, row value, SQL text or bound value.
- Repeated identical lines are limited (per type and client, e.g. 10 a second) and a
  `suppressed` event counts what was left out, so an attacker cannot fill the disk.
- `request_id` is the id an error response carries (SM2), so a user's report, the log and an
  event meet.

---

# Part II — Plan

## SM0 — Small fixes with no dependencies

- [x] SM0.1 `feldspar serve` warns at start, and the security check (SM8.1) reports, when the
      PostgreSQL role it connects as is a superuser (`SELECT rolsuper FROM pg_roles WHERE rolname
      = current_user`) — an injection could then run programs on the database server. Test
      against the test database's role (not a superuser here) and the pure decision function.
- [x] SM0.2 SQL logging (Settings → Development, `LOG_SQL` in `crates/sc-config/src/development.rs`)
      logs statements **without** their values unless a second, separate setting asks for
      values; the setting shows a warning, and logging switches itself off an hour after it was
      turned on (store the time it was set; the check is a pure function of now). Test both.
- [x] SM0.3 The error log line for a database error leaves quoted values out of PostgreSQL's
      message by default (`… for type integer: "…"`), using the same redaction as SM2.2. Test with
      a failing cast.
- [x] SM0.4 The per-request log line in `crates/sc-server/src/logging.rs` drops the query string.
      Test that a `?token=…` does not reach the log.

## SM1 — Security log with the client's address

Needs nothing. The schema is Part I §3.

- [x] SM1.1 The event writer: `security_event(kind, fields)`, serialising to one line on stderr
      with the marker, version, time and request id; a per-type/per-client limiter with
      `suppressed` counts. Test: a client-chosen path with quotes, newlines and control
      characters stays one valid JSON line.
- [x] SM1.2 The pseudonym key and function (D7): created on first use, stored in config, not in a
      default backup. `feldspar user find PSEUDONYM` (operator CLI) prints the user. Test: same
      input, same pseudonym; different installation, different pseudonym.
- [x] SM1.3 Events on by default: `login_failed`, `login_throttled`, `second_factor_failed`,
      `api_token_refused`, `signup_throttled`, `reset_throttled`, on every login path (admin
      login, an app's login page, `/api/login`, OAuth/OIDC callback failures) and from the
      throttle in `crates/sc-api/src/throttle.rs`.
- [x] SM1.4 `access_log = true|false` in `feldspar.toml` (and `serve --access-log`): one
      `request` event per finished request, independent of the verbosity, with method, route,
      status, duration and bytes. `feldspar setup` writes `access_log = true` (D4); without the
      key it is off. Includes live/WebSocket connections (one event when they close).
- [x] SM1.5 Test (the recommendations' "done when"): 20 wrong logins through each of the three
      login paths give 20 events each with the right address; a test sends a password, an API
      token, a cookie and a query string and asserts none appears in the captured stderr.
- [x] SM1.6 `docs/SECURITY_EVENTS.md` and OPERATIONS.md: the schema, the event list, journal
      retention, and a sample `journalctl -u feldspar -o cat | grep '"feldspar_event"'`.

## SM2 — Keep database error text from an app's users

Needs nothing. Decision D5.

- [x] SM2.1 `error_response` (`crates/sc-server/src/router.rs:4260`) for `Audience::App`: a
      database error becomes a general message plus the request id; the details (message,
      SQLSTATE, the statement without values) go to the log under that id. `without_sql`
      (`crates/sc-error/src/lib.rs:332`) and `db_error` (`crates/sc-db-postgres/src/exec.rs`)
      keep the information the log needs; the same for `crates/sc-db-sqlite`.
- [x] SM2.2 Messages meant for users still get through, in Feldspar's own words: unique,
      foreign-key, check and not-null violations (SQLSTATE `23505`, `23503`, `23514`, `23502`),
      naming the field as the app knows it, not the constraint's internal name. Errors a trigger
      or code body raises on purpose (`RAISE EXCEPTION` with a user-facing SQLSTATE class `P0001`,
      and code bodies' own errors) pass through unchanged.
- [x] SM2.3 `Audience::AppAdmin` keeps everything. The per-app setting `detailed_database_errors`
      (D5) restores the old text for `Audience::App`. Changelog entry.
- [x] SM2.4 Test: a failing cast in a custom query, called by an ordinary user, returns neither
      the value nor the SQLSTATE; the log has both under the id in the response; an admin calling
      the same query sees the detail; a unique violation still reads as one.

## SM3 — The real client address behind a proxy

Needs nothing; SM1 is more useful after it. feldspar-hosted's HS10 waits for SM3.2–SM3.5.

- [x] SM3.1 `trusted_proxies = ["127.0.0.1", "10.0.0.0/8"]` in `feldspar.toml`, read into the
      structure `--trusted-proxies` fills today (`crates/sc-ratelimit/src/lib.rs:333`); the flag
      overrides the key. Update `docs/OPERATIONS.md` "Behind a proxy or CDN", which today tells
      operators to override `ExecStart`. Test: the key alone makes `X-Forwarded-For` count.
- [x] SM3.2 `proxy_protocol = "off" | "required" | "optional"` (default `off`). Parsed on the
      accepted TCP stream before TLS and before HTTP, on both the HTTPS and HTTP listeners. A
      new small module (or crate) with a v1 and v2 parser; bounded header size (v1: 107 bytes;
      v2: 16 + at most 4 KiB of TLVs, larger refused) and a read timeout (5 s).
- [x] SM3.3 Who may send it: only peers in `trusted_proxies`. With `required`, a connection from
      an untrusted peer, or a trusted one without a valid header, is closed. With `optional`, a
      trusted peer's first bytes decide: the v2 signature or `PROXY ` means a header, anything
      else (a TLS ClientHello starts with `0x16`) means none; an untrusted peer's bytes are never
      parsed as a header. `optional` exists so a proxy can be switched over without every
      instance changing at the same second (feldspar-hosted HS10); it is documented as a
      transition setting. `LOCAL` commands (health checks from the proxy) keep the peer address.
- [x] SM3.4 The address from the header becomes the connection's peer address for everything
      downstream: `client_ip()`, the throttle, the security log, webhooks
      (`crates/sc-module/src/webhooks.rs:112`), framework requests
      (`crates/sc-app/src/framework.rs:103`). `X-Forwarded-For` is still believed only from
      trusted proxies, now judged against the PROXY address.
- [x] SM3.5 Tests: two clients behind one simulated TLS-passthrough proxy (a test that writes a
      PROXY header, then speaks TLS) are throttled separately and logged with their own
      addresses; an untrusted client sending a PROXY header or `X-Forwarded-For` cannot claim
      another address; `required` refuses a connection without a header; ACME TLS-ALPN-01 still
      works behind the header. A `cargo fuzz` target for the parser (or a proptest if fuzzing is
      not set up in the workspace).
- [x] SM3.6 `feldspar setup` warns when it sees a reverse proxy in front (nginx or haproxy
      listening on 443 while Feldspar is set to a high port) and `trusted_proxies` is empty; the
      security check (SM8.1) reports the same from a running server: every request arriving from
      one loopback address with no trusted proxy configured.

## SM4 — Releases that can be verified and understood

Decision D6. feldspar-hosted's HS9 and BoxKeeper's upgrade path use it.

- [x] SM4.1 A signing tool on the release machine (a small Rust binary in `scripts/` or a
      subcommand of the build tooling, using `ed25519-dalek`): signs the release manifest and
      `versions.txt`. The private key is never on the download server or in CI; the scripts
      (`scripts/build-static.sh`, `scripts/docker-release.sh`) produce an unsigned manifest and
      stop for the signature. Key generation, storage and replacement procedure in
      `docs/RELEASING.md` (or the existing release notes).
- [x] SM4.2 `RELEASE.json`, in the tree and beside the tarball, covered by the signature:
      version, date, `schema` (the newest `sc-migrate` id), `migrates_from` (whether an upgrade
      from each listed older version runs migrations), `oldest_direct_upgrade`, `security`
      (does this release fix a security problem), variant, libc, and the SHA-256 of every
      artifact. A test generates it from `sc-migrate`'s list so it cannot drift.
- [x] SM4.3 `versions.txt` signed with a serial number and date, so an old list cannot be served
      to hide a security release. Withdrawn versions (`scripts/revoke-release.sh`) stay listed as
      withdrawn with the reason.
- [x] SM4.4 `scripts/install.sh` embeds the two public keys and verifies the manifest's signature
      with `openssl pkeyutl -verify -pubin -rawin` before checking the tarball's SHA-256 against
      the manifest (not against a `.sha256` from the same server). Refuses on OpenSSL < 3, with a
      message naming the package on Debian and Alpine. The `.sha256` files stay for old
      installers. Test (shell test in the repo's script tests): a tarball and `.sha256` both
      replaced is refused; a correct release installs.
- [x] SM4.5 `feldspar version --json` and a version readable without running the binary
      (`/opt/feldspar/RELEASE.json`); BoxKeeper and feldspar-hosted read that instead of a string
      inside the binary. Document as stable.
- [x] SM4.6 An SBOM (CycloneDX) per release: Rust crates from `Cargo.lock`, the JavaScript
      bundled into the binary, and the bundled npm and Python packages.
- [x] SM4.7 Relocatable prefix: remove the compiled-in `/opt/feldspar` (e.g.
      `crates/sc-cli/src/python.rs:172-191`) in favour of a path found from the executable's own
      location, so two versions can be installed side by side (`/opt/feldspar-<version>`). Needed
      by feldspar-hosted's staged upgrades (HS8).

Done, with these deviations (CHANGELOG):
- Signing is OpenSSL's Ed25519 (`scripts/release-key.sh`, and `release_sign` in
  `scripts/lib/release.sh`), not a Rust binary with `ed25519-dalek`. The release run signs inline
  with the key file named by `FELDSPAR_RELEASE_SIGNING_KEY` rather than stopping for a signature.
- `versions.txt` is unchanged (feldspar-hosted and older installers read it). The signed list
  with the serial, the date and the withdrawn versions is the new `releases.txt`.
- **Not done here:** the production keys. A human generates them (docs/RELEASING.md §5) and
  puts the public halves into `scripts/install.sh`'s `RELEASE_KEYS`. Until then every check that
  depends on them is skipped, and the release warns that it is unsigned.
- **Not done:** `deploy/docker/Dockerfile` still checks the tarball against its `.sha256`. Once
  the keys exist, it should verify the signed manifest instead.
- SM4.7: a host on the bundled glibc cannot be relocated. ELF has no relative program
  interpreter, so the `.glibc` copies name their loader at the build's prefix, and
  `install.sh --prefix` refuses such a host.

## SM5 — Terminals, agents and unsafe modules in the runner's cgroup

Decisions D1, D2. feldspar-hosted's HS11 waits for this milestone.

- [x] SM5.1 Design note in `docs/TECHNICAL_DESIGN.md`: the runner protocol (length-prefixed JSON
      over a Unix stream socket; fd passing), the session kinds, who may connect
      (`SO_PEERCRED`: the service user only), the unit and its limits, and why not delegated or
      transient cgroups. List every caller of `crates/sc-proc` with `AdminProof` today and which
      of them move: terminals, coding agents (Claude Code and the other agent kinds), unsafe
      module runs. npm/`node` builds and Chromium stay for now (BoxKeeper already has
      exceptions for builds; PDFs could follow later, see SM8.9).
- [x] SM5.2 `feldspar runner --socket PATH`: the helper, with the scope of D1 and no more. It
      takes a spawn request, starts the process as the service user in its own cgroup with
      `setsid` (a pty it allocates, or pipes), returns the pty master or pipes over the socket,
      forwards signals and resizes, reports the exit status, and kills the session's process
      group when the session ends or the server's connection drops. Behind `sc-proc`'s existing
      spawn API, so the callers in `terminal.rs`, `coding/shell.rs`, `coding/process.rs` and
      `unsafe_modules.rs` change only in how they ask for the process.
      *Done, with one deviation, recorded in the design note: the **server** opens the pty or
      pipes and passes the child's ends to the runner (SCM_RIGHTS), keeping the master. The
      server already owns the descriptors the callers read, and the runner never handles terminal
      I/O. A resize is then `TIOCSWINSZ` on the master the server holds, and the server still
      signals the session (same uid). Sessions share the runner unit's cgroup and are not each
      in their own: the separation that matters is from `feldspar.service`. Callers mark a
      spawn with `HostCommand::session(kind, who)`.*
- [x] SM5.3 Each session is a security event (SM1): `session_started` / `session_ended` with
      kind, administrator (pseudonym), app, and start and end. The runner writes them, so they
      are in the runner unit's journal too.
      *Done: the account is a pseudonym the server computes and sends in the request (the runner
      has no key). The fields and `ended` values are in `docs/SECURITY_EVENTS.md`. An in-process
      session writes the same two events, with `"runner": "in-process"`.*
- [x] SM5.4 `crates/sc-proc`: a spawn for a moved kind goes through the runner when `runner` is a
      socket path in `feldspar.toml`, and runs in-process only when `runner = "in-process"`
      (D2). A configured but unreachable runner is an error the terminal and agent UIs show
      ("the session runner is not running: `systemctl status feldspar-runner`").
      *Done: `runner` in `saltcorn.toml`/`feldspar.toml` and `--runner`; `serve()` sets it
      process-wide and warns at start if the socket does not answer.*
- [x] SM5.5 `feldspar setup`: writes `feldspar-runner.service` (systemd) and the OpenRC script
      beside the server's (`crates/sc-cli/src/setup.rs`, `systemd_unit` and `openrc_script`).
      The runner unit: same user, same `ReadWritePaths`, **no** `CAP_NET_BIND_SERVICE`,
      `MemoryMax`, `TasksMax`, `PartOf=feldspar.service`, and a socket under
      `/run/feldspar/`. `feldspar.service` gets `Wants=feldspar-runner.service`. The unit name is
      documented as stable in OPERATIONS.md. Extend the unit assertions in
      `crates/sc-cli/tests/repo_hygiene.rs`.
      *Done. An existing server picks up the runner with `feldspar setup --server --force`,
      because setup does not overwrite unit files it finds. OPERATIONS.md §15.4 also gives the
      steps by hand.*
- [x] SM5.6 Platforms: `runner = "in-process"` stays the default outside `feldspar setup --server`
      on Linux; the Docker image (`deploy/docker`) uses it too, documented as without separation.
      The runner mode compiles only on Unix (`cfg(unix)`, like the pty code); a non-Unix build
      refuses a socket `runner` setting with a clear error. CI keeps the macOS build green.
      *Done. The macOS build was not checked here, because only the x86_64-linux target is
      installed: CI is the check.*
- [x] SM5.7 Tests: the runner refuses a peer with another uid and an unknown kind; a session's
      processes are gone after it ends and after the server's connection drops; with the runner
      configured and stopped, opening a terminal fails with the message. Hand check on a Debian
      VM: during a terminal session, an agent's run and an unsafe module's run,
      `systemd-cgls -u feldspar.service` shows no `bash`, and ending them leaves no process.
      *Tests done (`crates/sc-proc/tests/runner.rs`, `runner_stopped.rs`,
      `crates/sc-cli/tests/runner.rs`). The stopped-runner message is tested at the `sc-proc` level,
      for both pipes and the pty, which is what the terminal calls. The `ide_terminal` suite
      also passed against an in-thread runner as a hand check. **Not done: the Debian VM
      hand check.***

## SM6 — Security events from inside the app (telemetry)

In stages. Stage 1 needs SM1; the OTLP transport (SM6.8) waits for BoxKeeper's receiver
(planned for its 0.5.0). All events follow Part I §3's rules: no content, pseudonyms, never slow
or break a request (bounded queue, drop and count when full; budget under 1 % of request time,
checked by a benchmark).

**Stage 1 — logins, administration, database errors, configuration changes**

- [x] SM6.1 Administration events: `admin_created`, `role_changed`, `api_token_created`,
      `mcp_token_created`, `module_installed`, `code_changed` (code bodies, triggers, custom
      queries, with the object's id, never its text), `user_disabled`, `second_factor_changed`.
      Reuse the existing `login` and `error` trigger events where they already fire.
      _Done. `login` is written by `SessionStore::start` for every session (with `how`, and
      `by` for an administrator's waiver) rather than by the `login` trigger event, which fires
      only for some paths. `by` is the request's authenticated account (`set_request_actor`).
      Events are queued for a writer thread (10 000 lines; `dropped` counts the rest)._
- [x] SM6.2 `config_changed`: app and affected routes, on every deployment, app build, custom
      query or trigger save, and table schema change. Without it every deployment looks like an
      attack (new fingerprints).
      _Done: `cause` `deployment` (every remount: build, deployment, re-projection),
      `application` (with the routes of the custom queries the save changed), `trigger`,
      `code_library`, `schema` (from `notify_schema_changed`)._
- [x] SM6.3 `db_error` counts per app and route for SQLSTATE `42601`, `42703`, `22P02` (and the
      `42xxx` class), aggregated per minute rather than per error, at the places in
      `crates/sc-db-postgres/src/exec.rs` and `transaction.rs` (and `crates/sc-db-sqlite`'s) where
      the SQLSTATE is known.
      _Done in both drivers' error formatting, counted only inside a request. SQLite gives no
      SQLSTATE for these, so its syntax, unknown-column and unknown-table messages are mapped to
      `42601`, `42703`, `42P01` for the event only (the error text is unchanged). Counts use
      `sc_events::tally`, which SM6.7 and SM6.9 reuse._
- [x] SM6.4 A `hello` event at start: Feldspar version, schema version, the signals this build
      emits. Test: the list matches `docs/SECURITY_EVENTS.md`.
      _Done: `schema` is the newest migration id. `feldspar` flushes the queue (and the
      pending counts) for up to 2 s on exit._

**Stage 2 — query fingerprints for authored SQL**

- [x] SM6.5 Fingerprint `TrustedSql::admin_authored` statements: a real SQL tokenizer removes
      literals and reduces `IN ($1, $2, …)` and `VALUES (…), (…)` to one form; HMAC with the D7 key
      so a fingerprint does not reveal the statement. One `query_fingerprint` event the first time
      a (app, route, fingerprint) is seen since start, then counts. Generated statements are
      left out at first (they vary with filters and sorting).
      _Done: `sc_query::sql_shape` (a tokenizer reusing the guard's lexing) and
      `sc_events::query_fingerprint`, called for custom queries and for code's `db.sql()`.
      Every call is counted in `query_count`, per hour, per app, route and fingerprint._
- [x] SM6.6 Warn early: the code-body checks and the editor flag `db.sql()` calls whose first
      argument is not a constant (template literals with `${…}`, `+` concatenation) and show the
      `$1` form; `describe_code_api` and the agent-facing text give coding agents the same
      message. Test: the check fires on both forms and not on a constant with bound values.
      _Done: `sc_expr::sql_built_from_values`, a scan rather than a parse, gives notes on
      `save_trigger` (any JavaScript setting), on custom-query saves and on `save_code_library`.
      The admin editor marks the same calls (`ui/admin/src/sqlBuiltFromValues.ts`, a port of
      the scan), and `code_api_js.md` tells agents. Workflow code steps get only the editor
      mark._

**Stage 3 — volume**

- [x] SM6.7 Per user, app, route and table, per hour: requests, rows returned, distinct records,
      and a flag for ids requested in sequence; exports counted separately. Emitted as one
      aggregate event per hour per active key, not per request.
      _Done for the REST API (`read_volume`, via `sc_events::tally_records`): list reads on both
      the formula and the RLS path, and file downloads as the "exports" (REST has no row
      export). `sequential` means 20 single-row reads in a row by consecutive ids. **Not yet
      counted:** GraphQL, server-rendered pages, code bodies' `db` reads and custom queries.
      Each needs its own call where it has the rows' keys._

**Stage 4 and transport**

- [ ] SM6.8 OTLP logs in batches to a Unix socket set as `telemetry_socket` in `feldspar.toml`
      (off by default), the same schema with OpenTelemetry field names where they exist; the JSON
      lines stay for the rarer events. Waits for BoxKeeper's receiver; agree the socket path and
      the peer check (BoxKeeper checks the sender's uid and unit) with it.
- [x] SM6.9 Outbound requests from code bodies, webhooks, modules and email (everything through
      `sc-net`'s `PublicClient`): counts and bytes per app and destination host, hourly.
      (Terminals and agents bypass this; host-level counting covers them.)
      _Done: `outbound` counts requests in `PublicClient::request` and in `Outbound::request` /
      `request_with`, and bytes received in `sc_net::read_body`. **Not counted:** bytes sent
      (a request builder does not expose its body cheaply), answers read some other way, and
      requests from modules' own processes or over SMTP, which do not go through `sc-net`._
- [~] SM6.10 Access-rule events: rows returned or changed that belong to another user or tenant
      where the role may only reach its own, using each table's ownership formula. The hardest
      stage; design it in TECHNICAL_DESIGN before building.
      _Designed (TECHNICAL_DESIGN §16, "Access-rule events"), not built. It checks a sample of
      the keys answered by paths that skip the rule (custom queries and `db.sql()` on non-RLS
      tables, system authority), found from the result columns' origins. Waiting for a human
      to review the design._
- [ ] SM6.11 End-to-end check (the recommendations' "done when"): a test app with one
      deliberately injectable route; `sqlmap`, credential stuffing and counting through ids each
      produce events that name the route; normal use, an upgrade and a deployment produce none
      that look the same. A hand check, recorded in the changelog; the parts that can be are
      tests.

## SM7 — Limits on time and volume, and commands for responding to an attack

Limits (SM7.1–SM7.3) need nothing. The row budget's reporting needs SM6.7.

- [~] SM7.1 A default `statement_timeout` for statements run on behalf of an app's users
      (REST, custom queries, code bodies called by a user), 30 s, adjustable per app and per
      custom query; migrations, backups, admin work and background tasks exempt. **Release 1:
      log only** — a `statement_slow` event and a log line for what would have been stopped.
      **Release 2:** enforce. Test: `pg_sleep(300)` in a user's request ends at the timeout once
      enforcing, and is only logged before.
      _Release 1 done: `statement_slow` (and a warning) for a PostgreSQL statement over 30 s
      while an application's request is served, timed in `sc-db-postgres`'s `run_query`.
      Requests with no application (admin, migrations, backups, background tasks) are exempt.
      **Not done:** the per-app and per-custom-query setting (the limit is one process-wide
      value, `sc_events::set_slow_statement`, with no configuration key yet), SQLite, and
      release 2's enforcement._
- [~] SM7.2 A rows-per-user-per-hour budget per app, with a separate one for exports. Reporting
      only (an event) until an admin turns on refusal with `429`.
      _Reporting done: `row_budget_exceeded` once per account, app and budget per hour, past
      100,000 rows read or 1,000 files downloaded, counted from SM6.7's reads. **Not done:** a
      per-app setting (the budgets are process-wide, `sc_events::set_row_budgets`, with no
      configuration key yet) and refusal with `429`._
- [x] SM7.3 `application_name = feldspar:<app>` on PostgreSQL connections where the pool allows
      it (per checkout, `SET application_name`), so database logs and `pg_stat_activity` show the
      app. Test with `pg_stat_activity`.
      _Done: `PgDriver`'s checkout sets `application_name` to `feldspar:<subdomain>` during an
      application's request, and back to `feldspar` afterwards. It sends `set_config` only when
      the connection's label changes, and remembers each pooled connection's label by its
      deadpool id. Secondary connections' drivers do the same._
- [x] SM7.4 `feldspar user end-sessions USER [--revoke-tokens]`: ends sessions and live
      connections at once, not after `CACHE_TTL_SECONDS` (`crates/sc-auth/src/session.rs`): the
      CLI signals the running server through the channel the server already uses to see
      configuration changes from other nodes or the CLI (check which one before building), and
      the server drops the cached entries. Accepts the pseudonym (D7) instead of an email.
      _Checked, not built: there is no such channel. A running server hears from the CLI
      only by `SIGHUP` (`sc-server/src/reload.rs`), which is same-host only and does a full
      reload, or by reading `_fd_config` again at sign-in. There is no bus or
      `LISTEN`/`NOTIFY` (`sc-catalog/src/wakeups.rs` and `sc-auth/src/session.rs` say the bus
      does not exist yet). SM7.4 and SM7.5's "within 5 s" need one to be chosen first:
      `LISTEN`/`NOTIFY` (Postgres only, multi-node), a small table polled every few seconds,
      or a signal (one host only)._
      _Decided 2026-12-28: built on the message bus, TODO-bus.md B1 (B1.2 is this task)._
      _Done 2026-12-28 (TODO-bus B1.2): `feldspar user end-sessions USER|h:PSEUDONYM
      [--revoke-tokens] [--json]` ends the sessions in the database, publishes `sessions` on the
      bus (every server evicts the entries and closes the live sockets holding them), and emits
      `sessions_revoked`._
- [x] SM7.5 `feldspar app disable|enable APP` (503 for that app only), `feldspar app read-only APP
      --on|--off` (writes refused), `feldspar route disable|enable APP ROUTE` (one route or custom
      query), under the existing `app` command (`crates/sc-cli/src/commands/app.rs`). Each takes
      effect in the running server within 5 s, survives a restart (stored in config), is
      idempotent, shows its state with `--json`, takes `--reason`, emits an event, and is shown
      in the admin interface with its reason and a button to undo it. Nothing here can lock out
      the admin interface or the last administrator.
      _Built as TODO-bus.md B1.4, over the bus's `config` topic._
      _Done 2026-12-28 (TODO-bus B1.4): stored in the internal config key `app_switches`,
      applied by every server from the bus's `config` topic and a 60 s backstop; the admin
      interface lists them above every screen with an Undo button (`/api/app-switches`); events
      `app_switch_changed`. The admin interface is never routed through an application, so no
      switch can lock it out._
- [ ] SM7.6 `feldspar query block APP ROUTE FINGERPRINT` (needs SM6.5). `feldspar report
      access` moved to SM10.6, now that D8 is decided.
- [x] SM7.7 Tests: each of SM7.4–SM7.5 against a running test server (within 5 s), and its
      opposite restores the previous state.
      _Built as TODO-bus.md B1.5._
      _Done 2026-12-28 (TODO-bus B1.5): `crates/sc-cli/tests/bus_nodes.rs`, two servers on one
      database with `notify`, `poll` and the bus off. Not tested: an open live socket ending,
      only the session being refused._
- [ ] SM7.8 Freezing: check that `systemctl freeze feldspar.service` with `WatchdogSec=30s` does
      not lead systemd to kill the unit on thaw or during the freeze (BoxKeeper's containment and
      feldspar-hosted's hold both freeze). If it does, document and fix (e.g. the server pings
      immediately on thaw, or the unit's watchdog is relaxed). Record the systemd versions tried.

## SM8 — Health, the security check, backups and the unit file

- [ ] SM8.1 A security self-check: admin page section and `feldspar security-check --json`. It
      reports, each with a fix: administrators without a second factor (and whether the admin
      role requires one), a superuser database role (SM0.1), SQL logging with values on (SM0.2),
      requests from one local address with no trusted proxy (SM3.6), `access_log` off, no
      scheduled off-host backup or none successful for over two days (SM8.6), backups that can
      delete their own off-host copies (SM8.5), the runner not configured (SM5), a Feldspar
      release older than the newest security release (SM4.3), and which tables keep access
      records and whether the instance switch has them all off (SM10.2: "shown in the security
      check"; `sc_catalog::access_records::{access_records_enabled, instance_enabled}`), with
      the records' incomplete hours. Stable JSON for monitors.
- [x] SM8.2 `/health/ready` beside `/health` (`crates/sc-server/src/raw_routes.rs:161`): also
      checks the database and answers `503` when it is unreachable. Details such as the version
      only over loopback or to administrators.
      _Done: `GET /health/ready` (public raw route) asks the primary database for its
      version, waiting up to 5 s. It answers `200 {"status":"ok"}` or
      `503 {"status":"unavailable"}`. Feldspar's version and the database's status, version
      and latency are added only for a loopback caller (as seen past the trusted proxies) or
      an admin session. Sent with `Cache-Control: no-store`._
- [ ] SM8.3 A health endpoint that a local monitor can reach without guessing TLS: with TLS on,
      port 80 redirects `/health` today and the TLS settings are in the database. Add
      `health_socket = "/run/feldspar/health.sock"` (Unix socket, `/health` and `/health/ready`
      only), written by `feldspar setup`.
- [x] SM8.4 Scheduled backups (`crates/sc-backup/src/schedule.rs`) to S3 and SFTP: a schedule
      option "never delete" (retention left to the bucket's lifecycle rules or object lock), so
      the credentials Feldspar holds can be write-only. Document a write-only S3 policy and
      object lock in OPERATIONS.md. Test: with the option set, pruning makes no delete call.
- [ ] SM8.5 The security check (SM8.1) reports a schedule whose retention means Feldspar deletes
      its own off-host copies, with a pointer to SM8.4.
- [ ] SM8.6 The last successful off-host backup per schedule is in `/health/ready`'s admin
      details and the security check; a warning when there is no off-host schedule at all.
- [ ] SM8.7 Changing a backup schedule's destination or credentials needs a fresh password (and
      second factor where the account has one) and emails every administrator. Test.
- [ ] SM8.8 Unit file (`systemd_unit` in `crates/sc-cli/src/setup.rs`): add `PrivateDevices`,
      `MemoryMax`, `TasksMax` and `OOMPolicy`, checking each against headless Chromium on
      Debian 12 and 13 (BoxKeeper found `MemoryDenyWriteExecute`, `RestrictNamespaces` and
      `SystemCallFilter` stop it). The same in the OpenRC script where OpenRC has them. Existing
      installations get the new unit on the next `feldspar setup --server`; say so in the
      changelog.
- [ ] SM8.9 Later, and only if it stays a spawn: start PDF rendering's Chromium through the runner
      (the server keeps driving it over CDP) or a unit of its own,
      so the server's unit can add `RestrictNamespaces` and `SystemCallFilter`
      (`MemoryDenyWriteExecute` stays off: V8 needs it).

## SM9 — Tell BoxKeeper

- [ ] SM9.1 When a stable interface above lands (event schema, runner unit name, health socket,
      `RELEASE.json`, response commands), note it in the changelog under a "For monitoring"
      line, so BoxKeeper's developers can follow one place.

## SM10 — Access records: who saw which row (D8)

Off by default; an admin turns it on per table. Modelled on row history (TECHNICAL_DESIGN
§14.12, `crates/sc-catalog/src/history.rs`, `crates/sc-api/src/history.rs`): the same per-table
switch, the same `min_role` for reading, and the same row-by-row read check. A record holds who,
which row, how and when. It never holds the row's values. It is personal data, so retention,
backups and the docs treat it as such.

- [x] SM10.1 Design, in TECHNICAL_DESIGN (beside §14.12), before building. It covers:
      - **What one record is:** the account, the app, the table, the row's key, how the row was
        read (`list`, `get`, `export`, `download`, `live`, `code`, `custom_query`), the route,
        the request id and the hour.
      - **Deduplication:** one record per account, row and way per hour, deduplicated in
        memory before it is written. A list of 1,000 rows read ten times in an hour is 1,000
        records, not 10,000.
      - **Storage:** a new `_fd_access_records` table (additive, so the bootstrap makes it),
        indexed for "by row" and for "by account".
      - **How it is written:** in batches off the request path, from a bounded queue. Records
        that overflow the queue are counted, and the hour they were lost in is recorded, so a
        report can say "incomplete between 10:00 and 11:00" instead of being wrong in silence.
      - **Whose reads count:** an app user's and an admin's reads are recorded. Background work
        with no user is not.
      - **Cost:** a budget for request time, checked by a benchmark, as in SM6.
      - **SQLite and Postgres:** both supported.
- [x] SM10.2 The switch:
      - **Per table:** an `access_records` table attribute like `history`, off by default, set
        in the admin interface (table settings), by the CLI and over MCP.
      - **Instance-wide:** a setting that turns all of it off.
      - **Turning it on or off:** emits a security event (who, which table, when) and is shown
        in the security check (SM8.1).
      - **Existing records:** turning it off keeps them until retention removes them; an admin
        can delete them explicitly. Upgrading never turns it on.
      Test: a table without the attribute gets no records, and an old schema reads as off.
      Done: the CLI sets it through `feldspar sync` (no table-settings command of its own).
- [x] SM10.3 Recording on every read path that knows the rows' keys:
      - REST list and get;
      - GraphQL;
      - server-rendered pages and views;
      - code bodies' `db` reads;
      - custom queries, where the result carries the table's key;
      - live subscriptions: the first snapshot and each row pushed;
      - exports and file downloads.
      Reuse SM6.7's hooks (`sc_events::tally_records` already has the keys at each of them),
      and fill in SM6.7's own gaps on the way. A path that cannot know the keys (custom SQL
      without the key column) is listed as not recorded, in the docs and in the table's
      settings. Test: one read through each path produces exactly its records.
      Done. A live subscription has no snapshot of its own: the client's first read is a REST
      list, recorded as `list`. Sync pulls are recorded too (`sync`). A view's reads are `view`
      and other code's are `code`. Custom SQL is attributed to the one table its FROM/JOIN names.
- [x] SM10.4 Retention and backups:
      - **Retention:** a per-instance retention, 90 days by default (adjustable per table),
        pruned hourly as `llm_usage` is.
      - **Backups:** records are left out of a backup unless the admin ticks them in, as with
        the pseudonym key.
      - **Erasure:** deleting a user deletes, or keeps, their records according to one
        documented rule. Decide which in SM10.1, with GDPR erasure in mind.
      Test: pruning, and a default backup that has no records.
      Done:
      - Retention and the erasure rule (keep until retention; an explicit delete) came with
        SM10.1.
      - Backups: an "Access records" tick, off unless ticked, also for `feldspar backup`
        (`--access-records`), a backup with no selection and a deploy's safety copy.
      - In the zip, `access-records/records.ndjson` and `gaps.ndjson`. A restore moves each
        record to the account's new id, and a second restore adds nothing.
- [x] SM10.5 Reading the records, with the access rules of `sc_api::history`:
      - **Who may read them:** a table's records are the admin's unless
        `access_records.min_role` opens them to a wider role.
      - **Row by row:** a caller below the admin sees records only for rows they may read now.
      - **Accounts:** an app's administrators see the accounts by name. A role below
        `min_role` sees nothing.
      The views:
      - **Admin interface:** a row's "Seen by" (account, how, when) and a user's "Rows seen"
        (table, row, how, when, filtered by time and table), with a CSV export.
      - **React apps:** the code API gets `db.<table>.seenBy(id)` and
        `db.<table>.seenByUser(user, {since})`, plus the generated client and a React hook, so
        an app's own admin screen can show who has seen a record. Document them in
        `code_api_js.md`.
      - **MCP:** a read tool for the admin.
      Each read of the records is itself a security event. Tests: the role gate, the row gate,
      and an app user below `min_role` refused.
      Done (CHANGELOG):
      - Admin API: `getRowSeenBy`, `listRowsSeen` (both MCP tools, History area) and
        `deleteAccessRecords` (`DELETE /api/access-records?user=&table=`; not a tool).
      - The CSV is built in the browser from what the screen shows; no server export route.
      - Python got `seen_by` / `seen_by_user` too.
      - REST op names are `seenBy{Table}` and `rowsSeen{Table}`; `rowsSeen` rather than
        `seenByUser` so that no table name can make two ops collide.
      - The admin may read the records of a table whose switch is now off; nobody else may.
- [x] SM10.6 `feldspar report access --user USER|PSEUDONYM --since TIME [--table T] [--json]`
      and `feldspar report access --table T --row ID` (formerly in SM7.6), for the operator and
      BoxKeeper. Stable JSON, including the incomplete hours from SM10.1. Test against a
      recorded fixture.
      Done (CHANGELOG):
      - Also takes `--until` and `--limit`; `--user` needs `--since`.
      - An account id works after the account is deleted. A pseudonym that matches several
        accounts is refused.
      - The JSON carries `"format": 1`. The fixture is `crates/sc-cli/tests/fixtures/report_access.json`.
      - The command creates the records tables if they are missing, so it works on a database
        that has not been served since the upgrade.
- [x] SM10.7 Documentation:
      - **OPERATIONS.md:** what is recorded and what is not, the cost, retention, backups, and
        a privacy note (the records are personal data; tell users in the app's privacy policy;
        a subject access request can be answered with `report access`).
      - **docs/SECURITY_EVENTS.md:** the new events.
      - **CHANGELOG:** under "For monitoring" (SM9).
      Done (CHANGELOG): docs/OPERATIONS.md §15.5. SECURITY_EVENTS.md already had the events
      (added with SM10.2–10.5) and now notes the `cli` read's missing `by`. TECHNICAL_DESIGN
      §14.13 no longer names a `feldspar table set` that does not exist.

