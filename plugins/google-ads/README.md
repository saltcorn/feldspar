# Google ads (`@saltcorn/feldspar-google-ads`)

A Feldspar module for an agency that runs Google Search and Display ads for its clients. It goes on
the agency's **marketing instance**, next to the Marketing module (`@saltcorn/feldspar-marketing`),
which asks the clients' sites (properties) for landing pages and collects their visits and sales.

**Status: being built.** This version has its settings, the Marketing tables it reads, its client
for the Google Ads API, and its first tables and service: **connections** to Google, the **Google
Ads accounts** they reach, the agency's **clients**, and **alerts** when credentials or accounts
need a person (below). What it will do next, in order: keep a history of the clients' campaigns
and spend, hold pictures and logos, build Search, Display, Performance Max and Demand Gen campaigns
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
with `validateOnly`, which makes nothing. Whoever holds the key runs it on their own machine; what it
prints holds no secret:

```
node scripts/hand-check.mjs <service-account-key.json> <customer id> [manager's customer id]
```

It lists the accounts the key reaches, then walks them as the health service does, reads the
account's settings and billing as the health service reads an account with a client, its name,
currency, time zone and tagging, its campaigns' last 7 days, and Google's answer to a new campaign
budget, checked only. It writes nothing anywhere.
