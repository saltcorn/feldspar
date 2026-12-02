// An application's links to the visits dashboards (TODO-web-analytics WA6.5).

import { useEffect, useState } from "react";
import Alert from "react-bootstrap/Alert";

import { api, errorMessage } from "../api";
import type { VisitsDashboardsResponse } from "../client";
import { T, useT } from "../i18n";
import { dashboardHref } from "../visits";

/** The links, for a saved application that counts visits. */
export function VisitsLinks({ app }: { app: string }) {
  const { t } = useT();
  const [made, setMade] = useState<VisitsDashboardsResponse["dashboards"]>([]);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    api
      .visitsDashboards(app)
      .then((r) => live && setMade(r.dashboards))
      .catch((e: unknown) => live && setError(errorMessage(e, t("Could not open the visits dashboards."))));
    return () => {
      live = false;
    };
  }, [app, t]);
  const label = (kind: string) =>
    kind === "traffic" ? t("Traffic") : kind === "conversions" ? t("Conversions") : t("A/B tests");
  if (error) return <Alert variant="warning">{error}</Alert>;
  if (made.length === 0) return null;
  return (
    <div className="d-flex flex-wrap gap-3 align-items-center mb-3">
      <span>
        <T text="Visits dashboards for this application:" />
      </span>
      {made.map((d) => (
        <a key={d.kind} href={dashboardHref(d)} target="_blank" rel="noreferrer">
          {label(d.kind)}
        </a>
      ))}
    </div>
  );
}
