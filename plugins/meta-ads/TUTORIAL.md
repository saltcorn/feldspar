# Tutorial: a client's first Meta ads, from a brief to results

You run a small agency. A bakery has asked you to sell its spring bread boxes on Facebook and
Instagram. Its shop is a Feldspar application on its own instance. In this tutorial you connect the
bakery's ad account, ask its shop for a landing page, build a campaign, approve it, turn it on, and
read what it cost beside what it sold. At the end the bakery's owner sees the same figures in a
portal of their own.

| Word | Meaning |
|---|---|
| **Marketing instance** | your agency's Feldspar instance, where the ads are run from |
| **Property** | a client's Feldspar instance, with the pages the ads send people to |
| **Brief** | your request to a property for a landing page |
| **Connection** | one Meta access token, your business's system user's |
| **Launch** | a new campaign, with its ad sets and ads, as a draft until a person approves it |
| **Dataset** | the bakery's Meta dataset, which its shop sends sales to; ad sets learn from it |

The names used here:

| | |
|---|---|
| your agency | **Northlight**, at `ads.northlight.example` |
| the client | **Fjord Bakery**, which pays in euros |
| its property | `admin.fjordbakery.example`, whose application `shop` sells the boxes |

The steps:

1. [The bakery's shop: visits and sales](#1--the-bakerys-shop-visits-and-sales)
2. [Your instance: Marketing and Meta ads](#2--your-instance-marketing-and-meta-ads)
3. [Your Meta business](#3--your-meta-business)
4. [Connect, and give the bakery its ad account](#4--connect-and-give-the-bakery-its-ad-account)
5. [Ask for a landing page](#5--ask-for-a-landing-page)
6. [Pictures](#6--pictures)
7. [Build the launch](#7--build-the-launch)
8. [Check with Meta](#8--check-with-meta)
9. [Approve, and turn on](#9--approve-and-turn-on)
10. [The first days](#10--the-first-days)
11. [Results next to spend](#11--results-next-to-spend)
12. [The bakery's portal](#12--the-bakerys-portal)
13. [Where to go next](#13--where-to-go-next)

## 1 — The bakery's shop: visits and sales

On the property, `admin.fjordbakery.example`, the shop needs Feldspar's **Visits** module, as
Feldspar's Visits tutorial sets it up:

- the visits script switched on for `shop`, and its orders recorded as conversions (Visits tutorial,
  sections 1 to 5);
- a **Meta destination**: the bakery's dataset id and a Conversions API token, with `purchase` mapped
  to Meta's `Purchase` (section 9). This is how Meta learns which ads sold, without a pixel. Note the
  dataset's id: the ad set will optimise for its purchases;
- a **marketing link** for your instance, allowed to take briefs for `shop` (section 13). Copy its
  token: it is shown once.

You do not tag the ads by hand (Visits tutorial, section 4): every ad this module makes carries the
tags.

## 2 — Your instance: Marketing and Meta ads

On `ads.northlight.example`, Settings → Modules:

1. Install **Marketing**. On its card, allow the host `admin.fjordbakery.example`. Add a row to
   `mk_properties`: name `Fjord Bakery`, address `https://admin.fjordbakery.example`, and the link
   token. Within a minute, `contacted_at` is filled and `problem` is empty.
2. Install **Meta ads**. It asks to reach Meta's hosts only.
3. Open Meta ads' settings. Put in your Meta app's id and secret (step 3 makes the app; you can come
   back), and **save**, even if you change nothing else: until the settings are saved the module
   reads none of Marketing's tables. The card then lists `mk_results`, `mk_briefs` and `mk_properties`
   under *Reads*.

## 3 — Your Meta business

Once for the agency, not per client. The [README](README.md#setting-up-meta) has each step; in short:

1. Northlight's **Business portfolio**, verified.
2. **Partner access**: the bakery, in *its* business settings, adds Northlight as a partner and
   shares its ad account (with *Manage campaigns*), its Facebook page, its Instagram account and its
   dataset.
3. A **Business app** with the *Marketing API*, owned by Northlight's business. Its id and secret go
   in the settings (step 2). Turn on *Require App Secret*.
4. A **system user** (admin), assigned the bakery's assets and the app. Generate its token with
   `ads_management`, `ads_read`, `business_management`, `pages_read_engagement` and
   `pages_show_list`, ending *never*.
5. For more than a few clients, ask for **Advanced Access** to those five permissions in App
   Review. Standard Access works for this tutorial.

## 4 — Connect, and give the bakery its ad account

1. **The connection.** In Data → Tables → `ma_connections`, add a row: name `Northlight system user`,
   and the token. The token is kept secret; nothing shows it again.
2. Open **Meta ads** from the module's card. On **Clients**, under *Connections*, the row says it is a
   *system user* token, when it was checked, and no problem. (A problem such as *lacks
   ads_management* means the token was generated without that permission: generate it again.)
3. **The client.** Add a client: name `Fjord Bakery`, currency `EUR`. Open it and set its limits:

   | | |
   |---|---|
   | Monthly spend limit | `1500.00` |
   | Daily budget limit | `80.00` |
   | Target cost per result | `12.00` |

   The screen shows money in euros; the tables keep cents (`150000`, `8000`, `1200`).
4. **Its assets.** Under *Found without a client* are the ad account, page, Instagram account and
   dataset the token reaches. Give each to `Fjord Bakery`.

Within seconds the service **sync** starts on the ad account: its campaigns, ad sets and ads go into
`ma_campaigns`, `ma_adsets` and `ma_ads`, and its history of spend, back 37 months, into
`ma_insights`, four weeks at a time. A large account's history takes hours, in turns with other
accounts. Nothing here is written to Meta.

## 5 — Ask for a landing page

In Data → Tables → `mk_briefs`, add a row:

| Field | Value |
|---|---|
| Property | `Fjord Bakery` |
| Application | `shop` |
| Title | `Spring bread boxes` |
| What the page says and shows | `A page for the spring box: three loaves a week, delivered Fridays. Lead with the photo of the box; price 29 euros a month; one button, "Order a box".` |
| Path | `/landing/spring-box` |
| Goal | `Order a box` |
| Send | ticked |

The bakery sees the brief on its property, has its builder agent make the page, reads it, and
**publishes** it (Visits tutorial, section 13). Then `status` here becomes `published` and
`live_url` is `https://shop.fjordbakery.example/landing/spring-box`.

You need not wait: build the launch now. Until the brief is published the launch is **held**, and
says so.

## 6 — Pictures

On **Media**, choose `Fjord Bakery` and *Upload* two pictures of the box: one 1080 × 1350 (4:5, for
feeds) and one 1080 × 1920 (9:16, for stories and reels). Within seconds each row shows its shape and
the placements it fits. A picture that fails Meta's specifications (too small, a format Meta does not
take) says why and cannot be used.

## 7 — Build the launch

On **Launches**, make a launch: client `Fjord Bakery`, name `Spring box — sales`, objective
`OUTCOME_SALES`. It is a row of `ma_launches`, at `draft`.

**The campaign.** Budget on *adset*; no start (it starts when it is turned on); end in four weeks.

**An ad set**, `Denmark 25–65`:

| Field | Value |
|---|---|
| Locations | `{"countries":["DK"]}`; for Copenhagen alone, search for it under *Find Meta's interests and locations* and paste the `geo` it answers |
| Age from, Age to | `25`, `65` |
| Advantage+ audience | ticked |
| Placements | empty, for Advantage+ placements |
| Optimisation goal | empty: `OFFSITE_CONVERSIONS`, the usual for sales |
| Dataset | the bakery's |
| Conversion event | `PURCHASE` |
| Daily budget | `40.00` |

**An ad**, `Box photo`:

| Field | Value |
|---|---|
| Ad set | `Denmark 25–65` |
| Pictures | both pictures (Meta shows each where it fits) |
| Primary texts | `Fresh sourdough on your doorstep every Friday.` and `Three loaves a week, baked the morning they arrive.` |
| Headlines | `The spring bread box` and `29 € a month, cancel any time` |
| Call to action | `SHOP_NOW` |
| Facebook page, Instagram account | the bakery's |
| Brief | `Spring bread boxes` |

As you save, the service **launches** checks the whole launch and lists its **problems**: errors,
which stop it being approved, and warnings. Try a daily budget of `100.00`: an error says it is over
the client's daily budget limit of 80.00. Put it back to `40.00`. While the brief is not published
the launch says *Held*; once it is, the ad's *Lands on* is the brief's live address, with the tags
Visits counts ads by.

**Or let an agent draft it.** Give an agent the traits *Meta ads: read* and *Meta ads: draft*, and
ask: "Draft a sales launch for Fjord Bakery from the brief Spring bread boxes, Denmark, 40 euros
a day." It fills the same rows, reads the same problems, and stops at draft: an agent cannot approve.

## 8 — Check with Meta

Press **Check with Meta**. The pictures are uploaded to the bakery's ad account first (`ma_media_uploads`;
an upload spends nothing). Then Meta checks the campaign and the ad's creative with `validate_only`,
which creates nothing, estimates the ad set's audience, and makes previews.

- *Meta's estimate* on the ad set: how many people it could reach.
- *Previews*: a link for each placement. Open them, and show them to the bakery.
- Anything Meta objects to is on the row it concerns, in Meta's words. Fix it and check again.

## 9 — Approve, and turn on

**Approve.** With no errors and the brief published, press **Approve**. You approve as yourself; your
name and a fingerprint of what you approved are kept. Within seconds the launch is `publishing`, then
`published`: the campaign, the ad set, the creative and the ad are made at Meta, **all paused**.
Nothing spends yet. *Changes at Meta* lists each write, with Meta's answer.

If you change anything now, the launch goes back to draft and must be approved again.

**Turn on.** When the bakery is ready, press **Turn on** (empty: now; or choose a time). The client's
limits are checked again, then the ad, the ad set and the campaign are set active. The launch is
`live`.

## 10 — The first days

Meta reviews the ad, usually within a day. If it refuses it, the launch says why (`refused`) and
**Alerts** has an `ad_refused` alert; change the ad and approve again, and the module makes a new ad
in place of the refused one.

From now on:

- `ma_insights` has the ad's spend, impressions, clicks and purchases, by day in the ad account's time
  zone, read hourly for yesterday and today, and again daily for the last 28 days as Meta revises them.
- The service **guidance** watches every quarter of an hour. Expect, in time: `not_spending` if the
  campaign spends nothing for two days; `cost_above_target` if a purchase costs more than 12.00 for
  three days running; `tired_creative` when people have seen the picture too often; `pacing` if the
  month's spend heads past 1,500.00.
- To pause, change the budget or the end, use the actions by the Meta id on the launch, or ask the
  admin console's agent with *Meta ads: manage*. A budget over the client's limits is refused before
  Meta is asked.

## 11 — Results next to spend

On the property, Visits counts each visit to `/landing/spring-box` that came from the ad (by
`utm_content`, the ad id) and each order that followed. Every six hours, Marketing fetches those
totals into `mk_results`. Soon after, **sync** joins them to the ad's spend on the ad id and the
day, in **`ma_daily`**, and adds them up by week and month in **`ma_periods`**.

A week of the campaign, the client's row of `ma_periods` (`level` `client`, `period` `week`):

| spend | link clicks | visits | Visits' conversions | revenue | cost per conversion | ROAS | Meta's conversions | Meta's cost per conversion |
|---|---|---|---|---|---|---|---|---|
| 280.00 | 512 | 468 | 19 | 551.00 | 14.74 | 1.97 | 26 | 10.77 |

Meta counts more than Visits, and both are right: Meta counts people who saw the ad and bought
without clicking, conversions within seven days of a click on the day of the click, and conversions
it models for people it cannot see; Visits counts the orders of visitors who came from the ad and
allowed advertising. Agree with the bakery which count its target of 12.00 is measured by. The
README's [Results next to spend](README.md#results-next-to-spend) explains each difference.

Compare over a week or more: the ad account's days and Visits' UTC days differ by a few hours.

`ma_landing_pages` shows the ad's brief and that its page is published. If the bakery retires the
page while the ad runs, a `landing_page` alert says so.

## 12 — The bakery's portal

The bakery's owner should see this without being an admin.

1. **A role and a user.** Make a role `client`, below admin, and a user for the owner with it.
2. **Their client.** On **Clients** → `Fjord Bakery`, add the owner by email under *Its people*, with
   *May approve* ticked, and tick *Its people approve its launches in the portal* on the client.
3. **An application.** Make a React application, `portal`, with the tables `ma_clients`,
   `ma_client_users`, `ma_periods`, `ma_ads`, `ma_creatives`, `ma_launches`, `ma_launch_ads`,
   `ma_landing_pages` and `ma_launch_reviews`. In its settings, switch on the content-security source
   `meta-ads:previews`, so Meta's previews show.
4. On **Client portal**, choose it and press *Write the portal and build it*.

The owner signs in to `portal` and sees Fjord Bakery's spend and results by week and month (Visits'
count beside Meta's), the running ads, the landing pages, and the launches. They see only Fjord
Bakery's rows: the tables' read rules allow nothing else.

For the next launch, the owner can open its previews in the portal and press **Approve**. Their
approval counts as yours would: the launch is made at Meta paused, and you still turn it on. They can
comment instead, and their comment is on the launch in your launch builder.

The portal's project is yours: change it, or ask the application's builder agent to.

## 13 — Where to go next

- **Alert emails.** Make a `send_email` trigger and name it in the settings (README,
  [Guidance](README.md#guidance-rules-and-alerts)): new alerts each minute, and each client's week on
  Monday mornings.
- **Rules.** Change a rule's thresholds for all clients, or for one, in `ma_rules`.
- **More clients.** Each gets its own row, its own assets and limits; one connection serves them all
  while the partner access covers them.
- **Your own reports.** `ma_daily` and `ma_periods` have plain columns for the Analytics UI's
  datasets.

### Things that trip people up

- **The card lists nothing under Reads.** Save the module's settings once.
- **The ad account does not appear under Found without a client.** The bakery has not shared it with
  your business, or the system user has not been assigned it. Then tick *Look again* on the
  connection.
- **The launch stays held.** The brief is not published on the property yet; see its `status` in
  `mk_briefs`.
- **A sales ad set needs its dataset.** Give the dataset to the client first (step 4), then choose it
  on the ad set.
- **`ma_daily` has spend but no visits.** Marketing fetches every six hours; or the visits came before
  the ad had an id at Meta; or the shop's Visits script is off for `shop`.
- **`mirror_problem` says rate limit.** Meta asked the module to wait. It goes on by itself; see the
  README's [Rate limits](README.md#rate-limits).
