// The applications, writes and routes switched off (TODO-bus B1.4), above
// every admin screen while any is: an operator who turned one off during an
// incident sees it, and why, and can undo it here. Nothing when none is.

import { useEffect, useState } from "react";
import Alert from "react-bootstrap/Alert";
import Button from "react-bootstrap/Button";

import { api } from "./api";
import { switchDetail, switchSummary, undoBody, type AppSwitchEntry } from "./appSwitches";
import { T, useT } from "./i18n";

export function AppSwitchNotices() {
  const { t } = useT();
  const [entries, setEntries] = useState<AppSwitchEntry[]>([]);
  const [error, setError] = useState<string | null>(null);

  const load = () => api.listAppSwitches().then(setEntries, () => setEntries([]));
  useEffect(() => {
    void load();
  }, []);

  const undo = async (entry: AppSwitchEntry) => {
    setError(null);
    try {
      await api.setAppSwitch(undoBody(entry));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
    await load();
  };

  if (entries.length === 0) return null;
  return (
    <div className="container-xl mt-3">
      <Alert variant="danger">
        <h4 className="alert-title">
          <T text="Switched off by an operator" />
        </h4>
        <ul className="mb-0 list-unstyled">
          {entries.map((entry) => (
            <li
              key={`${entry.app}/${entry.switch}/${entry.route ?? ""}`}
              className="d-flex align-items-start gap-2 mb-1"
            >
              <div className="flex-grow-1">
                <div>{switchSummary(entry, t)}</div>
                <div className="small text-secondary text-break">{switchDetail(entry, t)}</div>
              </div>
              <Button size="sm" variant="outline-secondary" onClick={() => void undo(entry)}>
                <T text="Undo" />
              </Button>
            </li>
          ))}
        </ul>
        {error && <div className="small mt-2">{error}</div>}
      </Alert>
    </div>
  );
}
