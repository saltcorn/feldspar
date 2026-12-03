// An in-memory `ctx.files` for the module's tests: the four functions of a module's file surface
// (§15.1d) — `write` (a string, bytes, or a stream of them), `read` (whole, or `{ offset, length }`),
// `stat` and `remove` — over the module's own areas only, as the server allows: the stores and
// folders its declared file fields name. Every read is counted in `reads`, with its length, so a
// test can see a film was never read whole.

import { createRequire } from "node:module";
const require = createRequire(import.meta.url);
const { tables } = require("../tables.js");

const areas = tables.flatMap((t) => t.fields.filter((f) => f.file_store).map((f) => ({ store: f.file_store, folder: f.file_folder || "" })));

const norm = (path) =>
  String(path)
    .split("/")
    .filter((s) => s !== "" && s !== ".")
    .join("/");

export function fakeFiles() {
  const stored = new Map();
  const reads = [];
  const allowed = (store, path) => {
    const p = norm(path);
    if (p.split("/").includes("..")) throw new Error(`${path} leaves the file store`);
    if (!areas.some((a) => a.store === store && (a.folder === "" || p.startsWith(`${a.folder}/`)))) {
      throw new Error(`the module may keep files only where its declared file fields do: ${areas.map((a) => `${a.store}:${a.folder}/`).join(", ")}`);
    }
    return `${store}:${p}`;
  };
  const bytesOf = (piece) => (typeof piece === "string" ? Buffer.from(piece, "utf8") : Buffer.from(piece.buffer ? new Uint8Array(piece.buffer, piece.byteOffset, piece.byteLength) : piece));
  return {
    stored,
    reads,
    /** Put a file in the store as an admin's upload would. */
    put(store, path, bytes) {
      stored.set(allowed(store, path), { bytes: Buffer.from(bytes), meta: {} });
      return norm(path);
    },
    get(store, path) {
      return stored.get(`${store}:${norm(path)}`)?.bytes || null;
    },
    async write(store, path, data, options = {}) {
      const key = allowed(store, path);
      let bytes;
      if (data && typeof data === "object" && !ArrayBuffer.isView(data) && !(data instanceof ArrayBuffer) && (data[Symbol.asyncIterator] || data[Symbol.iterator])) {
        const parts = [];
        for await (const chunk of data) parts.push(bytesOf(chunk));
        bytes = Buffer.concat(parts);
      } else bytes = bytesOf(data);
      stored.set(key, { bytes, meta: { ...options } });
      return norm(path);
    },
    async read(store, path, options = {}) {
      const file = stored.get(allowed(store, path));
      if (!file) throw new Error(`${JSON.stringify(norm(path))} does not exist in file store ${store}`);
      const from = options.offset ?? 0;
      const end = options.length == null ? file.bytes.length : Math.min(file.bytes.length, from + options.length);
      reads.push({ path: norm(path), offset: from, length: end - from });
      const out = Buffer.from(file.bytes.subarray(from, end));
      return options.encoding ? out.toString(options.encoding) : out;
    },
    async stat(store, path) {
      const file = stored.get(allowed(store, path));
      return file ? { size: file.bytes.length, isDirectory: false } : null;
    },
    async remove(store, path) {
      return stored.delete(allowed(store, path));
    },
  };
}
