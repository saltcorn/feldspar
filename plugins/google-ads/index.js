// **Google ads** — the module `@saltcorn/feldspar-google-ads` (TODO-google-ads.md): Google Search
// and Display ads run by an agency for its clients, from the marketing instance. Developed here,
// and moved to its own repository before anything is merged (GA18), so nothing in it imports from
// this repository or from Meta ads.
//
// The parts:
// - `settings.js`: the module's settings — the Google Ads API's address and version, the Cloud
//   project's access level, the manager account, the OAuth fallback's client, the roles that may
//   approve spending, and the Marketing module's tables it reads.
//
// GA1: the module, empty. It declares its settings and what it reads, and does nothing else yet.

"use strict";

const { configuration_workflow, reads } = require("./settings.js");

module.exports = {
  sc_plugin_api_version: 1,
  configuration_workflow,
  // The Marketing module's tables (decision 7), read-only, admitted by the server only because
  // the saved settings name them.
  reads,
};
