// The Builds card: which of the application's targets (an Android APK, an iOS
// app) the construction builds, and when — never, once everything is done, or
// after each phase — and each target's latest build, with links to its file and
// its log in Files. Shown only for a framework that has targets.

import Card from "react-bootstrap/Card";
import Form from "react-bootstrap/Form";
import Spinner from "react-bootstrap/Spinner";

import {
  BUILD_WHEN_CHOICES,
  buildLinks,
  buildOpen,
  type Construction,
  type ConstructionBuild,
  type BuildWhen,
} from "./construction";
import { StatusBadge, historyTime, type Tone } from "./bits";
import { T, useT, type Translate } from "./i18n";

function whenLabel(t: Translate, when: BuildWhen): string {
  switch (when) {
    case "at_end":
      return t("When everything is done");
    case "after_each_phase":
      return t("After each phase");
    default:
      return t("Off");
  }
}

function buildStatusLabel(t: Translate, status: string): string {
  switch (status) {
    case "queued":
      return t("Waiting for a build host");
    case "running":
      return t("Building");
    case "succeeded":
      return t("Built");
    case "failed":
      return t("Failed");
    default:
      return status;
  }
}

function buildTone(status: string): Tone {
  switch (status) {
    case "succeeded":
      return "green";
    case "failed":
      return "red";
    case "running":
    case "queued":
      return "blue";
    default:
      return "secondary";
  }
}

export function BuildsCard({
  construction,
  busy,
  onSave,
}: {
  construction: Construction;
  busy: boolean;
  onSave: (settings: {
    build_when?: BuildWhen;
    targets_to_build?: string[];
  }) => void;
}) {
  const { t } = useT();
  const targets = construction.targets ?? [];
  if (!targets.length) return null;
  const when = construction.build_when ?? "never";
  const chosen = construction.targets_to_build ?? [];
  const builds = construction.builds ?? [];
  const toggle = (name: string, on: boolean) =>
    onSave({
      targets_to_build: on
        ? [...chosen, name]
        : chosen.filter((other) => other !== name),
    });
  return (
    <Card className="mt-3">
      <Card.Header>
        <Card.Title className="mb-0">
          <T text="Builds" />
        </Card.Title>
      </Card.Header>
      <Card.Body>
        <p className="text-secondary">
          <T text="Build the app for the targets you choose, on this server or on a build host. The next phase waits for the builds. A build that fails or can't run doesn't stop the construction." />
        </p>
        <Form.Group className="mb-3" controlId="construction-build-when">
          <Form.Label>
            <T text="Build" />
          </Form.Label>
          <Form.Select
            value={when}
            disabled={busy}
            onChange={(e) =>
              onSave({ build_when: e.target.value as BuildWhen })
            }
          >
            {BUILD_WHEN_CHOICES.map((choice) => (
              <option key={choice} value={choice}>
                {whenLabel(t, choice)}
              </option>
            ))}
          </Form.Select>
        </Form.Group>
        <Form.Label>
          <T text="Targets" />
        </Form.Label>
        {targets.map((target) => (
          <div key={target.name} className="mb-2">
            <Form.Check
              type="checkbox"
              id={`construction-build-${target.name}`}
              label={target.label}
              checked={chosen.includes(target.name)}
              disabled={busy}
              onChange={(e) => toggle(target.name, e.target.checked)}
            />
            {!target.ready && (
              <div className="small text-warning ms-4">
                <T
                  text="Not set up yet, so it is skipped: {missing}"
                  args={{ missing: target.missing.join(" ") }}
                />
              </div>
            )}
            {target.ready && target.build_host && (
              <div className="small text-secondary ms-4">
                <T
                  text="Built on the build host {host}."
                  args={{ host: target.build_host }}
                />
              </div>
            )}
          </div>
        ))}
        {when !== "never" && !chosen.length && (
          <div className="small text-secondary">
            <T text="Choose a target to build." />
          </div>
        )}
      </Card.Body>
      {builds.length > 0 && (
        <div className="list-group list-group-flush">
          {builds.map((build) => (
            <BuildRow key={build.target} build={build} />
          ))}
        </div>
      )}
    </Card>
  );
}

function BuildRow({ build }: { build: ConstructionBuild }) {
  const { t } = useT();
  const links = buildLinks(build);
  return (
    <div className="list-group-item">
      <div className="d-flex flex-wrap align-items-center gap-2">
        <StatusBadge tone={buildTone(build.status)} className="text-nowrap">
          {buildOpen(build) && (
            <Spinner animation="border" size="sm" className="me-1" />
          )}
          {buildStatusLabel(t, build.status)}
        </StatusBadge>
        <strong>{build.label}</strong>
        {build.build_host && (
          <span className="text-secondary">
            <T text="on {host}" args={{ host: build.build_host }} />
          </span>
        )}
        <span className="text-secondary small ms-auto">
          {historyTime(build.finished_at ?? build.started_at)}
        </span>
      </div>
      {build.error && <div className="small text-danger mt-1">{build.error}</div>}
      {(links.artifact || links.log) && (
        <div className="small mt-1 d-flex gap-3">
          {links.artifact && (
            <a href={links.artifact} target="_top">
              <T text="Download it from Files" />
            </a>
          )}
          {links.log && (
            <a href={links.log} target="_top">
              <T text="Log" />
            </a>
          )}
        </div>
      )}
    </div>
  );
}
