// "Application from a description" (TODO-app-constructor AC5.1): a name and the
// agent that plans and builds it, and its framework (React, Vue or React
// Native, those installed), then the application and its
// construction are made and Plan & build opens on them, where the description
// is written. The same effect the onboarding's Generative AI path ends on,
// which leaves the agent to Plan & build's Settings. Plan & build is the
// bundled App Constructor module: when it is not installed, the dialog says so
// and installs it first.

import { useEffect, useState } from "react";
import Alert from "react-bootstrap/Alert";
import Button from "react-bootstrap/Button";
import Form from "react-bootstrap/Form";
import Modal from "react-bootstrap/Modal";

import { navigate } from "../App";
import { api } from "../api";
import type { ListAgentsResponse } from "../client";
import { constructPath, constructorFrameworks } from "../appConstructor";
import { T, useT } from "../i18n";
import { onboardingEffects } from "../onboarding/effects";

/** The agent the dialog starts on: the first with the Plan & build skill
 * (`constructor`), else none, chosen later in Plan & build's Settings. */
export function initialAgent(agents: ListAgentsResponse): string {
  return agents.find((a) => a.traits.some((t) => t.trait === "constructor"))?.name ?? "";
}

/** The server's agents; one function, so the dialog loads them once. */
const listAgents = () => api.listAgents();

/** The frameworks Plan & build builds that this server has. */
const listFrameworks = async () => {
  const [modules, frameworks] = await Promise.all([api.listModules(), api.listFrameworks()]);
  return constructorFrameworks(modules, frameworks);
};

/** Whether the App Constructor module is there: still asking, installed,
 * missing, or not known (the modules could not be listed). */
export type ConstructorPresence = "checking" | "installed" | "missing" | "unknown";

export function FromDescriptionModal({
  onClose,
  loadAgents = listAgents,
  loadFrameworks = listFrameworks,
  create = onboardingEffects.constructApplication,
  installed = onboardingEffects.constructorInstalled,
  install = onboardingEffects.installConstructor,
}: {
  onClose: () => void;
  loadAgents?: () => Promise<ListAgentsResponse>;
  loadFrameworks?: () => Promise<{ name: string; label: string }[]>;
  create?: typeof onboardingEffects.constructApplication;
  installed?: typeof onboardingEffects.constructorInstalled;
  install?: typeof onboardingEffects.installConstructor;
}) {
  const { t } = useT();
  const [presence, setPresence] = useState<ConstructorPresence>("checking");
  useEffect(() => {
    let live = true;
    installed()
      .then((yes) => live && setPresence(yes ? "installed" : "missing"))
      .catch(() => live && setPresence("unknown"));
    return () => {
      live = false;
    };
  }, [installed]);
  // `undefined` while loading; `null` when they could not be loaded.
  const [agents, setAgents] = useState<ListAgentsResponse | null | undefined>(undefined);
  const [agent, setAgent] = useState("");
  useEffect(() => {
    let live = true;
    loadAgents()
      .then((list) => {
        if (!live) return;
        setAgents(list);
        setAgent(initialAgent(list));
      })
      .catch(() => live && setAgents(null));
    return () => {
      live = false;
    };
  }, [loadAgents]);
  // React until the list is loaded, and when loading it fails.
  const [frameworks, setFrameworks] = useState([{ name: "react", label: "React" }]);
  const [framework, setFramework] = useState("react");
  // Bumped after installing the module, which changes what it builds.
  const [frameworksLoad, setFrameworksLoad] = useState(0);
  useEffect(() => {
    let live = true;
    loadFrameworks()
      .then((list) => {
        if (!live || list.length === 0) return;
        setFrameworks(list);
        setFramework((current) => (list.some((f) => f.name === current) ? current : list[0].name));
      })
      .catch(() => {});
    return () => {
      live = false;
    };
    // React's rule (react-hooks/exhaustive-deps): an effect lists every prop it uses.
    // The prop never changes, so this runs on opening and after an install.
  }, [loadFrameworks, frameworksLoad]);
  const [name, setName] = useState("My application");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const installModule = async () => {
    setBusy(true);
    setError(null);
    try {
      await install();
      setPresence("installed");
      setFrameworksLoad((n) => n + 1);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const submit = async () => {
    setBusy(true);
    setError(null);
    try {
      const app = await create({ name: name.trim(), agent: agent || null, framework });
      onClose();
      navigate(constructPath(app.id));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setBusy(false);
    }
  };

  return (
    <Modal show onHide={onClose} centered>
      <Form
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        <Modal.Header closeButton>
          <Modal.Title>
            <T text="Application from a description" />
          </Modal.Title>
        </Modal.Header>
        <Modal.Body>
          <p className="text-secondary">
            <T text="Saltcorn creates the application and opens Plan & build, where you describe it in a few paragraphs. From that description it plans phases and builds them, one task at a time." />
          </p>
          {error && <Alert variant="danger">{error}</Alert>}
          {presence === "missing" && (
            <Alert variant="warning">
              <p>
                <T text="Plan & build comes with Saltcorn as the App Constructor module, which is not installed yet. Installing it adds its tables, the Plan & build screen on each React, Vue and React Native application, and the agents that plan and build." />
              </p>
              <Button variant="primary" onClick={() => void installModule()} disabled={busy}>
                {busy ? t("Installing the App Constructor…") : t("Install the App Constructor")}
              </Button>
            </Alert>
          )}
          {agents === null && (
            <Alert variant="danger">
              <T text="The agents could not be loaded." />
            </Alert>
          )}
          <Form.Group className="mb-3" controlId="from-description-name">
            <Form.Label>
              <T text="Application name" />
            </Form.Label>
            <Form.Control value={name} onChange={(e) => setName(e.target.value)} autoFocus />
          </Form.Group>
          <Form.Group className="mb-3" controlId="from-description-framework">
            <Form.Label>
              <T text="Framework" />
            </Form.Label>
            <Form.Select value={framework} onChange={(e) => setFramework(e.target.value)}>
              {frameworks.map((f) => (
                <option key={f.name} value={f.name}>
                  {f.label}
                </option>
              ))}
            </Form.Select>
            <Form.Text muted>
              <T text="React and Vue make web applications. React Native makes a phone app for Android and iOS, which also runs on the web." />
            </Form.Text>
          </Form.Group>
          {agents && (
            <Form.Group controlId="from-description-agent">
              <Form.Label>
                <T text="Agent for Plan & build" />
              </Form.Label>
              <Form.Select value={agent} onChange={(e) => setAgent(e.target.value)}>
                <option value="">{t("Choose later, in Plan & build's Settings")}</option>
                {agents.map((a) => (
                  <option key={a.id} value={a.name}>
                    {a.name}
                  </option>
                ))}
              </Form.Select>
              <Form.Text muted>
                <T text="The agent that plans the application and builds its data model. Plan & build's Settings can add the tools it needs." />{" "}
                <a href="#/agents/new" onClick={onClose}>
                  <T text="New agent" />
                </a>
              </Form.Text>
            </Form.Group>
          )}
        </Modal.Body>
        <Modal.Footer>
          <Button variant="secondary" onClick={onClose} disabled={busy}>
            <T text="Cancel" />
          </Button>
          <Button
            type="submit"
            variant="primary"
            disabled={
              busy ||
              presence === "missing" ||
              presence === "checking" ||
              name.trim() === ""
            }
          >
            {busy ? t("Creating…") : t("Create application")}
          </Button>
        </Modal.Footer>
      </Form>
    </Modal>
  );
}
