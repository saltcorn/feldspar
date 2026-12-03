// **Marketing** (TODO-web-analytics WA10.7): the side of the marketing link that calls. An instance
// ads are run from has this module; the instances with the pages have a link for it.

"use strict";

const { tables } = require("./tables.js");
const { SYNC_FIELDS, start } = require("./sync.js");

module.exports = {
  sc_plugin_api_version: 1,
  tables,
  configuration_workflow: () => ({ steps: [{ name: "Results", form: { fields: SYNC_FIELDS } }] }),
  services: {
    sync: {
      description: "Sends briefs to the properties, reads what became of them, and fetches their results",
      start: (ctx) => start(ctx),
    },
  },
};
