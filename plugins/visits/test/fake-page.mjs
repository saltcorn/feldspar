// A fake browser page for the page scripts' tests (TODO-web-analytics WA2.8, WA2.10): just enough
// of `window`, `document`, `history` and the DOM for `v` and `consent` to run in a `vm` context,
// with their beacons answered by the module's real webhook (`collect`) over a fake db, and the
// cookies the answers set kept as a browser would.

import vm from "node:vm";
import { createRequire } from "node:module";
const require = createRequire(import.meta.url);
const { collect } = require("../collect.js");

class Target {
  constructor() {
    this.listeners = {};
  }
  addEventListener(type, fn, options) {
    (this.listeners[type] = this.listeners[type] || []).push({ fn, capture: options === true || (options && options.capture) });
  }
  removeEventListener(type, fn) {
    this.listeners[type] = (this.listeners[type] || []).filter((l) => l.fn !== fn);
  }
  dispatchEvent(event) {
    for (const { fn } of [...(this.listeners[event.type] || [])]) fn.call(this, event);
    return true;
  }
}

class FakeEvent {
  constructor(type, init = {}) {
    this.type = type;
    this.detail = init.detail;
    this.defaultPrevented = false;
  }
  preventDefault() {
    this.defaultPrevented = true;
  }
}

/** Matches the selectors the scripts use: `a[href]` and `[name]`. */
function matches(el, selector) {
  const m = /^([a-z]*)(?:\[([a-z-]+)\])?$/.exec(selector);
  if (!m) throw new Error(`fake page: no selector ${selector}`);
  return (!m[1] || el.tagName === m[1].toUpperCase()) && (!m[2] || el.hasAttribute(m[2]));
}

class Element extends Target {
  constructor(tag, page) {
    super();
    this.tagName = tag.toUpperCase();
    this.page = page;
    this.attributes = {};
    this.children = [];
    this.parentNode = null;
    this.className = "";
    this._text = "";
  }
  get textContent() {
    return this._text + this.children.map((c) => c.textContent).join("");
  }
  set textContent(value) {
    this._text = String(value);
    this.children = [];
  }
  get firstChild() {
    return this.children[0] || null;
  }
  get href() {
    return this.attributes.href === undefined ? "" : new URL(this.attributes.href, this.page.location.href).href;
  }
  set href(value) {
    this.attributes.href = String(value);
  }
  setAttribute(name, value) {
    this.attributes[name] = String(value);
  }
  getAttribute(name) {
    return this.attributes[name] === undefined ? null : this.attributes[name];
  }
  hasAttribute(name) {
    return this.attributes[name] !== undefined;
  }
  appendChild(child) {
    child.parentNode = this;
    this.children.push(child);
    return child;
  }
  removeChild(child) {
    this.children = this.children.filter((c) => c !== child);
    child.parentNode = null;
    return child;
  }
  attachShadow() {
    this.shadow = new Element("#shadow-root", this.page);
    this.shadow.host = this;
    return this.shadow;
  }
  closest(selector) {
    for (let el = this; el; el = el.parentNode) if (el.tagName && matches(el, selector)) return el;
    return null;
  }
  /** Every element under this one, shadow roots included. */
  all() {
    const out = [];
    const walk = (el) => {
      for (const c of el.children) {
        out.push(c);
        walk(c);
      }
      if (el.shadow) walk(el.shadow);
    };
    walk(this);
    return out;
  }
  /** A click, as a browser dispatches it: captured at the document, then at the element and up. */
  click() {
    const event = new FakeEvent("click");
    event.target = this;
    for (const { fn, capture } of this.page.document.listeners.click || []) if (capture) fn(event);
    for (let el = this; el; el = el.parentNode || el.host) {
      for (const { fn } of el.listeners.click || []) fn.call(el, event);
    }
    for (const { fn, capture } of this.page.document.listeners.click || []) if (!capture) fn(event);
    return event;
  }
}

/**
 * A page at `url`, its beacons answered by `collect` with `ctx` (`{ db, configuration }`).
 * `server` is what the server knows of the visitor: `{ country, region, ip, hosts, app,
 * headers }`; `jar` the browser's cookies (`{ visitor, vc_consent }`), shared between pages to
 * be one browser.
 */
export function fakePage(url, { ctx, server = {}, jar = {}, referrer = "", lang = "en", title = "A page", webdriver = false, now = () => Date.now() } = {}) {
  const page = { beacons: [], answers: [], pending: new Set(), jar };
  const here = new URL(url);
  const location = {};
  const setLocation = (href) => {
    const u = new URL(href, location.href || url);
    Object.assign(location, {
      href: u.href,
      protocol: u.protocol,
      host: u.host,
      hostname: u.hostname,
      pathname: u.pathname,
      search: u.search,
      hash: u.hash,
      origin: u.origin,
    });
  };
  setLocation(url);
  page.location = location;
  const history = {
    state: null,
    pushState(state, _title, to) {
      this.state = state;
      setLocation(to);
    },
    replaceState(state, _title, to) {
      this.state = state;
      setLocation(to);
    },
  };
  const document = new Target();
  Object.assign(document, {
    title,
    referrer,
    visibilityState: "visible",
    documentElement: { scrollHeight: 2000, lang },
    adoptedStyleSheets: [],
    createElement: (tag) => new Element(tag, page),
  });
  document.body = new Element("body", page);
  document.body.parentNode = null;
  page.document = document;

  const app = server.app || { name: "shop", id: "1", url: here.origin, scripts: ["v", "consent"] };
  /** One beacon to the webhook, as the server would hand it on. */
  const deliver = async (text) => {
    const body = JSON.parse(text);
    page.beacons.push(body);
    const raw = Buffer.from(text);
    const newVisitor = jar.visitor ? null : `${Math.random().toString(16).slice(2).padEnd(16, "0")}${"0".repeat(16)}`.slice(0, 32);
    const req = {
      method: "POST",
      headers: { origin: here.origin, "user-agent": "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36", ...(server.headers || {}) },
      query: {},
      rest: "",
      app,
      ip: server.ip || "203.0.113.9",
      hosts: server.hosts || [here.hostname],
      country: server.country || null,
      region: server.region || null,
      visitor: jar.visitor || null,
      newVisitor,
      cookies: jar.vc_consent ? { vc_consent: jar.vc_consent } : {},
      rawBody: raw,
      text: () => raw.toString("utf8"),
      json: () => JSON.parse(raw.toString("utf8")),
    };
    const answer = await collect(req, ctx, now());
    page.answers.push({ kind: body.kind, answer });
    if (answer.visitor === "keep" && !jar.visitor) jar.visitor = newVisitor;
    if (answer.visitor === "forget") delete jar.visitor;
    for (const [name, value] of Object.entries(answer.cookies || {})) {
      if (value === null) delete jar[name];
      else jar[name] = value.value;
    }
    return answer;
  };
  const track = (promise) => {
    page.pending.add(promise);
    promise.finally(() => page.pending.delete(promise));
    return promise;
  };
  const window = new Target();
  const navigator = {
    webdriver,
    language: lang,
    sendBeacon: (endpoint, blob) => {
      if (endpoint !== "/_feldspar/hooks/visits/e") throw new Error(`a beacon to ${endpoint}`);
      track(blob.text().then(deliver));
      return true;
    },
  };
  const fetch = (endpoint, init) => {
    if (endpoint !== "/_feldspar/hooks/visits/e") throw new Error(`a fetch of ${endpoint}`);
    if (init.method !== "POST" || init.headers["content-type"] !== "text/plain") throw new Error("not a simple POST");
    return track(
      deliver(init.body).then((answer) => ({
        status: answer.status,
        json: async () => answer.body,
      })),
    );
  };
  class CSSStyleSheet {
    replaceSync(text) {
      this.text = text;
    }
  }
  Object.assign(window, {
    window,
    document,
    navigator,
    location,
    history,
    screen: { width: 1440 },
    scrollY: 0,
    innerHeight: 800,
    fetch,
    Blob,
    URL,
    crypto: globalThis.crypto,
    CustomEvent: FakeEvent,
    CSSStyleSheet,
    console,
    setTimeout,
    clearTimeout,
  });
  page.window = window;
  page.context = vm.createContext(window);
  /** Run a script's source on the page. */
  page.run = (source) => vm.runInContext(source, page.context);
  /** Wait until every beacon sent so far, and those their answers caused, has been answered. */
  page.settle = async () => {
    for (let i = 0; i < 50; i++) {
      await new Promise((r) => setImmediate(r));
      if (page.pending.size) await Promise.allSettled([...page.pending]);
      else if (i > 3) return;
    }
  };
  /** Dispatch a `feldspar:*` event as the runtime's `events.ts` does. */
  page.emit = (type, detail) => {
    window.__feldsparEvents = window.__feldsparEvents || [];
    window.__feldsparEvents.push({ type, detail, at: Date.now() });
    window.dispatchEvent(new FakeEvent(type, { detail }));
  };
  page.hide = () => {
    document.visibilityState = "hidden";
    document.dispatchEvent(new FakeEvent("visibilitychange"));
  };
  page.show = () => {
    document.visibilityState = "visible";
    document.dispatchEvent(new FakeEvent("visibilitychange"));
  };
  page.scrollTo = (y) => {
    window.scrollY = y;
    window.dispatchEvent(new FakeEvent("scroll"));
  };
  page.link = (href, attrs = {}) => {
    const a = new Element("a", page);
    a.setAttribute("href", href);
    for (const [k, v] of Object.entries(attrs)) a.setAttribute(k, v);
    document.body.appendChild(a);
    return a;
  };
  /** The banner's elements, by tag and text. */
  page.find = (tag, text) =>
    document.body.all().find((el) => el.tagName === tag.toUpperCase() && (text === undefined || el.textContent === text)) || null;
  return page;
}
