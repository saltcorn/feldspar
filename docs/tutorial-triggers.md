# Tutorial: Triggers — make the server do things by itself

Write an audit trail that no client can forget to write. Expose one server-side job to your app
as a typed API call. Have the server run something every night while nobody is watching. And
when a setting is not enough, write the body that reads and writes your tables itself.
**All of it happens in a browser**, and none of it is code you deploy.

This continues from [tutorial-ownership.md](tutorial-ownership.md): you have a server started
with `--base-domain localhost`, a `tasks` table (`id`, `title`, `done`, `owner`) served by a
React `todo` app on `http://todo.localhost:3032`, a **Member (40)** role, and a user
`member@example.com` who holds it. Any table and any app will do — the names below just assume
those.

## The rule in one line

A **trigger** binds one **event** to one configured **action**:

> when *this happens*, and *this condition holds*, run *that action* with *these settings*.

That is the whole model. A trigger is not a list of steps — a sequence of steps is a workflow,
and keeping the two apart is what makes a trigger something you can reason about at a glance.
Two triggers on the same event is how you get two things done.

The events are: a row **inserted**, **updated** or **deleted** in a table; **none** (it runs
only when something asks); a user **signs in**; the server **starts up**; an **error** is
reported; and the four periodic ones — **every five minutes**, **hourly**, **daily**, **weekly**.

## Step 1 — A table to write the trail into

Triggers write through the ordinary row path, so their target is an ordinary table. Go to
**Tables**, create `task_audit`, open it, and add four fields:

| Field | SQL type | Nullable |
|---|---|---|
| `task` | `bigint` | ✔ |
| `what` | `text` | ✔ |
| `who` | `text` | ✔ |
| `at` | `bigint` | ✔ |

`at` is a `bigint` rather than a `timestamptz` on purpose, and the reason is worth knowing before
you write your first formula: the formula language has **no `new`**, so `new Date().toISOString()`
is not something a field value can compute. `Date.now()` — epoch milliseconds — is, and it sorts
and compares exactly as well.

Leave its access roles alone: admin-only is right for an audit table, and a trigger's write
does not go through the caller's role — a trigger is *the admin's* configuration, so it writes
with admin authority. That is the point of an audit trail: the row a user may not insert is
exactly the one you want written when they act.

## Step 2 — The table trigger, with an "only if"

Go to **Triggers → New trigger**:

| Field | Value |
|---|---|
| Name | `audit_completed` |
| Event | `A row is updated` |
| Table | `tasks` |
| **Only if** | `done && !old.done` |
| Action | `insert_row` |
| Table (action setting) | `task_audit` |
| Field values | see below |

**Field values** is a JSON object of *field → formula*. Paste:

```json
{
  "task": "row.id",
  "what": "'completed: ' + row.title",
  "who": "user ? user.email : 'nobody'",
  "at": "Date.now()"
}
```

Press **Save**. Now open the app at `http://todo.localhost:3032`, sign in as
`member@example.com`, and tick a task off. Back in the admin UI, open **Tables → task_audit**; the
**Rows** card has one row: the task's id, `completed: Draft the report`, and the member's email.

Three things just happened that are worth naming.

**The `only_if` decides per row.** It is a JavaScript expression over the affected row, and it
sees three things: the row's fields as bare identifiers (`done`), the same row as `row`, and —
on an update — the row **as it was** as `old`. So `done && !old.done` means *became* done: it is
true for the tick, and false for every later save of an already-done task. Untick and re-tick a
task and you get exactly one new audit row, not two.

**The caller travels with the event.** `user` is the signed-in user's record (or `null` for an
anonymous write), which is why the trail knows *who*. It is the same `user` an ownership formula
sees.

**The write is a write.** `insert_row` goes through the same path the API uses, so the target
table's types, rules and *its own triggers* all apply. That is a feature — writing an audit row
that itself fires something is how you denormalise — and it is bounded: a chain more than five
triggers deep is refused, with the whole chain in the error, rather than looping.

### If nothing was written

Open **Triggers**. The status column is the diagnosis:

- **Not usable** with a reason — the trigger is stored but not live (a table it names was
  dropped, a formula stopped resolving). Fix it in the form; it never fires while it says this.
- **Off** — someone unticked **Enabled**.
- **Enabled** — it is live. If it still did not fire, the `only_if` said no: on an insert `old`
  is null, and the expression is evaluated *after* the write, against the row as it now is.

## Step 3 — A job the app can call

Some work has no natural moment: "sweep the finished tasks", "recalculate the totals", "send my
digest now". That is the **`none`** event — no intrinsic occurrence, it runs when something asks.

**Triggers → New trigger**:

| Field | Value |
|---|---|
| Name | `archive_done` |
| **Minimum role** | `40` |
| Event | `Only when something asks (no event)` |
| Action | `delete_rows` |
| Table (action setting) | `tasks` |
| **Where** | `done && owner === user.email` |

Save, then press **Run** on its row in the list. Run posts an empty payload and shows you the
action's result (`{"deleted": 0, "ids": []}` when you run it as an admin with no tasks of your
own) — or the action's *error*, which is what a test button is for.

Two settings there decide who may call it:

- **Minimum role** is the floor for reaching this trigger through an application's API. Leave it
  blank and the trigger is **admin-only** — the safe reading, because a trigger nobody has
  thought about the access of should not turn out to be public. `40` lets Members call it.
- The **Where** formula selects the rows to delete, in the target table's scope, and it can name
  `user` — so this deletes *the caller's* finished tasks and nobody else's.

### Expose it on the app

A trigger is not reachable from outside until an application says so. Go to **Applications →
Todo → Edit → Triggers & Streams**. The **Triggers** card lists every trigger on the server with
a checkbox; tick `archive_done` (it is saved as you tick it), then press **Build** on the app's
row.

The app now serves `POST /api/actions/archive_done`, and its generated TypeScript client has a
typed `runArchiveDone(body)` beside `listTasks()` and friends — so from the app's own code it is
one call, with the session cookie and the CSRF token handled for you:

```ts
const { deleted } = await api.runArchiveDone({});
```

To try it without editing the app, use the browser console on
`http://todo.localhost:3032` while signed in as the member. A mutating request has to echo the
CSRF cookie in a header — that is what the generated client is doing for you above:

```js
const csrf = document.cookie.match(/(?:^|;\s*)(?:__Host-)?sc_csrf=([^;]*)/)?.[1];
await fetch("/api/actions/archive_done", {
  method: "POST",
  headers: { "content-type": "application/json", "x-csrf-token": csrf },
  body: "{}",
}).then((r) => r.json());
```

…and their finished tasks are gone. Sign out and try the same call: **401**. Try a trigger you
did *not* tick: **404** — not 403, because a trigger the app does not expose has no endpoint at
all. Exposing is the application's decision, not a permission to be escalated.

The posted body arrives as the event's **payload**, readable in any formula as `payload.x`. Give
the action a `where` of `done && owner === user.email && title === payload.title` and the same
endpoint archives just the one task named in the body.

## Step 4 — Something every night

**Triggers → New trigger**:

| Field | Value |
|---|---|
| Name | `nightly_sweep` |
| Event | `Once a day` |
| Hour (UTC) | `3` |
| Minute past the hour | `30` |
| Action | `delete_rows` |
| Table (action setting) | `task_audit` |
| **Where** | `at < Date.now() - 30*24*3600*1000` |

Save. The list now shows `daily · at 03:30 UTC` under the event, and a **Last run** column that
says `—` until it has run.

**Schedules are UTC.** Not the server's local time and not yours: a server-side schedule has no
user to have a timezone, and a local one would mean an hour that happens twice a year and an
hour that does not happen at all. `03:30` is `03:30Z`, wherever the machine is.

The other three periodic kinds work the same way, each asking only for the parts it needs:
**every five minutes** (nothing to configure), **hourly** (a minute past the hour), **weekly** (a
day, an hour and a minute).

You do not have to wait until 03:30 to see whether the action works — but **Run** is only
offered for `none` triggers, because every other kind needs its own occurrence to say anything
about. To test a periodic action, build it as a `none` trigger first, press Run until it does
what you meant, then change its event to `daily`. The action and its settings are unchanged by
that switch.

### What the scheduler guarantees

- **A missed run is caught up once.** If the server is down over 03:30, it fires once shortly
  after the server is back — not once per missed night, and not never. The last run is stored on
  the trigger's row, which is what survives the restart.
- **A fresh trigger is not instantly overdue.** Its clock starts when it is created, so a daily
  trigger saved at noon first runs at the next 03:30.
- **A slow action is skipped, not queued.** If an `often` action takes twelve minutes, the
  occurrences that come round meanwhile are dropped: five queued copies of a report nobody read
  is worse than one late one.
- **Off is not down.** A disabled trigger's clock keeps advancing, so switching a nightly job off
  for a week and back on runs it *tonight* rather than immediately. Downtime is not a decision;
  disabling is.

## Step 5 — Reading and writing tables from code

Everything so far configured an action with formulas. Sometimes the thing you want is not a
setting but a *program*: read some rows, decide something about them, write several others.
That is `run_js_code`, and the one thing it has that a formula does not is **`db`** — your
tables, readable and writable from the body.

**Triggers → New trigger**:

| Field | Value |
|---|---|
| Name | `sweep_report` |
| Event | `Only when something asks (no event)` |
| Action | `run_js_code` |
| Timeout (ms) | leave it |
| Code | see below |

```js
const stale = await db.tasks
  .where({ done: true })
  .select("id", "title", "owner")
  .orderBy("id")
  .limit(50)
  .rows();

for (const task of stale) {
  await db.task_audit.insert({
    task: task.id,
    what: "swept: " + task.title,
    who: task.owner,
    at: Date.now(),
  });
}
return { swept: stale.length, left: await db.tasks.where({ done: false }).count() };
```

Press **Run**. The result is the object the body returned, and **Tables → task_audit** has one
new row per finished task. That is the whole feature; the rest of this section is what the
pieces mean.

**A chain is pure; a terminal executes — and a terminal is awaited.** `.where()`, `.select()`,
`.orderBy()`, `.limit()`, `.offset()`, `.groupBy()`, `.aggregate()` and `.having()` build a query
and send nothing, so they are ordinary synchronous calls. `.rows()`, `.iter()`, `.first()`,
`.get(id)`, `.count()`, `.sum(f)`, `.avg(f)`, `.min(f)`, `.max(f)` and `.exists()` are where a
round trip happens — one per terminal, so `await db.tasks.count()` inside a loop over a thousand
rows is a thousand queries and will hit the call budget below. `await` goes at the *front* of a
whole chain, never in the middle of one.

**A table too big for one read is walked with `.iter()`.** A read answers at most 1000 rows (the
bounds are below), which is a real limit the first time a table gets big. `.iter()` yields the
same rows in the same order, reading a batch at a time, so only a batch is ever in memory:

```js
let swept = 0;
for await (const task of db.tasks.where({ done: true }).orderBy("title").iter()) {
  await db.task_audit.insert({ task: task.id, what: "swept: " + task.title, who: task.owner });
  swept += 1;
}
return { swept: swept };
```

Nothing is read until the loop asks for it, and stopping early (a `break`) reads no further — so
"the first task whose title matches something only JavaScript can check" costs one batch, not the
table. Each batch is one of the 200 database calls below, `.iter(200)` sets how many rows a batch
reads, and a `.limit(n)` bounds the whole iteration. Two things to know: the ordering must name a
column or a `keyⱵcolumn` path rather than an expression (a batch resumes by comparing against the
last row's value, which needs a column), and the batches are separate queries rather than one
snapshot — so if the loop **changes the column it is ordered by**, a row can be seen twice or
missed. Order by something the loop does not write, and that cannot happen.

**`where` takes what the rest of Saltcorn takes.** Either the object form the REST query string
and the GraphQL API use, or a formula string like the one you typed into `delete_rows`:

```js
db.tasks.where({ done: false, title: { like: "report" } })
db.tasks.where({ or: [ { done: false }, { owner: "member@example.com" } ] })
db.tasks.where('!done && owner === "member@example.com"')
```

The operators are the ones you already know from a URL — `eq`, `ne`, `gt`, `gte`, `lt`, `lte`,
`in`, `nin`, `like`, `ilike`, `is_null` — and repeated `.where()` calls AND together.

**A projection can be a formula**, which is how a join or a child count rides in the same read:

```js
await db.task_audit.select("id", { title: "taskⱵtitle" }, { by: "who" }).rows();
await db.tasks.select("id", "title", { audits: "task_auditↃtask.length" }).rows();
```

Those are the same `Ⱶ` and `Ↄ` paths [tutorial-ownership.md](tutorial-ownership.md) uses, and
they mean the same thing: one read, with the joined value and the child aggregate in the row.
If you write a formula the server cannot turn into SQL, the error says so and tells you to
compute it in the body instead — which costs you nothing, because the body is JavaScript.

**Counting by group is one read.** `.groupBy()` says what makes a group and `.aggregate()`
says what to compute for each one; `.rows()` then answers one row per group, with the group key
beside the values:

```js
await db.tasks
  .where({ done: false })
  .groupBy("owner")
  .aggregate({ open: "count()" })
  .having({ open: { gt: 1 } })
  .orderBy("open", "desc")
  .rows();
// [ { owner: "member@example.com", open: 2 } ]
```

The aggregates are written the way a formula writes one — `count()`, `sum(price * qty)`,
`avg(pages)`, `min(due)`, `max(due)` — and a group key may be a `Ⱶ`-path, so you can group
`task_audit` by `taskⱵtitle` without joining anything yourself. `.having()` bounds the *groups*
and its keys are the names you just gave the values; a condition on the rows is `.where()`, as
before. `.count()` and friends are the same thing with nothing to group by, so they still answer
a single value — and say so if you ask one of them for a query that groups.

**Writes are writes.** `db.task_audit.insert({…})` goes through the same path the API uses, so
the values are coerced and validated against their columns, and *the target table's own
triggers fire*. `.update()` and `.delete()` answer `{ updated | deleted, ids }` and **require a
`.where()`** — an omitted one would mean "every row", which is not something a forgotten call
should be able to do:

```js
await db.tasks.where({ id: 7 }).update({ done: true });   // { updated: 1, ids: [7] }
await db.tasks.update({ done: true });                    // throws: add a .where()
```

To give several rows values of their own, name each by its primary key in one `updateMany`. It
counts as one database call, takes up to 1000 rows, and changes all of them or, if one is refused
or not there, none:

```js
await db.tasks.updateMany([
  { id: 7, values: { position: 1 } },
  { id: 9, values: { position: 2 } },
]);                                                       // { updated: 2, ids: [7, 9] }
```

**By default the body writes as the admin, like every other action.** That is what lets it
write the audit row the caller may not. When you want the *caller's* authority instead — "show
this person their own rows, whatever they ask for" — say so:

```js
await db.asUser().tasks.rows()          // the whole handle delegates
await db.tasks.asUser().count()         // one table
await db.tasks.where({ done: true }).asUser().rows()   // one query
```

Under `asUser()` every read is narrowed by the table's ownership formula and every write is
checked against it, exactly as if that person had called the API — a row they may not see is
"not found", and a write they may not make throws an error you can catch:

```js
try {
  await db.asUser().tasks.insert({ title: payload.title, owner: "someone@else.com" });
} catch (e) {
  return { refused: e.message };
}
```

Who "the user" is, is **whoever caused the event**: the signed-in person for a table event or a
`none` trigger called from your app, and *nobody* for a `daily` or `startup` trigger — which
reads as the public role, because a nightly job has no user to act as. That is why admin is the
default.

**When writes must land together, make them atomically.** `db.atomically(fn)` makes every
write its function lists in one transaction: all of them, or none if one fails. The function
only lists the writes, so it must not be `async`, and a read inside it is refused. Read before
it or after it:

```js
const [order] = await db.atomically((db) => {
  db.orders.insert({ customer: payload.customer, total: payload.total });
  db.stock.where({ item: payload.item }).update({ reserved: true });
});
```

On the handle of a `db.transaction` (below) it does the same as a part of that transaction.

Each write is what it would be alone, with its checks and its triggers. The triggers fire once
all the writes are in.

**When one write needs another's answer, open a transaction.** `db.transaction(fn)` gives an
`async` function a handle, `tx`, and commits what was made on it when the function returns. When
it throws, none of it is saved:

```js
await db.transaction(async (tx) => {
  const order = await tx.orders.insert({ customer: payload.customer, state: "paying" });
  const res = await fetch(payload.url, { method: "POST", body: { order: order.id } });
  if (!res.ok) throw new Error("the payment was refused");
  await tx.orders.where({ id: order.id }).update({ state: "paid" });
}, { timeout_ms: 10000 });
```

Use `tx` rather than `db` for everything inside, and `await` every call. The rows it wrote stay
locked until it ends, so set `timeout_ms` (how long it may stay open) when it calls another
service, and `lock_timeout_ms` for how long it may wait for a row somebody else has locked. The
other options are `read_only` and `isolation`. A `fetch` or an email is not undone by a rollback.

**When the chain cannot ask it, write the SQL.** A window function, a recursive CTE, an
`ON CONFLICT` — `db.sql()` runs a statement you wrote and gives you its rows. The values go in
the array and are **bound**, never pasted into the text, so `$1` is a value even when the value
spells SQL:

```js
const ranked = await db.sql(
  "select owner, title, rank() over (partition by owner order by due) as r from tasks \
   where done = $1",
  [false],
);
await db.sql("select * from tasks", [], { asUser: true });   // or db.asUser().sql(…)
```

The third argument is an options object — it takes `asUser`, and `arrays`: with
`{ arrays: true }` a Postgres array (`array_agg(…)`) is answered as an array rather than as its
text, `"{1,2}"`. Be aware of what you are stepping outside of: raw SQL does not go
through the row layer, so ownership formulas do not filter it, values are not coerced against
their columns, and **a write inside it fires no triggers**. `asUser` here means the statement
runs at that person's role and identity, which is what row-level security reads — if the table
is owned by a *formula* rather than by RLS, a delegated `db.sql()` still sees everything. The
row cap, the call budget and the timeout below all apply, and one call runs one statement.

**Four bounds, and each one tells you what to do about it.** A read of more than **1000 rows**
is refused rather than trimmed (add a `.limit()`, narrow the `.where()`, or walk it with
`.iter()` — half a table silently would make every total you compute wrong); more than **200 database calls** in one run
is refused (that is an accidental loop, not a workload); the run has a wall clock, the
**Timeout (ms)** setting, default 5000 and at most 60000; and no body may run for more than a
**second at a time without awaiting anything**. That last one is not the wall clock: your body
shares its JavaScript engine with every other trigger's body, and the sharing works because a
body awaiting a query leaves the engine free. A second of solid computing between two `await`s
holds up everyone, so it is refused — with a message naming your trigger. Read less and compute
less, or do the arithmetic in SQL. There are no transactions across statements: a body that fails
half way leaves the rows it already wrote, and their triggers have already fired.

**Await your queries.** Every terminal answers a promise, `.iter()` is walked with `for await`,
and `await` is legal at the top level of a body — the body is the inside of an `async function`.
Forgetting one is not silent: the promise a terminal answers throws *"this database call was not
awaited"* the moment anything treats it as a value, so a missing `await` is a named error rather
than `{}` in your JSON or a `TypeError` about something not being iterable. Two queries that do
not depend on each other can be issued together, and really do run in parallel:

```js
const [open, overdue] = await Promise.all([
  db.tasks.where({ done: false }).count(),
  db.tasks.where({ done: false, due: { lt: Date.now() } }).rows(),
]);
```

What `db` deliberately does *not* have: schema changes, transactions across statements, or
timers.

**Calling an endpoint.** The second thing a body can await is `fetch`, which is the web's, with
the web's rules:

```js
const res = await fetch("https://api.example.com/rates", {
  headers: { authorization: `Bearer ${payload.token}` },
});
if (!res.ok) throw new Error(`rates: ${res.status}`);      // a 404 is an answer, not a throw
const { usd } = await res.json();
await db.invoices.where({ id: row.id }).update({ rate: usd });
```

`res` has `ok`, `status`, `statusText`, `headers`, `url`, and `text()` / `json()` / `bytes()` /
`clone()`; `Headers` and `Response` are there too. Three things to know, all of which follow
from where this runs:

- **a status you did not want is not an error.** Only a failure to reach the endpoint at all
  rejects (with a `TypeError`), so the retry or the fallback is code you write rather than a
  trigger that failed;
- **an object body is JSON.** `body: { id: 1 }` sends `{"id":1}` with the content type to match.
  (A browser would send `[object Object]`.) A string is sent as written;
- **there is no `AbortSignal` and no streaming.** Pass `timeout_ms` if you want one request
  shorter than the rest; every request is already clamped to what is left of the trigger's own
  `timeout_ms`, so a hung endpoint fails inside your `try` rather than holding whoever fired
  the trigger.

Fifty requests per run, 8 MB per response, `http`/`https` only. And `Promise.all([fetch(a),
fetch(b)])` really does send both at once.

**Calling an API in a user's name (OAuth).** Gmail, Google Calendar and Microsoft Graph take a
bearer token, not a password, and Google is turning off passwords for IMAP. The token comes from
an OAuth 2.0 consent page, and `oauth` handles that part: the server runs the consent page and the
code exchange, keeps the tokens in **Secret** fields of a row of yours, and renews them. Your code
never sees a password or the authorization code, and the user can revoke the access at Google at
any time. (To read and send *mail*, the Mail module already does all this for Gmail and Outlook:
[tutorial-mail.md](tutorial-mail.md).)

1. **Register the app with the provider.** In the Google Cloud console, create an OAuth client of
   type *Web application*. Its authorized redirect URI is this server's one OAuth callback,
   `https://<admin host>/_feldspar/oauth/callback`, the same address for every application.
2. **Keep the client secret in a Secret field.** A table `oauth_clients` with `client_id` (text)
   and `client_secret` (a Secret field,
   [tutorial-ownership.md](tutorial-ownership.md#step-8--keep-a-password-in-a-secret-field)),
   one row, filled in on **Data**. Leave the table admin-only. A trigger reads it as it is, and a
   custom query, which runs as its caller, reads it with `db.asAdmin().oauth_clients`.
3. **A table for the connections**, with `access_token` and `refresh_token` as Secret fields,
   `expires_at` (a date and time), and whatever else you want, such as `owner` and `status`. Give it an
   ownership rule if each user connects their own account.
4. **A code action that begins the flow**, exposed on the app (Step 3), for the signed-in user:

   ```js
   const [client] = await db.oauth_clients.rows();
   const mine = await db.asUser().connections.where({ id: payload.id }).first();
   if (!mine) throw httpError(404, "no such connection");   // the action runs as admin: check
   return await oauth.begin({
     provider: "google",                    // or authorization_url and token_url
     client_id: client.client_id, client_secret: client.client_secret,
     scope: "https://www.googleapis.com/auth/calendar.events",
     params: { login_hint: user.email },
     return_to: "/settings",
     store: { table: "connections", id: mine.id,
              fields: { access_token: "access_token", refresh_token: "refresh_token",
                        expires_at: "expires_at" },
              set: { status: "connected" } },
   });
   ```

   The page calls it and sends the browser to the answer:
   `window.location.assign((await api.connectGoogle({ id })).url)`. The user consents at Google,
   and comes back to `/settings` (with `?oauth_error=…` if something failed). Only the user who
   called the action can finish the flow, and only in the browser that started it. The tokens are
   now in the row, sealed. A trigger runs as admin, so the row is written by the server; that is
   why the action checks the row is the caller's first. A custom query runs as its caller, and
   there the row is written as the caller, so the table's ownership rule decides.
5. **Use it anywhere, including from a scheduled trigger** (Step 4), which has no user and no
   browser:

   ```js
   const [client] = await db.oauth_clients.rows();
   for (const c of await db.connections.where({ status: "connected" }).rows()) {
     const google = { provider: "google", client_id: client.client_id,
       client_secret: client.client_secret,
       store: { table: "connections", id: c.id,
                fields: { access_token: "access_token", refresh_token: "refresh_token",
                          expires_at: "expires_at" } } };
     let token;
     try {
       token = await oauth.accessToken(google);   // renewed and saved when it is due
     } catch (e) {
       // The user revoked it, or the refresh token expired: they must connect again.
       await db.connections.where({ id: c.id }).update({ status: "reconnect" });
       continue;
     }
     const res = await fetch("https://www.googleapis.com/calendar/v3/calendars/primary/events",
       { headers: { authorization: `Bearer ${token}` } });
     // …
   }
   ```

   `accessToken` answers the stored token while it is good for at least five more minutes, and
   otherwise renews it with the refresh token and writes the new one back, so no separate
   "refresh" trigger is needed. If a request answers 401 anyway, call it again with
   `refused: token` to renew it once, or to pick up the token another run renewed meanwhile.

`provider` knows `google` and `microsoft`; for any other provider, give its `authorization_url`
and `token_url`. **Writing the callback yourself** is possible, since a public GET custom query
can answer `response({ status: 302, headers: { location: "/settings" } })`. But then your code
has to generate and check `state`, do PKCE, exchange the code with the client secret, and make
sure the tokens land on the right user's row. `oauth.begin` does all of that, so use it.

**Reading and writing files.** The third thing a body can await is `fs`, which is a **file
store** by name — this server can have several, so there is no default one:

```js
const theFile = fs("myFileStore").open("the_file.txt");
if (await theFile.exists()) {
  const theString = await theFile.text();
}
```

`open` does not open anything: it is a *reference* to a path, and the path need not exist yet.
Which is why creating a file is not a second thing to learn — you write to the reference, and
the folders are made on the way:

```js
await fs("uploads").open("reports/2026-08.json").write({ rows: 12, ok: true });
```

`write` replaces what is there and `create` refuses to. Both take a string, bytes, another file
(copied without the contents ever coming into your code), a `Response` — so
`await file.write(await fetch(url))` saves a download — or any other value, which is stored as
JSON.

Reading is a fetch response's vocabulary: `text()`, `json()`, `bytes()`, `arrayBuffer()`. The
size and the MIME type are on `await file.stat()` rather than being properties, because nothing
here can look at a file without awaiting it. A file also has `delete()`, `moveTo(dest)`,
`copyTo(dest)` — where `dest` may be a file in *another* store — and `meta()` / `setMeta()` for
the access rule and attributes the store keeps beside the bytes.

Folders work the same way, and a listing hands back the same objects, so you act on them
directly:

```js
for (const entry of await fs("uploads").dir("in").list()) {
  if (entry.isDirectory) continue;
  await entry.copyTo(fs("archive").open(`2026/${entry.name}`));
  await entry.delete();
}
```

A hundred file operations per run, 8 MB per read or write (a bigger file is refused, not
truncated), and a copy may move 256 MB because those bytes never come through your code. Two
things to remember: nothing streams, and **a file you wrote stays written** even if your code
throws afterwards — unlike a row, there is nothing to roll back.

**Running another trigger.** The fourth thing a body can await is one of your other triggers, by
name:

```js
const archived = await trigger("archive_done").run({ before: payload.today });
await trigger("sweep_report").run();          // pass nothing and the payload is {}
```

`trigger("…")` gets you a handle and does nothing; `run()` is what runs it. What runs is the
trigger you configured — the same thing the **Run** button and the app's `POST
/actions/{name}` run — so its "only if" is checked, a trigger you switched off stays off, and
what comes back is what its action returned (or `null` if its "only if" said no). A trigger that
fails throws, so you can catch it:

```js
try {
  await trigger("send_invoice").run({ id: row.id });
} catch (e) {
  await db.task_audit.insert({ task: row.id, what: `invoice failed: ${e.message}`, who: "system" });
}
```

By default the trigger runs with the server's own authority, as your body's `db` does — a
trigger is your configuration, and configuration calling configuration does not ask permission.
`trigger("x").asUser().run(…)` runs it on behalf of whoever caused the event instead, and then
the target trigger's own **minimum role** decides; if they may not, you get an error to catch.
Either way the trigger you ran sees the same `user` your body sees, because that is who caused
it.

Twenty trigger runs per body, and each one clamped to what is left of your `timeout_ms`. And you
cannot loop for ever: a trigger that runs a trigger that runs a trigger is a *chain*, and at five
deep it is refused with the whole chain in the message — including the case where a body runs
the trigger it is itself the code of.

**Asking a model.** If you have fitted a predictive model ([tutorial-models.md](tutorial-models.md)),
`models.get` gets you a handle on it. It predicts a row, or an array of rows in one call:

```js
const m = await models.get("House prices");      // the model's active fit
const estimate = await m.predict(row);            // a row with an id is read through the model's dataset
await db.houses.where({ id: row.id }).update({ estimate });
const many = await m.predict(await db.houses.where({ sold: false }).rows());
```

`m.fit` says which fit answered (its id, warnings and metrics). The handle stays on that fit for
the rest of the body even if someone activates another meanwhile. A posterior model (a Stan fit,
[tutorial-stan.md](tutorial-stan.md)) also has `m.draws`, `m.summary` and `m.writePosterior`.
On any other model those three are not there, and touching one throws a sentence saying so.
`models` is not a sixth way out: its requests go through `db`, and count against the same
budget.

## Step 6 — Code you are bringing from Saltcorn 1

If this application is being moved from Saltcorn 1, the bodies you are pasting in do not say
`db.tasks.where(…)`. They say this:

```js
const Table = require("@saltcorn/data/models/table");
const books = Table.findOne({ name: "books" });
const recent = await books.getRows({ published: { gt: 2000 } }, { orderBy: "title", limit: 10 });
await books.updateRow({ read: true }, recent[0].id, user);
```

That works here, with **one line deleted**. `Table` and `Field` are already in scope in a code
body — they are handed to it the way `db` is — so the `require` is the one thing to take out,
and it says so itself if you leave it in:

```
require(`@saltcorn/data/models/table`) is not available in a code body: a code body is not a
module, and this server loads no packages into one. Saltcorn 1's `Table` and `Field` are
already in scope here — delete the line that requires them
```

(Inside an *installed module* the `require` is real and the line stays — see
[tutorial-modules.md](tutorial-modules.md). It is the same `Table`, from the same source; only
the way you get hold of it differs.)

**The metadata is already here, and answers without `await`.** This is the half of v1's API that
most plugin code leans on, and it costs nothing: the server hands the isolate a snapshot of the
schema before your body starts, so

```js
const books = Table.findOne("books");    // not awaited — a table, not a promise
books.pk_name;                           // "id"
books.fields.map((f) => f.name);         // ["id", "title", "published", "read", "author"]
books.getField("author").is_fkey;        // true
books.getField("author").reftable_name;  // "authors"
books.getField("author.name").type;      // the *author's* name field, one hop away
```

is not one database call. `Table.findOne` of a table this server does not have is `undefined`,
as it is in v1. A `Field` is the schema **as it is**, not a record to edit: assigning to one
throws rather than changing a copy of a snapshot that nothing will ever save.

**The rows are the same rows `db` reads.** Every read and write below is one plan — the same
object `db.books.rows()` sends — so it goes through the same name resolution, the same
ownership rule, the same row cap, the same 200-call budget, and a write is **an event the
target table's triggers see**. There is no second path to the database here; this is v1's
vocabulary over the one Step 5 describes.

```js
await books.getRows({ author: "Tolstoy" }, { orderBy: "title", limit: 10 });
await books.getRow({ id: 7 });
await books.countRows({ read: false });
await books.distinctValues("author");
await books.aggregationQuery({ n: { aggregate: "count" }, newest: { field: "published", aggregate: "max" } });
const id = await books.insertRow({ title: "Anathem", published: 2008 });
const error = await books.updateRow({ read: true }, id);   // a string is the error, undefined is success
await books.deleteRows({ read: true });
await books.toggleBool(id, "read");
await books.run_trigger("send_invoice", { id });
```

**v1's `where` vocabulary is translated, and what cannot be translated is refused by name.**
`{ author: "Tolstoy" }`, `{ author: null }`, `{ pages: { gt: 100, lt: 500 } }`,
`{ pages: { gt: 100, equal: true } }`, `{ id: { in: [1, 2] } }`, `{ id: { not: { in: […] } } }`,
`{ author: { ilike: "tol" } }` (v1's implicit `%…%`, and `fullMatch: true` when the pattern is
already whole), `{ or: […] }`, `{ and: […] }`, `{ not: {…} }`, an array of conditions on one
field, `{ _false: true }` and `{ _fts: { searchTerm, fields } }` (a search box's term: here, the
rows where any text field contains it) all mean here what they mean there. What is refused —
`inSelect`, `inSelectWithLevels`, `json`, `slugify`, `day_only`, `eq`'s
two-expression form, a `RegExp` value and a `Symbol` value (v1's raw-SQL escape) — says which
key it was and what to write instead, because a condition quietly dropped would compute the
wrong answer inside your trigger rather than fail. The same rule holds for the options object:
an unknown `selopts` key is an error naming the options that exist, not silence.

**Whose data it is** is said with v1's own argument. Left out, a read or a write is the
**admin's**, exactly as everything else an action does is (Step 5); given, it is that person's,
narrowed by the table's ownership formula through the very same check `db.asUser()` goes
through:

```js
await books.getRows({}, { forUser: user });      // the rows that user may see
await books.getRows({}, { forPublic: true });    // the public role, nobody signed in
await books.updateRow({ read: true }, id, user); // refused if they may not write that row
```

A refused delegated write comes back as v1's error *string* rather than a rejection, because
that is what eight years of plugins are written to read (`const err = await t.updateRow(…); if
(err) …`), and a row that person may not see reports the same "no row was updated" a row that
does not exist does — telling those two apart is exactly what the ownership rule declines to
do. Naming a user can only ever **narrow**: the body already runs as the admin and could write
anything by leaving the argument out.

**A joined read is one statement.** v1's `joinFields` become key paths and its `aggregations`
become child-table aggregates — the same `Ⱶ` and `Ↄ` projections Step 5 writes by hand:

```js
await patients.getJoinedRows({
  joinFields:   { town: { ref: "home", target: "name" } },
  aggregations: { avg_temp: { table: "readings", ref: "patient_id",
                              field: "temperature", aggregate: "avg" } },
  orderBy: "name", limit: 20,
});
```

`aggregate` takes v1's own words — `count`, `count distinct`, `sum`, `avg`, `min`, `max`, and
`Latest <field>` / `Earliest <field>`. `getJoinedQuery` answers v1's `{ sql, values }` for the
same options, and one thing about it is worth knowing before you build anything on it: **this
server will not run that SQL for you.** There is no v1 `db` module here, so the statement is
for inspecting and logging, and `db.sql()` (Step 5) is how you run one you wrote.

### What a Saltcorn 1 backup's actions become

Restoring a Saltcorn 1 backup translates every one of v1's built-in actions rather than
carrying it by name, because the names that the two systems share do not mean the same
settings (v1's `delete_rows` takes a query object, this one takes a formula). Most become a
`run_js_code` body that does what v1's `run` did, written against the `Table` above. The body
opens with a comment naming the v1 action it came from. A button that runs one of v1's
actions directly, with no trigger (an action column, or an action in a view's, page's or
library item's layout), becomes a trigger called `<view> · <action> <n>`, and the
button is rewritten to name it.

In those bodies `row` is the row the action ran on. That is a table event's `row`, the
`payload` a view's button passes, or a workflow's `context`. The row's fields are also in
scope by their own names, as in v1, so a v1 expression like `{ pages: Math.round(pages*0.9) }`
is pasted in unchanged.

| v1 action | Here |
|---|---|
| `run_js_code`, `blocks` | `run_js_code`, the body unchanged inside v1's scope: `row`, `context`, `table`, `channel`, the fields by name, `Actions.<trigger>(…)`, `fetchJSON`. A **Client page** body is sent to the page as `eval_js` |
| `run_js_code_in_field` | `run_js_code` that runs the field's code |
| `modify_row`, `insert_any_row`, `insert_joined_row`, `duplicate_row`, `delete_rows` | `run_js_code` over v1's `Table`. A form or filter target answers `set_fields` |
| `loop_rows` | `run_js_code` that runs the trigger once per row. v1 numbers triggers by their order in the backup. The delay between rows is dropped, because there are no timers |
| `sync_table_from_external` | `run_js_code` that inserts, updates and deletes the same way v1 did |
| `webhook` | `run_js_code` with `fetch`, writing the response to the field or the variable |
| `send_email` | `send_email`. A text, HTML or MJML field becomes the body, and *Only if* becomes the trigger's `only_if`. **A view rendered as the body is refused**, as is a confirmation field. Attachments from related rows are not carried |
| `navigate`, `toast`, `progress_bar`, `reload_embedded_view`, `copy_to_clipboard`, `form_action`, `duplicate_row_prefill_edit`, `step_control_flow` | `run_js_code` that answers the page with the same object v1 did (`goto`, `notify`, `set_fields`, …) |
| `sleep` | In the page, an `eval_js` promise. **On the server it is refused** (no timers) |
| `set_user_language` | Writes the signed-in user's `language`. A visitor who is not signed in got a cookie in v1, and gets nothing here |
| `recalculate_stored_fields`, `refresh_user_session` | A body that does nothing. Calculated fields are computed on read here, and a session reads its user from the users table |
| `download_file_to_browser` | Reads the file from the imported store and answers `download` |
| Multi-step action | A body that runs each step as a trigger, with v1's `only_if`, goto, halt and clear |
| `emit_event`, `notify_user`, `find_or_create_dm_room`, `convert_session_to_user`, `train_model_instance`, `install_progressive_web_app` | **Refused**, with the reason in the restore report. This system has no custom events, notifications, Room views, pre-login sessions, v1 models or v1 PWA |

A trigger that was refused stays declared by the application, so a view that names it still
saves, and pressing its button reports that the trigger is missing. Some answers are
JavaScript for the page to run (Back, form submit, copy to clipboard, client-side code). The
page can only run those when the application's content security policy allows
`'unsafe-eval'`, so the import adds that to the policy when one of these actions is present,
and the report says so.

### The Saltcorn 1 `Table` and `Field` compatibility table

Every method of v1's two classes, and what it does here. *Implemented* means what v1's
documentation says it means unless the note says otherwise; *refused* means it is reachable and
throws when called, naming itself and why — never a quiet `undefined`.

| v1 method | Here | Notes |
|---|---|---|
| `Table.findOne` | implemented | Synchronous. A name, `{ name }`, or any object of table properties; `undefined` when there is no such table |
| `Table.find` | implemented | Synchronous. `orderBy` and `limit` are its only options; this server's own `_fd_*` tables are never listed |
| `table.getRows`, `table.getRow` | implemented | `fields`, `orderBy` (string or `{ field, desc }`), `orderDesc`, `limit`, `offset`, `forUser`, `forPublic` |
| `table.countRows` | implemented | Counted in the database, so the 1000-row read cap does not apply |
| `table.distinctValues` | implemented | The plain array of values v1 answers |
| `table.aggregationQuery` | implemented | `{ where, groupBy, forUser, forPublic }`; one object ungrouped, an array grouped |
| `table.getJoinedRows`, `table.getJoinedRow` | implemented | `joinFields` and `aggregations` as above; `through`, `ontable`, `rename_object`, `lookupFunction`, `valueFormula`, `subselect` and an aggregation `where` are refused by name |
| `table.getJoinedQuery` | different | Answers `{ sql, values }`, which **nothing here will run**; `{ notAuthorized: true }` where the ownership rule says so |
| `table.insertRow` | implemented | Answers the primary key. The write is an event the table's triggers see |
| `table.tryInsertRow` | implemented | `{ success: id }` or `{ error }` |
| `table.updateRow` | implemented | v1's convention: a **string is the error**, `undefined` is success. v1's fourth argument (`noTrigger`, `resultCollector`, `restore_of_version`, `syncTimestamp`) is refused by name |
| `table.tryUpdateRow` | implemented | `{ success: true }` or `{ error }` |
| `table.deleteRows` | implemented | Each matched row is its own event. A delete with no condition is refused |
| `table.toggleBool` | different | Two round trips rather than v1's one `SET f = NOT f`, so two toggles of one row at the same moment can cancel out; `db.sql()` is the fix if that matters |
| `table.run_trigger` | implemented | Through the same dispatcher the Run button uses, so `only_if`, the role floor and the chain bound all apply |
| `table.getFields` | different | Answers the array rather than a promise of it — `await table.getFields()` is the same line either way |
| `table.getField` | implemented | Walks a dotted path: `getField("author.name")` is the author's field |
| `table.getForeignKeys` | implemented | |
| `table.owner_fieldname` | different | Answers a field name only where the ownership formula says exactly what v1's owner field said; a formula this server can evaluate and v1 could not express is not reduced to one |
| `table.is_owner` | implemented | v1's check, over the row and `user`: the ownership formula as JavaScript, or the owner field. It decides what a view draws for an owner, never what is allowed — a formula it cannot evaluate (this server's `Ⱶ` join) answers false |
| `table.to_json` | implemented | |
| `Field.find`, `Field.findOne`, `Field.findCached` | implemented | Synchronous, from the snapshot. Everything here is cached, so `findCached` and `find` answer alike |
| `Field.labelToName`, `Field.nameToLabel` | implemented | |
| `field.distinct_values` | different | Takes the `where` alone: v1's first argument is a v1 web request, which this server does not have |
| `Table.create`, `Table.update`, `Table.rename`, `Table.delete` | refused | This server introspects the schema it is given: a table is created and altered in the database itself |
| `table.update`, `table.rename`, `table.delete` | refused | Likewise |
| `table.add_unique_constraint`, `table.remove_unique_constraint`, `table.enable_fkey_constraint` | refused | Likewise — constraints are the table's, in **Tables → Constraints** |
| `table.resetSequence`, `table.repairCompositePrimary` | refused | Likewise |
| `Field.create`, `field.update`, `field.delete` | refused | Likewise |
| `field.alter_sql_type`, `field.toggle_not_null`, `field.enable_fkey_constraint` | refused | Likewise |
| `field.add_unique_constraint`, `field.remove_unique_constraint` | refused | Likewise |
| `table.get_history` | different | The table must have history on ([tutorial-history.md](tutorial-history.md)). Takes the row's id, which v1 did not require: every version oldest first, each the whole row just after it, with `_version`, `_time`, `_userid`, and `_deleted`, `_op`, `_changeset`, `_source` |
| `table.restore_row_version` | implemented | A write through the row layer in a `restore` changeset; a row deleted since is inserted again, and a row already as it was is left alone |
| `table.undo_row_changes`, `table.redo_row_changes` | implemented | Step the row back one version and forward again, as v1 did; each step is a restore, and nothing to step to does nothing |
| `table.insert_history_row`, `table.compress_history` | refused | History is recorded by the database itself, merged as it is written and expired by `keep_days` |
| `table.latestSyncInfo`, `table.latestSyncInfos` | refused | v1's mobile offline sync has no counterpart here |
| `table.update_stored_calculateds`, `table.recalculate_for_stored` | refused | Calculated fields are recomputed by the server, on read; there is nothing to drive by hand |
| `Table.create_from_csv`, `table.import_csv_file`, `table.import_json_file`, `table.dump_to_json` | refused | Import and export are this server's own, through the API and the admin UI |
| `table.get_join_field_options`, `table.get_relation_options`, `table.get_relation_data`, `table.get_parent_relations`, `table.get_child_relations` | implemented | What v1's builder offers as joins and relations, from the snapshot, inside the table subset the running code may see |
| `table.delete_url` | implemented | Where a Delete link posts; a URL, not a deletion |
| `table.field_options`, `table.slug_options`, `table.getTags`, `table.getFormulaExamples` | refused | v1's view builder talking to itself; this server's builder does not ask for them |
| `field.fill_fkey_options`, `field.generate`, `field.validate` | refused | Likewise |

The properties come with v1's names too — `table.name`, `label`, `description`,
`min_role_read`, `min_role_write`, `pk_name`, `pk_type`, `fields`, `sql_name`, `santized_name`,
`ownership_formula`, `ownership_field_id`; `field.name`, `label`, `type`, `typename`,
`required`, `is_unique`, `primary_key`, `calculated`, `stored`, `expression`, `is_fkey`,
`reftable_name`, `reftype`, `refname`, `attributes`, `fieldview`, `sublabel`, `table_id`,
`table`, `type_name`, `pretty_type`, `sql_type`, `form_name` — with four differences worth
knowing:

- **an id is a name.** `table.id` and `field.id` are the table's and the field's *name*, and so
  is `field.table_id`, because this server identifies both by name. A plugin keying a map by
  `f.id` gets a stable key either way;
- **`stored` is always false.** There are no stored calculated fields here; a `calculated`
  field is v1's non-stored kind exactly;
- **`sql_name` is the bare quoted name.** No tenant schema qualifies it — and nothing here will
  run SQL you build out of it anyway;
- **`composite_pk_names` is v1's**, and answers what v1's does: the key's columns when there
  are two or more, and `null` for a one-column key — v1's patterns test it for truth. It matters
  more here, because a table on this server may have a composite primary key; `pk_name` is the
  first of its columns, and the methods that address a row by its id say so by name when there
  is more than one.

What is **not** here at all: v1's `db` module (`db.query`, `db.select`, `db.insert` …),
`File`, `User`, `getState()`, `eval_expression` and v1's `View`. Each is reachable and throws
naming itself, so a plugin or a body that needs one fails where it needs it rather than
computing something wrong.

## The actions you have

Every action declares its own settings, and the form is rendered from that declaration — so an
action added by a plugin gets a working form with no change to the admin UI.

| Action | What it does |
|---|---|
| `insert_row` | Insert one row into a table, each field a formula over the event |
| `update_rows` | Update the rows a `where` formula selects, each assignment a formula |
| `delete_rows` | Delete the rows a `where` formula selects (the `where` is required) |
| `fetch` | Send an HTTP request built from the event; the parsed response is the result |
| `run_js_code` | Run a JavaScript body against the event and return what it returns |
| `send_email` | Send an email whose recipients, subject and body are `{{ }}` templates, optionally attaching a File field of the row |
| `fit_model` | Fit a model again, and optionally make the new fit active ([tutorial-models.md](tutorial-models.md)) |
| `undo` | Take back the caller's most recent change in this session, from a table that keeps row history |

`fetch` is the webhook: point it at a URL, give it a JSON body of formulas, and its response
comes back as the trigger's result — so a `none` trigger exposed on your app can be a typed
front end to somebody else's API.

`run_js_code` is the escape hatch for a computation no combination of the others expresses. It
sees `row`, `old`, `user` and `payload` — and six ways out: `db`, your tables (Step 5),
`fetch`, an HTTP request (Step 5 again), `fs`, your file stores (Step 5 once more), `trigger`,
your other triggers (Step 5 once more again), `modfn`, the functions an installed module
supplies ([tutorial-modules.md](tutorial-modules.md)), and `live`, whose
`live.publish(stream, topic, value)` puts a toast or a progress update on an application's page
([tutorial-live.md](tutorial-live.md), part 2). That is the whole host surface: no subprocess,
no timers, no schema changes, and no way to a file that is not a store you connected. Saltcorn
1's `Table` and `Field` are in scope beside them (Step 6), and are that same surface in v1's
words rather than a seventh way out.

The `fetch` **action** and a body's `fetch` are the same capability, and which to reach for is a
question of what you do with the answer: the action is one configured request whose response
*is* the trigger's result — no code, and a form an admin can read — while a body's `fetch` is
for when the answer has to be branched on, looped over, combined with a query or written to a
table.

### `send_email`'s templates, and sending from code

Every `send_email` setting is a template, and a token is a formula over the event:

- `{{ x }}` inserts the value. **Only the `html` setting escapes it** (`<` becomes `&lt;`).
  `to`, `cc`, `bcc`, `from`, `subject` and `text` are plain text, so a subject of
  `{{ title }}` sends `Tea & Coffee` as it is.
- `{{! x }}` inserts the value without escaping, in any setting. In `html` that is only for a
  value that is already safe markup. A value a user typed, put in with `{{! }}`, is HTML injection
  into a message that arrives under your name.
- `{{= x }}` renders the value again as a template.

Write the markup in the `html` setting and let the tokens carry the data:
`<p>Dear {{ customerⱵname }}</p>`. There are no loops or conditionals, so a message with a list
in it is better built in code. A `run_js_code` body, workflow step or custom query sends one with
`mail.send`: the values go in as data, and the `html` tag escapes each value it inserts.

```js
await mail.send({
  to: person.email,
  subject: "Papers for " + meeting.title,
  text: "Dear " + person.name + ", the papers are at " + url,
  html: html`<p>Dear ${person.name}</p>
    <ul>${papers.map((p) => html`<li>${p.title}</li>`)}</ul>
    <a href="${url}">Read the papers</a>`,
  attachments: [fs("papers").open(papers[0].path)],
});
```

`mail.send` refuses a plain string as `html`; markup you trust is `html.raw(markup)`.
`mail.preview({ … })` sends nothing and answers the whole message, `html` included. Do not build
the HTML in code and pass it to a `send_email` trigger as `{{! payload.html }}`.

`send_email`'s result is `{ smtp_host, to, cc, bcc, subject, attachments }`. `smtp_host` is `null`
when the message went through Settings → Email, and the override's server when it did not.

### `send_email`, and sending from an account's own server

`send_email` sends through the server configured in **Settings → Email** unless its five
**SMTP override** settings name another one. Like every other setting they are `{{ }}` templates,
so a shipping notice can go out from the order's own mailbox, through that mailbox's server:

| Setting | Example | Notes |
|---|---|---|
| `smtp_host` | `{{ accountⱵsmtp_host }}` | the switch: empty, or rendering empty, means Settings → Email |
| `smtp_port` | `{{ accountⱵsmtp_port }}` | `465` or `587`; empty means the one `smtp_security` implies, else `587` |
| `smtp_security` | `tls` | `tls` (465) or `starttls` (587); empty means the one the port implies |
| `smtp_user` | `{{ accountⱵsmtp_user }}` | also the From address when `from` is empty |
| `smtp_password` | `{{ accountⱵsmtp_password }}` | a secret setting: the trigger editor shows `••••••••`, and saving that back keeps it |

The password can live in a **Secret** field of the account's table
([tutorial-ownership.md](tutorial-ownership.md#step-8--keep-a-password-in-a-secret-field), Step 8). A `{{ }}` template in a trigger's
settings is the one kind of formula that sees Secret fields: in its own row (`{{ smtp_password }}`
on a trigger on the accounts table) and at the end of a Ⱶ-join (`{{ accountⱵsmtp_password }}`),
decrypted for the send. A filter, an `only_if`, an ownership rule or a calculated field still
cannot name one.

An override is held to stricter rules than the installation's own server, because its host can
come from a row a user wrote:

- **ports 465 and 587 only**, each with its own encryption, so never an unencrypted connection;
- **public addresses only.** A host that resolves to a loopback, private or link-local address, or
  to a mix of public and private ones, is refused. The connection goes to the address that was
  checked, so a DNS server cannot answer differently the second time. The certificate is
  still verified against the host's name, always: Settings → Email's certificate settings do
  not apply to an override.
- a host, port or encryption **typed into the form** is checked when you save. A templated one is
  checked when it renders. Either way the error names the host and never the password.

The server in Settings → Email is not held to these rules: your own relay can be on `localhost`.
That server also has two certificate settings. **Certificate name** is for a host given as an IP
address: the certificate is checked against this name instead of the IP, which a certificate
issued for a name does not carry (`certificate not valid for name "188.65.204.58"`).
**Certificate check** `accept_any` accepts any certificate, such as a self-signed one. The
connection is still encrypted, but nothing proves it reaches your server.

**A copy in Sent depends on the server.** `send_email` only submits the message. Gmail and
Microsoft 365 file whatever you send through their SMTP into the account's Sent folder
themselves. Most other providers (GMX, IONOS, Fastmail, a plain Dovecot/Postfix) do not, and the
mail will not appear there.

### When a trigger fails: the `error` event

A trigger on a row write runs **after the write has committed**. So when its action fails, say a
`send_email` to a mail server that is down or refuses the message, the write still succeeds.
The request that saved the row gets its row back, and nothing is written to the row for you.
What happens instead is that the server raises an **`error` event**, and a trigger on that event
can do something about it.

The event's payload is the one every `error` event has, plus four fields that say which run
failed:

| Field | Value |
|---|---|
| `kind` | `application` or `system` |
| `message` | ``trigger `send_mail` on the update event: …``, the whole reason |
| `method` | `TRIGGER` |
| `path` | `/send_mail`, the failed trigger's name |
| `trigger` | `send_mail` |
| `event` | the event it was handling: `insert`, `update`, `delete`, `login`, … |
| `table` | the table the row is in, or null for an event with no table |
| `key` | the row's primary key, or null when there is no row (an object of the key's columns for a composite key) |

`user` is whoever made the write, as it was for the trigger that failed.

To record the outcome on the row, give the table a column for it and add one trigger:

- **Event** `error`, **Action** `update_rows`
- `table`: `mails`
- `where`: `id === payload.key && payload.method === "TRIGGER"`
- `assignments`: `status` ← `'failed'`, `error` ← `payload.message`

An `error` event also fires when a request fails, which is why the `where` checks `method`. When
`key` is null, as it is for a failed `login` trigger, `id === null` matches no row.

Some things raise no `error` event, because someone is already waiting for the answer:

- **A trigger you run directly** (the **Run** button, the app's `POST /actions/{name}`, or
  `trigger("…").run()` in code) returns its failure to whoever ran it instead. In code that is
  an exception to catch.
- **A failure while handling an `error` event** raises nothing more, so a broken alerting trigger
  cannot loop. It is still logged.

Every failure is also written to the server log, whether or not anything handles the event.

### `undo`, an Undo button for your application

`undo` takes back what the person pressing the button last did, the way an editor's undo does:
press it again and it steps back one action further. It reads the tables' **row history**, so
switch that on first: **Tables → tasks → Keep row history** (it is off by default). A change to a
table without history cannot be undone, because nothing remembers what it was. Reading a row's
history, restoring deleted rows and undoing an action from the admin screens are in
[tutorial-history.md](tutorial-history.md).

**Triggers → New trigger**:

| Field | Value |
|---|---|
| Name | `undo_last` |
| **Minimum role** | `40` |
| Event | `Only when something asks (no event)` |
| Action | `undo` |
| Only in table (action setting) | leave blank |

Tick it in the application's **Triggers** card as in Step 3, and it is
`POST /api/actions/undo_last`, `runUndoLast({})` in the generated client, and an **Action**
button in a Saltcorn UI view or page ([tutorial-saltcorn-ui.md](tutorial-saltcorn-ui.md)). Its
answer is `{"undid": …, "changeset": …, "entries": 2}`: the action it took back, the undo's own
changeset, and how many rows it put back.

What "the last change" means:

- **One action is one request.** Saving a form that also makes a trigger write to another table
  is one action, and one undo takes back both writes.
- **Only this session's.** Changes made by someone else, or by the same person on another device
  or in another browser, are never picked. A caller who is not signed in has no session, and is
  refused.
- **The request pressing the button is not "the last change".** If the same request wrote
  something before the trigger ran, that write stays; the undo takes back the action before it.
- **An undo is not undone by the next undo.** Pressing it twice steps back two actions, rather than
  undoing and redoing the same one.
- **Only in table** narrows it to one table: it takes back that table's rows from the most recent
  action that changed any, and leaves the action's other tables alone. A later undo without the
  setting takes back the rest. The table must keep history, or the trigger is refused on save.
- **The caller may name the table** lets a run narrow itself: `runUndoLast({ table: "tasks" })`.
  Use it when one page shows a table that did not exist when the trigger was made. An array,
  `{ table: ["tasks", "comments"] }`, takes back the rows of all of them that the most recent
  action to change any of them changed. With **Only in table** set as well, naming any other table
  is refused.

It is refused with a sentence, and nothing is written, when there is nothing left to undo, when
the caller has no session, or when someone has changed the same fields since ("this cannot be
undone, because it has been changed since: `title` of row `7` of `tasks` has been changed
since"). The button never overwrites someone else's later edit; an administrator can, from the
changeset's page in the admin UI. The undo is a write as the caller, so it is held to the tables'
write rules, and the triggers on the rows it writes fire as usual. What triggers did outside the
database, such as an email they sent, is not undone.

**Tables only your code writes.** If users may not write a table themselves, and an endpoint does it
for them with `db.asAdmin()`, their undo is refused by the same rule. **Write as the server** makes
the undo's writes past those rules. It still takes back only the caller's own changes of this
session, and still refuses when somebody has changed the row since. Before you turn it on, set the
trigger's minimum role, and remember that a user who has lost access to a row since they changed it
can still undo that change. To check more than the role, leave the trigger out of the application
and run it from a query that checks first:
`return await trigger("undo_last").asAdmin().run({ table })`. On a table with row-level security
the setting does nothing.

## Things that trip people up

- **A trigger fires *after* the write, and cannot veto it.** The row is already committed when
  the action runs; a failing trigger is reported, and the request that caused it still succeeds.
  Validation that must *prevent* a write belongs on the field or the table, not here.
- **`old` is null on an insert.** It is in scope for every table event — a member of a null
  object is null rather than an error — so `!old.done` on an *insert* trigger is true for every
  row, which is rarely what you meant. `done && !old.done` is a condition about a change, and
  changes only happen on updates.
- **An `only_if` needs a row.** It is offered only for table events; a `login` or `daily` trigger
  has no row to test, so a condition on one is refused rather than accepted and never true.
- **The operation flags are not available.** `_insert`, `_update` and `_delete` (which ownership
  formulas use) are refused in an `only_if`: the trigger's own event *is* the operation, so
  `_insert` inside an insert trigger is a tautology and inside a delete trigger a lie.
- **Renaming a trigger breaks what refers to it, on purpose.** The name is the key an
  application's exposed subset and an API path use. Rename one an app exposes and the app will
  not mount until you fix the app too — visibly, rather than silently serving something else.
- **Deleting a trigger an app exposes is allowed.** Blocking it would leave you unable to remove
  a trigger you no longer want. The app keeps serving until its next build, and then names the
  missing trigger.
- **Formula values are formulas, not literals.** `"what": "completed"` sets the field to the
  *value of the identifier* `completed` — which is an unknown-identifier error on save. A literal
  string is quoted twice: `"what": "'completed'"`.
- **A formula is one pure expression.** No `new`, no assignment, no statements — so "now" is
  `Date.now()` (a number), not `new Date()`. `Math`, `JSON`, `String`, `Number` and `Date` are
  reachable as globals; a field of the same name shadows them.
- **A trigger you run from code is one more caller, not a shortcut.** It goes through the same
  path the Run button does, which is usually what you want — but it means the trigger's own "only
  if" can decline it (you get `null`), a disabled trigger refuses, and its writes fire whatever
  *they* trigger. If you wanted only the work and not the trigger, put the work in a body.
- **`db` exists only in code, not in formulas.** An `only_if`, a field value, a `where` and a
  `{{ }}` template are evaluated in a sandbox with no database access at all, on purpose: a
  formula that could query is a formula that could be slow on every row of every read. If a
  condition needs a lookup, put the lookup in a `run_js_code` body.
- **Errors are events, but rejections are not.** The `error` event fires when a request fails
  or when a trigger nobody ran directly fails (see
  [When a trigger fails](#when-a-trigger-fails-the-error-event)), not when a request is refused: a 404 for a bad URL or a 401 from the auth gate is a rejection, and an
  alerting trigger that fired on every probe of a wrong path would be useless for what it is for.

## What next

You now have the server acting on its own: on writes, on request, and on a clock. The natural
pairing is [tutorial-ownership.md](tutorial-ownership.md)'s formula language, which is the same
language these triggers are configured in — `only_if`, a `where`, and every field value are all
the one expression syntax, evaluated the same way, over the event instead of over a row.

Then [tutorial-workflows.md](tutorial-workflows.md), which is what a trigger becomes when one
action is not enough: the same event model, but the body is a **program** — steps, branches, a
loop, a durable wait and an approval a person answers tomorrow — drawn on a canvas and versioned,
so a run that has been waiting since yesterday finishes on yesterday's program.

If the body you want to write is Python rather than JavaScript, that is one dropdown away:
[tutorial-python.md](tutorial-python.md) is this step 5 in the other language — the same tables,
the same budgets, the same triggers, `db.tasks.where(done=True).rows()` with nothing awaited —
and it goes on to a `pip`-installable plugin package supplying an action, a function and a table
of its own. Read step 0 of it first: Python needs a build that has it.

And [tutorial-agents.md](tutorial-agents.md), which adds one more action to the table above:
`run_agent`, whose configuration is an agent's name and a prompt formula over the same event. An
agent is a configured LLM loop that can read your tables, run the triggers you built here, and
edit your app's source — and hanging one off a trigger is how it runs when nobody is watching.

And [tutorial-models.md](tutorial-models.md), which adds one function to the formula language
you have been writing: `predict("House prices")`. A model is a saved question about a table — a
dataset built out of this same formula language, fitted by a regression, a random forest or a
scikit-learn estimator from a module. `predict` in a calculated field turns a fitted model into
a column that fills itself in, and in an `update_rows` assignment it stores the answer. The one
model action is `fit_model`, which a `daily` trigger like Step 4's uses to refit the model
every night.
