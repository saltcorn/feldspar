// **The page script** `v` (TODO-web-analytics WA2.8): what an application's pages run once an
// admin switches it on, served by the server at `/_feldspar/s/visits/v.<hash>.js` and added to
// every HTML page of the application (WA1.4).
//
// It sends beacons to the module's webhook (collect.js) on the page's own host:
// - a `pageview` on load and on every SPA navigation (`history.pushState`/`replaceState`, back
//   and forward; a change of the hash alone is not one);
// - a `leave` when the page is hidden or replaced, with the time it was visible and the deepest
//   scroll;
// - an `event` for each `track()` (`feldspar:track`), and, by setting, for a click on an outbound
//   link or a download;
// - a `consent` for each choice (`feldspar:consent`, from the module's banner or a site's own
//   consent manager), carrying the landing page's address and referrer, held in memory until a
//   choice may let the server keep its campaign parameters and click ids.
//
// The answers say the session, the regime, whether a banner is due and the choice in force; the
// script keeps them in `window.__feldsparVisits` and announces each as a `feldspar:visits` event,
// which the banner (banner.js) listens to.
//
// A link to another of the instance's hosts (the answer names them, only when the visitor may be
// identified) gets `_vs=<session>` when it is clicked, so a host the visitor cookie does not reach
// joins the session; a landing URL's `_vs` is taken off the address bar once it was sent.
//
// It does nothing under automation (`navigator.webdriver`) or on a local address, and it starts
// once however many times it is included. Events sent before it started are read from
// `window.__feldsparEvents` (the runtime's `events.ts` keeps them).
//
// The script is `visits` below, compiled to text with its options: it is written as a function
// so the module's tests can run it against a fake page, and kept free of comments inside, so the
// text served is the code.

"use strict";

/* eslint-disable no-var */
function visits(o) {
  var w = window, d = document, n = navigator, l = location, h = history;
  if (w.__feldsparVisits || n.webdriver || !/^https?:$/.test(l.protocol)) return;
  if (/^(localhost|127\.\d+\.\d+\.\d+|\[::1\]|0\.0\.0\.0)$|\.localhost$/.test(l.hostname)) return;
  var E = "/_feldspar/hooks/visits/e";
  var tz;
  try {
    tz = Intl.DateTimeFormat().resolvedOptions().timeZone;
  } catch (e) {}
  var st = (w.__feldsparVisits = { session: null, regime: null, banner: null, consent: null, advertising: false });
  var landing = { url: l.href, referrer: d.referrer || "" };
  var page = null, path = null, href = null, engaged = 0, since = 0, scroll = 0, hosts = [];
  var stored = Promise.resolve();
  var ps = h.pushState, rs = h.replaceState;
  var ext = o.ext ? new RegExp("\\.(" + o.ext + ")$", "i") : null;
  var cut = function (s, k) {
    return String(s || "").slice(0, k);
  };
  function rid() {
    var a = new Uint8Array(16);
    crypto.getRandomValues(a);
    return Array.prototype.map.call(a, function (b) {
      return (b + 256).toString(16).slice(1);
    }).join("");
  }
  function post(body, answer) {
    var text = JSON.stringify(body);
    if (!answer && n.sendBeacon) {
      try {
        if (n.sendBeacon(E, new Blob([text], { type: "text/plain" }))) return Promise.resolve(null);
      } catch (e) {}
    }
    return fetch(E, { method: "POST", body: text, headers: { "content-type": "text/plain" }, keepalive: true, credentials: "same-origin" })
      .then(function (r) {
        return r.status === 200 ? r.json() : null;
      })
      .catch(function () {
        return null;
      });
  }
  function learn(a) {
    if (!a) return;
    st.session = a.session || st.session;
    st.regime = a.regime;
    st.banner = a.banner;
    st.consent = a.consent;
    st.advertising = a.advertising;
    hosts = a.hosts || [];
    w.dispatchEvent(new CustomEvent("feldspar:visits", { detail: st }));
  }
  function measure() {
    var t = d.documentElement.scrollHeight, s = t > 0 ? Math.round(((w.scrollY + w.innerHeight) / t) * 100) : 100;
    if (s > scroll) scroll = Math.min(100, s);
  }
  function leave() {
    if (page) post({ kind: "leave", id: page, engaged_ms: engaged + (since ? Date.now() - since : 0), scroll: scroll });
  }
  function view(referrer) {
    page = rid();
    path = l.pathname + l.search;
    href = l.href;
    engaged = 0;
    scroll = 0;
    since = d.visibilityState === "hidden" ? 0 : Date.now();
    measure();
    stored = post(
      { kind: "pageview", id: page, url: cut(l.href, 1800), referrer: cut(referrer, 900), title: cut(d.title, 200), session: st.session, tz: tz, width: screen.width },
      true,
    ).then(learn);
  }
  function changed() {
    if (l.pathname + l.search === path) return;
    var from = href;
    leave();
    view(from);
  }
  function track(x) {
    if (!x || typeof x.name !== "string") return;
    var p = x.props && typeof x.props === "object" ? x.props : {}, on = page;
    stored.then(function () {
      post({ kind: "event", page: on, name: cut(x.name, 64), props: p, value: p.value, currency: p.currency });
    });
  }
  function choose(x) {
    x = x || {};
    stored = stored.then(function () {
      var c = st.consent || { analytics: st.regime !== "opt_in" && !!st.session, advertising: !!st.advertising };
      return post(
        {
          kind: "consent",
          analytics: typeof x.analytics === "boolean" ? x.analytics : c.analytics,
          advertising: typeof x.advertising === "boolean" ? x.advertising : c.advertising,
          method: x.method === "banner" ? "banner" : "api",
          url: cut(landing.url, 1800),
          referrer: cut(landing.referrer, 900),
          page: page,
          tz: tz,
        },
        true,
      ).then(learn);
    });
  }
  function click(e) {
    var a = e.target && e.target.closest && e.target.closest("a[href]"), u;
    if (!a) return;
    try {
      u = new URL(a.href, l.href);
    } catch (x) {
      return;
    }
    if (!/^https?:$/.test(u.protocol)) return;
    if (u.host !== l.host && hosts.indexOf(u.hostname) >= 0) {
      if (st.session) {
        u.searchParams.set("_vs", st.session);
        a.href = u.href;
      }
    } else if (o.downloads && (a.hasAttribute("download") || (ext && ext.test(u.pathname)))) {
      track({ name: "download", props: { url: cut(u.host + u.pathname, 300) } });
    } else if (o.outbound && u.host !== l.host) {
      track({ name: "outbound", props: { url: cut(u.host + u.pathname, 300) } });
    }
  }
  view(landing.referrer);
  if (/[?&]_vs=/.test(l.search)) {
    try {
      var u = new URL(l.href);
      u.searchParams.delete("_vs");
      rs.call(h, h.state, "", u.pathname + u.search + u.hash);
      path = l.pathname + l.search;
    } catch (e) {}
  }
  h.pushState = function () {
    var r = ps.apply(this, arguments);
    changed();
    return r;
  };
  h.replaceState = function () {
    var r = rs.apply(this, arguments);
    changed();
    return r;
  };
  w.addEventListener("popstate", changed);
  w.addEventListener("scroll", measure, { passive: true });
  d.addEventListener("visibilitychange", function () {
    if (d.visibilityState === "hidden") {
      if (since) engaged += Date.now() - since;
      since = 0;
      leave();
    } else since = Date.now();
  });
  d.addEventListener("click", click, true);
  d.addEventListener("auxclick", click, true);
  w.addEventListener("feldspar:track", function (e) {
    track(e.detail);
  });
  w.addEventListener("feldspar:consent", function (e) {
    choose(e.detail);
  });
  (w.__feldsparEvents || []).forEach(function (r) {
    if (r.type === "feldspar:track") track(r.detail);
    if (r.type === "feldspar:consent") choose(r.detail);
  });
}

/** The extensions a link is counted as a download for, by default. */
const DEFAULT_DOWNLOADS = "pdf zip dmg exe msi pkg deb rpm apk docx xlsx pptx csv mp3 mp4 epub";

/** The served text of `fn` called with `options`: its comment lines and indentation removed. */
function compile(fn, options) {
  const body = fn
    .toString()
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line && !line.startsWith("//"))
    .join("\n");
  return `(${body})(${JSON.stringify(options)});\n`;
}

/** The extensions setting as the script's pattern: `pdf|zip|…`, letters and digits only. */
function extensionsOf(configuration) {
  const raw = configuration && typeof configuration.download_extensions === "string" ? configuration.download_extensions : DEFAULT_DOWNLOADS;
  return raw
    .split(/[\s,]+/)
    .map((x) => x.replace(/^\./, "").toLowerCase())
    .filter((x) => /^[a-z0-9]{1,10}$/.test(x))
    .join("|");
}

/** The page script `v` for a configuration. */
function pageScriptSource(configuration) {
  const settings = configuration || {};
  return compile(visits, {
    outbound: settings.track_outbound !== false,
    downloads: settings.track_downloads !== false,
    ext: extensionsOf(settings),
  });
}

module.exports = { visits, compile, pageScriptSource, extensionsOf, DEFAULT_DOWNLOADS };
