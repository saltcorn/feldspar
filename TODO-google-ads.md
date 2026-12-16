# Saltcorn v2 — Google ads: running Search and Display ads for clients (milestones GA0–GA18)

**Status: GA0 to GA17 done; GA0 to GA14's hand checks passed (GA14's at Explorer: Google's answers need Basic access; GA15 needs none). Campaign management is open to a new Google Cloud project: the plan goes
on, with the changes GA0 wrote into it. No test accounts (GA0.4): hand checks use a real client
account and `validateOnly`. The module is in `plugins/google-ads`, with its API client,
connections and accounts, the mirror, results by day, the media library, tracking, and Search,
Display, Performance Max and Demand Gen launches checked with Google, approved, published paused, turned
on and changed with actions (GA11), results next to spend (GA12), and guidance: rules, alerts and
emails (GA13), help for planning: keyword ideas, forecasts and reach (GA14), and agent skills:
read, draft and an admin's manage (GA15), the agency's screen and the client portal (GA16), and the
documentation: the README as the reference, a tutorial, and Visits' tutorial naming the module (GA17).
GA18 in progress: the repository pushed with its workflow passing, `@saltcorn/feldspar-google-ads`
0.1.0 on npm and installed from the registry over the bundled copy (which needed a core fix), the
bundled copy removed; the core branch's two patches are ready and left to commit.**

A module for a **marketing instance** (TODO-web-analytics WA10), of the same shape as Meta ads
(`@saltcorn/feldspar-meta-ads`, developed from `TODO-meta-ads.md` on the `meta-ads` branch): it
connects the agency's Google Ads manager account and its clients' accounts under it, keeps a history
of their campaigns and what they cost, builds new campaigns and ads as drafts that a person approves
before anything is spent, watches what runs and says what needs attention, and gives each client a
portal showing their own results. Ads send their visitors to landing pages on other Feldspar instances
(properties), whose visits and sales come back over the marketing link, so cost and result can be put
side by side.

The campaign types are **Search** (responsive search ads on Google's results, with keywords) and
**Display** (responsive display ads: the banners Google makes from pictures, logos and text, on the
Google Display Network's sites and apps), then **Performance Max** and **Demand Gen**, which use the
same pictures and text across Search, Display, YouTube, Discover and Gmail. The requirements are
`~/MARKETING_APP_PROPOSAL.md` §10 (and §9, the shape every ads module shares); this plan follows them
except where a decision below says otherwise.

It is developed on the `google-ads` branch as a bundled module in `plugins/google-ads`, and **moved to
its own repository before anything is merged** (GA18), as Meta ads was. It is not meant to stay a
bundled module. Nothing from the branch is released. Core changes it turns out to need are made in
separate commits on a `google-ads-core` branch, with their own CHANGELOG entries and tests, so they
can be merged without the module; the aim is none. (Meta ads' two core changes, a part of a module
file and the anchored relation for the portal's read rules, are on `main` already.)

It replaces nothing in Visits: conversions still reach Google through Visits' Data Manager
destination (WA5). This module never uploads a conversion (TODO-web-analytics decision 6a).

Legend: `[ ]` todo · `[~]` in progress · `[x]` done. *Unchecked* marks a fact about Google that must
be checked against Google's documentation when its milestone starts, and the finding written here.

---

## The shape

- **The module**, `plugins/google-ads` (`@saltcorn/feldspar-google-ads`, card title "Google ads").
  Tables are `ga_*`. A JavaScript module on the module worker, using only the public module API:
  declared tables (§15.1b), services (§15.1c), file fields (§15.1d), `reads` of the marketing
  module's tables, agent skills (§15.1h), admin screens (§15.1l) and `apps` (§15.1j). No import from
  this repository or from Meta ads, so moving it out is a copy. Code that Meta ads already has and
  this module needs too (the change log, alerts, the outside-text marking, the portal's scaffold,
  image probing) is **copied** and adapted, not shared: modules do not depend on each other.
- **Clients and connections.** A client is one of the agency's customers. A connection is one set of
  Google credentials that reaches the agency's manager account (MCC). Each client has its Google Ads
  customer accounts (linked under the manager) and their conversion actions.
- **A mirror.** A service keeps campaigns, budgets, bidding strategies, ad groups, ads, asset groups,
  assets, keywords and negatives of every connected account in tables, and their performance by day,
  for longer than Google keeps it, with search terms and Google's own change history.
- **A media library.** Pictures and logos in a file store, uploaded to an account as image assets when
  an ad uses them; films are YouTube videos named by id.
- **Launches.** A campaign, its ad groups (or asset groups), its ads, keywords and assets are first a
  draft in the module's tables. A person approves it; it is created at Google **paused**; a person (or
  a schedule they set) turns it on. Every write to Google is in a log.
- **Guidance.** Rules over the mirror and the results raise alerts: budget-limited campaigns that
  convert well, impression share lost to rank, low quality keywords, disapproved ads, clicks with no
  conversions, auto-tagging off, search terms worth adding or excluding, auto-applied
  recommendations, credentials about to end.
- **The client portal**, an application on the marketing instance whose users are the clients'
  people, each seeing only their own client's rows.

## Decisions this plan makes (please confirm or overrule)

1. **A new module, written for Feldspar.** v1's Google Ads plugin (named in TODO-web-analytics
   decision 6a) is looked at in GA2 for anything worth carrying over (no copy of it is on this
   machine); its table provider and configuration are not, for the reasons in TODO-meta-ads.
2. **Package name `@saltcorn/feldspar-google-ads` from the first commit.** Meta ads was renamed when
   it moved out (`@feldspar` is not an npm scope we have), which meant uninstalling the bundled copy
   and entering its settings again (MA13.2). With the final name from the start, the npm package
   can be installed over a scratch instance's bundled copy as an upgrade, and GA18.2 checks that the
   settings survive.
3. **Search and Display come before Performance Max** (the proposal had Display "later", §10.2):
   Search ads and banner ads are what was asked for. Order: Search (GA8), Display (GA9), Performance
   Max and Demand Gen (GA10). Video (YouTube in-stream) campaigns are later. **App campaigns are
   refused**: every ad goes to a landing page, as in MA6.1. Shopping and Performance Max with a
   Merchant Center feed are later.
4. **The agency brings its own Google credentials** (GA0): a Google Cloud project with the Google
   Ads API enabled and given an access level (there is no developer token any more: access belongs
   to the project that owns the credentials), a **service account** of that project with a JSON key,
   added as a user of the agency's manager account (Standard access, not Admin), and the manager
   account's customer id. A single-user OAuth sign-in (refresh token) is the fallback for an
   organisation whose policy forbids service account keys. They are separate from Visits' Data Manager
   service account, ideally in a separate Cloud project: the `adwords` scope can spend money, and
   Visits' credentials must not (decision 6a). The card says so.
5. **Nothing spends money without a person.** Everything is created `PAUSED`. Approving a launch and
   turning it on are separate steps, each by a named user. Budgets above a client's limits are refused
   by the module, before Google is called. A policy exemption request is a person's step, with the
   reason typed by that person, never by an agent.
6. **Approval is a permission, not only `role_id` 1** (proposal §3, §9.3.2, §10.7). Approving and
   turning on are for admins, and also for the users of roles the settings name (a *spend approver*
   role), so the marketing application's lead can approve without being an instance admin. Meta ads
   does not do this yet; this module does it from the start, and Meta ads can follow.
7. **Spend and results are joined by ids and day, outside the module's code.** The module reads the
   marketing module's `mk_results`, `mk_param_results`, `mk_briefs` and `mk_properties` through
   `reads` (named in its settings), read-only. Search and Display join on the ad
   (`utm_content={creative}`) and the ad group (`utm_term={adgroupid}`); Performance Max, which has
   no ad, on the asset group from `mk_param_results` (GA7.3).
8. **The daily table has the common shape from the start** (proposal §9.1, P8): `ga_daily` has the
   columns every ads module shares (`platform` = `google`, `group_id` for the ad group or asset
   group, …) plus Google's own (network, keyword), so the marketing application reads Meta's and
   Google's as one dataset. The module's portal shows Google only; showing both together is the
   marketing application's, since modules do not call each other.
9. **Days are the account's days.** Google reports by day in the account's time zone; `mk_results`
   counts by UTC day. As Meta ads decision 6: rows keep Google's day, the time zone is stored with
   them, and cost per conversion is shown over a week or more.
10. **Ads are tagged for Visits.** Auto-tagging must be on (Visits needs the `gclid` to send
    conversions), and every campaign has WA7.3's final URL suffix
    (`utm_source=google&utm_medium=cpc&utm_id={campaignid}&utm_content={creative}&utm_term={adgroupid}`).
    A launch without them is refused; an account-level tracking template is checked for conflicts.
11. **The module reads conversion actions; it never sends conversions.** It checks that the actions
    Visits sends to exist, are of the import-from-clicks kind, are primary where a campaign bids on
    them, and received conversions recently, and says so per campaign.
12. **The module's agent skills draft; they never publish.** An agent can write headlines and
    descriptions, propose keywords and negatives, and fill a draft. Approving, publishing, turning on
    and changing budgets are tools only an admin's console run has, and approval and policy
    exemptions are never tools.
13. **Google's recommendations are shown, never applied.** An account with auto-applied
    recommendations on raises an alert, because it changes campaigns without a person here. The
    module does not change that setting; a person does.
14. **One Google Ads API version, pinned in one place**, with its end date in a comment and the
    README. Google releases about four major versions a year (with minor ones between) and keeps
    each for about twelve months, at most five at once (GA0.5), so the README says how to move to the
    next one, and a guidance alert warns when the pinned version is within three months of its end.
    The first pinned version is **v26** (released 14 October 2026, sunset November 2027); if v27 is
    out (projected January 2027) when GA2 starts, GA2.6 pins that instead.

## Ground rules

- **No test calls Google.** The API base URL and the OAuth token URL are settings; the tests point
  them at a fake Google Ads server (`test/fake-google-ads.mjs`) that checks request shapes (GAQL,
  mutate bodies, headers) and plays back recorded answers. Checking a draft against real Google uses
  `validateOnly: true`, which creates nothing; that is a button, and a hand check, not a test.
- Tests are the module's own, `node --test test/*.test.mjs`, so they move with it. A Rust test is
  added only for a core change, and registers its catalog teardown (CLAUDE.md).
- No migration and no change to core tables. Both databases (the module's tables are created by
  `sc-module::tables` on Postgres and SQLite).
- The OAuth client secret, refresh tokens and a service account's key are `secret: true` fields.
  They are never logged, never in an error, and never in an agent's context.
- Money as Google gives it: **micros** (millionths of the currency unit) as integers, each row with its
  currency. Never added across currencies.
- Every mutate sent to Google is a row in `ga_changes` before it is sent and updated after, so a crash
  in the middle leaves a record of what may have been created. A partly failed mutate
  (`partialFailure`) records each operation's outcome on its own row.
- Limits are Google's quota per Cloud project (operations in a sliding 24 hours, by access level:
  Explorer 2,880 against production accounts, Basic 15,000, Standard unlimited; GA0.1), rate limits
  per customer and per project (Keyword Planner's idea and metric calls 1 a second per customer), and
  `QuotaError` answers (`RESOURCE_TEMPORARILY_EXHAUSTED`, `RESOURCE_EXHAUSTED`) whose
  `quotaErrorDetails` carry a `retryDelay` (GA0.3); without one, back off exponentially with jitter.
  Each search request is one operation (its next pages are free); each mutate operation is one.
  Operations are counted in the module, shared by every service, and the services slow down before
  the quota is used, not after. The access level is a setting, so the count knows its limit.
- The module's network permission names only Google's hosts (`googleads.googleapis.com`,
  `oauth2.googleapis.com`, and the hosts preview images and YouTube thumbnails come from; checked in
  GA2).
- Each milestone ends runnable, with tests, a CHANGELOG entry and the README updated.
- The README never names milestone numbers: it moves out (GA18) and this file stays behind.

---

# GA0 — Access: first find out what is possible

Research and hand checks only; no code. The findings are written here, and the decisions above are
changed if they need to be. **If campaign management through the Google Ads API is not open to a new
project, stop here** and agree a new plan before GA1. *It is open; the plan goes on.*

Sources (read 7 December 2026): Google Ads API docs `api-policy/developer-token`,
`api-policy/access-levels`, `deprecations`, `sunset-dates`, `best-practices/test-accounts`,
`best-practices/quotas`, `best-practices/rate-limits`, `oauth/overview`, `oauth/service-accounts`,
`oauth/single-user-authentication`, `rest/auth`, `rest/examples`, `change-event`, `change-status`;
Google Identity `oauth2#expiration`; and the v26 REST discovery document
(`https://googleads.googleapis.com/$discovery/rest?version=v26`, revision 20261118).

- [x] GA0.1 Developer tokens. TODO-web-analytics decision 5 records that Google ended developer
  tokens on 9 September 2026 and closed `UploadClickConversions` to new projects. Find out what
  replaced the developer token for the Google Ads API (campaign management, reporting, Keyword
  Planner), what access level a new project gets (test, basic, standard), what each allows (daily
  operations, accounts not under the token's manager, Keyword Planner), and what review is needed and
  how long it takes.
  **Found:** developer tokens were sunset on 9 September 2026. **API access now belongs to the Google
  Cloud project** that owns the OAuth client or the service account. The `developer-token` header is
  optional and ignored, and "a future major version" will reject it (no date): the module never sends
  it. A manager account is no longer needed to use the API, only to reach many accounts. Levels:
  - *Test*: given when the API is enabled; test accounts only, 15,000 operations a day. A production
    account answers `AuthorizationError.CLOUD_PROJECT_NOT_APPROVED_FOR_PRODUCTION` (v25 on).
  - *Explorer*: applied for on the Cloud Console's Google Ads API overview page; automated review,
    approved in most cases. Production accounts at 2,880 operations a day (test 15,000). Blocks
    Keyword Planner (`KeywordPlanIdeaService` and the plan services), `ReachPlanService`,
    `AudienceInsightsService`, account creation and linking, user management and billing.
  - *Basic*: needs **brand verification** of the project first, then an automated review in minutes;
    15,000 operations a day, Keyword Planner allowed.
  - *Standard*: a manual audit (about 10 business days); unlimited operations, per-feature rate
    limits remain.
  No restriction on accounts outside a manager is stated. Known issues on the access page: a project on
  the free trial or with billing suspended may be refused Explorer or Basic; a project upgraded after
  9 September may get `AUTHORIZATION_ERROR` on production calls (Google's workaround: a new project).
  Closed to new projects, and not needed here: Customer Match and offline click conversions (both
  moved to the Data Manager API, which Visits uses), and new Smart campaigns (from 23 September 2026).
  **For this plan:** the agency needs at least Explorer for a client's real account, and Basic for
  Keyword Planner (GA14) and to manage more than a few accounts (2,880 operations a day is a few
  thousand rows of mirror reads and writes). The module stores the project's access level as a
  setting and says plainly when a call is refused for it.
- [x] GA0.2 Authentication: an OAuth user (a person of the agency, refresh token) or a service account
  (added as a user of the manager account, no consent screen). Which works against a manager account
  and its clients, which needs app verification for the `adwords` scope, and how long refresh tokens
  last for an unverified or "testing" app. The module prefers whichever needs no person to sign in
  again.
  **Found: a service account, which Google recommends** for an application managing accounts its
  owner already has access to. It is added in Google Ads (Admin › Access and security › Users) by its
  email, at any level but *Email only*; Admin is not given by default and is not needed. Added to the
  manager account, it reaches every client under it (roles are inherited down the hierarchy), with
  `login-customer-id` set to the manager's id. One email can be added to at most 20 accounts directly,
  so the agency adds it to its manager only. No domain-wide delegation and no `sub` claim: the JWT is
  signed as Visits' `google.js` signs its own (RS256, `iss` = the account's email, scope
  `https://www.googleapis.com/auth/adwords`, the only scope the API has, read and write alike).
  The OAuth fallback: a refresh token for one person of the agency. Generating it now needs a passkey
  (and "a 7-day security delay may apply" to a new one). An app left in *Testing* status gets refresh
  tokens that expire in 7 days, so the fallback needs the OAuth consent screen published; whether
  `adwords` is a sensitive scope needing Google's review was not stated in the pages read and is
  checked on the consent screen when someone uses the fallback. Refresh tokens also end after six
  months unused. The module prefers the service account; the card says so.
- [x] GA0.3 Which API surface: the REST interface (`googleads.googleapis.com/vNN/customers/…`,
  `googleAds:searchStream`, `…:mutate`) is what a JavaScript module without gRPC can use. Check that
  every service this plan needs has a REST form: GAQL search, mutates with `validateOnly` and
  `partialFailure`, the batch job service, `listAccessibleCustomers`, Keyword Planner, change events,
  recommendations, policy exemptions.
  **Found: all of them have a REST form** (v26 discovery document): `POST customers/{id}/googleAds:search`
  (pages of 10,000) and `:searchStream`; `POST customers/{id}/googleAds:mutate` (`mutateOperations`,
  several resources) and per resource `…/{resource}:mutate`, whose bodies take `validateOnly` and
  `partialFailure` (the error comes back in `partialFailureError`); `GET customers:listAccessibleCustomers`;
  `batchJobs:mutate`, `:addOperations`, `:run`, `:listResults`; `customers/{id}:generateKeywordIdeas`,
  `:generateKeywordHistoricalMetrics`, `:generateKeywordForecastMetrics`; `recommendations:apply`,
  `:dismiss`, `:generate` (this module uses none of them, decision 13) and the
  `recommendation_subscription` resource (auto-apply, read by GAQL: GA4.5); policy exemptions as
  `policyValidationParameter.exemptPolicyViolationKeys` on an ad group ad operation and
  `exemptPolicyViolationKeys` on an ad group criterion operation. `change_status` reaches back 90 days
  and `change_event` 30, each query with a `LIMIT` of at most 10,000 and a change taking up to three
  minutes to show; `change_event` misses changes made in Google Ads Editor. `customer` has
  `testAccount`, `autoTaggingEnabled`, `finalUrlSuffix`, `trackingUrlTemplate`, `timeZone`,
  `currencyCode` and `manager`. Base URL `https://googleads.googleapis.com/v26/`; headers
  `Authorization: Bearer …` and `login-customer-id` (digits only) when reaching a client through a
  manager. Google recommends its client libraries, all gRPC but Perl's; REST is fully supported.
- [x] GA0.4 Where hand checks run. **Decided (7 December 2026): no test accounts; hand checks run
  on a real client account, with `validateOnly` for changes.**
  **Found:** Google's test manager sign-up (`ads.google.com/nav/selectaccount?sf=mt`, from
  `best-practices/test-accounts`, and the older `ads.google.com/um/Welcome/?sf=mt`) did not show the
  red "Test account" label on *Confirm your business information*, on a first try or when opened
  again. Google's API team (forum, 2022): no
  label means a production account, so nothing was submitted. Test accounts would not have shown
  metrics, recommendations or Keyword Planner answers anyway.
  **So:** the Cloud project applies for **Explorer** before the first hand check against Google (Test
  access reaches only test accounts), and GA1.2's access-level setting starts at explorer. Hand
  checks use one real client account of the agency's, chosen for the purpose:
  - reading (mirror, reports, change history, recommendations): that account as it is;
  - every change: first with `validateOnly: true`, which Google checks fully (policy too) and creates
    nothing; the module's *Check with Google* (GA8.6) is that call;
  - a real launch (GA9), only when a check needs one: created **paused**, as everything is (decision
    5), so it spends nothing, then removed. Never enabled in a hand check;
  - Keyword Planner (GA14): needs Basic; checked when the project has it.
  **Set up (7 December 2026):** a new Cloud project, Google Ads API enabled, **Explorer** granted
  (shown on the Cloud Console's Google Ads API overview page); a service account with a JSON key,
  added to the hand-check account with Standard access. The account's customer id is kept out of the
  repository, with whoever runs the hand checks; the key never leaves that person's machine except
  onto a connection (GA3; a secret field).
- [x] GA0.5 The newest API version and its end date, for decision 14.
  **Found:** v26, released 14 October 2026, sunset November 2027 (v26.2 of 11 November 2026 the latest
  minor). v23 ends February 2027, v24 May 2027, v25 August 2027. v27 is projected for January 2027
  (sunset February 2028). Sunset months are tentative: the sunset can come any day in the month.
- [x] GA0.6 Write the findings into this file (decisions 4 and 14, GA2, the ground rules), and into
  `~/MARKETING_APP_PROPOSAL.md` §10.0, which asks this question.

# GA1 — The module, empty

- [x] GA1.1 `plugins/google-ads` with `package.json` (`@saltcorn/feldspar-google-ads`, private while
  bundled), `feldspar-module.json` (title, description, supplies, permission `net` for Google's
  hosts), `index.js`, `README.md`, `test/`. A line in `plugins/README.md`. `bundled_catalog.rs`
  passes with the new manifest.
  *Done.* The hosts are `googleads.googleapis.com` and `oauth2.googleapis.com`; GA2.6 adds any
  others (preview images, YouTube thumbnails). No core change: `bundled_catalog.rs` passes as it is.
- [x] GA1.2 Module settings: the API base URL and OAuth token URL (for tests), API version, the OAuth
  client id and secret (only for the OAuth fallback; nothing for a service account), the Cloud
  project's access level (test, explorer, basic, standard: GA0.1), the manager account's customer id
  (`login-customer-id`), the spend approver roles
  (decision 6), and the names of the marketing module's tables it reads (`mk_results`,
  `mk_param_results`, `mk_briefs`, `mk_properties`) as `reads`.
  *Done,* in `settings.js`. Choices made here:
  - The access level is a select and defaults to explorer. `settingsOf` gives its daily operations
    too (`ACCESS_LEVELS`), for GA2.4.
  - The customer id is taken with or without dashes and kept as ten digits.
  - Spend approver roles are **role ids**, with commas between. Role 1 is dropped, since admins
    approve anyway. GA11.2 checks that the ids are roles.
  - The OAuth client id must end in `.apps.googleusercontent.com`.
  - The token address may have a path. The API address is a host only.
  - The service account's key is not a setting. It belongs to a connection (`ga_connections`,
    GA3), as Visits keeps its key on a destination.
- [x] GA1.3 Installs on a scratch instance next to the Marketing module; the card shows what it reads.
  A hand check, as MA0.3.
  *Done by hand (7 December 2026)* with the checkout's binary of 4 December, which predates only the
  permission-request change. Steps:
  - Marketing installed from npm (`@saltcorn/feldspar-marketing` 0.1.1, which has
    `mk_param_results`).
  - Google ads installed from the bundled catalog. It loads with no issues and with its two hosts
    granted. It reads no tables until its settings are saved.
  - After saving the settings, `reads` lists `mk_results`, `mk_param_results`, `mk_briefs` and
    `mk_properties`, and the saved client secret comes back as `••••••••`.

# GA2 — The Google Ads API client

- [x] GA2.1 `gads.js`: a connection is `connection(settingsOf(config), credentials)`. Access tokens
  from a refresh token, or from a service account's signed JWT (as Visits' `google.js` signs its own,
  copied), cached until a minute before they end. The header `login-customer-id` when the account is
  reached through the manager; no `developer-token` header (GA0.1). The token is never in a URL or a
  message.
  *Done.* Credentials are the key's JSON (object or text) or `{ refresh_token }`. Tokens are kept
  per worker, keyed by token address and credentials, and calls at the same moment share one
  request. A 401 renews the token once; nothing was done, so even a write goes again.
  `login-customer-id` is the settings' manager, or the call's own `login` (`null` for none; GA3's
  accounts know which manager they are under). Operations are counted only once a token is in hand.
- [x] GA2.2 Reading: GAQL through `searchStream`, with the fields a query needs built from a list
  per resource (so a test can check the query), dates in the account's time zone, and results as
  plain objects with micros kept as integers (Google gives `int64` as strings).
  *Done,* in `gaql.js` (`FIELDS` for customer, customer_client, campaign, campaign_budget, ad_group,
  ad_group_ad, ad_group_criterion, conversion_action; `METRICS`). Also `search` page by page, for a
  caller that wants rows as they come.
  - Rows are in GAQL's snake_case names. int64 is a number when it is a metric, micros, or listed
    (`customer_client.level`); ids stay text.
  - Google leaves out default values, so a field asked for and missing is filled in: a metric 0, a
    listed flag false, else null.
  - Every field is checked against v26's, recorded from the discovery document
    (`test/fixtures/fields-v26.json`, by `scripts/fields-from-discovery.mjs`). Campaigns' dates are
    `start_date_time` and `end_date_time`: v23 renamed them.
- [x] GA2.3 Errors: Google's `GoogleAdsFailure` with each error's code (`errorCode` kind and value),
  message, the field path, `requestId`, and policy findings kept on the thrown error, the message
  first; the token never in it. Transient errors (`INTERNAL_ERROR`, `TRANSIENT_ERROR`,
  `RESOURCE_TEMPORARILY_EXHAUSTED`, HTTP 503) retried with backoff; the rest are not. Writes are
  retried only where Google says nothing was done.
  *Done.* Also `DEADLINE_EXCEEDED`, and an error that is the last part of a stream (HTTP 200), so a
  broken stream is not taken for all the rows. Writes are retried on quota errors, a 429, and
  `databaseError.CONCURRENT_MODIFICATION`, not on `INTERNAL_ERROR` (a mutate may be done when it
  comes) nor on no answer. Advice for the common errors is carried over from v1's plugin. Every
  secret (tokens, the client secret, the key and each line of it) is scrubbed from every message.
- [x] GA2.4 Quota (ground rules): operations counted over a sliding 24 hours against the access
  level's limit, shared by every call on the worker; a quota error closes calls until
  `quotaErrorDetails.retryDelay` (or a backoff without one); `CLOUD_PROJECT_NOT_APPROVED_FOR_PRODUCTION`
  and a service refused at the access level said plainly, not retried; a wait of more than a minute throws
  `RateLimited` with `retry_at`, so a service moves on, as MA1.3.
  *Done,* in `quota.js`.
  - From 80% of the limit, calls are spaced up to 10 seconds apart.
  - A quota error with `rateScope` ACCOUNT closes only that account.
  - The backoff without a delay starts at a minute and doubles, with jitter, up to an hour.
  - A call larger than the whole day's limit is refused.
  - The access-level refusals are `SERVICE_ACCESS_DENIED` and `METRIC_ACCESS_DENIED`, from the v26
    enum.
  - The count is in memory. A restarted worker starts at nothing, and Google's refusals correct it.
    Keyword Planner's 1 a second per customer is GA14's.
- [x] GA2.5 Writes: `mutate` per service and `googleAds:mutate` for several resources in one request
  with temporary resource names (negative ids), so a campaign, its budget and its ad groups are made
  together; `validateOnly`; `partialFailure` with each operation's error matched back to it. Logged
  through `ga_changes` (GA11.1); the client refuses a write without the change log, as MA1.5.
  *Done.* The change log's interface, for GA11.1:
  - `begin(change)` gets customer, service, operations, partial_failure, login, object, who,
    before and after.
  - `end(handle, outcome)` gets `{ ok: true, operations: [each operation's outcome], request_id }`,
    or `{ ok: false, outcome: "refused" | "unknown", error }`.
  - GA11.1 writes one row per operation from them.
  A `validateOnly` call is not logged, but it is counted against the quota.
- [x] GA2.6 The API version pinned (GA0.5: v26, or v27 if out); the network permission's hosts checked
  (preview images,
  YouTube thumbnails). v1's plugin looked at for anything worth carrying over (decision 1).
  *Done.*
  - The version stays v26: v27 is still projected for January 2027 (discovery revision 20261118).
  - The hosts stay the two. The module uploads pictures from its own file store, and never fetches
    an image asset (`tpc.googlesyndication.com`) or a YouTube thumbnail (`i.ytimg.com`). The
    browser shows those, so they are content-security suggestions for the screens and portal
    (GA16.4), not network permissions.
  - v1's plugin is `github.com/saltcorn/google-ads` (MIT, last commit 2 December 2026), a table
    provider over GAQL with OAuth sign-in. Carried over: its plain advice per error code, `quote`,
    and the account-time-zone days. Not carried over: the table provider, configuration and
    OAuth routes, for the reasons in decision 1.
- [x] GA2.7 Tests against the fake server: paging and streaming, an expired access token renewed, each
  error kind, a quota answer, a partly failed mutate, a token never in an error.
  *Done.* `test/fake-google-ads.mjs` is the API and the token address. It checks JWT signatures,
  claims and the scope, the OAuth client, the version in the path, no token outside the header, no
  `developer-token`, and the `login-customer-id` form. There are 30 tests in `gads.test.mjs`,
  `gaql.test.mjs` and `quota.test.mjs`.
  `scripts/hand-check.mjs` checks the same client against real Google: the accounts the key reaches,
  the account, its campaigns' last 7 days, and a budget with `validateOnly`. It is run by whoever
  holds the key, on their machine. **Run by hand (7 December 2026)** with the service account's key
  against the hand-check account, without a manager (`login-customer-id` not needed: the service
  account is a user of the account itself). All four steps worked:
  - `listAccessibleCustomers` answered that one account.
  - The account read: currency GBP, time zone Europe/London, auto-tagging on, not a manager, not a
    test account, no tracking template or final URL suffix (left out by Google, filled in as null).
  - Campaigns over the account's last 7 days: none.
  - A campaign budget with `validateOnly` was accepted, and nothing was made.
  - 4 operations counted. Explorer access reaches the account.

# GA3 — Clients, connections and accounts

- [x] GA3.1 Tables: `ga_clients` (name, contact, monthly spend limit, daily budget limit, target cost
  per conversion, target return on ad spend, currency, notes; brand terms, for GA8.5),
  `ga_connections` (name, kind, refresh token or key as a secret, the Google user or service account,
  scopes, last checked, problem), `ga_accounts` (customer id, name, client, connection, manager it is
  under, currency, time zone, status, auto-tagging, tracking template, final URL suffix, auto-applied
  recommendations, test account), and `ga_alerts` (GA13.1's table, here so GA3.3 can raise alerts).
  *Done,* in `tables.js`, all admins' only (the portal's read rules come with GA16).
  - Money is in micros, and the columns say so in their names (`monthly_spend_limit_micros`, …).
    The screens (GA12) show and take currency units.
  - The key or refresh token is one secret field, `credentials`; `kind` is worked out from it.
  - `ga_accounts` also keeps `login_customer_id` (the top manager its calls go through, empty when
    reached directly), `is_manager`, `hidden`, `billing` (GA3.3), `reachable`, `problem`, `seen_at`
    and `checked_at`. `auto_applied_recommendations` is a column now and is filled by GA4.5.
- [x] GA3.2 Discovery: adding a connection lists the accounts it reaches (`listAccessibleCustomers`,
  then the manager's `customer_client` hierarchy), as rows without a client. An admin gives each a
  client. Done by the `health` service when a connection is added or changed, or *Look again* ticked.
  Manager accounts under the manager are walked; only client (non-manager) accounts get a client.
  *Done,* in `connections.js` (`discover`, `applyDiscovery`).
  - Each account is asked for its `customer_client` rows at levels 0 and 1, and each open manager
    among them is walked the same way, through the top manager, up to six levels.
  - An account reached both directly and under a manager is called directly.
  - An account Google has not enabled (`CUSTOMER_NOT_ENABLED`) is a row with status `NOT_ENABLED`.
  - Nothing is marked as gone unless every list was read.
  - A manager given a client is a problem on its row, and an alert.
- [x] GA3.3 A `health` service: the credentials checked daily (a refresh that fails, a revoked grant,
  a service account removed), each account's status (suspended, cancelled), billing set up, and
  accounts no longer reached. Each problem written to its row and raised as an alert (GA13).
  *Done.*
  - Each check signs in afresh, so a deleted key or a revoked grant is seen the same day. A refresh
    token whose grant lacks the `adwords` scope is refused. (A removed service account shows as
    accounts no longer reached, or reaching none.)
  - Accounts with a client are read: `customer` (status, auto-tagging, tracking template, final URL
    suffix) and `billing_setup` (approved, approved_held, pending or none; an ended set-up does not
    count). That is two operations an account a day. A billing read Google refuses leaves billing
    empty, with no alert.
  - An account given a client is read within a minute.
  - Connection alerts: credentials, access_level (Test access), reach (no account), manager (not
    the settings' manager), lists_refused.
  - Account alerts, for accounts with a client only: account_status, billing, manager_client,
    account_read, unreachable.
  - Auto-tagging off is kept on the row; its alert is GA13's.
  - Google down or its quota: the connection says so and is left for 15 minutes.
- [x] GA3.4 The card and README explain the agency's Google setup: a manager account, each client's
  account linked under it, a Cloud project with the API and its access level applied for (Explorer
  at least, Basic for Keyword Planner and more than a few accounts; brand verification first), a
  service account added to the manager, and why the credentials are not Visits' (GA0.1, GA0.2).
  *Done:* the README's "What the agency needs from Google", in six steps, and "Connections, accounts
  and clients"; the card's supplies. Menu paths not checked in GA0 (linking an account, brand
  verification) are left out rather than guessed.
- [x] GA3.5 Tests: discovery of a two-level manager tree, credentials refused, a suspended account, an
  account no longer reached.
  *Done:* `test/connections.test.mjs` (10 tests) and `test/tables.test.mjs` (the manifest against the
  code); 49 tests in all. `scripts/hand-check.mjs` now also walks the accounts and reads billing as
  the health service does. Not yet installed on a scratch instance.
  **Run by hand (7 December 2026)** against the hand-check account, without a manager:
  - Discovery found the one account, directly (no `login-customer-id`): ENABLED, GBP,
    Europe/London, not a manager. The listing was complete.
  - Reading it as an account with a client worked at Explorer access, `billing_setup` included:
    billing `approved`, auto-tagging on, no tracking template or final URL suffix.
  - 8 operations in all for the whole script.

# GA4 — The mirror

- [x] GA4.1 Tables `ga_campaigns` (type and subtype, status, serving status, budget, bidding strategy
  and targets, networks, start and end, final URL suffix, tracking template), `ga_budgets` (shared
  too), `ga_bidding_strategies` (portfolio), `ga_ad_groups`, `ga_ads` (type, the headlines and
  descriptions, final URLs, policy summary and approval status, ad strength), `ga_asset_groups`
  (Performance Max), `ga_assets` (text, image, YouTube video, sitelink, callout, structured snippet,
  with where each is linked and its performance label), `ga_keywords` (text, match type, status,
  bids, quality score and its parts), `ga_negatives` (on campaigns and ad groups, and the shared
  negative lists with their members), `ga_conversion_actions`, `ga_labels`. Each with the plain fields
  a report groups by, the whole object as JSON, and whether Google still has it.
  *Done,* in `tables.js`. Choices made here:
  - Every mirror table has the same columns besides its own: account, customer id, resource name
    (unique), Google's id, `data` (the whole row, in GAQL's names), `at_google`, `read_at` and
    `gone_at`. Rows are never deleted.
  - A parent is a reference with its resource name beside it (`campaign`, `campaign_resource`): a
    row read before its parent is linked when the parent is written.
  - Assets and where they are used are two tables, `ga_assets` and `ga_asset_links` (`level`:
    account, campaign, ad_group, asset_group, ad).
  - **Found (v26 discovery document):** `asset_group_asset` has no performance label any more. The
    label of an ad's asset comes from `ad_group_ad_asset_view`, read into `ga_asset_links` as level
    `ad`. A responsive search ad's headlines carry theirs too, kept in `ga_ads.headlines`.
  - Shared lists are `ga_shared_sets` (every type) and `ga_shared_set_campaigns`. Only keyword
    members are mirrored, as `ga_negatives` of level `list`.
  - Labels on objects are a JSON list of the labels' resource names.
  - `ga_changes` is made now, for GA4.3, with only the columns GA4.3 writes. GA11.1 adds the
    columns of the module's own writes (added in GA6.3, when uploading a picture became the first
    write).
  - `ga_accounts` gains `mirrored_at`, `mirror_full_at`, `mirror_problem`, `mirror_changes_to`,
    `history_to` and `mirror_job`.
  - The field lists are in `gaql.js`. `scripts/fields-from-discovery.mjs` now records every
    resource the mirror reads, and the fixture was regenerated from the same revision (20261118,
    3640 fields).
- [x] GA4.2 A `sync` service: per account, what changed since the last read, from `change_status`
  (90 days back, at most 10,000 rows a query, latest change per resource only, GA0.3; *unchecked*:
  whether it covers every resource above); a whole read
  once a day to notice what has gone. Accounts are spread over the interval so a large one does not
  starve the others; a stopped read goes on from where it was.
  *Done,* in `mirror.js` and `sync.js`.
  - **Found (v26 discovery document):** `change_status` covers campaigns, budgets, ad groups, ads,
    ad group and campaign criteria, shared sets, campaign shared sets, assets, customer, campaign
    and ad group assets, and asset groups. It does **not** cover portfolio bidding strategies,
    conversion actions, labels, shared criteria, asset group assets or recommendations. Those are
    read by the daily whole read only.
  - **Found (Google's change-status page):** a filter on the date (and optionally the time) within
    90 days and a `LIMIT` of at most 10,000 are required. The page's examples use `DURING`. The
    module writes `>= 'YYYY-MM-DD HH:MM:SS' AND <= …`; **Google takes it** (hand check, 8 December
    2026).
  - A whole read is one search per kind (21 operations), daily. A changes read is `change_status`
    plus one search per kind changed (by `resource_name IN`, 200 names a search). It runs every 15
    minutes, or every hour at Test or Explorer access.
  - A changes read starts 10 minutes before the last one ended, since Google takes up to three
    minutes to list a change. 10,000 changes turns it into a whole read.
  - Ads whose review is in progress are read again at every changes read (GA4.4).
  - A turn is at most four searches per account. Accounts in the middle of a read go first, then
    the longest waiting.
  - A whole read's progress is kept on the account's row (`mirror_job`), so it goes on after a
    restart too. A changes read starts again.
  - Google's quota or no answer leaves the read where it was. A refusal stops the read and is
    written in `mirror_problem`. A refused optional part (recommendations, ad asset labels, the
    history) is noted, and its tables are not marked gone.
- [x] GA4.3 Google's change history (`change_event`, 30 days back, not Google Ads Editor's changes)
  read too: a change made in the Google Ads web
  interface, by Google's auto-applied recommendations, or by another tool appears in `ga_changes`,
  marked as made outside, with who made it as Google says.
  *Done,* in `history.js`.
  - It runs at the end of every read: 29 days back the first time, then from the last read less 10
    minutes. It is ordered by time with `LIMIT 10000`, and a full answer goes on from its last
    event.
  - Each event is kept once (`ga_changes.event` is unique), with `origin` outside, `who` (Google's
    `user_email`), `client_type`, the changed fields, before and after, and the time in UTC
    (Google's is on the account's clock).
  - An event made through the API by the connection's own service account is the module's own, and
    is not kept. GA11 records the module's writes itself.
  - **Found (Google's change-event page):** the page's samples filter by date only. The time form
    works too (hand check, 8 December 2026): the account's 6 asset creations of 7 December, made
    by Google (`INTERNAL_TOOL`), came back and were kept.
- [x] GA4.4 Ads' policy state kept: approval status, review status, each policy topic with its
  evidence, in words in `refused_because`, so a disapproved or limited ad says why.
  *Done* (`mirror.refusal`). The approval comes first, then each topic that is a finding
  (PROHIBITED, LIMITED, FULLY_LIMITED, AREA_OF_INTEREST_ONLY; DESCRIPTIVE and BROADENING are left
  out), with its evidence: texts, websites, destination texts and mismatches, a landing page's HTTP
  or DNS error and device, and the count of countries a constraint names. The topics are kept as
  JSON in `policy_topics`. Assets get the same. A keyword's `disapproval_reasons` are put in words
  the same way.
- [x] GA4.5 Recommendations (`recommendation`) mirrored into `ga_recommendations`, read-only
  (decision 13), and the account's auto-apply subscriptions (the `recommendation_subscription`
  resource, by GAQL; GA0.3).
  *Done.* `recommendation` goes into `ga_recommendations`, daily. The enabled
  `recommendation_subscription`s go into `ga_accounts.auto_applied_recommendations` (type, status,
  since). Their alert is GA13's.
- [x] GA4.6 Tests: a first read, a change, a deletion, a change made outside, an account that hits its
  quota midway.
  *Done:* `test/mirror.test.mjs` (10 tests; 59 in the module), against the fake Google with one
  account of every kind. The tests:
  - a first read, with parents linked and the history;
  - a changes read that asks only for what changed and the ads in review, with a disapproval in
    words;
  - deletions, by the change list and by the whole read, and a row found again;
  - outside changes kept once, and a full history answer going on;
  - the quota midway, with a restart in between;
  - a refused optional part, and a refusal that stops the read;
  - 10,000 changes, and accounts without a client left alone;
  - the timing, policy words and the account's clock;
  - every query's fields checked against v26.

  `scripts/hand-check.mjs` now mirrors the account into a database in memory, a whole read and then
  a changes read. **Run against Google on 8 December 2026:** the whole read took 22 searches and
  kept 10 rows (2 conversion actions, 7 assets, 1 asset link) and 6 outside changes; the changes
  read an hour on took 2 searches. Every query was accepted, `campaign.resource_name` from ads and
  criteria and the date-time filters included; the account has no campaigns yet, so ads, keywords
  and policy words were not seen with rows. The whole run cost 32 operations. The module is not yet
  installed on a scratch instance with these tables.

# GA5 — Performance history

- [x] GA5.1 `ga_insights`: one row per ad, day and network (Search, Search partners, Display,
  YouTube) — account, campaign, ad group, ad, day (the account's), time zone, currency, cost (micros),
  impressions, clicks, interactions, conversions and conversion value (all conversions and those that
  bid), each conversion action's as plain columns for the actions Visits sends (by name in the
  settings), video views. Performance Max by asset group, with no ad.
  *Done,* in `tables.js` and `insights.js`.
  - Every performance table has the shared columns `platform` (`google`), `client`, `day` (a
    date), `time_zone`, `currency` and a unique `row_key` (the customer, day and Google's ids).
  - Rows link to the mirror and keep `campaign_id`, `group_id` and `ad_id` beside the links.
  - The conversion actions kept as columns come from the setting `conversion_columns`
    (`purchase = Purchase (Visits)`). `tables` is now a function of the configuration, adding
    `conv_<key>` and `conv_<key>_value`. Settings that don't parse add no columns.
  - **Found (v26 field reference):** cost and clicks are not selectable with
    `segments.conversion_action_name`, so those columns come from a second search. They are all
    conversions, so a secondary action such as Visits' upload counts too.
  - Video views are `metrics.video_trueview_views`; there is no `video_views` in v26.
  - Performance Max is read from `asset_group`, which takes metrics and `segments.date` in v26.
    It is not split by network.
- [x] GA5.2 `ga_campaign_days`: per campaign and day, impression share and the share lost to budget and
  to rank (Search and Display apart), budget-limited days. `ga_keyword_days`: per keyword and day,
  cost, clicks, conversions, and the quality score as it was that day.
  *Done.* Impression share is `search_*` and `content_*` (kept as `display_*`). A group Google gave
  nothing for is empty, not 0. `budget_limited` means some share was lost to budget on either
  network; GA13 decides what is worth an alert. The quality score of the day is
  `metrics.historical_quality_score` and its three parts, from `keyword_view`.
- [x] GA5.3 `ga_search_terms`: the search terms report by day, ad group and the keyword it matched,
  with its status (added, excluded, none). Google hides rare terms (*unchecked*: how much); the README
  says so.
  *Done,* from `search_term_view` with `segments.keyword.*`.
  - **Found (Google Ads Help, search terms report):** "Some search terms that don't have enough
    query activity are omitted from the search terms report in order to keep with our standards on
    data privacy." Google gives no figure, and the README says so.
  - v26 also has `campaign_search_term_view` (Performance Max and AI Max) and search term insights.
    They are not read yet.
- [x] GA5.4 Hourly read of yesterday and today; daily read again of the conversion window (30 days by
  default, a setting; *unchecked*: the longest window an account's actions use), because Google
  restates conversions. A repeat replaces the day's rows; a day no longer given is deleted.
  *Done.*
  - **Found (Google Ads Help, conversion window):** a window is "anywhere from 1 to 90 days,
    depending on the source of conversions", with 30 days the default. The setting
    `conversion_window_days` takes 1 to 90. The mirror has each action's window
    (`ga_conversion_actions.click_through_days`) for GA13 to compare against.
  - The recent read runs every three hours, not hourly, at Test or Explorer access, to spare
    operations, as the mirror does.
  - Rows are written by `row_key`. The range's rows not given again (older `read_at`) are deleted.
- [x] GA5.5 Backfill of a new account, in pieces of a week, resumable after a restart, as deep as the
  setting `backfill_months` (*unchecked*: how far back Google gives each report).
  *Done.*
  - **Found (API guide, segmentation):** "Granular date segments (segments.date, segments.week,
    and segments.hour) support a lookback window of up to 37 months." So `backfill_months` takes 0
    to 37, and the default is 13. Google's data-retention page no longer exists (404), and no
    shorter limit was found for search terms or keywords.
  - The backfill starts after the first window read and goes newest first, a week at a time, down
    to the floor (`backfill_months` back, with a day to spare). Its progress is
    `ga_accounts.results_backfill_to`.
- [x] GA5.6 Tests: restated conversions replace the old, a backfill interrupted and resumed, two
  currencies, Performance Max rows without an ad.
  *Done:* `test/insights.test.mjs` (8 tests; 67 in the module). `scripts/hand-check.mjs` now also
  reads 7 days of results with a conversion column. **Run against Google on 8 December 2026:**
  Google accepted all 7 searches, with no `results_problem`. That includes:
  - `segments.conversion_action_name` with `ad_group_ad` and `asset_group`, using a real action name;
  - `historical_*` with `segments.date` on `keyword_view`;
  - `segments.keyword.*` on `search_term_view`;
  - metrics by day on `asset_group`.

  The account has no campaigns, so no rows came back, and the values are not yet seen against the
  Google Ads interface. The whole script cost 39 operations.

# GA6 — The media library

- [x] GA6.1 `ga_media`: a file field in the store `google-ads-media`, the client, kind (picture or
  logo), width, height, size, the checks it passed or failed; `ga_media_uploads`, per account, the
  image asset's resource name (unique on file and account), which is also how an upload is asked for;
  `ga_videos` for YouTube videos by id (title, length, its thumbnail), since Google Ads takes films
  only as YouTube videos. Uploading to YouTube is later.
  *Done.* In `tables.js`, with `ga_media_imports` (GA6.4).
  - `ga_media` also keeps the format, MD5, whether a GIF moves, the shapes it fits by Google's
    names (`fits`), and which file and kind its checks are of, so a new file or kind is checked again.
  - `ga_videos` takes an id or a YouTube address. Its title comes from an account's video asset of
    it, once the mirror has one. The thumbnail is YouTube's still's address, for the screens; the
    module fetches nothing from YouTube (GA2.6). **Length and shape are a person's to give**:
    neither Google Ads nor oEmbed says, and the YouTube Data API needs a key of its own. Performance
    Max wants at least 10 seconds, so GA10 will check the length when it is given and warn when not.
  - The service is `media` (`media.js`).
- [x] GA6.2 Checks before upload against Google's specifications: formats, file size, and the shapes
  Display, Performance Max and Demand Gen take (landscape 1.91:1, square 1:1, portrait 4:5; logos 1:1
  and 4:1), with each one's minimum size (*unchecked*: today's numbers). A picture that fits no shape
  its ad needs is refused there. `probe.js` copied from Meta ads.
  *Done* (`checks.js`, `probe.js`). Checked on 8 December 2026 against the Performance Max asset
  requirements of the API, the Ads policy page on image formats (answer 10347108) and the Demand Gen
  image specifications (answer 17140672):
  - Landscape `MARKETING_IMAGE` 1.91:1 from 600 × 314; square 1:1 from 300 × 300; portrait 4:5 from
    480 × 600; square `LOGO` from 128 × 128; `LANDSCAPE_LOGO` 4:1 from 512 × 128. 5120 KB at most,
    taken as 5,120,000 bytes, as Google's own sample query does.
  - New since the plan: **tall portrait** (`TALL_PORTRAIT_MARKETING_IMAGE`, 9:16 from 600 × 1067),
    for Demand Gen; it is in v26's `AssetFieldType`.
  - Within 1% of a ratio, as Google's reference says of responsive display ads. Google checks the
    shape only when a picture is linked to an ad (`ASPECT_RATIO_NOT_ALLOWED`), so the module checks
    it first.
  - JPEG, PNG and GIF; an animated GIF is refused (`ANIMATED_NOT_ALLOWED`). `probe.js` is Meta's cut
    to pictures, with a GIF's blocks walked to tell whether it moves.
  - Google's pages disagree on two things: Demand Gen's square logo is 128 in one table and 144 in
    another (128 is used), and the policy page lists PNG and JPG while the API page adds GIF (GIF is
    taken). Demand Gen's 150 KB logo limit is for uploaded display ads, not image assets.
  - `fitFor(media, shapes)` is for the launch builders (GA9, GA10): refused when it fits none of the
    shapes the ad needs, a warning naming those it misses.
- [x] GA6.3 Pictures uploaded as image assets (`AssetService`, the bytes in the request), giving a
  resource name; an asset Google already has (the same bytes) is reused.
  *Done.*
  - `assets:mutate` with `imageAsset.data`, base64 in JSON (v26's discovery: `format: byte`).
  - Google keeps one image asset per picture in an account. The same bytes under the same name come
    back as the asset it has. Under another name, Google refuses with
    `assetError.CANNOT_MODIFY_ASSET_NAME`. The docs say the new name is "dropped silently", and
    the forum says the error; the module handles both. On the error it asks again with the name of
    the mirror's asset of the same size and dimensions; until the mirror has that asset, it waits.
  - Names are the library's name and the start of the MD5, so two pictures never clash on a name.
  - The module does not send bytes an account already has from another library row.
  - Uploading is the module's first write, so **GA11.1's change log is brought forward**:
    `changes.js` writes `ga_changes` rows with `origin` `module` (new nullable columns: `status`,
    `service`, `request`, `answer`, `request_id`, `login_customer_id`, `ended_at`), one per operation.
    A picture's bytes are never kept. GA11.1 has what is left: the screens, and `who` for a person.
  - Uploads are not checked with `validateOnly` first: an image asset spends nothing and is not
    served until an ad uses it. The hand check uses `validateOnly`, so nothing is made in the real
    account.
- [x] GA6.4 Importing the image assets already in an account, the assets of existing ads, and the
  images of a brief (`mk_briefs.images`).
  *Done*, with no call to Google:
  - An account's assets come from the mirror, which reads every asset, those of its ads included.
  - **Pictures come in without their files** (decision taken here, after GA2.6): Google keeps them
    on `tpc.googlesyndication.com`, not one of the module's hosts. Each comes in ready at its
    account, checked from what Google says of it. A picture Google uses as a `LOGO` or
    `LANDSCAPE_LOGO` comes in as a logo. To use one in another account, a person gives its row a
    file.
  - Bringing the bytes in would mean adding that host to the network permission, which an admin
    must grant on upgrade. That is for later, if asked.
  - YouTube video assets become `ga_videos`.
  - A brief's images are written to the store. The client's picture with the same bytes is not kept
    twice.
  - An account import waits for the mirror's first whole read.
- [x] GA6.5 Tests: a picture, a logo, a picture that fits no shape, an import.
  *Done.* `test/media.test.mjs`, 9 tests, with an in-memory file store (`test/fake-files.mjs`, Meta's)
  and pictures made byte by byte (`test/media-files.mjs`):
  - probing;
  - every shape, and pictures that fit none;
  - the change log;
  - YouTube ids;
  - uploads with the same bytes and another client's file;
  - Google's asset under another name, and a new file;
  - a picture Google refuses;
  - an account import and a brief import;
  - videos.

  `scripts/hand-check.mjs` adds a plain 1200 × 628 PNG, checked, and its upload checked with
  `validateOnly`. **Google takes it** (hand check, 8 December 2026): the PNG fits
  `MARKETING_IMAGE` and `assets:mutate` answers the `validateOnly` upload with no error. A full run
  of the script costs 40 operations.

# GA7 — Tracking and conversion actions

- [x] GA7.1 Auto-tagging, the account's tracking template and final URL suffix read into
  `ga_accounts`; `tracking.js` says what is wrong: auto-tagging off, a suffix missing or not WA7.3's, a
  tracking template that would drop or rewrite the `utm_` parameters.
  *Done.*
  - The health service already read the three into `ga_accounts` (GA3).
  - The service `tracking` (`tracking.js`) checks each account the mirror reads, daily and after
    each whole read.
  - A campaign's suffix is its own, or else the account's, and is checked against WA7.3's
    parameter by parameter. Other parameters are left alone, and encoded braces are taken.
  - An ad's or asset group's own suffix replaces the campaign's, so those are checked too.
  - A template must contain `{lpurl}` (or one of its forms), and must not set `utm_` parameters of
    its own.
  - **Where problems go:** on the rows (`tracking_problem` on `ga_accounts` and `ga_campaigns`), and
    in one `tracking` alert per account, which names enabled campaigns only.
- [x] GA7.2 The final URL suffix set on every campaign the module makes (decision 10); a launch
  without it cannot be saved. Setting it on an existing account or campaign is a change a person asks
  for, logged.
  *Done*, for what exists before GA8:
  - `launchProblems` and `suffixFor` are for GA8's launches.
  - A person asks for a change by adding a row to `ga_tracking_fixes`: auto-tagging on, or a suffix
    on the account, a campaign or a Performance Max asset group. Left empty, the suffix is Visits'
    own, keeping the old suffix's other parameters.
  - Each fix is checked by the module, then by Google (`validateOnly`), then sent through
    `googleAds:mutate` and logged in `ga_changes` with who asked (`user <id>`).
  - **What a fix can change:** its update mask names only `autoTaggingEnabled` and `finalUrlSuffix`.
    Templates stay a person's to change.
  - The account is checked again at once after a fix.
- [x] GA7.3 Performance Max: the asset group id in the suffix through a custom parameter
  (*unchecked*: which ValueTrack parameters Performance Max fills, and whether `{_assetgroup}` can be
  set per asset group), which Visits keeps (`keep_params`) and the link reports in
  `mk_param_results`. The README says how to name it in Visits' settings.
  *Done, without a custom parameter.* Checked on 8 December 2026 against the API's Performance Max
  ValueTrack page:
  - Performance Max fills `{campaignid}`, `{assetgroupid}`, `{network}` (always `x`), `{device}`,
    `{gclid}` and `{lpurl}`.
  - It does not fill `{adgroupid}`, `{creative}`, `{keyword}`, `{matchtype}` or `{placement}`.
  - So a Performance Max campaign's suffix is WA7.3's plus `&assetgroup={assetgroupid}`, which is
    what `docs/tutorial-visits.md` already says. Its `utm_content` and `utm_term` are not asked for.
  - Asset groups can have their own suffix and custom parameters (v26), but neither is needed.
  - The README says to add `assetgroup` to Visits' *URL parameters to keep*.
- [x] GA7.4 Conversion actions (decision 11): per campaign, the actions it bids on, whether each is of
  the import-from-clicks kind, primary, and when it last received a conversion. Shown as a sentence
  ("this campaign bids on `purchase`; last received 2 days ago").
  *Done.*
  - **How a campaign's actions are found** (the campaign goals page): the account's enabled primary
    actions in each category and origin whose `campaign_conversion_goal` is biddable, plus its custom
    goal's actions, primary or not.
  - **The mirror reads three more kinds daily** into new tables: `ga_campaign_goals`,
    `ga_goal_configs` and `ga_custom_goals`.
  - **When each action last received a conversion:** read from `metrics.conversion_last_conversion_date`
    and `…_last_received_request_date_time`, into `ga_conversion_actions`.
  - **Each campaign's conversions by action in the last 30 days:** read from `segments.conversion_action`.
  - These are the service's two searches an account a day.
  - **The sentence** is `conversions_note`, for example `Bids on "purchase" (last received 2 days
    ago, 12 in the last 30 days).`
  - **Problems:** bidding on conversions with no action to bid on, or an action that received
    nothing for 7 days (Google's "no recent conversions" is a week).
  - **Visits' actions** (a new setting, *Conversion actions Visits sends to*; empty means the
    columns' actions) must be at the account, `UPLOAD_CLICKS`, and primary.
  - **Alerts:** one `conversions` alert per account.
- [x] GA7.5 B2B stages (proposal §10.3): with an action per stage (`lead`, `qualified`,
  `opportunity`, `won`), a suggestion of which should be primary for each campaign, given how many
  arrive a month (*unchecked*: Google's current minimum for conversion-based bidding).
  *Done.*
  - `ga_clients.conversion_stages` names the action of each stage, first stage first.
  - Each campaign's `stage_suggestion` is the furthest stage with 30 conversions or more in the
    last 30 days, or else the stage with the most.
  - **The 30:** Google's Target CPA page (answer 6268632, 8 December 2026) asks for 30 conversions
    in 30 days to judge a target, and for 30 a month for steady results. It is guidance, not a gate:
    Google lets a campaign bid with fewer, so 30 is a constant (`MIN_MONTHLY`), not a refusal.
  - A change to the stages writes the suggestions again from what was read, without calling Google.
- [x] GA7.6 Tests: each tracking problem, a launch without the suffix refused, an action not primary,
  an action that received nothing.
  *Done.* `test/tracking.test.mjs` has 8 tests:
  - the tagging problems;
  - a launch without the suffix;
  - what a campaign bids on, an action not primary, and one that received nothing or never did;
  - the stages;
  - the service's rows, alerts, and when it reads again;
  - fixes refused by the module, refused by Google's check, and sent and logged;
  - the service's searches naming only fields of v26.

  The mirror test reads the goals. `scripts/hand-check.mjs` runs the tracking check (its two
  searches and the goals the mirror read) and checks the account's fix with `validateOnly`.
  **Google takes them** (hand check, 8 December 2026). Google answered all of these with no error:
  - the three goal kinds;
  - the metrics on `conversion_action`;
  - the counts query;
  - the account's fix, checked with `validateOnly` (`customerOperation`, update mask
    `autoTaggingEnabled,finalUrlSuffix`).

  The account has no campaigns, so no goal rows came back. Two things learned:
  - **"Never received" comes as the epoch** on the account's clock (`1970-01-01 01:00:00`), not
    empty. It is now read as never, with a test.
  - Google gives its YouTube actions the type `UNKNOWN` in v26. Named as Visits' actions, they are
    rightly said not to be imports from clicks.

  A full run of the script costs 46 operations.

# GA8 — Launches: Search

- [x] GA8.1 Tables `ga_launches` (client, account, name, type, goal, budget, bidding strategy and
  target, networks, locations and languages, schedule, status: draft, approved, publishing,
  published, failed, live, ended; who approved and when, and the version approved),
  `ga_launch_groups` (an ad group, or an asset group for GA10), `ga_launch_ads`, `ga_launch_keywords`
  (text, match type, ad group or campaign, negative or not) and `ga_launch_assets` (sitelinks,
  callouts, structured snippets, pictures, logos, at campaign or group level). Problems and Google's
  objections on the rows. App campaigns are refused (decision 3).
  *Done,* in `tables.js`, with `launches.js` (the service `launches`).
  - `ga_launches` has: goal (`sales`, `leads`, `traffic`); a daily budget in micros; bidding, one of
    `MAXIMIZE_CONVERSIONS` (optional target CPA), `MAXIMIZE_CONVERSION_VALUE` (optional target ROAS),
    `MAXIMIZE_CLICKS` (optional ceiling) or `MANUAL_CPC`; search partners and display expansion, off
    by default; locations, excluded locations and languages as Google's constant ids; location
    presence; first and last day and hours in the week; `eu_political_ads`; `negative_lists`;
    `final_url_suffix` (Visits', set by the service).
  - **Found:** Google asks every new campaign `containsEuPoliticalAdvertising` (v26). A launch
    leaves it empty until a person answers; empty is an error.
  - The module's problems are one list on the launch (`problems`), each naming its table, row and
    field; Google's objections are on each row (`google_problems`). `ga_launch_groups` are ad groups
    only: asset groups come with GA10.
  - Display, Performance Max, Demand Gen and Video are "a later version"; `app` is refused.
  - **Paused:** the campaign, its ad groups and its ads are made `PAUSED` (decision 5). Keywords and
    asset links are made enabled, since they cannot serve without an enabled ad group. GA11's
    turning on enables the campaign, ad groups and ads together.
- [x] GA8.2 The landing address from a brief, as MA6.2: a brief's `live_url` is the final URL; a brief
  not yet live holds the launch at draft; a final URL with `utm_` parameters of its own is an error.
  *Done,* for ads and sitelinks: `held_because` on the launch while a brief is not published; a
  retired or refused brief is an error. A launch that is held is not sent to Google.
- [x] GA8.3 Responsive search ads: 3 to 15 headlines of up to 30 characters, 2 to 4 descriptions of up
  to 90, the two display path parts (*unchecked*: today's limits, and how characters are counted for
  wide scripts). Pinning allowed and warned about.
  *Done.* **Checked 9 December 2026** (Help Center, "About responsive search ads"): the limits as
  written, paths up to 15 characters, and a double-width character (Chinese, Japanese, Korean)
  counting as two. At most 3 enabled responsive search ads in an ad group. Also checked:
  - a headline or description written twice;
  - pins to a position that is not there;
  - pins that leave headline 1 or 2, or description 1, with nothing to fill it;
  - path 2 without path 1, and a path with a space or slash.
- [x] GA8.4 Keywords with their match types; negatives per ad group, per campaign, and shared lists per
  client (or across clients where the agency chooses).
  *Done.*
  - Keywords: up to 80 characters and 10 words, without the symbols Google refuses, and no quotes or
    brackets (the match type is a column). A negative of the same words as a keyword is a warning.
  - `ga_negative_lists`: a client's, or every client's (no client), one keyword a line in Google's
    notation. A launch makes a shared list of the list's name in its account, or uses the account's
    list of that name (from the mirror), as it is.
- [x] GA8.5 A draft keyword that matches **another client's brand terms** (`ga_clients.brand_terms`) is
  a warning: two of the agency's clients (or of a team's products) should not bid against each other.
  *Done.* A keyword matches when it contains a term's words in order, case and punctuation aside
  (`acme sourdough` has `Acme`; `wile e coyote bread` has `Wile E. Coyote`). A keyword that is only
  part of a term (`bakery` of "Roadrunner Bakery") is not counted: it is a common word. Negatives
  and the client's own terms are not checked.
- [x] GA8.6 "Check with Google": the launch's operations sent with `validateOnly`, Google's errors and
  **policy findings** written on the rows they concern; ad strength read back where the API gives it
  before publishing (*unchecked*), and after publishing from the mirror.
  *Done.*
  - The pictures and logos are uploaded to the account first (`ga_media_uploads`); the check waits
    for them.
  - Then every operation goes in one `googleAds:mutate` with `validateOnly`, with temporary resource
    names, in the order publishing will send them (`operationsOf`). A check is not a change: nothing
    goes in `ga_changes`.
  - Each of Google's errors names its operation, so it is written to that row. A policy finding on
    an ad keeps its topics; a policy violation on a keyword keeps its policy name, the text and
    whether it is exemptible.
  - **Found (v26):** Google gives **no ad strength before an ad exists**. It is a field of
    `ad_group_ad` and `asset_group` only, with no service that rates a draft. `ga_launch_ads` has an
    `ad_strength` column, filled from the mirror once GA11 makes the ad.
- [x] GA8.7 Limits checked before anything is sent, as MA6.5: the client's daily and monthly limits,
  the account's currency, a schedule in the past, a campaign that bids on conversions with no
  conversion action fit for it (GA7.4).
  *Done.*
  - **The month:** the daily budget for each day the campaign runs in it, at most 30.4 days' worth
    (Google's monthly charge limit), plus what the client's accounts in that currency spent this
    month (`ga_campaign_days`). With no end, this month and the next. Days are the account's.
  - **Conversions:** bidding on conversions needs an enabled primary action in the account. It is a
    warning when none of the actions Visits sends to is primary there.
  - **Also:** auto-tagging off is an error (decision 10); a tracking template problem, or a sales or
    leads campaign bidding for clicks, is a warning.
- [x] GA8.8 Tests: a valid Search launch, each limit, the character limits, a brand-term clash,
  Google's objections and a policy finding from a recorded `validateOnly` answer.
  *Done.* `test/launches.test.mjs` has 8 tests. Besides those asked for, it checks that every field
  the operations name is a field of v26 (the fields fixture), and the service's review: problems,
  suffix, final URLs, version, and an approval taken back by a change.
  `scripts/hand-check.mjs` adds a Search launch (a budget of 1.00, starting in a week), checked by
  the module and by Google with `validateOnly`.
  **Google takes it** (hand check, 9 December 2026): 28 operations in one `validateOnly` request (the
  budget, the paused campaign with its dates, EU declaration and suffix, criteria, a new negative
  list, an ad group, keywords, a responsive search ad with a pin, and assets). Google objected to one
  thing, which the module matched to its row:
  - **A business name needs a verified advertiser.** Linking it to the campaign was refused with
    `assetLinkError.CUSTOMER_NOT_VERIFIED` (Google's advertiser verification, answer 9703665). The
    hand-check account is not verified. A business name or logo on an unverified account is Google's
    objection to show, not the module's to guess.
  A full run of the script now costs 76 operations.

# GA9 — Launches: Display (banner ads)

- [x] GA9.1 Display campaigns with responsive display ads: up to 5 headlines of up to 30 characters, a
  long headline, up to 5 descriptions, the business name, landscape and square pictures, logos, and
  optional YouTube videos (*unchecked*: today's counts and limits). The pictures from the media
  library (GA6), checked for the shapes the ad needs.
  *Done* (`display.js`). **Checked 9 December 2026** (v26 `ResponsiveDisplayAdInfo`): 1 to 5
  headlines (30), a required long headline (90), 1 to 5 descriptions (90), the business name (25),
  a call to action (30), at least one landscape (1.91:1) and one square picture and at most 15
  together, at most 5 logos (square and 4:1 together), at most 5 YouTube videos, and both colours
  or neither. The display ad's parts are columns of `ga_launch_ads` (`pictures`, `logos` and `videos`
  are library ids). Each picture or logo goes where the shape it fits says; one that fits neither is
  refused. A video the account has as an asset already is used; otherwise the launch makes one.
- [x] GA9.2 Targeting: locations and languages; audience segments (affinity, in-market, custom
  segments from keywords and URLs); topics and placements; optimised targeting on or off, said plainly
  in the builder. Searches for segments, topics and placements as rows, answered by the service, as
  MA6.3's targeting searches.
  *Done.*
  - `ga_launch_targets`, per ad group: `segment` (`user_interest`), `custom_segment`, `topic`,
    `placement` (sites), each negative to exclude.
  - **Found (v26):** custom segments are made with `customAudiences:mutate`, which `googleAds:mutate`
    has no operation for. So Check with Google validates them on their own, and their criterion is
    left out until they exist (GA11 makes them first).
  - Optimised targeting is `ad_group.optimized_targeting_enabled`, off unless the launch ticks it.
    The builder (GA16) shows the warnings: on, and an ad group with no targeting, either way.
  - `ga_targeting_searches`: segments and topics are read whole at most daily and searched in the
    module, one operation each. Google has no placement search, so a placement search gives the sites
    the account's ads showed on in 30 days (`group_placement_view`), and the words when they are a
    site.
- [x] GA9.3 Brand safety (proposal §10.4): account-level content exclusions and placement exclusion
  lists set once per client and checked on every Display, Performance Max and Demand Gen launch; a
  launch to an account without them is a warning.
  *Done.*
  - `ga_brand_safety`, one row per client: content labels (v26 `ContentLabelType`) and sites.
  - The mirror reads the accounts' `customer_negative_criterion` into `ga_account_exclusions`.
  - A Display launch to an account lacking some of them, or for a client with none, gets a warning.
  - Apply adds what each of the client's accounts lacks, after `validateOnly`, through the change log;
    it never removes anything. The sites go in as single account-level placements, not as a shared
    placement list (`NEGATIVE_PLACEMENTS` shared set and `placement_list`): one fewer thing to keep in
    step, and the mirror reads both.
  - GA10's launches use the same check.
- [x] GA9.4 Previews: Google's ad previews where the API gives them (*unchecked*); otherwise the
  builder shows the parts at each shape, labelled as a sketch and not Google's rendering.
  *Done.* **Found (v26):** `customers:generateShareablePreviews` takes Performance Max asset groups
  and some YouTube ads only (and needs them made). A responsive search or display ad is
  `UNSUPPORTED_AD_TYPE`. So each Display ad has `sketch`, the parts at a landscape banner, a square
  or tall banner, a native ad and a text ad, written by the review with a note that it is not
  Google's rendering. GA10 can use shareable previews for an asset group once it is published.
- [x] GA9.5 Tests: a valid Display launch, a picture of the wrong shape, a launch without exclusions,
  a targeting search.
  *Done.* `test/display.test.mjs` has 7 tests: those four, targeting and optimised targeting, the
  sketch, and Check with Google with a custom segment Google objects to. `scripts/hand-check.mjs`
  adds the three searches and a Display launch, its pictures sent as image assets in the same
  `validateOnly` request, its custom segment, and the exclusions Apply would add.
  **Google takes it** (hand check, 9 December 2026). Three searches found real segments (Cooking
  Enthusiasts 90800, …) and topics (Food & Drink / Cooking & Recipes 122, …); the account had shown
  no ads, so the placement search found nothing. Google accepted the Display launch's 13 operations in
  one `validateOnly` request: three image assets made in the same request, a paused `DISPLAY`
  campaign, a `DISPLAY_STANDARD` ad group with optimised targeting off, a segment, a topic and a site,
  and the responsive display ad. It also accepted the custom segment (`customAudiences:mutate`, on
  its own) and the two content labels Apply would add. Its one objection was
  `criterionError.INVALID_FORMAT_FOR_PLACEMENT_URL`, on the excluded site and the brand safety site.
  Both were `gossip.example`, while `www.example.com` in the same request was taken, so the cause is
  the reserved `.example` top-level domain, not the form the module sends (a host without a scheme).
  The script now uses `gossip.example.net`. The module does not check top-level domains: that is
  Google's objection to show. The mirror found one account exclusion already there. A full run costs
  95 operations.

# GA10 — Launches: Performance Max and Demand Gen

- [x] GA10.1 Performance Max without a product feed: asset groups with headlines, long headlines,
  descriptions, pictures, logos and YouTube videos, the final URL, and audience signals; the counts
  each needs checked (*unchecked*). Final URL expansion off by default, so every ad goes to the
  brief's page, and said so on the launch.
  *Done* (`pmax.js`). **Checked 10 December 2026** (the API guide's Performance Max asset
  requirements and "Create a Performance Max campaign", v26 discovery revision 20261208):
  - 3 to 15 headlines (30), 1 to 5 long headlines (90), 2 to 5 descriptions (90), the business name
    (25), 1 to 5 square logos, 1 to 20 landscape and 1 to 20 square pictures; up to 20 portrait
    pictures and 4:1 logos; up to 15 YouTube videos of **10 seconds or more**; a call to action of
    Google's list (`CallToActionType`), or Google's choice.
  - **Shape:** an asset group is a `ga_launch_groups` row; its assets are the one `ga_launch_ads` row
    in it (new column `long_headlines`). No new table.
  - **Brand guidelines:** new Performance Max campaigns get them by default, which moves the business
    name and logos to the campaign and makes them required there. The module sets
    `brandGuidelinesEnabled: false`, the opt-out Google documents, so they stay the asset group's.
  - **Final URL expansion** is v26's `asset_automation_settings`
    `FINAL_URL_EXPANSION_TEXT_ASSET_AUTOMATION` (there is no `url_expansion_opt_out` any more):
    `OPTED_OUT` unless `ga_launches.final_url_expansion` is ticked, which is a warning. The column's
    description says what it does.
  - **Signals:** search themes (`search_theme` in `ga_launch_targets`, up to 50 an asset group, 80
    characters; Help Center answer 13351809) and one audience of the asset group's segments and custom
    segments: an `Audience` of scope `ASSET_GROUP` made in the same `googleAds:mutate`, named by an
    `asset_group_signal`. A warning says signals do not limit who sees the ads.
  - **Bidding:** `MAXIMIZE_CONVERSIONS` or `MAXIMIZE_CONVERSION_VALUE` only.
  - **Status:** Google's guide says to set only the campaign's status in the request. The campaign is
    `PAUSED`; asset groups are left as Google makes them. GA11 turns on the campaign.
  - Campaign sitelinks, callouts and snippets are taken; keywords and negative lists are refused.
    Video length is a person's to give (GA6.1); without it, a warning.
  - **Shareable previews** (GA9.4) need the asset group made: GA11.
- [x] GA10.2 Demand Gen: picture and video ads for YouTube, Discover and Gmail, from the same media
  library and copy.
  *Done* (`demandgen.js`). **Checked 10 December 2026** (the API guide's Demand Gen pages, v26
  discovery, Help Center answers 17140672 and 17141078):
  - **Two kinds of ad:** a picture ad (`demandGenMultiAssetAd`): 1 to 5 headlines, 1 to 5
    descriptions (90), the business name, 1 to 5 square logos, up to 20 pictures (landscape or square
    at least, portrait and tall besides). An ad with videos is a video ad
    (`demandGenVideoResponsiveAd`): 1 to 5 videos of 5 seconds or more (under 10 is a warning: no
    in-stream), headlines, long headlines, descriptions, business name, a square logo, a call to action
    asset, the paths as breadcrumbs.
  - **Headlines: 40 characters.** The Help Center says 40; v26's reference of the picture ad says 30.
    The module takes 40, and the hand check has a 36-character headline to settle it.
  - The Help Center asks for 3 headlines, long headlines and descriptions: fewer is a warning. It
    gives no maximum for a video ad's texts, so the module checks none.
  - **Channels:** `ga_launches.channels` (new), sent as each ad group's
    `demand_gen_ad_group_settings.channel_controls`; empty is `ALL_CHANNELS`.
  - **Targeting:** v26's upgraded targeting (set explicitly) puts locations and languages on the ad
    groups, so the launch's go on every ad group. An ad group's segments and custom segments become
    one `Audience`, with `audience_setting.use_audience_grouped` and an `audience` criterion. Topics,
    sites and exclusions are refused.
  - **Bidding:** not `MANUAL_CPC`. The budget is never shared (it never was). Google's smallest daily
    budget (5 US dollars or the like) is left to Check with Google: v26 has it per currency
    (`currency_constant.demand_gen_info`), which the module does not read.
- [x] GA10.3 Both under GA9.3's brand safety and GA7.3's asset group tagging.
  *Done.* `display.safetyProblems` runs for Display, Performance Max and Demand Gen launches. The
  campaign's suffix is `tracking.suffixFor(channel)`, which adds `assetgroup={assetgroupid}` for
  Performance Max.
- [x] GA10.4 Tests: a valid launch of each, an asset group short of a required asset.
  *Done.* `test/pmax.test.mjs` has 7 tests:
  - a valid Performance Max launch and its operations, every field a field of v26;
  - an asset group short of each required asset, and Google's other counts;
  - Performance Max's bidding and signals, and what it refuses;
  - a valid Demand Gen launch with a picture ad and a video ad, and its operations;
  - a Demand Gen video ad short of what it needs, and the other limits;
  - brand safety on both;
  - Check with Google of a Performance Max launch, against the fake Google.

  The fields fixture now has `asset_group_signal` and `audience`. 106 tests in the module.
  `scripts/hand-check.mjs` adds a Performance Max launch and a Demand Gen launch, checked with
  `validateOnly`. **First run, 10 December 2026** (142 operations), found four things, all fixed:
  - **Operation order (Performance Max).** Google answered `NOT_ENOUGH_HEADLINE_ASSET` and
    `NOT_ENOUGH_DESCRIPTION_ASSET` to 3 headlines and 2 descriptions. Google's "Structure requests"
    guide says why: with assets made after a link, it checks the asset group's minimums at the first
    link. `operationsOf` now moves every asset made (the campaign's sitelinks and callouts too) before
    the first asset group. Google's own asset group samples alternate, against that guide.
  - **Performance Max's call to action** is one of 9 (`APPLY_NOW`, `BOOK_NOW`, `CONTACT_US`,
    `DOWNLOAD`, `GET_QUOTE`, `LEARN_MORE`, `SHOP_NOW`, `SIGN_UP`, `SUBSCRIBE`; the asset
    requirements page). `ORDER_NOW` was `assetLinkError.UNSUPPORTED_CALL_TO_ACTION`.
  - **A Demand Gen picture ad's call to action:** "Order now" was `adError.INVALID_CALL_TO_ACTION_TEXT`.
    Google documents no list. The module now takes the same 9, as Google writes them ("Shop now"),
    *unchecked* but for "Shop now", which the script sends next.
  - **A Demand Gen video ad needs `ad.name`** (`fieldError.REQUIRED`). Every Demand Gen ad now has
    one: its row's name, or the launch's name and the ad's id.

  Taken in that run, with no objection: the 36-character Demand Gen headline (so 40 stands), Demand
  Gen's locations and languages on its ad group, channel controls, the ad group's audience, and the
  video ad's `ORDER_NOW` call to action asset.

  **Google takes them** (second run, 10 December 2026, 142 operations in the whole script):
  - **Performance Max:** 32 operations in one `validateOnly` request, with no objection. These
    include the assets made first, the asset group and its links, the `SHOP_NOW` call to action,
    the search theme, and an `ASSET_GROUP` audience naming the asset group of the same request with
    its signal. Also taken: `brandGuidelinesEnabled: false`, and final URL expansion opted out.
  - The business name linked to the asset group was taken, on the account that is not verified,
    where a Search campaign's business name link is refused (`CUSTOMER_NOT_VERIFIED`, GA8.8).
  - **Demand Gen:** 15 operations, no objection, including the picture ad's "Shop now" and both ads'
    names.

# GA11 — Approval, publishing and changes

- [x] GA11.1 `ga_changes`: every write to Google — who, which object, the operations (without
  credentials), before and after, Google's answer per operation, and when; written before the call,
  completed after; the changes Google's change history shows that this module did not make (GA4.3).
  *Begun in GA6* (GA6.3): `changes.js` writes the module's own writes, one row per operation.
  *Done.*
  - `who` is the person: their email for an action, `<email>, who approved the launch` for
    publishing, `<email>, who turned the launch on`, or `the trigger <name>` when no user ran it.
  - `object` is the resource name changed, or for publishing the part of a launch it makes
    (`launch 4 campaign`, `launch 4 group 7`, `launch 4 ad 9 version <12 hex>`, `launch 4 keyword 12`,
    `launch 4 target 3 audience`), which is how a publish that stopped learns what it made
    (`lastChange`, `lastRequest`).
  - An operation may have its own `object`, `before` and `after` within a request (`each`), as
    keywords sent together do. A request's rows share a `batch` in `request`.
  - **The screens are GA16.1's** (the agency's screen lists "the change log, with changes made
    outside marked"): nothing here draws one.
- [x] GA11.2 Approving a launch: an admin, a user of a spend approver role (decision 6), or the client
  in the portal when the client's setting asks for it (GA16). The action `google_ads_approve`; what was
  approved is a fingerprint. A change to an approved launch sends it back to draft.
  *Done* (`publish.js`, `actions.js`), following Meta ads' MA7.2.
  - **An action's `user` has `role`**, the users table's column (`sc-catalog` `Principal::as_served`);
    v1's `role_id` is a route's `req.user`. The module reads either. (Meta ads' `adminOf` reads only
    `role_id`: worth checking there.)
  - **The settings' role ids cannot be checked to be roles** (GA1.2 said GA11.2 would): a module's
    `db` reaches its own tables and its `reads`, not the instance's roles. An id that names no role
    lets nobody approve. Checking it would be a core change; none was made.
  - `approveAs(…, version)` takes the version a person was shown, for the portal (GA16).
  - A launch at Google (published or live) is approved again only for something new to make
    (`pendingOf`): new ad groups, ads, keywords, or a changed ad.
- [x] GA11.3 Publishing by the service `launches`: budget, campaign, ad groups or asset groups,
  assets, ads and keywords, **all paused**, each resource name stored as soon as it is known, so a
  failure halfway resumes without making twice what exists; a write whose answer never came is looked
  for at Google by name before it is made again. Pictures uploaded first (GA6). Operations Google
  refuses in a partial failure written to their rows; the launch stays `failed` with what was made.
  *Done* (`publish.js`).
  - **In parts**, each one `googleAds:mutate` made whole or not at all: the campaign (budget,
    campaign, criteria, its negatives and lists, its assets), then each ad group or asset group with
    all it holds but keywords, then each ad group's keywords with `partialFailure`. Custom segments'
    custom audiences come first (their own service). A Performance Max asset group stays one request
    with its assets, as Google requires.
  - The parts are cut from the very operations Check with Google sends (`partsOf`): an operation
    belongs to the ad group whose temporary name it mentions, an asset or audience made only for
    one ad group's operations goes with them, and the rest is the campaign's. Temporary names of
    what is made already are replaced by the real ones (`substitute`). YouTube video assets and
    negative lists made by a launch are kept in `ga_launches.made`, so a later part uses them.
  - **Looked for at Google** when the answer never came: the campaign by name (and its negatives by
    their words), an ad group or asset group by name in the campaign (and its ads, in id order), an
    ad among its ad group's ads that no row or mirror holds, a keyword by its words and match type, a
    custom audience by name. A request answered `done` but not written to its rows (a crash between)
    is read back from the change log.
  - A refusal of a whole part writes Google's objections on its rows, fails the launch (or keeps a
    running one's status), takes the approval back and raises `launch_failed`. A keyword refused in
    the partial failure is written on its row, the others are made, and the launch is `failed`.
  - Check with Google is refused once part of a launch is made: it would check a second campaign.
  - Not done: **shareable previews** (GA9.4) of a made asset group; GA16's screen can link to them.
- [x] GA11.4 Policy exemptions: an ad or keyword refused for an exemptible policy shows the policy and
  a form; a person types the reason and asks, and the request is a logged change. Never a tool.
  *Done* as the action `google_ads_request_exemption` (a person who may approve, a reason of 10
  characters at least); the form is on GA16's screen. The objection keeps the policy's `key` (an exemption
  names `policy_name`, not the external name). Sent as v26's `AdGroupCriterionOperation.
  exemptPolicyViolationKeys`, or an ad's `policyValidationParameter` (`ignorablePolicyTopics`, for
  topics not `PROHIBITED`, and keys), with the next check or publish; the exemption is part of the
  version, so it takes the approval back. The change log's `after` holds the reason and who asked.
  Google's API takes no reason: it is the module's record.
- [x] GA11.5 Turning on: a separate step by a person, now or at a set time; the client's limits are
  checked again first. The action `google_ads_turn_on`. A live launch whose end has passed becomes
  `ended`.
  *Done.* One request enables the ads, ad groups and campaign (a Performance Max launch's campaign
  only); Google's refusal raises `launch_failed` and leaves it published.
- [x] GA11.6 Changes to what runs: pause and resume (campaign, ad group, ad, keyword), budget, end
  date, target CPA or ROAS, keywords and negatives added or removed, a search term added as a keyword
  or a negative, a new ad in an ad group. Each a logged change, checked against the client's limits.
  An ad's text cannot change at Google: a changed ad becomes a new ad and the old one is paused.
  *Done* (`running.js` by resource name; new and changed ads through the launch, `publish.js`).
  - Checked against the limits: resume, budget, end, target and a new keyword (the campaign's budget
    and dates, as `launches.limitsOf`). Pause, negatives and removals spend less.
  - A shared budget is refused (change it in Google Ads, where all its campaigns are seen); a
    portfolio strategy's target too. Update masks are camelCase, as GA7's fixes.
  - The mirror's row and the launch's rows follow the change, and the launch's version is the
    published one again (`settle`), so it says what runs without an approval.
  - Not sent by approving, said by the review as a warning: the campaign's own settings once made
    (`campaign_version`), a Performance Max asset group's changed assets; targeting and assets added
    to an ad group already made are not sent either.
- [x] GA11.7 Actions for triggers: pause, resume, set budget, set end, add negative, by resource name,
  checked against the limits and logged, so an application can react to its own rules.
  *Done*, with set target, add keyword and remove keyword besides (eleven actions in all).
- [x] GA11.8 Tests: a launch published in full, a failure after the ad groups resumed without
  duplicates, a partly failed mutate, a budget change above a limit refused, approval by a spend
  approver and refused to another role, nothing ever created enabled.
  *Done*: `test/publish.test.mjs` (8 tests), and the plugin's declared actions in
  `test/settings.test.mjs`. **Hand check:** `scripts/hand-check.mjs` sends the Search launch's
  campaign part alone, and the whole launch with `partialFailure`, a keyword's exemption and the
  actions' budget, end and pause updates of its temporary names, all with `validateOnly`, and runs
  the eight searches for what a lost answer made. **Passed 10 December 2026** (204 operations for
  the whole script):
  - the campaign's part alone (23 operations) and the whole launch with `partialFailure` (31): Google's
    one objection to each is the business name link, `CUSTOMER_NOT_VERIFIED`, as in GA8; the
    keyword's `exemptPolicyViolationKeys`, and the updates of temporary names in the same request
    (budget `amountMicros`, campaign `endDateTime`, ad group `status`, camelCase masks) were taken;
  - `partialFailure` with `validateOnly` is taken, and Google's answer names the operation;
  - the eight searches are GAQL Google takes (none found anything: the account has no campaigns).

# GA12 — Results next to spend

- [x] GA12.1 `ga_daily` in the common shape (decision 8): per client, campaign, ad group or asset
  group, ad and day, cost from `ga_insights` and visits, conversions and revenue from `mk_results` (or
  `mk_param_results` for asset groups) read through `reads`; only Visits' `google` rows; revenue in
  another currency in `revenue_other`; an ad the mirror lacks gets a row with no spend. A day is built
  again when the history or Visits' results for it change, as MA8.1.
  *Done* (`daily.js`, built by the service `insights` after each pass).
  - **The common shape is the proposal's §9.1**, first and in its order (25 columns, `spend` in the
    currency's unit, `platform_conversions` for Google's own count); Google's own columns follow.
    `link_clicks` is Google's clicks, which go to the landing page.
  - **One row per ad (or asset group) and day, its networks together**: Visits cannot tell the
    networks apart, so `network` is the one it cost on (empty for several) and `networks` keeps each
    one's cost, impressions and clicks.
  - **No keyword column**, though decision 8 named one: Visits' results name the ad, not the keyword
    (the suffix carries no `{keyword}`). Keywords are `ga_keyword_days`.
  - **Asset groups** join on `mk_param_results.params.assetgroup`. Performance Max fills no
    `{creative}`, so its rows of `mk_results` have no ad and are not counted twice.
  - `ga_daily_days` keeps a mark per results table (`results_seen`, `param_results_seen`) and a count
    of each (`results_rows`, `param_results_rows`). `insights.writeRange` marks the days whose
    `ga_insights` rows it inserts, changes or deletes.
  - `landing_page` is the ad's landing pages row's address, else its final URL, else the live
    address of the brief whose page Visits saw most visits land on; `brief` likewise.
- [x] GA12.2 `ga_periods`: cost per conversion and return on ad spend by week and month, by Visits'
  count and by Google's, side by side, at client, campaign, group and ad level, a row per currency;
  the README explains why they differ (consent, attribution windows and models, view-through on
  Display, modelled conversions).
  *Done.* A group's row has `kind` (`ad_group` or `asset_group`); an asset group has no ad row. The
  README's "Why Visits' count and Google's differ" adds the day of the click against the day of the
  visit, and what counts as a conversion.
- [x] GA12.3 `ga_landing_pages`: the brief and page each ad sends to and its status on the property,
  with a problem for a running ad whose page is not live.
  *Done*, for ads and asset groups Google still has (not removed), checked hourly. The brief is found
  through the launch that made it (`ga_launch_ads.resource_name`, or an asset group's
  `ga_launch_groups.resource_name` and its ad row's brief), the brief's ad ids, or its live address.
  Running is `ENABLED` with a primary status not `PAUSED`, `REMOVED`, `ENDED`, `PENDING` or
  `NOT_ELIGIBLE` (Google's primary status takes the campaign and group into account). The alert for
  it is GA13's.
- [x] GA12.4 Tests: a join on ad and day, on asset group and day, an ad with no visits, visits from an
  ad the mirror does not have, two currencies; `ga_daily` has every common column.
  *Done*: `test/daily.test.mjs` (6 tests), and which days are built again, and landing pages. No hand
  check: GA12 makes no call to Google.

# GA13 — Guidance: rules and alerts

- [x] GA13.1 `ga_rules` (built-in kinds with their thresholds, per client or for all) and `ga_alerts`
  (client, object, kind, what was seen, when, seen by, dismissed, resolved), as MA9.1.
  *Done.* `ga_rules` (kind, client, On, Email, thresholds as JSON, about, problem) and
  `ga_summaries`; `ga_alerts` was GA3.1's. A row per kind for all clients is made on the first pass;
  a client's row wins for it, threshold by threshold.
- [x] GA13.2 Built-in rules, by the service `guidance`: budget-limited campaigns that convert below
  target (a candidate for more budget); impression share lost to rank; keywords with a low quality
  score and spend; disapproved or limited ads with the policy topic; clicks but no conversions for N
  days; auto-tagging off or the suffix wrong (GA7.1); search terms worth adding or excluding, each a
  suggestion a person accepts (GA11.6); asset groups and ads with poor ad strength; cost per
  conversion above target; pacing against the monthly limit, and campaigns spending nothing;
  auto-applied recommendations on (decision 13); a landing page not live while its ads run. The
  account, billing and credential alerts are the health service's (GA3.3); the API version's end is
  one too (decision 14).
  *Done* (`rules.js`), thirteen kinds: `budget_limited`, `rank_lost`, `low_quality_keyword`,
  `ad_refused`, `no_conversions`, `search_term`, `ad_strength`, `cost_above_target`, `pacing`,
  `not_spending`, `auto_applied`, `landing_page`, `api_version`.
  - Auto-tagging and the suffix stay the tracking service's `tracking` alert (GA7), raised already;
    its row in `ga_rules` is for its email. The same for the health and launches services' kinds.
  - The API version's end is a guidance rule, not the health service's: decision 14 calls it a
    guidance alert, and it needs no call to Google. The end dates are `API_SUNSETS` in
    `settings.js` (v26: 1 November 2027, the first day Google may turn it off); a version not
    listed raises nothing.
  - Budget-limited takes the client's target cost per conversion, or else its target return on ad
    spend; a client with neither raises nothing. Cost above target is by Google's count (it is what
    bidding sees), Visits' given beside it. No conversions needs none by either count.
  - A search term is a suggestion per ad group and term (`search_term <ad group id> <term>`), its
    payload the term's latest row and `EXACT`. Terms Google already marks ADDED or EXCLUDED are left.
  - Not spending waits for results read in the last four hours (Explorer reads every three), and
    counts a campaign Google calls not eligible: that is what it is for.
  - Today is left out of the days added up (not over), except by pacing and not spending.
- [x] GA13.3 Alerts emailed through a trigger named in the settings, at most once a minute, and a
  weekly summary per client, as MA9.3.
  *Done* (`guidance.js`): settings `alert_trigger` and `alert_email`; every service's new alerts
  together; the summary on Monday from 06:00 UTC once the week's days are built, in `ga_summaries`.
- [x] GA13.4 Rules suggest; they do not act. An alert's `details` name the action and resource that
  would act, for the agency's own trigger.
  *Done*: `details.suggest`, and `action`, `resource_name` and `payload` where one of GA11's actions
  would act. An alert's `object` is the resource name where there is one.
- [x] GA13.5 Tests per built-in rule against recorded mirrors, with the emails and the summary.
  *Done*: `test/guidance.test.mjs` (9 tests; 129 in the module): each rule from one recorded account,
  problems going, a dismissed alert, a client's own rule, what does not raise, the API version, the
  emails (once a minute, the ones not sent, a failing trigger), no trigger named, the summary, the
  service. No hand check: GA13 makes no call to Google.

# GA14 — Help for planning

- [x] GA14.1 Keyword ideas and forecasts (Keyword Planner's `generateKeywordIdeas` and forecasts;
  Basic or Standard access needed, Explorer is refused; 1 request a second per customer; GA0.1),
  from seed keywords or a landing page, for locations
  and languages, stored per client in `ga_keyword_ideas` so the same demand data guides paid and
  organic.
  *Done* (`planning.js`, answered by the service `launches` as it answers targeting searches): a row
  of `ga_keyword_searches` asks, and the answer is written on it.
  - Ideas come from up to 20 seeds, a URL or a brief's live page, or keywords and a URL together
    (`keywordAndUrlSeed`). They take up to 10 locations, **one** language (v26's request has a single
    `language`) and the network.
  - Up to 500 ideas are kept per search, in `ga_keyword_ideas`, unique on client, words and
    market (locations, language and network, as a key); a later search updates a row.
  - Forecasts (`generateKeywordForecastMetrics`) are of a Search launch's keywords by ad group, or
    of keywords given. **Found in the v26 discovery document:** the forecast campaign takes only
    bidding, locations, languages and ad groups of keywords (no negatives, no network), and answers
    the **campaign's** clicks, cost, average CPC, conversions and CPA, not each keyword's. The period
    must start in the future, within a year: from tomorrow in the account's time zone.
  - The access level is checked before Google is called (Test and Explorer refused, said plainly);
    Google's `SERVICE_ACCESS_DENIED` is written with GA2.3's advice.
  - **Found by the hand check (2026-12-10):** at Explorer, Google refuses all three planner methods
    with `authorizationError.DEVELOPER_TOKEN_NOT_APPROVED` ("This method is not allowed for use with
    explorer access"), a code v26's enum calls deprecated, not `SERVICE_ACCESS_DENIED`. It is now an
    access refusal too (never retried) with its own advice.
  - The 1-a-second spacing is per customer, in the service's context.
  - `generateKeywordHistoricalMetrics` is not used: ideas carry the same metrics.
  - *Unchecked against Google until the project has Basic*: the hand check records Google's refusal
    at Explorer.
- [x] GA14.2 Audience size and reach for a Display or Demand Gen launch, where Google gives it
  (*unchecked*).
  *Done for Demand Gen; Google gives none for Display.* **Found (v26 discovery document):**
  - The reach planner (`generateReachForecast`, Basic access) has the products
    `DEMAND_GEN_MAX_CLICKS` and `DEMAND_GEN_MAX_CONVERSIONS` (the latter needs a conversion rate).
  - Display has no plannable product: the Display Network appears only as a surface of video
    products. The Audience Insights services describe audiences, not a launch's reach.
  - **So:** a `reach` search of a Demand Gen launch sends its budget over its days (at most 92), its
    locations as `plannableLocationIds` and its segments as user interests.
  - It keeps the reach curve, the point the budget buys and `onTargetAudienceMetrics` (the audience's
    size on YouTube and by census).
  - A Display launch is answered that Google gives no forecast for it.
  - *Still unchecked:* whether geo target ids are taken as plannable location ids
    (`listPlannableLocations` lists them; its path is outside a customer, and the module does not
    call it yet).
- [x] GA14.3 Tests: an idea search stored, a forecast, a search refused for lack of access said plainly.
  *Done*: `test/planning.test.mjs` (6 tests; 135 in the module): ideas from seeds and a brief stored
  per client and market, updated when found again, one call a second; a forecast of a Search launch
  and of keywords given; reach of a Demand Gen launch and none for Display; refused at Explorer
  without calling Google, and Google's refusal; a quota wait and wrong rows refused; the service's
  pass. The hand check asks for all three kinds, at Explorer and as if Basic.
  *Hand check passed at Explorer (2026-12-10):* the module refused all three without calling Google;
  asked as if Basic, Google refused each with `DEVELOPER_TOKEN_NOT_APPROVED`, now said with advice.
  Answers, and whether Google takes geo target ids as plannable location ids, wait for Basic.

# GA15 — Agents

- [x] GA15.1 *Google ads: read* (`google_ads_read`): clients, accounts, campaigns, ad groups, ads with
  their policy state and ad strength, keywords, search terms, results from `ga_periods`, alerts,
  recommendations and launches, as the run's caller. No tool mutates.
  *Done* (`agents.js`, copied in shape from Meta ads' MA10), seven tools:
  - **Clients:** with their limits, targets, brand terms and accounts.
  - **Campaigns:** with budget, bidding, serving and tracking problems. With one campaign: its ad
    groups, asset groups, ads (text, ad strength, approval, why refused or limited, policy topics),
    keywords (quality score and its parts) and negatives.
  - **Search terms:** the last 30 days by default, added up by words and ad group, most cost first.
  - **Results, alerts, recommendations and launches.**
  - A launch answers its problems as `review` finds them now, without writing.
- [x] GA15.2 *Google ads: draft* (`google_ads_draft`, `mutates: true`): a client's materials, a brief,
  keyword ideas (GA14), targeting searches, and saving a launch, group, ad, keyword or asset in
  draft. Only a launch in `draft` is changed; each save answers with the problems found now
  (character limits, brand-term clashes, missing assets). Never approve, publish, turn on or ask for
  an exemption. Drafts shared with Meta ads' through a campaign plan (proposal §9.2) are the
  marketing application's; this skill takes the same fields.
  *Done* (`agents.js`, `drafts.js`), eleven tools:
  - **Reading:** materials, a brief.
  - **Searches:** keyword planning (ideas, forecast or reach) and targeting searches. Each is a row
    the launches service answers while the tool waits up to 20 seconds.
  - **Saving:** a launch, an ad group, an ad, keywords (several at once), an asset or a target, and
    removing one.
  - **What an agent may set** is a list per table. Anything else is refused by name: the status, an
    approval, `check_requested` (Check with Google uploads the launch's pictures to the account, so
    it is a person's), an exemption, turning on, and what the module or Google writes.
  - **What a row names is checked to be the client's:** the account (the client's only one when
    left out), media and videos (the client's or the agency's own), and negative keyword lists.
  - "The same fields" are the launch tables' own columns.
- [x] GA15.3 *Google ads: manage* (`admin_only`): turning on, pause, resume, budget, end, negatives,
  as rows of `ga_requests` made by the launches service as the admin's (as MA10.3), refused after an
  hour.
  *Done* (`agents.js`, `requests.js`, the new table `ga_requests`):
  - **Tools:** turn on (writes the launch's `turn_on_at` as the action does), pause, resume, set
    budget, set end, add negative (or a search term's words, to its ad group or campaign), remove
    negative, and a change's status.
  - **Who:** a tool refuses a caller who is not an admin (role 1), so the spend approver roles act
    only through the actions.
  - **The service** makes each change through `running.js`, logged as `<email>, through an agent`.
  - **Retries:** a negative whose write got no clear answer is refused, not sent again, since it may
    have been made. The other changes set a value, and are tried again within the hour.
  - **Left out:** removing a keyword that is not a negative, adding a keyword and setting a target.
    GA15.3 does not list them, and they are a person's, with the actions.
- [x] GA15.4 Text from Google (search terms, ad text, policy messages, recommendations) and briefs
  given to an agent is marked as outside text (`outside.js`, copied from Meta ads).
  *Done:* `outside.js` is copied, its sentence naming Google and search terms. A value that is not
  a string (policy topics, Google's objections, a recommendation's impact) is marked as its JSON.
  - **Marked:** names, ad text, policy findings and objections, recommendations, keyword ideas,
    search terms, briefs, alerts and problems (which quote those names).
  - **Not marked:** a draft's own copy, which the agent wrote.
- [x] GA15.5 Tests: the draft skill cannot publish; the admin skill is refused to other runs; search
  terms reach an agent marked.
  *Done:* `test/agents.test.mjs` has 7 tests (142 in the module):
  - the skills' flags, and no tool to approve, publish, turn on, ask for an exemption or check with
    Google;
  - the marks;
  - every read tool, with search terms, ad text, policy messages and recommendations reaching the
    agent marked, and nothing changed or called;
  - a whole launch drafted, a person's fields refused by name, another client's picture refused,
    nothing written to Google, and an approved launch no longer an agent's;
  - keyword ideas and a targeting search answered while the tool waits, and refused at Explorer;
  - each manage tool refused to a user who is not an admin and to a run with nobody, then each
    change made by the service as the admin's;
  - a request refused after an hour.

  As for Meta ads, the server's refusal of an `admin_only` skill to other runs is core's, tested
  there. **No new hand check:** the changes are GA11's `running.js`, checked then with
  `validateOnly`, and the agent parts make no call to Google of their own.

# GA16 — The agency's screen and the client portal

- [x] GA16.1 One admin screen, *Google ads*, opened from the card, as MA11.1: clients and their
  accounts (with what the connections found, and *Look again*); tracking and conversion actions per
  account; the media library with upload; the launch builder for each campaign type (forms, the
  character counts as people type, problems, Google's objections and policy findings, Check with
  Google, Approve, Turn on, exemption requests); search terms with Add and Exclude; recommendations;
  alerts; the change log, with changes made outside marked.
  *Done:* `screen.js`, plain DOM served as an ES module by the route `/screen.js`, over JSON routes
  for admins only (`screens.js`), as Meta ads'. Text is written with `textContent` only.
  - **No route calls Google.** A route reads the tables as the admin, without the keys, as an
    agent's tool does. What Google must do is asked of a service: *Look again* (`discover`), a
    tracking fix (`ga_tracking_fixes`), Check with Google (`check_requested`), a targeting search, a
    media import.
  - **Search terms' Add and Exclude** are rows of `ga_requests` (`requests.ask`, `via` screen), as
    the agent's changes are. New kind `add_keyword` (a search term as a keyword of its ad group; no
    agent tool asks for it), and a new column `via`. The change log names the admin alone for the
    screen's, "through an agent" for an agent's. A keyword, like a negative, is not sent again
    after an unclear answer.
  - **Approve, Turn on and exemptions** call `publish.js` as the admin (the actions' code), which
    writes rows only.
  - **The builder saves through `drafts.js` as a person** (`drafts.PERSON`), as MA11.1. The fields
    and refusals are an agent's (refused "is not something the launch builder sets").
    - A person also changes an approved or failed launch, which takes the approval back.
    - A person adds ad groups, ads and keywords to a launch at Google, and changes an ad there
      (it becomes a new ad). The campaign's own settings are refused then (but its notes: change
      them with the actions), and so is changing or removing what Google has.
    - An agent still changes drafts only.
  - **Counts:** each text is counted as typed, as Google counts it (wide characters as two), against
    the launch type's limits, which the route sends from `launches.RSA`, `display.RDA`, `pmax.PMAX`
    and `demandgen.DG`. A Search headline or description ending in `[1]`–`[3]` is pinned.
  - **Problems:** beside each part, the module's problems as `review` finds them now (unwritten, as
    the agents' read does), and its `google_problems`. GA10's optimised-targeting warnings show so.
  - **Outside changes:** the change log tab marks rows of origin `outside`, with Google's
    `client_type`, and filters by origin.
  - **Recommendations** are listed, never applied (decision 9), with the accounts that auto-apply.
  - Not done: a link to an asset group's **shareable preview** (GA9.4, still not made).
  - Not done: brand safety and negative keyword lists have no tab; they stay Data → Tables rows.
  - Checked by hand, not kept (it needs jsdom, which the module will not have once moved out): the
    screen mounted in jsdom against the real routes and the fixture. Every tab and a launch of each
    type render without an error; typing a headline updates its count, and saving reaches the row; a
    search term with markup stays text. How it looks in a real browser is still to see.
- [x] GA16.2 Ownership: `ga_client_users` (member, client, may approve), and read rules through it on
  the tables a client may see, so a client's users see only their client's rows (the anchored relation
  Meta ads added to core).
  *Done,* in `tables.js`, Meta's rules with `ga_` names: `_read && <keys>ga_client_usersↃclient.some(u
  => u.member === user.id)`. No core change.
  - **The 17 tables with rules:** `ga_clients`; through the account, `ga_campaigns`, `ga_ads`,
    `ga_asset_groups`, `ga_assets` and `ga_asset_links` (for the running ads' parts and pictures);
    through the client, `ga_daily`, `ga_periods`, `ga_landing_pages`, `ga_media`, `ga_videos`,
    `ga_launches` and `ga_alerts`; through the launch, `ga_launch_groups`, `ga_launch_ads`,
    `ga_launch_keywords` and `ga_launch_assets`.
  - **Own rules:** `ga_client_users` (a person reads their own rows) and `ga_launch_reviews` (read the
    reviews of the client's launches; add a comment, or an approval only with may approve; never
    change one).
  - **Admins' only:** every other table, the connections, accounts, change log and requests among
    them.
  - `ga_clients.client_approves` (*Approves in the portal*), new and nullable.
  - A rule is set when its table is made, so tables made before GA16 get none. The README lists each
    for the admin; nothing was released, so no instance has them yet.
  - The agency's own pictures (no client) are read by no client.
- [x] GA16.3 The portal: the module writes a starting React project into an application an admin made
  (`apps: build`): spend and results by week and month, the running ads (Search ads as text, Display
  ads as their parts), the launches waiting for the client with Approve and Comment
  (`ga_launch_reviews`), the landing pages. Written beside Meta ads' portal if the same application
  has it, without touching its files (*unchecked*: the scaffold's routes allow two modules' pages).
  *Done:* `portal-project.js` and `portal.js`, as MA11.3, and the permission `apps: build`.
  - **Found** (the scaffold, `crates/sc-app/src/scaffold/files.rs`): the routes do not allow two
    modules' pages by themselves. They are one list in one file, `src/routes.tsx`, which Meta ads'
    portal replaces with its own.
  - So this module's pages are all in `src/google-ads/`, with their own list `googleAdsRoutes`
    under `/google-ads`.
  - `src/routes.tsx` is written only while it is the scaffold's or this module's. Another module's
    (its first line says "written by the … module") or the agency's is kept, even with *overwrite*.
    The screen then gives the two lines that add Google's pages.
  - Nothing of Meta ads' is read or written. Meta ads still replaces a scaffold's routes the first
    time, so writing Meta's portal after Google's replaces Google's routes: Meta ads catching up is
    for later.
  - **Pages:**
    - Results by week and month, by campaign, ad group or ad, Visits' count beside Google's.
    - Running ads: a Search ad as its text; a Display ad and a Performance Max asset group as their
      parts, with pictures from `ga_asset_links` and `ga_assets`.
    - Launches with their groups, ads, keywords and the pictures' names, Comment, and Approve for a
      person who may approve.
    - Landing pages.
  - **Reviews:** taken by the launches service (`portal.doReviews`, woken by a new row).
    - A comment is kept.
    - An approval is checked again: the client approves in the portal, the person is the client's
      and may approve, the version is the one shown, and the launch has no error.
    - It then approves as `<email> (in the portal)` (`publish.approveAs`); publishing names them in
      the change log. Turning on stays the agency's.
  - **The signed-in user's id** is text in the scaffold (`User.id: string`). The portal sends
    `Number(user.id)` as `by`, a reference to users. (Meta ads sends it as text: worth checking
    there.)
- [x] GA16.4 Content security: a `csp` suggestion for the hosts the portal's images come from.
  *Done:* `pictures`: `img-src` `https://tpc.googlesyndication.com` (image assets, GA2.6) and
  `https://i.ytimg.com` (thumbnails), images only. The application stores it as
  `@saltcorn/feldspar-google-ads:pictures`; the admin switches it on, as a module cannot. The pages
  show pictures only from those two hosts, whatever a row says. No frame: Google gives no preview
  of a responsive ad to show (GA9.4).
- [x] GA16.5 Tests: a client user reads only their client's rows; approval in the portal requires
  "may approve"; the portal project builds (with the real npm, by hand, as MA11.5).
  *Done:* `test/portal.test.mjs` (6) and `test/screens.test.mjs` (11), on `test/launch-fixture.mjs`;
  159 tests in all.
  - **Read rules** are followed over two clients' rows of every table, the way core follows
    `Ⱶ` keys and the `Ↄ` relation. The formula language's own reading is core's, tested there with
    Meta's rules of the same shape.
  - **Approvals:** refused for a person who may not approve, another client's, nobody, another
    version, no version, the agency approving, and an error; done, published paused and logged for
    one who may.
  - **The screen:** every route, the portal written, kept, written over, and beside Meta's routes.
  - **Built by hand, not kept:** the pages type-check under the scaffold's strict settings
    (TypeScript 5.9 from `ui/builder`; the scaffold asks for 7). The stubs are the scaffold's hook
    shapes, its `useUser`, and a declared `Navigate`, since `react-router-dom` is not installed here.
    The pages render with sample rows through `react-dom/server`.
  - **Not done:** the build with the real npm in a scaffolded application on a running server. Do it
    by hand with GA18.2's scratch instance: a React application given the tables, the portal
    written, `tsc --noEmit && vite build`, and a client's person signed in.

# GA17 — Documentation

- [x] GA17.1 The module's `README.md`: setting up Google (GA3.4), connections, clients, the mirror,
  tracking, media, each campaign type, approval and spend approvers, policy exemptions, rules, the
  portal, quota, the API version and moving to the next. No milestone numbers. A test checks it names
  everything the module has, as MA12.1.
  *Done:* rewritten as the module's reference, as MA12.1: a summary and a pointer to the tutorial,
  contents, *What it needs* (Feldspar 0.1.8, for the anchored relation of the read rules), *Setting
  up Google*, *How the work goes* (the seven services, step by step), the screen before the tables,
  each agent skill's tools by name, the tests by file, and *What is checked by hand*. The plan's
  "(decision N)" and the stale "publishing comes later" are gone. `test/docs.test.mjs` (8): every
  table, service, setting, action, alert kind, skill and tool named; the pinned version and its end;
  the screen's address from the package name; the file store, the `csp` key and the hosts; every
  test file listed; links only within the module, to headings that exist; no milestone, decision,
  `plugins/google-ads` or "being built". 167 tests in all.
- [x] GA17.2 `TUTORIAL.md`: an agency, one client, one property, a Search launch and a Display launch
  from a brief to results.
  *Done:* a UK plant nursery (Moss Lane Nurseries, GBP) and its shop, in 16 steps: Visits and its
  Google destination on the property, the module's settings, the Google setup in short, the
  connection and the client, tagging, a brief, keyword ideas (refused at Explorer, said so), the
  Search launch (keywords, negatives, a responsive search ad, sitelinks; a budget over the limit as
  the error to see), Check with Google and exemptions, Approve and Turn on, pictures and a logo, the
  Display launch (segments, a custom segment, an excluded site, the sketch, brand safety), the first
  days (search terms, alerts, actions), a week of `ga_periods`, the portal, and what trips people
  up. Its links stay within the module; the docs test checks it uses the module's own names.
- [x] GA17.3 `docs/tutorial-visits.md` §13 names the Google module next to Meta ads, by package name.
  (A core change: its own commit.)
  *Done:* a paragraph after Meta ads': `@saltcorn/feldspar-google-ads`, the suffix of §4 and
  `assetgroup` for Performance Max, conversions still through Visits' destination (§10), and its
  repository. **Not committed:** it is to go on `google-ads-core` as its own commit, with its own
  CHANGELOG entry (written below the module's, for that commit). `plugins/README.md` also points to
  the tutorial (this branch only).

# GA18 — Moving it out

- [x] GA18.1 A repository, `github.com/saltcorn/feldspar-google-ads`, by `git subtree split
  --prefix=plugins/google-ads`; its tests run there from a fresh clone with no file from this
  repository. `package.json` no longer private, with the repository and the files npm ships;
  `LICENSE`; `.gitignore`; a test workflow.
  *So far:* the split (18 commits, all the branch's, its tree identical to `plugins/google-ads`) is
  `main` of the clone `~/feldspar-google-ads`, with the standalone changes made there and **not
  committed or pushed yet**: `package.json` not private, with `repository`, `homepage`, `bugs`,
  `keywords` and `files` (`*.js`, the manifest, README, TUTORIAL, LICENSE: 42 files, no tests or
  scripts); MIT `LICENSE` and `.gitignore` as Meta ads'; `.github/workflows/test.yml` (`npm test` on
  Node 22 and 24); README and tutorial install it as an npm package, `index.js` no longer speaks of
  the plan. The manifest test checked `private: true`; it now checks what is published (not private,
  the repository, `files`, `LICENSE`). 167 of 167 tests pass from a copy of the files in an empty
  folder (Node 26). Committed and pushed by hand (`a89d4c8`); the workflow passes on Node 22 and 24.
- [x] GA18.2 Published to npm. Installed from npm on a scratch instance **over** the bundled copy, as an
  upgrade (decision 2): tables, files and settings kept; the screen and the content-security key at
  the same names. The secrets in no log line.
  *Rehearsed with the packed tarball as the npm specifier* (an npm install of the same package name
  is an upgrade: `ModuleServices::install_module` keeps the row), on a scratch instance of this
  branch: bundled install, settings (an OAuth client secret among them), a client, a connection
  with a throwaway service account key (Google refused it: account not found, on the row) and a
  picture in `google-ads-media` (checked: PNG 1200×628, landscape). After the npm install: the same
  module id, settings (secret kept), permissions (no permission request), issues (none), screen
  (`feldspar-google-ads`, `agency`), csp key `@saltcorn/feldspar-google-ads:pictures`, services (all
  seven running), tables and rows, and the store's file. The secret setting, the key and the admin's
  password are in no line of the server's log nor any file of its data folder; the setting is
  stored only on the module's `_fd_modules` row.
  *From the registry* (0.1.0, published by hand, 42 files, shasum as the dry run's), the same
  rehearsal with the name `@saltcorn/feldspar-google-ads` as the specifier found a **core bug**: the
  row said npm but the files were still the bundled copy, because `npm install <name>` with no
  version keeps the specifier the project already saved for that name, here
  `file:…/plugins/google-ads`. The tarball had hidden it, being a specifier of its own. Fixed in
  `sc-module`'s installer (`registry_spec`): a bare name whose saved specifier is not a registry
  range (a `file:` path, git or URL) is asked for as `<name>@latest`, which npm saves as `^0.1.0`;
  a name with a version, a path or a URL is passed as typed. With the fix, on a scratch instance with
  its own `--modules-dir`: the package resolved from registry.npmjs.org (no `test/`, no `scripts/`),
  and the same id, settings, permissions, screen, csp key, seven services running, tables, rows and
  file as before, and no secret in the log or the data folder. Uninstalled, the database dropped.
  The fix is core, so it goes on `google-ads-core` with GA18.4.
- [x] GA18.3 `plugins/google-ads` and its line in `plugins/README.md` removed from the branch;
  `bundled_catalog.rs` passes.
  *Done:* both removed (not committed); `bundled_catalog` 18 of 18. Nothing else in the repository
  named the folder: Visits' tutorial names the npm package and links the new repository.
- [~] GA18.4 What is left for core is only the separate commits named above, each with its CHANGELOG
  entry, on `google-ads-core`; that is what is merged. Two: Visits' tutorial paragraph (GA17.3) and
  the installer's `@latest` for an upgrade from a bundled copy (GA18.2).
  *So far:* one patch for each, made against `origin/main` (`c7842d7c`), which has neither file
  changed since this branch left it; both apply in order with `git apply --check`. Left: the branch
  and its two commits, by hand. This file is not merged.

# Later (not part of this plan)

- Video (YouTube in-stream) campaigns, and uploading films to YouTube.
- Shopping and Performance Max with a Merchant Center feed.
- Customer Match from the property's consented lists, over a new link permission (proposal §10.6, §11).
- Policy exemptions and recommendations applied in bulk.
- Rules that act (pause, budget) by themselves, within a person's limits, off by default.
- The Google Ads Transparency Center, for looking at competitors' ads.
- Meta ads catching up: the common daily table and approval as a permission (proposal §9.3).
