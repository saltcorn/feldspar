// A panel's heading: its card title and the sentence under it, declared once
// beside the panel so the panel renders it and Search in Settings finds it from
// the same text.
//
// Functions of `t` rather than strings: the English is the catalogue's key,
// and the extractor only sees it as a literal inside `t("…")`.

import type { Translator } from "./i18n";

export type Translate = Translator["t"];

export type PanelHeading = {
  title: (t: Translate) => string;
  subtitle?: (t: Translate) => string;
};
