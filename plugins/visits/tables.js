// The module's tables (TODO-web-analytics WA2.2, WA3.1), all readable and writable by admins only:
// what is in them is about visitors, not for them.
//
// Nothing here is a reference between the module's own tables except where a row cannot outlive
// what it points at: page views, events and click ids are deleted by age in batches (WA2.9), and
// a foreign key between them would make the order of those deletes matter. An event names its
// page view by `page_id` instead, and a conversion its visitor and session by their ids. A
// delivery cannot outlive its conversion, nor a delivery or a mapping its destination: those
// three are references.

"use strict";

const ADMIN = { min_role_read: 1, min_role_write: 1 };

// What reports read (WA6, `reporting.js`), as plain fields: a dataset cannot look inside JSON.
const DAY = { name: "day", type: "date", label: "Day", description: "The UTC day" };
const origin = (prefix, words) => [
  { name: `${prefix}platform`, type: "text", label: `${words}platform`, description: "The ad platform, for a visit from an ad" },
  { name: `${prefix}source`, type: "text", label: `${words}source` },
  { name: `${prefix}medium`, type: "text", label: `${words}medium` },
  { name: `${prefix}campaign`, type: "text", label: `${words}campaign` },
  { name: `${prefix}campaign_id`, type: "text", label: `${words}campaign id`, description: "The platform's id of the campaign" },
  { name: `${prefix}adgroup_id`, type: "text", label: `${words}ad group id`, description: "The platform's id of the ad group (Google) or ad set (Meta)" },
  { name: `${prefix}ad_id`, type: "text", label: `${words}ad id`, description: "The platform's id of the ad" },
];
const matchedWith = (name, label) => ({ name, type: "int", label, description: "1 or 0, once sent; empty when the platform does not take it" });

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
      {
        name: "last_ip",
        type: "text",
        label: "Last address",
        description:
          "The address of the visitor's last page view, kept only with advertising allowed and only " +
          "for a conversion recorded later from the server (WA3.2); cleared after the click period",
      },
      { name: "last_user_agent", type: "text", label: "Last user agent", description: "As the last address" },
      { name: "last_url", type: "text", label: "Last page", description: "As the last address: the page's address, without its parameters" },
    ],
    indexes: [["user_id"], ["last_seen"]],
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
      DAY,
      ...origin("", "Origin: "),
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
      DAY,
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
      DAY,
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
  {
    name: "vc_conversions",
    label: "Conversions",
    description:
      "One row per conversion (an order, a lead, a sign-up), recorded by the Record conversion " +
      "action from the row that made it, or by a page's track() call: what it was worth, whose " +
      "visit it was, the ad clicks and sources it is attributed to, and the consent it was made under.",
    fields: [
      {
        name: "kind",
        type: "text",
        label: "Kind",
        description:
          "Empty for a conversion. event or page for a funnel event: sent to a platform because a " +
          "mapping says so, not counted as a conversion, deleted after 30 days",
      },
      { name: "name", type: "text", required: true, label: "Conversion", description: "purchase, lead, sign_up, …: what vc_mappings maps to each platform's event" },
      { name: "value", type: "float", label: "Value", description: "In the currency's major unit (49.90)" },
      { name: "currency", type: "text", label: "Currency", description: "ISO 4217" },
      { name: "order_ref", type: "text", label: "Order", description: "What the conversion is of (an order id): one conversion of each name per order" },
      { name: "visitor", type: "text", label: "Visitor" },
      { name: "session", type: "text", label: "Session", description: "The session of the visitor's last page view" },
      { name: "user_id", references: "users", label: "User" },
      { name: "site", type: "text", label: "Application", description: "The application of the visitor's last page view" },
      {
        name: "via",
        type: "text",
        label: "Recorded by",
        description: "server (the Record conversion action, from a row, or a page's goal()) or browser (track(), or a followed <Goal> link)",
      },
      {
        name: "source",
        type: "json",
        label: "Attribution",
        description:
          "clicks: the last ad click of each platform within its window; session: the source of the " +
          "session's entry page; first: the visitor's first source; fbp: Meta's browser id",
      },
      { name: "consent", type: "json", label: "Consent", description: "regime, analytics and advertising, when it was recorded" },
      {
        name: "ip",
        type: "text",
        label: "Address",
        description: "For the platforms' matching: kept only while a delivery is pending",
      },
      { name: "user_agent", type: "text", label: "User agent", description: "As the address" },
      { name: "url", type: "text", label: "Page", description: "As the address: the visitor's last page, without its parameters" },
      {
        name: "hashed",
        type: "json",
        label: "Hashed identifiers",
        description:
          "SHA-256 of the email, the phone and an external id, normalised as each platform asks: " +
          "kept only while a delivery is pending",
      },
      { name: "created_at", type: "timestamp", label: "Converted" },
      {
        name: "retracted_at",
        type: "timestamp",
        label: "Retracted",
        description: "When the Retract conversion action withdrew it (a refund, a cancellation)",
      },
      {
        name: "restated_value",
        type: "float",
        label: "Restated value",
        description: "What it is worth after a partial refund, as Retract conversion restated it",
      },
      DAY,
      ...origin("last_", "Last click: "),
      ...origin("first_", "First visit: "),
      { name: "landing_site", type: "text", label: "Landed on", description: "The application the ad click, or else the session, landed on" },
      { name: "regime", type: "text", label: "Regime", description: "opt_in, opt_out or none, when it was recorded" },
      {
        name: "attribution",
        type: "text",
        label: "Attributed",
        description:
          "ad_click; other (no ad click of theirs); no_consent (advertising was not allowed, so no click " +
          "was kept); no_visitor (it is not known whose visit it was)",
      },
    ],
    unique: [["name", "order_ref"]],
    indexes: [["created_at"], ["visitor", "created_at"], ["user_id"], ["session"]],
    ...ADMIN,
  },
  {
    name: "vc_destinations",
    label: "Conversion destinations",
    description:
      "The ad platform accounts conversions are reported to: a Meta dataset, a Google Ads account. " +
      "Each with the admin's own credentials.",
    fields: [
      { name: "name", type: "text", required: true, unique: true, label: "Name" },
      { name: "platform", type: "text", required: true, label: "Platform", description: "meta or google (later microsoft, tiktok, linkedin)" },
      { name: "enabled", type: "bool", required: true, default: true, label: "Enabled" },
      { name: "settings", type: "json", label: "Settings", description: "What the platform asks for beyond the credentials: a dataset id, a customer id" },
      { name: "credentials", secret: true, label: "Credentials", description: "The access token (Meta), or a service account's key file, its whole JSON (Google)" },
      { name: "base_url", type: "text", label: "API address", description: "Empty for the platform's own; a test points it at a fake server" },
      {
        name: "send_test",
        type: "bool",
        label: "Send a test conversion",
        description: "Tick and save: the delivery service sends one, unticks this and says what happened",
      },
      { name: "test_result", type: "text", label: "Test result", description: "What the last test conversion came to" },
      { name: "problem", type: "text", label: "Problem", description: "What must be fixed before conversions can be sent: an expired token, a missing id" },
      { name: "health", type: "json", label: "Health", description: "What was sent and what failed in the last 28 days, written by the delivery service" },
    ],
    ...ADMIN,
  },
  {
    name: "vc_mappings",
    label: "Conversion mappings",
    description:
      "Which conversions go to which destination, and as what: purchase to Meta's Purchase, to " +
      "Google's conversion action 123. A conversion no mapping names is recorded and not sent.",
    fields: [
      { name: "event", type: "text", required: true, label: "Conversion", description: "The conversion's name, the track() event's, or a path pattern (/products/*)" },
      {
        name: "applies_to",
        type: "text",
        label: "Applies to",
        description:
          "conversion (or empty); event: a track() event sent but not counted as a conversion; page: " +
          "page views whose path matches",
      },
      { name: "destination", references: "vc_destinations", required: true, label: "Destination" },
      { name: "platform_event", type: "text", label: "Platform event", description: "Meta's event name, or Google's conversion action id" },
      { name: "send_value", type: "bool", default: true, label: "Send the value" },
    ],
    unique: [["event", "destination"]],
    ...ADMIN,
  },
  {
    name: "vc_deliveries",
    label: "Conversion deliveries",
    description:
      "The outbox: one row per conversion and destination, and per adjustment of it, delivered by " +
      "the delivery service with retries until it is sent, fails past the platform's deadline, or " +
      "is skipped.",
    fields: [
      { name: "conversion", references: "vc_conversions", required: true, label: "Conversion" },
      { name: "destination", references: "vc_destinations", required: true, label: "Destination" },
      {
        name: "kind",
        type: "text",
        required: true,
        default: "conversion",
        label: "Kind",
        description: "conversion; or retraction or restatement, an adjustment of one already sent",
      },
      { name: "adjustment", type: "json", label: "Adjustment", description: "A restatement's new value and currency" },
      { name: "status", type: "text", required: true, label: "Status", description: "pending; accepted (taken, its result not known yet); sent, failed or skipped" },
      { name: "attempts", type: "int", required: true, default: 0, label: "Attempts" },
      { name: "next_attempt", type: "timestamp", label: "Next attempt" },
      { name: "last_error", type: "text", label: "Last error", description: "Or why it was skipped" },
      { name: "response", type: "json", label: "Response", description: "The platform's answer, such as Meta's match quality" },
      { name: "sent_at", type: "timestamp", label: "Sent" },
      { name: "request_id", type: "text", label: "Request", description: "The platform's id of the request it was accepted in (Google)" },
      { name: "request_index", type: "int", label: "Place in the request", description: "Counted from 0" },
      { name: "next_check", type: "timestamp", label: "Next check", description: "When the platform is next asked what became of an accepted one" },
      { name: "created_at", type: "timestamp", label: "Queued" },
      DAY,
      matchedWith("with_click", "With a click id"),
      matchedWith("with_browser_id", "With a browser id"),
      matchedWith("with_address", "With an address and user agent"),
      matchedWith("with_email", "With an email"),
      matchedWith("with_phone", "With a phone"),
    ],
    unique: [["conversion", "destination", "kind"]],
    indexes: [["status", "next_attempt"], ["status", "next_check"], ["destination", "created_at"]],
    ...ADMIN,
  },
];

/** The table names, in the order they are declared. */
const TABLE_NAMES = tables.map((t) => t.name);

module.exports = { tables, TABLE_NAMES };
