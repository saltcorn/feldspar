// A module with a say over an application's visitors (TODO-web-analytics WA9.1, WA9.4): what it
// answers is in the page's path, and what it is told goes into a table of its own.

module.exports = {
  sc_plugin_api_version: 1,
  tables: [
    {
      name: "say_events",
      fields: [
        { name: "name", type: "text" },
        { name: "told", type: "json" },
      ],
    },
  ],
  page_scripts: { s: { description: "Nothing", source: "(() => {})();" } },
  visitors: {
    cookies: ["say_choice", "sc_session"],
    check: async (req) => {
      if (req.path === "/null") return null;
      if (req.path === "/throw") throw new Error("the check fell over");
      if (req.path === "/slow") return await new Promise(() => {});
      if (req.path === "/half") return { count: true };
      return {
        count: req.crawler === false,
        identify: req.cookies.say_choice === "yes" && Boolean(req.visitor) && req.app.scripts.includes("s"),
      };
    },
    event: async (req, ctx) => {
      if (req.event.name === "bad") throw new Error("the event fell over");
      await ctx.db.say_events.insert({
        name: req.event.name,
        told: { path: req.path, props: req.event.props, browser: req.event.browser, visitor: req.visitor, cookies: req.cookies },
      });
    },
  },
};
