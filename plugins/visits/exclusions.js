// **Exclusions** (TODO-web-analytics WA2.5): paths and addresses whose beacons are not counted — an
// application's admin pages, the office's own address.
//
// Paths are one per line, `*` matching anything (`/admin/*`, `*/preview`), against the path alone.
// Addresses are one per line: an IPv4 or IPv6 address, or a CIDR block (`10.0.0.0/8`, `2001:db8::/32`).

"use strict";

/** The non-empty, non-comment lines of a textarea setting. */
function lines(text) {
  return String(text || "")
    .split(/\r?\n/)
    .map((l) => l.replace(/#.*/, "").trim())
    .filter(Boolean);
}

/** A path pattern as a regular expression: `*` is anything, everything else is itself. */
function pathPattern(pattern) {
  const escaped = pattern.split("*").map((part) => part.replace(/[.+?^${}()|[\]\\]/g, "\\$&"));
  return new RegExp(`^${escaped.join(".*")}$`);
}

/** An address as a big integer and its width in bits, or null if it is not one. */
function parseAddress(text) {
  const value = String(text || "").trim().replace(/^\[|\]$/g, "");
  // An IPv4-mapped IPv6 address is the IPv4 address it maps.
  const mapped = /^::ffff:(\d+\.\d+\.\d+\.\d+)$/i.exec(value);
  if (mapped) return parseAddress(mapped[1]);
  const v4 = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/.exec(value);
  if (v4) {
    const parts = v4.slice(1).map(Number);
    if (parts.some((p) => p > 255)) return null;
    return { bits: 32, n: parts.reduce((acc, p) => (acc << 8n) | BigInt(p), 0n) };
  }
  if (!/^[0-9a-f:]+$/i.test(value) || !value.includes(":")) return null;
  const halves = value.split("::");
  if (halves.length > 2) return null;
  const groups = (half) => (half ? half.split(":") : []);
  const head = groups(halves[0]);
  const tail = halves.length === 2 ? groups(halves[1]) : [];
  const missing = 8 - head.length - tail.length;
  if (halves.length === 1 ? missing !== 0 : missing < 1) return null;
  const all = [...head, ...Array(halves.length === 2 ? missing : 0).fill("0"), ...tail];
  if (all.some((g) => !/^[0-9a-f]{1,4}$/i.test(g))) return null;
  return { bits: 128, n: all.reduce((acc, g) => (acc << 16n) | BigInt(parseInt(g, 16)), 0n) };
}

/** An address or CIDR block, or null. */
function parseBlock(text) {
  const [addr, len] = String(text).split("/");
  const parsed = parseAddress(addr);
  if (!parsed) return null;
  const prefix = len === undefined ? parsed.bits : Number(len);
  if (!Number.isInteger(prefix) || prefix < 0 || prefix > parsed.bits) return null;
  return { ...parsed, prefix };
}

/** Whether `address` is in `block`. */
function inBlock(address, block) {
  if (!address || address.bits !== block.bits) return false;
  const shift = BigInt(block.bits - block.prefix);
  return address.n >> shift === block.n >> shift;
}

/** The exclusions the settings name, read once per distinct text, and the lines that are neither
 * a path nor an address. */
let cached = { key: undefined, value: null };
function exclusionsOf(configuration) {
  const settings = configuration || {};
  const key = `${settings.exclude_paths || ""}\u0000${settings.exclude_ips || ""}`;
  if (cached.key === key && cached.value) return cached.value;
  const issues = [];
  const paths = lines(settings.exclude_paths).map((p) => {
    if (!p.startsWith("/") && !p.startsWith("*")) issues.push(`the excluded path "${p}" does not start with / or *`);
    return pathPattern(p);
  });
  const blocks = [];
  for (const line of lines(settings.exclude_ips)) {
    const block = parseBlock(line);
    if (block) blocks.push(block);
    else issues.push(`"${line}" is not an IP address or a CIDR block`);
  }
  cached = { key, value: { paths, blocks, issues } };
  return cached.value;
}

/** Whether a beacon for `path` from `ip` is excluded by the settings. */
function excluded(configuration, { path, ip }) {
  const { paths, blocks } = exclusionsOf(configuration);
  if (path && paths.some((re) => re.test(path))) return true;
  if (ip && blocks.length) {
    const address = parseAddress(ip);
    if (blocks.some((b) => inBlock(address, b))) return true;
  }
  return false;
}

module.exports = { lines, pathPattern, parseAddress, parseBlock, inBlock, exclusionsOf, excluded };
