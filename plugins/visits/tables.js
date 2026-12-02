// The module's tables (TODO-web-analytics WA2.2), all readable and writable by admins only: what
// is in them is about visitors, not for them. WA3 adds the conversion tables.
//
// Nothing here is a reference between the module's own tables except where a row cannot outlive
// what it points at: page views, events and click ids are deleted by age in batches (WA2.9), and
// a foreign key between them would make the order of those deletes matter. An event names its
// page view by `page_id` instead.

"use strict";

const ADMIN = { min_role_read: 1, min_role_write: 1 };

const tables = [
  {
    name: "vc_visitors",
    label: "Visitors",
    description:
      "One row per visitor identified by the visitor cookie: when they were first and last seen, " +
      "where they first came from (for first-touch attribution) and Meta's browser id.",
    fields: [
      { name: "visitor", type: "text", required: true, unique: true, label: "Visitor", description: "The visitor cookie's id" },
      { name: "first_seen", type: "timestamp", label: "First seen" },
      { name: "last_seen", type: "timestamp", label: "Last seen" },
      {
        name: "first_source",
        type: "json",
        label: "First source",
        description: "The first page view's source: referrer, utm_* parameters and click ids",
      },
      {
        name: "fbp",
        type: "text",
        label: "Meta browser id",
        description: "fb.1.<ms>.<random>, made when the visitor is first seen with advertising allowed",
      },
      { name: "user_id", references: "users", label: "User", description: "The signed-in user last seen with this visitor (WA3.3)" },
    ],
    indexes: [["user_id"]],
    ...ADMIN,
  },
  {
    name: "vc_clicks",
    label: "Ad clicks",
    description:
      "The ad click ids a visitor landed with (gclid, gbraid, wbraid, fbclid, msclkid, ttclid, " +
      "li_fat_id), kept only with advertising allowed and deleted after 90 days.",
    fields: [
      { name: "visitor", type: "text", required: true, label: "Visitor" },
      { name: "platform", type: "text", required: true, label: "Platform", description: "google, meta, microsoft, tiktok or linkedin" },
      { name: "kind", type: "text", required: true, label: "Kind", description: "The URL parameter: gclid, gbraid, wbraid, fbclid, msclkid, ttclid or li_fat_id" },
      { name: "click_id", type: "text", required: true, label: "Click id" },
      { name: "fbc", type: "text", label: "Meta click id", description: "fb.1.<ms>.<fbclid>, for an fbclid" },
      { name: "landing_path", type: "text", label: "Landing page" },
      { name: "created_at", type: "timestamp", label: "Clicked" },
    ],
    unique: [["visitor", "kind", "click_id"]],
    indexes: [["visitor", "created_at"], ["created_at"]],
    ...ADMIN,
  },
  {
    name: "vc_pageviews",
    label: "Page views",
    description: "One row per page view of every application with the page script switched on.",
    fields: [
      { name: "site", type: "text", label: "Application", description: "The name of the application it was a page of" },
      { name: "visitor", type: "text", label: "Visitor", description: "The visitor cookie's id, when the visitor is identified by it" },
      {
        name: "identity",
        type: "text",
        label: "Identity",
        description: "Who is counted: a keyed hash of the visitor cookie, or a daily-salted hash when cookieless",
      },
      { name: "session", type: "text", label: "Session" },
      { name: "page_id", type: "text", required: true, unique: true, label: "Page view id", description: "Made by the page script, one per page view" },
      { name: "path", type: "text", label: "Path" },
      { name: "title", type: "text", label: "Title" },
      { name: "referrer_host", type: "text", label: "Referrer host" },
      { name: "referrer_path", type: "text", label: "Referrer path" },
      { name: "utm_source", type: "text", label: "utm_source" },
      { name: "utm_medium", type: "text", label: "utm_medium" },
      { name: "utm_campaign", type: "text", label: "utm_campaign" },
      { name: "utm_term", type: "text", label: "utm_term" },
      { name: "utm_content", type: "text", label: "utm_content" },
      { name: "utm_id", type: "text", label: "utm_id" },
      { name: "params", type: "json", label: "Other parameters", description: "The extra URL parameters the settings name (campaignid, adset_id, …)" },
      { name: "click_platform", type: "text", label: "Ad platform", description: "The platform of the click id the page was landed on with, if any" },
      { name: "country", type: "text", label: "Country" },
      { name: "region", type: "text", label: "Region" },
      { name: "regime", type: "text", label: "Regime", description: "opt_in, opt_out or none: the consent regime the visitor was under" },
      { name: "browser", type: "text", label: "Browser" },
      { name: "os", type: "text", label: "Operating system" },
      { name: "device", type: "text", label: "Device", description: "desktop, mobile, tablet or other" },
      { name: "screen_width", type: "int", label: "Screen width" },
      { name: "entry", type: "bool", label: "Entry", description: "The first page view of its session" },
      { name: "engaged_ms", type: "int", label: "Engaged time (ms)" },
      { name: "scroll_pct", type: "int", label: "Scroll depth (%)" },
      { name: "created_at", type: "timestamp", label: "Viewed" },
    ],
    indexes: [["created_at"], ["site", "created_at"], ["session", "created_at"], ["visitor", "created_at"], ["identity", "created_at"]],
    ...ADMIN,
  },
  {
    name: "vc_events",
    label: "Events",
    description: "The events pages track (track(name, props)), outbound links and downloads.",
    fields: [
      { name: "site", type: "text", label: "Application" },
      { name: "visitor", type: "text", label: "Visitor" },
      { name: "session", type: "text", label: "Session" },
      { name: "pageview", type: "text", label: "Page view", description: "The page_id of the page view it happened on" },
      { name: "name", type: "text", required: true, label: "Name" },
      { name: "props", type: "json", label: "Properties" },
      { name: "value", type: "float", label: "Value" },
      { name: "currency", type: "text", label: "Currency" },
      { name: "path", type: "text", label: "Path" },
      { name: "created_at", type: "timestamp", label: "Happened" },
    ],
    indexes: [["created_at"], ["name", "created_at"], ["session"]],
    ...ADMIN,
  },
  {
    name: "vc_consents",
    label: "Consent choices",
    description: "Each choice a visitor made, with what they were asked: kept for the consent period and a year more.",
    fields: [
      { name: "visitor", type: "text", label: "Visitor" },
      { name: "analytics", type: "bool", label: "Analytics" },
      { name: "advertising", type: "bool", label: "Advertising" },
      { name: "regime", type: "text", label: "Regime", description: "What the visitor was asked under: opt_in or opt_out" },
      { name: "region", type: "text", label: "Region", description: "The region or country the regime was decided by" },
      {
        name: "method",
        type: "text",
        label: "How",
        description: "banner (the module's own), api (a site's consent manager calling consent()) or gpc (Global Privacy Control)",
      },
      { name: "created_at", type: "timestamp", label: "Chosen" },
    ],
    indexes: [["visitor", "created_at"], ["created_at"]],
    ...ADMIN,
  },
  {
    name: "vc_salts",
    label: "Salts",
    description:
      "The daily salts cookieless visitors are counted with, deleted after two days, and the " +
      "permanent key visitor ids are hashed with (day \"key\").",
    fields: [
      { name: "day", type: "text", required: true, unique: true, label: "Day", description: "YYYY-MM-DD (UTC), or key" },
      { name: "salt", secret: true, label: "Salt" },
    ],
    ...ADMIN,
  },
];

/** The table names, in the order they are declared. */
const TABLE_NAMES = tables.map((t) => t.name);

module.exports = { tables, TABLE_NAMES };
