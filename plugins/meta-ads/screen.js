// **The Meta ads screen** (TODO-meta-ads MA11.1): what the admin mounts at `#/m/meta-ads/agency`.
//
// `screen` is the whole of it, a function with nothing from outside it, so that `screens.js` can
// serve its text as an ES module (`const made = (screen)(); export const mount = made.mount`): no
// build step, and nothing to bundle. It is plain DOM, styled by the Bootstrap classes the admin's
// page already has, and it writes text with `textContent` only, never as HTML, because names, ad
// copy and Meta's words come from outside.
//
// The URL after the screen's name is the screen's own: `/clients`, `/clients/<id>`, `/media`,
// `/launches`, `/launches/<id>`, `/alerts`, `/changes`, `/portal`. Every read and change is one of
// the module's routes (`screens.js`), through `host.json`; a file goes to the admin's own upload
// route first.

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
  const money = (cents, currency) => (has(cents) ? `${(Number(cents) / 100).toFixed(2)}${currency ? ` ${currency}` : ""}` : "");
  const plural = (n, one, many) => `${n} ${n === 1 ? one : many || `${one}s`}`;
  /** A `datetime-local` value for a time, and back. */
  const localOf = (v) => {
    if (!has(v)) return "";
    const d = new Date(v);
    const pad = (n) => String(n).padStart(2, "0");
    return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
  };
  const isoOfLocal = (v) => (has(v) ? new Date(v).toISOString() : null);

  const OBJECTIVES = ["OUTCOME_SALES", "OUTCOME_LEADS", "OUTCOME_TRAFFIC", "OUTCOME_ENGAGEMENT", "OUTCOME_AWARENESS"];
  const CATEGORIES = ["HOUSING", "EMPLOYMENT", "CREDIT", "ISSUES_ELECTIONS_POLITICS", "FINANCIAL_PRODUCTS_SERVICES"];
  const BID_STRATEGIES = ["", "LOWEST_COST_WITHOUT_CAP", "COST_CAP", "LOWEST_COST_WITH_BID_CAP", "LOWEST_COST_WITH_MIN_ROAS"];
  const CALLS_TO_ACTION = ["SHOP_NOW", "LEARN_MORE", "SIGN_UP", "BOOK_NOW", "CONTACT_US", "GET_OFFER", "ORDER_NOW", "SUBSCRIBE", "DOWNLOAD", "APPLY_NOW"];
  const TABS = [
    ["/clients", "Clients"],
    ["/media", "Media"],
    ["/launches", "Launches"],
    ["/alerts", "Alerts"],
    ["/changes", "Changes at Meta"],
    ["/portal", "Client portal"],
  ];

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

  /**
   * A form of `fields` (`{ name, label, type, options, help }`; type text, textarea, number, cents,
   * check, select, datetime, json, lines, checks), filled from `values`, whose submit calls
   * `save(values)` with what it holds, typed.
   */
  function form(fields, values, save, label = "Save") {
    const inputs = {};
    const said = h("div", { class: "text-danger small mt-1" });
    const rows = fields.map((f) => {
      const v = values ? values[f.name] : undefined;
      let input;
      if (f.type === "textarea" || f.type === "json" || f.type === "lines") {
        const text = f.type === "json" ? (has(v) ? JSON.stringify(v) : "") : f.type === "lines" ? (Array.isArray(v) ? v.join("\n") : "") : v ?? "";
        input = h("textarea", { class: "form-control form-control-sm", rows: f.rows || 2, value: text });
      } else if (f.type === "check") {
        input = h("input", { type: "checkbox", class: "form-check-input", checked: v === true });
      } else if (f.type === "select") {
        input = h(
          "select",
          { class: "form-select form-select-sm" },
          f.options.map(([value, text]) => h("option", { value: String(value), selected: String(value) === String(v ?? "") }, text)),
        );
      } else if (f.type === "checks") {
        const chosen = new Set((Array.isArray(v) ? v : []).map(String));
        input = h(
          "div",
          {},
          f.options.map(([value, text]) =>
            h("label", { class: "form-check form-check-inline small" }, h("input", { type: "checkbox", class: "form-check-input", value: String(value), checked: chosen.has(String(value)) }), " ", text),
          ),
        );
      } else {
        const type = f.type === "number" || f.type === "cents" ? "number" : f.type === "datetime" ? "datetime-local" : "text";
        const shown = f.type === "datetime" ? localOf(v) : f.type === "cents" && has(v) ? (Number(v) / 100).toFixed(2) : v ?? "";
        input = h("input", { type, class: "form-control form-control-sm", value: String(shown), step: f.type === "cents" ? "0.01" : undefined });
      }
      inputs[f.name] = [f, input];
      return h(
        "div",
        { class: f.type === "check" ? "form-check mb-2" : "mb-2" },
        f.type === "check" ? [input, " ", h("label", { class: "form-check-label" }, f.label)] : [h("label", { class: "form-label small mb-0" }, f.label), input],
        f.help ? h("div", { class: "form-text" }, f.help) : null,
      );
    });
    const read = () => {
      const out = {};
      for (const [name, [f, input]] of Object.entries(inputs)) {
        if (f.readonly) continue;
        if (f.type === "check") out[name] = input.checked;
        else if (f.type === "checks") out[name] = [...input.querySelectorAll("input:checked")].map((i) => (f.numbers ? Number(i.value) : i.value));
        else if (f.type === "number") out[name] = has(input.value) ? Number(input.value) : null;
        else if (f.type === "cents") out[name] = has(input.value) ? Math.round(Number(input.value) * 100) : null;
        else if (f.type === "datetime") out[name] = isoOfLocal(input.value);
        else if (f.type === "lines") out[name] = input.value.split("\n").map((l) => l.trim()).filter(Boolean);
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

  const problemsOf = (problems) =>
    Array.isArray(problems) && problems.length
      ? h(
          "ul",
          { class: "small mb-2" },
          problems.map((p) => h("li", { class: p.severity === "error" ? "text-danger" : "text-warning" }, `${p.severity || ""}: ${p.message || JSON.stringify(p)}`)),
        )
      : null;

  const metaSaid = (v) => (has(v) ? h("div", { class: "small text-danger" }, "Meta: ", typeof v === "string" ? v : JSON.stringify(v)) : null);

  // ---- the screen --------------------------------------------------------------------------------

  function mount(element, host) {
    let path = host.path || "";
    let live = true;
    const body = h("div");
    const nav = h("ul", { class: "nav nav-tabs mb-3" });
    element.replaceChildren(h("h1", { class: "h4" }, "Meta ads"), nav, body);

    const get = (p) => host.json(p);
    const post = (p, data) => host.json(p, { method: "POST", body: JSON.stringify(data ?? {}) });
    const go = (p) => host.navigate(p);
    const link = (p, text) => h("a", { href: host.href(p) }, text);

    async function render() {
      const [, tab, id] = /^(\/[a-z]+)?(?:\/(\d+))?/.exec(path) || [];
      const at = tab || "/clients";
      nav.replaceChildren(
        ...TABS.map(([p, text]) => h("li", { class: "nav-item" }, h("a", { class: `nav-link${p === at ? " active" : ""}`, href: host.href(p) }, text))),
      );
      body.replaceChildren(h("div", { class: "text-muted small" }, "Loading…"));
      try {
        const view =
          at === "/clients" ? (id ? await clientView(Number(id)) : await clientsView())
          : at === "/media" ? await mediaView()
          : at === "/launches" ? (id ? await launchView(Number(id)) : await launchesView())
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

    // -- clients --

    async function clientsView() {
      const s = await get("/state");
      const name = (id) => s.clients.find((c) => c.id === id)?.name ?? "";
      const clientChoice = (row, kind) =>
        h(
          "select",
          {
            class: "form-select form-select-sm",
            onchange: async (e) => {
              await post("/assign", { kind, id: row.id, client: has(e.target.value) ? Number(e.target.value) : null });
              again();
            },
          },
          h("option", { value: "" }, "No client"),
          s.clients.map((c) => h("option", { value: String(c.id), selected: c.id === row.client }, c.name)),
        );
      const loose = [...s.accounts.map((a) => ["account", a, "Ad account"]), ...s.assets.map((a) => ["asset", a, a.kind])].filter(([, r]) => !has(r.client));
      return h(
        "div",
        {},
        h("h2", { class: "h5" }, "Clients"),
        table(
          ["Client", "Currency", "Monthly limit", "Daily budget limit", "Approves in the portal", "Ad accounts", "People"],
          s.clients.map((c) =>
            h(
              "tr",
              {},
              h("td", {}, link(`/clients/${c.id}`, c.name)),
              h("td", {}, c.currency ?? ""),
              h("td", {}, money(c.monthly_spend_limit, c.currency)),
              h("td", {}, money(c.daily_budget_limit, c.currency)),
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
              { name: "currency", label: "Currency", help: "The limits' currency, like EUR" },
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
          ? table(
              ["Kind", "Name", "Meta id", "Give it to"],
              loose.map(([kind, r, label]) => h("tr", {}, h("td", {}, label), h("td", {}, r.name ?? ""), h("td", {}, r.meta_id ?? ""), h("td", {}, clientChoice(r, kind)))),
            )
          : h("p", { class: "text-muted small" }, "Everything the connections reach has a client."),
        h("h2", { class: "h5" }, "Connections"),
        h("p", { class: "small text-muted" }, "Add a connection, with its token, in Data → Tables → ma_connections: the token is kept secret, and never shown here."),
        table(
          ["Connection", "Kind", "Token ends", "Checked", "Problem", ""],
          s.connections.map((c) =>
            h(
              "tr",
              {},
              h("td", {}, c.name ?? ""),
              h("td", {}, c.kind ?? ""),
              h("td", {}, when(c.expires_at)),
              h("td", {}, when(c.checked_at)),
              h("td", { class: "text-danger small" }, c.problem ?? ""),
              h("td", {}, c.discover ? "looking again…" : action("Look again", async () => (await post(`/connections/${c.id}/look-again`), again()))),
            ),
          ),
        ),
        h("p", { class: "small text-muted" }, `Of ${plural(s.accounts.length, "ad account")} and ${plural(s.assets.length, "page, Instagram account or dataset", "pages, Instagram accounts and datasets")} in all.`),
      );
    }

    async function clientView(id) {
      const s = await get("/state");
      const c = s.clients.find((x) => x.id === id);
      if (!c) return h("p", {}, "There is no such client.");
      const people = s.people.filter((p) => p.client === id);
      const owned = [...s.accounts.filter((a) => a.client === id).map((a) => ["account", a, "Ad account"]), ...s.assets.filter((a) => a.client === id).map((a) => ["asset", a, a.kind])];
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
                { name: "monthly_spend_limit", label: "Monthly spend limit", type: "cents", help: "The most all its ads may spend in a calendar month" },
                { name: "daily_budget_limit", label: "Daily budget limit", type: "cents", help: "The largest daily budget of one campaign or ad set" },
                { name: "target_cost_per_result", label: "Target cost per result", type: "cents" },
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
              "Each reads this client's results, ads, launches and alerts in the portal, and nothing of another client's. With May approve, they approve its launches there, when the client approves in the portal.",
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
            h("h3", { class: "h6 mt-3" }, "Its ad accounts, pages, Instagram accounts and datasets"),
            owned.length
              ? table(
                  ["Kind", "Name", "Meta id", "Problem", ""],
                  owned.map(([kind, r, label]) =>
                    h(
                      "tr",
                      {},
                      h("td", {}, label),
                      h("td", {}, r.name ?? ""),
                      h("td", {}, r.meta_id ?? ""),
                      h("td", { class: "small text-danger" }, r.problem ?? r.disable_reason ?? ""),
                      h("td", {}, action("Take away", async () => (await post("/assign", { kind, id: r.id, client: null }), again()))),
                    ),
                  ),
                )
              : h("p", { class: "small" }, "None: give it some on the Clients tab."),
          ),
        ),
      );
    }

    // -- media --

    let mediaClient = "";
    async function mediaView() {
      const s = await get("/state");
      const m = await get(`/media${mediaClient ? `?client=${mediaClient}` : ""}`);
      const clientOptions = [["", "Every client"], ...s.clients.map((c) => [String(c.id), c.name])];
      const choose = h(
        "select",
        { class: "form-select form-select-sm w-auto d-inline-block", onchange: (e) => ((mediaClient = e.target.value), again()) },
        clientOptions.map(([v, t]) => h("option", { value: v, selected: v === mediaClient }, t)),
      );
      const file = h("input", { type: "file", class: "form-control form-control-sm", accept: "image/jpeg,image/png,image/gif,image/webp,video/mp4,video/quicktime", multiple: true });
      const forClient = h("select", { class: "form-select form-select-sm" }, s.clients.map((c) => h("option", { value: String(c.id), selected: String(c.id) === mediaClient }, c.name)));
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
            await post("/media", { client: Number(forClient.value), name: f.name, file: path });
          }
          again();
        },
        "primary",
      );
      const shown = (x) =>
        x.kind === "image"
          ? h("img", { src: `/download/${encodeURIComponent(m.store)}/${String(x.file).split("/").map(encodeURIComponent).join("/")}`, style: "max-width:96px;max-height:96px", alt: "" })
          : has(x.thumbnail)
            ? h("img", { src: `/download/${encodeURIComponent(m.store)}/${String(x.thumbnail).split("/").map(encodeURIComponent).join("/")}`, style: "max-width:96px;max-height:96px", alt: "" })
            : "film";
      return h(
        "div",
        {},
        h("div", { class: "mb-3" }, "Show ", choose),
        h(
          "div",
          { class: "card card-body mb-3" },
          h("div", { class: "row g-2 align-items-end" }, h("div", { class: "col-md-5" }, file), h("div", { class: "col-md-4" }, forClient), h("div", { class: "col-md-3" }, upload)),
          h("div", { class: "form-text" }, "The media service checks each file against Meta's specifications within a minute, and uploads it to an ad account when a launch uses it."),
        ),
        table(
          ["", "Name", "Kind", "Size", "Shape", "Checks", "At ad accounts", ""],
          m.media.map((x) =>
            h(
              "tr",
              {},
              h("td", {}, shown(x)),
              h("td", {}, x.name ?? ""),
              h("td", {}, x.kind ?? ""),
              h("td", {}, has(x.width) ? `${x.width}×${x.height}${has(x.length) ? `, ${x.length}s` : ""}` : ""),
              h("td", {}, x.ratio ?? ""),
              h("td", { class: "small" }, has(x.problem) ? h("span", { class: "text-danger" }, x.problem) : has(x.checked_at) ? (Array.isArray(x.fits) ? x.fits.join(", ") : "checked") : "not checked yet"),
              h("td", { class: "small" }, x.uploads.map((u) => h("div", {}, `account ${u.account}: ${u.status}${u.problem ? ` (${u.problem})` : ""}`))),
              h("td", {}, action("Remove", async () => (await post(`/media/${x.id}/remove`), again()))),
            ),
          ),
        ),
      );
    }

    // -- launches --

    let launchClient = "";
    async function launchesView() {
      const s = await get("/state");
      const l = await get(`/launches${launchClient ? `?client=${launchClient}` : ""}`);
      const name = (id) => s.clients.find((c) => c.id === id)?.name ?? "";
      const choose = h(
        "select",
        { class: "form-select form-select-sm w-auto d-inline-block", onchange: (e) => ((launchClient = e.target.value), again()) },
        [["", "Every client"], ...s.clients.map((c) => [String(c.id), c.name])].map(([v, t]) => h("option", { value: v, selected: v === launchClient }, t)),
      );
      return h(
        "div",
        {},
        h("div", { class: "mb-3" }, "Show ", choose),
        table(
          ["Launch", "Client", "Status", "Problems", "Approved", "Turned on"],
          l.launches.map((x) =>
            h(
              "tr",
              {},
              h("td", {}, link(`/launches/${x.id}`, x.name)),
              h("td", {}, name(x.client)),
              h("td", {}, x.status, has(x.held_because) ? h("div", { class: "small text-muted" }, x.held_because) : null),
              h("td", { class: "small" }, Array.isArray(x.problems) ? `${x.problems.filter((p) => p.severity === "error").length} errors, ${x.problems.filter((p) => p.severity !== "error").length} warnings` : ""),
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
              { name: "name", label: "Name", help: "The campaign's name at Meta" },
              { name: "objective", label: "Objective", type: "select", options: OBJECTIVES.map((o) => [o, o]) },
            ],
            { client: has(launchClient) ? Number(launchClient) : s.clients[0]?.id },
            async (v) => {
              const { launch } = await post("/launch/launch", v);
              go(`/launches/${launch.id}`);
            },
            "Add",
          ),
        ),
      );
    }

    async function launchView(id) {
      const d = await get(`/launches/${id}`);
      const L = d.launch;
      const assetsOf = (kind) => [["", "None"], ...d.assets.filter((a) => a.kind === kind).map((a) => [a.id, a.name ?? a.meta_id])];
      const save = (part) => async (v) => (await post(`/launch/${part}`, v), again());
      const turnAt = h("input", { type: "datetime-local", class: "form-control form-control-sm d-inline-block w-auto" });

      const header = h(
        "div",
        { class: "mb-3" },
        h("p", {}, link("/launches", "← Launches")),
        h("h2", { class: "h5" }, L.name, " ", h("span", { class: "badge bg-secondary" }, L.status)),
        has(L.held_because) ? h("div", { class: "alert alert-warning py-1" }, "Held: ", L.held_because) : null,
        problemsOf(L.problems),
        metaSaid(L.meta_problems),
        has(L.check_result) ? h("div", { class: "small" }, `Meta's check (${when(L.checked_at)}): `, L.check_result) : null,
        has(L.publish_result) ? h("div", { class: "small" }, "Publishing: ", L.publish_result) : null,
        has(L.refused) ? h("div", { class: "small text-danger" }, "Refused ads: ", L.refused) : null,
        has(L.approved_at) ? h("div", { class: "small" }, `Approved ${when(L.approved_at)} by ${L.approved_by_email ?? ""}`) : null,
        has(L.turned_on_at) ? h("div", { class: "small" }, `Turned on ${when(L.turned_on_at)} by ${L.turn_on_by_email ?? ""}`) : has(L.turn_on_at) ? h("div", { class: "small" }, `Turns on at ${when(L.turn_on_at)}`) : null,
        h(
          "div",
          { class: "mt-2" },
          L.check_requested ? h("span", { class: "me-2 small" }, "Checking with Meta…") : action("Check with Meta", async () => (await post(`/launches/${id}/check`), again())),
          ["draft", "failed", "published", "live"].includes(L.status) ? action("Approve", async () => (await post(`/launches/${id}/approve`), again()), "success") : null,
          L.status === "published" ? h("span", {}, turnAt, action("Turn on", async () => (await post(`/launches/${id}/turn-on`, { at: isoOfLocal(turnAt.value) }), again()), "warning")) : null,
          action("Refresh", async () => again()),
        ),
        h("div", { class: "form-text" }, "Approving makes it at Meta, paused, as you. Turning on (empty: now) is a step of its own. A change after approving sends it back to draft."),
      );

      const campaign = h(
        "div",
        { class: "card card-body mb-3" },
        h("h3", { class: "h6" }, "Campaign"),
        form(
          [
            { name: "name", label: "Name" },
            { name: "account", label: "Ad account", type: "select", numbers: true, options: d.accounts.map((a) => [a.id, `${a.name ?? ""} (${a.meta_id}, ${a.currency ?? ""})`]) },
            { name: "objective", label: "Objective", type: "select", options: OBJECTIVES.map((o) => [o, o]) },
            { name: "special_ad_categories", label: "Special ad categories", type: "checks", options: CATEGORIES.map((c) => [c, c]) },
            { name: "budget_level", label: "Budget on", type: "select", options: [["adset", "each ad set"], ["campaign", "the campaign (Advantage+ campaign budget)"]] },
            { name: "daily_budget", label: "Daily budget (the campaign's)", type: "cents" },
            { name: "lifetime_budget", label: "Lifetime budget (the campaign's)", type: "cents" },
            { name: "bid_strategy", label: "Bid strategy", type: "select", options: BID_STRATEGIES.map((b) => [b, b || "Meta's default"]) },
            { name: "start_time", label: "Starts", type: "datetime" },
            { name: "end_time", label: "Ends", type: "datetime" },
            { name: "notes", label: "Notes", type: "textarea" },
          ],
          L,
          async (v) => (await post("/launch/launch", { launch: id, ...v }), again()),
        ),
      );

      const adsetForm = (s) =>
        h(
          "div",
          { class: "card card-body mb-2" },
          h("h4", { class: "h6" }, s.name, has(s.meta_id) ? h("span", { class: "small text-muted" }, ` at Meta: ${s.meta_id}`) : null),
          has(s.audience_low) ? h("div", { class: "small" }, `Meta's estimate: ${s.audience_low.toLocaleString()}–${s.audience_high.toLocaleString()} people`) : null,
          metaSaid(s.meta_problems),
          form(
            [
              { name: "name", label: "Name" },
              { name: "locations", label: "Locations", type: "json", help: 'Meta\'s geo_locations: {"countries":["DK"]}, or results of a location search' },
              { name: "age_min", label: "Age from", type: "number" },
              { name: "age_max", label: "Age to", type: "number" },
              { name: "genders", label: "Genders", type: "json", help: "[1] men, [2] women; empty for all" },
              { name: "interests", label: "Interests", type: "json", help: 'A list of {"id","name"}, from an interest search' },
              { name: "advantage_audience", label: "Advantage+ audience", type: "check" },
              { name: "placements", label: "Placements", type: "json", help: 'Empty for Advantage+ placements, else some of ["feed","stories","reels","right_column","search"]' },
              { name: "optimization_goal", label: "Optimisation goal" },
              { name: "dataset", label: "Dataset", type: "select", numbers: true, options: assetsOf("dataset") },
              { name: "conversion_event", label: "Conversion event", help: "PURCHASE, LEAD, …, for a sales or leads campaign" },
              { name: "daily_budget", label: "Daily budget", type: "cents" },
              { name: "lifetime_budget", label: "Lifetime budget", type: "cents" },
              { name: "bid_strategy", label: "Bid strategy", type: "select", options: BID_STRATEGIES.map((b) => [b, b || "Meta's default"]) },
              { name: "bid_amount", label: "Bid", type: "cents" },
            ],
            s,
            async (v) => await save("adset")({ launch: id, adset: s.id, ...v }),
          ),
          h("div", { class: "mt-1" }, action("Remove the ad set and its ads", async () => (await post("/launch/remove", { launch: id, adset: s.id }), again()))),
        );

      // Meta's previews are frames of www.facebook.com, which the admin's own page does not frame:
      // each is a link to open beside it.
      const previewLinks = (previews) => {
        if (!Array.isArray(previews) || !previews.length) return null;
        return h(
          "div",
          { class: "small" },
          "Previews: ",
          previews.map((p) => {
            if (has(p.problem)) return h("span", { class: "text-danger me-2" }, `${p.placement}: ${p.problem}`);
            const src = (/src="([^"]+)"/.exec(String(p.body ?? ""))?.[1] ?? "").replace(/&amp;/g, "&");
            return /^https:\/\/www\.facebook\.com\//.test(src) ? h("a", { href: src, target: "_blank", rel: "noopener noreferrer", class: "me-2" }, p.placement) : null;
          }),
        );
      };

      const adForm = (a) =>
        h(
          "div",
          { class: "card card-body mb-2" },
          h("h4", { class: "h6" }, a.name, has(a.meta_id) ? h("span", { class: "small text-muted" }, ` at Meta: ${a.meta_id}`) : null),
          has(a.landing_url) ? h("div", { class: "small" }, "Lands on ", a.landing_url) : null,
          has(a.review_status) ? h("div", { class: "small" }, "Meta's review: ", a.review_status) : null,
          has(a.refused_because) ? h("div", { class: "small text-danger" }, "Refused: ", a.refused_because) : null,
          metaSaid(a.meta_problems),
          previewLinks(a.previews),
          form(
            [
              { name: "name", label: "Name" },
              { name: "adset", label: "Ad set", type: "select", numbers: true, options: d.adsets.map((s) => [s.id, s.name]) },
              { name: "media", label: "Pictures, or one film", type: "checks", numbers: true, options: d.media.map((m) => [m.id, `${m.name} (${m.kind}${m.ratio ? `, ${m.ratio}` : ""})`]) },
              { name: "primary_texts", label: "Primary texts, one a line (up to 5)", type: "lines", rows: 3 },
              { name: "headlines", label: "Headlines, one a line (up to 5)", type: "lines" },
              { name: "descriptions", label: "Descriptions, one a line (up to 5)", type: "lines" },
              { name: "call_to_action", label: "Call to action", type: "select", options: CALLS_TO_ACTION.map((c) => [c, c]) },
              { name: "page", label: "Facebook page", type: "select", numbers: true, options: assetsOf("page") },
              { name: "instagram", label: "Instagram account", type: "select", numbers: true, options: assetsOf("instagram") },
              d.briefs.length
                ? { name: "brief", label: "Brief (its landing page)", type: "select", options: [["", "None"], ...d.briefs.map((b) => [String(b.id), `${b.title ?? b.id} (${b.status ?? ""})`])] }
                : { name: "brief", label: "Brief id (its landing page)" },
            ],
            a,
            async (v) => await save("ad")({ launch: id, ad: a.id, ...v }),
          ),
          h("div", { class: "mt-1" }, action("Remove the ad", async () => (await post("/launch/remove", { launch: id, ad: a.id }), again()))),
        );

      const searchResults = h("div", { class: "small" });
      const search = h(
        "div",
        { class: "card card-body mb-3" },
        h("h3", { class: "h6" }, "Find Meta's interests and locations"),
        form(
          [
            { name: "kind", label: "Kind", type: "select", options: [["interest", "Interest"], ["location", "Location"]] },
            { name: "q", label: "Look for" },
          ],
          { kind: "interest" },
          async (v) => {
            const { search: row } = await post("/targeting", { ...v, account: L.account });
            searchResults.textContent = "Asking Meta…";
            for (let i = 0; i < 30 && live; i += 1) {
              await new Promise((r) => setTimeout(r, 1000));
              const { search: found } = await get(`/targeting/${row.id}`);
              if (found.status === "wanted") continue;
              if (found.status === "failed") throw new Error(found.problem || "The search failed");
              searchResults.replaceChildren(
                h("div", {}, "Copy what you want into an ad set's interests or locations:"),
                ...(found.results || []).map((r) => h("pre", { class: "mb-1" }, JSON.stringify(v.kind === "interest" ? { id: r.id, name: r.name } : r.geo ?? r))),
              );
              return;
            }
            searchResults.textContent = "Meta has not answered yet: is the launches service running?";
          },
          "Search",
        ),
        searchResults,
      );

      const reviews = h(
        "div",
        { class: "card card-body mb-3" },
        h("h3", { class: "h6" }, "The client's approvals and comments, and the agency's"),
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
            h("h3", { class: "h6" }, "Ad sets"),
            d.adsets.map(adsetForm),
            h("details", { class: "mb-3" }, h("summary", {}, "A new ad set"), form([{ name: "name", label: "Name" }], {}, async (v) => await save("adset")({ launch: id, ...v }), "Add")),
            h("h3", { class: "h6" }, "Ads"),
            d.ads.map(adForm),
            d.adsets.length
              ? h(
                  "details",
                  { class: "mb-3" },
                  h("summary", {}, "A new ad"),
                  form(
                    [
                      { name: "name", label: "Name" },
                      { name: "adset", label: "Ad set", type: "select", numbers: true, options: d.adsets.map((s) => [s.id, s.name]) },
                    ],
                    { adset: d.adsets[0].id },
                    async (v) => await save("ad")({ launch: id, ...v }),
                    "Add",
                  ),
                )
              : null,
            reviews,
          ),
        ),
      );
    }

    // -- alerts and changes --

    let allAlerts = false;
    async function alertsView() {
      const s = await get("/state");
      const a = await get(`/alerts${allAlerts ? "?all=1" : ""}`);
      const name = (id) => s.clients.find((c) => c.id === id)?.name ?? "";
      return h(
        "div",
        {},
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
                  h("td", { class: "small" }, x.kind ?? ""),
                  h("td", {}, x.message ?? "", has(x.resolved_at) ? h("div", { class: "small text-muted" }, `ended ${when(x.resolved_at)}`) : null),
                  h("td", {}, x.dismissed ? "dismissed" : has(x.resolved_at) ? "" : action("Dismiss", async () => (await post(`/alerts/${x.id}/dismiss`), again()))),
                ),
              ),
            )
          : h("p", {}, "Nothing needs attention."),
      );
    }

    let changeObject = "";
    async function changesView() {
      const c = await get(`/changes${changeObject ? `?object=${encodeURIComponent(changeObject)}` : ""}`);
      const filter = h("input", { class: "form-control form-control-sm w-auto d-inline-block", value: changeObject, placeholder: "An object, like a Meta id" });
      return h(
        "div",
        {},
        h("p", { class: "small text-muted" }, "Every write the module sent to Meta, newest first: written before it is sent, and completed with Meta's answer."),
        h("div", { class: "mb-2" }, filter, action("Show", async () => ((changeObject = filter.value.trim()), again()))),
        table(
          ["Sent", "Who", "What", "Object", "Status", "Meta id", "Meta said"],
          c.changes.map((x) =>
            h(
              "tr",
              {},
              h("td", { class: "small" }, when(x.sent_at)),
              h("td", { class: "small" }, x.who ?? ""),
              h("td", { class: "small" }, `${x.method ?? ""} ${x.path ?? ""}`),
              h("td", { class: "small" }, x.object ?? ""),
              h("td", {}, x.status ?? ""),
              h("td", { class: "small" }, x.meta_id ?? ""),
              h("td", { class: "small text-danger" }, x.error ? x.error.message ?? JSON.stringify(x.error) : ""),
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
      return h(
        "div",
        {},
        h("p", {}, "The client portal is an application whose users are your clients' people. Make a React application for it first, then:"),
        h(
          "ol",
          {},
          h("li", {}, "In its settings, give it these tables, readable through its API: ", p.tables.join(", "), ", and ma_launch_reviews to create as well."),
          h("li", {}, "Switch on its content-security source ", h("code", {}, p.csp), ", so Meta's previews of an ad can show."),
          h("li", {}, "Write the portal into it here, and build it. Its project is yours from then on, and its builder agent can change it."),
          h("li", {}, "Add each client's people on their client's page: they sign in to the portal and see only their client's rows."),
        ),
        h("div", { class: "mb-2" }, pick, " ", h("label", { class: "form-check form-check-inline ms-2" }, h("input", { type: "checkbox", class: "form-check-input", id: "ma-overwrite" }), " Write over files I changed")),
        action(
          "Write the portal and build it",
          async () => {
            if (!pick.value) throw new Error("Make a React application first");
            out.textContent = "Writing and building…";
            const r = await post("/portal", { app: pick.value, build: true, overwrite: document.getElementById("ma-overwrite")?.checked === true });
            out.replaceChildren(
              h("div", {}, `Wrote ${plural(r.written.length, "file")}`, r.kept.length ? `, and kept ${plural(r.kept.length, "file")} you had changed: ${r.kept.join(", ")}` : ""),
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
