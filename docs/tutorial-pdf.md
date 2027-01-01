# Tutorial: PDFs — signed minutes, stored and hashed

A board's trustees write the minutes of each meeting together in the browser. When the chair
approves them, the server prints them as a PDF with a signature page. The page says who approved
them, when, and which version of the text. The file is archival (PDF/A-2a and PDF/UA-1) and
sealed with the server's key, so any PDF reader can tell whether it has changed. It is stored in a
file store, its hash is kept beside the meeting, and the file is mailed to the trustees. From then
on the stored file is the record: nobody prints it again.

Saltcorn 1 printed a page or a view with a module that started a new browser for every PDF and
handed it the caller's session cookie. In Feldspar, `pdf` is a handle in code bodies, like `mail`.
It prints HTML that the code built, every value escaped. The server's own browser does the
printing, with JavaScript off and no network, and the result goes straight into a file store.

This is part 1 of the PDF tutorial: one document, from HTML. It covers TODO-pdf milestones PD1
(printing) and PD4 (archival and sealed).
Packs made of several parts (uploads, contents pages, page numbers across files) are
[part 2](#part-2--a-due-diligence-pack-behind-an-expiring-link), and a pack per recipient,
stamped with their name, is [part 3](#part-3--a-board-pack-for-each-trustee). A "Save as PDF"
button with no code, for people coming from Saltcorn 1, is
[part 4](#part-4--save-as-pdf-with-no-code), a letter per member for windowed envelopes is
[part 5](#part-5--notices-of-the-annual-general-meeting-by-post), and reading what is uploaded
(its text for search, and a thumbnail) is [part 6](#part-6--a-library-of-papers-searchable).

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
    archival: true,   // PDF/A-2a and PDF/UA-1
    seal: true,       // signed with the server's key, as the last step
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
return { pages: made.pages, sha256: made.sha256, content_sha256: made.content_sha256 };
```

Sign in as the chair and run it with `{ "meeting": 1 }`, from **Run** in the admin or from an
application with `api.runApproveMinutes({ meeting: 1 })`. The answer is something like
`{ "pages": 3, "sha256": "9c1f…", "content_sha256": "41d0…" }`. The file is in **File stores → records → minutes/1.pdf**.

What happened, in order:

1. `pdf.render` checked its options before doing anything. An option it does not know is an
   error naming it. It is never ignored. A plain string as the HTML is refused, as `mail.send` refuses one, because it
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
   file's `/ID` from its content.
5. `archival` made it PDF/A-2a and PDF/UA-1 (below), and `seal` sealed it (below). Then the
   server wrote the file with `minRole: 40`, so Members may download it and nobody else may.
   `owner` and `filename` work as they do for `file.write`.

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

### Archival

`archival: true` makes a file meant to be read in fifty years, and by a screen reader today:
PDF/A-2a and PDF/UA-1. Every tag is a standard type, the page furniture (the footer's page
numbers) is marked as an artifact, the fonts are embedded, and the file carries an sRGB colour
profile and XMP metadata. The server checks what it cannot fix and refuses rather than write a
file that only looks archival:

- a `title` and a `lang` are required (Chromium writes `en-US` for a page that never said);
- every `<img>` needs `alt`. An image the chair pasted into the minutes without one fails the
  approval with `` `archival` needs alt text on every image, and 1 image has none ``. Give it one in
  the document, or `alt=""` if it is decoration;
- in a pack (part 2), a `{ file }` part is refused: an upload's content cannot be vouched for.

If veraPDF is installed, check a file with `verapdf --flavour 2a minutes.pdf` and
`--flavour ua1`.

### The seal

`seal: true` signs the stored file with a key the server made the first time it was asked. The
seal is a PAdES signature over every byte of the file, added as the last step. Adobe Reader,
Foxit or Okular show it in their signature panel, with the name **Feldspar document seal** (your
brand's name, from Settings → Branding). Change one byte and they say the document has been
altered. A reader will also say the signer is not trusted, because the certificate is
self-signed. That is expected: it is your organisation's, not a certificate authority's.

**Settings → System → PDF seal** shows the certificate: its name, fingerprint and validity, with
a button to download it as PEM. Send the PEM to whoever checks your records, so they can trust it
in their reader. If your organisation has a document-signing certificate from an authority, upload
it there as a PKCS#12 file (`.p12`/`.pfx`) with its password. From then on documents are sealed
with it. Files sealed earlier keep their seal, since each carries its own certificate. The key is
stored encrypted with the server's secret key, and a backup of the settings carries it.

A seal carries the time it was made (`date` here, or now), so the same minutes sealed twice are
two different files. The answer has both hashes: `sha256` of the file as stored, which is what
`record_sha256` keeps, and `content_sha256` of the document before it was sealed, the same as an
unsealed render's. The seal has no trusted timestamp. That would need an outside service, and
nothing leaves the server.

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

The seal can be checked too, by anyone with the file and not your database. In code,
`pdf.inspect` reads it back:

```js
const seen = await pdf.inspect(fs("records").open(meeting.record));
// seen.sealed: { by: "Feldspar document seal", at: "D:20261231100000+00'00'",
//   certificate: { sha256, not_after, … }, intact: true, changed_since: false }
return {
  sealed: seen.sealed?.intact === true,
  untouched: seen.sealed?.changed_since === false,
};
```

`intact` is false, with a `problem`, if any byte the seal covers has changed. `changed_since` is
true if something was appended after it (an annotation added in a reader, say). Then the sealed
version is still inside, but the file is not what was sealed. Outside Feldspar,
`pdfsig "Minutes 2026-12-31.pdf"` (poppler) or a reader's signature panel says the same.

The signature page holds a second hash, `version`, of the HTML that was printed. If someone
types in the document after approval, the stored PDF does not change. The live text and the
record then differ, and the version printed on the record shows which text was approved.

**Why not print it again when someone asks?** On one server, the same HTML with the same `date`
prints to the same bytes. The browser is a long-lived process, and that holds across its
restarts too. But a new Chromium can lay text out differently, and then the bytes differ. A record
whose bytes depend on the browser version is not a record. So the application keeps the file it
made, keeps its hash, and serves only the file. The trigger refuses a second approval for the
same reason. A sealed file could not be printed again to the same bytes anyway, since its seal
holds its time.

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

---

# Part 2 — A due-diligence pack, behind an expiring link

A company is being sold. Its deal team keeps a data room: articles, accounts, leases and
contracts, uploaded as PDFs. A buyer's adviser is sent **one PDF** with a cover naming them, a
contents page with page numbers, and every document after it, each with its own bookmark. The
link to it stops working after a week. The adviser has no account, so the pack is handed out
by a public query that checks the link's token and its expiry.

This part covers TODO-pdf milestone PD2: `pdf.build` and `pdf.inspect`. It assumes part 1's
roles and its `records` store.

## Step 7 — The data room, checked as it is filled

Create a file store `dataroom` (backend `local`, directory `/srv/dataroom`), and a table
`dd_documents`:

| Field | Type |
|---|---|
| `title` | String |
| `position` | Integer |
| `document` | File: store `dataroom`, folder `dd`, MIME types `["application/pdf"]` |
| `pages` | Integer |
| `problem` | String |

Let `Chair (30)` read and write it, and give the deal team the Chair role.

The MIME list only checks the name. A file called `accounts.pdf` that is really a Word
document, a scan saved with a password, or a file of zero bytes all pass it. So a trigger
looks inside each file as it arrives. Create **Triggers → New trigger** `check_dd_document`,
event **Insert** on `dd_documents`, action `run_js_code`, timeout `30000`:

```js
const seen = await pdf.inspect(fs("dataroom").open(row.document));
let problem = null;
if (!seen.pdf) problem = seen.reason ?? `this is ${seen.what}, not a PDF`;
else if (seen.encrypted) problem = "it is encrypted; upload it without a password";
else if (!seen.pages) problem = "it has no pages";
await db.dd_documents.where({ id: row.id }).update({ pages: seen.pages ?? null, problem });
```

`pdf.inspect` never throws because a file is not a PDF. It says what the file is instead.
A Word file answers `{ pdf: false, kind: "word", what: "a Word document", reason: "this is a
Word document; save it as a PDF and upload that", … }`, and an empty one
`{ pdf: false, kind: "empty", what: "an empty file", … }`. A PDF answers its `pages`, its
`title` and `version`, whether it is `encrypted`, whether it has `scripts`, `forms` or
`attachments`, and how many. Show `problem` in the data room's list, and the team sees at
once which upload to replace.

It needs no browser: the file is read by the PDF worker, a child process of the server with
1 GB of memory and the body's time limit. A file that would exhaust that, or crash a parser,
is an error naming the file, and the server carries on.

## Step 8 — The links

Create `dd_links`:

| Field | Type |
|---|---|
| `recipient` | String |
| `token` | UUID, unique, default `gen_random_uuid()` |
| `expires_at` | Date |
| `pack` | String |
| `pack_sha256` | String |

Let `Chair (30)` read and write it, and give it the ownership formula
`_read && token === _request.token`. A caller who presents a row's token may read that row and
no other, and nobody may list the table without being a Chair.

## Step 9 — Build the pack

**Triggers → New trigger** `issue_dd_link`, minimum role `30`, event
`Only when something asks (no event)`, action `run_js_code`, timeout `120000`:

```js
const docs = await db.dd_documents.where({ problem: { is_null: true } }).orderBy("position").rows();
if (docs.length === 0) throw httpError(409, "the data room has no documents to send");
const expires = new Date(Date.now() + 7 * 24 * 3600 * 1000);
const link = await db.dd_links.insert({ recipient: payload.recipient, expires_at: expires });
const sent = new Date();

const made = await pdf.build({
  parts: [
    {
      id: "cover",
      html: html`<h1>Project Granite</h1>
        <p class="for">Prepared for ${payload.recipient}, ${sent.toDateString()}</p>
        <p>Confidential. Supplied under the non-disclosure agreement of 1 December 2026.
           The accounts start on page <span data-page-of="accounts"></span>;
           <a href="#part:accounts">go to them</a>.</p>`,
    },
    { contents: true },
    ...docs.map((d) => ({
      id: d.title === "Accounts 2026" ? "accounts" : `doc-${d.id}`,
      title: d.title,
      file: fs("dataroom").open(d.document),
    })),
  ],
  to: fs("records").open(`dd/${link.id}.pdf`),
  title: "Project Granite — due diligence",
  lang: "en-GB",
  minRole: 1,
  filename: "Project Granite.pdf",
  date: sent,
  css: `
    body { font-family: "Liberation Sans", "Noto Sans", sans-serif; }
    .for { font-size: 14pt; }
  `,
});

await db.dd_links.where({ id: link.id }).update({ pack: `dd/${link.id}.pdf`, pack_sha256: made.sha256 });
await mail.send({
  to: payload.email,
  subject: "Project Granite: due diligence documents",
  text: `The documents are at https://dataroom.example.com/pack#${link.token}\n` +
        `The link works until ${expires.toDateString()}.`,
});
return { pages: made.pages, parts: made.parts };
```

Run it with `{ "recipient": "Fenwick Advisory LLP", "email": "deals@fenwick.example" }`. The
answer lists where each part landed:

```json
{ "pages": 214, "parts": [
  { "id": "cover", "title": null, "page": 1, "pages": 1 },
  { "id": "part-2", "title": "Contents", "page": 2, "pages": 1 },
  { "id": "doc-1", "title": "Articles of association", "page": 3, "pages": 18 },
  { "id": "accounts", "title": "Accounts 2026", "page": 21, "pages": 44 }, … ] }
```

What `pdf.build` did:

1. It checked every part before doing anything. A part is `{ html }`, `{ app, path, as }` (an
   application's page, as in step 6), `{ file }` or `{ contents: true }`, each with an optional
   `id` and `title`. An id is letters, digits, `-` and `_`, unique in the pack. An option it does
   not know is refused by name. (`stamp`, in part 3, puts a line on every page.)
2. It read each file part and looked inside it, as `pdf.inspect` does. A part that is not a
   PDF, is encrypted or has no pages is refused **naming the part**:
   `pdf.build(): part 4, "Leases" (dataroom/dd/leases.pdf): this is a Word document; save it as
   a PDF and upload that`.
   Step 7's trigger keeps such files out, so this is the second line of defence.
3. It printed the HTML parts. `{ contents: true }` is a list of the titled parts after it,
   each linked to its first page with its page number. `<span data-page-of="accounts">` is
   filled with the page the `accounts` part starts on. A number that moves the pages after it
   (a contents page that grows to two) is printed again until the numbers hold. A
   `data-page-of` or `#part:` link to an id that is not in the pack is refused, naming both.
4. It merged the parts into one file. Each part's pages keep what they draw. Their tags are
   joined, one `Part` each under the pack's `Document`, so a screen reader can move between
   documents. Each titled part is a bookmark, its own bookmarks nested under it. A link to
   `#part:accounts` goes to that part's first page, and links inside a document keep working.
5. It made the pack safe to hand out. **Scripts** and actions that launch or submit are
   removed, **attached files** are removed, and **form fields** are flattened into what they
   show. The answer's `removed: { scripts, attachments, fields }` counts them. A file that a
   buyer opens shows the data room's documents and does nothing else.
6. It wrote the file at `minRole: 1`, readable only by admins and code. Its `sha256` is stored
   beside the link: it records exactly what this recipient was sent.

A pack of files alone needs no browser. Only HTML and application parts do, so a server with
no Chromium can still join the data room's PDFs.

## Step 10 — The public query

Add a code query **`openDdPack`**: language JavaScript, `POST`, sub-path `/dd/pack`, minimum
role `Public (100)`, parameter `token` (text), response type **bytes**:

```js
ratelimit.check("dd:" + body.token, { max: 10, window: "1h" });
const link = await db.dd_links.withRequest({ token: body.token }).first();
if (!link || !link.pack || new Date(link.expires_at) < new Date()) {
  throw httpError(404, "this link has expired or is not valid");
}
return response({ file: fs("records").open(link.pack), filename: "Project Granite.pdf", download: true });
```

The query reads `dd_links` as the anonymous caller, presenting the token it was given. So the
table's own rule finds the one row, and a wrong token finds nothing. The expiry is the code's
check. An expired link and a forged one answer the same 404, so the answer does not tell a
guesser which tokens once existed. The file is streamed by the server, Range requests and all,
and its bytes never enter the sandbox. `fs("records")` reads at the server's authority, so the
code is the whole access check, as it should be for a file whose `minRole` is 1.

The token travels in the request's body, not its URL, so it is not in the server's access log.
The mail's link puts it after a `#`, which a browser never sends. A small page at `/pack` hands
it to the query:

```js
const token = location.hash.slice(1);
const blob = await api.openDdPack({ token });
const a = Object.assign(document.createElement("a"), {
  href: URL.createObjectURL(blob), download: "Project Granite.pdf" });
a.click();
```

To withdraw a link early, set its `expires_at` to now. To send the adviser a newer pack, run
the trigger again: they get a new link to a new file, and the old record stays as it was.

## Where `pdf.build` and `pdf.inspect` work, and their limits

- Everywhere `pdf.render` works (see part 1's list). `pdf.inspect` also works inside
  `db.transaction()`, since it is a read, and needs no browser.
- The file parts, the assets and the pack itself are each at most `--code-max-copy-bytes`
  (256 MB), and a pack at most 5,000 pages. The whole build is bounded by the body's
  `timeout_ms`: set it generously (step 9 uses two minutes).
- Files are read and merged in the PDF worker, a child process of the server with 1 GB of
  memory. Files other programs made are often damaged. A page tree that is broken, a page
  that cannot be read, a missing `Resources` or a cross-reference table with offsets that miss
  are mended, as a reader would. Over the pdf.js test corpus, 1,104 of 1,113 unencrypted files
  merged with the right page count, and the other 9 were refused by name.

# Part 3 — A board pack for each trustee

Before each meeting, every trustee is sent the papers: the agenda's reports and accounts as one
PDF. Some papers are confidential ("part B"). A trustee with a conflict of interest on a part B
item must not receive that paper, and observers get only part A. Each part B page carries the
name of the trustee whose copy it is, so a leaked copy can be traced. The chair clicks one button,
watches the packs go out, and each trustee gets a link by email.

This part covers TODO-pdf milestone PD3: `stamp`, and a pack per recipient from a workflow. It
assumes part 1's `meetings` and `records`, and the `job_status` style of internal stream from
[tutorial-live.md](tutorial-live.md) part 2.

## Step 11 — Papers, members and conflicts

Create `board_members` (`user`: key to `users`, `name`: String, `email`: String, `observer`:
Bool), `papers` and `conflicts`:

| `papers` field | Type |
|---|---|
| `meeting` | Key to `meetings` |
| `position` | Integer |
| `title` | String |
| `part` | String, `A` or `B` |
| `document` | File: store `records`, folder `papers`, MIME types `["application/pdf"]` |

| `conflicts` field | Type |
|---|---|
| `paper` | Key to `papers` |
| `member` | Key to `board_members` |

and `pack_copies` (`meeting`, `member`, `path`, `sha256`, `token`: UUID, unique, default
`gen_random_uuid()`, `expires_at`: Date), with the ownership formula
`_read && token === _request.token`, as part 2's `dd_links`. Let `Chair (30)` read and write
all four. Check uploads to `papers` with part 2's step 7 trigger.

Create an internal stream `pack_progress`, keys `message` (text, required) and `progress`
(float), topics `user`, keeping the latest element for an hour.

## Step 12 — The workflow

**Triggers → New** `send_board_packs`, event **None**, body **Workflow**, minimum role Chair
(30). It is run from the meeting's page with `{ "meeting": <id> }`.

| Step | Kind | What it does |
|---|---|---|
| `recipients` | Action: **run_js_code** | `return await db.board_members.orderBy("name").rows();` |
| `each` | For each | over `context.recipients` as `recipient`, body `pack`; then `done` |
| `pack` | Action: **run_js_code** | step 13's code, timeout `60000`, error policy: retry 3 times |
| `done` | Action: **publish** | stream `pack_progress`, value `message` = `"All packs sent"` |

A `ForEach` is durable per item. Each recipient's pack is one step, written when it ends, so a
server that restarts after the twelfth pack carries on with the thirteenth, and a pack that
fails is retried on its own without sending the other packs again.

One pack can take most of a minute, as long as the engine's 60-second lease on a run. The engine renews the
lease every 30 seconds while the step runs, so no other server takes the run over half way
through. The step's own `timeout` is its limit.

## Step 13 — One recipient's pack

```js
const r = context.recipient;
const papers = await db.papers.where({ meeting: payload.meeting }).orderBy("position").rows();
const conflicts = await db.conflicts.where({ member: r.id }).rows();
const conflicted = new Set(conflicts.map((c) => c.paper));
// The server decides: part A for everyone, part B for trustees without a conflict.
const mine = papers.filter((p) => p.part === "A" || (!r.observer && !conflicted.has(p.id)));

const confidential = html`<div class="mark">Confidential – copy for ${r.name}
  · page <span data-page></span> of <span data-pages></span></div>`;
const path = `packs/${payload.meeting}/${r.id}.pdf`;
const made = await pdf.build({
  parts: [
    { html: html`<h1>Board meeting, 14 January 2027</h1><p>Papers for ${r.name}</p>`, stamp: false },
    { contents: true, stamp: false },
    ...mine.map((p) => ({
      id: `paper-${p.id}`,
      title: p.part === "B" ? `Part B: ${p.title}` : p.title,
      file: fs("records").open(p.document),
      stamp: p.part === "B" ? confidential : null,
    })),
  ],
  stamp: html`<div class="mark">Page <span data-page></span> of <span data-pages></span></div>`,
  css: ".mark { position: absolute; bottom: 20pt; right: 24pt; font: 9pt sans-serif; }",
  to: fs("records").open(path),
  title: "Board pack, 14 January 2027",
  lang: "en-GB",
  minRole: 1,
});

const expires = new Date(Date.now() + 14 * 24 * 3600 * 1000);
const copy = await db.pack_copies.insert({
  meeting: payload.meeting, member: r.id, path, sha256: made.sha256, expires_at: expires,
});
const done = context.recipients.findIndex((x) => x.id === r.id) + 1;
live.publish("pack_progress", user.id, {
  message: `Sent to ${r.name}`,
  progress: done / context.recipients.length,
});
await mail.send({
  to: r.email,
  subject: "Papers for the board meeting on 14 January",
  text: `Your papers are at https://board.example.com/papers#${copy.token}\n` +
        `The link works until ${expires.toDateString()}.`,
});
return { pages: made.pages };
```

What it does:

1. **The papers are chosen by the server.** A paper a trustee may not have is never read, so
   it is not in their file in any form: not its pages, not its title in the contents or the
   bookmarks, not its metadata. Nothing is hidden or redacted. Hiding is what leaks.
2. **`stamp`** is a fragment of HTML drawn over every page of the pack, on top of what the page
   already shows, scans included. It is placed with `position: absolute` in a box the size of
   the page as a reader sees it, so it lands in the same corner of a landscape spreadsheet or a
   page saved turned. `<span data-page>` and `<span data-pages>` are filled with the page and
   the pack's page count, `<span data-part>` with the part's title, and `data-page-of` works as
   in part 2. The build's `css` applies to it.
3. A part's own `stamp` replaces the build's on its pages: here part B papers carry the
   recipient's name. `stamp: false` leaves a part bare, as the cover and the contents are.
   `${r.name}` is escaped like any value in `html`.
4. The stamps of a whole pack are printed once, as one more document of a page each. Each is
   then laid over its page as an artifact, not a tag, so a screen reader still reads the paper.
   The same pack with the same stamps gives the same bytes.
5. The step publishes how far it has got. The chair's page shows it with tutorial-live.md part
   2's progress bar, on `live.pack_progress`.

## Step 14 — The link

Add a public code query `openBoardPack` like part 2's step 10, reading `pack_copies` with the
token. A trustee who opens their link gets their own pack and nobody else's, since the token
finds one row. `sha256` on that row records exactly what each trustee was sent.

## Where stamps work, and their limits

- On `pdf.render` too: `stamp: html\`…\`` on one document, with `data-part` its `title`.
- A stamp must fit on its page. One that overflows it is an error, never a page of its own.
- A stamp is printed by the browser, so a pack of files alone needs Chromium once it has one.
- The stamp is drawn last, over everything, and paints no background of its own. To make it
  readable on a dark scan, give its element a `background`.

# Part 4 — "Save as PDF", with no code

Saltcorn 1's PDF module put a button on a page that printed the page. This part does the same
in a Saltcorn UI application, with no code: a trigger with the built-in action **make_pdf**
and a button that runs it. The trustees press **Save as PDF** on a meeting, and the minutes
open in a new tab as a PDF, stored in `records` like part 1's.

This part covers TODO-pdf milestone PD5.1 and PD5.2. It assumes part 1's `meetings` table and
`records` store, and [tutorial-saltcorn-ui.md](tutorial-saltcorn-ui.md) part B: you can make a
Saltcorn UI application, a Show view and a button.

## Step 15 — The application

**Applications → New**: name `Board`, subdomain `board`, framework **Saltcorn UI**. Under
**Tables**, add `meetings`. Under **File stores**, add `records`. The second one matters: an
application serves files only from its own stores, at `/files/serve/<store>/<path>`, and that
is where the button sends the browser.

Make a **Show** view of `meetings`, `Show meeting`, with the title, the date and
`minutes_text`, and a **List** of meetings whose rows link to it, as tutorial-saltcorn-ui.md
steps B3 to B5 do with books.

## Step 16 — The trigger

**Triggers → New** `SaveMinutesAsPdf`, event **None**, action **make_pdf**, minimum role
Member (40):

| Setting | Value |
|---|---|
| Print | `html` |
| HTML template | below |
| File store | `records` |
| File path | `minutes/{{ payload.id }}.pdf` |
| Owner | empty |
| Minimum role to read it | `40` |
| Title | `Minutes, {{ payload.title }}` |
| Language | `en-GB` |
| Paper | `A4` |
| Margins | `2cm` |
| Stamp on every page | `<div style="position:absolute; bottom:12mm; right:20mm; font:8pt sans-serif">Page <span data-page></span> of <span data-pages></span></div>` |
| Then, in the browser that pressed the button | `open` |

The HTML template:

```html
<style>
  body { font: 11pt 'Liberation Serif', serif; }
  h1 { font-size: 18pt; margin: 0 0 4mm; }
  .minutes { white-space: pre-wrap; }
</style>
<h1>{{ payload.title }}</h1>
<p>Held on {{ payload.held_on }}</p>
<div class="minutes">{{ payload.minutes_text }}</div>
```

A button in a view hands its trigger the row it is on, as the event's **payload**, so the
template reads `payload.title`. In Saltcorn 1 you wrote `{{ title }}`.

`{{ }}` is a formula, and what it gives is **HTML-escaped**: minutes that say `<b>` print
`<b>`, not bold. `{{! x }}` is not escaped. Use it only for markup the server made, such as a
field that already holds HTML from a rich-text editor.

Then, in the application's **Triggers** card, add `SaveMinutesAsPdf`. A view's button may run
only a trigger its application declares.

Saving the trigger checks every template and setting. A margin with no unit (`2`), an unknown
paper, **Archival** without a language and a page path without its `/` are all refused with
the setting's name.

## Step 17 — The button

Open `Show meeting` in the builder, drag an **Action** under the minutes, and choose
`SaveMinutesAsPdf`. Label it `Save as PDF`, and style it as a button. Save.

Open a meeting on `board.<your domain>` as a trustee and press **Save as PDF**. Here is what
happens:

1. The button posts to the view, which runs `SaveMinutesAsPdf` as the trustee, with the
   meeting as its payload. The trigger's minimum role is checked first.
2. The trigger's templates are filled in from the row, and the HTML is printed by the server's
   browser with JavaScript off and no network, as in part 1.
3. The file is written to `records/minutes/<id>.pdf`, over any earlier one, with minimum role
   40. That role decides who may read it, wherever it is served.
4. The action answers `{ goto: "/files/serve/records/minutes/<id>.pdf", target: "_blank" }`,
   which the page reads as v1 did, and a new tab opens on the file.

With **Then** set to `download`, the browser saves the file instead of showing it. With
`nothing`, the action answers only `{ file, pages, sha256 }`, which is what a workflow step
after it reads (part 5).

The URL is worked out **before** anything is printed. A store the application doesn't serve is
refused with a message that names it, and no file is written that the button could not
open. The same trigger run from **Triggers → Run** has no application, so `open` refuses
there. Use `nothing` for a trigger you also run by hand.

## Step 18 — Printing the page itself

To print what the trustee sees, styled like the application rather than like a template, set
**Print** to `app`:

| Setting | Value |
|---|---|
| Application | `board` |
| Page path | `/view/Show%20meeting?id={{ payload.id }}` |
| Open the page as | empty: the trustee who pressed the button |
| Wait for this selector | empty |

This is Saltcorn 1's "print this page". It needs the server's base domain (step 6), and the
page is opened as the trustee, so it shows only what they may see. The page's navbar and
buttons are printed too. Hide them with an `@media print` rule in the application's CSS.

## Coming from Saltcorn 1

| Saltcorn 1's PDF module | make_pdf |
|---|---|
| Prints the current page or a view | **Print** `app`, with the view's path |
| An HTML template with `{{ }}` | **Print** `html`; `{{ }}` escapes, `{{! }}` does not |
| A new browser per PDF, with the caller's session cookie | The server's one browser, with the page opened as a user it names |
| Downloads the PDF and keeps nothing | Writes it to a store, with a role and an owner, and answers its hash; **Then** opens or downloads it |
| Page size, orientation, margins | **Paper**, **Landscape**, **Margins** (one length for every side) |
| Header and footer templates | **Stamp on every page**, with `<span data-page>` and `<span data-pages>` |
| | **Archival** (PDF/A-2a and PDF/UA-1) and **Seal**, as in part 1 |

## When to use `pdf` in code instead

make_pdf prints one document from one event. Write a `run_js_code` body with `pdf.render` or
`pdf.build` (parts 1 to 3) when you need:

- a table of rows, or anything else built with a loop: templates have no loops;
- one file of many letters (part 5, step 22);
- a pack of several parts, uploads or a contents page (part 2);
- images or fonts from a file store (`assets`);
- a paper size other than A3, A4, A5, Letter, Legal or Tabloid, or different margins per side;
- a PDF attached to an email (`mail.send`).

`describe_action("make_pdf")` tells an agent the same.

# Part 5 — Notices of the annual general meeting, by post

The charity's 500 members must each be sent notice of the AGM by post. The notice is a letter
whose address shows through the window of a DL envelope. The office wants two things: a PDF
per member, kept in `records` as the record of what each member was sent, and one file of all
the letters, a page each, to send to the printer.

This part covers TODO-pdf milestone PD5.3. The first file needs no code, apart from the line
that loads the members. The second is a code body, because it has a loop.

## Step 19 — Members

Create `members`:

| Field | Type |
|---|---|
| `name` | String |
| `address_1` | String |
| `address_2` | String |
| `town` | String |
| `postcode` | String |
| `number` | Integer, the membership number |

Import the members from a CSV (**Tables → members → Import**).

## Step 20 — The letter

A window envelope shows a fixed rectangle of the page. Measure yours. A DL envelope with its
window on the left has the window's top-left corner about 20 mm from the left edge and 45 mm
from the top of an A4 page folded in three (DIN 5008 form B uses the same), and it is about
90 mm wide and 35 mm tall. The address goes inside it, whatever else the letter says, so it
is placed **absolutely, in millimetres from the paper's edge**:

```css
@page { size: A4; margin: 0; }
body { margin: 0; font: 11pt 'Liberation Sans', sans-serif; }
.letter { position: relative; width: 210mm; height: 297mm; overflow: hidden;
          break-after: page; }
.letter:last-child { break-after: auto; }
.address { position: absolute; top: 45mm; left: 20mm; width: 90mm; height: 35mm;
           overflow: hidden; line-height: 1.25; }
.body { position: absolute; top: 100mm; left: 25mm; right: 20mm; }
.ref { position: absolute; top: 45mm; left: 130mm; font-size: 9pt; }
```

`@page { margin: 0 }` makes the page's edge the paper's: the browser's own margin would move
every position by 2 cm. Each letter is exactly one page tall (`height: 297mm`) and hides what
does not fit (`overflow: hidden`), so a long address can't push a letter onto a second page
and put every later address in the wrong place. A name too long for the window is cut off,
not wrapped below it. Check the longest names in the list before printing.

## Step 21 — One file per member, with no code

**Triggers → New** `agm_notices`, event **None**, body **Workflow**, minimum role Chair (30):

| Step | Kind | What it does |
|---|---|---|
| `load` | Action: **run_js_code** | `return await db.members.orderBy("name").rows();` |
| `each` | For each | over `context.load` as `member`, body `notice` |
| `notice` | Action: **make_pdf** | the settings below, error policy: retry 3 times |

`notice`'s settings:

| Setting | Value |
|---|---|
| Print | `html` |
| HTML template | step 20's CSS in a `<style>`, then the letter below |
| File store | `records` |
| File path | `agm/2027/{{ context.member.number }}.pdf` |
| Title | `Notice of the AGM, {{ context.member.name }}` |
| Language | `en-GB` |
| Margins | `0` |
| Then | `nothing` |

```html
<div class="letter">
  <div class="address">{{ context.member.name }}<br>{{ context.member.address_1 }}<br>
    {{ context.member.address_2 }}<br>{{ context.member.town }}<br>{{ context.member.postcode }}</div>
  <div class="ref">Membership no. {{ context.member.number }}</div>
  <div class="body">
    <p>Dear {{ context.member.name }},</p>
    <p>Notice is given that the Annual General Meeting of the charity will be held on
       Saturday 6 March 2027 at 11:00, at the Friends Meeting House.</p>
    <p>Yours sincerely,<br>The Secretary</p>
  </div>
</div>
```

In **This workflow**, set **Step budget** to `1100`. Each member takes two steps, `each` and
`notice`, so the default of 1000 stops the run at member 499. Give it twice the members, plus
a few. Leave **Record a trace** off: a trace copies the whole context, all 500 members, after
every step.

Run it. Each member is one iteration of the loop, durable on its own: a server that restarts
part of the way through carries on from the next member, and a print that fails is retried
without printing the others again. Each step's answer, `{ file, pages, sha256 }`, is in the
run's context under `notice` while the next member is printed. The files themselves are the
record, in `records/agm/2027/`.

A workflow step's templates read the run's **context**, so the letter reads
`context.member`. The member's values are escaped, so a name with `&` in it prints as
written.

## Step 22 — One file for the printer

A printer wants one file. That is a loop over the members inside one document, which
templates can't do, so it is a code body. **Triggers → New** `agm_print_run`, event
**None**, action **run_js_code**, timeout `60000` (the most a code body may have):

```js
const members = await db.members.orderBy("name").rows();
const letters = members.map((m) => html`<div class="letter">
  <div class="address">${m.name}<br>${m.address_1}<br>${m.address_2 ?? ""}<br>
    ${m.town}<br>${m.postcode}</div>
  <div class="ref">Membership no. ${m.number}</div>
  <div class="body">
    <p>Dear ${m.name},</p>
    <p>Notice is given that the Annual General Meeting of the charity will be held on
       Saturday 6 March 2027 at 11:00, at the Friends Meeting House.</p>
    <p>Yours sincerely,<br>The Secretary</p>
  </div>
</div>`);
const made = await pdf.render(html`${letters}`, {
  to: fs("records").open("agm/2027/print-run.pdf"),
  title: "Notices of the AGM, 2027",
  lang: "en-GB",
  minRole: 30,
  page: { size: "A4", margin: "0" },
  css: CSS, // step 20's CSS, as a string constant at the top of the body
});
if (made.pages !== members.length) {
  throw new Error(`${members.length} letters printed on ${made.pages} pages: one ran over`);
}
return { letters: members.length, pages: made.pages, sha256: made.sha256 };
```

`break-after: page` on each letter starts the next one on a new sheet. The check at the end
is the one that matters for the post: one letter to a page, or every address after the one
that ran over is in the wrong place.

The whole run is one render. 500 letters take a few seconds, well inside the one-minute
timeout, and the HTML is about half a megabyte, well under the store's size limit.

## Step 23 — Check against an envelope

Print the first page of `print-run.pdf` at **actual size** (not "fit to page", which shrinks
it), fold it in three, and hold it behind the envelope's window. The address should sit inside
with a few millimetres to spare on every side. If it doesn't, move `.address`. The positions are
from the paper's edge, so measuring the envelope tells you the numbers.

## Where make_pdf and letters work, and their limits

- make_pdf prints from one event. In a workflow, that is one file per iteration. The combined
  file is code.
- A `ForEach` takes two steps per item from the workflow's step budget. Raise the budget with
  the list.
- A template has no loops and no conditions. An empty `address_2` prints an empty line. In code,
  leave the line out.
- Positions in `mm` are exact on paper only when the page has no margin of its own
  (`@page { margin: 0 }`, or `margin: "0"` in the settings) and the printer prints at actual
  size.
- A printer can't print to the very edge. Keep text at least 5 mm in, as this letter does.

# Part 6 — A library of papers, searchable

Part 3's `papers` are uploads: reports, accounts and letters, in PDF. After a year there are
hundreds of them, and the trustees ask for two things: to find the paper that mentioned the
roof, and to see which one it is at a glance. A trigger reads each paper as it arrives. It checks
the file, stores its page count and its text for search, and draws a thumbnail of its first page.
This part covers TODO-pdf milestone PD6.

## Step 24 — The fields

Add four fields to `papers`:

| Field | Type |
|---|---|
| `pages` | Integer |
| `text` | String |
| `thumbnail` | File: store `records`, folder `thumbs`, MIME types `["image/png"]` |
| `problem` | String |

Then add a **Full-text search** constraint to `papers` ([tutorial-constraints.md](tutorial-constraints.md)
step 3). It indexes every text field, so `text` is searched together with `title`.

## Step 25 — The trigger

Create **Triggers → New trigger** `read_paper`, event **Insert** on `papers`, action
`run_js_code`, timeout `30000`. It replaces part 2's `check_dd_document` on this table, since it
does that check too:

```js
const store = fs("records");
const paper = store.open(row.document);
const seen = await pdf.inspect(paper);
if (!seen.pdf || seen.encrypted || !seen.pages) {
  const problem = !seen.pdf ? seen.reason
    : seen.encrypted ? "it is encrypted; upload it without a password"
    : "it has no pages";
  await db.papers.where({ id: row.id }).update({ problem });
  return;
}
const pages = await pdf.text(paper);
const thumbnail = `thumbs/${row.id}.png`;
await pdf.thumbnail(paper, { to: store.open(thumbnail), width: 300, minRole: 30 });
const scans = pages.filter((p) => p.text === "").map((p) => p.page);
await db.papers.where({ id: row.id }).update({
  pages: seen.pages,
  text: pages.map((p) => p.text).join("\n\n"),
  thumbnail,
  problem: scans.length
    ? `scanned, with no text for a search to find: page ${scans.join(", ")}`
    : null,
});
```

`pdf.text` answers one `{ page, text }` for each page, lines from top to bottom. A table's cells
have a space between them, as do words that a browser or a word processor placed one by one
without a space glyph. Arabic and Hebrew come out in reading order. A shaped Arabic letter reads
as the letter that was typed, so a search for a word finds it. `{ pages: [1, 2] }` reads only
those pages.

A scanned page has no text, only a picture of some, so it answers `""`. The trigger names those
pages in `problem`, which tells the chair to ask for a version with text. A scan with an OCR
layer (most scanners' "searchable PDF") has its text drawn invisibly over the picture, and
`pdf.text` reads that.

`pdf.thumbnail` draws the page as a PNG at `width` pixels, keeping its shape as a reader shows
it, so a landscape or turned page is wide. It writes the PNG to `to`, a `.png` file, with
`minRole` and `owner` as `file.write` takes them. Show `thumbnail` as an image in the papers list.

Both calls need no browser. Like `pdf.inspect`, they read the file in the PDF worker, a child
process with 1 GB of memory and the body's time, and refuse a file that is not a PDF or a page
that is not there, naming it. The check above comes first so that a Word file gets its `problem`
rather than failing the trigger.

## Step 26 — Search

The papers list's search box now finds papers by what they say. So does the REST API
(`GET /api/papers?search=roof repairs`), and so does a code body:

```js
return await db.papers.search("roof -quote").select("id", "title", "pages", "thumbnail").limit(20).rows();
```

The best match comes first. The text is stored, so a search never reads a PDF.

## Where reading works, and its limits

- `pdf.text` and `pdf.inspect` only read, so they work inside `db.transaction()` and where code
  runs at its viewer's authority. `pdf.thumbnail` writes a file, so it is refused in both places,
  as `pdf.render` is.
- Text is as good as the file's fonts make it. A font that says nothing of which letters its
  glyphs are gives no text, or the wrong text, as in any PDF reader's copy and paste.
- The reading order of columns is left to right, line by line. Two columns of a newsletter come out
  interleaved: the words are all there for a search, but not in order for reading aloud.
- A thumbnail is 16 to 2000 pixels wide. A page more than four times taller than it is wide (a
  till roll) is drawn narrower, so the PNG is never more than four times taller than wide.
- At most 5,000 pages are read in one call, and the file is at most `--code-max-copy-bytes`.
