// An application's links to the visits dashboards (TODO-web-analytics WA6.5).

/** The page script that counts visits, as an application lists it. */
export const VISITS_SCRIPT = "@feldspar/visits:v";

/** Where a dashboard opens, filtered: the Analytics UI's address. */
export function dashboardHref(dashboard: { workspace: string; filter: unknown }): string {
  const filter = Array.isArray(dashboard.filter) && dashboard.filter.length > 0;
  const query = filter ? `?${new URLSearchParams({ filter: JSON.stringify(dashboard.filter) }).toString()}` : "";
  return `/analytics/#/w/${encodeURIComponent(dashboard.workspace)}${query}`;
}
