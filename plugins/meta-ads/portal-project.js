// **The client portal's starting project** (TODO-meta-ads MA11.3): React pages written into an
// application an admin made, which the module then builds (`apps: build`, §15.1j).
//
// The portal is an ordinary React application of the instance, scaffolded by the server with
// sign-in and a typed client of the tables it is given (`src/feldspar/hooks.ts`, rewritten on every
// build). Its users are the clients' people (`ma_client_users`); each reads only their client's
// rows, because the tables' read rules say so (MA11.2), not because the pages filter. The pages
// here are where it starts: spend and results by week and month (`ma_periods`), the ads running
// with their text and Meta's preview (`ma_ads`, `ma_creatives`), the launches waiting for the
// client with Approve and Comment (`ma_launches`, `ma_launch_ads`, `ma_launch_reviews`), and the
// landing pages (`ma_landing_pages`). From then on the project is the agency's, and its builder
// agent changes it.
//
// Writing again does not write over a file the agency changed: what the module last wrote is kept
// as a fingerprint per file (`WRITTEN`), and a file that is neither that nor the new text is kept,
// and named, unless the admin asks to write over it.
//
// The pages read rows as `Record<string, unknown>` rather than the generated row types, so they
// build whatever the client generator names a column's type; the hooks they call are the ones the
// scaffold generates for the tables named in `PORTAL_TABLES`, which the application must be given.

"use strict";

const crypto = require("node:crypto");

/** The tables the portal reads, which its application must be given; it creates in the last. */
const PORTAL_TABLES = ["ma_clients", "ma_client_users", "ma_periods", "ma_ads", "ma_creatives", "ma_launches", "ma_launch_ads", "ma_landing_pages", "ma_launch_reviews"];

/** The content-security suggestion the portal's previews need (`index.js`'s `csp`). */
const CSP_KEY = "meta-ads:previews";

/** Where the fingerprints of what the module wrote are kept, in the project. */
const WRITTEN = "src/portal/written-by-meta-ads.json";

const fingerprint = (text) => crypto.createHash("sha256").update(text).digest("hex");

const DATA_TS = `// What the portal's pages share (written by the Meta ads module; yours to change).
//
// Rows are read as plain records: the generated client's row types follow the tables' columns,
// and these pages only need a few of them.

export type Row = Record<string, unknown>;

export const rowsOf = (data: unknown): Row[] => (Array.isArray(data) ? (data as Row[]) : []);

export const str = (row: Row | undefined, key: string): string => {
  const v = row ? row[key] : undefined;
  return v === null || v === undefined ? "" : String(v);
};

export const num = (row: Row | undefined, key: string): number | null => {
  const v = row ? row[key] : undefined;
  if (v === null || v === undefined || v === "") return null;
  const n = Number(v);
  return Number.isFinite(n) ? n : null;
};

/** An amount in the currency's major unit, as Meta's spend is. */
export const amount = (v: number | null, currency: string): string =>
  v === null ? "" : v.toLocaleString(undefined, { minimumFractionDigits: 2, maximumFractionDigits: 2 }) + (currency ? " " + currency : "");

/** A budget, which is in cents. */
export const cents = (v: number | null, currency: string): string => (v === null ? "" : amount(v / 100, currency));

export const day = (v: string): string => (v ? new Date(v).toLocaleDateString() : "");

/** Meta's preview of an ad: the address of its frame, which is always on www.facebook.com. */
export function previewSrc(body: unknown): string | null {
  const m = /src="([^"]+)"/.exec(String(body ?? ""));
  const src = m ? m[1].replace(/&amp;/g, "&") : "";
  return src.startsWith("https://www.facebook.com/") ? src : null;
}

export function Loading({ error, loading }: { error: Error | undefined; loading: boolean }) {
  if (error) return <p className="sc-error">{error.message}</p>;
  if (loading) return <p>Loading…</p>;
  return null;
}
`;

const RESULTS_TSX = `// Spend and results by week and month (written by the Meta ads module; yours to change).
//
// One row per period and currency, from the client's ma_periods: spend, and the conversions and
// revenue the client's own sites counted from the ads (Visits) beside Meta's own count. The two
// differ: Visits counts visitors who agreed to be counted, Meta counts within its attribution
// windows, including people who only saw an ad.

import { useState } from "react";
import { useMaPeriods } from "../feldspar/hooks";
import { Loading, amount, day, num, rowsOf, str } from "./data";

export default function Results() {
  const periods = useMaPeriods();
  const [period, setPeriod] = useState("week");
  const [level, setLevel] = useState("client");
  const rows = rowsOf(periods.data)
    .filter((r) => str(r, "period") === period && str(r, "level") === level)
    .sort((a, b) => str(b, "starts").localeCompare(str(a, "starts")));
  return (
    <section>
      <h1>Results</h1>
      <p>
        <select value={period} onChange={(e) => setPeriod(e.target.value)}>
          <option value="week">By week</option>
          <option value="month">By month</option>
        </select>{" "}
        <select value={level} onChange={(e) => setLevel(e.target.value)}>
          <option value="client">All campaigns</option>
          <option value="campaign">By campaign</option>
          <option value="ad">By ad</option>
        </select>
      </p>
      <Loading error={periods.error} loading={periods.loading && !periods.data} />
      <table>
        <thead>
          <tr>
            <th>From</th>
            {level === "client" ? null : <th>{level === "campaign" ? "Campaign" : "Ad"}</th>}
            <th>Spend</th>
            <th>Clicks</th>
            <th>Visits</th>
            <th>Conversions</th>
            <th>Revenue</th>
            <th>Cost per conversion</th>
            <th>Return on ad spend</th>
            <th>Meta's conversions</th>
            <th>Meta's cost per conversion</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((r) => {
            const c = str(r, "currency");
            const roas = num(r, "roas");
            return (
              <tr key={str(r, "id")}>
                <td>{day(str(r, "starts"))}</td>
                {level === "client" ? null : <td>{str(r, "name")}</td>}
                <td>{amount(num(r, "spend"), c)}</td>
                <td>{num(r, "link_clicks") ?? ""}</td>
                <td>{num(r, "visits") ?? ""}</td>
                <td>{num(r, "conversions") ?? ""}</td>
                <td>{amount(num(r, "revenue"), c)}</td>
                <td>{amount(num(r, "cost_per_conversion"), c)}</td>
                <td>{roas === null ? "" : roas.toFixed(2)}</td>
                <td>{num(r, "meta_conversions") ?? ""}</td>
                <td>{amount(num(r, "meta_cost_per_conversion"), c)}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </section>
  );
}
`;

const ADS_TSX = `// The ads that run (written by the Meta ads module; yours to change): each with its text, Meta's
// review, and a link to Meta's preview.

import { useMaAds, useMaCreatives } from "../feldspar/hooks";
import { Loading, rowsOf, str } from "./data";

const RUNNING = new Set(["ACTIVE", "IN_PROCESS", "WITH_ISSUES", "PENDING_REVIEW", "DISAPPROVED", "PREAPPROVED", "PENDING_BILLING_INFO"]);

export default function Ads() {
  const ads = useMaAds();
  const creatives = useMaCreatives();
  const creativeOf = new Map(rowsOf(creatives.data).map((c) => [str(c, "id"), c]));
  const running = rowsOf(ads.data).filter((a) => RUNNING.has(str(a, "effective_status")) && a["at_meta"] !== false);
  return (
    <section>
      <h1>Running ads</h1>
      <Loading error={ads.error} loading={ads.loading && !ads.data} />
      {running.length === 0 && !ads.loading ? <p>No ad is running.</p> : null}
      {running.map((a) => {
        const c = creativeOf.get(str(a, "creative"));
        const refused = str(a, "refused_because");
        const preview = str(a, "preview_link");
        return (
          <article className="card" key={str(a, "id")}>
            <h2>{str(a, "name")}</h2>
            <p>
              <strong>{str(c, "headline")}</strong>
            </p>
            <p>{str(c, "body")}</p>
            <p>
              {str(a, "effective_status").replace(/_/g, " ").toLowerCase()}
              {refused ? <span className="sc-error"> — refused: {refused}</span> : null}
            </p>
            {preview.startsWith("https://") ? (
              <a href={preview} target="_blank" rel="noopener noreferrer">
                See it as Meta shows it
              </a>
            ) : null}
          </article>
        );
      })}
    </section>
  );
}
`;

const LAUNCHES_TSX = `// The agency's launches for the client (written by the Meta ads module; yours to change): each
// with its ads and Meta's previews, the client's comments, and Approve for the client's people who
// may approve, when the client approves in the portal.
//
// Approving adds a row to ma_launch_reviews naming the version shown; the agency's launches service
// approves the launch if it is still that version and the person still may. The table's rule lets
// a person add a comment, and an approval only with "may approve".

import { useState } from "react";
import { useCreateMaLaunchReviews, useMaClientUsers, useMaClients, useMaLaunchAds, useMaLaunchReviews, useMaLaunches } from "../feldspar/hooks";
import { useUser } from "../auth";
import { Loading, cents, day, previewSrc, rowsOf, str, type Row } from "./data";

/** The launches a client looks at: not yet at Meta, or running. */
const SHOWN = new Set(["draft", "approved", "publishing", "published", "live"]);

function hasErrors(launch: Row): boolean {
  const problems = launch["problems"];
  return Array.isArray(problems) && problems.some((p) => p && (p as Row)["severity"] === "error");
}

export default function Launches() {
  const { user } = useUser();
  const launches = useMaLaunches();
  const ads = useMaLaunchAds();
  const reviews = useMaLaunchReviews();
  const clients = useMaClients();
  const memberships = useMaClientUsers();
  const create = useCreateMaLaunchReviews();
  const [texts, setTexts] = useState<Record<string, string>>({});

  const clientOf = new Map(rowsOf(clients.data).map((c) => [str(c, "id"), c]));
  const mayApprove = (client: string) => rowsOf(memberships.data).some((m) => str(m, "client") === client && m["may_approve"] === true);

  const review = (launch: Row, kind: "approve" | "comment") =>
    create.run({
      launch: launch["id"],
      kind,
      text: kind === "comment" ? texts[str(launch, "id")] || "" : null,
      version: str(launch, "version"),
      by: user ? user.id : null,
      at: new Date().toISOString(),
      // The generated insert type follows the table's columns; the values are the columns'.
    } as never).then(() => setTexts({ ...texts, [str(launch, "id")]: "" }));

  const shown = rowsOf(launches.data)
    .filter((l) => SHOWN.has(str(l, "status")))
    .sort((a, b) => Number(b["id"]) - Number(a["id"]));
  return (
    <section>
      <h1>Launches</h1>
      <Loading error={launches.error} loading={launches.loading && !launches.data} />
      {create.error ? <p className="sc-error">{create.error.message}</p> : null}
      {shown.map((l) => {
        const id = str(l, "id");
        const client = clientOf.get(str(l, "client"));
        const currency = str(client, "currency");
        const waiting = str(l, "status") === "draft" && !hasErrors(l) && !str(l, "held_because") && client !== undefined && client["client_approves"] === true;
        const own = rowsOf(ads.data).filter((a) => str(a, "launch") === id);
        const said = rowsOf(reviews.data).filter((r) => str(r, "launch") === id);
        return (
          <article className="card" key={id}>
            <h2>
              {str(l, "name")} <small>({str(l, "status")})</small>
            </h2>
            <p>
              {day(str(l, "start_time"))}
              {str(l, "end_time") ? " – " + day(str(l, "end_time")) : ""}
              {l["daily_budget"] !== null && l["daily_budget"] !== undefined ? ", " + cents(Number(l["daily_budget"]), currency) + " a day" : ""}
              {l["lifetime_budget"] !== null && l["lifetime_budget"] !== undefined ? ", " + cents(Number(l["lifetime_budget"]), currency) + " in all" : ""}
            </p>
            {own.map((a) => {
              const previews = Array.isArray(a["previews"]) ? (a["previews"] as Row[]) : [];
              const lines = (key: string) => (Array.isArray(a[key]) ? (a[key] as unknown[]).map(String) : []);
              return (
                <div key={str(a, "id")}>
                  <h3>{str(a, "name")}</h3>
                  {lines("headlines").map((t, i) => (
                    <p key={"h" + i}>
                      <strong>{t}</strong>
                    </p>
                  ))}
                  {lines("primary_texts").map((t, i) => (
                    <p key={"p" + i}>{t}</p>
                  ))}
                  {str(a, "landing_url") ? <p>Sends people to {str(a, "landing_url")}</p> : null}
                  <div className="ma-previews">
                    {previews.slice(0, 3).map((p, i) => {
                      const src = previewSrc(p["body"]);
                      return src ? <iframe key={i} title={str(p, "placement")} src={src} width={320} height={480} loading="lazy" sandbox="allow-scripts allow-same-origin allow-popups" /> : null;
                    })}
                  </div>
                </div>
              );
            })}
            {said.length ? (
              <ul>
                {said.map((r) => (
                  <li key={str(r, "id")}>
                    {str(r, "by_email") || "you"}: {str(r, "kind") === "approve" ? "approved" : str(r, "text")}
                    {str(r, "status") === "refused" ? <span className="sc-error"> (not taken: {str(r, "problem")})</span> : null}
                  </li>
                ))}
              </ul>
            ) : null}
            <textarea value={texts[id] || ""} onChange={(e) => setTexts({ ...texts, [id]: e.target.value })} placeholder="A comment for the agency" />
            <p>
              <button disabled={create.pending || !(texts[id] || "").trim()} onClick={() => void review(l, "comment")}>
                Comment
              </button>{" "}
              {waiting && mayApprove(str(l, "client")) ? (
                <button disabled={create.pending} onClick={() => void review(l, "approve")}>
                  Approve
                </button>
              ) : null}
            </p>
            {waiting && !mayApprove(str(l, "client")) ? <p>Waiting for the approval of someone at your company who may approve.</p> : null}
          </article>
        );
      })}
    </section>
  );
}
`;

const LANDING_TSX = `// The landing pages the ads send people to (written by the Meta ads module; yours to change).

import { useMaLandingPages } from "../feldspar/hooks";
import { Loading, day, rowsOf, str } from "./data";

export default function LandingPages() {
  const pages = useMaLandingPages();
  const rows = rowsOf(pages.data).sort((a, b) => str(a, "address").localeCompare(str(b, "address")));
  return (
    <section>
      <h1>Landing pages</h1>
      <Loading error={pages.error} loading={pages.loading && !pages.data} />
      <table>
        <thead>
          <tr>
            <th>Ad</th>
            <th>Page</th>
            <th>Brief</th>
            <th>Status</th>
            <th>Until</th>
            <th />
          </tr>
        </thead>
        <tbody>
          {rows.map((r) => (
            <tr key={str(r, "id")}>
              <td>{str(r, "ad_name")}</td>
              <td>{str(r, "address")}</td>
              <td>{str(r, "brief_title")}</td>
              <td>{str(r, "brief_status")}</td>
              <td>{day(str(r, "ends_on"))}</td>
              <td className="sc-error">{str(r, "problem")}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}
`;

/** The portal's routes, in place of the scaffold's list of one page per table. The sign-in routes are
 * the scaffold's own. */
const ROUTES_TSX = `// The client portal's routes (written by the Meta ads module; yours to change).
import type { ReactNode } from "react";
import Login from "./Login";
import SetPassword from "./SetPassword";
import Security from "./Security";
import Results from "./portal/Results";
import Ads from "./portal/Ads";
import Launches from "./portal/Launches";
import LandingPages from "./portal/LandingPages";
import "./portal/portal.css";

export type AppRoute = {
  /** The path within the app. */
  path: string;
  /** Shown in the nav; \`null\` hides the route from it. */
  label: (() => string) | null;
  element: ReactNode;
  /** Reachable without signing in. Absent means: sign-in required. */
  public?: boolean;
};

export const routes: AppRoute[] = [
  { path: "/", label: () => "Results", element: <Results /> },
  { path: "/ads", label: () => "Running ads", element: <Ads /> },
  { path: "/launches", label: () => "Launches", element: <Launches /> },
  { path: "/landing-pages", label: () => "Landing pages", element: <LandingPages /> },
  { path: "/login", label: null, element: <Login />, public: true },
  { path: "/set-password", label: null, element: <SetPassword />, public: true },
  { path: "/security", label: null, element: <Security /> },
];
`;

const PORTAL_CSS = `/* The client portal's own styles (written by the Meta ads module; yours to change). */
.ma-previews {
  display: flex;
  flex-wrap: wrap;
  gap: 12px;
}
.ma-previews iframe {
  border: 1px solid #ddd;
  border-radius: 6px;
}
section textarea {
  width: 100%;
  max-width: 40rem;
  min-height: 3rem;
}
`;

/** The files the module writes, by their path in the project. */
const PORTAL_FILES = {
  "src/routes.tsx": ROUTES_TSX,
  "src/portal/data.tsx": DATA_TS,
  "src/portal/Results.tsx": RESULTS_TSX,
  "src/portal/Ads.tsx": ADS_TSX,
  "src/portal/Launches.tsx": LAUNCHES_TSX,
  "src/portal/LandingPages.tsx": LANDING_TSX,
  "src/portal/portal.css": PORTAL_CSS,
};

/** Whether an application is a React one, which the portal is written for. */
const isReact = (app) => {
  const f = app && app.framework;
  return (typeof f === "string" ? f : f && f.name) === "react";
};

/** What the Portal tab shows: the React applications, the tables the portal needs and the
 * content-security source to switch on. */
async function status(apps) {
  const all = await apps.list();
  return {
    apps: (all || []).filter(isReact).map((a) => ({ id: a.id, name: a.name, subdomain: a.subdomain })),
    tables: PORTAL_TABLES,
    csp: CSP_KEY,
    files: Object.keys(PORTAL_FILES),
  };
}

/**
 * Write the portal into the application `body.app`, keeping a file the agency changed since the
 * module last wrote it unless `body.overwrite`, and build it when `body.build`. Answers what was
 * written and kept, and the build as it stood after up to a minute.
 */
async function write(apps, body) {
  const app = await apps.get(body.app);
  if (!app) throw new Error(`There is no application ${JSON.stringify(body.app ?? null)}`);
  if (!isReact(app)) throw new Error(`${app.name} is not a React application: the portal is written for React`);
  let before = {};
  try {
    before = JSON.parse((await apps.read(app.id, WRITTEN)) || "{}");
  } catch (_) {
    before = {};
  }
  const written = [];
  const kept = [];
  const after = { ...before };
  for (const [path, text] of Object.entries(PORTAL_FILES)) {
    const now = await apps.read(app.id, path);
    const theirs = now !== null && now !== undefined && now !== text && fingerprint(now) !== before[path];
    // The scaffold's own routes are replaced the first time; after that, a change is the agency's.
    const scaffolds = path === "src/routes.tsx" && before[path] === undefined;
    if (theirs && !scaffolds && body.overwrite !== true) {
      kept.push(path);
      continue;
    }
    if (now !== text) await apps.write(app.id, path, text);
    after[path] = fingerprint(text);
    written.push(path);
  }
  await apps.write(app.id, WRITTEN, `${JSON.stringify(after, null, 2)}\n`);
  let build = null;
  if (body.build === true) {
    await apps.build(app.id);
    build = await apps.waitBuild(app.id, { timeout_ms: 60000 });
  }
  return { app: { id: app.id, name: app.name }, written, kept, build };
}

module.exports = { PORTAL_TABLES, PORTAL_FILES, CSP_KEY, WRITTEN, status, write };
