// The admin UI's branding (Settings → System): the name and icon at the top of
// the sidebar and on the sign-in page, in place of the Saltcorn Feldspar mark.
//
// The server says what they are in `authStatus`, the call the SPA makes before
// it renders anything — the sign-in page shows them too, to somebody not yet
// signed in. The Branding card changes them and hands the answer to
// `setBranding`, so the sidebar follows without a reload.
//
// Unset, each half is the default on its own: a name with no icon is the name
// beside the Saltcorn mark, an icon with no name is the icon beside the
// wordmark.

import { createContext, useContext } from "react";

import type { AuthStatusResponse } from "./client";
import { setProductTitle } from "./documentTitle";
import { T } from "./i18n";
import { SaltcornLogo } from "./icons";

export type Branding = AuthStatusResponse["branding"];

/** The default: the Saltcorn Feldspar mark and wordmark. */
export const DEFAULT_BRANDING: Branding = { name: null, icon_url: null };

type BrandingState = {
  branding: Branding;
  setBranding: (branding: Branding) => void;
};

const BrandingContext = createContext<BrandingState>({
  branding: DEFAULT_BRANDING,
  setBranding: () => {},
});

export const BrandingProvider = BrandingContext.Provider;

export function useBranding(): BrandingState {
  return useContext(BrandingContext);
}

/** The branding with a missing or blank half made the default's — what a
 * server from before branding (no `branding` at all) or a blank name means. */
export function normaliseBranding(branding: Partial<Branding> | null | undefined): Branding {
  const name = branding?.name?.trim();
  return {
    name: name ? name : null,
    icon_url: branding?.icon_url || null,
  };
}

/** Keep the browser tab's product name in step with the branding. */
export function applyBrandingTitle(branding: Branding): void {
  setProductTitle(branding.name ?? null);
}

/** The icon: the uploaded one, or the Saltcorn mark. */
export function BrandIcon({
  branding,
  className,
}: {
  branding: Branding;
  className?: string;
}) {
  if (!branding.icon_url) return <SaltcornLogo className={className} />;
  return (
    <img
      src={branding.icon_url}
      // Decorative: the name beside it says what it is.
      alt=""
      className={className ? `navbar-brand-image ${className}` : "navbar-brand-image"}
    />
  );
}

/** The name: the configured one on one line, or the two-line wordmark. The
 * classes are the ones `admin.css` styles for the sidebar and sign-in page. */
export function BrandName({ branding }: { branding: Branding }) {
  if (branding.name) return <div className="brand-name">{branding.name}</div>;
  return (
    <>
      <div className="saltcorn-label">
        <T text="Saltcorn" />
      </div>
      <div className="feldspar-label">
        <T text="Feldspar" />
      </div>
    </>
  );
}

/** The longest name the server takes (`MAX_BRAND_NAME_CHARS`). */
export const MAX_NAME_CHARS = 60;
/** The largest icon the server takes (`MAX_BRAND_ICON_BYTES`). */
export const MAX_ICON_BYTES = 256 * 1024;
/** What the file picker offers: the types the server accepts. */
export const ICON_ACCEPT = "image/png,image/jpeg,image/gif,image/webp,image/svg+xml";

/** Why `file` cannot be the icon, as a message for `t()` — or `null` when it
 * may be sent. The server reads the type from the bytes and checks again; this
 * only saves sending a file it would refuse. */
export function iconFileProblem(file: {
  size: number;
  type: string;
}): { message: string; args?: Record<string, string | number> } | null {
  if (file.size === 0) return { message: "The icon is empty." };
  if (file.size > MAX_ICON_BYTES) {
    return {
      message: "The icon is {size} KiB; the most an icon may be is {max} KiB.",
      args: { size: Math.ceil(file.size / 1024), max: MAX_ICON_BYTES / 1024 },
    };
  }
  if (file.type && !ICON_ACCEPT.split(",").includes(file.type)) {
    return { message: "The icon must be a PNG, JPEG, GIF, WebP or SVG image." };
  }
  return null;
}

/** `file`'s bytes as base64, the shape `setBrandIcon` takes. */
export async function readFileAsBase64(file: Blob): Promise<string> {
  const bytes = new Uint8Array(await file.arrayBuffer());
  let binary = "";
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(binary);
}
