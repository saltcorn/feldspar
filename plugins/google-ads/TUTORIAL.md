# Tutorial: a client's first Google ads, from a brief to results

You run a small agency. A plant nursery has asked you to sell its bare root hedging this winter, on
Google's search results and as banners on the sites gardeners read. Its shop is a Feldspar
application on its own instance. In this tutorial you connect the nursery's Google Ads account, ask
its shop for a landing page, build a **Search** launch and a **Display** launch, approve them, turn
them on, and read what they cost beside what they sold. At the end the nursery's owner sees the same
figures in a portal of their own.

| Word | Meaning |
|---|---|
| **Marketing instance** | your agency's Feldspar instance, where the ads are run from |
| **Property** | a client's Feldspar instance, with the pages the ads send people to |
| **Brief** | your request to a property for a landing page |
| **Manager account** | your agency's Google Ads account, which the clients' accounts are linked under |
| **Connection** | one set of Google credentials: your service account's key |
| **Launch** | a new campaign, with its ad groups, ads and keywords, as a draft until a person approves it |
| **Micros** | how Google counts money: millionths of the currency's unit, so 12.50 is `12500000` |

The names used here:

| | |
|---|---|
| your agency | **Northlight**, at `ads.northlight.example`, manager account `123-456-7890` |
| the client | **Moss Lane Nurseries**, which pays in pounds, Google Ads account `987-654-3210` |
| its property | `admin.mosslane.example`, whose application `shop` sells the hedging |

The steps:

1. [The nursery's shop: visits and sales](#1--the-nurserys-shop-visits-and-sales)
2. [Your instance: Marketing and Google ads](#2--your-instance-marketing-and-google-ads)
3. [Your Google setup](#3--your-google-setup)
4. [Connect, and give the nursery its account](#4--connect-and-give-the-nursery-its-account)
5. [Tagging](#5--tagging)
6. [Ask for a landing page](#6--ask-for-a-landing-page)
7. [Keyword ideas](#7--keyword-ideas)
8. [The Search launch](#8--the-search-launch)
9. [Check with Google](#9--check-with-google)
10. [Approve, and turn on](#10--approve-and-turn-on)
11. [Pictures and logos](#11--pictures-and-logos)
12. [The Display launch](#12--the-display-launch)
13. [The first days](#13--the-first-days)
14. [Results next to spend](#14--results-next-to-spend)
15. [The nursery's portal](#15--the-nurserys-portal)
16. [Where to go next](#16--where-to-go-next)

## 1 — The nursery's shop: visits and sales

On the property, `admin.mosslane.example`, the shop needs Feldspar's **Visits** module, as
Feldspar's Visits tutorial sets it up:

- the visits script switched on for `shop`, and its orders recorded as conversions (Visits tutorial,
  sections 1 to 5);
- a **Google destination**: the nursery's customer id and a service account's key for Google's Data
  Manager API, with `purchase` mapped to a conversion action of the kind *Website (Import from
  clicks)* (section 10). Call the action `Purchase (Visits)` and make it **primary**. This is how
  Google learns which ads sold, without a Google tag on the pages. That service account is the
  nursery's, for conversions only: it is not the one you make in step 3;
- a **marketing link** for your instance, allowed to take briefs for `shop` (section 13). Copy its
  token: it is shown once.

You do not tag the ads by hand (Visits tutorial, section 4): every campaign this module makes
carries the final URL suffix, and step 5 checks the account's.

## 2 — Your instance: Marketing and Google ads

On `ads.northlight.example`, Settings → Modules:

1. Install **Marketing**. On its card, allow the host `admin.mosslane.example`. Add a row to
   `mk_properties`: name `Moss Lane Nurseries`, address `https://admin.mosslane.example`, and the
   link token. Within a minute, `contacted_at` is filled and `problem` is empty.
2. Install **Google ads**. It asks to reach `googleads.googleapis.com` and `oauth2.googleapis.com`
   only, and to build applications (for the portal, step 15).
3. Open Google ads' settings:

   | Setting | Value |
   |---|---|
   | The Cloud project's access level | `explorer` (step 3 says how you get it) |
   | Manager account's customer id | `123-456-7890` |
   | Conversion actions kept as columns | `purchase = Purchase (Visits)` |

   and **save**. Until the settings are saved the module reads none of Marketing's tables. The card
   then lists `mk_results`, `mk_param_results`, `mk_briefs` and `mk_properties` under *Reads*.

## 3 — Your Google setup

Once for the agency, not per client. The [README](README.md#setting-up-google) has each step; in
short:

1. **The manager account** `123-456-7890`. From it, send a link request to the nursery's account
   `987-654-3210`; the nursery accepts it in its own account (Admin → Access and security →
   Managers).
2. **A Google Cloud project** of Northlight's own, with the *Google Ads API* enabled, apart from any
   project that holds Visits' credentials: this one can spend money. On the API's page in the Cloud
   Console, apply for **Explorer** access. It is granted after an automated review, and allows
   2,880 operations a day, enough for a handful of accounts.
3. **A service account** of the project, with a **JSON key**.
4. In Google Ads, on the manager account, Admin → Access and security → Users: add the service
   account's email with **Standard** access. It now reaches every account under the manager.

## 4 — Connect, and give the nursery its account

1. **The connection.** In Data → Tables → `ga_connections`, add a row: name `Northlight`, *Key or
   refresh token* the whole JSON key file, *Enabled* ticked. The key is kept secret; nothing shows
   it again.
2. Open **Google ads** from the module's card. On **Clients**, under *Connections*, the row shows the
   service account as its *Google user*, when it was checked, and no problem. (A problem such as an
   access level that reaches test accounts only means the project still has Test access: step 3.)
3. **The client.** Add a client: name `Moss Lane Nurseries`, currency `GBP`. Open it and set:

   | | |
   |---|---|
   | Monthly spend limit | `2000.00` |
   | Daily budget limit | `60.00` |
   | Target cost per conversion | `15.00` |
   | Brand terms | `Moss Lane` |

   The screen shows money in pounds; the table `ga_clients` keeps micros (`2000000000`, …).
4. **Its account.** Under *Found without a client* is `987-654-3210`, the account the connection
   reaches through the manager (and the manager itself, which never gets a client). Give it to
   `Moss Lane Nurseries`. It is a row of `ga_accounts`.

Within a minute the service **health** reads the account's status, auto-tagging and billing, and
the service **sync** starts on it: its campaigns, ad groups, ads and keywords go into `ga_campaigns`,
`ga_ad_groups`, `ga_ads` and `ga_keywords`. Once that is read whole, the service **insights** fetches
what each cost by day, 13 months back, a week at a time, under the day's operations. Nothing here is
written to Google.

## 5 — Tagging

On **Tracking**, the nursery's account shows its auto-tagging, its final URL suffix, its conversion
actions, and what is wrong. For Visits it needs:

- **auto-tagging** on, so each click carries the `gclid` Visits sends conversions by;
- the **final URL suffix**
  `utm_source=google&utm_medium=cpc&utm_id={campaignid}&utm_content={creative}&utm_term={adgroupid}`,
  so each visit names its campaign, ad and ad group;
- `Purchase (Visits)` there, an import from clicks, and primary.

If auto-tagging is off or the suffix is missing, press **Turn on auto-tagging and set the suffix**.
It is a row of `ga_tracking_fixes`: the service **tracking** checks it with Google, sends it, and
logs it in **Changes at Google**. It changes nothing else. A conversion action that is missing or
not primary is changed by a person in Google Ads.

## 6 — Ask for a landing page

In Data → Tables → `mk_briefs`, add a row:

| Field | Value |
|---|---|
| Property | `Moss Lane Nurseries` |
| Application | `shop` |
| Title | `Bare root beech hedging` |
| What the page says and shows | `A page for bare root beech hedging: sold in bundles of 25, from 1.20 a plant, delivered in 3 to 5 days from November to March. Lead with the photo of a young hedge; a planting guide; one button, "Order hedging".` |
| Path | `/landing/beech-hedging` |
| Goal | `Order hedging` |
| Send | ticked |

The nursery sees the brief on its property, has its builder agent make the page, reads it, and
**publishes** it (Visits tutorial, section 13). Then `status` here becomes `published` and `live_url`
is `https://shop.mosslane.example/landing/beech-hedging`. Note the brief's id: an ad takes its page
from it.

You need not wait: build the launch now. Until the brief is published the launch is **held**, and
says so.

## 7 — Keyword ideas

Google's Keyword Planner says what people search for and how often. In Data → Tables →
`ga_keyword_searches`, add a row: client `Moss Lane Nurseries`, kind `ideas`, keywords `beech
hedging` and `hedge plants` (one a line), brief the brief's id, locations `[2826]` (the United
Kingdom), language `1000` (English). The service **launches** asks Google and writes the answer on
the row; the ideas, with their searches a month, competition and top-of-page bids in pounds, are
kept in `ga_keyword_ideas`, for the nursery's next campaigns too.

**At Explorer access this is refused at once**, saying the project needs Basic access, without
calling Google: Keyword Planner is closed to Explorer. Apply for Basic (it needs the project's brand
verified) when you have more clients; for now, choose the keywords yourself in step 8.

## 8 — The Search launch

On **Launches**, make *A new launch*: client `Moss Lane Nurseries`, name `Beech hedging — Search`,
type `search`. It is a row of `ga_launches`, at `draft`, in the nursery's only account.

**The campaign.**

| Field | Value |
|---|---|
| Goal | `sales` |
| Daily budget (GBP) | `30.00` |
| Bidding | `MAXIMIZE_CONVERSIONS` |
| Target cost per conversion | `15.00` |
| Locations | `[2826]` |
| Languages | `[1000]` |
| Search partners too, Display expansion | unticked |
| Start | empty: it starts when it is turned on |
| End | `2027-03-31` |
| EU political advertising | no (Google asks it of every new campaign) |

**An ad group**, `Beech hedging`, with keywords (one a line, each with its match type):

| Keyword | Match type |
|---|---|
| `beech hedging` | `PHRASE` |
| `bare root beech hedge` | `PHRASE` |
| `buy beech hedging plants` | `EXACT` |

and **negatives of the whole campaign**: `jobs`, `artificial`, `hedge trimmer` (`BROAD`), so the ads
do not show for gardeners' jobs, plastic hedges or tools.

**An ad**, a responsive search ad, in `Beech hedging`:

| Field | Value |
|---|---|
| Headlines, one a line | `Beech Hedging Plants`, `Bare Root Beech Hedging`, `Grown in Our Own Nursery`, `Delivered in 3 to 5 Days`, `From £1.20 a Plant` |
| Descriptions, one a line | `Bare root beech, hornbeam and privet, lifted to order from our fields in Norfolk.` and `Plant this winter for a hedge by summer. Free planting guide with every order.` |
| Path 1, Path 2 | `hedging`, `beech` |
| Brief (its landing page) | the brief's id |

The screen counts each text as you type, as Google counts it: a headline is 30 characters, a
description 90. Google combines them, so give five headlines at least; ending one with `[1]` would
pin it to the first place, which Google shows less freely. Below the campaign, add two **sitelinks**
(`Planting guide` and `Hornbeam hedging`, each with its address) and a **callout**, `Grown in
Norfolk`; they are rows of `ga_launch_assets`.

As you save, the service **launches** checks the whole launch and lists its **problems**: errors,
which stop it being approved, and warnings. Try a daily budget of `70.00`: an error says it is over
the nursery's daily budget limit of 60.00. Put it back to `30.00`. A keyword with another client's
brand term in it would be a warning: two of your clients would bid against each other. While the
brief is not published the launch says *Held*; once it is, the ad *Lands on* the brief's live
address. The campaign's *Final URL suffix* is Visits' own, and cannot be left out.

**Or let an agent draft it.** Give an agent the traits *Google ads: read* and *Google ads: draft*,
and ask: "Draft a Search launch for Moss Lane Nurseries from the brief Bare root beech hedging, the
UK, 30 pounds a day, with three keywords and an ad." It fills the same rows (`ga_launches`,
`ga_launch_groups`, `ga_launch_keywords`, `ga_launch_ads`), reads the same problems, and stops at
draft: an agent cannot check with Google, approve, or turn on.

## 9 — Check with Google

Press **Check with Google**. Google checks every operation that would make the launch with
`validateOnly`, which makes nothing and spends nothing.

- *Google's check* on the launch says what was found, in a sentence.
- Anything Google objects to is on the row it concerns, in Google's words: a headline too long, a
  keyword its policies limit. Fix it and check again.
- A keyword or ad refused for a policy Google says may be exempted shows **Ask Google for a policy
  exemption**. Only a person asks, typing why it keeps to the policy; Google decides.

Google gives no ad strength before an ad exists: it shows on the ad once the launch is made.

## 10 — Approve, and turn on

**Approve.** With no errors and the brief published, press **Approve**. You approve as yourself (an
admin, or a user of a role named under *Roles that may approve spending*); your name and a
fingerprint of what you approved are kept. Within seconds the launch is `publishing`, then
`published`: the budget, the campaign, its ad group, keywords, ad and sitelinks are made at Google,
the campaign, ad group and ad **paused**. Nothing spends yet. **Changes at Google** lists each write
with Google's answer.

If you change anything now, the approval is taken back and the launch must be approved again.

**Turn on.** When the nursery is ready, press **Turn on** (empty: now; or choose a time). The
client's limits are checked again, then the ad, the ad group and the campaign are enabled. The
launch is `live`.

## 11 — Pictures and logos

For the banners. On **Media**, choose *Whose* `Moss Lane Nurseries` and *Upload*:

- two **pictures**: a hedge in a garden, 1200 × 628 (landscape, 1.91:1), and the same cropped to
  1200 × 1200 (square);
- one **logo**: the nursery's, 1200 × 1200 (square).

Within seconds each row of `ga_media` shows its shape and the shapes it fits. A picture that fits
none of Google's shapes, an animated GIF, or a file over 5120 KB says why and cannot be used. The
pictures are uploaded to the account when a launch that uses them is checked.

## 12 — The Display launch

On **Launches**, make *A new launch*: client `Moss Lane Nurseries`, name `Beech hedging — Display`,
type `display`: responsive display ads, the banners Google makes in every shape from pictures, logos
and text. Goal `sales`, daily budget `15.00`, bidding `MAXIMIZE_CONVERSIONS`, locations `[2826]`,
languages `[1000]`, the same end, EU political advertising no. Leave **Optimised targeting**
unticked: the ads then go only to the people you choose.

**An ad group**, `Gardeners`, and its **targeting**, in `ga_launch_targets`. Under *Find Google's
segments, topics and placements*, look for the segment `gardening`; copy Google's id of the in-market
or affinity segment it answers into the ad group as a *segment*. Add a **custom segment**: name
`Hedge planters`, with the words `planting a hedge` and `bare root hedging` (people who search for
them). Add the placement `kids-games.example` with *Exclude* ticked. An ad group with no targeting is
a warning that says whom it reaches.

**An ad**, a responsive display ad, in `Gardeners`:

| Field | Value |
|---|---|
| Headlines, one a line | `Hedges Planted This Winter`, `Bare Root Season Is Here` |
| Long headline | `Bare root hedging from our own nursery, delivered in days` |
| Descriptions, one a line | `Beech, hornbeam and privet, lifted to order in Norfolk.` |
| Business name | `Moss Lane Nurseries` |
| Pictures | both pictures (Google uses each in the shape it fits) |
| Logos | the logo |
| Brief (its landing page) | the brief's id |

Google gives no preview of a responsive display ad. The module writes a **sketch** on the ad
(`ga_launch_ads.sketch`): which picture, logo and texts go into a landscape banner, a square one, a
native ad and a text ad. It is the module's, not Google's rendering.

**Brand safety.** The launch warns that the nursery has no brand safety settings. In Data → Tables →
`ga_brand_safety`, add a row: client `Moss Lane Nurseries`, content excluded `["SEXUALLY_SUGGESTIVE",
"TRAGEDY", "PROFANITY"]`, and tick *Apply*. The service adds them to the nursery's account as its own
exclusions, so no ad of its is shown beside them; nothing is ever removed.

Then, as for Search: **Check with Google** (the pictures and logo are uploaded to the account first,
which spends nothing; the custom segment is checked on its own), **Approve**, and **Turn on**.

## 13 — The first days

Google reviews each ad, usually within a day. If it disapproves one, the ad's row in `ga_ads` says
why (`refused_because`), and **Alerts** has an `ad_refused` alert with Google's policy topics.
Change the ad on its launch and approve again: the module makes a new ad, and pauses the refused one.

From now on:

- `ga_insights` has each ad's cost, impressions, clicks and purchases by day and network, in the
  account's time zone, read every three hours at Explorer access for yesterday and today, and again
  daily for the last 30 days as late conversions come in. `ga_campaign_days`, `ga_keyword_days` and
  `ga_search_terms` have each campaign's, keyword's and search term's.
- **Search terms** shows what people searched for when the Search ad showed. **Add** one that sold as
  a keyword; **Exclude** one that only cost, such as `beech hedge cutting`, as a negative.
- The service **guidance** watches every quarter of an hour. Expect, in time: `search_term` with
  terms worth adding or excluding; `low_quality_keyword` for a keyword that spends with a quality
  score of 4 or less; `rank_lost` when the campaign loses impressions to its ad rank;
  `budget_limited` when it is held back by its budget and converts below 15.00; `pacing` if the
  month's spend heads past 2,000.00. Each alert says what to do and names the action that would do
  it. Rules suggest; they never act.
- To pause, change the budget or the end, or add a keyword, use the actions (`google_ads_pause`,
  `google_ads_set_budget`, `google_ads_set_end`, `google_ads_add_keyword`) by Google's resource name
  of the campaign or ad group (on the launch, or in the mirror's rows), or ask the admin console's agent with *Google ads: manage*. A budget over the client's
  limits is refused before Google is asked.

## 14 — Results next to spend

On the property, Visits counts each visit to `/landing/beech-hedging` that came from an ad (by
`utm_content`, the ad id) and each order that followed. Every six hours, Marketing fetches those
totals into `mk_results`. After its next pass, **insights** joins them to each ad's cost on the ad id
and the day, in **`ga_daily`**, and adds them up by week and month in **`ga_periods`**.

A week of both campaigns, the client's row of `ga_periods` (`level` `client`, `period` `week`):

| spend | clicks | visits | Visits' conversions | revenue | cost per conversion | ROAS | Google's conversions | Google's cost per conversion |
|---|---|---|---|---|---|---|---|---|
| 318.40 | 402 | 377 | 18 | 1,042.00 | 17.69 | 3.27 | 23 | 13.84 |

Google counts more than Visits, and both are right: Google puts a conversion on the day of the
click, counts conversions after a banner was seen and not clicked, and models those it cannot see;
Visits counts the orders of visitors who came from the ad and allowed advertising. Agree with the
nursery which count its target of 15.00 is measured by. The README's [Results next to
spend](README.md#results-next-to-spend) explains each difference.

Compare over a week or more: the account's days and Visits' UTC days differ by a few hours.

`ga_landing_pages` shows each ad's brief and that its page is published. If the nursery retires the
page while the ads run, a `landing_page` alert says so.

## 15 — The nursery's portal

The nursery's owner should see this without being an admin.

1. **A role and a user.** Make a role `client`, below admin, and a user for the owner with it.
2. **Their client.** On **Clients** → `Moss Lane Nurseries`, under *Its people, in the client
   portal*, add the owner by email with **May approve** ticked (a row of `ga_client_users`), and tick
   *Its people approve its launches in the portal* on the client.
3. **An application.** Make a React application, `portal`, and give it the tables the **Client
   portal** tab lists, readable through its API (and `ga_launch_reviews` to create as well). In its
   settings, switch on the content-security source `@saltcorn/feldspar-google-ads:pictures`, so
   Google's pictures and YouTube's thumbnails show.
4. On **Client portal**, choose it and press **Write the portal and build it**.

The owner signs in to `portal` and sees Moss Lane's spend and results by week and month (Visits'
count beside Google's), the running ads (the Search ad as its text, the banner as its parts), the
landing pages, and the launches. They see only Moss Lane's rows: the tables' read rules allow
nothing else.

For the next launch, the owner can open it in the portal and press **Approve**. Their approval
counts as yours would: the launch is made at Google paused, and you still turn it on. They can
comment instead, and their comment is on the launch in your launch builder.

The portal's project is yours: change it, or ask the application's builder agent to.

## 16 — Where to go next

- **Alert emails.** Make a `send_email` trigger and name it in the settings (README,
  [Emails and the weekly summary](README.md#emails-and-the-weekly-summary)): new alerts each minute,
  and each client's week on Monday mornings.
- **Rules.** Change a rule's thresholds for all clients, or for one, in `ga_rules`.
- **Performance Max and Demand Gen.** The same pictures and copy, on every Google channel or on
  YouTube, Discover and Gmail: the README's [Launches](README.md#launches).
- **More clients.** Link each one's account under the manager and give it its client; one connection
  serves them all. Past a handful of accounts, apply for Basic access.
- **Your own reports.** `ga_daily` and `ga_periods` have plain columns for the Analytics UI's
  datasets, the same columns as the Meta ads module's.

### Things that trip people up

- **The card lists nothing under Reads.** Save the module's settings once.
- **The connection says the access level reaches test accounts only.** The Cloud project still has
  Test access: apply for Explorer (step 3), then tick *Look again* on the connection.
- **The nursery's account does not appear under Found without a client.** It is not linked under the
  manager yet, or the service account is not a user of the manager. Then tick *Look again*.
- **The launch stays held.** The brief is not published on the property yet; see its `status` in
  `mk_briefs`.
- **An error says nothing can be launched from the account.** The client's currency differs from the
  account's: the limits could not be applied.
- **Bidding on conversions warns that no action is primary.** Make `Purchase (Visits)` primary in
  Google Ads (step 5).
- **`ga_daily` has spend but no visits.** Marketing fetches every six hours; or the shop's Visits
  script is off for `shop`; or the account's suffix was missing when the clicks came (step 5).
- **`mirror_problem` or `results_problem` mentions the quota.** The project used its operations for
  the day. It goes on by itself; see the README's [Limits](README.md#limits).
