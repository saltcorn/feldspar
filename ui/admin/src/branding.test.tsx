// The admin UI's branding: the default when nothing is set, each half on its
// own, the tab title following the name, and the checks made before an upload.

import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";

import {
  BrandIcon,
  BrandName,
  MAX_ICON_BYTES,
  applyBrandingTitle,
  iconFileProblem,
  normaliseBranding,
  readFileAsBase64,
} from "./branding";
import { documentTitle } from "./documentTitle";

const mark = (b: Parameters<typeof normaliseBranding>[0]) => {
  const branding = normaliseBranding(b);
  return renderToStaticMarkup(
    <>
      <BrandIcon branding={branding} />
      <BrandName branding={branding} />
    </>,
  );
};

describe("branding", () => {
  afterEach(() => applyBrandingTitle(normaliseBranding(null)));

  it("is Saltcorn Feldspar when nothing is set, or the server says nothing", () => {
    for (const b of [null, undefined, {}, { name: "  ", icon_url: "" }]) {
      const html = mark(b);
      expect(html).toContain("saltcorn-label");
      expect(html).toContain("Feldspar");
      expect(html).toContain('alt="Saltcorn"');
    }
  });

  it("shows a configured name and icon, each on its own", () => {
    const named = mark({ name: " Acme Ops ", icon_url: null });
    expect(named).toContain('<div class="brand-name">Acme Ops</div>');
    expect(named).not.toContain("feldspar-label");
    expect(named).toContain('alt="Saltcorn"');

    const icon = mark({ name: null, icon_url: "/_feldspar/branding/icon?v=ab12" });
    expect(icon).toContain('src="/_feldspar/branding/icon?v=ab12"');
    expect(icon).toContain("feldspar-label");
  });

  it("puts the name in the browser tab", () => {
    applyBrandingTitle(normaliseBranding({ name: "Acme Ops", icon_url: null }));
    expect(documentTitle("Tables")).toBe("Tables · Acme Ops");
    expect(documentTitle("")).toBe("Acme Ops");
    applyBrandingTitle(normaliseBranding(null));
    expect(documentTitle("Tables")).toBe("Tables · Saltcorn");
  });

  it("refuses an icon the server would, before sending it", () => {
    const t = (text: string, args: Record<string, string | number> = {}) =>
      text.replace(/\{(\w+)\}/g, (_, name) => String(args[name]));
    expect(iconFileProblem({ size: 1000, type: "image/png" }, t)).toBeNull();
    expect(iconFileProblem({ size: 1000, type: "image/svg+xml" }, t)).toBeNull();
    // A browser that does not know the type leaves it to the server.
    expect(iconFileProblem({ size: 1000, type: "" }, t)).toBeNull();
    expect(iconFileProblem({ size: 0, type: "image/png" }, t)).toMatch(/empty/);
    expect(iconFileProblem({ size: MAX_ICON_BYTES + 1, type: "image/png" }, t)).toBe(
      "The icon is 257 KiB; the most an icon may be is 256 KiB.",
    );
    expect(iconFileProblem({ size: 1000, type: "application/pdf" }, t)).not.toBeNull();
  });

  it("reads a file as base64", async () => {
    const bytes = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0, 255]);
    expect(await readFileAsBase64(new Blob([bytes]))).toBe("iVBORwD/");
  });
});
