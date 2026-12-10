// **The Google ads screen** (TODO-google-ads GA16.1), as Meta ads' MA11.1: what the admin mounts at
// `#/m/feldspar-google-ads/agency`.
//
// `screen` is the whole of it, a function with nothing from outside it, so that `screens.js` can
// serve its text as an ES module (`const made = (screen)(); export const mount = made.mount`): no
// build step, and nothing to bundle. It is plain DOM, styled by the Bootstrap classes the admin's
// page already has, and it writes text with `textContent` only, never as HTML, because names, ad
// copy, search terms and Google's words come from outside.
//
// The URL after the screen's name is the screen's own: `/clients`, `/clients/<id>`, `/tracking`,
// `/media`, `/launches`, `/launches/<id>`, `/search-terms`, `/recommendations`, `/alerts`,
// `/changes`, `/portal`. Every read and change is one of the module's routes (`screens.js`), through
// `host.json`; a file goes to the admin's own upload route first.
//
// Money is in micros in the tables, as Google gives it; the forms show and take the currency's unit.
// The builder counts each text as Google does (a character of Chinese, Japanese or Korean counts as
// two) as people type, against the limits of the launch's type, which the route sends.

"use strict";

function screen() {
  // ---- small DOM helpers -------------------------------------------------------------------------

  /** An element: `h("a", { href, onclick }, "text", child)`. Attributes starting with `on` are
   * listeners; `class` and `value`/`checked` are set as properties. */
  function h(tag, attrs, ...children) {
    const el = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs || {})) {
      if (v === undefined || v === null || v === false) continue;
      if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
      else if (k === "class") el.className = v;
      else if (k === "value" || k === "checked" || k === "selected" || k === "disabled") el[k] = v;
      else el.setAttribute(k, v === true ? "" : String(v));
    }
    for (const c of children.flat(Infinity)) {
      if (c === null || c === undefined || c === false) continue;
      el.append(c instanceof Node ? c : document.createTextNode(String(c)));
    }
    return el;
  }

  const has = (v) => v !== null && v !== undefined && v !== "";
  const when = (v) => (has(v) ? new Date(v).toLocaleString() : "");
  const day = (v) => (has(v) ? String(v).slice(0, 10) : "");
  const money = (micros, currency) => (has(micros) ? `${(Number(micros) / 1e6).toFixed(2)}${currency ? ` ${currency}` : ""}` : "");
  const plural = (n, one, many) => `${n} ${n === 1 ? one : many || `${one}s`}`;
  const words = (v) => (has(v) ? String(v).replace(/_/g, " ").toLowerCase() : "");
  const listOf = (v) => {
    if (Array.isArray(v)) return v;
    if (typeof v === "string" && v.trim().startsWith("[")) {
      try {
        const parsed = JSON.parse(v);
        return Array.isArray(parsed) ? parsed : [];
      } catch (_) {
        return [];
      }
    }
    return [];
  };
  const short = (v, n = 160) => {
    const s = typeof v === "string" ? v : JSON.stringify(v);
    return s && s.length > n ? `${s.slice(0, n)}…` : s || "";
  };
  /** A `datetime-local` value for a time, and back. */
  const localOf = (v) => {
    if (!has(v)) return "";
    const d = new Date(v);
    const pad = (n) => String(n).padStart(2, "0");
    return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
  };
  const isoOfLocal = (v) => (has(v) ? new Date(v).toISOString() : null);

  /** Whether a character is double width (Chinese, Japanese, Korean), which Google counts as two. */
  const wide = (cp) =>
    (cp >= 0x1100 && cp <= 0x115f) || (cp >= 0x2e80 && cp <= 0xa4cf) || (cp >= 0xac00 && cp <= 0xd7a3) || (cp >= 0xf900 && cp <= 0xfaff) ||
    (cp >= 0xfe30 && cp <= 0xfe4f) || (cp >= 0xff00 && cp <= 0xff60) || (cp >= 0xffe0 && cp <= 0xffe6) || (cp >= 0x20000 && cp <= 0x3fffd);
  /** A text's length as Google counts it. */
  const widthOf = (s) => {
    let n = 0;
    for (const ch of String(s)) n += wide(ch.codePointAt(0)) ? 2 : 1;
    return n;
  };

  const TABS = [
    ["/clients", "Clients"],
    ["/tracking", "Tracking"],
    ["/media", "Media"],
    ["/launches", "Launches"],
    ["/search-terms", "Search terms"],
    ["/recommendations", "Recommendations"],
    ["/alerts", "Alerts"],
    ["/changes", "Changes at Google"],
    ["/portal", "Client portal"],
  ];
  const TYPE_NAMES = { search: "Search", display: "Display", performance_max: "Performance Max", demand_gen: "Demand Gen" };

  /** The admin's CSRF cookie, for the upload route outside the module's (`host.fetch` adds it for
   * the module's own). */
  function csrf() {
    for (const name of ["__Host-sc_csrf", "sc_csrf"]) {
      const found = document.cookie.split("; ").find((c) => c.startsWith(`${name}=`));
      if (found) return decodeURIComponent(found.slice(name.length + 1));
    }
    return null;
  }

  // ---- forms -------------------------------------------------------------------------------------

  /** A line of texts as Google takes them: a text, or `{ text, pin }` written as `text [1]`. */
  const lineOf = (t) => (t && typeof t === "object" ? `${t.text ?? ""}${has(t.pin) ? ` [${t.pin}]` : ""}` : String(t ?? ""));
  const textOfLine = (line, pins) => {
    const m = pins ? /^(.*?)\s*\[([1-3])\]$/.exec(line) : null;
    return m ? { text: m[1], pin: Number(m[2]) } : line;
  };
  const bare = (t) => (t && typeof t === "object" ? t.text : t);

  /** What the counts under a texts field say: each line's width against the limit, and how many. */
  function countsOf(limit, lines) {
    const out = [];
    const texts = lines.map((l) => bare(textOfLine(l, limit.pins)));
    const n = texts.length;
    if (has(limit.min) && n < limit.min) out.push(h("span", { class: "text-danger me-2" }, `${n} of at least ${limit.min}`));
    else if (has(limit.max) && n > limit.max) out.push(h("span", { class: "text-danger me-2" }, `${n}, at most ${limit.max}`));
    else out.push(h("span", { class: "text-muted me-2" }, `${n}${has(limit.max) ? ` of up to ${limit.max}` : ""}`));
    texts.forEach((t, i) => {
      const w = widthOf(t);
      out.push(h("span", { class: `badge me-1 ${w > limit.width ? "bg-danger" : "bg-light text-dark"}`, title: t }, `${i + 1}: ${w}/${limit.width}`));
    });
    return out;
  }

  /**
   * A form of `fields` (`{ name, label, type, options, help, limit }`; type text, textarea, number,
   * micros, check, tristate, select, datetime, json, lines, texts, counted, checks), filled from
   * `values`, whose submit calls `save(values)` with what it holds, typed. `texts` and `counted`
   * count as people type, against `limit` (`{ width, min, max, pins }`, or a width).
   */
  function form(fields, values, save, label = "Save") {
    const inputs = {};
    const said = h("div", { class: "text-danger small mt-1" });
    const rows = fields.filter(Boolean).map((f) => {
      const v = values ? values[f.name] : undefined;
      let input;
      let counter = null;
      if (f.type === "textarea" || f.type === "json" || f.type === "lines" || f.type === "texts") {
        const text = f.type === "json" ? (has(v) ? JSON.stringify(v) : "") : f.type === "lines" || f.type === "texts" ? listOf(v).map(lineOf).join("\n") : v ?? "";
        input = h("textarea", { class: "form-control form-control-sm", rows: f.rows || (f.type === "texts" ? 4 : 2), value: text });
        if (f.type === "texts" && f.limit) {
          counter = h("div", { class: "small mt-1" });
          const recount = () => counter.replaceChildren(...countsOf(f.limit, input.value.split("\n").map((l) => l.trim()).filter(Boolean)));
          input.addEventListener("input", recount);
          recount();
        }
      } else if (f.type === "check") {
        input = h("input", { type: "checkbox", class: "form-check-input", checked: v === true });
      } else if (f.type === "tristate") {
        input = h(
          "select",
          { class: "form-select form-select-sm" },
          [["", "Not said"], ["no", "No"], ["yes", "Yes"]].map(([value, text]) => h("option", { value, selected: value === (v === true ? "yes" : v === false ? "no" : "") }, text)),
        );
      } else if (f.type === "select") {
        input = h(
          "select",
          { class: "form-select form-select-sm" },
          f.options.map(([value, text]) => h("option", { value: String(value), selected: String(value) === String(v ?? "") }, text)),
        );
      } else if (f.type === "checks") {
        const chosen = new Set(listOf(v).map(String));
        input = h(
          "div",
          {},
          f.options.length
            ? f.options.map(([value, text]) =>
                h("label", { class: "form-check form-check-inline small" }, h("input", { type: "checkbox", class: "form-check-input", value: String(value), checked: chosen.has(String(value)) }), " ", text),
              )
            : h("span", { class: "small text-muted" }, f.none || "None to choose from"),
        );
      } else {
        const type = f.type === "number" || f.type === "micros" ? "number" : f.type === "datetime" ? "datetime-local" : "text";
        const shown = f.type === "datetime" ? localOf(v) : f.type === "micros" && has(v) ? (Number(v) / 1e6).toFixed(2) : v ?? "";
        input = h("input", { type, class: "form-control form-control-sm", value: String(shown), step: f.type === "micros" ? "0.01" : f.type === "number" ? "any" : undefined });
        if (f.type === "counted" && f.limit) {
          const width = typeof f.limit === "number" ? f.limit : f.limit.width;
          counter = h("div", { class: "small" });
          const recount = () => {
            const w = widthOf(input.value);
            counter.replaceChildren(h("span", { class: w > width ? "text-danger" : "text-muted" }, `${w}/${width}`));
          };
          input.addEventListener("input", recount);
          recount();
        }
      }
      inputs[f.name] = [f, input];
      return h(
        "div",
        { class: f.type === "check" ? "form-check mb-2" : "mb-2" },
        f.type === "check" ? [input, " ", h("label", { class: "form-check-label" }, f.label)] : [h("label", { class: "form-label small mb-0" }, f.label), input],
        counter,
        f.help ? h("div", { class: "form-text" }, f.help) : null,
      );
    });
    const read = () => {
      const out = {};
      for (const [name, [f, input]] of Object.entries(inputs)) {
        if (f.type === "check") out[name] = input.checked;
        else if (f.type === "tristate") out[name] = input.value === "yes" ? true : input.value === "no" ? false : null;
        else if (f.type === "checks") out[name] = [...input.querySelectorAll("input:checked")].map((i) => (f.numbers ? Number(i.value) : i.value));
        else if (f.type === "number") out[name] = has(input.value) ? Number(input.value) : null;
        else if (f.type === "micros") out[name] = has(input.value) ? Math.round(Number(input.value) * 1e6) : null;
        else if (f.type === "datetime") out[name] = isoOfLocal(input.value);
        else if (f.type === "lines") out[name] = input.value.split("\n").map((l) => l.trim()).filter(Boolean);
        else if (f.type === "texts") out[name] = input.value.split("\n").map((l) => l.trim()).filter(Boolean).map((l) => textOfLine(l, f.limit && f.limit.pins));
        else if (f.type === "json") {
          try {
            out[name] = has(input.value.trim()) ? JSON.parse(input.value) : null;
          } catch (_) {
            throw new Error(`${f.label} is not JSON`);
          }
        } else if (f.type === "select") out[name] = has(input.value) ? (f.numbers ? Number(input.value) : input.value) : null;
        else out[name] = input.value;
      }
      return out;
    };
    const button = h("button", { type: "submit", class: "btn btn-primary btn-sm" }, label);
    return h(
      "form",
      {
        onsubmit: async (e) => {
          e.preventDefault();
          said.textContent = "";
          button.disabled = true;
          try {
            await save(read());
          } catch (err) {
            said.textContent = err.message;
          } finally {
            button.disabled = false;
          }
        },
      },
      rows,
      button,
      said,
    );
  }

  /** A button that runs `act`, saying what went wrong beside it. */
  function action(label, act, kind = "outline-secondary") {
    const said = h("span", { class: "text-danger small ms-2" });
    const button = h(
      "button",
      {
        type: "button",
        class: `btn btn-${kind} btn-sm me-1`,
        onclick: async () => {
          said.textContent = "";
          button.disabled = true;
          try {
            await act();
          } catch (err) {
            said.textContent = err.message;
          } finally {
            button.disabled = false;
          }
        },
      },
      label,
    );
    return h("span", {}, button, said);
  }

  const table = (heads, rows) =>
    h("table", { class: "table table-sm align-middle" }, h("thead", {}, h("tr", {}, heads.map((t) => h("th", {}, t)))), h("tbody", {}, rows));

  const problemsOf = (problems) => {
    const all = listOf(problems);
    return all.length
      ? h(
          "ul",
          { class: "small mb-2" },
          all.map((p) => h("li", { class: p.severity === "error" ? "text-danger" : "text-warning" }, `${p.severity || ""}: ${p.name ? `${p.name}: ` : ""}${p.field ? `${p.field}: ` : ""}${p.message || JSON.stringify(p)}`)),
        )
      : null;
  };

  /** Google's objections to a row (`google_problems`), with the policy it found. */
  const googleSaid = (v) => {
    const all = listOf(v);
    if (!all.length) return null;
    return h(
      "ul",
      { class: "small text-danger mb-1" },
      all.map((o) =>
        h(
          "li",
          {},
          "Google: ",
          o.message || o.code || JSON.stringify(o),
          o.policy ? h("span", { class: "text-muted" }, ` (policy ${o.policy.key || o.policy.name || ""}${o.policy.exemptible ? ", may be exempted" : ""})`) : null,
        ),
      ),
    );
  };

  const selectOf = (options, value, onchange, cls = "form-select form-select-sm w-auto d-inline-block") =>
    h("select", { class: cls, onchange }, options.map(([v, t]) => h("option", { value: String(v), selected: String(v) === String(value ?? "") }, t)));

  // ---- the screen --------------------------------------------------------------------------------

  function mount(element, host) {
    let path = host.path || "";
    let live = true;
    const body = h("div");
    const nav = h("ul", { class: "nav nav-tabs mb-3" });
    element.replaceChildren(h("h1", { class: "h4" }, "Google ads"), nav, body);

    const get = (p) => host.json(p);
    const post = (p, data) => host.json(p, { method: "POST", body: JSON.stringify(data ?? {}) });
    const go = (p) => host.navigate(p);
    const link = (p, text) => h("a", { href: host.href(p) }, text);
    const q = (params) => {
      const s = Object.entries(params)
        .filter(([, v]) => has(v))
        .map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(v)}`)
        .join("&");
      return s ? `?${s}` : "";
    };

    async function render() {
      const [, tab, id] = /^(\/[a-z-]+)?(?:\/(\d+))?/.exec(path) || [];
      const at = tab || "/clients";
      nav.replaceChildren(
        ...TABS.map(([p, text]) => h("li", { class: "nav-item" }, h("a", { class: `nav-link${p === at ? " active" : ""}`, href: host.href(p) }, text))),
      );
      body.replaceChildren(h("div", { class: "text-muted small" }, "Loading…"));
      try {
        const view =
          at === "/clients" ? (id ? await clientView(Number(id)) : await clientsView())
          : at === "/tracking" ? await trackingView()
          : at === "/media" ? await mediaView()
          : at === "/launches" ? (id ? await launchView(Number(id)) : await launchesView())
          : at === "/search-terms" ? await termsView()
          : at === "/recommendations" ? await recommendationsView()
          : at === "/alerts" ? await alertsView()
          : at === "/changes" ? await changesView()
          : at === "/portal" ? await portalView()
          : h("p", {}, "There is nothing here.");
        if (live) body.replaceChildren(view);
      } catch (err) {
        if (live) body.replaceChildren(h("div", { class: "alert alert-danger" }, err.message));
      }
    }
    const again = () => render();

    /** The client a tab shows, shared by the tabs, and its choice. */
    let shownClient = "";
    const clientPick = (clients, every = "Every client") =>
      h(
        "div",
        { class: "mb-3" },
        "Show ",
        selectOf([...(every ? [["", every]] : []), ...clients.map((c) => [String(c.id), c.name])], shownClient, (e) => ((shownClient = e.target.value), again())),
      );

    // -- clients --

    async function clientsView() {
      const s = await get("/state");
      const accountRow = (a) =>
        h(
          "tr",
          { class: a.hidden ? "text-muted" : "" },
          h("td", {}, a.name ?? "", a.is_manager ? h("span", { class: "badge bg-secondary ms-1" }, "manager") : null, a.test_account ? h("span", { class: "badge bg-info ms-1" }, "test") : null),
          h("td", {}, a.customer_id ?? ""),
          h("td", { class: "small" }, a.status ?? "", a.reachable === false ? h("div", { class: "text-danger" }, "not reached") : null),
          h("td", { class: "small" }, a.currency ?? "", " ", a.time_zone ?? ""),
          h("td", { class: "small" }, a.billing ?? ""),
          h("td", { class: "small" }, a.auto_tagging === true ? "on" : a.auto_tagging === false ? h("span", { class: "text-danger" }, "off") : ""),
          h("td", { class: "small text-danger" }, a.problem ?? ""),
          h(
            "td",
            {},
            a.is_manager
              ? h("span", { class: "small text-muted" }, "its accounts get the clients")
              : selectOf([["", "No client"], ...s.clients.map((c) => [String(c.id), c.name])], a.client, async (e) => {
                  await post("/assign", { account: a.id, client: has(e.target.value) ? Number(e.target.value) : null });
                  again();
                }),
          ),
          h("td", {}, action(a.hidden ? "Show" : "Hide", async () => (await post("/assign", { account: a.id, hidden: !a.hidden }), again()))),
        );
      const loose = s.accounts.filter((a) => !has(a.client));
      return h(
        "div",
        {},
        h("h2", { class: "h5" }, "Clients"),
        table(
          ["Client", "Currency", "Monthly limit", "Daily budget limit", "Approves in the portal", "Accounts", "People"],
          s.clients.map((c) =>
            h(
              "tr",
              {},
              h("td", {}, link(`/clients/${c.id}`, c.name)),
              h("td", {}, c.currency ?? ""),
              h("td", {}, money(c.monthly_spend_limit_micros, c.currency)),
              h("td", {}, money(c.daily_budget_limit_micros, c.currency)),
              h("td", {}, c.client_approves ? "yes" : "no"),
              h("td", {}, String(s.accounts.filter((a) => a.client === c.id).length)),
              h("td", {}, String(s.people.filter((p) => p.client === c.id).length)),
            ),
          ),
        ),
        h(
          "details",
          { class: "mb-4" },
          h("summary", {}, "A new client"),
          form(
            [
              { name: "name", label: "Name" },
              { name: "currency", label: "Currency", help: "The limits' currency, like GBP" },
            ],
            {},
            async (v) => {
              const { client } = await post("/clients", v);
              go(`/clients/${client.id}`);
            },
            "Add",
          ),
        ),
        h("h2", { class: "h5" }, "Found without a client"),
        loose.length
          ? table(["Account", "Customer id", "Status", "Currency", "Billing", "Auto-tagging", "Problem", "Give it to", ""], loose.filter((a) => !a.hidden).map(accountRow))
          : h("p", { class: "text-muted small" }, "Every account the connections reach has a client."),
        loose.some((a) => a.hidden)
          ? h("details", { class: "mb-3" }, h("summary", { class: "small" }, `Hidden (${loose.filter((a) => a.hidden).length})`), table(["Account", "Customer id", "Status", "Currency", "Billing", "Auto-tagging", "Problem", "Give it to", ""], loose.filter((a) => a.hidden).map(accountRow)))
          : null,
        h("h2", { class: "h5" }, "Connections"),
        h("p", { class: "small text-muted" }, "Add a connection, with its service account's key, in Data → Tables → ga_connections: the key is kept secret, and never shown here."),
        table(
          ["Connection", "Kind", "Google user", "Checked", "Problem", ""],
          s.connections.map((c) =>
            h(
              "tr",
              {},
              h("td", {}, c.name ?? ""),
              h("td", {}, words(c.kind)),
              h("td", { class: "small" }, c.google_user ?? ""),
              h("td", { class: "small" }, when(c.checked_at)),
              h("td", { class: "text-danger small" }, c.problem ?? ""),
              h("td", {}, c.discover ? "looking again…" : action("Look again", async () => (await post(`/connections/${c.id}/look-again`), again()))),
            ),
          ),
        ),
        h("p", { class: "small text-muted" }, `Of ${plural(s.accounts.length, "Google Ads account")} in all.`),
      );
    }

    async function clientView(id) {
      const s = await get("/state");
      const c = s.clients.find((x) => x.id === id);
      if (!c) return h("p", {}, "There is no such client.");
      const people = s.people.filter((p) => p.client === id);
      const owned = s.accounts.filter((a) => a.client === id);
      return h(
        "div",
        {},
        h("p", {}, link("/clients", "← Clients")),
        h("h2", { class: "h5" }, c.name),
        h(
          "div",
          { class: "row" },
          h(
            "div",
            { class: "col-md-5" },
            form(
              [
                { name: "name", label: "Name" },
                { name: "contact", label: "Contact" },
                { name: "currency", label: "Currency" },
                { name: "monthly_spend_limit_micros", label: "Monthly spend limit", type: "micros", help: "The most all its ads may spend in a calendar month" },
                { name: "daily_budget_limit_micros", label: "Daily budget limit", type: "micros", help: "The largest daily budget of one campaign" },
                { name: "target_cpa_micros", label: "Target cost per conversion", type: "micros" },
                { name: "target_roas", label: "Target return on ad spend", type: "number", help: "Like 4 for 400%" },
                { name: "brand_terms", label: "Brand terms", type: "textarea", help: "Its own names and brands, one a line: another client's keyword that matches one is warned of" },
                { name: "conversion_stages", label: "Conversion stages", type: "textarea", help: "The conversion action of each stage of a sale, one a line, first stage first" },
                { name: "client_approves", label: "Its people approve its launches in the portal", type: "check" },
                { name: "notes", label: "Notes", type: "textarea" },
              ],
              c,
              async (v) => (await post("/clients", { id, ...v }), again()),
            ),
          ),
          h(
            "div",
            { class: "col-md-7" },
            h("h3", { class: "h6" }, "Its people, in the client portal"),
            h(
              "p",
              { class: "small text-muted" },
              "Each reads this client's results, ads, launches and alerts in the portal, and nothing of another client's. With May approve, they approve its launches there, when the client approves in the portal. Turning a launch on stays the agency's.",
            ),
            people.length
              ? table(
                  ["Email", "May approve", ""],
                  people.map((p) =>
                    h(
                      "tr",
                      {},
                      h("td", {}, p.email ?? `user ${p.member}`),
                      h("td", {}, h("input", { type: "checkbox", class: "form-check-input", checked: p.may_approve === true, onchange: async (e) => (await post(`/people/${p.id}`, { may_approve: e.target.checked }), again()) })),
                      h("td", {}, action("Remove", async () => (await post(`/people/${p.id}`, { remove: true }), again()))),
                    ),
                  ),
                )
              : h("p", { class: "small" }, "Nobody yet."),
            form(
              [
                { name: "email", label: "Add a person by their email", help: "A user of this instance, with a role below admin" },
                { name: "may_approve", label: "May approve", type: "check" },
              ],
              {},
              async (v) => (await post(`/clients/${id}/people`, v), again()),
              "Add",
            ),
            h("h3", { class: "h6 mt-3" }, "Its Google Ads accounts"),
            owned.length
              ? table(
                  ["Account", "Customer id", "Status", "Billing", "Problem", ""],
                  owned.map((a) =>
                    h(
                      "tr",
                      {},
                      h("td", {}, a.name ?? ""),
                      h("td", {}, a.customer_id ?? ""),
                      h("td", { class: "small" }, a.status ?? ""),
                      h("td", { class: "small" }, a.billing ?? ""),
                      h("td", { class: "small text-danger" }, a.problem ?? a.mirror_problem ?? a.results_problem ?? ""),
                      h("td", {}, action("Take away", async () => (await post("/assign", { account: a.id, client: null }), again()))),
                    ),
                  ),
                )
              : h("p", { class: "small" }, "None: give it one on the Clients tab."),
          ),
        ),
      );
    }

    // -- tracking --

    async function trackingView() {
      const s = await get("/state");
      const t = await get(`/tracking${q({ client: shownClient })}`);
      const name = (id) => s.clients.find((c) => c.id === id)?.name ?? "";
      const fix = (account, campaign, label, extra = {}) =>
        action(label, async () => (await post("/tracking/fix", { account, ...(campaign ? { campaign } : {}), ...extra }), again()), "outline-primary");
      return h(
        "div",
        {},
        clientPick(s.clients),
        h(
          "p",
          { class: "small text-muted" },
          "Visits needs each account's auto-tagging on and its final URL suffix set, so that a visit from an ad says which. A fix is checked with Google, then sent by the tracking service, and logged.",
        ),
        t.accounts.length ? null : h("p", {}, "No account with a client yet."),
        t.accounts.map((a) =>
          h(
            "div",
            { class: "card card-body mb-3" },
            h("h3", { class: "h6" }, `${a.name ?? ""} (${a.customer_id}), ${name(a.client)}`),
            h(
              "div",
              { class: "small mb-2" },
              h("div", {}, "Auto-tagging: ", a.auto_tagging === true ? "on" : h("span", { class: "text-danger" }, "off")),
              h("div", {}, "Final URL suffix: ", has(a.final_url_suffix) ? h("code", {}, a.final_url_suffix) : h("span", { class: "text-muted" }, "none")),
              has(a.tracking_url_template) ? h("div", {}, "Tracking template: ", h("code", {}, a.tracking_url_template)) : null,
              has(a.tracking_problem) ? h("div", { class: "text-danger" }, a.tracking_problem) : null,
              has(a.conversion_problem) ? h("div", { class: "text-danger" }, a.conversion_problem) : null,
              h("div", { class: "text-muted" }, `Checked ${when(a.tracking_checked_at) || "not yet"}`),
            ),
            h("div", { class: "mb-2" }, fix(a.id, null, "Turn on auto-tagging and set the suffix", { auto_tagging: true, set_suffix: true }), fix(a.id, null, "Set the suffix", { set_suffix: true })),
            h("h4", { class: "h6" }, "Conversion actions"),
            a.actions.length
              ? table(
                  ["Action", "Type", "Category", "Status", "Primary", "In conversions", "Last conversion", "Last received"],
                  a.actions.map((x) =>
                    h(
                      "tr",
                      {},
                      h("td", {}, x.name ?? ""),
                      h("td", { class: "small" }, x.type ?? ""),
                      h("td", { class: "small" }, words(x.category)),
                      h("td", { class: "small" }, x.status ?? ""),
                      h("td", {}, x.primary_for_goal ? "yes" : "no"),
                      h("td", {}, x.include_in_conversions_metric ? "yes" : "no"),
                      h("td", { class: "small" }, day(x.last_conversion_date)),
                      h("td", { class: "small" }, when(x.last_received_at)),
                    ),
                  ),
                )
              : h("p", { class: "small" }, "None in the mirror yet."),
            h("h4", { class: "h6" }, "Campaigns"),
            a.campaigns.length
              ? table(
                  ["Campaign", "Status", "Bids on", "Conversions, 30 days", "Problem", "Suggestion", ""],
                  a.campaigns.map((c) =>
                    h(
                      "tr",
                      {},
                      h("td", {}, c.name ?? "", h("div", { class: "small text-muted" }, words(c.channel_type))),
                      h("td", { class: "small" }, c.status ?? ""),
                      h("td", { class: "small" }, short(c.bids_on, 120)),
                      h("td", { class: "small" }, has(c.conversions_30d) ? String(c.conversions_30d) : "", has(c.conversions_note) ? h("div", { class: "text-muted" }, c.conversions_note) : null),
                      h("td", { class: "small text-danger" }, [c.tracking_problem, c.conversion_problem].filter(has).join("; ")),
                      h("td", { class: "small" }, short(c.stage_suggestion, 160)),
                      h("td", {}, has(c.tracking_problem) ? fix(a.id, c.id, "Set its suffix", { set_suffix: true }) : null),
                    ),
                  ),
                )
              : h("p", { class: "small" }, "None."),
            a.fixes.length
              ? h(
                  "details",
                  {},
                  h("summary", { class: "small" }, `Fixes asked for (${a.fixes.length})`),
                  table(
                    ["Asked", "What", "Status", "Problem"],
                    a.fixes.map((f) =>
                      h(
                        "tr",
                        {},
                        h("td", { class: "small" }, has(f.campaign) ? `campaign ${f.campaign}` : "the account"),
                        h("td", { class: "small" }, [f.auto_tagging ? "auto-tagging" : null, f.set_suffix ? `suffix ${f.final_url_suffix ?? "(Visits')"}` : null].filter(Boolean).join(", ")),
                        h("td", { class: "small" }, f.status ?? "", has(f.done_at) ? ` ${when(f.done_at)}` : ""),
                        h("td", { class: "small text-danger" }, f.problem ?? ""),
                      ),
                    ),
                  ),
                )
              : null,
          ),
        ),
      );
    }

    // -- media --

    async function mediaView() {
      const s = await get("/state");
      const m = await get(`/media${q({ client: shownClient })}`);
      const ownerOptions = [["", "The agency's own (any client)"], ...s.clients.map((c) => [String(c.id), c.name])];
      const file = h("input", { type: "file", class: "form-control form-control-sm", accept: "image/jpeg,image/png,image/gif", multiple: true });
      const forClient = selectOf(ownerOptions, shownClient, null, "form-select form-select-sm");
      const kind = selectOf([["picture", "Pictures"], ["logo", "Logos"]], "picture", null, "form-select form-select-sm");
      const upload = action(
        "Upload",
        async () => {
          if (!file.files.length) throw new Error("Choose a file");
          for (const f of file.files) {
            const safe = f.name.replace(/[^A-Za-z0-9._-]+/g, "-");
            const path = `${m.folder}/${Date.now()}-${safe}`;
            const headers = new Headers({ "content-type": f.type || "application/octet-stream" });
            const token = csrf();
            if (token) headers.set("x-csrf-token", token);
            const sent = await fetch(`/upload/${encodeURIComponent(m.store)}/${path.split("/").map(encodeURIComponent).join("/")}`, { method: "POST", body: f, headers, credentials: "same-origin" });
            if (!sent.ok) throw new Error(`${f.name} was not uploaded: ${sent.status} ${await sent.text()}`);
            await post("/media", { client: has(forClient.value) ? Number(forClient.value) : null, name: f.name, file: path, kind: kind.value });
          }
          again();
        },
        "primary",
      );
      const owner = (id) => (has(id) ? s.clients.find((c) => c.id === id)?.name ?? "" : "the agency");
      const shown = (x) =>
        has(x.file)
          ? h("img", { src: `/download/${encodeURIComponent(m.store)}/${String(x.file).split("/").map(encodeURIComponent).join("/")}`, style: "max-width:96px;max-height:96px", alt: "" })
          : has(x.image_url)
            ? h("a", { href: x.image_url, target: "_blank", rel: "noopener noreferrer", class: "small" }, "at Google")
            : "";
      const accounts = s.accounts.filter((a) => has(a.client) && !a.is_manager);
      return h(
        "div",
        {},
        clientPick(s.clients),
        h(
          "div",
          { class: "card card-body mb-3" },
          h("h3", { class: "h6" }, "Pictures and logos"),
          h("div", { class: "row g-2 align-items-end" }, h("div", { class: "col-md-4" }, file), h("div", { class: "col-md-2" }, kind), h("div", { class: "col-md-4" }, forClient), h("div", { class: "col-md-2" }, upload)),
          h("div", { class: "form-text" }, "The media service checks each against Google's specifications within a minute (which shapes it fits), and uploads it to an account as an image asset when a launch is checked with Google."),
        ),
        table(
          ["", "Name", "Kind", "Whose", "Size", "Fits", "At accounts", ""],
          m.media.map((x) =>
            h(
              "tr",
              {},
              h("td", {}, shown(x)),
              h("td", {}, x.name ?? ""),
              h("td", {}, x.kind ?? ""),
              h("td", { class: "small" }, owner(x.client)),
              h("td", { class: "small" }, has(x.width) ? `${x.width}×${x.height}` : "", has(x.ratio) ? ` (${x.ratio})` : ""),
              h("td", { class: "small" }, has(x.problem) ? h("span", { class: "text-danger" }, x.problem) : has(x.checked_at) ? listOf(x.fits).map(words).join(", ") || "nothing" : "not checked yet"),
              h("td", { class: "small" }, x.uploads.map((u) => h("div", {}, `account ${u.account}: ${u.status}${u.problem ? ` (${u.problem})` : ""}`))),
              h("td", {}, action("Remove", async () => (await post(`/media/${x.id}/remove`), again()))),
            ),
          ),
        ),
        h(
          "div",
          { class: "card card-body mb-3" },
          h("h3", { class: "h6" }, "YouTube videos"),
          h("p", { class: "small text-muted" }, "Google Ads takes films only as YouTube videos: add one by its id or address. It must be public or unlisted."),
          form(
            [
              { name: "youtube_id", label: "YouTube id or address" },
              { name: "name", label: "Name" },
              { name: "client", label: "Whose", type: "select", numbers: true, options: ownerOptions },
            ],
            { client: shownClient },
            async (v) => (await post("/videos", v), again()),
            "Add",
          ),
          m.videos.length
            ? table(
                ["Video", "Name", "Whose", "Length", "Problem", ""],
                m.videos.map((v) =>
                  h(
                    "tr",
                    {},
                    h("td", {}, h("a", { href: `https://www.youtube.com/watch?v=${encodeURIComponent(v.youtube_id)}`, target: "_blank", rel: "noopener noreferrer" }, v.youtube_id)),
                    h("td", {}, v.name ?? "", has(v.title) ? h("div", { class: "small text-muted" }, v.title) : null),
                    h("td", { class: "small" }, owner(v.client)),
                    h("td", { class: "small" }, has(v.length) ? `${v.length}s` : "", has(v.orientation) ? ` ${v.orientation}` : ""),
                    h("td", { class: "small text-danger" }, v.problem ?? ""),
                    h("td", {}, action("Remove", async () => (await post(`/videos/${v.id}/remove`), again()))),
                  ),
                ),
              )
            : null,
        ),
        h(
          "div",
          { class: "card card-body mb-3" },
          h("h3", { class: "h6" }, "Bring in an account's pictures and videos"),
          form(
            [{ name: "account", label: "Account", type: "select", numbers: true, options: accounts.map((a) => [a.id, `${a.name ?? ""} (${a.customer_id})`]) }],
            {},
            async (v) => (await post("/media/import", v), again()),
            "Bring them in",
          ),
          m.imports.length
            ? h("ul", { class: "small mt-2" }, m.imports.slice(0, 5).map((i) => h("li", {}, `${has(i.account) ? `account ${i.account}` : `brief ${i.brief}`}: ${i.status}${has(i.added) ? `, ${i.added} added` : ""}${i.problem ? ` (${i.problem})` : ""}`)))
            : null,
        ),
      );
    }

    // -- launches --

    async function launchesView() {
      const s = await get("/state");
      const l = await get(`/launches${q({ client: shownClient })}`);
      const name = (id) => s.clients.find((c) => c.id === id)?.name ?? "";
      const counts = (problems) => {
        const all = listOf(problems);
        const errors = all.filter((p) => p.severity === "error").length;
        return `${plural(errors, "error")}, ${plural(all.length - errors, "warning")}`;
      };
      return h(
        "div",
        {},
        clientPick(s.clients),
        table(
          ["Launch", "Type", "Client", "Status", "Problems", "Approved", "Turned on"],
          l.launches.map((x) =>
            h(
              "tr",
              {},
              h("td", {}, link(`/launches/${x.id}`, x.name)),
              h("td", { class: "small" }, TYPE_NAMES[x.type] ?? x.type ?? ""),
              h("td", {}, name(x.client)),
              h("td", {}, x.status, has(x.held_because) ? h("div", { class: "small text-muted" }, x.held_because) : null),
              h("td", { class: "small" }, counts(x.problems)),
              h("td", { class: "small" }, has(x.approved_at) ? `${when(x.approved_at)} by ${x.approved_by_email ?? ""}` : ""),
              h("td", { class: "small" }, when(x.turned_on_at)),
            ),
          ),
        ),
        h(
          "details",
          {},
          h("summary", {}, "A new launch"),
          form(
            [
              { name: "client", label: "Client", type: "select", numbers: true, options: s.clients.map((c) => [c.id, c.name]) },
              { name: "name", label: "Name", help: "The campaign's name at Google" },
              { name: "type", label: "Type", type: "select", options: l.choices.types.map((t) => [t, TYPE_NAMES[t] ?? t]) },
              { name: "goal", label: "Goal", type: "select", options: l.choices.goals.map((g) => [g, g]) },
            ],
            { client: has(shownClient) ? Number(shownClient) : s.clients[0]?.id, type: "search", goal: "sales" },
            async (v) => {
              const { launch } = await post("/launch/launch", v);
              go(`/launches/${launch.id}`);
            },
            "Add",
          ),
          h("div", { class: "form-text" }, "Its account is the client's only one, or choose it on the launch."),
        ),
      );
    }

    async function launchView(id) {
      const d = await get(`/launches/${id}`);
      const L = d.launch;
      const type = L.type || "search";
      const lim = d.limits;
      const C = d.choices;
      const currency = d.client?.currency ?? "";
      const save = (part) => async (v) => (await post(`/launch/${part}`, v), again());
      const remove = (what, rowId, label) => action(label, async () => (await post("/launch/remove", { launch: id, [what]: rowId }), again()));
      const turnAt = h("input", { type: "datetime-local", class: "form-control form-control-sm d-inline-block w-auto" });
      const problemsAbout = (table, row) => problemsOf(listOf(d.now.problems).filter((p) => p.table === table && p.id === row.id));
      const atGoogle = (row) => (has(row.resource_name) ? h("span", { class: "badge bg-success ms-1", title: row.resource_name }, "at Google") : null);
      const pictures = d.media.filter((m) => m.kind === "picture").map((m) => [m.id, `${m.name}${listOf(m.fits).length ? ` (${listOf(m.fits).map(words).join(", ")})` : ""}${m.problem ? " ✗" : ""}`]);
      const logos = d.media.filter((m) => m.kind === "logo").map((m) => [m.id, `${m.name}${m.problem ? " ✗" : ""}`]);
      const videos = d.videos.map((v) => [v.id, `${v.name}${has(v.length) ? ` (${v.length}s)` : ""}${v.problem ? " ✗" : ""}`]);
      const briefField = d.briefs.length
        ? { name: "brief", label: "Brief (its landing page)", type: "select", options: [["", "None"], ...d.briefs.map((b) => [String(b.id), `${b.title ?? b.id} (${b.status ?? ""})`])] }
        : { name: "brief", label: "Brief id (its landing page)" };
      const groupOptions = [["", "The whole campaign"], ...d.groups.map((g) => [g.id, g.name])];

      /** Asking for a policy exemption for an ad or keyword Google refused, with the reason a person gives. */
      const exemptionOf = (table, row) => {
        const exemptible = listOf(row.google_problems).some((o) => o.policy);
        if (has(row.exemption)) return h("div", { class: "small" }, `Exemption asked for by ${row.exemption.requested_by_email ?? ""}: ${row.exemption.reason ?? ""}`);
        if (!exemptible || has(row.resource_name)) return null;
        return h(
          "details",
          { class: "small" },
          h("summary", {}, "Ask Google for a policy exemption"),
          form(
            [{ name: "reason", label: "Why it keeps to the policy", type: "textarea", help: "Google is told it was asked for, and the change log keeps the reason. Approve the launch again afterwards." }],
            {},
            async (v) => (await post("/exemption", { table, id: row.id, reason: v.reason }), again()),
            "Ask",
          ),
        );
      };

      const header = h(
        "div",
        { class: "mb-3" },
        h("p", {}, link("/launches", "← Launches")),
        h("h2", { class: "h5" }, L.name, " ", h("span", { class: "badge bg-secondary" }, L.status), " ", h("span", { class: "badge bg-light text-dark" }, TYPE_NAMES[type] ?? type), atGoogle(L)),
        has(d.now.held) ? h("div", { class: "alert alert-warning py-1" }, "Held: ", d.now.held) : null,
        h("div", { class: "small text-muted" }, `Problems, ${d.now.checked}:`),
        problemsOf(d.now.problems) || h("div", { class: "small text-success" }, "None."),
        googleSaid(L.google_problems),
        has(L.check_result) ? h("div", { class: "small" }, `Google's check (${when(L.checked_at)}): `, L.check_result) : null,
        has(L.publish_result) ? h("div", { class: "small" }, "Publishing: ", L.publish_result) : null,
        has(L.approved_at) ? h("div", { class: "small" }, `Approved ${when(L.approved_at)} by ${L.approved_by_email ?? ""}`) : null,
        has(L.turned_on_at) ? h("div", { class: "small" }, `Turned on ${when(L.turned_on_at)} by ${L.turn_on_by_email ?? ""}`) : has(L.turn_on_at) ? h("div", { class: "small" }, `Turns on at ${when(L.turn_on_at)}`) : null,
        h(
          "div",
          { class: "mt-2" },
          ["draft", "approved", "failed"].includes(L.status)
            ? L.check_requested
              ? h("span", { class: "me-2 small" }, "Checking with Google…")
              : action("Check with Google", async () => (await post(`/launches/${id}/check`), again()))
            : null,
          ["draft", "failed", "published", "live"].includes(L.status) ? action("Approve", async () => (await post(`/launches/${id}/approve`), again()), "success") : null,
          L.status === "published" ? h("span", {}, turnAt, action("Turn on", async () => (await post(`/launches/${id}/turn-on`, { at: isoOfLocal(turnAt.value) }), again()), "warning")) : null,
          action("Refresh", async () => again()),
        ),
        h(
          "div",
          { class: "form-text" },
          "Check with Google uploads its pictures to the account and has Google check everything without making it. Approving has it made at Google, paused, as you; turning on (empty: now) is a step of its own. A change after approving takes the approval back.",
        ),
      );

      const campaignFields = [
        { name: "name", label: "Name" },
        { name: "account", label: "Account", type: "select", numbers: true, options: d.accounts.map((a) => [a.id, `${a.name ?? ""} (${a.customer_id}, ${a.currency ?? ""})`]) },
        { name: "type", label: "Type", type: "select", options: C.types.map((t) => [t, TYPE_NAMES[t] ?? t]) },
        { name: "goal", label: "Goal", type: "select", options: [["", ""], ...C.goals.map((g) => [g, g])] },
        { name: "daily_budget_micros", label: `Daily budget${currency ? ` (${currency})` : ""}`, type: "micros", help: "On average: Google may spend up to twice it on a day, and at most 30.4 days' worth in a month" },
        { name: "bidding", label: "Bidding", type: "select", options: [["", ""], ...C.bidding.map((b) => [b, words(b)])] },
        { name: "target_cpa_micros", label: "Target cost per conversion", type: "micros" },
        { name: "target_roas", label: "Target return on ad spend", type: "number", help: "Like 4 for 400%" },
        { name: "max_cpc_micros", label: "Highest cost per click", type: "micros" },
        type === "search" ? { name: "search_partners", label: "Search partners too", type: "check" } : null,
        type === "search" ? { name: "display_expansion", label: "Display expansion", type: "check" } : null,
        type === "display" ? { name: "optimized_targeting", label: "Optimised targeting", type: "check" } : null,
        type === "performance_max" ? { name: "final_url_expansion", label: "Final URL expansion", type: "check" } : null,
        type === "demand_gen" ? { name: "channels", label: "Channels (none: all)", type: "checks", options: C.channels.map((c) => [c, words(c)]) } : null,
        { name: "locations", label: "Locations", type: "json", help: "Google's geo target ids, like [2826] for the United Kingdom" },
        { name: "excluded_locations", label: "Excluded locations", type: "json" },
        { name: "location_presence", label: "Location means", type: "select", options: [["presence", "people in them"], ["presence_or_interest", "people in or interested in them"]] },
        { name: "languages", label: "Languages", type: "json", help: "Google's language ids, like [1000] for English; empty for all" },
        { name: "start_date", label: "Start", help: "YYYY-MM-DD, the account's day; empty to start when turned on" },
        { name: "end_date", label: "End", help: "YYYY-MM-DD, its last day; empty for no end" },
        { name: "ad_schedule", label: "Hours", type: "json", help: '[{"day": "MONDAY", "from": 9, "to": 17}]; empty for always' },
        { name: "eu_political_ads", label: "EU political advertising", type: "tristate", help: "Google asks it of every new campaign" },
        type === "search" ? { name: "negative_lists", label: "Negative keyword lists", type: "checks", numbers: true, options: d.negative_lists.map((n) => [n.id, n.name]), none: "No list yet" } : null,
        { name: "notes", label: "Notes", type: "textarea" },
      ];
      const campaign = h(
        "div",
        { class: "card card-body mb-3" },
        h("h3", { class: "h6" }, "Campaign"),
        has(L.final_url_suffix) ? h("div", { class: "small text-muted mb-2" }, "Visits' final URL suffix: ", h("code", {}, L.final_url_suffix)) : null,
        problemsAbout("ga_launches", L),
        form(campaignFields, L, async (v) => await save("launch")({ launch: id, ...v })),
      );

      const adFields = (group) => {
        const base = [
          { name: "name", label: "Name" },
          group ? null : { name: "group", label: "Ad group", type: "select", numbers: true, options: d.groups.map((g) => [g.id, g.name]) },
        ];
        if (type === "search") {
          return [
            ...base,
            { name: "headlines", label: "Headlines, one a line; end one with [1], [2] or [3] to pin it", type: "texts", limit: lim.headlines },
            { name: "descriptions", label: "Descriptions, one a line; [1] or [2] pins", type: "texts", limit: lim.descriptions },
            { name: "path1", label: "Path 1", type: "counted", limit: lim.path },
            { name: "path2", label: "Path 2", type: "counted", limit: lim.path },
            briefField,
            { name: "final_url", label: "Final URL", help: "Empty: the brief's page" },
          ];
        }
        const media = [
          { name: "pictures", label: "Pictures", type: "checks", numbers: true, options: pictures, none: "No picture of this client's or the agency's: add some on the Media tab" },
          { name: "logos", label: "Logos", type: "checks", numbers: true, options: logos, none: "No logo yet" },
          { name: "videos", label: "YouTube videos", type: "checks", numbers: true, options: videos, none: "No video yet" },
        ];
        if (type === "display") {
          return [
            ...base,
            { name: "headlines", label: "Headlines, one a line", type: "texts", limit: lim.headlines },
            { name: "long_headline", label: "Long headline", type: "counted", limit: lim.long_headline },
            { name: "descriptions", label: "Descriptions, one a line", type: "texts", limit: lim.descriptions },
            { name: "business_name", label: "Business name", type: "counted", limit: lim.business_name },
            { name: "call_to_action", label: "Call to action (optional)", type: "counted", limit: lim.call_to_action },
            ...media,
            { name: "main_color", label: "Main colour", help: "#RRGGBB, with the accent colour, or neither" },
            { name: "accent_color", label: "Accent colour" },
            briefField,
            { name: "final_url", label: "Final URL", help: "Empty: the brief's page" },
          ];
        }
        if (type === "performance_max") {
          return [
            ...base,
            { name: "headlines", label: "Headlines, one a line", type: "texts", limit: lim.headlines },
            { name: "long_headlines", label: "Long headlines, one a line", type: "texts", limit: lim.long_headlines },
            { name: "descriptions", label: "Descriptions, one a line", type: "texts", limit: lim.descriptions },
            { name: "business_name", label: "Business name", type: "counted", limit: lim.business_name },
            { name: "call_to_action", label: "Call to action", type: "select", options: [["", "Google chooses"], ...C.pmax_calls_to_action.map((c) => [c, words(c)])] },
            ...media,
            { name: "path1", label: "Path 1", type: "counted", limit: lim.path },
            { name: "path2", label: "Path 2", type: "counted", limit: lim.path },
            briefField,
            { name: "final_url", label: "Final URL", help: "Empty: the brief's page" },
          ];
        }
        return [
          ...base,
          { name: "headlines", label: "Headlines, one a line", type: "texts", limit: lim.headlines },
          { name: "long_headlines", label: "Long headlines (a video ad), one a line", type: "texts", limit: lim.long_headlines },
          { name: "descriptions", label: "Descriptions, one a line", type: "texts", limit: lim.descriptions },
          { name: "business_name", label: "Business name", type: "counted", limit: lim.business_name },
          { name: "call_to_action", label: "Call to action (optional)" },
          ...media,
          briefField,
          { name: "final_url", label: "Final URL", help: "Empty: the brief's page" },
        ];
      };
      const adWord = type === "performance_max" ? "assets" : "ad";
      const groupWord = type === "performance_max" ? "asset group" : "ad group";

      const adCard = (a) =>
        h(
          "div",
          { class: "card card-body mb-2" },
          h("h5", { class: "h6" }, a.name || `${adWord} ${a.id}`, atGoogle(a), has(a.ad_strength) ? h("span", { class: "badge bg-light text-dark ms-1" }, `ad strength ${words(a.ad_strength)}`) : null),
          has(a.final_url) ? h("div", { class: "small" }, "Lands on ", a.final_url) : null,
          problemsAbout("ga_launch_ads", a),
          googleSaid(a.google_problems),
          exemptionOf("ad", a),
          form(adFields(a.group), a, async (v) => await save("ad")({ launch: id, ad: a.id, ...v })),
          has(a.resource_name) ? null : h("div", { class: "mt-1" }, remove("ad", a.id, `Remove the ${adWord}`)),
        );

      const keywordsOf = (group) => {
        const rows = d.keywords.filter((k) => (group ? k.group === group.id : !has(k.group)));
        return h(
          "div",
          { class: "mb-2" },
          rows.length
            ? table(
                ["Keyword", "Match", "", ""],
                rows.map((k) =>
                  h(
                    "tr",
                    {},
                    h("td", {}, k.negative ? h("span", { class: "text-danger" }, "−", k.text) : k.text, atGoogle(k), googleSaid(k.google_problems), problemsAbout("ga_launch_keywords", k), exemptionOf("keyword", k)),
                    h("td", { class: "small" }, words(k.match_type)),
                    h("td", { class: "small" }, has(k.max_cpc_micros) ? money(k.max_cpc_micros, currency) : ""),
                    h("td", {}, has(k.resource_name) ? null : remove("keyword", k.id, "Remove")),
                  ),
                ),
              )
            : h("p", { class: "small text-muted" }, group ? "No keyword yet." : "No negative of the whole campaign."),
          h(
            "details",
            {},
            h("summary", { class: "small" }, group ? "Add keywords" : "Add negatives of the whole campaign"),
            form(
              [
                { name: "texts", label: "One a line (up to 80 characters and 10 words each)", type: "lines", rows: 4 },
                { name: "match_type", label: "Match type", type: "select", options: C.match_types.map((m) => [m, words(m)]) },
                group ? { name: "negative", label: "Negatives", type: "check" } : null,
              ],
              { match_type: group ? "PHRASE" : "EXACT" },
              async (v) =>
                await save("keywords")({
                  launch: id,
                  ...(group ? { group: group.id } : {}),
                  keywords: v.texts.map((text) => ({ text, match_type: v.match_type, negative: group ? v.negative === true : true })),
                }),
              "Add",
            ),
          ),
        );
      };

      const targetKinds = type === "display" ? C.display_targets : type === "performance_max" ? C.pmax_signals : type === "demand_gen" ? C.demand_gen_targets : [];
      const targetsOf = (group) => {
        const rows = d.targets.filter((t) => t.group === group.id);
        return h(
          "div",
          { class: "mb-2" },
          rows.length
            ? table(
                ["Kind", "What", "", ""],
                rows.map((t) =>
                  h(
                    "tr",
                    {},
                    h("td", { class: "small" }, words(t.kind), t.negative ? h("span", { class: "text-danger" }, " (excluded)") : null),
                    h("td", { class: "small" }, t.name ?? t.url ?? t.google_id ?? "", listOf(t.members).length ? h("div", { class: "text-muted" }, short(t.members, 120)) : null, googleSaid(t.google_problems), problemsAbout("ga_launch_targets", t)),
                    h("td", {}, atGoogle(t)),
                    h("td", {}, has(t.resource_name) ? null : remove("target", t.id, "Remove")),
                  ),
                ),
              )
            : h("p", { class: "small text-muted" }, "No targeting yet."),
          h(
            "details",
            {},
            h("summary", { class: "small" }, type === "performance_max" ? "Add a signal" : "Add targeting"),
            form(
              [
                { name: "kind", label: "Kind", type: "select", options: targetKinds.map((k) => [k, words(k)]) },
                { name: "google_id", label: "Google's id", help: "From a search below: a segment's, a topic's" },
                { name: "url", label: "Placement or search theme", help: "A site, app or YouTube channel; or a Performance Max search theme" },
                { name: "name", label: "Name" },
                { name: "members", label: "Custom segment's members", type: "json", help: '[{"type": "KEYWORD", "value": "sourdough"}]' },
                { name: "negative", label: "Exclude it", type: "check" },
              ],
              { kind: targetKinds[0] },
              async (v) => await save("target")({ launch: id, group: group.id, ...v }),
              "Add",
            ),
          ),
        );
      };

      const groupCard = (g) =>
        h(
          "div",
          { class: "card card-body mb-3" },
          h("h4", { class: "h6" }, g.name, atGoogle(g)),
          problemsAbout("ga_launch_groups", g),
          googleSaid(g.google_problems),
          h(
            "details",
            { class: "mb-2" },
            h("summary", { class: "small" }, `The ${groupWord}'s settings`),
            form(
              [
                { name: "name", label: "Name" },
                type === "search" || type === "display" ? { name: "max_cpc_micros", label: "Its bid (manual bidding)", type: "micros" } : null,
                { name: "notes", label: "Notes", type: "textarea" },
              ],
              g,
              async (v) => await save("group")({ launch: id, group: g.id, ...v }),
            ),
            has(g.resource_name) ? null : h("div", { class: "mt-1" }, remove("group", g.id, `Remove the ${groupWord} and everything in it`)),
          ),
          d.ads.filter((a) => a.group === g.id).map(adCard),
          h(
            "details",
            { class: "mb-2" },
            h("summary", { class: "small" }, type === "performance_max" ? "Its assets" : "A new ad"),
            form(adFields(g.id), {}, async (v) => await save("ad")({ launch: id, group: g.id, ...v }), "Add"),
          ),
          type === "search" ? [h("h5", { class: "h6" }, "Keywords"), keywordsOf(g)] : null,
          targetKinds.length ? [h("h5", { class: "h6" }, type === "performance_max" ? "Signals" : "Targeting"), targetsOf(g)] : null,
        );

      const assetCard = () =>
        h(
          "div",
          { class: "card card-body mb-3" },
          h("h3", { class: "h6" }, "Sitelinks, callouts, snippets and the like"),
          d.assets.length
            ? table(
                ["Kind", "Of", "What", "", ""],
                d.assets.map((a) =>
                  h(
                    "tr",
                    {},
                    h("td", { class: "small" }, words(a.kind)),
                    h("td", { class: "small" }, has(a.group) ? d.groups.find((g) => g.id === a.group)?.name ?? "" : "campaign"),
                    h(
                      "td",
                      { class: "small" },
                      [a.text, a.description1, a.description2, a.header, listOf(a.snippet_values).join(", "), a.final_url].filter(has).join(" · "),
                      has(a.media) ? ` (picture ${d.media.find((m) => m.id === a.media)?.name ?? a.media})` : "",
                      googleSaid(a.google_problems),
                      problemsAbout("ga_launch_assets", a),
                    ),
                    h("td", {}, atGoogle(a)),
                    h("td", {}, has(a.resource_name) ? null : remove("asset", a.id, "Remove")),
                  ),
                ),
              )
            : h("p", { class: "small text-muted" }, "None yet."),
          h(
            "details",
            {},
            h("summary", { class: "small" }, "Add one"),
            form(
              [
                { name: "kind", label: "Kind", type: "select", options: C.asset_kinds.map((k) => [k, words(k)]) },
                { name: "group", label: "Of", type: "select", numbers: true, options: groupOptions },
                { name: "text", label: "Text (a sitelink's link text, a callout, a business name)", type: "counted", limit: lim.asset ? lim.asset.sitelink : 25 },
                { name: "description1", label: "Sitelink description 1", type: "counted", limit: lim.asset ? lim.asset.description : 35 },
                { name: "description2", label: "Sitelink description 2", type: "counted", limit: lim.asset ? lim.asset.description : 35 },
                { name: "final_url", label: "Sitelink's address", help: "Or its brief" },
                briefField,
                { name: "header", label: "Snippet's header", type: "select", options: [["", ""], ...C.snippet_headers.map((x) => [x, x])] },
                { name: "snippet_values", label: "Snippet's values, one a line (3 to 10)", type: "lines" },
                { name: "media", label: "Picture or logo", type: "select", numbers: true, options: [["", "None"], ...pictures, ...logos] },
              ],
              { kind: "sitelink" },
              async (v) => await save("asset")({ launch: id, ...v }),
              "Add",
            ),
          ),
        );

      // Searching Google's audience segments, topics and placements, which the launches service answers.
      const searchResults = h("div", { class: "small" });
      const search =
        targetKinds.length && has(L.account)
          ? h(
              "div",
              { class: "card card-body mb-3" },
              h("h3", { class: "h6" }, "Find Google's segments, topics and placements"),
              form(
                [
                  { name: "kind", label: "Kind", type: "select", options: [["segment", "Audience segment"], ["topic", "Topic"], ["placement", "Placement"]] },
                  { name: "query", label: "Look for" },
                ],
                { kind: "segment" },
                async (v) => {
                  const { search: row } = await post("/targeting", { ...v, account: L.account });
                  searchResults.textContent = "Asking Google…";
                  for (let i = 0; i < 30 && live; i += 1) {
                    await new Promise((r) => setTimeout(r, 1000));
                    const { search: found } = await get(`/targeting/${row.id}`);
                    if (found.status === "wanted") continue;
                    if (found.status === "failed") throw new Error(found.problem || "The search failed");
                    const results = listOf(found.results);
                    searchResults.replaceChildren(
                      h("div", {}, results.length ? "Copy Google's id (or the address) into an ad group's targeting:" : "Nothing found."),
                      ...results.slice(0, 30).map((r) => h("div", { class: "font-monospace" }, `${r.google_id ?? r.id ?? ""}  ${r.name ?? r.url ?? ""}${r.kind ? ` (${words(r.kind)})` : ""}`)),
                    );
                    return;
                  }
                  searchResults.textContent = "Google has not answered yet: is the launches service running?";
                },
                "Search",
              ),
              searchResults,
            )
          : null;

      const reviews = h(
        "div",
        { class: "card card-body mb-3" },
        h("h3", { class: "h6" }, "The client's approvals and comments, and the agency's"),
        d.client && d.client.client_approves ? h("p", { class: "small text-muted" }, `${d.client.name}'s people who may approve approve its launches in the portal.`) : null,
        d.reviews.length
          ? table(
              ["When", "Who", "", "", ""],
              d.reviews.map((r) =>
                h(
                  "tr",
                  {},
                  h("td", { class: "small" }, when(r.at ?? r.done_at)),
                  h("td", { class: "small" }, r.by_email ?? `user ${r.by}`),
                  h("td", {}, r.kind),
                  h("td", {}, r.text ?? ""),
                  h("td", { class: "small" }, r.status === "refused" ? h("span", { class: "text-danger" }, `refused: ${r.problem ?? ""}`) : r.status ?? ""),
                ),
              ),
            )
          : h("p", { class: "small" }, "None yet."),
        form([{ name: "text", label: "A comment for the client", type: "textarea" }], {}, async (v) => (await post(`/launches/${id}/comment`, v), again()), "Comment"),
      );

      return h(
        "div",
        {},
        header,
        h(
          "div",
          { class: "row" },
          h("div", { class: "col-lg-4" }, campaign, search),
          h(
            "div",
            { class: "col-lg-8" },
            h("h3", { class: "h6" }, type === "performance_max" ? "Asset groups" : "Ad groups"),
            d.groups.map(groupCard),
            h(
              "details",
              { class: "mb-3" },
              h("summary", {}, `A new ${groupWord}`),
              form([{ name: "name", label: "Name" }], {}, async (v) => await save("group")({ launch: id, ...v }), "Add"),
            ),
            type === "search" ? [h("h3", { class: "h6" }, "Negatives of the whole campaign"), keywordsOf(null), assetCard()] : null,
            reviews,
          ),
        ),
      );
    }

    // -- search terms --

    let termDays = "30";
    async function termsView() {
      const s = await get("/state");
      if (!has(shownClient) && s.clients.length) shownClient = String(s.clients[0].id);
      if (!has(shownClient)) return h("p", {}, "No client yet.");
      const t = await get(`/search-terms${q({ client: shownClient, days: termDays })}`);
      const latest = new Map();
      for (const r of t.requests) if (!latest.has(r.search_term)) latest.set(r.search_term, r);
      const asked = (term) => {
        const r = latest.get(term.id);
        if (!r) return null;
        return h(
          "div",
          { class: `small ${r.status === "refused" ? "text-danger" : "text-muted"}` },
          `${r.kind === "add_keyword" ? "Add" : "Exclude"} ${r.match_type ?? ""}: ${r.status}`,
          r.problem ? ` (${r.problem})` : "",
        );
      };
      const ask = (term, kind) => {
        const match = selectOf([["EXACT", "exact"], ["PHRASE", "phrase"], ["BROAD", "broad"]], kind === "add_keyword" ? "PHRASE" : "EXACT", null, "form-select form-select-sm d-inline-block w-auto");
        const level = kind === "add_negative" ? selectOf([["ad_group", "of its ad group"], ["campaign", "of its campaign"]], "ad_group", null, "form-select form-select-sm d-inline-block w-auto") : null;
        return h(
          "div",
          { class: "mb-1 text-nowrap" },
          match,
          level,
          action(kind === "add_keyword" ? "Add" : "Exclude", async () => {
            await post(`/search-terms/${kind === "add_keyword" ? "add" : "exclude"}`, { search_term: term.id, match_type: match.value, ...(level ? { level: level.value } : {}) });
            again();
          }, kind === "add_keyword" ? "outline-success" : "outline-danger"),
        );
      };
      return h(
        "div",
        {},
        h(
          "div",
          { class: "mb-3" },
          clientPick(s.clients, null),
          "Over the last ",
          selectOf([["7", "7 days"], ["30", "30 days"], ["90", "90 days"]], termDays, (e) => ((termDays = e.target.value), again())),
          " ",
          action("Refresh", async () => again()),
        ),
        h(
          "p",
          { class: "small text-muted" },
          "What people searched for when the ads showed, added up by words and ad group, most cost first. Add makes it a keyword of its ad group; Exclude, a negative. The launches service makes each at Google within seconds, as you, checked against the client's limits, and logs it. Google leaves out terms too few people searched for.",
        ),
        table(
          ["Search term", "Campaign and ad group", "Matched", "Now", "Cost", "Clicks", "Conversions", "", ""],
          t.terms.map((x) =>
            h(
              "tr",
              {},
              h("td", {}, x.search_term),
              h("td", { class: "small" }, x.campaign_name ?? "", h("div", { class: "text-muted" }, x.ad_group_name ?? "")),
              h("td", { class: "small" }, x.keyword ?? "", has(x.match_type) ? ` (${words(x.match_type)})` : ""),
              h("td", { class: "small" }, x.status === "ADDED" ? "a keyword" : x.status === "EXCLUDED" ? "excluded" : x.status === "ADDED_EXCLUDED" ? "both" : ""),
              h("td", {}, money(x.cost_micros, x.currency)),
              h("td", {}, String(x.clicks)),
              h("td", {}, String(Math.round(x.conversions * 100) / 100)),
              h("td", {}, x.status === "ADDED" || x.status === "ADDED_EXCLUDED" ? null : ask(x, "add_keyword"), x.status === "EXCLUDED" || x.status === "ADDED_EXCLUDED" ? null : ask(x, "add_negative")),
              h("td", {}, asked(x)),
            ),
          ),
        ),
      );
    }

    // -- recommendations --

    async function recommendationsView() {
      const s = await get("/state");
      const r = await get(`/recommendations${q({ client: shownClient })}`);
      const account = (id) => s.accounts.find((a) => a.id === id);
      return h(
        "div",
        {},
        clientPick(s.clients),
        h("p", { class: "small text-muted" }, "Google's recommendations, as the mirror has them: shown here, never applied. A change is a launch's, or an action's."),
        r.auto_applied.length
          ? h(
              "div",
              { class: "alert alert-warning py-2 small" },
              "These accounts let Google apply some recommendations by itself: ",
              r.auto_applied.map((a) => `${a.name ?? a.customer_id} (${listOf(a.types).map(words).join(", ")})`).join("; "),
            )
          : null,
        r.recommendations.length
          ? table(
              ["Recommendation", "Account", "Campaign", "What Google expects"],
              r.recommendations.map((x) =>
                h(
                  "tr",
                  {},
                  h("td", {}, words(x.type)),
                  h("td", { class: "small" }, account(x.account)?.name ?? x.customer_id ?? ""),
                  h("td", { class: "small" }, x.campaign_name ?? ""),
                  h("td", { class: "small" }, short(x.impact, 200)),
                ),
              ),
            )
          : h("p", {}, "No recommendation."),
      );
    }

    // -- alerts and changes --

    let allAlerts = false;
    async function alertsView() {
      const s = await get("/state");
      const a = await get(`/alerts${q({ client: shownClient, all: allAlerts ? "1" : "" })}`);
      const name = (id) => s.clients.find((c) => c.id === id)?.name ?? "";
      return h(
        "div",
        {},
        clientPick(s.clients),
        h(
          "label",
          { class: "form-check mb-2" },
          h("input", { type: "checkbox", class: "form-check-input", checked: allAlerts, onchange: (e) => ((allAlerts = e.target.checked), again()) }),
          " Show ended and dismissed alerts too",
        ),
        a.alerts.length
          ? table(
              ["Raised", "Client", "Kind", "What", ""],
              a.alerts.map((x) =>
                h(
                  "tr",
                  {},
                  h("td", { class: "small" }, when(x.raised_at)),
                  h("td", {}, name(x.client)),
                  h("td", { class: "small" }, words(x.kind)),
                  h("td", {}, x.message ?? "", has(x.resolved_at) ? h("div", { class: "small text-muted" }, `ended ${when(x.resolved_at)}`) : null),
                  h("td", {}, x.dismissed ? "dismissed" : has(x.resolved_at) ? "" : action("Dismiss", async () => (await post(`/alerts/${x.id}/dismiss`), again()))),
                ),
              ),
            )
          : h("p", {}, "Nothing needs attention."),
      );
    }

    let changeObject = "";
    let changeOrigin = "";
    async function changesView() {
      const s = await get("/state");
      const c = await get(`/changes${q({ client: shownClient, object: changeObject, origin: changeOrigin })}`);
      const filter = h("input", { class: "form-control form-control-sm w-auto d-inline-block", value: changeObject, placeholder: "A resource name" });
      const said = (x) => {
        if (x.origin === "outside") return [x.changed_fields, short(x.after, 120)].filter(has).join(": ");
        const answer = x.answer && typeof x.answer === "object" ? x.answer : null;
        if (answer && (answer.error || answer.errors)) return h("span", { class: "text-danger" }, short(answer.error || answer.errors, 160));
        return short(x.after ?? x.request, 120);
      };
      return h(
        "div",
        {},
        clientPick(s.clients),
        h(
          "p",
          { class: "small text-muted" },
          "Every write the module sent to Google, newest first (written before it is sent, and completed with Google's answer), and, marked outside, the changes Google's history shows were made without the module: in the Google Ads web interface, by Google's auto-applied recommendations, or by another tool. Google keeps 30 days of history.",
        ),
        h(
          "div",
          { class: "mb-2" },
          selectOf([["", "All"], ["module", "The module's"], ["outside", "Made outside"]], changeOrigin, (e) => ((changeOrigin = e.target.value), again())),
          " ",
          filter,
          action("Show", async () => ((changeObject = filter.value.trim()), again())),
        ),
        table(
          ["When", "", "Who", "What", "About", "Outcome", "Said"],
          c.changes.map((x) =>
            h(
              "tr",
              { class: x.origin === "outside" ? "table-warning" : "" },
              h("td", { class: "small" }, when(x.changed_at)),
              h("td", {}, x.origin === "outside" ? h("span", { class: "badge bg-warning text-dark", title: x.client_type ?? "" }, "outside") : null),
              h("td", { class: "small" }, x.who ?? "", x.origin === "outside" && has(x.client_type) ? h("div", { class: "text-muted" }, words(x.client_type)) : null),
              h("td", { class: "small" }, words(x.operation), " ", words(x.resource_type)),
              h("td", { class: "small text-break" }, x.object ?? ""),
              h("td", { class: "small" }, x.status ?? ""),
              h("td", { class: "small text-break" }, said(x)),
            ),
          ),
        ),
      );
    }

    // -- the portal --

    async function portalView() {
      const p = await get("/portal");
      const out = h("div", { class: "small" });
      const pick = h(
        "select",
        { class: "form-select form-select-sm w-auto d-inline-block" },
        p.apps.length ? p.apps.map((a) => h("option", { value: a.id }, `${a.name} (${a.subdomain})`)) : h("option", { value: "" }, "No React application yet"),
      );
      const overwrite = h("input", { type: "checkbox", class: "form-check-input" });
      return h(
        "div",
        {},
        h("p", {}, "The client portal is an application whose users are your clients' people. Make a React application for it first (or use the one Meta ads' portal is in), then:"),
        h(
          "ol",
          {},
          h("li", {}, "In its settings, give it these tables, readable through its API: ", p.tables.filter((t) => t !== "ga_launch_reviews").join(", "), ", and ga_launch_reviews to create as well."),
          h("li", {}, "Switch on its content-security source ", h("code", {}, p.csp), ", so the pictures Google keeps for an ad and YouTube's thumbnails can show."),
          h("li", {}, "Write the portal into it here, and build it. Its pages are in src/google-ads; the project is yours from then on, and its builder agent can change it."),
          h("li", {}, "Add each client's people on their client's page: they sign in to the portal and see only their client's rows."),
        ),
        h("div", { class: "mb-2" }, pick, " ", h("label", { class: "form-check form-check-inline ms-2" }, overwrite, " Write over files I changed")),
        action(
          "Write the portal and build it",
          async () => {
            if (!pick.value) throw new Error("Make a React application first");
            out.textContent = "Writing and building…";
            const r = await post("/portal", { app: pick.value, build: true, overwrite: overwrite.checked === true });
            out.replaceChildren(
              h("div", {}, `Wrote ${plural(r.written.length, "file")}`, r.kept.length ? `, and kept ${plural(r.kept.length, "file")} you (or another module) had written: ${r.kept.join(", ")}` : ""),
              r.add_routes
                ? h(
                    "div",
                    { class: "alert alert-info py-2 mt-2" },
                    "The application's src/routes.tsx is another module's or yours, and was kept. To add Google's pages to it, add the first line to its imports and the second to its list of routes:",
                    h("pre", { class: "mb-0" }, r.add_routes.join("\n")),
                  )
                : null,
              r.build ? h("div", {}, `Build: ${r.build.state}`, r.build.error ? h("pre", { class: "text-danger" }, r.build.error) : null) : null,
            );
          },
          "primary",
        ),
        out,
      );
    }

    render();
    return {
      update(next) {
        path = next || "";
        render();
      },
      unmount() {
        live = false;
        element.replaceChildren();
      },
    };
  }

  return { mount };
}

module.exports = { screen };
