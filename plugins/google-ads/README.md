# Google ads (`@saltcorn/feldspar-google-ads`)

A Feldspar module for an agency that runs Google Search and Display ads for its clients. It goes on
the agency's **marketing instance**, next to the Marketing module (`@saltcorn/feldspar-marketing`),
which asks the clients' sites (properties) for landing pages and collects their visits and sales.

**Status: being built.** This version is the empty module: its settings and the Marketing tables it
reads. It has no tables, no services and makes no calls to Google. What it will do, in order:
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

## The Google Ads API version

One version, pinned in `settings.js` (`API_VERSION`): `v26`, released 14 October 2026, to be sunset
in November 2027. Google releases a new major version about four times a year and keeps each for
about twelve months, so this module moves to a newer one at least once a year; a release of the
module that does says so here.

## Development

```
cd plugins/google-ads
npm test          # node --test test/*.test.mjs
```

No test calls Google.
