// What Settings → System's PDF seal card works out from the keys the server
// lists (`listPdfSealKeys`, TODO-pdf PD4.3): which one seals now, and what to
// say about its certificate.

import type { ListPdfSealKeysResponse } from "./client";

export type SealKey = ListPdfSealKeysResponse["keys"][number];

/** The key documents are sealed with now: the newest one not retired. */
export function liveKey(keys: SealKey[]): SealKey | undefined {
  return keys
    .filter((k) => !k.retired_at)
    .sort((a, b) => b.created_at.localeCompare(a.created_at))[0];
}

/** The keys that seal no more, newest first. */
export function retiredKeys(keys: SealKey[]): SealKey[] {
  return keys
    .filter((k) => !!k.retired_at)
    .sort((a, b) => (b.retired_at ?? "").localeCompare(a.retired_at ?? ""));
}

/** How a certificate's dates stand on `now`. */
export function validity(key: SealKey, now: Date): "valid" | "expiring" | "expired" {
  const end = new Date(key.certificate.not_after).getTime();
  if (end <= now.getTime()) return "expired";
  const ninetyDays = 90 * 24 * 60 * 60 * 1000;
  return end - now.getTime() < ninetyDays ? "expiring" : "valid";
}

/** A fingerprint as readers show one: upper-case pairs, colon-separated. */
export function fingerprint(sha256: string): string {
  return (sha256.toUpperCase().match(/.{1,2}/g) ?? []).join(":");
}

/** The largest PKCS#12 file the card sends: a key and a chain are a few KiB. */
export const MAX_PKCS12_BYTES = 64 * 1024;

/** Why a chosen file will not be sent, or null. */
export function pkcs12Problem(file: { name: string; size: number }): string | null {
  if (file.size === 0) return "The file is empty.";
  if (file.size > MAX_PKCS12_BYTES) {
    return "This file is too large for a PKCS#12 key and certificate (at most 64 KiB).";
  }
  return null;
}
