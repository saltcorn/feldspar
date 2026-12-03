// **The module's tables** (TODO-meta-ads MA2.1), for admins only until the client portal (MA11)
// gives a client's own people read rules on some of them.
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

module.exports = { ASSET_KINDS, tables };
