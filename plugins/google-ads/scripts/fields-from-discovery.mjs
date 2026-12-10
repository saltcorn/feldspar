// Records the GAQL fields of the resources the module reads, with their types, from Google's REST
// discovery document, into `test/fixtures/fields-<version>.json`, so a test can check every field
// the module asks for without calling Google.
//
//   curl -o /tmp/discovery.json 'https://googleads.googleapis.com/$discovery/rest?version=v26'
//   node scripts/fields-from-discovery.mjs /tmp/discovery.json
//
// Run it again when the pinned API version moves. A field is `resource.path.to.field` in GAQL's
// snake_case; its type is the discovery document's `format` (int64, int32, double), else its
// `type` (string, boolean), with `[]` for a repeated field. Nested messages are walked three levels
// down, which is as deep as the module's fields go.

import { readFileSync, writeFileSync, mkdirSync } from "node:fs";

const [, , path] = process.argv;
if (!path) {
  console.error("usage: node scripts/fields-from-discovery.mjs <discovery.json>");
  process.exit(2);
}
const doc = JSON.parse(readFileSync(path, "utf8"));
const version = doc.version;
const prefix = `GoogleAdsGoogleads${version.toUpperCase()}`;
const schemas = doc.schemas;

const RESOURCES = {
  customer: "Resources__Customer",
  customer_client: "Resources__CustomerClient",
  campaign: "Resources__Campaign",
  campaign_budget: "Resources__CampaignBudget",
  ad_group: "Resources__AdGroup",
  ad_group_ad: "Resources__AdGroupAd",
  ad_group_criterion: "Resources__AdGroupCriterion",
  conversion_action: "Resources__ConversionAction",
  billing_setup: "Resources__BillingSetup",
  label: "Resources__Label",
  bidding_strategy: "Resources__BiddingStrategy",
  asset_group: "Resources__AssetGroup",
  campaign_criterion: "Resources__CampaignCriterion",
  shared_set: "Resources__SharedSet",
  shared_criterion: "Resources__SharedCriterion",
  campaign_shared_set: "Resources__CampaignSharedSet",
  asset: "Resources__Asset",
  customer_asset: "Resources__CustomerAsset",
  campaign_asset: "Resources__CampaignAsset",
  ad_group_asset: "Resources__AdGroupAsset",
  asset_group_asset: "Resources__AssetGroupAsset",
  ad_group_ad_asset_view: "Resources__AdGroupAdAssetView",
  recommendation: "Resources__Recommendation",
  recommendation_subscription: "Resources__RecommendationSubscription",
  change_status: "Resources__ChangeStatus",
  change_event: "Resources__ChangeEvent",
  keyword_view: "Resources__KeywordView",
  search_term_view: "Resources__SearchTermView",
  campaign_conversion_goal: "Resources__CampaignConversionGoal",
  conversion_goal_campaign_config: "Resources__ConversionGoalCampaignConfig",
  custom_conversion_goal: "Resources__CustomConversionGoal",
  customer_negative_criterion: "Resources__CustomerNegativeCriterion",
  user_interest: "Resources__UserInterest",
  topic_constant: "Resources__TopicConstant",
  group_placement_view: "Resources__GroupPlacementView",
  custom_audience: "Resources__CustomAudience",
  asset_group_signal: "Resources__AssetGroupSignal",
  audience: "Resources__Audience",
  metrics: "Common__Metrics",
  segments: "Common__Segments",
};

const snake = (s) => s.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`);
const out = {};

function walk(schemaName, at, depth) {
  const schema = schemas[schemaName];
  if (!schema) throw new Error(`no schema ${schemaName}`);
  for (const [name, prop] of Object.entries(schema.properties || {})) {
    const field = `${at}.${snake(name)}`;
    const repeated = prop.type === "array";
    const item = repeated ? prop.items : prop;
    if (item.$ref) {
      out[field] = `message${repeated ? "[]" : ""}`;
      if (depth < 3) walk(item.$ref, field, depth + 1);
    } else {
      out[field] = `${item.format || item.type}${repeated ? "[]" : ""}`;
    }
  }
}

for (const [resource, schema] of Object.entries(RESOURCES)) walk(`${prefix}${schema}`, resource, 1);

const sorted = Object.fromEntries(Object.keys(out).sort().map((k) => [k, out[k]]));
const target = new URL(`../test/fixtures/fields-${version}.json`, import.meta.url);
mkdirSync(new URL(".", target), { recursive: true });
writeFileSync(target, `${JSON.stringify({ version, revision: doc.revision, fields: sorted }, null, 0).replace(/,"/g, ',\n"')}\n`);
console.log(`${Object.keys(sorted).length} fields of ${version} (revision ${doc.revision}) written to ${target.pathname}`);
