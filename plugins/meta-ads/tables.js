// **The module's tables** (TODO-meta-ads MA2.1, the mirror of MA3.1, the history of MA4), for admins only until the
// client portal (MA11) gives a client's own people read rules on some of them.
//
// Money is as Meta gives it: budgets, limits and spend caps in the currency's minor unit (cents)
// as integers, each beside its currency. Meta's ids are text: they are too long for a number in
// JavaScript.

"use strict";

const ADMIN = { min_role_read: 1, min_role_write: 1 };

const text = (name, label, description) => ({ name, type: "text", label, ...(description ? { description } : {}) });
const time = (name, label, description) => ({ name, type: "timestamp", label, ...(description ? { description } : {}) });
const cents = (name, label, description) => ({ name, type: "int", label, description: `${description}, in cents (the currency's minor unit)` });

/** What discovery and the health service keep on every row they find at Meta. */
const FOUND = [
  { name: "reachable", type: "bool", required: true, default: true, label: "Reachable", description: "Whether the connection still reaches it" },
  text("problem", "Problem", "What is wrong with it, as the health service last saw"),
  time("seen_at", "Last seen", "When the connection last listed it"),
];

const BUSINESS = [text("business_id", "Business id", "The Meta business it was found through, or owned by"), text("business_name", "Business")];

/** The kinds of asset in `ma_assets`. */
const ASSET_KINDS = ["page", "instagram", "dataset"];

/** What the sync service keeps on every row of the mirror (MA3.1). */
const MIRRORED = (kind) => [
  { name: "meta_id", type: "text", required: true, unique: true, label: `${kind} id`, description: "Meta's id" },
  { name: "account", references: "ma_accounts", required: true, label: "Ad account" },
  text("name", "Name"),
  text("status", "Status", "What was set: ACTIVE, PAUSED, ARCHIVED or DELETED"),
  text("effective_status", "Effective status", "What Meta does with it, which a parent's status or a review decides as well"),
];
const MIRROR_END = [
  { name: "data", type: "json", label: "As Meta gave it", description: "The whole object, as last read" },
  { name: "at_meta", type: "bool", required: true, default: true, label: "At Meta", description: "Whether Meta still has it. Off once a whole read of its account no longer lists it" },
  time("read_at", "Last read", "When the sync service last read it from Meta"),
  time("gone_at", "Gone", "When a whole read first did not list it"),
];
const TIMES = [time("created_time", "Created at Meta"), time("updated_time", "Changed at Meta", "Meta's updated_time")];
const currency = text("currency", "Currency", "The ad account's: budgets and bids are in its minor unit");

const int = (name, label, description) => ({ name, type: "int", label, ...(description ? { description } : {}) });
const num = (name, label, description) => ({ name, type: "float", label, ...(description ? { description } : {}) });

/**
 * The conversions the history keeps as plain columns (MA4.1): a count and a value each. Meta
 * reports one conversion under several names (`omni_purchase`, `purchase`,
 * `offsite_conversion.fb_pixel_purchase`): the first of `types` it gives is taken, so none is
 * counted twice. Every other action is in the rows' `actions` and `action_values`.
 */
const EVENTS = [
  { key: "purchase", event: "PURCHASE", count: "purchases", value: "purchase_value", label: "Purchases", types: ["omni_purchase", "purchase", "offsite_conversion.fb_pixel_purchase"] },
  { key: "lead", event: "LEAD", count: "leads", value: "lead_value", label: "Leads", types: ["lead", "onsite_conversion.lead_grouped", "offsite_conversion.fb_pixel_lead"] },
  {
    key: "complete_registration", event: "COMPLETE_REGISTRATION", count: "registrations", value: "registration_value", label: "Registrations",
    types: ["omni_complete_registration", "complete_registration", "offsite_conversion.fb_pixel_complete_registration"],
  },
  { key: "add_to_cart", event: "ADD_TO_CART", count: "adds_to_cart", value: "add_to_cart_value", label: "Adds to cart", types: ["omni_add_to_cart", "add_to_cart", "offsite_conversion.fb_pixel_add_to_cart"] },
  {
    key: "initiate_checkout", event: "INITIATED_CHECKOUT", count: "checkouts", value: "checkout_value", label: "Checkouts started",
    types: ["omni_initiated_checkout", "initiate_checkout", "offsite_conversion.fb_pixel_initiate_checkout"],
  },
];

/** The breakdowns of `ma_insights_breakdowns` (MA4.4), as Meta's `breakdowns` parameter names them. */
const BREAKDOWNS = {
  age_gender: ["age", "gender"],
  placement: ["publisher_platform", "platform_position"],
  device: ["impression_device"],
};

/** What a row of the performance history is about (MA4): the ad, its parents and its account. */
const HISTORY_OF = [
  { name: "account", references: "ma_accounts", required: true, label: "Ad account" },
  { name: "campaign", references: "ma_campaigns", label: "Campaign" },
  { name: "adset", references: "ma_adsets", label: "Ad set" },
  { name: "ad", references: "ma_ads", label: "Ad", description: "Empty until the mirror has the ad; the ids beside it are always there" },
  text("campaign_meta_id", "Campaign id"),
  text("adset_meta_id", "Ad set id"),
  { name: "ad_meta_id", type: "text", required: true, label: "Ad id", description: "Meta's id, as in the Marketing module's results" },
];

/** The figures of a row of the performance history, as Meta gives them for the ad and the period. */
const METRICS = [
  text("timezone", "Time zone", "The ad account's, whose days these are"),
  text("currency", "Currency", "The ad account's. Rows of different currencies are never added up"),
  num("spend", "Spend", "In the currency's major unit (12.34), as Meta gives it"),
  int("impressions", "Impressions"),
  int("reach", "People reached", "Not to be added up over days or ads: one person is counted in each"),
  num("frequency", "Frequency", "Impressions per person reached"),
  int("clicks", "Clicks (all)"),
  int("link_clicks", "Link clicks"),
  num("ctr", "CTR (all)", "Clicks per 100 impressions"),
  num("cpm", "CPM", "Spend per 1,000 impressions"),
  text("result_type", "Result", "What a result is, from the ad set's optimisation goal: purchase, lead, link_click, landing_page_view, reach, …"),
  num("results", "Results", "As many as Meta counted of the result"),
  num("cost_per_result", "Cost per result", "Spend per result; per 1,000 for reach and impressions, as Ads Manager shows it"),
  ...EVENTS.flatMap((e) => [int(e.count, e.label), num(e.value, `${e.label}: value`, "What the dataset said they were worth, in the currency's major unit")]),
  int("video_3s_plays", "3-second plays"),
  int("video_p50", "Played to 50%"),
  int("video_p100", "Played to 100%"),
  int("thruplays", "ThruPlays", "Played to the end, or for 15 seconds"),
  { name: "actions", type: "json", label: "Actions", description: "Every action Meta counted, by its action type" },
  { name: "action_values", type: "json", label: "Action values", description: "What those actions were worth, by action type" },
  time("read_at", "Last read", "When it was last read from Meta"),
];

const tables = [
  {
    name: "ma_clients",
    label: "Ad clients",
    description: "The agency's clients: one per customer whose ads it runs, with the limits nothing it publishes may pass.",
    fields: [
      { name: "name", type: "text", required: true, unique: true, label: "Name" },
      text("contact", "Contact", "Who to ask, and how"),
      { name: "currency", type: "text", label: "Currency", description: "The limits' currency, like EUR. Limits are not applied to an ad account in another currency" },
      cents("monthly_spend_limit", "Monthly spend limit", "The most all of the client's ads may spend in a calendar month"),
      cents("daily_budget_limit", "Daily budget limit", "The largest daily budget of one campaign or ad set"),
      cents("target_cost_per_result", "Target cost per result", "What a result (a sale, a lead) should cost at most"),
      text("notes", "Notes"),
    ],
    ...ADMIN,
  },
  {
    name: "ma_connections",
    label: "Meta connections",
    description:
      "One Meta access token each. Best is a system user token of the agency's business (Business settings, then System users), " +
      "which does not end; a person's token ends after 60 days. Add one, and the module lists what it reaches.",
    fields: [
      { name: "name", type: "text", required: true, unique: true, label: "Name" },
      { name: "token", secret: true, label: "Access token", description: "Kept secret. A system user token of the agency's business" },
      { name: "enabled", type: "bool", required: true, default: true, label: "Enabled" },
      { name: "discover", type: "bool", required: true, default: true, label: "Look again", description: "Tick to list the accounts and pages it reaches now, not at the next daily check" },
      text("kind", "Kind", "system user or user, as Meta says"),
      text("meta_user_id", "Meta user id", "The system user (or person) the token belongs to"),
      text("meta_user_name", "Meta user"),
      { name: "scopes", type: "json", label: "Permissions", description: "What Meta lets the token do" },
      time("expires_at", "Token ends", "Empty for a token that does not end"),
      time("data_access_expires_at", "Data access ends", "After this the token reads nothing until someone renews the app's access"),
      time("checked_at", "Last checked"),
      time("discovered_at", "Last listed", "When its ad accounts and pages were last listed"),
      text("problem", "Problem", "What is wrong with it, or what it cannot do"),
    ],
    ...ADMIN,
  },
  {
    name: "ma_accounts",
    label: "Ad accounts",
    description: "The ad accounts the connections reach. Give each the client it belongs to; an account with no client is left alone.",
    fields: [
      { name: "meta_id", type: "text", required: true, unique: true, label: "Ad account id", description: "Meta's number, without act_" },
      text("name", "Name"),
      { name: "client", references: "ma_clients", label: "Client" },
      { name: "connection", references: "ma_connections", label: "Connection", description: "The connection its calls use" },
      text("currency", "Currency"),
      text("timezone", "Time zone", "Meta reports by day in this time zone"),
      text("status", "Status", "active, disabled, unsettled, in grace period, closed, …"),
      { name: "status_code", type: "int", label: "Status code", description: "Meta's account_status" },
      text("disable_reason", "Why disabled"),
      cents("spend_cap", "Spend cap", "The account's own limit at Meta; empty for none"),
      cents("amount_spent", "Amount spent", "Spent in the account's life, against the spend cap"),
      ...BUSINESS,
      ...FOUND,
      // The mirror's progress (MA3.2), written by the sync service.
      time("mirrored_at", "Mirrored", "When the sync service last finished reading its campaigns and ads; changes since then are read next"),
      time("mirror_full_at", "Last whole read", "When it last read every campaign and ad, which is how it notices what has gone"),
      text("mirror_problem", "Mirror problem", "Why the last read did not finish"),
      // The performance history's progress (MA4), written by the sync service.
      time("insights_recent_at", "Results read", "When its results of yesterday and today were last read"),
      time("insights_window_at", "Results read again", "When its last 28 days of results (and five weeks by audience, placement and device) were last read again"),
      { name: "insights_backfilled_to", type: "date", label: "History from", description: "The earliest day its history has been read back to, in pieces of four weeks" },
      text("insights_problem", "Results problem", "Why the last read of its results did not finish"),
    ],
    indexes: [["client"], ["connection"]],
    ...ADMIN,
  },
  {
    name: "ma_assets",
    label: "Pages, Instagram and datasets",
    description: "The Facebook pages, Instagram accounts and datasets the connections reach. Give each the client it belongs to.",
    fields: [
      { name: "kind", type: "text", required: true, label: "Kind", description: ASSET_KINDS.join(", ") },
      { name: "meta_id", type: "text", required: true, label: "Meta id" },
      text("name", "Name"),
      { name: "client", references: "ma_clients", label: "Client" },
      { name: "connection", references: "ma_connections", label: "Connection" },
      { name: "reads_posts", type: "bool", label: "Reads its posts", description: "A page whose posts the token can read, as boosting a post needs" },
      text("page_id", "Page", "An Instagram account's Facebook page"),
      ...BUSINESS,
      ...FOUND,
    ],
    unique: [["kind", "meta_id"]],
    indexes: [["client"], ["connection"]],
    ...ADMIN,
  },
  // The mirror (MA3): what Meta has in each ad account with a client, kept by the sync service.
  // Rows are never deleted: what Meta no longer has is marked so (`at_meta` off), and its history
  // (MA4) still points at it.
  {
    name: "ma_campaigns",
    label: "Campaigns",
    description: "The campaigns of the ad accounts with a client, as Meta has them. Written by the sync service: change a campaign at Meta (or through a launch), not here.",
    fields: [
      ...MIRRORED("Campaign"),
      text("objective", "Objective", "Meta's objective, like OUTCOME_SALES"),
      text("buying_type", "Buying type"),
      text("bid_strategy", "Bid strategy", "Set here when the budget is the campaign's"),
      cents("daily_budget", "Daily budget", "The campaign's budget, when it has one"),
      cents("lifetime_budget", "Lifetime budget", "The campaign's budget over its life, when it has one"),
      cents("spend_cap", "Spend cap", "The campaign's own limit; empty for none"),
      currency,
      { name: "special_ad_categories", type: "json", label: "Special ad categories" },
      time("start_time", "Starts"),
      time("stop_time", "Stops"),
      ...TIMES,
      ...MIRROR_END,
    ],
    indexes: [["account"]],
    ...ADMIN,
  },
  {
    name: "ma_adsets",
    label: "Ad sets",
    description: "The ad sets of the mirrored campaigns: who sees the ads, what Meta optimises for, and the budget when it is the ad set's.",
    fields: [
      ...MIRRORED("Ad set"),
      { name: "campaign", references: "ma_campaigns", label: "Campaign" },
      text("campaign_meta_id", "Campaign id"),
      text("optimization_goal", "Optimisation goal", "What Meta optimises delivery for, like OFFSITE_CONVERSIONS"),
      text("billing_event", "Billing event"),
      text("bid_strategy", "Bid strategy"),
      cents("bid_amount", "Bid", "The bid or cost cap, when there is one"),
      cents("daily_budget", "Daily budget", "The ad set's budget, when it has one"),
      cents("lifetime_budget", "Lifetime budget", "The ad set's budget over its life, when it has one"),
      currency,
      text("dataset_id", "Dataset", "The dataset a sales or leads ad set optimises for"),
      text("conversion_event", "Conversion event", "The event it optimises for, like PURCHASE"),
      text("destination_type", "Destination"),
      text("learning_stage", "Learning", "Meta's learning stage: LEARNING, SUCCESS or FAIL (limited learning)"),
      time("start_time", "Starts"),
      time("end_time", "Ends"),
      ...TIMES,
      ...MIRROR_END,
    ],
    indexes: [["account"], ["campaign"]],
    ...ADMIN,
  },
  {
    name: "ma_creatives",
    label: "Creatives",
    description: "What the mirrored ads show: their text, link and pictures or films. Meta does not change a creative once made; a changed ad gets a new one.",
    fields: [
      { name: "meta_id", type: "text", required: true, unique: true, label: "Creative id", description: "Meta's id" },
      { name: "account", references: "ma_accounts", required: true, label: "Ad account" },
      text("name", "Name"),
      text("status", "Status"),
      text("object_type", "Kind", "Meta's object_type: SHARE, VIDEO, PHOTO, …"),
      text("media_kind", "Media", "image, video, mixed (pictures and films for Meta to choose between) or unknown"),
      { name: "carousel", type: "bool", label: "Carousel", description: "Whether it has more than one card" },
      text("headline", "Headline", "The first of its headlines"),
      text("body", "Primary text", "The first of its primary texts"),
      { name: "headlines", type: "json", label: "Headlines", description: "Every headline, for a creative that gives Meta several" },
      { name: "bodies", type: "json", label: "Primary texts", description: "Every primary text" },
      text("link_url", "Landing address"),
      text("url_tags", "URL tags", "What Meta adds to the landing address"),
      text("call_to_action", "Call to action"),
      text("page_id", "Page"),
      text("instagram_id", "Instagram account"),
      text("story_id", "Post", "The page post it boosts, or the one Meta made for it"),
      text("thumbnail_url", "Thumbnail", "Meta's picture of it. The address ends after a while"),
      text("media_error", "Media problem", "Why its pictures or films could not be found"),
      ...MIRROR_END,
    ],
    indexes: [["account"]],
    ...ADMIN,
  },
  {
    name: "ma_creative_media",
    label: "Creative media",
    description: "The pictures and films of each creative, in the order shown, named the way the ad account knows them (an image hash, a video id).",
    fields: [
      { name: "creative", references: "ma_creatives", required: true, label: "Creative" },
      { name: "account", references: "ma_accounts", required: true, label: "Ad account" },
      { name: "position", type: "int", required: true, label: "Position", description: "0 is what the ad is mostly seen with" },
      { name: "kind", type: "text", required: true, label: "Kind", description: "image or video" },
      text("image_hash", "Image hash", "The picture, as the ad account knows it"),
      text("video_id", "Video id", "The film, as the ad account knows it"),
      text("url", "Address", "Where Meta has it. The address ends after a while"),
      text("thumbnail_url", "Thumbnail"),
      { name: "placements", type: "json", label: "Placements", description: "Where it is shown, when the creative picks its media by placement" },
      { name: "in_feed", type: "bool", label: "In the feed" },
    ],
    indexes: [["creative"], ["account", "image_hash"], ["account", "video_id"]],
    ...ADMIN,
  },
  {
    name: "ma_ads",
    label: "Ads",
    description: "The ads of the mirrored ad sets, with Meta's review: a refused ad says why.",
    fields: [
      ...MIRRORED("Ad"),
      { name: "campaign", references: "ma_campaigns", label: "Campaign" },
      { name: "adset", references: "ma_adsets", label: "Ad set" },
      { name: "creative", references: "ma_creatives", label: "Creative" },
      text("campaign_meta_id", "Campaign id"),
      text("adset_meta_id", "Ad set id"),
      text("creative_meta_id", "Creative id"),
      text("refused_because", "Why refused", "Meta's reasons, when its review refused the ad in some or all placements"),
      { name: "review_feedback", type: "json", label: "Review", description: "Meta's ad_review_feedback" },
      text("issues", "Issues", "What Meta says is stopping delivery (issues_info)"),
      text("preview_link", "Preview", "A link to see the ad as Meta shows it"),
      ...TIMES,
      ...MIRROR_END,
    ],
    indexes: [["account"], ["adset"], ["campaign"], ["creative"]],
    ...ADMIN,
  },
  // The performance history (MA4): what each ad cost and did, by day, kept for longer than Meta
  // keeps it. Written by the sync service; a day read again replaces its row.
  {
    name: "ma_insights",
    label: "Ad results by day",
    description:
      "What each ad cost and did, one row per ad and day of its ad account (in the account's time zone, so totals match Ads Manager). " +
      "Read again for 28 days, as Meta revises its figures; the history goes back as far as the module's settings say.",
    fields: [...HISTORY_OF, { name: "day", type: "date", required: true, label: "Day", description: "The ad account's day" }, ...METRICS],
    unique: [["ad_meta_id", "day"]],
    indexes: [["account", "day"], ["campaign", "day"], ["adset", "day"], ["ad"]],
    ...ADMIN,
  },
  {
    name: "ma_insights_breakdowns",
    label: "Ad results by audience, placement and device",
    description: "What each ad cost and did by week, split by age and gender, by placement, or by device: one row per ad, week and group.",
    fields: [
      ...HISTORY_OF,
      { name: "week", type: "date", required: true, label: "Week", description: "Its Monday, in the ad account's days. The oldest week of the history may start later" },
      { name: "breakdown", type: "text", required: true, label: "Split by", description: Object.keys(BREAKDOWNS).join(", ") },
      { name: "segment", type: "text", required: true, label: "Group", description: "The group's values together, like 25-34/female or instagram/story" },
      text("age", "Age"),
      text("gender", "Gender"),
      text("publisher_platform", "Platform", "facebook, instagram, audience_network, messenger, threads"),
      text("platform_position", "Placement", "feed, story, reels, …"),
      text("device", "Device", "Meta's impression_device: iphone, android_smartphone, desktop, …"),
      ...METRICS,
    ],
    unique: [["ad_meta_id", "week", "breakdown", "segment"]],
    indexes: [["account", "week"], ["campaign", "week"], ["breakdown", "week"]],
    ...ADMIN,
  },
  {
    name: "ma_alerts",
    label: "Ad alerts",
    description: "What needs a person's attention. An alert ends by itself when the problem goes; dismiss one you have dealt with.",
    fields: [
      { name: "client", references: "ma_clients", label: "Client" },
      { name: "connection", references: "ma_connections", label: "Connection" },
      { name: "account", references: "ma_accounts", label: "Ad account" },
      { name: "kind", type: "text", required: true, label: "Kind" },
      { name: "object", type: "text", required: true, label: "About", description: "The Meta id, or the connection's name, it is about" },
      { name: "message", type: "text", required: true, label: "What was seen" },
      { name: "details", type: "json", label: "Details" },
      { name: "raised_at", type: "timestamp", required: true, label: "Raised" },
      time("resolved_at", "Ended", "When the problem was no longer seen"),
      { name: "dismissed", type: "bool", required: true, default: false, label: "Dismissed" },
      { name: "seen_by", references: "users", label: "Seen by" },
    ],
    indexes: [["kind", "object"], ["client"]],
    ...ADMIN,
  },
];

module.exports = { ASSET_KINDS, BREAKDOWNS, EVENTS, tables };
