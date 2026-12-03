# Meta ads (`@feldspar/meta-ads`)

A Feldspar module for an agency that runs Facebook and Instagram ads for its clients. It goes on the
agency's **marketing instance**, next to the Marketing module (`@feldspar/marketing`), which asks the
clients' sites (properties) for landing pages and collects their visits and sales.

**Status: being built.** This version (MA1 of `TODO-meta-ads.md`) has its settings, the Marketing
tables it reads, and the Graph API client the later parts will use. It has no tables and no services,
and makes no calls to Meta of its own. What it will do, in order: connect the clients' ad accounts,
keep a history of their campaigns and spend, hold pictures and films, build campaigns as drafts a
person approves before anything is spent, raise alerts, put spend beside results, and give each
client a portal of their own.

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
