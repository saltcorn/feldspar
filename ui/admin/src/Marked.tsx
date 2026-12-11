// Text with what a search found in it marked, so a result says why it is one:
// the words of the query, wherever `matchRanges` finds them (case and accents
// ignored, as the search itself does).

import { matchRanges } from "./settingsSearch";

export function Marked({ text, words }: { text: string; words: string[] | undefined }) {
  const ranges = words && words.length > 0 ? matchRanges(text, words) : [];
  if (ranges.length === 0) return <>{text}</>;
  const parts = [];
  let at = 0;
  for (const [start, end] of ranges) {
    if (start > at) parts.push(text.slice(at, start));
    parts.push(
      <mark className="search-mark" key={start}>
        {text.slice(start, end)}
      </mark>,
    );
    at = end;
  }
  if (at < text.length) parts.push(text.slice(at));
  return <>{parts}</>;
}
