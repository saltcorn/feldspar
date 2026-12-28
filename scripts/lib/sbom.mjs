#!/usr/bin/env node
// The release's software bill of materials, as CycloneDX 1.5 JSON on stdout
// (TODO-security-monitoring SM4.6, docs/RELEASING.md §6).
//
//   node scripts/lib/sbom.mjs --repo DIR --version X.Y.Z [--tree DIR] [--python V]
//
// What it lists:
//   - every crate in Cargo.lock that comes from a registry or git (the
//     workspace's own crates, which have no source, are the release itself);
//   - the JavaScript in the UI bundles: each ui/*/package-lock.json's packages,
//     with `dev` set for what is only used to build them;
//   - the upstream code vendored into those bundles, as its README names it;
//   - in the release tree (--tree), the npm packages it carries
//     (ui/ide/node_modules) and the bundled CPython (--python) with the Python
//     packages installed into it.
// Only Node's standard library: it runs on the release machine with the npx
// the release needs anyway.

import { readFileSync, readdirSync, existsSync, statSync } from "node:fs";
import { join, basename } from "node:path";
import { createHash } from "node:crypto";

function args(argv) {
  const out = {};
  for (let i = 0; i < argv.length; i += 2) {
    const key = argv[i];
    if (!key.startsWith("--") || i + 1 >= argv.length) {
      throw new Error(`usage: sbom.mjs --repo DIR --version X.Y.Z [--tree DIR] [--python V]; got ${key}`);
    }
    out[key.slice(2)] = argv[i + 1];
  }
  if (!out.repo || !out.version) throw new Error("--repo and --version are needed");
  return out;
}

// Cargo.lock, by hand: `[[package]]` blocks of `key = "value"` lines.
export function cargoComponents(lock) {
  const components = [];
  for (const block of lock.split(/^\[\[package\]\]$/m).slice(1)) {
    const field = (name) => block.match(new RegExp(`^${name} = "([^"]*)"$`, "m"))?.[1];
    const name = field("name");
    const version = field("version");
    const source = field("source");
    if (!name || !version || !source) continue;
    const c = {
      type: "library",
      "bom-ref": `pkg:cargo/${name}@${version}`,
      name,
      version,
      purl: `pkg:cargo/${name}@${version}`,
    };
    const checksum = field("checksum");
    if (checksum) c.hashes = [{ alg: "SHA-256", content: checksum }];
    if (source.startsWith("git+")) {
      c.externalReferences = [{ type: "vcs", url: source.replace(/^git\+/, "") }];
    }
    components.push(c);
  }
  return components;
}

function npmPurl(name, version) {
  return `pkg:npm/${name.startsWith("@") ? `%40${name.slice(1)}` : name}@${version}`;
}

function npmComponent(name, version, extra = {}) {
  return {
    type: "library",
    "bom-ref": npmPurl(name, version),
    name,
    version,
    purl: npmPurl(name, version),
    ...extra,
  };
}

// A package-lock.json (lockfileVersion 2 or 3): `packages`, keyed by path.
export function lockComponents(lock, bundle) {
  const components = [];
  for (const [path, pkg] of Object.entries(lock.packages ?? {})) {
    if (!path || !pkg.version || pkg.link) continue;
    const name = pkg.name ?? path.slice(path.lastIndexOf("node_modules/") + "node_modules/".length);
    const properties = [{ name: "feldspar:bundle", value: bundle }];
    if (pkg.dev) properties.push({ name: "cdx:npm:package:development", value: "true" });
    const extra = { properties };
    const sha512 = pkg.integrity?.match(/^sha512-(.+)$/)?.[1];
    if (sha512) extra.hashes = [{ alg: "SHA-512", content: Buffer.from(sha512, "base64").toString("hex") }];
    if (pkg.license) extra.licenses = [{ license: { id: pkg.license } }];
    components.push(npmComponent(name, pkg.version, extra));
  }
  return components;
}

// What a README says was vendored: "Taken at **`@saltcorn/data` 1.7.0-alpha.1"
// or "from **Tabler v1.5.1**".
export function vendoredComponent(readme, bundle) {
  const taken = readme.match(/Taken at \*\*`(@?[^`]+)` ([0-9][^,*\s]*)/);
  if (taken) {
    return npmComponent(taken[1], taken[2], {
      properties: [{ name: "feldspar:vendored", value: bundle }],
    });
  }
  const tabler = readme.match(/\*\*Tabler v([0-9][^*\s]*)\*\*/);
  if (tabler) {
    return npmComponent("@tabler/core", tabler[1], {
      properties: [{ name: "feldspar:vendored", value: bundle }],
    });
  }
  return null;
}

function walk(dir, visit, depth = 0) {
  if (!existsSync(dir) || depth > 12) return;
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) {
      visit(path, entry.name);
      walk(path, visit, depth + 1);
    }
  }
}

// Each package directory under a node_modules, nested ones included.
function nodeModulesComponents(root, bundle) {
  const seen = new Map();
  walk(root, (path) => {
    if (basename(join(path, "..")) !== "node_modules" && !basename(join(path, "..")).startsWith("@")) return;
    const manifest = join(path, "package.json");
    if (!existsSync(manifest)) return;
    try {
      const pkg = JSON.parse(readFileSync(manifest, "utf8"));
      if (pkg.name && pkg.version) {
        seen.set(`${pkg.name}@${pkg.version}`, npmComponent(pkg.name, pkg.version, {
          properties: [{ name: "feldspar:installed", value: bundle }],
        }));
      }
    } catch {
      // A package.json that is not JSON (a test fixture inside a package).
    }
  });
  return [...seen.values()];
}

// The Python packages in the bundled interpreter: each *.dist-info's METADATA.
function pythonComponents(tree) {
  const components = [];
  const lib = join(tree, "python", "lib");
  if (!existsSync(lib)) return components;
  for (const py of readdirSync(lib).filter((d) => /^python3\.\d+$/.test(d))) {
    const site = join(lib, py, "site-packages");
    if (!existsSync(site)) continue;
    for (const info of readdirSync(site).filter((d) => d.endsWith(".dist-info"))) {
      const metadata = join(site, info, "METADATA");
      if (!existsSync(metadata)) continue;
      const text = readFileSync(metadata, "utf8");
      const name = text.match(/^Name: (.+)$/m)?.[1]?.trim();
      const version = text.match(/^Version: (.+)$/m)?.[1]?.trim();
      if (!name || !version) continue;
      const normal = name.toLowerCase().replace(/[-_.]+/g, "-");
      components.push({
        type: "library",
        "bom-ref": `pkg:pypi/${normal}@${version}`,
        name,
        version,
        purl: `pkg:pypi/${normal}@${version}`,
      });
    }
  }
  return components;
}

export function sbom({ repo, version, tree, python }) {
  const components = [];
  components.push(...cargoComponents(readFileSync(join(repo, "Cargo.lock"), "utf8")));
  const ui = join(repo, "ui");
  if (existsSync(ui)) {
    for (const bundle of readdirSync(ui).sort()) {
      const lock = join(ui, bundle, "package-lock.json");
      if (existsSync(lock)) components.push(...lockComponents(JSON.parse(readFileSync(lock, "utf8")), bundle));
      for (const readme of [join(ui, bundle, "vendor", "README.md")]) {
        if (existsSync(readme)) {
          const c = vendoredComponent(readFileSync(readme, "utf8"), bundle);
          if (c) components.push(c);
        }
      }
    }
    const tabler = join(ui, "admin", "src", "vendor", "tabler", "README.md");
    if (existsSync(tabler)) {
      const c = vendoredComponent(readFileSync(tabler, "utf8"), "admin");
      if (c) components.push(c);
    }
  }
  if (tree && statSync(tree, { throwIfNoEntry: false })?.isDirectory()) {
    components.push(...nodeModulesComponents(join(tree, "ui", "ide", "node_modules"), "ui/ide/node_modules"));
    if (python) {
      components.push({
        type: "application",
        "bom-ref": `pkg:generic/cpython@${python}`,
        name: "cpython",
        version: python,
        purl: `pkg:generic/cpython@${python}`,
        description: "python-build-standalone, bundled in python/",
      });
    }
    components.push(...pythonComponents(tree));
  }
  // One entry per bom-ref: the same package can be in two bundles' locks.
  const unique = new Map();
  for (const c of components) {
    const prior = unique.get(c["bom-ref"]);
    if (prior) {
      prior.properties = [...(prior.properties ?? []), ...(c.properties ?? [])];
    } else {
      unique.set(c["bom-ref"], c);
    }
  }
  const serial = createHash("sha256").update(`feldspar ${version}`).digest("hex");
  return {
    bomFormat: "CycloneDX",
    specVersion: "1.5",
    // Stable for a version, so two architectures' SBOMs name the same release.
    serialNumber: `urn:uuid:${serial.slice(0, 8)}-${serial.slice(8, 12)}-5${serial.slice(13, 16)}-8${serial.slice(17, 20)}-${serial.slice(20, 32)}`,
    version: 1,
    metadata: {
      timestamp: new Date().toISOString().replace(/\.\d+Z$/, "Z"),
      component: {
        type: "application",
        "bom-ref": `pkg:generic/feldspar@${version}`,
        name: "feldspar",
        version,
        purl: `pkg:generic/feldspar@${version}`,
      },
    },
    components: [...unique.values()],
  };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  try {
    process.stdout.write(`${JSON.stringify(sbom(args(process.argv.slice(2))), null, 2)}\n`);
  } catch (e) {
    process.stderr.write(`sbom: ${e.message}\n`);
    process.exit(1);
  }
}
