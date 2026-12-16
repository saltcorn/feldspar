// The first-run onboarding, in the dialog language of `flow.ts`.
//
// Shown once, to the first admin to sign in (`authStatus.onboarding_pending`),
// and never again once finished or skipped (`finishOnboarding`). It asks how
// the admin wants to build and then does the setup that answer needs, each
// dialog saying at the top where the same thing is done without it:
//
//   - **Generative AI** — a "Coding agent" switch at the top picks the branch.
//     *Claude Code*: an application with a source directory (its file store
//     made for it), Claude Code switched on and chosen as its coding agent, and
//     the application selected — no LLM provider needed, since Claude Code
//     signs in on its own. *Internal*: an LLM provider (the one already there, or a new one
//     set up in a form here), then either an admin copilot on it with its chat
//     opened, or a React application built from a description with the App
//     Constructor module (installed from the bundled catalog first if it is
//     not), its Plan & build screen opened.
//   - **Point and click** — a Saltcorn UI application, selected in the sidebar,
//     and a pointer to the first table.
//   - **Write code** — the MCP settings for an outside coding agent, or a React
//     application whose code opens in the IDE.
//
// Everything that reaches the server is an `OnboardingFx` effect, so this file
// is the *what* and `effects.ts` the *how*; `script.test.ts` drives it with
// fakes.

import { constructPath } from "../appConstructor";
import type { FieldSpec } from "../settings";
import { ask, finish, flow, form, run, say, t, type Toggle } from "./flow";

/** An LLM provider, as the dialogs need it. */
export type ProviderChoice = { name: string; is_default: boolean };

/** A framework an application can be created with. */
export type FrameworkChoice = { name: string; label: string };

/** A provider backend and the settings it declares. */
export type BackendChoice = { name: string; config_spec: FieldSpec[] };

/** What the onboarding does on the server. */
export interface OnboardingFx {
  providers(): Promise<ProviderChoice[]>;
  backends(): Promise<BackendChoice[]>;
  /** Create a provider with one chat model and make it the default; answers its name. */
  createProvider(provider: {
    name: string;
    backend: string;
    config: Record<string, unknown>;
    model: string;
  }): Promise<string>;
  /** An agent with the `admin_copilot` trait on `provider`, made if there is
   * none; answers its name. */
  copilot(provider: string): Promise<string>;
  /** Whether the App Constructor module (Plan & build) is installed and loaded. */
  constructorInstalled(): Promise<boolean>;
  /** Install the App Constructor module from the bundled catalog. */
  installConstructor(): Promise<void>;
  /** A React application and its construction, planned and built by `agent`
   * (`null`: chosen later in Plan & build's Settings) — the App Constructor's
   * "Application from a description"; answers its id and name. */
  /** `framework` is React when not given. */
  constructApplication(app: {
    name: string;
    agent: string | null;
    framework?: string;
  }): Promise<{ id: string; name: string }>;
  /** Create an application of `framework`, with `codingAgent` as the one its
   * Coding agent tool opens when given; answers its id, name and, for one with a
   * source tree, where its code opens in the IDE and where Claude Code opens
   * in it. */
  createApplication(app: {
    name: string;
    framework: string;
    codingAgent?: "claude";
  }): Promise<{ id: string; name: string; ide: string | null; claude: string | null }>;
  /** The frameworks whose applications have a source directory for Claude
   * Code to work in (a file store setting), React first. */
  sourceFrameworks(): Promise<FrameworkChoice[]>;
  /** Switch Claude Code in the IDE on, for the whole installation. */
  enableClaudeCode(): Promise<void>;
  /** Whether the server finds a `claude` that answers. */
  claudeCodeInstalled(): Promise<boolean>;
  /** Show a hash route behind the dialogs (which selects an application in the
   * sidebar). */
  show(path: string): void;
}

/** The frameworks the two "make an application" branches create. */
export const SALTCORN_UI = "saltcorn-ui";
export const REACT = "react";

/** A plain required text field. */
function text(name: string, label: string, sublabel?: string): FieldSpec {
  return { name, label, type: "text", required: true, options: [], multiline: false, sublabel };
}

/** The setup form's own fields, around the chosen backend's settings. */
export function providerFields(
  backends: BackendChoice[],
  values: Record<string, string>,
): FieldSpec[] {
  const chosen = backends.find((b) => b.name === values.backend) ?? backends[0];
  return [
    text("name", t("Name"), t("How agents refer to this provider.")),
    {
      ...text("backend", t("Backend")),
      options: backends.map((b) => b.name),
      default: backends[0]?.name,
    },
    ...(chosen?.config_spec ?? []),
    text(
      "model",
      t("Model"),
      t("The model's name as the provider knows it, for example claude-sonnet-5-5. More models can be added on the provider's page later."),
    ),
  ];
}

/** The name an application form starts with. */
const APP_FIELDS = [text("name", t("Application name"), t("You can rename it at any time."))];

/** The Generative AI branches, for the switch at the top of their first
 * dialogs. */
const CLAUDE_BRANCH = 0;
const INTERNAL_BRANCH = 1;

/** The "Coding agent" switch, on the branch `selected`. */
function codingAgentSwitch(selected: number): Toggle {
  return {
    label: t("Coding agent"),
    options: [
      { label: t("Claude Code"), go: "ai-claude" },
      { label: t("Internal"), go: "ai" },
    ],
    selected,
  };
}

/** The Claude Code form's fields: a name, and a framework with a directory. */
export function claudeAppFields(frameworks: FrameworkChoice[]): FieldSpec[] {
  return [
    ...APP_FIELDS,
    {
      ...text(
        "framework",
        t("Application type"),
        t("Only the types whose code is kept in a file store, where Claude Code works."),
      ),
      options: frameworks.map((f) => f.name),
      option_labels: frameworks.map((f) => f.label),
      default: frameworks[0]?.name,
    },
  ];
}

export const ONBOARDING = flow<OnboardingFx>({
  start: "welcome",
  steps: {
    welcome: ask({
      title: t("Welcome to Saltcorn"),
      text: t("Let's get your first application started. How do you want to build?"),
      options: [
        {
          label: t("Generative AI"),
          description: t("Build with Claude Code in the browser IDE, or describe what you want and the admin copilot builds it."),
          go: "ai",
        },
        {
          label: t("Point and click"),
          description: t("Design tables, views and pages yourself, with no code."),
          go: "pnc",
        },
        {
          label: t("Write code"),
          description: t("Build with your own coding agent, or write a React application in the browser IDE."),
          go: "code",
        },
      ],
    }),

    // --- Generative AI --------------------------------------------------------

    ai: run({
      busy: t("Looking for an LLM provider…"),
      exits: ["ai-provider", "ai-setup-load"],
      do: async (_ctx, fx) => {
        const providers = await fx.providers();
        const preferred = providers.find((p) => p.is_default) ?? providers[0];
        return preferred
          ? { go: "ai-provider", set: { provider: preferred.name } }
          : "ai-setup-load";
      },
    }),
    "ai-provider": ask({
      toggle: codingAgentSwitch(INTERNAL_BRANCH),
      title: t("Choose an LLM provider"),
      text: t("The admin copilot needs a large language model to talk to. This installation already has one set up: {provider}."),
      options: [
        { label: t("Use {provider}"), description: t("Start building straight away."), go: "ai-choose" },
        {
          label: t("Set up a new provider"),
          description: t("Connect another API key, or a model server of your own."),
          go: "ai-setup-load",
        },
      ],
    }),
    "ai-setup-load": run({
      busy: t("Loading the provider backends…"),
      exits: ["ai-setup"],
      do: async (_ctx, fx) => ({ go: "ai-setup", data: { backends: await fx.backends() } }),
    }),
    "ai-setup": form({
      toggle: codingAgentSwitch(INTERNAL_BRANCH),
      title: t("Set up an LLM provider"),
      note: t("Outside this guide, LLM providers are set up in the sidebar under Agents → LLM providers → New provider, and their models are added on the provider's page."),
      text: t("Building with generative AI needs a large language model. Connect one with its API key, or point Saltcorn at a model server you run."),
      fields: (ctx, values) => providerFields(backendsOf(ctx), values),
      initial: () => ({ name: "default" }),
      submitLabel: t("Set up provider"),
      exits: ["ai-choose"],
      submit: async (values, ctx, fx) => {
        const backends = backendsOf(ctx);
        const backend = values.backend || backends[0]?.name || "";
        const spec = backends.find((b) => b.name === backend)?.config_spec ?? [];
        const config: Record<string, unknown> = {};
        for (const field of spec) {
          const value = values[field.name] ?? "";
          if (value.trim() !== "") config[field.name] = value.trim();
        }
        const name = await fx.createProvider({
          name: values.name.trim(),
          backend,
          config,
          model: (values.model ?? "").trim(),
        });
        return { go: "ai-choose", set: { provider: name } };
      },
    }),
    "ai-choose": ask({
      title: t("How do you want to start?"),
      options: [
        {
          label: t("Chat with the admin copilot"),
          description: t("Ask for tables, actions and applications, one request at a time."),
          go: "ai-copilot",
        },
        {
          label: t("Application from a description"),
          description: t("Describe a whole application in a few paragraphs. It is planned in phases and built task by task, as a React application."),
          go: "ai-app-check",
        },
      ],
    }),
    "ai-copilot": run({
      busy: t("Getting the admin copilot ready…"),
      exits: [],
      do: async (ctx, fx) => ({
        go: finish({ to: "/agents/{agent}/chat" }),
        set: { agent: await fx.copilot(ctx.vars.provider) },
      }),
    }),
    "ai-app-check": run({
      busy: t("Looking for the App Constructor…"),
      exits: ["ai-app", "ai-app-install"],
      do: async (_ctx, fx) => ((await fx.constructorInstalled()) ? "ai-app" : "ai-app-install"),
    }),
    "ai-app-install": say({
      title: t("Install the App Constructor"),
      note: t("Outside this guide, it is installed under Settings → Modules → Available."),
      text: t("Plan & build comes with Saltcorn as the App Constructor module, which is not installed yet. Installing it adds its tables, the Plan & build screen on each React, Vue and React Native application, and the agents that plan and build."),
      buttons: [{ label: t("Install the App Constructor"), go: "ai-app-installing" }],
    }),
    "ai-app-installing": run({
      busy: t("Installing the App Constructor…"),
      exits: ["ai-app"],
      do: async (_ctx, fx) => {
        await fx.installConstructor();
        return "ai-app";
      },
    }),
    "ai-app": form({
      title: t("Application from a description"),
      note: t("Outside this guide, this is Create → Application from a description on Home."),
      text: t("Saltcorn creates a React application and opens Plan & build, where you describe it in a few paragraphs. From that description it plans phases and builds them, one task at a time."),
      fields: () => APP_FIELDS,
      initial: () => ({ name: "My application" }),
      submitLabel: t("Create application"),
      exits: [],
      submit: async (values, _ctx, fx) => {
        // The agent is chosen in Plan & build's Settings, which says so.
        const app = await fx.constructApplication({ name: values.name.trim(), agent: null });
        return { go: finish({ to: constructPath(app.id) }) };
      },
    }),

    // --- Generative AI with Claude Code ---------------------------------------

    "ai-claude": run({
      busy: t("Loading the application types…"),
      exits: ["ai-claude-app"],
      do: async (_ctx, fx) => ({
        go: "ai-claude-app",
        data: { frameworks: await fx.sourceFrameworks() },
      }),
    }),
    "ai-claude-app": form({
      toggle: codingAgentSwitch(CLAUDE_BRANCH),
      title: t("Build with Claude Code"),
      note: t("Outside this guide, Claude Code is switched on under Settings → Development, and an application's coding agent is chosen in its settings."),
      text: t("Claude Code runs in a terminal in the browser IDE, in the folder of your application's code. Saltcorn creates the application with a file store for its code, and switches Claude Code on. That is for the whole installation: every admin can then open a terminal that runs on this server as the server's user. It is switched off again under Settings → Development."),
      fields: (ctx) => claudeAppFields(frameworksOf(ctx)),
      initial: (ctx) => ({ name: "My application", framework: frameworksOf(ctx)[0]?.name ?? REACT }),
      submitLabel: t("Create application"),
      exits: ["ai-claude-done", "ai-claude-install"],
      submit: async (values, ctx, fx) => {
        const framework = values.framework || frameworksOf(ctx)[0]?.name || REACT;
        // First, so a retry after a failed create does the same again.
        await fx.enableClaudeCode();
        const app = await fx.createApplication({
          name: values.name.trim(),
          framework,
          codingAgent: "claude",
        });
        // Behind the dialog, so the sidebar has it selected when they close.
        fx.show(`/applications/${encodeURIComponent(app.id)}/edit`);
        const installed = await fx.claudeCodeInstalled();
        return {
          go: installed ? "ai-claude-done" : "ai-claude-install",
          set: { app: app.name, appId: app.id },
          data: { claude: app.claude },
        };
      },
    }),
    "ai-claude-done": say({
      title: t("Claude Code is ready"),
      text: t("{app} is created and selected in the sidebar. Coding agent, under the application in the sidebar, opens the IDE with Claude Code running in the application's folder. Claude Code uses the key of an Anthropic LLM provider if this installation has one; otherwise it asks you to sign in the first time."),
      buttons: [
        {
          label: t("Open Claude Code"),
          when: (ctx) => typeof ctx.data.claude === "string",
          go: finish((ctx) => ({ href: ctx.data.claude as string })),
        },
        { label: t("Close"), variant: "secondary", go: finish() },
      ],
    }),
    "ai-claude-install": say({
      title: t("Install Claude Code on the server"),
      text: t("{app} is created and selected in the sidebar, and Claude Code is switched on, but this server has no claude program to run. Install it on the server as the user Saltcorn runs as, with Claude Code's native installer: curl -fsSL https://claude.ai/install.sh | bash. In the Docker image, run that inside the container with docker exec (see the operations guide, Docker image). It goes into the home directory, where Saltcorn finds it with no setting. Otherwise give the path of an installed claude under Settings → Development → Claude Code executable. Then Coding agent, under the application in the sidebar, opens it in the IDE."),
      buttons: [
        { label: t("Open the Development settings"), go: finish({ to: "/settings/development" }) },
        { label: t("Close"), variant: "secondary", go: finish() },
      ],
    }),

    // --- Point and click -------------------------------------------------------

    pnc: form({
      title: t("Create your application"),
      note: t("Outside this guide, applications are created in the sidebar: Applications → New application, choosing Saltcorn UI as the framework."),
      text: t("A Saltcorn UI application is built from views and pages that you design in the browser."),
      fields: () => APP_FIELDS,
      initial: () => ({ name: "My application" }),
      submitLabel: t("Create application"),
      exits: ["pnc-table"],
      submit: async (values, _ctx, fx) => {
        const app = await fx.createApplication({ name: values.name.trim(), framework: SALTCORN_UI });
        // Behind the dialog, so the sidebar has it selected when they close.
        fx.show(`/applications/${encodeURIComponent(app.id)}/views`);
        return { go: "pnc-table", set: { app: app.name, appId: app.id } };
      },
    }),
    "pnc-table": say({
      title: t("Now create your first table"),
      text: t("{app} is created, and selected in the sidebar under Applications, where its views and pages are. Views show and edit the rows of a table, so the next step is a table to keep your data in: open Tables under Data Layer and press + New table."),
      buttons: [{ label: t("Go to Tables"), go: finish({ to: "/tables" }) }],
    }),

    // --- Write code ------------------------------------------------------------

    code: ask({
      title: t("How do you want to write code?"),
      options: [
        {
          label: t("With my own coding agent"),
          description: t("Claude Code, Codex or another agent builds through Saltcorn's MCP server."),
          go: "code-mcp",
        },
        {
          label: t("A React application"),
          description: t("A React and TypeScript project, edited in the browser IDE and built on this server."),
          go: "code-react",
        },
      ],
    }),
    "code-mcp": say({
      title: t("Connect your coding agent"),
      note: t("This is in the sidebar under Settings → Development."),
      text: t("Saltcorn runs an MCP server that a coding agent connects to. Switch it on and mint a token under Settings → Development, then give your agent the address and the token shown there."),
      buttons: [{ label: t("Open the MCP settings"), go: finish({ to: "/settings/development" }) }],
    }),
    "code-react": form({
      title: t("Create a React application"),
      note: t("Outside this guide, applications are created in the sidebar: Applications → New application, choosing React as the framework."),
      text: t("Saltcorn writes the project, with a client typed against your tables, and builds it on this server."),
      fields: () => APP_FIELDS,
      initial: () => ({ name: "My application" }),
      submitLabel: t("Create application"),
      exits: ["code-react-done"],
      submit: async (values, _ctx, fx) => {
        const app = await fx.createApplication({ name: values.name.trim(), framework: REACT });
        fx.show(`/applications/${encodeURIComponent(app.id)}/edit`);
        return {
          go: "code-react-done",
          set: { app: app.name, appId: app.id },
          data: { ide: app.ide },
        };
      },
    }),
    "code-react-done": say({
      title: t("Your code is ready"),
      text: t("{app} is created and selected in the sidebar, and its first build has started. Its project opens in the IDE from Edit code under the application in the sidebar."),
      buttons: [
        {
          label: t("Open the IDE"),
          when: (ctx) => typeof ctx.data.ide === "string",
          go: finish((ctx) => ({ href: ctx.data.ide as string })),
        },
        { label: t("Close"), variant: "secondary", go: finish() },
      ],
    }),
  },
});

function frameworksOf(ctx: { data: Record<string, unknown> }): FrameworkChoice[] {
  return (ctx.data.frameworks as FrameworkChoice[] | undefined) ?? [];
}

function backendsOf(ctx: { data: Record<string, unknown> }): BackendChoice[] {
  return (ctx.data.backends as BackendChoice[] | undefined) ?? [];
}
