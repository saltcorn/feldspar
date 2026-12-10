// **The client portal's starting project** (TODO-google-ads GA16.3), as Meta ads' MA11.3: React
// pages written into an application an admin made, which the module then builds (`apps: build`,
// §15.1j).
//
// The portal is an ordinary React application of the instance, scaffolded by the server with
// sign-in and a typed client of the tables it is given (`src/feldspar/hooks.ts`, rewritten on every
// build). Its users are the clients' people (`ga_client_users`); each reads only their client's
// rows, because the tables' read rules say so (GA16.2), not because the pages filter. The pages here
// are where it starts: spend and results by week and month (`ga_periods`), the ads running (Search
// ads as their text, Display ads and Performance Max asset groups as their parts, with Google's
// pictures and YouTube's thumbnails), the launches waiting for the client with Approve and Comment
// (`ga_launches` and its parts, `ga_launch_reviews`), and the landing pages (`ga_landing_pages`).
// From then on the project is the agency's, and its builder agent changes it.
//
// **Beside Meta ads' portal.** The scaffold lists every page in one file, `src/routes.tsx`, which
// Meta ads' portal replaces with its own. So this module's pages are all in `src/google-ads/`, with
// their own list (`src/google-ads/routes.tsx`, paths under `/google-ads`), and `src/routes.tsx` is
// written only while it is the scaffold's or this module's: an application whose routes another
// module (or the agency) wrote keeps them, and the answer says the two lines that add Google's
// pages to them. Nothing of Meta ads' is read or written.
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
const PORTAL_TABLES = [
  "ga_clients", "ga_client_users", "ga_periods", "ga_campaigns", "ga_ads", "ga_asset_groups", "ga_asset_links", "ga_assets", "ga_launches", "ga_launch_groups",
  "ga_launch_ads", "ga_launch_keywords", "ga_media", "ga_videos", "ga_landing_pages", "ga_launch_reviews",
];

/** The content-security suggestion the portal's pictures need (`index.js`'s `csp`): an application
 * stores it as `<package name>:<name>`, so it changes with the package's name (a test checks). */
const CSP_KEY = "@saltcorn/feldspar-google-ads:pictures";

/** Where the fingerprints of what the module wrote are kept, in the project. */
const WRITTEN = "src/google-ads/written-by-google-ads.json";
/** The application's own list of routes, and what this module adds to one another module wrote. */
const APP_ROUTES = "src/routes.tsx";
const ADD_ROUTES = ['import { googleAdsRoutes } from "./google-ads/routes";', "...googleAdsRoutes,"];

const fingerprint = (text) => crypto.createHash("sha256").update(text).digest("hex");

const DATA_TSX = `// What the Google ads portal's pages share (written by the Google ads module; yours to change).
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

/** A JSON column's list, whether the client gave it parsed or as text. */
export function listOf(v: unknown): unknown[] {
  if (Array.isArray(v)) return v;
  if (typeof v === "string" && v.trim().startsWith("[")) {
    try {
      const parsed: unknown = JSON.parse(v);
      return Array.isArray(parsed) ? parsed : [];
    } catch {
      return [];
    }
  }
  return [];
}

/** The texts of a headlines or descriptions column: plain texts, or { text } with where it is pinned. */
export const textsOf = (v: unknown): string[] =>
  listOf(v)
    .map((t) => (t && typeof t === "object" ? String((t as Row)["text"] ?? "") : String(t ?? "")))
    .filter((t) => t !== "");

/** An amount in the currency's unit, as the results are. */
export const amount = (v: number | null, currency: string): string =>
  v === null ? "" : v.toLocaleString(undefined, { minimumFractionDigits: 2, maximumFractionDigits: 2 }) + (currency ? " " + currency : "");

/** Google's money, which is in micros (millionths of the unit). */
export const micros = (v: number | null, currency: string): string => (v === null ? "" : amount(v / 1e6, currency));

export const day = (v: string): string => (v ? new Date(v).toLocaleDateString() : "");

/** A picture Google keeps for an ad: only its own host is shown, whatever a row says. */
export const googlePicture = (url: string): string | null => (url.startsWith("https://tpc.googlesyndication.com/") ? url : null);

/** A YouTube video's thumbnail, by its id. */
export const youtubeThumbnail = (id: string): string | null => (/^[A-Za-z0-9_-]{11}$/.test(id) ? "https://i.ytimg.com/vi/" + id + "/hqdefault.jpg" : null);

export function Loading({ error, loading }: { error: Error | undefined; loading: boolean }) {
  if (error) return <p className="sc-error">{error.message}</p>;
  if (loading) return <p>Loading…</p>;
  return null;
}
`;

const RESULTS_TSX = `// Spend and results by week and month (written by the Google ads module; yours to change).
//
// One row per period and currency, from the client's ga_periods: spend, and the conversions and
// revenue the client's own sites counted from the ads (Visits) beside Google's own count. The two
// differ: Visits counts visitors who agreed to be counted, on the day they came; Google counts
// within its conversion windows, on the day of the click.

import { useState } from "react";
import { useGaPeriods } from "../feldspar/hooks";
import { Loading, amount, day, num, rowsOf, str } from "./data";

export default function Results() {
  const periods = useGaPeriods();
  const [period, setPeriod] = useState("week");
  const [level, setLevel] = useState("client");
  const rows = rowsOf(periods.data)
    .filter((r) => str(r, "period") === period && str(r, "level") === level)
    .sort((a, b) => str(b, "starts").localeCompare(str(a, "starts")));
  return (
    <section>
      <h1>Google ads: results</h1>
      <p>
        <select value={period} onChange={(e) => setPeriod(e.target.value)}>
          <option value="week">By week</option>
          <option value="month">By month</option>
        </select>{" "}
        <select value={level} onChange={(e) => setLevel(e.target.value)}>
          <option value="client">All campaigns</option>
          <option value="campaign">By campaign</option>
          <option value="group">By ad group</option>
          <option value="ad">By ad</option>
        </select>
      </p>
      <Loading error={periods.error} loading={periods.loading && !periods.data} />
      <table>
        <thead>
          <tr>
            <th>From</th>
            {level === "client" ? null : <th>{level === "campaign" ? "Campaign" : level === "group" ? "Ad group" : "Ad"}</th>}
            <th>Spend</th>
            <th>Clicks</th>
            <th>Visits</th>
            <th>Conversions</th>
            <th>Revenue</th>
            <th>Cost per conversion</th>
            <th>Return on ad spend</th>
            <th>Google's conversions</th>
            <th>Google's cost per conversion</th>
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
                <td>{num(r, "clicks") ?? ""}</td>
                <td>{num(r, "visits") ?? ""}</td>
                <td>{num(r, "conversions") ?? ""}</td>
                <td>{amount(num(r, "revenue"), c)}</td>
                <td>{amount(num(r, "cost_per_conversion"), c)}</td>
                <td>{roas === null ? "" : roas.toFixed(2)}</td>
                <td>{num(r, "platform_conversions") ?? ""}</td>
                <td>{amount(num(r, "platform_cost_per_conversion"), c)}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </section>
  );
}
`;

const ADS_TSX = `// The ads that run (written by the Google ads module; yours to change). A Search ad is its text, as
// Google combines it: its headlines, descriptions and path. A Display ad, and a Performance Max
// asset group, is its parts, from which Google makes ads of every shape: the texts, the pictures
// and logos Google keeps, and the YouTube videos. Google's review is beside each.

import { useGaAds, useGaAssetGroups, useGaAssetLinks, useGaAssets, useGaCampaigns } from "../feldspar/hooks";
import { Loading, googlePicture, listOf, rowsOf, str, textsOf, youtubeThumbnail, type Row } from "./data";

const PICTURES = new Set(["MARKETING_IMAGE", "SQUARE_MARKETING_IMAGE", "PORTRAIT_MARKETING_IMAGE", "TALL_PORTRAIT_MARKETING_IMAGE", "LOGO", "LANDSCAPE_LOGO", "BUSINESS_LOGO", "AD_IMAGE"]);

const running = (r: Row) => str(r, "status") === "ENABLED" && r["at_google"] !== false;

function Parts({ links, assets }: { links: Row[]; assets: Map<string, Row> }) {
  const pictures: string[] = [];
  const videos: string[] = [];
  for (const l of links) {
    const a = assets.get(str(l, "asset"));
    if (!a || str(l, "status") === "REMOVED") continue;
    const pic = PICTURES.has(str(l, "field_type")) ? googlePicture(str(a, "image_url")) : null;
    if (pic) pictures.push(pic);
    const thumb = youtubeThumbnail(str(a, "youtube_video_id"));
    if (thumb) videos.push(thumb);
  }
  if (!pictures.length && !videos.length) return null;
  return (
    <div className="ga-parts">
      {pictures.map((src, i) => (
        <img key={"p" + i} src={src} alt="" loading="lazy" />
      ))}
      {videos.map((src, i) => (
        <img key={"v" + i} src={src} alt="A YouTube video" loading="lazy" className="ga-video" />
      ))}
    </div>
  );
}

function Review({ row }: { row: Row }) {
  const refused = str(row, "refused_because");
  const approval = str(row, "approval_status");
  return (
    <p>
      {approval ? approval.replace(/_/g, " ").toLowerCase() : "not reviewed yet"}
      {refused ? <span className="sc-error"> — {refused}</span> : null}
    </p>
  );
}

export default function Ads() {
  const ads = useGaAds();
  const groups = useGaAssetGroups();
  const links = useGaAssetLinks();
  const assets = useGaAssets();
  const campaigns = useGaCampaigns();
  const assetOf = new Map(rowsOf(assets.data).map((a) => [str(a, "id"), a]));
  const campaignOf = new Map(rowsOf(campaigns.data).map((c) => [str(c, "id"), c]));
  const live = (r: Row) => {
    const c = campaignOf.get(str(r, "campaign"));
    return running(r) && (!c || running(c));
  };
  const shownAds = rowsOf(ads.data).filter(live);
  const shownGroups = rowsOf(groups.data).filter(live);
  const linksOf = (key: string, id: string) => rowsOf(links.data).filter((l) => str(l, key) === id);
  return (
    <section>
      <h1>Google ads: running ads</h1>
      <Loading error={ads.error} loading={ads.loading && !ads.data} />
      {shownAds.length === 0 && shownGroups.length === 0 && !ads.loading ? <p>No ad is running.</p> : null}
      {shownAds.map((a) => {
        const isSearch = str(a, "type") === "RESPONSIVE_SEARCH_AD";
        const url = String(listOf(a["final_urls"])[0] ?? "");
        const path = [str(a, "path1"), str(a, "path2")].filter(Boolean).join("/");
        return (
          <article className="card" key={str(a, "id")}>
            <h2>{str(campaignOf.get(str(a, "campaign")), "name")}</h2>
            {isSearch ? (
              <div className="ga-search-ad">
                <p className="ga-url">
                  {url.replace(/^https?:\\/\\//, "").replace(/\\/.*$/, "")}
                  {path ? "/" + path : ""}
                </p>
                <p className="ga-headline">{textsOf(a["headlines"]).slice(0, 3).join(" | ")}</p>
                <p>{textsOf(a["descriptions"]).slice(0, 2).join(" ")}</p>
                <details>
                  <summary>Every headline and description Google may combine</summary>
                  <ul>
                    {textsOf(a["headlines"]).map((t, i) => (
                      <li key={"h" + i}>{t}</li>
                    ))}
                    {textsOf(a["descriptions"]).map((t, i) => (
                      <li key={"d" + i}>{t}</li>
                    ))}
                  </ul>
                </details>
              </div>
            ) : (
              <div>
                <p className="ga-headline">{str(a, "long_headline") || textsOf(a["headlines"])[0] || ""}</p>
                <p>{textsOf(a["headlines"]).join(" · ")}</p>
                <p>{textsOf(a["descriptions"]).join(" ")}</p>
                <p>{str(a, "business_name")}</p>
                <Parts links={linksOf("ad", str(a, "id"))} assets={assetOf} />
              </div>
            )}
            <Review row={a} />
          </article>
        );
      })}
      {shownGroups.map((g) => (
        <article className="card" key={"g" + str(g, "id")}>
          <h2>
            {str(campaignOf.get(str(g, "campaign")), "name")}: {str(g, "name")}
          </h2>
          <p>Google makes ads for Search, YouTube, Display, Discover, Gmail and Maps from these parts.</p>
          <ul>
            {linksOf("asset_group", str(g, "id"))
              .map((l) => [str(l, "field_type"), str(assetOf.get(str(l, "asset")), "text")])
              .filter(([, text]) => text)
              .map(([field, text], i) => (
                <li key={i}>
                  <small>{field.replace(/_/g, " ").toLowerCase()}:</small> {text}
                </li>
              ))}
          </ul>
          <Parts links={linksOf("asset_group", str(g, "id"))} assets={assetOf} />
        </article>
      ))}
    </section>
  );
}
`;

const LAUNCHES_TSX = `// The agency's launches for the client (written by the Google ads module; yours to change): each
// with its ad groups, ads and keywords, the client's comments, and Approve for the client's people
// who may approve, when the client approves in the portal.
//
// Approving adds a row to ga_launch_reviews naming the version shown; the agency's launches service
// approves the launch if it is still that version and the person still may. The table's rule lets
// a person add a comment, and an approval only with "may approve". Turning a launch on stays the
// agency's.

import { useState } from "react";
import {
  useCreateGaLaunchReviews,
  useGaClientUsers,
  useGaClients,
  useGaLaunchAds,
  useGaLaunchGroups,
  useGaLaunchKeywords,
  useGaLaunchReviews,
  useGaLaunches,
  useGaMedia,
  useGaVideos,
} from "../feldspar/hooks";
import { useUser } from "../auth";
import { Loading, day, listOf, micros, rowsOf, str, textsOf, type Row } from "./data";

/** The launches a client looks at: not yet at Google, or running. */
const SHOWN = new Set(["draft", "approved", "publishing", "published", "live"]);
const TYPES: Record<string, string> = { search: "Search", display: "Display", performance_max: "Performance Max", demand_gen: "Demand Gen" };

function hasErrors(launch: Row): boolean {
  return listOf(launch["problems"]).some((p) => p !== null && typeof p === "object" && (p as Row)["severity"] === "error");
}

export default function Launches() {
  const { user } = useUser();
  const launches = useGaLaunches();
  const groups = useGaLaunchGroups();
  const ads = useGaLaunchAds();
  const keywords = useGaLaunchKeywords();
  const reviews = useGaLaunchReviews();
  const clients = useGaClients();
  const memberships = useGaClientUsers();
  const media = useGaMedia();
  const videos = useGaVideos();
  const create = useCreateGaLaunchReviews();
  const [texts, setTexts] = useState<Record<string, string>>({});

  const clientOf = new Map(rowsOf(clients.data).map((c) => [str(c, "id"), c]));
  const nameOf = new Map([...rowsOf(media.data), ...rowsOf(videos.data).map((v) => ({ ...v, id: "v" + str(v, "id") }))].map((m) => [str(m, "id"), str(m, "name")]));
  const mayApprove = (client: string) => rowsOf(memberships.data).some((m) => str(m, "client") === client && m["may_approve"] === true);

  const review = (launch: Row, kind: "approve" | "comment") =>
    create.run({
      launch: launch["id"],
      kind,
      text: kind === "comment" ? texts[str(launch, "id")] || "" : null,
      version: str(launch, "version"),
      // The users table's ids are numbers; the signed-in user's is given as text.
      by: user ? Number(user.id) : null,
      at: new Date().toISOString(),
      // The generated insert type follows the table's columns; the values are the columns'.
    } as never).then(() => setTexts({ ...texts, [str(launch, "id")]: "" }));

  const shown = rowsOf(launches.data)
    .filter((l) => SHOWN.has(str(l, "status")))
    .sort((a, b) => Number(b["id"]) - Number(a["id"]));
  return (
    <section>
      <h1>Google ads: launches</h1>
      <Loading error={launches.error} loading={launches.loading && !launches.data} />
      {create.error ? <p className="sc-error">{create.error.message}</p> : null}
      {shown.map((l) => {
        const id = str(l, "id");
        const client = clientOf.get(str(l, "client"));
        const currency = str(client, "currency");
        const waiting = str(l, "status") === "draft" && !hasErrors(l) && !str(l, "held_because") && client !== undefined && client["client_approves"] === true;
        const own = (rows: unknown) => rowsOf(rows).filter((r) => str(r, "launch") === id);
        const said = own(reviews.data);
        return (
          <article className="card" key={id}>
            <h2>
              {str(l, "name")} <small>({TYPES[str(l, "type")] || str(l, "type")}, {str(l, "status")})</small>
            </h2>
            <p>
              {str(l, "start_date") ? day(str(l, "start_date")) : "From when it is turned on"}
              {str(l, "end_date") ? " – " + day(str(l, "end_date")) : ""}
              {l["daily_budget_micros"] !== null && l["daily_budget_micros"] !== undefined ? ", " + micros(Number(l["daily_budget_micros"]), currency) + " a day on average" : ""}
            </p>
            {own(groups.data).map((g) => {
              const gid = str(g, "id");
              const words = own(keywords.data).filter((k) => str(k, "group") === gid && k["negative"] !== true);
              return (
                <div key={gid}>
                  <h3>{str(g, "name")}</h3>
                  {own(ads.data)
                    .filter((a) => str(a, "group") === gid)
                    .map((a) => {
                      const pictures = [...listOf(a["pictures"]), ...listOf(a["logos"])].map((m) => nameOf.get(String(m))).filter(Boolean);
                      const films = listOf(a["videos"]).map((v) => nameOf.get("v" + String(v))).filter(Boolean);
                      return (
                        <div className="ga-launch-ad" key={str(a, "id")}>
                          {textsOf(a["headlines"]).map((t, i) => (
                            <p key={"h" + i}>
                              <strong>{t}</strong>
                            </p>
                          ))}
                          {[str(a, "long_headline"), ...textsOf(a["long_headlines"])].filter(Boolean).map((t, i) => (
                            <p key={"l" + i}>
                              <em>{t}</em>
                            </p>
                          ))}
                          {textsOf(a["descriptions"]).map((t, i) => (
                            <p key={"d" + i}>{t}</p>
                          ))}
                          {pictures.length ? <p>Pictures: {pictures.join(", ")}</p> : null}
                          {films.length ? <p>Videos: {films.join(", ")}</p> : null}
                          {str(a, "final_url") ? <p>Sends people to {str(a, "final_url")}</p> : null}
                        </div>
                      );
                    })}
                  {words.length ? <p>Keywords: {words.map((k) => str(k, "text")).join(", ")}</p> : null}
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

const LANDING_TSX = `// The landing pages the ads send people to (written by the Google ads module; yours to change).

import { useGaLandingPages } from "../feldspar/hooks";
import { Loading, day, rowsOf, str } from "./data";

export default function LandingPages() {
  const pages = useGaLandingPages();
  const rows = rowsOf(pages.data).sort((a, b) => str(a, "address").localeCompare(str(b, "address")));
  return (
    <section>
      <h1>Google ads: landing pages</h1>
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
              <td>{str(r, "name")}</td>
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

/** The module's own routes, which an application's list of routes includes. */
const GA_ROUTES_TSX = `// The Google ads portal's pages (written by the Google ads module; yours to change). The
// application's src/routes.tsx lists them with \`...googleAdsRoutes\`.
import type { ReactNode } from "react";
import Results from "./Results";
import Ads from "./Ads";
import Launches from "./Launches";
import LandingPages from "./LandingPages";
import "./google-ads.css";

export const googleAdsRoutes: { path: string; label: (() => string) | null; element: ReactNode }[] = [
  { path: "/google-ads", label: () => "Google results", element: <Results /> },
  { path: "/google-ads/ads", label: () => "Google ads", element: <Ads /> },
  { path: "/google-ads/launches", label: () => "Google launches", element: <Launches /> },
  { path: "/google-ads/landing-pages", label: () => "Google landing pages", element: <LandingPages /> },
];
`;

/** The application's routes, in place of the scaffold's list of one page per table, while no other
 * module's are there. The sign-in routes are the scaffold's own. */
const ROUTES_TSX = `// The client portal's routes (written by the Google ads module; yours to change).
import type { ReactNode } from "react";
import { Navigate } from "react-router-dom";
import Login from "./Login";
import SetPassword from "./SetPassword";
import Security from "./Security";
${ADD_ROUTES[0]}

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
  { path: "/", label: null, element: <Navigate to="/google-ads" replace /> },
  ${ADD_ROUTES[1]}
  { path: "/login", label: null, element: <Login />, public: true },
  { path: "/set-password", label: null, element: <SetPassword />, public: true },
  { path: "/security", label: null, element: <Security /> },
];
`;

const PORTAL_CSS = `/* The Google ads portal's own styles (written by the Google ads module; yours to change). */
.ga-parts {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
}
.ga-parts img {
  max-width: 200px;
  max-height: 160px;
  border: 1px solid #ddd;
  border-radius: 4px;
}
.ga-search-ad .ga-url {
  color: #202124;
  font-size: 0.85rem;
  margin-bottom: 0;
}
.ga-headline {
  color: #1a0dab;
  font-size: 1.1rem;
  margin-bottom: 0.2rem;
}
.ga-launch-ad {
  border-left: 3px solid #ddd;
  padding-left: 8px;
  margin-bottom: 8px;
}
section textarea {
  width: 100%;
  max-width: 40rem;
  min-height: 3rem;
}
`;

/** The files the module writes in its own folder, by their path in the project. */
const PORTAL_FILES = {
  "src/google-ads/data.tsx": DATA_TSX,
  "src/google-ads/Results.tsx": RESULTS_TSX,
  "src/google-ads/Ads.tsx": ADS_TSX,
  "src/google-ads/Launches.tsx": LAUNCHES_TSX,
  "src/google-ads/LandingPages.tsx": LANDING_TSX,
  "src/google-ads/routes.tsx": GA_ROUTES_TSX,
  "src/google-ads/google-ads.css": PORTAL_CSS,
};

/** Whether an application is a React one, which the portal is written for. */
const isReact = (app) => {
  const f = app && app.framework;
  return (typeof f === "string" ? f : f && f.name) === "react";
};

/** Whether an application's routes are another module's (Meta ads' portal says so on its first line). */
const anotherModules = (text) => /\(written by the (?!Google ads module)[^)]*module/.test(String(text || ""));

/** What the Portal tab shows: the React applications, the tables the portal needs and the
 * content-security source to switch on. */
async function status(apps) {
  const all = await apps.list();
  return {
    apps: (all || []).filter(isReact).map((a) => ({ id: a.id, name: a.name, subdomain: a.subdomain })),
    tables: PORTAL_TABLES,
    csp: CSP_KEY,
    files: [...Object.keys(PORTAL_FILES), APP_ROUTES],
    add_routes: ADD_ROUTES,
  };
}

/**
 * Write the portal into the application `body.app`, keeping a file the agency changed since the
 * module last wrote it unless `body.overwrite`, and build it when `body.build`. The application's
 * routes are written while they are the scaffold's or this module's; another module's never, even
 * with `overwrite`. Answers what was written and kept, whether the routes need Google's pages added
 * by hand (`add_routes`), and the build as it stood after up to a minute.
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
  const put = async (path, text, mayWrite) => {
    const now = await apps.read(app.id, path);
    const theirs = now !== null && now !== undefined && now !== text && fingerprint(now) !== before[path];
    if (!mayWrite(now, theirs)) {
      kept.push(path);
      return;
    }
    if (now !== text) await apps.write(app.id, path, text);
    after[path] = fingerprint(text);
    written.push(path);
  };
  for (const [path, text] of Object.entries(PORTAL_FILES)) await put(path, text, (_now, theirs) => !theirs || body.overwrite === true);
  // The application's routes: the scaffold's are replaced the first time; this module's are kept
  // up to date; another module's, or the agency's own, have Google's pages added by hand.
  let addRoutes = null;
  await put(APP_ROUTES, ROUTES_TSX, (now, theirs) => {
    if (now !== null && now !== undefined && now.includes("googleAdsRoutes")) return !theirs || body.overwrite === true;
    if (anotherModules(now)) return false;
    if (before[APP_ROUTES] === undefined) return true;
    return !theirs || body.overwrite === true;
  });
  if (kept.includes(APP_ROUTES)) {
    const now = await apps.read(app.id, APP_ROUTES);
    if (!String(now || "").includes("googleAdsRoutes")) addRoutes = ADD_ROUTES;
  }
  await apps.write(app.id, WRITTEN, `${JSON.stringify(after, null, 2)}\n`);
  let build = null;
  if (body.build === true) {
    await apps.build(app.id);
    build = await apps.waitBuild(app.id, { timeout_ms: 60000 });
  }
  return { app: { id: app.id, name: app.name }, written, kept, add_routes: addRoutes, build };
}

module.exports = { PORTAL_TABLES, PORTAL_FILES, ROUTES_TSX, APP_ROUTES, ADD_ROUTES, CSP_KEY, WRITTEN, status, write };
