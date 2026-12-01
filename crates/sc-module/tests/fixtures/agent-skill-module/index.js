// A module that supplies an **agent skill** with what this system adds to v1's skills
// (TODO-app-constructor AC12.1).
//
// `notes` keeps notes in the `notes` table. `save_note` writes one and changes things,
// `count_notes` reads them through `db` and only looks, and `wipe_notes` is for an administrator
// at the console only. `which_run` answers the run it was called in. Its session header counts the notes. The second skill has no name, which
// is an issue on the card.
const Table = require("@saltcorn/data/models/table");

class NotesSkill {
  static skill_name = "Notes";
  static trait_name = "notes";
  static description = "Keeps notes";
  static configFields = () => [{ name: "tag", label: "Tag", type: "String" }];

  constructor(cfg) {
    Object.assign(this, cfg);
  }

  systemPrompt() {
    return "Write notes.";
  }

  provideTools() {
    return [
      {
        type: "function",
        function: {
          name: "save_note",
          description: "Save one note",
          parameters: { type: "object", properties: { text: { type: "string" } }, required: ["text"] },
        },
        mutates: true,
        process: async (args) => {
          await Table.findOne("notes").insertRow({ text: `${this.tag || ""}${args.text}` });
          return { saved: args.text };
        },
      },
      {
        type: "function",
        function: { name: "wipe_notes", description: "Delete every note (here: says it would)" },
        mutates: true,
        admin_only: true,
        process: async () => ({ wiped: true }),
      },
      {
        type: "function",
        function: { name: "count_notes", description: "Count the notes" },
        // `db`, the code bodies' chain, as the run's caller.
        process: async (_args, { db, user }) => ({ count: await db.notes.count(), user: user && user.email }),
      },
      {
        type: "function",
        function: { name: "which_run", description: "Say which run this is" },
        // `run`: its id, and what this module started it with (`skill_context`).
        process: async (_args, { run }) => run,
      },
    ];
  }

  async sessionHeader({ db }) {
    return `Notes tagged ${this.tag}: ${await db.notes.count()}`;
  }
}

class Unnamed {
  provideTools() {
    return [];
  }
}

module.exports = {
  sc_plugin_api_version: 1,
  plugin_name: "agent-skills",
  agent_skills: [NotesSkill, Unnamed],
};
