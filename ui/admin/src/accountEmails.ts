// The account emails' model (Settings → Email → Account emails): which locales
// the editor offers, what the editor sends, and how it says whose text a
// message is using now.
//
// The rules for which template a message uses live on the server
// (`sc_config::account_emails`), which answers `getEffectiveAccountEmail`; what
// is here only shapes the editor around that answer.

import type { GetAccountEmailsResponse, SaveAccountEmailRequest } from "./client";

/** What the editor holds while it is being typed in. */
export type AccountEmailDraft = { subject: string; text: string; html: string };

/** The value of the application picker that means "every application". */
export const INSTANCE_SCOPE = "";

/** The locales the language picker offers: the built-in ones, the instance's
 * default and enabled ones, and any a template is stored under — each once,
 * the default first. */
export function localeOptions(data: GetAccountEmailsResponse): string[] {
  const out: string[] = [];
  const add = (tag: string) => {
    if (tag && !out.includes(tag)) out.push(tag);
  };
  add(data.default_locale);
  data.enabled_locales.forEach(add);
  data.builtin_locales.forEach(add);
  data.templates.forEach((t) => add(t.locale));
  return out;
}

/** The body a save, a preview and a test send carry. A blank body is sent as
 * absent, which is what "no HTML version" means. */
export function draftBody(
  scope: string,
  kind: string,
  locale: string,
  draft: AccountEmailDraft,
): SaveAccountEmailRequest {
  const blank = (s: string) => (s.trim() === "" ? null : s);
  return {
    app: scope === INSTANCE_SCOPE ? null : scope,
    kind,
    locale,
    subject: draft.subject,
    text: blank(draft.text),
    html: blank(draft.html),
  };
}

/** Whose text a message is using now. */
export type TextSource = "own_instance" | "own_app" | "app" | "instance" | "builtin";

/** Whose text a message is using now: the admin's own for exactly this scope
 * and locale (`stored`), or what it falls back to (`source`, from the server). */
export function textSource(scope: string, stored: boolean, source: string): TextSource {
  if (stored) return scope === INSTANCE_SCOPE ? "own_instance" : "own_app";
  if (source === "app" || source === "instance") return source;
  return "builtin";
}

/** The placeholders as a person types them. */
export function placeholderTokens(names: ReadonlyArray<string>): string[] {
  return names.map((n) => `{{${n}}}`);
}

/** The sender stored for `app`, or `""`. */
export function senderOf(data: GetAccountEmailsResponse, app: string): string {
  return data.senders.find((s) => s.app === app)?.from ?? "";
}
