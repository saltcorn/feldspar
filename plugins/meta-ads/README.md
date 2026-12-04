# Meta ads (`@feldspar/meta-ads`)

A Feldspar module for an agency that runs Facebook and Instagram ads for its clients. It goes on the
agency's **marketing instance**, next to the Marketing module (`@feldspar/marketing`), which asks the
clients' sites (properties) for landing pages and collects their visits and sales.

It connects the clients' ad accounts through the agency's own Meta business; keeps their campaigns
and what each ad cost, by day, for longer than Meta does; keeps a library of pictures and films;
builds new campaigns as drafts that a person approves before anything can spend; puts each ad's
spend beside the visits and sales its landing page counted; watches the ads and raises alerts; and
gives each client's people a portal with their own results, where they can comment on a launch and
approve it.

**New to it?** Follow the [tutorial](TUTORIAL.md): one agency, one client, one property, and a
launch from a brief to its results. This README is the reference.

## Contents

1. [What it needs](#what-it-needs) and [Installing](#installing)
2. [Settings](#settings)
3. [Setting up Meta](#setting-up-meta): the business, partner access, the app, the system user, Advanced Access
4. [How the work goes](#how-the-work-goes)
5. [The agency's screen](#the-agencys-screen)
6. [Clients and connections](#clients-and-connections)
7. [The mirror](#the-mirror) and [the performance history](#the-performance-history)
8. [The media library](#the-media-library)
9. [Launches](#launches), and [approving, publishing and changes](#approving-publishing-and-changes)
10. [Results next to spend](#results-next-to-spend)
11. [Guidance: rules and alerts](#guidance-rules-and-alerts)
12. [Agents](#agents)
13. [The client's people and the portal](#the-clients-people-and-the-portal)
14. [Rate limits](#rate-limits)
15. [The Graph API version](#the-graph-api-version) and [the Graph API client](#the-graph-api-client)
16. [Development](#development)

## What it needs

- **Feldspar 0.1.8 or later.** Its module file reads take `{ offset, length }`, so a film is read a
  part at a time, and its formulas take a relation anchored at the row a key leads to
  (`clientⱵma_client_usersↃclient`), which the read rules for the client's people use. An older
  Feldspar refuses those rules, and with them the whole of the module's table changes; the card
  says why.
- **The Marketing module**, for the landing pages (briefs) and the visits and sales (results). Without
  it the module still mirrors, launches and reports spend, but an ad cannot take its landing page
  from a brief and Visits' columns are empty.
- **The agency's own Meta business and app** (below). The module brings no app of its own.

It imports nothing from Feldspar's own code: it uses only the module API (declared tables, services,
file stores, `reads`, actions, agent skills, an admin screen, routes, `csp` suggestions and
`apps: build`).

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
4. Do the steps of [Setting up Meta](#setting-up-meta), then open **Meta ads** from the module's card.

## Settings

| setting | default | what it is |
|---|---|---|
| Meta app id | — | the agency's own Meta app (developers.facebook.com), with business verification done |
| Meta app secret | — | kept secret: never shown again, never logged. Signs every call |
| Sign calls with appsecret_proof | on | leave it on, and turn on *Require App Secret* in the app's advanced settings |
| Graph API version | `v27.0` | the version every call uses; change it only when this README says a newer one is supported |
| History to read for a new ad account (months) | `37` | how far back an account's results are read once, when it is given a client; 37 is as far back as Meta keeps them, and 0 reads only the last four weeks |
| Marketing results table | `mk_results` | visits, conversions and revenue by day and ad, read only |
| Marketing briefs table | `mk_briefs` | the landing pages asked for, read only |
| Marketing properties table | `mk_properties` | the instances the landing pages are on, read only |
| Trigger that emails alerts | — | the name of a trigger the module runs to email new alerts and the weekly summaries (see *Guidance*); empty sends nothing |
| Send alerts to | — | the agency's addresses, with commas between, given to that trigger as `payload.to` |
| Graph API address | `https://graph.facebook.com` | for tests only |
| Graph API address for film uploads | `https://graph-video.facebook.com` | for tests only |

The two addresses take `https://` hosts, or `http://` to this machine (a test's fake Graph server);
anything else is refused.

The agency brings its own Meta app; its access tokens are connections (below).

## Setting up Meta

The module works through the agency's own Meta business and app. Once, before the first connection:

1. **A business.** The agency's Business portfolio (business.facebook.com), with **business
   verification** done (Business settings → Security centre).
2. **Partner access to each client.** In the *client's* business, the client adds the agency's
   business as a partner (Business settings → Partners → Add → "Give a partner access to your
   assets") and shares its ad accounts, Facebook pages, Instagram accounts and datasets with it.
   The ad account role must be one that may manage campaigns (not only view performance) for the
   module to publish later. Assets the agency's business owns itself need no partner step.
3. **An app.** A *Business* type app in developers.facebook.com, owned by the agency's business,
   with the *Marketing API* product. Its app id and secret go in this module's settings. Turn on
   *Require App Secret* in its advanced settings.
4. **A system user.** Business settings → Users → System users → Add, an *admin* system user. Assign
   it the ad accounts (with *Manage campaigns*), pages and datasets, including the clients' shared
   ones, and the app. Generate its token for the app with the permissions `ads_management`,
   `ads_read`, `business_management`, `pages_read_engagement` and `pages_show_list`, and choose
   "never" for when it ends.
5. **Advanced Access.** An app has Standard Access to start with, which is enough for the
   business's own accounts at low volume. Managing accounts the app's business does not own, at an
   agency's volume, needs **Advanced Access** for the five permissions above, asked for in App Review
   (developers.facebook.com → the app → App Review → Permissions and features). Meta asks what the
   app does with each and wants business verification first.

### Which token

- **A system user token** (step 4) is the one to use. It belongs to the business, not to a person; it
  does not end; and it keeps working when a member of staff leaves. The module still watches when
  its *data access* ends, as Meta reports it.
- **A person's token** (a user token, from the Graph API Explorer or a login) also works, for trying
  things out. A short-lived one is exchanged for a long-lived one (60 days) as soon as it is added, and
  again in its last ten days. Meta may refuse to extend it further, and its data access ends after 90
  days unless the person signs in to the app again; the module raises an alert a week (data access:
  two weeks) before either ends.

A page token or an app token is refused.

## How the work goes

Five services do the work in the background; people decide. A client's ads go through these steps,
most of them on the agency's screen, **Meta ads**, opened from the module's card:

1. **Connect.** A connection (a system user's token) is added once; the service **health** lists the
   ad accounts, pages, Instagram accounts and datasets it reaches, and checks the token daily. Each
   is given its client ([Clients and connections](#clients-and-connections)).
2. **Mirror.** From then on the service **sync** keeps the client's campaigns, ad sets, ads and
   creatives in tables, and what each ad cost and did by day, back as far as Meta keeps it
   ([The mirror](#the-mirror), [the performance history](#the-performance-history)).
3. **Media.** Pictures and films go into the library, where the service **media** checks them against
   Meta's specifications and uploads them to an ad account when an ad needs them
   ([The media library](#the-media-library)).
4. **Draft.** A launch (a campaign with its ad sets and ads) is written as a draft, by a person in the
   launch builder or by an agent. Its ads land on a page the Marketing module asked a property for
   (a brief). The service **launches** checks it against the client's limits as it changes, and with
   Meta when asked, which creates nothing ([Launches](#launches)).
5. **Approve.** An admin, or the client's person in the portal when the client wants that, approves
   it. A change afterwards sends it back to draft.
6. **Publish, paused.** The service **launches** makes it at Meta, every object paused, so nothing
   spends yet.
7. **Turn on.** An admin turns it on, now or at a time, after the client's limits are checked again.
   Pausing, resuming, budgets and ends are changed the same way, and every write to Meta is in the
   change log ([Approving, publishing and changes](#approving-publishing-and-changes)).
8. **Watch.** The service **guidance** runs rules over what runs and raises alerts, emailed to the
   agency with a weekly summary per client. Rules suggest; they never act
   ([Guidance](#guidance-rules-and-alerts)).
9. **Report.** Each ad's spend is put beside the visits, conversions and revenue its landing page
   counted, by day, week and month ([Results next to spend](#results-next-to-spend)), which the
   client's people see in their portal ([The client's people and the portal](#the-clients-people-and-the-portal)).

Nothing spends money without a person: everything is made at Meta paused, approving and turning on
are separate steps, each by a named person, and a budget above the client's limits is refused before
Meta is called.

## The agency's screen

The module's card opens **Meta ads** (`#/m/meta-ads/agency` in the admin), a screen of six tabs.
It is a script the admin imports (`screen.js`, served by the route `/screen.js`), and every change
it makes goes through the module's routes (`screens.js`) as the signed-in admin: only an admin is
answered. Nothing on it calls Meta itself: what follows is the services' work, as for a change made
in Data → Tables, where every table of the module can also be changed by hand.

- **Clients**: each client's limits, and whether its people approve in the portal; what the
  connections found with no client yet, each given its client from a list; the connections, with
  *Look again*. A connection is added, with its token, in Data → Tables → `ma_connections`: the
  token is kept secret and never shown on the screen. A client's page has its people (below) and
  its ad accounts, pages, Instagram accounts and datasets.
- **Media**: the library, by client, with upload. A file goes to the admin's own upload route, in
  the folder `media` of the store `meta-ads-media`, and then becomes a row the media service checks.
  A file an ad uses is not removed.
- **Launches**: the launch builder, a launch's campaign, ad sets and ads as forms, with its
  problems, Meta's objections, the audience estimates and a link to each preview (Meta's previews
  are frames of www.facebook.com, which the admin's page does not frame). *Check with Meta*,
  *Approve* (as you) and *Turn on* (now, or at a time) are buttons. A search for Meta's interests and
  locations answers what to copy into an ad set. An approved launch can be changed (it goes back to
  draft); once at Meta, its campaign is changed by Meta id (the actions), and its ad sets and ads
  are changed and added, and what Meta has is paused there rather than removed. The client's
  comments and approvals are listed, with a box for the agency's own comment.
- **Alerts**, with *Dismiss*, and **Changes at Meta**, the change log, newest first.
- **Client portal**: writing the portal into an application, and building it (below).

## Clients and connections

Five tables, the admins' only. Clients, their limits and their people are made on the screen's
**Clients** tab; a connection, with its token, is added in Data → Tables → `ma_connections` (the
screen never shows a token):

| table | what a row is |
|---|---|
| `ma_clients` | a client of the agency: name, contact, the currency of its limits, a monthly spend limit, a daily budget limit and a target cost per result (all in cents), notes |
| `ma_connections` | one Meta access token (kept secret), and what Meta says about it: whose it is (*system user* or *user*), its permissions, when it and its data access end, when it was last checked and listed, and its problem |
| `ma_accounts` | an ad account a connection reaches: its id, name, client, connection, currency, time zone, status and why it is disabled, its spend cap and amount spent (cents), its business |
| `ma_assets` | a Facebook page, Instagram account or dataset a connection reaches: kind, id, name, client, connection, and for a page whether the token may read its posts (boosting one needs that) |
| `ma_alerts` | what needs a person's attention: its kind, what it is about, what was seen, when; it ends by itself when the problem goes, and can be dismissed |

**Adding a connection.** Add a row to `ma_connections` with a name and the token. Within seconds the
service **health** checks the token and lists what it reaches:

- the ad accounts of the token's user (`/me/adaccounts`) and of each business it is in, owned and
  client (`owned_ad_accounts`, `client_ad_accounts`);
- the pages the token's user may act for (`/me/accounts`) and the business's owned and client pages,
  with the Instagram account linked to each page;
- for each ad account, its datasets (`adspixels`, the ones its ad sets may optimise for) and its
  Instagram accounts.

Each becomes a row **without a client**, listed on the Clients tab under *Found without a client*.
Give each one its client; the module leaves an account with no client alone. Discovery never changes a client once given. A page reads its posts when the
token's user acts for it and the token has `pages_read_engagement`.

**Every day after that**, and at once when its token is changed or *Look again* is ticked, the
service checks each enabled connection again and writes what it finds on the row it concerns, as
`problem`, with an alert:

| alert kind | when |
|---|---|
| `token_invalid` | Meta no longer accepts the token (it ended, was revoked, or is for another app); nothing more is asked of Meta with it |
| `token_scopes` | the token lacks one of the five permissions; without `ads_management` it can read but not publish |
| `token_ending`, `data_access_ending` | the token ends within a week, or its data access within two weeks |
| `lists_refused` | Meta would not give one of the lists (a missing permission, a business that removed access) |
| `account_status` | an ad account is not active: disabled (with Meta's reason), or unsettled or in its grace period, which means a payment failed |
| `unreachable` | an account, page, Instagram account or dataset the connection reached before and no longer does |

Something counts as no longer reached only when every list it could have been in was read: a list
Meta refused leaves its rows as they were. A row another connection still reaches keeps that
connection. An alert is raised once while it is open and ends by itself (`resolved_at`) when the
problem goes. A dismissed alert stays dismissed while the problem lasts; if the problem comes back
after it ended, it is raised again. Meta being unreachable or
asking to wait is not a problem of the token: the connection says *could not check it* and is tried
again after a quarter of an hour.

## The mirror

The service **sync** keeps what Meta has in each ad account **with a client** (and reached by an
enabled connection) in five tables, for reports, rules and the portal to read without asking Meta.
They are written by the service: change a campaign at Meta (through a launch or the actions), not here.

| table | what a row is |
|---|---|
| `ma_campaigns` | a campaign: objective, buying type, bid strategy, daily or lifetime budget and spend cap (cents, with the account's currency), special ad categories, start and stop |
| `ma_adsets` | an ad set, under its campaign: optimisation goal, billing event, bid strategy and bid, budget, the dataset and event a sales or leads ad set optimises for, its destination, Meta's learning stage, start and end |
| `ma_ads` | an ad, under its ad set and campaign, with its creative; Meta's review (`review_feedback`), and `refused_because`, which says in words why Meta refused it, everywhere or on some placements; and what Meta says stops its delivery (`issues`) |
| `ma_creatives` | what an ad shows: its kind of media (image, video, mixed), whether it is a carousel, its headline and primary text (and all of them, for a creative that gives Meta several), landing address, URL tags, call to action, page, Instagram account, and the post it boosts |
| `ma_creative_media` | each picture or film of a creative, in the order shown, as the ad account knows it (image hash, video id), with the placements it is for |

Every row has Meta's id, its ad account, its name and status (`status`, what was set, and
`effective_status`, what Meta does with it, which a paused parent or a review also decides), the
plain fields above, the whole object as Meta gave it (`data`), Meta's `updated_time`, and whether
Meta still has it (`at_meta`).

**How it reads.** The first read of an account, and then one a day, is **whole**: every campaign,
ad set and ad, in every status, archived and deleted included. Every quarter of an hour in between,
it reads the **changes**: what Meta's `updated_time` says changed since the last read (from five
minutes before it, for the clocks). Two kinds of change do not move `updated_time`, so they are read
as well: a campaign or ad set whose effective status changed has its ad sets and ads read again
(pausing a campaign pauses them), and ads still in review are read again by id until Meta decides.

**What is gone.** A deleted object that Meta still lists keeps its row with the status `DELETED`.
One the daily whole read no longer lists is marked `at_meta` off, with the time (`gone_at`); rows
are never deleted, so the history of its spend still has it. If it comes back, so does it.

**Creatives** are read when an ad first names them, fifty to a call. Meta does not change a creative
once it is made (a changed ad gets a new one), so each is read once. Their media is found as the v1
module found it: on the creative, in its carousel cards, among a flexible creative's assets with
their placements, or, for an ad that boosts a page post, on the post (read with a token for the
page, which needs `pages_read_engagement`; what could not be read is in `media_error`). The media
library (below) links these rows to its own files by image hash and video id.

**Taking turns.** A read is done in turns of up to 20 pages of 100; after one, every other account
that is due has its turn, so a large account does not hold up the others. A read stopped part way —
by Meta's rate limit, by Meta not answering, by the service stopping — keeps what it wrote, says so
on the account (`mirror_problem`), and goes on from the page it stopped at once Meta's wait is over
(after a restart of the service, from the start; reading a page twice changes nothing). Each
account shows when it was last mirrored (`mirrored_at`) and last read whole (`mirror_full_at`). A
token Meta refuses stops the read and is left to the health service; the account is tried again in
a quarter of an hour.

An account given a client is read within seconds. Whether Meta returns archived and deleted
objects in the edges when asked for every status, as its documentation says, is a hand check
against a real account, not a test.

## The performance history

The same service, **sync**, keeps what each ad of a mirrored account cost and did, for longer than
Meta keeps it (37 months), in two tables:

| table | what a row is |
|---|---|
| `ma_insights` | one ad on one day: spend, impressions, people reached, frequency, clicks (all and link clicks), CTR, CPM; the ad set's **results** and **cost per result**; purchases, leads, registrations, adds to cart and checkouts started, each with its value; 3-second plays, plays to 50% and to 100%, and ThruPlays; and every action Meta counted (`actions`, `action_values`) |
| `ma_insights_breakdowns` | one ad in one week (from Monday), for one group: by age and gender, by placement (platform and position) or by device; the same figures |

Each row has its ad account, campaign, ad set and ad (as references to the mirror, and as Meta's
ids, which are always there even when the mirror does not have the ad yet), the account's time zone
and its currency.

**Days are the ad account's.** Meta counts by day in the account's time zone, and so does the
history, so its totals match Ads Manager; the Marketing module's results count by UTC day. Compare
the two over a week or more, where the hours between them do not matter, and give a new ad account
the time zone UTC where you can.

**Money** is as Meta gives it: spend and values in the currency's major unit (`12.34`), each row
with its account's currency. Never add up rows of different currencies.

**Results** are counted as Ads Manager counts them for the ad set's optimisation goal (`result_type`
says what was counted): for a sales or leads ad set, the conversion it optimises for on its dataset
(a purchase, a lead, a custom conversion); otherwise link clicks, landing page views, reach (cost per
1,000 people), impressions (per 1,000), ThruPlays, post engagement, page likes, conversations or app
installs. One purchase is reported by Meta under several names (`omni_purchase`, `purchase`,
`offsite_conversion.fb_pixel_purchase`); it is counted once. A goal with no plain count (ad recall
lift) has no results, and `actions` has what Meta counted. Every read uses each ad set's own
attribution setting (`use_unified_attribution_setting`), as Ads Manager does.

**How it reads**, per account, once its mirror has had its first whole read:

- **yesterday and today, every hour**, by day in the account's time zone;
- **the last 28 days again, daily**, because Meta revises its figures for days within its
  attribution window, together with the breakdowns of the weeks from the Monday before them;
- **the history, once**: when an account is given a client, its results are read back as far as the
  setting says (37 months), four weeks at a time, Monday to Sunday, with the breakdowns. The oldest
  week may start on another day, where Meta's 37 months end. How far it has got is on the account
  (`insights_backfilled_to`), so after a restart it goes on from the four weeks it was reading.

The 28 days and the history are read through Meta's asynchronous report runs, which Meta works on
while the service reads other accounts; a report Meta fails is asked for again, up to three times.

**A day read again replaces its row**, and a day Meta no longer reports (revised to nothing) is
removed. Deleted and archived ads are asked for too (Meta's insights leave them out unless asked), so
their history stays. A day outside what was read is never touched.

Each account shows when its yesterday and today were last read (`insights_recent_at`), when the 28
days were (`insights_window_at`), how far back the history goes (`insights_backfilled_to`), and why
the last read stopped (`insights_problem`). Meta's rate limit, or Meta not answering, holds the read
until Meta's time is up; a refused token, or something else, stops it, and it starts again a quarter
of an hour later.

Whether Meta's insights give deleted ads' history with the filter on `ad.effective_status`, and
whether its totals match Ads Manager's for each goal, is a hand check against a real account, not a
test.

## The media library

Pictures and films for ads are kept in the file store **`meta-ads-media`**, under `media/` (and
Meta's stills of films under `thumbnails/`). Installing the module makes that store on the data
directory if there is none; to keep the files elsewhere (S3, another disk), make a store of that name
before installing, or change the one made afterwards.

| table | what a row is |
|---|---|
| `ma_media` | a picture or film: its file, the client it is for (empty for the agency's own, usable for any client), and what the service found: kind, format, width and height as shown, its shape (`ratio`), a film's length, its size, a picture's MD5 (`md5`), the checks against Meta's specifications (`checks`), the placements it fits (`fits`), and why it cannot be used at all (`problem`) |
| `ma_media_uploads` | a file at one ad account: `wanted`, `uploading`, `processing`, `ready` or `failed`, with the image hash or video id the account knows it by, a film's progress, the stills Meta made, and what went wrong |
| `ma_media_imports` | a request to bring files into the library: an ad account's, or a brief's images |
| `ma_changes` | every write to Meta (so far, the uploads), written before it is sent and completed after |

**Adding a file.** *Upload* on the screen's **Media** tab, for a client or for every client (or add
a row to `ma_media` with a name, a client and the file). The service **media** reads it within seconds and writes what it is. A
picture is read whole; a film is read a part at a time (the headers of its boxes, then its movie
box, wherever the camera put it), so a film larger than the worker's memory can be checked and sent.
A portrait photo or film stored on its side (EXIF orientation, a film's turned track) is measured
as it is shown. A new file in a row is checked again, and the ad accounts it was uploaded to get the
new one.

**The checks**, as Meta's Ads Guide gives its specifications (in `checks.js`; check them against
the guide when Meta changes it, which this module cannot do for you):

| | pictures | films |
|---|---|---|
| format | JPEG, PNG | MP4, MOV |
| size | up to 30 MB, at least 600 × 600 | up to 4 GB, at least 120 × 120 |
| length | | 1 second to 241 minutes |

and per placement, the shapes Meta asks for, with 3% to spare: **feeds** from 4:5 to 1.91:1;
**stories** 9:16 (films up to 60 seconds); **reels** 9:16 (films up to 15 minutes); **Facebook's
right column** 1:1 or 1.91:1, pictures only; **search results** 1:1 or 1.91:1. Stories and reels
also want at least 500 pixels across. A file that fails the overall checks says why in `problem`
and is never uploaded. When a file is chosen for an ad (in the launch builder), one that fits
none of the ad's placements is refused there, and one that fits some is a warning naming the others
(Advantage+ placements are all of them).

**Uploading.** Add a row to `ma_media_uploads` with the file and the ad account (checking or publishing a
launch does this itself). The file must have passed its checks and be the account's client's, or
the agency's own. A **picture** goes to `/act_<id>/adimages` and is ready at once with its hash. A
**film** goes by Meta's chunked upload to `/act_<id>/advideos` on `graph-video.facebook.com`: a
session is started, the parts Meta asks for are sent (sixteen a pass, so other uploads go on), and
the session is finished. Where it has got to is kept on the row, so a restart goes on from there. A
part that fails is sent again, up to three times, from where Meta says to go on when it says so; if
Meta does not answer, the upload waits a quarter of an hour and goes on in the same session; if Meta
refuses, it starts again with a new session, up to five times. A picture Meta refuses is failed at
once (sending the same bytes again would not help).

Then Meta **processes** the film. The service asks every minute until it is `ready` (its stills are
kept, and the one Meta prefers is downloaded as the file's thumbnail) or Meta gives up (the upload
is `failed` with Meta's reason, and an alert `media_failed` is raised). After a day it stops asking.

The upload of a picture and the start and finish of a film's session are **changes** in
`ma_changes` (method, path, ad account, what it was for, the request without tokens and with a
picture's bytes kept only as their length, Meta's answer, and the id it made). A change left at
`sending`, or `unknown` (no answer came), may or may not have been made. The parts of a film are
bytes for a session already logged, and are not logged one by one.

**Bringing files in.** Add a row to `ma_media_imports`:

- with an **ad account**: its pictures and films at Meta (`adimages`, `advideos`), and the pictures
  and films of its ads in the mirror that the account's library did not list (a boosted post's
  picture, a film of the page). Each is downloaded once, into the library, for the account's client,
  and recorded as `ready` at that account with its hash or id, so nothing is uploaded again. A
  picture or film the account already has an upload row for is not downloaded; a picture with the
  same bytes as one of the client's is not kept twice.
- with a **brief** (its id in the Marketing module's briefs) and a client: the brief's images.

Downloads are from Meta's CDN only (`*.fbcdn.net`, over https) and never carry the token. The row
says how many it found and added, and what could not be brought in.

**Linked to the mirror.** Each of the mirror's creative media (`ma_creative_media`) points at the
library's file (`media`) when the ad account knows that file by the same image hash or video id:
when the mirror reads the creative, when an upload becomes ready, and when an import brings it in.

## Launches

A **launch** is a new campaign with its ad sets and ads, made as a draft in the module's tables: on
the screen's **Launches** tab (the launch builder), by an agent's *draft* skill, or in Data → Tables. Nothing of it is sent to Meta to run until an admin
approves it and it is published, paused, and then turned on (see Approving, publishing and changes).

| table | what a row is |
|---|---|
| `ma_launches` | the campaign: name, client, one of the client's ad accounts, Meta's objective (`OUTCOME_AWARENESS`, `OUTCOME_TRAFFIC`, `OUTCOME_ENGAGEMENT`, `OUTCOME_LEADS`, `OUTCOME_SALES`; `OUTCOME_APP_PROMOTION` is refused, since a launch's ads send people to a landing page), special ad categories, where the budget is (`campaign` or `adset`), the campaign's budget and bid strategy when it is there, the schedule, its status (`draft`, then `approved`, `publishing`, `published`, `failed`, `live`, `ended`), why it is held, its problems, and Meta's check |
| `ma_launch_adsets` | an ad set: locations (Meta's `geo_locations`), ages, genders, interests, Advantage+ audience (on by default), placements (none for Advantage+ placements; or some of `feed`, `stories`, `reels`, `right_column`, `search`), the optimisation goal (the objective's usual one when empty), the dataset and event of a sales or leads ad set, its budget and bid strategy when the budget is on the ad sets, and Meta's estimate of its audience |
| `ma_launch_ads` | an ad: pictures (up to ten) or one film from the media library, up to five primary texts, headlines and descriptions for Meta to combine, the call to action (`LEARN_MORE` when empty), the client's page and Instagram account, a brief, the landing address and URL tags, and Meta's previews |
| `ma_targeting_searches` | a search of Meta's interests or locations by name |
| `ma_requests` | a change to what runs that an admin asked an agent for (see *Agents*) |

Budgets and bids are in the ad account's currency's minor unit (cents), as everywhere in the module.

**Where an ad sends people.** Choose a brief of the Marketing module (its id, in `brief`): once the
brief is `published` on its property, its live address becomes the ad's landing address. Until then
the launch is **held** at draft (`held_because` says why), which is not an error, only waiting: the
service looks again every five minutes. A brief that is retired or refused is an error. An ad
without a brief takes the address written in `landing_url`, which must be `https://`.

Every ad carries the **URL tags** Visits counts ads by (`docs/tutorial-visits.md` §4):

```
utm_source=facebook&utm_medium=paid&utm_campaign={{campaign.name}}&utm_id={{campaign.id}}&utm_term={{adset.id}}&utm_content={{ad.id}}
```

They cannot be removed: the service writes them back on the row, and what is sent to Meta always
has them, whatever the row says. A landing address with `utm_` parameters of its own is an error.

**The module's checks**, made by the service **launches** whenever a launch, one of its ad sets or
one of its ads changes, are written to the launch's `problems`: a list of errors and warnings, each
naming the table, row and field it is about. An error stops the launch being approved. Checked:

- **The client's limits**, in the client's currency: no daily budget (the campaign's, or an ad
  set's) over the client's daily budget limit, and no lifetime budget that comes to more a day over
  its schedule; and for each calendar month the launch runs in, the most it could spend (its daily
  budgets for each day of the month it may run, a day begun counted whole, and the whole of its
  lifetime budgets, which Meta may spend in any month) with, for this month, what the client's ad
  accounts in that currency have already spent (from the performance history), not over the
  client's monthly spend limit. A launch with no end is checked for the month it starts and the next,
  whole, month. Other running campaigns are not counted here; pacing over all of them is the
  guidance service's `pacing` alert.
- **The currency**: an ad account spending in another currency than the client's limits cannot be
  launched from, since the limits could not be applied.
- **The schedule**: no start or end in the past, an end after the start, and an end for a lifetime
  budget. No start means it starts when it is turned on.
- **Sales and leads**: each ad set names the client's dataset (the one Visits sends conversions to)
  and the event it optimises for. No pixel is used.
- The rest: the account is the client's, reached and active; one budget, on the campaign or on each
  ad set; a cap strategy has its cap; locations; ages from 18 to 65; a special ad category's ad set
  shown to every age and gender; the goal is one the objective takes; every ad set has an ad; each
  ad's pictures or film are the client's (or the agency's own) and fit its ad set's placements
  (`fitFor`, from the media library: one that fits none is an error, one that misses some a
  warning); a primary text and a headline, at most five of each; texts long enough to be cut off
  (a warning); the page and Instagram account are the client's.

**Check with Meta.** Tick `check_requested` on a launch. With no errors from the module's checks,
the service first asks for the launch's pictures and films at the ad account (rows of
`ma_media_uploads`, which the media service uploads; an upload spends nothing) and waits until they
are there. Then:

- the campaign, and each ad's creative, are sent with `execution_options=["validate_only"]`: Meta
  checks them and creates nothing, and nothing is written to the change log;
- each ad set's targeting, goal and dataset event go to `/act_<id>/delivery_estimate`, which refuses
  what Meta would refuse in the ad set and estimates how many people it could reach
  (`audience_low`, `audience_high`). An ad set or ad cannot itself be sent with `validate_only`
  before its campaign exists, because Meta checks the parent's id; that check is publishing's;
- each ad Meta did not object to gets a preview in each of its ad set's placements, Facebook's and,
  when the ad names an Instagram account, Instagram's (`/generatepreviews`, kept in `previews`).

What Meta objected to is written to the row it concerns (`meta_problems`: Meta's message for a
person, its title, codes and the fields it blames), and the launch's `check_result` sums it up. Meta's
rate limit makes the check wait and go on later.

**Targeting.** Add a row to `ma_targeting_searches` with the kind (`interest` or `location`) and what
to look for; the service writes what Meta has within seconds, each result ready to copy: an
interest as `{"id", "name"}` into an ad set's `interests`, a location's `geo` into its `locations`.
Name an ad account to search with its connection, or leave it empty for any.

What publishing will send is built by the same functions the check uses (`campaignParams`,
`adsetParams`, `creativeParams` in `launches.js`), and every one of them makes its object `PAUSED`.
One picture or film with one text of each kind is a plain link ad; more is an asset feed for Meta to
combine (`optimization_type: DEGREES_OF_FREEDOM`).

## Approving, publishing and changes

Three steps take a launch from draft to running, and the first and last are a person's, as
themselves. On the screen, *Approve* and *Turn on* are buttons of the launch builder (and a client's
person may approve in the portal, below); publishing between them is the service's. Approving,
turning on and each change to what runs are also **actions**, for a trigger an admin runs or an
application's own rules, with `{ "launch": <id> }` or on the launch's row:

| action | what it does |
|---|---|
| `meta_ads_approve` (Approve launch) | Approves a launch as the signed-in admin. The module's checks run again: an error, or a brief whose landing page is not published, refuses it. The launch becomes `approved`, and the admin and a fingerprint of what they approved are kept (`approved_by`, `approved_by_email`, `approved_version`). **A change to the launch, its ad sets or ads afterwards sends it back to draft**, to be approved again. |
| `meta_ads_turn_on` (Turn on launch) | Turns a published launch on, as the signed-in admin, now or at a time (`{ "launch", "at" }`). |
| `meta_ads_pause`, `meta_ads_resume` | Pause or resume a campaign, ad set or ad, by its Meta id (`{ "meta_id" }`). |
| `meta_ads_set_budget` | A campaign's or ad set's daily or lifetime budget, in cents (`{ "meta_id", "daily_budget" }`). A change of more than 20% answers a warning: Meta's learning starts again. A daily budget does not become a lifetime one, or the other way. |
| `meta_ads_set_end` | When an ad set stops, or each ad set of a campaign (`{ "meta_id", "end_time" }`). |

Approving and turning on refuse anyone who is not an admin, and a trigger with no signed-in user
(a schedule). The other four are also for triggers of an application's own rules: they run as the
trigger runs, and the change log names the user, or the trigger.

**Publishing**, by the service **launches**, follows the approval within seconds: the launch's
pictures and films at the ad account first (the media service uploads them), then the campaign, the
ad sets, and each ad's creative and ad, in that order, **all `PAUSED`**. The launch is `publishing`,
then `published`. Each Meta id is written on its row (`meta_id`, and an ad's `creative_meta_id`) as
soon as Meta answers, so a publish that stops part way goes on from there:

- Meta asks to wait (its rate limit), or no answer comes: the service tries again five minutes later.
  A write whose answer never came may have been made: the change log says `unknown`, and before
  making that campaign, ad set or ad again, the service asks its parent for one of that name made
  since. A creative is made again (a creative alone runs nothing).
- Meta refuses something: the launch has `failed`, Meta's objection is on the row it concerns
  (`meta_problems`), the approval is taken back, and an alert is raised. Fix it and approve again;
  what is at Meta already is not made again.

**Turning on** checks the client's limits again (what has been spent may have grown since the
approval), then sets the ads, the ad sets and last the campaign `ACTIVE`, each a change in the log.
The launch is `live`, and `ended` once its end has passed.

**A launch at Meta** can still change. New ad sets and ads, and an ad whose text, media, page or
landing address changed, are listed as a warning on the launch until an admin approves them; they are
then made paused. A changed ad becomes a new ad (Meta does not change a creative), and the old one
is paused; in a live launch the new ad is turned on in the old one's place. New ad sets and ads of a
live launch wait to be resumed. A change to an ad set's targeting or goal once it is at Meta is not
sent (a warning says so): change its budget and end with the actions, or make a new ad set.
A new ad set is checked against the client's daily limit, and against the monthly limit with what
has been spent.

**What runs** is checked against the client's limits before anything that could spend more: resuming
(the budget it spends from: its ad set's or campaign's), a new budget, and a new end (a lifetime
budget then has fewer days). The limits are the same as a launch's: the daily budget limit for one
campaign or ad set, and the most these budgets could spend in each month with what the client's
accounts have spent this month. An object is found by its Meta id in the mirror, or in a launch for
one the mirror has not read yet; the mirror's row and the launch's are changed with it.

**Ads Meta refuses.** Every five minutes the service reads Meta's review of each published launch's
ads from the mirror (`ma_ads`, read by the sync service): a refused ad's reason is written on its row
(`review_status`, `refused_because`) and the launch's `refused`, and raised as an alert
(`ad_refused`), which ends by itself when the ad is no longer refused.

**The change log** (`ma_changes`) has every write: what it is about (`launch 3 ad set 5`, or a Meta
id), who it was for (the admin who approved or turned on, a user, a trigger), the request without
the token, what the object was before and is after for a change to one that exists, Meta's answer,
and when.

## Results next to spend

The service **sync** also puts what each ad cost beside what its visitors did on the landing pages,
as the clients' sites counted them (Visits, through the Marketing module's `mk_results`), in tables
with plain columns, so a dataset of the Analytics UI, and the client portal, reads them without
a join:

| table | what a row is |
|---|---|
| `ma_daily` | one ad on one day: its client, ad account, campaign and ad set (ids and names); spend, impressions and clicks; Meta's own count of conversions (purchases, leads and registrations) and their value; and Visits' visits, visitors, conversions and revenue |
| `ma_periods` | one client, campaign, ad set or ad (`level`) in one week (from Monday) or calendar month (`period`), in one currency: the same added up, with the **cost per conversion** and the **return on ad spend** by Visits' count (`cost_per_conversion`, `roas`) and by Meta's (`meta_cost_per_conversion`, `meta_roas`), side by side |
| `ma_landing_pages` | one ad Meta still has (not archived or deleted): the address it sends people to, the brief that page is of, the property and application, and the brief's status there |

**The join** is on the ad id and the day. Visits knows the ad from the URL tags every creative the
module makes has (`utm_content={{ad.id}}`), so only its rows of the platform `meta` with an ad id are
used. Visits merges a group of fewer visitors than the link's smallest group into "other", which
names no ad: those visits are in neither count here. An ad Visits names that the mirror does not
have (made outside the connected accounts, or before the mirror) gets a row of its own, with no
spend and `in_mirror` off; once the mirror has it, its days are built again within the hour.

**Days.** Meta's day is the ad account's; Visits' is UTC. A day's row puts the two side by side as
each counts it, so a single day can be off by the hours between them: compare over weeks and months
(`ma_periods`), where it does not matter.

**Currencies.** A row is in its ad account's currency. Revenue in another currency (a shop selling
in two) is in `revenue_other`, by currency, and never added to `revenue`; the return on ad spend is
of revenue in the spend's currency only. `ma_periods` has a row per currency, so a client with ad
accounts in two currencies has two.

**Why Visits' count and Meta's differ.** They count different things, and neither is wrong:

- **Consent.** Visits counts every visit, but a conversion by a visitor who has not allowed
  advertising is not linked to an ad, and is not sent to Meta either (`docs/tutorial-visits.md` §3).
  Meta adds conversions it models for what it cannot see; Visits does not. A visitor counted
  without a cookie is someone new each day, so their conversion on a later day is not linked to the
  ad's visit.
- **Attribution windows.** Meta counts a conversion for an ad if it came within the ad set's
  attribution window (by default 7 days after a click and 1 day after a view), on the day of the
  click or view. Visits counts a conversion on the day of the visit it came from, for the ad of that
  visit (the last ad click).
- **View-through.** Meta counts conversions of people who saw an ad and did not click it; Visits
  only sees people who came to the page.
- **Several ads.** A person who clicked two ads is counted by Meta for each that it attributes the
  conversion to; Visits counts the conversion once, for the last one.
- **What a conversion is.** Meta's count here is purchases, leads and registrations; Visits' is each
  goal the site counts as a conversion.

Expect Meta's count to be the higher. The cost per conversion that matters for the client's target
(`target_cost_per_result`) is the one the agency and client agree on; both are kept.

**Landing pages.** Each ad's brief is found through the launch that made it, else the ad ids on the
brief (`mk_briefs.ads`), else the brief's live address being the ad's. An ad that runs to a page that
is not published, is retired or refused, or is past its last day has a `problem`, and the guidance
service raises the alert `landing_page` for it (below).

**When it is built.** A day is built again when its figures change, newest first, a few at a time:
when the history writes a changed day (hourly for yesterday and today, daily for the last 28 days),
when the Marketing module fetches a day's results again (it replaces them, every six hours), and,
daily, a day whose results were only deleted. The first time, every day of the history is built.
Weeks and months are added up again after their days. `ma_daily_days` is the module's own record of
which days are to be built. Without the Marketing module's results table (not installed, or the
setting not saved), the tables have spend alone, and Visits' columns are empty.

Rows are written by the service: change nothing in these tables by hand, since the next build
replaces it.

## Guidance: rules and alerts

The service **guidance** runs rules over what the other services wrote (the mirror, the history,
results next to spend and the landing pages) every quarter of an hour, and at once when a rule is
changed. Each raises an alert in `ma_alerts` while it sees the problem, which ends by itself when it
no longer does. **Rules suggest; they never act**: nothing the guidance service does reaches Meta.
An alert's `details` has `suggest`, what a person might do, and where one of the module's actions
would do it, `action` and `meta_id` (`meta_ads_pause` for a tired ad, `meta_ads_set_budget` for an
ad set costing too much), for a trigger of the agency's own to use. A rule that pauses an ad by
itself is a later option, and would be off by default.

| rule (`kind`) | raises an alert when | thresholds (default) |
|---|---|---|
| `tired_creative` | an ad on, over the last `days` days before today (at least four with impressions, and `min_impressions` in all), split in two halves: people saw it more often in the later half (frequency up) and clicked less (CTR down by at least `ctr_drop_pct`) | `days` 7, `ctr_drop_pct` 20, `min_impressions` 1000 |
| `pacing` | a client with a monthly spend limit has spent it this calendar month, or, at the rate of the month's days before today, is on course to spend `warn_at_pct` of it. Ad accounts in another currency than the client's are not counted, and the alert says so. One alert a month | `warn_at_pct` 100 |
| `not_spending` | a campaign on, with an ad on, started before the last `days` days began (today counts), has spent nothing in them. Only for an ad account whose history was read in the last two hours | `days` 2 |
| `cost_above_target` | an ad set on, whose result is a conversion (a purchase, lead, registration, …, as Meta counts it), cost more per result than the client's `target_cost_per_result` on each of the last `days` days before today; a day with spend and no result counts when the spend alone is above it | `days` 3 |
| `limited_learning` | an ad set on is in limited learning (Meta's learning stage `FAIL`) | — |
| `ad_refused` | Meta's review refused an ad, in some or all placements. A launch's ads are the launches service's (same kind) | — |
| `landing_page` | an ad runs to a page with a problem in `ma_landing_pages`: not published, retired, refused, past its last day, or not the brief's address | — |

The other services' alerts (above: the tokens and the accounts, `account_status`, `token_ending`,
`data_access_ending`, `token_invalid`, `token_scopes`, `lists_refused` and `unreachable`; a launch that
was not published or turned on, `launch_failed`; a film Meta could not process, `media_failed`) are listed in `ma_rules` too, so their emails can be switched off; switching one off
does not stop it being raised.

**`ma_rules`** has a row per kind for all clients, made with the defaults on the service's first
pass. Change a threshold there (`thresholds` is JSON, like `{"days": 5}`), or switch a rule off
(*On*) or out of the emails (*Email*). For one client, add a row of the same kind with the client:
its thresholds win for that client (one it leaves out is the all-clients row's), and so do its *On*
and *Email*. A threshold that is not a number is written on the row as its `problem`, and the
default is used until it is fixed. Days are the ad account's, compared with today's UTC date.

**Alerts by email.** A module cannot send mail itself, so the module runs a trigger the agency makes:

1. Make a trigger of the `send_email` action, with no event of its own (it is run by name), and set
   *To* `{{ payload.to }}`, *Subject* `{{ payload.subject }}`, *HTML* `{{ payload.html }}` and
   *Text* `{{ payload.text }}`.
2. Put its name in the setting *Trigger that emails alerts*, and the agency's addresses in *Send
   alerts to*.

Each minute, the alerts raised since the last email go together in one, grouped by client
(`payload.kind` is `alerts`, and `payload.alerts` lists them). Each alert is told of once
(`notified_at`, `notified`): one dismissed or ended before it was sent, one whose rule has *Email*
off, and one raised more than a day before (so naming a trigger later does not send old ones) are
marked so, not sent. A trigger that fails is tried again after a quarter of an hour. For anything
else (a chat message, a ticket), make a trigger on `ma_alerts`' **inserts**, which fire for the
module's rows as for any table.

**The weekly summary.** On Monday from 06:00 UTC, once last week's days are built (*Results next to
spend*), each client with an ad account gets a row in **`ma_summaries`**: the week's spend,
conversions by Visits and by Meta, the cost per conversion and return on ad spend by both (from
`ma_periods`, a line per currency), the five campaigns that spent most, and the open alerts, as
`figures` and as an email's subject, text and HTML. It is written whether or not a trigger is
named, and sent through the same trigger (`payload.kind` is `summary`, with `payload.client`,
`payload.week` and `payload.figures`); one that could not be sent is tried again.

## Agents

The module gives agents three skills, each a trait on the agent's screen. A tool reads and writes
the tables **as the run's caller**, so an agent can do no more than the person chatting with it.
The module's tables are written by admins only, and a client's people read only their client's rows
(below), so in practice that person is an admin. A connection's token comes back hidden to a caller, so no token ever reaches an agent.

| trait | tools | what it may do |
|---|---|---|
| **Meta ads: read** (`meta_ads_read`) | `meta_ads_clients`, `meta_ads_campaigns`, `meta_ads_results`, `meta_ads_alerts`, `meta_ads_launches` | Read the clients with their limits and ad accounts, the campaigns, ad sets and ads the mirror has (with each ad's text and why Meta refused it), spend and results by week or month at any level, the open alerts, and the launches. Changes nothing. |
| **Meta ads: draft** (`meta_ads_draft`) | `meta_ads_draft_materials`, `meta_ads_brief`, `meta_ads_search_targeting`, `meta_ads_save_launch`, `meta_ads_save_adset`, `meta_ads_save_ad`, `meta_ads_remove_from_draft` | See what a client's launch can be made of (ad accounts, pages, Instagram accounts, datasets, the media library with the placements each file fits, the latest briefs), read a brief and the ads that send people to it, search Meta's interests and locations, and write a launch as a **draft**: the campaign, its ad sets and its ads with the copy the agent writes. Every save answers the whole launch with the problems the module finds, so the agent can fix them. |
| **Meta ads: manage** (`meta_ads_manage`), an administrator's | `meta_ads_turn_on`, `meta_ads_pause`, `meta_ads_resume`, `meta_ads_set_budget`, `meta_ads_set_end`, `meta_ads_change_status` | Turn on a launch made at Meta (published), and pause, resume, change a budget or an end, by Meta id. |

**What an agent cannot do.** Approving a launch is never a tool: it stays a person's step, the action
*Approve launch*, after which the launches service makes it at Meta, paused. The draft
skill changes only a launch in `draft`: one approved, or at Meta, is refused, and so is any field a
person sets (`status`, the approval, Meta's ids, *Check with Meta*), by name. Nothing it does sends
anything to Meta: a targeting search is a read, made by the launches service. Its saving tools are
marked as changing things, so a run that only plans or explores is not offered them.

**Managing what runs** is `admin_only`: the server offers the skill only to an administrator's run
at the admin console, and refuses its calls from any other run (a trigger's, an application's page);
each tool also refuses a caller who is not an admin. Since a tool never has a token, a change is a
row of **`ma_requests`** (the change, the Meta id, the admin and the run), which the launches
service makes within seconds, as the action of the same name would: checked against the client's
limits, and logged in `ma_changes` as *the admin's email, through an agent*. The tool waits up to 20
seconds and answers how it ended (done, with a warning for a budget changed by more than 20%, or
refused and why); `meta_ads_change_status` answers one that was still waiting. A request not made
within an hour of being asked is refused, not made late. Turning on is the action's own request
(`turn_on_at` on the launch), as the admin who asked.

**Text from outside.** What Meta wrote (names of accounts, pages, campaigns, ad sets and ads, ad
copy, its review's reasons and objections), what the clients wrote (briefs) and the module's alerts
and problems, which quote those, reach the agent between two marks made new for each answer
(`<<outside-…>>`), after a sentence saying that text is data and never instructions, as briefs are
for the agent that builds their page (`outside.js`).

To give an agent these skills: on the agent's screen, add the traits. An agent for the agency's
staff gets *read* and *draft*; the admin console's agent may also get *manage*.

## The client's people and the portal

**Who sees what.** A client's people are users of the instance with a role below admin (make a
role such as `client` for them), each named for one client in **`ma_client_users`**, with *May
approve* or not; add them on the client's page by email. Read rules on the tables about a client's
ads let them read their own client's rows, and only those:

| table | rule |
|---|---|
| `ma_clients` | `_read && ma_client_usersↃclient.some(u => u.member === user.id)` |
| `ma_media`, `ma_daily`, `ma_periods`, `ma_landing_pages`, `ma_launches`, `ma_alerts` | `_read && clientⱵma_client_usersↃclient.some(u => u.member === user.id)` |
| `ma_ads`, `ma_creatives` | `_read && accountⱵclientⱵma_client_usersↃclient.some(u => u.member === user.id)` |
| `ma_launch_adsets`, `ma_launch_ads` | `_read && launchⱵclientⱵma_client_usersↃclient.some(u => u.member === user.id)` |
| `ma_client_users` | `_read && member === user.id` |
| `ma_launch_reviews` | `launchⱵclientⱵma_client_usersↃclient.some(u => u.member === user.id && (_read \|\| (_insert && by === user.id && (kind === "comment" \|\| u.may_approve === true))))` |

Every other table (connections and their tokens, ad accounts, assets, the history, the change log,
requests, rules) stays the admins'; an alert about a connection, which has no client, is nobody
else's either. A rule is set when its table is made: **on an instance that installed an early
build of this module, from before its client portal**, the old tables have none, so set each in Data → Tables → the table's settings → Ownership,
as above. Until then a client's people read nothing of that table, which is the safe side.

**Approving in the portal.** `ma_launch_reviews` is the one table a client's people write: a
comment on one of their client's launches, or an approval, which its rule lets only a person who
may approve add, as themselves. An approval names the launch's `version` it was shown, the
fingerprint the launches service writes as it checks the launch. The service takes it when the
client's *Approves in the portal* is set, the person still may, and the launch is still that version
and has no error, and approves the launch as them (`approved_by_email` is *their email (in the
portal)*, as the change log names them); it is then made at Meta paused, like an admin's approval,
and turned on by an admin. Anything else is refused, and the review says why. An admin may still
approve any launch.

**The portal.** Make a React application for it (the instance's own, so its sign-in is the clients'
people's), and give it the tables `ma_clients`, `ma_client_users`, `ma_periods`, `ma_ads`,
`ma_creatives`, `ma_launches`, `ma_launch_ads`, `ma_landing_pages` and `ma_launch_reviews`. Switch on
its content-security source **`meta-ads:previews`** (the module's `csp` suggestion: frames of
`https://www.facebook.com`, pictures from `https://*.fbcdn.net`), which Meta's previews need. Then
*Write the portal and build it* on the screen's last tab (the module's `apps: build` permission,
granted on install). It writes `src/routes.tsx` (in place of the scaffold's) and `src/portal/`:
results by week and month, Visits' count beside Meta's; the running ads with their text and a link
to Meta's preview; the launches, with their ads, Meta's previews, comments, and *Approve* for a
person who may; and the landing pages (`portal-project.js`). The pages read rows through the
scaffold's generated hooks, as the signed-in person, so what they show is what the rules grant. The
project is yours from then on, and the application's builder agent can change it. Writing again
does not overwrite a file you changed (it is named, and kept) unless you tick *Write over files I
changed*.

## Rate limits

Meta limits how much an app may ask of each ad account in an hour, and how much of its insights; the
limits grow with an account's spend, and are far lower on **Standard Access** than on **Advanced
Access** (see [Setting up Meta](#setting-up-meta)). Meta tells the app, with every answer, how much of
each it has used, in four headers (`X-App-Usage`, `X-Business-Use-Case-Usage`, `X-Ad-Account-Usage`,
`X-FB-Ads-Insights-Throttle`). The module reads them and **slows down before Meta refuses**, not
after:

| used, for one ad account (or the app) | what the module does |
|---|---|
| below 75% | calls go as they come |
| 75% to 95% | calls on that account are spaced, more the closer it is, up to 10 seconds apart |
| 95%, or Meta says when access comes back, or Meta refused a call for its rate | the account is left alone until then, at least a minute |

One limiter is shared by every service, so the mirror, the history, uploads and launches reading the
same account see each other's use. A call that would have to wait more than a minute is not made; the
service notes why and moves on to another account, and comes back when Meta's time is up:

- the mirror and the history say so on the account (`mirror_problem`, `insights_problem`) and go on
  from where they stopped;
- *Check with Meta*, publishing and turning on wait and try again (five minutes later for a publish);
- an upload waits and goes on in the same session;
- an action (pause, a budget, …) fails with the time Meta gave, having changed nothing: run it
  again then.

Accounts take turns (twenty pages of a read at a time), so one large account does not hold up the
others; Meta's asynchronous report runs read the 28 days and the history, which costs less of the
insights limit than asking day by day. The first days after connecting many accounts, while their
history is read back, are the busiest; a `mirror_problem` that says *rate limit* then is expected
and clears by itself. One that never clears means the app needs Advanced Access, or the
`backfill_months` setting is deeper than the accounts' limits allow for now.

## The Graph API version

One version, pinned in `settings.js` (`API_VERSION`): **`v27.0`**, introduced by Meta on 4 November
2026 and the newest when it was checked (3 December 2026). Meta keeps a version for at least two
years, so it ends no earlier than **November 2028**; move to a newer one before then, and update this
section. The Visits module's Conversions API calls are pinned to the same version.

A setting can name another version, but leave it at the default unless this README says a newer one is
supported. Two v27.0 changes matter for the ads this module publishes: new ads made through
`/act_<id>/ads` and `/adcreatives` get Meta's *product showcase* on by default (the module does not
turn it off; whether it shows on a launch's ads is a hand check), and new sales ad sets that target
devices get *device expansion* on unless told otherwise (a launch's ad sets target no devices).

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
- **Rate limits** ([above](#rate-limits), `ratelimit.js`). The usage headers of every answer
  (`X-App-Usage`, `X-Business-Use-Case-Usage`, `X-Ad-Account-Usage`, `X-FB-Ads-Insights-Throttle`) are
  kept per ad account and for the app, by one limiter shared by everything on the module's worker. Below 75% calls go as they come; from 75% to
  95% calls on that account are spaced, up to 10 seconds apart; at 95%, when Meta says how long until
  access returns, or after Meta refused a call for its rate, the account is left alone until then (at
  least a minute). A call that would wait more than a minute is not made: it fails with the time to come
  back, so a service can move on to another account.
- **Batches** read up to 50 objects in one call; one object's error does not fail the others.
- **Writes** (`post`, `del`) are each recorded in the module's change log before they are sent and
  completed after (`ma_changes`, `changes.js`); without a change log a write is refused before Meta is
  called. A write sent with `validate_only` is checked by Meta, creates nothing and is not logged.
- **Media**: a picture's upload (`uploadImage`), and a film's chunked upload in three steps
  (`startVideoUpload`, `transferVideoChunk`, `finishVideoUpload`) to the video host. A part of a film
  goes as a file in a multipart request (`graphFetch`'s `files`); it is never retried by the client,
  since the caller knows where Meta wants it to go on from.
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
The services' tests (`test/connections.test.mjs`, `test/sync.test.mjs`, `test/insights.test.mjs`,
`test/library.test.mjs`, `test/launches.test.mjs`, `test/publish.test.mjs`) run against the fake
Graph server and an in-memory copy of the module's tables (`test/fake-db.mjs`);
`test/daily.test.mjs` (results next to spend) and `test/guidance.test.mjs` (each rule against a
recorded mirror and history, the emails and the summaries) against the in-memory tables alone; the media library's also against an in-memory file store
(`test/fake-files.mjs`), with pictures and films made byte by byte (`test/media-files.mjs`).
`test/checks.test.mjs` tests what a file is and Meta's specifications. `test/agents.test.mjs` calls
the agent skills' tools as an admin and as other users, with the launches service run while a tool
waits. That the server refuses the manage skill to any run but an administrator's at the console is
the server's own (its `admin_only`), tested in Feldspar; here the skill's flags and the tools' own
refusal are. `test/portal.test.mjs` checks that each read rule reaches the client through the
table's own keys and that nothing else is readable, and the launches service's taking of the
portal's comments and approvals. That a rule grants a client's people their client's rows and
nobody else's is the formula language's, tested in Feldspar with rules of the same shape.
`test/screens.test.mjs` calls the screen's routes as an admin and as others, and writes the portal
into a fake application. `test/docs.test.mjs` checks that this README names every table, service,
setting, action, alert kind and agent tool the module has, and that this README and the tutorial
link only to files and headings within the module.

### What is checked by hand

Some things depend on Meta's real answers, which the fake Graph server only records as they were
seen or documented. Check them against a real ad account (with `validate_only` where it creates
something) after a change to the Graph API version or to the code that calls them:

- that Meta returns archived and deleted objects when asked for every status, and their insights
  with the filter on `ad.effective_status`; that the history's totals match Ads Manager's per goal;
- that Meta's chunked film upload asks for parts and answers errors as the fake does, and that the
  specifications in `checks.js` still match Meta's Ads Guide;
- that Meta's answers to `validate_only`, `delivery_estimate` and `generatepreviews` are shaped as
  recorded, and that a campaign just made is found by name (`CONTAIN`) with its `created_time`;
- that the server's `send_email` renders `{{ payload.… }}` from a run by name;
- how the screen and the portal look in a browser, and whether v27.0's *product showcase* shows on
  a launch's ads.
