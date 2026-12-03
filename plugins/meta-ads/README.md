# Meta ads (`@feldspar/meta-ads`)

A Feldspar module for an agency that runs Facebook and Instagram ads for its clients. It goes on the
agency's **marketing instance**, next to the Marketing module (`@feldspar/marketing`), which asks the
clients' sites (properties) for landing pages and collects their visits and sales.

**Status: being built.** This version (MA0 of `TODO-meta-ads.md`) is the empty module: its settings
and the Marketing tables it reads. It has no tables, no services and makes no calls to Meta. What it
will do, in order: connect the clients' ad accounts, keep a history of their campaigns and spend,
hold pictures and films, build campaigns as drafts a person approves before anything is spent, raise
alerts, put spend beside results, and give each client a portal of their own.

It is developed as a bundled module and will move to its own repository; it imports nothing from
the Feldspar repository.

## Installing

1. Install **Marketing** first (Settings → Modules), and make its links to your properties.
2. Install **Meta ads**. It asks to reach `graph.facebook.com` and `graph-video.facebook.com`, and
   nothing else.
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
| Graph API version | `v26.0` | the version every call uses; change it only when this README says a newer one is supported |
| Marketing results table | `mk_results` | visits, conversions and revenue by day and ad, read only |
| Marketing briefs table | `mk_briefs` | the landing pages asked for, read only |
| Marketing properties table | `mk_properties` | the instances the landing pages are on, read only |
| Graph API address | `https://graph.facebook.com` | for tests only |
| Graph API address for film uploads | `https://graph-video.facebook.com` | for tests only |

The two addresses take `https://` hosts, or `http://` to this machine (a test's fake Graph server);
anything else is refused.

The agency brings its own Meta app; its access tokens (system user tokens of the agency's business)
are added per client in a later version.

## The Graph API version

One version, pinned in `settings.js` (`API_VERSION`). It is `v26.0`, the default of the Saltcorn 1
Meta module; the newest version and its end date are checked and recorded here in MA1.

## Development

```
cd plugins/meta-ads
npm test          # node --test test/*.test.mjs
```

No test calls Meta.
