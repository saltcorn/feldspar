// **The module's tables** (TODO-meta-ads MA2.1, the mirror of MA3.1, the history of MA4, the media
// library of MA5, the change log of MA7.1, the results next to spend of MA8 and the rules and
// summaries of MA9, the changes asked through an agent of MA10, and the client's people of MA11).
// Every table is an admin's to read and write. The ones about a client's own ads also have a read
// rule (MA11.2): the people `ma_client_users` names for the client read its rows, and nothing else,
// in the client portal (MA11.3). A rule is the table's creation's: a table made before MA11 gets
// none, and the README gives each rule for the admin to set.
//
// Money is as Meta gives it: budgets, limits and spend caps in the currency's minor unit (cents)
// as integers, each beside its currency. Meta's ids are text: they are too long for a number in
// JavaScript.

"use strict";

const { PLACEMENTS } = require("./checks.js");

const ADMIN = { min_role_read: 1, min_role_write: 1 };

/**
 * The read rule of a table about a client's ads (MA11.2): a user `ma_client_users` names for the
 * row's client reads it. `path` is the keys from the row to its client, each followed by Ⱶ
 * (`clientⱵ`, `launchⱵclientⱵ`), and empty for the client itself. Writes stay an admin's.
 */
const membersOf = (path) => `_read && ${path}ma_client_usersↃclient.some(u => u.member === user.id)`;
const CLIENT_READS = (path) => ({ ...ADMIN, ownership: membersOf(path) });

/** The tables a client's people read, and the keys from each row to its client. */
const CLIENT_TABLES = {
  ma_clients: "",
  ma_media: "clientⱵ",
  ma_creatives: "accountⱵclientⱵ",
  ma_ads: "accountⱵclientⱵ",
  ma_daily: "clientⱵ",
  ma_periods: "clientⱵ",
  ma_landing_pages: "clientⱵ",
  ma_launches: "clientⱵ",
  ma_launch_adsets: "launchⱵclientⱵ",
  ma_launch_ads: "launchⱵclientⱵ",
  ma_alerts: "clientⱵ",
};

/** What a client's person does with a launch in the portal (`ma_launch_reviews.kind`), and what the
 * launches service makes of it. */
const REVIEW_KINDS = ["approve", "comment"];
const REVIEW_STATES = ["new", "done", "refused"];

/**
 * `ma_launch_reviews`' rule: the client's people read the reviews of its launches, and add their
 * own, an approval only with "may approve".
 */
const REVIEWS_RULE =
  "launchⱵclientⱵma_client_usersↃclient.some(u => u.member === user.id && " +
  '(_read || (_insert && by === user.id && (kind === "comment" || u.may_approve === true))))';

/** `ma_client_users`' rule: a person reads their own rows. */
const CLIENT_USERS_RULE = "_read && member === user.id";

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

/** Where the media library keeps its files (§15.1d): a store of this name is made on install when
 * there is none, on the data directory; make one of the name first to keep them elsewhere. */
const MEDIA_STORE = "meta-ads-media";
const MEDIA_FOLDER = "media";
const THUMBNAIL_FOLDER = "thumbnails";

/** What an upload of a file to an ad account (`ma_media_uploads.status`) goes through. */
const UPLOAD_STATES = ["wanted", "uploading", "processing", "ready", "failed"];

/** Meta's six outcome objectives, which a launch's campaign has one of (MA6.1). */
const OBJECTIVES = ["OUTCOME_AWARENESS", "OUTCOME_TRAFFIC", "OUTCOME_ENGAGEMENT", "OUTCOME_LEADS", "OUTCOME_APP_PROMOTION", "OUTCOME_SALES"];

/** Meta's special ad categories, which restrict targeting. */
const SPECIAL_AD_CATEGORIES = ["HOUSING", "EMPLOYMENT", "CREDIT", "ISSUES_ELECTIONS_POLITICS", "FINANCIAL_PRODUCTS_SERVICES"];

/** What a launch goes through: made and checked as a draft (MA6), approved, published paused and
 * turned on (MA7). */
const LAUNCH_STATES = ["draft", "approved", "publishing", "published", "failed", "live", "ended"];

/** The most texts of each kind an ad gives Meta to combine, and the most pictures. */
const MAX_TEXTS = 5;
const MAX_MEDIA = 10;

/** The changes to what runs an admin asks for through an agent (`ma_requests`, MA10.3), and what
 * such a request goes through. */
const REQUEST_KINDS = ["pause", "resume", "set_budget", "set_end"];
const REQUEST_STATES = ["wanted", "done", "refused"];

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
      { name: "currency", type: "text", label: "Currency", description: "The limits' currency, like EUR. Nothing is launched from an ad account in another currency, since the limits could not be applied" },
      cents("monthly_spend_limit", "Monthly spend limit", "The most all of the client's ads may spend in a calendar month"),
      cents("daily_budget_limit", "Daily budget limit", "The largest daily budget of one campaign or ad set"),
      cents("target_cost_per_result", "Target cost per result", "What a result (a sale, a lead) should cost at most"),
      text("notes", "Notes"),
      {
        name: "client_approves", type: "bool", default: false, label: "Approves in the portal",
        description: "Its people with \"may approve\" (Client users) approve its launches in the client portal, as an admin may",
      },
    ],
    ...CLIENT_READS(CLIENT_TABLES.ma_clients),
  },
  // The client's people (MA11.2), who read its rows in the client portal.
  {
    name: "ma_client_users",
    label: "Client users",
    description:
      "Who reads a client's ads, results and launches in the client portal: each a user of the instance (give them a role below admin), " +
      "and for one client. With \"may approve\", they approve its launches there when the client approves in the portal.",
    fields: [
      { name: "member", references: "users", required: true, label: "User" },
      { name: "client", references: "ma_clients", required: true, label: "Client" },
      text("email", "Email", "The user's, as the change log names an approval"),
      { name: "may_approve", type: "bool", required: true, default: false, label: "May approve", description: "Approves the client's launches in the portal" },
      text("notes", "Notes"),
    ],
    unique: [["member", "client"]],
    indexes: [["client"]],
    ...ADMIN,
    ownership: CLIENT_USERS_RULE,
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
  // The media library (MA5): pictures and films in a file store, checked against Meta's
  // specifications, and uploaded to an ad account when an ad uses them.
  {
    name: "ma_media",
    label: "Media library",
    description:
      "Pictures and films for ads, each checked against Meta's specifications when added. Add one by giving it a file; " +
      "it is uploaded to an ad account when asked (Media uploads), or brought in from one (Media imports).",
    fields: [
      { name: "name", type: "text", required: true, label: "Name" },
      { name: "file", file_store: MEDIA_STORE, file_folder: MEDIA_FOLDER, label: "File", description: "A JPEG or PNG picture, or an MP4 or MOV film" },
      { name: "client", references: "ma_clients", label: "Client", description: "Whose it is. Empty for the agency's own, usable for any client" },
      text("kind", "Kind", "image or video, as the file's bytes say"),
      text("format", "Format", "jpeg, png, mp4, mov, or what else it turned out to be"),
      text("content_type", "Content type"),
      int("width", "Width", "In pixels, as shown (a photo or film taken on its side is turned)"),
      int("height", "Height", "In pixels, as shown"),
      text("ratio", "Shape", "1:1, 4:5, 9:16, 1.91:1, 16:9, or what it is"),
      num("length", "Length", "A film's, in seconds"),
      int("size", "Size", "In bytes"),
      text("md5", "Fingerprint", "The MD5 of a picture's bytes, so the same picture is not brought in twice"),
      { name: "checks", type: "json", label: "Checks", description: "Against Meta's specifications: errors, its shape, and per placement whether it fits and why not" },
      { name: "fits", type: "json", label: "Fits", description: "The placements it fits: feed, stories, reels, right_column, search" },
      text("problem", "Problem", "Why it cannot be used in an ad at all, or could not be checked"),
      text("checked_file", "Checked file", "The file the checks are of; a new file is checked again"),
      time("checked_at", "Checked"),
      { name: "thumbnail", file_store: MEDIA_STORE, file_folder: THUMBNAIL_FOLDER, label: "Thumbnail", description: "A film's still, as Meta made it" },
      text("source", "From", "upload, account (brought in from an ad account), ad (from an ad of the mirror) or brief"),
      text("source_id", "Source id", "The image hash, video id or brief image it was brought in from"),
      text("notes", "Notes"),
    ],
    indexes: [["client"], ["md5"], ["source", "source_id"]],
    ...CLIENT_READS(CLIENT_TABLES.ma_media),
  },
  {
    name: "ma_media_uploads",
    label: "Media uploads",
    description:
      "A file of the media library at one ad account: its image hash or video id there, and Meta's processing. " +
      "Add a row (file and ad account) to upload it; the media service does the rest.",
    fields: [
      { name: "media", references: "ma_media", required: true, label: "File" },
      { name: "account", references: "ma_accounts", required: true, label: "Ad account" },
      { name: "status", type: "text", required: true, default: "wanted", label: "Status", description: UPLOAD_STATES.join(", ") },
      text("image_hash", "Image hash", "The picture, as the ad account knows it"),
      text("video_id", "Video id", "The film, as the ad account knows it"),
      text("url", "Address", "Where Meta has a picture. The address ends after a while"),
      text("problem", "Problem", "Why it is not uploaded, or why Meta could not process it"),
      text("upload_session", "Upload session", "Meta's session of a film being sent in parts"),
      { name: "sent_bytes", type: "int", label: "Sent", description: "How much of a film Meta has, in bytes" },
      { name: "chunk_end", type: "int", label: "Next part ends", description: "Where the part of the film Meta asked for next ends, in bytes" },
      { name: "attempts", type: "int", label: "Attempts", description: "Uploads that failed part way; it stops after five" },
      { name: "thumbnails", type: "json", label: "Thumbnails", description: "The stills Meta made of a film" },
      time("requested_at", "Asked for"),
      time("uploaded_at", "Uploaded"),
      time("ready_at", "Ready", "When Meta had processed it, and an ad could use it"),
      time("polled_at", "Last looked at", "When Meta was last asked about its processing"),
    ],
    unique: [["media", "account"]],
    indexes: [["status"], ["account", "image_hash"], ["account", "video_id"]],
    ...ADMIN,
  },
  {
    name: "ma_media_imports",
    label: "Media imports",
    description:
      "Bringing pictures and films into the media library: an ad account's (its pictures and films at Meta, and those of its ads), " +
      "or a brief's images. Add a row with the ad account, or with a brief and a client.",
    fields: [
      { name: "account", references: "ma_accounts", label: "Ad account", description: "Bring in its pictures and films, and those of its ads" },
      text("brief", "Brief", "The id of a brief in the Marketing module's briefs, whose images to bring in"),
      { name: "client", references: "ma_clients", label: "Client", description: "Whose the files are; the ad account's client when empty" },
      { name: "status", type: "text", required: true, default: "wanted", label: "Status", description: "wanted, running, done or failed" },
      { name: "found", type: "int", label: "Found" },
      { name: "added", type: "int", label: "Added", description: "New files in the library; the others it had already" },
      text("problem", "Problem", "What could not be brought in, and why"),
      time("requested_at", "Asked for"),
      time("done_at", "Done"),
    ],
    indexes: [["status"]],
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
    ...CLIENT_READS(CLIENT_TABLES.ma_creatives),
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
      { name: "media", references: "ma_media", label: "In the library", description: "The media library's file, when it has this picture or film (MA5)" },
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
    ...CLIENT_READS(CLIENT_TABLES.ma_ads),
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
  // Results next to spend (MA8): what each ad cost beside what its visitors did, from the history
  // and the Marketing module's results, in plain columns. Written by the sync service (`daily.js`).
  {
    name: "ma_daily",
    label: "Spend and results by day",
    description:
      "What each ad cost at Meta beside what its visitors did on the landing pages, as Visits counted it: one row per ad and day. " +
      "Joined on the ad id and the day, which is the ad account's for Meta and UTC for Visits. Group by the ids: names are as they were when the day was built.",
    fields: [
      { name: "client", references: "ma_clients", label: "Client" },
      { name: "account", references: "ma_accounts", label: "Ad account", description: "Empty for an ad the mirror does not have" },
      { name: "campaign", references: "ma_campaigns", label: "Campaign" },
      { name: "adset", references: "ma_adsets", label: "Ad set" },
      { name: "ad", references: "ma_ads", label: "Ad" },
      text("campaign_meta_id", "Campaign id"),
      text("adset_meta_id", "Ad set id"),
      { name: "ad_meta_id", type: "text", required: true, label: "Ad id" },
      text("campaign_name", "Campaign name"),
      text("adset_name", "Ad set name"),
      text("ad_name", "Ad name"),
      { name: "day", type: "date", required: true, label: "Day" },
      text("timezone", "Time zone", "The ad account's, whose days Meta's figures are in"),
      text("currency", "Currency", "The ad account's: spend, and the revenue beside it"),
      num("spend", "Spend", "In the currency's major unit. Empty for an ad the mirror does not have"),
      int("impressions", "Impressions"),
      int("clicks", "Clicks (all)"),
      int("link_clicks", "Link clicks"),
      text("result_type", "Result", "What a result is, from the ad set's optimisation goal"),
      num("results", "Results", "As many as Meta counted of the result"),
      int("meta_conversions", "Conversions (Meta)", "Purchases, leads and registrations, as Meta counted them by its attribution"),
      num("meta_conversion_value", "Conversion value (Meta)", "What the dataset said they were worth"),
      int("visits", "Visits", "Visits to the landing pages from the ad, as Visits counted them. Empty when the results table cannot be read"),
      int("visitors", "Visitors", "Not to be added up over days: one person may visit on several"),
      int("conversions", "Conversions (Visits)", "On the day of the visit they came from"),
      num("revenue", "Revenue (Visits)", "In the row's currency"),
      { name: "revenue_other", type: "json", label: "Revenue in other currencies", description: "Sales in another currency than the row's, by currency, never added to its revenue" },
      { name: "in_mirror", type: "bool", required: true, default: true, label: "In the mirror", description: "Off for an ad Visits names that the mirror does not have" },
      time("built_at", "Built"),
    ],
    unique: [["ad_meta_id", "day"]],
    indexes: [["day"], ["client", "day"], ["account", "day"], ["campaign_meta_id", "day"], ["in_mirror"]],
    ...CLIENT_READS(CLIENT_TABLES.ma_daily),
  },
  {
    name: "ma_daily_days",
    label: "Days of spend and results",
    description: "Which days of Spend and results by day the sync service is to build again, and when each was built. The module's own bookkeeping.",
    fields: [
      { name: "day", type: "date", required: true, unique: true, label: "Day" },
      { name: "dirty", type: "bool", required: true, default: true, label: "To build", description: "Its figures changed since it was built" },
      { name: "periods_dirty", type: "bool", required: true, default: false, label: "Week and month to add up", description: "Built, and its week and month not yet added up again" },
      int("results_seen", "Results read", "The highest id of the Marketing module's results of the day that was read"),
      int("results_rows", "Results", "How many rows of the Marketing module's results the day had when built"),
      int("built_rows", "Rows", "How many rows it was built into"),
      time("built_at", "Built"),
    ],
    indexes: [["dirty", "day"], ["periods_dirty", "day"], ["results_seen"]],
    ...ADMIN,
  },
  {
    name: "ma_periods",
    label: "Spend and results by week and month",
    description:
      "Spend and results added up by week (from Monday) and calendar month, for each client, campaign, ad set and ad, with the cost per conversion and the " +
      "return on ad spend as Visits counts them and as Meta does, side by side. A row per currency.",
    fields: [
      { name: "period", type: "text", required: true, label: "Period", description: "week or month" },
      { name: "starts", type: "date", required: true, label: "From" },
      { name: "ends", type: "date", required: true, label: "To" },
      { name: "level", type: "text", required: true, label: "Of", description: "client, campaign, adset or ad" },
      { name: "group_key", type: "text", required: true, label: "Key", description: "The level, the client's or Meta's id, and the currency" },
      { name: "client", references: "ma_clients", label: "Client" },
      { name: "account", references: "ma_accounts", label: "Ad account" },
      text("meta_id", "Meta id", "The campaign's, ad set's or ad's. Empty for a client"),
      text("name", "Name", "As on its latest day"),
      text("currency", "Currency"),
      num("spend", "Spend"),
      int("impressions", "Impressions"),
      int("clicks", "Clicks (all)"),
      int("link_clicks", "Link clicks"),
      int("meta_conversions", "Conversions (Meta)"),
      num("meta_conversion_value", "Conversion value (Meta)"),
      int("visits", "Visits"),
      int("conversions", "Conversions (Visits)"),
      num("revenue", "Revenue (Visits)"),
      { name: "revenue_other", type: "json", label: "Revenue in other currencies" },
      num("cost_per_conversion", "Cost per conversion (Visits)", "Spend per conversion Visits counted"),
      num("meta_cost_per_conversion", "Cost per conversion (Meta)", "Spend per conversion Meta counted"),
      num("roas", "Return on ad spend (Visits)", "Revenue Visits counted, per unit spent"),
      num("meta_roas", "Return on ad spend (Meta)", "Conversion value Meta counted, per unit spent"),
      int("days", "Days", "Days of the period with a row"),
      time("built_at", "Built"),
    ],
    unique: [["period", "starts", "group_key"]],
    indexes: [["client", "period", "starts"], ["level", "period", "starts"], ["meta_id"]],
    ...CLIENT_READS(CLIENT_TABLES.ma_periods),
  },
  {
    name: "ma_landing_pages",
    label: "Landing pages",
    description:
      "Where each ad Meta still has sends people, the brief that page is of, and the brief's status on its property. " +
      "A problem says when an ad runs to a page that is not published, retired, refused or past its last day.",
    fields: [
      { name: "ad", references: "ma_ads", label: "Ad" },
      { name: "ad_meta_id", type: "text", required: true, unique: true, label: "Ad id" },
      text("ad_name", "Ad name"),
      text("ad_status", "Ad's status", "Meta's effective status"),
      { name: "client", references: "ma_clients", label: "Client" },
      { name: "account", references: "ma_accounts", label: "Ad account" },
      text("campaign_meta_id", "Campaign id"),
      text("address", "Sends to", "The landing address, without its query"),
      int("brief", "Brief", "The id of the brief in the Marketing module's briefs"),
      text("found_by", "Brief found by", "launch (the launch that made the ad), brief (the brief's ad ids) or address (its live address)"),
      text("brief_title", "Brief"),
      text("property_name", "Property"),
      text("application", "Application"),
      text("path", "Path"),
      text("brief_status", "Status on the property", "received, building, ready, published, refused or retired"),
      text("live_url", "Live address"),
      { name: "ends_on", type: "date", label: "Last day" },
      text("problem", "Problem"),
      time("checked_at", "Checked"),
    ],
    indexes: [["client"], ["brief"]],
    ...CLIENT_READS(CLIENT_TABLES.ma_landing_pages),
  },
  // Launches (MA6): a campaign, its ad sets and its ads as a draft in the module's tables, checked
  // by the module (the client's limits, the brief's landing page) and by Meta (`validate_only`)
  // before a person approves it (MA7).
  {
    name: "ma_launches",
    label: "Launches",
    description:
      "A new campaign, with its ad sets (Launch ad sets) and ads (Launch ads), as a draft. The launches service checks it against the client's limits " +
      "whenever it changes, and with Meta when \"Check with Meta\" is ticked. Nothing is sent to Meta to run until an admin approves it (the action " +
      "Approve launch); it is then made at Meta paused, and runs once an admin turns it on (Turn on launch).",
    fields: [
      { name: "name", type: "text", required: true, label: "Name", description: "The campaign's name at Meta" },
      { name: "client", references: "ma_clients", required: true, label: "Client" },
      { name: "account", references: "ma_accounts", required: true, label: "Ad account", description: "One of the client's ad accounts" },
      { name: "objective", type: "text", required: true, label: "Objective", description: `Meta's outcome objective: ${OBJECTIVES.join(", ")}` },
      { name: "special_ad_categories", type: "json", label: "Special ad categories", description: `For ads about ${SPECIAL_AD_CATEGORIES.join(", ")}; empty for none` },
      { name: "budget_level", type: "text", required: true, default: "adset", label: "Budget on", description: "campaign (Meta shares it among the ad sets, Advantage+ campaign budget) or adset (each ad set its own)" },
      cents("daily_budget", "Daily budget", "The campaign's, when the budget is on the campaign"),
      cents("lifetime_budget", "Lifetime budget", "The campaign's over its schedule, when the budget is on the campaign; needs an end"),
      text("bid_strategy", "Bid strategy", "The campaign's, when the budget is on the campaign: LOWEST_COST_WITHOUT_CAP (the default), COST_CAP, LOWEST_COST_WITH_BID_CAP or LOWEST_COST_WITH_MIN_ROAS"),
      time("start_time", "Starts", "Empty: when it is turned on"),
      time("end_time", "Ends", "Empty: runs until stopped. Needed with a lifetime budget"),
      { name: "status", type: "text", required: true, default: "draft", label: "Status", description: LAUNCH_STATES.join(", ") },
      text("held_because", "Held", "Why it cannot leave draft yet, like a brief whose landing page is not published"),
      { name: "problems", type: "json", label: "Problems", description: "What the module's checks found, here and on its ad sets and ads: errors stop it being approved, warnings do not" },
      { name: "check_requested", type: "bool", required: true, default: false, label: "Check with Meta", description: "Tick to have Meta check every part of it (creating nothing), and to make previews of its ads" },
      time("checked_at", "Checked with Meta"),
      text("check_result", "Meta's check", "What the last check with Meta came to; what Meta objected to is on the row it concerns"),
      { name: "meta_problems", type: "json", label: "Meta's objections", description: "What Meta said about the campaign at the last check" },
      { name: "approved_by", references: "users", label: "Approved by" },
      time("approved_at", "Approved"),
      text("approved_by_email", "Approver", "The email of the admin, or the client's person in the portal, who approved it, as the change log names them"),
      text("approved_version", "Approved version", "A fingerprint of what was approved: a change after it sends the launch back to draft"),
      // Publishing (MA7.3) and turning on (MA7.4).
      text("meta_id", "Campaign id", "Meta's id of its campaign, once made"),
      text("published_version", "Published version", "The fingerprint of what was last published in full"),
      time("published_at", "Published"),
      text("publish_result", "Publishing", "What publishing, or turning on, last came to"),
      time("turn_on_at", "Turn on at", "Set by the action Turn on: when the service turns it on"),
      { name: "turn_on_by", references: "users", label: "Turned on by" },
      text("turn_on_by_email", "Turned on by (email)"),
      time("turned_on_at", "Turned on"),
      text("refused", "Refused ads", "Its ads Meta's review refused, and why (MA7.6)"),
      text("notes", "Notes"),
      text("version", "Version", "A fingerprint of the launch as the module last checked it, which an approval in the portal names"),
    ],
    indexes: [["client"], ["account"], ["status"]],
    ...CLIENT_READS(CLIENT_TABLES.ma_launches),
  },
  {
    name: "ma_launch_adsets",
    label: "Launch ad sets",
    description: "The ad sets of a launch: who sees its ads, where, what Meta optimises for, and the budget when it is the ad set's.",
    fields: [
      { name: "launch", references: "ma_launches", required: true, label: "Launch" },
      { name: "name", type: "text", required: true, label: "Name" },
      { name: "locations", type: "json", label: "Locations", description: 'Meta\'s geo_locations: {"countries": ["DK"]}, or regions, cities and zips by the keys a targeting search gives' },
      { name: "age_min", type: "int", label: "From age", description: "18 to 65; empty for 18" },
      { name: "age_max", type: "int", label: "To age", description: "18 to 65; empty for 65 and over" },
      { name: "genders", type: "json", label: "Genders", description: "[1] men, [2] women; empty for all" },
      { name: "interests", type: "json", label: "Interests", description: 'Meta\'s interests, as a targeting search gives them: [{"id": "6003107902433", "name": "Football"}]' },
      { name: "advantage_audience", type: "bool", required: true, default: true, label: "Advantage+ audience", description: "Let Meta reach beyond the ages and interests given when it expects better results" },
      { name: "placements", type: "json", label: "Placements", description: `Empty for Advantage+ placements (all of them, Meta's choice). Or some of: ${Object.keys(PLACEMENTS).join(", ")}` },
      text("optimization_goal", "Optimisation goal", "What Meta optimises delivery for; empty for the objective's usual one"),
      { name: "dataset", references: "ma_assets", label: "Dataset", description: "For sales and leads: the client's dataset that Visits sends conversions to" },
      text("conversion_event", "Conversion event", "For sales and leads: PURCHASE, LEAD, COMPLETE_REGISTRATION, …"),
      cents("daily_budget", "Daily budget", "The ad set's, when the budget is on the ad sets"),
      cents("lifetime_budget", "Lifetime budget", "The ad set's over the launch's schedule, when the budget is on the ad sets"),
      text("bid_strategy", "Bid strategy", "The ad set's, when the budget is on the ad sets"),
      cents("bid_amount", "Bid or cost cap", "For a cost cap or bid cap strategy"),
      { name: "audience_low", type: "int", label: "Audience from", description: "Meta's estimate of the people it could reach, low end" },
      { name: "audience_high", type: "int", label: "Audience to", description: "Meta's estimate, high end" },
      time("estimated_at", "Estimated", "When Meta last estimated its audience"),
      { name: "meta_problems", type: "json", label: "Meta's objections", description: "What Meta said about it at the last check" },
      text("meta_id", "Ad set id", "Meta's id, once made"),
      text("published_version", "Published version", "A fingerprint of its targeting and goal as made at Meta"),
    ],
    indexes: [["launch"]],
    ...CLIENT_READS(CLIENT_TABLES.ma_launch_adsets),
  },
  {
    name: "ma_launch_ads",
    label: "Launch ads",
    description:
      "The ads of a launch: pictures or films from the media library, up to five primary texts, headlines and descriptions for Meta to combine, " +
      "the page and Instagram account they run as, and where they send people. Choose a brief for its landing page.",
    fields: [
      { name: "launch", references: "ma_launches", required: true, label: "Launch" },
      { name: "adset", references: "ma_launch_adsets", required: true, label: "Ad set", description: "One of the launch's ad sets" },
      { name: "name", type: "text", required: true, label: "Name" },
      { name: "media", type: "json", label: "Media", description: `The media library's files, by id: [12] or up to ${MAX_MEDIA} pictures, or one film` },
      { name: "primary_texts", type: "json", label: "Primary texts", description: `Up to ${MAX_TEXTS}: ["…", "…"]` },
      { name: "headlines", type: "json", label: "Headlines", description: `Up to ${MAX_TEXTS}` },
      { name: "descriptions", type: "json", label: "Descriptions", description: `Up to ${MAX_TEXTS}; may be empty` },
      text("call_to_action", "Call to action", "LEARN_MORE, SHOP_NOW, SIGN_UP, …; empty for LEARN_MORE"),
      { name: "page", references: "ma_assets", label: "Facebook page", description: "The client's page the ad runs as" },
      { name: "instagram", references: "ma_assets", label: "Instagram account", description: "The client's Instagram account, for Instagram placements; empty to run as the page there" },
      text("brief", "Brief", "The id of a brief in the Marketing module's briefs: its live address becomes the landing address"),
      text("landing_url", "Landing address", "Filled in from the brief when one is chosen"),
      text("url_tags", "URL tags", "Added to the landing address so Visits can tell which ad a visit came from. Set by the module; cannot be removed"),
      { name: "previews", type: "json", label: "Previews", description: "Meta's preview of the ad in each placement, from the last check" },
      { name: "meta_problems", type: "json", label: "Meta's objections", description: "What Meta said about it at the last check" },
      text("creative_meta_id", "Creative id", "Meta's id of its creative, once made"),
      text("meta_id", "Ad id", "Meta's id, once made. A change to its text or media makes a new ad"),
      text("published_version", "Published version", "A fingerprint of its text, media and landing address as made at Meta"),
      { name: "replaced_meta_ids", type: "json", label: "Replaced ads", description: "Meta's ids of the ads it replaced when its text or media changed, paused" },
      text("review_status", "Meta's review", "Its effective status at Meta, as the mirror last read it"),
      text("refused_because", "Why refused", "Meta's reasons, when its review refused the ad"),
    ],
    indexes: [["launch"], ["adset"]],
    ...CLIENT_READS(CLIENT_TABLES.ma_launch_ads),
  },
  // What a client's people do with a launch in the portal (MA11.3).
  {
    name: "ma_launch_reviews",
    label: "Launch reviews",
    description:
      "An approval or a comment on a launch by one of its client's people, in the client portal. The launches service approves the launch for an " +
      "approval, when the client approves in the portal and the person may approve, and the launch is as it was shown to them.",
    fields: [
      { name: "launch", references: "ma_launches", required: true, label: "Launch" },
      { name: "kind", type: "text", required: true, label: "Kind", description: REVIEW_KINDS.join(", ") },
      text("text", "Comment"),
      text("version", "Version", "The launch's version as it was shown; an approval of another version is refused"),
      { name: "by", references: "users", required: true, label: "By" },
      time("at", "At"),
      { name: "status", type: "text", default: "new", label: "Status", description: REVIEW_STATES.join(", ") },
      text("problem", "Problem", "Why an approval was refused"),
      text("by_email", "By (email)", "Filled by the launches service"),
      time("done_at", "Done"),
    ],
    indexes: [["launch"], ["status"]],
    ...ADMIN,
    ownership: REVIEWS_RULE,
  },
  {
    name: "ma_targeting_searches",
    label: "Targeting searches",
    description: "Searching Meta's interests and locations, for a launch ad set's targeting. Add a row with what to look for; the launches service writes what Meta has.",
    fields: [
      { name: "kind", type: "text", required: true, default: "interest", label: "Kind", description: "interest or location" },
      { name: "q", type: "text", required: true, label: "Looking for" },
      { name: "account", references: "ma_accounts", label: "Ad account", description: "Whose connection searches; any reachable one when empty" },
      { name: "status", type: "text", required: true, default: "wanted", label: "Status", description: "wanted, done or failed" },
      { name: "results", type: "json", label: "Found", description: "What Meta has, each ready to put in an ad set's interests or locations" },
      text("problem", "Problem"),
      time("searched_at", "Searched"),
    ],
    indexes: [["status"]],
    ...ADMIN,
  },
  // Changes an admin asks for through an agent (MA10.3): the agent's tools read the tables as the
  // run's caller, which hides the tokens, so the launches service makes the change and answers here.
  {
    name: "ma_requests",
    label: "Changes asked for",
    description:
      "Pausing, resuming, a new budget or a new end of a campaign, ad set or ad, asked for by an admin through an agent's Meta ads (manage) tools. " +
      "The launches service makes the change within seconds, as the action of the same name would, checked against the client's limits and logged in " +
      "Changes at Meta as the admin's. One not made within an hour of being asked is not made.",
    fields: [
      { name: "kind", type: "text", required: true, label: "Change", description: REQUEST_KINDS.join(", ") },
      { name: "meta_id", type: "text", required: true, label: "Meta id", description: "The campaign's, ad set's or ad's" },
      cents("daily_budget", "Daily budget", "For set_budget: the new daily budget"),
      cents("lifetime_budget", "Lifetime budget", "For set_budget: the new lifetime budget"),
      time("end_time", "Ends", "For set_end: the new end"),
      { name: "asked_by", references: "users", required: true, label: "Asked by" },
      { name: "asked_by_email", type: "text", required: true, label: "Asked by (email)", description: "The admin the change log names" },
      text("run", "Agent run", "The id of the run whose agent asked"),
      { name: "asked_at", type: "timestamp", required: true, label: "Asked" },
      { name: "status", type: "text", required: true, default: "wanted", label: "Status", description: REQUEST_STATES.join(", ") },
      { name: "result", type: "json", label: "Result", description: "What the change came to, as the action answers" },
      text("problem", "Problem", "Why it was refused, or what it waits for"),
      time("done_at", "Done"),
    ],
    indexes: [["status"]],
    ...ADMIN,
  },
  {
    name: "ma_changes",
    label: "Changes at Meta",
    description:
      "Every write the module sends to Meta, written before it is sent and completed after: what, for whom, the request (never a token), and Meta's answer. " +
      "A change left at \"sending\" or \"unknown\" may or may not have been made.",
    fields: [
      { name: "method", type: "text", required: true, label: "Method", description: "POST or DELETE" },
      { name: "path", type: "text", required: true, label: "Path" },
      text("account_meta_id", "Ad account", "The ad account's id, without act_"),
      text("object", "About", "What it is about: the media library's file, a part of a launch (launch 3 ad 7), a Meta id"),
      text("who", "For", "The person, or the module's service, it was sent for"),
      { name: "request", type: "json", label: "Request", description: "What was sent, without secrets; long values are kept as their length" },
      { name: "before", type: "json", label: "Before", description: "What the object was before, when the change is to one that exists" },
      { name: "after", type: "json", label: "After" },
      { name: "status", type: "text", required: true, label: "Status", description: "sending, done, refused (Meta said no: nothing was done), or unknown (no answer: it may have been done)" },
      text("meta_id", "Made", "The id of what it made, from Meta's answer"),
      { name: "response", type: "json", label: "Meta's answer" },
      { name: "error", type: "json", label: "Error", description: "Meta's error: its message, codes and trace id" },
      { name: "sent_at", type: "timestamp", required: true, label: "Sent" },
      time("ended_at", "Answered"),
    ],
    indexes: [["account_meta_id", "sent_at"], ["status"], ["object"]],
    ...ADMIN,
  },
  // Guidance (MA9): the rules the guidance service runs, and its weekly summaries.
  {
    name: "ma_rules",
    label: "Ad rules",
    description:
      "What the guidance service looks for, and raises an alert about. A row per kind for all clients is made with the kind's thresholds; " +
      "add a row of the same kind for one client to change its thresholds or switch it off for that client. Rules suggest: they never change an ad.",
    fields: [
      { name: "kind", type: "text", required: true, label: "Kind", description: "tired_creative, pacing, not_spending, cost_above_target, limited_learning, ad_refused, landing_page, or one the other services raise" },
      { name: "client", references: "ma_clients", label: "Client", description: "Empty for all clients" },
      { name: "enabled", type: "bool", required: true, default: true, label: "On", description: "Off raises nothing of this kind, and ends its open alerts. A kind another service raises is raised still" },
      { name: "email", type: "bool", required: true, default: true, label: "Email", description: "Whether its alerts are in the emails" },
      { name: "thresholds", type: "json", label: "Thresholds", description: "Numbers by name, like {\"days\": 3}. One left out is the all-clients row's, or the default" },
      text("about", "What it looks for"),
      text("problem", "Problem", "A threshold that is not a number; the default is used meanwhile"),
    ],
    indexes: [["kind"], ["client"]],
    ...ADMIN,
  },
  {
    name: "ma_summaries",
    label: "Weekly summaries",
    description: "Each client's week, Monday to Sunday, written on the Monday after: spend, conversions by Meta and by Visits, the campaigns that spent most, and the open alerts.",
    fields: [
      { name: "client", references: "ma_clients", required: true, label: "Client" },
      { name: "week", type: "date", required: true, label: "Week", description: "Its Monday" },
      { name: "ends", type: "date", label: "To" },
      { name: "figures", type: "json", label: "Figures", description: "The totals by currency, the five campaigns that spent most, and the open alerts" },
      text("subject", "Subject"),
      text("text", "Text"),
      text("html", "HTML"),
      { name: "status", type: "text", required: true, default: "written", label: "Status", description: "written (no trigger named to send it), sent, or failed" },
      time("written_at", "Written"),
      time("sent_at", "Sent"),
      text("problem", "Problem", "Why the trigger did not send it"),
    ],
    unique: [["client", "week"]],
    indexes: [["week"]],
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
      time("notified_at", "Told of", "When the guidance service sent it by email, or decided not to"),
      text("notified", "Email", "sent, or why it was not"),
    ],
    indexes: [["kind", "object"], ["client"], ["notified_at"]],
    ...CLIENT_READS(CLIENT_TABLES.ma_alerts),
  },
];

module.exports = { CLIENT_TABLES, REVIEW_KINDS, REVIEW_STATES, membersOf, OBJECTIVES, SPECIAL_AD_CATEGORIES, LAUNCH_STATES, REQUEST_KINDS, REQUEST_STATES, MAX_TEXTS, MAX_MEDIA, ASSET_KINDS, BREAKDOWNS, EVENTS, MEDIA_STORE, MEDIA_FOLDER, THUMBNAIL_FOLDER, UPLOAD_STATES, tables };
