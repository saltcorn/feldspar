# The JavaScript code-body API

A JavaScript code body — a `run_js_code` trigger or workflow step, or a custom API query whose
`language` is `javascript` — runs in a sandbox with **its own API**, `db`, which is not an ORM
you know. Do not guess a method: if it is not on this page, it does not exist. (Saltcorn 1's
`Table` and `Field` classes are also in scope, so code ported from v1 still runs, but write new
code with `db`.) The body is the inside of an `async function`: write
statements, `await` every database/network/file call, and `return` the result.

## Choosing where logic goes

Before writing a code body for an application, reach for these in order and stop at the first
that can express it:

1. **A table with access rules**: a minimum role to read and to write, and an **ownership
   formula** (`user_id == user.id`) so each user reads and changes only their own rows. The
   app's generated client then works with no server code, and the server enforces the rules for
   every caller. Do not make tables admin-only and wrap them in code queries. Rules that seem
   to need `asAdmin()` are usually formulas:
   - *Shared with a group*: `owner === user.id || sharesↃdocument.some(s => s.shared_with ===
     user.id)` (`Ↄ` reads the rows of `shares` whose `document` key points at this row).
   - *Append-only* (a log, form submissions): both floors admin, formula
     `_insert && owner === user.id`. The insert's response then carries only the new key.
   - *A deny that binds every role but admin* ("no edits once closed"): floors admin, and the
     whole rule in the formula, roles included: `_read && user.role <= 40 || _update &&
     user.role <= 40 && status !== "closed"`.
2. **A File field** on that table for uploads: stored, served and access-checked with its row.
   For a large file (over the 2 MB request limit) or one with no row, give the application an
   **upload slot** (`update_application`'s `uploads`): resumable, streamed to disk, owned by
   its uploader. Never accept a file as base64 in a code query.
3. **A custom SQL query** (`language: sql`) for a read that is one statement.
4. **A code query or trigger** (this page) only for what the above cannot express: several
   steps, a call out with `fetch`, a password check, a computed status code.

Never hand-write base64, UTF-8 or SHA: the globals below have them. And never copy a helper
into a second query: put it in a **code library** (below) and `lib()` it from both.

## What is in scope

- `row` — the row the event is about (`insert`/`update`/`insert_or_update`/`delete` triggers only; naming it
  anywhere else is a `ReferenceError`). `old` — the row before an update, `null` on insert.
- `user` — the person who caused the event (`id`, `role`, `email`, …), or `null`.
- `payload` — what a directly-run or scheduled trigger was called with, or `null`.

What a **trigger's** body has, by its event:

| event | `row` | `old` | `payload` |
|---|---|---|---|
| `insert` | the new row | `null` | `null` |
| `update` | the row as it now is | the row before | `null` |
| `delete` | the deleted row, as it was | `null` | `null` |
| `none` | — | — | what it was run with: the JSON body of `POST /api/actions/<name>` (or `api.run<Name>(…)`), or the argument of `trigger("name").run(…)` (`null` or `{}` when given nothing) |
| `often`, `hourly`, `daily`, `weekly` | — | — | `null` |
| `login`, `startup` | — | — | `null` (`login`'s person is `user`) |
| `error` | — | — | `{ kind, message, method, path }` |
| `stream` | — | — | the element: `{ stream, value, received_at, source? }` |

"—" means not defined: naming it is a `ReferenceError`, so a `none` trigger reads its input
from `payload`, never `row`. `user` is in scope for every event.
- `context` — in a **workflow step** only: the run's context so far.
- `body`, `query`, `user` — in a **custom API query** only: the request's JSON body, its
  query string, and the caller. There is no `row` or `payload` there. The app's generated
  client method always sends them (`api.myQuery({ anything: 1 })`), declared params or not;
  a declared param is typed in the client and converted and required before the body runs.
  `request` is `{ method, contentType, headers }` (headers lower-cased; cookies and
  credentials removed). A query saved with `body_type: "bytes"` (JavaScript, POST/PUT/PATCH)
  gets `body` as a `Uint8Array` of the raw request body instead, and its declared params come
  from the query string; its client method takes a `Blob`, `ArrayBuffer` or `Uint8Array`.
  A query's body has 5 s unless the query is saved with `timeout_ms` (at most 60000), as a
  `run_js_code` trigger's is; past it the caller gets a 503 `{ "error": "timeout" }`.
  `timeout_ms` does not raise the **one second of computing without an `await`** (Bounds,
  below): that one stops a long parse or loop however long the body may run.
- `db`, `models`, `llm`, `oauth`, `mail`, `html`, `pdf`, `fetch`, `fs`, `trigger`, `modfn`, `console`, `lib` — below.
- `btoa`, `atob`, `TextEncoder`, `TextDecoder`, `crypto`, `httpError`, `response`,
  `ratelimit` — below.

## Bytes, randomness, hashes and passwords

```js
btoa("hi"); atob("aGk=");                               // binary strings, as in a browser
const bytes = new TextEncoder().encode("naïve");        // UTF-8 only
const text = new TextDecoder().decode(bytes);           // { fatal: true } throws on bad UTF-8
const id = crypto.randomUUID();
const nonce = crypto.getRandomValues(new Uint8Array(16)); // at most 65 536 bytes per call
const hex = (buf) => [...new Uint8Array(buf)].map((b) => b.toString(16).padStart(2, "0")).join("");
const sha = hex(await crypto.subtle.digest("SHA-256", bytes));   // also SHA-384, SHA-512
const key = await crypto.subtle.importKey("raw", new TextEncoder().encode(secret),
  { name: "HMAC", hash: "SHA-256" }, false, ["sign", "verify"]);
const sig = await crypto.subtle.sign("HMAC", key, bytes);
const ok = await crypto.subtle.verify("HMAC", key, sig, bytes);  // constant-time
const hash = await crypto.password.hash(body.password);          // argon2id; store this string
const right = await crypto.password.verify(body.password, row.password_hash); // true / false
```

`crypto.subtle` has SHA digests and HMAC only. `crypto.password` hashes off the JavaScript
thread, so it does not count against the one-second slice.

## Status codes (custom queries and triggers called as endpoints)

```js
if (!user) throw httpError(401, "sign in");             // 401 { "error": "sign in" }
throw httpError(409, "taken", { field: "email" });      // 409 { "error": "taken", "field": "email" }
return response({ status: 201, headers: { "x-id": id }, body: { id } });
```

`httpError` takes 400–599. Its third argument is the body; an object without an `error` of its own
gets the message as `error`, which is what the generated client's error says. `response` takes 200–599 and any header except the ones the server
owns (`set-cookie`, the CSP, framing, `content-type` on a JSON body, …), which it refuses. **A refusal the body
did not catch** — a table, file or trigger the caller may not use — **is a 403**
``{ "error": "you may not read `t`", "id": "…" }``. **Any other throw is a 500**
`{ "error": "internal error", "id": "…" }` to callers who are not admins — the query name and
stack go to the server log under that id, and to admin callers. A body stopped by its
timeout, its slice or the heap is a 503 `{ "error": "timeout" }`.

**Bytes and files out.** A `Uint8Array` body is served raw under the `content-type` you name.
A **file handle** is streamed by the server — Range requests, ETag, no size limit, the bytes
never enter the sandbox — named `filename` (default: the file's own) and saved rather than shown
with `download: true`. Save such a query with `response_type: "bytes"`: its client method then
returns a `Blob`, and a GET also gets `<name>Url(params)` for `<img src>`, `<video>` and links.

```js
return response({ body: pngBytes, headers: { "content-type": "image/png" } });
return response({ file: fs("files").open(path), filename: "report.pdf", download: true });
```

**A share link needs no code.** A row that whoever holds its secret may read, and nobody may
list, is an ownership formula over a value the caller presents. Give the table a token column
(`uuid`, unique, default `gen_random_uuid()`) and the formula `_read && token === _request.token`.
The page presents the token, never in the URL's query string:
`createClient({ request: { token } })` sends it as the header `X-Sc-Request-Token` on every call
(and on the live socket), so `api.listShares()` answers that one row, and a File field on it is
served by the row's file route under the same rule. `_request.<key>` may only be compared, with
`===`, with a unique column that is not the primary key and not a number; the server refuses
anything else when the formula is saved. Requests that present a value are rate-limited per
address, automatically, and answered `Cache-Control: private, no-store`.

**A code query presents values with `.withRequest({ … })`.** Code needs to check something a
formula cannot — a password — but it still reads the row as the caller, presenting the token it
was given, so the table's rule decides which row and no `asAdmin()` is needed. A query presents
only what it passes; it does not inherit what its own request presented.

```js
// GET /share, params token (text) and password (text, optional), min_role 100.
// `shares` has the ownership formula `_read && token === _request.token`.
ratelimit.check("share:" + query.token, { max: 5, window: "15m" }); // 6th try in 15 min: 429
const share = await db.shares.withRequest({ token: query.token }).first();
if (!share) throw httpError(404, "no such share");
if (!(await crypto.password.verify(query.password ?? "", share.password_hash))) {
  throw httpError(403, "wrong password");
}
return { title: share.title, body: share.body };
```

Brute force against the password is stopped by **`ratelimit`** — per share, which no per-IP
limit can express. A password in a URL lands in logs and history; where that matters, POST the
password instead. A file handle a query opens as the caller — the default in a query, or
`fs(s).asUser()` — is also checked against the caller when served (a file they may not read is a
404); one opened with `fs(s).asAdmin()` is not, and the query's own code is then the check.

**The owner rule, under the caller's authority.** A file's recorded owner may always read it,
and so may anyone whose role clears the `minRole` of the store, the file and every folder on its
path. The owner grants access; it hides nothing. A file with an owner and no `minRole` is
readable by everyone, so a private upload is `minRole: 1` plus its owner. Writes are stricter:
a file with an owner can be overwritten, deleted, moved or have its metadata changed **only by
its owner** or by `asAdmin()` code, whatever its `minRole`. Deleting a folder that holds another
user's file is refused the same way. A file with no owner follows the `minRole` rule for writes
too.

A write or `mkdir` as the caller records the caller as the owner when the file has none yet. So
the first user to write a file through a query owns it from then on: a settings file several
users update, or a project folder its members upload into, then refuses everyone else's writes
and deletes (`not permitted to access "<path>" in file store <store>`). Write and delete files
that several users share with `fs(s).asAdmin()`, after the query has checked who may: a write as
admin records no owner, so the file stays nobody's. (A file left with no owner is claimed by the
next caller who writes it, so every write to it must be as admin, not only the first.)

An upload slot's **hook** is a code query too (a POST is best). It runs before an upload is
accepted, with `body = { filename, size, mime, slot }` and `user` the uploader; throw
`httpError(403, …)` (or 413, …) to refuse, or return `{ path, meta, min_role }` — all optional —
to choose the file's path inside the slot's folder, extra string attributes, and a stricter role
floor than the slot's `read_role`:

```js
if (body.size > 100e6 && user.role > 40) throw httpError(413, "100 MB at most");
return { path: `${user.id}/${body.filename}`, meta: { project: "apollo" } };
```

Who reads a finished upload is the slot's `read_role`, not the hook's job: `1` (a new slot's
default) is only the uploader and admins, a larger role shares the files with that role, and
`null` leaves them to the store's and folder's floors — every signed-in user, in a folder at the
user role. A file is fetched by URL only where a static dir covers its folder, or through
`/files/serve` in a Saltcorn UI app; otherwise only the app's own queries hand it out, and a query
reading with `fs(store)` (admin) must check who is asking itself.

**A share link to a live document (or a row's topic).** A query saved with `response_type:
"stream"` is not fetched: the generated client opens it over the app's live socket, and the
query ends in `return live.stream(name, key, { write, watch })`. That attaches the caller —
anonymous too, when the query is public — to row `key` of a `document` stream or an `internal`
stream with row topics, which the app must expose. The stream's `min_role` and the table's
ownership rule are **not** applied: the query is the whole access check, as with a file handle.
`write` lets the page edit the document (or publish on the topic). Return anything else, or
throw, and the page is told the stream is unavailable.

```js
// POST /open-pad, params token (text), password (text, optional), min_role 100, response_type stream
ratelimit.check("pad:" + body.token, { max: 5, window: "15m" });
// `share_links` has the ownership formula `_read && token === _request.token`.
const link = await db.share_links.withRequest({ token: body.token }).first();
if (!link || new Date(link.expires_at) < new Date()) return null;
if (link.password_hash && !(await crypto.password.verify(body.password ?? "", link.password_hash))) {
  return null;
}
return live.stream("pad_doc", link.pad, { write: link.mode === "edit" });
```

The query runs again, with the same parameters, whenever a table it read is written (here
`share_links`; add others with `watch: ["audit"]`), whenever the row itself is, and every
minute. A run that no longer returns the same stream and key ends the page's subscription
(`revoked`); a changed `write` makes the page an editor or a reader on the spot. So deleting or
downgrading a link takes effect at once. In React: `useQueryDocument(api.openPad, { token })`
from `live-doc.ts`; elsewhere `api.openPad(params, handlers)`.

## Typed answers and rate limits (custom queries)

**Declare what a query returns.** Save a JSON-answering code query with `returns` (in
`save_api_query`) and its client method resolves to a typed `<Name>Response` instead of
`unknown`. A type is a name — `"string"`, `"int"`, `"float"`, `"bool"`, `"json"` (anything),
`"uuid"`, `"date"`, `"timestamp"` — or `{"object": {"prop": T, …}}`, `{"array": T}`,
`{"optional": T}` (T or null; an optional property may be left out) or `{"union": [T, …]}`:

```json
{ "object": { "id": "uuid", "tags": { "array": "string" }, "note": { "optional": "string" } } }
```

It is a contract for the client and is not enforced on live calls. In a run's preview each
answer is checked and a mismatch is logged as a warning (`$.tags[0]: expected text, got 3`).

**Limits per query.** `rate_limit: { per_ip: "20/min", per_user: "1000/day" }` on a query
answers the call over either with a **429** and `Retry-After`. A **public code query with no
`rate_limit` gets 60/min per IP**; `rate_limit: {}` turns that off. Sign-in and password reset
are throttled by the server itself.

**Limits per anything else: `ratelimit`.** A token bucket per key, in this application's own
namespace (two apps' `"share:abc"` are two counts):

```js
if (!ratelimit.hit("invite:" + user.id, { max: 10, window: "1h" })) return { queued: false };
ratelimit.check("share:" + query.token, { max: 5, window: "15m" }); // throws httpError(429)
```

`hit` counts one and answers `true` while under the limit; `check` counts one and throws
`httpError(429, …)` with `{ error, retry_after }` when over. `max` is the burst and the count per
`window` (`"30s"`, `"15m"`, `"1h"`, `"1d"`, or milliseconds; default `"1m"`); the bucket
refills evenly. Counts are in memory: a restart forgets them.

## `db`: reading and writing tables

`db.<table>` (or `db.table("name")`) is a query. Chain methods build it and **execute
nothing**; a **terminal** executes it and returns a promise. Put `await` in front of the
whole chain.

Chain methods: `.where(cond)` (repeated calls AND), `.select(...cols)`, `.orderBy(col,
"asc"|"desc")`, `.search("words")` (full-text search, as REST's `?search=`: the best match first unless
`.orderBy()` says otherwise, which may name `"relevance"`), `.limit(n)`, `.offset(n)`, `.groupBy(...cols)`, `.aggregate({ n: "count()",
total: "sum(amount)" })`, `.having(cond)`, `.asUser()` (or `.asUser(id)`, one named user), `.asAdmin()`, `.withRequest({ token })` (values presented to the
table's ownership formula as `_request`).

Read terminals: `.rows()`, `.first()` (row or `null`), `.get(id)` (row by primary key, or
`null`), `.exists()`, `.count()`, `.sum(col)`, `.avg(col)`, `.min(col)`, `.max(col)`,
`.iter(batchSize?)` (walk with `for await`).

Write terminals — **the rows to change are always chosen with `.where()` first**:

```js
const created = await db.invoices.insert({ customer: 3, amount: 120 }); // the stored row
await db.invoices.insert([{ amount: 1 }, { amount: 2 }]);               // an array of rows
await db.invoices.where({ id: row.id }).update({ paid: true });        // { updated: 1, ids: [...] }
await db.invoices.where({ paid: false, due: { lt: payload.today } }).update({ overdue: true });
await db.invoices.where({ id: 7 }).delete();                           // { deleted: 1, ids: [7] }
```

To give many rows values of their own, use `updateMany` with each row's primary key. It is one
database call and one transaction, for up to 1000 rows, and each row is still validated, checked
against ownership and fires the table's triggers. If any row is not there, none is changed:

```js
await db.tasks.updateMany([
  { id: 7, values: { position: 1 } },
  { id: 9, values: { position: 2, done: true } },
]);                                                                   // { updated: 2, ids: [7, 9] }
```

There is **no** `db.t.update(id, values)`, `db.t.delete(id)`, `db.t.find()`,
`db.t.findOne()`, `db.t.list()`, `db.t.getRows()` or `db.t.updateRow()`: a read is
`db.t.where({ … }).rows()`. `.update()` takes exactly one
argument (the new values) and `.delete()` takes none; without a `.where()` both throw rather
than touch every row. To read one row by id, use `db.t.get(id)`.

Writes that must land together — all of them or none — go in `db.atomically(fn)`. The function
lists them and must not be `async`; they are made in one transaction once it returns, and the
answer is each write's own answer, in order. A read inside it is refused (read before or after):

```js
const [order] = await db.atomically((db) => {
  db.orders.insert({ customer: 3, total: 120 });
  db.stock.where({ item: 9 }).update({ reserved: true });
});
```

Each write in it is one of the run's 200 database calls (an `insert` of an array, or an
`updateMany`, is one). On the handle of a `db.transaction` the batch is part of that transaction. For more rows than those take, use one `db.sql` statement (below): it is one
call and one transaction, but it fires no trigger and checks no ownership.

When a write needs an earlier one's answer, or a read or `db.sql` belongs in between, use
`db.transaction(async (tx) => { … }, options)`. It commits when the function returns, answering
what it returned, and rolls back when it throws:

```js
const id = await db.transaction(async (tx) => {
  const order = await tx.orders.insert({ customer: 3, state: "paying" });
  await tx.sql("update stock set held = held + 1 where item = $1", [9]);
  const res = await fetch("https://pay.example.com/charge", { method: "POST", body: { order: order.id } });
  if (!res.ok) throw new Error("payment failed");           // nothing above is saved
  await tx.orders.where({ id: order.id }).update({ state: "paid" });
  return order.id;
}, { timeout_ms: 10000, lock_timeout_ms: 2000 });
```

- **Use `tx`, not `db`, for every database call inside, and `await` each one.** `tx` is a `db`
  handle (`tx.asAdmin()`, `tx.sql`, …) that sees the transaction's own writes. `db` is refused
  while the function runs, as is a library or v1 `Table` that uses it: pass `tx` in.
- `fetch`, `llm`, `mail` and `fs` work inside and are **not** undone by a rollback. Rows written
  or locked before such a call stay locked until the function ends, so others wait for them.
- `trigger(...).run()` joins the transaction, as the triggers its writes fire do. A schema change
  still commits on its own.
- Options: `timeout_ms`, how long it may stay open before it is rolled back (the body's own
  `timeout_ms` bounds it too); `lock_timeout_ms`, how long a statement waits for somebody else's
  lock before it throws; `read_only: true`; `isolation`: `"read committed"` (default),
  `"repeatable read"` or `"serializable"` (either of these can throw because of a concurrent
  write: run it again).
- To lock rows before deciding on them: `await tx.sql("select * from orders where id = $1 for
  update", [id])`; add `skip locked` or `nowait` for a queue. To let one run at a time do a job
  without locking rows: `await tx.sql("select pg_advisory_xact_lock(42)::text")`.
- After an SQL error the whole transaction is lost: do not catch it inside and go on.
- `live.document(stream, key)` is not part of the transaction: it opens committed rows only and
  saves what it writes at once. Commit a new row first; in `run_code`, whose body is one
  transaction, append to its document in a second run.
- One at a time in a run, and not nested. In a workflow step or `run_code`, whose body is one
  transaction already, it is a savepoint of it, and takes no `isolation`.

Conditions (`.where()`, `.having()`): an object — `{ status: "open", pages: { gte: 100 },
id: { in: [1, 2] }, due: { gte: start, lt: end } }`, operators `eq ne gt gte lt lte in nin like
ilike is_null` (several on one field must all hold, so two make a range), nested with
`{ or: [...] }`, `{ and: [...] }`, `{ not: {...} }` — or a formula string,
`'status === "open" && pages > 100'`. An empty `in` list matches no row; an empty `nin` list,
which would match every row, is refused.

Joins ride in a read: `"customerⱵemail"` is a column of the row a key field points at, and
`{ n: "remindersↃinvoice.length" }` in `.select()` counts child rows.

Writes go through the row layer: they are validated, coerced, checked against ownership when
they run as a user, and **fire the table's own triggers**.

**Whose authority.** In a **custom query** `db`, `fs`, `models` and `trigger(...)` act **as the
caller** by default: the table's role rules and ownership formula decide every row exactly as on
the row API. A row the ownership formula keeps from the caller is simply absent; a table below
the caller's read floor (admin-only unless its roles say otherwise) is refused outright — the
call throws ``you may not read `t` ``, and a query that lets that escape answers **403** with that
message. `.asAdmin()` (on `db`, a table, one query, a store, a model or a trigger) acts as the
server instead — every row, no rules — so use it only where the query must, and never on a
value the caller chose without checking it; on a table with row-level security it is refused
(below). In a **trigger** (and a server-rendered page) the default is the other way round: it
acts as the server, and `.asUser()` acts as the event's user.

**Each handle has its own authority.** `db.asAdmin()` covers `db` and nothing else: `fs(...)`,
`models` and `trigger(...)` still act as the caller, so `trigger("notify_admin").run()` after
`db = db.asAdmin()` is still checked against that trigger's `min_role` (admin-only when it has
none). Each needs its own `.asAdmin()`. A query whose every access is the server's switches each one:

```js
db = db.asAdmin();                                         // the whole db handle
const store = fs("uploads").asAdmin();                     // a store handle
await trigger("notify_admin").asAdmin().run({ id });       // a trigger handle
const m = (await models.get("churn")).asAdmin();           // a model handle (its write-backs)
```

A `try { … } catch {}` around one of these hides a refusal completely, so test a query as a
non-admin user with the role real users have; as admin every check passes. `run_code` does that
with `user` (an email) or `role`, and `rollback: true`.

**Tables with row-level security: nothing elevates.** On a table with RLS every statement runs
with the authority of whoever caused the work: the user whose request or write started it (and
every trigger that cascades from it), the public role for an anonymous request, everything for
a scheduled or startup trigger. A trigger's or code body's default "act as the server" sees
exactly that there, and `.asAdmin()` on such a table (or on a trigger whose table has it) throws
``` `t` has row-level security, so `asAdmin()` cannot reach it ```. Do not look for a way round
it: state the rule in the table's ownership formula, or ask the person for a trigger that runs
as system. Tables without RLS behave as above.

**Acting as one user: `asUser(id)`.** `.asUser(id)` — an id, or the user's row — on `db`, a
table, one query, a store, a model or a trigger acts as that user, the tables' rules deciding,
row-level security included. It is allowed only when that user holds no more authority than
whoever caused the run: a scheduled trigger or an administrator may name anyone; anybody else
only themselves (`asUser(<an admin's id>)` from a role-80 user's request throws). A job that
acts on each user's behalf should, so the rules decide what each one gets — the nightly
reminder:

```js
// A daily trigger: its default authority is the system's.
for (const u of await db.users.where({ wants_reminders: true }).rows()) {
  const overdue = await db.tasks.asUser(u.id).where({ done: false }).rows(); // u's own view
  if (overdue.length > 0) {
    await trigger("send_reminder").asUser(u).run({ count: overdue.length });
  }
}
```

For what the chain cannot say, raw SQL with `$1` binds, answering the rows:

```js
const top = await db.sql("select owner, count(*) as n from books where pages > $1 group by owner", [200]);
```

The statement is always **one constant string**, and every value goes in the array as a `$n`.
Never build it from values with a template literal (`` `… where owner = '${owner}'` ``) or `+`:
a value inside the statement is SQL injection when it comes from a caller. A save points out
any `db.sql()` call written that way; rewrite it as `db.sql("… where owner = $1", [owner])`.

An array binds to an array parameter, and an object or array to a `json`/`jsonb` one:

```js
await db.sql("select title from books where id = any($1)", [[1, 2, 3]]);
await db.sql("insert into books (title, pages) select title, pages from jsonb_to_recordset($1::jsonb) as r(title text, pages int)", [rows]);
await db.sql("update books b set pages = r.pages from jsonb_to_recordset($1::jsonb) as r(id int, pages int) where b.id = r.id", [rows]);
```

More than 1000 returned rows are refused, `returning` included; to count what a statement changed, use
`with gone as (delete from t where … returning 1) select count(*) as n from gone`.

A Postgres array in the answer is its text (`"{1,2}"`), unless the call asks for arrays:

```js
await db.sql("select owner, array_agg(id) as ids from books group by owner", [], { arrays: true }); // ids: [1, 2]
```

A string bound to `jsonb` is read as JSON text, so a plain string goes through `JSON.stringify`.

`db.sql` does not go through the row layer: no ownership formula, and **a write in it fires no
trigger and reaches no `table_changes` stream**. Prefer the chain for writes. Row history does record it, on a table that keeps one.

**A query is not one transaction.** Each `db` call in a query or trigger commits on its own, so
a body that throws half way leaves what it had written, unless it was made in `db.transaction` or
`db.atomically`; one `db.sql` statement is atomic, and so is a workflow step. (`run_code` runs its body in one, so there
`db.asUser(id)` sees the rows the body has already written. In any other body, writes that must land together need `db.transaction`.) A schema change through
`@feldspar/schema` always commits on its own, whatever it is called from: inside a transaction,
make it before the run reads or writes that table, or it is refused.

**Writing as an import.** `db.asImport()` (or `.asImport()` on one query) makes every write that
follows an import: each statement runs with the setting `sc.import = '1'`, which an application's
own audit trigger can read (`current_setting('sc.import', true) = '1'`) to leave an imported row's
`updated_at` and `updated_by` alone. All of a run's imported writes are one changeset with source
`import` in row history. They are still recorded there, because offline devices sync from the
same log. It composes with the authority: `db.asAdmin().asImport().sql("update …", [...])`.
`set_config` itself stays refused in `db.sql()`.

**Who read a row: access records.** On a table that records who reads each row (the table's
"Record who reads each row" setting), `db.<table>.seenBy(key, { since, until, limit })` answers
who read that row, and `db.<table>.seenByUser(userId, { since, until, limit })` which of the
table's rows an account read; `since` and `until` take a `Date` or an ISO time. Both answer
`{ records: [{ user_id, user_email, table, row, way, hour, first_at, last_at, reads, route,
application_id }], incomplete: [{ hour, lost }] }`, newest first. A record is one account reading
one row one way within one hour; `incomplete` names the hours in which reads past the recorder's
cap were dropped. They are asked at the body's authority: a caller below the table's
access-records role is refused, and below the admin sees only rows it may read now. Each call is
itself recorded as a security event.

## `models`: a fitted model

`models.get(name)` answers a **handle** on the model's active fit (or `{ fit: id }`'s). Every
call on the handle uses that fit, even if another is activated meanwhile.

```js
const m = await models.get("House prices");
m.name; m.provider; m.table; m.outcome;     // outcome: { outcome: "regression", label: "price" }
m.fit;                                      // { id, name, status, active, created, error,
                                            //   warnings, metrics, parameters }
const price = await m.predict(row);         // → 312000 | "spam" | 3 | [0.1, …]
const prices = await m.predict([r1, r2]);   // one request, answers in row order
const p = await m.predict(row, { detail: true });   // { value, probability } (for a class)
```

A row carrying the table's primary key is read **through the model's dataset** by that key,
so its join paths and aggregations are computed as they were when the model was fitted. This
works even for a row the dataset's filter excludes. A row without a key must supply every
feature column, or it is refused naming the missing one.

A **posterior** (a Bayesian model) also has its draws, their summary and a write-back.
Elements are chosen by the database's **keys or labels**, never by a position:

```js
const r = await models.get("Radon");
r.variables;                                            // what the fit drew
const alpha = await r.draws("alpha");                   // every county, every chain
// { dims: [85], axes: ["counties"], labels: [["Aitkin", …]], keys: [[27001, …]],
//   elements: [[1], …], names: ["alpha[Aitkin]", …],
//   chains: [{ chain: 1, warmup: false, draws: [[…one array per element…]] }, …] }
const one = await r.draws("alpha", { keys: [27001], chains: [1], thin: 10 });
const s = await r.summary("alpha", { keys: ["Aitkin"] });
// { columns: ["counties", "mean", "sd", "mcse", "q5", "q50", "q95", "rhat", "ess_bulk",
//   "ess_tail"], rows: [["Aitkin", 1.02, …]], … }
await r.writePosterior({ variable: "alpha", statistics: { mean: "alpha_mean", sd: "alpha_sd" } });
await r.writePosterior({ variable: "y_future", mode: "insert", table: "forecasts",
                         statistics: { mean: "mean", q5: "lower", q95: "upper" },
                         coordinates: [{ axis: "day.future", field: "day" }] });
```

On any other model, `draws`, `summary`, `variables` and `writePosterior` are absent, and
reaching one throws a sentence saying what the model is. A posterior does not `predict` rows:
read its draws and compute the prediction.

`writePosterior` writes the way `db` does: as the run's default authority (the server in a
trigger, the caller in a query), or explicitly with `r.asUser().writePosterior(…)` /
`r.asAdmin().writePosterior(…)`. Either way, ownership is checked and the target table's
triggers fire.

`keys` picks positions of the first axis by key or label. `elements` is the general form:
`{ counties: ["Aitkin"], week: [...] }` per axis, or index arrays `[[1, 2]]`. Each call is one
database call. One `draws` answer is at most 500 000 numbers, so thin or select for more. A
variable the fit did not draw, or whose draws it did not keep, throws naming why.

## `llm`: the configured LLM providers

`llm` calls the LLM providers configured on this server (the LLM providers screen, the
`llm_providers` MCP tool, or `feldspar llm`), with their keys. Do not call a provider's API
with `fetch` and a key of your own, for audio either: `llm.transcribe` and `llm.speak` below
are speech to text and text to speech.

```js
const summary = await llm.generate("Summarise in one line: " + row.body);   // the text
const reply = await llm.generate({
  system: "You answer support tickets briefly.",
  messages: [{ role: "user", content: row.question }],   // system | user | assistant
  model: "gpt-5-mini", provider: "OpenAI",               // either left out is the default
  temperature: 0.2, max_tokens: 400,
});
const full = await llm.generate("Hi", { detail: true });
// { text, provider, model, usage: { input_tokens, output_tokens }, cost }
const vector = await llm.embed(row.title);               // one vector
const vectors = await llm.embed(["a", "b"]);             // one per text, in order
```

A provider left out is the default provider, and a model left out is that provider's default
chat model (for `generate`), default embedding model (for `embed`), default transcription model
(for `transcribe`) or default speech model (for `speak`). A chat model has to be one of the
provider's models. An embedding model can be any name the provider serves. Each call is
one database call and waits for the model, so give the trigger a `timeout_ms` that leaves time
for it (the default is 5 s, the maximum 60 s). `llm` is not available where code runs at its
viewer's authority (an agent's sandbox), and it throws saying so. An option another call takes
(`language` on `speak`, say) throws naming the options this one takes.

**Audio.** `llm.transcribe(audio, options)` turns speech into text; `audio` is a `Uint8Array`, an
`ArrayBuffer` or a **file handle**. Pass the handle, not its bytes: the server reads the file at
the handle's own authority (so a handle opened as the caller cannot transcribe a file the caller
may not read), the audio never enters the code, and the bound is the provider's 25 MB, not the 8 MB
file read. webm, ogg, wav, mp3, m4a, mp4 and flac are accepted, known by the file's name or
`mime`. A transcription takes seconds, so save the query with `timeout_ms` (say 60000): the 5 s
default cuts off a dictation of a minute or two. A dictation box that keeps nothing posts the
recording itself, to a query saved with `body_type: "bytes"`:

```js
// POST /transcribe, body_type bytes, timeout_ms 60000, params language (text)
// client: await api.transcribe(recordingBlob, { language: "en" })
return { text: await llm.transcribe(body, { mime: request.contentType, language: query.language }) };
```

One that keeps the recording uploads it to an upload slot first, then posts the path the upload
answered with (`Feldspar-File-Path`) to a query:

```js
// POST /dictate, params path (text), timeout_ms 60000; "voice_notes" is the slot's store
const file = fs("voice_notes").open(body.path);   // as the caller: the uploader may read it
const text = await llm.transcribe(file, { language: "en" });  // the text
const full = await llm.transcribe(file, { detail: true, prompt: "Feldspar, Saltcorn" });
// { text, seconds, provider, model, usage: { input_tokens, output_tokens }, cost, credits }
```

`language` (ISO 639-1, as "en") and `prompt` (spellings and names to expect) help the model;
`mime` and `filename` name the format of bare bytes. `seconds` is `null` when the provider does
not report the length.

`llm.speak(text, options)` reads text aloud and answers the audio as a `Uint8Array`, at most
4096 characters a call. `voice` (default `"alloy"`), `format` (`mp3`, the default, `opus`, `aac`,
`flac`, `wav` or `pcm`), `speed` (0.25 to 4) and `instructions` (a tone, for models that take one).
A read-aloud button, a query saved with `response_type: "bytes"` whose `<name>Url(params)`
is an `<audio src>`:

```js
// GET /read-aloud, params id (integer), response_type bytes
const note = await db.notes.where({ id: query.id }).first();   // as the caller
if (!note) throw httpError(404, "no such note");
const audio = await llm.speak(note.body, { voice: "nova", format: "mp3" });
return response({ body: audio, headers: { "content-type": "audio/mpeg" } });
// { detail: true } answers { bytes, mime, format, characters, provider, model, cost, credits }
```

Keep audio you will play again in a file (`fs(s).open(path).write(audio)`) rather than paying to
speak it twice.

A call is charged to nobody unless it says so. `charge` charges it to the **run's caller** (the
user whose request or write the code is answering) in LLM credits, at a metered agent's rates:

```js
const reply = await llm.generate({ messages, charge: { credits_per_dollar: 100 }, detail: true });
reply.credits;   // { charged: "0.42", balance: "17.58" }, or null when not charged
await llm.embed(row.body, { charge: { credits_per_1k_input: 0.01 } });
```

The rates are `credits_per_dollar` (of the model's priced cost), `credits_per_1k_input`,
`credits_per_1k_output`, `credits_per_minute` (of audio transcribed; `transcribe` only) and
`credits_min_balance`. A transcription whose provider reports no length is charged by the other
rates given, and throws after the call when `credits_per_minute` is the only one. An admin caller is not charged. The call is
refused before the model is called when there is nobody to charge (an anonymous request, a
scheduled trigger), when the balance is at or below zero or under `credits_min_balance`, and when
only `credits_per_dollar` is given and the model has no prices. The debit is made after the call,
and stays even if the run's writes are rolled back.

Every call that reaches a provider, charged or not and failed or not, is a row of the LLM usage
log (`_fd_llm_usage`): its model, tokens, cost, the application and the caller, and the trigger
chain. Read it with `listLlmUsage` or SQL; do not keep a usage table of your own.

## `oauth`: a user's tokens for an API

For an API that takes an OAuth 2.0 bearer token rather than a password (Gmail, Google Calendar,
Microsoft Graph). The server runs the consent page and the code exchange (PKCE, the client
secret) and keeps the tokens in **Secret** fields of a row of an application table. The code
never sees the authorization code. Do not write the callback yourself.

```js
// Keep the client id and secret in a table, the secret in a Secret field.
const [client] = await db.asAdmin().oauth_clients.rows();   // admin-only: asAdmin()
const store = { table: "connections", id: row.id,          // a row this code may reach
  fields: { access_token: "access_token", refresh_token: "refresh_token",  // Secret fields
            expires_at: "expires_at" },                    // a timestamp field (optional)
  set: { status: "connected" } };                          // other fields written with them

// In a code action or custom query the signed-in user called:
const { url } = await oauth.begin({ provider: "google",    // or authorization_url + token_url
  client_id: client.client_id, client_secret: client.client_secret,
  scope: "https://www.googleapis.com/auth/calendar", params: { login_hint: user.email },
  return_to: "/settings", store });
return { url };   // the page sends the browser there: window.location.assign(url)

// Later (any trigger, a scheduled one included): a token good for at least 5 minutes.
const google = { provider: "google", client_id: client.client_id,
  client_secret: client.client_secret, store };
const token = await oauth.accessToken(google);
const res = await fetch("https://www.googleapis.com/calendar/v3/users/me/calendarList",
  { headers: { authorization: "Bearer " + token } });
if (res.status === 401) {   // revoked early: renew it once (unless another call already did)
  const again = await oauth.accessToken({ ...google, refused: token });
}
```

`provider` is `google` (it adds `access_type=offline` and `prompt=consent`, without which Google
grants no refresh token) or `microsoft`; any other is named with `authorization_url` and
`token_url`. The provider's redirect address is `https://<admin host>/_feldspar/oauth/callback`.
The browser comes back to `return_to`, with `?oauth_error=…` when something failed.

- `begin` needs a signed-in caller (not a scheduled trigger), and only that user, in that
  browser, can finish it. The table must be an application table, the token fields Secret
  fields, and the row one this code can read now.
- The row is written at the code's authority: by the server when the code runs as admin (a
  trigger's default, so check the row is the caller's, for example with
  `db.asUser().connections`), and as the caller when the code runs as its caller (a custom
  query's default), through the table's ownership rules.
- `accessToken` renews the token with the refresh token when it is due, writes the new tokens
  back (a new refresh token too, when the provider sends one), and answers the access token
  (`{ detail: true }`: `{ access_token, expires_at, refreshed }`). One renewal at a time per
  row. A refresh token the provider refuses (`invalid_grant`) throws, saying to connect again
  with `begin`. `force: true` renews whatever is stored.
- Both are database calls of this run. `oauth` is not available where code runs at its viewer's
  authority.

## `mail` and `html`: sending an email

Send an email from code with `mail.send`. Do **not** run a `send_email` trigger with
`{{! payload.html }}` for this: that sends whatever string it is handed as markup, so one value a
caller forgot to escape is HTML injection into a message sent under this site's name.
`mail.send` takes the values as data, with no template step, through Settings → Email.

```js
const url = "https://example.org/meetings/" + meeting.id + "/papers";
const papers = await db.papers.where({ meeting: meeting.id }).rows();
await mail.send({
  to: person.email,                         // an address, "a@x, b@y", or an array of them
  // cc, bcc: the same; from: leave it out to send as Settings → Email's address
  subject: "Papers for " + meeting.title,  // sent as it is: no escaping, & stays &
  text: "Dear " + person.name + ",\nThe papers are at " + url,   // plain text, as it is
  html: html`<p>Dear ${person.name}</p>
    <ul>${papers.map((p) => html`<li>${p.title}</li>`)}</ul>
    ${meeting.late && html`<p>These are late.</p>`}
    <p><a href="${url}">Read the papers</a></p>`,
  attachments: [
    fs("papers").open(papers[0].path),                          // a file of a store
    { filename: "agenda.txt", content: agendaText },            // a string or a Uint8Array
    { filename: "data.csv", content: csv, contentType: "text/csv" },
  ],
});
```

- `` html`…` `` is a tag that **escapes every value it inserts** (`<`, `>`, `&`, `"`, `'`), and
  returns an Html value, not a string. Html put inside another `` html`…` `` goes in as it is,
  so a list is `${items.map((i) => html`<li>${i.name}</li>`)}`, and a condition is
  `${cond && html`…`}` (`null`, `undefined` and `false` insert nothing). Write every value
  into the template: never build markup with `+` and pass it in, which would escape the markup.
- `mail.send` refuses a plain string as `html`. For markup you trust that `html` did not build
  (a stored, admin-written footer), say so with `html.raw(markup)`. `html.escape(text)` gives
  the escaped text as a string.
- Quote attribute values (`href="${url}"`): an unquoted one is refused, and so is a
  `javascript:`, `vbscript:` or non-image `data:` URL in `href`/`src`.
- `mail.preview({ … })` makes the same checks and sends nothing. It answers the whole message,
  `text` and `html` included. Use it to check a message before it goes out.
- `mail.send` answers `{ sent: true, from, to, cc, bcc, subject, attachments }`, and throws if the
  message could not be sent. A message needs a subject, a recipient and `text` or `html` (send
  both). An attachment is at most 20 MB, and a file is read at the handle's authority.
- Each call is a database call of this run. Mail is **not** undone when a workflow step,
  `db.transaction` or `db.atomically` is rolled back. A checklist run holds the messages in its outbox, as it holds
  `send_email`'s. `mail` is not available where code runs at its viewer's authority.

## `pdf`: printing HTML or a page to a file

`pdf.render` prints with the server's own Chromium and writes the PDF straight to a file store;
`pdf.build` merges parts into a pack, `pdf.inspect` says what a file is, and `pdf.text` and
`pdf.thumbnail` read an upload (below).
The bytes never enter the body. Give the body a `timeout_ms` (a trigger's or query's setting):
the default 5 s is short for more than a page or two.

```js
const minutes = await live.document("meeting_minutes", meeting.id).html();  // an Html value
const { file, pages, sha256 } = await pdf.render(
  html`<h1>${meeting.title}</h1>${minutes}
    <section style="break-before: page"><h2>Approval</h2><p>Approved by ${user.email}</p></section>`,
  {
    to: fs("records").open(`minutes/${meeting.id}.pdf`),   // required; written at its authority
    title: `Minutes, ${meeting.title}`,     // default: the file's name
    lang: "en-GB",
    minRole: 40, owner: user.id, filename: "Minutes.pdf",  // as file.write takes them
    page: { size: "A4", landscape: false, margin: "2cm" }, // the default; an @page rule wins
    css: "body { font-family: 'Liberation Serif', serif }",
    assets: { "logo.png": fs("branding").open("logo.png") }, // <img src="logo.png">
    date: approvedAt,                       // the creation date; left out, the file has none
  },
);
await db.meetings.where({ id: meeting.id }).update({ record_sha256: sha256 });

// An application's page, as a named user (needs the server's base domain):
await pdf.render({ app: "board", path: "/report", as: chair.id },
  { to: fs("records").open("reports/2026.pdf"), waitFor: ".report-ready" });
```

- The HTML is an Html value (`` html`…` ``, `html.raw(markup)`, a document's `.html()`), as
  `mail.send`'s is. A plain string is refused.
- HTML is printed with JavaScript off, and nothing reaches the network. A request for anything
  but the document, an `assets` entry or an allowed `data:` URL fails the call, naming the URL.
  Only images, fonts and stylesheets are answered, never an `<iframe>`. With `app`, relative URLs
  are that application's, fetched as the run's user.
- An application's page is opened with a session for `as` (default: the run's user), which
  follows `db.asUser`'s rule, and ended afterwards. JavaScript is on. It is printed once it has
  loaded, its fonts are ready and no request has been open for 500 ms, and `waitFor` waits for a
  selector too. A login page, an error status or a selector that never appears is an error.
- `sha256` is the hash of the file as stored. The same HTML with the same `date` gives the same
  bytes on one Chromium version, but an upgrade can change them: store the file and its hash,
  and never print a record again.
- `stamp: html\`…\`` is drawn over every page, on top of its content: a fragment, placed with
  `position: absolute` in a box the size of the page as a reader sees it (landscape and turned
  pages included). `<span data-page>`, `<span data-pages>` and `<span data-part>` (the title) are
  filled; the call's `css` applies. It paints no background and is an artifact, not a tag.
- `archival: true` writes PDF/A-2a and PDF/UA-1: an sRGB output intent, XMP metadata, every
  tag a standard type, untagged content an artifact. It needs a `title` and a `lang`, and an
  `alt` on every `<img>` (`alt=""` marks a decorative one). What it cannot vouch for is refused,
  never written half-conforming: a `{ file }` part of `pdf.build`, a document with no tags.
- `seal: true` seals the stored file with the server's key: a PAdES B-B signature that any PDF
  reader shows, over every byte, as the last step. The key and its self-signed certificate are
  made at first use; Settings → System → PDF seal shows the certificate and takes another
  (PKCS#12). A sealed file differs each time, since the seal carries its time (`date`, or now):
  `sha256` is of the stored file, and `content_sha256` of the document before it was sealed,
  the same as an unsealed render's. There is no trusted timestamp.
- An unknown option is refused by name, as is `parts`, which is `pdf.build`'s. None of them is
  ignored.
- Refused inside `db.transaction()` (render first, then write) and where code runs at its
  viewer's authority. A server with no browser refuses with an error that says how to install
  one. The file is not undone when a workflow step rolls back.
- Each call is one database call of the run. The HTML is at most `--code-max-file-bytes`, the
  assets read and the file written at most `--code-max-copy-bytes`, and a file at most 5,000
  pages. At most `--pdf-renders` (default 2) print at once on a server, and a call beyond that
  waits within its timeout.
- A body that declares its own `pdf` keeps it.

**A pack of parts** — uploads, printed HTML, application pages and a contents page, merged into
one file with bookmarks, page numbers across parts and links between them:

```js
const { file, pages, sha256, parts, removed } = await pdf.build({
  parts: [
    { id: "cover", html: html`<h1>Board pack</h1>
        <p>Accounts: page <span data-page-of="accounts"></span>, <a href="#part:accounts">open</a></p>` },
    { contents: true },                                  // the titled parts after it, with pages
    { id: "agenda", title: "Agenda", html: agendaHtml },
    { title: "Report", app: "board", path: "/report", as: chair.id, waitFor: ".ready" },
    { id: "accounts", title: "Accounts", file: fs("dataroom").open("accounts.pdf") },
  ],
  to: fs("records").open("packs/2026-12.pdf"),          // and title, lang, page, css, assets,
  minRole: 40, date: new Date(),                         // date, owner, minRole, filename as render's
});
// parts: [{ id, title, page, pages }] where each landed; removed: { scripts, attachments, fields }

const seen = await pdf.inspect(fs("uploads").open(row.attachment));
// { pdf, kind, what, reason, pages, encrypted, scripts, attachments, forms, title, version,
//   sealed }: sealed, where it has a seal, is its newest:
//   { by, at, certificate: { name, subject, issuer, serial, not_before, not_after, sha256,
//   self_signed, algorithm }, intact, changed_since, problem }
if (!seen.pdf) throw httpError(400, seen.reason);        // "this is a Word document; save it as a PDF …"
```

- A part is `{ html }` (with an optional `app` for relative URLs), `{ app, path, as, waitFor }`,
  `{ file }` or `{ contents: true }`, each with an optional `id` (letters, digits, `-`, `_`;
  unique; default `part-N`) and `title`. A titled part is a bookmark, its own nested under it.
- `data-page-of="id"` on an element of an HTML part is filled with the page that part starts on;
  `<a href="#part:id">` goes to it. An id not in the pack is refused, naming it. Parts are
  printed again (at most twice) until the numbers hold.
- A file part that is not a PDF, is encrypted or has no pages is refused naming the part:
  `pdf.build(): part 3, "Accounts" (dataroom/accounts.pdf): this is a Word document; …`.
- Tags are joined, one `Part` per part under the pack's `Document`. Scripts, launch and submit
  actions and attached files are removed, and form fields flattened; `removed` counts them.
- `stamp` on the build is drawn over every page of the pack — uploads and scans too — with
  `data-page` and `data-pages` counted across the pack, `data-part` the part's title and
  `data-page-of`. A part's own `stamp` replaces it there; `stamp: false` leaves the part bare.
- Files alone need no browser. Files are read and merged in a child process with 1 GB of memory
  and the body's time: a file that exhausts it or crashes a parser is an error naming the file.
- `sealed.intact` is false (with `problem`) if a byte the seal covers has changed or the
  signature is not its certificate's; `changed_since` is true if anything was added after it.
  Compare `certificate.sha256` with the one you seal with to know the seal is yours.
- `pdf.inspect` never throws because a file is not a PDF; it says what the file is. It needs no
  browser and works inside `db.transaction()`. The file parts, assets and pack are each at most
  `--code-max-copy-bytes`, and a pack at most 5,000 pages.

**Reading an upload** — its text, for search, and a picture of a page:

```js
const paper = fs("papers").open(row.file);
const pages = await pdf.text(paper);                 // [{ page, text }], every page
const first = await pdf.text(paper, { pages: 1 });   // or [1, 2]
const { width, height } = await pdf.thumbnail(paper, {
  to: fs("papers").open(`thumbs/${row.id}.png`),     // required, a .png file
  page: 1, width: 300,                               // the defaults; 16 to 2000 pixels
  minRole: 40,                                       // and owner, filename, as file.write
});
```

- `text` is lines top to bottom, with a space between words and between table cells and right-to-
  left text (Arabic, Hebrew) in reading order. Shaped letters and ligatures read as typed. A
  scanned page with no text layer is `""`: that is how to tell a scan.
- A thumbnail keeps the page's shape as a reader sees it (a turned page is landscape), on white;
  a page more than four times as tall as wide is drawn narrower. Its fonts are the file's own, or
  built-in ones in their place.
- Neither needs a browser. Both read the file at the handle's authority in the PDF worker, a
  child process with 1 GB and the body's time, and refuse a file that is not a PDF, a password-
  protected one or a missing page by name. `text` works inside `db.transaction()` and at a
  viewer's authority; `thumbnail` writes a file, so it is refused there, as `render` is.

`live.document(stream, key).html()` is the document as HTML, everything typed in it escaped.
That covers TipTap's headings, paragraphs, lists, task lists, quotes, code blocks, rules,
tables, images, hard breaks, marks and links. A `javascript:` URL is dropped, and an unknown
node keeps its text. A `text` root is a `<p>` per line. It answers an Html value, so it goes
into `` html`…` `` as markup.

## The other handles

```js
const res = await fetch("https://api.example.com/rates", { method: "POST", body: { day: 1 } });
if (!res.ok) throw new Error(`rates: ${res.status}`);  // a bad status does not throw by itself
const { usd } = await res.json();                     // an object body is sent as JSON
// an internal host with a self-signed or expired certificate: skip the check for this
// request (and its redirects) only; true or leaving it out verifies
const fw = await fetch("https://fw.internal.example:8081/api/version", { rejectUnauthorized: false });

const f = fs("myFileStore").open("reports/summary.json");  // a file store an admin connected
if (await f.exists()) { const data = await f.json(); }       // also .text(), .bytes(), .stat()
await f.write({ total: 3 });                                  // replaces; parents are created
const entries = await fs("myFileStore").dir("reports").list();
// each entry is a file or directory handle: name, isDirectory, size, modified (as listed),
// and JSON.stringify(entries) keeps all four; `await entry.stat()` works on either kind

// Large files: never read one whole. These run host-side; nothing big enters the sandbox.
const piece = await big.read({ offset: 16 * 1024 * 1024, length: 65536 }); // Uint8Array
await log.append("one more line\n");                // creates the file if it is not there
const size = await fs("s").open("out.bin").concat([part0, part1, part2]); // join, same store
const digest = await big.sha256();                  // hex
const url = await file.url({ download: true });     // where the app serves it, or null
await f.write(bytes, { owner: user.id, minRole: 80, filename: "Report.pdf" }); // meta options

await trigger("send_invoice").run({ id: row.id });    // run another trigger by name

const notes = await modfn.md_to_html(row.notes);      // a function an installed module supplies
console.log("checked", row.id);
```

## `lib`: shared code (code libraries)

Code that two queries or triggers need lives once, in a **code library**: a named body that
assigns to `exports` (or `module.exports`). Save one with `save_code_library` (MCP) or in the
admin under Settings → Development → Code library; `describe_code_libraries` lists them with
who imports each.

```js
// library "auth", instance-wide:
function requireUser() {
  if (!user) throw httpError(401, "sign in first");
  return user;
}
async function ownShare(token) {
  const share = await db.shares.where({ token, owner: requireUser().id }).first();
  if (!share) throw httpError(404, "no such share");
  return share;
}
module.exports = { requireUser, ownShare };

// any query or trigger:
const { requireUser, ownShare } = lib("auth");
const me = requireUser();
```

- `lib` is synchronous. A library's top level runs once per run however often it is imported,
  with **the importing run's own** `db`, `fs`, `fetch`, `trigger`, `modfn`, `live`, `console`
  and `user`, so it can do no more than the code that imported it. Nothing carries over from
  one run to the next.
- That is the run's handle, **not the importing code's variable**: `db = db.asAdmin()` in a
  query rebinds its own `db` and does not reach a library it imports, whose `db` still acts as
  the caller. A library that must read as the server says `.asAdmin()` itself — or, clearer,
  takes the handle as an argument (`ownShare(db.asAdmin(), token)`). A library whose every
  access is the server's may rebind its own handle at its top level (`db = db.asAdmin();`); that
  holds for this run's import of it, and for nobody else. As in a query, it covers `db` only:
  `fs`, `trigger` and the model handles need their own `.asAdmin()`.
- Names resolve to the application's own library first, then the instance-wide one. A trigger
  belongs to no application and sees instance-wide libraries only.
- A library may `lib()` another; a cycle throws naming the chain (`a → b → a`).
- An edit reaches every importer on its next call. A save is compile-checked, and a syntax error
  is refused naming its line.

## Bounds

1000 rows per read (walk more with `.iter()`), 200 database calls (2000 in `run_code` with `rollback: true`; each write in `db.atomically` is
one), 50 fetches, 100 file
operations (1000 in such a `run_code`; each read of a file is one) and 20 trigger runs per run, 8 MB per fetch response and per file read or write
(`--code-max-file-bytes`; read larger files in pieces), 256 MB per host-side copy or `concat`
(`--code-max-copy-bytes`), the trigger's `timeout_ms`,
and one second of computing without awaiting. Each is a named error, never a silent
truncation. There are no timers, no `process`, no direct disk access, and `require` throws
(use `lib()`).
