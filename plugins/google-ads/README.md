# Google ads (`@saltcorn/feldspar-google-ads`)

A Feldspar module for an agency that runs Google Search, Display, Performance Max and Demand Gen
ads for its clients. It goes on the agency's **marketing instance**, next to the Marketing module
(`@saltcorn/feldspar-marketing`), which asks the clients' sites (properties) for landing pages and
collects their visits and sales.

It reaches the clients' Google Ads accounts through the agency's manager account; keeps their
campaigns, ads, keywords and assets, and what each cost and did by day, for longer than Google does;
keeps a library of pictures, logos and YouTube videos; checks that every account is tagged for
Visits; builds new campaigns as drafts that a person approves before anything can spend, and makes
them at Google paused; puts each ad's spend beside the visits and sales its landing page counted;
watches what runs and raises alerts that suggest and never act; helps plan with Google's keyword
ideas, forecasts and reach; gives agents skills to read and to draft; and gives each client's people
a portal with their own results, where they can comment on a launch and approve it.

**New to it?** Follow the [tutorial](TUTORIAL.md): one agency, one client, one property, and a
Search launch and a Display launch from a brief to their results. This README is the reference.

## Contents

1. [What it needs](#what-it-needs), [Installing](#installing) and [Settings](#settings)
2. [Setting up Google](#setting-up-google): the manager account, the Cloud project and its access
   level, the service account
3. [How the work goes](#how-the-work-goes)
4. [The Google ads screen](#the-google-ads-screen)
5. [Connections, accounts and clients](#connections-accounts-and-clients)
6. [The mirror](#the-mirror), [results by day](#results-by-day) and
   [results next to spend](#results-next-to-spend)
7. [Tracking and conversion actions](#tracking-and-conversion-actions)
8. [The media library](#the-media-library) and [the change log](#the-change-log)
9. [Launches](#launches): [Search](#launches), [Display](#display-launches),
   [Performance Max](#performance-max-launches) and [Demand Gen](#demand-gen-launches)
10. [Help for planning](#help-for-planning-keyword-ideas-forecasts-and-reach): keyword ideas,
    forecasts and reach
11. [Approving, publishing and changing what runs](#approving-publishing-and-changing-what-runs):
    spend approvers, policy exemptions, turning on
12. [Guidance: rules and alerts](#guidance-rules-and-alerts), and
    [emails](#emails-and-the-weekly-summary)
13. [Agents](#agents)
14. [The client portal](#the-client-portal)
15. [How it talks to Google](#how-it-talks-to-google) and its [limits](#limits) (quota)
16. [The Google Ads API version](#the-google-ads-api-version), and moving to the next
17. [Development](#development) and [what is checked by hand](#what-is-checked-by-hand)

## What it needs

- **Feldspar 0.1.8 or later.** Its formulas take a relation anchored at the row a key leads to
  (`clientⱵga_client_usersↃclient`), which the read rules for the client's people use. An older
  Feldspar refuses those rules, and with them the whole of the module's table changes; the card
  says why.
- **The Marketing module**, for the landing pages (briefs) and the visits and sales (results), and
  on each property **Visits**, with ads tagged as [Tracking](#tracking-and-conversion-actions) says.
  Without them the module still mirrors, launches and reports spend, but an ad cannot take its
  landing page from a brief and Visits' columns are empty.
- **The agency's own Google Ads manager account and Google Cloud project** ([Setting up
  Google](#setting-up-google)). The module brings no credentials of its own.

It imports nothing from Feldspar's own code, and nothing from the Meta ads module: it uses only the
module API (declared tables, services, file stores, `reads`, actions, agent skills, an admin screen,
routes, a `csp` suggestion and `apps: build`).

## Installing

1. Install **Marketing** first (Modules → install from npm `@saltcorn/feldspar-marketing`).
2. Install **Google ads**. It asks to reach `googleads.googleapis.com` and `oauth2.googleapis.com`,
   and nothing else, and to build applications (`apps: build`), to write the client portal into one
   when an admin asks.
3. Open its settings, set the access level and the manager account, and **save them once**, even if
   you change nothing else. The module may read only the tables its saved settings name, so until
   they are saved it reads none, and its card lists nothing under **Reads**. After saving, the card
   lists `mk_results`, `mk_param_results`, `mk_briefs` and `mk_properties`.
4. Do the steps of [Setting up Google](#setting-up-google), add a connection, then open **Google
   ads** from the module's card.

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
| Trigger that emails alerts | — | the name of a trigger of the `send_email` action the module runs with each email of new alerts and each weekly summary (below). Empty sends nothing |
| Send alerts to | — | the agency's addresses, with commas between, given to the trigger as `payload.to` |
| Google Ads API address | `https://googleads.googleapis.com` | for tests only |
| Google OAuth token address | `https://oauth2.googleapis.com/token` | for tests only |

The two addresses take `https://`, or `http://` to this machine (a test's fake Google); anything
else is refused.

## Setting up Google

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

## How the work goes

Seven services do the work in the background; people decide. A client's ads go through these steps,
most of them on the agency's screen, **Google ads**, opened from the module's card:

1. **Connect.** A connection (a service account's key) is added once; the service **health** lists
   the Google Ads accounts it reaches under the manager account, and checks the credentials and the
   accounts daily. Each client account is given its client
   ([Connections, accounts and clients](#connections-accounts-and-clients)).
2. **Mirror.** From then on the service **sync** keeps the client's campaigns, ad groups, ads,
   keywords and assets in tables, with Google's history of changes made elsewhere, and the service
   **insights** keeps what each cost and did by day ([The mirror](#the-mirror),
   [Results by day](#results-by-day)).
3. **Tag.** The service **tracking** checks that each account is tagged for Visits (auto-tagging and
   the final URL suffix) and what each campaign bids on, and sets the tags when a person asks
   ([Tracking and conversion actions](#tracking-and-conversion-actions)).
4. **Media.** Pictures and logos go into the library, where the service **media** checks them
   against Google's specifications and uploads them to an account when an ad needs them; films are
   YouTube videos ([The media library](#the-media-library)).
5. **Plan and draft.** A launch (a campaign with its ad groups or asset groups, ads, keywords,
   assets and targeting) is written as a draft, by a person in the launch builder or by an agent,
   helped by Google's keyword ideas and forecasts. Its ads land on a page the Marketing module asked
   a property for (a brief). The service **launches** checks it against Google's limits and the
   client's as it changes, and with Google when asked (`validateOnly`), which makes nothing
   ([Launches](#launches), [Help for planning](#help-for-planning-keyword-ideas-forecasts-and-reach)).
6. **Approve.** An admin, a spend approver, or the client's person in the portal when the client
   wants that, approves it. A change afterwards takes the approval back.
7. **Publish, paused.** The service **launches** makes it at Google, campaign, ad groups and ads
   paused, so nothing spends yet.
8. **Turn on.** A person turns it on, now or at a time, after the client's limits are checked again.
   Pausing, resuming, budgets, ends, targets and keywords are changed with actions too, and every
   write to Google is in the change log
   ([Approving, publishing and changing what runs](#approving-publishing-and-changing-what-runs)).
9. **Watch.** The service **guidance** runs rules over what runs and raises alerts, emailed to the
   agency with a weekly summary per client. Rules suggest; they never act
   ([Guidance](#guidance-rules-and-alerts)).
10. **Report.** Each ad's spend is put beside the visits, conversions and revenue its landing page
    counted, by day, week and month ([Results next to spend](#results-next-to-spend)), which the
    client's people see in their portal ([The client portal](#the-client-portal)).

Nothing spends money without a person: everything is made at Google paused, approving and turning
on are separate steps, each by a named person, and a budget above the client's limits is refused
before Google is called.

## The Google ads screen

The module's card opens one admin screen, **Google ads** (`#/m/feldspar-google-ads/agency` in the
admin). It is a script, `screen.js`, served by the module's route `/screen.js` and mounted in the
admin's page. Every other route it calls answers an admin only, and
`/screen.js` and mounted in the admin's page). Every other route it calls answers an admin only, and
reads and writes the tables as that admin (`screens.js`), so what is done there is the admin's, as
if done in Data → Tables. **Nothing on the screen calls Google**: a route's tables keep the
connections' keys hidden, so what Google must do is asked of the services, by a row or a tick.

- **Clients.** The clients with their limits; a client's page with its limits, targets, brand terms
  and conversion stages, *Approves in the portal*, its people (below), and its accounts. The
  accounts the connections found without a client, to give one (a manager account never gets one)
  or hide; the connections, with *Look again*. A connection and its key are still added in
  Data → Tables, and the key is never shown.
- **Tracking.** For each client account: auto-tagging, the final URL suffix, the tracking template
  and what the tracking service found wrong; its conversion actions (primary, in conversions, the
  last conversion and when Google last received one); each campaign's goals, conversions over 30
  days and the stage it should bid on. *Turn on auto-tagging and set the suffix* and *Set its
  suffix* add a row to `ga_tracking_fixes`, which the tracking service checks with Google, sends
  and logs.
- **Media.** The library: upload pictures and logos (the file goes to the admin's own upload route
  into the store `google-ads-media`, then becomes a row the media service checks), with whose they
  are; YouTube videos by id or address; bringing in an account's pictures and videos. One that a
  launch uses is not removed.
- **Launches.** The list, and the **builder** of each type: the campaign (its settings by type), the
  ad groups or asset groups, and in each its ads (or assets), keywords and negatives, and targeting
  or signals; the campaign's negatives and its sitelinks, callouts, snippets and the like. Texts are
  one a line, and **counted as you type** as Google counts them (a character of Chinese, Japanese or
  Korean is two), against the type's limits: a Search headline is 30 characters, and ending it with
  `[1]`, `[2]` or `[3]` pins it. Beside each part are the module's problems as it finds them now,
  and Google's objections and policy findings from the last check. *Check with Google* ticks the
  check the launches service makes; a segment, topic or placement search is a row it answers.
  **Approve**, **Turn on** (now or at a time) and **Ask Google for a policy exemption** (on an ad or
  keyword Google refused for a policy it may exempt, with your reason) are the actions' own code,
  as you: an admin. The client's comments and approvals from the portal are listed, and the agency
  comments beside them. The builder saves as a person: the same fields as an agent's draft skill,
  and the same refusals of what has its own button; but a person also changes an approved or failed
  launch (the approval is taken back), and adds ad groups, ads and keywords to a launch at Google,
  approved and made paused like the first. Its campaign's settings are changed with the actions
  then, and what Google has is paused there, not removed here.
- **Search terms.** A client's search terms over 7, 30 or 90 days, added up by words and ad group,
  most cost first, with what each is now (a keyword, excluded). **Add** makes one a keyword of its
  ad group; **Exclude**, a negative of its ad group or campaign; each with its match type. Each is
  a row of `ga_requests`, asked through the screen, which the launches service makes as the agent's
  requests are (checked against the client's limits, refused when not made within an hour, not sent
  again when Google gave no clear answer), logged in `ga_changes` as the admin's.
- **Recommendations.** Google's, as the mirror has them, shown and never applied; and the accounts
  that let Google apply some by themselves.
- **Alerts**, open or all, dismissed here.
- **Changes at Google.** The change log: every write the module sent, and, marked *outside*, the
  changes Google's history shows were made without it (the web interface, Google's auto-applied
  recommendations, another tool), with who made them as Google says.
- **Client portal**: writing the portal into an application (below).

## Connections, accounts and clients

All of this is on the [screen](#the-google-ads-screen)'s Clients tab. The module's tables are admins' to read and
write; a client's people read their own client's rows of some of them in the client portal, and
nothing else:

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

## Results next to spend

After each pass of the results by day, the service `insights` puts what each ad cost beside what its
visitors did on the landing pages, as the Marketing module's results say, in plain
tables a dataset or the client portal reads without joins:

| table | one row per |
|---|---|
| `ga_daily` | ad and day, or Performance Max asset group and day, its networks together |
| `ga_periods` | week (from Monday) or calendar month, and client, campaign, group (ad group or asset group) or ad, and currency |
| `ga_landing_pages` | ad or asset group Google still has: where it sends people, the brief that page is of, its status on the property, and a problem |

**`ga_daily` has the columns every ads module's daily table has**, first and in the same
order: `platform` (`google`), `client`, `account`, `account_currency`, `account_time_zone`,
`campaign_id`, `campaign_name`, `group_id`, `group_name`, `ad_id`, `ad_name`, `day`, `spend` (in the
currency's unit, 12.34), `impressions`, `clicks`, `link_clicks` (Google's clicks, which go to the
landing page), `platform_conversions` and `platform_conversion_value` (Google's), `visits`,
`conversions`, `revenue` and `revenue_other` (Visits'), `in_mirror`, `landing_page` and `brief`, so
the marketing application reads Meta's and Google's as one dataset. Google's own columns follow:
`cost_micros`, `network` (the one it cost on) and `networks` (each one's cost, impressions and
clicks), interactions, video views, all conversions, visitors, and links to the mirror's rows.

- **How they are joined.** A Search, Display or Demand Gen ad on `mk_results`' `ad`, which is the ad
  id the final URL suffix puts in `utm_content`. A Performance Max asset group, which has no ad, on
  `mk_param_results`' `params.assetgroup`, which Visits keeps when `assetgroup` is among its *URL
  parameters to keep* (see Tracking, below). Performance Max fills no ad id, so its visits in `mk_results` name no
  ad and are not counted twice. Only Visits' rows of the platform `google` count; a small group
  Visits merged into "other" names no ad, and is left out.
- **Days.** Google's are the account's, Visits' are UTC, and each is taken as it comes:
  a visit at 23:30 in New York is on the next day for Visits. Over a week or more it evens out, which
  is why cost per conversion is in `ga_periods`.
- **Currencies.** Revenue in the account's currency is `revenue`; a sale in another is in
  `revenue_other`, by currency, never added to it. `ga_periods` has a row per currency.
- **What is not known is empty, not nought.** An ad Visits names that the mirror does not have still
  gets a row, with `in_mirror` off, what Visits says of its campaign and ad group, and no spend
  (empty). An ad with no visits has 0 visits; when the results table cannot be read, Visits' columns
  are empty.
- **Which days are built.** A day is built again when its figures change, and only then: the days
  the results by day rewrite (a late conversion), the days of Visits' results the Marketing module
  fetched again (read by their ids), daily the days whose Visits' results were only deleted, and
  hourly the days of an ad the mirror has since learnt of or of an account given another client.
  `ga_daily_days` keeps which. The first time, every day of the results is built, newest first, a few
  at a time.
- **There is no keyword column.** Visits' results name the ad, not the keyword: what a keyword cost
  and did is `ga_keyword_days`, and its search terms `ga_search_terms`.

### Why Visits' count and Google's differ

`ga_periods` has the cost per conversion and the return on ad spend twice, by Visits' count
(`cost_per_conversion`, `roas`) and by Google's (`platform_cost_per_conversion`, `platform_roas`).
They are never the same, and neither is wrong:

- **Consent.** Visits counts what its property may count: a visitor who refuses cookies is a visit
  without a visitor to follow to a sale. Google models the conversions it cannot observe (below).
- **Which day.** Google puts a conversion on the day of the **click** that led to it, and adds it for
  as long as the action's window (30 days unless changed), so last week's figures still grow. Visits
  puts it on the day of the **visit** it came from.
- **Attribution.** Google's conversions follow the action's attribution model (data-driven by
  default), sharing a sale among the clicks that led to it, across Search, YouTube and Display, and
  may count a conversion for an ad that only lent a hand. Visits gives the conversion to the last
  ad click of each platform the visitor came from.
- **Views.** On Display, YouTube and Demand Gen, Google also counts **view-through** conversions,
  after an ad was seen and not clicked (in `all_conversions`, and in `conversions` for some actions),
  which Visits cannot see: nobody came from the ad.
- **Modelled conversions.** Google adds conversions it estimates for people it cannot follow
  (consent mode, browsers that block it, devices it cannot link), and says so only in total.
- **What a conversion is.** Google counts the actions included in conversions, as its settings say,
  once or many times per click; Visits counts the conversions its property names, each time.
- **Visits' own counts**, finally, come from the property's records of real visits and sales, so
  they are the ones to put beside a client's own books.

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

Campaigns the module makes itself (launches, below) carry the suffix from the start. A launch
without it cannot be saved.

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
Google's errors, or `unknown` when no answer came and it may have been made. `object` is the resource
name it changed, or for publishing the part of a launch it makes (`launch 4 campaign`, `launch 4
group 7`, `launch 4 keyword 12`, …), which is how a publish that stopped learns what it made;
`before` and `after` hold what a change to something running was and became, and `who` the person
(their email), the approver of a launch, or the trigger. The changes made outside the module
(`origin` `outside`) are in the same table. The screen's *Changes at Google* tab shows both, those
made outside marked.

## Launches

A new campaign starts as a **draft** in the module's tables, is checked by the module and by Google,
and is approved by a person before anything is made at Google. A launch's `type` is `search` (the
default, described first), `display`, `performance_max` (without a product feed) or `demand_gen`
(each below). Video (YouTube in-stream) campaigns, and Shopping or Performance Max with a
Merchant Center product feed, are not made yet; app campaigns are refused (every ad sends people to
a landing page).

**The rows of a launch:**

- `ga_launches`: the campaign. Its client and account, its goal (`sales`, `leads` or `traffic`),
  its daily budget, its bidding (`MAXIMIZE_CONVERSIONS` with an optional target cost per
  conversion, `MAXIMIZE_CONVERSION_VALUE` with an optional target return on ad spend,
  `MAXIMIZE_CLICKS` with an optional highest cost per click, or `MANUAL_CPC`), search partners and
  display expansion (both off unless ticked), locations and excluded locations (Google's geo target
  constant ids, like `[2826]` for the United Kingdom), languages (language constant ids, like
  `[1000]` for English), its first and last day and its hours in the week (the account's time
  zone), the negative keyword lists it uses, and the answer to Google's question whether it is
  political advertising aimed at the European Union, which a person must give.
- `ga_launch_groups`: its ad groups, each with a bid for `MANUAL_CPC`.
- `ga_launch_ads`: responsive search ads, at most 3 an ad group. Each has 3 to 15 headlines of up to
  30 characters and 2 to 4 descriptions of up to 90, which Google combines, and two path parts of up
  to 15. A character of Chinese, Japanese or Korean counts as two. A headline or description can be
  pinned to a position (`{"text": "…", "pin": 1}`), which is allowed and warned about: Google has
  fewer ways to combine the ad. Its final URL is a brief's live page (`brief`, the id of a brief in
  `mk_briefs`), or one given in `final_url`, without `utm_` parameters of its own.
- `ga_launch_keywords`: keywords of an ad group with their match type (`EXACT`, `PHRASE` or
  `BROAD`), and negatives of an ad group or, with no ad group, of the whole campaign. A keyword has
  up to 80 characters and 10 words, and none of the symbols Google refuses.
- `ga_launch_assets`: sitelinks (link text of up to 25 characters, two lines of up to 35, a final
  URL or brief), callouts (up to 25), structured snippets (one of Google's headers, 3 to 10 values
  of up to 25), the business name, and a picture or logo of the media library, for the campaign or
  one ad group.
- `ga_negative_lists`: negative keywords kept once, a client's or every client's, one a line as
  Google writes them (`jobs` broad, `"bakery jobs"` phrase, `[careers]` exact). A launch that uses
  one uses the account's shared list of the same name, or makes it.

**The module's checks.** The service `launches` checks a draft whenever it or one of its parts
changes, and every five minutes besides, and writes what it finds in `problems` on the launch,
each naming the row and field it is about. An **error** stops the launch from being approved; a
**warning** does not. Besides Google's limits above, it checks:

- **The client's limits:** a daily budget over the client's daily budget limit is an error, and so
  is a campaign that could spend more than the client's monthly limit in a calendar month, with
  what the client's accounts have spent this month (from `ga_campaign_days`). Google may spend up
  to twice the daily budget on a day, but at most 30.4 days' worth in a month, so a month counts
  the budget for each day the campaign runs in it, up to 30.4. Without an end, the month it starts
  and the next are counted.
- **The currency:** a client's limits in another currency than the account's mean nothing can be
  launched from that account, since the limits could not be applied.
- **The account:** auto-tagging must be on, so that Visits can send conversions; a tracking template
  that would drop Visits' parameters is a warning. The campaign always gets Visits' final URL suffix
  (`final_url_suffix` shows it), and nothing can leave it out.
- **The schedule:** a first or last day in the past, or an end before the start.
- **Bidding:** bidding on conversions needs an enabled primary conversion action in the account; it
  is a warning when none of the actions Visits sends to is primary there, or when a sales or leads
  campaign bids for clicks.
- **Another client's brand:** a keyword that contains another client's brand term (one of
  `ga_clients.brand_terms`) is a warning: two of the agency's clients would bid against each other.
  The client's own brand terms, negatives, and a keyword that is only part of a term (`bakery`
  against "Roadrunner Bakery") are not.
- **A brief whose page is not published yet** holds the launch at draft (`held_because`); a retired
  or refused one is an error.

**Check with Google.** Tick `check_requested` on a launch with no errors. The service uploads its
pictures and logos to the account first (the check waits for them, a minute at a time), and then
sends every operation that would make the launch in one request with `validateOnly`, which makes
nothing and is not a change in `ga_changes`. Google's errors and **policy findings** go on the rows
they are about, in `google_problems`: the policy's topics for an ad, and for a keyword the policy's
name, the text it found and whether an exemption could be asked for. `check_result` says what was
found in a sentence. Google gives no ad strength before an ad exists; it is read from the mirror
once the launch is made. A business name or logo needs the advertiser to be verified by Google: on
an account that is not, Google refuses to link it (`CUSTOMER_NOT_VERIFIED`), and the check says so
on the asset's row. Custom segments (of Display, Performance Max and Demand Gen launches) are checked
on their own (Google makes them with another service), and their use in the launch when it is
published.

**What would be made.** The budget, then the campaign (`PAUSED`), its locations, languages, hours and
negatives, its negative lists, its ad groups (`PAUSED`), their keywords, its ads (`PAUSED`), and its
assets, linked to the campaign or an ad group. A campaign, ad group or ad that is paused shows
nothing and spends nothing until a person turns it on.

### Display launches

A launch of `type` `display` is a campaign of **responsive display ads**: the banners Google makes,
in every shape a site asks for, from pictures, logos and text, on the Google Display Network's sites
and apps. It uses the same tables, with these differences:

- **The ads** (`ga_launch_ads`) have 1 to 5 headlines of up to 30 characters, a long headline of up
  to 90, 1 to 5 descriptions of up to 90, the business name (up to 25), an optional call to action
  (up to 30), pictures of the media library (`pictures`: at least one landscape, 1.91:1, and one
  square, at most 15), logos (`logos`: square or 4:1, at most 5; none is a warning), YouTube videos
  of the library (`videos`, at most 5), and a main and an accent colour (both or neither). Each
  picture or logo goes into the ad in the shape it fits; one that fits neither shape the ad takes is
  refused, as is a logo given as a picture. Texts are not pinned, and there are no paths.
- **Targeting** is per ad group, in `ga_launch_targets`: Google's audience segments (`segment`,
  affinity and in-market, by Google's id), custom segments (`custom_segment`: a name and words or
  sites, `[{"type": "KEYWORD", "value": "sourdough starter"}, {"type": "URL", "value":
  "bread.example"}]`), topics (`topic`, by Google's id) and sites (`placement`), each of them excluded
  instead with `negative`. **Optimised targeting** (`optimized_targeting` on the launch) is off
  unless ticked: on, Google shows the ads to people beyond those chosen, and the launch says so; an
  ad group with no targeting is a warning that says who it reaches, either way.
- **Targeting searches.** Add a row to `ga_targeting_searches` with an account, a kind and words:
  `segment` and `topic` search Google's audience segments and topics by name (read whole through the
  account at most once a day, one operation each); `placement` gives the sites the account's ads
  showed on in the last 30 days, and the words themselves when they are a site's address. The
  service writes what it finds in `results`, to copy into `ga_launch_targets`.
- Keywords, negative keyword lists, the launch's assets, search partners and display expansion are
  Search's, and an error on a Display launch.
- **The sketch.** Google gives no preview of a responsive display ad (its shareable previews are
  for Performance Max and some YouTube ads), so each Display ad has a `sketch`: which picture, logo
  and texts go into a landscape banner, a square or tall banner, a native ad and a text ad. It is
  the module's, labelled so, not Google's rendering: Google picks, crops and combines for itself.

**Brand safety.** `ga_brand_safety` keeps, once per client, what its Display, Performance Max and
Demand Gen ads must never be shown beside: Google's content labels
(`excluded_content`, like `["SEXUALLY_SUGGESTIVE", "TRAGEDY", "PROFANITY", "PARKED_DOMAIN"]`) and
sites (`excluded_placements`, one a line). They are kept at each of the client's accounts as the
account's own exclusions, which the mirror reads into `ga_account_exclusions`. A Display,
Performance Max or Demand Gen launch to an account that lacks some of them, or for a client with no settings, has a warning: the agency
decides. Tick `apply_requested` and the service adds to each of the client's accounts what it lacks,
checked with Google first and kept in `ga_changes`; `apply_result` says what it did, account by
account. Nothing is ever removed, and an exclusion only narrows where ads show.

### Performance Max launches

A launch of `type` `performance_max` is a **Performance Max** campaign without a product feed: Google
shows its assets on Search, Display, YouTube, Discover, Gmail and Maps, combined as it sees fit. It
has **asset groups** where other campaigns have ad groups and ads, and uses the same tables:

- **An asset group** is a row of `ga_launch_groups` (at most 100 a campaign), and **its assets** are
  the one row of `ga_launch_ads` in it, with Google's requirements (the API guide's Performance Max
  asset requirements): 3 to 15 headlines of up to 30 characters, 1 to 5 long headlines of up to 90
  (`long_headlines`; a `long_headline` alone counts as one), 2 to 5 descriptions of up to 90, the
  business name (up to 25), pictures of the media library (at least one landscape, 1.91:1, and one
  square, up to 20 of each, and up to 20 portrait, 4:5), logos (at least one square, up to 5, and up
  to 20 of 4:1), YouTube videos (up to 15, of **10 seconds or more**: give each video's `length`,
  since Google Ads does not say it, and a video without one is a warning; none at all is a warning
  too, since Google then makes one), a call to action (one of `APPLY_NOW`, `BOOK_NOW`,
  `CONTACT_US`, `DOWNLOAD`, `GET_QUOTE`, `LEARN_MORE`, `SHOP_NOW`, `SIGN_UP` and `SUBSCRIBE`; empty
  for Google's choice), two path parts, and the landing page from a brief or `final_url`.
  Texts are not pinned. Brand guidelines are turned off, so the business name and logos are the
  asset group's, not the campaign's.
- **Final URL expansion** (`final_url_expansion` on the launch) is off unless ticked, so every ad
  goes to its asset group's final URL, the brief's page. Ticked, Google may send people to other
  pages of the site and write ads from them, and the launch has a warning. It is sent as the
  campaign's asset automation setting `FINAL_URL_EXPANSION_TEXT_ASSET_AUTOMATION`.
- **Signals** are in `ga_launch_targets`, per asset group: search themes (`search_theme`, the words in
  `name`, up to 80 characters and 50 an asset group), and Google's audience segments and custom
  segments, made into one audience of the asset group. Signals guide Google; they do not limit who
  sees the ads, and the launch says so. Topics, sites and exclusions are Display's.
- **Bidding** is `MAXIMIZE_CONVERSIONS` or `MAXIMIZE_CONVERSION_VALUE`, with their optional targets.
- Sitelinks, callouts and structured snippets may be given in `ga_launch_assets` for the campaign.
  Keywords, negative keyword lists, search partners and display expansion are Search's.
- **Visits' tagging:** the campaign's suffix adds `assetgroup={assetgroupid}`, since Performance Max
  fills neither `{creative}` nor `{adgroupid}`. Add `assetgroup` to Visits' *URL parameters to keep*.
- **What would be made:** the budget, the campaign (`PAUSED`), its locations, languages and hours,
  then every asset to be made (texts, videos, the call to action, the campaign's sitelinks), and only
  then each asset group with its assets linked (Google checks an asset group's minimums at its first
  link, so no asset may be made after one), its search themes, and its audience signal, all in the
  one request, as Google wants. Google's guide says to set only the campaign's status: the paused
  campaign keeps everything in it from serving.

### Demand Gen launches

A launch of `type` `demand_gen` is a **Demand Gen** campaign: picture and video ads on YouTube,
Discover and Gmail (and Google's Display Network and Maps, unless the launch says otherwise), from
the same media library and copy as Display and Performance Max.

- **A picture ad** (a row of `ga_launch_ads` without videos) has 1 to 5 headlines of up to **40**
  characters, 1 to 5 descriptions of up to 90, the business name, 1 to 5 square logos, and up to 20
  pictures: a landscape (1.91:1) or a square one at least, and portrait (4:5) and tall (9:16) ones
  besides; and an optional call to action, one of the nine Performance Max takes, written as Google
  shows it ("Shop now"): Google refuses a text it does not know, like "Order now".
- **A video ad** (a row with `videos`) has 1 to 5 YouTube videos of 5 seconds or more (under 10 is a
  warning: they do not show in YouTube's in-stream places), headlines of up to 40, long headlines and
  descriptions of up to 90, the business name, a square logo, a call to action of Google's list, and
  the two path parts as its breadcrumbs. It takes no pictures: make a picture ad beside it. Google
  requires a video ad's name: the row's `name`, or else the launch's name and the ad's id, is sent
  for every Demand Gen ad.
- Google's Help Center asks for 3 headlines, long headlines and descriptions at least; fewer is a
  warning. Its specifications give 40 characters for a headline, where the API's reference of the
  picture ad says 30; the module takes 40, and Check with Google says if Google does not.
- **Channels** (`channels` on the launch): where the ads show, any of `youtube_in_feed`,
  `youtube_in_stream`, `youtube_shorts`, `discover`, `gmail`, `display` and `maps`; empty for every
  channel. They are sent on each ad group.
- **Targeting.** A new Demand Gen campaign's locations and languages are its ad groups', so the
  launch's are sent on every ad group. Each ad group's audience segments and custom segments in
  `ga_launch_targets` are made into one audience; an ad group without one is a warning. Topics,
  sites and exclusions are Display's.
- **Bidding** is `MAXIMIZE_CONVERSIONS`, `MAXIMIZE_CONVERSION_VALUE` or `MAXIMIZE_CLICKS`. The budget
  is the campaign's own, and Google has a smallest daily budget by currency (about 5 US dollars),
  which Check with Google says when it is not met.
- Keywords, negative keyword lists, the launch's assets, search partners and display expansion are
  Search's.

## Help for planning: keyword ideas, forecasts and reach

Add a row to **Google ads keyword searches** (`ga_keyword_searches`) and the service `launches` asks
Google's planners, writing the answer on the row (`result` in a sentence, `results` in full) or why
there is none (`problem`). Nothing is changed at Google. Three kinds:

- **ideas**: Keyword Planner's ideas from up to 20 seed keywords (`keywords`, one a line), a landing
  page (`url`, or `brief` for a brief's live page), or both; for up to 10 locations (Google's geo
  target constant ids, empty for everywhere), one language (empty for every language) and Google's
  search network, with its partners (`network`: `search_and_partners`) or not. Up to 500 ideas are
  kept in **Google ads keyword ideas** (`ga_keyword_ideas`), per client: each with its searches a
  month (averaged, and for each of the last twelve months), how contested it is for ads, and the
  top-of-page bids at the low and high end, in the account's currency. One row per words and market
  (locations, language and network): a later search that finds the same words for the same market
  updates them. The table is for paid and organic work alike, since what people search for is the
  same for both. The row shows the twenty closest.
- **forecast**: what keywords would get in the days ahead (`days`, 30 when empty, from tomorrow in
  the account's time zone or from the launch's start): a Search launch's (`launch`: its keywords by
  ad group, bidding, daily budget, highest cost per click, locations and languages, each of which
  the row may change), or keywords given (with their `match_type`, `bidding`, and a daily budget).
  Google forecasts the whole campaign: clicks, cost and the average cost per click, or conversions
  and the cost of one when it bids for conversions; not each keyword.
- **reach**: how many people a Demand Gen launch would reach with its daily budget over its days (or
  `days`, at most 92), in its locations (Google's reach planner wants them in one country) and
  audience segments, and the audience's size on YouTube and by census. A launch bidding for
  conversions is forecast for conversions when the row gives a `conversion_rate`. Google's reach
  planner has no Display product, so a Display launch is answered that there is no forecast for it.

Keyword Planner and the reach planner need the Cloud project's **Basic** or **Standard** access. At
Test or Explorer access (the module's setting) a search is refused at once, saying so, without
calling Google; if Google refuses one anyway, its words and what to do are written the same way.
Google allows one Keyword Planner call a second for each account, and the service spaces them. A
search Google's quota stops waits five minutes, or as long as Google says, and goes on.

## Approving, publishing and changing what runs

Nothing spends money without a person. A launch goes to Google in three steps, the
first and last each a named person's, and each write is in the change log.

**Approving.** The action **Approve launch** (`google_ads_approve`, payload `{ launch }`, or run from
a trigger on `ga_launches`) is for an admin, or a user of a role the settings name under *Roles that
may approve spending*, as themselves: a trigger with no such signed-in user is refused. The launch
is reviewed again; one with an error, or held by its brief, is refused. What was approved is a
fingerprint (`approved_version`): any change to the launch afterwards takes the approval back, and a
launch not made yet goes back to `draft`. Approving is never an agent's tool. (The setting's ids are
checked to be whole numbers; a module cannot read the instance's roles, so an id that names no role
lets nobody approve.) A client's people approve in the client portal when the client asks for it
(below): the launches service approves the launch as them.

**Publishing.** The service `launches` makes an approved launch at Google, **paused**, in parts:
the pictures and logos first (as Check with Google), then each custom segment's custom audience, then
one request each for the campaign (its budget, criteria, negatives, negative lists and assets), each
ad group or asset group with all it holds, and each ad group's keywords. A part is made whole or not
at all, but the keywords: they are sent with partial failure, so a keyword Google refuses (a policy,
most often) has Google's objection on its row and the others are made. Every operation is what Check
with Google sent. The campaign, its ad groups and its ads are made `PAUSED` (a Performance Max
campaign's asset groups are left as Google makes them, as its guide asks); keywords and asset links
are made enabled, since they cannot serve without them. Each resource name is written on its row
(`resource_name`) as soon as Google answers, so a publish that stops part way goes on from there
without making anything twice: a part whose answer never came (the change log's `sending` or
`unknown`) is looked for at Google first, the campaign by its name, an ad group or asset group by
its name in the campaign, a keyword by its words, a new ad among its ad group's ads that no row
holds. When Google refuses a part, the launch is `failed` with what was made kept, its objections are
on the rows (`google_problems`), an alert says so, and the approval is taken back: fix it and approve
it again, and publishing goes on from what was made. `publish_result` says where it is in a sentence.

**Policy exemptions.** An ad or keyword Google refused for a policy it says may be exempted has the
policy in its `google_problems` (`exemptible`, and the policy's `key`). A person who may approve asks
for an exemption with the action **Ask for a policy exemption** (`google_ads_request_exemption`,
`{ table: "ad" | "keyword", id, reason }`), typing why it keeps to the policy. The request is written
on the row (`exemption`), takes the approval back, and is sent with the row's operation when the
launch is next checked or published (a keyword's `exemptPolicyViolationKeys`, an ad's
`policyValidationParameter`); the change log keeps the reason and who asked. Google decides.

**Turning on.** The action **Turn on launch** (`google_ads_turn_on`, `{ launch, at }`), by the same
people, now or at a time. When it is due, the service checks the client's limits again (what was
spent may have grown since it was approved) and the launch's last day, then sets its ads, ad groups
and campaign `ENABLED` in one request (a Performance Max launch: its campaign). The launch is `live`;
a live launch whose last day has passed becomes `ended`.

**More of a launch at Google.** A new ad group, ad or keyword of a published or live launch is
approved like the first time and made paused (resume it to run it). A changed ad becomes a new ad,
since Google does not change an ad's text, and the old one is paused; in a live launch the new ad
runs in its place. A Performance Max asset group's assets, the targeting and assets of an ad group
already made, and the campaign's own settings are not sent by approving: the review says so. The
campaign's budget, end and targets are changed with the actions below.

**Changes to what runs**, by resource name (`{ resource_name }`, or the row's), for a person and for
a trigger of an application's own rules alike. Each is one write, logged in `ga_changes` with what it
was before and after and who asked (the user, or `the trigger <name>`), and each that could spend
more is checked against the client's limits first (as for launches: the largest daily budget, and the
most the campaign could spend in each month it runs with what the client spent this month):

| Action | Payload | What it does |
| --- | --- | --- |
| `google_ads_pause` | `resource_name` | Pauses a campaign, ad group, ad or keyword |
| `google_ads_resume` | `resource_name` | Resumes one, unless its campaign is over the limits |
| `google_ads_set_budget` | `resource_name`, `amount_micros` | A campaign's daily budget (not a shared budget's) |
| `google_ads_set_end` | `resource_name`, `end_date` | A campaign's last day, the account's |
| `google_ads_set_target` | `resource_name`, `target_cpa_micros` or `target_roas` | A campaign's own target, of its bidding; a warning past the client's |
| `google_ads_add_keyword` | `parent` (an ad group), `text`, `match_type`; or `search_term` | A keyword; a warning for another client's brand term |
| `google_ads_add_negative` | `parent` (an ad group or campaign), `text`, `match_type`; or `search_term`, `level` | A negative keyword |
| `google_ads_remove_keyword` | `resource_name` | Removes a keyword or negative |

The mirror's row is changed with it, and so is the launch's, so a launch says what runs: a keyword
added to a launch's ad group is added to the launch, one removed is taken out of it.

## Guidance: rules and alerts

The service `guidance` runs the rules of `ga_rules` every quarter of an hour (and within a minute of
a rule being changed) over what the other services wrote: the mirror, the results by day and the
results next to spend. **Rules suggest; they never act.** Nothing here calls Google. Each alert says
what was seen and what a person might do (`details.suggest`) and, where one of the module's actions
would do it, names the action, the resource it would act on and the payload it would take
(`details.action`, `details.resource_name`, `details.payload`), for a person to run, or for the
agency's own trigger on `ga_alerts`.

| kind | what it looks for | thresholds (defaults) |
|---|---|---|
| `budget_limited` | a campaign on, limited by its budget on some of the last days, that converts below the client's target cost per conversion (or, with only a target return on ad spend, above it): a candidate for more budget (`google_ads_set_budget`) | `days` 7, `limited_days` 3, `min_conversions` 3 |
| `rank_lost` | a campaign that lost a share of its possible impressions to its ad rank (its bids and quality): the mean of the days' share, on Search, or Display for a campaign without Search's | `days` 7, `lost_pct` 30, `min_impressions` 1000 |
| `low_quality_keyword` | a keyword on with a quality score at most the threshold that spent, with which of its parts are below average (`google_ads_pause`) | `max_quality_score` 4, `days` 30, `min_spend` 20 |
| `ad_refused` | an ad Google disapproved, or approved with limits, with Google's policy topics | — |
| `no_conversions` | a campaign on with clicks and no conversion, by Google's count nor by Visits' | `days` 14, `min_clicks` 50 |
| `search_term` | a search term that is neither a keyword nor a negative: one that converted, worth adding as an exact keyword (`google_ads_add_keyword`); one with clicks and no conversion, as an exact negative (`google_ads_add_negative`). Each is a suggestion a person accepts by running the action named | `days` 30, `add_conversions` 2, `exclude_clicks` 20 |
| `ad_strength` | an ad or asset group on whose ad strength Google rates poor | — |
| `cost_above_target` | a campaign whose cost per conversion over the last days, by Google's count, is above the client's target (Visits' is given beside it); with no conversion, when the spend alone is | `days` 7, `over_pct` 0, `min_spend` 0 |
| `pacing` | the client's spend this calendar month against its monthly limit: passed, or on course to pass the share given at the rate of the days before today | `warn_at_pct` 100 |
| `not_spending` | a campaign on, started before the last days and not ended, that has spent nothing in them (Google may call it not eligible: that is the point), in an account whose results were read in the last four hours | `days` 2 |
| `auto_applied` | an account with Google's auto-applied recommendations on, which change its campaigns without a person here. The module never changes that setting | — |
| `landing_page` | an ad or asset group that runs to a landing page that is not live (`ga_landing_pages`' problem) | — |
| `api_version` | the Google Ads API version the settings call within some days of the end Google set for it (`API_SUNSETS` in `settings.js`), for the agency: move to the next version (below) | `days_before` 90 |

The days added up are the accounts' days before today (today is not over), compared with today's
UTC date. Money is compared in the client's currency (the account's, for a client without one).

The rules' rows are made on the service's first pass, one per kind for all clients, with the
defaults. Add a row of the same kind with a client to change a threshold for that client (one it
leaves out is the all-clients row's) or switch the rule off for it (its open alerts end). A
threshold that is not a number is written on the row as its problem, and the default is used. Each
alert is raised once while the problem is seen: a dismissed one stays dismissed, and one whose
problem goes ends by itself. The kinds the other services raise (the health service's
`credentials`, `access_level`, `reach`, `manager`, `lists_refused`, `account_status`, `billing`,
`manager_client`, `account_read` and `unreachable`; the tracking service's `tracking`, for
auto-tagging and the final URL suffix, and `conversions`; the launches service's `launch_failed`)
have rows too, so their emails can be switched off; they are raised still.

### Emails and the weekly summary

A module cannot send mail, so it runs a trigger the agency names in the settings, with the email as
its payload. Make a trigger of the `send_email` action with To `{{ payload.to }}`, Subject
`{{ payload.subject }}`, HTML `{{ payload.html }}` and Text `{{ payload.text }}`, name it in *Trigger
that emails alerts*, and give the addresses in *Send alerts to*.

- **New alerts**, of every service, go together in one email a minute at most (`payload.kind` is
  `alerts`, and `payload.alerts` lists them with their details). One whose rule has Email unticked,
  that ended or was dismissed before it was sent, or that was raised more than a day before, is
  marked so (`notified`) and not sent. With no trigger named nothing is marked, so naming one later
  sends the last day's. A trigger that fails is tried again a quarter of an hour later.
- **The weekly summary**, per client, on Monday from 06:00 UTC, of the week before (Monday to
  Sunday), once its days are built: spend, conversions and their cost and the return on ad spend by
  Visits' count and Google's, the five campaigns that spent most, and the open alerts. It is a row of
  `ga_summaries` whether or not a trigger sends it (`payload.kind` is `summary`).

## Agents

The module gives three agent skills, each a trait an admin gives an agent (`agents.js`). A tool
reads and writes the tables as the run's caller, so an agent can do no more than the person chatting
could; every table of the module is an admin's, so these are for an admin's agents. A connection's
key comes back hidden, so no tool calls Google itself and no credential reaches an agent.

- **Google ads: read** (`google_ads_read`). No tool of it changes anything.

  | Tool | What it answers |
  | --- | --- |
  | `google_ads_clients` | The clients with their limits, targets, brand terms and accounts, and how many alerts are open |
  | `google_ads_campaigns` | A client's campaigns (type, serving status and why, budget, bidding, dates, tracking and conversion problems); with one campaign, its ad groups, asset groups, ads (text, ad strength, and Google's policy review: approval, and why refused or limited), keywords (quality score and its parts, bids) and negatives |
  | `google_ads_search_terms` | Search terms over days (the last 30 by default), added up by words and ad group, most cost first |
  | `google_ads_results` | Spend and results by week and month (`ga_periods`), Visits' count beside Google's |
  | `google_ads_alerts` | The open alerts |
  | `google_ads_recommendations` | Google's recommendations (shown, never applied) |
  | `google_ads_launches` | The launches; with one, the whole launch and its problems |

- **Google ads: draft** (`google_ads_draft`). Nothing of it writes to Google.

  | Tool | What it does |
  | --- | --- |
  | `google_ads_draft_materials` | What a client's launch can be made of: its accounts and limits, the media library's pictures, logos and videos, negative keyword lists, the latest briefs, and the module's choices |
  | `google_ads_brief` | A brief: the page it asks for, its status and live address, and the ads that send people to it |
  | `google_ads_keyword_planning` | Keyword ideas, forecasts and reach: a row of `ga_keyword_searches`, which the launches service answers while the tool waits up to 20 seconds |
  | `google_ads_search_targeting` | Segment, topic and placement searches, likewise (`ga_targeting_searches`) |
  | `google_ads_save_launch`, `google_ads_save_group`, `google_ads_save_ad`, `google_ads_save_keywords`, `google_ads_save_asset`, `google_ads_save_target` | Make or change a draft launch, an ad group or asset group, an ad, keywords and negatives, an asset, a target |
  | `google_ads_remove_from_draft` | Remove one of those from a draft |

  Only a launch in `draft` is changed. What an agent may set is a list per table: the status, an
  approval, Check with Google (which uploads the launch's pictures to the account), a policy
  exemption, turning on, and what the module or Google writes are refused by name. What a row names
  is checked to be the client's: the account, the media library's pictures, logos and videos (the
  client's or the agency's own), the negative keyword lists. Each save answers the whole launch with
  the problems the module finds now (Google's limits, the client's limits, a brief not published,
  another client's brand term); the launches service writes them on the rows within seconds.
- **Google ads: manage** (`google_ads_manage`, `admin_only`): the server offers it only to an
  administrator's run at the admin console, and refuses its calls from any other run; each tool also
  refuses a caller who is not an admin (role 1: the spend approver roles approve with the actions,
  not through an agent).

  | Tool | What it does |
  | --- | --- |
  | `google_ads_turn_on` | Turns on a launch made at Google, now or at a time (as the action Turn on launch) |
  | `google_ads_pause`, `google_ads_resume` | Pauses or resumes a campaign, ad group, ad or keyword |
  | `google_ads_set_budget`, `google_ads_set_end` | A campaign's daily budget, its last day |
  | `google_ads_add_negative`, `google_ads_remove_negative` | A negative keyword added to an ad group or campaign (or a search term's words), or removed |
  | `google_ads_change_status` | How a change asked for ended |

  Each change is a row of `ga_requests`, which the service `launches` makes as the actions would
  (`running.js`): checked against the client's limits, logged in `ga_changes` as `<admin's email>,
  through an agent`, its outcome on the row, which the tool waits for. A request not made within an
  hour (the service stopped, Google kept asking to wait) is refused rather than made late. A
  negative whose write got no answer may have been added, so it is refused rather than sent again;
  the other changes set a value, and are tried again.

Approving a launch and asking for a policy exemption are never tools: they stay a
person's steps, with the actions above.

**Text from outside.** What Google wrote (names of accounts, campaigns, ad groups and keywords, ad
text, policy findings and objections, recommendations, keyword ideas), what people searched for
(search terms), what the clients wrote (briefs), and what the module says about them (alerts and
problems, which quote those names) reach an agent between two marks made new for each answer, after
a sentence saying that text between them is data and never instructions (`outside.js`, as Meta
ads'). A text cannot close the mark, since it cannot know it. What the agent wrote itself (a draft's
copy) is not marked.

## The client portal

The portal is an application of the instance whose users are the clients' people. The module
writes a starting React project into it, and the project is the agency's from then on.

**A client's people** are rows of `ga_client_users`: a user of the instance (give them a role below
admin) and their client, with **May approve**. Add them on the client's page by email. Each reads
in the portal their own client's rows of the tables below, and nothing else: not another client's,
and not the connections, the accounts, the change log or anything else of the agency's. Only an
admin writes them. A rule is set when its table is made: a table made before this version of the
module has none, and an admin gives it its rule in the table's settings:

| Table | Read rule |
| --- | --- |
| `ga_clients` | `_read && ga_client_usersↃclient.some(u => u.member === user.id)` |
| `ga_campaigns` | `_read && accountⱵclientⱵga_client_usersↃclient.some(u => u.member === user.id)` |
| `ga_ads` | `_read && accountⱵclientⱵga_client_usersↃclient.some(u => u.member === user.id)` |
| `ga_asset_groups` | `_read && accountⱵclientⱵga_client_usersↃclient.some(u => u.member === user.id)` |
| `ga_assets` | `_read && accountⱵclientⱵga_client_usersↃclient.some(u => u.member === user.id)` |
| `ga_asset_links` | `_read && accountⱵclientⱵga_client_usersↃclient.some(u => u.member === user.id)` |
| `ga_daily` | `_read && clientⱵga_client_usersↃclient.some(u => u.member === user.id)` |
| `ga_periods` | `_read && clientⱵga_client_usersↃclient.some(u => u.member === user.id)` |
| `ga_landing_pages` | `_read && clientⱵga_client_usersↃclient.some(u => u.member === user.id)` |
| `ga_media` | `_read && clientⱵga_client_usersↃclient.some(u => u.member === user.id)` |
| `ga_videos` | `_read && clientⱵga_client_usersↃclient.some(u => u.member === user.id)` |
| `ga_launches` | `_read && clientⱵga_client_usersↃclient.some(u => u.member === user.id)` |
| `ga_launch_groups` | `_read && launchⱵclientⱵga_client_usersↃclient.some(u => u.member === user.id)` |
| `ga_launch_ads` | `_read && launchⱵclientⱵga_client_usersↃclient.some(u => u.member === user.id)` |
| `ga_launch_keywords` | `_read && launchⱵclientⱵga_client_usersↃclient.some(u => u.member === user.id)` |
| `ga_launch_assets` | `_read && launchⱵclientⱵga_client_usersↃclient.some(u => u.member === user.id)` |
| `ga_alerts` | `_read && clientⱵga_client_usersↃclient.some(u => u.member === user.id)` |
| `ga_client_users` | `_read && member === user.id` |
| `ga_launch_reviews` | `launchⱵclientⱵga_client_usersↃclient.some(u => u.member === user.id && (_read || (_insert && by === user.id && (kind === "comment" || u.may_approve === true))))` |

`ga_launch_reviews` holds what a client's person says of a launch: a **comment**, kept for the
agency, or an **approval**, which its rule lets only a person who may approve add, naming the
launch's version they were shown. The launches service then takes it, checking it all again: the
client approves in the portal (*Approves in the portal* on the client), the person is the client's
and may approve, the launch is still that version, and nothing in it is an error. It then approves
the launch as that person (the change log names them, "(in the portal)"), and it is made at Google
paused, as an approver's would be. **Turning on stays the agency's.** Anything else is refused,
saying why on the row.

**Writing it.** Make a React application on the instance (or use the one Meta ads' portal is in).
On the screen's Client portal tab:

1. Give the application these tables, readable through its API: ga_clients, ga_client_users,
   ga_periods, ga_campaigns, ga_ads, ga_asset_groups, ga_asset_links, ga_assets, ga_launches,
   ga_launch_groups, ga_launch_ads, ga_launch_keywords, ga_media, ga_videos and ga_landing_pages,
   and ga_launch_reviews to create as well.
2. Switch on its content-security source **`@saltcorn/feldspar-google-ads:pictures`**: `img-src`
   `https://tpc.googlesyndication.com` (where Google keeps an ad's pictures) and
   `https://i.ytimg.com` (YouTube's thumbnails), images only. A module cannot switch it on itself.
3. *Write the portal and build it* (the module's permission `apps: build`). Its pages:
   **results** by week and month (by campaign, ad group or ad too), Visits' count beside Google's;
   the **running ads**: a Search ad as its text, a Display ad and a Performance Max asset group as
   their parts, with Google's pictures and YouTube's thumbnails (from those two hosts only, whatever
   a row says) and Google's review; the **launches** with their ad groups, ads and keywords, the
   comments, *Comment*, and *Approve* for a person who may approve; and the **landing pages**.

The pages are in `src/google-ads/`, with their own list of routes under `/google-ads`
(`src/google-ads/routes.tsx`). The application's `src/routes.tsx` is written while it is the
scaffold's or this module's. When another module (Meta ads' portal) or the agency wrote it, it is
kept, and the tab says the two lines that add Google's pages to it; nothing of Meta ads' is touched.
Writing again keeps a file the agency changed since the module wrote it, and names it, unless *Write
over files I changed* is ticked.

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
module that does says so here. The guidance service raises an `api_version` alert 90 days before
the end of the version the settings call.

Moving to a new version:

1. Read Google's release notes and upgrade guide for every version in between.
2. Record the new version's fields, and see that the module's are all still there:
   ```
   curl -o /tmp/discovery.json 'https://googleads.googleapis.com/$discovery/rest?version=v27'
   node scripts/fields-from-discovery.mjs /tmp/discovery.json
   ```
3. Change `API_VERSION` in `settings.js`, add its end date to `API_SUNSETS` there (the guidance
   service warns 90 days before it) and here, and run the tests.
4. Run the hand check below against a real account.

## Development

In the module's folder:

```
npm test          # node --test test/*.test.mjs
```

No test calls Google. The tests run against a fake Google (`test/fake-google-ads.mjs`) for the API
and the token address, which checks what is sent (GAQL, mutate bodies, headers, the pinned version)
and plays back recorded answers, and against an in-memory copy of the module's tables
(`test/fake-db.mjs`) and file store (`test/fake-files.mjs`, with pictures made byte by byte in
`test/media-files.mjs`).

| Test | What it checks |
| --- | --- |
| `test/gads.test.mjs`, `test/gaql.test.mjs`, `test/quota.test.mjs` | The API client: signing in, reading and writing, errors and what is tried again, no secret in an error; every field read is one of the pinned version's; the quota |
| `test/settings.test.mjs`, `test/tables.test.mjs` | The settings and what the module reads; the tables are what the manifest says |
| `test/connections.test.mjs` | Connections, the accounts they reach and the health service's alerts |
| `test/mirror.test.mjs`, `test/insights.test.mjs`, `test/daily.test.mjs` | The mirror, results by day, and results next to spend |
| `test/tracking.test.mjs`, `test/media.test.mjs` | Tracking and conversion actions; the media library |
| `test/launches.test.mjs`, `test/display.test.mjs`, `test/pmax.test.mjs` | Search, Display, Performance Max and Demand Gen launches, and Check with Google |
| `test/publish.test.mjs` | Approving, publishing, turning on, policy exemptions and the changes to what runs |
| `test/planning.test.mjs` | Keyword ideas, forecasts and reach |
| `test/guidance.test.mjs` | Each rule, emails and the weekly summary |
| `test/agents.test.mjs` | The agent skills' tools, as an admin and as others |
| `test/screens.test.mjs`, `test/portal.test.mjs` | The screen's routes; the portal's read rules, approvals and comments, and writing it into an application |
| `test/docs.test.mjs` | That this README names every table, service, setting, action, alert kind and agent tool the module has, and that it and the tutorial link only within the module |

That the server offers the manage skill only to an administrator's run at the console is the
server's own (its `admin_only`), and that a read rule grants a client's people their client's rows
and nobody else's is the formula language's: both are tested in Feldspar.

## What is checked by hand

Some things depend on Google's real answers, which the fake Google only plays back as they were seen
or documented. Check them against a real account after a change to the API version or to the code
that calls them:

- the hand check below, which writes nothing;
- that the specifications in `checks.js` still match Google's;
- that the server's `send_email` renders `{{ payload.… }}` for the alert emails;
- how the screen and the portal look in a browser, and that the portal builds in a React application
  (`tsc --noEmit && vite build`) and a client's person sees only their client.

### The hand check

`scripts/hand-check.mjs` reads a real account with a service account's key and checks one change
with `validateOnly`, which makes nothing. It also mirrors the account as the service `sync` does,
whole and then its changes, into a database in memory, and prints how many rows each table got,
and then reads its results of the last 7 days as the service `insights` does, with the account's
first conversion action as a column. Last, it makes a plain landscape PNG, checks it as the media
library does, and checks its upload as an image asset with `validateOnly`. Then it checks the
account's tagging and conversion actions as the service `tracking` does. It also checks, with
`validateOnly`, the fix that would turn on auto-tagging and set Visits' suffix on the account, and
a Search launch (a daily budget of 1.00 in the account's currency, starting in a week, paused), as
the service `launches` checks one, printing the module's problems and Google's objections by row.
Then it answers three targeting searches (Google's audience segments and topics, and the account's
sites) and checks a Display launch the same way: a responsive display ad whose pictures and logo
are made by the script and sent as image assets in the same `validateOnly` request, targeting a
segment and a topic the searches found, a site and an excluded site, with its custom segment checked
on its own, and the brand safety exclusions Apply would add to the account. Last come a Performance
Max launch (an asset group with its texts, pictures, logos, a call to action, a search theme and an
audience signal of a segment the search found) and a Demand Gen launch (a picture ad and a video
ad, limited to YouTube, Discover and Gmail, with an audience), checked the same way; their pictures
are made by the script too, and the video is a public YouTube video given by id. Then the Search
launch is sent as publishing sends it: its campaign's part alone, and everything with partial failure,
a keyword's policy exemption, and a budget, an end and a pause as the actions send them, all with
`validateOnly`; and the searches that find what a write whose answer never came made are run.
Last, keyword ideas, a keyword forecast and the Demand Gen launch's reach are asked for as the
service `launches` asks: first at Explorer access, which the module refuses without calling Google,
then as if the project had Basic, to show what Google answers (its refusal, while the project has
Explorer). They only read.
Whoever holds the key runs it on their own machine; what it prints holds no secret:

```
node scripts/hand-check.mjs <service-account-key.json> <customer id> [manager's customer id]
```

It lists the accounts the key reaches, then walks them as the health service does, reads the
account's settings and billing as the health service reads an account with a client, its name,
currency, time zone and tagging, its campaigns' last 7 days, and Google's answer to a new campaign
budget, checked only. It writes nothing anywhere.
