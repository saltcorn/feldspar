# Meta ads (`@feldspar/meta-ads`)

A Feldspar module for an agency that runs Facebook and Instagram ads for its clients. It goes on the
agency's **marketing instance**, next to the Marketing module (`@feldspar/marketing`), which asks the
clients' sites (properties) for landing pages and collects their visits and sales.

**Status: being built.** This version (MA4 of `TODO-meta-ads.md`) has its settings, the Marketing
tables it reads, the Graph API client, the agency's clients, its connections to Meta and the ad
accounts, pages, Instagram accounts and datasets they reach, checked daily, a mirror of the
campaigns, ad sets, ads and creatives of each client's ad accounts, and the history of what each ad
cost and did, by day. It only reads from Meta; it creates and changes nothing there. What it will do
next, in order: hold pictures and films, build campaigns as drafts a person approves before anything
is spent, raise more alerts, put spend beside results, and give each client a portal of their own.

It is developed as a bundled module and will move to its own repository; it imports nothing from
the Feldspar repository.

## Installing

1. Install **Marketing** first (Settings → Modules), and make its links to your properties.
2. Install **Meta ads**. It asks to reach Meta's hosts and nothing else: `graph.facebook.com` (the
   Graph API), `graph-video.facebook.com` (film uploads), `www.facebook.com` (the frames Meta draws
   ad previews in) and `*.fbcdn.net` (Meta's CDN, where pictures and films are downloaded from; its
   host names differ from one edge server to the next, so they are named by a wildcard).
3. Open its settings and **save them once**, even if you change nothing. The module may read only
   the tables its saved settings name, so until they are saved it reads none, and its card lists
   nothing under **Reads**. After saving, the card lists `mk_results`, `mk_briefs` and
   `mk_properties`.

## Settings

| setting | default | what it is |
|---|---|---|
| Meta app id | — | the agency's own Meta app (developers.facebook.com), with business verification done |
| Meta app secret | — | kept secret: never shown again, never logged. Signs every call |
| Sign calls with appsecret_proof | on | leave it on, and turn on *Require App Secret* in the app's advanced settings |
| Graph API version | `v27.0` | the version every call uses; change it only when this README says a newer one is supported |
| History to read for a new ad account (months) | `37` | how far back an account's results are read once, when it is given a client; 37 is as far back as Meta keeps them, and 0 reads only the last four weeks |
| Marketing results table | `mk_results` | visits, conversions and revenue by day and ad, read only |
| Marketing briefs table | `mk_briefs` | the landing pages asked for, read only |
| Marketing properties table | `mk_properties` | the instances the landing pages are on, read only |
| Graph API address | `https://graph.facebook.com` | for tests only |
| Graph API address for film uploads | `https://graph-video.facebook.com` | for tests only |

The two addresses take `https://` hosts, or `http://` to this machine (a test's fake Graph server);
anything else is refused.

The agency brings its own Meta app; its access tokens are connections (below).

## Setting up Meta

The module works through the agency's own Meta business and app. Once, before the first connection:

1. **A business.** The agency's Business portfolio (business.facebook.com), with **business
   verification** done (Business settings → Security centre).
2. **Partner access to each client.** In the *client's* business, the client adds the agency's
   business as a partner (Business settings → Partners → Add → "Give a partner access to your
   assets") and shares its ad accounts, Facebook pages, Instagram accounts and datasets with it.
   The ad account role must be one that may manage campaigns (not only view performance) for the
   module to publish later. Assets the agency's business owns itself need no partner step.
3. **An app.** A *Business* type app in developers.facebook.com, owned by the agency's business,
   with the *Marketing API* product. Its app id and secret go in this module's settings. Turn on
   *Require App Secret* in its advanced settings.
4. **A system user.** Business settings → Users → System users → Add, an *admin* system user. Assign
   it the ad accounts (with *Manage campaigns*), pages and datasets, including the clients' shared
   ones, and the app. Generate its token for the app with the permissions `ads_management`,
   `ads_read`, `business_management`, `pages_read_engagement` and `pages_show_list`, and choose
   "never" for when it ends.
5. **Advanced Access.** An app has Standard Access to start with, which is enough for the
   business's own accounts at low volume. Managing accounts the app's business does not own, at an
   agency's volume, needs **Advanced Access** for the five permissions above, asked for in App Review
   (developers.facebook.com → the app → App Review → Permissions and features). Meta asks what the
   app does with each and wants business verification first.

### Which token

- **A system user token** (step 4) is the one to use. It belongs to the business, not to a person; it
  does not end; and it keeps working when a member of staff leaves. The module still watches when
  its *data access* ends, as Meta reports it.
- **A person's token** (a user token, from the Graph API Explorer or a login) also works, for trying
  things out. A short-lived one is exchanged for a long-lived one (60 days) as soon as it is added, and
  again in its last ten days. Meta may refuse to extend it further, and its data access ends after 90
  days unless the person signs in to the app again; the module raises an alert a week (data access:
  two weeks) before either ends.

A page token or an app token is refused.

## Clients and connections

Five tables, readable and writable by admins only (Data → Tables) until the agency's own screens
arrive (MA11):

| table | what a row is |
|---|---|
| `ma_clients` | a client of the agency: name, contact, the currency of its limits, a monthly spend limit, a daily budget limit and a target cost per result (all in cents), notes |
| `ma_connections` | one Meta access token (kept secret), and what Meta says about it: whose it is (*system user* or *user*), its permissions, when it and its data access end, when it was last checked and listed, and its problem |
| `ma_accounts` | an ad account a connection reaches: its id, name, client, connection, currency, time zone, status and why it is disabled, its spend cap and amount spent (cents), its business |
| `ma_assets` | a Facebook page, Instagram account or dataset a connection reaches: kind, id, name, client, connection, and for a page whether the token may read its posts (boosting one needs that) |
| `ma_alerts` | what needs a person's attention: its kind, what it is about, what was seen, when; it ends by itself when the problem goes, and can be dismissed |

**Adding a connection.** Add a row to `ma_connections` with a name and the token. Within seconds the
service **health** checks the token and lists what it reaches:

- the ad accounts of the token's user (`/me/adaccounts`) and of each business it is in, owned and
  client (`owned_ad_accounts`, `client_ad_accounts`);
- the pages the token's user may act for (`/me/accounts`) and the business's owned and client pages,
  with the Instagram account linked to each page;
- for each ad account, its datasets (`adspixels`, the ones its ad sets may optimise for) and its
  Instagram accounts.

Each becomes a row **without a client**. Give each one its client; the module leaves an account with
no client alone. Discovery never changes a client once given. A page reads its posts when the
token's user acts for it and the token has `pages_read_engagement`.

**Every day after that**, and at once when its token is changed or *Look again* is ticked, the
service checks each enabled connection again and writes what it finds on the row it concerns, as
`problem`, with an alert:

| alert kind | when |
|---|---|
| `token_invalid` | Meta no longer accepts the token (it ended, was revoked, or is for another app); nothing more is asked of Meta with it |
| `token_scopes` | the token lacks one of the five permissions; without `ads_management` it can read but not publish |
| `token_ending`, `data_access_ending` | the token ends within a week, or its data access within two weeks |
| `lists_refused` | Meta would not give one of the lists (a missing permission, a business that removed access) |
| `account_status` | an ad account is not active: disabled (with Meta's reason), or unsettled or in its grace period, which means a payment failed |
| `unreachable` | an account, page, Instagram account or dataset the connection reached before and no longer does |

Something counts as no longer reached only when every list it could have been in was read: a list
Meta refused leaves its rows as they were. A row another connection still reaches keeps that
connection. An alert is raised once while it is open, ends by itself (`resolved_at`) when the
problem goes, and is raised again if it comes back after being dismissed. Meta being unreachable or
asking to wait is not a problem of the token: the connection says *could not check it* and is tried
again after a quarter of an hour.

## The mirror

The service **sync** keeps what Meta has in each ad account **with a client** (and reached by an
enabled connection) in five tables, for reports, rules and the portal to read without asking Meta.
They are written by the service: change a campaign at Meta (later, through a launch), not here.

| table | what a row is |
|---|---|
| `ma_campaigns` | a campaign: objective, buying type, bid strategy, daily or lifetime budget and spend cap (cents, with the account's currency), special ad categories, start and stop |
| `ma_adsets` | an ad set, under its campaign: optimisation goal, billing event, bid strategy and bid, budget, the dataset and event a sales or leads ad set optimises for, its destination, Meta's learning stage, start and end |
| `ma_ads` | an ad, under its ad set and campaign, with its creative; Meta's review (`review_feedback`), and `refused_because`, which says in words why Meta refused it, everywhere or on some placements; and what Meta says stops its delivery (`issues`) |
| `ma_creatives` | what an ad shows: its kind of media (image, video, mixed), whether it is a carousel, its headline and primary text (and all of them, for a creative that gives Meta several), landing address, URL tags, call to action, page, Instagram account, and the post it boosts |
| `ma_creative_media` | each picture or film of a creative, in the order shown, as the ad account knows it (image hash, video id), with the placements it is for |

Every row has Meta's id, its ad account, its name and status (`status`, what was set, and
`effective_status`, what Meta does with it, which a paused parent or a review also decides), the
plain fields above, the whole object as Meta gave it (`data`), Meta's `updated_time`, and whether
Meta still has it (`at_meta`).

**How it reads.** The first read of an account, and then one a day, is **whole**: every campaign,
ad set and ad, in every status, archived and deleted included. Every quarter of an hour in between,
it reads the **changes**: what Meta's `updated_time` says changed since the last read (from five
minutes before it, for the clocks). Two kinds of change do not move `updated_time`, so they are read
as well: a campaign or ad set whose effective status changed has its ad sets and ads read again
(pausing a campaign pauses them), and ads still in review are read again by id until Meta decides.

**What is gone.** A deleted object that Meta still lists keeps its row with the status `DELETED`.
One the daily whole read no longer lists is marked `at_meta` off, with the time (`gone_at`); rows
are never deleted, so the history of its spend (MA4) still has it. If it comes back, so does it.

**Creatives** are read when an ad first names them, fifty to a call. Meta does not change a creative
once it is made (a changed ad gets a new one), so each is read once. Their media is found as the v1
module found it: on the creative, in its carousel cards, among a flexible creative's assets with
their placements, or, for an ad that boosts a page post, on the post (read with a token for the
page, which needs `pages_read_engagement`; what could not be read is in `media_error`). The media
library (MA5) will link these rows to its own files by image hash and video id.

**Taking turns.** A read is done in turns of up to 20 pages of 100; after one, every other account
that is due has its turn, so a large account does not hold up the others. A read stopped part way —
by Meta's rate limit, by Meta not answering, by the service stopping — keeps what it wrote, says so
on the account (`mirror_problem`), and goes on from the page it stopped at once Meta's wait is over
(after a restart of the service, from the start; reading a page twice changes nothing). Each
account shows when it was last mirrored (`mirrored_at`) and last read whole (`mirror_full_at`). A
token Meta refuses stops the read and is left to the health service; the account is tried again in
a quarter of an hour.

An account given a client is read within seconds. Whether Meta returns archived and deleted
objects in the edges when asked for every status, as its documentation says, is a hand check
against a real account, not a test.

## The performance history

The same service, **sync**, keeps what each ad of a mirrored account cost and did, for longer than
Meta keeps it (37 months), in two tables:

| table | what a row is |
|---|---|
| `ma_insights` | one ad on one day: spend, impressions, people reached, frequency, clicks (all and link clicks), CTR, CPM; the ad set's **results** and **cost per result**; purchases, leads, registrations, adds to cart and checkouts started, each with its value; 3-second plays, plays to 50% and to 100%, and ThruPlays; and every action Meta counted (`actions`, `action_values`) |
| `ma_insights_breakdowns` | one ad in one week (from Monday), for one group: by age and gender, by placement (platform and position) or by device; the same figures |

Each row has its ad account, campaign, ad set and ad (as references to the mirror, and as Meta's
ids, which are always there even when the mirror does not have the ad yet), the account's time zone
and its currency.

**Days are the ad account's.** Meta counts by day in the account's time zone, and so does the
history, so its totals match Ads Manager; the Marketing module's results count by UTC day. Compare
the two over a week or more, where the hours between them do not matter, and give a new ad account
the time zone UTC where you can.

**Money** is as Meta gives it: spend and values in the currency's major unit (`12.34`), each row
with its account's currency. Never add up rows of different currencies.

**Results** are counted as Ads Manager counts them for the ad set's optimisation goal (`result_type`
says what was counted): for a sales or leads ad set, the conversion it optimises for on its dataset
(a purchase, a lead, a custom conversion); otherwise link clicks, landing page views, reach (cost per
1,000 people), impressions (per 1,000), ThruPlays, post engagement, page likes, conversations or app
installs. One purchase is reported by Meta under several names (`omni_purchase`, `purchase`,
`offsite_conversion.fb_pixel_purchase`); it is counted once. A goal with no plain count (ad recall
lift) has no results, and `actions` has what Meta counted. Every read uses each ad set's own
attribution setting (`use_unified_attribution_setting`), as Ads Manager does.

**How it reads**, per account, once its mirror has had its first whole read:

- **yesterday and today, every hour**, by day in the account's time zone;
- **the last 28 days again, daily**, because Meta revises its figures for days within its
  attribution window, together with the breakdowns of the weeks from the Monday before them;
- **the history, once**: when an account is given a client, its results are read back as far as the
  setting says (37 months), four weeks at a time, Monday to Sunday, with the breakdowns. The oldest
  week may start on another day, where Meta's 37 months end. How far it has got is on the account
  (`insights_backfilled_to`), so after a restart it goes on from the four weeks it was reading.

The 28 days and the history are read through Meta's asynchronous report runs, which Meta works on
while the service reads other accounts; a report Meta fails is asked for again, up to three times.

**A day read again replaces its row**, and a day Meta no longer reports (revised to nothing) is
removed. Deleted and archived ads are asked for too (Meta's insights leave them out unless asked), so
their history stays. A day outside what was read is never touched.

Each account shows when its yesterday and today were last read (`insights_recent_at`), when the 28
days were (`insights_window_at`), how far back the history goes (`insights_backfilled_to`), and why
the last read stopped (`insights_problem`). Meta's rate limit, or Meta not answering, holds the read
until Meta's time is up; a refused token, or something else, stops it, and it starts again a quarter
of an hour later.

Whether Meta's insights give deleted ads' history with the filter on `ad.effective_status`, and
whether its totals match Ads Manager's for each goal, is a hand check against a real account, not a
test.

## The Graph API version

One version, pinned in `settings.js` (`API_VERSION`): **`v27.0`**, introduced by Meta on 4 November
2026 and the newest when it was checked (3 December 2026). Meta keeps a version for at least two
years, so it ends no earlier than **November 2028**; move to a newer one before then, and update this
section. The Visits module's Conversions API calls are pinned to the same version.

A setting can name another version, but leave it at the default unless this README says a newer one is
supported. Two v27.0 changes matter for ads made later by this module (MA7): new ads made through
`/act_<id>/ads` and `/adcreatives` get Meta's *product showcase* on by default, and new sales ad sets
that target devices get *device expansion* on unless told otherwise.

## The Graph API client

`graph.js` (with `creatives.js`, `common.js` and `ratelimit.js`) is the Graph API client of the Saltcorn 1
module `@saltcorn/meta-marketing-api` (its `api.js`), carried over with its tests. Everything the later
parts do with Meta goes through it.

- **A connection** is the module's settings and one access token (`connection(settingsOf(config),
  token)`): the Graph address, the version, the app id and secret, whether to sign. There is no global
  configuration.
- **Signed.** With an app secret saved and *Sign calls with appsecret_proof* on, every call carries
  `appsecret_proof`. The token travels in the `Authorization` header, never in an address: the `next`
  links Meta writes the token into are followed without it, and only on Meta's own host.
- **Errors** keep what Meta says: `code`, `error_subcode`, `error_user_title`, `error_user_msg`,
  `fbtrace_id` (and `error_data`), with the message meant for a person first. No error ever contains
  the token or the app secret, even when Meta's own message repeats them.
- **Retries.** A read is tried again, after 1, 2 and 4 seconds, on Meta's transient codes (1, 2, 4, 17,
  32, 341, 613 and 80000–80014), on a 5xx answer that is not JSON, and when the connection drops. A
  write is tried again only when Meta refused it for its rate, which means nothing was done; any other
  failure of a write is reported, never sent twice.
- **Rate limits.** The usage headers of every answer (`X-App-Usage`, `X-Business-Use-Case-Usage`,
  `X-Ad-Account-Usage`, `X-FB-Ads-Insights-Throttle`) are kept per ad account and for the app, by one
  limiter shared by everything on the module's worker. Below 75% calls go as they come; from 75% to
  95% calls on that account are spaced, up to 10 seconds apart; at 95%, when Meta says how long until
  access returns, or after Meta refused a call for its rate, the account is left alone until then (at
  least a minute). A call that would wait more than a minute is not made: it fails with the time to come
  back, so a service can move on to another account.
- **Batches** read up to 50 objects in one call; one object's error does not fail the others.
- **Writes** (`post`, `del`) are each recorded in the module's change log before they are sent and
  completed after (the `ma_changes` table arrives in MA7); without a change log a write is refused before
  Meta is called. A write sent with `validate_only` is checked by Meta, creates nothing and is not logged.
- **Tokens**: a user token exchanged for a long-lived one, and `debug_token` (asked with the app's own
  token) for what a token may do and when it ends.
- **What an ad says and shows** (`creatives.js`): v1's headline and primary text, and the pictures and
  films of an ad with their placements, including ads that boost a page post (read with a token for the
  page) and films whose address only the ad's preview gives out. A preview page is fetched only from
  `www.facebook.com`, and never with a token.

## Development

```
cd plugins/meta-ads
npm test          # node --test test/*.test.mjs
```

No test calls Meta: the tests run against a fake Graph server (`test/fake-graph.mjs`), which answers
from recorded routes and fails a test that sends what Meta would refuse (a path outside the pinned
version, a token in an address, a call signed wrongly, a token sent to a preview page). v1's `api`,
`common` and `media` tests are `test/api.test.mjs`, `test/common.test.mjs` and `test/media.test.mjs`.
The services' tests (`test/connections.test.mjs`, `test/sync.test.mjs`, `test/insights.test.mjs`) run against the fake Graph
server and an in-memory copy of the module's tables (`test/fake-db.mjs`).
