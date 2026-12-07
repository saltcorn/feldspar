// **The module's tables** (TODO-google-ads GA3.1): the agency's clients, the connections (one set
// of Google credentials each), the Google Ads accounts they reach, and alerts. Every table is an
// admin's to read and write; the client portal's read rules come with the portal.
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
];

module.exports = { CONNECTION_KINDS, BILLING, tables };
