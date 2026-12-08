# Google ads (`@saltcorn/feldspar-google-ads`)

A Feldspar module for an agency that runs Google Search and Display ads for its clients. It goes on
the agency's **marketing instance**, next to the Marketing module (`@saltcorn/feldspar-marketing`),
which asks the clients' sites (properties) for landing pages and collects their visits and sales.

**Status: being built.** This version has its settings, the Marketing tables it reads, its client
for the Google Ads API, **connections** to Google, the **Google Ads accounts** they reach, the
agency's **clients**, **alerts** when credentials or accounts need a person, and a **mirror** of
each client account's campaigns, ads, keywords and assets, with Google's history of changes made
outside the module, **results by day**: what each ad, campaign, keyword and search term cost
and did, a **media library** of pictures, logos and YouTube videos, and **tracking**: whether each
account is tagged for Visits and what each campaign bids on (below). What it will do next, in order: build Search, Display, Performance Max and Demand Gen campaigns
as drafts a person approves before anything is spent, raise more alerts, put spend beside results,
and give each client a portal of their own.

It imports nothing from the Feldspar repository, and nothing from the Meta ads module.

## What the agency needs from Google

Set these up once, in this order:

1. **A Google Ads manager account** for the agency,
   with **each client's Google Ads account linked under it**: the manager sends a link request with
   the client's customer id, and the client accepts it in their own account. Managers under the
   manager are fine: the module walks the whole tree.
2. **A Google Cloud project** of the agency's own, with the **Google Ads API** enabled. Keep it
   apart from the project of the Visits module's Data Manager credentials (below).
3. **The project's access level**, on the Google Ads API page of the project in the Cloud Console
   (APIs & Services → Google Ads API). A new project has **Test**, which reaches only test
   accounts. Apply there for **Explorer**, granted after an automated review: real accounts, 2,880
   operations a day. That is enough for a handful of client accounts. **Basic** (15,000 a day, and
   Keyword Planner) needs Google to verify the project's **brand** first, then an automated review;
   **Standard** (no limit) is a manual audit of about ten business days. There is
   no developer token any more: access belongs to the project.
4. **A service account** of that project (IAM & Admin → Service accounts) with a **JSON key**
   (Keys → Add key → JSON). Google recommends one for this: nobody signs in, and nothing ends
   unless the key is deleted.
5. **Add the service account's email as a user of the manager account**, in Google Ads under
   Admin → Access and security → Users, with **Standard** access (not Admin, which it does not
   need). Added to the manager, it reaches every client account under it. One email can be added
   to at most 20 accounts directly, so add it to the manager, not to each client.
6. In this module: set the access level and the manager's customer id in its **settings**, then add
   a **connection** with the JSON key (below).

**Why not the Visits module's credentials?** Visits sends conversions to Google with a service
account that may only do that. The Google Ads API has one scope, `adwords`, for reading and
writing alike: whoever holds this key can create campaigns and spend the clients' money. Keeping
the two in separate Cloud projects means a key leaked from one does not open the other.

**If the organisation forbids service account keys**, a person of the agency can sign in instead
(an OAuth client in the module's settings, and their refresh token on the connection). The OAuth
consent screen must be published, not left in *Testing*, whose refresh tokens end after 7 days;
a refresh token also ends after six months unused, or when its person leaves.

## Installing

1. Install **Marketing** first (Modules → install from npm `@saltcorn/feldspar-marketing`).
2. Install **Google ads**. It asks to reach `googleads.googleapis.com` and `oauth2.googleapis.com`,
   and nothing else.
3. Open its settings, set the access level and the manager account, and **save them once**, even if
   you change nothing else. The module may read only the tables its saved settings name, so until
   they are saved it reads none, and its card lists nothing under **Reads**. After saving, the card
   lists `mk_results`, `mk_param_results`, `mk_briefs` and `mk_properties`.

## Settings

| setting | default | what it is |
|---|---|---|
| The Cloud project's access level | `explorer` | `test`, `explorer`, `basic` or `standard`, as the Cloud Console shows it. The module keeps its calls under that level's daily operations |
| Manager account's customer id | — | the agency's manager account, like `123-456-7890`, through which the clients' accounts are reached (sent as `login-customer-id`). Empty when the service account was added to each client's account directly |
| Roles that may approve spending | — | role ids, with commas between, whose users may approve a launch and turn it on, besides admins. Empty: admins only |
| Conversion actions kept as columns | — | one per line, a column name and a conversion action's name in Google Ads, like `purchase = Purchase (Visits)`. Each gets two columns in `ga_insights`, `conv_purchase` and `conv_purchase_value`. Name the actions Visits sends conversions to. At most 10 |
| Conversion actions Visits sends to | — | one action name per line. The service `tracking` checks that each is at every client account, an import of conversions from clicks, and primary. Empty: the actions kept as columns |
| Days read again for late conversions | `30` | 1 to 90: the last days whose results are read again daily (below). Make it the longest conversion window of the accounts' actions |
| Months of results to fetch for a new account | `13` | 0 to 37: how far back a newly connected account's results by day are fetched |
| OAuth client id | — | only for an agency whose organisation forbids service account keys, which signs in as a person instead |
| OAuth client secret | — | kept secret: never shown again, never logged. Only with the client id |
| Google Ads API version | `v26` | the version every call uses; change it only when this README says a newer one is supported |
| Marketing results table | `mk_results` | visits, conversions and revenue by day and ad, read only |
| Marketing results by parameter table | `mk_param_results` | the same by other link parameters (a Performance Max asset group), read only |
| Marketing briefs table | `mk_briefs` | the landing pages asked for, read only |
| Marketing properties table | `mk_properties` | the instances the landing pages are on, read only |
| Google Ads API address | `https://googleads.googleapis.com` | for tests only |
| Google OAuth token address | `https://oauth2.googleapis.com/token` | for tests only |

The two addresses take `https://`, or `http://` to this machine (a test's fake Google); anything
else is refused.

## Connections, accounts and clients

The module's tables are admins' only:

- **`ga_connections`**: one set of Google credentials each. Paste the whole JSON key file into
  *Key or refresh token* (a secret field: kept sealed, never shown again, never logged). A person's
  refresh token goes in the same field.
- **`ga_accounts`**: the Google Ads accounts the connections reach, managers and client accounts,
  with their status, currency, time zone, auto-tagging, tracking template, final URL suffix and
  billing. The health service writes them; **give each client account its client**. An account
  with no client is left alone, and a manager account never has one (it has no ads of its own).
- **`ga_clients`**: the agency's clients, with their limits (a monthly spend limit, the largest
  daily budget of a campaign), targets (cost per conversion, return on ad spend), currency and
  brand terms. Money is in **micros**, as Google counts it: 12.50 is `12500000`.
- **`ga_alerts`**: what needs a person. An alert ends by itself when its problem goes; dismiss one
  you have dealt with.

**The service `health`** checks each enabled connection when it is added, when its credentials
change or *Look again* is ticked, and then daily:

1. It **signs in afresh**, so a deleted key, a removed service account or a revoked refresh token
   is seen the same day.
2. It **lists the accounts the credentials reach**, and under each manager account its client
   accounts, every manager under it too. New accounts are added without a client. An account under
   a manager is reached through the top manager (its *Reached through*, sent as
   `login-customer-id`).
3. For each **account with a client** it reads the account's settings and its billing. An account
   just given a client is read within a minute.
4. It writes each problem on its row and raises an alert: credentials Google refuses; an access
   level that does not reach real accounts (Test); reaching no account, or not the manager in the
   settings; a list Google would not give; an account suspended, cancelled, closed or not enabled;
   one without billing, or whose billing waits for Google's approval; a manager given a client; an
   account that could not be read; an account the connection no longer reaches. An account's
   alerts are raised only when it has a client; the rest is on its row.

Listing costs one operation per manager account, and each account with a client two more a day,
against the access level's daily operations. When Google cannot be reached, or asks to wait, the
connection says *could not check it* and is tried again in a quarter of an hour.

## The mirror

**The service `sync`** keeps what each Google Ads account with a client has at Google in tables, so
that reports, rules and the client portal read tables rather than Google, and so that what Google
no longer has is still there. It reads open client accounts that have a client, through their
connection.

| Table | What |
|---|---|
| `ga_campaigns` | Every campaign: type and subtype, status and serving status, budget, bidding strategy and its targets, networks, start and end, final URL suffix, tracking template, labels |
| `ga_budgets`, `ga_bidding_strategies` | Budgets (a shared one once) and portfolio bidding strategies |
| `ga_ad_groups`, `ga_asset_groups` | Ad groups, and Performance Max's asset groups |
| `ga_ads` | Ads: headlines (with where each is pinned and Google's performance label) and descriptions, paths, final URLs, ad strength, and Google's policy review |
| `ga_keywords` | Keywords: match type, bids, Google's first-page and top-of-page estimates, quality score with its three parts |
| `ga_negatives` | Negative keywords of an ad group, a campaign, or a shared list (`level`) |
| `ga_shared_sets`, `ga_shared_set_campaigns` | Shared lists (negative keyword lists and others) and the campaigns using them |
| `ga_assets`, `ga_asset_links` | Assets (text, pictures, YouTube videos, sitelinks, callouts, snippets) and where each is used: the account, a campaign, an ad group, an asset group or an ad, with an ad's performance label |
| `ga_conversion_actions`, `ga_labels` | Conversion actions (whether each is primary, its windows) and labels |
| `ga_campaign_goals`, `ga_goal_configs`, `ga_custom_goals` | Which conversion actions each campaign bids on: its goals by category and origin, whether it uses the account's goals or its own, and its custom goal |
| `ga_recommendations` | Google's recommendations. Shown, never applied |
| `ga_changes` | Changes Google's history shows that the module did not make, with who made them as Google says |

Every mirror row has its account, Google's **resource name** (`customers/…/campaigns/…`, unique)
and id, the whole row as Google gave it (`data`, in GAQL's names), `at_google`, and when it was read
and found gone. Rows are never deleted: what Google no longer has gets `at_google` off. A parent is
a reference with its resource name beside it (`campaign`, `campaign_resource`), so a row read before
its parent is linked when the parent comes. Money is in micros, in the account's currency.

**Policy.** An ad Google disapproved or limited says why in `refused_because`, in words: the
approval, each policy topic that is a finding (not one that only describes), and its evidence: the
text, the site, the landing page that answered an error, the countries it is limited in. Keywords
and assets have the same.

**When it reads:**

- **All of it once a day**, and first: one search per kind, about twenty operations an account.
  What the mirror has that the read did not give is marked gone.
- **What changed, every quarter of an hour** (every hour at Test or Explorer access, to spare their
  daily operations): Google's change list (`change_status`), then each changed thing read again,
  one search per kind changed. Google lists only the latest change of each thing, at most 10,000
  in a read; more than that and the account is read whole instead. The change list does not cover
  portfolio bidding strategies, conversion actions, labels, members of shared lists, asset group
  assets or recommendations: those are a day old at most. Ads whose review is in progress are read
  again at every read, so a disapproval is seen within the quarter.
- **Google's change history** (`change_event`) at the end of each read: changes made in the Google
  Ads web interface, by Google's auto-applied recommendations, by scripts, rules or another tool go
  into `ga_changes`. Google keeps 30 days of it and leaves out **Google Ads Editor's** changes (the
  mirror still sees them, through the change list). Changes made with the connection's own service
  account through the API are the module's own and are not kept there.
- **Auto-applied recommendations**: the recommendation types the account lets Google apply by
  itself are on its row (`auto_applied_recommendations`). They change campaigns without a person
  here; the module never changes that setting.

Accounts **take turns**, four searches at a time, so a large account does not hold up the others.
A read that Google's quota stops goes on from where it stopped, after a restart too (a whole read's
progress is on the account's row, `mirror_job`). Why an account could not be read, or which part of
it, is in `mirror_problem`.

## Results by day

The service `insights` keeps what each account's ads cost and did, day by day, for as long as you
keep the rows (Google keeps results by day for 37 months). It starts on an account once the mirror
has read it whole, so each row is linked to its campaign, ad group, ad and keyword; Google's ids are
kept beside the links whatever the mirror has.

| table | one row per |
|---|---|
| `ga_insights` | ad, day and network (`SEARCH`, `SEARCH_PARTNERS`, `CONTENT` for Display, `YOUTUBE`, …): cost, impressions, clicks, interactions, conversions and their value (those campaigns bid on, and all), video views, and the conversion actions the settings name as columns. Performance Max has no ads: its rows are by asset group (`level` `asset_group`), its networks together |
| `ga_campaign_days` | campaign and day: cost, clicks, conversions, impression share and what was lost to budget and to rank, on Search and on Display apart, and whether it was limited by budget |
| `ga_keyword_days` | keyword and day: cost, clicks, conversions, and the quality score and its parts as they were that day |
| `ga_search_terms` | search term, day, ad group and the keyword it matched, with whether it is already a keyword or a negative |

Every row has `platform` `google`, the account's `client`, its day (the **account's** day, in its
time zone, as Google reports it, with the time zone beside it), the account's currency, and money in
micros. Rows of different currencies are never added up. `campaign_id`, `group_id` and `ad_id` are
the ids the final URL suffix puts in a visit's `utm_id`, `utm_term` and `utm_content`, so spend can be
put beside what the Marketing module counted.

- **When.** Yesterday and today every hour (every three hours at Test or Explorer access, to spare
  their operations). Daily, the last 30 days (the setting) again: Google adds a conversion to the day
  of the click that led to it, for as long as the conversion action's window (30 days unless changed,
  90 at most), so a day's conversions grow after the day. A new account is first read for those days,
  then fetched back a week at a time, newest first, to the months the settings say; how far it has
  got is on the account's row (`results_backfill_to`), so a restart goes on from there.
- **A day read again replaces its rows**, and a row Google no longer gives for the days read is
  deleted. These tables are Google's figures: do not edit them.
- **Cost.** Each read of a range is five searches, seven with conversion columns (Google gives a
  conversion action's own conversions only without cost beside them, so they are a search of their
  own). At Explorer access an account costs 45 to 63 operations a day once its history is
  fetched; fetching 13 months of it costs 270 to 370 more, spread out under the daily limit.
- **Search terms are not all there.** Google leaves out search terms that too few people searched
  for, for their privacy, and does not say how many. The terms of an ad group add up to less than the
  ad group, often much less on broad match.
- A report Google refuses is written in `results_problem` and the others are read; Google's quota
  leaves a read where it stopped.

## The media library

Pictures and logos for responsive display ads, Performance Max and Demand Gen, and YouTube videos.
The service `media` looks after them.

| table | what it holds |
|---|---|
| `ga_media` | a picture or a logo (`kind`), its file in the store `google-ads-media`, its client (empty for the agency's own), and what the checks found: format, size in pixels and bytes, shape, the shapes it fits, and why it cannot be used if it cannot |
| `ga_media_uploads` | a picture at an account, as an image asset. Add a row (the file and the account) to upload it; Google's resource name is kept there |
| `ga_media_imports` | bring in an account's image and YouTube video assets, or a brief's images. Add a row with the account, or with the brief's id and a client |
| `ga_videos` | a YouTube video, by its id or address: Google Ads takes films only as YouTube videos. Its title comes from an account's video asset of it, once the mirror has one; its length and shape are a person's to give |

The file store `google-ads-media` is made on install, on the data directory, unless there is one of
that name already: make one first to keep the files elsewhere.

**Google's specifications**, as `checks.js` has them (December 2026; change them there when Google
does). A picture or logo is a JPEG, PNG or still GIF of up to 5120 KB, and within 1% of one of these
shapes, at least the size given:

| shape (Google's name) | ratio | at least | used by |
|---|---|---|---|
| landscape (`MARKETING_IMAGE`) | 1.91:1 | 600 × 314 | Display, Performance Max, Demand Gen |
| square (`SQUARE_MARKETING_IMAGE`) | 1:1 | 300 × 300 | Display, Performance Max, Demand Gen |
| portrait (`PORTRAIT_MARKETING_IMAGE`) | 4:5 | 480 × 600 | Performance Max, Demand Gen |
| tall portrait (`TALL_PORTRAIT_MARKETING_IMAGE`) | 9:16 | 600 × 1067 | Demand Gen |
| square logo (`LOGO`) | 1:1 | 128 × 128 | Display, Performance Max, Demand Gen |
| landscape logo (`LANDSCAPE_LOGO`) | 4:1 | 512 × 128 | Display, Performance Max |

A picture that fits none of its kind's shapes, an animated GIF, another format, or a file too large
is refused when it is checked, with the reason on its row, and is never uploaded. Google itself
checks the shape only when a picture goes into an ad; the module checks it before.

- **Uploads.** A picture is sent whole, as an image asset, and written in the change log first.
  Google keeps one asset per picture in an account: the same bytes sent again come back as the asset
  it has, under the name it has, so a picture is never made twice. The module does not even send
  the same bytes twice to one account. Google refusing the picture (its format, its size) fails the
  upload at once, with Google's words; a passing failure is tried again a quarter of an hour later.
- **A new file** on a row is checked again, and its accounts get the new picture.
- **Imports call Google for nothing.** An account's image assets come from the mirror, which reads
  every asset of the account, so those of its ads are among them. They come in **without their
  files**, ready at that account, checked from what Google says of them (a picture Google uses as a
  logo is a logo). The module does not download them: Google keeps them on
  `tpc.googlesyndication.com`, which is not one of its network hosts. To use one in another account,
  give its row a file. A brief's images are written to the store; a picture the client has already
  (the same bytes) is not kept twice.

### The change log

Every write the module sends to Google is a row of `ga_changes` per operation, with `origin`
`module`: who it was for, the operation without credentials (a picture's bytes are kept as their
length), written as `sending` before it is sent, then `done` with what Google made, `refused` with
Google's errors, or `unknown` when no answer came and it may have been made. The changes made outside
the module (`origin` `outside`) are in the same table.

## Tracking and conversion actions

Visits counts an ad's visits and sends its conversions back to Google (through its Data Manager
destination; this module never sends a conversion). For that, every ad must be tagged, and every
campaign that bids on conversions must bid on actions that receive them. **The service `tracking`**
checks each account the mirror reads, daily and after each whole read, with two searches: when each
conversion action last received a conversion, and each campaign's conversions by action in the last
30 days.

**Tagging.**

- **Auto-tagging** must be on: Visits sends conversions by the `gclid` Google adds to each click.
- **Every campaign needs the final URL suffix** Visits reads. It can be the campaign's own, or else the account's:

  ```
  utm_source=google&utm_medium=cpc&utm_id={campaignid}&utm_content={creative}&utm_term={adgroupid}
  ```

  These give the campaign, the ad and the ad group.
- **A Performance Max campaign** has no ads or ad groups. Google fills `{campaignid}` and
  `{assetgroupid}` there, but not `{creative}` or `{adgroupid}`. So its suffix needs
  `&assetgroup={assetgroupid}` added, which needs no custom parameter.
- **In Visits:** add `assetgroup` to the setting *URL parameters to keep*. The marketing link then
  reports results by asset group in `mk_param_results`.
- **Ads and asset groups with a suffix of their own** replace the campaign's, so they are checked too.
- **A tracking template** must contain `{lpurl}`, and must not set `utm_` parameters of its own.

**Conversions.** Each campaign gets a sentence in `conversions_note`, such as `Bids on "purchase"
(last received 2 days ago, 12 in the last 30 days).`

- **What a campaign bids on** (`bids_on`): the account's enabled primary actions, in each category
  and origin its goals bid on, plus the actions of its custom goal, primary or not.
- **It is a problem** (`conversion_problem`) when a campaign bids on conversions but has no action
  to bid on, or when an action it bids on received nothing for 7 days.
- **The actions Visits sends to** (the setting *Conversion actions Visits sends to*; empty means the
  actions kept as columns) must be at the account, of the kind Visits can send to (an import of
  conversions from clicks, `UPLOAD_CLICKS`), and primary. Anything else is written in the account's
  `conversion_problem`.

**Stages.** Some clients' sales go through stages, such as lead, qualified, opportunity and won. Give
such a client the conversion action of each stage in `ga_clients.conversion_stages`, one per line,
first stage first.

- Each of the client's campaigns is then told, in `stage_suggestion`, the furthest stage with 30
  conversions or more in the last 30 days, the number Google asks for so that its bidding can learn.
- When no stage has 30, it suggests the stage with the most.
- Making the stage primary is a person's job, in Google Ads.

**Alerts.** What is wrong is on the rows: `tracking_problem` and `conversion_problem` on
`ga_accounts` and `ga_campaigns`. Each account also gets one alert for tagging (`tracking`) and one
for conversions (`conversions`). The alerts name enabled campaigns only; a paused campaign's problems
are on its row.

**Fixes.** To have the module turn on auto-tagging or set a suffix, add a row to `ga_tracking_fixes`:

- **What it changes:** the account, a campaign, or a Performance Max asset group.
- **The suffix:** leave it empty for Visits' own (with the asset group for Performance Max). Any
  other parameters the old suffix had are kept after it.
- **How it is sent:** the module checks it, then Google checks it (`validateOnly`), and then it is
  sent and logged in `ga_changes`, with who asked.
- **What it never touches:** only auto-tagging and the final URL suffix are changed. Nothing is
  turned on or off, and templates are a person's to change in Google Ads.

Campaigns the module makes itself (launches, later) carry the suffix from the start. A launch
without it cannot be saved.

## How it talks to Google

`gads.js` is the module's one client for the Google Ads API, over REST (`googleads.googleapis.com/v26/…`).

- **Signing in.** With a service account's JSON key, the module signs a short request with the key
  and exchanges it at Google's token address for an access token; the key itself is never sent.
  With the OAuth fallback, it exchanges the person's refresh token, with the settings' OAuth client.
  An access token is kept in memory until a minute before it ends, and asked for again if Google
  stops taking it early. It is sent in the `Authorization` header only. No `developer-token` header
  is sent: Google ended developer tokens in September 2026.
- **Reading** is GAQL (the Google Ads Query Language) through `searchStream`, or `search` page by
  page. The fields read of each resource are listed in `gaql.js`. Rows come back in GAQL's names
  (`metrics.cost_micros`), with money in **micros** (millionths of the account's currency) as whole
  numbers and ids as text; a value Google leaves out because it is zero, false or empty is filled in.
  Days are the account's: `segments.date` counts in the account's time zone, not the server's.
- **Writing** is `mutate`, one service's operations or several resources at once (`googleAds:mutate`,
  where a campaign can name its new budget by a temporary id). `validateOnly` has Google check a
  change fully without making it. Every other write is recorded in the module's change log before it
  is sent and after it is answered; the client refuses a write without one. With `partialFailure`,
  each operation's outcome is kept apart.
- **Errors** keep each of Google's errors (its code, message, the field it is about, policy
  findings) and the request id, with Google's message first and what to do about the common ones:
  an access level that does not reach the account or the service, a service account that is not a
  user of the account, a manager account that is not set, an account not enabled. No secret is ever
  in an error or a log line.
- **Trying again.** A read is tried again, with backoff, after Google's passing errors and after no
  answer. A write is tried again only when Google says nothing was done (its quota, or another change
  to the same objects at once): a write that got no answer may have been made, so it is never sent
  twice.

### Limits

Google limits the operations of the Cloud project in any 24 hours by its access level (Explorer
2,880, Basic 15,000, Standard none). A search is one operation however many pages it has; each
operation of a mutate is one, checked with `validateOnly` or not. The module counts them, for every
service at once, against the access level in its settings: from 80% of the day's limit it spaces its
calls, and at the limit it waits for the oldest to be a day old. When Google refuses a call for its
quota, calls stop for the delay Google gives (for the one account, when the limit is the account's),
or else for a minute, doubling while Google keeps refusing. A wait of more than a minute is not
waited: the service comes back later. The count is kept in memory, so a restart starts it again;
Google's own refusals then hold the module back.

## The Google Ads API version

One version, pinned in `settings.js` (`API_VERSION`): `v26`, released 14 October 2026, to be sunset
in November 2027. Google releases a new major version about four times a year and keeps each for
about twelve months, so this module moves to a newer one at least once a year; a release of the
module that does says so here.

Moving to a new version:

1. Read Google's release notes and upgrade guide for every version in between.
2. Record the new version's fields, and see that the module's are all still there:
   ```
   curl -o /tmp/discovery.json 'https://googleads.googleapis.com/$discovery/rest?version=v27'
   node scripts/fields-from-discovery.mjs /tmp/discovery.json
   ```
3. Change `API_VERSION` in `settings.js` and its end date here, and run the tests.
4. Run the hand check below against a real account.

## Development

```
cd plugins/google-ads
npm test          # node --test test/*.test.mjs
```

No test calls Google: they use a fake Google (`test/fake-google-ads.mjs`) for the API and the token
address.

### Hand check against Google

`scripts/hand-check.mjs` reads a real account with a service account's key and checks one change
with `validateOnly`, which makes nothing. It also mirrors the account as the service `sync` does,
whole and then its changes, into a database in memory, and prints how many rows each table got,
and then reads its results of the last 7 days as the service `insights` does, with the account's
first conversion action as a column. Last, it makes a plain landscape PNG, checks it as the media
library does, and checks its upload as an image asset with `validateOnly`. Then it checks the
account's tagging and conversion actions as the service `tracking` does. It also checks, with
`validateOnly`, the fix that would turn on auto-tagging and set Visits' suffix on the account.
Whoever holds the key runs it on their own machine; what it prints holds no secret:

```
node scripts/hand-check.mjs <service-account-key.json> <customer id> [manager's customer id]
```

It lists the accounts the key reaches, then walks them as the health service does, reads the
account's settings and billing as the health service reads an account with a client, its name,
currency, time zone and tagging, its campaigns' last 7 days, and Google's answer to a new campaign
budget, checked only. It writes nothing anywhere.
