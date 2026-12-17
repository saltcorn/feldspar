// Search over what a rendered form shows, for a screen whose parts are written
// by hand rather than declared as fields (an application's settings).
//
// A part is found by the text the screen shows as its names: labels, card
// headers, headings, table headings and the options of its dropdowns. Help
// texts (`.form-text`), the muted line a label may carry under its name (a
// framework's description) and buttons don't count, the same rule as
// Settings, where a setting is found by its label and options, never by its
// help.
//
// What was found is marked with the CSS Custom Highlight API: ranges over the
// text the page already has, styled by `::highlight(search-mark)` in
// `admin.css`, so React's DOM is never changed. A browser without the API
// shows the results unmarked.

import { matchRanges } from "./settingsSearch";

/** The elements whose text names a part of a form. */
const NAMES = "label, legend, .card-header, h3, h4, h5, th, [data-search-name]";

/** Text that is not a name: help under a field, a label's muted line, and a
 * button's label. */
const NOT_NAMES = ".form-text, .text-muted, .text-secondary, button";

/** The name of the highlight the marks are drawn with. */
const HIGHLIGHT = "search-mark";

/** The text nodes of `root`'s names, each once. */
function nameNodes(root: HTMLElement): Text[] {
  const nodes = new Set<Text>();
  const names = [...(root.matches(NAMES) ? [root] : []), ...root.querySelectorAll<HTMLElement>(NAMES)];
  for (const name of names) {
    const walker = document.createTreeWalker(name, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const text = node as Text;
      if (!text.data.trim() || text.parentElement?.closest(NOT_NAMES)) continue;
      nodes.add(text);
    }
  }
  return [...nodes];
}

/** What `root` shows as its names: the text of its labels, headers and
 * headings, and the options of its dropdowns. */
export function shownNames(root: HTMLElement): string[] {
  const options = [...root.querySelectorAll("option")].map((option) => option.text);
  return [...nameNodes(root).map((node) => node.data), ...options].filter((text) => text.trim());
}

/** A heading among a part's fields: when it matches, the whole part shows. */
const HEADINGS = "legend, .card-header, h3, h4, h5";

/** The fields of a part, when it has several: its children that show names.
 * `null` for a part of one field, or of one card, which shows whole. */
export function fieldsOf(part: HTMLElement): HTMLElement[] | null {
  const fields = [...part.children].filter(
    (child): child is HTMLElement => child instanceof HTMLElement && nameNodes(child).length > 0,
  );
  return fields.length > 1 ? fields : null;
}

/** Whether `el` is a heading of its part rather than one of its fields. */
export function isHeading(el: HTMLElement): boolean {
  return el.matches(HEADINGS);
}

/** Hide or show a field the search filtered. Only what the search hid is shown
 * again, so an element hidden by its own screen stays hidden. */
export function setHidden(el: Element, hide: boolean): void {
  if (!(el instanceof HTMLElement)) return;
  if (hide) {
    if (el.hidden) return;
    el.hidden = true;
    el.dataset.searchHidden = "";
  } else if ("searchHidden" in el.dataset) {
    el.hidden = false;
    delete el.dataset.searchHidden;
  }
}

/** The ranges of `words` in the names under `roots`. */
export function nameRanges(roots: HTMLElement[], words: string[]): Range[] {
  const ranges: Range[] = [];
  for (const root of roots) {
    for (const node of nameNodes(root)) {
      for (const [start, end] of matchRanges(node.data, words)) {
        const range = document.createRange();
        range.setStart(node, start);
        range.setEnd(node, end);
        ranges.push(range);
      }
    }
  }
  return ranges;
}

/** Mark `ranges` as what the search found, replacing the marks before. */
export function markFound(ranges: Range[]): void {
  if (typeof Highlight === "undefined" || !CSS.highlights) return;
  CSS.highlights.set(HIGHLIGHT, new Highlight(...ranges));
}

/** Remove the marks. */
export function clearFound(): void {
  if (typeof Highlight === "undefined" || !CSS.highlights) return;
  CSS.highlights.delete(HIGHLIGHT);
}
