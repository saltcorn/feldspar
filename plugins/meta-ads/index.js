// **Meta ads** — the module `@feldspar/meta-ads` (TODO-meta-ads.md): Facebook and Instagram ads
// run by an agency for its clients, from the marketing instance. Developed here, and moved to its
// own repository before anything is merged (MA13), so nothing in it imports from this repository.
//
// The parts:
// - `settings.js`: the module's settings — the Graph API's address and version, the agency's Meta
//   app, and the Marketing module's tables it reads.
// - `graph.js`: the Graph API client (MA1), carried over from Saltcorn 1's module: a connection per
//   access token, signed calls, Meta's errors, retries, batches, and writes through the change log.
// - `ratelimit.js`: Meta's usage headers, per ad account, shared by every call on the worker.
// - `creatives.js`: what an ad says and what it is made of, as v1 worked it out.
// - `common.js`: Meta's values as rows (the query for a kind of object, flattening, numbers).
//
// So far it declares its settings and what it reads; the client is for the parts to come, and
// nothing calls it yet.

"use strict";

const { configuration_workflow, reads } = require("./settings.js");

module.exports = {
  sc_plugin_api_version: 1,
  configuration_workflow,
  // The Marketing module's tables (decision 5), read-only, admitted by the server only because
  // the saved settings name them.
  reads,
};
