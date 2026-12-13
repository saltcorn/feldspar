// The panels Settings shows under a section's fields: lists of records, status
// read from the server, actions — things a section's declared fields cannot
// say. One list, read by both the screen (`SectionExtra` in
// `screens/Settings.tsx`) and Search in Settings, so a panel added here is
// shown and found, under the heading it renders.

import type { ReactNode } from "react";

import { statusKey, terminalTicked } from "./claudeStatus";
import { mcpEnabled } from "./mcpTokens";
import type { PanelHeading } from "./panelHeading";
import { ACCOUNT_EMAILS_HEADING, AccountEmails } from "./screens/AccountEmails";
import { BUILD_HOSTS_HEADING, BuildHostsPanel } from "./screens/BuildHosts";
import { CLAUDE_CODE_HEADING, ClaudeCodeStatusPanel } from "./screens/ClaudeCodeStatus";
import { CODE_LIBRARY_HEADING, CodeLibraryPanel } from "./screens/CodeLibraries";
import {
  EMAIL_AUTHORIZATION_HEADING,
  EmailAuthorization,
  isOAuthEmailMethod,
} from "./screens/EmailAuthorization";
import { BRIEFS_HEADING, MARKETING_LINKS_HEADING, MarketingPanels } from "./screens/Marketing";
import { MCP_TOKENS_HEADING, McpTokensPanel } from "./screens/McpTokens";
import { OAUTH_PROVIDERS_HEADING, OAuthProvidersPanel } from "./screens/OAuthProviders";
import { PYTHON_HEADING, PythonStatusPanel } from "./screens/PythonStatus";
import { SHARED_TRANSLATIONS_HEADING, SharedTranslationsPanel } from "./screens/SharedTranslations";
import { TEST_EMAIL_HEADING, TestEmail } from "./screens/TestEmail";

/** What a panel may depend on: the form as edited, and as saved. */
export type PanelContext = { values: Record<string, string>; stored: Record<string, string> };

export type SectionPanel = {
  /** The headings it renders: one card each. */
  headings: PanelHeading[];
  /** Whether it shows for the form as it is now; always when absent. */
  shown?: (context: PanelContext) => boolean;
  render: (context: PanelContext) => ReactNode;
};

/** The panels of each section, by the section's name, in the order shown. */
export const SECTION_PANELS: Record<string, SectionPanel[]> = {
  // The consent an OAuth sending method sends with, the test message, and the
  // account emails' wording.
  email: [
    {
      headings: [EMAIL_AUTHORIZATION_HEADING],
      shown: ({ values, stored }) => isOAuthEmailMethod(emailMethod(values, stored)),
      render: ({ values, stored }) => <EmailAuthorization method={emailMethod(values, stored)} />,
    },
    { headings: [TEST_EMAIL_HEADING], render: () => <TestEmail /> },
    { headings: [ACCOUNT_EMAILS_HEADING], render: () => <AccountEmails /> },
  ],
  // Translations (shared) (TODO F6).
  localisation: [{ headings: [SHARED_TRANSLATIONS_HEADING], render: () => <SharedTranslationsPanel /> }],
  // A list of records with a form each, not fields of this one.
  authentication: [{ headings: [OAUTH_PROVIDERS_HEADING], render: () => <OAuthProvidersPanel /> }],
  // The links another instance calls with, and the briefs it sent
  // (TODO-web-analytics WA10).
  visitors: [{ headings: [MARKETING_LINKS_HEADING, BRIEFS_HEADING], render: () => <MarketingPanels /> }],
  development: [
    { headings: [PYTHON_HEADING], render: () => <PythonStatusPanel /> },
    {
      headings: [MCP_TOKENS_HEADING],
      // Hidden while the MCP server is unticked on the form, as its loopback
      // switch is; ticked but not yet saved, the panel says the route is not
      // served yet.
      shown: ({ values }) => mcpEnabled(values),
      render: ({ stored }) => <McpTokensPanel enabled={mcpEnabled(stored)} />,
    },
    {
      headings: [CLAUDE_CODE_HEADING],
      // Which claude the IDE's terminal runs: shown while the switch is
      // ticked, and read again after a save changes the switch or the path.
      shown: ({ values }) => terminalTicked(values),
      render: ({ stored }) => <ClaudeCodeStatusPanel key={statusKey(stored)} />,
    },
    { headings: [CODE_LIBRARY_HEADING], render: () => <CodeLibraryPanel /> },
    // The machines that build native apps for this server (`TODO-build-hosts.md`).
    { headings: [BUILD_HOSTS_HEADING], render: () => <BuildHostsPanel /> },
  ],
};

/** Settings → Email's sending method, as edited. */
function emailMethod(values: Record<string, string>, stored: Record<string, string>): string {
  return values.smtp_auth_method ?? stored.smtp_auth_method ?? "password";
}

/** The panels of `section` that show for `context`. */
export function shownPanels(section: string, context: PanelContext): SectionPanel[] {
  return (SECTION_PANELS[section] ?? []).filter((panel) => !panel.shown || panel.shown(context));
}

/** The element id of a section's panel, which a search result scrolls to. */
export function panelId(section: string, index: number): string {
  return `settings-panel-${section}-${index}`;
}
