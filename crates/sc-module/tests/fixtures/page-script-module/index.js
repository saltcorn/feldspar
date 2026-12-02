// A module that supplies a script for an application's pages
// (TODO-web-analytics WA1.1), and webhooks that answer what the server told
// them about the request (WA1.5, WA1.7, WA1.7a, WA1.9). Supplying a script
// changes nothing: an application runs it once its admin switches it on.
//
// Its action records the `visitor` its argument carries (WA1.10) in its own
// table, so a test can see which write came from which visitor.

module.exports = {
  sc_plugin_api_version: 1,
  tables: [
    {
      name: "pagescript_seen",
      fields: [
        { name: "visitor", type: "text" },
        { name: "item", type: "text" },
      ],
    },
  ],
  page_scripts: {
    collect: {
      description: "Counts page views",
      source: "window.__counted = (window.__counted || 0) + 1;",
      cookies: ["pv_consent"],
    },
    // Not offered: it does not parse as a classic script.
    broken: {
      description: "A module script",
      source: "export const x = 1;",
    },
  },
  webhooks: {
    // Declares nothing: told no visitor and none of the cookies.
    echo: {
      description: "Answers what the server knows about the request",
      methods: ["GET", "POST"],
      handle: async (req) => ({
        status: 200,
        body: {
          app: req.app,
          ip: req.ip,
          hosts: req.hosts,
          country: req.country,
          region: req.region,
          visitor: req.visitor,
          cookies: req.cookies,
          cookie: req.headers.cookie || null,
        },
      }),
    },
    // Asks for the visitor and its own cookie; `other_cookie` is not its to
    // ask for, and is an issue on the card.
    visit: {
      description: "Keeps or forgets the visitor",
      methods: ["GET", "POST"],
      visitor: true,
      cookies: ["pagescript_consent", "other_cookie"],
      handle: async (req) => {
        const told = {
          visitor: req.visitor,
          // The id a "keep" answer sets, when the request carried none (WA2.5).
          newVisitor: req.newVisitor,
          // The names of this module's page scripts the application switched on.
          scripts: req.app ? req.app.scripts : null,
          cookies: req.cookies,
          country: req.country,
          region: req.region,
          ip: req.ip,
        };
        if (req.query.do === "keep") {
          return {
            status: 200,
            body: told,
            visitor: "keep",
            cookies: { pagescript_consent: { value: "granted", max_age: 60 } },
            // Not the module's to set: dropped.
            headers: { "set-cookie": "sc_session=forged; Path=/" },
          };
        }
        if (req.query.do === "forget") {
          return {
            status: 200,
            body: told,
            visitor: "forget",
            cookies: { pagescript_consent: null, sc_session: { value: "forged" } },
          };
        }
        return { status: 200, body: told };
      },
    },
  },
  actions: {
    record_visitor: {
      description: "Records the visitor of the write that ran it",
      run: async ({ visitor, row, db }) => {
        await db.pagescript_seen.insert({ visitor, item: row ? row.item : null });
        return null;
      },
    },
  },
};
