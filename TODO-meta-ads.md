# Saltcorn v2 — Meta ads: running Facebook and Instagram ads for clients (milestones MA0–MA13)

**Status: MA0–MA12 done (the empty module, the Graph client, clients and connections, the mirror, the performance history, the media library, launches as drafts, approval, publishing and changes, results next to spend, guidance, agents, the agency's screen and the client portal, the documentation); MA13 done (its own repository, published to npm, removed from here, the core changes as separate commits for `main`).**

A module for a **marketing instance** (TODO-web-analytics WA10) run by a small agency: it connects the
agency's clients' Meta ad accounts, keeps a history of their campaigns and what they cost, builds new
campaigns and ads (with their pictures and films) as drafts that a person approves before anything is
spent, watches the running ads and says what needs attention, and gives each client a portal showing
their own results. Ads send their visitors to landing pages on other Feldspar instances (properties),
whose visits and sales come back over the marketing link, so cost and result can be put side by side.

It is developed on the `meta-ads` branch as a bundled module in `plugins/meta-ads`, and **moved to its
own repository before anything is merged** (MA13). It is not meant to stay a bundled module. Nothing
from this branch is released. Core changes it turns out to need are made in separate commits, with
their own CHANGELOG entries and tests, so they can be merged without the module; the aim is none.

It replaces nothing: v1's `@saltcorn/meta-marketing-api` stays as it is, for Saltcorn 1. Its Graph API
client and the tests of it are carried over (MA1); its table provider, sync action and configuration
are not, because they are built on `getState`, `Plugin` and `processSend`, which are stubs here
(TECHNICAL_DESIGN §15.1), and on a single ad account.

Legend: `[ ]` todo · `[~]` in progress · `[x]` done.

---

## The shape

- **The module**, `plugins/meta-ads` (`@saltcorn/feldspar-meta-ads`, card title "Meta ads"). Tables are `ma_*`.
  A JavaScript module on the module worker, using only the public module API: declared tables
  (§15.1b), services (§15.1c), file fields (§15.1d), webhooks (§15.1e), `reads` of the marketing
  module's tables, agent skills (§15.1h), admin screens (§15.1l) and `apps` (§15.1j). No import from
  this repository, so moving it out is a copy.
- **Clients and connections.** A client is one of the agency's customers. A connection is one Meta
  access token (a system user token of the agency's business, which has partner access to the
  client's assets). Each client has its ad accounts, Facebook pages, Instagram accounts and datasets.
- **A mirror.** A service keeps campaigns, ad sets, ads and creatives of every connected account in
  tables, and their performance by day, for longer than Meta keeps it.
- **A media library.** Pictures and films in a file store, uploaded to an ad account when an ad uses
  them, with Meta's processing state.
- **Launches.** A campaign, its ad sets and its ads are first a draft in the module's tables. A person
  approves it; it is created at Meta **paused**; a person (or a schedule they set) turns it on.
  Every write to Meta is in a log.
- **Guidance.** Rules over the mirror and the results raise alerts: an ad people are tired of, a
  campaign spending too fast or not at all, cost per conversion above the client's target, a refused
  ad, a token about to end.
- **The client portal**, an application on the marketing instance whose users are the clients' people,
  each seeing only their own client's rows.

## Decisions this plan makes (please confirm or overrule)

1. **A new module, not a port of v1** (discussed on 2026-12-03). v1's `api.js` and its tests are kept.
2. **Package name `@saltcorn/feldspar-meta-ads`** on npm. It was `@feldspar/meta-ads` while bundled;
   the `@feldspar` scope is not available on npm, so it was renamed when it moved out (MA13.1). An
   instance that installed the bundled copy uninstalls it and installs the npm package: its tables
   and files are kept, its settings are entered again (MA13.2).
3. **The agency brings its own Meta app.** App id, app secret and system user tokens are the
   agency's. Business verification is done; **Advanced Access** for `ads_management`,
   `ads_read`, `business_management`, `pages_read_engagement` and `pages_show_list` must be granted in
   App Review before accounts the app does not own can be managed at volume (MA2.6 says so on the card).
4. **Nothing spends money without a person.** Everything is created `PAUSED`. Approving a launch and
   turning it on are separate steps, each by a named user. Budgets above a client's limits are refused
   by the module, before Meta is called.
5. **Spend and results are joined by ad id and day, outside the module's code.** The module reads the
   marketing module's `mk_results` and `mk_briefs` through `reads` (named in its settings), read-only.
   It does not call the Visits module, and Visits does not call it (TODO-web-analytics decision 6a).
6. **Days are the ad account's days.** Meta reports by day in the ad account's time zone; `mk_results`
   counts by UTC day. Rows keep Meta's day (so totals match Ads Manager), the account's time zone is
   stored with them, and cost per conversion is shown over periods of a week or more, where the
   offset does not matter. The docs suggest a UTC account time zone for new ad accounts.
7. **Ads are tagged for Visits.** Every creative's `url_tags` is the string from
   `docs/tutorial-visits.md` §4 (`utm_source=facebook&utm_medium=paid&…&utm_content={{ad.id}}`), so the
   ad ids in `mk_results` are the ones in the mirror. An ad that would go out without them is refused.
8. **Conversion optimisation uses the dataset Visits sends to.** A sales or leads campaign's ad sets
   name the client's dataset (the one Visits' Meta destination posts to through the Conversions API)
   and the event. No pixel. The module does not send conversions.
9. **The agency's own screens are admin screens; the clients' portal is an application.** Agency staff
   are admins of the marketing instance. Clients are users of the portal application with a `client`
   role, never admins. The module writes the portal's starting project into an application an admin
   has made (with the `apps: build` permission) and the agency's coding agent changes it from there.
10. **The module's agent skills draft; they never publish.** An agent can write copy, propose
    targeting and fill a draft. Approving, publishing, turning on and changing budgets are tools only an
    admin's console run has, and approval itself is never a tool.
11. **One Graph API version, pinned in one place**, with its end date in a comment and in the README.
    v1's default is `v26.0`; the newest version is checked when MA1 starts.

## Ground rules

- **No test calls Meta.** The Graph base URL (and the video upload host) are settings; the tests point
  them at a fake Graph server (`test/fake-graph.mjs`) that checks request shapes and plays back
  recorded answers. Checking a draft against real Meta uses `execution_options=["validate_only"]`,
  which creates nothing; that is a button, and a hand check, not a test.
- Tests are the module's own, `node --test test/*.test.mjs`, so they move with it. A Rust test is
  added only for a core change, and registers its catalog teardown (CLAUDE.md).
- No migration and no change to core tables. Both databases (the module's tables are created by
  `sc-module::tables` on Postgres and SQLite).
- Tokens and the app secret are `secret: true` fields. They are never logged, never in an error, and
  never in an agent's context.
- Money as Meta gives it: budgets and bids in the currency's minor unit (cents) as integers, spend as
  decimals, each row with its currency. Never added across currencies.
- Every write to Meta is a row in `ma_changes` before it is sent and updated after, so a crash in the
  middle leaves a record of what may have been created.
- Rate limits are read from Meta's `X-Business-Use-Case-Usage` and `X-Ad-Account-Usage` headers and
  obeyed per ad account; a service backs off before Meta refuses, not after.
- The module's network permission names only Meta's hosts (`graph.facebook.com`,
  `graph-video.facebook.com`, and the CDN hosts media is downloaded from; checked in MA1).
- Each milestone ends runnable, with tests, a CHANGELOG entry and the README updated.

---

# MA0 — The module, empty

- [x] MA0.1 `plugins/meta-ads` with `package.json`, `feldspar-module.json` (title, description,
  supplies, permissions `net` for Meta's hosts), `index.js`, `README.md`, `test/`. A line in
  `plugins/README.md`. `bundled_catalog.rs` passes with the new manifest.
- [x] MA0.2 Module settings: the Graph base URL and video host (for tests), API version, the app id and
  app secret, whether to send `appsecret_proof`, and the names of the marketing module's tables it
  reads (`mk_results`, `mk_briefs`, `mk_properties`) as `reads`.
- [x] MA0.3 Installs on a scratch instance next to `@feldspar/marketing`; the card shows what it reads.
  Done by hand: the card lists the three tables under Reads once the settings are saved, and none
  before (the server admits only tables the saved settings name, so `reads` asks for no defaults).

# MA1 — The Graph client, carried over from v1

- [x] MA1.1 v1's `api.js` becomes `graph.js`: `node-fetch` replaced by the worker's `fetch`; the
  version, base URL and token passed in rather than read from a global configuration; paging,
  `appsecret_proof`, long-lived token exchange, `debug_token`. A connection is
  `connection(settingsOf(config), token)`. The token goes in the `Authorization` header, and Meta's
  `paging.next` links are followed without the token Meta puts in them, and only on the Graph host.
  v1's ad text and media code is in `creatives.js`, and the parts of its `common.js` the mirror needs
  are in `common.js`.
- [x] MA1.2 Errors: Meta's `error.code`, `error_subcode`, `error_user_title`, `error_user_msg` and
  `fbtrace_id` kept on the thrown error, with the user message first; the token never in the message.
  Transient codes (1, 2, 4, 17, 32, 613, 80000–80014) retried with backoff; the rest are not.
  Also 341 (v1 retried it, and Meta documents it as temporary). Writes are retried only for the rate
  codes, which mean nothing was done; codes 1 and 2 and a dropped connection may not.
- [x] MA1.3 Rate limits from the usage headers (decision above), per ad account, shared by every
  call on the worker. `ratelimit.js`: spaced from 75%, closed at 95% or for Meta's
  `estimated_time_to_regain_access`; a wait of more than a minute throws `RateLimited` with
  `retry_at`, so a service moves on (MA3.5).
- [x] MA1.4 Batch requests (Graph's batch endpoint, up to 50 calls) for reading many objects, with
  each answer's error kept apart.
- [x] MA1.5 Writes: `post` and `delete`, with `validate_only`, logged through `ma_changes` (MA7).
  The client takes the change log as `cfg.changes` (`begin` before, `end` after, with the outcome
  `refused` or `unknown`) and refuses a write without one; the table and its writer are MA7.1.
- [x] MA1.6 v1's ad text and media resolution (placements, boosted posts with a page token, image
  hashes, films from the preview) carried over unchanged, with v1's `api`, `common` and `media` tests
  moved to `node --test` against the fake Graph server. The `common` tests of v1's table provider
  half (column types guessed from a sample, filtering in memory, push-down) went with it.
- [x] MA1.7 The newest Graph API version checked and pinned, with its end date. `v27.0` (4 November
  2026), the version Visits uses; ends no earlier than November 2028. The module's network permission
  also names `www.facebook.com` (preview frames) and `*.fbcdn.net` (the CDN, whose hosts differ by
  edge server; Deno takes a subdomain wildcard).

# MA2 — Clients, connections and accounts

- [x] MA2.1 Tables: `ma_clients` (name, contact, monthly spend limit, daily budget limit, target cost
  per result, currency, notes), `ma_connections` (name, token as a secret, the system user it belongs
  to, scopes, expires at, data access expires at, last checked, problem), `ma_accounts` (Meta id,
  name, client, connection, currency, time zone, status, disable reason, spend cap, amount spent,
  business), `ma_assets` (pages, Instagram accounts and datasets: kind, Meta id, name, client,
  connection, and for a page whether the token can read its posts). Also `ma_alerts` (MA9.1's
  table), so MA2.3 has somewhere to raise alerts.
- [x] MA2.2 Discovery: adding a connection lists the ad accounts, pages, Instagram accounts and
  datasets the token reaches (owned and client assets of the business), as rows without a client.
  An admin gives each a client. Done by the `health` service when a connection is added or its
  token changed, or *Look again* ticked: `/me/adaccounts`, `/me/accounts`, the businesses'
  owned and client ad accounts and pages, and per ad account `adspixels` and `instagram_accounts`.
  The admin screen to do it from is MA11.1; until then, Data → Tables.
- [x] MA2.3 A `health` service: `debug_token` daily per connection, account status and disable
  reason, assets no longer reachable. Each problem is written to the row it concerns and raised as an
  alert (MA9).
- [x] MA2.4 A user token is exchanged for a long-lived one and renewed before it ends; a system user
  token needs neither, and the card says which kind is better.
- [x] MA2.5 Tests: discovery, a token without `ads_management`, an expired token, a disabled account.
- [x] MA2.6 The card and README explain the agency's Meta setup: a business, partner access to each
  client's business, a system user with assets assigned, and Advanced Access through App Review.

# MA3 — The mirror

- [x] MA3.1 Tables `ma_campaigns`, `ma_adsets`, `ma_ads`, `ma_creatives`: the Meta id, the account,
  the parent, name, status, effective status, the plain fields a report groups by (objective, budget,
  bid strategy, optimisation goal, schedule, the creative's media kind, headline and text), the whole
  object as JSON, `updated_time`, and whether Meta still has it. Also `ma_creative_media` (MA3.4), and
  `mirrored_at`, `mirror_full_at` and `mirror_problem` on `ma_accounts`.
- [x] MA3.2 A `sync` service: per account, objects changed since the last read (filtering on
  `updated_time`), all statuses including archived and deleted; a whole read once a day to notice
  what has gone. Accounts are spread over the interval so a large one does not starve the others.
  Every 15 minutes the changes; daily a whole read. Also read again: the children of a campaign or ad
  set whose effective status changed, and ads in review, by id (neither moves `updated_time`). Turns
  of at most 20 pages, round the accounts; a stopped read goes on from its page.
- [x] MA3.3 The ad's review state: `effective_status` and `ad_review_feedback` kept, so a refused ad
  says why. In words in `refused_because`, overall and per placement; `issues_info` as `issues`.
- [x] MA3.4 Creatives' media resolved through MA1.6 and linked to `ma_media` (MA5) where it is a
  file the library has. Resolved into `ma_creative_media`, one row per picture or film, keyed by
  account and image hash or video id (boosted posts through `postMedia`). The link itself is MA5's:
  `ma_media` did not exist yet, so the reference column was added with it (MA5.1).
- [x] MA3.5 Tests: a first read, a change, a deletion, an account that hits its rate limit midway.

# MA4 — Performance history

- [x] MA4.1 `ma_insights`: one row per ad per day — account, campaign, ad set, ad, day (the account's),
  time zone, currency, spend, impressions, reach, frequency, clicks, link clicks, CTR, CPM, results
  and cost per result for the ad set's goal, the conversions of the configured events (purchases,
  leads, …) with their values as plain columns, and the 3-second, 50% and 100% video plays.
  The events are a fixed list in `tables.js` (`EVENTS`: purchases, leads, registrations, adds to
  cart, checkouts started); every other action, custom conversions included, is in `actions` and
  `action_values`. ThruPlays too. Results are counted from the mirror's ad set goal, from `actions`.
- [x] MA4.2 Daily read of yesterday and today, and again of the last 28 days, because Meta revises
  figures within its attribution window. A repeat replaces the day's row.
  Yesterday and today hourly rather than daily (today's spend for pacing, MA9.2); the 28 days daily,
  through report runs. A day the re-read no longer gives is deleted.
- [x] MA4.3 Backfill of a new account through asynchronous report runs (up to 37 months), in pieces,
  resumable after a restart. Pieces of four weeks, Monday to Sunday, with the breakdowns; the depth
  is the setting `backfill_months`; `insights_backfilled_to` on the account is where it resumes.
- [x] MA4.4 `ma_insights_breakdowns`: the same metrics by age and gender, by placement, and by
  device, weekly, for the reports that need them. Weeks from Monday; read again daily for the weeks
  of the 28 days, and backfilled with the days.
- [x] MA4.5 Tests: revised figures replace the old, a backfill interrupted and resumed, two
  currencies. `test/insights.test.mjs`; whether Meta's totals match Ads Manager's per goal is a hand
  check against a real account.

# MA5 — The media library

- [x] MA5.1 `ma_media`: a file field in the store `meta-ads-media` (§15.1d), the client, kind (image
  or video), width, height, length, size, the checks it passed or failed, and per ad account the
  Meta image hash or video id and its processing state. Also a `media` reference on
  `ma_creative_media` (MA3.4), filled by matching its account and image hash or video id.
  Per ad account is a table of its own, `ma_media_uploads` (unique on file and account), whose row
  is also how an upload is asked for; imports are `ma_media_imports`. Filled by the mirror when it
  reads a creative, by an upload when it is ready, and by an import. The service is `media`.
- [x] MA5.2 Checks before upload against Meta's specifications: formats, sizes, the aspect ratios
  each placement needs (1:1, 4:5, 9:16, 1.91:1) and length. A picture or film that fits no placement
  of the ad it is chosen for is refused there; one that fits some is a warning naming the others.
  `probe.js` reads what a file is from its bytes (JPEG with EXIF orientation, PNG, GIF, WebP; MP4
  and MOV a part at a time, turned by the track's matrix); `checks.js` holds the numbers and
  `fitFor(media, placements)`, which MA6's launch builder calls. The numbers are after Meta's Ads
  Guide but were not checked against a live copy: a hand check.
- [x] MA5.3 Pictures uploaded to `/act_<id>/adimages`, giving a hash.
- [x] MA5.4 Films uploaded by Meta's chunked upload (start, transfer, finish) to `/act_<id>/advideos`
  from a service, not an action, because a large film outlasts a call's 120 seconds. Processing state
  polled until ready; the thumbnails Meta makes are kept.
  Reading a film a part at a time needed one core change, in its own CHANGELOG entry: a module's
  `files.read` takes `{ offset, length }`. Start and finish are changes in `ma_changes`; the
  transfers are not logged one by one.
- [x] MA5.5 Importing: the pictures and films already in an account, the media of existing ads
  (MA1.6), and the images of a brief (`mk_briefs.images`).
  The ads' media are the mirror's `ma_creative_media` (MA3.4 resolved them through MA1.6) that the
  account's library did not list; a film without an address is asked for by id.
- [x] MA5.6 Tests: a picture, a film in several chunks with a failed chunk retried, a film Meta
  fails to process, a file that fails the checks.
  `test/library.test.mjs` and `test/checks.test.mjs`. Whether Meta's real chunked upload asks for
  parts and answers errors as the fake does is a hand check against a real ad account.

# MA6 — Launches: campaigns and ads as drafts

- [x] MA6.1 Tables `ma_launches` (client, account, name, objective — Meta's six outcome objectives —,
  special ad categories, budget at campaign or ad set level, schedule, status: draft, approved,
  publishing, published, failed, live, ended; who approved and when), `ma_launch_adsets` (audience,
  locations, ages, Advantage+ audience on or off, placements (Advantage+ by default), optimisation goal,
  the dataset and event for sales and leads, budget, bid strategy), `ma_launch_ads` (the media, up to
  five primary texts, headlines and descriptions for Meta to combine, the call to action, the page and
  Instagram account, the landing address, the brief it is for).
  Also the module's problems and Meta's objections on the rows, the audience estimate, previews, and
  `ma_targeting_searches` (MA6.3). App promotion is refused: a launch's ads go to a landing page.
- [x] MA6.2 The landing address from a brief: choosing a brief in `mk_briefs` fills in its
  `live_url`; a brief that is not published yet holds the launch at draft. The URL tags of decision 7
  are added and cannot be removed.
  Held is `held_because`, not an error; the service looks again every five minutes. A retired or
  refused brief is an error, and so is a landing address with `utm_` parameters of its own.
- [x] MA6.3 Help with targeting: searching Meta's interests and locations, and the estimated audience
  size of an ad set, from the admin screen.
  `targeting.js`. The admin screen is MA11.1; until then a search is a row of
  `ma_targeting_searches`, and the estimate (`delivery_estimate`) is made by "Check with Meta".
- [x] MA6.4 "Check with Meta": every object of the launch sent with `validate_only`, and Meta's
  objections written to the row they concern. Previews of each ad in each placement
  (`/generatepreviews`).
  The campaign and creatives with `validate_only`; an ad set or ad cannot be validated before its
  campaign exists (Meta checks the parent's id), so an ad set is checked through `delivery_estimate`,
  and the ad itself is checked when published (MA7.3). The media is uploaded to the account first.
- [x] MA6.5 Limits checked before anything is sent: the client's daily and monthly budget limits,
  the account's currency, a schedule in the past, a sales campaign with no dataset.
  The monthly limit counts the launch's most per calendar month and this month's spend from
  `ma_insights`, not other running campaigns (that is MA9.2's pacing).
- [x] MA6.6 Tests: a valid launch, each limit, Meta's objections from a recorded `validate_only` answer.
  `test/launches.test.mjs`. Whether Meta's real answers are shaped as recorded is a hand check.

# MA7 — Approval, publishing and changes

- [x] MA7.1 `ma_changes`: every write to Meta — who, which object, the request (without the token),
  before and after, Meta's answer, and when. Written before the call, completed after.
  The table and its writer (`changes.js`) exist since MA5, whose uploads are the first writes; the
  `before` and `after` columns are there for MA7 to fill.
  Filled for a change to an object that exists (status, budget, end); `who` is the approver, the
  admin who turned it on, the user or the trigger; `object` is the part of a launch it makes or the
  Meta id it changes, indexed, which is how a publish that stopped learns what it made.
- [x] MA7.2 Approving a launch: an admin, or the client in the portal when the client's setting asks
  for it (MA11). A change to an approved launch sends it back to draft.
  The action `meta_ads_approve`, an admin's as themselves (the event's user, `role_id` 1); what was
  approved is a fingerprint (`approved_version`). The client's approval and its setting come with
  the client's users, in MA11.
- [x] MA7.3 Publishing: campaign, ad sets, creatives and ads created in that order, **all paused**,
  each Meta id stored as soon as it is known, so a failure halfway resumes without making twice what
  exists. Media uploaded first (MA5).
  By the service `launches` (`publish.js`), following the approval: no separate person's step,
  since nothing made paused spends. A write whose answer never came is looked for at Meta by name
  and time before it is made again; a creative is made again (it runs nothing).
- [x] MA7.4 Turning on: a separate step by a person, now or at a set time; the launch becomes live.
  The action `meta_ads_turn_on`, an admin's; the client's limits are checked again first. A live
  launch whose end has passed becomes `ended`.
- [x] MA7.5 Changes to what runs: pause and resume, budget changes (with the warning that a change of
  more than 20% restarts Meta's learning), a new ad in an ad set, an end date. Each is a logged change,
  checked against the client's limits. Changing a running ad's text or media makes a new ad and
  pauses the old one, as Meta requires.
  `running.js` and four actions by Meta id. A new ad (or ad set) is added to the launch and approved,
  and made paused; a changed ad's new ad runs in the old one's place in a live launch. A changed ad
  set's targeting is not sent (a warning). The monthly limit counts the object's budgets and this
  month's spend, not other campaigns' (MA9.2), as for launches.
- [x] MA7.6 Ads Meta refuses: the reason shown on the launch, and an alert.
  From the mirror's `ma_ads`, every five minutes: `refused_because` on the launch's ad and in the
  launch's `refused`, and an `ad_refused` alert that ends by itself.
- [x] MA7.7 Actions for triggers: pause, resume and set budget, by Meta id, checked against the
  limits and logged, so an application can react to its own rules.
  And set end. Logged as the trigger when no user ran it.
- [x] MA7.8 Tests: a launch published in full, a failure after the ad sets resumed without
  duplicates, a budget change above a limit refused, a refused ad, nothing ever created active.
  `test/publish.test.mjs`. That Meta finds a campaign it just made by name (`CONTAIN`) and gives
  `created_time` as recorded is a hand check against a real ad account.

# MA8 — Results next to spend

- [x] MA8.1 `ma_daily`: per client, campaign, ad set and ad and day, spend from `ma_insights` and
  visits, conversions and revenue from `mk_results` (read through `reads`), written by the sync
  service. Plain columns, so the Analytics UI's datasets and the portal read it without joins.
  One row per ad and day, its client, account, campaign and ad set as columns (`daily.js`). Only
  Visits' `meta` rows with an ad id; revenue in another currency in `revenue_other`; an ad the
  mirror lacks gets a row with no spend (`in_mirror` off). A day is built again when the history
  changes it or Visits' results for it are fetched again or deleted (`ma_daily_days`).
- [x] MA8.2 Cost per conversion and return on ad spend by week and month, by Visits' count and by
  Meta's own, side by side, with the docs explaining why they differ (consent, attribution windows,
  view-through).
  `ma_periods`, at client, campaign, ad set and ad level, a row per currency. Meta's count is
  purchases, leads and registrations. The README also names several ads and what a conversion is.
- [x] MA8.3 Landing pages: which brief and page each ad sends to, and its status on the property.
  `ma_landing_pages`, hourly, for ads not archived or deleted; the brief through the launch, the
  brief's ad ids, or its live address; a `problem` for a running ad whose page is not live. The
  alert for it is MA9.2's.
- [x] MA8.4 Tests: a join on ad and day, an ad with no visits, visits from an ad the mirror does not
  have, two currencies.
  `test/daily.test.mjs`, with the periods, each way a day is built again, and the landing pages.

# MA9 — Guidance: rules and alerts

- [x] MA9.1 `ma_rules` (built-in kinds with their thresholds, per client or for all) and `ma_alerts`
  (client, object, kind, what was seen, when, seen by, dismissed). `ma_alerts` and `alerts.js`
  exist since MA2.3 (with `connection`, `account`, `details` and `resolved_at` as well).
  A row per kind for all clients, made on the first pass; a client's row wins for that client. The
  other services' kinds are listed too, so their emails can be switched off. A dismissed alert now
  stays dismissed while the problem lasts.
- [x] MA9.2 Built-in rules: tired creative (frequency rising and CTR falling over 7 days); pacing (the
  month's spend against the client's limit, and campaigns spending nothing); cost per result above the
  client's target for 3 days; ad sets stuck in limited learning; refused ads; a disabled account or a
  failing payment method; a token or data access about to end; a landing page retired or refused while
  its ads still run.
  `rules.js`, run by the new service `guidance` every quarter of an hour: `tired_creative`,
  `pacing`, `not_spending`, `cost_above_target` (conversion results only), `limited_learning`,
  `ad_refused` (ads not from a launch) and `landing_page`. The account, payment and token alerts
  were the health service's already (MA2.3).
- [x] MA9.3 Alerts by email to the agency, and as a trigger event (`ma_alerts` insert) for anything
  else. A weekly summary per client.
  A module cannot send mail, so the service runs a trigger the settings name (`alert_trigger`, a
  `send_email` one), new alerts together at most once a minute; the summaries are `ma_summaries`,
  Monday from 06:00 UTC. Whether the server's `send_email` renders `{{ payload.… }}` from a run by
  name as expected is a hand check.
- [x] MA9.4 Rules suggest; they do not act. A rule set to pause an ad is a later option, off by default.
  Nothing in the guidance service calls Meta; an alert's `details` name the action and Meta id
  that would act, for the agency's own trigger.
- [x] MA9.5 Tests per built-in rule against recorded mirrors.
  `test/guidance.test.mjs`, with the emails and the summary.

# MA10 — Agents

- [x] MA10.1 An agent skill to read: a client's accounts, campaigns, results and alerts, as the
  run's caller.
  `agents.js`, *Meta ads: read* (`meta_ads_read`): clients, campaigns (an ad set's and ad's with
  a campaign's id), results from `ma_periods`, alerts, and launches. No tool mutates.
- [x] MA10.2 An agent skill to draft: write primary texts and headlines from a brief and its landing
  page, propose audiences, fill a launch in draft. `mutates: true`; never approve, publish or turn on.
  *Meta ads: draft* (`meta_ads_draft`): the client's materials, a brief, targeting searches (a row
  the launches service answers while the tool waits), and saving a launch, ad set or ad, or removing
  one. Only a launch in `draft` is changed, and a field a person sets is refused by name; each save
  answers the launch with the problems `review` finds now. The agent writes the copy itself; the
  landing page is the brief's (the module cannot fetch the page: its network is Meta's).
- [x] MA10.3 An admin-only skill (`admin_only`) for publishing, pausing and budgets, so the
  agency's console run can act when an admin asks; approval is still a person's step.
  *Meta ads: manage* (`meta_ads_manage`): turning on, pause, resume, budget, end, and how a change
  ended. A tool's `db` is the caller's, which hides tokens, so a change is a row of the new table
  `ma_requests`, made by the launches service as the admin's (`requests.js`; refused after an hour).
  Publishing follows a person's approval, so for an agent it is turning on.
- [x] MA10.4 Text from Meta (ad copy, comments, names) given to an agent is marked as outside text, as
  briefs are (WA10.3).
  `outside.js`: between a mark made new for each answer, after a sentence saying it is data. Names,
  ad copy, review reasons, Meta's objections, briefs, alerts and problems. The module reads no
  comments.
- [x] MA10.5 Tests: the draft skill cannot publish; the admin skill is refused to other runs.
  `test/agents.test.mjs`. The server's refusal of an `admin_only` skill to other runs is core's,
  tested there; here the flags, and each tool's refusal of a caller who is not an admin. Loaded once
  by hand in the real worker (a scratch test, not kept): no issues, three skills with their flags.

# MA11 — The agency's screens and the client portal

- [x] MA11.1 Admin screens (§15.1l): clients and their accounts; the media library with upload;
  the launch builder with previews and "Check with Meta"; alerts; the change log.
  One admin screen, *Meta ads*, opened from the card: `screen.js`, plain DOM served as an ES module
  by the route `/screen.js` (no build step), over JSON routes for admins only (`screens.js`), as the
  admin. Clients (with what the connections found given a client, and *Look again*; a connection
  and its token are still added in Data → Tables), media (a file goes to the admin's own upload
  route, then becomes a row), the launch builder (forms, problems, Meta's objections, preview links,
  targeting searches, Check with Meta, Approve, Turn on, the portal's reviews), alerts, the change
  log, and the portal. Saving a launch's parts moved from `agents.js` to `drafts.js`, shared: an
  agent changes drafts only; a person also an approved launch, and a published one's ad sets and
  ads. Previews are links: the admin's page does not frame www.facebook.com. How it looks in a
  browser is a hand check.
- [x] MA11.2 Ownership: `ma_client_users` (user, client, may approve). The tables a client may see
  (`ma_clients`, `ma_launches` and their ads, `ma_daily`, `ma_alerts`, `ma_media`) get read rules
  through it, so a client's users see only their client's rows; nothing else is readable by them.
  The rules needed one core change, in its own CHANGELOG entry: an Ↄ-relation anchored at the row a
  key leads to (`clientⱵma_client_usersↃclient`). Also `ma_periods`, `ma_landing_pages`, `ma_ads`,
  `ma_creatives` and the launch's ad sets, for the portal. The user field is `member` (a field
  `user` would be confused with the caller). A rule is the table's creation's: tables made before
  MA11 get none, and the README gives each for the admin to set.
- [x] MA11.3 The portal: the module writes a starting project (React) into an application an admin
  made, with the `apps: build` permission. It shows spend and results by week and month, the running
  ads with their previews, the launches waiting for the client's approval with Approve and Comment, and
  the landing pages. The agency's coding agent changes it from there.
  `portal-project.js`: `src/routes.tsx` and `src/portal/`, over the scaffold's generated hooks; a
  file the agency changed is kept unless written over. Approve and Comment are rows of the new
  `ma_launch_reviews`, which the launches service takes (`portal.js`): an approval when the client's
  new *Approves in the portal* is set, the person may approve, and the launch is the version shown
  (`ma_launches.version`); it approves as that person (`publish.approveAs`). The running ads link to
  Meta's preview; a launch's ads show Meta's preview frames.
- [x] MA11.4 Content security: a `csp` suggestion for Meta's preview frames, which the portal switches on.
  `previews`: `frame-src https://www.facebook.com`, `img-src https://*.fbcdn.net`. The admin switches
  it on in the application's settings (a module cannot set an application's `csp_sources`); the
  screen's Portal tab says so.
- [x] MA11.5 Tests: a client user reads only their client's rows; approval in the portal requires
  "may approve"; the portal project builds.
  `test/portal.test.mjs` and `test/screens.test.mjs`; in core, the anchored relation on reads,
  writes and RLS (`ownership_enforcement.rs`, `rls_policies.rs`). Once by hand in the real server
  (a scratch test, not kept): the module's rules install and validate, each client's person reads
  only their client's clients, launches, ad sets, ads, mirrored ads and alerts, an approval of
  another client's launch, by a person who may not approve, or in another's name is refused, a
  comment is not, and the portal, written into a scaffolded React application by the route, builds
  with the real npm (`tsc --noEmit && vite build`).

# MA12 — Documentation

- [x] MA12.1 The module's `README.md`: setting up the Meta app and the business, connections,
  clients, the mirror, media, launches, approval, rules, the portal, rate limits, the API version.
  Rewritten as the module's reference: contents, what it needs, *How the work goes*, the screen
  before the tables, a section on rate limits, and what is checked by hand; no milestone numbers,
  since this file stays behind (MA13). `test/docs.test.mjs` checks it names everything the module has.
- [x] MA12.2 A tutorial in the module: an agency, one client, one property, a launch from a brief to
  results.
  `TUTORIAL.md`: a bakery and its shop, through to its portal. Its links stay within the module.
- [x] MA12.3 `docs/tutorial-visits.md` §13 points to the module for spend.
  By its package name, now `@saltcorn/feldspar-meta-ads`, not a path: the module leaves this repository.

# MA13 — Moving it out

- [x] MA13.1 A repository for the module, its history copied from `plugins/meta-ads`; its tests run
  there with no file from this repository.
  `github.com/saltcorn/feldspar-meta-ads`, made by `git subtree split --prefix=plugins/meta-ads`: the
  13 commits that touched it, paths at the root. 220 tests pass from a fresh clone outside this
  checkout; the only import that is not its own file is `react`, inside the portal project's source,
  which the module writes and never loads. Added there: `package.json` no longer private, with its
  repository and the files npm ships; `LICENSE`; `.gitignore`; a test workflow; the README and
  tutorial install it as the npm package. Renamed `@saltcorn/feldspar-meta-ads` (no `@feldspar` scope
  on npm): the screen is now at `#/m/feldspar-meta-ads/agency`, and the portal's content-security
  key is `@saltcorn/feldspar-meta-ads:previews` — it was `meta-ads:previews`, which named no
  suggestion (the key is the whole package name), and a test now checks it against `package.json`.
  Pushed.
- [x] MA13.2 Published to npm. Installed from npm on a scratch instance with the bundled copy
  uninstalled first: tables, files and settings are kept.
  `@saltcorn/feldspar-meta-ads` 0.1.0, 36 files. Checked on a scratch instance (0.1.8-dev, its own
  database, data and modules directories) through the Modules API: the bundled copy installed, its
  settings saved, a client made and a picture uploaded and probed; uninstalled; the npm package
  installed. **Tables and files are kept**: all 29 `ma_*` tables with their rows, taken by the npm
  package with no issue; the store `meta-ads-media` and its files, which the npm copy read (a
  re-probe of the picture the bundled copy uploaded) and added to. **Settings are not**: uninstalling
  deletes the module's `_fd_modules` row, which holds them, so they are entered again (the app id and
  secret; the rest have defaults). That is so for any name; keeping them took installing the npm
  copy *over* the bundled one as an upgrade, which the rename rules out, and nothing was released
  to need it. The screen moved to `#/m/feldspar-meta-ads/agency` and the content-security key to
  `@saltcorn/feldspar-meta-ads:previews`, as expected. The app secret is in no log line.
- [x] MA13.3 `plugins/meta-ads` and its line in `plugins/README.md` removed from the branch;
  `bundled_catalog.rs` passes.
  Removed; `bundled_catalog` passes (19 tests). Nothing in `crates/` or `ui/` named it. The Visits
  tutorial's §13 now links to the module's repository for its README and tutorial.
- [x] MA13.4 What is left on the branch for core is only the separate commits named above, each with
  its CHANGELOG entry; that is what is merged.
  Four patches on `main`, on the branch `meta-ads-core`, to be committed in order (kept in
  `~/meta-ads-core-patches/`): 1. module files, a part of a file (`files.read` with `offset` and
  `length`); 2. formulas, a relation anchored at the row a key leads to; 3. `cargo fmt` over the
  `sc-api`, `sc-catalog` and `sc-server` files the agency-screens commit reformatted (no behaviour
  change); 4. the Visits tutorial's §13 pointing at the npm package. Each has its own CHANGELOG
  entry; TECHNICAL_DESIGN cites the module by its package name, not this file, which is not merged.
  The four applied together on `main` give the same files as this branch apart from those two; the
  tests of `sc-expr`, `sc-dataset`, `sc-api`, `sc-catalog`, `sc-module` and `sc-server` pass on it
  (2,690). Formatting drift on `main` in crates neither feature touches is left alone.

# Later (not part of this plan)

- Lead ads: lead forms on ads, and the leads into a table by Meta's `leadgen` webhook (needs
  `leads_retrieval` and a page subscription).
- Custom audiences from consented customers, and lookalikes (overlaps TODO-web-analytics WA8; the
  credentials are this module's, so it would live here).
- Meta's own A/B tests (ad studies), and catalogs for Advantage+ shopping campaigns.
- Rules that act (pause, budget) by themselves.
- The Ad Library, for looking at competitors' ads.
- A Google Ads module of the same shape.
