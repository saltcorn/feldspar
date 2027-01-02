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

- [x] B3.1 The lease (§4): `_fd_leases`, made by the bootstrap on both databases, and a helper that
      claims, renews and releases, with its keeper modelled on `crates/sc-workflow/src/lease.rs`.
      Tests: of two catalogs claiming one name, one wins; a holder that stops renewing loses it; a
      long job keeps it; a clock that is wrong on one node changes nothing.
      _Done: `sc_bus::Leases` (`crates/sc-bus/src/lease.rs`), installed by every boot after the
      bus (`Catalog::install_leases`), with `Catalog::with_lease`. Times are the database's clock,
      in the SQL. Tests in `crates/sc-bus/tests/leases.rs`, on SQLite and Postgres._
- [x] B3.2 The trigger scheduler (`crates/sc-action/src/scheduler.rs`). Its clocks are in memory,
      and `last_run_at` is written only after a run, so each node fires every periodic trigger.
      Claim a lease per trigger, then re-read `last_run_at` from the database. "Skip it if it is
      still running" then holds across nodes.
      Decide: if the node dies during a run, does the run start again when the lease expires (what a
      restart does today) or is it skipped?
      Tests: two schedulers on one database fire a due trigger once; an overdue trigger fires once
      when both start; a slow run is not started by the other node.
      _Done. Decided: a node that dies during a run lets its lease expire, and the trigger, still
      overdue since `last_run_at` was not written, runs again — what a restart does today. The
      lease (`trigger:<id>`, 60 s, renewed while the run lasts) is claimed after the in-memory
      check, then `last_run_at` is read again; a node that finds it recent stands down and moves its
      clock on._
- [x] B3.3 The backup scheduler (`crates/sc-backup/src/schedule.rs`): a lease per schedule, and the
      schedule's stored status read again after claiming. Test: two servers write one backup.
      _Done with one lease for the scheduler (`backup-scheduler`), not one per schedule: the
      status of every schedule is one stored value written whole, so one writer keeps it free of
      lost updates across nodes as within one. Test in `crates/sc-server/tests/backup_api.rs`._
- [x] B3.4 The other timers. Go through each and write down whether it needs a lease:
      - the marketing link's scheduled pages and call pruning
        (`crates/sc-server/src/marketing/mod.rs`). Starting a server also resets briefs that are
        "building" (`reset_building`), which would cut off another node's build;
      - the change-log and LLM usage cleanups: deletes that may be harmless twice, but wasteful;
      - the upload and preview sweeps: they may be about this node's own files or memory, and then
        must run on every node;
      - services of installed modules, which run on every node that has the module.
      _Done. What each got:_
      - _scheduled pages: a lease (`marketing-scheduled-pages`) while they are published; the
        briefs are listed after claiming it, and publishing moves a brief off "scheduled", so a
        page is published once. Call pruning: no lease, one `DELETE` before a cut-off._
      - _`reset_building`: a build holds `marketing-build:<brief>` while it runs, and the reset
        leaves a brief whose lease is live. The same for model fits, which boot reaps in the same
        way (`model-fit:<instance>`, `reap_fitting_instances`). Build jobs had a lease already._
      - _change-log cleanup: a lease (`change-log-cleanup`), since two passes at once would delete
        the same files and changesets. LLM usage and access-record pruning: no lease, single
        `DELETE`s, and the pass also refreshes this node's own copy of the access-records switch._
      - _upload sweep: no lease; the rows are shared and each step is harmless twice. Preview
        sweep and the marketing previews' ends: in this node's memory, so on every node._
      - _module services: a lease per service (`module-service:<module>:<service>`, 60 s). One
        node runs it; the others show it as `standby` ("On another server") and take over when
        the lease lapses. Given up after every run, so another node may run it during a
        failure's backoff. There is no way yet for a module to ask for a service on every node._
- [x] B3.5 Stream triggers firing once. Every server subscribes to an outside stream (MQTT, polling),
      so its triggers fire once per server. One node holds the lease for a stream and fires its
      triggers; another takes over when the lease expires. Live subscribers on every node still
      get the elements: either each node keeps its own subscription and only the holder fires, or
      only the holder subscribes and passes elements on (needs B5). The first is simpler; the
      second is needed for a source that allows one connection.
      Streams whose elements start inside a server (`table_changes`, internal streams) already
      fire once, on the node where the element started, and B5 must keep it that way.
      Tests: two servers on one MQTT stream fire a trigger once per message; when the holder
      stops, the other takes over.
      _Done the simpler way: each node keeps its own subscription and broadcasts to its own live
      subscribers; only the holder of `stream:<id>` (30 s, claimed as the stream connects, renewed
      by the supervisor's tick) hands elements to the trigger bridge. A provider says its elements
      start inside the server (`StreamProvider::elements_start_here`: `internal`, `table_changes`,
      `document`) and those fire where they start, with no lease. Elements in the gap between a
      holder stopping and another taking over fire no trigger. The test
      (`crates/sc-stream/tests/supervisor.rs`) uses the scripted provider rather than a broker:
      the tree has no MQTT broker in its tests, and nothing here depends on the provider._

## B4 — The workflow queue

Claiming is already safe for several nodes: the lease on `_fd_runs` and a conditional `UPDATE`.
Another node already hears of a new run through `wakeups` (B2.2). The queue stays in the database;
the bus only wakes it.

- [x] B4.1 Two-node tests of what should already hold: many runs on two engines, each step run once;
      a node killed during a run, which the other continues after the lease expires; a form answered
      on node A for a run that node B started.
      _Done: `crates/sc-workflow/tests/two_nodes.rs`, two catalogs and engines on one database.
      24 two-step runs: every step ran once, both engines took some. A run node A claimed and
      then "died" is finished by B once A's lease has expired, not before. A form answered on A
      resumes a run B started. Writing this found the B4.5 problem below._
- [x] B4.2 A resync makes the engine look again at once, with every driver. Check this path and test it
      with a dropped `wakeups` message.
      _Done: a resync already called `RunWakeups::forget`, but the engine only noticed at its
      next poll. `RunWakeups` now has `changed()`, woken by `forget` and by a `note` of a run due
      now. `DatabaseQueue::wake` waits on it as well as on the poll. This is the same for every
      driver, because the server's bus listener handles every driver's resync the same way. Tests:
      a lost hint plus a resync wakes a queue polling once an hour, and a hint of a run due now
      wakes it. A run due later does not. Waking at once exposed a race: `start_run` saved a new
      run with no lease and drove it inline, so an engine woken by that save drove every step a
      second time (caught by `sc-server`'s `tutorial_workflows`). A run started inline is now
      claimed (`inline-start`, `INLINE_LEASE_SECONDS`) before it is saved, as `resume_run` and
      `retry_run` already were._
- [x] B4.3 Lengthen the trust window (five minutes, `crates/sc-catalog/src/wakeups.rs`) while the bus is
      connected, and keep it as it is with `bus = "off"` or while the bus is down.
      _Done: `DatabaseQueue::trust_window` is one hour (`BUS_RESCAN_SECONDS`) while a bus that
      reaches other processes (not `in-process`) reports itself connected. It goes back to five
      minutes with no bus, or while the bus is down. A window set with `with_rescan` is kept._
- [x] B4.4 Cancelling a run on node A stops it on node B: check what happens today, and publish a hint
      if the other node would otherwise finish the step and carry on.
      _Done. Before this, a node driving a run wrote each step back unconditionally. A cancel on
      another node (or on the same node) was overwritten, and the run carried on. Now the driver's
      write is made only onto a run that is still `running` or `waiting` (`RETURNING id` says
      whether it matched). If it did not, the step's own rows are rolled back and the drive stops
      with the new `Advanced::Stopped`. `cancel_run` writes only the ending, onto a live row, so it
      cannot roll back a step recorded since it read the run. No bus hint is needed: the node
      finishes the step in flight and then stops. A hint that interrupted the step itself could
      come later if long steps need it._
- [x] B4.5 Spreading the work: many due runs wake every node at once, and each tries to claim them. Measure
      it, and limit a claim to what the node can start. The running node's name is already
      recorded for the operator.
      _Done (`crates/sc-workflow/src/queue.rs`): a claim reads twice its batch of due runs and
      stops once it holds what it can start, so a server that loses the race for the oldest runs
      carries on down the list instead of coming away with nothing. A server starts every run it
      claims, so a run at the back of a batch no longer loses its lease to another server while
      it waits. Covered by the two-engine test in `sc-workflow/tests/two_nodes.rs` (both engines
      take some of the 24 runs, each step once)._

## B5 — Pushes between nodes

A live socket on node A gets what happened on node B. Today every item here stays inside one process.

      _Done. Measured in `two_nodes_woken_together_each_fill_their_batch`: two queues asked for
      4 each at once over the same 16 due runs, and before this change B came away short every
      time. A claim now reads twice the batch and stops once it holds a batch, so a lost race
      moves on down the list. A second problem was found: `tick` drove its batch one run after
      another, renewing only the lease of the run in hand, so a run at the back of a slow batch
      could lose its lease to another node while still claimed here. The claimed runs are now
      driven together (`join_all`), so a claim is never more than the node starts._
- [x] B5.1 The outbox and the node list (§5): `_fd_live_outbox` and `_fd_nodes`, made by the bootstrap;
      topic `live`; pruning; what each node listens to. Measure the cost of a write with and without
      a second node. Tests: a single server writes no outbox rows; a lost hint is made good; pruning
      past a node's position tells its subscribers to reload.
      _Done: `sc_bus::LiveOutbox` (`crates/sc-bus/src/outbox.rs`), installed by `serve`
      (`Catalog::install_live_outbox`). A node's id is its bus origin. It heartbeats `_fd_nodes`
      (10 s, a node gone after 30 s) with the topics it listens to, and writes a push only when
      another node listens to its topic. It queues and batches the writes (500 per insert) and hints
      `live {"seq"}`. The reader polls every second as a backstop and treats a gap like the polled
      bus does. Rows kept five minutes. A lost row, a full queue or an element over 256 KiB is a
      loss marker that tells the subscribers to reload. The reader's floor is taken before the node
      announces anything, so nothing written for it can fall before it. Measured
      (`the_cost_of_a_push`): about 1 µs a push with no peer, 3.3 µs to queue with one, 2,000
      elements written in about 50 ms and relayed within 80 ms. Too cheap to need B6.3._
- [x] B5.2 Server-driven UI pushes: `table_changes` streams and internal streams (the `publish` action,
      `live.publish`). Elements are relayed after commit. Ownership, filters and the
      `insert`/`enter`/`leave` decision (`crates/sc-live/src/changes.rs`) are worked out on the
      receiving node, which needs the old image too. A relayed element fires no trigger.
      Tests, with two servers: a row written on B reaches a subscriber on A; a row the subscriber may
      not read never does; a stream trigger fires once.
      _Done: `crates/sc-live/src/hub/relay.rs`. Outbox topics `changes:{op}:{table}` (the
      `{op, key, row, old}` the hub builds) and `publish:{stream}` (`{topic, value, source}`). The
      hub listens to exactly the topics its subscriptions need, and observes a write while any node
      wants it, reading the old image. The receiving hub hands the element to its own running stream
      (`RunningStream::publish_relayed`, broadcast only, no triggers), so its fan-out decides.
      The writing node feeds every stream of its own that carries a write another node wants,
      subscribed to there or not, so the trigger fires once, on the writer. A loss is
      `Command::Lost` on the fan-outs concerned, i.e. `lagged`. Tests: `sc-live/tests/two_nodes.rs`._
- [x] B5.3 Collaborative documents (`crates/sc-live/src/docroom.rs`). Two nodes with one document open
      lose nothing today, because persisting merges, but each sees the other's edits only when it
      persists. Relay each edit to rooms for the same document on other nodes. Edits merge in any
      order, so a repeat is harmless; after a gap the room re-reads the stored document.
      Test: two editors on two servers see each other's text within a second and end up equal.
      _Done: a room listens to `doc:{stream}:{key}` and pushes each edit applied there (a member's
      or `live.document`'s). The receiving room applies it, sends it to its members and does not
      persist it: the room where it was made does. A room that opens asks the others for what its
      stored copy lacks by pushing its state vector, and each answers with the difference. A node
      that was not heard announcing yet still gets the answer (`LiveOutbox::push_anyway`). After a
      loss the room merges the stored document and asks again, at most every 5 s, so an answer too
      big to relay cannot loop. Test: `two_editors_on_two_servers_…` in `sc-live/tests/two_nodes.rs`,
      including text typed before the second editor opened the note._
- [x] B5.4 Presence (`crates/sc-live/src/presence.rs`): each node publishes its own members of a room, and
      a room's list is the sum over nodes. Members of a node that has not been seen for a while are
      dropped. Member changes are batched. Test: a node that is killed disappears from the list.
      _Done: each node pushes its own members of each room it has members in, whole, on
      `presence:{stream}:{topic}`, at most every 250 ms when they change and again every heartbeat;
      a node new to the room is pushed the list at once, and a lost relay asks the others for
      theirs. The receiving node diffs against that node's last list into the usual
      joined/left/updated events. A node's list not renewed for the node ttl is dropped. Only kept
      for rooms the receiving node has members in. Test: `two_nodes.rs`,
      `a_member_on_one_server_is_listed_on_the_other_until_that_server_dies`._
- [x] B5.5 Chat (`crates/sc-server/src/chat.rs`, and the application agents' SSE): a turn belongs to the
      node and the connection that started it, and stops when that connection closes. Two steps:
      - a turn that keeps running without its client and can be rejoined (TECHNICAL_DESIGN §11
        leaves this "for when it is needed");
      - rejoining it, or stopping it, from another node: its events go through the outbox.
      Without the first step there is nothing to relay, so it comes first. The rule that a dropped
      connection stops the turn must stay the default for existing applications.
      _Done for the admin chat socket (`crates/sc-server/src/live_turns.rs`, `chat.rs`): a turn runs in
      a task of its own and its events go through a `LiveTurn` (a replay for rejoiners, every
      follower, and the outbox on `chat:{run}` when another server follows it). `start` with
      `keep_running: true` leaves a turn running when the socket closes; without it, closing stops
      the turn as before. A `start` on a run whose turn is running rejoins it (`rejoined`, then the
      replay here, or the events from now on from another server), and `abort` stops it — on
      another server through `chatctl:{run}`, which the running server listens to (that is also how
      the other server knows the turn is live; one whose server stops being heard from ends with a
      `done` read from the row). Tests: `agent_chat.rs`,
      `a_turn_kept_running_is_rejoined_from_a_new_socket_and_stopped_there` and
      `a_turn_on_one_server_is_followed_and_stopped_from_another`. **Not done:** the application
      agents' SSE keeps its rule (the response going stops the turn) and has no rejoin yet; it
      needs a `…/runs/{id}/live` route with the owner check, over the same `LiveTurns`._
- [x] B5.6 The admin interface's own sockets (Observe, checklists, build and fit progress): list which show
      something that only happens on one node, and for each either relay it or name the node shown.
      _Done. Each, and what it does with several servers:_
      - _**Observe** (`observe.rs`): relayed. The screen counts as a subscriber (`LiveHub::observe`),
        so the values published and the rows written on the other servers reach it; `ready` names
        the server (`server`, the lease holder, when an outbox is installed; null on one server) and
        the screen shows "On server …", because its status, counters and replay are that server's.
        Test: `two_nodes.rs`, `an_observe_screen_on_one_node_sees_a_value_published_on_the_other`._
      - _**Target builds** (polled over HTTP, not a socket): the row is what the other servers read,
        and two things were wrong. A server that started ended every local build still running,
        another server's included; and a cancel on another server ended the row but not the build.
        A local build now holds a 15 s lease on its row, renewed every 5 s by the server building it
        (`sc_app::renew_local_build_job`, `target_builds::keep_local_build`). A build whose server
        stops renewing fails when next read; the bootstrap ends only rows from before leases; and
        a renewal that finds the row ended stops the build. Tests: `local_build_jobs.rs`._
      - _**Fit progress** (`fit_progress.rs`): already reads the instance's row, so it works from any
        server._
      - _**Checklists** and **Send test email**: the socket is the run, on the socket's server, and the
        outcome is recorded; nothing to relay._
      - _**Terminal** and **language server**: a process on the server the socket is on, in the
        store's local path. A server without that path refuses, as before. OPERATIONS.md says
        such a store is one server's._
      - _**Chat**: B5.5._

## B6 — A Redis driver

- [x] B6.1 `BusDriver` over Redis publish/subscribe, for a deployment that already has Redis:
      `bus = "redis"` and a connection URL in `feldspar.toml` (a secret: never logged or shown in
      `/health/ready`). It is never picked by `auto`. Reconnects with backoff, with a resync after
      each, as `NOTIFY` does. Choose whether `_fd_bus` stays behind it, as it does behind `NOTIFY`.
      The channel name includes an id of the database, so two installations can share one Redis.
      Tests: the shared driver tests run against Redis, skipped with a message when there is none;
      a killed connection gives a resync, and delivery again.
      _Done: `crates/sc-bus/src/redis.rs`, a small RESP2 client over tokio TCP (`AUTH`,
      `SUBSCRIBE`, `PUBLISH`, `PING`; no new dependency). **`_fd_bus` stays behind it**:
      `bus = "redis"` is `RedisDualDriver` (`redis+poll`), which writes the row and then publishes
      on Redis. So losing Redis costs speed and never a hint, a command that cannot reach Redis
      still reaches the servers, and a reconnect needs no resync. `RedisDriver` (`redis`) is Redis
      alone and resyncs after each reconnect. Backoff 100 ms → 5 s; the subscription pings every
      15 s and reconnects when a ping goes unanswered. The channel is `feldspar_bus:{id}`, the id
      made once in `_fd_database_id` (additive, made by the driver the first time it is used). The
      URL is `redis_url`, a `Secret`; `RedisUrl`'s `Debug` and its errors never repeat it.
      `rediss://` and Unix sockets are refused with a message saying to use a private network or a
      TLS tunnel. Tests: `sc-bus/tests/redis.rs` (delivery within 100 ms; `CLIENT KILL` gives a
      resync, then delivery again; a lost publishing connection is replaced; two `redis+poll`
      servers get one copy each and no resync after a kill; with Redis unreachable the table
      delivers; the channel is per database), `a_logout_reaches_the_other_node_with_redis`
      (`sc-cli`), and the config test in `sc-cli/src/db.rs`. They use `$SC_TEST_REDIS`, else
      `127.0.0.1:6379`, and say "skipped" when there is none._
- [x] B6.2 The CLI publishes through the same driver, and a node with a different `bus` setting is
      noticed: nodes on different drivers do not hear each other. Show it in `/health/ready`.
      _Done: every command installs the bus of the file's `bus` (and `redis_url`), so the CLI
      already publishes on the servers' driver, and `flush` waits for the Redis publish too. Each
      server now records its driver in `_fd_nodes.bus` (a nullable column, added by the bootstrap
      after checking it is missing, so no lock is taken when it is there). `sc_bus::hearing` says
      how two drivers hear each other: at once (a fast route in common), through the table only
      (both read `_fd_bus`, e.g. `redis+poll` and `notify+poll`), or not at all (`poll` and
      `notify`, or `off`). A server warns once for each node on another driver, and
      `/health/ready` lists `bus.others`: `{id, bus, hearing}` for each other live server (`bus`
      null for one of an older release). Tests: `a_node_on_another_bus_is_shown_with_how_it_is_heard`
      (`sc-bus/tests/outbox.rs`, with a node table of the release before), the SQLite column
      upgrade, `two_drivers_hear_each_other_by_a_route_in_common`, and
      `ready_shows_the_other_servers_and_their_buses` (`sc-server`)._
- [x] B6.3 If B5.1's measurements call for it: the live outbox in Redis (a capped stream) instead of a
      table. State stays in the database. Losing Redis costs speed, never data.
      _Not needed: B5.1 measured about 1 µs a push with no other server, 3.3 µs to queue one with
      a peer, and 2,000 elements written in about 50 ms (batched 500 to an insert) and relayed
      within 80 ms. The table is not the bottleneck, and keeping it means one fewer place a push
      can be lost. The hint that the outbox has rows rides on the bus, so under `bus = "redis"` it
      already goes through Redis._
- [x] B6.4 OPERATIONS.md: when Redis is worth having, and the setting.
      _Done: OPERATIONS.md §8.7 gains the `redis` row, "Give every server and the command line
      the same `bus`" (and what `/health/ready` shows), and "When Redis is worth having" (a
      pooler in transaction mode, many servers, Redis already there; the settings; what losing
      it costs; TLS not supported). New §8.8 "Running several servers": what each server needs
      (the same environment, **the same `secrets.key`**, the same release), the load balancer
      (health checks, WebSockets), what is shared and what is on one server's disk (local file
      stores, modules, the IDE's terminal and language server, local builds), and that sticky
      sessions are needed only for those (the admin host, and an application on a local-disk
      store). TECHNICAL_DESIGN §8.1, §10.3, §14.10 ("Several
      servers") and §16 brought up to date._
## B7 — Later: what multi-node needs besides this

Listed so it is not mistaken for done. Each gets its own TODO when it is picked up.

- [ ] B7.1 Module installs on every node.
- [ ] B7.2 File stores on a shared disk or object storage.

The section in OPERATIONS.md on running several servers (the load balancer, what is shared, what is
not) is §8.8, and TECHNICAL_DESIGN §8.1, §10.3, §14.10 and §16 are up to date (B6.4). Update them
when B7.1 or B7.2 lands.
