// Search in Settings: which settings, and which other parts of the screen, a
// query finds. Pure, so it is tested without a browser; `screens/Settings.tsx`
// renders what it answers.
//
// Every setting is already in the browser (the sections `getSettings` sends),
// so the search is local. It searches only what the screen shows: a setting's
// label and the options of its dropdown, never its key (`email_from`) or its
// help. A query is split into words, and a word matches anywhere in a text,
// case and accents ignored: "inst" finds "instance". A setting is found when every
// word of the query is in its own texts (label, options) or
// its section's label and description, and at least one word is in its own
// texts. So "smtp inst" and "smtp insta" find the same SMTP settings (the
// "inst" is the description's "instance"), and "claude" finds the Claude Code
// settings, not every setting of a section whose description names Claude Code.
// A section is found whole when its label holds every word, or when its label
// and description do and no setting has a word of its own. The parts of the
// screen that are not settings (the Backup tab, the Build hosts panel, each
// module on the Modules tab, …) are `places`, found by their title, their tab's
// label and a few keywords.

import type { SettingSpec } from "./settingsSaving";

/** A section as far as the search reads it. */
export type SearchSection = {
  name: string;
  label: string;
  description: string;
  fields: SettingSpec[];
};

/** A part of the Settings screen that is not a setting: a panel or a tab. */
export type SearchPlace = {
  /** The tab it is on. */
  tab: string;
  /** That tab's label. */
  tabLabel: string;
  /** What it is called on the screen. */
  title: string;
  /** The sentence under its title, which it is found by too, and which a
   * result shows when the query matched it. */
  subtitle?: string;
  /** Other words it is found by: what a module's card shows of what it
   * supplies. */
  keywords?: string;
  /** Shown after the title, muted ("Not installed"). */
  detail?: string;
  /** The id of the element on the tab to scroll to and flash. */
  target?: string;
};

/** A section the query found: every field (`all`) or the named ones. */
export type SectionHit = { section: SearchSection; all: boolean; fields: string[] };

export type SearchResult = { sections: SectionHit[]; places: SearchPlace[] };

/** `text` lower-cased and without accents, so `é` is found by `e`. */
export function normalize(text: string): string {
  return text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();
}

/** Where in `text` the `words` are: `[start, end)` ranges of `text` itself,
 * sorted and merged, found as the search finds them (case and accents
 * ignored), for marking them on the screen. */
export function matchRanges(text: string, words: string[]): [number, number][] {
  // The normalized text, and for each of its characters the original one it
  // came from: dropping an accent or lower-casing can change the length.
  let folded = "";
  const from: number[] = [];
  for (let i = 0; i < text.length; ) {
    const char = String.fromCodePoint(text.codePointAt(i)!);
    for (const c of normalize(char)) {
      folded += c;
      from.push(i);
    }
    i += char.length;
  }
  from.push(text.length);
  const ranges: [number, number][] = [];
  for (const word of words) {
    if (!word) continue;
    for (let at = folded.indexOf(word); at !== -1; at = folded.indexOf(word, at + 1)) {
      const end = at + word.length;
      // The original index just past the last folded character matched.
      const last = from[end - 1];
      let stop = last + String.fromCodePoint(text.codePointAt(last)!).length;
      // An accent written as a character of its own belongs to the letter
      // before it.
      while (stop < text.length && /\p{M}/u.test(text[stop])) stop++;
      ranges.push([from[at], stop]);
    }
  }
  ranges.sort((a, b) => a[0] - b[0]);
  const merged: [number, number][] = [];
  for (const range of ranges) {
    const prev = merged[merged.length - 1];
    if (prev && range[0] <= prev[1]) prev[1] = Math.max(prev[1], range[1]);
    else merged.push([...range]);
  }
  return merged;
}

/** The words of a query. */
export function queryWords(query: string): string[] {
  return normalize(query).split(/\s+/).filter(Boolean);
}

/** Whether some one of `words` is somewhere in `texts`. */
function holdsAny(words: string[], texts: (string | null | undefined)[]): boolean {
  const haystack = normalize(texts.filter(Boolean).join(" "));
  return words.some((word) => haystack.includes(word));
}

/** Whether every one of `words` is somewhere in `texts`. */
export function holdsAll(words: string[], texts: (string | null | undefined)[]): boolean {
  const haystack = normalize(texts.filter(Boolean).join(" "));
  return words.every((word) => haystack.includes(word));
}

/** Whether a thing showing `own` is found, in a place showing `context` (its
 * section, its tab): it holds at least one of the words itself, and every word
 * is in it or its place. The rule a setting is found by, and a part of an
 * application's settings form. */
export function foundIn(
  words: string[],
  own: (string | null | undefined)[],
  context: (string | null | undefined)[],
): boolean {
  return holdsAny(words, own) && holdsAll(words, [...own, ...context]);
}

/** What a field is found by: what the screen shows of it, its label and the
 * options of its dropdown. Not its key (`email_from`), which the screen does
 * not show, nor its help, whose sentences name things the setting is not
 * about. */
function fieldTexts(field: SettingSpec): string[] {
  return [field.label, ...optionTexts(field)];
}

/** The options of a field's dropdown as it shows them: each one's label, or
 * its value when it has none (`optionLabel`). */
export function optionTexts(field: SettingSpec): string[] {
  return field.options.map((value, i) =>
    field.option_labels?.[i] || (typeof value === "string" || typeof value === "number" ? String(value) : ""),
  );
}

/** What `query` finds in `sections` and `places`. An empty query finds
 * nothing. */
export function searchSettings(sections: SearchSection[], query: string, places: SearchPlace[] = []): SearchResult {
  const words = queryWords(query);
  if (words.length === 0) return { sections: [], places: [] };
  const hits: SectionHit[] = [];
  for (const section of sections) {
    const every = () => hits.push({ section, all: true, fields: section.fields.map((f) => f.name) });
    // The section's name finds all of it ("email").
    if (holdsAll(words, [section.label])) {
      every();
      continue;
    }
    // A setting needs a word of its own; the rest may come from its section.
    const context = [section.label, section.description];
    const fields = section.fields
      .filter((field) => foundIn(words, fieldTexts(field), context))
      .map((field) => field.name);
    if (fields.length > 0) hits.push({ section, all: false, fields });
    else if (holdsAll(words, [section.label, section.description])) every();
  }
  const found = places.filter((place) =>
    holdsAll(words, [place.title, place.tabLabel, place.subtitle, place.keywords]),
  );
  return { sections: hits, places: found };
}
