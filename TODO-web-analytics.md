# Saltcorn v2 — Visits & conversions: first-party analytics and ad conversions (milestones WA1–WA10)

**Status: WA1–WA7, WA9 and WA10 are done; WA8 is for later.**
WA1 (the core seams), WA2 (collection, identity and consent), WA3
(conversions recorded, attributed, queued, delivered through adapters, and retracted), WA4 (the Meta
adapter, with destination health), WA5 (the Google adapter), WA6 (reporting), WA7 (agents' instructions
and documentation), WA9 (A/B tests and Visits together) and WA10 (the marketing link) are implemented.

A bundled module for the commercial case: **paid ads drive visitors to an application, some of them
convert, and the conversion is reported back to the ad platform so it can optimise toward the ads
that convert** — without the Meta pixel or the Google tag on any page. Primary channels: Meta
(Facebook, Instagram, Audience Network), Google Search and Google Display (and Performance Max,
which uses the same conversions). Secondary: Microsoft Ads, TikTok, LinkedIn. Around that, ordinary
first-party analytics (page views, visitors, sessions, sources, devices, events) for every
application of the instance, Astro, React, Vue or Saltcorn UI.

It is a facility shipped to many instances: some serve mostly EU/UK visitors, some none. Everything
that depends on the law is a setting, decided **per visitor by region** (WA2.3), not per instance.

Order of work: WA1–WA5, **WA9**, WA6, WA7, **WA10**. (WA9 and WA10 were added later; the numbers of the
others were kept because code comments cite them.) WA8 is later work.

Legend: `[ ]` todo · `[~]` in progress · `[x]` done.

---

## The shape

- **The module**, `plugins/visits` (`@feldspar/visits`, card title "Visits & conversions"). The name
  and every path it serves are deliberately neutral: blocking lists match `analytics`, `collect`,
  `track` and the like in URLs. Its tables are `vc_*`.
- **Collection.** An admin switches the module's page script on per application; the server adds it
  to every HTML page that application serves (WA1). The script sends page views, SPA navigations,
  engagement and events to the module's webhook, and carries the ad click identifiers it finds on
  the landing URL.
- **Identity.** All applications of an instance are **one property**. The recommended setup for
  ads is the **shared visitor cookie** on the base domain (WA1.8), so a visitor who lands on an Astro
  page from an ad and buys in a React application days later is one visitor, and the ad click is
  still known when they convert. Cookieless counting remains for visitors who have not consented and
  for instances that only want analytics.
- **Conversions are recorded on the server.** Most conversions are rows the application writes (an
  order, a lead, a sign-up, a booking), not payments. A module action, **Record conversion**, run by
  an ordinary trigger on that table, records one; it knows the visitor because the write's request
  carried the visitor cookie (WA1.10), or from a field on the row, or from the user. Payments are one
  such table (WA3.6). A browser `track()` call is the fallback for conversions that write no row.
- **Delivery.** Conversions go into an outbox; a service delivers each to each configured destination
  — Google's Data Manager API, Meta Conversions API, later the secondary channels — with retries, deduplication,
  the consent signals each platform requires, and the deadline each platform imposes. Delivery status
  and match quality are reported.
- **Reporting** in the Analytics UI: traffic, and conversions and revenue by campaign, ad set and
  ad, by first and last source, with delivery health and consent rates.

## Decisions this plan makes (please confirm or overrule)

1. **One property per instance**, no property setting. Visitor ids and sessions span every
   application; a referrer on any of the instance's hosts is internal.
2. **Identity follows consent, by region.** A visitor in a region whose regime allows it (or who has
   consented) is identified by the visitor cookie; otherwise by a daily-salted hash (cookieless,
   approximate, never linked across days), or not counted at all, by setting. The `extended`
   fingerprinting option stays, for the cookieless case only.
3. **Consent regimes are settings, chosen per visitor by region** (WA2.3): `opt_in` (EU/EEA, UK,
   Switzerland by default: nothing beyond cookieless counting before a choice, separate `analytics`
   and `advertising` choices), `opt_out` (by default the US states with privacy laws: tracked and
   sent, with a "Your privacy choices" option and Global Privacy Control honoured as an opt-out), and
   `none` (everywhere else). Regions come from a CDN/proxy header or a GeoIP database when the server
   has one, else from the browser's time zone. An unknown region is treated as `opt_in` (a setting).
4. **Conversions are server-side first.** The browser path exists, but a purchase recorded from the
   order row cannot be blocked or forged.
5. **Google conversions go through the Data Manager API.** Google closed the Google Ads API's
   `UploadClickConversions` to new projects on 15 June 2026, and ended developer tokens on
   9 September 2026. A CSV import is no longer planned. Meta and Google are both primary; Meta is
   built first only because it is quicker and proves the outbox (WA4), then Google (WA5).
6. **The admin brings their own platform credentials**: a Meta dataset and its access token; a
   Google service account. There is no shared Saltcorn credential and no relay.
6a. **Conversion sending lives in this module**, not in the planned Meta ads and Google ads modules
   (ports of v1's `meta-marketing-api` and `google-ads`). Those read ad performance and create ads,
   which needs other, more powerful credentials: the Google Ads API's `adwords` scope has no
   read-only form and can spend money. The modules do not call each other or share credentials.
   They meet in reporting only, where spend is joined to conversions by ad ids (WA6.3).
6b. **A/B tests and Visits share data and settings, not code** (WA9). Astro still chooses and renders
   variants; Visits still owns consent, sources and conversions. The server carries what they share.
   Astro tests work as today on an instance without Visits.
6c. **Ads are managed from one central instance; each property keeps its own pages, A/B tests and
   visitor data** (WA10). They talk through a narrow link, never a database connection or an admin
   token. A property's own coding agent builds its landing pages. One instance may be both.
7. **Injection through a generic seam** (module page scripts), so existing projects need no change.
8. **Ingest runs in the module's webhook (JavaScript)**, benchmarked (WA2.12); a Rust path is a
   follow-up if needed.
9. **What is not possible without pixels, said plainly** in the docs: view-through attribution
   (mostly Google Display; partly recovered by Meta and Google from hashed email/phone), retargeting
   audiences built from visits, and click ids Safari strips (private browsing, links in Mail and
   Messages). In `opt_in` regions, the consent rate caps how many conversions can be attributed.

## Ground rules

- No migration. The module's tables are created by `sc-module::tables`; the new application
  attribute (`page_scripts`) is stored like `csp_sources`; new server settings like
  `shared_session_cookie`; the payments module's new field is a nullable column its table sync adds.
  An instance that switches nothing on serves exactly the bytes, and sets exactly the cookies, it did
  before.
- Both databases (Postgres and SQLite).
- Each milestone ends runnable, with tests; catalogs built in tests register their teardown.
- **No test calls a real ad platform.** Each destination's base URL is a setting the tests point at a
  fake server that checks the request shape; the admin's "Send a test conversion" uses the
  platforms' own test modes (Meta `test_event_code`, Google `validateOnly`).
- Platform API versions (Graph API `vNN`, Data Manager API `vN`) are pinned in one place per adapter,
  with the sunset date in a comment and in `OPERATIONS.md`, because both platforms retire versions on
  a schedule.
- `docs/TECHNICAL_DESIGN.md` gets a new §15.1i; `docs/tutorial-visits.md` is the tutorial.

---

# WA1 — Core seams (Rust, generic; nothing analytics-specific)

- [x] WA1.1 **Module page scripts.** A module may export
  `page_scripts: { name: { description, source, cookies? } }` (or a function of its configuration).
  `sc_module::page_scripts` reads and checks them (JavaScript source, size cap 32 KiB, name an
  identifier); problems are issues on the card. The manifest carries them; the set is installed on
  the catalog with the module set, like CSP suggestions. A bundled manifest's `page_scripts: [names]`
  is printed on the catalog card.
- [x] WA1.2 **Serving them** at `/_feldspar/s/<module segment>/<name>.<hash>.js` on every host,
  `Cache-Control: immutable`, from memory (no worker call). A stale hash is a 404. Same-origin, so
  `script-src 'self'` already allows it.
- [x] WA1.3 **The application switch.** Application attribute `page_scripts: ["<module>:<name>"]`,
  validated on save against the loaded set (an uninstalled module's key adds nothing). Admin UI: a
  "Page scripts" group on the Security tab beside CSP suggestions.
- [x] WA1.4 **Injection.** Every `text/html` answer from an application's framework — an SPA's
  `index.html` and fallback, Astro rendered, prerendered and refreshable pages, 404/500 pages,
  Saltcorn UI pages — gets `<script defer src="…">` per enabled script before `</head>` (or at the
  start of `<body>`). Done once, in the router after the framework answers. The tag carries, as data
  attributes, the values of the cookies the script declared (WA1.7a) and the visitor's country and
  region when the server knows them (WA1.9). ETags are suffixed with a hash of the enabled set; the
  render cache stores the page before injection; a page whose tag carries per-visitor values is
  `private`. Fragments and non-HTML answers are untouched. *(Done; the country and region are
  `data-country`/`data-region` since WA1.9.)*
- [x] WA1.5 **What a webhook knows about its request**: `req.app` (`{ name, id, url }` of the
  application whose host it came to, or `null` on the admin host), `req.ip` (resolved through
  `trusted_proxies`), `req.hosts` (every host the instance serves), and `req.country`/`req.region`
  (WA1.9).
- [x] WA1.6 **Framework-neutral calls in the generated runtime.** Every code framework's runtime gets
  `events.ts`: `track(name, props?)`, `consent({ analytics?, advertising? })` and `openConsent()`,
  each dispatching a `feldspar:*` `CustomEvent` on `window`. They do nothing unless a page script
  listens, and name no module. Astro's `feldspar:components` re-exports them. `AGENTS.md`/`SKILL.md`
  describe them.
- [x] WA1.7 **The visitor cookie for a webhook that asks.** A webhook declaring `visitor: true` gets
  `req.visitor` (the router's visitor id, with WA1.8's scope) or `null`, and may answer
  `visitor: "keep"` (mint and set if absent) or `"forget"` (expire, in both scopes). Server-set and
  `HttpOnly`: Safari deletes script-written storage after 7 days without a visit.
  *(Done: `sc-server/src/visitor.rs`; a webhook that did not declare it is told `null`.)*
- [x] WA1.7a **A module's own cookies.** A webhook may declare `cookies: [names]`, each starting with
  the module's prefix (`vc_`); it reads only those (`req.cookies`) and may answer
  `cookies: { name: { value, max_age } | null }`. The router sets them `HttpOnly`, `SameSite=Lax`,
  `Secure` on HTTPS, host-only or on the base domain when `shared_visitor_cookie` is on; an
  undeclared name is dropped. *(Done. "The module's prefix" is its URL segment and `_`
  (`visits_`), or the prefix up to the first `_` of a table it declares (`vc_`); another name is
  an issue on the card. `sc_module::check_webhook_cookies`.)*
- [x] WA1.8 **A shared visitor cookie** (`shared_visitor_cookie`, Settings → Authentication, off by
  default): the visitor id in `sc_visitor_shared` with `Domain=<base domain>` (as the shared session
  cookie decides it), otherwise as `sc_visitor`. A host under no base domain keeps the host-only
  cookie. A different name, because a host-only and a domain cookie of one name are both sent, in no
  reliable order. Reading prefers the shared cookie; a request with only a host-only id **adopts** it
  (so a running A/B test keeps its arm). The same id is `request.visitor` for Astro, so A/B
  assignments become consistent across applications (a visitor with different ids on two
  applications may change arm once; the help says so). Off: the shared cookie is ignored and expired
  on the next response that sets a visitor cookie. A framework or module `Set-Cookie` for an `sc_*`
  name is dropped (checked, added if not already so). *(Done. It was not dropped before; it is
  now, for frameworks and webhooks. Adoption happens when a response keeps the visitor, so a page
  that never uses the id sets no new cookie.)*
- [x] WA1.9 **The visitor's country and region**, a server setting `visitor_location`: `none`
  (default), `header` (named headers from a trusted proxy or CDN, e.g. Cloudflare's `CF-IPCountry`
  and region header, CloudFront's `CloudFront-Viewer-Country`/`-Country-Region`; honoured only from
  a `trusted_proxies` address), or `geoip` (an MMDB file the admin provides — GeoLite2 or DB-IP
  Lite, Country or City — read with the `maxminddb` crate and reloaded when the file changes; nothing
  is downloaded). ISO 3166-1 country and ISO 3166-2 region. Exposed as `req.country`/`req.region`
  to webhooks, `request.country`/`request.region` to Astro pages, and on the page-script tag.
  *(Done: Settings → Visitors, `sc_config::visitors`, `sc-server/src/location.rs`. The header
  names are settings, defaulting to Cloudflare's; a bare subdivision gets its country prefixed.
  The file is checked on save and read again when its modification time changes.)*
- [x] WA1.10 **The visitor of a write.** The visitor id of the request that caused a write travels
  with it, like `app` and `session` already do: an action's argument gets `visitor` (null when the
  write had no browser request — a webhook, a schedule, a service), and a field default may use the
  new expression function `visitor()`, so a table can keep it on the row (an `orders.visitor` field
  with default `=visitor()`) for a conversion recorded later. *(Done: `Origin`/`Principal`/
  `Event`/a stored run carry `visitor`; a module action's argument has it. A code body's bindings
  do not, because a new free name could collide with a body's own `const visitor`. `visitor()`
  is a hoisted built-in, `null` wherever nothing binds it.)*
- [x] WA1.11 Tests: page scripts (tag present on a React, an Astro rendered and prerendered, and a
  Saltcorn UI page; served with the right type and caching; absent when off and after uninstall;
  ETags differ); webhook `app`/`ip`/`hosts`/`country`/`region`/`visitor`/`cookies` with and without
  a trusted proxy; the shared cookie (one id across two applications under a base domain, adoption,
  a custom domain host-only, off ignores and expires, `sc_*` `Set-Cookie` dropped); location from a
  header (ignored from an untrusted address) and from a test MMDB; `visitor` on an action's argument
  for a REST insert carrying the cookie, null for a scheduled run; a `=visitor()` default.
  *(Done: `sc-server/tests/module_seams.rs` (the React-shaped SPA, a server-rendered site's
  rendered, prerendered and 404 pages, a Saltcorn UI page; webhooks, cookies, sharing, location,
  the write's visitor), `app_server_render.rs` (Astro's `request.country`, sharing on an A/B
  page, a forged `sc_*` cookie), unit tests in `visitor.rs`, `location.rs`, `sc_config::visitors`,
  `sc-module` webhooks and `sc-expr`. The test MMDB is written by the test itself. A custom-domain
  host is covered by a unit test only.)*

# WA2 — Collection, identity and consent

- [x] WA2.1 `plugins/visits`: `feldspar-module.json` (supplies, tables, webhooks, services, page
  scripts, actions, and the network hosts it needs — `graph.facebook.com`,
  `googleads.googleapis.com`, `oauth2.googleapis.com`, later the secondary channels' — requested by
  name, never `*`), `package.json` (no dependencies), `index.js`. *(Done. The manifest has the
  tables and the hosts. The webhook, page scripts, service and actions go into it with the items
  that build them, so the card never lists what is not there. `plugins/README.md` has its row.)*
- [x] WA2.2 **Tables** (admin-readable only):
  - `vc_visitors(visitor, first_seen, last_seen, first_source (JSON: referrer, utm, click ids),
    fbp, user → users)`, unique `visitor`: one row per cookie-identified visitor, for first-touch
    attribution and the Meta browser id. `fbp` is generated in Meta's format (`fb.1.<ms>.<random>`)
    when the visitor is first seen with advertising allowed.
  - `vc_clicks(visitor, platform, click_id, kind, landing_path, created_at)`: ad click ids
    (`gclid`, `gbraid`, `wbraid`, `fbclid` with the `fbc` built from it, `msclkid`, `ttclid`,
    `li_fat_id`), kept only with advertising allowed, deleted after 90 days (Google's longest
    click window).
  - `vc_pageviews(site, visitor, identity, session, page_id, path, title, referrer_host,
    referrer_path, utm_source, utm_medium, utm_campaign, utm_term, utm_content, utm_id, params (JSON:
    the extra parameters the settings name), click_platform, country, region, regime, browser, os,
    device, screen_width, entry, engaged_ms, scroll_pct, created_at)`, unique `page_id`.
  - `vc_events(site, visitor, session, pageview, name, props (JSON), value, currency, path,
    created_at)`.
  - `vc_consents(visitor, analytics, advertising, regime, created_at)`: the record of each choice
    (what was asked, what was answered), kept for the consent period.
  - `vc_salts(day, salt)`; a row with no `day` holds the permanent key cookie ids are hashed with.
  - WA3 adds the conversion tables.

  *(Done: `tables.js`; the click ids and Meta's `fbc`/`fbp` are in `clicks.js`. Four changes
  from the list above:*
  - *`vc_visitors.user` is `user_id`, since `user` is reserved in SQL;*
  - *`vc_clicks` has `fbc` and is unique on `(visitor, kind, click_id)`;*
  - *`vc_events.pageview` is the page view's `page_id`, not a reference: the module's tables
    reference nothing of each other, so retention can delete in any order;*
  - *the hashing key is `vc_salts` day `key`, with `day` required and unique.)*
- [x] WA2.3 **Regions and regimes.** Settings: a list of rules `region → regime`, matched by
  ISO 3166-2 region, then country, then `*`. Defaults: the EEA countries, `GB`, `CH` → `opt_in`; the
  US states with comprehensive privacy laws (`US-CA`, `US-CO`, `US-CT`, `US-VA`, `US-UT`, `US-TX`,
  `US-OR`, …, kept in one list in the module and in the docs) → `opt_out`; `*` → `none`; unknown
  region → `opt_in` (a setting). The visitor's region is the server's (WA1.9) when it has one, else
  the country of the browser's time zone (sent by the script; coarse: `America/Los_Angeles` is
  several states, and the docs say so). An admin can make the whole instance one regime with a
  single `*` rule. *(Done: `regions.js`.*
  - *The rules are one textarea setting, `codes = regime` per line, with the groups `@eu`, `@eea`
    and `@us_privacy_states`. A later line wins.*
  - *An unreadable line is left out and is an issue on the card, through `onLoad`.*
  - *A known country whose region is unknown, when the rules split that country by region, gets
    the strictest regime among them (US by time zone → `opt_out`).*
  - *The time-zone map is `timezones.js`, generated from tzdata by `scripts/timezones.mjs`.*
  - *Tests: `plugins/visits/test/` and `crates/sc-module/tests/bundled_visits.rs` (loads on a
    worker; tables on Postgres and SQLite).)*
- [x] WA2.4 **What each regime does:**
  - `opt_in`: before a choice, counting follows `before_consent` (`cookieless` default, or `none`);
    no cookie, no click id stored, nothing sent to a platform. The banner offers **Analytics** and
    **Advertising** separately, with Accept all / Reject all equally prominent. Analytics consent
    allows the visitor cookie; advertising consent allows storing click ids, `fbp`, and sending
    conversions, with the consent signals Google requires.
  - `opt_out`: counted and identified by cookie from the first page; click ids stored and
    conversions sent. A "Your privacy choices" link (the banner in a small form, WA2.10) and Global
    Privacy Control both opt the visitor out of **advertising** (no further sends; Meta's Limited Data
    Use flag on anything already queued); analytics continues.
  - `none`: counted, identified by cookie, click ids stored, conversions sent; no banner.
  - A setting per regime decides whether Do Not Track is honoured.

  *(Done: `consent.js`.*
  - *Advertising consent alone also allows the visitor cookie, since a click id is kept for the
    visitor who clicked.*
  - *GPC in `opt_out` is recorded once as a `gpc` choice and kept in `vc_consent` (`a1d0`).*
  - *Honoured DNT is a refusal of both until a choice; in `opt_in` it also stops cookieless
    counting.*
  - *A choice made through `consent()` holds in every regime, `none` included.*
  - *Settings: `before_consent`, `consent_days` (182) and `dnt_<regime>` (off).)*
- [x] WA2.5 **The `collect` webhook** at a short neutral path (`/_feldspar/hooks/visits/e`), `POST`,
  body `text/plain` JSON (no preflight for `sendBeacon`), `visitor: true`, cookies `vc_consent`.
  Refuses (always answering `204`): no `req.app`, an `Origin` not the application's host, a body over
  4 KiB, an application without the script switched on, a crawler user agent (shared list with the
  Astro module), excluded paths and IPs. Kinds: `pageview`, `leave`, `event`, `consent`. Decides the
  regime, the identity and what may be stored for each beacon, from the region and `vc_consent`.
  *(Done: `collect.js`, `identity.js`, `crawlers.js`, `exclusions.js`.*
  - *Two additions to the webhook seam: `req.newVisitor`, the id a `keep` answer sets, picked
    before the call so the first page view is stored under it; and `req.app.scripts`, the
    module's page scripts the application has on (the script is named `v`).*
  - *The `Origin` check compares host and port. Requests with no user agent are refused too.*
  - *An accepted `pageview` or `consent` answers `200` with
    `{ session, regime, banner, consent, advertising }` for the script. `leave` and `event`
    answer `204`.*
  - *A `consent` beacon carries the landing URL and referrer the script held, which become the
    first source, and the click ids if advertising was accepted.*
  - *Settings: `exclude_paths`, `exclude_ips` (CIDR) and `fingerprinting`.*
  - *Tests: `plugins/visits/test/collect.test.mjs` and `crates/sc-server/tests/visits_module.rs`
    (Postgres and SQLite).)*
- [x] WA2.6 **Sessions and sources.** Session, in order: the id the script holds in memory for the
  page; the id carried by a cross-domain link (`?_vs=`, for hosts the cookie does not reach); the
  visitor's last page view on any application within the timeout (30 min); cookieless only, the
  previous day's hash within 30 minutes of the salt rotating; else a new session, `entry`. A
  referrer on one of `req.hosts` is internal. A session's source is its entry page view's: `utm_*`
  when present; else a click id decides it (`gclid`/`gbraid`/`wbraid` → `google` / `cpc`, `msclkid`
  → `bing` / `cpc`, `ttclid` → `tiktok` / `paid`, `li_fat_id` → `linkedin` / `paid`; `fbclid` →
  `facebook` with the medium unknown, since Meta adds it to organic links too); else the referrer.
  A visitor's first source is kept on `vc_visitors`.
  *(Done: `sessions.js`, `sources.js`.*
  - *An id from the script or from `_vs` counts only while its session had a page view within
    the timeout.*
  - *Referrers: search engines are `organic`, social networks `social`, anything else
    `referral`.*
  - *Settings: `session_minutes` and `keep_params` (ValueTrack and Meta parameters by default).*
  - *The first source keeps each click's platform and kind, not its id.*
  - *A page view sent twice is stored once.)*
- [x] WA2.7 **User agent parsing** to browser / OS / device class, preferring the low-entropy client
  hints, with tests over real requests. *(Done: `useragent.js`.*
  - *Names only, never versions.*
  - *In-app browsers (Facebook, Instagram, TikTok) are named from the user agent string, since
    their hints say Chrome.*
  - *An iPad in desktop mode counts as macOS on a desktop.*
  - *Tested over 20 browsers' real headers.)*
- [x] WA2.8 **The page script** (under ~4 KiB minified): page views on load and on SPA navigation;
  `leave` with engaged time and scroll depth; `feldspar:track` events; outbound links and downloads
  (setting); the landing URL's click ids and campaign parameters, held in memory until the beacon
  says they may be stored; the `_vs` link parameter added and removed; nothing under
  `navigator.webdriver` or on `localhost`. *(Done: `pagescript.js`, the page script `v`.*
  - *Size: 3.9 KB through esbuild. It is served unminified, 5.2 KB (2.1 KB gzipped): a function's
    text with comments and indentation removed, so the Node tests run the very code served.*
  - *`_vs` is added when a link to one of the instance's other hosts is clicked. The webhook names
    those hosts only to a visitor who may be identified.*
  - *Each answer is kept in `window.__feldsparVisits` and announced as `feldspar:visits`, for the
    banner.*
  - *Events sent before the script started are read from `__feldsparEvents`.)*
- [x] WA2.9 **The service**: salts (tomorrow's ahead of midnight UTC; older than two days deleted),
  retention of page views and events (default 400 days), click ids (90 days), consent records (the
  consent period plus a year), in batches. *(Done: `retention.js`, the service `retention`.*
  - *It runs at start and hourly, and makes today's and tomorrow's salts every time.*
  - *Batches of 500, at most 100 per table per sweep.*
  - *`retention_days` and `click_days` (at most 90) are settings.)*
- [x] WA2.10 **The consent banner**, the module's second page script (`consent`), switched on per
  application. It shows for `opt_in` visitors without a stored choice (two categories), and as a
  small "Your privacy choices" link or button for `opt_out` visitors; for `none` it renders nothing.
  Reopened by `data-feldspar-consent` elements and `openConsent()`. The choice is `vc_consent`, set
  by the webhook (WA1.7a), on the base domain with the shared cookie, kept 6 months (setting), and
  recorded in `vc_consents`. Drawn in a shadow root with constructed stylesheets (no CSP change);
  position, colours and texts per locale are settings, with English defaults. A site with its own
  consent manager leaves it off and calls `consent()`. *(Done: `banner.js`.*
  - *It needs `v` switched on too: `v` learns the regime and carries the choice.*
  - *Texts are `<language>.<key> = text` lines, chosen by the page's `lang`.*
  - *Colours are checked, so a setting cannot escape the stylesheet.*
  - *Neither script declares a cookie, so pages stay cacheable.*
  - *Without constructed stylesheets (Safari before 16.4) there is no banner.)*
- [x] WA2.11 **Module settings**: the regions and regimes (WA2.3–2.4), `before_consent`,
  `fingerprinting` (`basic` | `extended`, cookieless only), session timeout, retention periods,
  extra URL parameters to keep (e.g. `campaignid`, `adgroupid`, `adset_id`), excluded paths and IPs,
  outbound links and downloads. The card warns when the shared visitor cookie is off and more than
  one application has the script on, and when no location source is configured (time zone only).
  *(Done. The form has five steps: Regions, Consent, Collection, Retention, Banner.*
  - *The warnings needed a generic seam: a page script may declare
    `needs: ["shared_visitor_cookie", "visitor_location"]`, and
    `ModuleServices::page_script_warnings` appends what is missing to the card's `issues`.*
  - *The card's `page_scripts` entries gain `needs`; the admin clients were regenerated.)*
- [x] WA2.12 Tests: page views from a React and an Astro app, with sessions, sources and first
  source; for each regime, what is stored and set before and after each choice (an `opt_in` visitor
  stores no click id before advertising consent and stores it after; an `opt_out` visitor with GPC
  stores none); region from a header, an MMDB and the time zone, and the unknown-region default;
  **an ad click with `utm_*` and `gclid` landing on an Astro page, then a sign-up in a React app under
  the same base domain, is one visitor and one session whose source is the campaign**; a
  custom-domain application joined by `_vs`; the banner's choices and cookies; benchmark of sustained
  page views per second through one worker on Postgres and SQLite, recorded in §15.1i.
  *(Done: `crates/sc-server/tests/visits_module.rs` (journeys on both databases) and
  `plugins/visits/test/` (81 Node tests: the page script and the banner on a fake page answered by
  the real webhook).*
  - *Two substitutions:*
    - *The two applications are static `code` bundles, not a built React and Astro app. Beacons do
      not depend on the framework, and WA1.11 tests the tag on each.*
    - *Custom domains are not routable in this build, so "a host the cookie does not reach" is a
      second subdomain with the shared cookie off.*
  - *Benchmark (debug build, 16 in flight, one worker): 322 page views/s on Postgres and 369/s on
    SQLite.)*

# WA3 — Conversions

- [x] WA3.1 **Tables:**
  - `vc_conversions(name, value, currency, order_ref, visitor, session, user → users, site,
    source (JSON: the attributed click ids, utm, first source), consent (JSON: regime, analytics,
    advertising), ip, user_agent, hashed (JSON: email, phone, external id — SHA-256, normalised per
    platform), created_at)`, unique `(name, order_ref)`. `ip`, `user_agent` and `hashed` are the
    only raw-ish matching data the module keeps; they are cleared once every destination has
    delivered or given up.
  - `vc_deliveries(conversion → vc_conversions, destination, status (pending | sent | failed |
    skipped), attempts, next_attempt, last_error, response (JSON, e.g. Meta's match quality),
    sent_at)`, unique `(conversion, destination)`.
  - `vc_destinations(name, platform, enabled, settings (JSON), credentials (secrets), base_url)`,
    and `vc_mappings(event, destination, platform_event, send_value)`: which of our conversion names
    goes where, as what (`purchase` → Meta `Purchase`, Google conversion action N).

  *(Done: `tables.js`. Four changes from the list above:*
  - *`user` is `user_id`, as on `vc_visitors`.*
  - *`vc_conversions` has `via` (`server` | `browser`). The plan's "marked `source: browser`"
    would have clashed with the attribution field `source`.*
  - *`vc_mappings.destination` and `vc_deliveries.destination` refer to `vc_destinations`.
    `vc_deliveries` has `created_at`.*
  - *`vc_visitors` gains `last_ip` and `last_user_agent` (see WA3.2).)*
- [x] WA3.2 **The Record conversion action** (a module action, used in a trigger on any table, and
  callable from code): `name`, `value`, `currency`, `order_ref`, and optional `email`, `phone`,
  `user`, `visitor` — each a value or a field of the triggering row. The visitor is, in order: the
  argument; the row's field named in the settings; the action argument's `visitor` (WA1.10); the
  user's most recently seen visitor (`vc_visitors.user`). It attributes the conversion to the
  visitor's last ad click within each platform's window and to the session's and the visitor's first
  source, records the consent state, copies the request's IP and user agent when there is one (else
  the visitor's last page view's, which then must be kept — the conversion path is the only reason
  it is), hashes `email`/`phone` (and, with a user, the user's email when none is given), and queues
  one delivery per mapped destination the consent allows. A repeated `order_ref` is ignored.
  *(Done: `record_conversion`, in `actions.js` and `conversions.js`.*
  - *The name, value and currency may be a field or a value. The order, email, phone, user and
    visitor are fields only: a value typed into a trigger would be the same for every row. A
    payload wins over the settings, for code that has no row.*
  - *The row's visitor field is the setting `visitor_field` (default `visitor`).*
  - *Click windows: Meta 7 days, Google and Microsoft 90, TikTok 28, LinkedIn 90.*
  - *Consent without a request: the regime of the visitor's last page view (or the unknown
    region's), and their last `vc_consents` choice within the consent period. GPC is recorded
    there, so it counts.*
  - *A conversion is recorded whatever the consent, for reporting. Clicks, `fbp` and matching
    data are kept only with advertising allowed, and only while a delivery is pending.*
  - *A Google (or Microsoft) destination with no click id of its own is queued `skipped`, with
    the reason.*
  - *Hashing follows each platform's normalisation. A national phone number takes the
    `calling_code` setting. A user's id is hashed as Meta's `external_id`.*
  - ***The request's IP and user agent are not available.** An action's argument carries
    `visitor` but not the request's address. So the server path always uses the visitor's last
    page view's. That is `vc_visitors.last_ip`/`last_user_agent`, kept only with advertising
    allowed, and cleared by the retention service after the click period without a visit.
    Carrying them through `Origin`/`Event` like `visitor` is a possible follow-up.)*
- [x] WA3.3 **Linking visitors to users.** When the module sees a signed-in user and a visitor
  together — a Record conversion call, an action argument carrying both — it sets
  `vc_visitors.user`, so a conversion recorded later for that user (a trial that converts after 14
  days, a renewal) finds the click. *(Done: Record conversion links them when it has both.
  A second action, `link_visitor`, does it from any trigger on something a signed-in user does.
  A `Login` trigger would be the natural place, but no `Login` event is raised yet. Only a
  visitor with a `vc_visitors` row, one the module identifies, is linked.)*
- [x] WA3.4 **Browser conversions.** `track("purchase", { value, currency, order })` and any mapped
  event become conversions through the same code, marked `source: browser`; the docs recommend the
  server path for anything that writes a row. *(Done, in `collect.js`'s `event`.*
  - *The names, beside every mapped one, are the setting `browser_conversions` (default
    `purchase`).*
  - *The order is the `order`, `order_ref` or `order_id` property.*
  - *The consent is the page view's regime and the request's consent cookie. The address and
    user agent are the request's.*
  - *Tests: `plugins/visits/test/conversions.test.mjs`, and `conversions_on_postgres` and
    `conversions_on_sqlite` in `crates/sc-server/tests/visits_module.rs`.)*
- [x] WA3.5 **The delivery service**: claims pending deliveries, batches them per destination (Meta
  up to 1000 events per call, Google up to 2000 conversions), backs off on errors and rate limits,
  marks a delivery `failed` past the platform's deadline (Meta: event time older than 7 days; Google:
  click older than the conversion action's window, at most 90 days) with the reason, and clears the
  matching data once a conversion's deliveries are all final. Refunds and cancellations: a **Retract
  conversion** action (by `order_ref`) queues the platform's adjustment where one exists (WA5.5).
  *(Done: the service `delivery` in `delivery.js`, `retract_conversion` in `retract.js`.*
  - *Platforms plug in through `adapters.js`: `{ batch?, send, adjust? }`, answering each item
    `sent`, `failed` or `retry`. The registry is empty until WA4 and WA5. Until then deliveries
    wait an hour at a time ("this module cannot send to meta yet") and fail at the deadline.*
  - *Claiming is one conditional update (still pending, still due) that moves the next attempt
    a 10-minute lease ahead. Up to 4 × 1000 rows per sweep, so a Google batch can fill.*
  - *Back-off: 1 minute doubling to 6 hours; 20 attempts. A thrown `retryAfter` puts the whole
    destination off without counting an attempt. A retry that would land past the deadline
    fails at once.*
  - *Google's window is the destination's `click_window_days` setting when shorter. It stays a
    setting (WA5.2).*
  - *Retractions and restatements are deliveries of kind `retraction`/`restatement`. The unique
    key is now `(conversion, destination, kind)`. A partial refund is a restatement (a value);
    a pending conversion is then sent with `restated_value`. Meta has no adjustment, and its
    destinations are listed as `unadjustable`.)*
- [x] WA3.6 **The payments module.** Its checkout action stores the action argument's `visitor` on
  `pay_objects` (a new nullable `visitor` field), so a payment completed later by the provider's
  webhook still names the visitor. The tutorial's recipe, and a test: a trigger on `pay_objects`
  when a payment succeeds runs Record conversion with `value` from `amount` (minor units, divided by
  the currency's exponent, which the payments module already knows), `currency`, `order_ref` from
  `provider_ref`, `email` from `email`. A refund in the payments module runs Retract conversion.
  *(Done.*
  - *`pay_checkout` and `pay_charge_saved` keep `visitor` on the rows they write. A payment or
    subscription inherits it from its parent; it is never sent to the provider.*
  - *Modules cannot share code, so "divided by the currency's exponent" is a Record/Retract
    conversion setting, *The value is in cents*, with the visits module's own copy of ISO 4217's
    zero- and three-decimal currencies.*
  - *The recipe uses two Record conversion triggers on `pay_objects` (insert and update, *Only
    if* the payment succeeded; the order makes them one), and one Retract conversion trigger on
    the update to `refunded`. It is in `docs/tutorial-visits.md`, with a pointer from
    `tutorial-payments.md`.)*
- [x] WA3.7 **The pattern for any other table**, documented and tested: an `orders` (or `leads`,
  `signups`, `bookings`) table gets a `visitor` field with default `=visitor()`, and a trigger on
  insert (or on the update that makes it a conversion) runs Record conversion. *(Done:
  `docs/tutorial-visits.md` §5, the conversion part of WA7.3's tutorial; tested in
  `conversions_on_postgres`/`_sqlite`.)*
- [x] WA3.8 Tests: a REST insert into `orders` from a page that landed from a `gclid` and an
  `fbclid` records one conversion attributed to both clicks and queues one delivery per mapped
  destination; a repeated order is ignored; an `opt_in` visitor without advertising consent gets no
  deliveries; a conversion found through the user (WA3.3); the payments recipe end to end with the
  fake provider; matching data is cleared after delivery; retraction queues an adjustment.
  *(Done.*
  - *`conversions_on_postgres` and `conversions_on_sqlite` cover the REST insert, the repeat, the
    `opt_in` visitor, the user lookup, the running service and a retraction.*
  - *`a_paid_checkout_is_a_conversion_of_the_visitor_who_started_it` in `payments_module.rs`
    covers the payments recipe. It is Postgres only, like that file.*
  - *`plugins/visits/test/delivery.test.mjs` covers delivery, clearing and adjustments with fake
    adapters, since no platform adapter exists until WA4/WA5.*
  - *These tests found that `userIdOf` assumed integer user ids; `users.id` is a UUID. Fixed.)*

# WA4 — Meta Conversions API

Checked against Meta's documentation on 2 December 2026, except where marked *unchecked*.

- [x] WA4.1 **The destination**: dataset (pixel) id, an access token (secret) and an optional test
  event code. The token is generated in Events Manager (the dataset's Settings → Conversions API),
  or for a system user assigned to the dataset; neither needs app review or a permission request.
  The Graph API version is pinned (v27.0, introduced 4 November 2026). A dataset id is required, but
  no browser pixel is loaded. *Unchecked: whether the token expires.* An expired or revoked token
  shows as such on the destination. *(Done: `meta.js`.*
  - *The ids are in `settings` (`dataset_id`, `test_event_code`). The credentials are the token as
    it is, or JSON with `access_token`.*
  - *What only the admin can fix is written in the destination's new `problem` field. Its
    deliveries then wait an hour at a time, and no attempt is counted.*
  - *The version's end date is not published yet: Meta gives two years, so before November 2028.)*
- [x] WA4.2 **The event**, to `POST /v27.0/<dataset>/events`: `event_name` from the mapping,
  `event_time` (seconds), `event_id` = our conversion id, `action_source: website`, and
  `event_source_url` and `client_user_agent`, both required for website events. `user_data` is
  `client_ip_address`, `client_user_agent`, `fbc` and `fbp` unhashed; `em` and `ph` as SHA-256 of
  Meta's normalised form; `external_id` hashed (recommended). `fbc` is `fb.1.<click time in
  ms>.<fbclid>` when there is no `_fbc` cookie, keeping the click id's case. `custom_data` is
  `value`, `currency`, `order_id`. A conversion with no URL or user agent is not sent, with the
  reason. For `opt_out` visitors who opted out after it was queued (WA2.4),
  `data_processing_options: ["LDU"]` with country and state both 0 (Meta locates the visitor by IP)
  or both given. *(Done.*
  - *The page address needed two new fields: `vc_visitors.last_url` and `vc_conversions.url`. Both
    are stored without URL parameters, and cleared as the address and user agent are.*
  - *LDU applies to `opt_out` visitors. An `opt_in` or `none` visitor who refuses before sending is
    not sent at all (`skipped`).)*
- [x] WA4.3 **Batches**: up to 1000 events. One event older than 7 days makes Meta reject the whole
  request, so those are failed before sending (WA3.5 does). For any other invalid event Meta
  rejects the request but keeps the valid events that have an `event_id`. A rejected batch is
  therefore resent in halves until the bad event is found; `event_id` makes resending safe. *(Done. At most 60 calls per
  batch; what is left is retried. If a later call fails, what was already sent stays sent.)*
- [x] WA4.4 **Funnel events.** Optional mappings from page views and events to Meta's standard
  events (`PageView`, `ViewContent`, `AddToCart`, `InitiateCheckout`, `Lead`, …) by path pattern or
  event name, sent through the same outbox with the same consent rules, so a campaign can optimise on
  them while conversions are few (the learning phase is said to need ~50 a week per ad set;
  *unchecked*).
  *(Done.*
  - *`vc_mappings.applies_to` is `conversion` (or empty), `event` or `page`. For `page`, the mapping's
    `event` is a path pattern.*
  - *Each is a `vc_conversions` row with a `kind`, so **reports must leave out rows with a `kind`**
    (WA6). Deleted after 30 days.*
  - *Only Meta takes them. They need an identified visitor with advertising allowed.)*
- [x] WA4.5 **Health**: each delivery keeps Meta's response; the destination page shows events sent,
  failures with Meta's message, and the share of events carrying `fbc`, `fbp`, IP/UA and hashed
  email — the inputs to Meta's Event Match Quality — with a sentence on improving each. Meta's
  documentation describes no retraction, so a refund is not reported to it. *(Done: `health.js`, written on the
  destination's `health` field, and `page.js`, the page `/_feldspar/routes/visits/destinations`
  linked from the module's card. A test conversion is sent by ticking `send_test` on the
  destination; its result is in `test_result`.)*
- [x] WA4.6 Tests against a fake Graph endpoint: request shape, hashing and normalisation, batching
  and halving, `event_id`, LDU, retry on 5xx and rate limits, the 7-day deadline, a missing user
  agent, a test conversion with `test_event_code` (top level of the body, never in production). *(Done:
  `plugins/visits/test/meta.test.mjs`, and `meta_takes_a_conversion` in `visits_module.rs` on both
  databases. They also led to two fixes in WA3: a sweep with over 1000 due deliveries read more rows
  than a call may, and failed; and matching data was stored after its delivery was queued.)*

# WA5 — Google Data Manager API

Checked against Google's documentation on 2 December 2026, except where marked *unchecked*.

- [x] WA5.1 **The destination**: the Google Ads customer id; for an account reached through a manager
  account, the manager's id (`loginAccount`); and a **service account** key (secret). A service
  account needs no Google sign-in, app verification or refresh token; the module signs its own token
  request, scope `https://www.googleapis.com/auth/datamanager`. No developer token is mentioned in
  the API's documentation. The destination page is a short **setup checklist**: a Google Cloud
  project with the Data Manager API enabled; a service account and key; the service account added to
  the Google Ads account as a user with Standard or Admin access (read-only fails); a conversion
  action. The manifest's `googleads.googleapis.com` becomes `datamanager.googleapis.com`. *(Done: `google.js`, and the steps on
  the destinations page. An instance installed earlier must allow the new host on the card; until then
  that is the destination's `problem`.)*
- [x] WA5.2 **The conversion action** must be of kind "Website (Import from clicks)"
  (`UPLOAD_CLICKS`). Its id is pasted into the mapping, with the tutorial showing where Google Ads
  displays it. Listing or creating actions would need the Google Ads API, which this module does not
  use. `click_window_days` stays a setting, to match the action's own window. *(Done. Each action is its own
  request.)*
- [x] WA5.3 **Sending**, to `POST https://datamanager.googleapis.com/v1/events:ingest`: up to 2000
  events, `encoding: HEX`, the destination (`operatingAccount`, `loginAccount`,
  `productDestinationId`). Each event: `transactionId` (the order, else our conversion id),
  `eventTimestamp`, `eventSource: WEB`, one of `adIdentifiers.gclid`/`gbraid`/`wbraid`,
  `conversionValue`, `currency`, `userData.userIdentifiers` (hashed email and phone), and `consent`
  (`adUserData`, `adPersonalization`) from the visitor's regime and choice. Google's email hash also
  drops a Gmail address's `+suffix`, which WA3's `googleEmail` does not do yet: fix it. The first
  version still needs a click id, as WA3 has it. One invalid event rejects the whole request, so the
  event Google names is failed and the rest resent. *(Done. If Google names no event, the request is halved. A
  conversion with no order is sent as `vc-<id>`, so it cannot equal another's order.)*
- [x] WA5.4 **Results come later.** Google's answer to a request is only a `requestId`; processing
  takes from 30 minutes to 24 hours. So:
  - an adapter may answer `accepted` with a request id, and has `check(call)`;
  - `vc_deliveries` gains the status `accepted` and nullable fields for the request id, the event's
    index in the request, and the next check;
  - the service checks 30 minutes after sending, then backs off up to an hour, for 24 hours. Each
    delivery becomes `sent` or `failed` with Google's reason, per event. With no result by then it
    becomes `sent`, marked unconfirmed;
  - matching data (IP, hashed email, …) is kept until the result is known, at most those 24 hours;
  - a retraction or restatement waits until the original is confirmed, because an adjustment that
    matches no conversion is counted as a new one. *(Done: `checkAccepted` in `delivery.js`. Google names
    failed events by their place in the request.)*
- [x] WA5.5 **Adjustments**: the event sent again with the same `transactionId`, the same conversion
  action, an identifier (the kept click id) and the new value. **Google's documentation describes
  no cancellation**, only changing the value. So a retraction sends the value 0, which leaves the
  conversion in Google's count; the docs and the destination page say so. Whether 0 is accepted must
  be tried on a real account first. A conversion sent unconfirmed is not adjusted. *(Done, **except that 0 has not been tried on
  a real account**. Nothing is adjusted after the visitor refuses advertising.)*
- [x] WA5.6 **Health**: sent, waiting for a result, failed with Google's reason, and the share with a
  click id and with user identifiers; Google's own diagnostics are linked, not copied. Quotas: 300
  requests a minute and 100,000 a day per Cloud project; a 429 waits (`retryAfter`). *(Done.)*
- [x] WA5.7 Tests against a fake endpoint: the signed token request, request shape, the three click id
  kinds, consent, hashing, a rejected batch, `accepted` to `sent`/`failed`/no result, clearing only
  after the result, an adjustment waiting for confirmation, 429, `validateOnly` for a test conversion. *(Done:
  `plugins/visits/test/google.test.mjs`, and `google_takes_a_conversion` in `visits_module.rs` on both
  databases.)*

*Unchecked: the oldest click Google accepts (WA3 assumes 90 days), whether hashed identifiers need the
account's customer data terms accepted, and that a service account can be added as a Google Ads user
in every account. If not, or if an organisation forbids key files, signing in with Google (WA8) is
needed.*

# WA6 — Reporting

- [x] WA6.1 `sc_analytics::visits` (beside `ab`): datasets and two dashboards, **Traffic** and
  **Conversions**, made once and found by name afterwards. The application is a cross-filter. *(Done.)*
- [x] WA6.2 Traffic: visitors, page views, sessions, bounce rate, engaged time; over time; pages,
  entry pages, referrers, campaigns, countries, devices, events; live visitors (the `table_changes`
  stream of `vc_pageviews`). *(Done: the stream `visits_live`.)*
- [x] WA6.3 Conversions: count, revenue, conversion rate; by platform, campaign, ad set / ad group
  and ad (from `utm_*`, `utm_id` and the kept URL parameters), by **last click** and by **first
  source**; journeys across applications; a funnel over chosen steps. The ad ids (campaign, ad set
  or ad group, ad) are their own columns, so spend from the ads modules can be joined for cost per
  conversion and return on ad spend. *(Done. The funnel's steps are
  formulas of the dataset *Visits: funnel*.)*
- [x] WA6.4 Delivery and consent: deliveries by destination and status, match-input coverage
  (WA4.5, WA5.6), consent rates by regime and category, and the share of conversions that could not
  be attributed because advertising was not consented to. *(Done.)*
- [x] WA6.4a A/B tests (WA9): conversions and revenue by experiment and variant, split by platform,
  campaign and ad. The existing A/B dashboards stay as they are. *(Done as a third dashboard, joined by
  visitor id.)*
- [x] WA6.5 Each application's page links to both dashboards, filtered to it. Tests over a fixture
  spanning two applications and two platforms. *(Done.)*

# WA7 — Integration and documentation

- WA7.1 *(Moved to WA9.4; done there.)*
- [x] WA7.2 Scaffolds and builder prompts for `react`, `vue` and `astro` mention `track()`,
  `consent()`, and the `visitor` field + Record conversion pattern, so the coding agent wires a new
  application's conversions the server-side way. *(Done: also `SKILL.md`, which every build rewrites.
  `AGENTS.md` is written once, so existing projects keep theirs. A page's own insert was checked to
  fill in `visitor()`.)*
- [x] WA7.3 `docs/TECHNICAL_DESIGN.md` §15.1i; `docs/tutorial-visits.md`: install; switch on; the
  shared cookie and a location source; tagging Meta ads (URL parameters:
  `utm_source=facebook&utm_medium=paid&utm_campaign={{campaign.name}}&utm_id={{campaign.id}}&utm_term={{adset.id}}&utm_content={{ad.id}}`)
  and Google ads (auto-tagging on, final URL suffix
  `utm_source=google&utm_medium=cpc&utm_id={campaignid}&utm_content={creative}&utm_term={adgroupid}`), so the ids match the ads modules;
  connecting Meta and Google; a landing page and a shop as one journey; an `orders` conversion and a
  payments conversion; reading the dashboards; regions, regimes and the banner, and what each stores;
  what cannot be measured without pixels. `docs/OPERATIONS.md`: `trusted_proxies`, location sources,
  API version upgrades. *(Done. §15.1i also gained the conversions part (WA3), which it lacked.)*
- [x] WA7.4 `bundled_catalog.rs` covers the new manifest. *(Done.)*

# WA9 — A/B tests and Visits together (before WA6)

Both already store the same visitor id (`astro_exposures.visitor`, `vc_visitors.visitor`). Existing
tables, tests and dashboards keep working. The new behaviour applies only to an application with
Visits installed and its page script switched on.

- [x] WA9.1 **Consent check.** A module may export one function that answers, for a request, whether
  the visitor may be counted and identified. The server calls it, only when a page runs a test, and
  gives the answer to the framework. Visits answers from its regions, the consent cookie and GPC
  (`consent.js`). On the first page the browser's time zone is not known; if the server has no
  location either, the visitor falls under `unknown_region`. If the function fails or is too slow,
  the answer is no. *(Done: the module export `visitors.check`, `plugins/visits/visitors.js`,
  `sc-server/src/visitor_host.rs`. Too slow is one second. An installed module that did not load also
  means no. On later pages, the visitor's last page view says where they were.)*
- [x] WA9.2 **Astro obeys it.** Where the answer is no, the visitor is shown a variant but gets no
  visitor cookie and no exposure row, and no earlier row is read. The variant may change between
  views. Results therefore describe only visitors who may be counted; the dashboard says so. No page
  that depends on consent is kept by the render cache. *(Done. It needs identifying, not only
  counting. Thompson sampling still draws from everybody else's counts. A site must be built again to
  ask. Dashboards already made keep their text.)*
- [x] WA9.3 **One ignore list.** The crawler list moves into the server and both use it; today it is
  two copies kept equal by a test. Visits' excluded paths and addresses also apply to tests.
  *(Done: `sc_app::crawlers`, as `request.crawler` and `req.crawler`.)*
- [x] WA9.4 **One list of goals.** `goal()` and `<Goal>` announce the event through the server, and
  Visits records it, as a conversion when the name is mapped or listed (as `track()` does, WA3.4).
  The rows Astro writes itself do not change. A goal that is also recorded from a row (an order) is
  counted once when both carry the order reference; the docs say to use one path otherwise.
  *(Done: the module export `visitors.event`, and `goal(name, { order, value, currency })`. A followed
  `<Goal>` link is `via: browser`, since anyone can make one. Every goal reached is announced, also one
  Astro has already counted, as with `track()`.)*
- [x] WA9.5 **Real conversions as a test's goal.** `<Optimise goal="purchase">` may name a Visits
  conversion, and `thompson` then counts it: not retracted, the same visitor, after the exposure,
  within a window (`window`, default 7 days). The server answers the counts per variant; Astro
  does not read `vc_*` tables. The counts are cached for a minute. A name that is both a site goal
  and a conversion means the site goal, as today, unless written `conversion:purchase`. *(Done:
  `sc_analytics::experiments`, `sc-server/src/experiment_counts.rs`. "A site goal" is one with rows in
  `astro_conversions` for the site. `window` and `settle` are at most 90 days. A conversion counts on any
  application.)*
- [x] WA9.6 **Slow sales.** For a conversion goal, `thompson` ignores visitors exposed less than
  `settle` ago (default: the window), so a variant is not judged before people had time to buy.
  Until enough have settled, the split is even. Revenue is reported, not optimised, at first.
  *(Done. Enough is 30 settled visitors in every variant.)*
- [x] WA9.7 **Deletion.** Exposures and Astro conversions get a time limit, as page views have. It is
  off by default, because existing sites keep theirs today; the setting says what is lost. Deleting
  an exposure makes a returning visitor new to that test. *(Done: the Astro module's setting `test_days`
  and service `retention`. At least 30 days. An exposure's conversions go with it.)*
- [x] WA9.8 **Across applications.** A test on one host and a sale on another join only with the
  shared visitor cookie (WA1.8) or a shared host; the docs and dashboard say so when it is off.
  *(Done. A dashboard's text is fixed when it is made, so it says the cookie is needed; the Visits card's
  warning, which follows the setting, names A/B tests.)*
- [x] WA9.9 Tests, on both databases: no consent leaves no cookie and no row; an unlocated first page;
  Astro without Visits unchanged; a sale in a React application counted for the Astro variant; a sale
  before the exposure or outside the window not counted; a retracted sale not counted; settling; a
  goal counted once. *(Done: `a_page_obeys_the_visitors_choice` and `a_sale_is_a_tests_goal` in
  `visits_module.rs` on both databases, and the Node tests of both modules. The Astro page is a hand-written
  body that asks as the runtime does; the runtime itself is tested in Node.)*

Later: A/B tests in React and Vue, on the same server parts.

# WA10 — The marketing link (after WA7)

Lets a central marketing instance work with many properties. The marketing instance makes every call;
a property needs no access to it. Conversions keep flowing to the ad platforms when the link is down.

- [x] WA10.1 **The link.** On the property, an admin creates one: a token of its own kind, shown once,
  stored as a hash, revocable, with an expiry and three separate permissions (briefs, page status,
  results). It works for nothing else, and every call is logged and rate limited. On the marketing
  instance the admin enters the address and the token (secret). *(Done: `sc_app::marketing::{links, calls}`,
  `sc-server/src/marketing/routes.rs`, Settings → Marketing.)*
- [x] WA10.2 **Results** as totals by day, application, landing page, campaign, ad set, ad,
  experiment and variant: visits, conversions, revenue by currency. No visitor rows or ids. Groups
  below a minimum size (default 10 visitors) are merged into "other". Corrected totals for past days
  (refunds, late sales) can be fetched again. *(Done: `sc_analytics::marketing`. Counted on the day of the
  visit; at most 31 days a call.)*
- [x] WA10.3 **The inbox.** A brief has an id chosen by the sender (a repeat updates it), a title,
  text, images, the wanted path, the ad ids it is for, start and end dates, and the goal. It is stored
  in a table of the property with a status: received, building, ready to review, published, refused,
  retired. Briefs are text from outside: the agent is told so, gets no more tools than a builder of
  that application has, and never publishes by itself unless WA10.5 allows it. *(Done:
  `sc_app::marketing::briefs`. The agent gets fewer tools than a builder: reading and editing the draft.)*
- [x] WA10.4 **Building.** The application's own coding agent turns a brief into a draft page, or a
  new variant of one, in its project. The reviewer sees the preview and the diff. *(Done:
  `sc-server/src/marketing/drafting.rs`. The server builds; the agent gets the error, up to four rounds.)*
- [x] WA10.5 **Publishing.** A person on the property approves. A setting, off by default, publishes
  without approval, for a chosen directory of pages only. A draft must not reach the live site by
  another build of the application: *how drafts are kept apart (a git branch or a separate
  directory) is decided first, as part of this item.* *(Done: decided for a separate directory, the file store
  `page-drafts`; `drafts.rs`, `publishing.rs`. Why is in TECHNICAL_DESIGN §15.1i.)*
- [x] WA10.6 **Page status.** The marketing instance reads the status, the preview address (a
  time-limited link for people who are not users there) and the live address for its ads. An expired
  brief can send visitors to another page. *(Done: `preview.rs`; an admin shares the preview for outsiders.)*
- [x] WA10.7 **The marketing side**: a bundled module with the list of properties, sending briefs, and
  storing results in its own tables on a schedule, next to spend from the ads modules. *(Done:
  `plugins/marketing`. There are no ads modules yet, so no spend; results match it on day and ad id.)*
- [x] WA10.8 Tests with two servers: each permission alone, a revoked token, a repeated brief, a
  brief that tries to instruct the agent, small groups merged, refunds in refreshed totals, an
  offline property. *(Done: `marketing_link.rs`, and the module's Node tests.)*

# WA8 — Later (not part of this approval)

- Secondary destinations: Microsoft Ads offline conversions (`msclkid`), TikTok Events API
  (`ttclid`), LinkedIn Conversions API (`li_fat_id`). The click ids are already collected (WA2.2).
- Spend, performance and creating ads: the separate Meta ads and Google ads modules (decision 6a).
- Signing in with Google, for admins who cannot use a service account.
- Google conversions without a click id, matched by hashed email or phone alone.
- Not planned: a Saltcorn-operated relay or shared credential; a CSV import.
- Audience uploads (Google Customer Match, Meta Custom Audiences) from consented users, as the
  pixel-free substitute for retargeting.
- Daily roll-ups; a Rust ingest path if the benchmark needs one.
