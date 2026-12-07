# Google ads (`@saltcorn/feldspar-google-ads`)

A Feldspar module for an agency that runs Google Search and Display ads for its clients. It goes on
the agency's **marketing instance**, next to the Marketing module (`@saltcorn/feldspar-marketing`),
which asks the clients' sites (properties) for landing pages and collects their visits and sales.

**Status: being built.** This version has its settings, the Marketing tables it reads, and its
client for the Google Ads API (below), which nothing uses yet: it has no tables and no services, and
makes no calls to Google by itself. What it will do, in order:
connect the agency's manager account and its clients' accounts, keep a history of their campaigns
and spend, hold pictures and logos, build Search, Display, Performance Max and Demand Gen campaigns
as drafts a person approves before anything is spent, raise alerts, put spend beside results, and
give each client a portal of their own.

It imports nothing from the Feldspar repository, and nothing from the Meta ads module.

## What the agency needs from Google

- A **Google Cloud project** of its own, with the **Google Ads API** enabled. Keep it apart from the
  project of the Visits module's Data Manager credentials: these credentials can spend money.
- The project's **access level**, shown on the Google Ads API page of the project in the Cloud
  Console (APIs & Services → Google Ads API). A new project has Test, which reaches only test
  accounts; apply there for Explorer, which is granted after an automated review and reaches real
  accounts with 2,880 operations a day. Basic (15,000 a day, and Keyword Planner) and Standard (no
  limit) are applied for from the same page. There is no developer token any more.
- A **service account** of that project with a JSON key, added as a user of the agency's manager
  account (or of each client's account) with **Standard** access, not Admin. The key is entered
  per connection in a later version of this module; it is never a setting.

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

It lists the accounts the key reaches, the account's name, currency, time zone and tagging, its
campaigns' last 7 days, and Google's answer to a new campaign budget, checked only.
