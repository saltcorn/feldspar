# Saltcorn v2 — PDF: rendering, assembling, sealing and reading (milestones PD1–PD6)

Ordered, checkable task list for **PDF files made and read by applications**: HTML and application
pages rendered to PDF, uploads merged into packs with contents and page numbers, stamps per
recipient, sealed archival records, and page counts, text and thumbnails of uploads.

The use cases come from a charity governance application built on Feldspar (§1). The facility also
succeeds the Saltcorn v1 module [saltcorn/page-to-pdf](https://github.com/saltcorn/page-to-pdf),
which printed a page or a view with Chromium.

This builds on code bodies and their handles (`crates/sc-api/src/code_host/`, TECHNICAL_DESIGN §10.1),
file stores (§14.1), workflows (§10.3), live documents (§14.10) and the headless browser
(`crates/sc-server/src/browser/`).

The design comes first, then the milestones. Each milestone is prefixed **PD** and its tasks are
numbered PD1.1, PD1.2, …. They follow the order of need in §1.4. PD2 needs PD1, PD3 needs PD2,
and PD4 needs PD2. PD5 needs PD1 (its mail merge tutorial uses PD3's stamps only if it wants
them). PD6 needs only PD2's worker.

Legend: `[ ]` todo · `[~]` in progress · `[x]` done.

**Status: plan written 2026-12-31. PD1 done 2026-12-31 except a hosted v1 view in PD1.5; PD2 done 2026-12-31; PD3 done 2026-12-31 (its workflow test, which needs Postgres, not run where it was written); PD4 done 2026-12-31 (its Postgres tests, the seal key's backup and Settings page, not run where it was written; the seal not yet checked by hand in Adobe Reader and a second reader); PD5 done 2026-12-31 (its Postgres tests, the admin API's action list and a Saltcorn UI page's Save as PDF button, not run where it was written); PD6 done 2027-01-01.**

---

# Part I — Design

## 1. What has to work

### 1.1 Where the requirements come from

The use cases were collected from a charity governance application built on Feldspar: boards,
meetings, minutes, policies, AGMs and compliance. It has no PDF support today, and falls back on a
print view with the document's SHA-256 on the page. That is enough for reading. It fails wherever a PDF is
the legal or practical record, or has to be sent to somebody:

- **The PDF is the record.** Signed minutes, written resolutions and filed policies must exist as one
  fixed file that does not change when CSS, fonts or browsers do. What is hashed and signed has to be
  that exact file.
- **People outside the application receive it.** Trustees get papers by email, funders get
  due-diligence packs, and auditors, the Charity Commission and Companies House get minutes. Members
  without email get letters by post. None of them will sign in.
- **It happens on the server.** An event starts it ("minutes approved", "papers sent", "notice of
  AGM"), often with nobody at a browser: a scheduled trigger, or a public token link.

### 1.2 Use cases

| | Use case | What it needs | Delivered by |
|---|---|---|---|
| **1** | **Board packs** | merge, contents, bookmarks, page numbers, stamps, background building | PD2, PD3 |
| **2** | **Signed, sealed minutes** | rendering, signature page, seal, PDF/A | PD1 (unsealed), PD4 |
| **3** | Written resolutions, register extracts | rendering | PD1 |
| **4** | Policies and governing documents | rendering, `@page` margin boxes | PD1 |
| **5** | Registers and reports | rendering, application pages, own output as a part | PD1, PD2 |
| **6** | AGMs and members' post | rendering, one file each or one combined | PD1, PD5 (tutorial) |
| **7** | Due-diligence pack; data export for one person | merge, plus the file access that exists | PD2 |
| **8** | Reading uploads | page count and checks; text; thumbnail | PD2 (checks), PD6 |
| **9** | **Save this page to a PDF, with no code** (v1's own use case) | an action | PD5 |

1. **Board packs**, the biggest need. One document for a meeting: a cover, the agenda, then every
   paper in agenda order.
   - Most papers are uploads (management accounts, reports, contracts), usually PDFs and sometimes
     Word files. They go into the pack as they are, not as links.
   - Agendas, cover sheets and written papers are rich text or HTML from the database, and become
     pages of the same document.
   - A table of contents with page numbers, a bookmark for each agenda item, and running page numbers
     across the merged papers. Boards say "page 47 of the pack".
   - **A different pack per recipient, decided by the server.** A trustee with a conflict on an item
     must not receive its confidential ("part B") paper. Observers and staff may get only part A.
   - A stamp per recipient on every page of a part B paper, such as "Confidential – copy for
     *name* – 30 Dec 2026", so a leaked copy can be traced.
   - 100–300 pages and 20–50 MB are normal. The result goes into the file store with progress shown,
     not back in one response.
2. **Signed, sealed minutes.** When minutes are approved, the chair signs them.
   - The approved rich text is rendered. The same content gives the same bytes, or else there is a
     SHA-256 of the content that can be relied on.
   - A signature page is appended: who signed, when, the consent wording they agreed to, and the
     SHA-256 of the version they signed.
   - Ideally a real digital signature (PAdES), so a reader can see the file is unchanged since it was
     sealed. At least, the file is stored, never regenerated, and access-checked like its row.
   - PDF/A, because minutes are kept for the life of the organisation, often more than 10 years.
3. **Written resolutions and decisions.** A resolution with its text, each trustee's vote and when
   they cast it, and the result: the evidence of a decision made outside a meeting. Also an extract
   of the decisions register for a date range, for the annual report or auditors.
4. **Policies and governing documents.** The approved version of a policy, with its version number,
   approval date, the decision that approved it, the review date and the fingerprint **on every
   page**. The governing document with its registered amendments, for the Charity Commission or a bank.
5. **Registers and reports.** Registers (interests, trustees, members, risks, conflicts declared) as
   printable, dated PDFs; the law opens some of them to inspection. The board's dashboard report, as a
   document that can go into the next pack, so a pack takes PDFs the application made as well as
   uploads.
6. **AGMs and members.** Notices, proxy forms and ballot papers as a mail merge for members who get
   them by post: one PDF per member, or one combined PDF with one letter per page. Hundreds of
   members, with addresses placed for windowed envelopes. Afterwards, the declaration of results.
7. **Due-diligence pack and data export.** The governing document, latest accounts, trustee list and
   key policies in one PDF with a cover and contents, shared by a link that expires. Separately, a
   subject access export: everything held about one person, readable by somebody who is not technical.
8. **Reading uploads.** The page count, and the text so that search finds words in uploaded papers. A
   first-page preview for document lists. A check of an upload: is it really a PDF, is it encrypted
   (then it cannot be merged), does it hold scripts or attachments that should be stripped. OCR of
   scans, later.

### 1.3 What must be true of any design

| Requirement | Met by |
|---|---|
| Runs in server-side code: custom queries, triggers and workflows, public token-checked queries included, with the file access they already have | the `pdf` handle (§5.4) |
| The output is a file in a file store, like an upload, under the same access rules and downloads | decision 4 |
| Works from what applications already hold: collaborative documents (TipTap/Yjs), HTML and stored files. No second copy of the content in a PDF-only template language | decision 2, `.html()` (PD1.7) |
| Unicode names, non-Latin scripts and £ signs, with embedded fonts so a file looks the same everywhere | Chromium's output (§4), fonts installed with it (PD1.8). Dates are written by the application's code |
| Accessible: tagged, with headings, reading order and alt text from the HTML. The aim is WCAG 2.2 AA, and PDF/UA at best | tagged from PD1, kept through a merge (§8), PDF/UA-1 in PD4. An upload is as accessible as it arrived |
| Attaches to an email | `mail.send` with a file handle, up to 20 MB; a larger pack is sent as a link (§5.4) |
| No outside service sees the content, which includes safeguarding incidents and part B papers | everything runs on the server (§7.1, §9) |
| No installation step by an administrator for each application | built in; Chromium and fonts come once per server, with `feldspar setup` or the Docker image |

### 1.4 The order

By what blocks the governance application now, which the milestones follow:

1. HTML or rich text to PDF on the server, repeatable, with a signature page: signed minutes (PD1).
2. Uploads merged with generated pages, with contents, bookmarks and page numbers: board packs (PD2).
3. Stamps per recipient, and packs built in the background into the file store (PD3).
4. A digital signature and PDF/A, so records last (PD4).
5. Mail merge for postal notices (PD5, with v1's action).
6. Reading uploads: text and thumbnails (PD6). The page count and checks come earlier, in PD2,
   because merging needs them.

## 2. What changed from v1

v1 had two things to print, pages and views, so one action with a "page or view" setting was enough.
Feldspar has applications in several frameworks, code queries, triggers, workflows, file stores and
collaborative documents. A part of a PDF is therefore one of four things:

| Part | Written as | Covers |
|---|---|---|
| **HTML** | ``{ html: html`…` }`` | anything code can build, including a live document's `.html()` |
| **An application's page** | `{ app, path, as }` | React, Astro and hosted v1 pages and views: v1's successor |
| **A file** | `{ file: fs(store).open(path) }` | uploads, and PDFs made earlier |
| **Contents** | `{ contents: true }` | the pack's own table of contents |

What v1 did that is not repeated: a new browser for each PDF, started with `--no-sandbox`; the HTML
written to a file the web server served; the caller's own session cookie handed to the browser.

## 3. Decisions taken

1. **Two halves.** Chromium *renders* (HTML to pages). Rust *assembles, seals and reads*, with no
   browser. v1 had only the first half, and most of the use cases need the second.
2. **HTML and CSS are the only template language.** Contents pages, headers, page numbers and
   watermarks are HTML drawn by Chromium, then merged in or laid over. Rust never lays out text and
   needs no fonts.
3. **`pdf` is a handle in JavaScript code bodies**, on the `db` host like `mail` and `llm`.
   **Python waits.** Python bodies have neither `html` nor `mail` today, and `pdf.render` needs
   escaped HTML. The three go to Python together, later. Until then a Python trigger runs a
   JavaScript one.
4. **Results go straight to a file store.** Bytes never enter the sandbox. Access rules, downloads
   and `mail.send` attachments then work as they do for any file.
5. **The stored file is the record.** Repeat renders match on one Chromium version (§6), but an
   upgrade can change the bytes, so an application stores the file and its hash and never
   regenerates it.
6. **No new job system.** A 300-page pack fits in one code body's 60 s (§4). Many recipients are a
   workflow `ForEach`, which is already durable per item.
7. **New dependencies:** [`lopdf`](https://github.com/J-F-Liu/lopdf) (MIT) for structure, and
   [`hayro`](https://github.com/LaurenzV/hayro) (MIT/Apache-2.0) for text and thumbnails. They raise
   the workspace's minimum Rust version from 1.85 to 1.88 (PD1) and then 1.92 (PD6). Signing uses
   RustCrypto's `cms` and `x509-cert` (MIT/Apache-2.0). `pdf_signer` is GPL-3.0, which `deny.toml`
   does not allow.
8. **Word uploads are refused** with a message that says to save them as PDF. Converting them would
   mean LibreOffice on every server.
9. **The seal's key is made by the server**, or an administrator uploads a certificate. A seal shows
   that the file has not changed. Adobe Reader shows a self-made signer as unknown.
10. **PDF/A is promised only for what Feldspar renders**, never for a pack holding other people's
    files.
11. **No Chromium, no rendering.** Merging files still works. Anything drawn from HTML (contents and
    stamps included) fails with an error that says how to install a browser.

## 4. What the prototype showed

Throwaway code outside this repository, with Chrome 141, `lopdf` 0.48 and `hayro` 0.10 on a developer's
machine. None of it is Feldspar code.

| Question | Result |
|---|---|
| Is Chromium's output good enough? | Tagged, with an outline from the headings, `/Lang`, a title and embedded font subsets (Polish, Turkish, CJK and Arabic tried). `@page` margin boxes with `counter(page)` work. |
| Is it repeatable? | Two command-line runs differed in 2 bytes, both in the dates. |
| How fast is a pack? | A 296-page, 36 MB report, a 301-page overlay and a contents page rendered together in 4.2 s. Merging them to 300 pages took 0.17 s and 85 MB of memory. |
| Do real files merge? | Of 1,113 readable files in the pdf.js test corpus, 1,086 merged with the right page count, 1 with a wrong one, and 26 failed (11 for missing `Resources`, 9 for a missing object, 6 for other reasons). Page counts were compared, not appearance. |
| Does reading work? | `hayro` opened 1,108 of the 1,113. Text and a 300 px thumbnail of a small file took about 12 ms. Arabic text came out in visual order, and table cells ran together. |
| Is conformance reachable? | After the fixes in §8, the merged pack still failed one PDF/UA-1 rule and two PDF/A-2a rules in veraPDF. |

**Not tried**, so each is checked first in its milestone:

- answering Chromium's requests by interception, and repeatability in a long-lived browser (PD1);
- rendering an application's page as a user to PDF (PD1);
- pages of mixed sizes or with `/Rotate` under a stamp (PD3);
- a PAdES signature, in Adobe Reader and others (PD4).

## 5. The API

```js
// One document
const minutes = await pdf.render(
  html`<h1>${meeting.title}</h1>${await live.document("minutes", meeting.id).html()}`,
  {
    to: fs("records").open(`minutes/${meeting.id}.pdf`),
    title: `Minutes, ${meeting.title}`,
    lang: "en-GB",
    minRole: 60,
  },
);                                            // → { file, pages, sha256 }

// A pack for one person
await pdf.build({
  parts: [
    { html: cover },
    { contents: true },
    { id: "agenda", title: "Agenda", html: agenda },
    { id: "accounts", title: "Accounts", file: fs("papers").open("accounts.pdf") },
    { title: "Dashboard", app: "board", path: "/report", as: person.id },
    { title: "Part B", file: partB, stamp: html`<p class="mark">Copy for ${person.name}</p>` },
  ],
  stamp: html`<footer>Page <span data-page></span> of <span data-pages></span></footer>`,
  css: packCss,
  title: "Board pack",
  to: fs("packs").open(`${meeting.id}/${person.id}.pdf`),
  owner: person.id,
});

// An upload
await pdf.inspect(fs("papers").open(upload.path));
// → { pdf: true, pages: 24, encrypted: false, scripts: false, attachments: 0, forms: true, title }
```

### 5.1 Calls

| Call | Answers | From |
|---|---|---|
| `pdf.render(html \| { app, path, as }, options)` | `{ file, pages, sha256 }` | PD1 |
| `live.document(stream, key).html()` | an Html value | PD1 |
| `pdf.build({ parts, …options })` | `{ file, pages, sha256, parts: [{ id, title, page, pages }] }` | PD2 |
| `pdf.inspect(file)` | what the file is; never throws because a file is not a PDF | PD2 |
| `pdf.text(file, { pages })` | `[{ page, text }]` | PD6 |
| `pdf.thumbnail(file, { page, width, to })` | `{ file, width, height }` | PD6 |

### 5.2 Options

| Option | Meaning |
|---|---|
| `to` | the file handle to write, at the handle's authority. Required |
| `owner`, `minRole`, `filename` | as `file.write` takes them |
| `title`, `lang` | the document's title (default: the file's name) and language |
| `page` | `{ size, landscape, margin }`; A4 with v1's 2 cm margins by default. An `@page` rule in the CSS wins |
| `css` | a stylesheet added to every HTML part, stamp and contents page |
| `assets` | `{ "logo.png": fileHandle }`: images, fonts and stylesheets by the URL the HTML uses |
| `app` | on an HTML part, the application its relative URLs belong to |
| `as` | the user an application's page is opened as; default, the run's user |
| `waitFor` | on an application's page, a selector to wait for (§7.2) |
| `date` | the creation date to record. Left out, the file carries none (§6) |
| `stamp` | HTML laid over each page (PD3). A part's own `stamp` replaces the build's; `false` is none |
| `archival`, `seal` | PDF/A and PDF/UA; a digital seal (PD4) |

- **An option not built yet is refused by name**, and so is an unknown one. `archival: true` is
  never ignored.
- `html` takes only an Html value, as `mail.send` does: `` html`…` `` or `html.raw(markup)`. A plain
  string is refused.
- `as` follows the rule `db.asUser` follows, and `app` parts are refused where the caller may not
  name that user.

### 5.3 Placeholders

A part or stamp is written before anybody knows the page numbers. These are filled by a **generated
stylesheet**, so the host never parses or rewrites the body's markup:

| Markup | Becomes |
|---|---|
| `<span data-page></span>`, `<span data-pages></span>` | in a stamp: this page's number and the total |
| `<span data-part></span>` | in a stamp: the title of the part this page is in |
| `<span data-page-of="accounts"></span>` | in any HTML part: the page the part starts on |
| `<a href="#part:accounts">` | in any HTML part: a link to that part |

`{ contents: true }` is shorthand for a small HTML part made of the last two. An application that
wants its own design writes that HTML itself.

### 5.4 Where it is available, and its limits

- **Every code body `mail` is available in**: triggers, workflow steps, custom queries (public,
  token-checked ones included) and code libraries. Refused on a `viewer_only` host.
- **Refused inside `db.transaction()`**: rendering would hold the transaction's locks for seconds.
- **A file is not undone** when a workflow step rolls back, and an application's page shows committed
  rows only.
- `pdf` is a new name in every body. An existing body that declares `const pdf = …` shadows it and
  keeps working, because a body is a nested function (test: PD1.6).

| Limit | Value |
|---|---|
| Calls | one per `pdf` call, on the run's 200 |
| Time | the body's own `timeout_ms`. The default 5 s is short for a pack, so the reference says to set it |
| HTML of one call | `--code-max-file-bytes` (8 MB) |
| Files read, and the result | `--code-max-copy-bytes` (256 MB) |
| Pages | 5,000 |
| Renders at once | `--pdf-renders` (new, default 2). A call beyond it waits within its timeout |

`mail.send` takes attachments up to 20 MB, so a large pack is sent as a link and not as a file.

## 6. Repeatability and the record

- Chromium's creation and modification dates are removed, or set to `date`. The file's `/ID` is
  derived from its content.
- Structure IDs in Chromium's output look like DOM node numbers (`node00000018`). In a browser that
  stays open they may differ between renders. PD1.4 tests this and, if so, renumbers them.
- `sha256` in the answer is of the file as stored.
- A **sealed** file is different each time, since a signature carries its time. The answer then also
  has `content_sha256`, the hash before sealing.

**Signed minutes**, as the tutorial will show them: the application stores the hash of the version
the chair approved. On approval it builds minutes and signature page (who, when, the consent wording,
that hash) in one call with `archival` and `seal`, stores the answer's `sha256` beside the row, and
from then on only serves the file.

## 7. Rendering

### 7.1 HTML parts

A new browser context per call, thrown away afterwards, with **JavaScript off**. Every request the
page makes is intercepted (CDP `Fetch`) and answered by the host. Nothing goes to the network:

1. the document itself;
2. a URL named in `assets`, from its file handle;
3. a relative URL, where `app` is given: a `GET` through this server's own router in process, as the
   run's user, the way `crates/sc-server/src/requests.rs` does for `call_api`;
4. `data:` URLs that `html` allows.

Everything else fails, and the call's error names the URL. A PDF with a missing logo is not a
success. **Only images, fonts and stylesheets are answered, never frames**: an `<iframe>` in stored
markup would otherwise print a page the reader may not see.

### 7.2 Application pages

Opened as `view_app` opens them: a session made for the named user and ended afterwards, the
loopback listener, and host rules that resolve only this server. JavaScript is on. The page is
printed when it has loaded, its fonts are ready and no request has been open for 500 ms, live
sockets not counted. `waitFor` waits for a selector as well. A login page or an error status is an
error, not a PDF of it.

Applications are served on subdomains, so these parts need `base_domain`. HTML parts do not.

### 7.3 The browser

`serve_browser` returns nothing today unless there is a base domain **and** agents. PD1 separates
starting the browser from the `view_app` listener, so HTML renders on any server with Chromium. It
stays one process, started at first use. `--pdf-renders` is separate from `--browser-contexts`, so
packs and agents do not starve each other.

## 8. Assembly

A new crate, `sc-pdf`, over `lopdf`. It knows bytes, not catalogs or stores. The prototype's method:

- Copy each page with the attributes it inherits. Give `StructParents` and `StructParent` new
  numbers, and join the `ParentTree`s and structure trees, each part as a `Part` under one `Document`.
- Turn named destinations into explicit ones. Nest a part's own outline under its title.
- Links to `https://part.invalid/<id>` become links to the part's first page. `#part:` is written as
  that URL before rendering.
- **Page numbers**: render the HTML parts and count every part, then fill `data-page-of` and render
  the parts that use it again. If that changes a part's page count, repeat once, then fail.
- **Stamps**: one overlay document, one page per stamped page, rendered by Chromium and placed as a
  form object marked as an artifact, so a screen reader skips it.
- Drop scripts, launch actions and attachments. Flatten form fields to their appearance.
- **Refuse by name**: a file that is not a PDF, needs a password, or is a Word document. The error
  names the part, as in ``part 4, "Accounts" (papers/accounts.docx): this is a Word document; save it
  as a PDF``.

**Conformance (PD4)**. What veraPDF found, and the fix:

| Rule | Fix | State |
|---|---|---|
| UA-1 7.1-3: margin boxes are not artifacts | mark untagged content as artifacts | done (PD4.1) |
| UA-1 7.1-8, A-2 6.6.2.1-1: no XMP | write it | done |
| UA-1 7.18.1-2, 7.18.5-2: links without a description | write `Contents` | done, from the link's own text |
| A-2 6.2.4.3-2, 6.2.10-2: no output intent or group colour space | embed an sRGB profile with a permissive licence | done: the profile is built in code from IEC 61966-2.1's numbers (`sc-pdf/src/icc.rs`), so it is ours, MIT like the rest, on `deny.toml`'s list |
| A-2 6.1.3-1: no file ID | §6 | done |
| UA-1 7.2-20: a link directly in a list item | wrap it in `LBody` | done |
| A-2a 6.6.2.3.1-1, -2: the PDF/UA property is not described | an XMP extension schema | done |
| UA-1 7.1-5 / A-2a 6.7.3: `Strong`, `Section` and other HTML tags | a role map to standard types | done |
| UA-1 7.3-1: a Figure with no alt | `<img>` with no `alt` refused; `alt=""` an artifact; `<figure>` a `Div` | done |

`archival: true` gives PDF/A-2a and PDF/UA-1, and refuses `file` parts, whose content cannot be
vouched for. Tagging can only be as good as the HTML: an image without `alt` is an error under
`archival`. So is a call with no `lang`: Chromium writes `/Lang (en-US)` for a page that never said
its language, so the catalog cannot be trusted to say whether it was given.

## 9. Uploads are untrusted

`lopdf` and `hayro` parse files strangers sent. Work on them runs in a **child process**:
`feldspar pdf-worker`, a hidden subcommand of the same binary, started through `sc-proc`'s
`HostCommand`.

- It gets a cleared environment, a private temporary directory with its inputs, and a job on stdin.
  It has no database settings, no secrets and no signing key.
- It limits its own memory (1 GB, `RLIMIT_AS`) before it reads anything. Its deadline is what is
  left of the body's time.
- A crash, a timeout or an exhausted limit is an error naming the call and, where known, the file.
- The host copies the result to the store only once it is whole, so there is never half a file.
- Chromium's own output of one document (PD1) is handled in the server process, off the async
  threads.

**Privacy**: nothing leaves the server. Errors and logs carry store paths and part titles, never
content.

## 10. Seal

A PAdES baseline (B-B) signature: a detached CMS over a `ByteRange`, appended as an incremental
update, so sealing is always the last step. The worker leaves the space and answers the digest. **The
server** signs it and fills the space in, so the key never meets a parser of uploads.

The key and self-signed certificate are made at first use and stored sealed with `SecretKey`, so
backups carry them as they carry other secrets. An administrator can replace them with a certificate
and key (PKCS#12). Older seals stay valid, since each file holds its certificate. There is no trusted
timestamp: that needs an outside service.

## 11. Left out for now

- **OCR** of scanned papers.
- **Converting Word files** (decision 8).
- **PNG or JPEG output**, which v1's module could make of a page or a selector.
- **Trusted timestamps** and long-term validation data (PAdES B-T, B-LT).
- **Filling in PDF forms**, and shrinking uploaded pages to make room for a stamp.
- **`pdf` in Python** (decision 3).

---

# Part II — Milestones

Every milestone ends with: the `describe_code_api` reference (`crates/sc-api/src/mcp/code_api_js.md`)
and the admin code editor's types for what it adds, a TECHNICAL_DESIGN section or an update to it, and
a CHANGELOG entry. All of it is additive, so no migration is expected. Tests that need Chromium skip
with a message where there is none, as the `view_app` tests do.

## PD1 — Render HTML and application pages

- [x] **PD1.1** `sc-pdf` crate with `lopdf`: page count, dates, `/ID`, title and language of one
  document. Workspace `rust-version` to 1.88. Check `cargo deny` and the static build.
  *Done differently:* only `sc-pdf` declares 1.88. Raising the workspace's MSRV turned on clippy's
  let-chain `collapsible_if` and `is_multiple_of` in about 40 places, which CI's `-D warnings`
  would fail. Building the server needs 1.88 either way. `cargo deny` is not installed here: the
  new crates' licences were checked by hand (lopdf MIT; ecb, weezl, rangemap MIT/Apache-2.0). ecb
  and weezl now come in two versions each, which `deny.toml` only warns about. The static build was
  not run.
- [x] **PD1.2** Start the browser without a base domain or agents (§7.3), leaving `view_app` as it
  is. A renderer seam in `sc-pdf`, implemented by `sc-server` over `ChromiumDriver` and held by the
  catalog as an extension. `--pdf-renders` and its config file key. Extend `catalog_teardown.rs`.
- [x] **PD1.3** HTML rendering by interception (§7.1). Tests: JavaScript does not run; an outside URL,
  a missing asset and an `<iframe>` each fail by name; nothing reaches the network.
  *Deviation:* with `app`, relative URLs go through the server's loopback listener with the
  viewer's session, the way `view_app` reaches a page, and not through the router in process
  (TECHNICAL_DESIGN §14.14).
- [x] **PD1.4** Repeatability (§6): the same content rendered twice in one browser, and again after
  a restart of it, gives the same bytes.
- [~] **PD1.5** Application pages (§7.2): a React page as a named user shows that user's rows only; a
  hosted v1 view; a login page is an error; the session is gone afterwards.
  *Open:* the hosted v1 view has no test yet. The rest is in `pdf_render.rs`.
- [x] **PD1.6** The `pdf` handle and `op: "pdf"` (`code_host/pdf.rs`): options, refusals and limits of
  §5. Tests: from a trigger, a workflow step and a public query; the file's owner and role; attached
  with `mail.send`; a body with its own `const pdf`.
- [x] **PD1.7** `live.document(…).html()`: a `DocRequest` variant, and TipTap's schema (headings,
  lists, tables, marks, links, images) to escaped HTML. An unknown node keeps its text. Also answer
  what a `text` root returns.
- [x] **PD1.8** Fonts: `feldspar setup` installs Liberation and Noto (with CJK) beside the browser, on
  each distribution it knows. The Docker image has only `fonts-liberation`; add Noto and record what
  it adds to the image's size. OPERATIONS.md.
  *Size:* about 140 MB, from Debian 13's `Installed-Size`; not measured from a built image. The
  RHEL-family CJK package name is not checked on a real host.
- [x] **PD1.9** `docs/tutorial-pdf.md`, part 1: minutes with a signature page, stored and hashed.

## PD2 — Build packs from parts

- [x] **PD2.1** `feldspar pdf-worker` (§9): job format, limits, errors. Tests in `sc-cli`: a file that
  exhausts memory, one that runs past the deadline, one that crashes the parser.
  *Done:* `crates/sc-cli/tests/pdf_worker.rs`. The crash test uses a stand-in executable that
  names its file and kills itself with `SIGSEGV`: a fuzz run of 200,000 mutated fixtures found no
  input that crashes lopdf. The debug binary needs about 400 MB of address space to start, so the
  1 GB limit leaves about 600 MB for the work.
- [x] **PD2.2** Merge with tags, links and outlines (§8). Small fixtures made by the tests, for each
  kind of failure the corpus showed: missing `Resources`, missing objects, no pages found, a wrong
  object type. Compare rendered pages before and after, not only counts.
  *Deviation:* there is no rasteriser until PD6 (`hayro`), so pages are compared by what decides
  what they draw: decoded content, resources with every reference followed, boxes and rotation
  (`crates/sc-pdf/tests/merge.rs`).
- [x] **PD2.3** `pdf.inspect`. A Word file, an image and an empty file answer `pdf: false` with what
  they are.
- [x] **PD2.4** `pdf.build`: parts, contents, `data-page-of` and `#part:` links, bookmarks, and the
  refusals that name the part. Merging files alone works with no browser.
- [x] **PD2.5** Stripping scripts and attachments, and flattening forms.
- [x] **PD2.6** An ignored test that runs a directory of PDFs given in the environment, for the pdf.js
  corpus. Record the result here. Target: better than the prototype's 1,086 of 1,113, and no panic.
  *Result (2026-12-31, pdf.js `test/pdfs` at commit 19bbe887, 1,136 files):* 23 encrypted, so
  1,113 to merge as in the prototype. **1,104 merged with the right page count, none with a wrong
  one, 9 refused by name, no panic**, in 31 s (release build). Each file was merged with a page
  after it, and its count checked against `lopdf`'s reading of its page tree. Refused: 6 with no
  pages found (empty or fuzzed trees with no page objects), 2 too damaged to read
  (REDHAT-1531897-0, issue9105_other), 1 that is not a PDF (bug1606566). Two mends came from the
  run: a cross-reference table that leaves objects out is rebuilt by scanning (issue7229, an
  incremental update), and a page whose dictionary cannot be parsed is kept as a blank page in its
  place (issue22011). The slowest file, bug1978317, took 10 s. Appearance was compared only by the
  fixtures in `tests/merge.rs`, not over the corpus. Run it with
  `SC_PDF_CORPUS=…/pdf.js/test/pdfs cargo test -p sc-pdf --release --test corpus -- --ignored --nocapture`.
- [x] **PD2.7** Tutorial part 2: a due-diligence pack, behind a public query that checks an expiring
  token. *Done:* `docs/tutorial-pdf.md` steps 7–10. It is not run end to end as one test; its parts
  are covered by `code_pdf.rs` and `pdf_build.rs`.

## PD3 — Stamps, and a pack per recipient

- [x] **PD3.1** `stamp` on `pdf.build`, its parts and `pdf.render`, with `data-page`, `data-pages` and
  `data-part`. Tests with mixed page sizes, landscape and `/Rotate`. If Chromium will not mix sizes in
  one overlay, render one overlay per size. *Done:* Chromium does mix sizes, through named `@page`
  rules, so a pack's stamps are one overlay, one render. Tests: `sc-pdf/tests/stamp.rs` (the matrix
  on every turn and crop) and `sc-server/tests/pdf_stamp.rs` (real Chromium).
- [x] **PD3.2** A stamp is drawn over the page's own content, never under it. Test: it shows on a
  scanned paper, whose page is one full-size image.
- [x] **PD3.3** Long builds in workflows. A step's lease lasts 60 s and is renewed only *between*
  steps. Test a step that takes the full time, then renew during the step or document a lower limit.
  *Done:* renewed every half lease during the step (`sc-workflow/src/lease.rs`). The test in
  `tests/queue_seam.rs` needs Postgres and was not run on the machine that wrote it; the keeper's own
  unit tests were.
- [x] **PD3.4** Worked example and tutorial part 3: a `ForEach` over recipients, papers chosen by the
  server for each, a stamp naming the recipient, progress published to the page, a link by email.
  Test: a conflicted trustee's pack holds no trace of the part B paper, title and bookmarks included.
  *Done:* `docs/tutorial-pdf.md` steps 11–14. The test runs step 13's code for three recipients with
  the papers as the payload, not the whole workflow.
- [x] **PD3.5** Measure a 300-page, 50 MB pack on a small server (2 cores, 4 GB) and record it here.
  *Measured* 2026-12-31, debug build (release is also `opt-level = 0`), the real worker child,
  `taskset -c 0,1` in a 4 GB scope: 10 papers of 30 pages, each page a 170 KB photograph that does
  not compress (52 MB), with a cover and contents. Built in 6.5 s; built and stamped on all 300 pages
  in 10.6 s; the scope (test, worker children and Chromium) peaked at 629 MB. So a pack fits a
  code body's 60 s with room to spare. The test is the ignored
  `pdf_stamp::a_300_page_pack_of_50_mb_is_built_and_stamped`; its doc comment has the command.

## PD4 — Archival format and seal

- [x] **PD4.1** The rest of the conformance table in §8, and `archival: true`. A permissively licensed
  sRGB profile, checked against `deny.toml`'s list.
- [x] **PD4.2** veraPDF as a test that runs where it is installed and skips with a message elsewhere:
  PDF/A-2a and PDF/UA-1 over minutes, a register table, nested lists, images and right-to-left text.
- [x] **PD4.3** The signing key: made at first use, sealed, in backup and restore. Settings page to see
  the certificate and upload another.
- [x] **PD4.4** `seal: true` (§10), and `content_sha256`. Tests: the signature verifies with OpenSSL; a
  changed byte breaks it; a sealed file is still valid PDF/A. By hand: Adobe Reader and one other.
- [x] **PD4.5** `pdf.inspect` also answers `sealed`, and whether the file has changed since.
- [x] **PD4.6** Tutorial part 1 updated: minutes approved, signed, archived and sealed.

## PD5 — Without code, and by post

- [x] **PD5.1** Built-in action `make_pdf`, v1's successor. Its source is an HTML template (`{{ }}`
  escaped, as in `send_email`) or an application and path. Settings: store and path, owner and role,
  page size, orientation, margins, stamp, archival, seal. It answers `{ file, pages, sha256 }` to the
  steps after it. An `Action::guide` that says when to use `pdf` in code instead.
- [x] **PD5.2** Tutorial part 4: a "Save as PDF" button in an application with no code, for people
  coming from v1.
- [x] **PD5.3** Tutorial part 5: AGM notices. One file per member with `ForEach`, and one combined
  file with a page break per letter. The address block at fixed millimetre positions for a windowed
  envelope. Test with 500 members.

## PD6 — Read uploads

- [x] **PD6.1** `hayro` in the worker. `rust-version` to 1.92. Record what it adds to the binary (the
  prototype's reader was 9.7 MB, lightly optimised).
  *Done:* `hayro` 0.10 (MIT/Apache, no unsafe code) in `sc-pdf`, whose own `rust-version` is now
  1.92; the workspace's stays at 1.85. Measured on `feldspar` built as the release profile
  builds (opt-level 0), before and after: 753.6 → 806.6 MB unstripped, **391.2 → 431.9 MB
  stripped, +40.7 MB**. That is four times the prototype's optimised 9.7 MB, as opt-level 0
  makes everything larger; it comes with `vello_cpu`, `skrifa`, the JPEG, JPEG 2000, JBIG2 and
  CCITT decoders, and about 490 KB of built-in fonts and CMaps. `unicode-normalization` and
  `unicode-bidi` were already in the tree.
- [x] **PD6.2** `pdf.text`: spaces between table cells, and right-to-left text in reading order. A
  scanned page answers empty text, so an application can tell.
  *Done:* `sc-pdf/src/read.rs`, over a glyph-collecting `hayro` device; the rules are in
  TECHNICAL_DESIGN §14.14, **Reading uploads**. Checked against Chromium's own output
  (`sc-server/tests/pdf_read.rs`), which found two things lopdf fixtures did not: cells as wide
  as their text are 0.125 em apart (the word gap is 0.1 em, as poppler's), and Arabic comes back
  as presentation forms, now decomposed. Turned pages and sideways content, fake bold, an OCR
  layer over a scan, and Word files and damaged bytes refused by name are tested in
  `sc-pdf/tests/read.rs`.
- [x] **PD6.3** `pdf.thumbnail`, to a PNG in a store.
  *Done:* drawn at the width asked (16–2000, default 300) on white, the page's seen shape, a till
  roll drawn narrower; `to` must be a `.png`. Refused on a viewer's host and in a transaction.
- [x] **PD6.4** Tutorial part 6: a trigger on upload that checks a paper, stores its page count and
  text for search, and makes a thumbnail.
  *Done:* docs/tutorial-pdf.md steps 24–26; `sc-server/tests/tutorial_pdf_library.rs` runs the
  tutorial's own trigger and search, read from the document, over SQLite.
