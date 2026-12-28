# Saltcorn v2 — Building apps from a coding agent (milestones F1–F6)

Ordered, checkable task list from the field report on **PADDI//GRID**: 11 React applications
built on one instance by Claude Code over MCP. Every bit of server logic lived in JavaScript
custom queries ("code queries"), tables were admin-only, and files were written with `fs` and
served through `static_dirs`. Earlier lists are archived in
[TODO-live-updates.md](./TODO-live-updates.md) (still has open items: L5 and L6),
[TODO-analytics.md](./TODO-analytics.md), [docs/TODO-mvp.md](./docs/TODO-mvp.md) and
`docs/TODO-post-mvp-1.md` … [docs/TODO-post-mvp-31.md](./docs/TODO-post-mvp-31.md).
Claude Code in the IDE has its own list, [TODO-claude-terminal.md](./TODO-claude-terminal.md).
The App Constructor has its own list, [TODO-app-constructor.md](./TODO-app-constructor.md).
What building an application with Claude Code turned up is in
[TODO-app-building-feedback.md](./TODO-app-building-feedback.md).
Type-level hardening from the November 2026 security review has its own list,
[TODO-type-hardening.md](./TODO-type-hardening.md).
Security monitoring, containment and signed releases, from BoxKeeper's recommendations, have their
own list, [TODO-security-monitoring.md](./TODO-security-monitoring.md).

The design comes first, then the milestones. Each milestone is prefixed **F** and its tasks are
numbered F1.1, F1.2, …. Work through them in order: a milestone assumes every earlier one is done.
Report item numbers (1.1, 2.3, …) refer to the field report.

Legend: `[ ]` todo · `[~]` in progress · `[x]` done.

---

# Part I — Design

## 1. What the report found, checked against the code

| Report | Status | What the code does today |
|---|---|---|
| 1.1 Bodies capped at ~2 MB | Confirmed | No `DefaultBodyLimit` is set anywhere (`sc-server/src/router.rs:288-432`), so `dispatch(body: Bytes)` uses axum's 2 MiB default for every app request, **including REST File-field uploads**. Only admin `/upload` and the backup upload have their own cap: a hard-coded 256 MiB (`router.rs:440`), read fully into memory. |
| 1.2 8 MB per file in code | Confirmed | `MAX_FILE_BYTES` (`sc-api/src/code_host/files.rs:92`). No partial read, no append. A host-side copy already allows 256 MiB (`:101`), so the host can move large files; only crossing into the isolate is limited. |
| 1.3 Store files are public | **Half right** | Static dirs **do** check access: `serve_static_dir` runs `check_access` with the store floor and the path's rules (`router.rs:1689`). The anonymous 200 means the store or folder was public. But `FileMeta.owner` is "deliberately *not* an authority over anything" (`sc-files/src/store.rs:100-109`). It is recorded only by admin writes, not by code `fs` writes or REST uploads. So "min_role 1 + owner may read" is **not** possible today. No route supports Range. Content-Disposition exists only on admin download, and it drops non-ASCII names. |
| 1.4 JSON only | Confirmed, half built | The router already stores a non-JSON body in `ApiRequest.raw` (`router.rs:1262-1295`). `code_scope` (`sc-api/src/rest/custom.rs:717`) ignores it, so a binary POST arrives as `body = {}`. `ApiResponse.raw` plus status exists for responses; code queries cannot reach it. |
| 2.1 No crypto, codecs | Confirmed | The fetch prelude has private UTF-8 and base64 codecs (`__scCodec`, `sc-expr/src/code.rs:1924`). `getrandom` and `sha2` are dependencies already, and `sc-auth` has argon2. |
| 2.2 No shared code | Confirmed | Nothing exists. The v1 importer drops `code_pages` (`sc-server/src/backup/v1.rs:1402`). |
| 2.3 Always 400 with a stack | Confirmed | `op_sc_fail` → `Error::invalid` → `error_status` 400 (`router.rs:2754`). The message is `e.stack`, prefixed `invalid: custom query … invalid: JavaScript code failed:`. |
| 2.5 Listing entries | Confirmed | The host sends `{name, path, isDirectory, size}` (`files.rs:602`, `modified` dropped). The guest wraps entries in objects whose `toJSON` is `{store, path}`. |
| 3.1 No body argument | Confirmed | An empty `struct_of([])` counts as no input (`sc-api/src/schema.rs:238`), so `has_body` is false (`sc-api/src/typescript.rs:646`, `:726`). |
| 3.2 Untyped responses | Confirmed | Code queries are typed as `TypeSchema::json()`, which is `unknown`. |
| 3.4 No rate limiting | Confirmed | None in HTTP and no login throttle. Socket limits exist in `sc-live/src/limits.rs`. |
| 3.5 Public is min_role 100 | Confirmed | `AuthRequirement::MinRole(100)` (`sc-api/src/endpoint.rs:207`). |
| 4.2 Roles/users from CLI/MCP | Confirmed, cheap | The admin API has `listRoles`, `createRole`, `deleteRole`, `deleteUser` and `setUserDisabled` (`sc-server/src/handlers.rs`). The CLI and MCP do not expose them. |
| 5.3 Per-app translations | Confirmed | `_fd_translations` rows and `locales/*.json` are per application only. |
| 5.4 CSP blocks blob: | Confirmed | `react_csp` is `img-src 'self' data:` (`sc-app/src/react.rs:189`). |
| 6.1 No partial restore | **Half right** | Restore only adds: an existing account is kept, never replaced (`backup/restore.rs:312`). The admin restore screen already lets you untick items. The gaps: the CLI always restores everything (`sc-cli/src/main.rs:1586`); selecting an app does not pull in its tables, stores or triggers; an app with the same id is **overwritten** (`save_application` upserts); settings sections are restored over the local ones. |

**The cross-cutting lesson.** The agent made tables admin-only and wrote everything as code
queries, so the access model (ownership formulas, File fields, RLS) never helped it. Several
workarounds were written because the access-model path was capped at 2 MiB, not because it was
missing. Every milestone that touches the agent-facing text (`describe_code_api`, the MCP tool
descriptions, the scaffold's `AGENTS.md`) should **steer towards tables with ownership formulas
and File fields first**, and code queries for what those cannot express.

## 2. Files: owners, streaming and resumable uploads (F2)

### 2.1 The owner is an authority

`sc_files::check_access` takes the caller as well as the role. The rule (Saltcorn 1's rule):

> A file is **readable** if the caller's role is at or above the effective `min_role` (the
> strictest of the store's and every folder's on the path) **or** the caller is the file's
> owner. It is **writable** by its owner or by admin authority. Deleting follows writing.

Admin authority in a code body (the default `fs(store)`) is unchanged and checks nothing.

For "private by default" to work, every write path records an owner:

| Path | Owner |
|---|---|
| Admin `writeFile`, `uploadFile`, `makeDirectory` | The admin (as today) |
| REST File-field upload (`rest/mod.rs:1422`) | The signed-in caller |
| Code `fs(store).asUser(...)` writes | That user |
| Code `fs(store)` writes (admin authority) | None, unless `write(bytes, { owner, min_role })` says |
| The new upload endpoint (§2.3) | The signed-in caller, or whatever the hook says |

`setMeta` under user authority may still only tighten `min_role`. Under user authority it may
not change the owner at all. Under admin authority it may.

A file a user may not read is still a 404, the same answer as a missing file (§13.2's rule).

### 2.2 Better file responses everywhere

One response builder (in `sc-server`) serves static dirs, the REST File-field route,
`/files/serve`, admin download and the new upload result:

- It **streams from disk** instead of reading the whole file (`FileStore::open_read`, §2.4).
- It honours **`Range`** with 206, `Content-Range`, `Accept-Ranges: bytes`, and 416 for an
  unsatisfiable range. Multi-range requests are answered with the whole file. The compression
  layer already skips range responses (`router.rs:417`).
- It sets **Content-Disposition** with an RFC 5987 `filename*=UTF-8''…` beside an ASCII fallback
  `filename="…"`. The name is the file's `meta.attributes.filename` when present, and the
  storage basename otherwise. `?download=1` makes it `attachment`; otherwise `inline`.
- It keeps the existing ETag and 304 behaviour, with the ETag from size + mtime + path rather than
  a hash of the bytes, so it can be computed without reading the file.

### 2.3 A resumable upload endpoint

An application declares named upload slots:

```rust
pub struct UploadSlot {
    pub name: String,              // URL segment and client method name
    pub store: String,             // must be in Application::file_stores
    pub folder: String,            // under the store; files land in <folder>/<generated or hook path>
    pub min_role: u8,              // who may start an upload (default: admin)
    pub max_bytes: u64,            // per upload; capped by the server's --max-upload-bytes
    pub mime_allow: Vec<String>,   // same matching as File fields
    pub hook: Option<String>,      // a code query of this application, called before accepting
}
```

`Application.uploads: Vec<UploadSlot>`, validated in `save_application` beside
`validate_static_dirs` (store in subset, mount not under an API, unique names, hook exists).

The route is `{mount}/_upload/{name}`. It speaks the **core tus 1.0 protocol plus the
`creation` and `termination` extensions**:

1. `POST` with `Upload-Length` and `Upload-Metadata` (filename, filetype) creates an upload. The
   role, size and MIME are checked, then the hook runs with
   `body = { filename, size, mime, slot }`. The hook may return `{ path?, meta? }` to choose
   the final path and extra attributes, or `httpError(403|413|…)` to refuse. The answer is 201
   with `Location: {mount}/_upload/{name}/{id}`.
2. `PATCH` with `Upload-Offset` appends a chunk to a temp file in the store's own filesystem.
   This is a streaming body with no 2 MiB cap; the slot's `max_bytes` is enforced while
   reading.
3. `HEAD` returns the current offset, so a client can resume after a dropped connection.
4. When the offset reaches the length, the temp file is renamed into place, the meta is written
   (owner = caller, `attributes.filename` = the original name, any hook meta), and the `PATCH`
   response carries `Feldspar-File-Path` and `Feldspar-File-Url` (the static-dir URL if one
   covers the file, else the REST/serve URL).
5. `DELETE` abandons an upload. Abandoned uploads older than 24 h are swept by the existing
   housekeeping tick.

Only the uploader (same session, or same user id) may `PATCH`, `HEAD` or `DELETE` an upload.
Upload state (id, slot, user, length, offset, temp path, final path, meta) lives in a new table
`_fd_uploads`, so a resume survives a server restart.

### 2.4 Streaming in the store trait

`FileStore` gains:

```rust
async fn open_read(&self, path: &str, range: Option<Range<u64>>) -> Result<BoxAsyncRead>;
async fn open_append(&self, path: &str) -> Result<BoxAsyncWrite>;   // creates if missing
async fn concat(&self, parts: &[String], to: &str) -> Result<u64>; // host-side join
```

The local driver implements these directly. The git driver implements them over `local_path`.
The default implementations fall back to `read`/`write`, so a module driver keeps working.

### 2.5 Files in a code body

The isolate never holds a large file. The host does the work, as `copyTo` already does:

- `file.read({ offset, length })`, at most `max_file_bytes` per call.
- `file.append(bytes)`.
- `dir.file("out.bin").concat([part0, part1, …])`, a host-side join up to the copy limit.
- `file.sha256()`, a host-side hex digest.
- `file.write(bytes, { owner, min_role, filename })` (the meta options from §2.1).
- `file.url({ download })`, the URL §2.2 serves the file at, or `null` if no route covers it.

`MAX_FILE_BYTES` and `MAX_COPY_BYTES` become server settings (`--code-max-file-bytes`,
`--code-max-copy-bytes`), defaulting to today's values.

### 2.6 Binary in, binary out

A custom query gains `body_type: json | bytes` (default `json`). With `bytes`:

- `body` is a `Uint8Array` of `ApiRequest.raw`, capped at `--max-request-body`.
- `request` is bound as `{ method, contentType, headers }` (headers lower-cased, cookies and
  authorization removed).
- The generated client method takes `Blob | ArrayBuffer | Uint8Array` (`binary_input`, which
  the generator already supports).

Any code query may return `response({ status, headers, body })` (§3.2). When `body` is a
`Uint8Array` it is served raw through `ApiResponse.raw` with the given content type, and the
generated method returns a `Blob`. Headers the server owns (CSP, cookies, frame options) cannot
be set this way.

**Returning a file: custom download authorisation.** `body` may also be a file handle
(`fs(store).open(path)`). Then the bytes never cross into the isolate. The host serves the file
through §2.2's response builder, which streams it, honours `Range` and is not bound by
`--code-max-file-bytes`. The options are:

```js
return response({
  file: fs("paddi-files").open(path),
  filename: share.original_name,   // Content-Disposition filename*; default: meta.attributes.filename
  download: true,                  // attachment rather than inline
  headers: { "cache-control": "private, no-store" },
});
```

This is how an app expresses any download rule the owner rule (§2.1) cannot express:
password-protected shares, expiring links, revocation, quotas or audit logging. The query is a
`GET` (so `<img>`, `<video>` and plain links work), its `min_role` decides who may call it, and
its code decides the rest. Each request reruns the check, so revoking a share or changing a
password takes effect at once. Some points about the design:

- The handle is read with the authority it was opened with. Under the default admin authority the
  query is the whole access check. An `asUser` handle is also checked by §2.1 when served.
- A `Range` request reruns the query for every range. That keeps revocation instant, at the
  cost of one code run per seek. The response builder sends an `ETag` and `Last-Modified`, so
  `If-Range` works.
- A missing file is a 404, the same as the shared builder answers.
- The generated client method for a query that can return a file returns a `Blob`, plus a
  `<name>Url(params)` helper that builds the GET URL for `src`/`href`.

## 3. The runtime (F1, F3)

### 3.1 New globals

These are all defined in SETUP with `fixed(...)`, like the existing globals:

- `btoa`, `atob`, `TextEncoder`, `TextDecoder` (UTF-8 only): thin wrappers over `__scCodec`.
- `crypto.getRandomValues(typedArray)` and `crypto.randomUUID()`: one sync op over
  `getrandom`.
- `crypto.subtle.digest("SHA-256"|"SHA-384"|"SHA-512", data)`, plus `crypto.subtle` HMAC
  through `importKey("raw", …, { name: "HMAC", hash })`, `sign` and `verify`. These are async
  ops; add the `hmac` crate.
- `crypto.password.hash(pw)` and `crypto.password.verify(pw, hash)`: argon2id with the same
  parameters `sc-auth` uses. They are async ops on the blocking pool, so they do not count
  against the JS slice.

We do not pull in `deno_web` or `deno_crypto`: without a snapshot their JS is read from
build-machine paths (`Cargo.toml:326-337`).

### 3.2 Status codes and error bodies

- `httpError(status, message, body?)` throws a frozen tagged object.
  - `__scInvoke` recognises the tag and calls a new `op_sc_http_error(token, status, message, body)`.
  - The host returns `ApiResponse::with_status(status, body ?? { error: message })`.
  - Status must be 400–599. Anything else is a 500 with a logged reason.
- `response({ status, headers, body })` as a return value is the success-side equivalent (§2.6).
- Any other thrown error or rejection is a **500** to callers who are not admins, with body
  `{ "error": "internal error", "id": "<log id>" }`. The full text (query name, stack) goes to the
  log under that id and to admin callers (`Audience::Admin`) as today, without the doubled
  `invalid:` prefix.
- Watchdog and heap trips are 503 with `{ "error": "timeout" }` for callers who are not admins.

### 3.3 The code library

A **code library** is named, shared code that code queries and triggers import:

| Column | Notes |
|---|---|
| `id` | UUID |
| `name` | Identifier-like, unique per scope |
| `description` | |
| `code` | A function body that assigns to `exports` |
| `application_id` | NULL = instance-wide |

The table is `_fd_code_libraries`.

- **Using it:** `const { hashPassword } = lib("auth");`. `lib` is synchronous.
- **Where it runs:** a library body runs **with the calling body's handles and authority** (`db`, `fs`,
  `fetch`, `user`, …), so a library can never do more than the body that imported it.
  It is evaluated once per isolate per `(library id, generation, caller authority)` and cached
  like `BodyCache`.
- **Name resolution:** the application's own library first, then the instance-wide one. A trigger with no
  application sees instance-wide libraries only.
- **Cycles:** a cycle is an error naming the chain.
- **Saving:** a save compile-checks the code and bumps a generation, which invalidates every isolate's cache.
- `require` still throws, and its message now points at `lib()`.

**Where to manage it:** the admin UI has Settings → Development → **Code library**. That screen
is a list plus the same editor and typings (`ui/admin/src/codeTypes.ts`) code queries use, and
it shows "used by" (queries and triggers whose code mentions `lib("name")`). MCP has
`describe_code_libraries` and `save_code_library` / `delete_code_library`; saving needs
`allow_edit` and deleting needs `allow_drop`. Libraries are a backup kind
(`code-libraries.json`).

## 4. Query contracts and abuse (F4)

- **Response schema.** A custom query has an optional `returns`: a small JSON type language
  (`"string" | "int" | "float" | "bool" | "json" | {object: {...}} | {array: T} | {optional: T} |
  {union: [...]}`) lowered to `TypeSchema`. The generator emits `XResponse` from it. Responses are
  validated in previews only (mismatch → log warning, response unchanged).
- **Rate limits.** `sc-ratelimit` (or a module of `sc-auth`): an in-memory token bucket keyed by
  string, generalised from `sc-live/src/limits.rs`. It is used three ways:
  1. **Per query:** `rate_limit: { per_ip: "20/min", per_user: "120/min" }`. A public code query
     with none configured gets `60/min` per IP. Over the limit, the answer is 429 with `Retry-After`.
  2. **Login and password reset**, per IP and per email.
  3. **In code:** `ratelimit.hit(key, { max, window })` returns `true` while under the limit,
     and `ratelimit.check(...)` throws `httpError(429)` instead. Keys are namespaced per
     application. This is how a password-protected share limits guesses **per share**,
     which per-IP limits cannot do.
  - The client IP comes from the socket address, or from `X-Forwarded-For` only when the peer is
    in a new `--trusted-proxies` list.

## 5. Partial restore (F5)

- `Selection::closure_for_application(&app)`: the application, its `tables` (with rows), its
  `file_stores`, its `triggers` and every trigger on its tables, its `streams`, its code
  libraries, and the users referenced by its tables' user-reference columns.
- `feldspar backup --app SUB [--app SUB…]` writes the union of those closures. The manifest
  records `scope: "applications"`.
- `feldspar restore FILE` gains:
  - `--only KIND:NAME[,…]` (kinds: `app`, `table`, `rows`, `store`, `trigger`, `stream`,
    `library`, `users`, `settings`, …). Dependencies are added unless `--no-dependencies`.
  - `--no-settings`, `--no-users` (users that rows reference are still matched or created).
  - `--as-new`: applications get new ids and a free subdomain (`free_subdomain`), instead of
    overwriting the app with the same id. Tables and stores that already exist are reused, as
    restore does today.
  - `--dry-run`, which runs the restore inside a transaction that is rolled back where the database
    allows it, or otherwise reports the plan without writing.
- The admin restore screen gains "include dependencies" for each ticked application. Settings,
  SSL and users start **unticked** when the manifest's `source` differs from this instance.
- Backup and restore stay out of MCP (§13.6).

## 6. Shared translations (F6)

- The instance-wide catalogue is held in `_fd_translations` rows with `application_id` NULL, one per
  locale, in the existing `messages` JSON shape.
- Lookup is **app → instance → key**. The merge happens server-side in
  `GET {mount}/i18n/{locale}.json`, so the generated client and `useT` are unchanged. A key the app
  defines wins; an empty string in the app's catalogue counts as missing.
- The instance catalogue's locales are the instance's `enabled_locales`.

## 6b. Streams opened by a code query (F7)

Field report (PaddiPad, a collaborative editor built over MCP): a document or row stream decides
access by role and ownership formula, so an anonymous visitor holding a share link (a token in an
app table, with a mode, an expiry and a password) cannot open a pad's document. The app kept its
own Yjs sync in code queries and a polling "pulse" stream as a workaround.

The answer follows F2.10's file handles: **the code decides**. A code query's `response_type`
gains a third value, `stream`. Such a query is not called over HTTP (a 400 says so) but over the
live socket, and it ends in `return live.stream(name, key, { write, watch })`:

- The socket's new `open {sub, query, params, echo?}` frame runs the query as the caller
  (anonymous allowed), with its `min_role` and `rate_limit` (per IP). `params` is its `body`.
- A returned handle attaches the subscription to stream `name`, topic `key`. The stream is
  checked when the handle comes back: exposed by the query's own application, a `document`
  stream or an `internal` stream with `row` topics. The stream's `min_role` and the row's read
  rule are **not** applied: the query was the access check, as an admin-authority file handle's
  is. `write` decides `read_only` on a document and `can_publish` on a row stream (with the
  stream's `client_publish` on).
- Anything else — no handle, a throw, an `httpError`, a stream that fails the checks — is the
  same `unavailable` an absent stream is. Over the rate limit is `rate_limited`.
- `ready` carries `opened: {stream, kind: "document" | "row", key, root?, root_kind?}`, so the
  client sets up a `Y.Doc` with no stream named at generate time. Elements are `unknown`.
- **Re-checked by running the query again** with the same params (kept in memory only): on the
  re-check clock, and at once on a write to the stream's row (that key) or to any table named in
  `watch` (e.g. `["share_links"]`). No handle, or another stream or key, is `revoked`; a changed
  `write` sends `doc_sync` with the new `read_only`. *Deviation from the first sketch*: the
  tables to watch are named by the code rather than recorded from what the run read.
- JavaScript only (as a `bytes` response is). The generated client gives the query a method
  `name(body, handlers)` that opens over the socket and returns a `LiveOpenedSession`;
  `live-doc.ts` adds `openQueryDocument` and React's `useQueryDocument`.

## 7. Deliberately left out

- **Signed, expiring file URLs.** With owners as an authority (§2.1), an upload hook (§2.3)
  and custom queries that return a file handle (§2.6), private files no longer need unguessable
  paths. An app that wants expiring links writes them as a query.
- **Configurable JS slice and per-query limits** (report 2.4). The 1 s slice stays. Host-side file
  operations (§2.5) and async crypto (§3.1) remove the CPU-heavy work that motivated it.
- **Unifying the build steps** (report 5.1: `npm run build` not regenerating, `build-app` not
  reinstalling on a `package.json` change).
- An explicit `public` flag stored separately from `min_role` (report 3.5). The UI and MCP
  *show* it (F1.6), but min_role 100 stays the single stored fact.

---

# Part II — Milestones

## Ground rules for every milestone

- **Runnable after every milestone.** When a milestone's last task is ticked, `feldspar serve`
  starts, the admin UI loads, a React app built from `create_application` builds against the new
  client, and the milestone's **Try it** works by hand.
- **Authorisation has its own tests, not just happy paths.** Every task that serves or accepts a
  file, or exposes a new tool, adds a test that a caller who must not get it **does not**. A refused
  read is a 404, the same as a missing file.
- **The agent-facing text follows the code.** Any change a coding agent could use updates
  `crates/sc-api/src/mcp/code_api_js.md` (`describe_code_api`), `ui/admin/src/codeTypes.ts`,
  the relevant MCP tool descriptions and the scaffold's `AGENTS.md` (`sc-app/src/scaffold/files.rs`),
  in the same task.
- **Clients.** An `sc-api` schema change regenerates `client.ts` in every UI that has a copy
  (`ui/admin`, `ui/ide`, `ui/builder`, `ui/analytics`). The generated app client is checked by
  `typescript_typecheck.rs`.
- **Migrations.** No backwards compatibility. If stored data must change shape, idempotent SQL
  goes in `TABLES_RENAME.sql`, for Postgres and SQLite.
- **Documentation follows the code.** Each milestone updates `docs/TECHNICAL_DESIGN.md`: §10.1 for the
  code body's `fs`, globals and errors; §13.2 for uploads and static dirs; §13.4 for custom
  queries; and §14.1 for file stores, which is out of date (it lists an S3 driver and an old trait).

---

## F1 — Quick wins

None of these needs a design beyond Part I. Each one deletes a workaround from the report.

- [x] **F1.1** (3.1) The generated client always gives a POST/PUT/PATCH `javascript`/`python`
  custom query a `body` argument, typed as the declared params `& Record<string, unknown>`
  (all optional when nothing is declared). GET/DELETE get an optional `query` argument the same
  way. `save_api_query` and the admin editor return a note when a code query declares no params.
  Tests: a no-params code query's generated method sends its body, and the query sees it.
  `typescript_typecheck.rs` covers both shapes.
- [x] **F1.2** (2.1) `btoa`, `atob`, `TextEncoder`, `TextDecoder`, `crypto.getRandomValues` and
  `crypto.randomUUID` (§3.1). Tests: round-trips against known vectors, including non-ASCII
  and binary; `getRandomValues` refuses more than 65 536 bytes as the Web API does.
- [x] **F1.3** (2.1) `crypto.subtle.digest`, HMAC (`importKey`/`sign`/`verify`) and
  `crypto.password.hash/verify` (§3.1). Tests: NIST and RFC 4231 vectors; a password hash
  verifies, a wrong password does not, and hashing does not trip the 1 s slice.
- [x] **F1.4** (2.3) `httpError` and `response` (§3.2), plus the 500/503 bodies without stack traces
  for callers who are not admins. Tests: `httpError(401, …)` is a 401 with `{error}`; a plain throw is a
  500 with no stack and no query name for an anonymous caller, but the full text for an admin;
  `response({status: 201, headers, body})` is honoured, and a `set-cookie` header is refused.
  Triggers called as endpoints behave the same way.
- [x] **F1.5** (2.5) Listing entries keep `name`, `isDirectory`, `size` and `modified`, both as
  properties and in `toJSON`. `stat()` on a listed entry works for files and directories. Test:
  `JSON.stringify(fs(s).dir("").list())` contains all four fields.
- [x] **F1.6** (3.5) "Public" is shown wherever min_role 100 is: a badge in `CustomQueries.tsx`
  and the app's endpoint list, and `public: true` in `describe_applications`. `save_api_query`
  accepts `public: true` as a synonym for `min_role: 100` (both together must agree). Test: the
  MCP round-trip.
- [x] **F1.7** (5.4) The React CSP default becomes `img-src 'self' data: blob:` and
  `media-src 'self' blob:`. `AGENTS.md` gains a CSP paragraph (where the policy is, how to widen it
  through `update_application`, and that it needs `allow_access_changes`). Test: the default policy
  string.
- [x] **F1.8** (4.2) CLI: `feldspar role list|add NAME --level N [--description]|delete NAME`,
  `feldspar delete-user EMAIL`, and `modify-user EMAIL --disabled|--enabled`, all over the
  existing `sc-auth` functions. Tests in the CLI suite.
- [x] **F1.9** (4.2) MCP: project `listRoles`, `createRole`, `deleteRole`, `listUsers`,
  `setUserDisabled` and `deleteUser` with `.mcp(...)`. Creating or changing needs
  `allow_access_changes`; deleting also needs `allow_drop`. Tests: each refusal names its grant,
  and an admin cannot disable or delete the last admin.
- [x] **F1.10** `describe_code_api` and `AGENTS.md` gain a short "choosing where logic goes"
  section (Part I §1, the cross-cutting lesson): tables with ownership formulas and File fields
  first, code queries for the rest, and never hand-written base64 or SHA again.
- [x] **F1.11** (field report: stream configuration) MCP can configure streams. One new tool,
  `edit_streams`, lists, creates, changes (only the keys given; `configuration` merged key by key)
  and deletes the instance's streams. Creating needs `allow_create`, changing `allow_edit`,
  deleting `allow_drop`, and `min_role` needs `allow_access_changes`. Saves go through
  `saveStream`/`deleteStream`, so the supervisor reloads. `update_application` gets a `streams`
  section (`add`/`remove`/`set`) for which streams an application exposes. Test:
  `mcp_server::a_document_stream_is_created_exposed_and_deleted_over_mcp`.

### Try it
1. Save a code query with no params that returns `{ id: crypto.randomUUID(), b: btoa("hi") }`
   and call it from a React app with `api.q({ anything: 1 })`. The body arrives.
2. `throw httpError(401, "sign in")` returns a 401 that the client's error carries, with no stack.
3. `feldspar role add Editor --level 40` from a terminal, then pick it in the query's role select.

- [x] **F1.11** Tutorial: extend `docs/tutorial-rest-queries.md` with a "code queries from React"
  part (body, status codes, crypto), and add a definition-of-done test.

---

## F2 — Files: owners, streaming and resumable uploads

### Phase 1: owners and responses
- [x] **F2.1** (1.3) `check_access` takes the caller (role + user id) and applies the owner rule
  (§2.1). Every caller of `check_access`, `filter_visible` and `visible_entries` passes the caller.
  Listings show a user's own files inside a folder they could not otherwise read. Tests:
  - a min_role 1 file owned by user A is served to A and is a 404 to B and to anonymous, on
    static dirs, `/files/serve` and the REST field route;
  - B cannot overwrite or delete A's file through `asUser`.
- [x] **F2.2** (1.3) Record the owner on every write path in the table in §2.1, and add the
  `write(bytes, { owner, min_role, filename })` options to the code `fs`. `setMeta` rules as in
  §2.1. Tests: one per write path, and that a user cannot take ownership through `setMeta`.
- [x] **F2.3** (1.3) The shared file response builder (§2.2) with streaming, Range,
  Content-Disposition (`filename*`) and the cheap ETag, used by static dirs, the REST field
  route, `/files/serve` and admin download. Tests:
  - `Range: bytes=0-99` gives 206 with 100 bytes;
  - a suffix range works, and an out-of-range one gives 416;
  - a `naïve 名前.png` filename survives;
  - a 50 MB file is served without the server's RSS growing by 50 MB (an `open_read` test double
    that counts).
- [x] **F2.4** `FileStore::open_read`, `open_append` and `concat` (§2.4), in the local and git
  drivers, with default fallbacks. Unit tests per driver, including that `concat` with a
  missing part fails without leaving a partial target.

### Phase 2: large uploads
- [x] **F2.5** (1.1) An explicit `DefaultBodyLimit` on the router from a new
  `--max-request-body` setting (default 2 MiB, as today), and the 256 MiB constant
  (`router.rs:440`) becomes `--max-upload-bytes`. Test: both are honoured, and an oversize body is
  a JSON 413 `{error}` rather than axum's plain text.
- [x] **F2.6** (1.1) `UploadSlot` and `Application.uploads` (§2.3): model, validation in
  `save_application`, `_fd_uploads`, the admin form section (a repeating group on the application
  form) and `update_application`'s `uploads { add, remove }` section (needs `allow_edit`).
  Included in backups with the application.
- [x] **F2.7** (1.1) The tus routes `{mount}/_upload/{name}` (§2.3): create (with the role, size,
  MIME and hook checks), `PATCH` streaming into `open_append`, `HEAD`, `DELETE`, completion
  (rename, meta, path and URL headers) and the 24 h sweep. Tests:
  - a 30 MB upload in 5 MB chunks, interrupted after the second chunk, resumes from `HEAD`'s
    offset and completes;
  - another user's `PATCH` is a 404;
  - the hook's `httpError(403)` refuses at creation;
  - `max_bytes` is enforced mid-stream;
  - the completed file is owned by the uploader and keeps its original name.

### Phase 3: code bodies
- [x] **F2.8** (1.2) `file.read({offset, length})`, `append`, `concat`, `sha256` and `url` in the
  code `fs` (§2.5), plus the `--code-max-file-bytes` and `--code-max-copy-bytes` settings. Tests:
  joining three parts into a 20 MB file and hashing it works, with no 8 MB error.
- [x] **F2.9** (1.4) `body_type: bytes`, the `request` binding, and raw `response` bodies (§2.6),
  through `code_scope`, the admin editor, `save_api_query` and the generator (`Blob` in and out).
  Tests: a PNG POSTed raw arrives as a `Uint8Array` with the right length; a query returning
  `response({ body: bytes, headers: { "content-type": "image/png" } })` is served as an image.
- [x] **F2.10** (1.3) File handles as `response` bodies (§2.6): served by the shared response
  builder, with `filename` and `download`. The generator emits `Blob` and `<name>Url(params)`.
  `describe_code_api` and `AGENTS.md` show the password-protected share pattern. Tests:
  - a GET query that checks a password and returns a 50 MB file serves it with Range (206) and
    the original filename, without the 8 MB limit;
  - a wrong password is the query's `httpError(403)`;
  - after the share row is deleted, the next range request of the same URL is refused;
  - a handle opened `asUser` on a file that user cannot read is a 404.

### Phase 4: the client
- [x] **F2.11** (1.5) `helper.ts` gains `upload(slot, file, { onProgress, signal, retries,
  chunkSize })`, a tus client with resume across retries (fingerprint in `localStorage`, wrapped in
  try/catch), and the generator emits `api.uploads.<name>(file, opts)` for each slot, resolving to
  `{ path, url }`. Tests: `typescript_typecheck.rs`, and a puppeteer check that uploads a 20 MB
  file through a throttled connection with one forced disconnect.

### Try it
1. Add an upload slot `drop` (store `files`, folder `drops`, min role Member, 1 GB) to a React app.
2. Drag a 300 MB video in, kill the network halfway through, and restore it. The progress bar
  continues from where it stopped.
3. Play the video from its returned URL and seek. Range requests are answered.
4. Open the same URL in a private window. It is a 404.
5. Write a GET query `shareFile({ token, password })` that looks the share up, verifies the
   password with `crypto.password.verify` and returns `response({ file, filename, download: true })`.
   Open its URL in the private window: the file downloads under its original name. Delete the
   share, reload, and it is refused.

- [ ] **F2.12** Tutorial `docs/tutorial-file-fields.md` part 2 (private uploads and
  authorised downloads from React: slots, owners, serving, a password-protected share) and its definition-of-done test. TECHNICAL_DESIGN §13.2 and §14.1
  updated.

---

## F3 — The code library

- [x] **F3.1** (2.2) `_fd_code_libraries`, its catalog store, and backup/restore as a kind
  (§3.3). Tests: CRUD and the backup round-trip.
- [x] **F3.2** (2.2) `lib(name)` in the runtime: resolution (app, then instance), evaluation with
  the caller's handles and authority, the per-isolate cache keyed by generation, cycle errors and
  the `require` message. Tests:
  - two queries share a helper;
  - editing the library changes both on the next call;
  - a library's `fs` under a query running `asUser` cannot read what that user cannot;
  - a cycle names the chain;
  - a trigger with no application cannot see an app library.
- [x] **F3.3** (2.2) Admin UI: Settings → Development → Code library (list, editor with the
  code typings, compile check on save, "used by"). Puppeteer check.
- [x] **F3.4** (2.2) MCP: `describe_code_libraries`, `save_code_library` and
  `delete_code_library` with the grants in §3.3. `describe_code_api` documents `lib()`.
  Tests: the grant refusals, and a save with a syntax error is refused with the line.

### Try it
1. Create an instance library `auth` exporting `requireUser()` (which throws `httpError(401)`)
   and `hashShare(pw)`.
2. Use it from two applications' queries. Change `requireUser`'s message once and see both
   change.

- [x] **F3.5** Tutorial section (in `docs/tutorial-triggers.md` or a new
  `docs/tutorial-code-library.md`) and its definition-of-done test. TECHNICAL_DESIGN §10.1.

---

## F4 — Query contracts and rate limits

- [x] **F4.1** (3.2) `returns` on custom queries (§4): the type language, lowering to
  `TypeSchema`, the admin editor (a JSON field with validation), `save_api_query`, and generated
  `XResponse` types. Validation runs in preview only. Tests: `typescript_typecheck.rs` with an
  object, array and union return type; a mismatch in preview logs a warning.
- [x] **F4.2** (3.4) The token-bucket limiter and the client IP (socket address, or
  `X-Forwarded-For` behind `--trusted-proxies`). Unit tests with an injected clock.
- [x] **F4.3** (3.4) Per-query `rate_limit`, the default for public code queries, and 429 with
  `Retry-After`. The setting is in the admin editor and `save_api_query`. Tests: the 21st call in a
  minute is a 429; another IP is unaffected; a forged `X-Forwarded-For` from an untrusted peer is
  ignored.
- [x] **F4.4** (3.4) Login and password-reset throttling, per IP and per email, with the same
  limiter. The answer looks the same whether or not the account exists. Tests.
- [x] **F4.5** (3.4) `ratelimit.hit` and `ratelimit.check` in code bodies, namespaced per
  application. Test: five wrong passwords for one share key lock that key, and only that key.

### Try it
1. A public query `openShare({ token, password })` uses `ratelimit.check("share:" + token,
   { max: 5, window: "15m" })`. The sixth wrong guess is a 429, and another share still opens.

- [x] **F4.6** `docs/tutorial-rest-queries.md` part (typed responses, rate limits) and its
  definition-of-done test. TECHNICAL_DESIGN §13.4.

---

## F5 — Partial restore and application export

- [ ] **F5.1** (6.1) `Selection::closure_for_application` (§5) and `feldspar backup --app`. Tests:
  the closure of a fixture app contains its tables, rows, stores, triggers on its tables, streams,
  libraries and referenced users, and nothing else.
- [ ] **F5.2** (6.1) `feldspar restore` with `--only`, `--no-dependencies`, `--no-settings` and
  `--no-users`. Tests: restoring one app from a full backup of another instance leaves this
  instance's settings, SSL and other apps untouched.
- [ ] **F5.3** (6.1) `--as-new`: new application ids and a free subdomain, with references
  (static dirs, upload slots, query hooks) carried over. Test: restoring the same app twice side by
  side gives two working apps.
- [ ] **F5.4** (6.1) `--dry-run`. Test: nothing is written, and the report lists what would be.
- [ ] **F5.5** (6.1) The admin restore screen: "include dependencies" per application, and
  settings, SSL and users unticked by default for a foreign `source`. Puppeteer check.

### Try it
1. On instance A, `feldspar backup --app paste -o paste.zip`.
2. On instance B, `feldspar restore paste.zip --as-new --dry-run`, then without `--dry-run`. The
  app works on B, and B's other apps and settings are untouched.

- [ ] **F5.6** `docs/OPERATIONS.md` §8.2 "Moving one application between instances", and its
  definition-of-done test.

---

## F6 — Shared translations

- [x] **F6.1** (5.3) The instance catalogue: `_fd_translations` rows with `application_id`
  NULL (migration in `TABLES_RENAME.sql` if the column is `NOT NULL`), and the `CatalogStore`
  for it. Tests: CRUD per locale.
- [x] **F6.2** (5.3) Merge app → instance in `GET {mount}/i18n/{locale}.json`, for both file-
  and row-backed app catalogues. Tests: an app key overrides; an instance-only key is served; a
  locale the app does not enable is still a 404.
- [x] **F6.3** (5.3) Admin: Settings → Translations (shared), reusing the app Translations screen,
  with "Translate missing" (the LLM fill). The app's Translations screen shows inherited keys
  greyed, with "override". Puppeteer check.
- [x] **F6.4** (5.3) MCP `describe_translations` and `save_translations` take
  `scope: "instance"`. `feldspar i18n translate --instance`. Tests.

### Try it
1. Put "Sign in", "Password" and "Copy" in the shared German catalogue once. Two apps show them
  in German with no per-app translation.

- [x] **F6.5** `docs/I18N.md` and `docs/tutorial-i18n.md` updated, with a definition-of-done test.

## F7 — Streams opened by a code query

- [x] **F7.1** `response_type: "stream"` (JavaScript only; no `bytes` body, no `returns`; its
  arguments always travel as the body) and a 400 over HTTP. `live.stream(name, key, { write,
  watch })` in a code body, carried out like `response(...)`. `ApiProvider::open_stream` runs
  the query for the socket with its role floor and rate limit. Tests: validation; a handle is
  read back; an HTTP call is a 400.
- [x] **F7.2** The socket's `open` frame, `ready.opened`, rights from `write`, and re-checks by
  running the query again (clock, the row, `watch` tables). Tests (`app_live_query_streams.rs`):
  an anonymous link holder edits a document with an edit token and reads with a read token; a
  wrong or expired token and a stream the app does not expose are `unavailable`; deleting the
  share revokes at once; switching it to read downgrades; the rate limit; an owner still opens
  the stream directly; an HTTP call is a 400.
- [x] **F7.3** The generated client: `LiveConnection.openQuery`, the method for a stream query,
  `openQueryDocument`/`useQueryDocument` in `live-doc.ts`. MCP `save_api_query`, the admin editor,
  `describe_code_api`, `codeTypes.ts`, `AGENTS.md` and TECHNICAL_DESIGN §13.4/§14.10. Tests: the
  generated client type-checks; `live-doc.ts` under Node opens a document through a query.

## F8 — Authentication settings and external identity providers

User request: a new Authentication tab in Settings holding **Share sign-in between
applications** (moved from Development) and a new **session lifetime**, and a list of OAuth 2.0
identity providers (create, edit, delete) that the admin UI and every React application can
sign in with. The shared cookie and the lifetime apply to those sign-ins too.

- [x] **F8.1** `sc_config::authentication`: the `authentication` section (`shared_session_cookie`
  moved from Development, `session_ttl_hours`), the provider record spec with presets (Google,
  Microsoft, GitHub, GitLab, custom), stored under the internal key `oauth_providers`. Live
  session lifetime through `AppMounts::session_ttl` and `SessionStore::login_for`; read at boot
  and on save, reset by Clear all. Tests: unit tests in `sc-config` and `sc-auth`.
- [x] **F8.2** Admin API `listOAuthProviders`, `getOAuthProviderSpec`, `createOAuthProvider`,
  `updateOAuthProvider`, `deleteOAuthProvider` (secret redacted and merged back).
- [x] **F8.3** The flow (`sc-server/src/oauth.rs`): `/_feldspar/oauth/{providers,{name}/start,
  callback,complete}`, authorization code + PKCE, one callback on the admin UI's host, a binding
  cookie, admin-only on the admin host, optional account creation for applications. Test:
  `oauth_sign_in.rs` against a fake provider (PKCE, secret, account creation, unverified email,
  another browser refused, replay refused, admin-only, lifetime, shared cookie, delete).
- [x] **F8.4** Admin UI: the Authentication tab's provider list and form, the callback URL to
  register, buttons on the sign-in page and `?oauth_error=`. Tests: `oauthProviders.test.ts`.
- [x] **F8.5** Applications: `oauthProviders()` / `oauthSignInUrl()` in the generated client,
  buttons on the scaffold's `Login.tsx`, the runtime README. Tests: the generated client and the
  scaffold's login screen type-check.
- [x] **F8.6** User feedback: an OIDC provider's claims (`name`, `given_name`, `groups`, …) are
  thrown away. Per provider: `claim_fields` (`claim=field` lines) writes claims onto admin-added
  users columns at every sign-in; `groups_claim` + `group_roles` (`group=role` lines, never the
  admin role) set the role at every sign-in, demoting only a role the mapping manages; the
  `login` event's payload gains `{ provider, claims }`, carried through a second-factor
  challenge (a nullable `sign_in` column on `_fd_password_tokens`). Tests: `sc-config` unit
  tests, `oauth_sign_in.rs`.

## F9 — Who may use an application

User request: three settings on every application. **`min_role`**: a user with a less privileged
role (a higher role number) may not use the application at all — no sign-in, no endpoint.
**`max_role`**: every caller's role is capped at it while they use the application (an admin on
an app with `max_role` 20 is treated as role 20). **`access_if`**: a formula with `user` in
scope, as in an ownership formula (`user.department === "Finance"`, or a condition on the time),
that must hold.

- [x] **F9.1** `Application::{min_role, max_role, access_if}`, stored in three nullable
  `_fd_applications` columns; `sc_app::admit` (refuse, or admit with the role capped),
  `validate_access` on save (roles in range; the formula against the users table, no row, no
  module or `predict` call). Tests: `sc-app` unit tests.
- [x] **F9.2** Enforcement on every application surface through `router::app_caller`: API
  providers (a refused caller reaches only `SIGN_IN_ENDPOINTS`), frameworks
  (`AppRequest::admitted`; Saltcorn UI sends a refused caller to sign in), static directories,
  upload slots, the live socket and its re-check, the Analytics API. A sign-in as a refused
  account is refused in `apply_session` before a session exists (REST, rendered forms, OAuth).
  Tests: `sc-server/tests/app_access.rs`, and one in `saltcorn_ui_render.rs`.
- [x] **F9.3** The admin API (`min_role`, `max_role`, `access_if` on create, update, list and
  backup), the application form's "Who may use this application" section, and the MCP tools
  (`describe_applications` shows `access`; `update_application` changes it with
  `allow_access_changes`).

## F10 — Saltcorn 1 import: the data layer

A real v1 backup (orders with stored calculated fields, a key from `users`, an agent and a
workflow) found what the first importer left behind. Fixture:
`sc-server/tests/fixtures/saltcorn-v1-feldsparimport.zip`.

- [x] **F10.1** v1 calculated fields, stored or not, become non-stored calc fields: a plain
  calculation or a Ⱶ-join as written, a dot-join (`publisher.name`) as the Ⱶ-path it means,
  an aggregation as a formula over the incoming relation (`childↃkey…`). A calculated child
  field has no column, so it is inlined into the aggregation's arrow.
- [x] **F10.2** A reference (or calculated field) on the users table onto a table of the
  backup is added after the tables, and its values written after their rows.
- [x] **F10.3** v1 bcrypt password hashes are carried; `verify_password` picks the scheme from
  the hash, and a login with a bcrypt hash rehashes it with argon2id.
- [x] **F10.4** v1's `Agent` action becomes an agent: Table skills as `query_table` /
  `insert_row`, JavaScript tools as the new `run_js_code` agent trait (code kept in the agent,
  no trigger), Trigger skills as `run_trigger`, and the LLM plugin's settings as the provider.
  Agents refused for want of a trigger are retried after the triggers.
- [x] **F10.5** v1 workflows cross step for step (`TableQuery`, `ForLoop`, `SetContext`,
  `UserForm`, `TerminateWorkflow`, `modify_row` on a table, other actions by name), with
  their variables rewritten to where this engine keeps them.
- [ ] **F10.6** `sc-expr`: an aggregation (`.sum("f")`) or join over a *calculated* field
  passes validation and then fails on every read (`column … does not exist`). Validation
  should refuse it, or the translator should inline the field's formula.
- [ ] **F10.7** A v1 workflow step's `only_if`, a `ForLoop` index variable, and v1's locks and
  error-handler steps have no counterpart yet; such a workflow is reported and left out.
- [x] **F10.8** Every v1 agent skill gets a deliberate outcome: `Subagent` as `subagent`
  (targets written first, so chains restore), `Fetch` as `http`, Table's `max_rows`, each
  converted skill's additional prompt appended to the agent's system prompt, a Button-mode
  JavaScript skill and built-in compaction reported as what they are, and a note for the rest.
  A restored agent whose trait still fails (a trigger that was not imported) keeps its other
  traits, the failing one dropped with a warning.

- [x] **F10.9** Every one of v1's 31 built-in actions has a deliberate outcome on import:
  translated (mostly into a `run_js_code` body in v1's scope, `send_email` into this one's
  templates), or refused with the reason. Same-named actions (`delete_rows`, `send_email`,
  `run_js_code`) are translated too, because their settings differ. Multi-step triggers
  run their steps, a view's or page's button that names a built-in action becomes a trigger,
  and workflow steps use the same converter.
- [ ] **F10.10** What F10.9 refuses: `send_email` with a view as its body (needs
  view-to-email rendering), a confirmation field, `notify_user` (needs notifications),
  `emit_event`, and server-side `sleep` / `loop_rows`' interval (no timers in a code body).

## S1 — Saltcorn UI view runtime: remaining hardening from security review #36

`{{= }}` no longer evaluates row data (see the CHANGELOG). What the review also recommended:

- [ ] **S1.1** Run the Saltcorn UI view runtime in its own worker, so a formula that escapes the
  evaluator's `vm` context does not share a realm with other modules' calls.
- [ ] **S1.2** Clamp the view call's file host and `V1Trigger.run` to the viewer's authority.

## S2 — Claiming a fresh instance

- [x] **S2.1** A first-user token (`first_user_token`, set with `set-cfg` before the first
  `serve`) that creating the first user requires; the admin UI takes it from
  `?first_user_token=`, and Clear all keeps it.
- [x] **S2.2** The first-user token can also be set with `FELDSPAR_FIRST_USER_TOKEN`; when both it
  and the stored setting are set, either is accepted.

## D1 — Installing from one line

- [x] **D1.1** `scripts/install.sh`, the curl-to-sh installer: Debian, Ubuntu and Alpine on
  x86_64; installs the static release at `/opt/feldspar`, `feldspar` on `PATH`, and only
  `ca-certificates`, a downloader and `tar` beside it. `build-static.sh --release` publishes it
  to the bucket as `install.sh`.
- [x] **D1.2** `feldspar setup`: a development instance (user config, `feldspar serve` by hand) or a
  production one (system account, `/etc/feldspar/feldspar.toml`, systemd unit or OpenRC
  script), over SQLite or PostgreSQL, local (installed when not running) or remote; asked at a
  terminal or given as flags, with `--server` and `--dev` as presets that ask nothing.
- [x] **D1.3** `feldspar setup` installs Node.js (with npm 9.3 or newer) and a headless browser,
  as `setup-host.sh` does, so that it can replace that script.
- [ ] **D1.4** An end-to-end run of `feldspar setup --server` on Alpine with OpenRC. Debian and
  Ubuntu have been run under systemd, and Alpine so far only through its plan.
- [x] **D1.5** Three ways to get the executable and no more, for the general release: the curl
  installer, the tarball by hand, and a source build that runs where it was built. The static
  artifact is retired (TODO-portable-release R3.3) and `debian13-python` is no longer published;
  `build-static.sh --deploy` and `--variant`, and the installer's `--variant`, are gone;
  `scripts/setup-host.sh` is replaced by `feldspar setup`, which gained Fedora/RHEL, openSUSE
  and Arch and the bundled Python's `SSL_CERT_FILE` check; the tarball's `install.sh` links
  `feldspar` onto `PATH`. docs/OPERATIONS.md §1–§3 rewritten, §12 (Docker) and §13 (releases)
  added. Still to do by hand: one real `feldspar setup --server` on Fedora (the old script's
  run there does not cover the port), and deleting `feldspar-debian13-python.tar.gz` from the
  bucket once no host fetches it.

## M1 — Migrations

The design is TECHNICAL_DESIGN §5.3. The registry starts empty: nothing from
`TABLES_RENAME.sql` becomes a migration.

- [x] **M1.1** The `sc-migrate` crate (depends on `sc-db` only): `Migration`, `Body::{Sql, Rust}`,
  `MigrationCtx` (transaction, backend, `table_exists`, `column_exists`), the empty
  `MIGRATIONS` registry with a check that ids are well-formed, unique and sorted.
- [x] **M1.2** The runner, `sc_migrate::run(&driver)`: `_fd_migrations`; a new database
  stamped with every id; a pre-framework database (has `_fd_*` tables) gets an empty record;
  each pending migration in its own locked transaction with its record; refusal on an unknown
  id; failure names the migration. `run_one(id)` for tests. Tests on Postgres and SQLite, using
  test-only registries: stamping, running, a second start running nothing, rollback on failure,
  the unknown-id refusal, two concurrent runners.
- [x] **M1.3** Call it from `sc_cli::connect_catalog` before `Catalog::init`; log each applied
  migration and its duration.
- [x] **M1.4** `feldspar migrate status` and `feldspar migrate`.
- [x] **M1.5** Retire the prototype wording: `bootstrap_table`'s "There is no migration
  framework here" message; freeze `TABLES_RENAME.sql` with a header saying so; ask the human
  to update CLAUDE.md's "Status" paragraph (new database changes the bootstrap cannot make
  are migrations in `sc-migrate`, each with a test).

## O1 — First-run onboarding

- [x] **O1.1** The first admin to sign in is shown a sequence of dialogs, written in a small
  dialog language in the admin UI (`ui/admin/src/onboarding/flow.ts`: `ask`, `say`, `form`,
  `run`, `finish`). The script (`onboarding/script.ts`) asks how to build: **Generative AI**
  uses the provider already there or sets one up in a form here, then makes an `admin_copilot`
  agent and opens its chat, or (TODO-app-constructor AC5.3) creates a React application with a
  construction and opens Plan & build; **Point and click** creates a Saltcorn UI application, selects it
  and points at Tables; **Write code** goes to the MCP settings, or creates a React application
  and opens the IDE. `authStatus.onboarding_pending` / `finishOnboarding` keep it to once.
- [ ] **O1.2** A way to run it again (a link under Settings, or `#/onboarding`).
- [ ] **O1.3** Point and click: create the first table in the dialog (blank, or from a CSV), add
  it to the new application's tables, and offer to generate its views.
- [ ] **O1.4** Generative AI: offer the models the provider lists (`fetch_host_models`) instead
  of a free-text model name, and test the key before the copilot is made.
- [ ] **O1.5** Translations of the onboarding's messages in `ui/admin/src/locales/*.json`.

## A1 — Sign-ins that survive closing the browser

User report (P0): users sign in again every time the browser closes, although
`session_ttl_hours` is 8760. A browser's `sc_session` had no `Max-Age`; only a native app's did.
Decision: persistent by default, with an instance setting to turn it off and a per-sign-in
"remember me". Sliding renewal is declined (expiry stays fixed at login, design §7).

- [x] **A1.1** `persistent_session_cookie` (Settings → Authentication, default on, live): a
  browser sign-in's cookie gets `Max-Age` = the session's lifetime in `apply_session` and the
  admin handoff. `remember: false` on password login and set-password, and a "Remember me"
  checkbox on the Saltcorn UI login form, give a session-only cookie for that sign-in. Tests in
  `sc-server/tests`.

## A2 — Email verification for sign-ups

User request: an application where somebody signs up with an email address and has full access
only after following a link emailed to that address. The `users.email_verified` flag already
exists (security review #41: sign-up leaves it `false`; a reset or invitation link and an
identity provider sign-in set it), but nothing sends a verification link or acts on the flag.
Decision: an unverified account keeps its role and is **served as a less privileged role** by
an application that requires verification, the way `max_role` caps (F9). So every way of
proving the address (the new link, a reset link, an invitation, an identity provider) gives
full access with nothing further to do, and turning the setting off restores it.

- [x] **A2.1** REST settings `verify_email` and `unverified_role` (default 100), with an optional
  `verify_email_subject` / `verify_email_body`. `sc_auth`: a `verify` token purpose (48 hours),
  `redeem_email_verification`, and the password links refuse a verify token.
  `sc_app::cap_role` serves an unproven account as `unverified_role`. Sign-up emails the link
  (`{origin}/verify-email#token=…`), and `POST {mount}/verify-email` and
  `POST {mount}/resend-verification` are added. The user summary gains `email_verified`.
  Test: `sc-server/tests/app_email_verification.rs`.
- [ ] **A2.2** The React scaffold's `/verify-email` page and a "check your email" banner, and the
  builder agent's prompt.
- [ ] **A2.3** Saltcorn UI applications: the sign-up form sends the link and the framework
  serves `/auth/verify-email`. Until then, Saltcorn UI sign-ups are not verified.

## T1 — Trigger cascade depth

User report: a background agent run's tool called the app's `case_action` trigger, whose outbox
insert trigger fired `mail_deliver` at depth 6, past the limit of 5. The refusal was only
reported (stderr, `error` event), so the tool said "ok" and no mail was sent. Decisions: raise
the limit to 10 (a constant, not a setting); an agent's library tool call stays in the chain for
the message but is not counted; a depth refusal is returned to the synchronous caller that began
the cascade. Declined: a same-trigger-same-row loop detector (it would refuse the
insert-or-update write-back pattern).

- [x] **T1.1** `MAX_DEPTH` 10; agent tool calls not counted (`run_tool_code`); depth refusals
  returned to the nearest waiting caller (`sc_catalog::cascade`: `run_trigger_in`, code-body
  runs, agent tool calls); 8 MiB worker stacks in `sc-cli`; the counting documented in
  `describe_triggers`, `save_trigger`, the JavaScript help topic and §10.2. Test:
  `sc-agent-builtins/tests/library_tools.rs`.
- [ ] **T1.2** (Proposed, not decided) `deferred` insert triggers: run after commit in a new
  chain, for queue-like tables (mail outbox, notifications, webhooks). Must keep the untrusted
  origin mark and needs its own bound, since restarting at depth 0 would unbound a loop.

## SC1 — Schema tools for agents (unique, constraints, attributes, defaults)

User report (P2 – Schema, retested 2026-11-02): `alter_field unique: false` did nothing, so the
`<table>_<field>_key` constraint stayed and `drop_field` was refused because of it;
`describe_schema` reported every field as `"unique": false`; a default looked impossible on an
optional field; `edit_schema` could not set `string.options` or a unique constraint over two
columns. The engine (`schema_edit`) could already do most of this; the MCP layer did not pass it
on, or described it wrongly.

- [x] **SC1.1** `edit_schema`: `alter_field unique`, `add_constraint` / `drop_constraint`,
  `attributes`, settings an op does not use refused by name; `describe_schema` reports `unique`
  and a `constraints` list; the `default` descriptions say optional fields may have one;
  module table declarations may give an optional field a `default`.
- [ ] **SC1.2** (Proposed, not decided) Audit columns: `created_at` / `created_by` /
  `updated_at` / `updated_by` kept by the row layer, or an "on update" expression beside the
  default. A default already covers the `created_*` pair (`user && user.id`); `updated_*`
  needs a value on every update, which nothing supplies today.

## B1 — Reinstall dependencies when the manifest changes

User report (retested 2026-10-29): `feldspar build-app` and the MCP `buildApplication` never run
`npm install` once `node_modules` exists, so a newly added dependency fails the build with TS2307.

- [x] **B1.1** The install step runs when its marker is absent **or** the project's manifests
  (`package.json` and lockfiles) differ from the ones the last install saw, recorded as a content
  hash in `<marker>/.feldspar-install`. An existing `node_modules` with no stamp is adopted
  without an install when every declared dependency is present. The quick (dev-loop) build uses
  the same check.

## UX1 — Admin UI: clearer grouping, names and a home page

The admin UI is an index of everything rather than a place to start, its sidebar puts users,
settings and agents under "Data Layer", and the same thing goes by several names. The
user-facing name for the automation entity is **Triggers** (what Saltcorn 1, the API and the
routes call it).

- [x] **UX1.1** Names and grouping: the sidebar's "Actions" becomes "Triggers"; the one "Data
  Layer" group becomes Data (Tables, Files, Streams), Automation (Triggers, Agents), Insights
  (Analytics) and Administration (Users, Settings); an application's own Settings link says
  "Application settings"; page pre-titles use the sidebar's group names; the tables list shows
  a role's name without its number, and the entities list names a file store's public floor as
  the role is named.
- [x] **UX1.2** A Home screen as the default route (`#/home`): what needs attention (triggers in
  error, failing backups, failed checklist runs), the applications, counts linking to each
  list, recently edited entities, system health (version, uptime, database, disk, last backup),
  and a getting-started list while the installation is nearly empty. All entities stays, under
  its own sidebar entry. `#/` and old links keep working.
- [ ] **UX1.3** Empty states that explain: each list's empty state says in one sentence what the
  entity is for and has its create button; `HelpLink` on the main list screens.
- [ ] **UX1.4** Settings holds settings only: Backup, System and Modules move to their own
  Administration entries, with the old `#/settings/<tab>` links redirecting.
- [x] **UX1.5** A shorter sidebar: no Home entry (the logo goes home), All entities first in
  Data, and one "Coding agent" link per application instead of "Build with Claude" beside it.
  Which one it opens is an application setting (`coding_agent`: the built-in coding agent or
  Claude Code), and the selector always names one; Claude Code can be chosen only where it can
  start. Unset, it opens Claude Code where Claude Code can start, else the built-in agent.
- [x] **UX1.6** Where Claude Code is: a "Claude Code executable" setting under Development
  (`claude_code_path`, shown while Claude Code in the IDE is on, refused on save unless an
  absolute path to an executable file). Looked up as `--claude-cli`, the setting, `PATH`, then
  the usual install locations; a path given explicitly is never replaced by another. The
  Development tab shows which `claude` runs and its version, or why there is none. The child
  gets the executable's directory first on its `PATH`, so an nvm install finds its `node`.

## UX2 — Application settings in tabs, declared by the framework, saved as you edit

The application form put every part of the record — identity, framework, tables, triggers,
APIs, CSP, roles, development options — on one Settings tab.

- [x] **UX2.1** Settings tabs declared by the framework: every part of the form is a named group
  (`identity`, `framework`, `tables`, …, and the screens `views`, `pages`, `library`,
  `translations`), and a framework declares its tabs (id, label, groups in order). A framework's
  own settings name their tab with `tab` (a `section_header` with `tab` applies to its section).
  The default layout is Framework, Data, Triggers & Streams, API, Security, Development,
  Translations; Saltcorn UI declares Site, Views, Pages, Library, Data, Users & Security,
  Advanced. A group a layout leaves out goes on its last tab; a bad layout falls back to the
  default. Old `…/edit` and `…/app-settings` links keep working.
- [x] **UX2.2** Autosave: an existing application saves as it is edited (toggles and selects at
  once, text after a pause, the subdomain on blur), one save at a time, with the state in the
  header. A new application shows its first tab and its tables (a scaffold is generated against
  them) and a Create button.

---

## R1 — Versioned releases

Releases get a version, `X.Y.Z`, so that a host can be pinned to one, go back to one, and tell
which one it runs; the version-less names stay the latest release, which existing hosts fetch.
The manual is docs/OPERATIONS.md §13.1.

- [x] **R1.1** `scripts/build-static.sh --release X.Y.Z`: refused unless `X.Y.Z` is at least the
  version in `Cargo.toml`, the newest `vX.Y.Z` tag and the newest in `versions.txt`, the checkout
  is clean, and this architecture's versioned tarball is not in the bucket. A new version is set
  in `Cargo.toml` and `Cargo.lock`, committed as `Release X.Y.Z` and tagged `vX.Y.Z` before the
  build; after it, `X.Y.(Z+1)-dev` is committed on top and the branch and tag are pushed,
  before any upload. At a commit already tagged (another architecture, or a run that failed)
  it only builds and publishes, finishing the branch push when it has not happened.
- [x] **R1.2** Published as `feldspar-X.Y.Z-linux-<arch>.tar.gz` (never replaced) beside the
  version-less latest names, with `versions.txt` (every version, sorted, each once) and
  `latest.txt` (the newest) in the bucket.
- [x] **R1.3** `install.sh --version X.Y.Z` installs that release, says plainly when it is not
  there, and refuses a downgrade without `--allow-downgrade`.
- [ ] **R1.4** Settings → System compares the running version with `latest.txt` and says when a
  newer release is out.
- [ ] **R1.5** Channels other than latest (`beta`, …), under names of their own.
- [x] **R1.6** A release that fails part-way is finished by running the same command again,
  from the tag or from the branch that has moved on to `X.Y.(Z+1)-dev` (0.1.1 died on an R2 500
  after its push and versioned upload, could not be retried, and was skipped). Every bucket call
  is retried; the versioned `.sha256` goes up last and marks an architecture as finished; a
  tagged, unfinished version resumes at its tag, reusing the tarball already built or building
  the tag with its own script in a worktree; an older version resumed after a newer one leaves
  the latest names alone.
- [x] **R1.7** `scripts/revoke-release.sh X.Y.Z` takes a version out of `versions.txt` and
  `latest.txt`, deletes its tarballs and checksums, and puts the latest names back to the
  release before it when they held it.

## BK1 — Back up columns of database types feldspar does not know (bug report: `halfvec`)

`feldspar backup` aborted on a table an app made with raw SQL holding a pgvector `halfvec`
column: the Postgres driver decodes only the types it knows, so `SELECT *` failed.

- [x] **BK1.1** The Postgres driver reads a result column of a type it cannot decode as its text
  (`col::text`), and sends a text value to a parameter of such a type in Postgres's text format.
- [x] **BK1.2** Introspection spells `halfvec` and `sparsevec` with their type modifier, as it
  does `vector`.
- [x] **BK1.3** A restore recreates a column of such a type as it was (`ApplyOptions::database_types`),
  and its rows go back in. Test: a round trip of `halfvec`, `sparsevec` and `interval`.
- [x] **BK1.4** A raw-SQL HNSW index on a `halfvec` column restores too: introspected as a vector
  index, recreated with `halfvec_cosine_ops` (BK1.5). Its own operator class is not carried, so
  an L2 or inner-product HNSW index comes back as a cosine one.
- [x] **BK1.5** `halfvec(n)` is a vector (`BasicType::HalfVector`): read and written as a JSON
  array, `nearest` and embeddings work on it, a vector index uses `halfvec_cosine_ops`. Not
  offered in the type picker, and not created by an admin or agent (only restored).
- [x] **BK1.6** A backup writes vector, half-vector and sparse-vector values compactly (base64 of
  their binary form, tagged), and a restore reads both that and the older spellings.

## AU1 — `asUser(<own id>)` in an application that lowers the caller's role (bug report)

An administrator (stored role 1) in an application with `max_role: 30` could not act as
themselves: `asUser(user.id)` compared the served role (30) with the stored one (1) and refused.
Every `@feldspar/imap` action that names its caller answered 422 there.

- [x] **AU1.1** `Principal::narrowed`: a caller naming their own id acts at the less privileged of
  the served and stored roles, with that role in their fields; naming anybody else is unchanged.
  The loaded `User` an actor carries is held to the same role. Tests: `sc-catalog` unit tests,
  and the report's case A through the real engine (`code_host_rls_boundary`).
- [x] **AU1.2** A refusal of the caller's authority that a module lets propagate stays an auth
  error (403 for a signed-in caller), not "configuration error" (422). Test: `v1_table`.
- [ ] **AU1.3** The report's "related observation": `db.asUser().<t>.count()` on a table with
  floors 1/1 and an ownership formula is refused for a caller served below the floor, where
  reading rows may be granted by the formula. Waiting on the reporter's repro.

## RC1 — `run_code` over MCP (user feedback)

There was no safe way to run a snippet once on the server (a one-off data migration, or trying
out code meant for an action), so everyone wrote throwaway test triggers.

- [x] **RC1.1** An MCP-only `run_code` tool (not offered to `admin_copilot`), in the triggers
  area: a `run_js_code` (or `run_python_code`) body run once, at the admin's authority, with
  `payload` and `timeout_ms`, through `TriggerDispatcher::run_snippet`. One transaction on the
  primary database: committed on success, rolled back on failure, and rolled back on success too
  with `rollback: true`. Committing needs `allow_edit`. Every run is logged with its code at
  info level. The answer carries the result and the console, and a failure carries the console
  lines. Tests: `sc-api` unit tests, `run_code_commits_a_migration_and_rolls_back_a_trial_run`
  in `sc-server`'s `mcp_server.rs`.

## OA1 — OAuth 2.0 tokens for application code (user feedback)

Gmail (Google is phasing out password IMAP) and other APIs need OAuth tokens. The report asked
for a redirect-callback recipe, the client secret in a secret store, and token refresh from a
scheduled trigger. Checked against the code: Gmail over IMAP was already covered by the Mail
module, a public GET code query could already answer a 302, and a Secret field already worked as
the secret store. The server's consent flow (PKCE, the binding cookie, sealed tokens) was
available to modules only.

- [x] **OA1.1** The consent flow's core moves from `sc_module::consent` to `sc_auth::consent`
  (`Asker`, `TokenStore::writer`, `StoreRequest`). The module keeps its own rule for where tokens
  may go. The completion writes as the server, or as the caller when the flow's code ran as its
  caller. Tests: `sc-auth` unit tests, `sc-module` and `sc-server` `module_consent`.
- [x] **OA1.2** `oauth.begin(…)` for application code bodies (JavaScript, a code library, and
  Python's `saltcorn.oauth`), as `op: "oauth"` on the `db` host (`sc_api::code_host::oauth`).
  Tokens may go into an application table's Secret fields, in a row the run can read now.
  `provider: "google" | "microsoft"` fills in the addresses. Tests: `sc-server`
  `app_oauth::a_code_action_and_a_custom_query_connect_an_account_and_keep_its_tokens`,
  `sc-python` `python_oauth`.
- [x] **OA1.3** `oauth.accessToken(…)`: the stored token while it is good for 5 more minutes,
  otherwise renewed at the token endpoint and written back (one renewal per row at a time;
  `refused` to renew after a 401). `invalid_grant` says to connect again. Tests: `sc-api` unit
  tests, `app_oauth::an_access_token_is_renewed_when_it_is_due`.
- [x] **OA1.4** Docs: the recipe in `tutorial-triggers.md` Step 5 (registering the client, the
  client secret in a Secret field, the connect action, a scheduled trigger), `code_api_js.md`, the
  editor's types (`codeTypes.ts`), and TECHNICAL_DESIGN §10. Test: `codeTypes.test.ts`.
- [x] **OA1.5** The hand-rolled path is kept working: a public GET custom query's
  `response({ status: 302, headers: { location } })` is a real redirect. Test:
  `app_oauth::a_public_get_query_answers_a_real_redirect`.

## SF1 — Secret fields from `edit_schema` (user feedback)

A user asked for encrypted credential fields in application tables (IMAP passwords, API keys,
refresh tokens), with "`secret: true` as a field option in `edit_schema`" as the simplest first
step. Checked against the code: Secret fields already existed (`DataFieldKind::Secret`, sealed
with the instance key, redacted on every client surface, readable by code bodies) and the admin
field editor could make one. MCP `edit_schema` could not, though `describe_schema` already
reported `secret: true`. Key rotation, a key outside the data directory and named app-wide
secrets are not part of this.

- [x] **SF1.1** `secret: true` on `add_field` and the fields of `create_table` in `edit_schema`;
  refused together with `references`, `expression` or `file_store`. On `alter_field`, `true` on a
  field that is already a secret is accepted (a described field sent back), while making a
  field a secret, or `secret: false` on one, is refused with the schema editor's reason. Tests:
  `sc-api` `mcp::schema` unit test, `sc-agent-builtins`
  `admin_copilot_schema_rules::a_secret_field_is_made_described_and_stored_sealed`.

---

## UP1 — Who may read a finished upload (user feedback)

A user reported that the files of an upload slot were readable by every signed-in user unless the
slot's hook returned `{ min_role }`: a signature one user uploaded was served to another. A
finished upload had its uploader as owner but no `min_role` of its own, so it inherited the
store's and folders' floors, and the owner rule only ever adds a reader. It is reachable by URL
through a static_dirs mount covering its folder, or `/files/serve` in a Saltcorn UI application.

- [x] **UP1.1** `read_role` on `UploadSlot`: the finished file's own `min_role` (`1` = only the
  uploader and admins; absent = inherit, as before). New slots (form, MCP, scaffold,
  `UploadSlot::new`) default to `1`; a stored slot without the key keeps inheriting. A hook's
  `min_role` can tighten it, not loosen it. `save_application` warns when an inheriting slot's
  folder is served by a route at a floor looser than admin. Docs: `code_api_js.md`,
  `tutorial-file-fields.md`, §2.3. Tests in `app_uploads.rs` and `sc-app` unit tests.

## IV1 — Integrity violations are the caller's fault (bug report)

A row write with a foreign key to a missing row returned 500 with Postgres's own text, in the
server's locale and naming the table and constraint. Only a violation of a catalog constraint
(an admin's unique key or row constraint) was mapped to a 400.

- [x] **IV1.1** `sc_access::rows::constraint_message` maps SQLSTATE 23502/23503/23505/23514 with
  no catalog constraint to a 400 with a short English sentence naming the field (found by
  Postgres's default constraint names, or the column the server reports for `NOT NULL`). A unique
  constraint with no admin message gets the same sentence instead of the database's. Tests:
  `sc-access` unit tests, `sc-api` `constraints::an_unexplained_integrity_violation_…`.

## BC1 — Breadcrumbs in the admin UI (user feedback)

It was easy to get lost: an application's checklist run said only "Checklist run" over the
checklist's name, and a table's data grid "Table data" over the table's label, with nothing
saying where the screen sits or how to get back up.

- [x] **BC1.1** Every screen that is not the root of a sidebar section shows the trail of screens
  above it in place of its pre-title, each step a link (`breadcrumbs.ts`, `PageHeader`'s
  `crumbs`); root screens keep their group pre-title. The agent chat, which has no page header,
  shows it in its top bar. Test: `ui/admin/src/breadcrumbs.test.tsx`.

## UM1 — Unsafe modules, and a bundled bash module (user request)

Some modules exist to do what no permission set bounds, such as run any program on the server.
They need a declaration, and an operator's switch that allows them.

- [x] **UM1.1** A module declares itself unsafe with `"feldspar": { "unsafe": "<why>" }` in its
  `package.json` (and a bundled one also with `"unsafe"` in `feldspar-module.json`). It is
  installed, loaded and run only on a server started with `FELDSPAR_ALLOW_UNSAFE_MODULES=1`
  (`sc_module::unsafe_modules`), checked at install (sc-server `install_module`), at load
  (`modules::load_one`) and on each call. Tests: `unsafe_modules` unit tests, `bundled::tests`.
- [x] **UM1.2** The `shell` ask surface: an unsafe module's actions get `shell.bash(script, { cwd,
  env, timeout_seconds })`, run by the server through `sc_proc` (cleared environment, timeout,
  process group). Inventory row `UNSAFE_MODULE_SHELL`.
- [x] **UM1.3** `plugins/bash` (`@feldspar/bash`): the action `run_bash_script`, after v1's
  `@saltcorn/bash`. Tests: `tests/bundled_bash.rs`, `bundled_catalog`'s agreement check,
  `node --test plugins/bash/test`.
- [x] **UM1.4** Say "unsafe" on the Modules tab's catalog card and disable Install when the switch
  is off (`unsafe` on `bundled_module_schema`, `unsafe_allowed` on the listing, client.ts in the
  four UIs). v1's script from a row field and write-back of exit code and output to fields.
  Tests: `modules.test.ts`, `modules_api`'s catalog listing, `bundled_bash`, `node --test
  plugins/bash/test`.
- [x] **UM1.5** Modules supply **agent traits**: v1's `exchange.agent_skills` (or `agent_skills`)
  — a skill class with `skill_name`, `configFields`, `systemPrompt()` and `provideTools()` — is
  read at load (`AgentSkillManifest`), described per configuration on the worker
  (`sc_module::agent_skills`), and made an `AgentTrait` in sc-server (`module_traits`). The agent
  registry is now replaced on every module change (`sc_agent::LiveRegistry`,
  `AgentServices::install_module_traits`), and `run_agent` follows it. Tests: `agent_skills` and
  `module_traits` unit tests, `agents::tests`, `registry` tests.
- [x] **UM1.6** The bash module's `run_bash` trait, after v1's "Run Bash command" skill: runs the
  model's command locally, or over SSH (`shell.ssh`: `ssh -o BatchMode=yes … "bash -s"`, script
  on stdin, `HostCommand::stdin_file`). An unsafe module's tools are offered only to an
  administrator's run at the admin console, in act mode. Tests: `bundled_bash`, `unsafe_modules`
  (ssh argument checks), sc-proc's stdin test, `node --test plugins/bash/test`.

## IP1 — Feldspar as an OAuth 2.0 / OpenID Connect identity provider (user request)

GOALS: "can be an identity provider. Option to enable oauth2 server", and design §7.2's one line
("`sc-auth` exposes the authorization-code/PKCE endpoints when enabled"). None of it is built.
Feldspar is only an OAuth **client** today: F8 signs people in with an external provider, and
OA1 gets tokens from one. An application cannot do this well by itself either. A code query never
sees the `Authorization` header (`ApiRequest::headers`), so `client_secret_basic` and a bearer
token at `/userinfo` are out of reach. `crypto` has HMAC only, so there is no RS256 `id_token` and
no JWKS. So this is core work.

Decisions this milestone takes (change them here before starting, not halfway through):

- **Per application, off by default.** An application turns the provider on. Its issuer is
  `https://<the application's host>`, its clients are registered on it, and F9's `min_role`,
  `max_role` and `access_if` decide who may sign in to a client through it. One signing key set
  serves the whole instance. **The admin host is never an issuer.**
- **Its access tokens are for `/userinfo` only.** They do not call the issuing application's API.
- **Authorization code with PKCE only.** No implicit grant, no password grant, no client
  credentials, and no dynamic client registration: an admin registers every client. Not for
  the MCP server either; it keeps its bearer token. PKCE `S256` is required
  of every client, confidential ones included (OAuth 2.1).
- **OpenID Connect Core on top.** `openid`, `email` and `profile` scopes, an `id_token`, and
  UserInfo and discovery, so that off-the-shelf relying parties (oauth2-proxy, Grafana, Nextcloud,
  Gitea, any `openidconnect` library) work with no Feldspar-specific code.
- **Tokens are stored as API tokens are** (`sc_auth::tokens`): opaque, prefixed, shown once,
  SHA-256 at rest. They are a **separate kind** that `/mcp`, the build host and the app API never
  accept.
- **Codes and grants live in the database, not in memory.** The relying party's server calls
  the token endpoint, not the browser, so it can land on any node.
- New tables are additive and stay with the bootstrap. No migration is needed.

- [x] **IP1.1** Storage and settings. `Application::identity_provider` (a nullable column, off
  when null). `_fd_oauth_clients`: `client_id`, a display name, the application, `confidential`,
  the SHA-256 of the client secret, exact `redirect_uris`, allowed scopes, `skip_consent` for a
  first-party client, and who created it and when. `_fd_oauth_codes`, `_fd_oauth_grants` (one per
  user and client: the scopes consented to and the refresh-token family) and
  `_fd_oauth_tokens`. Tests: `sc-auth` unit tests for minting, hashing and lookup, and a refused
  lookup of another application's client.
- [x] **IP1.2** Signing keys. `_fd_oidc_keys` with a `kid`, the algorithm, the public JWK and the
  private key sealed with the instance key (`sc_catalog::secrets`). There is an RS256 key, which
  is OIDC's default `id_token_signed_response_alg`, and an ES256 key. Each is made on first
  enable. Rotation: a new key signs from now on, and the old one stays in the JWKS until every
  token it signed has expired. Use the `rsa`/`p256` (or `aws-lc-rs`) crates already in
  `Cargo.lock`. Do not hand-write JWT encoding. Backups carry the sealed keys. Tests: sign and
  verify round trips, rotation keeps the old `kid` published, and a restore onto an instance with
  another key says so rather than serving keys it cannot open.
- [x] **IP1.3** Discovery and JWKS on an enabled application's host:
  `/.well-known/openid-configuration`, `/.well-known/oauth-authorization-server` (RFC 8414) and
  `/_feldspar/oidc/jwks`. They are raw routes with `RouteAuth::Public` (update `RAW_ROUTES` and
  the pinned list in `tests/raw_routes.rs`). On a disabled application, or on the admin host, the
  answer is 404. Tests: the metadata's URLs, algorithms and `code_challenge_methods_supported`,
  and the 404s.
- [x] **IP1.4** `GET /_feldspar/oidc/authorize`. Check the client and the **exact**
  `redirect_uri` before anything else. A bad one is an error page, never a redirect.
  `response_type=code`, `code_challenge` (S256), `state`, `nonce` and `scope` are carried through,
  and an error after that point goes back to the client as `error=…&state=…`. With no session
  there is a server-rendered sign-in that goes through the one session path (password, second
  factor, external providers, disabled accounts, F9 admission), so nothing is checked twice in
  two places. Then a consent page (a CSRF-protected POST) unless the grant already covers the
  scopes or the client skips consent. `prompt=none`, `prompt=login` and `prompt=consent` are
  supported. The code is single-use, lives 60 s and is stored hashed, bound to the client, the
  redirect URI, the challenge, the nonce, the user and `auth_time`. Tests: an open-redirect
  attempt, an unregistered URI, a missing PKCE challenge, a refused F9 user, a disabled user, a
  consent page POSTed cross-site, and `prompt=none` with no session.
- [x] **IP1.5** `POST /_feldspar/oidc/token`, form-encoded. Client authentication is
  `client_secret_basic` or `client_secret_post` for a confidential client, and none for a public
  one, which must rely on PKCE. Make it CSRF-exempt by **ignoring cookies entirely**, as `/mcp`
  does, written as a property of the route's authentication and not as a path test. Grants:
  `authorization_code` (with the verifier checked; a code used twice revokes everything issued
  from it) and `refresh_token` (rotated on every use; a reused one revokes the family). The answer
  is an access token (10 min), a refresh token, and for `openid` an `id_token` with `iss`,
  `sub`, `aud`, `exp`, `iat`, `auth_time`, `nonce`, `at_hash`, plus claims for the granted scopes.
  `sub` is a stable per-user identifier, not the email address. `Cache-Control: no-store`.
  Rate-limited per client and per IP (`sc-ratelimit`). Tests: each error code from RFC 6749 §5.2,
  code reuse, a wrong verifier, another client's code, an expired code and refresh reuse.
  Done as described, with these details (CHANGELOG has the rest):
  `identity_provider` is a nullable boolean column. The keys are made on first use, not on
  enable. The `id_token`'s `auth_time` comes from a new nullable `_fd_sessions.started_at`
  column. Clients and keys travel in the backup with the application that is a provider.
- [x] **IP1.6** `GET`/`POST /_feldspar/oidc/userinfo` with `Authorization: Bearer`. Add
  `userinfo_endpoint` to `sc_server::oidc::metadata` when it exists (discovery leaves it out
  until then); `sc_auth::authenticate_oauth_access_token` is the lookup. Claims
  follow the scopes: `sub`; `email` and `email_verified`; and for `profile`, `name` and the
  F8.6-style fields. A client may map further user fields to claims (`role`, `groups`, a
  department), set on the client and validated against the users table. Tests: claims per scope,
  an expired token, a revoked token, and an IdP access token refused at `/mcp` and at the app's
  REST API.
- [x] **IP1.7** Revocation. `POST /_feldspar/oidc/revoke` (RFC 7009). A grant ends when the
  account's authentication epoch moves (`sc_auth::epoch`: password change, second factor change,
  disabled), when the account is deleted, and when the client is deleted. RP-initiated logout
  (`end_session_endpoint`) ends the Feldspar session and returns to a registered
  `post_logout_redirect_uri`. Tests: each of these ends a refresh token and an access token.
- [x] **IP1.8** Admin API and UI. `identity_provider` is already in the codec's JSON
  (`application_json` / `application_from_body`) and kept by `updateApplication` when absent, but
  not yet in `sc-api`'s application schema or the generated clients. The storage functions are
  in `sc_auth` (`register_oauth_client`, `list_oauth_clients`, `regenerate_oauth_client_secret`,
  `delete_oauth_client`, `rotate_signing_keys`, `list_signing_keys`). An "Identity provider" tab
  on the application: the switch, the
  issuer and discovery URL to copy, and clients (create, edit, delete). The secret is shown once,
  with "regenerate" available. Also each user's grants, with revoke. Regenerate `client.ts` in
  the four UIs. MCP: `describe_applications` shows whether the provider is on and how many
  clients it has, but **no tool mints a client secret**. Tests: admin API tests, including a
  non-admin refused, and the UI's vitest.
- [x] **IP1.9** Interoperability. An end-to-end test in `sc-server/tests/oidc_provider.rs` drives
  the assembled router on a real port with the `openidconnect` crate as a dev-dependency: the
  discovery document, then authorize, sign-in, consent, token, `id_token` verification against
  the JWKS, userinfo, refresh and revoke. Also check by hand with one real relying party (e.g.
  oauth2-proxy or Grafana) and record it in the CHANGELOG. Extend `catalog_teardown.rs` if a new
  service holds the catalog.
- [x] **IP1.10** Docs. Replace §7.2's one line in TECHNICAL_DESIGN with the design: issuer,
  endpoints, storage, keys, what is deliberately not supported. Add a tutorial, "Let another
  service sign in with your application's users" (registering a client, then oauth2-proxy or
  Grafana as the worked example).
  Done (CHANGELOG has the details). A few choices differ from the text above or fill it in:
  - Mapped claims are given whenever `openid` is granted.
  - An epoch change revokes tokens but keeps the consent.
  - Logout does not revoke the client's tokens.
  - The `/revoke` and `/logout` POST are cookie-less and CSRF-checked respectively.
  - The admin tab is a settings group of its own.
  - The hand check was oauth2-proxy 7.15.6 in Chromium. Grafana was not tried.

---

## AT1 — API tokens for an application's users (user feedback)

A Saltcorn 1 user could generate an API token and call the REST API with it as themselves.
Feldspar has `_fd_api_tokens`, but only an admin can mint one, only for themselves, and it reaches
only `/mcp` and module routes. An application's API (`router::app_caller`) reads the session
cookie and nothing else, and IP1's access tokens are for `/userinfo` only. A script can log in and
replay the cookie and the CSRF token, but that ties it to a password and fails under 2FA.

Decisions (approved):

- **One table, a new kind.** `_fd_api_tokens` gains a nullable `application_id` (additive, so the
  bootstrap adds it; no migration). An application token has its own prefix, `fsat_`, so an older
  Feldspar, which requires `fspk_`, refuses it outright. `/mcp` and module routes refuse it; an
  application host accepts nothing else, and only its own application's.
- **It names a user.** On an application's host, `Authorization: Bearer` is read before the
  cookie. A token that authenticates goes through the application's admission (`min_role`,
  `max_role`, `access_if`) as a session's user does; one that does not is a `401` saying why,
  never the public. **A bearer request's cookie is ignored**, so the CSRF exemption bearer
  requests already have cannot lend a cookie's authority to anybody.
- **Off by default, per application**: the `api_tokens` attribute, and `api_token_min_role`, the
  least privileged role that may mint one (default: any signed-in user).
- **The user mints their own**, with a session the application's host issued, at
  `/_feldspar/api-tokens` (list, create, revoke) and on a page there. A token cannot mint tokens.
  The generated client gets `apiTokens`. An admin lists and revokes an application's tokens on
  its Security tab, and does not mint as somebody else there.
- **The CLI mints for anybody** (`feldspar api-token create --app SUBDOMAIN --email …`): the
  operator's tool, as `create-user` is.
- **Header only.** No `?access_token=`, which ends up in logs. Saltcorn 1 tokens are not imported.
- **No live socket** for now.
- **Audit:** one `Info` line per request — label, application, method, path, status.

- [x] **AT1.1** sc-auth: the `application_id` column, the `fsat_` prefix, `mint_app_api_token`,
  `authenticate_app_token`, listing and revoking per application and per user; `/mcp` and module
  routes refuse an application token. Tests in `sc-auth/tests/db_api_tokens.rs`.
- [x] **AT1.2** sc-app: the `api_tokens` and `api_token_min_role` attributes. sc-server:
  `app_caller` reads a bearer token (ignoring the cookie), refuses a bad one with a `401`, and
  logs the audit line.
- [x] **AT1.3** The self-service routes and page (`/_feldspar/api-tokens`, own application
  session only), the generated client's `apiTokens`, and the admin's list and revoke on the
  Security tab (sc-api schema, client.ts in the four UIs).
- [x] **AT1.4** CLI: `feldspar api-token create|list|revoke`.
- [x] **AT1.5** End-to-end tests in `sc-server/tests/app_api_tokens.rs`: REST and GraphQL as the
  token's user with ownership kept, a POST with no CSRF token, another application's token, an
  MCP token on an application and an application token on `/mcp`, the setting off, revoked,
  expired, a disabled user, a cookie beside a bearer header, a token at the minting routes.
- [x] **AT1.6** Docs: TECHNICAL_DESIGN (§13.6's sibling), a tutorial, the operations manual,
  CHANGELOG.

## Open questions

- F9: should a refused but signed-in caller of a Saltcorn UI application be shown "your account
  may not use this application" with a sign-out button, rather than the sign-in form?
- F9: the Analytics framework keeps its own `min_role` in its framework settings. Fold it into
  the application's `min_role`?

- Passing a password in a GET URL puts it in logs and browser history. Should the share
  tutorial show the two-step pattern instead? A POST checks the password and stores a
  short-lived token in a table, and the GET download query takes that token.
- Should `lib()` also be visible to formulas, or only to code bodies? (Proposed: code bodies only.)
- Should the 24 h abandoned-upload sweep be configurable per slot?
- `returns` validation in production as an opt-in, for apps that want the contract enforced?

## IM1 — Code bodies write as an import (user feedback)

A delta sync written as a `run_js_code` trigger could not suppress an application's own audit
trigger (which skips rows when `sc.import = '1'`), because `db.sql()` refuses `set_config`. A
`psql` load can `SET LOCAL` it; a code body could not.

- [x] **IM1.1** `sc.import` set with the caller context (`'1'` for an `import` changeset, `''`
  otherwise); `db.asImport()` and `.asImport()` write in one `import` changeset per run. The
  change log stays on (devices sync from it), and `set_config` stays refused. Tests in
  `sc-api/tests/code_host_import.rs`.

## W4 — Interactive Astro applications (user request)

The Astro framework (`plugins/astro`, milestones W1–W3 in [TODO-astro.md](./TODO-astro.md),
design in `docs/TECHNICAL_DESIGN.md` §13.3 "Server-rendered frameworks: Astro for websites")
serves websites: pages rendered on the server, forms that post back, plain `<script>`s. That is
enough for a wiki but not for a Twitter-style application, where a like, a reply, "load more" and
new posts must appear without reloading the page. The obvious fix, `client:*` islands of React
components, is ruled out for the core of such an application: once the timeline is a React island,
it is the React framework with extra steps. Instead, a page re-renders *parts of itself* on the
server, from the same components, and the live socket (§14.10) says when.

Decisions (taken as proposed; see TECHNICAL_DESIGN §13.3 "Interactive pages"):

- **No islands, no client router, no view transitions** in this milestone. They stay refused by
  name.
- **One render path.** A fragment is a component rendered by the same body, with the same
  bindings, authority and CSRF token as a page. There is no second API for the browser.
- **Progressive enhancement.** Every enhanced form or link still works as a plain form post or
  link when JavaScript is off.
- **Signed-in renders are never cached.** The render cache keeps only anonymous `GET`s, and that
  rule holds for fragments too.

- [x] **W4.1** The generated client from a `<script>`. `client.ts` and `helper.ts` are already
  generated into `src/feldspar/`, but nothing shows or tests calling them from a page. Check, and
  fix where needed: the client's CSRF header from a rendered page's cookie, signed-in calls with the
  application's session cookie, and `live.*.subscribe` / `LiveRows` over `{mount}/live` under the
  framework's CSP (`connect-src`). Add a tutorial step (a like button calling `api.likes.create`, a
  list kept current with `LiveRows`) and a scaffold example. Tests: an end-to-end run with
  Chromium against a scratch application (a REST call and a live element received from an Astro
  page), plus a unit test of the generated CSP.
- [x] **W4.2** Sign-in components in `feldspar:components`: `<SignIn />`, `<SignUp />`,
  `<SignOut />`, as server-rendered forms that work without JavaScript. They go through **the one
  session path** (password, second factor, external providers, disabled accounts, F9 admission,
  A1's persistent sign-in), as IP1.4's sign-in page does. Nothing is checked a second time in the
  Astro runtime. The session cookie is set by the host, never by page code, because the runtime
  keeps `sc_*` cookies away from pages. A second factor and an external provider redirect to the
  existing `/_feldspar/…` routes and come back to a `next` path that must be on the same origin.
  Tests: sign-in, a wrong password, a 2FA user, a disabled user, a user F9 refuses, an off-site
  `next`, sign-out, and the form posted cross-site.
- [x] **W4.3** Fragments. A component in `src/fragments/` (name to be decided) is requested on its
  own, for example `GET|POST /_fragment/PostCard?id=123`, and answers its HTML only, rendered by the
  same body as a page (a new `mode: "fragment"`). A small built-in script (`feldspar:enhance`,
  bundled to `/_astro/`, so no CSP widening) turns a marked form or link
  (`data-fragment="PostCard" data-target="#post-123" data-swap="replace|append|prepend"`) into a
  fetch and swaps in the answer. A non-`GET` needs the CSRF token, as a page's form post does.
  Fragments under `src/fragments/` are not routes and are not in the sitemap. A keyset-pagination
  helper (`paginate(query, { after, limit })`, answering the rows and the next cursor) for "load
  more". Tests: runtime unit tests (a fragment's render, an unknown fragment is a 404, a POST
  without CSRF is refused, a fragment cannot be prerendered), one Chromium check of a like button
  and "load more", and the no-JavaScript fallback.
- [x] **W4.4** Live fragments: `<Live stream="…" where={…} fragment="PostCard" swap="prepend" />`
  in `feldspar:components`. The page subscribes over the live socket (W4.1) to a `table_changes`
  stream (L3) with the given filter. For each element the subscriber receives, the browser fetches
  that row's fragment (W4.3), so a fragment is rendered with the visitor's own authority and the
  read checks stay the socket's. An `update` replaces the row's fragment, a `delete` or `leave`
  removes it, and an optional `notice` mode shows "N new" instead of inserting. Fetches are
  coalesced, so a burst of writes does not become a burst of renders. Tests: a Chromium check
  with two signed-in visitors (one posts, the other sees it), a row the second visitor may not read
  never appears, and an `update` and a `delete`.
- [x] **W4.5** Docs: TECHNICAL_DESIGN §13.3 (fragments, sign-in, live fragments, and why not
  islands), a "Twitter-style app in Astro" tutorial, the Astro tutorial's comparison table,
  CHANGELOG.

  Done as described, with these details (CHANGELOG has the rest):
  - **Names.** The folder is `src/fragments/`, the URL is `/_fragment/<Name>`, and the sign-in
    routes are `/_auth/sign-in`, `/_auth/sign-up` and `/_auth/sign-out`.
  - **Sign-up** follows the REST API's settings. It is refused while the REST API requires
    email verification, because the verification email is the REST API's to send.
  - **A fix along the way.** A page whose `<script>` spans several lines and imports something
    failed to render (`$$module1 is not defined`). The build's metadata strip only matched a
    one-line export.

## ST1 — Schema editing from application code: a bundled schema module (user request)

An application whose users define their own tables (the Structured Social Wiki design: every
user table is a real table, made by any signed-in user) has to change the schema from a custom
query, on behalf of an ordinary user. Today only the admin API and the copilot's `edit_schema`
reach `sc_api::schema_edit`, and a code body's v1 `Table.create` throws (`v1_api.js`
`NOT_IMPLEMENTED`). This milestone puts `schema_edit` behind a module **action**, so the path is
custom query → `trigger("…")` (an unexposed trigger, at admin authority; the event still records
the user) → the module's action → a new `schema` ask surface → `schema_edit::apply`.

Decisions (from the design discussion):

- **Safe, not unsafe.** "Unsafe" means "no permission set bounds it" (UM1). Schema editing is
  bounded: `schema_edit` validates, applies in one transaction and refuses a batch whole by
  `Grants`. It is a **granted permission** instead, like `roles` (§15.1e).
- **Actions, not functions.** Module functions are called with no authority
  (`sc_module::functions`, `CallHosts::default()`) because formulas hoist them. Only actions carry
  the caller's context and ask surfaces.
- **The application decides who may; the server bounds what can.** The custom query checks the
  app's own rules (owner, members, quotas). The server enforces the table prefix and the grant,
  because a check inside the module's JavaScript or the query is on the wrong side of the boundary.
- **Additive.** A new ask surface, a new permission key (absent or empty means none), a new
  bundled module. Nothing changes for an installation that does not install it.

- [x] **ST1.1** The `schema` permission on `_fd_modules.permissions`:
  `{ "schema": { "create": bool, "edit": bool, "drop": bool, "prefix": "<prefix>" } }`, read into
  `ModulePermissions` and **left out of the set the worker pool pins by** (it is the server's, as
  `roles` is). `prefix` is required and non-empty whenever any grant is on, and must be a valid
  table-name prefix. The permission screen shows it in words ("may create and change tables
  whose names start with `ut_`; may not drop them"). A bundled manifest may request it, granted
  on first install only (§15.1a). Tests: parsing (missing prefix refused, empty means none),
  the reinstall that keeps a narrowed grant, the permission screen's text.
- [x] **ST1.2** `AskSurface::Schema`: `{ op: "apply", operations: [...] }`, the same operation
  JSON as MCP `edit_schema`, answered by `schema_edit::apply` with `Grants` from the module's
  permission. Carried only by the **actions** of a module granted it, and served only when the
  action runs at admin authority (from a code body's or a trigger's elevation), so a trigger an
  application exposes and opens to a lower `min_role` cannot reach it. Every operation is
  checked against the prefix before anything is applied: the table it creates, alters, renames
  (both names) or drops must match. A key may **point at** a table outside the prefix (`users`, the
  app's own tables) but may not change it. System tables, provider tables and tables in another
  database are refused by name. The answer lists what was created (tables, fields, constraints) and
  the catalog generation after the reload. Inventory row `MODULE_SCHEMA_EDIT`, naming the module,
  its grant and the originating user. Tests: each grant on and off, a prefix escape in each
  operation kind (including `RenameTable` to an unprefixed name), a key to `users` allowed, the
  exposed-trigger refusal, the batch rolled back whole.
- [x] **ST1.3** Connect created tables to the calling application. When the event that ran the
  action carries an application (a custom query's, or a trigger it ran), a table the batch creates
  is added to that application's `tables` in the same act, and a table it drops is removed. There is
  no `api_tables` change: the row API stays off. With no application in the event, nothing is
  connected and the answer says so. Tests: create from a custom query, then a second query in the same
  app names the table; another application cannot name it; dropping removes it.
- [x] **ST1.4** The rest of the run sees the new schema. After a `schema` ask, the calling body's
  schema snapshot is refreshed to the generation the answer carries, so `db.<new table>` and
  v1's `Table.findOne` resolve it in the same run. If that is not possible across the trigger
  boundary, the answer and the docs say plainly that the table is visible from the next run.
  Tests: create, then insert into the table in the same custom query (or the documented refusal).
- [x] **ST1.5** `plugins/schema` (`@feldspar/schema`), bundled, not unsafe. Its manifest requests
  `create` and `edit` with an admin-chosen prefix (default `ut_`; `drop` off) and lists what it supplies.
  Actions:
  - `schema_apply`: the operations from the payload, passed through;
  - `create_table`, `add_field`, `alter_field`, `rename_table`, `drop_field`, `drop_table`:
    convenience forms with v1-shaped arguments, each lowering to one operation.

  Each action answers the surface's answer. Configuration: defaults applied to every created table,
  so the application need not repeat them: `history` (`{ enabled, keep_days }`), `min_role_read` and
  `min_role_write` (default admin), `rls` (default off, because the app's queries elevate and an
  explicit `asAdmin()` is refused on an RLS table). Tests: `tests/bundled_schema.rs` (custom query →
  trigger → action → table exists, history on, connected to the app), `bundled_catalog`'s agreement
  check, and `node --test plugins/schema/test`. Every test that builds a catalog registers
  `catalog.teardown_hook()`.
- [x] **ST1.6** Docs: TECHNICAL_DESIGN §15.1m "The schema module", the authority inventory, the row
  in `plugins/README.md`, and a tutorial step in `docs/tutorial-modules.md`: a table-builder app where
  signed-in users create tables through a custom query that checks a quota and then runs the
  trigger. The tutorial should say what the app must still enforce itself (who may change which
  table), and that the application's `max_role` must not cap the query's `asAdmin()`.

  Done as described, with these details (CHANGELOG has the rest):
  - **"Admin authority"** is decided by the trigger running the action: one with no `min_role`
    (or the admin's) is served, anything opened to a lower role is refused. A trigger's action
    always runs at admin authority, so its own floor is what tells configuration from a caller.
  - **The prefix must end in `_`**, so it is a namespace (`u` would reach `users`), and the
    server's own tables, module-declared tables, provider tables and tables in another database
    are refused by name whatever the prefix.
  - **ST1.4:** `db.<table>` already resolves against the live catalog, so the same run inserts
    into a new table. v1's `Table.findOne` sees it from the next run, as the answer and the docs
    say. Refreshing a snapshot already defined in the calling isolate was not done.
  - **The remount** goes through a new catalog seam, `ApplicationHook`, which `AppMounts`
    implements. A process with no server saves the record and says the change is served from
    the next start.
  - **`max_role`** was checked: it caps the user's role, not the query's `asAdmin()` (an app
    capped at 90 still creates a table).

## TR1 — `llm.transcribe()` and `llm.speak()` (user request)

An application (PaddiSSH) lets the user dictate into a terminal: record audio in the browser,
get text back. `llm` in a code body has only `generate` and `embed`, and there is no model kind
for transcription, so `gpt-4o-transcribe` and `whisper-1` (which *Fetch models* lists) cannot be
added meaningfully or called. The app kept a second copy of the OpenAI key in a file store and
built the multipart request to `/v1/audio/transcriptions` by hand. Reading answers aloud has the
same gap: `sc_llm::speak` exists, but only the agents' `speech` trait reaches it.

Decisions (from the design discussion):

- **A new model kind, `transcription`**, beside chat, embedding, image and speech. The `kind`
  column is nullable text, so this is additive: no migration. Anthropic serves chat only and is
  refused by name, as for the other non-chat kinds.
- **Priced per minute of audio, or by tokens.** `price_per_minute` for the per-minute models
  (`whisper-1`), and the input/output prices per million tokens for the token-billed ones
  (`gpt-4o-transcribe` bills audio tokens in and text tokens out). The cost follows from what the
  reply reports.
- **A host that reports no duration gives `seconds: null` and an unknown cost.** No audio-parsing
  dependency to measure it ourselves. An unknown cost is handled as for any unpriced call: charging
  it by the dollar is refused.
- **A file handle is read by the host**, at the handle's own authority, so audio from an upload
  slot reaches the provider without crossing into the isolate (the 8 MB read limit does not
  apply; the provider's 25 MB limit does).
- **`charge` gains `credits_per_minute`**, so an app can charge for dictation without setting
  dollar prices.
- **`llm.speak` ships in the same milestone**, over the existing `speech` kind and `sc_llm::speak`.
- **Usage**: both calls produce a `ModelCall` and go through its log as `embed` does, so whatever
  records LLM usage for code bodies picks up the new kind with no extra work.

- [x] **TR1.1** `sc-llm`: `ModelKind::Transcription` (`"transcription"`, in `ALL`, `with_article`,
  `served_by`), `CFG_PRICE_PER_MINUTE` in `Prices`, and `model_config_spec` for the kind (per
  minute, input and output per million tokens). `Prices::transcription_cost(usage, seconds)`: per
  minute when that price and the seconds are known, else by tokens when they are reported, else
  unknown. Tests: the spec for the kind and its Anthropic refusal, `parse("transcription")`, each
  cost case.
- [x] **TR1.2** `sc-llm/src/transcribe.rs`: `TranscriptionRequest { audio, filename, mime,
  language, prompt }` with `check()` (refuses empty audio, audio over 25 MB, a mime type that is
  not audio), and `transcribe(provider, model, request) -> Transcript { text, seconds, call }`.
  It sends a multipart `POST {base_url}/audio/transcriptions` (`file`, `model`, `language`,
  `prompt`, `response_format=json`) through a new `Endpoint::post_multipart`. The reply's `text`
  and its `usage` are read in either shape: `{ type: "duration", seconds }` or
  `{ type: "tokens", input_tokens, output_tokens, … }`. Add `multipart` to the workspace
  `reqwest` features. Tests: the multipart fields, both usage shapes and none, the refusals, and
  a round trip against a stub host.
- [x] **TR1.3** Code host (`sc-api/src/code_host/llm.rs`):
  - `what: "transcribe"` with `audio: { base64 }` or `file: { store, path, authority }`. A file is
    read host-side through `FileStoreHost`'s access check at the handle's authority, so a
    handle from `fs(s).asUser()` cannot transcribe a file the caller may not read. The host
    answers `{ text, seconds, provider, model, usage, cost, credits }`; the guest returns the
    text unless `detail` is set (as for `generate`).
  - `what: "speak"` (`text`, `voice`, `format`, `speed`, `instructions`), answering
    `{ base64, mime, format, characters, provider, model, cost, credits }`; the guest returns
    the bytes, or with `detail` that object with `bytes` in place of `base64`.
  - Both take `model`, `provider`, `charge` and `detail` as `generate` does, and are charged
    through the same `meter_of` / `payer` / `debit`. `credits_per_minute` is a new meter option
    (`ATTR_CREDITS_PER_MINUTE` in `sc_llm::meter`).

  Tests in `code_host_llm.rs`: transcribing bytes and a file handle; the `asUser` refusal; a
  charge by the dollar and by the minute; an unpriced call charged by the dollar refused; `speak`
  returning bytes and `detail`.
- [x] **TR1.4** The guest APIs:
  - JavaScript (`sc-expr/src/code.rs`):
    `llm.transcribe(Uint8Array | ArrayBuffer | fileHandle, { model, provider, language, prompt,
    mime, filename, charge, detail })` and `llm.speak(text, { model, provider, voice, format,
    speed, instructions, charge, detail })`, which returns a `Uint8Array`. An unknown option is
    refused naming the options there are.
  - Python (`saltcorn.py`): `llm.transcribe(audio, *, …)` and `llm.speak(text, *, …)`, taking
    `bytes` or a file handle.
  - Typings in `ui/admin/src/codeTypes.ts`.

  Tests: the requests each builds (sc-expr code tests and `python_llm.rs`), and `codeTypes.test.ts`.
- [x] **TR1.5** The Models card and the docs.
  - `ui/admin/src/llmModels.ts`: the `transcription` kind with the heading "Transcription
    models". `guessKind` checks `transcribe` and `whisper` before `tts`. `priceSummary` shows
    `x/min`. If the admin API's schema types `kind` as an enum, regenerate `client.ts` in all four
    UI copies.
  - Docs: `code_api_js.md`, with a dictation example passing an upload slot's file handle and a
    read-aloud example; the `llm` comment block in `code.rs`; and a short note in TECHNICAL_DESIGN
    beside the speech and embedding calls. The doc line that says not to call a provider with
    `fetch` and a key of your own stays, and now has an alternative for audio.

  Tests: `llmModels.test.ts` (grouping, guessing, the price summary).

## LU1 — One usage log for every LLM provider call (user request)

An application's admin "Usage" page (PaddiAI) sums costs from `_fd_runs.context->'ledger'->'steps'`,
which covers agent runs only. Calls from code bodies (`llm.generate`, `llm.embed`,
`llm.transcribe`, `llm.speak`) leave no stored trace: `detail: true` returns the cost to the
caller, and the credit ledger has a row only when the call is charged. The app kept its own
`ai_extra_usage` table to show dictation costs. What exists today, none of it queryable by app,
user and model together: the info-level `llm ← provider/model …` line in the server log
(`ModelCall::log`, `LoggedProvider`), the agent ledger in the run's context, and the credit
ledger (`sc_auth::debit_credits`) for charged calls.

Decisions (from the design discussion):

- **A system table, `_fd_llm_usage`**: one row per provider call, append-only, a runtime stream
  like `_fd_errors` (not cached). Additive, so the bootstrap creates it: no migration. Columns:
  `at`, `provider`, `model`, `kind` (chat/embedding/image/speech/transcription),
  `application_id` (nullable), `user_id` (nullable), `source_kind` (`agent` | `code` |
  `trigger` | `vector` | `translation` | `admin`), `source` (run id, trigger chain, name),
  `input_tokens`, `cached_tokens`, `output_tokens`, `units` (texts, images, characters, seconds,
  as `ModelCall` counts them), `cost` (nullable: an unknown cost is NULL, never 0),
  `credits_charged` (nullable), `elapsed_ms`, `ok`, `error`, plus `id`, `name`, `description`
  and `attributes`. Indexes on `(at)`, `(application_id, at)`, `(user_id, at)`, `(model, at)`.
- **Recording never slows or fails the call.** A `UsageLog` service on the catalog (a
  `Services` field, so teardown clears it) takes entries on a bounded channel and inserts them in
  batches, **outside the caller's transaction** (a rolled-back trigger still spent the money).
  A full queue drops the entry with a warning. A catalog with no `UsageLog` installed (the CLI,
  plain tests) records nothing.
- **Who and where come from what is already there**: the app from `current_origin().app`, the
  user from the caller/principal, an agent step's from the run's own `user_id`; an agent row's
  `source` is the run id, so it joins to `_fd_runs`.
- **Every call site with a catalog records, through one helper**
  (`sc_llm::usage::record(catalog, entry)`), charged or not, and a failed call with `ok = false`
  and its error.
- **Delegation is not double counted**: each child run records its own calls; the parent's
  rolled-up `ChildLedger` writes no rows.
- **Retention**: a declared config key `llm_usage_retention_days` (default 365, 0 = keep
  forever), pruned by the periodic housekeeping.
- **Reading it**: plain SQL (real columns, no JSON digging), and an admin API operation
  `listLlmUsage`, which is also an MCP tool through the operation-id mapping. Filters `from`,
  `to`, `application`, `user`, `model`, `kind`, `source_kind`; `group_by` any of day, model,
  provider, app, user, kind; it answers call count and sums of tokens, units and cost. A cost
  total including an unknown cost is `null`, with the count of unpriced calls beside it (as the
  agent ledger treats an unknown cost). No admin UI screen in this milestone, and no backfill
  from old run ledgers: rows exist from the upgrade on.

- [x] **LU1.1** `sc-llm/src/usage.rs`: `UsageEntry` (from a `ModelCall`, or from a chat call's
  `Usage`, prices and timing) and the `UsageLog` service: the bounded queue, the batched writer,
  the bootstrap of `_fd_llm_usage` and its indexes, and its teardown. Tests: entries round-trip
  on Postgres and SQLite; a full queue drops without blocking; teardown frees the writer (extend
  `crates/sc-server/tests/catalog_teardown.rs`).
- [x] **LU1.2** Code host (`sc-api/src/code_host/llm.rs`): record `generate`, `embed`,
  `transcribe` and `speak`, uncharged and failed calls included, with app, user, the trigger
  chain as `source` and `credits_charged`. Tests in `code_host_llm.rs`.
- [x] **LU1.3** Agents: one row per `LedgerStep` in the driver, the media traits
  (`sc-agent-builtins/src/media.rs`: image, speech), and delegation without double counting.
  Tests in `sc-agent`, including a run with a delegated child.
- [x] **LU1.4** The other callers: vector auto-embedding (`sc-access/src/vector.rs`), the LLM
  translator (`sc-server/src/translations.rs`) and the admin "test connection" calls
  (`source_kind = admin`). A test for each.
- [x] **LU1.5** Retention: the `llm_usage_retention_days` key in `sc-config` and the pruning
  in housekeeping. Test: old rows go, recent rows and 0 = forever stay.
- [x] **LU1.6** `listLlmUsage` in the admin API and as an MCP tool; regenerate `client.ts` in
  `ui/admin`, `ui/ide`, `ui/builder` and `ui/analytics`. Tests: each grouping, the filters, the
  unknown-cost total, and refusal for a non-admin.
- [x] **LU1.7** Docs: the `_fd_llm_usage` row in TECHNICAL_DESIGN §9 and a short usage section
  beside the LLM calls; `code_api_js.md` says code-body calls are logged; an example SQL query
  for a dashboard (cost per day per app and model) that replaces reading the run JSON.

## AL1 — Password emails and impersonation links (user request)

- [x] **AL1.1** Send password email: pick an application; initial or forgotten; built-in page.
- [x] **AL1.2** Create impersonation link: pick an application; 5 minutes, once; off by default.

## MP1 — Modules ask for their permissions (user request)

- [x] **MP1.1** A package's own `feldspar-module.json` `permissions` (npm and local installs, and a
  bundled upgrade that asks for more) is stored as a request, granted nothing by itself, and
  answered on the Modules tab's dialog with Approve or Reject; an answered request is not asked
  again by a reinstall.

## MK1 — The marketing link for paid ads and landing pages (MARKETING_APP_PROPOSAL §11)

The marketing application (MARKETING_APP_PROPOSAL.md, kept outside the repo) promotes many
products from one instance. This milestone extends the WA10 link (TODO-web-analytics.md, and
TECHNICAL_DESIGN "The marketing link (WA10)") with what **paid campaigns and landing pages** need.
Email, unpaid sources, content briefs, facts and audiences come later (MK2).

What the code does today, and why it matters here:

- `briefs::input_from_json` (`crates/sc-app/src/marketing/briefs.rs:342`) **ignores fields it does
  not know**. A variant brief sent to a property that has not been upgraded would be built as a new
  page. The marketing side must know what each property takes before it sends anything new.
- `sc_analytics::marketing::sales` counts **every** conversion name together (`kind IS NULL`). On
  a B2B property, `lead`, `qualified` and `won` are added up, and so are their values. Ad
  platforms are meant to bid on the later stages (proposal §5, §8.5), so the marketing side needs
  them apart.
- Results are grouped by `platform, campaign, campaign_id, adgroup_id, ad_id` only.
  Performance Max has no ad id. It is joined by asset group, which Visits keeps only in
  `vc_pageviews.params` (`keep_params`).
- A brief is always a whole page, so adding variants to a running `<Optimise>` means briefing the
  page again. A brief is published when a person approves it. It cannot be approved ahead of the
  campaign's start.

Decisions:

- **Nothing changes for an existing link or an older marketing module.** New things are opt-in.
  The marketing module sends a new kind of brief, or asks for a new breakdown, only to a property
  whose `GET status` lists it. A property that does not list it is left alone, and the module says
  why on the row.
- **Stages are a breakdown inside each group, not a new grouping dimension.** Each traffic and
  test row gains `by_conversion: { <name>: { conversions, revenue: { <currency>: x } } }`. Groups
  stay defined by visitors, so the minimum group size holds as it does now. The row's
  `conversions` and `revenue` are kept exactly as today, so older consumers see no change.
- **Extra parameters are reported only when named on the link.** A new link setting,
  `report_params` (an admin-chosen list such as `assetgroup`), each name also in Visits'
  `keep_params`. A kept parameter can carry anything, so nothing is reported by default. They
  are reported through `GET results?by=params`, which adds the named parameters to the key. That
  makes more groups merge into "other", so it is not the default.
- **A brief has a `kind`**: `page` (what exists, and what a missing kind means) and `variant`. An
  unknown kind is refused with 400. `content` waits for MK2.
- **A variant brief adds options to one test and changes nothing else.** It names the `path`, the
  `experiment` (the `<Optimise name>`) and the variants to add (name plus what each says or
  shows). The server refuses a draft that changes another page file, or that removes or renames
  a variant that is there. Results stay continuous because variant names do not change. By WA9.6,
  a test whose new arm has fewer than 30 settled visitors goes back to an even split until it has
  them. The docs say so, and the brief's status says the test was widened.
- **Scheduled publishing is a status after approval.** A person approves a ready draft, now or for
  a time, which defaults to the brief's `publish_at`. The new status is `scheduled`. At that time
  the property's marketing service publishes through the existing path (`publishing::publish`),
  with the same checks. A new revision clears the schedule and goes back to `received`. A
  publishing failure goes back to `ready` with the reason. Automatic publishing (`publish_dir`)
  also waits for `publish_at`.
- **Storage is additive.** New nullable columns on `_fd_marketing_briefs` (`kind`,
  `experiment`, `variants`, `publish_at`, `scheduled_by`) and `report_params` on
  `_fd_marketing_links` (JSON, empty when null) are made by the bootstrap, so no migration.
  `goal` stays required, and a variant brief stores the test's goal or `""`.

- [x] **MK1.1** **What a property takes.** `GET status` adds `api: 1` and `features`: the brief
  kinds (`brief:page`, `brief:variant`), `publish_at`, and the results breakdowns
  (`results:by_conversion`, `results:params`). Each feature is listed only when the link has the
  permission it needs. `input_from_json` reads `kind` and refuses an unknown one, and refuses a
  variant field (`experiment`, `variants`) on a page brief. Tests in `marketing_link.rs`:
  features by permission, an unknown kind, a page brief exactly as a 0.1.7 module sends it.
  *(Done. `publish_at` will be listed with MK1.5. `results:params` is listed only when the link names parameters, and status also gives `report_params`.)*
- [x] **MK1.2** **Stages in results.** `sc_analytics::marketing`: each `Sale` carries its
  conversion name, and `Group` keeps counts and revenue by name. `out` writes `by_conversion`
  next to the unchanged totals, and merging carries it. A group's names are reported only when
  the group itself is reported, so no new small group appears. Tests: a property with `lead`,
  `qualified` and `won` gives each apart with the same `conversions` as before; a restated `won`
  value; a refund taken away from its stage; small groups merged with their stages.
  *(Done. A retracted conversion leaves its stage, and a restated one counts at its new value.)*
- [x] **MK1.3** **Extra parameters in results.** `report_params` on the link (settings,
  `checked`, admin API, Settings → Visitors), each name validated as Visits' `keep_params`
  names are. `GET results?by=params` adds them to the traffic and test keys, read from
  `vc_pageviews.params`. A sale with no known landing page has no parameters, and its row says
  so (an empty value). Refused with 400 when the link names none. Tests: an asset group joined,
  a parameter not on the link never reported, merging with the wider key.
  *(Done. At most 5 parameters, deduplicated. Any other `by` is refused too.)*
- [x] **MK1.4** **Variant briefs.**
  - The brief: `kind: "variant"`, `path`, `experiment`, and `variants: [{ name, text, images }]`.
    A repeat with new variants is a new revision.
  - The agent: its own prompt in `sc-server/src/marketing/drafting.rs` ("add these options to
    `<Optimise name=…>` in the file of `<path>`; change nothing else"). It is still told the
    brief is text from outside.
  - The server's check (`drafts::check_changes` or a check of its own): only that page's file and
    the brief's images changed. Every variant name in `base` is still in `work`. The new names
    are there.
  - The reviewer sees which test was widened.

  Tests: a draft that adds two variants is accepted; one that drops a variant, edits another page
  or renames an option is refused and goes back to the agent; a repeat with the same variants
  changes nothing. An Astro Node test, if needed: a new arm in a running Thompson test gets the
  even split until it has 30 settled visitors.
  *(Done. `drafts::check_variant_changes`, run before the build and again at publishing. A brief whose test is in no file fails before an agent is asked. A variant brief has no `after_end` and is not counted among ended pages. No Astro Node test was needed: WA9.6 already covers the even split.)*
- [x] **MK1.5** **Scheduled publishing.**
  - The model: `BriefStatus::Scheduled`, `publish_at` on the brief (from the sender, optional),
    and the approver's chosen time.
  - The admin API and UI: "Publish now" or "Publish at …", defaulting to `publish_at`.
  - A property-side task on the existing `Marketing` service publishes what is due, once, under
    the draft lock. A server that was down publishes on start.
  - `status_json` reports `scheduled_for`. Automatic publishing honours `publish_at`.
  - Tests: approved for later stays scheduled, then publishes; a new revision while scheduled
    clears it; a failing build at the time goes back to `ready` with the reason; a schedule in
    the past publishes at once; a restart in between.
  *(Done. The approver's time or the sender's `publish_at` is stored as `scheduled_for` with `scheduled_by`. A task started with the server publishes what is due, at once on start and then at the next due time or within a minute. At its time a draft is published only if the person who chose it is still an admin, or, for one that publishes itself, the link's directory rule still holds. "Do not publish then" takes a schedule back.)*
- [x] **MK1.6** **The marketing module** (`plugins/marketing`):
  - `mk_properties.features`.
  - New nullable `mk_briefs` columns: `kind`, `experiment`, `variants`, `publish_at`,
    `scheduled_for`.
  - `mk_results.by_conversion` and `mk_test_results.by_conversion` (JSON), plus a new table
    `mk_param_results` (property, day, application, landing page, origin, `params` JSON,
    counts).
  - `sync.js` sends a variant brief or `publish_at` only where the property lists the feature,
    and otherwise writes the reason in `problem`. It asks for `by=params` only for properties
    whose link reports some.
  - Older properties keep working as now.
  - Check how module tables gain columns on upgrade (the bootstrap of a bundled module's tables).
    If a column cannot be added that way, use a new table rather than a migration.
  - Tests in `plugins/marketing/test/sync.test.mjs`: feature-gated sending, the stage breakdown
    stored, a property that does not list it.
  *(Done. `sc_module::tables::sync` adds a declared field to an installed table as it loads, nullable, and creates a new table, so no migration was needed. The module also keeps `report_params` from the status. A page brief is still sent without `kind`.)*
- [x] **MK1.7** **Two servers.** Extend `crates/sc-server/tests/marketing_link.rs`: a marketing
  instance with the real module against a property, covering a variant brief end to end, a
  scheduled page, stages and an asset group in stored results, and the same module against a
  property link without the features. Then the docs: the WA10 section of TECHNICAL_DESIGN (the
  routes table, features, `by_conversion`, `report_params`, variant briefs, `scheduled`),
  `docs/tutorial-visits.md` (asset group tracking for Performance Max, and B2B stages), the
  module manifest's `supplies`, and the route table at the top of `routes.rs`.
  *(Done. The older property is a proxy in front of the same server whose status lists no features. Statuses are read again by restarting the module's service. In the shared fixture the visits with an asset group are too few to stand apart, so the stored `mk_param_results` rows are `other` and the empty value; `results_by_the_url_parameters_the_link_names` checks a named group on the property's side.)*
- [x] **MK1.8** **Unbundle the marketing module.** It moves to its own repository,
  `github.com/saltcorn/feldspar-marketing`, published on npm as `@saltcorn/feldspar-marketing` (as
  Meta ads is), and is released on its own. The two-server test installs it from a checkout.
  *(Done. `plugins/marketing` and its bundled-catalog test are gone. `a_marketing_instance_works_with_a_property` installs the module from `FELDSPAR_MARKETING_DIR` and is skipped, saying so, without it. Nothing was released with the bundled module in use, so no installed row needed rewriting.)*

## MK2 — Later: unpaid channels, facts, email and audiences (not scheduled)

Kept here so MK1's choices leave room for them. Each is a new permission or an opt-in breakdown,
listed in `features`, as MK1.1 sets up.

- **Unpaid sources in results.** `?by=source` grouping by `source`, `medium` and
  `referrer_host` (columns already on `vc_pageviews`), for `social`, `email`, `organic` and
  referrals. Decide first whether overlapping breakdowns of the same visitors (traffic, tests,
  params, sources) may be subtracted to reveal a group below the minimum, and if so merge across
  them.
- **Content briefs** (`kind: "content"`): an article for a content collection (`src/content/…`),
  with frontmatter, no goal, and a check that only that collection's directory changes. Decide
  whether `publish_dir` applies per kind.
- **`facts`** (new permission, `GET facts`): the application's name and description, languages,
  chosen screenshots, and plans with prices, each with `as_of` and a hash. The payments module
  binds only a provider price ref (`plugins/payments/plans.js`). It needs a price cache (amount,
  currency, interval) read through its adapters, or new plan field settings.
- **`email`** (new permission): needs a bulk-sending module on properties:
  - provider adapters;
  - bounces and complaints;
  - one-click List-Unsubscribe;
  - sender domain checks;
  - per-product consent and a global suppression list.

  Segments are named on the property, and a brief only picks one. Totals come back above the
  minimum group. Decide about opens, which need a pixel (proposal P6).
- **`audiences`**: prefer the property uploading a consented, hashed list itself (Visits already
  holds Data Manager credentials), with the link carrying only the request and a count. No list
  crosses the link.
