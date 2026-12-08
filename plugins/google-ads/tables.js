// **The module's tables**: the agency's clients, the connections (one set of Google credentials
// each), the Google Ads accounts they reach, and alerts (TODO-google-ads GA3.1); and the mirror of
// each client account (GA4.1): its campaigns and what they are made of, Google's change history and
// recommendations. Every table is an admin's to read and write; the client portal's read rules come
// with the portal.
//
// Every mirror table has the same columns besides its own (`MIRRORED`): the account, Google's
// resource name (unique) and id, the whole row as Google gave it (`data`), whether Google still has
// it (`at_google`), and when it was last read and found gone. A parent is a reference and its
// resource name beside it (`campaign` and `campaign_resource`), so a row read before its parent is
// linked when the parent comes.
//
// Money is as Google gives it: **micros** (millionths of the currency's unit: 12.50 is 12500000), as
// integers, each beside its currency. Customer ids are text of ten digits, without dashes.

"use strict";

const ADMIN = { min_role_read: 1, min_role_write: 1 };

/** The kinds of credentials a connection holds (`ga_connections.kind`). */
const CONNECTION_KINDS = ["service_account", "refresh_token"];

/** What the health service writes of an account's billing (`ga_accounts.billing`). */
const BILLING = ["approved", "approved_held", "pending", "none"];

const text = (name, label, description) => ({ name, type: "text", label, ...(description ? { description } : {}) });
const time = (name, label, description) => ({ name, type: "timestamp", label, ...(description ? { description } : {}) });
const bool = (name, label, description) => ({ name, type: "bool", label, ...(description ? { description } : {}) });
const micros = (name, label, description) => ({ name, type: "int", label, description: `${description}, in micros of the currency (12.50 is 12500000)` });
const int = (name, label, description) => ({ name, type: "int", label, ...(description ? { description } : {}) });
const json = (name, label, description) => ({ name, type: "json", label, ...(description ? { description } : {}) });

/** The columns every mirror table has. */
const MIRRORED = [
  { name: "account", references: "ga_accounts", label: "Account" },
  text("customer_id", "Customer id"),
  { name: "resource_name", type: "text", required: true, unique: true, label: "Resource name", description: "Google's name for it: customers/<customer id>/<kind>/<id>" },
  text("google_id", "Google's id"),
  json("data", "As Google gave it", "The whole row as Google gave it, in Google's names"),
  { name: "at_google", type: "bool", required: true, default: true, label: "At Google", description: "Off when Google no longer has it; rows are never deleted" },
  time("read_at", "Last read"),
  time("gone_at", "Gone", "When it was found gone from Google"),
];

/** A parent: its reference, and its resource name, kept until the parent is in the mirror. */
const parent = (name, table, label) => [
  { name, references: table, label },
  text(`${name}_resource`, `${label}'s resource name`),
];

const statusFields = () => [
  text("status", "Status", "ENABLED, PAUSED or REMOVED: what was set"),
  text("primary_status", "Serving", "Google's word for whether it can serve: ELIGIBLE, LIMITED, PAUSED, NOT_ELIGIBLE, …"),
  json("primary_status_reasons", "Why", "Google's reasons for the serving status"),
];

const policyFields = () => [
  text("approval_status", "Approval", "APPROVED, APPROVED_LIMITED, AREA_OF_INTEREST_ONLY or DISAPPROVED"),
  text("review_status", "Review", "REVIEW_IN_PROGRESS, REVIEWED, UNDER_APPEAL or ELIGIBLE_MAY_SERVE"),
  json("policy_topics", "Policy topics", "Each policy Google found, its kind and its evidence"),
  text("refused_because", "Refused or limited because", "Google's policy findings in words; empty when nothing is wrong"),
];

/** A mirror table: the common columns, its own, and indexes on the account and its parents. */
function mirror(name, label, description, fields, more = {}) {
  const parents = fields.filter((f) => f.references).map((f) => [f.name]);
  return {
    name,
    label,
    description: `${description} Kept by the service sync; what Google no longer has is marked so, never deleted.`,
    fields: [...MIRRORED, ...fields],
    indexes: [["account", "at_google", "read_at"], ...parents, ...(more.indexes || [])],
    ...ADMIN,
  };
}

const mirrorTables = [
  mirror("ga_labels", "Google ads labels", "The labels of each account. Campaigns, ad groups, ads and keywords list theirs by resource name.", [
    text("name", "Name"),
    text("status", "Status"),
  ]),
  mirror("ga_conversion_actions", "Google ads conversion actions", "What each account counts as a conversion.", [
    text("name", "Name"),
    text("type", "Type", "UPLOAD_CLICKS is what Visits sends conversions to"),
    text("status", "Status"),
    text("category", "Category", "PURCHASE, SUBMIT_LEAD_FORM, …"),
    text("origin", "Origin"),
    bool("primary_for_goal", "Primary", "Whether campaigns bid on it"),
    bool("include_in_conversions_metric", "In conversions"),
    text("counting_type", "Counting", "ONE_PER_CLICK or MANY_PER_CLICK"),
    int("click_through_days", "Click window", "Days after a click a conversion is counted"),
    int("view_through_days", "View window", "Days after a view a conversion is counted"),
    text("owner_customer", "Owner", "The account that owns it, when that is a manager"),
  ]),
  mirror("ga_budgets", "Google ads budgets", "Campaign budgets, a shared budget once for all its campaigns.", [
    text("name", "Name"),
    text("status", "Status"),
    micros("amount_micros", "Amount", "The budget for each period"),
    text("currency", "Currency"),
    text("period", "Period", "DAILY, or CUSTOM_PERIOD"),
    text("delivery_method", "Delivery", "STANDARD or ACCELERATED"),
    bool("shared", "Shared", "Shared by several campaigns"),
    int("campaigns", "Campaigns", "How many campaigns use it"),
  ]),
  mirror("ga_bidding_strategies", "Google ads bidding strategies", "Portfolio bidding strategies, shared by campaigns. A campaign's own strategy is on the campaign.", [
    text("name", "Name"),
    text("type", "Type"),
    text("status", "Status"),
    micros("target_cpa_micros", "Target cost per conversion", "Its target cost per conversion, if it has one"),
    { name: "target_roas", type: "float", label: "Target return on ad spend" },
    text("currency", "Currency"),
    int("campaigns", "Campaigns", "How many campaigns use it"),
  ]),
  mirror("ga_campaigns", "Google ads campaigns", "Campaigns of every type, with their settings.", [
    text("name", "Name"),
    ...statusFields(),
    text("serving_status", "Serving status", "SERVING, NONE, ENDED, PENDING or SUSPENDED"),
    text("channel_type", "Type", "SEARCH, DISPLAY, PERFORMANCE_MAX, DEMAND_GEN, …"),
    text("channel_sub_type", "Subtype"),
    ...parent("budget", "ga_budgets", "Budget"),
    text("bidding_strategy_type", "Bidding", "MAXIMIZE_CONVERSIONS, TARGET_CPA, MANUAL_CPC, …"),
    text("bidding_status", "Bidding status", "Google's: LEARNING_NEW, LIMITED_BY_BUDGET, …"),
    ...parent("bidding_strategy", "ga_bidding_strategies", "Portfolio bidding strategy"),
    micros("target_cpa_micros", "Target cost per conversion", "Its own target, if it has one"),
    { name: "target_roas", type: "float", label: "Target return on ad spend", description: "Its own target, if it has one" },
    json("networks", "Networks", "Where it shows: google_search, search_partners, display, youtube"),
    text("start_date", "Start", "In the account's time zone"),
    text("end_date", "End", "In the account's time zone"),
    text("final_url_suffix", "Final URL suffix"),
    text("tracking_url_template", "Tracking template"),
    json("labels", "Labels", "Resource names of its labels (ga_labels)"),
    text("currency", "Currency"),
  ]),
  mirror("ga_ad_groups", "Google ads ad groups", "Ad groups of Search, Display and other campaigns.", [
    text("name", "Name"),
    ...statusFields(),
    text("type", "Type"),
    ...parent("campaign", "ga_campaigns", "Campaign"),
    micros("cpc_bid_micros", "Cost per click bid", "Its own bid per click"),
    micros("target_cpa_micros", "Target cost per conversion", "Its own target, if it has one"),
    { name: "target_roas", type: "float", label: "Target return on ad spend" },
    json("labels", "Labels"),
  ]),
  mirror("ga_asset_groups", "Google ads asset groups", "Performance Max asset groups, which stand where an ad group and its ads would.", [
    text("name", "Name"),
    ...statusFields(),
    ...parent("campaign", "ga_campaigns", "Campaign"),
    text("ad_strength", "Ad strength"),
    json("final_urls", "Final URLs"),
    text("final_url_suffix", "Final URL suffix"),
    text("path1", "Path 1"),
    text("path2", "Path 2"),
  ]),
  mirror("ga_ads", "Google ads ads", "Ads, with their text and Google's policy review, so a disapproved or limited ad says why.", [
    text("name", "Name"),
    text("type", "Type", "RESPONSIVE_SEARCH_AD, RESPONSIVE_DISPLAY_AD, …"),
    ...statusFields(),
    ...parent("ad_group", "ga_ad_groups", "Ad group"),
    ...parent("campaign", "ga_campaigns", "Campaign"),
    text("ad_strength", "Ad strength"),
    json("headlines", "Headlines", "Each with where it is pinned and Google's performance label"),
    json("descriptions", "Descriptions"),
    text("long_headline", "Long headline"),
    text("business_name", "Business name"),
    text("path1", "Path 1"),
    text("path2", "Path 2"),
    json("final_urls", "Final URLs"),
    text("final_url_suffix", "Final URL suffix"),
    text("tracking_url_template", "Tracking template"),
    ...policyFields(),
    bool("added_by_google", "Made by Google", "An ad Google made itself"),
    json("labels", "Labels"),
  ]),
  mirror("ga_keywords", "Google ads keywords", "Keywords of the ad groups, with their bids and quality score.", [
    text("text", "Keyword"),
    text("match_type", "Match type", "EXACT, PHRASE or BROAD"),
    ...statusFields(),
    ...parent("ad_group", "ga_ad_groups", "Ad group"),
    ...parent("campaign", "ga_campaigns", "Campaign"),
    text("system_serving_status", "Google's serving", "ELIGIBLE, or RARELY_SERVED for low search volume"),
    text("approval_status", "Approval"),
    text("refused_because", "Refused because"),
    micros("cpc_bid_micros", "Cost per click bid", "Its own bid"),
    micros("effective_cpc_bid_micros", "Bid used", "The bid that applies"),
    int("quality_score", "Quality score", "1 to 10, empty when Google has too little data"),
    text("ad_relevance", "Ad relevance", "BELOW_AVERAGE, AVERAGE or ABOVE_AVERAGE"),
    text("landing_page_experience", "Landing page experience"),
    text("expected_ctr", "Expected click-through rate"),
    micros("first_page_cpc_micros", "First page bid", "Google's estimate of the bid to show on the first page"),
    micros("top_of_page_cpc_micros", "Top of page bid", "Google's estimate of the bid to show above the results"),
    json("final_urls", "Final URLs"),
    json("labels", "Labels"),
  ]),
  mirror("ga_shared_sets", "Google ads shared lists", "Lists shared by campaigns: negative keyword lists, and other kinds.", [
    text("name", "Name"),
    text("type", "Type", "NEGATIVE_KEYWORDS, ACCOUNT_LEVEL_NEGATIVE_KEYWORDS, NEGATIVE_PLACEMENTS, …"),
    text("status", "Status"),
    int("members", "Members"),
    int("campaigns", "Campaigns", "How many campaigns use it"),
  ]),
  mirror("ga_shared_set_campaigns", "Google ads shared list campaigns", "Which campaigns use each shared list.", [
    ...parent("shared_set", "ga_shared_sets", "List"),
    ...parent("campaign", "ga_campaigns", "Campaign"),
    text("status", "Status"),
  ]),
  mirror("ga_negatives", "Google ads negative keywords", "Negative keywords, of an ad group, a campaign, or a shared list.", [
    text("level", "Of", "ad_group, campaign or list"),
    text("text", "Keyword"),
    text("match_type", "Match type"),
    text("status", "Status"),
    ...parent("ad_group", "ga_ad_groups", "Ad group"),
    ...parent("campaign", "ga_campaigns", "Campaign"),
    ...parent("shared_set", "ga_shared_sets", "List"),
  ]),
  mirror("ga_assets", "Google ads assets", "Assets: text, pictures, YouTube videos, sitelinks, callouts, structured snippets and more. Where each is used is in ga_asset_links.", [
    text("name", "Name"),
    text("type", "Type", "TEXT, IMAGE, YOUTUBE_VIDEO, SITELINK, CALLOUT, STRUCTURED_SNIPPET, …"),
    text("source", "Source", "ADVERTISER, or AUTOMATICALLY_CREATED by Google"),
    text("text", "Text", "A text asset's text, a sitelink's link text, a callout, a snippet's header, a video's title"),
    json("final_urls", "Final URLs"),
    text("image_url", "Picture", "Where Google keeps the picture"),
    int("width", "Width"),
    int("height", "Height"),
    int("file_size", "Size"),
    text("mime_type", "Format"),
    text("youtube_video_id", "YouTube video"),
    ...policyFields(),
  ]),
  mirror("ga_asset_links", "Google ads asset links", "Where each asset is used, and how it does: on the account, a campaign, an ad group, an asset group or an ad.", [
    text("level", "Used on", "account, campaign, ad_group, asset_group or ad"),
    ...parent("asset", "ga_assets", "Asset"),
    ...parent("campaign", "ga_campaigns", "Campaign"),
    ...parent("ad_group", "ga_ad_groups", "Ad group"),
    ...parent("asset_group", "ga_asset_groups", "Asset group"),
    ...parent("ad", "ga_ads", "Ad"),
    text("field_type", "As", "HEADLINE, DESCRIPTION, MARKETING_IMAGE, SITELINK, …"),
    text("status", "Status"),
    text("primary_status", "Serving"),
    text("source", "Source"),
    text("pinned_field", "Pinned", "Where an ad's text is pinned"),
    text("performance_label", "Performance", "Google's label for an ad's asset: PENDING, LEARNING, LOW, GOOD or BEST"),
  ]),
  mirror("ga_recommendations", "Google ads recommendations", "Google's recommendations for each account, shown and never applied here.", [
    text("type", "Type"),
    ...parent("campaign", "ga_campaigns", "Campaign"),
    ...parent("ad_group", "ga_ad_groups", "Ad group"),
    ...parent("budget", "ga_budgets", "Budget"),
    json("campaigns", "Campaigns", "Resource names of the campaigns it is about"),
    bool("dismissed", "Dismissed"),
    json("impact", "Impact", "Google's estimate of what it would change"),
  ]),
];

/** The mirror tables' names, in the order a whole read fills them. */
const MIRROR_TABLES = mirrorTables.map((t) => t.name);

const tables = [
  {
    name: "ga_clients",
    label: "Google ads clients",
    description: "The agency's clients: one per customer whose Google ads it runs, with the limits nothing it publishes may pass.",
    fields: [
      { name: "name", type: "text", required: true, unique: true, label: "Name" },
      text("contact", "Contact", "Who to ask, and how"),
      text("currency", "Currency", "The limits' currency, like GBP. Nothing is launched from an account in another currency, since the limits could not be applied"),
      micros("monthly_spend_limit_micros", "Monthly spend limit", "The most all of the client's ads may spend in a calendar month"),
      micros("daily_budget_limit_micros", "Daily budget limit", "The largest daily budget of one campaign"),
      micros("target_cpa_micros", "Target cost per conversion", "What a conversion (a sale, a lead) should cost at most"),
      { name: "target_roas", type: "float", label: "Target return on ad spend", description: "Conversion value per unit spent, like 4 for 400%" },
      text("brand_terms", "Brand terms", "The client's own names and brands, one per line: searches for them are kept apart from the rest"),
      text("notes", "Notes"),
    ],
    ...ADMIN,
  },
  {
    name: "ga_connections",
    label: "Google ads connections",
    description:
      "One set of Google credentials each: best a service account's JSON key, the service account added as a user of the agency's manager account. " +
      "Add one, and the module lists the Google Ads accounts it reaches.",
    fields: [
      { name: "name", type: "text", required: true, unique: true, label: "Name" },
      {
        name: "credentials", secret: true, label: "Key or refresh token",
        description: "Kept secret. The whole JSON key file of the service account, or a person's refresh token (which needs the OAuth client in the module's settings)",
      },
      { name: "enabled", type: "bool", required: true, default: true, label: "Enabled" },
      { name: "discover", type: "bool", required: true, default: true, label: "Look again", description: "Tick to list the accounts it reaches now, not at the next daily check" },
      text("kind", "Kind", CONNECTION_KINDS.join(" or ")),
      text("google_user", "Google user", "The service account's email; empty for a person's refresh token"),
      { name: "scopes", type: "json", label: "Scopes", description: "What Google lets its tokens do" },
      time("checked_at", "Last checked"),
      time("discovered_at", "Last listed", "When the accounts it reaches were last listed"),
      text("problem", "Problem", "What is wrong with it, or what it cannot do"),
    ],
    ...ADMIN,
  },
  {
    name: "ga_accounts",
    label: "Google Ads accounts",
    description:
      "The Google Ads accounts the connections reach, managers and their client accounts. Give each client account the client it belongs to; " +
      "an account with no client is left alone, and a manager account never has one.",
    fields: [
      { name: "customer_id", type: "text", required: true, unique: true, label: "Customer id", description: "Ten digits, without dashes" },
      text("name", "Name"),
      { name: "client", references: "ga_clients", label: "Client" },
      { name: "connection", references: "ga_connections", label: "Connection", description: "The connection its calls use" },
      text("login_customer_id", "Reached through", "The manager account its calls go through (login-customer-id); empty when the connection reaches it directly"),
      text("manager_customer_id", "Manager", "The manager account it is linked under; empty for an account the connection reaches directly"),
      bool("is_manager", "Manager account", "A manager account has no ads of its own"),
      text("currency", "Currency"),
      text("time_zone", "Time zone", "Google reports by day in this time zone"),
      text("status", "Status", "Google's: ENABLED, SUSPENDED, CANCELED or CLOSED, or NOT_ENABLED for one Google has not opened"),
      bool("hidden", "Hidden", "Hidden in the manager's account list"),
      bool("test_account", "Test account"),
      bool("auto_tagging", "Auto-tagging", "Visits needs it on, for the gclid"),
      text("tracking_url_template", "Tracking template", "The account's own, if it has one"),
      text("final_url_suffix", "Final URL suffix", "The account's own, if it has one"),
      { name: "auto_applied_recommendations", type: "json", label: "Auto-applied recommendations", description: "Google's recommendations it applies by itself, which change campaigns without a person here" },
      text("billing", "Billing", `${BILLING.join(", ")}; empty when not read (an account without a client) or when Google would not say`),
      { name: "reachable", type: "bool", required: true, default: true, label: "Reachable", description: "Whether the connection still reaches it" },
      text("problem", "Problem", "What is wrong with it, as the health service last saw"),
      time("seen_at", "Last seen", "When the connection last listed it"),
      time("checked_at", "Last read", "When its settings and billing were last read (accounts with a client only)"),
      time("mirrored_at", "Mirrored", "When the last read of its campaigns started"),
      time("mirror_full_at", "Mirrored in full", "When the last whole read of its campaigns started"),
      text("mirror_problem", "Mirror problem", "Why its campaigns could not be read, or what of them could not"),
      text("mirror_changes_to", "Changes read to", "Google's change list was read up to this time, on the account's clock"),
      text("history_to", "History read to", "Google's change history was read up to this time, on the account's clock"),
      { name: "mirror_job", type: "json", label: "Read in progress", description: "How far a whole read has gone, so it goes on after a restart" },
    ],
    indexes: [["client"], ["connection"]],
    ...ADMIN,
  },
  {
    name: "ga_alerts",
    label: "Google ads alerts",
    description: "What needs a person's attention. An alert ends by itself when the problem goes; dismiss one you have dealt with.",
    fields: [
      { name: "client", references: "ga_clients", label: "Client" },
      { name: "connection", references: "ga_connections", label: "Connection" },
      { name: "account", references: "ga_accounts", label: "Account" },
      { name: "kind", type: "text", required: true, label: "Kind" },
      { name: "object", type: "text", required: true, label: "About", description: "The customer id, or the connection (connection:<id>), it is about" },
      { name: "message", type: "text", required: true, label: "What was seen" },
      { name: "details", type: "json", label: "Details" },
      { name: "raised_at", type: "timestamp", required: true, label: "Raised" },
      time("resolved_at", "Ended", "When the problem was no longer seen"),
      { name: "dismissed", type: "bool", required: true, default: false, label: "Dismissed" },
      { name: "seen_by", references: "users", label: "Seen by" },
      time("notified_at", "Told of", "When it was sent by email, or decided not to be"),
      text("notified", "Email", "sent, or why it was not"),
    ],
    indexes: [["kind", "object"], ["client"], ["notified_at"]],
    ...ADMIN,
  },
  ...mirrorTables,
  {
    name: "ga_changes",
    label: "Google ads changes",
    description:
      "Changes to the accounts: those Google's change history shows that this module did not make (in the Google Ads web interface, by Google's auto-applied recommendations, by another tool), " +
      "with who made them as Google says. Google keeps 30 days of history and leaves out Google Ads Editor's changes.",
    fields: [
      { name: "account", references: "ga_accounts", label: "Account" },
      text("customer_id", "Customer id"),
      { name: "origin", type: "text", required: true, label: "Made", description: "outside: not by this module" },
      text("object", "About", "The resource name of what was changed"),
      text("resource_type", "Kind", "CAMPAIGN, AD_GROUP, AD_GROUP_AD, CAMPAIGN_BUDGET, …"),
      text("operation", "Change", "CREATE, UPDATE or REMOVE"),
      text("who", "By", "Who made it, as Google says: a person's email, or empty"),
      text("client_type", "From", "Google's word for where it was made: GOOGLE_ADS_WEB_CLIENT, GOOGLE_ADS_RECOMMENDATIONS, GOOGLE_ADS_API, …"),
      text("changed_fields", "Fields", "The fields changed, with commas between"),
      json("before", "Before"),
      json("after", "After"),
      text("campaign_resource", "Campaign", "The resource name of the campaign it is in"),
      text("ad_group_resource", "Ad group", "The resource name of the ad group it is in"),
      { name: "event", type: "text", unique: true, label: "Google's event", description: "The change history event's resource name" },
      { name: "changed_at", type: "timestamp", required: true, label: "When" },
    ],
    indexes: [["account", "changed_at"], ["object"]],
    ...ADMIN,
  },
];

module.exports = { CONNECTION_KINDS, BILLING, MIRROR_TABLES, tables };
