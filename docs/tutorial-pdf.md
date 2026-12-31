# Tutorial: PDFs — signed minutes, stored and hashed

A board's trustees write the minutes of each meeting together in the browser. When the chair
approves them, the server prints them as a PDF with a signature page. The page says who approved
them, when, and which version of the text. The file is stored in a file store, its hash is kept
beside the meeting, and the file is mailed to the trustees. From then on the stored file is the
record: nobody prints it again.

Saltcorn 1 printed a page or a view with a module that started a new browser for every PDF and
handed it the caller's session cookie. In Feldspar, `pdf` is a handle in code bodies, like `mail`.
It prints HTML that the code built, every value escaped. The server's own browser does the
printing, with JavaScript off and no network, and the result goes straight into a file store.

This is part 1 of the PDF tutorial: one document, from HTML. It covers TODO-pdf milestone PD1.
Packs made of several parts (uploads, contents pages, page numbers across files) come in part 2.

It assumes [tutorial-live.md](tutorial-live.md) part 5: you know what a **collaborative
document** field and a **document stream** are. It also assumes
[tutorial-triggers.md](tutorial-triggers.md) step 5, which covers `run_js_code` and `db`.

## Step 0 — A browser and fonts on the server

A PDF is printed by Chromium on the server. `feldspar setup --production` installs one,
along with Liberation and Noto fonts (with CJK), which are what a name in any script is printed
in. The Docker image has all of them already. See OPERATIONS.md §2.5.

The server says at startup which browser it found. A server without one still runs. Its
`pdf.render` then fails with an error that says how to install a browser, and never makes an
empty file. HTML needs no base domain. Only printing an application's own page does
(step 6).

## Step 1 — Roles, tables and a store

Under **Roles**, have `Member` at `40` (the trustees) and add `Chair` at `30`. Lower numbers
are more privileged, so the chair is also a member. Create a user of each.

In **Tables**, create `meetings`:

| Field | Type |
|---|---|
| `title` | String |
| `held_on` | Date |
| `minutes` | Collaborative document |
| `minutes_text` | String |
| `approved_by` | Key to `users` |
| `approved_at` | Date |
| `record` | String |
| `record_sha256` | String |

Let `Member (40)` read the table and update it. Add a meeting, say "Trustees, December", held
today.

Under **File stores → New file store**, create `records`, backend `local`, directory
`/srv/records`, and tick **Create the directory if it does not exist**. The board's PDFs live
here, apart from uploads and source.

## Step 2 — The minutes, written together

Open **Streams → New**, name it `meeting_minutes`, pick **Collaborative document**:

```json
{
  "table": "meetings",
  "field": "minutes",
  "root": "default",
  "root_kind": "xml",
  "text_mirror": "minutes_text",
  "mirror_format": "text"
}
```

Bind a TipTap editor to it as tutorial-live part 5 does with `note_body`, and write some minutes.
Use a heading or two, a list of who was present, a bold word, a link and a table of votes. Two
trustees can type at once.

What gets printed is the document as HTML, and code reads it with one call:

```js
const body = await live.document("meeting_minutes", meeting.id).html();
```

`html()` answers an **Html value**, the kind `` html`…` `` builds. So it goes into a larger
template as markup and is not escaped a second time:

- TipTap's schema becomes the elements you would expect. That covers headings, paragraphs, bullet,
  ordered and task lists, block quotes, code blocks, rules, tables (header cells and spans kept),
  images and hard breaks. Bold, italic, underline, strike, code, sub- and superscript, highlight
  and links become their inline elements.
- **Everything typed is escaped.** A trustee who types `<script>` gets those characters in the
  PDF and nothing else.
- A link or image whose URL is `javascript:` or `vbscript:` loses the URL and keeps its text.
- A node from an extension the server does not know keeps its text, as a paragraph. A mark it
  does not know is dropped, and its text stays.
- A `text` root (a CodeMirror document) is a `<p>` per line.

Reading a document is free: it is not a write, so it does not count against the run's publish
budget.

## Step 3 — Approve and print

**Triggers → New trigger**:

| Field | Value |
|---|---|
| Name | `approve_minutes` |
| **Minimum role** | `30` |
| Event | `Only when something asks (no event)` |
| Action | `run_js_code` |
| Timeout (ms) | `30000` |
| Code | see below |

```js
if (!user || user.role > 30) throw httpError(403, "only the chair approves minutes");
const meeting = await db.meetings.get(payload.meeting);
if (!meeting) throw httpError(404, "no such meeting");
if (meeting.approved_at) throw httpError(409, "these minutes are already approved");

const hex = (buf) => [...new Uint8Array(buf)].map((b) => b.toString(16).padStart(2, "0")).join("");
const body = await live.document("meeting_minutes", meeting.id).html();
// The version approved: a hash of exactly the HTML printed.
const version = hex(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(String(body))));
const approvedAt = new Date();

const made = await pdf.render(
  html`<h1>${meeting.title}</h1>
    <p class="held">Held on ${meeting.held_on}</p>
    ${body}
    <section class="signature">
      <h2>Approval</h2>
      <p>These minutes were approved as a true record by ${user.email}
         on ${approvedAt.toISOString()}.</p>
      <p>By approving them the chair confirmed that they had read them in full, and agreed that
         this file is the board's record of the meeting.</p>
      <p>Version: <code>${version}</code></p>
    </section>`,
  {
    to: fs("records").open(`minutes/${meeting.id}.pdf`),
    title: `Minutes, ${meeting.title}`,
    lang: "en-GB",
    minRole: 40,
    filename: `Minutes ${meeting.held_on}.pdf`,
    date: approvedAt,
    css: `
      body { font-family: "Liberation Serif", "Noto Serif", serif; font-size: 11pt; }
      .signature { break-before: page; }
      @page { @bottom-center { content: "Page " counter(page) " of " counter(pages); } }
    `,
  },
);

await db.meetings.where({ id: meeting.id }).update({
  approved_by: user.id,
  approved_at: approvedAt,
  record: `minutes/${meeting.id}.pdf`,
  record_sha256: made.sha256,
});
return { pages: made.pages, sha256: made.sha256 };
```

Sign in as the chair and run it with `{ "meeting": 1 }`, from **Run** in the admin or from an
application with `api.runApproveMinutes({ meeting: 1 })`. The answer is something like
`{ "pages": 3, "sha256": "9c1f…" }`. The file is in **File stores → records → minutes/1.pdf**.

What happened, in order:

1. `pdf.render` checked its options before doing anything. An option it does not know is an
   error naming it, and so is one that comes in a later part (`stamp`, `archival`, `seal`). It
   is never ignored. A plain string as the HTML is refused, as `mail.send` refuses one, because it
   would be printed as markup with nothing escaped. Build it with `` html`…` ``. Markup you
   trust is `html.raw(markup)`.
2. The server's browser opened the HTML in a new, empty context with **JavaScript off**. Every
   request the page made was answered by the server, and none reached the network. A URL that is
   not one of the file's own assets (below) fails the call, naming the URL. A PDF with a missing
   logo is not a success. An `<iframe>` is refused too, so stored markup cannot print a page the
   reader never saw.
3. Chromium printed A4 with 2 cm margins (`page: { size, landscape, margin }` changes it, and an
   `@page` rule in the CSS wins). The PDF is tagged, has an outline made from the headings, embeds
   its fonts, and carries the title and `lang` given.
4. The server removed Chromium's own dates and wrote `date` as the creation date. It derived the
   file's `/ID` from its content, and wrote the file with `minRole: 40`, so Members may download
   it and nobody else may. `owner` and `filename` work as they do for `file.write`.

`made.file` is the handle you passed as `to`. So `await made.file.url({ download: true })` is
a link to it, and it can be attached to a mail (step 4).

### Assets

A logo, a font or a stylesheet comes from a file store, named by the URL the HTML uses:

```js
await pdf.render(html`<img src="logo.png" alt="The trust's logo"> …`, {
  to, assets: { "logo.png": fs("branding").open("logo.png") },
});
```

Each asset is read at its handle's authority, as any file read is. Only images, fonts and
stylesheets are answered. `data:` URLs that `html` allows work as they are.

## Step 4 — Send it

The stored file is attached like any other file:

```js
await mail.send({
  to: "trustees@example.org",
  subject: `Approved minutes: ${meeting.title}`,
  text: `The minutes of ${meeting.title} are approved and attached.`,
  attachments: [made.file],
});
```

Add it to the trigger before `return`. An attachment is at most 20 MB. Minutes are a few hundred
kilobytes. A board pack that is larger is sent as a link (part 2).

## Step 5 — The record, and checking it

The answer's `sha256` is the hash of the file **as stored**, and `record_sha256` keeps it beside
the meeting. Anyone can check the file later. In code:

```js
const meeting = await db.meetings.get(payload.meeting);
const now = await fs("records").open(meeting.record).sha256();
return { unchanged: now === meeting.record_sha256 };
```

Or download it and run `sha256sum "Minutes 2026-12-31.pdf"`.

The signature page holds a second hash, `version`, of the HTML that was printed. If someone
types in the document after approval, the stored PDF does not change. The live text and the
record then differ, and the version printed on the record shows which text was approved.

**Why not print it again when someone asks?** On one server, the same HTML with the same `date`
prints to the same bytes. The browser is a long-lived process, and that holds across its
restarts too. But a new Chromium can lay text out differently, and then the bytes differ. A record
whose bytes depend on the browser version is not a record. So the application keeps the file it
made, keeps its hash, and serves only the file. The trigger refuses a second approval for the
same reason.

Leave out `date` and the file carries no creation date at all, so the same content is always the
same file. That is useful for anything printed often, such as a receipt.

## Step 6 — Printing an application's page

HTML that code builds covers minutes, letters, receipts and certificates. A page an application
already shows (a dashboard, a report with charts) can be printed as it is, as a named user:

```js
await pdf.render(
  { app: "board", path: "/report?year=2026", as: chair.id },
  { to: fs("records").open("reports/2026.pdf"), waitFor: ".report-ready" },
);
```

The browser opens the page with a session made for that user, and the session is ended
afterwards. It sees that user's rows and no one else's, as `view_app` does. JavaScript is on here.
The page is printed once it has loaded, its fonts are ready and no request has been open for half
a second. `waitFor` also waits for a selector the page shows when it is done. A login page, an
error status or a selector that never appears is an error, not a PDF of it.

`as` follows `db.asUser`'s rule: code that may not act as that user may not print as them.
Applications are served on subdomains, so this needs the server's base domain. HTML does not.

## Where `pdf` works, and its limits

- In every code body that has `mail`: triggers, workflow steps, custom queries (public ones
  included) and code libraries. Not where code runs at its viewer's authority.
- **Not inside `db.transaction()`**. Printing takes seconds and would hold the transaction's locks
  all that time. Render first, then write the row, as step 3 does.
- **A file is not undone** when a workflow step is rolled back. An application's page shows
  committed rows only.
- A body that already has its own `const pdf = …` keeps it. The new name does not break it.
- One call of the run's 200. The body's own `timeout_ms` bounds it, and the default 5 s is short
  for anything but a page or two, so set it (step 3 uses 30 s). The HTML may be up to
  `--code-max-file-bytes` (8 MB). Assets read and the result may be up to `--code-max-copy-bytes`
  (256 MB). A file may have up to 5,000 pages.
- At most `--pdf-renders` PDFs are printed at once (default 2, `pdf_renders` in the
  configuration file). A call beyond that waits its turn, within its own timeout. Agents'
  `view_app` has its own browser contexts, so the two do not starve each other.

Python bodies do not have `pdf` yet. A Python trigger that needs a PDF runs a JavaScript one with
`trigger("approve_minutes").run(…)`. A Python `live.document(…).html()` answers the markup as a
string.
