# Tutorial: Visits & conversions

> **In progress.** This tutorial grows with the module (TODO-web-analytics). Installing it,
> switching the page script on, tagging ads, connecting Google and reading the dashboards come with
> WA7.3. What is here now is **recording conversions**, the part an application's own tables and
> triggers do, and **sending them to Meta**.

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
- **A delivery already sent** is withdrawn on a platform that takes adjustments: Google receives
  a retraction for the order. Meta has no way to withdraw an event, so the action's answer lists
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

A delivery ends as one of:
- `sent`;
- `failed`, with the reason. Either the platform refused it, or it is past the platform's
  deadline: Meta refuses an event more than 7 days old, and Google refuses a click older than
  the conversion window, at most 90 days;
- `skipped`, with the reason. For example, a Google destination is skipped for a conversion
  with no Google click, and a conversion is skipped if the visitor has since refused advertising.

Once a conversion's deliveries are all final, its address, user agent, page and hashed identifiers
are cleared.

> The Google connection is being built (WA5). Until then, its deliveries wait, with "this module
> cannot send to google yet" as their last error, and fail at Google's deadline.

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

## Things that trip people up

- **No conversion appears.** Check that the trigger ran: look at its log. A conversion's
  *Conversion* name must be letters, digits and `_ .:/-`. An empty name is refused.
- **A conversion with no visitor.** The order was written with no browser behind it and with no
  `visitor` field, and the user has never been seen with a visitor. Add the field.
- **A conversion with no clicks.** Under `opt_in` (the EU, the UK, Switzerland), a visitor who
  has not allowed advertising is recorded for reporting but is not attributed or sent.
