# Tutorial: Visits & conversions

> **In progress.** This tutorial grows with the module (TODO-web-analytics). Installing it,
> switching the page script on, tagging ads and reading the dashboards come with
> WA7.3. What is here now is **recording conversions**, the part an application's own tables and
> triggers do, and **sending them to Meta and Google**.

A **conversion** is what an ad is paid to bring: an order, a lead, a sign-up, a booking, a
payment. The *Visits & conversions* module (`@feldspar/visits`) records each one once, attributes
it to the ad clicks and sources of the visitor who made it, and queues it for each ad platform
it is mapped to, as far as the visitor's consent allows. A service then delivers it.

Record conversions **on the server**, from the row that makes them. A page's
`track("purchase", …)` works too, but anything a browser sends can be blocked or forged. A row
your application writes cannot be.

## 1 — Any table: a `visitor` field and a trigger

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

A conversion with only a user, such as a renewal from a provider's webhook or a trial that
converts after 14 days, finds the visitor through the user. The module links a visitor to a user
whenever it sees both together: a Record conversion with both, or a trigger on something a
signed-in user does that runs **Link visitor** (`link_visitor`).

## 2 — Payments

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

## 3 — Refunds and cancellations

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

## 4 — What happens next: the outbox

Each conversion gets one row in **`vc_deliveries`** per destination its name is mapped to (in
`vc_mappings`), as long as the visitor's consent allows advertising. The **delivery** service
sends them:
- in batches, as many as each platform takes in one call (Meta 1000, Google 2000);
- with retries and an increasing wait after an error;
- waiting as long as a platform asks when it limits the rate.

A delivery is then one of:
- `sent`;
- `accepted`, for Google only: Google has it, and says later what became of it (section 6);
- `failed`, with the reason. Either the platform refused it, or it is past the platform's
  deadline: Meta refuses an event more than 7 days old, and Google refuses a click older than
  the conversion window, at most 90 days;
- `skipped`, with the reason. For example, a Google destination is skipped for a conversion
  with no Google click, and a conversion is skipped if the visitor has since refused advertising.

Once a conversion's deliveries are all final, its address, user agent, page and hashed identifiers
are cleared.

## 5 — Send conversions to Meta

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

## 6 — Send conversions to Google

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

## 7 — Read the reports

Open the application's page. With the visits script on, it links to **Traffic** and **Conversions**,
filtered to that application. With the Astro module installed there is also **A/B tests**. Remove the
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

## Things that trip people up

- **"This module may not reach datamanager.googleapis.com".** The module was installed before it could
  send to Google. Allow `datamanager.googleapis.com` and `oauth2.googleapis.com` on its card.

- **No conversion appears.** Check that the trigger ran: look at its log. A conversion's
  *Conversion* name must be letters, digits and `_ .:/-`. An empty name is refused.
- **A conversion with no visitor.** The order was written with no browser behind it and with no
  `visitor` field, and the user has never been seen with a visitor. Add the field.
- **A conversion with no clicks.** Under `opt_in` (the EU, the UK, Switzerland), a visitor who
  has not allowed advertising is recorded for reporting but is not attributed or sent.
