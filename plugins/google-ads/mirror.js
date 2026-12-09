// **The mirror** (TODO-google-ads GA4): what each Google Ads account with a client has — campaigns,
// budgets, portfolio bidding strategies, ad groups, ads, asset groups, assets and where they are
// used, keywords, negatives and shared lists, conversion actions and each campaign's conversion goals,
// labels and Google's recommendations — kept in the module's tables by the service `sync`, so that reports, rules and
// the portal read tables rather than Google, and what Google no longer has is still there.
//
// Per account, the service does one of two reads, in turns (`sync.js`):
//
// - **a whole read**, once a day (and first): every kind, one search each (one operation, however
//   many rows). What the mirror has of the account that the read did not give is marked gone
//   (`at_google` off), never deleted;
// - **a changes read**, every quarter of an hour (every hour at Explorer access, to spare its 2,880
//   operations a day): Google's `change_status` since the last read, then each changed resource read
//   again by resource name, one search per kind. `change_status` gives each resource's latest change
//   only, at most 10,000 a query and 90 days back; a read that would pass 10,000 becomes a whole
//   read. It does not cover portfolio bidding strategies, conversion actions, labels, shared lists'
//   members, asset group assets or recommendations: those are read by the whole read, daily. Ads
//   whose review is in progress are read again at every changes read, so a disapproval is seen.
//
// Both end with Google's change history (`history.js`). A resource is one row, by its resource
// name; writing a row twice changes nothing.

"use strict";

const gaql = require("./gaql.js");
const gads = require("./gads.js");

const MINUTE_MS = 60 * 1000;
const ROWS = 1000;
/** Resource names asked for in one search. */
const NAMES_PER_QUERY = 200;
/** `change_status` gives at most this many rows a query. */
const CHANGES_LIMIT = 10000;
/** Changes are read from a little before the last read: Google takes up to three minutes to list one. */
const CHANGES_OVERLAP_MS = 10 * MINUTE_MS;

const str = (v) => (v === undefined || v === null || v === "" ? null : String(v));
const num = (v) => (v === undefined || v === null || v === "" || !Number.isFinite(Number(v)) ? null : Number(v));
/** Micros, where Google writes 0 for "not set". */
const set = (v) => (num(v) ? num(v) : null);
const list = (v) => (Array.isArray(v) ? v : []);
const idOf = (name) => (name ? String(name).split("/").pop() : null);

/** JSON with its keys in order, to see whether a row changed. */
function stable(value) {
  if (Array.isArray(value)) return `[${value.map(stable).join(",")}]`;
  if (value && typeof value === "object") {
    return `{${Object.keys(value)
      .sort()
      .filter((k) => value[k] !== undefined)
      .map((k) => `${JSON.stringify(k)}:${stable(value[k])}`)
      .join(",")}}`;
  }
  return JSON.stringify(value ?? null);
}

const words = (v) => String(v).toLowerCase().replace(/_/g, " ");

//
// Google's policy findings in words (GA4.4)
//

const APPROVAL_WORDS = {
  DISAPPROVED: "Disapproved",
  APPROVED_LIMITED: "Approved, limited",
  AREA_OF_INTEREST_ONLY: "Shown only to people interested in the area",
};
const TOPIC_KINDS = {
  PROHIBITED: "not allowed",
  FULLY_LIMITED: "cannot show where it is targeted",
  LIMITED: "limited",
  AREA_OF_INTEREST_ONLY: "only for people interested in the area",
};

/** One piece of a policy topic's evidence, in words. */
function evidenceWords(e) {
  const out = [];
  const texts = list(e.text_list && e.text_list.texts);
  if (texts.length) out.push(texts.map((t) => JSON.stringify(t)).join(", "));
  const sites = list(e.website_list && e.website_list.websites);
  if (sites.length) out.push(sites.join(", "));
  const destinations = list(e.destination_text_list && e.destination_text_list.destination_texts);
  if (destinations.length) out.push(destinations.join(", "));
  const mismatch = list(e.destination_mismatch && e.destination_mismatch.url_types);
  if (mismatch.length) out.push(`the ${mismatch.map(words).join(" and ")} do not go to the same place`);
  const broken = e.destination_not_working;
  if (broken) {
    const what = broken.http_error_code ? `answered HTTP ${broken.http_error_code}` : broken.dns_error_type ? `could not be found (${words(broken.dns_error_type)})` : "did not work";
    out.push(`${broken.expanded_url || "the landing page"} ${what}${broken.device ? ` on ${words(broken.device)}` : ""}`);
  }
  return out.join("; ");
}

/**
 * Why Google disapproved or limited something, from its policy summary: the approval, then each
 * topic that is a finding (not one that only describes), with its evidence. Null when nothing is
 * wrong.
 */
function refusal(summary) {
  if (!summary) return null;
  const topics = list(summary.policy_topic_entries).filter((t) => TOPIC_KINDS[t.type]);
  const approval = APPROVAL_WORDS[summary.approval_status];
  if (!approval && !topics.length) return null;
  const parts = topics.map((t) => {
    const evidence = list(t.evidences).map(evidenceWords).filter(Boolean).join("; ");
    const countries = list(t.constraints)
      .map((c) => (c.country_constraint_list ? c.country_constraint_list.countries : null))
      .filter(Boolean)
      .flat().length;
    return `${words(t.topic || "a policy")} (${TOPIC_KINDS[t.type]}${countries ? `, in ${countries} countries` : ""})${evidence ? `: ${evidence}` : ""}`;
  });
  return `${approval || "Approved"}${parts.length ? `: ${parts.join("; ")}` : summary.approval_status === "DISAPPROVED" ? ", without Google saying why" : ""}`;
}

/** A keyword's disapproval, in words. */
const keywordRefusal = (c) =>
  c.approval_status === "DISAPPROVED" ? `Disapproved${list(c.disapproval_reasons).length ? `: ${list(c.disapproval_reasons).map(words).join("; ")}` : ""}` : null;

const policyColumns = (summary) => ({
  approval_status: str(summary && summary.approval_status),
  review_status: str(summary && summary.review_status),
  policy_topics: summary && list(summary.policy_topic_entries).length ? summary.policy_topic_entries : null,
  refused_because: refusal(summary),
});

//
// The kinds: one GAQL resource each, written to a table
//

/** An ad's text assets as `{ text, pinned, label }`. */
const texts = (assets) =>
  list(assets)
    .filter((a) => a && a.text !== undefined)
    .map((a) => ({ text: a.text, pinned: str(a.pinned_field), label: str(a.asset_performance_label) }));

const networksOf = (n = {}) =>
  [
    n.target_google_search && "google_search",
    n.target_search_network && "search_partners",
    n.target_content_network && "display",
    n.target_youtube && "youtube",
  ].filter(Boolean);

const statusOf = (o) => ({ status: str(o.status), primary_status: str(o.primary_status), primary_status_reasons: list(o.primary_status_reasons).length ? o.primary_status_reasons : null });

/**
 * Each kind: the resource it reads (`from`), the table it writes (or `tableOf` a row), conditions,
 * its columns, its parents (column → the resource name in the row), the `change_status` type that
 * names it (none: read by the whole read only), and whether a refusal of it stops the read (`soft`:
 * it is noted and the rest goes on).
 */
const KINDS = {
  label: {
    table: "ga_labels",
    columns: (r) => ({ google_id: str(r.label.id), name: str(r.label.name), status: str(r.label.status) }),
  },
  conversion_action: {
    table: "ga_conversion_actions",
    columns: (r) => {
      const c = r.conversion_action;
      return {
        google_id: str(c.id),
        name: str(c.name),
        type: str(c.type),
        status: str(c.status),
        category: str(c.category),
        origin: str(c.origin),
        primary_for_goal: c.primary_for_goal === true,
        include_in_conversions_metric: c.include_in_conversions_metric === true,
        counting_type: str(c.counting_type),
        click_through_days: num(c.click_through_lookback_window_days) || null,
        view_through_days: num(c.view_through_lookback_window_days) || null,
        owner_customer: str(c.owner_customer),
      };
    },
  },
  campaign_budget: {
    table: "ga_budgets",
    change: "CAMPAIGN_BUDGET",
    columns: (r, acct) => {
      const b = r.campaign_budget;
      return {
        google_id: str(b.id),
        name: str(b.name),
        status: str(b.status),
        amount_micros: num(b.amount_micros),
        currency: acct.currency,
        period: str(b.period),
        delivery_method: str(b.delivery_method),
        shared: b.explicitly_shared === true,
        campaigns: num(b.reference_count),
      };
    },
  },
  bidding_strategy: {
    table: "ga_bidding_strategies",
    columns: (r, acct) => {
      const b = r.bidding_strategy;
      return {
        google_id: str(b.id),
        name: str(b.name),
        type: str(b.type),
        status: str(b.status),
        target_cpa_micros: set(b.target_cpa && b.target_cpa.target_cpa_micros) ?? set(b.maximize_conversions && b.maximize_conversions.target_cpa_micros),
        target_roas: num(b.target_roas && b.target_roas.target_roas) || num(b.maximize_conversion_value && b.maximize_conversion_value.target_roas) || null,
        currency: str(b.currency_code) || acct.currency,
        campaigns: num(b.campaign_count),
      };
    },
  },
  campaign: {
    table: "ga_campaigns",
    change: "CAMPAIGN",
    parents: { budget: (r) => r.campaign.campaign_budget, bidding_strategy: (r) => r.campaign.bidding_strategy },
    columns: (r, acct) => {
      const c = r.campaign;
      return {
        google_id: str(c.id),
        name: str(c.name),
        ...statusOf(c),
        serving_status: str(c.serving_status),
        channel_type: str(c.advertising_channel_type),
        channel_sub_type: str(c.advertising_channel_sub_type),
        bidding_strategy_type: str(c.bidding_strategy_type),
        bidding_status: str(c.bidding_strategy_system_status),
        target_cpa_micros: set(c.target_cpa && c.target_cpa.target_cpa_micros) ?? set(c.maximize_conversions && c.maximize_conversions.target_cpa_micros),
        target_roas: num(c.target_roas && c.target_roas.target_roas) || num(c.maximize_conversion_value && c.maximize_conversion_value.target_roas) || null,
        networks: networksOf(c.network_settings),
        start_date: str(c.start_date_time),
        end_date: str(c.end_date_time),
        final_url_suffix: str(c.final_url_suffix),
        tracking_url_template: str(c.tracking_url_template),
        labels: list(c.labels),
        currency: acct.currency,
      };
    },
  },
  ad_group: {
    table: "ga_ad_groups",
    change: "AD_GROUP",
    parents: { campaign: (r) => r.ad_group.campaign },
    columns: (r) => {
      const g = r.ad_group;
      return {
        google_id: str(g.id),
        name: str(g.name),
        ...statusOf(g),
        type: str(g.type),
        cpc_bid_micros: set(g.cpc_bid_micros),
        target_cpa_micros: set(g.target_cpa_micros),
        target_roas: num(g.target_roas) || null,
        labels: list(g.labels),
      };
    },
  },
  asset_group: {
    table: "ga_asset_groups",
    change: "ASSET_GROUP",
    parents: { campaign: (r) => r.asset_group.campaign },
    columns: (r) => {
      const g = r.asset_group;
      return {
        google_id: str(g.id),
        name: str(g.name),
        ...statusOf(g),
        ad_strength: str(g.ad_strength),
        final_urls: list(g.final_urls),
        final_url_suffix: str(g.final_url_suffix),
        path1: str(g.path1),
        path2: str(g.path2),
      };
    },
  },
  ad_group_ad: {
    table: "ga_ads",
    change: "AD_GROUP_AD",
    extra: ["campaign.resource_name"],
    parents: { ad_group: (r) => r.ad_group_ad.ad_group, campaign: (r) => r.campaign && r.campaign.resource_name },
    columns: (r) => {
      const a = r.ad_group_ad;
      const ad = a.ad || {};
      const search = ad.responsive_search_ad || {};
      const display = ad.responsive_display_ad || {};
      return {
        google_id: str(ad.id),
        name: str(ad.name),
        type: str(ad.type),
        ...statusOf(a),
        ad_strength: str(a.ad_strength),
        headlines: texts(search.headlines).length ? texts(search.headlines) : texts(display.headlines),
        descriptions: texts(search.descriptions).length ? texts(search.descriptions) : texts(display.descriptions),
        long_headline: str(display.long_headline && display.long_headline.text),
        business_name: str(display.business_name),
        path1: str(search.path1),
        path2: str(search.path2),
        final_urls: list(ad.final_urls),
        final_url_suffix: str(ad.final_url_suffix),
        tracking_url_template: str(ad.tracking_url_template),
        ...policyColumns(a.policy_summary),
        added_by_google: ad.added_by_google_ads === true,
        labels: list(a.labels),
      };
    },
  },
  ad_group_criterion: {
    // Keywords and an ad group's negative keywords, in one search.
    tableOf: (r) => (r.ad_group_criterion.negative ? "ga_negatives" : "ga_keywords"),
    tables: ["ga_keywords", "ga_negatives"],
    change: "AD_GROUP_CRITERION",
    where: ["ad_group_criterion.type = 'KEYWORD'"],
    extra: ["campaign.resource_name"],
    parents: { ad_group: (r) => r.ad_group_criterion.ad_group, campaign: (r) => r.campaign && r.campaign.resource_name },
    columns: (r) => {
      const c = r.ad_group_criterion;
      const keyword = c.keyword || {};
      if (c.negative) return { level: "ad_group", google_id: str(c.criterion_id), text: str(keyword.text), match_type: str(keyword.match_type), status: str(c.status) };
      const q = c.quality_info || {};
      const p = c.position_estimates || {};
      return {
        google_id: str(c.criterion_id),
        text: str(keyword.text),
        match_type: str(keyword.match_type),
        ...statusOf(c),
        system_serving_status: str(c.system_serving_status),
        approval_status: str(c.approval_status),
        refused_because: keywordRefusal(c),
        cpc_bid_micros: set(c.cpc_bid_micros),
        effective_cpc_bid_micros: set(c.effective_cpc_bid_micros),
        quality_score: num(q.quality_score) || null,
        ad_relevance: str(q.creative_quality_score),
        landing_page_experience: str(q.post_click_quality_score),
        expected_ctr: str(q.search_predicted_ctr),
        first_page_cpc_micros: set(p.first_page_cpc_micros),
        top_of_page_cpc_micros: set(p.top_of_page_cpc_micros),
        final_urls: list(c.final_urls),
        labels: list(c.labels),
      };
    },
  },
  campaign_criterion: {
    table: "ga_negatives",
    change: "CAMPAIGN_CRITERION",
    where: ["campaign_criterion.type = 'KEYWORD'", "campaign_criterion.negative = TRUE"],
    parents: { campaign: (r) => r.campaign_criterion.campaign },
    columns: (r) => {
      const c = r.campaign_criterion;
      return { level: "campaign", google_id: str(c.criterion_id), text: str(c.keyword && c.keyword.text), match_type: str(c.keyword && c.keyword.match_type), status: str(c.status) };
    },
  },
  shared_set: {
    table: "ga_shared_sets",
    change: "SHARED_SET",
    columns: (r) => {
      const s = r.shared_set;
      return { google_id: str(s.id), name: str(s.name), type: str(s.type), status: str(s.status), members: num(s.member_count), campaigns: num(s.reference_count) };
    },
  },
  shared_criterion: {
    table: "ga_negatives",
    where: ["shared_criterion.type = 'KEYWORD'"],
    parents: { shared_set: (r) => r.shared_criterion.shared_set },
    columns: (r) => {
      const c = r.shared_criterion;
      return { level: "list", google_id: str(c.criterion_id), text: str(c.keyword && c.keyword.text), match_type: str(c.keyword && c.keyword.match_type), status: "ENABLED" };
    },
  },
  campaign_shared_set: {
    table: "ga_shared_set_campaigns",
    change: "CAMPAIGN_SHARED_SET",
    parents: { shared_set: (r) => r.campaign_shared_set.shared_set, campaign: (r) => r.campaign_shared_set.campaign },
    columns: (r) => ({ status: str(r.campaign_shared_set.status) }),
  },
  // The account's own exclusions (GA9.3): content labels and placements its ads never show beside,
  // whatever the campaign. Read by the whole read only: `change_status` does not list them.
  customer_negative_criterion: {
    table: "ga_account_exclusions",
    columns: (r) => {
      const c = r.customer_negative_criterion;
      return {
        google_id: str(c.id),
        type: str(c.type),
        content_label: str(c.content_label && c.content_label.type),
        placement: str(c.placement && c.placement.url),
        youtube_channel: str(c.youtube_channel && c.youtube_channel.channel_id),
        placement_list: str(c.placement_list && c.placement_list.shared_set),
      };
    },
  },
  asset: {
    table: "ga_assets",
    change: "ASSET",
    columns: (r) => {
      const a = r.asset;
      const image = a.image_asset || null;
      const size = (image && image.full_size) || {};
      const video = a.youtube_video_asset || {};
      return {
        google_id: str(a.id),
        name: str(a.name),
        type: str(a.type),
        source: str(a.source),
        text: str(
          (a.text_asset && a.text_asset.text) ||
            (a.sitelink_asset && a.sitelink_asset.link_text) ||
            (a.callout_asset && a.callout_asset.callout_text) ||
            (a.structured_snippet_asset && a.structured_snippet_asset.header) ||
            video.youtube_video_title,
        ),
        final_urls: list(a.final_urls),
        image_url: str(size.url),
        width: image ? num(size.width_pixels) || null : null,
        height: image ? num(size.height_pixels) || null : null,
        file_size: image ? num(image.file_size) || null : null,
        mime_type: image ? str(image.mime_type) : null,
        youtube_video_id: str(video.youtube_video_id),
        ...policyColumns(a.policy_summary),
      };
    },
  },
  customer_asset: {
    table: "ga_asset_links",
    change: "CUSTOMER_ASSET",
    parents: { asset: (r) => r.customer_asset.asset },
    columns: (r) => linkColumns("account", r.customer_asset),
  },
  campaign_asset: {
    table: "ga_asset_links",
    change: "CAMPAIGN_ASSET",
    parents: { asset: (r) => r.campaign_asset.asset, campaign: (r) => r.campaign_asset.campaign },
    columns: (r) => linkColumns("campaign", r.campaign_asset),
  },
  ad_group_asset: {
    table: "ga_asset_links",
    change: "AD_GROUP_ASSET",
    parents: { asset: (r) => r.ad_group_asset.asset, ad_group: (r) => r.ad_group_asset.ad_group },
    columns: (r) => linkColumns("ad_group", r.ad_group_asset),
  },
  asset_group_asset: {
    table: "ga_asset_links",
    parents: { asset: (r) => r.asset_group_asset.asset, asset_group: (r) => r.asset_group_asset.asset_group },
    columns: (r) => linkColumns("asset_group", r.asset_group_asset),
  },
  ad_group_ad_asset_view: {
    // An ad's assets with Google's performance label for each.
    table: "ga_asset_links",
    soft: true,
    parents: { asset: (r) => r.ad_group_ad_asset_view.asset, ad: (r) => r.ad_group_ad_asset_view.ad_group_ad },
    columns: (r) => {
      const v = r.ad_group_ad_asset_view;
      return {
        ...linkColumns("ad", { ...v, status: v.enabled ? "ENABLED" : "REMOVED" }),
        pinned_field: str(v.pinned_field),
        performance_label: str(v.performance_label),
      };
    },
  },
  recommendation: {
    table: "ga_recommendations",
    soft: true,
    parents: { campaign: (r) => r.recommendation.campaign, ad_group: (r) => r.recommendation.ad_group, budget: (r) => r.recommendation.campaign_budget },
    columns: (r) => {
      const c = r.recommendation;
      return { type: str(c.type), campaigns: list(c.campaigns), dismissed: c.dismissed === true, impact: c.impact || null };
    },
  },
  // Which conversion actions each campaign bids on (GA7.4). Not in Google's change list: read daily.
  custom_conversion_goal: {
    table: "ga_custom_goals",
    soft: true,
    columns: (r) => {
      const c = r.custom_conversion_goal;
      return { google_id: str(c.id), name: str(c.name), status: str(c.status), conversion_actions: list(c.conversion_actions) };
    },
  },
  campaign_conversion_goal: {
    table: "ga_campaign_goals",
    soft: true,
    parents: { campaign: (r) => r.campaign_conversion_goal.campaign },
    columns: (r) => {
      const c = r.campaign_conversion_goal;
      return { category: str(c.category), origin: str(c.origin), biddable: c.biddable === true };
    },
  },
  conversion_goal_campaign_config: {
    table: "ga_goal_configs",
    soft: true,
    parents: { campaign: (r) => r.conversion_goal_campaign_config.campaign, custom_goal: (r) => r.conversion_goal_campaign_config.custom_conversion_goal },
    columns: (r) => ({ goal_config_level: str(r.conversion_goal_campaign_config.goal_config_level) }),
  },
  recommendation_subscription: {
    // Written to the account's row: which recommendations Google applies by itself (decision 13).
    account: true,
    soft: true,
  },
};

function linkColumns(level, l) {
  return { level, field_type: str(l.field_type), status: str(l.status), primary_status: str(l.primary_status), source: str(l.source) };
}

/** Which table each parent column points at. */
const PARENT_TABLE = {
  budget: "ga_budgets",
  bidding_strategy: "ga_bidding_strategies",
  campaign: "ga_campaigns",
  ad_group: "ga_ad_groups",
  asset_group: "ga_asset_groups",
  ad: "ga_ads",
  asset: "ga_assets",
  shared_set: "ga_shared_sets",
  custom_goal: "ga_custom_goals",
};

/** The order of a whole read: parents before their children. */
const ORDER = [
  "label",
  "conversion_action",
  "campaign_budget",
  "bidding_strategy",
  "campaign",
  "ad_group",
  "asset_group",
  "ad_group_ad",
  "ad_group_criterion",
  "campaign_criterion",
  "shared_set",
  "shared_criterion",
  "campaign_shared_set",
  "customer_negative_criterion",
  "asset",
  "customer_asset",
  "campaign_asset",
  "ad_group_asset",
  "asset_group_asset",
  "ad_group_ad_asset_view",
  "recommendation",
  "recommendation_subscription",
  "custom_conversion_goal",
  "campaign_conversion_goal",
  "conversion_goal_campaign_config",
];

for (const [name, kind] of Object.entries(KINDS)) {
  kind.name = name;
  kind.select = [...gaql.fieldsOf(name), ...(kind.extra || [])];
  if (!kind.tables) kind.tables = kind.table ? [kind.table] : [];
}

/** The tables a parent column's children are in: `{ ga_campaigns: [{ table, column }] }`. */
const CHILDREN = {};
for (const kind of Object.values(KINDS)) {
  for (const column of Object.keys(kind.parents || {})) {
    for (const table of kind.tables) {
      const parentTable = PARENT_TABLE[column];
      (CHILDREN[parentTable] = CHILDREN[parentTable] || []).push({ table, column });
    }
  }
}
for (const [t, links] of Object.entries(CHILDREN)) CHILDREN[t] = links.filter((l, i) => links.findIndex((x) => x.table === l.table && x.column === l.column) === i);

/** The `change_status` type → the kind it names. */
const BY_CHANGE = Object.fromEntries(Object.values(KINDS).filter((k) => k.change).map((k) => [k.change, k.name]));
/** The `change_status` field holding the resource name of each type. */
const CHANGE_FIELD = Object.fromEntries(Object.values(KINDS).filter((k) => k.change).map((k) => [k.change, k.name]));

/** The query of a kind: all of it, or the resources named. */
function queryOf(kind, names = null) {
  const where = [...(kind.where || [])];
  if (names) where.push(`${kind.name}.resource_name IN (${names.map(gaql.quote).join(", ")})`);
  return gaql.query({ select: kind.select, from: kind.name, where });
}

//
// Writing what was read
//

const chunks = (values, n = ROWS) => {
  const out = [];
  for (let i = 0; i < values.length; i += n) out.push(values.slice(i, i + n));
  return out;
};

/** Rows of `table` by resource name. */
async function byName(db, table, names) {
  const out = new Map();
  for (const part of chunks([...new Set(names.filter(Boolean))])) {
    for (const row of await db[table].where({ resource_name: { in: part } }).limit(ROWS).rows()) out.set(row.resource_name, row);
  }
  return out;
}

/**
 * Write rows of one kind read from Google: new ones inserted, changed ones updated, the rest only
 * stamped as read. A parent the mirror does not have yet is left empty, with its resource name, and
 * filled in when the parent is written. Answers `{ read, new, changed }`.
 */
async function writeRows(db, acct, kind, rows, now) {
  const read_at = new Date(now).toISOString();
  const counts = { read: rows.length, new: 0, changed: 0 };
  if (kind.account) {
    // Recommendation subscriptions: on the account's row.
    const subs = rows.map((r) => r.recommendation_subscription).map((s) => ({ type: str(s.type), status: str(s.status), since: str(s.create_date_time) }));
    await db.ga_accounts.where({ id: acct.id }).update({ auto_applied_recommendations: subs.filter((s) => s.status === "ENABLED") });
    return counts;
  }
  const resource = (r) => r[kind.name].resource_name;
  const parents = Object.entries(kind.parents || {});
  const parentIds = {};
  for (const [column, of] of parents) parentIds[column] = await byName(db, PARENT_TABLE[column], rows.map(of));

  for (const table of kind.tables) {
    const mine = rows.filter((r) => (kind.tableOf ? kind.tableOf(r) : kind.table) === table && resource(r));
    if (!mine.length) continue;
    const have = await byName(db, table, mine.map(resource));
    const unchanged = [];
    for (const r of mine) {
      const name = resource(r);
      const columns = kind.columns(r, acct);
      for (const [column, of] of parents) {
        const parentName = str(of(r));
        columns[`${column}_resource`] = parentName;
        columns[column] = parentName ? (parentIds[column].get(parentName) || {}).id ?? null : null;
      }
      const row = have.get(name);
      const same =
        row &&
        row.at_google &&
        row.account === acct.id &&
        stable(row.data) === stable(r) &&
        parents.every(([column]) => row[column] === columns[column]);
      if (same) {
        unchanged.push(row.id);
        continue;
      }
      const values = { ...columns, account: acct.id, customer_id: acct.customer_id, data: r, at_google: true, read_at, gone_at: null };
      if (row) {
        await db[table].where({ id: row.id }).update(values);
        counts.changed += 1;
      } else {
        const saved = await db[table].insert({ resource_name: name, ...values });
        counts.new += 1;
        // Rows read before this one, their parent, get it now.
        for (const { table: child, column } of CHILDREN[table] || []) {
          await db[child].where({ [`${column}_resource`]: name, [column]: null }).update({ [column]: saved.id });
        }
      }
    }
    for (const part of chunks(unchanged)) await db[table].where({ id: { in: part } }).update({ read_at });
  }
  return counts;
}

/** Mark gone the rows of `tables` with these resource names (a changes read asked, Google did not give). */
async function markNamesGone(db, tables, names, now) {
  let gone = 0;
  for (const table of tables) {
    for (const part of chunks(names)) {
      const out = await db[table].where({ resource_name: { in: part }, at_google: true }).update({ at_google: false, gone_at: new Date(now).toISOString() });
      gone += out.updated || 0;
    }
  }
  return gone;
}

/** After a whole read: what the mirror has of the account in `tables` that the read did not give is gone. */
async function markGone(db, acct, tables, started, now) {
  let gone = 0;
  for (const table of tables) {
    for (;;) {
      const rows = await db[table].where({ account: acct.id, at_google: true, read_at: { lt: started } }).limit(ROWS).rows();
      if (!rows.length) break;
      await db[table].where({ id: { in: rows.map((r) => r.id) } }).update({ at_google: false, gone_at: new Date(now).toISOString() });
      gone += rows.length;
      if (rows.length < ROWS) break;
    }
  }
  return gone;
}

//
// Reads
//

/** A failure that passes: Google unreachable, busy, or its quota. The read goes on later. */
const passing = (e) => !!(e && (e.rate_limited || e.transient || e.unanswered));

const CHANGES_QUERY = (from, to) =>
  gaql.query({
    select: gaql.fieldsOf("change_status"),
    from: "change_status",
    where: [`change_status.last_change_date_time >= ${gaql.quote(from)}`, `change_status.last_change_date_time <= ${gaql.quote(to)}`],
    orderBy: "change_status.last_change_date_time",
    limit: CHANGES_LIMIT,
  });

/**
 * What changed in an account between two times on its clock: `{ names: { kind: [resource names] },
 * removed: [...], full }`, `full` when Google listed as many as it gives, so a whole read is needed.
 */
async function changedSince(cfg, acct, from, to) {
  const rows = await gads.searchStream(acct.customer_id, CHANGES_QUERY(from, to), cfg, { login: acct.login_customer_id || null });
  const names = {};
  const removed = [];
  for (const r of rows) {
    const c = r.change_status || {};
    const kind = BY_CHANGE[c.resource_type];
    const name = kind && str(c[CHANGE_FIELD[c.resource_type]]);
    if (!name) continue;
    (names[kind] = names[kind] || []).push(name);
    if (c.resource_status === "REMOVED") removed.push(name);
  }
  for (const k of Object.keys(names)) names[k] = [...new Set(names[k])];
  return { names, removed, full: rows.length >= CHANGES_LIMIT, count: rows.length };
}

/**
 * Read one kind (all of it, or the names given) and write it. Answers the counts; with names, those
 * Google did not give are marked gone.
 */
async function readKind(db, cfg, acct, kindName, names, now) {
  const kind = KINDS[kindName];
  const rows = await gads.searchStream(acct.customer_id, queryOf(kind, names), cfg, { login: acct.login_customer_id || null });
  const counts = await writeRows(db, acct, kind, rows, now);
  counts.gone = 0;
  if (names) {
    const given = new Set(rows.map((r) => r[kind.name].resource_name));
    counts.gone = await markNamesGone(db, kind.tables, names.filter((n) => !given.has(n)), now);
  }
  return counts;
}

module.exports = {
  KINDS,
  ORDER,
  PARENT_TABLE,
  CHILDREN,
  BY_CHANGE,
  NAMES_PER_QUERY,
  CHANGES_LIMIT,
  CHANGES_OVERLAP_MS,
  stable,
  refusal,
  keywordRefusal,
  queryOf,
  writeRows,
  markGone,
  markNamesGone,
  changedSince,
  readKind,
  passing,
  idOf,
  chunks,
  byName,
};
