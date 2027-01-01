# Saltcorn Feldspar — The message bus (milestones B0–B7)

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
node comes next (B2). Full multi-node operation follows: jobs that run once (B3), the workflow
queue (B4), pushes between nodes (B5) and a Redis driver (B6).

The bus alone does not make Feldspar multi-node. Running a job once and firing a stream trigger
once (TECHNICAL_DESIGN, "One process, one subscription") need a lease in the database (§4), and a
live push needs its content stored where the other nodes can read it (§5). Two things multi-node
needs are not planned here; B7 lists them. There is no Kafka driver in this plan.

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

## 4. Running a job once: a lease, not a message

*Proposed for B3.* A message cannot decide who does a job, because it can be lost. The database
decides, the way it already does for workflow runs (TECHNICAL_DESIGN §10.3): a table `_fd_leases`
(`name`, `holder`, `lease_until`), claimed with a conditional write that only one node can win,
renewed while the job runs, and free again once it expires. A crashed node needs no detection.

- **The lease stops two nodes running a job at the same time. It does not say whether the job is
  due.** After claiming, a node reads the stored last run again (`_fd_triggers.last_run_at`, a
  backup schedule's status) and stops if another node has just done it.
- The database's clock decides when a lease expires, not each node's own.
- A single server claims every lease at once, so it behaves as it does today.

## 5. Pushes between nodes: the content in a table, the hint on the bus

*Proposed for B5.* A hint is at most 1 KiB and carries no content (§1), and a live push is content:
a changed row with its old image, a document edit, a chat delta. So the publishing node writes the
element to a short-lived table, `_fd_live_outbox` (sequence, stream or run, topic, payload,
origin, time), and publishes `{ "seq": … }`. The other nodes read the rows past the last one they
saw and hand them to their own subscribers.

- **Access is checked by the node that holds the socket**, by the same code as for a local
  element. The table is a system table that no API reads.
- **Nothing is written when nobody else listens.** Nodes announce themselves in `_fd_nodes` (id,
  last seen) and the topics they have subscribers for. A single server writes no outbox rows.
- **After a resync** a node continues from its last sequence. If those rows are already pruned, it
  tells its subscribers to reload, as a subscriber that falls behind is told today.
- **Cost to measure first:** one more insert per pushed element. Presence and chat deltas are
  frequent, so they are batched.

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

## B3 — Jobs that run once

First, because two servers on one database run these jobs twice today.

- [ ] B3.1 The lease (§4): `_fd_leases`, made by the bootstrap on both databases, and a helper that
      claims, renews and releases, with its keeper modelled on `crates/sc-workflow/src/lease.rs`.
      Tests: of two catalogs claiming one name, one wins; a holder that stops renewing loses it; a
      long job keeps it; a clock that is wrong on one node changes nothing.
- [ ] B3.2 The trigger scheduler (`crates/sc-action/src/scheduler.rs`). Its clocks are in memory,
      and `last_run_at` is written only after a run, so each node fires every periodic trigger.
      Claim a lease per trigger, then re-read `last_run_at` from the database. "Skip it if it is
      still running" then holds across nodes.
      Decide: if the node dies during a run, does the run start again when the lease expires (what a
      restart does today) or is it skipped?
      Tests: two schedulers on one database fire a due trigger once; an overdue trigger fires once
      when both start; a slow run is not started by the other node.
- [ ] B3.3 The backup scheduler (`crates/sc-backup/src/schedule.rs`): a lease per schedule, and the
      schedule's stored status read again after claiming. Test: two servers write one backup.
- [ ] B3.4 The other timers. Go through each and write down whether it needs a lease:
      - the marketing link's scheduled pages and call pruning
        (`crates/sc-server/src/marketing/mod.rs`). Starting a server also resets briefs that are
        "building" (`reset_building`), which would cut off another node's build;
      - the change-log and LLM usage cleanups: deletes that may be harmless twice, but wasteful;
      - the upload and preview sweeps: they may be about this node's own files or memory, and then
        must run on every node;
      - services of installed modules, which run on every node that has the module.
- [ ] B3.5 Stream triggers firing once. Every server subscribes to an outside stream (MQTT, polling),
      so its triggers fire once per server. One node holds the lease for a stream and fires its
      triggers; another takes over when the lease expires. Live subscribers on every node still
      get the elements: either each node keeps its own subscription and only the holder fires, or
      only the holder subscribes and passes elements on (needs B5). The first is simpler; the
      second is needed for a source that allows one connection.
      Streams whose elements start inside a server (`table_changes`, internal streams) already
      fire once, on the node where the element started, and B5 must keep it that way.
      Tests: two servers on one MQTT stream fire a trigger once per message; when the holder
      stops, the other takes over.

## B4 — The workflow queue

Claiming is already safe for several nodes: the lease on `_fd_runs` and a conditional `UPDATE`.
Another node already hears of a new run through `wakeups` (B2.2). The queue stays in the database;
the bus only wakes it.

- [ ] B4.1 Two-node tests of what should already hold: many runs on two engines, each step run once;
      a node killed during a run, which the other continues after the lease expires; a form answered
      on node A for a run that node B started.
- [ ] B4.2 A resync makes the engine look again at once, with every driver. Check this path and test it
      with a dropped `wakeups` message.
- [ ] B4.3 Lengthen the trust window (five minutes, `crates/sc-catalog/src/wakeups.rs`) while the bus is
      connected, and keep it as it is with `bus = "off"` or while the bus is down.
- [ ] B4.4 Cancelling a run on node A stops it on node B: check what happens today, and publish a hint
      if the other node would otherwise finish the step and carry on.
- [ ] B4.5 Spreading the work: many due runs wake every node at once, and each tries to claim them. Measure
      it, and limit a claim to what the node can start. The running node's name is already
      recorded for the operator.

## B5 — Pushes between nodes

A live socket on node A gets what happened on node B. Today every item here stays inside one process.

- [ ] B5.1 The outbox and the node list (§5): `_fd_live_outbox` and `_fd_nodes`, made by the bootstrap;
      topic `live`; pruning; what each node listens to. Measure the cost of a write with and without
      a second node. Tests: a single server writes no outbox rows; a lost hint is made good; pruning
      past a node's position tells its subscribers to reload.
- [ ] B5.2 Server-driven UI pushes: `table_changes` streams and internal streams (the `publish` action,
      `live.publish`). Elements are relayed after commit. Ownership, filters and the
      `insert`/`enter`/`leave` decision (`crates/sc-live/src/changes.rs`) are worked out on the
      receiving node, which needs the old image too. A relayed element fires no trigger.
      Tests, with two servers: a row written on B reaches a subscriber on A; a row the subscriber may
      not read never does; a stream trigger fires once.
- [ ] B5.3 Collaborative documents (`crates/sc-live/src/docroom.rs`). Two nodes with one document open
      lose nothing today, because persisting merges, but each sees the other's edits only when it
      persists. Relay each edit to rooms for the same document on other nodes. Edits merge in any
      order, so a repeat is harmless; after a gap the room re-reads the stored document.
      Test: two editors on two servers see each other's text within a second and end up equal.
- [ ] B5.4 Presence (`crates/sc-live/src/presence.rs`): each node publishes its own members of a room, and
      a room's list is the sum over nodes. Members of a node that has not been seen for a while are
      dropped. Member changes are batched. Test: a node that is killed disappears from the list.
- [ ] B5.5 Chat (`crates/sc-server/src/chat.rs`, and the application agents' SSE): a turn belongs to the
      node and the connection that started it, and stops when that connection closes. Two steps:
      - a turn that keeps running without its client and can be rejoined (TECHNICAL_DESIGN §11
        leaves this "for when it is needed");
      - rejoining it, or stopping it, from another node: its events go through the outbox.
      Without the first step there is nothing to relay, so it comes first. The rule that a dropped
      connection stops the turn must stay the default for existing applications.
- [ ] B5.6 The admin interface's own sockets (Observe, checklists, build and fit progress): list which show
      something that only happens on one node, and for each either relay it or name the node shown.

## B6 — A Redis driver

- [ ] B6.1 `BusDriver` over Redis publish/subscribe, for a deployment that already has Redis:
      `bus = "redis"` and a connection URL in `feldspar.toml` (a secret: never logged or shown in
      `/health/ready`). It is never picked by `auto`. Reconnects with backoff, with a resync after
      each, as `NOTIFY` does. Choose whether `_fd_bus` stays behind it, as it does behind `NOTIFY`.
      The channel name includes an id of the database, so two installations can share one Redis.
      Tests: the shared driver tests run against Redis, skipped with a message when there is none;
      a killed connection gives a resync, and delivery again.
- [ ] B6.2 The CLI publishes through the same driver, and a node with a different `bus` setting is
      noticed: nodes on different drivers do not hear each other. Show it in `/health/ready`.
- [ ] B6.3 If B5.1's measurements call for it: the live outbox in Redis (a capped stream) instead of a
      table. State stays in the database. Losing Redis costs speed, never data.
- [ ] B6.4 OPERATIONS.md: when Redis is worth having, and the setting.

## B7 — Later: what multi-node needs besides this

Listed so it is not mistaken for done. Each gets its own TODO when it is picked up.

- [ ] B7.1 Module installs on every node.
- [ ] B7.2 File stores on a shared disk or object storage.

When B3–B5 are done: a section in OPERATIONS.md on running several servers (the load balancer, what
is shared, what is not), and TECHNICAL_DESIGN §8.1, §10.3, §14.10 and §16 brought up to date.
