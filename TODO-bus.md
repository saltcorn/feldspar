# Saltcorn Feldspar — The message bus (milestones B0–B3)

The message bus planned in TECHNICAL_DESIGN §8.1 and §16 ("Message bus": one `BusDriver` trait,
several drivers) and in the crate tree (`sc-bus/`, "not yet created"). It is how a running
server hears about a change made somewhere else: by another node, or by the command line against
the same database. Today there is no such path. A server sees another process's changes only on
`SIGHUP` (`crates/sc-server/src/reload.rs`), which reloads everything and only works on the same
host, or by re-reading `_fd_config` at sign-in. Elsewhere it waits out a freshness window
(sessions, §8 "Logout is the one place this is weaker"; workflow wakeups'
trust window, `crates/sc-catalog/src/wakeups.rs`).

The first users are the response commands of TODO-security-monitoring SM7.4, SM7.5 and SM7.7:
`feldspar user end-sessions` and `feldspar app disable|read-only` / `route disable`, which
must take effect in a running server within 5 s. They are the first slice (B1) because they are
small, have a clear test and need what multi-node needs. Clearing the catalog cache on every
node comes next (B2). The other users of §16 (the workflow queue, chat and collaboration pushes,
a Redis driver) come later (B3).

The bus alone does not make Feldspar multi-node. Live sockets, the scheduler running once and
stream triggers firing once (TECHNICAL_DESIGN, "One process, one subscription") each need work of
their own. B3 lists them so they are not forgotten; they are not part of this file.

Each milestone is prefixed **B** and its tasks are numbered B1.1, B1.2, …. Work through them in
order.

**Compatibility rule for every item:** Feldspar is in production. A single server, on PostgreSQL
or SQLite, behaves as it does today: the bus only shortens how long a process stays out of date,
and no behaviour depends on a message arriving. New tables are additive (the bootstrap makes
them); anything the bootstrap cannot do goes through `crates/sc-migrate`.

Legend: `[ ]` todo · `[~]` in progress · `[x]` done.

---

# Part I — Design

## 1. The rule: the database holds the state, the bus carries hints

A message can be lost: a `NOTIFY` sent while a listener is reconnecting, a node that was
restarting, a full queue. So no message is ever the only record of anything. Whoever makes a
change writes it to the database first, the way it is written today, and then publishes a small
hint ("sessions of user 42 ended", "config key `app_switches` changed", "table 17 changed"). A
subscriber that gets a hint re-reads that piece of state. Every subscriber also re-reads
everything it cares about when the driver reports a **resync** (after a reconnect, or after a gap
in a polled sequence), and on a slow timer as a backstop. The bus makes a change fast; the stored
state keeps it correct. A test of every user removes the bus and checks that the state still
arrives, just later.

Consequences:

- Messages are small (`NOTIFY` allows 8000 bytes; keep them under 1 KiB), carry ids and never
  content or secrets, and are JSON with a `topic` and a version.
- Delivery is **at most once, unordered across topics**. A subscriber must be idempotent and must
  not rely on order. Within one topic, a driver delivers in publish order where it can and says
  when it cannot (resync).
- The publishing process gets its own message too (after commit). Code does not special-case
  "it was me".
- A hint is published **after the transaction commits**, never inside it. A rolled-back change
  then sends nothing, and a reader that reacts at once sees the committed state.

## 2. The drivers

The command line is a separate process, so an in-process bus cannot reach the server. From the
first slice there are three drivers:

- **In-process.** Tests, and the subscriber side of a single process. A broadcast channel.
- **PostgreSQL `LISTEN`/`NOTIFY`.** Milliseconds. It uses **one dedicated connection per process,
  outside the pool**: a pooled connection goes back to the pool and stops listening, and
  PgBouncer in transaction mode does not keep `LISTEN` at all. The driver reconnects with backoff
  and reports a resync after every reconnect. The capability exists already
  (`crates/sc-db/src/capabilities.rs`, `listen_notify`).
- **Polled table.** `_fd_bus` with a sequence number, topic, payload and time. A publisher
  inserts; each process reads rows past the last sequence it saw, every 1 s by default. A gap, or
  rows already pruned past its position, is a resync. Rows older than 10 minutes are pruned. This
  is the driver for SQLite (`crates/sc-db-sqlite/src/lib.rs`: no `LISTEN`/`NOTIFY`), for
  PostgreSQL where `LISTEN` cannot be used, and the fallback when the `NOTIFY` connection is down.
  It meets SM7's 5 s on its own.

Choosing: PostgreSQL uses `NOTIFY` with the polled table behind it (published to both; the
subscriber removes duplicates by message id). SQLite uses the polled table. A setting
(`bus = "auto" | "notify" | "poll"` in `feldspar.toml`, default `auto`) overrides it, and the
choice is logged at start and shown in `/health/ready`'s admin details.

## 3. Where it plugs in

The seams already exist and say they wait for the bus:

- `SessionStore::invalidate` (`crates/sc-auth/src/session.rs`), "the seam a bus-delivered logout
  will call on every other node".
- `RunWakeups::note` and `WorkQueue::wake` (`crates/sc-catalog/src/wakeups.rs`, sc-workflow).
- `Catalog` (`crates/sc-catalog/src/catalog.rs`): §8.1 has a `bus` field that the code does not
  have yet; `reload` and the per-entity loads are what a hint calls.
- `reload.rs`: the `SIGHUP` reload becomes one subscriber among others, and stays for operators.

---

# Part II — The plan

## B0 — The crate and its drivers

- [x] B0.1 Create `crates/sc-bus`:
      - **`BusDriver` trait:** `publish(topic, payload)` and `subscribe(topics)`, which returns
        a stream of `Message`s and `Resync`s.
      - **`Message`:** id, topic, version, origin process id, time, payload.
      - **`Bus` wrapper:** holds the driver and a `publish_after_commit` helper, which takes a
        `SharedTx` and publishes when it commits.
      - **Limits:** a payload over 1 KiB is refused.
      - **Docs:** the crate docs state §1's rules.
      Test: the in-process driver delivers to every subscriber, including the publisher's own,
      and a rolled-back transaction publishes nothing.
- [x] B0.2 The polled-table driver:
      - **Table:** `_fd_bus` (sequence, topic, payload, created_at), made by the bootstrap on
        both databases.
      - **Reading:** a poll every second, reading rows past the last sequence seen.
      - **Resync:** reported on a gap, and after pruning has passed the reader's position.
      - **Pruning:** by one process at a time, with the lock pattern that `sc-migrate` or the
        scheduler already uses.
      Tests: on SQLite and on PostgreSQL, two catalogs on one database each see the other's
      message within 2 s. Sequences that arrive out of order cause a resync, not a lost
      message.
- [x] B0.3 The PostgreSQL `NOTIFY` driver:
      - **Connection:** its own connection from the primary's connection string, never from the
        pool. Reconnects with backoff; a resync after each reconnect.
      - **Channel:** one, `feldspar_bus`, with the topic inside the payload.
      - **Duplicates:** the same message from `NOTIFY` and from the table counts once.
      Tests:
      - delivery in under 100 ms between two processes on one database;
      - after the driver's connection is killed (`pg_terminate_backend`), a resync, and
        delivery again;
      - with `NOTIFY` down, delivery through the table.
- [x] B0.4 Configuration and visibility:
      - **`feldspar.toml`:** `bus = "auto" | "notify" | "poll"`.
      - **At start:** one log line naming the driver.
      - **`/health/ready` admin details:** the driver, whether it is connected, and the last
        message seen.
      - **Security events:** a `bus_resync` count, tallied hourly, in
        `docs/SECURITY_EVENTS.md`.
      Test: `auto` picks the poll driver on SQLite and `NOTIFY` on PostgreSQL.
- [x] B0.5 Wire the bus into the server and the CLI:
      - **The server:** `serve` builds one `Bus` and puts it on the catalog as a field of
        `sc_catalog::Services`, so `Catalog::teardown` clears it; see CLAUDE.md's teardown
        rule and extend `crates/sc-server/tests/catalog_teardown.rs`.
      - **The CLI:** a CLI command that changes state publishes through a short-lived `Bus`
        (publish only, no subscription), and waits for the publish to be sent before it exits.
      Test: no thread or connection is left after teardown.

## B1 — First users: the response commands (TODO-security-monitoring SM7.4, SM7.5, SM7.7)

- [x] B1.1 Sessions: topic `sessions`, `{ "user": id }` or `{ "token_hash": … }`. Every place that
      ends sessions (logout, `end_all_sessions`, password change through `SessionStore::bump_epoch`,
      disabling a user) publishes after commit, and every node calls
      `SessionStore::invalidate` or drops that user's entries. This closes the logout window that
      TECHNICAL_DESIGN §8 describes. Live connections of that user are closed as well. Test: two
      servers on one database; a logout on one is refused on the other within 1 s with
      `NOTIFY` and within 2 s with the poll driver; with the bus off, within the freshness TTL
      as today.
- [x] B1.2 `feldspar user end-sessions USER|PSEUDONYM [--revoke-tokens]` (SM7.4): ends sessions in
      the database, revokes API tokens if asked, publishes `sessions`, emits a security event.
      Test against a running test server: a signed-in browser session and an open live
      connection end within 5 s.
- [x] B1.3 Config keys: topic `config`, `{ "key": name }`, published by every config write
      (admin API, CLI, MCP). A node re-reads that key and runs the key's own reload, for the
      keys that have one. Test: a setting changed through the CLI is in effect on a running
      server within 5 s, with no `SIGHUP`.
- [x] B1.4 App and route switches (SM7.5): `feldspar app disable|enable APP`,
      `feldspar app read-only APP --on|--off` and `feldspar route disable|enable APP ROUTE`.
      They are stored in config (`app_switches`), take effect through B1.3, survive a restart,
      are idempotent, show their state with `--json`, take `--reason`, emit an event, and are
      shown in the admin interface with the reason and an undo button. Nothing here can lock out
      the admin interface or the last administrator. Their design is SM7.5's; this task is
      where it is built.
- [x] B1.5 SM7.7's tests: each of B1.2 and B1.4 against a running test server, within 5 s, and
      its opposite restores the previous state. Run each with `NOTIFY`, with the poll driver,
      and with the bus off (state arrives on the backstop timer).
      _Not tested: an open live socket ending; the session being refused is._
- [x] B1.6 Mark SM7.4, SM7.5 and SM7.7 in TODO-security-monitoring.md done or partly done, and
      note the new commands in the changelog under "For monitoring" (SM9).

## B2 — The catalog cache on every node

- [x] B2.1 Topic `catalog`, `{ "kind": "table" | "trigger" | "app" | …, "id": … }`, published
      after commit by every catalog write. A node reloads that entity (§8.1: "every process,
      including the mutating one, after commit, reloads the changed entity"). On a resync, a
      full `Catalog::reload`. Test: a table, field, trigger and application changed on one
      catalog are seen by a second catalog on the same database within 2 s, and a lost message
      is made good by the resync.
- [x] B2.2 Workflow wakeups: a run started on one node publishes `wakeups`. Other nodes call
      `RunWakeups::note`, and the trust window can grow (TECHNICAL_DESIGN, workflow engine).
      Test: a run started by the CLI is picked up by a running server at once, not at the end
      of the trust window.
      _Done, except that the trust window has not grown: with `bus = "off"` it is still the
      only bound._
- [x] B2.3 `SIGHUP` becomes "resync everything" through the same code path, and stays for
      operators. Documented in OPERATIONS.md together with the bus setting.
- [x] B2.4 A two-node test, in the sc-server `it` binary as a module, not a new binary: two
      servers, one database. Schema change, config change, logout and app switch each seen by
      the other.
      _Done in `crates/sc-cli/tests/bus_nodes.rs` (sc-cli's `it` binary), not sc-server's: the
      tests drive `sc_cli::respond`, and sc-server cannot depend on sc-cli._

## B3 — Later: the rest of §16, and what multi-node needs besides the bus

Not planned in detail; each gets its own TODO when it is picked up.

- [ ] B3.1 The durable workflow queue on the bus (`WorkQueue`'s claim and lease stay in the
      database; the bus wakes).
- [ ] B3.2 Chat, collaboration and server-driven UI pushes between nodes (a live socket on node A
      gets a change made on node B).
- [ ] B3.3 A Redis driver, for a deployment that has one.
- [ ] B3.4 Multi-node work outside the bus, listed so it is not mistaken for done:
      - the scheduler and the backup scheduler running once (a lease in the database);
      - stream triggers firing once ("One process, one subscription");
      - sticky sessions or a shared store for live sockets;
      - module installs on every node;
      - file stores on a shared disk or object storage.
