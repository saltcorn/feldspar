// A saved store's Source control screen: the operations its backend runs on a
// saved store — for a git store the VS Code-style panel (status, stage, commit,
// pull, push) — on a screen of their own, reached from the store list's menu
// and from the settings screen's header.
//
// The card itself is `InstanceOperations` from `FileStoreForm.tsx`, unchanged:
// it still decides from what the backend *answers* whether to draw a
// source-control panel or a column of buttons, so this screen knows no backend
// by name either. Operations the backend flags for the list's menu are left
// out — they are offered there (`fileStoreMenu.ts`).

import { useEffect, useState } from "react";
import Alert from "react-bootstrap/Alert";
import Button from "react-bootstrap/Button";
import Spinner from "react-bootstrap/Spinner";

import { api } from "../api";
import type { ListFileStoreBackendsResponse, ListFileStoresResponse } from "../client";
import { navigate } from "../App";
import { fileStoresCrumbs } from "../breadcrumbs";
import { instanceOperations, settingsHref } from "../fileStoreMenu";
import { IconArrowLeft } from "../icons";
import { PageBody, PageHeader } from "../layout";
import { T, useT } from "../i18n";
import { InstanceOperations } from "./FileStoreForm";

type BackendInfo = ListFileStoreBackendsResponse[number];
type StoreItem = ListFileStoresResponse[number];

export function FileStoreSourceControl({ storeId }: { storeId: string }) {
  const { t } = useT();
  const [store, setStore] = useState<StoreItem | null>(null);
  const [backend, setBackend] = useState<BackendInfo | undefined>(undefined);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    const run = async () => {
      try {
        const [stores, backends] = await Promise.all([
          api.listFileStores(),
          api.listFileStoreBackends(),
        ]);
        const found = stores.find((s) => s.id === storeId);
        if (cancelled) return;
        if (!found) {
          setError(t("That file store no longer exists."));
          return;
        }
        setStore(found);
        setBackend(backends.find((b) => b.name === found.backend));
      } catch {
        if (!cancelled) setError(t("Could not load the file store."));
      }
    };
    void run();
    return () => {
      cancelled = true;
    };
  }, [storeId, t]);

  if (error) {
    return (
      <PageBody>
        <Alert variant="danger">{error}</Alert>
      </PageBody>
    );
  }
  if (!store) {
    return (
      <PageBody>
        <div className="text-center py-5">
          <Spinner animation="border" role="status" />
        </div>
      </PageBody>
    );
  }

  const operations = instanceOperations(backend);
  return (
    <>
      <PageHeader
        crumbs={[...fileStoresCrumbs(t), { label: store.name, href: settingsHref(storeId) }]}
        title={t("Source control")}
        actions={
          <div className="btn-list">
            <Button variant="outline-secondary" href={settingsHref(storeId)}>
              <T text="Settings" />
            </Button>
            <Button variant="outline-secondary" onClick={() => navigate("/file-stores")}>
              <IconArrowLeft className="icon-2" />
              <T text="Back" />
            </Button>
          </div>
        }
      />
      <PageBody>
        {operations.length === 0 ? (
          <p className="text-muted">
            <T text="This store has no source control." />
          </p>
        ) : (
          <InstanceOperations storeId={storeId} storeName={store.name} operations={operations} />
        )}
      </PageBody>
    </>
  );
}
