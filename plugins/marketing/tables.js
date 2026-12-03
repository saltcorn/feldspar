// **The module's tables** (TODO-web-analytics WA10.7), for admins only.

"use strict";

const ADMIN = { min_role_read: 1, min_role_write: 1 };

const text = (name, label, description) => ({ name, type: "text", label, ...(description ? { description } : {}) });
const time = (name, label) => ({ name, type: "timestamp", label });

/** Where the visitors of a result came from. Ids as text: an ads platform's are too long for a number. */
const ORIGIN = [
  text("platform", "Ad platform"),
  text("campaign", "Campaign"),
  text("campaign_id", "Campaign id"),
  text("ad_set", "Ad set id"),
  text("ad", "Ad id"),
];

const COUNTS = [
  { name: "merged", type: "bool", label: "Small groups", description: "Groups too small to be shown apart, added together" },
  { name: "visitors", type: "int", label: "Visitors" },
  { name: "conversions", type: "int", label: "Conversions" },
  { name: "revenue", type: "float", label: "Revenue" },
  {
    name: "currency",
    type: "text",
    label: "Currency",
    description: "A group with sales in several currencies has a row for each; its counts are on the first",
  },
];

const DAY = { name: "day", type: "date", required: true, label: "Day", description: "The UTC day of the visit" };
const PROPERTY = { name: "property", references: "mk_properties", required: true, label: "Property" };

const tables = [
  {
    name: "mk_properties",
    label: "Properties",
    description: "The Feldspar instances this one sends briefs to and collects results from.",
    fields: [
      { name: "name", type: "text", required: true, unique: true, label: "Name" },
      { name: "address", type: "text", required: true, label: "Address", description: "Where its admin UI is: https://admin.example.com" },
      { name: "token", secret: true, label: "Link token", description: "Made on the property: Settings, then Marketing" },
      { name: "enabled", type: "bool", required: true, default: true, label: "Enabled" },
      { name: "permissions", type: "json", label: "Permissions", description: "What the link may be used for, as the property says" },
      { name: "applications", type: "json", label: "Applications", description: "The applications it takes briefs for, as the property says" },
      time("expires_at", "Link ends"),
      text("problem", "Problem", "Why it could not be reached, or what must be fixed"),
      time("contacted_at", "Last reached"),
      time("results_at", "Results fetched"),
    ],
    ...ADMIN,
  },
  {
    name: "mk_briefs",
    label: "Briefs",
    description: "The pages this instance asks its properties for. Tick Send to send one, and again after a change.",
    fields: [
      PROPERTY,
      { name: "application", type: "text", required: true, label: "Application", description: "Its name on the property" },
      { name: "title", type: "text", required: true, label: "Title" },
      { name: "text", type: "text", required: true, label: "What the page says and shows" },
      { name: "path", type: "text", required: true, label: "Path", description: "/landing/spring" },
      text("goal", "Goal", "What a visitor should do"),
      { name: "images", type: "json", label: "Images", description: '[{"name": "hero.png", "data": "<base64>"}]' },
      { name: "ads", type: "json", label: "Ad ids", description: '["120210000000000001"], each in quotes' },
      { name: "starts_on", type: "date", label: "First day" },
      { name: "ends_on", type: "date", label: "Last day" },
      text("after_end", "Afterwards", "The path its visitors are sent to when it has ended"),
      { name: "send", type: "bool", required: true, default: false, label: "Send" },
      { name: "retire", type: "bool", required: true, default: false, label: "Retire" },
      time("sent_at", "Sent"),
      text("status", "Status", "received, building, ready, published, refused or retired"),
      text("reason", "Reason", "Why the property refused it"),
      text("live_url", "Live address", "For your ads"),
      text("preview_url", "Preview", "A link that ends"),
      time("preview_until", "Preview ends"),
      text("problem", "Problem", "Why it could not be sent"),
    ],
    indexes: [["property"]],
    ...ADMIN,
  },
  {
    name: "mk_results",
    label: "Results",
    description: "Totals by day of visit. To compare with what an ad cost, match day and ad.",
    fields: [PROPERTY, DAY, text("application", "Application"), text("landing_page", "Landing page"), ...ORIGIN, { name: "visits", type: "int", label: "Visits" }, ...COUNTS],
    indexes: [["property", "day"], ["ad"]],
    ...ADMIN,
  },
  {
    name: "mk_test_results",
    label: "A/B test results",
    description: "Totals by the day a visitor was first shown a variant.",
    fields: [PROPERTY, DAY, text("application", "Application"), text("experiment", "Test"), text("variant", "Variant"), ...ORIGIN, ...COUNTS],
    indexes: [["property", "day"]],
    ...ADMIN,
  },
];

module.exports = { tables };
