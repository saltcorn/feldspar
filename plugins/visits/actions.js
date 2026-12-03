// The module's actions (TODO-web-analytics WA3.2, WA3.3): what a trigger runs, and what code
// calls through an exposed trigger.
//
// - `record_conversion`: **Record conversion**, run by a trigger on the table whose rows are the
//   conversions (an order inserted, a lead, a payment that succeeded);
// - `link_visitor`: the visitor of the request that raised the event linked to its signed-in
//   user, for a trigger on something users do once signed in, so a conversion recorded later for
//   the user alone still finds the visitor's ad clicks;
// - `retract_conversion` (WA3.5): an order's conversion withdrawn, or restated at a lower value,
//   after a refund or a cancellation (`retract.js`).
//
// Record conversion's settings are **fields of the triggering row, or values**: a setting that
// names one of the row's fields reads that field (`total`, `email`); for the name, the value and
// the currency anything else is the value itself (`purchase`, `49`, `EUR`). The order, email,
// phone, user and visitor are a row's or nobody's: a value written into a trigger would be the
// same for every row. A caller's payload names the values outright and wins over the settings,
// for code that records a conversion with no row.

"use strict";

const { fromMinorUnits, linkVisitor, recordConversion, userIdOf } = require("./conversions.js");
const { retractConversion } = require("./retract.js");

/** The setting saying a value is in the currency's smallest unit, as a payment's amount is. */
const MINOR_UNITS = {
  name: "minor_units",
  label: "The value is in cents",
  type: "Bool",
  default: false,
  sublabel: "The value is in the currency's smallest unit (1999 for 19.99), as a payment's amount is",
};

/** What a setting says, for the row: the row's field it names, else itself when `literal`. */
function fromRow(setting, row, literal = true) {
  if (setting === undefined || setting === null) return undefined;
  if (typeof setting !== "string") return literal ? setting : undefined;
  const text = setting.trim();
  if (!text) return undefined;
  if (row && typeof row === "object" && Object.prototype.hasOwnProperty.call(row, text)) return row[text];
  return literal ? text : undefined;
}

/** The inputs Record conversion takes, each a setting and a payload key, and whether a setting
 * may be the value itself rather than a field. */
const INPUTS = {
  name: true,
  value: true,
  currency: true,
  order_ref: false,
  email: false,
  phone: false,
  user: false,
  visitor: false,
};

/** Record conversion's settings: each a field of the row, or a value. */
const RECORD_FIELDS = [
  {
    name: "name",
    label: "Conversion",
    type: "String",
    required: true,
    sublabel: "What it is: purchase, lead, sign_up… — the name the mappings send to each platform",
  },
  { name: "value", label: "Value", type: "String", sublabel: "A field (total) or a number, in the currency's major unit" },
  MINOR_UNITS,
  { name: "currency", label: "Currency", type: "String", sublabel: "A field or a code (EUR); empty for the default currency" },
  {
    name: "order_ref",
    label: "Order",
    type: "String",
    default: "id",
    sublabel: "A field identifying what was bought or signed up for: a repeat of it is ignored. Empty: never a repeat",
  },
  { name: "email", label: "Email", type: "String", sublabel: "A field; hashed before it is kept, and sent only hashed. Empty: the user's" },
  { name: "phone", label: "Phone", type: "String", sublabel: "A field; hashed as the email" },
  { name: "user", label: "User", type: "String", sublabel: "A field holding the user's id. Empty: whoever's request wrote the row" },
  {
    name: "visitor",
    label: "Visitor",
    type: "String",
    sublabel:
      "A field holding the visitor id. Empty: the row's field the module's settings name, else the " +
      "visitor of the request that wrote the row, else the visitor last seen with the user",
  },
];

/** The inputs of one run, from the settings over the row and the payload over them. */
function inputsOf({ configuration, row, payload }) {
  const config = configuration || {};
  const body = payload && typeof payload === "object" && !Array.isArray(payload) ? payload : {};
  const inputs = {};
  for (const [key, literal] of Object.entries(INPUTS)) {
    const given = Object.prototype.hasOwnProperty.call(body, key) ? body[key] : fromRow(config[key], row, literal);
    if (given !== undefined) inputs[key] = given;
  }
  return inputs;
}

/** `record_conversion`. */
const record_conversion = (moduleConfiguration) => ({
  description:
    "Record a conversion — an order, a lead, a sign-up — from the row that makes it, attributed " +
    "to the visitor's ad clicks and sources, and queued for each ad platform it is mapped to " +
    "that the visitor's consent allows. Each setting is a field of the row or a value. Run it from " +
    "a trigger on the table (on insert, or on the update that makes a row a conversion), or call " +
    "it with { name, value, currency, order_ref, email, phone, user, visitor }.",
  configFields: RECORD_FIELDS,
  payload: {
    object: {
      name: { optional: "string" },
      value: { optional: "json" },
      currency: { optional: "string" },
      order_ref: { optional: "json" },
      email: { optional: "string" },
      phone: { optional: "string" },
      user: { optional: "json" },
      visitor: { optional: "string" },
    },
  },
  returns: {
    object: {
      conversion: "int",
      duplicate: "bool",
      visitor: "bool",
      attributed: { array: "string" },
      deliveries: "int",
    },
  },
  run: async (argument) => {
    const settings = moduleConfiguration || {};
    const { db, row, user, visitor } = argument;
    const inputs = inputsOf(argument);
    if (inputs.visitor === undefined || inputs.visitor === null || inputs.visitor === "") {
      // The row's own visitor field, then the visitor of the request that wrote it (WA1.10).
      const field = typeof settings.visitor_field === "string" && settings.visitor_field.trim() ? settings.visitor_field.trim() : "visitor";
      inputs.visitor = (row && typeof row === "object" && row[field]) || visitor || null;
    }
    // The user: the one a setting names, else the caller, if signed in.
    if (inputs.user === undefined || inputs.user === null || inputs.user === "") inputs.user = userIdOf(user) ? user : null;
    if (argument.configuration && argument.configuration.minor_units) {
      inputs.value = fromMinorUnits(inputs.value, inputs.currency || settings.default_currency);
    }
    return recordConversion(db, settings, { ...inputs, via: "server" });
  },
});

/** `link_visitor` (WA3.3). */
const link_visitor = {
  description:
    "Link the visitor of the request that raised the event to its signed-in user, so a " +
    "conversion recorded later for the user alone (a trial that converts, a renewal) is " +
    "attributed to the ads that brought them. Run it from a trigger on something users do once " +
    "signed in. Answers { linked }.",
  returns: { object: { linked: "bool" } },
  run: async ({ db, user, visitor }) => ({ linked: await linkVisitor(db, visitor, user) }),
};

/** Retract conversion's settings: each a field of the row, or (the name and the value) a value. */
const RETRACT_FIELDS = [
  {
    name: "order_ref",
    label: "Order",
    type: "String",
    required: true,
    default: "id",
    sublabel: "The field identifying the order, as Record conversion was given it",
  },
  { name: "name", label: "Conversion", type: "String", sublabel: "A field or a name: only that conversion of the order. Empty: all of them" },
  {
    name: "value",
    label: "Value now",
    type: "String",
    sublabel: "A field or a number: what the order is worth after a partial refund, which restates it. Empty or 0 retracts it",
  },
  MINOR_UNITS,
];

/** `retract_conversion` (WA3.5). */
const retract_conversion = {
  description:
    "Retract an order's conversion after a refund or a cancellation, or restate its value after " +
    "a partial refund: deliveries not yet sent are dropped, and a platform already sent it is " +
    "sent an adjustment where it takes one (Google; Meta does not). Run it from a trigger on the " +
    "refund, or call it with { order_ref, name, value }.",
  configFields: RETRACT_FIELDS,
  payload: { object: { order_ref: { optional: "json" }, name: { optional: "string" }, value: { optional: "json" } } },
  returns: { object: { retracted: "int", restated: "int", adjustments: "int", unadjustable: { array: "string" } } },
  run: async ({ configuration, row, payload, db }) => {
    const config = configuration || {};
    const body = payload && typeof payload === "object" && !Array.isArray(payload) ? payload : {};
    const pick = (key, literal) => (Object.prototype.hasOwnProperty.call(body, key) ? body[key] : fromRow(config[key], row, literal));
    let value = pick("value", true);
    if (config.minor_units && value !== undefined && value !== null && value !== "") {
      const conversion = await db.vc_conversions.where({ order_ref: String(pick("order_ref", false)) }).first();
      value = fromMinorUnits(value, conversion && conversion.currency);
    }
    return retractConversion(db, { order_ref: pick("order_ref", false), name: pick("name", true), value });
  },
};

/** The actions, for the module's settings. */
function actionsFor(moduleConfiguration = {}) {
  return {
    record_conversion: record_conversion(moduleConfiguration),
    link_visitor,
    retract_conversion,
  };
}

module.exports = { actionsFor, inputsOf, fromRow, RECORD_FIELDS, RETRACT_FIELDS };
