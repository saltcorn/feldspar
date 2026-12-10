// **The module's tables**: the agency's clients, the connections (one set of Google credentials
// each), the Google Ads accounts they reach, and alerts (TODO-google-ads GA3.1); and the mirror of
// each client account (GA4.1): its campaigns and what they are made of, Google's change history and
// recommendations; results by day (GA5); and the media library (GA6): pictures and logos in a file
// store, their uploads to accounts as image assets, imports, and YouTube videos; launches; and help
// for planning (GA14): keyword searches and each client's keyword ideas; and the changes an admin
// asks an agent for (GA15), made by the service launches; and the client portal's (GA16): each
// client's people, and their approvals and comments on its launches. Every table is an admin's to
// read and write. The ones about a client's own ads also have a read rule (GA16.2): the people
// `ga_client_users` names for the client read its rows in the client portal, and nothing else. A
// rule is the table's creation's: a table made before it gets none, and the README gives each.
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

/**
 * The read rule of a table about a client's ads (GA16.2), as Meta ads' MA11.2: a user
 * `ga_client_users` names for the row's client reads it. `path` is the keys from the row to its
 * client, each followed by Ⱶ (`clientⱵ`, `accountⱵclientⱵ`, `launchⱵclientⱵ`), and empty for the
 * client itself. Writes stay an admin's.
 */
const membersOf = (path) => `_read && ${path}ga_client_usersↃclient.some(u => u.member === user.id)`;

/** The tables a client's people read in the portal, and the keys from each row to its client. */
const CLIENT_TABLES = {
  ga_clients: "",
  ga_campaigns: "accountⱵclientⱵ",
  ga_ads: "accountⱵclientⱵ",
  ga_asset_groups: "accountⱵclientⱵ",
  ga_assets: "accountⱵclientⱵ",
  ga_asset_links: "accountⱵclientⱵ",
  ga_daily: "clientⱵ",
  ga_periods: "clientⱵ",
  ga_landing_pages: "clientⱵ",
  ga_media: "clientⱵ",
  ga_videos: "clientⱵ",
  ga_launches: "clientⱵ",
  ga_launch_groups: "launchⱵclientⱵ",
  ga_launch_ads: "launchⱵclientⱵ",
  ga_launch_keywords: "launchⱵclientⱵ",
  ga_launch_assets: "launchⱵclientⱵ",
  ga_alerts: "clientⱵ",
};

/** What a client's person does with a launch in the portal (`ga_launch_reviews.kind`), and what the
 * service launches makes of it. */
const REVIEW_KINDS = ["approve", "comment"];
const REVIEW_STATES = ["new", "done", "refused"];

/**
 * `ga_launch_reviews`' rule: the client's people read the reviews of its launches, and add their
 * own, an approval only with "may approve".
 */
const REVIEWS_RULE =
  "launchⱵclientⱵga_client_usersↃclient.some(u => u.member === user.id && " +
  '(_read || (_insert && by === user.id && (kind === "comment" || u.may_approve === true))))';

/** `ga_client_users`' rule: a person reads their own rows. */
const CLIENT_USERS_RULE = "_read && member === user.id";

/** Where the media library keeps its files (§15.1d): a store of this name is made on install when
 * there is none, on the data directory; make one of the name first to keep them elsewhere. */
const MEDIA_STORE = "google-ads-media";
const MEDIA_FOLDER = "media";

/** What an upload of a picture to an account (`ga_media_uploads.status`) goes through. */
const UPLOAD_STATES = ["wanted", "ready", "failed"];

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
const float = (name, label, description) => ({ name, type: "float", label, ...(description ? { description } : {}) });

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
    // Written by the service tracking (GA7.4), not the mirror.
    text("last_conversion_date", "Last conversion", "The day of the last conversion it counted, in the account's time zone (the service tracking)"),
    text("last_received_at", "Last received", "When Google last received a conversion for it, on the account's clock: for an import from clicks, when Visits last sent one (the service tracking)"),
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
    // Written by the service tracking (GA7), not the mirror.
    text("tracking_problem", "Tracking problem", "What keeps Visits from telling its visits apart: its final URL suffix (its own or the account's), its tracking template, or an ad's or asset group's own (the service tracking)"),
    json("bids_on", "Bids on", "The names of the conversion actions its bidding counts, from its goals (the service tracking)"),
    json("conversions_30d", "Conversions in 30 days", "All conversions of each action in the last 30 days, by action name (the service tracking)"),
    text("conversions_note", "Conversions", "What it bids on and when each last received a conversion, in a sentence (the service tracking)"),
    text("conversion_problem", "Conversion problem", "Bidding on conversions with no action to bid on, or on one that received nothing lately (the service tracking)"),
    text("stage_suggestion", "Stage to bid on", "For a client with stages (ga_clients.conversion_stages): which one to make primary for it (the service tracking)"),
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
  mirror(
    "ga_account_exclusions",
    "Google ads account exclusions",
    "What each account's ads are never shown beside, in any campaign: content labels (sensitive content), sites, YouTube channels and placement exclusion lists.",
    [
      text("type", "Type", "CONTENT_LABEL, PLACEMENT, YOUTUBE_CHANNEL, PLACEMENT_LIST, …"),
      text("content_label", "Content", "Google's content label, like SEXUALLY_SUGGESTIVE or TRAGEDY"),
      text("placement", "Site", "A site or app placement, by its address"),
      text("youtube_channel", "YouTube channel", "A YouTube channel's id"),
      text("placement_list", "Exclusion list", "A placement exclusion list's resource name"),
    ],
  ),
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
  // Which conversion actions each campaign bids on (GA7.4): its goals by category and origin, its
  // goal config (the account's goals or its own, and a custom goal), and the custom goals.
  mirror("ga_custom_goals", "Google ads custom goals", "Custom conversion goals: the conversion actions a campaign using one bids on, primary or not.", [
    text("name", "Name"),
    text("status", "Status"),
    json("conversion_actions", "Conversion actions", "Their resource names"),
  ]),
  mirror("ga_campaign_goals", "Google ads campaign goals", "Each campaign's conversion goals: whether it bids on the primary actions of a category and origin.", [
    ...parent("campaign", "ga_campaigns", "Campaign"),
    text("category", "Category", "PURCHASE, SUBMIT_LEAD_FORM, …"),
    text("origin", "Origin", "WEBSITE, CALL_FROM_ADS, …"),
    bool("biddable", "Bid on", "Whether the campaign bids on this category and origin's primary actions"),
  ]),
  mirror("ga_goal_configs", "Google ads goal configs", "Whether each campaign uses the account's goals or its own, and its custom goal.", [
    ...parent("campaign", "ga_campaigns", "Campaign"),
    text("goal_config_level", "Goals", "CUSTOMER: the account's; CAMPAIGN: its own"),
    ...parent("custom_goal", "ga_custom_goals", "Custom goal"),
  ]),
];

/**
 * The columns every performance table starts with: the account, its client and customer id, the
 * platform (decision 8: `google`, beside Meta's in the marketing application), the account's day
 * and time zone, the currency, and a key that is the row's within its day.
 */
const PERFORMANCE = [
  { name: "account", references: "ga_accounts", required: true, label: "Account" },
  { name: "client", references: "ga_clients", label: "Client" },
  text("customer_id", "Customer id"),
  { name: "platform", type: "text", required: true, default: "google", label: "Platform", description: "google: the same column as other ads modules' results have" },
  { name: "day", type: "date", required: true, label: "Day", description: "The account's day, in its time zone, as Google reports it" },
  text("time_zone", "Time zone", "The account's, whose days these are"),
  text("currency", "Currency", "The account's. Rows of different currencies are never added up"),
  { name: "row_key", type: "text", required: true, unique: true, label: "Key", description: "What the row is of: the account, the day and Google's ids" },
];

const FIGURES = [
  micros("cost_micros", "Cost", "What it cost"),
  int("impressions", "Impressions"),
  int("clicks", "Clicks"),
];
const CONVERSIONS = [
  float("conversions", "Conversions", "Of the actions included in conversions, counted on the day of the click, as Google bids on them"),
  float("conversions_value", "Conversion value", "What those were worth, in the currency's unit"),
];
const readAt = () => time("read_at", "Last read", "When it was last read from Google");

/** A performance table: replaced day by day from Google's reports, never edited by hand. */
const performance = (name, label, description, fields, indexes = []) => ({
  name,
  label,
  description: `${description} Read again while Google may still change it (late conversions); a row Google no longer gives is deleted.`,
  fields: [...PERFORMANCE, ...fields, readAt()],
  indexes: [["account", "day"], ["client", "day"], ...indexes],
  ...ADMIN,
});

const performanceTables = [
  performance(
    "ga_insights",
    "Google ads results by day",
    "What each ad cost and did, one row per ad, day and network; Performance Max by asset group (it has no ads), its networks together.",
    [
      text("level", "Of", "ad, or asset_group for Performance Max"),
      text("network", "Network", "SEARCH, SEARCH_PARTNERS, CONTENT (Display), YOUTUBE, …; empty for an asset group's, which are all networks together"),
      { name: "campaign", references: "ga_campaigns", label: "Campaign" },
      { name: "ad_group", references: "ga_ad_groups", label: "Ad group" },
      { name: "asset_group", references: "ga_asset_groups", label: "Asset group" },
      { name: "ad", references: "ga_ads", label: "Ad", description: "Empty until the mirror has the ad; the ids beside it are always there" },
      text("campaign_id", "Campaign id", "Google's, as in the Marketing module's results (utm_id)"),
      text("group_id", "Group id", "The ad group's id (utm_term) or the asset group's"),
      text("ad_id", "Ad id", "Google's, as in the Marketing module's results (utm_content); empty for an asset group's row"),
      ...FIGURES,
      int("interactions", "Interactions", "Clicks, video views and other engagements, by the ad's format"),
      ...CONVERSIONS,
      float("all_conversions", "All conversions", "Of every action, secondary ones too"),
      float("all_conversions_value", "All conversions' value"),
      int("video_views", "Video views", "TrueView views of video ads"),
    ],
    [["campaign", "day"], ["ad"], ["asset_group"]],
  ),
  performance(
    "ga_campaign_days",
    "Google ads campaigns by day",
    "Each campaign's day: what it cost and did, and its impression share, what it lost to its budget and to its ad rank, on Search and on Display apart.",
    [
      { name: "campaign", references: "ga_campaigns", label: "Campaign" },
      text("campaign_id", "Campaign id"),
      text("channel_type", "Type", "SEARCH, DISPLAY, PERFORMANCE_MAX, …"),
      ...FIGURES,
      ...CONVERSIONS,
      float("search_impression_share", "Search impression share", "Of the times its ads could have shown on Search, the share they did, 0 to 1; Google gives under 10% as 0.0999"),
      float("search_budget_lost_impression_share", "Search share lost to budget", "Google gives over 90% as 0.9001"),
      float("search_rank_lost_impression_share", "Search share lost to rank"),
      float("display_impression_share", "Display impression share"),
      float("display_budget_lost_impression_share", "Display share lost to budget"),
      float("display_rank_lost_impression_share", "Display share lost to rank"),
      bool("budget_limited", "Limited by budget", "It lost impressions to its budget that day, on Search or Display"),
    ],
    [["campaign", "day"]],
  ),
  performance(
    "ga_keyword_days",
    "Google ads keywords by day",
    "Each keyword's day: what it cost and did, and its quality score as it was that day.",
    [
      { name: "keyword", references: "ga_keywords", label: "Keyword" },
      { name: "ad_group", references: "ga_ad_groups", label: "Ad group" },
      { name: "campaign", references: "ga_campaigns", label: "Campaign" },
      text("keyword_id", "Keyword id", "Google's criterion id"),
      text("group_id", "Ad group id"),
      text("campaign_id", "Campaign id"),
      text("text", "Keyword"),
      text("match_type", "Match type"),
      ...FIGURES,
      ...CONVERSIONS,
      int("quality_score", "Quality score", "1 to 10, as it was that day; empty when Google had too little data"),
      text("ad_relevance", "Ad relevance", "BELOW_AVERAGE, AVERAGE or ABOVE_AVERAGE, that day"),
      text("landing_page_experience", "Landing page experience", "That day"),
      text("expected_ctr", "Expected click-through rate", "That day"),
    ],
    [["keyword", "day"], ["campaign", "day"]],
  ),
  performance(
    "ga_search_terms",
    "Google ads search terms",
    "What people searched for when an ad showed, by day, ad group and the keyword it matched, and whether it is a keyword or a negative already. " +
      "Google leaves out terms too few people searched for, for their privacy, so the terms add up to less than the ad group.",
    [
      text("search_term", "Search term"),
      text("status", "Status", "ADDED (a keyword), EXCLUDED (a negative), ADDED_EXCLUDED or NONE"),
      { name: "campaign", references: "ga_campaigns", label: "Campaign" },
      { name: "ad_group", references: "ga_ad_groups", label: "Ad group" },
      { name: "keyword", references: "ga_keywords", label: "Keyword", description: "The keyword it matched" },
      text("campaign_id", "Campaign id"),
      text("group_id", "Ad group id"),
      text("keyword_id", "Keyword id"),
      text("keyword_text", "Keyword text"),
      text("match_type", "Match type", "The matched keyword's"),
      ...FIGURES,
      ...CONVERSIONS,
    ],
    [["ad_group", "day"], ["search_term"]],
  ),
];

/** The performance tables' names. */
const PERFORMANCE_TABLES = performanceTables.map((t) => t.name);

// Results next to spend (GA12): what each ad or asset group cost beside what its visitors did, from
// the results by day and the Marketing module's results, in plain columns. Written by the service
// insights (`daily.js`). `ga_daily` has the columns every ads module's daily table shares (decision
// 8, the proposal's §9.1), then Google's own.
const dailyTables = [
  {
    name: "ga_daily",
    label: "Google ads spend and results by day",
    description:
      "What each ad (or Performance Max asset group) cost at Google beside what its visitors did on the landing pages, as Visits counted them: one row per ad and day, " +
      "its networks together. Joined on the ad id (or asset group id) and the day, which is the account's for Google and UTC for Visits. " +
      "Its first columns are those every ads module's daily table has, so Meta's and Google's read as one dataset. Group by the ids: names are as they were when the day was built.",
    fields: [
      { name: "platform", type: "text", required: true, default: "google", label: "Platform", description: "google" },
      { name: "client", references: "ga_clients", label: "Client" },
      { name: "account", references: "ga_accounts", label: "Account", description: "Empty for an ad Visits names that neither the mirror nor the results have" },
      text("account_currency", "Currency", "The account's: spend, and the revenue beside it"),
      text("account_time_zone", "Time zone", "The account's, whose days Google's figures are in"),
      text("campaign_id", "Campaign id", "Google's"),
      text("campaign_name", "Campaign name"),
      text("group_id", "Group id", "The ad group's, or the asset group's for Performance Max"),
      text("group_name", "Group name"),
      text("ad_id", "Ad id", "Google's; empty for an asset group's row"),
      text("ad_name", "Ad name"),
      { name: "day", type: "date", required: true, label: "Day" },
      float("spend", "Spend", "In the currency's unit (12.34). Empty for an ad the module knows nothing of but Visits' visits"),
      int("impressions", "Impressions"),
      int("clicks", "Clicks"),
      int("link_clicks", "Link clicks", "Google's clicks, which go to the landing page"),
      float("platform_conversions", "Conversions (Google)", "Of the actions included in conversions, by Google's attribution, on the day of the click"),
      float("platform_conversion_value", "Conversion value (Google)"),
      int("visits", "Visits", "Visits to the landing pages from the ad, as Visits counted them. Empty when the results table cannot be read"),
      int("conversions", "Conversions (Visits)", "On the day of the visit they came from"),
      float("revenue", "Revenue (Visits)", "In the row's currency"),
      json("revenue_other", "Revenue in other currencies", "Sales in another currency than the row's, by currency, never added to its revenue"),
      { name: "in_mirror", type: "bool", required: true, default: true, label: "In the mirror", description: "Off for an ad or asset group Visits names that the mirror does not have" },
      text("landing_page", "Landing page", "Where its visitors landed, as Visits saw it, or else its final URL"),
      int("brief", "Brief", "The id of the brief in the Marketing module's briefs that page is of"),
      // Google's own.
      { name: "row_key", type: "text", required: true, unique: true, label: "Key", description: "ad or asset_group, Google's id, and the day" },
      text("level", "Of", "ad, or asset_group for Performance Max"),
      text("customer_id", "Customer id"),
      text("channel_type", "Type", "The campaign's: SEARCH, DISPLAY, PERFORMANCE_MAX, DEMAND_GEN, …"),
      { name: "campaign", references: "ga_campaigns", label: "Campaign" },
      { name: "ad_group", references: "ga_ad_groups", label: "Ad group" },
      { name: "asset_group", references: "ga_asset_groups", label: "Asset group" },
      { name: "ad", references: "ga_ads", label: "Ad" },
      micros("cost_micros", "Cost", "Google's figure"),
      text("network", "Network", "The one network it cost on, or empty when several (see Networks) or an asset group's"),
      json("networks", "Networks", "Cost, impressions and clicks on each network: SEARCH, SEARCH_PARTNERS, CONTENT, YOUTUBE, …"),
      int("interactions", "Interactions"),
      int("video_views", "Video views"),
      float("all_conversions", "All conversions (Google)", "Of every action, secondary ones too"),
      float("all_conversions_value", "All conversions' value (Google)"),
      int("visitors", "Visitors", "Not to be added up over days: one person may visit on several"),
      time("built_at", "Built"),
    ],
    indexes: [["day"], ["client", "day"], ["account", "day"], ["campaign_id", "day"], ["group_id", "day"], ["in_mirror"]],
    ...ADMIN,
  },
  {
    name: "ga_daily_days",
    label: "Days of Google ads spend and results",
    description: "Which days of Google ads spend and results by day the service insights is to build again, and when each was built. The module's own bookkeeping.",
    fields: [
      { name: "day", type: "date", required: true, unique: true, label: "Day" },
      { name: "dirty", type: "bool", required: true, default: true, label: "To build", description: "Its figures changed since it was built" },
      { name: "periods_dirty", type: "bool", required: true, default: false, label: "Week and month to add up", description: "Built, and its week and month not yet added up again" },
      int("results_seen", "Results read", "The highest id of the Marketing module's results of the day that was read"),
      int("param_results_seen", "Results by parameter read", "The highest id of its results by URL parameter of the day that was read"),
      int("results_rows", "Results", "How many rows of the Marketing module's results the day had when built"),
      int("param_results_rows", "Results by parameter", "How many rows of its results by URL parameter the day had when built"),
      int("built_rows", "Rows", "How many rows it was built into"),
      time("built_at", "Built"),
    ],
    indexes: [["dirty", "day"], ["periods_dirty", "day"], ["results_seen"], ["param_results_seen"]],
    ...ADMIN,
  },
  {
    name: "ga_periods",
    label: "Google ads spend and results by week and month",
    description:
      "Spend and results added up by week (from Monday) and calendar month, for each client, campaign, group (ad group or asset group) and ad, with the cost per conversion and the " +
      "return on ad spend as Visits counts them and as Google does, side by side. A row per currency. The README says why the two counts differ.",
    fields: [
      { name: "period", type: "text", required: true, label: "Period", description: "week or month" },
      { name: "starts", type: "date", required: true, label: "From" },
      { name: "ends", type: "date", required: true, label: "To" },
      { name: "level", type: "text", required: true, label: "Of", description: "client, campaign, group or ad" },
      { name: "group_key", type: "text", required: true, label: "Key", description: "The level, the client's or Google's id, and the currency" },
      { name: "platform", type: "text", required: true, default: "google", label: "Platform" },
      { name: "client", references: "ga_clients", label: "Client" },
      { name: "account", references: "ga_accounts", label: "Account" },
      text("google_id", "Google's id", "The campaign's, group's or ad's. Empty for a client"),
      text("kind", "Kind", "For a group: ad_group or asset_group"),
      text("name", "Name", "As on its latest day"),
      text("currency", "Currency"),
      float("spend", "Spend"),
      int("impressions", "Impressions"),
      int("clicks", "Clicks"),
      float("platform_conversions", "Conversions (Google)"),
      float("platform_conversion_value", "Conversion value (Google)"),
      int("visits", "Visits"),
      int("conversions", "Conversions (Visits)"),
      float("revenue", "Revenue (Visits)"),
      json("revenue_other", "Revenue in other currencies"),
      float("cost_per_conversion", "Cost per conversion (Visits)", "Spend per conversion Visits counted"),
      float("platform_cost_per_conversion", "Cost per conversion (Google)", "Spend per conversion Google counted"),
      float("roas", "Return on ad spend (Visits)", "Revenue Visits counted, per unit spent"),
      float("platform_roas", "Return on ad spend (Google)", "Conversion value Google counted, per unit spent"),
      int("days", "Days", "Days of the period with a row"),
      time("built_at", "Built"),
    ],
    unique: [["period", "starts", "group_key"]],
    indexes: [["client", "period", "starts"], ["level", "period", "starts"], ["google_id"]],
    ...ADMIN,
  },
  {
    name: "ga_landing_pages",
    label: "Google ads landing pages",
    description:
      "Where each ad and Performance Max asset group Google still has sends people, the brief that page is of, and the brief's status on its property. " +
      "A problem says when one runs to a page that is not published, retired, refused or past its last day.",
    fields: [
      { name: "object_key", type: "text", required: true, unique: true, label: "Key", description: "ad or asset_group, and Google's id" },
      text("level", "Of", "ad or asset_group"),
      { name: "ad", references: "ga_ads", label: "Ad" },
      { name: "asset_group", references: "ga_asset_groups", label: "Asset group" },
      text("google_id", "Google's id", "The ad's, or the asset group's"),
      text("name", "Name"),
      text("status", "Status", "What was set: ENABLED or PAUSED"),
      text("serving", "Serving", "Google's primary status"),
      { name: "client", references: "ga_clients", label: "Client" },
      { name: "account", references: "ga_accounts", label: "Account" },
      text("campaign_id", "Campaign id"),
      text("group_id", "Group id", "The ad group's, or the asset group's"),
      text("address", "Sends to", "The first final URL, without its query"),
      int("brief", "Brief", "The id of the brief in the Marketing module's briefs"),
      text("found_by", "Brief found by", "launch (the launch that made it), brief (the brief's ad ids) or address (its live address)"),
      text("brief_title", "Brief"),
      text("property_name", "Property"),
      text("application", "Application"),
      text("path", "Path"),
      text("brief_status", "Status on the property", "received, building, ready, scheduled, published, refused or retired"),
      text("live_url", "Live address"),
      { name: "ends_on", type: "date", label: "Last day" },
      text("problem", "Problem"),
      time("checked_at", "Checked"),
    ],
    indexes: [["client"], ["brief"], ["google_id"]],
    ...ADMIN,
  },
];

/** The tables of results next to spend. */
const DAILY_TABLES = dailyTables.map((t) => t.name);

/** The mirror tables' names, in the order a whole read fills them. */
const MIRROR_TABLES = mirrorTables.map((t) => t.name);

// The media library (GA6): pictures and logos in a file store, checked against Google's
// specifications, uploaded to an account as image assets when an ad uses them; and YouTube videos,
// which are how Google Ads takes films.
const mediaTables = [
  {
    name: "ga_media",
    label: "Google ads media library",
    description:
      "Pictures and logos for ads, each checked against Google's specifications when added. Add one by giving it a file, and say whether it is a picture or a logo; " +
      "it is uploaded to an account as an image asset when asked (Google ads media uploads), or brought in from one (Google ads media imports).",
    fields: [
      { name: "name", type: "text", required: true, label: "Name" },
      { name: "file", file_store: MEDIA_STORE, file_folder: MEDIA_FOLDER, label: "File", description: "A JPEG, PNG or still GIF of up to 5120 KB" },
      { name: "kind", type: "text", required: true, default: "picture", label: "Kind", description: "picture (landscape, square, portrait or tall) or logo (square or 4:1)" },
      { name: "client", references: "ga_clients", label: "Client", description: "Whose it is. Empty for the agency's own, usable for any client" },
      text("format", "Format", "jpeg, png, gif, or what else it turned out to be"),
      text("content_type", "Content type"),
      int("width", "Width", "In pixels, as shown (a photo taken on its side is turned)"),
      int("height", "Height", "In pixels, as shown"),
      text("ratio", "Shape", "1.91:1, 1:1, 4:5, 9:16, 4:1, or what it is"),
      int("size", "Size", "In bytes"),
      bool("animated", "Animated", "A GIF that moves, which Google refuses"),
      text("md5", "Fingerprint", "The MD5 of its bytes, so the same picture is not kept or uploaded twice"),
      json("checks", "Checks", "Against Google's specifications: errors, its shape, and per shape whether it fits and why not"),
      json("fits", "Fits", "The shapes it fits, by Google's names: MARKETING_IMAGE (landscape), SQUARE_MARKETING_IMAGE, PORTRAIT_MARKETING_IMAGE, TALL_PORTRAIT_MARKETING_IMAGE, LOGO, LANDSCAPE_LOGO"),
      text("problem", "Problem", "Why it cannot be used in an ad at all, or could not be checked"),
      text("checked_file", "Checked file", "The file the checks are of; a new file is checked again"),
      text("checked_kind", "Checked as", "The kind the checks are of; a new kind is checked again"),
      time("checked_at", "Checked"),
      text("image_url", "At Google", "Where Google keeps a picture brought in from an account without its file"),
      text("source", "From", "upload, account (an account's image asset, brought in without its file) or brief"),
      text("source_id", "Source id", "The image asset's resource name, or the brief's image, it was brought in from"),
      text("notes", "Notes"),
    ],
    indexes: [["client"], ["md5"], ["source", "source_id"]],
    ...ADMIN,
  },
  {
    name: "ga_media_uploads",
    label: "Google ads media uploads",
    description:
      "A picture of the media library at one account, as an image asset. Add a row (file and account) to upload it; the service media does the rest. " +
      "A picture Google already has (the same bytes) is not made twice: Google's asset is used.",
    fields: [
      { name: "media", references: "ga_media", required: true, label: "File" },
      { name: "account", references: "ga_accounts", required: true, label: "Account" },
      { name: "status", type: "text", required: true, default: "wanted", label: "Status", description: UPLOAD_STATES.join(", ") },
      text("asset_resource", "Image asset", "Google's resource name of the image asset: customers/<customer id>/assets/<id>"),
      { name: "asset", references: "ga_assets", label: "In the mirror", description: "The asset's row in the mirror, once it has been read" },
      bool("reused", "Google had it", "The asset was there already: the same picture, uploaded before or made in Google Ads"),
      text("problem", "Problem", "Why it is not uploaded"),
      int("attempts", "Attempts", "Uploads that failed for a passing reason; it stops after five"),
      time("requested_at", "Asked for"),
      time("uploaded_at", "Uploaded"),
    ],
    unique: [["media", "account"]],
    indexes: [["status"], ["account", "asset_resource"]],
    ...ADMIN,
  },
  {
    name: "ga_media_imports",
    label: "Google ads media imports",
    description:
      "Bringing pictures, logos and YouTube videos into the media library: an account's image and video assets (those of its ads among them), as the mirror has them, " +
      "or a brief's images. Add a row with the account, or with a brief and a client. An account's pictures come without their files: they can be used in that account.",
    fields: [
      { name: "account", references: "ga_accounts", label: "Account", description: "Bring in its image and YouTube video assets" },
      text("brief", "Brief", "The id of a brief in the Marketing module's briefs, whose images to bring in"),
      { name: "client", references: "ga_clients", label: "Client", description: "Whose they are; the account's client when empty" },
      { name: "status", type: "text", required: true, default: "wanted", label: "Status", description: "wanted, done or failed" },
      int("found", "Found"),
      int("added", "Added", "New in the library; the others it had already"),
      text("problem", "Problem", "What could not be brought in, and why"),
      time("requested_at", "Asked for"),
      time("done_at", "Done"),
    ],
    indexes: [["status"]],
    ...ADMIN,
  },
  {
    name: "ga_videos",
    label: "Google ads YouTube videos",
    description:
      "Films for ads, which Google Ads takes only as YouTube videos: add one by its id or its YouTube address. " +
      "Its title is filled from an account's video asset when one has it; uploading to YouTube is not done here.",
    fields: [
      { name: "youtube_id", type: "text", required: true, unique: true, label: "YouTube video", description: "The video's id (11 characters), or its address, which the service media turns into the id" },
      text("name", "Name", "What the agency calls it"),
      { name: "client", references: "ga_clients", label: "Client", description: "Whose it is. Empty for the agency's own" },
      text("title", "Title", "Its title on YouTube, as Google Ads gives it"),
      { name: "length", type: "float", label: "Length", description: "In seconds, as a person gives it: Google Ads does not say, and Performance Max wants at least 10" },
      text("orientation", "Shape", "landscape (16:9), square (1:1) or portrait (9:16), as a person gives it"),
      text("thumbnail_url", "Thumbnail", "YouTube's still of it, for the screens to show"),
      text("problem", "Problem", "Why it cannot be used, such as an id that is not one"),
      time("checked_at", "Checked"),
      text("source", "From", "added, or account (an account's video asset)"),
      text("notes", "Notes"),
    ],
    indexes: [["client"]],
    ...ADMIN,
  },
];

// Launches (GA8): a new campaign and what it is made of, first a draft in these tables, checked by the
// module and with Google (`validateOnly`) before a person approves it; nothing here runs until then.

/** What a launch goes through (`ga_launches.status`). */
const LAUNCH_STATES = ["draft", "approved", "publishing", "published", "failed", "live", "ended"];

/** A policy exemption a person asked for (GA11.4), sent with the row's operation. */
const exemption = () =>
  json(
    "exemption",
    "Policy exemption",
    "Asked for by a person with the action Ask for a policy exemption, never by an agent: the reason they gave, who and when, and the policies it exempts, sent with the row when the launch is next checked or published",
  );

/** Google's objections to a row, as the service launches writes them. */
const googleProblems = () =>
  json("google_problems", "Google's objections", "What Google said when the launch was checked (validateOnly): each error's message, code and field, and the policy it found, if any");

const launchTables = [
  {
    name: "ga_launches",
    label: "Google ads launches",
    description:
      "A new campaign, as a draft: its client and account, type, goal, daily budget, bidding, networks, locations, languages and dates. " +
      "Its ad groups, ads, keywords and assets are in the tables that follow. The service launches checks it whenever it changes (problems), " +
      "and with Google when Check with Google is ticked; a person approves it (the action Approve launch), the service makes it at Google paused, " +
      "and a person turns it on (the action Turn on launch).",
    fields: [
      { name: "name", type: "text", required: true, label: "Name", description: "The campaign's name at Google" },
      { name: "client", references: "ga_clients", label: "Client" },
      { name: "account", references: "ga_accounts", label: "Account", description: "The client's Google Ads account it is made in" },
      { name: "type", type: "text", required: true, default: "search", label: "Type", description: "search, display (banner ads on Google's Display Network), performance_max (asset groups across all of Google's channels, without a product feed) or demand_gen (picture and video ads on YouTube, Discover and Gmail). Video campaigns come later; app campaigns are refused" },
      text("goal", "Goal", "sales, leads or traffic: what it is for, which its bidding should suit"),
      micros("daily_budget_micros", "Daily budget", "The campaign's average daily budget; Google may spend up to twice it on a day, and at most 30.4 days' worth in a month"),
      text("bidding", "Bidding", "MAXIMIZE_CONVERSIONS, MAXIMIZE_CONVERSION_VALUE, MAXIMIZE_CLICKS or MANUAL_CPC"),
      micros("target_cpa_micros", "Target cost per conversion", "With MAXIMIZE_CONVERSIONS: optional"),
      float("target_roas", "Target return on ad spend", "With MAXIMIZE_CONVERSION_VALUE: optional, like 4 for 400%"),
      micros("max_cpc_micros", "Highest cost per click", "With MAXIMIZE_CLICKS, its ceiling (optional); with MANUAL_CPC, the ad groups' bid unless they have their own"),
      { name: "search_partners", type: "bool", required: true, default: false, label: "Search partners", description: "Show on Google's search partners' sites too" },
      { name: "display_expansion", type: "bool", required: true, default: false, label: "Display expansion", description: "Show on the Display Network too, when Google thinks it will do well there" },
      json("locations", "Locations", "Google's geo target constant ids, like [2826] for the United Kingdom"),
      json("excluded_locations", "Excluded locations", "Geo target constant ids where it must not show"),
      { name: "location_presence", type: "text", required: true, default: "presence", label: "Location means", description: "presence: people in the locations; or presence_or_interest: people in them or interested in them" },
      json("languages", "Languages", "Google's language constant ids, like [1000] for English; empty for every language"),
      text("start_date", "Start", "YYYY-MM-DD in the account's time zone; empty to start when it is turned on"),
      text("end_date", "End", "YYYY-MM-DD in the account's time zone, the last day it runs; empty for no end"),
      json("ad_schedule", "Hours", 'When in the week it shows, in the account\'s time zone, like [{"day": "MONDAY", "from": 9, "to": 17}]; empty for always'),
      bool("eu_political_ads", "EU political advertising", "Whether it is political advertising aimed at the European Union, which Google asks of every new campaign: say yes or no"),
      json("negative_lists", "Negative keyword lists", "Ids of Google ads negative keyword lists to use"),
      {
        name: "optimized_targeting",
        type: "bool",
        required: true,
        default: false,
        label: "Optimised targeting",
        description: "Display: let Google show the ads to people beyond the audiences chosen, where it expects conversions. Off, the ads go only to the audiences, topics and placements given",
      },
      {
        name: "final_url_expansion",
        type: "bool",
        required: true,
        default: false,
        label: "Final URL expansion",
        description: "Performance Max: let Google send people to other pages of the site than the brief's, and write ads from them. Off, every ad goes to its asset group's final URL",
      },
      json("channels", "Channels", 'Demand Gen: where its ads show, like ["youtube_in_feed", "youtube_in_stream", "youtube_shorts", "discover", "gmail"] (also display and maps); empty for every channel'),
      text("final_url_suffix", "Final URL suffix", "Visits' tagging, set by the module and always sent: it cannot be left out"),
      { name: "status", type: "text", required: true, default: "draft", label: "Status", description: LAUNCH_STATES.join(", ") },
      json("problems", "Problems", "What the module finds wrong with it and its parts, errors (which stop an approval) and warnings, each naming the row and field"),
      text("held_because", "Held because", "Why it cannot leave draft yet, such as a brief whose page is not published"),
      text("version", "Version", "A fingerprint of everything an approval covers"),
      { name: "check_requested", type: "bool", required: true, default: false, label: "Check with Google", description: "Tick to have Google check the whole launch without making anything (validateOnly)" },
      time("checked_at", "Checked with Google"),
      text("check_result", "Google's check", "What the last check with Google found, in a sentence"),
      googleProblems(),
      { name: "approved_by", references: "users", label: "Approved by" },
      time("approved_at", "Approved"),
      text("approved_version", "Approved version", "The version approved; a change after it takes the approval back"),
      // Publishing, turning on and what runs (GA11).
      text("approved_by_email", "Approved by (email)", "Who approved it, as the change log names them"),
      text("resource_name", "Campaign at Google", "The campaign's resource name, once made"),
      text("budget_resource", "Budget at Google", "The campaign budget's resource name, once made"),
      json("made", "Made besides", "What publishing made that its rows do not hold: YouTube video assets by video id, negative keyword lists by name"),
      text("published_version", "Published version", "The version last made at Google, paused"),
      text("campaign_version", "Campaign as made", "A fingerprint of the campaign's own settings when it was made: a later change to them is made with the actions, not by approving"),
      time("published_at", "Published"),
      text("publish_result", "Publishing", "What publishing or turning on last did, or why it waits, in a sentence"),
      time("turn_on_at", "To be turned on", "When a person asked for it to run: now, or a time; the service turns it on then"),
      { name: "turn_on_by", references: "users", label: "Turned on by" },
      text("turn_on_by_email", "Turned on by (email)"),
      time("turned_on_at", "Turned on"),
      time("ended_at", "Ended", "When it was found past its last day"),
      text("notes", "Notes"),
    ],
    indexes: [["status"], ["client"], ["account"], ["check_requested"], ["resource_name"]],
    ...ADMIN,
  },
  {
    name: "ga_launch_groups",
    label: "Google ads launch ad groups",
    description:
      "The ad groups of a launch: each has its ads and keywords. A Performance Max launch's are its asset groups, each with its assets in one row of the launch's ads. " +
      "Names are unique within a launch.",
    fields: [
      { name: "launch", references: "ga_launches", required: true, label: "Launch" },
      { name: "name", type: "text", required: true, label: "Name" },
      micros("max_cpc_micros", "Bid", "Its cost per click bid, with MANUAL_CPC; the launch's when empty"),
      googleProblems(),
      text("resource_name", "At Google", "The ad group's or asset group's resource name, once made"),
      text("notes", "Notes"),
    ],
    indexes: [["launch"]],
    ...ADMIN,
  },
  {
    name: "ga_launch_ads",
    label: "Google ads launch ads",
    description:
      "The ads of a launch's ad groups. A Search launch's are responsive search ads: 3 to 15 headlines of up to 30 characters and 2 to 4 descriptions of up to 90, " +
      "which Google combines, and two display path parts of up to 15. A Display launch's are responsive display ads: 1 to 5 headlines, a long headline, 1 to 5 descriptions, " +
      "the business name, pictures, logos and YouTube videos, which Google makes into banners of every shape. A Performance Max asset group's assets are one row: " +
      "3 to 15 headlines, 1 to 5 long headlines, 2 to 5 descriptions, the business name, pictures, logos, videos and a call to action. A Demand Gen launch's are picture ads, " +
      "or video ads when they have videos. A character of Chinese, Japanese or Korean counts as two. " +
      "The landing page is a brief's, or a final URL.",
    fields: [
      { name: "launch", references: "ga_launches", required: true, label: "Launch" },
      { name: "group", references: "ga_launch_groups", label: "Ad group" },
      text("name", "Name", "What the agency calls it; Google does not show it"),
      json("headlines", "Headlines", 'Texts, or {"text": "…", "pin": 1} to pin one to position 1, 2 or 3 (which Google shows less freely)'),
      json("descriptions", "Descriptions", 'Texts, or {"text": "…", "pin": 1} to pin one to position 1 or 2'),
      text("path1", "Path 1", "Shown after the domain in the ad's address"),
      text("path2", "Path 2", "Shown after path 1"),
      text("brief", "Brief", "The id of a brief in the Marketing module's briefs: its live page is the final URL"),
      text("final_url", "Final URL", "Where it sends people, without utm_ parameters; filled from the brief when it has one"),
      googleProblems(),
      text("ad_strength", "Ad strength", "Google's, from the mirror once it is made: Google gives none before"),
      // A responsive display ad's own parts (GA9): Google makes banners of every shape from them.
      text("long_headline", "Long headline", "Display: up to 90 characters, shown where there is room for it"),
      json("long_headlines", "Long headlines", "Performance Max (1 to 5) and Demand Gen video ads: texts of up to 90 characters; the long headline alone counts as one when this is empty"),
      text("business_name", "Business name", "Display: the advertiser's name, up to 25 characters"),
      text("call_to_action", "Call to action", "Display and Demand Gen picture ads: optional, up to 30 characters, like Shop now. Performance Max and Demand Gen video ads: one of Google's, like SHOP_NOW or LEARN_MORE. Google chooses when empty"),
      json("pictures", "Pictures", "Display, Performance Max and Demand Gen picture ads: ids of media library pictures, at least one landscape (1.91:1) and one square (Demand Gen: one or the other)"),
      json("logos", "Logos", "Display, Performance Max and Demand Gen: ids of media library logos, square (or 4:1 but for Demand Gen), at most 5"),
      json("videos", "Videos", "Display, Performance Max and Demand Gen: ids of YouTube videos of the media library (ga_videos). A Demand Gen ad with videos is a video ad"),
      text("main_color", "Main colour", "Display: like #1a73e8, with the accent colour; empty to let Google choose"),
      text("accent_color", "Accent colour", "Display: like #ffffff, with the main colour"),
      json("sketch", "Sketch", "Display: the parts at each shape Google makes, as the module sketches them: not Google's rendering, which the API does not give for these ads"),
      text("resource_name", "At Google", "The ad's resource name once made (an asset group's, for Performance Max)"),
      text("published_version", "Published version", "A fingerprint of the ad as made: a change after it makes a new ad, and the old one is paused"),
      json("replaced_resources", "Replaced ads", "The ads at Google it replaced when it changed, paused"),
      exemption(),
      text("notes", "Notes"),
    ],
    indexes: [["launch"], ["group"]],
    ...ADMIN,
  },
  {
    name: "ga_launch_keywords",
    label: "Google ads launch keywords",
    description: "Keywords of a launch's ad groups, and negatives of an ad group or of the whole campaign (no ad group).",
    fields: [
      { name: "launch", references: "ga_launches", required: true, label: "Launch" },
      { name: "group", references: "ga_launch_groups", label: "Ad group", description: "Empty for a negative of the whole campaign" },
      { name: "text", type: "text", required: true, label: "Keyword", description: "Up to 80 characters and 10 words" },
      { name: "match_type", type: "text", required: true, default: "PHRASE", label: "Match type", description: "EXACT, PHRASE or BROAD" },
      { name: "negative", type: "bool", required: true, default: false, label: "Negative", description: "A search it must not show for" },
      micros("max_cpc_micros", "Bid", "Its own cost per click bid, with MANUAL_CPC"),
      googleProblems(),
      text("resource_name", "At Google", "The keyword's resource name, once made"),
      exemption(),
    ],
    indexes: [["launch"], ["group"]],
    ...ADMIN,
  },
  {
    name: "ga_launch_assets",
    label: "Google ads launch assets",
    description:
      "What a launch's ads show besides their text, for the whole campaign or one ad group: sitelinks, callouts, structured snippets, pictures and logos " +
      "of the media library, and the business name.",
    fields: [
      { name: "launch", references: "ga_launches", required: true, label: "Launch" },
      { name: "group", references: "ga_launch_groups", label: "Ad group", description: "Empty for the whole campaign" },
      { name: "kind", type: "text", required: true, label: "Kind", description: "sitelink, callout, structured_snippet, picture, logo or business_name" },
      text("text", "Text", "A sitelink's link text or a callout (up to 25 characters), or the business name (up to 25)"),
      text("description1", "Description 1", "A sitelink's first line, up to 35 characters"),
      text("description2", "Description 2", "A sitelink's second line, up to 35 characters"),
      text("final_url", "Final URL", "Where a sitelink sends people"),
      text("brief", "Brief", "A brief whose live page a sitelink sends people to"),
      text("header", "Header", "A structured snippet's header, one of Google's: Brands, Types, Service catalog, …"),
      json("snippet_values", "Values", "A structured snippet's values: 3 to 10, of up to 25 characters"),
      { name: "media", references: "ga_media", label: "Picture or logo", description: "From the media library; uploaded to the account when the launch is checked" },
      googleProblems(),
      text("resource_name", "At Google", "Its link to the campaign or ad group, once made"),
    ],
    indexes: [["launch"], ["group"]],
    ...ADMIN,
  },
  {
    name: "ga_launch_targets",
    label: "Google ads launch targeting",
    description:
      "Who a Display launch's ad groups are shown to, and where: audience segments (Google's affinity and in-market segments), custom segments (people who search " +
      "for words or visit sites like those given), topics and placements (sites). Negative to exclude. A Demand Gen ad group takes segments and custom segments; " +
      "a Performance Max asset group takes them as its audience signal, and search themes (words that guide Google). Find Google's ids with Google ads targeting searches.",
    fields: [
      { name: "launch", references: "ga_launches", required: true, label: "Launch" },
      { name: "group", references: "ga_launch_groups", label: "Ad group" },
      { name: "kind", type: "text", required: true, label: "Kind", description: "segment, custom_segment, topic, placement, or search_theme (Performance Max)" },
      text("google_id", "Google's id", "A segment's user interest id or a topic's id, from a targeting search"),
      text("url", "Site", "A placement: a site's address, like news.example or https://news.example/food"),
      text("name", "Name", "What it is: a segment's or topic's name; a custom segment's name at Google; a search theme's words (up to 80 characters)"),
      json("members", "Custom segment", 'A custom segment\'s words and sites: [{"type": "KEYWORD", "value": "sourdough starter"}, {"type": "URL", "value": "https://bread.example"}]'),
      { name: "negative", type: "bool", required: true, default: false, label: "Exclude", description: "Exclude these people or sites instead" },
      googleProblems(),
      text("resource_name", "At Google", "Its criterion or signal, once made"),
      text("audience_resource", "Custom audience at Google", "A custom segment's custom audience, made before the launch's ad groups"),
    ],
    indexes: [["launch"], ["group"]],
    ...ADMIN,
  },
  {
    name: "ga_targeting_searches",
    label: "Google ads targeting searches",
    description:
      "Add a row to find what a Display, Demand Gen or Performance Max launch can target: Google's audience segments (segment), topics (topic), or the sites an account's ads showed on " +
      "in the last 30 days (placement). The service launches answers it in results.",
    fields: [
      { name: "account", references: "ga_accounts", required: true, label: "Account", description: "The account to search through" },
      { name: "kind", type: "text", required: true, default: "segment", label: "Kind", description: "segment, topic or placement" },
      { name: "query", type: "text", required: true, label: "Words", description: "What to look for, like baking or cooking" },
      { name: "status", type: "text", required: true, default: "wanted", label: "Status", description: "wanted, done or failed" },
      json("results", "Results", "What Google has: each with its id (or address) and name, to copy into Google ads launch targeting"),
      time("answered_at", "Answered"),
      text("problem", "Problem"),
    ],
    indexes: [["status"]],
    ...ADMIN,
  },
  {
    name: "ga_brand_safety",
    label: "Google ads brand safety",
    description:
      "What a client's Display, Performance Max and Demand Gen ads must never be shown beside, set once per client and kept at each of its accounts as the account's own exclusions. " +
      "Every such launch is checked against it; tick Apply to add what an account lacks (checked with Google first, and kept in ga_changes).",
    fields: [
      { name: "client", references: "ga_clients", required: true, unique: true, label: "Client" },
      json("excluded_content", "Content excluded", "Google's content labels, like [\"SEXUALLY_SUGGESTIVE\", \"TRAGEDY\", \"PROFANITY\", \"PARKED_DOMAIN\"]"),
      text("excluded_placements", "Sites excluded", "One site a line, like gossip.example"),
      { name: "apply_requested", type: "bool", required: true, default: false, label: "Apply", description: "Tick to add to each of the client's accounts what it lacks; nothing is removed" },
      { name: "requested_by", references: "users", label: "Asked by" },
      time("applied_at", "Applied"),
      text("apply_result", "Result", "What the last Apply did, account by account"),
      json("problems", "Problems", "What is wrong with these settings"),
      text("notes", "Notes"),
    ],
    ...ADMIN,
  },
  {
    name: "ga_negative_lists",
    label: "Google ads negative keyword lists",
    description:
      "Negative keywords kept once and used by many launches: a client's, or the agency's for every client (no client). " +
      "A launch that uses one makes it a shared list in its account, or uses the account's list of the same name.",
    fields: [
      { name: "name", type: "text", required: true, unique: true, label: "Name", description: "The shared list's name in each account" },
      { name: "client", references: "ga_clients", label: "Client", description: "Whose it is; empty for every client's" },
      text("keywords", "Keywords", 'One a line, as Google writes them: a word or words for broad match, "in quotes" for phrase, [in brackets] for exact'),
      text("notes", "Notes"),
    ],
    indexes: [["client"]],
    ...ADMIN,
  },
];

/** Help for planning (GA14): keyword ideas and forecasts, and reach, asked for and kept. */
const planningTables = [
  {
    name: "ga_keyword_searches",
    label: "Google ads keyword searches",
    description:
      "Add a row to ask Google's planners, and the service launches answers it: keyword ideas (ideas) from seed keywords, a landing page or a brief, kept in ga_keyword_ideas; " +
      "a keyword forecast (forecast) of a Search launch or of keywords given here; or how many people a Demand Gen launch would reach (reach). " +
      "Keyword Planner and the reach planner need the Google Cloud project's Basic or Standard access.",
    fields: [
      { name: "client", references: "ga_clients", label: "Client", description: "Whose it is; the launch's when empty" },
      { name: "account", references: "ga_accounts", label: "Account", description: "The account to ask through; the launch's, or the client's first, when empty" },
      { name: "kind", type: "text", required: true, default: "ideas", label: "Kind", description: "ideas, forecast or reach" },
      text("keywords", "Keywords", "Ideas: up to 20 seed keywords; a forecast without a launch: the keywords to forecast. One a line"),
      text("url", "Landing page", "Ideas: a page for Google to read for ideas, with or without keywords"),
      text("brief", "Brief", "Ideas: the id of a brief in the Marketing module's briefs, whose live page is read instead"),
      { name: "launch", references: "ga_launches", label: "Launch", description: "A forecast of a Search launch's keywords, or the reach of a Demand Gen launch, with its budget, bidding, locations and languages" },
      json("locations", "Locations", "Google's geo target constant ids, like [2826] for the United Kingdom (ideas: at most 10; empty for everywhere); a launch's when empty"),
      json("language", "Language", "Google's language constant id, like 1000 for English; ideas take one, and empty is every language; a launch's when empty"),
      text("network", "Network", "Ideas: search (Google's results) or search_and_partners; search when empty"),
      text("match_type", "Match type", "A forecast of keywords given here: EXACT, PHRASE or BROAD; PHRASE when empty"),
      text("bidding", "Bidding", "A forecast: MAXIMIZE_CLICKS, MANUAL_CPC or MAXIMIZE_CONVERSIONS; the launch's, or MAXIMIZE_CLICKS, when empty"),
      micros("daily_budget_micros", "Daily budget", "A forecast or reach: the launch's when empty"),
      micros("max_cpc_micros", "Highest cost per click", "A forecast: the launch's when empty; needed with MANUAL_CPC"),
      int("days", "Days", "How many days a forecast or reach covers, from tomorrow or the launch's start: 30 when empty (reach: at most 92)"),
      float("conversion_rate", "Conversion rate", "Reach of a launch bidding for conversions: the share of clicks expected to convert, like 0.02; Google forecasts its conversions with it"),
      { name: "status", type: "text", required: true, default: "wanted", label: "Status", description: "wanted, done or failed" },
      text("result", "Result", "What Google answered, in a sentence"),
      json("results", "Results", "Ideas: how many were kept and the closest twenty; a forecast: clicks, cost, average cost per click (or conversions) for the days; reach: people reached, the audience's size and Google's reach curve"),
      time("answered_at", "Answered"),
      text("problem", "Problem", "Why it was not answered, or what it waits for"),
      { name: "requested_by", references: "users", label: "Asked by" },
    ],
    indexes: [["status"], ["client"]],
    ...ADMIN,
  },
  {
    name: "ga_keyword_ideas",
    label: "Google ads keyword ideas",
    description:
      "What people search for, as Google's Keyword Planner gives it, kept per client: one row per words and market (locations, language and network), updated when a later search finds it again. " +
      "For paid and organic work alike: the searches a month, how contested the words are for ads, and what the top of the page costs.",
    fields: [
      { name: "client", references: "ga_clients", required: true, label: "Client" },
      { name: "text", type: "text", required: true, label: "Keyword", description: "As Google gives it: one form standing for its close variants" },
      { name: "market", type: "text", required: true, label: "Market", description: "The locations, language and network the figures are for, as a key" },
      json("locations", "Locations", "Google's geo target constant ids; empty for everywhere"),
      int("language", "Language", "Google's language constant id; empty for every language"),
      text("network", "Network", "GOOGLE_SEARCH, or GOOGLE_SEARCH_AND_PARTNERS"),
      int("avg_monthly_searches", "Searches a month", "Google's average over the last twelve months"),
      json("monthly_searches", "Searches by month", 'The last twelve months, like [{"month": "2026-11", "searches": 1900}]'),
      text("competition", "Competition", "LOW, MEDIUM or HIGH: how contested the words are for ads"),
      int("competition_index", "Competition index", "0 to 100"),
      micros("low_bid_micros", "Top of page bid (low)", "What advertisers bid for the top of the page, at the low end (20th percentile)"),
      micros("high_bid_micros", "Top of page bid (high)", "At the high end (80th percentile)"),
      micros("average_cpc_micros", "Average cost per click", "Google's, where it gives one"),
      text("currency", "Currency", "Of the bids: the account's asked through"),
      json("close_variants", "Close variants", "The seed keywords Google folded into these words"),
      json("concepts", "Concepts", "Google's grouping of the words, where it gives one"),
      text("seeds", "Found from", "The seed keywords and page of the search that last found it"),
      { name: "search", references: "ga_keyword_searches", label: "Search", description: "The search that last found it" },
      time("found_at", "Found"),
    ],
    unique: [["client", "text", "market"]],
    indexes: [["client"], ["search"]],
    ...ADMIN,
  },
];

/** The changes to what runs an admin may ask an agent for (GA15.3), and the screen's search terms' Add
 * and Exclude (GA16.1, add_keyword and add_negative): made by the service launches. */
const REQUEST_KINDS = ["pause", "resume", "set_budget", "set_end", "add_negative", "remove_negative", "add_keyword"];

/** Where a change was asked (`ga_requests.via`): an agent at the console, or the agency's screen (GA16.1). */
const REQUEST_VIA = ["agent", "screen"];

/** Agents (GA15): what an admin asked the agent at the console to change, made by the service launches. */
const agentTables = [
  {
    name: "ga_requests",
    label: "Google ads changes asked for",
    description:
      "Changes to what runs at Google that an admin asked an agent for at the admin console (pausing, resuming, a budget, an end, a negative keyword added or removed), " +
      "or asked for on the Google ads screen (a search term added as a keyword or a negative). Neither has the credentials, so the service launches makes each, " +
      "as the admin's, checked against the client's limits and logged in ga_changes; one not made within an hour of being asked is refused.",
    fields: [
      { name: "kind", type: "text", required: true, label: "Change", description: REQUEST_KINDS.join(", ") },
      { name: "resource_name", type: "text", required: true, label: "Of", description: "The resource name of the campaign, budget, ad group, ad or keyword; for add_negative and add_keyword, the ad group or campaign it goes to" },
      micros("amount_micros", "Budget", "set_budget: the campaign's new daily budget"),
      text("end_date", "End", "set_end: the campaign's last day, YYYY-MM-DD in the account's time zone"),
      text("text", "Keyword", "add_negative and add_keyword: its words"),
      text("match_type", "Match type", "add_negative and add_keyword: EXACT, PHRASE or BROAD"),
      int("search_term", "Search term", "add_negative and add_keyword: a row of Google ads search terms whose words to add, instead of text"),
      text("level", "Level", "add_negative with a search term: ad_group (its ad group) or campaign"),
      { name: "asked_by", references: "users", label: "Asked by", description: "The admin, who the change log names" },
      text("asked_by_email", "Asked by (email)"),
      text("run", "Agent run", "The agent run it was asked in"),
      text("via", "Asked through", `${REQUEST_VIA.join(" or ")}; empty is agent`),
      { name: "asked_at", type: "timestamp", required: true, label: "Asked" },
      { name: "status", type: "text", required: true, default: "wanted", label: "Status", description: "wanted, done or refused" },
      json("result", "Result", "What Google now has, and what it was before"),
      text("problem", "Problem", "Why it was refused, or what it waits for"),
      time("done_at", "Done"),
    ],
    indexes: [["status"]],
    ...ADMIN,
  },
];

/** The client portal (GA16): each client's people, and what they say of its launches. */
const portalTables = [
  {
    name: "ga_client_users",
    label: "Google ads client users",
    description:
      "Who reads a client's ads, results and launches in the client portal: each a user of the instance (give them a role below admin), " +
      "and for one client. With \"may approve\", they approve its launches there when the client approves in the portal.",
    fields: [
      { name: "member", references: "users", required: true, label: "User" },
      { name: "client", references: "ga_clients", required: true, label: "Client" },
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
    name: "ga_launch_reviews",
    label: "Google ads launch reviews",
    description:
      "An approval or a comment on a launch by one of its client's people in the client portal, or a comment of the agency's. The service launches approves the launch " +
      "for an approval when the client approves in the portal, the person may approve, and the launch is as it was shown to them.",
    fields: [
      { name: "launch", references: "ga_launches", required: true, label: "Launch" },
      { name: "kind", type: "text", required: true, label: "Kind", description: REVIEW_KINDS.join(", ") },
      text("text", "Comment"),
      text("version", "Version", "The launch's version as it was shown; an approval of another version is refused"),
      { name: "by", references: "users", required: true, label: "By" },
      time("at", "At"),
      { name: "status", type: "text", default: "new", label: "Status", description: REVIEW_STATES.join(", ") },
      text("problem", "Problem", "Why an approval was refused"),
      text("by_email", "By (email)", "Filled by the service launches"),
      time("done_at", "Done"),
    ],
    indexes: [["launch"], ["status"]],
    ...ADMIN,
    ownership: REVIEWS_RULE,
  },
];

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
      text("conversion_stages", "Conversion stages", "For a client whose sales go through stages (lead, qualified, opportunity, won): the conversion action of each, one name a line, first stage first. The module suggests which to bid on"),
      text("notes", "Notes"),
      {
        name: "client_approves", type: "bool", default: false, label: "Approves in the portal",
        description: "Its people with \"may approve\" (Google ads client users) approve its launches in the client portal, as an admin may",
      },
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
      time("results_recent_at", "Results read", "When yesterday's and today's results were last read"),
      time("results_window_at", "Late conversions read", "When the days late conversions may still change were last read again"),
      text("results_backfill_to", "Results back to", "The earliest day whose results have been fetched (the account's day); the backfill goes on from before it"),
      text("results_problem", "Results problem", "Why its results could not be read, or what of them could not"),
      text("tracking_problem", "Tracking problem", "Auto-tagging off, or its final URL suffix or tracking template not what Visits needs (the service tracking)"),
      text("conversion_problem", "Conversion problem", "A conversion action Visits sends to missing, of the wrong kind or not primary (the service tracking)"),
      time("tracking_checked_at", "Tracking checked", "When the service tracking last checked it"),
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
      { name: "object", type: "text", required: true, label: "About", description: "What it is about: a resource name (a campaign, ad, keyword), a customer id, a connection (connection:<id>), a launch, a client's month or a search term" },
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
  {
    name: "ga_rules",
    label: "Google ads rules",
    description:
      "What the guidance service looks for, and raises an alert about. A row per kind for all clients is made with the kind's thresholds; " +
      "add a row of the same kind for one client to change its thresholds or switch it off for that client. Rules suggest: they never change an ad.",
    fields: [
      { name: "kind", type: "text", required: true, label: "Kind", description: "budget_limited, rank_lost, low_quality_keyword, ad_refused, no_conversions, search_term, ad_strength, cost_above_target, pacing, not_spending, auto_applied, landing_page, api_version, or one the other services raise" },
      { name: "client", references: "ga_clients", label: "Client", description: "Empty for all clients" },
      { name: "enabled", type: "bool", required: true, default: true, label: "On", description: "Off raises nothing of this kind, and ends its open alerts. A kind another service raises is raised still" },
      { name: "email", type: "bool", required: true, default: true, label: "Email", description: "Whether its alerts are in the emails" },
      json("thresholds", "Thresholds", 'Numbers by name, like {"days": 7}. One left out is the all-clients row\'s, or the default'),
      text("about", "What it looks for"),
      text("problem", "Problem", "A threshold that is not a number; the default is used meanwhile"),
    ],
    indexes: [["kind"], ["client"]],
    ...ADMIN,
  },
  {
    name: "ga_summaries",
    label: "Google ads weekly summaries",
    description: "Each client's week, Monday to Sunday, written on the Monday after: spend, conversions by Google and by Visits, the campaigns that spent most, and the open alerts.",
    fields: [
      { name: "client", references: "ga_clients", required: true, label: "Client" },
      { name: "week", type: "date", required: true, label: "Week", description: "Its Monday" },
      { name: "ends", type: "date", label: "To" },
      json("figures", "Figures", "The totals by currency, the five campaigns that spent most, and the open alerts"),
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
  ...mirrorTables,
  {
    name: "ga_changes",
    label: "Google ads changes",
    description:
      "Changes to the accounts: every write this module sends to Google (origin module: one row per operation, written before it is sent and completed with Google's answer), " +
      "and those Google's change history shows that this module did not make (origin outside: in the Google Ads web interface, by Google's auto-applied recommendations, by another tool), " +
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
      { name: "changed_at", type: "timestamp", required: true, label: "When", description: "For the module's own, when it was sent" },
      // The module's own writes (GA11.1, brought forward by GA6: uploading a picture is its first).
      text("status", "Outcome", "The module's own: sending, done, refused, or unknown when no answer came and it may have been done"),
      text("service", "Service", "The module's own: Google's service it was sent to (assets, campaigns, googleAds, …)"),
      json("request", "Sent", "The module's own: the operation, without credentials, a picture's bytes kept as their length"),
      json("answer", "Google's answer", "The module's own: what Google made (its resource name), or its errors"),
      text("request_id", "Google's request id"),
      text("login_customer_id", "Through", "The manager account the write went through"),
      time("ended_at", "Answered", "The module's own: when Google answered"),
    ],
    indexes: [["account", "changed_at"], ["object"], ["status"]],
    ...ADMIN,
  },
  ...performanceTables,
  ...dailyTables,
  ...mediaTables,
  {
    name: "ga_tracking_fixes",
    label: "Google ads tracking fixes",
    description:
      "Changes to an account's or campaign's tagging that a person asks for: add a row, and the service tracking checks it with Google, then sends it, logged in ga_changes. " +
      "Only auto-tagging and the final URL suffix are ever changed: nothing is turned on or off but auto-tagging.",
    fields: [
      { name: "account", references: "ga_accounts", required: true, label: "Account" },
      { name: "campaign", references: "ga_campaigns", label: "Campaign", description: "Empty for the account's own settings" },
      { name: "asset_group", references: "ga_asset_groups", label: "Asset group", description: "A Performance Max asset group's own suffix" },
      { name: "auto_tagging", type: "bool", required: true, default: false, label: "Turn on auto-tagging", description: "The account's: Visits needs the gclid" },
      { name: "set_suffix", type: "bool", required: true, default: true, label: "Set the final URL suffix" },
      text("final_url_suffix", "Final URL suffix", "Empty: Visits' (with the asset group for Performance Max), keeping any other parameters the old one had"),
      { name: "status", type: "text", required: true, default: "wanted", label: "Status", description: "wanted, done, refused (by the module or Google, see the problem) or failed" },
      text("problem", "Problem"),
      json("sent", "Sent", "What was set"),
      { name: "requested_by", references: "users", label: "Asked for by" },
      time("done_at", "Done"),
    ],
    indexes: [["status"], ["account"]],
    ...ADMIN,
  },
  ...launchTables,
  ...planningTables,
  ...agentTables,
  ...portalTables,
].map((t) => (CLIENT_TABLES[t.name] !== undefined ? { ...t, ownership: membersOf(CLIENT_TABLES[t.name]) } : t));

/** The columns of the conversion actions the settings keep as columns (`conversion_columns`). */
const conversionFields = (columns) =>
  columns.flatMap(({ key, action }) => [
    float(`conv_${key}`, `Conversions: ${key}`, `All conversions of the action "${action}", counted on the day of the click`),
    float(`conv_${key}_value`, `Conversion value: ${key}`, `What those of "${action}" were worth`),
  ]);

/**
 * The tables for the module's saved settings: `tables`, with `ga_insights` given a count and a value
 * column for each conversion action `conversion_columns` names. Settings that do not parse add
 * none (the settings form says why), so a typo never keeps the other tables from being made.
 * Columns are only ever added: one whose action is taken out of the settings stays, unwritten.
 */
function tablesFor(configuration) {
  let columns = [];
  try {
    columns = require("./settings.js").conversionColumns((configuration || {}).conversion_columns);
  } catch {
    columns = [];
  }
  if (!columns.length) return tables;
  return tables.map((t) => (t.name === "ga_insights" ? { ...t, fields: [...t.fields, ...conversionFields(columns)] } : t));
}

const MEDIA_TABLES = mediaTables.map((t) => t.name);

module.exports = {
  CLIENT_TABLES, membersOf, REVIEW_KINDS, REVIEW_STATES, REQUEST_VIA, LAUNCH_STATES, REQUEST_KINDS, CONNECTION_KINDS, BILLING, MIRROR_TABLES, PERFORMANCE_TABLES,
  DAILY_TABLES, MEDIA_TABLES, MEDIA_STORE, MEDIA_FOLDER, UPLOAD_STATES, tables, tablesFor, conversionFields,
};
