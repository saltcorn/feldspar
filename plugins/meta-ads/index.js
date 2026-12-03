// **Meta ads** — the module `@feldspar/meta-ads` (TODO-meta-ads.md): Facebook and Instagram ads
// run by an agency for its clients, from the marketing instance. Developed here, and moved to its
// own repository before anything is merged (MA13), so nothing in it imports from this repository.
//
// The parts:
// - `settings.js`: the module's settings — the Graph API's address and version, the agency's Meta
//   app, and the Marketing module's tables it reads.
//
// MA0: the module, empty. It declares its settings and what it reads, and does nothing else yet.

"use strict";

const { configuration_workflow, reads } = require("./settings.js");

module.exports = {
  sc_plugin_api_version: 1,
  configuration_workflow,
  // The Marketing module's tables (decision 5), read-only, admitted by the server only because
  // the saved settings name them.
  reads,
};
