// **The consent banner** (TODO-web-analytics WA2.10): the module's second page script, `consent`,
// switched on per application beside `v` (which it needs: `v` asks the webhook what the
// visitor's regime is and carries their choice to it).
//
// - `opt_in` visitors who have not chosen see the banner: **Analytics** and **Advertising**,
//   separately, unticked, with **Reject all** and **Accept all** equally prominent, and **Save
//   choices** for what they ticked.
// - `opt_out` visitors see a small "Your privacy choices" button, which opens the same panel with
//   what is in force ticked: unticking Advertising is opting out of its sale or sharing.
// - `none`: nothing, until something asks for it.
// - Elements with `data-feldspar-consent` and `openConsent()` (`feldspar:open-consent`) open the
//   panel in any regime.
//
// A choice is dispatched as `feldspar:consent` with `method: "banner"`; `v` sends it, the webhook
// records it in `vc_consents` and sets `vc_consent` (on the base domain with the shared visitor
// cookie, for `consent_days`), and `v`'s `feldspar:visits` with the choice closes the banner.
//
// It is drawn in a closed shadow root and styled with a constructed stylesheet, so a page's CSS
// does not reach it and its Content-Security-Policy needs no change; a browser without
// constructed stylesheets (Safari before 16.4) gets no banner, and such a visitor stays counted
// only as the regime allows before a choice. Position, colours and the texts in each language are
// settings; the texts default to English.

"use strict";

/* eslint-disable no-var */
function banner(o) {
  var w = window, d = document;
  if (w.__feldsparBanner || !w.CSSStyleSheet || !d.adoptedStyleSheets) return;
  w.__feldsparBanner = true;
  var lang = String(d.documentElement.lang || navigator.language || "en").toLowerCase();
  var t = o.texts[lang] || o.texts[lang.split("-")[0]] || o.texts.en;
  var st = null, host = null, root = null, open = false;
  function el(tag, cls, text) {
    var e = d.createElement(tag);
    if (cls) e.className = cls;
    if (text) e.textContent = text;
    return e;
  }
  function mount() {
    if (host) return;
    host = el("div");
    host.setAttribute("data-feldspar-banner", "");
    root = host.attachShadow({ mode: "closed" });
    var sheet = new CSSStyleSheet();
    sheet.replaceSync(o.css);
    root.adoptedStyleSheets = [sheet];
    d.body.appendChild(host);
  }
  function clear() {
    if (root) while (root.firstChild) root.removeChild(root.firstChild);
  }
  function choose(analytics, advertising) {
    open = false;
    clear();
    w.dispatchEvent(new CustomEvent("feldspar:consent", { detail: { analytics: analytics, advertising: advertising, method: "banner" } }));
  }
  function box(name, label, help, on) {
    var row = el("label", "row"), input = el("input");
    input.type = "checkbox";
    input.name = name;
    input.checked = on;
    var text = el("span");
    text.appendChild(el("strong", "", label));
    text.appendChild(el("small", "", help));
    row.appendChild(input);
    row.appendChild(text);
    return { row: row, input: input };
  }
  function button(cls, text, fn) {
    var b = el("button", cls, text);
    b.type = "button";
    b.addEventListener("click", fn);
    return b;
  }
  function panel() {
    mount();
    clear();
    open = true;
    var c = (st && st.consent) || { analytics: !!st && st.regime !== "opt_in", advertising: !!st && !!st.advertising };
    var asking = !st || st.regime === "opt_in";
    var p = el("div", "panel " + o.position);
    p.setAttribute("role", "dialog");
    p.setAttribute("aria-modal", "false");
    p.setAttribute("aria-labelledby", "fd-title");
    var h = el("h2", "", asking ? t.title : t.choices);
    h.id = "fd-title";
    p.appendChild(h);
    p.appendChild(el("p", "", asking ? t.body : t.body_opt_out));
    var a = box("analytics", t.analytics, t.analytics_help, asking && !(st && st.consent) ? false : c.analytics);
    var b = box("advertising", t.advertising, t.advertising_help, asking && !(st && st.consent) ? false : c.advertising);
    p.appendChild(a.row);
    p.appendChild(b.row);
    var row = el("div", "buttons");
    row.appendChild(button("main", t.reject_all, function () {
      choose(false, false);
    }));
    row.appendChild(button("main", t.accept_all, function () {
      choose(true, true);
    }));
    row.appendChild(button("plain", t.save, function () {
      choose(a.input.checked, b.input.checked);
    }));
    if (st && st.banner !== "full") row.appendChild(button("plain", t.close, show));
    p.appendChild(row);
    root.appendChild(p);
  }
  function show() {
    open = false;
    if (!st) return;
    if (st.banner === "full") return panel();
    clear();
    if (st.banner === "link") {
      mount();
      root.appendChild(button("link " + o.position, t.choices, panel));
    }
  }
  w.addEventListener("feldspar:visits", function (e) {
    st = e.detail;
    if (!open || st.banner === "full") show();
  });
  w.addEventListener("feldspar:open-consent", panel);
  d.addEventListener("click", function (e) {
    var x = e.target && e.target.closest && e.target.closest("[data-feldspar-consent]");
    if (x) {
      e.preventDefault();
      panel();
    }
  });
  if (w.__feldsparVisits && w.__feldsparVisits.regime) {
    st = w.__feldsparVisits;
    show();
  }
  (w.__feldsparEvents || []).forEach(function (r) {
    if (r.type === "feldspar:open-consent") panel();
  });
}

/** The banner's texts in English: what a language without its own falls back to. */
const ENGLISH = {
  title: "Your privacy",
  body:
    "We count visits to improve this site and, with your permission, tell the advertising platforms " +
    "which ads brought you here. Choose what you allow; you can change it at any time.",
  body_opt_out:
    "Visits are counted to improve this site, and ad platforms are told which ads brought visitors " +
    "here. You can opt out of either.",
  choices: "Your privacy choices",
  analytics: "Analytics",
  analytics_help: "Remember this browser to count visits and where they came from.",
  advertising: "Advertising",
  advertising_help: "Tell the ad platforms when a visit from one of their ads leads to a purchase or sign-up.",
  accept_all: "Accept all",
  reject_all: "Reject all",
  save: "Save choices",
  close: "Close",
};

/** The positions a setting may give. */
const POSITIONS = ["bottom", "bottom-left", "bottom-right", "center"];

/** A colour a setting may give: a hex colour, a name, or rgb()/hsl(). Anything else is the default. */
const COLOUR = /^(#[0-9a-f]{3,8}|[a-z]{3,20}|(rgb|rgba|hsl|hsla)\([0-9.,%\s/]+\))$/i;

const colour = (value, fallback) => (typeof value === "string" && COLOUR.test(value.trim()) ? value.trim() : fallback);

/**
 * The texts setting, `<language>.<key> = text` per line (`de.title = Ihre Privatsphäre`), merged
 * over English: `{ en: {…}, de: {…} }`. Answers `{ texts, issues }`.
 */
function textsOf(raw) {
  const texts = { en: { ...ENGLISH } };
  const issues = [];
  String(raw || "")
    .split(/\r?\n/)
    .forEach((line, i) => {
      const trimmed = line.trim();
      if (!trimmed || trimmed.startsWith("#")) return;
      const m = /^([a-z]{2,3}(?:-[a-z0-9]{2,8})?)\.([a-z_]+)\s*=\s*(.+)$/i.exec(trimmed);
      if (!m || !(m[2] in ENGLISH)) {
        issues.push(`line ${i + 1} of the banner's texts is not "<language>.<key> = text" with a key of ${Object.keys(ENGLISH).join(", ")}`);
        return;
      }
      const lang = m[1].toLowerCase();
      texts[lang] = texts[lang] || { ...ENGLISH };
      texts[lang][m[2]] = m[3].trim();
    });
  return { texts, issues };
}

/** The banner's stylesheet for the colour settings. */
function cssOf(settings) {
  const bg = colour(settings.banner_background, "#ffffff");
  const fg = colour(settings.banner_text, "#1f2328");
  const accent = colour(settings.banner_accent, "#1f6feb");
  return [
    ":host{all:initial}",
    `.panel,.link{position:fixed;z-index:2147483647;font:14px/1.45 system-ui,sans-serif;color:${fg};background:${bg};box-shadow:0 4px 24px rgba(0,0,0,.18);border-radius:10px}`,
    ".panel{box-sizing:border-box;padding:18px 20px;max-width:440px;width:calc(100% - 24px)}",
    ".panel.bottom{left:50%;bottom:12px;transform:translateX(-50%);max-width:720px}",
    ".bottom-left{left:12px;bottom:12px}.bottom-right{right:12px;bottom:12px}",
    ".panel.center{left:50%;top:50%;transform:translate(-50%,-50%)}",
    ".link.bottom,.link.center{left:12px;bottom:12px}",
    "h2{font-size:16px;margin:0 0 6px}p{margin:0 0 10px}",
    ".row{display:flex;gap:10px;align-items:flex-start;margin:8px 0;cursor:pointer}.row small{display:block;opacity:.8}",
    `input{margin-top:3px;accent-color:${accent}}`,
    ".buttons{display:flex;flex-wrap:wrap;gap:8px;margin-top:14px}",
    `button{font:inherit;border-radius:6px;padding:8px 14px;cursor:pointer;border:1px solid ${accent}}`,
    `.main{background:${accent};color:#fff;flex:1 1 0}`,
    `.plain{background:transparent;color:${fg}}`,
    `.link{padding:6px 12px;border:1px solid ${accent};color:${fg};font-size:13px}`,
    `button:focus-visible{outline:2px solid ${accent};outline-offset:2px}`,
  ].join("\n");
}

/** The page script `consent` for a configuration. */
function bannerSource(configuration) {
  const { compile } = require("./pagescript.js");
  const settings = configuration || {};
  return compile(banner, {
    texts: textsOf(settings.banner_texts).texts,
    position: POSITIONS.includes(settings.banner_position) ? settings.banner_position : "bottom",
    css: cssOf(settings),
  });
}

/** The settings form's fields for the banner (WA2.10). */
const BANNER_FIELDS = [
  {
    name: "banner_position",
    label: "Position",
    type: "String",
    required: true,
    default: "bottom",
    attributes: { options: POSITIONS },
  },
  { name: "banner_background", label: "Background colour", type: "String", default: "#ffffff" },
  { name: "banner_text", label: "Text colour", type: "String", default: "#1f2328" },
  { name: "banner_accent", label: "Button colour", type: "String", default: "#1f6feb" },
  {
    name: "banner_texts",
    label: "Texts",
    type: "String",
    fieldview: "textarea",
    sublabel:
      "One per line, <language>.<key> = text, over the English defaults: de.title = Ihre Privatsphäre. " +
      `Keys: ${Object.keys(ENGLISH).join(", ")}. The page's lang attribute picks the language.`,
  },
];

module.exports = { banner, bannerSource, textsOf, cssOf, ENGLISH, BANNER_FIELDS, POSITIONS };
