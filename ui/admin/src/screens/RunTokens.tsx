// An agent run's token profile (`#/runs/{id}/tokens`): where its tokens went,
// by tool, by tool call and by model call, for finding what makes a run
// expensive. The figures come from `tokenProfile`.

import { useCallback, useEffect, useState } from "react";
import Alert from "react-bootstrap/Alert";
import Button from "react-bootstrap/Button";
import Card from "react-bootstrap/Card";
import Spinner from "react-bootstrap/Spinner";
import Table from "react-bootstrap/Table";

import { api, errorMessage } from "../api";
import { agentRunsCrumbs } from "../breadcrumbs";
import type { GetRunResponse } from "../client";
import { IconArrowLeft, IconRefresh } from "../icons";
import { PageBody, PageHeader } from "../layout";
import { compactCount } from "../runInfo";
import { msLabel } from "../runStory";
import { share, tokenProfile, type ProfileCall } from "../tokenProfile";
import { runHref, Stat } from "./RunPanel";
import { T, useT } from "../i18n";
import { navigate } from "../App";

/** The history entry's state when the run's page opened its token profile. */
type OpenedFromRun = { tokensOf: string };

/** Open run `id`'s token profile from the run's own page, marking the new
 * history entry so that "Back to the run" can step back instead of adding the
 * run again. Otherwise the run's own Back would return here. */
export function openTokensFromRun(id: string): void {
  navigate(tokensHref(id).slice(1));
  window.history.replaceState({ tokensOf: id } satisfies OpenedFromRun, "");
}

/** Return to run `id`: back through history when its page opened this one,
 * else to the run as a new entry (the profile was opened from a link). */
export function backToRun(id: string): void {
  const state = window.history.state as Partial<OpenedFromRun> | null;
  if (state?.tokensOf === id) window.history.back();
  else navigate(runHref(id).slice(1));
}

/** The heaviest calls listed one by one. */
const HEAVIEST = 20;

/** The token profile's address for run `runId`. */
export function tokensHref(runId: string): string {
  return `#/runs/${encodeURIComponent(runId)}/tokens`;
}

export function RunTokens({ runId }: { runId: string }) {
  const { t } = useT();
  const [run, setRun] = useState<GetRunResponse | null>(null);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(async () => {
    try {
      setRun(await api.getRun(runId));
      setError(null);
    } catch (e) {
      setError(errorMessage(e, t("Could not load the run.")));
    }
  }, [runId, t]);
  useEffect(() => {
    void load();
  }, [load]);

  if (!run) {
    return (
      <PageBody>
        {error ? <Alert variant="danger">{error}</Alert> : <Spinner animation="border" />}
      </PageBody>
    );
  }
  return <TokenProfileView run={run} onRefresh={() => void load()} />;
}

/** A count with "≈" in front: an estimate, not what the provider reported. */
const about = (n: number) => `≈ ${compactCount(n)}`;

export function TokenProfileView({
  run,
  onRefresh,
}: {
  run: GetRunResponse;
  onRefresh: () => void;
}) {
  const { t } = useT();
  const profile = tokenProfile(run.context);
  const percent = (part: number, whole: number) => {
    const n = share(part, whole);
    return n === null ? undefined : t("{n}% of it", { n });
  };
  return (
    <>
      <PageHeader
        crumbs={[
          ...agentRunsCrumbs(t, run.subject),
          { label: run.description || t("Run"), href: runHref(run.id) },
        ]}
        title={t("Token profile")}
        actions={
          <>
            <Button
              variant="outline-secondary"
              href={runHref(run.id)}
              onClick={(e) => {
                if (e.metaKey || e.ctrlKey || e.shiftKey || e.button !== 0) return;
                e.preventDefault();
                backToRun(run.id);
              }}
            >
              <IconArrowLeft className="icon-2" />
              <T text="Back to the run" />
            </Button>
            <Button variant="outline-secondary" onClick={onRefresh}>
              <IconRefresh className="icon-2" />
              <T text="Refresh" />
            </Button>
          </>
        }
      />
      <PageBody>
        <div className="run-stats">
          <Stat
            label={t("Input tokens")}
            value={compactCount(profile.input)}
            note={
              profile.cached > 0
                ? t("{n}% cached", { n: share(profile.cached, profile.input) ?? 0 })
                : undefined
            }
          />
          <Stat label={t("Output tokens")} value={compactCount(profile.output)} />
          {profile.measured && (
            <>
              <Stat
                label={t("Tool results read")}
                value={about(profile.readTokens)}
                note={percent(profile.readTokens, profile.input)}
              />
              <Stat
                label={t("Tool arguments written")}
                value={about(profile.argsTokens)}
                note={percent(profile.argsTokens, profile.output)}
              />
            </>
          )}
        </div>
        {profile.measured ? (
          <p className="text-secondary small">
            <T text="Tool figures are estimates: the provider reports tokens per model call only. A result is input again to every later model call that carries it in full, until it is elided or summarised; most of those reads are usually cached." />
          </p>
        ) : (
          <Alert variant="secondary">
            <T text="This run's tool calls were not measured: it ran before tool calls were profiled. The model calls below are as the provider reported them." />
          </Alert>
        )}
        {profile.measured && (
          <Card className="mb-3">
            <Card.Header>
              <Card.Title className="mb-0">
                <T text="By tool" />
              </Card.Title>
            </Card.Header>
            <Table responsive className="card-table table-vcenter">
              <thead>
                <tr>
                  <th>{t("Tool")}</th>
                  <th className="text-end">{t("Calls")}</th>
                  <th className="text-end">{t("Arguments")}</th>
                  <th className="text-end">{t("Results")}</th>
                  <th className="text-end">{t("Read as input")}</th>
                  <th className="text-end">{t("Time")}</th>
                </tr>
              </thead>
              <tbody>
                {profile.tools.map((tool) => (
                  <tr key={tool.name}>
                    <td>
                      <code>{tool.name}</code>
                    </td>
                    <td className="text-end">{tool.calls}</td>
                    <td className="text-end">{about(tool.argsTokens)}</td>
                    <td className="text-end">{about(tool.resultTokens)}</td>
                    <td className="text-end">
                      {about(tool.readTokens)}
                      {share(tool.readTokens, profile.readTokens) !== null && (
                        <span className="text-secondary ms-1">
                          ({share(tool.readTokens, profile.readTokens)}%)
                        </span>
                      )}
                    </td>
                    <td className="text-end">{tool.ms === null ? "—" : msLabel(tool.ms)}</td>
                  </tr>
                ))}
              </tbody>
            </Table>
          </Card>
        )}
        {profile.measured && (
          <Card className="mb-3">
            <Card.Header>
              <Card.Title className="mb-0">
                <T text="Heaviest calls" />
              </Card.Title>
            </Card.Header>
            <CallTable calls={profile.calls.slice(0, HEAVIEST)} />
          </Card>
        )}
        <Card className="mb-3">
          <Card.Header>
            <Card.Title className="mb-0">
              <T text="By model call" />
            </Card.Title>
          </Card.Header>
          <Table responsive className="card-table table-vcenter">
            <thead>
              <tr>
                <th>#</th>
                <th>{t("Model")}</th>
                <th className="text-end">{t("Input")}</th>
                <th className="text-end">{t("Cached")}</th>
                <th className="text-end">{t("Output")}</th>
                <th className="text-end">{t("Tool calls")}</th>
                <th className="text-end">{t("Time")}</th>
              </tr>
            </thead>
            <tbody>
              {profile.steps.map((step) => (
                <tr key={step.step}>
                  <td>
                    {step.step}
                    {step.compacted && (
                      <span className="text-secondary small ms-1">
                        {t("compacted")}
                      </span>
                    )}
                  </td>
                  <td>
                    <code>{step.model}</code>
                  </td>
                  <td className="text-end">{compactCount(step.input)}</td>
                  <td className="text-end">{compactCount(step.cached)}</td>
                  <td className="text-end">{compactCount(step.output)}</td>
                  <td className="text-end">{step.calls || ""}</td>
                  <td className="text-end">{msLabel(step.ms)}</td>
                </tr>
              ))}
            </tbody>
          </Table>
        </Card>
      </PageBody>
    </>
  );
}

function CallTable({ calls }: { calls: ProfileCall[] }) {
  const { t } = useT();
  return (
    <Table responsive className="card-table table-vcenter">
      <thead>
        <tr>
          <th>{t("Tool")}</th>
          <th className="text-end">{t("Model call")}</th>
          <th className="text-end">{t("Result")}</th>
          <th className="text-end">{t("Read by")}</th>
          <th className="text-end">{t("Read as input")}</th>
          <th className="text-end">{t("Time")}</th>
        </tr>
      </thead>
      <tbody>
        {calls.map((call) => (
          <tr key={call.id}>
            <td>
              <code>{call.name}</code>
            </td>
            <td className="text-end">{call.step}</td>
            <td className="text-end">{about(call.resultTokens)}</td>
            <td className="text-end">
              {t("{n} calls", { n: call.reads })}
            </td>
            <td className="text-end">{about(call.readTokens)}</td>
            <td className="text-end">{call.ms === null ? "—" : msLabel(call.ms)}</td>
          </tr>
        ))}
      </tbody>
    </Table>
  );
}
