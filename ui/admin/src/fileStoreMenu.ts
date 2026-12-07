// What a file store's row in the store list offers, beyond Browse and Edit
// code: its actions menu.
//
// Like the settings form (`FileStoreForm.tsx`), this knows no backend by name.
// Everything it decides is read from what the store's backend declares:
//
//   - **Source control** is offered when the backend has instance operations
//     beyond those in the menu itself — the acts on a saved store (status, pull,
//     push, commit for a git store), which live on their own screen.
//   - **Menu operations** are the instance operations the backend flags `menu`
//     and that ask for no input: acts that change what the store *is*
//     ("Initialise git" on a local store), looked for beside the store rather
//     than among its settings.
//
// A module rather than inline in the screen so these decisions are testable
// without a browser (`fileStoreMenu.test.ts`).

import type { ListFileStoreBackendsResponse } from "./client";

type BackendInfo = ListFileStoreBackendsResponse[number];
export type OperationInfo = BackendInfo["operations"][number];

/** The operations a store's own screens run against the saved store: every
 * instance operation except those offered in the list's menu. */
export function instanceOperations(backend: BackendInfo | undefined): OperationInfo[] {
  return (backend?.operations ?? []).filter((op) => op.scope === "instance" && !op.menu);
}

/** The operations the list's menu runs directly: flagged `menu`, instance
 * scope, and with nothing to ask for — a menu item has nowhere to ask. */
export function menuOperations(backend: BackendInfo | undefined): OperationInfo[] {
  return (backend?.operations ?? []).filter(
    (op) => op.scope === "instance" && op.menu && op.input_spec.length === 0,
  );
}

/** Whether a store gets a Source control screen. */
export function hasSourceControl(backend: BackendInfo | undefined): boolean {
  return instanceOperations(backend).length > 0;
}

/** The Source control screen's address for a saved store. */
export function sourceControlHref(storeId: string): string {
  return `#/file-stores/${encodeURIComponent(storeId)}/source-control`;
}

/** The settings screen's address for a saved store. */
export function settingsHref(storeId: string): string {
  return `#/file-stores/${encodeURIComponent(storeId)}/edit`;
}
