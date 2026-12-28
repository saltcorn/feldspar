# Security events

Feldspar writes a **security event** to stderr for each thing an operator, or a monitor such
as BoxKeeper, may want to act on: a wrong password, a refused token, a flood of either, and,
when the access log is on, each finished request. This document is the schema. A monitor reads
it, and a test (`crates/sc-events/tests/documented.rs`) checks that every event type the code
can write has a section here.

Under systemd stderr is the journal, so the events are in `journalctl -u feldspar`. See
[OPERATIONS.md §15](OPERATIONS.md#15-security-monitoring) for reading them, how long the
journal keeps them, and the database role.

## The line

One JSON object per line, starting with the marker:

```json
{"feldspar_event":1,"type":"login_failed","time":"2026-12-28T10:15:02.120Z","request_id":"5c8637f000000010","client":"203.0.113.7","account":"h:5b1e0c9a4f3e2d1c7b6a5f4e3d2c1b0a","status":401,"route":"/api/login","app":"shop"}
```

- **`feldspar_event`** is the schema version, now `1`. It always comes first, so
  `grep '"feldspar_event"'` finds the events among the ordinary log lines. Within a version no
  field is renamed, retyped or given another meaning. A new field or a new event type is not a
  new version, so a reader must ignore what it does not know.
- **`type`** is one of the types below.
- **`time`** is UTC in RFC 3339, to the millisecond.
- **`request_id`** is the id of the request the event was raised in. It is the same id as the
  response's `x-request-id` header, and the one an error message tells an application's user to
  quote. Absent outside a request.
- **`client`** is the client's address as the throttle sees it: the socket's peer, or, behind
  a proxy listed in `trusted_proxies`, the address that proxy reports. Absent when unknown (an
  in-process call).
- **`route`** is the request's path without its query string, cut to 200 bytes.
- **`app`** is the subdomain of the application the request reached. Absent on the admin host.
- **`account`** is a **pseudonym** for a person: `h:` and 32 hex digits, an HMAC-SHA-256
  under a key that belongs to this installation (`security_event_pseudonym_key` in the config
  table, made the first time `feldspar` starts). It is stable, so two events about one account
  carry the same value. It cannot be reversed without the key, and the same email on another
  installation gives a different value. `feldspar user find h:…` prints the user it names.
  There are two inputs: an account's id, for events about a known user, and the email **as
  typed** (trimmed, lower-cased) for a failed sign-in, which may name nobody. The email itself
  is never written, because people type passwords into it.
- **`status`** is the HTTP status the request was answered with, when the event is about one.
- **`by`**, on an act of administration, is the pseudonym of the account the request was signed
  in as: who did it, where `account` is whom it was done to. Absent when the act was not a
  request's (the `feldspar` command run on the host, a boot).
- A field with no value is left out, never written as `null`.

An event **never** carries a password, a token, a cookie, a query string, a request or
response body, a row's values, SQL text or a bound value.

### Limits

Each `(type, client)` pair is limited to **10 events a second**. What is left out is counted:
when that pair next writes, a `suppressed` event comes first and says how many were dropped.
A flood of wrong passwords therefore costs a line or two a second, not the disk. The `request`
and `hello` events are not limited.

Raising an event never waits for the disk. It puts the line on a queue of at most 10 000 lines,
which a thread of its own writes to stderr. When the queue is full, because stderr is blocked,
the line is dropped and counted, and the next line written is a `dropped` event that says how
many. A `feldspar` command waits up to two seconds for the queue to empty before it exits.

## Event types

### `hello`

The first event of a `feldspar serve`, before it listens. Fields:

- `version`: Feldspar's version.
- `schema`: the database schema it runs: the id of the newest migration it knows, which the
  start has just applied.
- `signals`: every event type this build can write.
- `access_log`: whether `request` events are on.
- `pseudonyms`: whether `account` will be filled in.
- `pid`.

A monitor can tell from `signals` that the absence of an event means none happened, not that
the binary is older than the event.

### `suppressed`

Events of one type from one client that the limit left out. Fields:

- `of`: the type.
- `client`.
- `count`: how many.

### `dropped`

Events the queue had no room for, because stderr was not being read fast enough. Fields:

- `count`: how many lines were lost since the last `dropped`.

A `dropped` event is a gap in the record: whatever the lost lines said is not known.

### `request`

One per finished request, only with `access_log = true` (in `feldspar.toml`) or
`serve --access-log`. `feldspar setup` writes `access_log = true` for a production instance.
Without the key it is off. Fields:

- `client`, `method`, `route`, `status`.
- `duration_ms`.
- `bytes`: the response's `Content-Length`, when it has one.
- `upgraded: true` for a WebSocket or other upgraded connection. Its event is written when the
  upgrade is answered (`status` 101), not when the connection closes.

### `login_failed`

A sign-in with a wrong email or password, through any login: the admin's `/api/login`, an
application's REST `/api/login`, an application's sign-in page, and the OIDC provider's
password step. Fields: `client`, `account` (from the email typed), `status` (401).

### `login_throttled`

A sign-in refused before the password was checked, because the client's address or the email
has had too many failures (10 per email in 15 minutes, and a per-address budget). Also a second
factor refused for too many attempts. Fields: `client`, `account` (absent for a second factor),
`status` (429).

### `second_factor_failed`

A wrong one-time code or recovery code after a correct password. Fields: `client`, `account`
(from the user's id), `status` (401).

### `api_token_refused`

A request carrying an application API token (`Authorization: Bearer fsat_…`) that was refused.
Fields:

- `app`, `client`, `status` (401).
- `reason`: Feldspar's sentence. It says whether the token is unknown, revoked, expired, for
  another application, or whether the application accepts no tokens. It never contains the
  token.

### `signup_throttled`

A sign-up refused because the client's address has made too many accounts (5 an hour). Fields:
`client`, `status` (429).

### `reset_throttled`

A password-reset request refused for too many requests from the address or for the email.
Fields: `client`, `account`, `status` (429).

### `session_started`

An administrator's session began: an IDE terminal, a command a coding agent ran, or a script an
unsafe module ran. These are the processes a person controls directly, so each one is recorded,
whether or not anything went wrong. Written by whichever process started it: the session
runner (`feldspar runner`, so also in `journalctl -u feldspar-runner`) when `runner` in
`feldspar.toml` names its socket, the server otherwise. Fields:

- `kind`: `terminal`, `agent` or `unsafe_module`.
- `account`: the administrator (a pseudonym). Absent for an unsafe module's run with no
  administrator behind it (a trigger).
- `app`: the application the request that asked for it reached, when there was one.
- `pid`: the process, which leads its own process group and session.
- `runner`: `runner` or `in-process`.

### `session_ended`

The same session ended. Fields: those of `session_started`, and:

- `duration_ms`: how long it ran.
- `ended`: how it ended. `exit N` or `signal N` for a program that exited; `timeout` for one
  stopped at its limit; `disconnected` when the server's connection to the runner closed
  first (the browser went away, the server stopped); `stopped` when the server ended it
  before it exited.

### `login`

A session began: someone signed in, or an administrator or the system made a session for
someone. Written for every session, at the moment it is made. Fields:

- `account`: whose session it is.
- `scope`: `admin` (the admin host), `app` (an application) or `impersonated` (an
  administrator looking at an application as someone else).
- `how`: `password`, `second_factor` (a password and a second factor), `identity_provider`
  (single sign-on), or, for a session made without a sign-in, what made it: `become_user`,
  `impersonation_link`, `check_user_for_agent`, `first_user`, `admin_handoff`,
  `agent_call_api`, `agent_browser` or `cli`.
- `by`: for `become_user`, `impersonation_link` and `check_user_for_agent`, the administrator
  who did it.
- `role`: the account's role id (1 is administrator).

### `admin_created`

An account became an administrator. Fields:

- `account`: the account.
- `how`: `created` (a new account with the administrator role), `first_user` (the first
  account of an installation) or `promoted` (an existing account's role changed to
  administrator; a `role_changed` event says the same).
- `by`: who did it, when it was a request.

### `role_changed`

An account's role changed. Fields:

- `account`, `by`.
- `from`, `to`: the role ids before and after.

### `user_disabled`

An account was disabled or enabled again. Fields:

- `account`, `by`.
- `disabled`: `true` when it was disabled, `false` when enabled.

### `second_factor_changed`

An account's second factor changed. Fields:

- `account`, `by`.
- `change`: `enabled`, `disabled` or `recovery_codes` (new recovery codes made).

### `api_token_created`

An API token was made. Fields:

- `account`: whose token it is; `by`: who made it, when it was a request.
- `token`: the token's id (never the token).
- `kind`: `application` (a token for one application's API) or `module_routes`.
- `application`: the application's id, for an application token.
- `expires`: when it expires, when it does.

### `mcp_token_created`

A token for the MCP endpoint was made. Fields: those of `api_token_created`, with `kind`
`mcp`.

### `module_installed`

A module was installed or upgraded: new code the server runs. Fields:

- `module`: the package's name; `version`: its version.
- `language`: `javascript` or `python`.
- `source`: `npm`, `pypi`, `bundled` or `local`.
- `upgrade`: `true` when a module of that name was already installed.
- `by`: who installed it, when it was a request. A `feldspar module install` has none.

### `code_changed`

Code the server runs was saved or deleted. Never its text. Fields:

- `kind`: `trigger`, `code_library` or `custom_query` (an application's custom SQL query).
- `id`: the trigger's or library's id; for a custom query, the API's mount and the query's
  name (`/api/top_customers`).
- `change`: `saved` or `deleted`. A custom query is reported only when its SQL, parameters,
  method or path changed.
- `app_id`: the application it belongs to, when it belongs to one.
- `by`.

### `config_changed`

What an application serves changed, so new statements, new query fingerprints and new routes
are to be expected from now on. A monitor that learns what is normal uses this event to tell a
deployment from an attack. Fields:

- `cause`: `deployment` (an application was mounted again: a build, a deployment, its tables
  changed under it), `application` (its settings were saved), `trigger`, `code_library` or
  `schema` (a table was created, changed or dropped).
- `app`: the application's subdomain, when the change is one application's. `app_id` instead
  for a code library.
- `routes`: for `application`, the routes of the custom queries the save changed, when it
  changed any.
- `table`, `change` (`created`, `changed`, `dropped`): for `schema`.
- `by`.

### `db_error`

Statements the database refused as malformed: SQLSTATE class `42` (syntax error or access rule
violation, such as `42601` syntax error and `42703` unknown column) and `22P02` (invalid text
representation). Many of these from one route are what an injection probe looks like.
Counted, not written one by one: one event per (application, route, SQLSTATE) per minute in
which any happened. Fields:

- `sqlstate`: the code.
- `count`: how many in that minute.
- `app`, `route`: where they came from, when it was a request.
- `since`: the start of the minute counted.

### `query_fingerprint`

A statement of a new shape ran on a route for the first time since the server started. Only
statements an administrator wrote are fingerprinted: custom SQL queries and code bodies'
`db.sql()`. The statements Feldspar generates vary with filters and sorting and are left out.
The shape is the statement with its values taken out: comments removed, every literal and
placeholder replaced, `IN (…)` lists and multi-row `VALUES` reduced to one form. A statement
built by pasting values into its text has a new shape for each value, and parameterised
statements do not. So a new fingerprint on a route that has not been redeployed (no
`config_changed`) is worth a look. Fields:

- `fingerprint`: `q:` and 32 hex digits, an HMAC of the shape under the installation's key
  (the one `account` uses). It cannot be turned back into the statement.
- `source`: `custom_query` or `code`.
- `app`, `route`.

A process announces at most 100 000 (application, route, fingerprint) triples. After that,
shapes are only counted.

### `query_count`

How many times each fingerprinted statement ran in an hour. One event per (application, route,
fingerprint) per hour in which it ran. Fields:

- `fingerprint`, `source`, `app`, `route`: as for `query_fingerprint`.
- `count`.
- `since`: the start of the hour counted.

### `read_volume`

How much of a table one account read through one route in an hour. One event per (account,
application, route, table) per hour in which it read anything. It is written when the hour ends,
not for each request. Rows read through the REST API are counted, on both the ownership-formula
path and the RLS path, and so are files downloaded from a row's field. Fields:

- `account`: the reader's pseudonym, or `anonymous`.
- `app`, `route`, `table`.
- `requests`: list reads. `rows`: rows they answered.
- `downloads`: files downloaded, counted apart from reads because a download is an export.
- `distinct_records`: how many different rows were read or downloaded. At most 10 000 are
  remembered; past that, `distinct_records_capped` is `true`.
- `longest_sequence`: the longest run of single-row reads where each id is one more or one less
  than the last.
- `sequential`: `true` when that run is 20 or longer. Someone counting through ids looks like
  this, and normal paging does not.
- `since`: the start of the hour counted.

Nothing is counted before the server has set the pseudonym key, and nothing outside a request.

### `outbound`

Outbound HTTP requests per destination in an hour. One event per (application, host) per hour in
which a request went there. It is written when the hour ends. Counted: every request made through
Feldspar's own HTTP clients (`sc-net`), which code bodies' `fetch`, webhooks, agents' HTTP tools,
MCP servers and Microsoft Graph email go through. **Not counted:** a module's own process, SMTP,
terminals and agents' shells. Host-level counting covers those. Fields:

- `app`: the application whose request made the call, absent for background work (a scheduled
  trigger, a queue).
- `host`: the destination host, lowercased.
- `requests`: requests started.
- `bytes_received`: bytes of the answers read in full or until refused as too large. A request
  whose answer the caller did not read counts no bytes.
- `since`: the start of the hour counted.

### `statement_slow`

A statement that ran longer than the limit while an application's request was being served
(PostgreSQL). The limit is 30 seconds. In this release nothing is stopped: the event, and a
warning in the server log, say what a `statement_timeout` would have stopped once it is enforced.
Statements run for admin work, migrations, backups and background tasks have no application, so
they are not reported. Written once per statement, subject to the usual per-second limit. Fields:

- `app`: the application.
- `route`: the route that was served.
- `elapsed_ms`: how long the statement took.
- `limit_ms`: the limit it passed.
- `fingerprint`: the statement's fingerprint, as in `query_fingerprint`. Absent before the
  server has a pseudonym key.
- `enforced`: `false` in this release. When `true`, the statement was stopped.

### `row_budget_exceeded`

An account read more rows, or downloaded more files, from one application in an hour than its
budget. The budgets are 100,000 rows and 1,000 files. The count is the account's across all of the
application's routes and tables, from the same reads as `read_volume`. Written once per account,
application and budget per hour, when the budget is first passed. Nothing is refused in this
release. Fields:

- `account`: the account's pseudonym, or `anonymous`.
- `app`: the application.
- `budget`: `rows` or `exports`.
- `limit`: the budget.
- `spent`: the count when it was passed.
- `since`: the start of the hour.
- `enforced`: `false`. Refusing with `429` is a later setting.

### `access_records_changed`

Access records (who read which row, TECHNICAL_DESIGN §14.13) were switched on or off. A
monitor watches for them being switched off just before a large read. Fields:

- `table`: the table, when one table's switch moved; or `scope`: `instance`, for the
  instance-wide `access_records_enabled` setting.
- `enabled`: `true` or `false`.
- `by`.

### `access_records_read`

Somebody read the access records: who reads who saw what is itself worth recording. Fields:

- `table`, and `row` (the row's key) for a row's "Seen by"; or `account`: the pseudonym of
  the account whose "Rows seen" were read.
- `surface`: `admin` (the admin interface or API), `code` (a code body), `rest` (an app's
  generated client), `mcp` or `cli`.
- `records`: how many were returned.
- `by`: absent for `feldspar report access`, which reads as the console's administrator and
  has no account. Its `surface` is `cli`.

### `access_records_deleted`

An admin deleted access records explicitly (retention's pruning is not reported). Fields:

- `table` and/or `account` (a pseudonym): whose records.
- `records`: how many went.
- `by`.

### `sessions_revoked`

An operator ended an account's sessions with `feldspar user end-sessions` (SM7.4): every
signed-in browser and open live connection of the account, on every server against the
database, at once. Fields:

- `account`: whose sessions.
- `sessions`: how many sessions were ended.
- `tokens`: how many API tokens were revoked with them (`--revoke-tokens`), `0` otherwise.
- `surface`: `cli`.

### `app_switch_changed`

An application, its writes or one of its routes was switched off or on again (SM7.5), by
`feldspar app disable|enable|read-only`, `feldspar route disable|enable` or the admin
interface. Only a change is reported: switching off what is already off writes nothing.
Fields:

- `app`: the application's id.
- `switch`: `disabled` (every request is answered 503), `read_only` (every request that
  could write is answered 503) or `route` (one path and everything below it).
- `route`: the path, for `route`.
- `on`: `true` when it was switched off (the switch is on), `false` when it was undone.
- `reason`: what the operator gave with `--reason`, when they gave one.
- `by`: the administrator, for a change made in the admin interface; `cli` for the command line.

### `bus_resync`

How often a process re-read everything because the message bus (TODO-bus) may have lost
messages: a gap in the poll driver's sequence, a `LISTEN` connection that dropped and came
back, a subscriber that fell behind. One event per driver per hour in which any happened. It is
written when the hour ends. A few a day are normal (a database restart, a network blip); a
steady count means the bus is not doing its job and every node is falling back to its backstop
timers. Fields:

- `driver`: `notify`, `poll` or `notify+poll`.
- `count`: how many resyncs.
- `since`: the start of the hour counted.
