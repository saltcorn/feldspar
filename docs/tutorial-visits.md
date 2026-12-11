# Tutorial: Visits & conversions

You pay for ads. Some people who click them buy something. This module records the sale and
tells Meta or Google which click it came from, so they can find more people like that. Your server
does this. **No Meta pixel and no Google tag goes on your pages.** The module also counts visits,
for every application you have.

| Word | Meaning |
|---|---|
| **Visitor** | one browser, known by a cookie your server sets |
| **Session** | one visit: page views with no gap longer than 30 minutes |
| **Conversion** | what an ad is paid to bring: an order, a lead, a sign-up, a booking, a payment |
| **Click id** | what the ad platform adds to your page's address when someone clicks an ad (`gclid`, `fbclid`) |
| **Destination** | an ad platform account that conversions are sent to |

**The quick path:** do sections 1 to 5, then 9 (Meta) or 10 (Google), then 12.

1. [Install it and switch it on](#1--install-it-and-switch-it-on)
2. [One visitor on every application](#2--one-visitor-on-every-application)
3. [Privacy: regions and the banner](#3--privacy-regions-and-the-banner)
4. [Tag your ads](#4--tag-your-ads)
5. [Record conversions from any table](#5--any-table-a-visitor-field-and-a-trigger)
6. [Payments](#6--payments)
7. [Refunds and cancellations](#7--refunds-and-cancellations)
8. [What happens next: the outbox](#8--what-happens-next-the-outbox)
9. [Send conversions to Meta](#9--send-conversions-to-meta)
10. [Send conversions to Google](#10--send-conversions-to-google)
11. [One journey, start to finish](#11--one-journey-start-to-finish)
12. [Read the reports](#12--read-the-reports)
13. [Several instances: the marketing link](#13--several-instances-the-marketing-link)
14. [What cannot be measured](#14--what-cannot-be-measured)

## 1 — Install it and switch it on

1. Go to **Modules**, find **Visits & conversions**, and choose **Install**. This makes its tables,
   whose names start with `vc_`. Only admins can read them.
2. Open each application you want to count. On its **Security** tab, under **Page scripts**, switch on:
   - `v`, which counts visits;
   - `consent`, the privacy banner (section 3). It needs `v`.
3. Save. You do not have to change the application's code or build it again.

**Check it.** Open the application at its real address, in an ordinary browser window, and look at
two or three pages. Rows appear in `vc_pageviews`.

It deliberately counts nothing on `localhost`, for search engine crawlers, or for automated
browsers. To leave out your own office or an admin area, use the module's settings *Addresses not
counted* and *Paths not counted*. These also apply to A/B tests on an Astro site.

**Events.** Clicks on links to other sites and downloads are counted already. A page can count
anything else:

```ts
import { track } from "./feldspar/events"; // in Astro: from "feldspar:components"

track("add_to_cart", { value: 12.5, currency: "EUR" });
```

## 2 — One visitor on every application

Someone may land on your website and buy in your shop, which is another application. Two settings
make that work well.

**Share visitor ids.** In **Settings → Authentication**, switch on **Share visitor ids between
applications**. A visitor is then the same visitor on every application under your base domain
(`www.example.com` and `shop.example.com`). Without it, each application has its own visitors, and
the shop does not know about the ad that was clicked. A running A/B test may show a returning
visitor a different version once.

An application on a domain the cookie does not reach is joined only for one visit, when the visitor
follows a link from one application to the other.

**Say where visitors are.** Privacy rules depend on the country. In **Settings → Visitors**, choose:

| Visitor location | When to use it |
|---|---|
| From a proxy or CDN header | you are behind Cloudflare, CloudFront or similar |
| From a GeoIP database file | you are not; you download the file yourself |
| Not known | the country is guessed from the browser's time zone, which never gives a US state |

[OPERATIONS.md](OPERATIONS.md#visitor-addresses-and-locations) says how to set up the first two. The
module's card warns you if either setting on this page is missing and would help.

## 3 — Privacy: regions and the banner

> This section says what the module does. It is not legal advice. Check the rules for your visitors.

Each visitor is under one of three **regimes** (sets of rules), chosen by where they are:

| Regime | Where, unless you change it | In short |
|---|---|---|
| `opt_in` | EU and EEA, UK, Switzerland, and anyone nobody can locate | ask first |
| `opt_out` | US states with a privacy law | allowed until the visitor says no |
| `none` | everywhere else | allowed, no banner |

The US states are California, Colorado, Connecticut, Delaware, Indiana, Iowa, Kentucky, Maryland,
Minnesota, Montana, Nebraska, New Hampshire, New Jersey, Oregon, Rhode Island, Tennessee, Texas, Utah
and Virginia. A US visitor whose state is not known is under `opt_out`.

**What is stored and sent:**

| | Page views | Visitor cookie | Ad click ids | Sent to ad platforms |
|---|---|---|---|---|
| `opt_in`, not asked yet | yes, without a cookie | no | no | no |
| `opt_in`, accepted Analytics only | yes | yes | no | no |
| `opt_in`, accepted Advertising only | yes | yes | yes | yes |
| `opt_in`, rejected all | yes, without a cookie | no | no | no |
| `opt_out`, no choice made | yes | yes | yes | yes |
| `opt_out`, opted out of Advertising | yes | yes | no | no |
| `opt_out`, opted out of both | yes, without a cookie | no | no | no |
| `none` | yes | yes | yes | yes |

- **Without a cookie** means counted by a scrambled code that changes every day. The same person
  tomorrow is a new visitor. The setting *Before an opt_in visitor chooses* can turn this off.
- **Global Privacy Control**, a browser setting, counts as opting out of Advertising under `opt_out`.
- **Do Not Track** is ignored unless you switch it on, for each regime, in the settings.
- **A conversion is always recorded** for your own reports. Without permission for advertising it is
  not linked to an ad and not sent.

**The banner** is the page script `consent`:

- Under `opt_in` it asks about Analytics and Advertising separately. *Accept all* and *Reject all*
  look the same.
- Under `opt_out` it is a small *Your privacy choices* button.
- Under `none` it shows nothing.

A choice is kept for 182 days. Put a link in your footer so people can change it:
`<a href="#" data-feldspar-consent>Privacy choices</a>`, or call `openConsent()`.

Colours, position and texts are in the module's settings. Texts are in English unless you add your own,
one per line: `de.title = Ihre Privatsphäre`.

**You already have a consent tool?** Leave `consent` off, and call this when a visitor chooses:
`consent({ analytics: true, advertising: false })`.

**Change the rules** in the setting *Regions and regimes*. Each line is places, `=`, and a regime. A
later line wins. For example, to ask everyone first: `* = opt_in`.

**How long things are kept:** page views and events for 400 days, ad click ids for 90 days, consent
choices for 182 days plus a year. You can change 400, 90 (only to less) and 182 in the settings.
Conversions and the rows in `vc_visitors` are kept until you delete them.

## 4 — Tag your ads

Add these to your ads, so that reports can name the campaign and the ad.

**Meta**: in the ad, under *Tracking → URL parameters*:

```
utm_source=facebook&utm_medium=paid&utm_campaign={{campaign.name}}&utm_id={{campaign.id}}&utm_term={{adset.id}}&utm_content={{ad.id}}
```

**Google**: in the account's settings, turn on *auto-tagging*, and set the *Final URL suffix* to:

```
utm_source=google&utm_medium=cpc&utm_id={campaignid}&utm_content={creative}&utm_term={adgroupid}
```

The platform fills in the parts in braces. Google has no code for a campaign's name, so Google
campaigns appear by their id.

**Check it.** Open your page with `?utm_source=test&utm_medium=cpc&utm_campaign=hello` added to its
address. The new row in `vc_pageviews` has those values.

**Performance Max.** A Performance Max campaign has no ad id, so its visits all look alike. Tell them
apart by asset group: add `assetgroup={assetgroupid}` to the campaign's *Final URL suffix* (after the
parameters above, with `&`), and add `assetgroup` to the Visits setting *URL parameters to keep*. Each
visit's `vc_pageviews.params` then has it. A marketing link can report results by it (section 13).

## 5 — Any table: a `visitor` field and a trigger

Record conversions **on the server**, from the row that makes them. A page's
`track("purchase", …)` works too, but anything a browser sends can be blocked or forged. A row
your application writes cannot be. If you use both for one sale, give both the same order. It is then
counted once.

The module records each conversion once and links it to the visitor's ad clicks and sources.

Take a shop whose `orders` table is written through its REST API.

**Keep the visitor on the row.** Add a field `visitor` (String) with the default `visitor()`. An
insert from a browser that carries the visitor cookie fills it with that visitor's id. An insert
with no browser behind it (a webhook, a schedule, an import) leaves it empty. The conversion can
then be recorded at any time later, by whatever changes the row, and still knows who it was.

**Record the conversion** with a trigger:

| Setting | Value |
|---|---|
| Event | `A row is inserted`, table `orders` |
| Action | `record_conversion` (*Record conversion*) |
| Conversion | `purchase` |
| Value | `total` |
| Currency | `currency` (or a code: `EUR`) |
| Order | `id` |
| Email | `email` |
| User | `customer` (a field holding the user's id), or empty |

Each setting is **a field of the row, or a value**. A name that is one of the row's fields reads
that field. The *Conversion*, *Value* and *Currency* settings may also be values written
outright. *Order*, *Email*, *Phone*, *User* and *Visitor* are always fields: a value typed into a
trigger would be the same for every row.

- **The visitor** is found in this order:
  1. the *Visitor* setting;
  2. the row's `visitor` field (the module setting *Visitor field* names another);
  3. the visitor of the request that wrote the row;
  4. the visitor last seen with the user.
- **The order** makes the conversion happen once. A second run for the same order is ignored.
  So is a page's `track()` of an order the server has already recorded.
- **The email and phone** are hashed before they are kept, as each platform asks, and are kept
  only until the conversion has been sent. With a user and no email, the user's email is used.

**A row that becomes a conversion later.** For a lead that converts when its status changes, use
`A row is updated` with *Only if* `row.status === "won" && old.status !== "won"`. The repeat
rule means an *Only if* that is looser (`row.status === "won"`) is harmless too.

**A conversion with no row.** Code can call the action through an exposed trigger with a
payload. The payload wins over the trigger's settings:

```js
await api.runRecordRenewal({ name: "renewal", value: 9, order_ref: "sub_1-2026-07", user: userId });
```

**A goal on an Astro page.** `await goal("signup")` in a page's frontmatter, or a followed `<Goal>` link, is
an event, as `track()` is. It becomes a conversion in the same two cases: a mapping names it, or the setting
for browser conversions lists it. If a trigger records the same order, pass the order so that it counts once:

```js
await goal("purchase", { order: order.id, value: order.total, currency: "EUR" });
```

With no order to pass, use the trigger or the goal, not both.

A conversion with only a user, such as a renewal from a provider's webhook or a trial that
converts after 14 days, finds the visitor through the user. The module links a visitor to a user
whenever it sees both together: a Record conversion with both, or a trigger on something a
signed-in user does that runs **Link visitor** (`link_visitor`).

## 6 — Payments

The payments module keeps the visitor of the browser that started a checkout on the checkout's
row in `pay_objects` (`visitor`). It is kept there and never sent to the provider. The payment
row inherits it, so a payment the provider reports hours later still names the visitor.

**Record the payment:**

| Setting | Value |
|---|---|
| Event | `A row is inserted`, table `pay_objects` |
| Only if | `row.kind === "payment" && row.status === "succeeded"` |
| Action | `record_conversion` |
| Conversion | `purchase` |
| Value | `amount` |
| The value is in cents | on |
| Currency | `currency` |
| Order | `provider_ref` |
| Email | `email` |

Make a second trigger with the same settings on `A row is updated`, since a payment may be
mirrored first as processing and succeed later. The payment's provider reference makes the
two triggers record it once.

A payment's `amount` is in the currency's smallest unit (`1150` is 11.50 EUR, `500` is 500 JPY):
*The value is in cents* divides it accordingly.

## 7 — Refunds and cancellations

**Retract conversion** (`retract_conversion`) withdraws an order's conversion:

| Setting | Value |
|---|---|
| Event | `A row is updated`, table `pay_objects` |
| Only if | `row.kind === "payment" && row.status === "refunded"` |
| Action | `retract_conversion` |
| Order | `provider_ref` |

For an `orders` table, use the update that cancels the order, with *Order* `id`.

- **A delivery not yet sent** is dropped (`skipped`, "retracted before it was sent").
- **A delivery already sent** to Google has its value set to 0, once Google has confirmed the
  conversion. Google has no way to cancel one, so it still counts it. Meta has no way to withdraw an event, so the action's answer lists
  it under `unadjustable`.
- **A partial refund** restates the value instead. Set *Value now* to what the order is still
  worth (a field, with *The value is in cents* for a payment). A conversion not yet sent is sent
  with the new value. Google is sent a restatement of one already sent.

## 8 — What happens next: the outbox

Each conversion gets one row in **`vc_deliveries`** per destination its name is mapped to (in
`vc_mappings`), as long as the visitor's consent allows advertising. The **delivery** service
sends them:
- in batches, as many as each platform takes in one call (Meta 1000, Google 2000);
- with retries and an increasing wait after an error;
- waiting as long as a platform asks when it limits the rate.

A delivery is then one of:
- `sent`;
- `accepted`, for Google only: Google has it, and says later what became of it (section 10);
- `failed`, with the reason. Either the platform refused it, or it is past the platform's
  deadline: Meta refuses an event more than 7 days old, and Google refuses a click older than
  the conversion window, at most 90 days;
- `skipped`, with the reason. For example, a Google destination is skipped for a conversion
  with no Google click, and a conversion is skipped if the visitor has since refused advertising.

Once a conversion's deliveries are all final, its address, user agent, page and hashed identifiers
are cleared.

## 9 — Send conversions to Meta

1. **Get a token.** In Meta's Events Manager, open your dataset, then *Settings → Conversions API*,
   and generate an access token. Copy the dataset id too. No pixel goes on your pages.
2. **Add the destination**: a row in `vc_destinations`.

   | Field | Value |
   |---|---|
   | Name | `Meta` |
   | Platform | `meta` |
   | Enabled | yes |
   | Settings | `{"dataset_id": "1234567890", "test_event_code": "TEST12345"}` |
   | Credentials | the access token |

   The test code is optional. It is on the *Test events* tab in Events Manager.
3. **Say what to send**: a row in `vc_mappings`, for example Conversion `purchase`, Destination
   `Meta`, Platform event `Purchase`.
4. **Try it.** Tick *Send a test conversion* on the destination and save. A moment later, *Test
   result* says what happened, and the event is on Meta's *Test events* tab. Only test conversions
   use the test code.

**How it is doing.** Open the module's card and follow its link to `/destinations`. The page shows
what was sent, what failed and why, and what share of events had each thing Meta matches people
with. If a token expires, the page says so, and conversions wait until you replace it. They are
tried again within an hour. Meta refuses anything more than 7 days old.

### Funnel events

While you have few conversions, Meta may learn faster from earlier steps. A mapping can send those
too. Set *Applies to*:

| Applies to | Conversion field | Platform event | What is sent |
|---|---|---|---|
| `page` | `/products/*` | `ViewContent` | each view of a page whose path matches |
| `event` | `add_to_cart` | `AddToCart` | each `track("add_to_cart", …)` |
| empty | `purchase` | `Purchase` | each conversion |

Funnel events follow the same consent rules. They are not counted as your conversions.

### What Meta is told

The page (without its URL parameters), the visitor's address and browser, Meta's own click and
browser ids, the value and the order. Email, phone and user id are sent only as hashes. Page paths
are sent as they are, so do not put personal data in them.

## 10 — Send conversions to Google

You need a Google Ads account and a Google Cloud project. You do not need to sign in to Google from
Feldspar, and no Google tag goes on your pages.

1. **In Google Cloud**, enable the *Data Manager API* in your project. Make a *service account* (a user
   for programs) and create a JSON key for it.
2. **In Google Ads**, go to *Admin → Access and security*. Add the service account's email address as a
   user, with *Standard* or *Admin* access. Read-only access is not enough.
3. **Make a conversion action** in Google Ads, of the kind *Website (Import from clicks)*. Open it and
   copy its id: the number after `ctId=` in the page's address.
4. **Turn on auto-tagging** in the account's settings, so that ads carry a click id (`gclid`).
5. **Add the destination**: a row in `vc_destinations`.

   | Field | Value |
   |---|---|
   | Name | `Google` |
   | Platform | `google` |
   | Enabled | yes |
   | Settings | `{"customer_id": "123-456-7890"}` |
   | Credentials | the whole JSON key file |

   - If you added the service account to a manager account instead, also give
     `"login_customer_id"`: the manager's number.
   - If the conversion action's click window is shorter than 90 days, also give
     `"click_window_days"`.
6. **Say what to send**: a row in `vc_mappings`, for example Conversion `purchase`, Destination
   `Google`, Platform event: the conversion action's id.
7. **Try it.** Tick *Send a test conversion* on the destination and save. Google checks the test and
   records nothing. This proves the key, the access and the numbers. It cannot prove that a real click
   will be found.

**The result comes later.** Google takes between 30 minutes and 24 hours. Until then the delivery is
`accepted`, and the conversion keeps its matching data (such as the hashed email). Then it becomes
`sent`, or `failed` with Google's reason. If Google has not answered after 24 hours, it is `sent` and
marked unconfirmed.

**Only conversions with a Google click are sent.** The others are `skipped`, saying so.

**Refunds.** Google can change a conversion's value but not cancel it. A refund sets the value to 0,
so your revenue is right but the conversion still counts. A conversion Google never confirmed is not
changed, because Google could take the change for a new conversion. Nothing is changed either if the
visitor has since refused advertising.

> Whether Google accepts a value of 0 has not been tried on a real account yet. If it refuses, the
> delivery of kind `retraction` is `failed` with the reason.

### What Google is told

The click id, the time, the value, the order, that the visitor allowed advertising, and the email and
phone as hashes. Google is not told the page, the address or the browser.

## 11 — One journey, start to finish

The website is `www.example.com` (Astro). The shop is `shop.example.com` (React). Both have `v` and
`consent` switched on, and visitor ids are shared (section 2). The shop's `orders` table is set up as in
section 5, and `purchase` is sent to Google.

| What happens | What is stored |
|---|---|
| Monday: Ana, in Canada, clicks a Google ad and lands on `www.example.com/boots?gclid=…&utm_source=google…` | a visitor, a page view, a session from the campaign, and the click id |
| She follows a link to the shop and looks around | page views in the same session |
| Thursday: she types the shop's address and orders | a row in `orders`, with her visitor id in `visitor` |
| A moment later the trigger runs | a conversion, linked to Monday's click, and a delivery to Google |
| Later that day Google confirms it | the delivery is `sent`, and the matching data is cleared |

Thursday's visit was direct, but the sale still belongs to Monday's ad.

If Ana were in Germany, all of this would need her to accept Advertising on Monday. If she
rejected, the order would still be a conversion in your reports, but linked to no ad.

**Try it yourself.** Open your website with `?gclid=test-1&utm_source=google&utm_medium=cpc&utm_id=1` at the
end of its address, accept in the banner if it appears, and place an order in the shop. Then look at
`vc_clicks` and `vc_conversions`. Do this while the Google destination is not enabled: Google would
refuse a made-up click id.

## 12 — Read the reports

Open the application's page. With the visits script on, it links to **Traffic** and **Conversions**,
filtered to that application. With the Astro module installed there is also **A/B tests**, which shows
only visitors who may be identified. Its sales are those within 7 days of seeing the variant, whatever `window`
a test uses. A sale in another application is joined only with the shared visitor cookie (section 2) or a
shared host. To have a test choose its winner by sales, see the Astro tutorial. Remove the
filter in the bar at the top to see all applications together.

- **Filter by clicking.** A click on an application, a day or a campaign filters the other tiles that
  have it.
- **Last click and first source.** Conversions are shown credited both ways.
- **Ad ids.** Campaign, ad group or ad set, and ad ids are columns of *Visits: conversions*. Join your ad
  spend to them in the Dataset editor for the cost per conversion.
- **Your own funnel.** Open the dataset *Visits: funnel* and change the formulas of `at_1`, `at_2` and
  `at_3`. For example, `step === "page" && path === "/pricing" ? created_at : null`.
- **They are yours.** The dashboards are made once. Change them as you like; updates leave them alone.

Days are UTC. Amounts in different currencies are never added together.

## 13 — Several instances: the marketing link

Use this if you run ads for several Feldspar instances from one place. The instance with the ads is the
*marketing instance*; each of the others is a *property*. The marketing instance can ask a property for
landing pages and read totals. It sees no visitors.

**On the property:**

1. Open **Settings → Visitors** and add a link. Choose what it may do and which applications it takes
   briefs for.
2. Copy the token. It is shown once.

**On the marketing instance:**

1. Go to **Modules** and install **Marketing** from npm: `@saltcorn/feldspar-marketing`. On its card,
   allow the property's host. Its README, in [its repository](https://github.com/saltcorn/feldspar-marketing),
   describes every field.
2. Add a row to `mk_properties`: the address of the property's admin UI, and the token.
3. To ask for a page, add a row to `mk_briefs` and tick **Send**. Tick it again after a change.
4. Read `mk_results` and `mk_test_results`. They arrive every six hours, and the last 35 days are fetched
   again, so refunds and late sales are included. To compare with what an ad cost, match the day and the ad id.

**What the ads cost.** For Meta ads, the module **Meta ads** (`@saltcorn/feldspar-meta-ads` on npm,
installed next to Marketing) does that match for you. It reads what each ad spent from the clients' ad
accounts, and puts it beside `mk_results` by ad and day, week and month, with the cost per conversion
and the return on ad spend counted both by Visits and by Meta. It also builds the campaigns, with a
brief's `live_url` as the landing page and the tags of section 4 on every ad, and gives each client a
portal of their own results. Its README, and a tutorial that goes from a brief to results, are in [its
repository](https://github.com/saltcorn/feldspar-meta-ads).

For Google ads, the module **Google ads** (`@saltcorn/feldspar-google-ads` on npm, installed next to
Marketing) does the same for Search, Display, Performance Max and Demand Gen campaigns, reaching the
clients' Google Ads accounts through your agency's manager account. Its campaigns carry the final URL
suffix of section 4, and Performance Max its asset group, which needs `assetgroup` named on the
property's link (*Asset groups*, below). It never sends a conversion: those still go through Visits'
Google destination (section 10). Its README, and a tutorial with a Search launch and a Display launch
from a brief to results, are in [its repository](https://github.com/saltcorn/feldspar-google-ads).

**What happens to a brief.** It appears on the property under Settings → Visitors.

1. **Build a draft**: the application's coding agent makes the page in a copy of the project. The application
   needs a builder agent.
2. Read what the draft changes, then open the preview. Read first: a page's code runs on your server.
3. **Share preview** gives a link for somebody who has no account on the property. It ends after 7 days.
4. **Publish** or **Refuse**. Nothing is live before you publish, even if somebody builds the application.

When a page is live, its address is in `mk_briefs.live_url`, for your ads. With a last day and *Afterwards*
set, later visitors are sent to that path.

**Without approval.** A link can publish by itself in one directory of pages. This is off unless you name the
directory. Nobody will have read those pages, and their code runs on your server, so do this only for a
sender you trust fully.

**Small groups.** Fewer than 10 visitors are not shown apart; they are added together as `other`.

**Stages of a sale.** A business that sells over weeks records several conversions for one customer,
each with its own name: `lead` when a form is sent, `qualified` when a person has spoken to them, `won`
with the contract's value (one trigger each, section 5, with the stage as *Conversion*). Each row of
`mk_results` and `mk_test_results` has `by_conversion`, the conversions and revenue of each name, so you
can see which ads bring customers that are won, not only leads. `conversions` and `revenue` are the
total of every name. An older property leaves `by_conversion` empty.

**Asset groups.** To read results by a URL parameter, such as Performance Max's `assetgroup` (section
4), name it on the property's link under *URL parameters its totals may be broken down by* (at most five). The module then
fills `mk_param_results` too: the same totals, with `params` such as `{"assetgroup": "6512345678"}`.
Only the parameters the link names are ever reported. A wider breakdown makes smaller groups, so more of
them are merged into `other`.

**New options for an A/B test.** A brief can add options to a test already on a page instead of asking
for a page: set its *Kind* to `variant`, *Path* to the page, *A/B test* to the test's name (as in
`<Optimise name="hero">`), and *New options* to a list such as
`[{"name": "speed", "text": "Be done in no time!"}]`. The agent adds them and changes nothing else; the
options that were there keep their names, so results go on. A test that chooses by results shows every
option equally often again until each new one has 30 visitors whose result is known.

**At a time.** Set *Publish at* on a brief to ask for it to go live then. The person who approves it on
the property is offered that time, and a page that publishes itself waits for it. The brief's status is
then `scheduled`, and *Scheduled for* says when.

A property that runs an older Feldspar is not sent a variant brief or a time; the brief's *Problem* says
so, and nothing else changes.

## 14 — What cannot be measured

Without a pixel, some things are lost. Expect your numbers to be lower than a pixel's.

- **Ads seen but not clicked.** Nobody landed on your page, so there is nothing to record. This matters
  most for Google Display. Meta can recover some of it from the hashed email and phone.
- **Retargeting.** You cannot make audiences from your visits, to show ads to people who came before.
- **Click ids that Safari removes**, in private browsing and in links opened from Mail or Messages.
- **People who did not agree**, where you have to ask first. *Visits: conversions* shows the share.
- **Another device.** An ad clicked on a phone and an order made on a laptop are two visitors, unless the
  person signs in on both and the module has linked them (*Link visitor*, section 5).

## Things that trip people up

- **No page views.** Check that `v` is switched on for that application, and that you are not on
  `localhost`. Some ad blockers stop the script too.
- **The banner does not appear.** Switch on both `v` and `consent`. You may also have chosen already, or
  be somewhere that needs no banner.
- **Everybody is treated as `opt_in`, or has the wrong country.** The server cannot tell where visitors
  are. See section 2.
- **The shop's orders have no ad clicks.** Share visitor ids (section 2).
- **"This module may not reach datamanager.googleapis.com".** The module was installed before it could
  send to Google. Allow `datamanager.googleapis.com` and `oauth2.googleapis.com` on its card.
- **No conversion appears.** Check that the trigger ran: look at its log. A conversion's
  *Conversion* name must be letters, digits and `_ .:/-`. An empty name is refused.
- **A conversion with no visitor.** The order was written with no browser behind it and with no
  `visitor` field, and the user has never been seen with a visitor. Add the field.
- **A conversion with no clicks.** Under `opt_in` (the EU, the UK, Switzerland), a visitor who
  has not allowed advertising is recorded for reporting but is not attributed or sent.
