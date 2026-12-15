// Marked: a search result's text with the query's words in `<mark>`.

import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { Marked } from "./Marked";

const html = (text: string, words: string[] | undefined) => renderToStaticMarkup(<Marked text={text} words={words} />);

describe("Marked", () => {
  it("marks each word found", () => {
    expect(html("SMTP host", ["smtp", "host"])).toBe(
      '<mark class="search-mark">SMTP</mark> <mark class="search-mark">host</mark>',
    );
    expect(html("The SMTP server used by this instance", ["inst"])).toBe(
      'The SMTP server used by this <mark class="search-mark">inst</mark>ance',
    );
  });

  it("leaves text with nothing found, or no words, as it is", () => {
    expect(html("Port", ["smtp"])).toBe("Port");
    expect(html("Port", undefined)).toBe("Port");
  });
});
