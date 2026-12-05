// Settings → Visitors (TODO-web-analytics WA10): the links another Feldspar instance calls with,
// the briefs it sent, and the calls it made.
//
// - **A link's token is shown once.** The table keeps only its hash.
// - **A brief is text from outside.** It is shown as text, and what its draft changes is shown
//   before anything is published.

import { useCallback, useEffect, useState, type FormEvent } from "react";
import Alert from "react-bootstrap/Alert";
import Button from "react-bootstrap/Button";
import Form from "react-bootstrap/Form";
import Spinner from "react-bootstrap/Spinner";

import { api } from "../api";
import type {
  GetMarketingBriefResponse,
  ListApplicationsResponse,
  ListMarketingCallsResponse,
} from "../client";
import { T, useT } from "../i18n";
import type { PanelHeading } from "../panelHeading";
import { AlertBody } from "../layout";
import {
  type LinkForm,
  type MarketingBrief,
  type MarketingLink,
  NEW_LINK,
  briefActions,
  briefBadge,
  briefKind,
  diffLine,
  linkBadge,
  linkBody,
  linkComplete,
  linkForm,
  localTimeInput,
  permissionChoices,
  timeFromInput,
  toggled,
  wholeAddress,
} from "../marketing";
import { when } from "../mcpTokens";

/** How often a brief being built is looked at again, in ms. */
const REFRESH_MS = 4000;

type Applications = ListApplicationsResponse;

const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** The links panel's heading (`panelHeading.ts`). */
export const MARKETING_LINKS_HEADING: PanelHeading = {
  title: (t) => t("Marketing links"),
  subtitle: (t) =>
    t(
      "Lets another Feldspar instance, which runs your ads, ask for pages and read totals here. It gets nothing else.",
    ),
};

/** The briefs panel's heading (`panelHeading.ts`). */
export const BRIEFS_HEADING: PanelHeading = {
  title: (t) => t("Briefs"),
  subtitle: (t) =>
    t(
      "Pages that were asked for. The application's coding agent makes a draft, and you decide whether it goes live.",
    ),
};

export function MarketingPanels() {
  const [apps, setApps] = useState<Applications>([]);
  const [links, setLinks] = useState<MarketingLink[] | null>(null);
  const [briefs, setBriefs] = useState<MarketingBrief[]>([]);
  const [error, setError] = useState<string | null>(null);

  const reload = useCallback(async () => {
    try {
      const [l, b] = await Promise.all([api.listMarketingLinks(), api.listMarketingBriefs()]);
      setLinks(l);
      setBriefs(b);
    } catch (e) {
      setError(message(e));
    }
  }, []);

  useEffect(() => {
    void reload();
    api.listApplications().then(setApps, (e) => setError(message(e)));
  }, [reload]);

  // A page being built is ready without anybody reloading.
  const building = briefs.some((b) => b.status === "building");
  useEffect(() => {
    if (!building) return;
    const timer = setInterval(() => void reload(), REFRESH_MS);
    return () => clearInterval(timer);
  }, [building, reload]);

  return (
    <>
      {error && (
        <Alert variant="danger" dismissible onClose={() => setError(null)}>
          <AlertBody>{error}</AlertBody>
        </Alert>
      )}
      {!links ? (
        !error && <Spinner animation="border" role="status" size="sm" />
      ) : (
        <>
          <BriefsPanel briefs={briefs} links={links} apps={apps} reload={reload} setError={setError} />
          <LinksPanel links={links} apps={apps} reload={reload} setError={setError} />
          <CallsPanel links={links} setError={setError} />
        </>
      )}
    </>
  );
}

function LinksPanel({
  links,
  apps,
  reload,
  setError,
}: {
  links: MarketingLink[];
  apps: Applications;
  reload: () => Promise<void>;
  setError: (e: string | null) => void;
}) {
  const { t } = useT();
  const [form, setForm] = useState<LinkForm>(NEW_LINK);
  const [editing, setEditing] = useState<MarketingLink | null>(null);
  const [token, setToken] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const change = (more: Partial<LinkForm>) => setForm((f) => ({ ...f, ...more }));
  const clear = () => {
    setEditing(null);
    setForm(NEW_LINK);
  };

  const save = async (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      if (editing) await api.updateMarketingLink(editing.id, linkBody(form));
      else {
        const made = await api.createMarketingLink({ ...linkBody(form), days: Number(form.days) });
        setToken(made.token);
      }
      clear();
      await reload();
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  };

  const revoke = async (link: MarketingLink) => {
    setError(null);
    try {
      await api.revokeMarketingLink(link.id);
      await reload();
    } catch (e) {
      setError(message(e));
    }
  };

  const briefs = form.permissions.includes("briefs");
  return (
    <div className="card mb-4">
      <div className="card-header">
        <div>
          <h3 className="card-title">{MARKETING_LINKS_HEADING.title(t)}</h3>
          <p className="card-subtitle text-secondary mb-0">{MARKETING_LINKS_HEADING.subtitle?.(t)}</p>
        </div>
      </div>
      <div className="card-body">
        {token && (
          <Alert variant="success">
            <AlertBody>
              <p className="mb-2">
                <strong><T text="This is the only time this token is shown." /></strong>{" "}
                <T text="Enter it on the marketing instance, with this server's address:" />
              </p>
              <pre className="border rounded p-3 mb-2 text-wrap">{window.location.origin}</pre>
              <pre className="border rounded p-3 mb-2 text-wrap">{token}</pre>
              <Button variant="outline-secondary" size="sm" onClick={() => setToken(null)}>
                <T text="Done" />
              </Button>
            </AlertBody>
          </Alert>
        )}
        <form onSubmit={(e) => void save(e)}>
          <Form.Group className="mb-3" controlId="marketing-link-name">
            <Form.Label><T text="Name" /></Form.Label>
            <Form.Control type="text" value={form.name} onChange={(e) => change({ name: e.target.value })} />
          </Form.Group>
          <fieldset className="mb-3">
            <legend className="form-label"><T text="It may" /></legend>
            {permissionChoices(t).map((choice) => (
              <Form.Check
                key={choice.name}
                type="checkbox"
                id={`marketing-link-${choice.name}`}
                label={choice.label}
                checked={form.permissions.includes(choice.name)}
                onChange={(e) =>
                  change({ permissions: toggled(form.permissions, choice.name, e.target.checked) })
                }
              />
            ))}
          </fieldset>
          {briefs && (
            <>
              <fieldset className="mb-3">
                <legend className="form-label"><T text="Takes briefs for" /></legend>
                {apps.map((app) => (
                  <Form.Check
                    key={app.id}
                    type="checkbox"
                    id={`marketing-link-app-${app.id}`}
                    label={app.name}
                    checked={form.applications.includes(app.id)}
                    onChange={(e) =>
                      change({ applications: toggled(form.applications, app.id, e.target.checked) })
                    }
                  />
                ))}
              </fieldset>
              <Form.Check
                className="mb-3"
                type="checkbox"
                id="marketing-link-auto-build"
                label={t("Build a draft page as soon as a brief arrives")}
                checked={form.auto_build}
                onChange={(e) => change({ auto_build: e.target.checked })}
              />
              <Form.Group className="mb-3" controlId="marketing-link-publish-dir">
                <Form.Label><T text="Publish without approval in this directory" /></Form.Label>
                <Form.Control
                  type="text"
                  value={form.publish_dir}
                  placeholder="src/pages/landing"
                  onChange={(e) => change({ publish_dir: e.target.value })}
                />
                <Form.Text>
                  <T text="Leave empty to approve every page. A page's code runs on this server, and nobody will have read it." />
                </Form.Text>
              </Form.Group>
            </>
          )}
          {form.permissions.includes("results") && (
            <Form.Group className="mb-3" controlId="marketing-link-report-params">
              <Form.Label><T text="URL parameters its totals may be broken down by" /></Form.Label>
              <Form.Control
                as="textarea"
                rows={2}
                value={form.report_params}
                placeholder="assetgroup"
                onChange={(e) => change({ report_params: e.target.value })}
              />
              <Form.Text>
                <T text="One per line, each also kept by Visits (URL parameters to keep). Such as the asset group of a Performance Max ad. Leave empty to report none: a parameter can carry anything." />
              </Form.Text>
            </Form.Group>
          )}
          <Form.Group className="mb-3" controlId="marketing-link-min-group">
            <Form.Label><T text="Smallest group of visitors shown apart" /></Form.Label>
            <Form.Control
              type="number"
              min={2}
              value={form.min_group}
              onChange={(e) => change({ min_group: e.target.value })}
            />
          </Form.Group>
          {!editing && (
            <Form.Group className="mb-3" controlId="marketing-link-days">
              <Form.Label><T text="Ends after (days)" /></Form.Label>
              <Form.Control
                type="number"
                min={1}
                max={730}
                value={form.days}
                onChange={(e) => change({ days: e.target.value })}
              />
            </Form.Group>
          )}
          <div className="btn-list">
            <Button type="submit" variant="outline-primary" disabled={busy || !linkComplete(form, !editing)}>
              {editing ? t("Save changes") : t("Add link")}
            </Button>
            {editing && (
              <Button variant="outline-secondary" onClick={clear}><T text="Cancel" /></Button>
            )}
          </div>
        </form>
        {links.length > 0 && (
          <div className="table-responsive mt-4">
            <table className="table table-vcenter">
              <thead>
                <tr>
                  <th><T text="Name" /></th>
                  <th><T text="It may" /></th>
                  <th><T text="Last used" /></th>
                  <th><T text="Expires" /></th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {links.map((link) => {
                  const badge = linkBadge(t, link);
                  return (
                    <tr key={link.id}>
                      <td>
                        {link.name} <span className={`badge ${badge.tone} ms-1`}>{badge.label}</span>
                      </td>
                      <td>{link.permissions.join(", ")}</td>
                      <td>{when(link.last_used_at)}</td>
                      <td>{when(link.expires_at)}</td>
                      <td className="text-end">
                        {link.state === "live" && (
                          <div className="btn-list justify-content-end">
                            <Button
                              variant="outline-secondary"
                              size="sm"
                              onClick={() => {
                                setEditing(link);
                                setForm(linkForm(link));
                              }}
                            >
                              <T text="Edit" />
                            </Button>
                            <Button variant="outline-danger" size="sm" onClick={() => void revoke(link)}>
                              <T text="Revoke" />
                            </Button>
                          </div>
                        )}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </div>
  );
}

function BriefsPanel({
  briefs,
  links,
  apps,
  reload,
  setError,
}: {
  briefs: MarketingBrief[];
  links: MarketingLink[];
  apps: Applications;
  reload: () => Promise<void>;
  setError: (e: string | null) => void;
}) {
  const { t } = useT();
  const [open, setOpen] = useState<string | null>(null);
  const nameOf = (list: Array<{ id: string; name: string }>, id: string) =>
    list.find((x) => x.id === id)?.name ?? "";
  const shown = briefs.find((b) => b.id === open);
  return (
    <div className="card mb-4">
      <div className="card-header">
        <div>
          <h3 className="card-title">{BRIEFS_HEADING.title(t)}</h3>
          <p className="card-subtitle text-secondary mb-0">{BRIEFS_HEADING.subtitle?.(t)}</p>
        </div>
      </div>
      <div className="card-body">
        {briefs.length === 0 ? (
          <p className="text-secondary mb-0"><T text="No briefs yet." /></p>
        ) : (
          <div className="table-responsive">
            <table className="table table-vcenter">
              <thead>
                <tr>
                  <th><T text="Title" /></th>
                  <th><T text="Application" /></th>
                  <th><T text="Path" /></th>
                  <th><T text="From" /></th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {briefs.map((brief) => {
                  const badge = briefBadge(t, brief);
                  return (
                    <tr key={brief.id}>
                      <td>
                        {brief.title} <span className={`badge ${badge.tone} ms-1`}>{badge.label}</span>
                        {briefKind(t, brief) && (
                          <span className="badge bg-purple-lt ms-1">{briefKind(t, brief)}</span>
                        )}
                        {brief.reason && <div className="text-secondary small">{brief.reason}</div>}
                      </td>
                      <td>{nameOf(apps, brief.application)}</td>
                      <td><code>{brief.path}</code></td>
                      <td>{nameOf(links, brief.link)}</td>
                      <td className="text-end">
                        <Button
                          variant="outline-secondary"
                          size="sm"
                          onClick={() => setOpen(open === brief.id ? null : brief.id)}
                        >
                          {open === brief.id ? t("Close") : t("Open")}
                        </Button>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
        {shown && (
          // A new revision or status is another thing to look at.
          <BriefDetail
            key={`${shown.id} ${shown.revision} ${shown.status}`}
            brief={shown}
            reload={reload}
            setError={setError}
          />
        )}
      </div>
    </div>
  );
}

function BriefDetail({
  brief,
  reload,
  setError,
}: {
  brief: MarketingBrief;
  reload: () => Promise<void>;
  setError: (e: string | null) => void;
}) {
  const { t } = useT();
  const [detail, setDetail] = useState<GetMarketingBriefResponse | null>(null);
  const [reason, setReason] = useState("");
  const [shared, setShared] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // "Publish at": the sender's time, if they gave one.
  const [publishAt, setPublishAt] = useState(() => localTimeInput(brief.publish_at));

  useEffect(() => {
    api.getMarketingBrief(brief.id).then(setDetail, (e) => setError(message(e)));
  }, [brief.id, setError]);

  const act = async (action: string) => {
    setBusy(true);
    setError(null);
    try {
      const done = await api.actOnMarketingBrief(brief.id, {
        action,
        // What is on the screen is what is approved.
        revision: brief.revision,
        reason: reason.trim() || null,
        days: null,
        at: action === "publish" ? timeFromInput(publishAt) : null,
      });
      if (done.preview_path) {
        const address = wholeAddress(window.location.origin, done.preview_path);
        if (action === "preview") window.open(address, "_blank", "noopener,noreferrer");
        else setShared(address);
      }
      await reload();
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  };

  const labels: Record<string, string> = {
    build: brief.has_draft ? t("Build again") : t("Build a draft"),
    publish: timeFromInput(publishAt) !== null ? t("Publish at that time") : t("Publish now"),
    unschedule: t("Do not publish then"),
    preview: t("Open preview"),
    share: t("Share preview"),
    refuse: t("Refuse"),
    retire: t("Retire"),
  };
  if (!detail) return <Spinner animation="border" role="status" size="sm" />;
  return (
    <div className="border rounded p-3 mt-3">
      <h4>{detail.title}</h4>
      {detail.kind === "variant" && (
        <p>
          <T text="This brief adds options to the A/B test" /> <code>{detail.experiment}</code>{" "}
          <T text="on" /> <code>{detail.path}</code>.{" "}
          <T text="The options there are kept. A test that chooses by results (Thompson sampling on a sale) shows every option equally often again until each new one has 30 visitors whose result is known." />
        </p>
      )}
      <p className="text-secondary small"><T text="This text was sent by the other instance." /></p>
      {detail.text && <pre className="border rounded p-3 text-wrap">{detail.text}</pre>}
      {detail.variants.map((variant) => (
        <div key={variant.name}>
          <h5>
            <T text="New option" /> <code>{variant.name}</code>
            {variant.images.length > 0 && (
              <span className="text-secondary small ms-2">{variant.images.join(", ")}</span>
            )}
          </h5>
          <pre className="border rounded p-3 text-wrap">{variant.text}</pre>
        </div>
      ))}
      <dl className="row mb-2">
        {detail.goal && (
          <>
            <dt className="col-sm-3"><T text="Goal" /></dt>
            <dd className="col-sm-9">{detail.goal}</dd>
          </>
        )}
        {detail.ads.length > 0 && (
          <>
            <dt className="col-sm-3"><T text="Ads" /></dt>
            <dd className="col-sm-9">{detail.ads.join(", ")}</dd>
          </>
        )}
        {(detail.starts_on || detail.ends_on) && (
          <>
            <dt className="col-sm-3"><T text="Dates" /></dt>
            <dd className="col-sm-9">{`${detail.starts_on ?? ""} – ${detail.ends_on ?? ""}`}</dd>
          </>
        )}
        {detail.after_end && (
          <>
            <dt className="col-sm-3"><T text="Afterwards visitors go to" /></dt>
            <dd className="col-sm-9"><code>{detail.after_end}</code></dd>
          </>
        )}
        {detail.images.length > 0 && (
          <>
            <dt className="col-sm-3"><T text="Images" /></dt>
            <dd className="col-sm-9">{detail.images.join(", ")}</dd>
          </>
        )}
      </dl>
      {detail.notes && (
        <>
          <h5><T text="What the agent said" /></h5>
          <pre className="border rounded p-3 text-wrap">{detail.notes}</pre>
        </>
      )}
      {detail.changes.length > 0 && (
        <>
          <h5><T text="What the draft changes" /></h5>
          <p className="text-secondary small">
            <T text="Read it before you open the preview or publish: a page's code runs on this server." />
          </p>
          {detail.changes.map((change) => (
            <details key={change.path} className="mb-2" open={detail.changes.length < 4}>
              <summary>
                <code>{change.path}</code> <span className="text-secondary">{change.kind}</span>
              </summary>
              {change.diff === null || change.diff === undefined ? (
                <p className="text-secondary small mb-0"><T text="Not text, or too long to show." /></p>
              ) : (
                <pre className="border rounded p-2 mb-0">
                  {change.diff.split("\n").map((line, i) => {
                    const kind = diffLine(line);
                    const tone =
                      kind === "added" ? "text-success" : kind === "removed" ? "text-danger" : "text-secondary";
                    return (
                      <div key={i} className={kind === "same" ? undefined : tone}>{line || " "}</div>
                    );
                  })}
                </pre>
              )}
            </details>
          ))}
        </>
      )}
      {shared && (
        <Alert variant="success">
          <AlertBody>
            <p className="mb-2"><T text="Anybody with this link can look at the draft for 7 days:" /></p>
            <pre className="border rounded p-3 mb-0 text-wrap">{shared}</pre>
          </AlertBody>
        </Alert>
      )}
      {brief.status === "scheduled" && brief.scheduled_for && (
        <Alert variant="info">
          <AlertBody>
            <T text="It will be published at" /> {new Date(brief.scheduled_for).toLocaleString()}
            {brief.scheduled_by === null || brief.scheduled_by === undefined ? (
              <>
                {" "}
                <T text="(the time the sender asked for)" />
              </>
            ) : null}
          </AlertBody>
        </Alert>
      )}
      {briefActions(brief).includes("publish") && (
        <Form.Group className="mb-3" controlId={`marketing-publish-at-${brief.id}`}>
          <Form.Label><T text="Publish at" /></Form.Label>
          <Form.Control
            type="datetime-local"
            value={publishAt}
            onChange={(e) => setPublishAt(e.target.value)}
          />
          <Form.Text>
            <T text="Leave it empty to publish now. A time that has passed publishes now." />
            {brief.publish_at && (
              <>
                {" "}
                <T text="The sender asked for" /> {new Date(brief.publish_at).toLocaleString()}.
              </>
            )}
          </Form.Text>
        </Form.Group>
      )}
      {briefActions(brief).includes("refuse") && (
        <Form.Group className="mb-3" controlId={`marketing-reason-${brief.id}`}>
          <Form.Label><T text="Reason for refusing, told to the sender" /></Form.Label>
          <Form.Control type="text" value={reason} onChange={(e) => setReason(e.target.value)} />
        </Form.Group>
      )}
      <div className="btn-list">
        {briefActions(brief).map((action) => (
          <Button
            key={action}
            size="sm"
            variant={
              action === "publish"
                ? "primary"
                : action === "refuse" || action === "retire"
                  ? "outline-danger"
                  : "outline-secondary"
            }
            disabled={busy || (action === "refuse" && reason.trim() === "")}
            onClick={() => void act(action)}
          >
            {labels[action]}
          </Button>
        ))}
      </div>
    </div>
  );
}

function CallsPanel({
  links,
  setError,
}: {
  links: MarketingLink[];
  setError: (e: string | null) => void;
}) {
  const [calls, setCalls] = useState<ListMarketingCallsResponse | null>(null);
  const load = () => api.listMarketingCalls().then(setCalls, (e) => setError(message(e)));
  if (links.length === 0) return null;
  return (
    <div className="card mb-4">
      <div className="card-header">
        <h3 className="card-title"><T text="Calls" /></h3>
      </div>
      <div className="card-body">
        {!calls ? (
          <Button variant="outline-secondary" size="sm" onClick={() => void load()}>
            <T text="Show the latest calls" />
          </Button>
        ) : (
          <div className="table-responsive">
            <table className="table table-vcenter table-sm">
              <tbody>
                {calls.map((call, i) => (
                  <tr key={i}>
                    <td>{when(call.at)}</td>
                    <td>{links.find((l) => l.id === call.link)?.name ?? ""}</td>
                    <td><code>{call.call}</code></td>
                    <td>{call.status}</td>
                    <td>{call.ip ?? ""}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </div>
  );
}
