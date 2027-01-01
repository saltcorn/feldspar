// The **type declarations** the code editor reads: `db`, its fluent chain, and
// the event's own bindings, as TypeScript.
//
// A `run_js_code` body is edited in Monaco (`CodeEditor.tsx`), and an editor
// with no types is a text area with brackets: completions are the point. So the
// editor is handed an ambient `.d.ts` describing exactly what a code body can
// reach — `db.invoices.where(…).rows()`, `row`, `old`, `user`, `payload` — with
// this server's own tables and columns in it.
//
// **The declarations are built in the browser, from the catalog the admin UI
// already reads.** The alternative was a server endpoint emitting the same text,
// which is the better home for it the moment a second consumer appears (a
// non-JavaScript adapter, §15). Today there is one consumer, and building it here
// costs no endpoint, no schema and no generated-client churn — while `listTables`
// and `listFields` are already the API this screen uses.
//
// The shape of the chain is the other half, and it is a **transcription** of
// `sc-expr`'s `DB_PRELUDE` (the JavaScript that implements `db`), the operators
// `sc-api`'s filter module accepts, and the results `sc-api::code_host` returns.
// Those live in Rust and this is a copy of what they do, so it can be *close* to
// correct and not provably so; the comments below name what each part is a copy
// of. Nothing type-checks against it — the editor reports no diagnostics on a
// body (see `CodeEditor.tsx`) — so a declaration that drifts costs a wrong
// completion, never a refused save.

import { api } from "./api";

/** One column of a table, as the declarations need it. */
export type ColumnInfo = {
  name: string;
  /** The catalog's type name (`text`, `int`, a rich type's name). */
  type: string;
  /** The SQL type, which a rich type falls back to. */
  sqlType: string;
  /** Whether a write must supply it — what makes it non-optional on an insert. */
  required: boolean;
  /** The table a key field points at, for the `Ⱶ` join columns. */
  keyTo?: string;
};

/** One table: its name and its columns. */
export type TableInfo = { name: string; columns: ColumnInfo[] };

/** One function a module supplies, as `listModules` describes it. */
export type ModuleFunctionInfo = {
  /** The package that supplies it. */
  module: string;
  /** The function's own name, v1's and unqualified. */
  name: string;
  /** The module's one-line description, or "". */
  description: string;
  /** v1's own `isAsync`. It decides nothing about the call — everything crosses
   * the host seam awaited — but it is what the module said, and a signature
   * that says otherwise would be a lie about the module. */
  isAsync: boolean;
  /** The declared signature, when the module declared one. */
  arguments: { name: string; type: string | null }[];
};

/** What the screen knows about the event a body will run in.
 *
 * `table` is the trigger's table (a row event) and `undefined` for every kind
 * that has no row — which is exactly the difference between `row` being declared
 * and not being declared at all, because that is the difference in the sandbox
 * (`run_js_code`'s `bindings`: naming `row` in a `login` body is a
 * `ReferenceError`, not a null).
 *
 * `run` says the body is a **workflow step**, which is the same difference for
 * `context`: a step is bound the run so far and a trigger's own body is bound
 * nothing at all.
 *
 * `request` says the body is an application's **custom query** (§13.4): it has
 * no event, so no `payload`, and is bound the request as `body`, `query` and
 * `request`. `bytes` says its body is the raw request body (TODO F2.9).
 *
 * `library` says the code is a **code library** (TODO F3): it is bound
 * `exports` and `module` to export through, and the importing run's handles and
 * `user` — but no event and no request, which are the importer's. */
export type CodeScope = {
  table?: string;
  event?: string;
  run?: boolean;
  request?: boolean;
  bytes?: boolean;
  library?: boolean;
};

/** The join separator between a key field and a column of the table it points
 * at (`customerⱵemail`) — `sc_expr::JOIN`. */
const JOIN = "Ⱶ";

/** The TypeScript type a column's values arrive as, over the JSON boundary.
 *
 * Rich types are not enumerated: they are stored as one of the basic types and
 * the SQL type is what says which, so an unknown type name falls through to the
 * column's `sql_type` and then to `unknown` — a wrong-but-quiet `unknown` being
 * better in an editor than a confidently wrong `string`. */
export function columnType(column: ColumnInfo): string {
  const scalar = (name: string): string | null => {
    switch (name) {
      case "bool":
      case "boolean":
        return "boolean";
      case "int":
      case "integer":
      case "bigint":
      case "smallint":
      case "float":
      case "double precision":
      case "real":
        return "number";
      // A decimal crosses as a string: it is exact, and a JavaScript number is
      // not. Same for the date/time family, which arrive as ISO strings.
      case "decimal":
      case "numeric":
      case "text":
      case "uuid":
      case "date":
      case "time":
      case "timestamp":
      case "timestamptz":
      case "character varying":
        return "string";
      case "json":
      case "jsonb":
        return "unknown";
      default:
        return null;
    }
  };
  const type = scalar(column.type) ?? scalar(column.sqlType) ?? "unknown";
  return column.required ? type : `${type} | null`;
}

/** A TypeScript identifier for a table's generated interfaces (`order_lines` →
 * `OrderLines`). Two tables cannot collide: a name that is not already unique
 * keeps enough of itself to stay so, because non-identifier characters become
 * `_` rather than being dropped. */
export function typeName(table: string): string {
  const cleaned = table.replace(/[^A-Za-z0-9_]/g, "_");
  const camel = cleaned
    .split("_")
    .map((part) => (part === "" ? "_" : part[0].toUpperCase() + part.slice(1)))
    .join("");
  return /^[A-Za-z]/.test(camel) ? camel : `T${camel}`;
}

/** How a property name is written in an interface: bare when it is an
 * identifier, quoted otherwise — which every `Ⱶ` join column is. */
function propertyKey(name: string): string {
  return /^[A-Za-z_$][A-Za-z0-9_$]*$/.test(name) ? name : JSON.stringify(name);
}

/** A string literal, for the column unions. */
function literal(value: string): string {
  return JSON.stringify(value);
}

/** Every column name a query on `table` may name: its own columns, plus one
 * `keyⱵcolumn` per column of each table its key fields point at.
 *
 * One level deep on purpose. The server resolves a path of any length
 * (`join_path_expr`), but the completions that matter are the first hop, and
 * every further hop multiplies the union by another table's width. */
export function columnNames(table: TableInfo, tables: TableInfo[]): string[] {
  const names = table.columns.map((c) => c.name);
  for (const column of table.columns) {
    const target = tables.find((t) => t.name === column.keyTo);
    if (!target) continue;
    for (const far of target.columns) names.push(`${column.name}${JOIN}${far.name}`);
  }
  return names;
}

/** The part of the declarations that is the same on every server: the value
 * types, the filter DSL, and the chain itself.
 *
 * Transcribed from `sc-expr`'s `DB_PRELUDE` (which methods exist and what they
 * return), `sc_api::filter::OPERATORS` (the comparisons), and
 * `sc_api::code_host` (the shape a write answers with). */
export function chainDeclarations(): string {
  return `/** A value a column can hold, as it crosses into the sandbox. */
type ScValue = string | number | boolean | null;

/** One row, when its columns are not known ahead of time.
 *
 * \`any\` rather than \`unknown\` wherever a value is genuinely undeclared —
 * here, in the open end of a row interface, in \`user\`'s other columns and in
 * \`payload\`. Nothing declares what a sender put in a payload or what an alias
 * in a \`.select()\` produced, and \`unknown\` would state that by making every
 * ordinary use of it (\`payload.today\` inside a comparison) an error. The
 * editor reports no errors, so what this really decides is whether hovering one
 * says something useful; "not declared" is the true answer either way. */
type ScRow = Record<string, any>;

/** A comparison on one column. The operators are the ones every Saltcorn
 * surface speaks — a REST query string, an agent's tool, this chain. */
interface ScCompare {
  eq?: ScValue;
  ne?: ScValue;
  gt?: ScValue;
  gte?: ScValue;
  lt?: ScValue;
  lte?: ScValue;
  in?: ScValue[];
  nin?: ScValue[];
  /** SQL \`LIKE\` pattern: \`%\` is any run of characters. */
  like?: string;
  /** \`LIKE\`, ignoring case. */
  ilike?: string;
  is_null?: boolean;
}

/** What \`.where()\` takes: the object DSL, or a formula written as a string
 * (\`"pages > 200 && !paid"\`). Both mean the same predicate. */
type ScWhere<Col extends string> =
  | string
  | ({ [K in Col]?: ScValue | ScCompare } & {
      and?: ScWhere<Col>[];
      or?: ScWhere<Col>[];
      not?: ScWhere<Col>;
      /** The formula spelling, inside an object. */
      formula?: string;
    });

/** What \`.select()\` takes: a column name (or \`keyⱵcolumn\` join path), or an
 * object of alias → formula, which is how a computed or aggregated column
 * (\`{ chased: "remindersↃinvoice.length" }\`) is asked for. */
type ScProjection<Col extends string> = Col | Record<string, string>;

/** What a bulk \`.update()\` or \`.delete()\` answers: how many rows, and which. */
interface ScWriteResult {
  updated?: number;
  deleted?: number;
  ids: ScValue[];
}

/** A query over one table. Every chain method is pure, synchronous and returns
 * a new query; the **terminals** below execute, each one sending a single
 * statement and answering a **promise** — so \`await\` goes at the front of a
 * whole chain, never inside one, and \`.iter()\` is walked with \`for await\`.
 *
 * Bounded, and the bounds are named errors rather than truncations: 1000 rows
 * per read, 200 database calls per run, and the trigger's \`timeout_ms\` wall
 * clock. */
interface ScQuery<Row, Col extends string> {
  /** Narrow the rows. Repeated calls are ANDed. */
  where(condition: ScWhere<Col>): ScQuery<Row, Col>;
  /** Choose the columns, instead of the whole row. */
  select(...columns: ScProjection<Col>[]): ScQuery<Row, Col>;
  /** Order by a column, ascending unless told otherwise. */
  orderBy(field: Col, direction?: "asc" | "desc"): ScQuery<Row, Col>;
  groupBy(...fields: Col[]): ScQuery<Row, Col>;
  limit(n: number): ScQuery<Row, Col>;
  offset(n: number): ScQuery<Row, Col>;
  /** Run what follows as the person who caused the event — or, given an id or a
   * user row, as that user, which is allowed only when they hold no more
   * authority than whoever caused the run: their ownership rule decides every
   * row, and a write they may not make is a catchable error. */
  asUser(user?: string | { id: string }): ScQuery<Row, Col>;
  /** Run what follows as the server (the default). */
  asAdmin(): ScQuery<Row, Col>;
  /** Make this query's write **an import**: it sets \`sc.import = '1'\` for an
   * application's own audit triggers, and row history shows it as one. */
  asImport(): ScQuery<Row, Col>;

  /** The matching rows. Every terminal answers a promise: \`await\` it. */
  rows(): Promise<Row[]>;
  /** The matching rows, **streamed**: one batch is read at a time, so a body can
   * walk a table far larger than the 1000 rows \`.rows()\` may answer.
   *
   * \`\`\`js
   * for await (const invoice of db.invoices.where({ paid: false }).iter()) { … }
   * \`\`\`
   *
   * Each batch is one database call and counts against the run's budget, and
   * stopping early (a \`break\`, a \`return\`) reads nothing further. The primary
   * key is added to whatever this query orders by, so no batch boundary can skip
   * or repeat a row — which means \`.orderBy()\` must name a column or a
   * \`keyⱵcolumn\` path, never an expression, and that batches are separate
   * statements rather than one snapshot: a row whose **sort key** the loop
   * changes may be seen twice or not at all. A \`.limit()\` bounds the iteration;
   * \`iter(n)\` sets how many rows a batch reads. */
  iter(batchSize?: number): AsyncIterableIterator<Row>;
  /** The first matching row, or null. */
  first(): Promise<Row | null>;
  /** The row with this primary key, or null. */
  get(pk: ScValue): Promise<Row | null>;
  exists(): Promise<boolean>;
  count(): Promise<number>;
  sum(field: Col): Promise<number | null>;
  avg(field: Col): Promise<number | null>;
  min(field: Col): Promise<ScValue>;
  max(field: Col): Promise<ScValue>;

  /** Insert a row and return it as stored — coerced, calculated columns filled
   * in, and the table's own triggers fired. */
  insert(values: Partial<Row>): Promise<Row>;
  insert(values: Partial<Row>[]): Promise<Row[]>;
  /** Update every row the \`.where()\` matched. A \`.where()\` is required: an
   * omitted one would rewrite the table. */
  update(values: Partial<Row>): Promise<ScWriteResult>;
  /** Delete every row the \`.where()\` matched. A \`.where()\` is required. */
  delete(): Promise<ScWriteResult>;
}

/** A query over a table named at runtime, whose columns are therefore not
 * known here. */
type ScAnyQuery = ScQuery<ScRow, string>;

/** \`db.sql()\`'s third argument. An object rather than a flag so what it can
 * say may grow without the call changing shape. */
interface ScSqlOptions {
  /** Run the statement as the person who caused the event, rather than as the
   * server: the caller's role and user are what row-level security reads. */
  asUser?: boolean;
  /** Answer a Postgres array (\`array_agg(…)\`, a \`text[]\` column) as an array.
   * Without it, it is the database's text of it: \`"{1,2}"\`. */
  arrays?: boolean;
}

/** The signed-in person who caused the event, or null.
 *
 * \`id\` and \`role\` are always there; every other column of the users table
 * comes with them. */
interface ScUser {
  id: string;
  role: number;
  email?: string;
  [column: string]: any;
}

/** Request and response headers, as the web API has them. */
declare class ScHeaders {
  constructor(init?: Record<string, string> | [string, string][] | ScHeaders);
  /** Every value under this name, joined with \`", "\` — or null. */
  get(name: string): string | null;
  has(name: string): boolean;
  /** Replace whatever this name had. */
  set(name: string, value: string): void;
  /** Add another value under this name, leaving any others. */
  append(name: string, value: string): void;
  delete(name: string): void;
  forEach(each: (value: string, name: string, headers: ScHeaders) => void, thisArg?: any): void;
  entries(): IterableIterator<[string, string]>;
  keys(): IterableIterator<string>;
  values(): IterableIterator<string>;
  [Symbol.iterator](): IterableIterator<[string, string]>;
}

/** What \`fetch\` answers with.
 *
 * A status the endpoint did not like is **not** an error: \`ok\` is false and
 * nothing throws, exactly as in a browser. The body is read once — \`clone()\`
 * first if two readers need it. */
declare class ScResponse {
  readonly ok: boolean;
  readonly status: number;
  readonly statusText: string;
  /** The URL that answered, which differs from the one asked for after a
   * redirect. */
  readonly url: string;
  readonly redirected: boolean;
  readonly headers: ScHeaders;
  readonly bodyUsed: boolean;
  readonly type: string;
  text(): Promise<string>;
  json(): Promise<any>;
  bytes(): Promise<Uint8Array>;
  arrayBuffer(): Promise<ArrayBuffer>;
  /** A second reader of the same body. */
  clone(): ScResponse;
}

/** \`fetch\`'s options — the web's, minus what a server has no use for. */
interface ScFetchOptions {
  /** Default \`"GET"\`. */
  method?: "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS";
  headers?: Record<string, string> | [string, string][] | ScHeaders;
  /** A string is sent as written; an object is sent as JSON (with the content
   * type to match), which is this sandbox's one difference from the browser;
   * bytes are sent as they are. */
  body?: string | Record<string, any> | any[] | Uint8Array | ArrayBuffer;
  /** How long this one request may take. Always clamped to what is left of the
   * code's own \`timeout_ms\`, so it can shorten a request but never lengthen
   * the trigger. There is no \`AbortSignal\` here — no timers in the sandbox to
   * drive one. */
  timeout_ms?: number;
  /** Redirects are followed; nothing else is supported. */
  redirect?: "follow";
  /** Accepted and ignored: a server has no use for them. */
  mode?: string;
  credentials?: string;
  cache?: string;
  referrer?: string;
  referrerPolicy?: string;
  integrity?: string;
  keepalive?: boolean;
}
`;
}

/** The declarations for `fs`: a store, a file, a directory, and the shapes they
 * exchange.
 *
 * A transcription of `sc-expr`'s `FILES_PRELUDE` and what `sc-api`'s
 * `FileStoreHost` answers, on the same terms as {@link chainDeclarations}: close
 * to correct rather than provably so, and a drift costs a wrong completion. */
export function fileDeclarations(): string {
  return `
/** What one entry's own facts are, from \`await file.stat()\`.
 *
 * This is where \`size\` and \`type\` live, rather than being properties of the
 * file: there is no synchronous I/O in the sandbox, and a property that had to
 * lie about a file it has not looked at would be worse than an await. */
interface ScFileStat {
  /** Bytes; \`0\` for a directory. */
  size: number;
  isDirectory: boolean;
  /** When it last changed (RFC 3339), where the backend records one. */
  modified: string | null;
  /** Guessed from the path, as a \`File\` field's MIME rule guesses it. */
  mimeType: string | null;
}

/** A file's metadata: the store's own per-file record, which is where the
 * \`min_role\` access rule is set. */
interface ScFileMeta {
  /** The rule set on this entry, if any. \`1\` is admin, \`100\` is public. */
  minRole: number | null;
  /** The rule that actually applies, given the store's floor and every
   * directory above this entry — read-only, and the one to believe. */
  effectiveMinRole: number | null;
  /** Who owns it, as a user id: the owner may read it whatever its rule, and
   * only the owner (or admin authority) may change it. */
  owner: string | null;
  attributes: Record<string, string>;
}

/** What a write records beside the bytes. */
interface ScWriteOptions {
  /** The owner to record (a user id, or null for none). Admin authority only:
   * under \`asUser()\` the file is the caller's, and naming anyone else is
   * refused. */
  owner?: string | null;
  /** The access rule to set on the file. Under \`asUser()\` it may only tighten. */
  minRole?: number;
  /** The same as \`minRole\`. */
  min_role?: number;
  /** The name to serve it under (\`attributes.filename\`), when that is not
   * the path's own. */
  filename?: string;
}

/** What a file can be written from.
 *
 * A string is written as it is; bytes as they are; a \`Response\` is its body
 * (so \`await file.write(await fetch(url))\` saves a download); another file is
 * copied host-side, so the bytes never enter the sandbox; anything else is
 * stored as JSON. */
type ScWritable = string | Uint8Array | ArrayBuffer | ScResponse | ScFile | Record<string, any> | any[];

/** One file in a store — a **reference** to a path, which need not exist.
 *
 * \`fs("s").open("a.txt")\` touches nothing: every method that does is
 * awaited. */
declare class ScFile {
  /** Store-relative, \`/\`-separated. */
  readonly path: string;
  /** The last component of the path. */
  readonly name: string;
  readonly isDirectory: false;
  /** Bytes, as of the listing this file came from; \`undefined\` on a file that
   * was opened rather than listed — \`await stat()\` for that. */
  readonly size: number | null | undefined;
  /** RFC 3339, as of the listing (null where the store does not record it);
   * \`undefined\` on a file that was opened rather than listed. */
  readonly modified: string | null | undefined;
  readonly store: ScFileStore;
  readonly parent: ScDir;
  /** Whether a **file** is there. A directory of the same name is not one, and
   * this is the question to ask instead of catching a failed read. */
  exists(): Promise<boolean>;
  /** The entry's facts, or null when nothing is there. */
  stat(): Promise<ScFileStat | null>;
  text(): Promise<string>;
  json(): Promise<any>;
  bytes(): Promise<Uint8Array>;
  arrayBuffer(): Promise<ArrayBuffer>;
  /** Create or replace, making the parent directories on the way. Answers the
   * number of bytes written. */
  write(data: ScWritable, options?: ScWriteOptions): Promise<number>;
  /** The same, but refuses to replace a file that is already there. */
  create(data: ScWritable, options?: ScWriteOptions): Promise<number>;
  /** Whether there was anything to delete. */
  delete(): Promise<boolean>;
  /** Move it, within this store or to a file in another, and answer where it
   * went. Refuses to replace an existing destination. */
  moveTo(dest: ScFile | string): Promise<ScFile>;
  /** Copy it, on the same terms. The bytes never enter the sandbox. */
  copyTo(dest: ScFile | string): Promise<ScFile>;
  /** A piece of the file: at most \`length\` bytes from \`offset\` (both
   * default to the whole file). How a file larger than one read may carry
   * (the server's --code-max-file-bytes, 8 MB by default) is read. */
  read(options?: { offset?: number; length?: number }): Promise<Uint8Array>;
  /** Add to the end, creating the file if it is not there. Answers the number
   * of bytes appended. */
  append(data: string | Uint8Array | ArrayBuffer, options?: ScWriteOptions): Promise<number>;
  /** Join files of this store, in order, into this one (replacing it),
   * host-side — up to --code-max-copy-bytes, 256 MB by default. Answers the
   * size. */
  concat(parts: (ScFile | string)[], options?: ScWriteOptions): Promise<number>;
  /** The SHA-256 of the file, as lower-case hex, taken host-side. */
  sha256(): Promise<string>;
  /** The URL the application serves this file at (a static directory, or a
   * Saltcorn UI app's \`/files/serve\`), or null when no route does. Who may
   * fetch it is decided then. */
  url(options?: { download?: boolean }): Promise<string | null>;
  meta(): Promise<ScFileMeta>;
  /** Replace this entry's metadata — read it first if what you want is a change
   * to one attribute. A delegated body may tighten a rule, never loosen one.
   * The owner is kept unless given, and only admin authority may change it. */
  setMeta(meta: { minRole?: number | null; attributes?: Record<string, string>; owner?: string | null }): Promise<ScFile>;
}

/** One directory in a store — a reference, like a file. */
declare class ScDir {
  readonly path: string;
  readonly name: string;
  readonly isDirectory: true;
  /** Null for a listed directory; \`undefined\` on one that was not listed. */
  readonly size: number | null | undefined;
  /** As {@link ScFile.modified}. */
  readonly modified: string | null | undefined;
  readonly store: ScFileStore;
  /** Null at the store's root. */
  readonly parent: ScDir | null;
  file(name: string): ScFile;
  dir(name: string): ScDir;
  /** The direct children, as the same objects everything else takes — so a
   * listing is walked and acted on rather than re-opened by name. Under
   * \`asUser()\` it is filtered to what that caller may see. */
  list(): Promise<(ScFile | ScDir)[]>;
  exists(): Promise<boolean>;
  stat(): Promise<ScFileStat | null>;
  /** Make it, parents included. Not an error if it is already there. */
  create(): Promise<ScDir>;
  /** It and everything in it. */
  delete(): Promise<boolean>;
  meta(): Promise<ScFileMeta>;
  setMeta(meta: { minRole?: number | null; attributes?: Record<string, string>; owner?: string | null }): Promise<ScFile>;
}

/** One file store, as a code body reaches it. */
declare class ScFileStore {
  readonly name: string;
  /** A file in this store. No I/O: the path need not exist, and writing to it
   * is how it comes to. */
  open(path: string): ScFile;
  dir(path: string): ScDir;
  readonly root: ScDir;
  /** Delegate everything that follows to the person who caused the event (or to
   * the named user), at which point the store's floor and every directory's
   * \`min_role\` decide. */
  asUser(user?: string | { id: string }): ScFileStore;
  /** Act as the server (the default). */
  asAdmin(): ScFileStore;
}

/** The file stores, by name. */
interface ScFs {
  (store: string): ScFileStore;
  /** The stores this server has connected. */
  readonly stores: readonly string[];
}
`;
}

/** The declarations for `trigger`: a handle over one of this server's triggers,
 * and the function that answers one.
 *
 * A transcription of `sc-expr`'s `TRIGGERS_PRELUDE`, on the same terms as
 * {@link fileDeclarations}. The name is left as a plain `string` rather than a
 * union of this server's triggers: a trigger's name is the admin's own sentence
 * and may be anything, and the run-time check (the names travel into the run)
 * is the one that can be exact. */
export function triggerDeclarations(): string {
  return `
/** One of this server's triggers, ready to run. Getting the handle does
 * nothing — \`run()\` is what runs it. */
interface ScTrigger {
  /** The trigger's name. */
  readonly name: string;
  /** Run it, with \`payload\` as the event's payload — the same call the Run
   * button and \`POST {mount}/actions/{name}\` make. Answers what its action
   * returned, or \`null\` when its \`only if\` declined. Nothing passed is an
   * empty payload. */
  run(payload?: any): Promise<any>;
  /** Run it on behalf of whoever caused this event (or of the named user), at
   * which point the trigger's own \`min_role\` decides and a refusal is a
   * catchable error. */
  asUser(user?: string | { id: string }): ScTrigger;
  /** Run it as the server (the default): a trigger is server-side
   * configuration, so no floor is consulted. */
  asAdmin(): ScTrigger;
}

/** This server's triggers, by name. */
interface ScTriggers {
  (name: string): ScTrigger;
  /** The triggers this server has. */
  readonly names: readonly string[];
}
`;
}

/** The declarations for `models`: `models.get(name)` and the handle it
 * answers, over the run's own `db` (milestone 31 §3).
 *
 * A transcription of `sc-expr`'s `__scMakeModels`, on the same terms as
 * {@link triggerDeclarations}. The posterior's four are optional members,
 * because which handle a name answers is decided by the fit, at run time. The
 * draws and summary answers are the admin API's `getModelDraws` and
 * `getPosteriorSummary`, typed as far as their shape is fixed; the labels and
 * keys are whatever the database's are. */
export function modelDeclarations(): string {
  return `
/** Which elements: \`keys\` picks positions of the first axis by key or
 * label; \`elements\` is the general form — index arrays, or per axis
 * (by its name) the keys or labels wanted. */
interface ScModelSelection {
  keys?: unknown[];
  elements?: number[][] | Record<string, unknown[]>;
}

interface ScDrawsOptions extends ScModelSelection {
  /** Only these chains, from 1. */
  chains?: number[];
  /** The warmup draws too, as chains of their own (when the fit kept them). */
  warmup?: boolean;
  /** Keep every n-th draw. */
  thin?: number;
}

/** One variable's draws, labelled by the database. */
interface ScDraws {
  variable: string;
  /** Positions per axis. */
  dims: number[];
  /** Each axis's name: its dimension's, or \`index\`. */
  axes: string[];
  /** Per axis, every position's label. */
  labels: unknown[][];
  /** Per axis, every position's key. */
  keys: unknown[][];
  /** The selected elements as 1-based index arrays, and by name. */
  elements: number[][];
  names: string[];
  thin: number;
  /** Per chain, one array of draws per selected element. */
  chains: { chain: number; warmup: boolean; draws: (number | null)[][] }[];
}

/** A variable's posterior summary, one row per selected element: its labels,
 * then mean, sd, mcse, q5, q50, q95, rhat, ess_bulk, ess_tail. */
interface ScSummary {
  variable: string;
  source: "draws" | "stored";
  columns: string[];
  elements: number[][];
  names: string[];
  keys: unknown[][];
  rows: unknown[][];
}

/** A fit, as \`m.fit\` holds it. */
interface ScModelFit {
  id: string;
  name: string;
  status: "fitting" | "fitted" | "failed";
  active: boolean;
  created: string;
  error: string | null;
  warnings: string[];
  metrics: any;
  parameters: any[];
}

/** What a fit's outcome is, as it was recorded when it was fitted. */
type ScModelOutcome =
  | { outcome: "regression"; label: string }
  | { outcome: "classification"; label: string; classes?: string[] }
  | { outcome: "cluster" }
  | { outcome: "embedding"; dimensions: number }
  | { outcome: "test" }
  | { outcome: "posterior"; prediction?: string };

/** One prediction with \`{ detail: true }\`: the value, and the class's
 * probability where there is one. */
interface ScPrediction {
  value: any;
  probability?: number;
}

/** What \`m.writePosterior\` writes: statistics of a variable into fields —
 * into the rows the variable is about (\`update\`, the default), or as new rows
 * of \`table\` (\`insert\`), with each element's coordinates written too. */
interface ScPosteriorWrite {
  variable: string;
  mode?: "update" | "insert";
  /** Statistic → field: \`{ mean: "alpha_mean", sd: "alpha_sd" }\`. */
  statistics: Record<string, string>;
  table?: string;
  coordinates?: { axis: string; field: string; value?: "key" | "label" | "position" }[];
  instance_field?: string;
  elements?: ScModelSelection["elements"];
}

/** A model, and the fit \`models.get\` resolved — which every call on the
 * handle keeps using, even if another fit is activated meanwhile.
 *
 * \`draws\`, \`summary\`, \`variables\` and \`writePosterior\` exist on a
 * posterior's handle only; on any other, reaching one throws a sentence
 * saying what the model is. */
interface ScModel {
  readonly name: string;
  readonly provider: string;
  /** The table whose rows it predicts. */
  readonly table: string;
  readonly outcome: ScModelOutcome | null;
  readonly fit: ScModelFit;
  /** One value for a row; one per row, in order, for an array — one request
   * either way. A row with the table's primary key is read through the
   * model's dataset; any other must supply every feature. */
  predict(row: ScRow): Promise<any>;
  predict(rows: ScRow[]): Promise<any[]>;
  predict(row: ScRow, options: { detail: true }): Promise<ScPrediction>;
  predict(rows: ScRow[], options: { detail: true }): Promise<ScPrediction[]>;
  predict(row: ScRow | ScRow[], options?: { detail?: boolean }): Promise<any>;
  /** A posterior's draws of one variable, labelled by the database. */
  draws?(variable: string, options?: ScDrawsOptions): Promise<ScDraws>;
  /** A posterior's summary of one variable. */
  summary?(variable: string, options?: ScModelSelection): Promise<ScSummary>;
  /** What a posterior's fit drew, its \`__\` internals left out. */
  readonly variables?: readonly string[];
  /** Write a posterior's summary into rows, under this handle's authority:
   * ownership is checked and the target table's triggers fire. */
  writePosterior?(write: ScPosteriorWrite): Promise<{
    variable: string;
    mode: "update" | "insert";
    table: string;
    instance: string;
    written: number;
  }>;
  /** The same handle, writing back as the event's caller (or the named user). */
  asUser(user?: string | { id: string }): ScModel;
  /** The same handle, writing back as the trigger — the default. */
  asAdmin(): ScModel;
}

/** The models, by name. */
interface ScModels {
  /** A handle on the model's active fit, or on the fit \`fit\` names. */
  get(model: string, options?: { fit?: string }): Promise<ScModel>;
}
`;
}

/** The declarations for `llm`: the configured LLM providers, over the run's own
 * `db` — a transcription of `sc-expr`'s `__scMakeLlm`, on the same terms as
 * {@link modelDeclarations}. A provider or model left out is the default. */
export function llmDeclarations(): string {
  return `
/** One turn of a conversation. */
interface ScLlmMessage {
  role: "system" | "user" | "assistant";
  content: string;
}

/** What a charged call costs the run's caller: an agent's metering rates. */
interface ScLlmCharge {
  /** Credits per unit of the model's priced cost (usually dollars). */
  credits_per_dollar?: number;
  /** Credits per thousand input tokens, for a model without prices. */
  credits_per_1k_input?: number;
  /** Credits per thousand output tokens. */
  credits_per_1k_output?: number;
  /** Credits per minute of audio: charges \`llm.transcribe()\` only. */
  credits_per_minute?: number;
  /** The balance the caller needs for the call to be made. */
  credits_min_balance?: number;
}

/** Which provider and model to call; either left out is the default. */
interface ScLlmChoice {
  /** A provider's name, as the LLM providers screen shows it. */
  provider?: string;
  /** One of the provider's models, by name. */
  model?: string;
  /** Charge the call to the run's caller in LLM credits, at these rates. An
   * admin caller is not charged; a call with nobody to charge, or a balance at
   * or below zero, is refused before the model is called. */
  charge?: ScLlmCharge;
}

/** What to generate from. */
interface ScLlmGenerate extends ScLlmChoice {
  /** The last user turn, after \`messages\`. */
  prompt?: string;
  system?: string;
  messages?: ScLlmMessage[];
  temperature?: number;
  max_tokens?: number;
}

/** A generated answer, with what it took. */
interface ScLlmAnswer {
  text: string;
  provider: string;
  model: string;
  usage: { input_tokens: number; output_tokens: number };
  /** In dollars; null when the model has no price. */
  cost: number | null;
  /** What a charged call took, as decimal strings; null when not charged. */
  credits: { charged: string; balance: string } | null;
}

/** How to transcribe. */
interface ScLlmTranscribe extends ScLlmChoice {
  /** The spoken language, as ISO-639-1 (\`"en"\`); left out, it is detected. */
  language?: string;
  /** Text to guide the model: spellings, names, the previous segment. */
  prompt?: string;
  /** The audio's media type (\`"audio/webm"\`), when its name does not say. */
  mime?: string;
  /** The audio's file name, whose extension names its format. */
  filename?: string;
}

/** A transcription, with what it took. */
interface ScLlmTranscript {
  text: string;
  /** How long the audio was; null when the provider does not say. */
  seconds: number | null;
  provider: string;
  model: string;
  usage: { input_tokens: number; output_tokens: number };
  /** In dollars; null when it cannot be worked out. */
  cost: number | null;
  credits: { charged: string; balance: string } | null;
}

/** How to speak. */
interface ScLlmSpeak extends ScLlmChoice {
  /** The provider's name for a voice; \`"alloy"\` when left out. */
  voice?: string;
  format?: "mp3" | "opus" | "aac" | "flac" | "wav" | "pcm";
  /** From 0.25 to 4; 1 is normal. */
  speed?: number;
  /** How to say it — tone, accent, pace — for the models that take it. */
  instructions?: string;
}

/** Spoken text, with what it took. */
interface ScLlmSpeech {
  bytes: Uint8Array;
  /** Its media type, as a response or a file store wants it. */
  mime: string;
  format: string;
  characters: number;
  provider: string;
  model: string;
  cost: number | null;
  credits: { charged: string; balance: string } | null;
}

/** The configured LLM providers. */
interface ScLlm {
  /** A chat model's answer: its text, or with \`detail\` everything. */
  generate(prompt: string, options: ScLlmGenerate & { detail: true }): Promise<ScLlmAnswer>;
  generate(prompt: string, options?: ScLlmGenerate & { detail?: false }): Promise<string>;
  generate(options: ScLlmGenerate & { detail: true }): Promise<ScLlmAnswer>;
  generate(options: ScLlmGenerate & { detail?: false }): Promise<string>;
  /** One vector for a text. */
  embed(text: string, options?: ScLlmChoice): Promise<number[]>;
  /** One vector per text, in order. */
  embed(texts: string[], options?: ScLlmChoice): Promise<number[][]>;
  /** Speech to text: the text, or with \`detail\` everything. A file handle is
   * read by the server at the handle's authority, so the audio need not fit
   * a read; at most 25 MB either way. */
  transcribe(
    audio: Uint8Array | ArrayBuffer | ScFile,
    options: ScLlmTranscribe & { detail: true },
  ): Promise<ScLlmTranscript>;
  transcribe(
    audio: Uint8Array | ArrayBuffer | ScFile,
    options?: ScLlmTranscribe & { detail?: false },
  ): Promise<string>;
  /** Text to speech: the audio, or with \`detail\` everything. */
  speak(text: string, options: ScLlmSpeak & { detail: true }): Promise<ScLlmSpeech>;
  speak(text: string, options?: ScLlmSpeak & { detail?: false }): Promise<Uint8Array>;
}
`;
}

/** The declarations for `oauth`: a user's OAuth 2.0 tokens for an API, over
 * the run's own `db` — a transcription of `sc-expr`'s `__scMakeOauth`, on the
 * same terms as {@link llmDeclarations}. */
export function oauthDeclarations(): string {
  return `
/** Where the tokens are kept: a row of an application table. */
interface ScOAuthStore {
  table: string;
  /** The row's primary key. */
  id: string | number;
  fields: {
    /** A Secret field. */
    access_token: string;
    /** A Secret field. */
    refresh_token?: string;
    /** A timestamp field: when the access token expires. */
    expires_at?: string;
  };
  /** Other fields of the row, written with the tokens. */
  set?: Record<string, unknown>;
}

/** The client, and the provider: a known one, or its addresses. */
interface ScOAuthClient {
  provider?: "google" | "microsoft";
  token_url?: string;
  client_id: string;
  client_secret?: string;
  store: ScOAuthStore;
}

/** A consent flow to begin. */
interface ScOAuthBegin extends ScOAuthClient {
  authorization_url?: string;
  /** Space-separated scopes. Leave it out for a provider configured another way (a
   * Facebook Login for Business \`config_id\` in \`params\`): no \`scope\` is sent. */
  scope?: string;
  /** Extra authorization parameters (\`login_hint\`, \`prompt\`, …). */
  params?: Record<string, string>;
  /** A path on the application's host to come back to. */
  return_to?: string;
}

/** An access token to hand out. */
interface ScOAuthAccess extends ScOAuthClient {
  /** The token a request was just refused with: renewed, unless another call
   * already renewed it. */
  refused?: string;
  /** Renew it whatever is stored. */
  force?: boolean;
}

/** An access token, and whether this call renewed it. */
interface ScOAuthToken {
  access_token: string;
  expires_at: string | null;
  refreshed: boolean;
}

/** A user's OAuth 2.0 tokens. */
interface ScOAuth {
  /** Begin the consent flow: where to send the caller's browser. */
  begin(options: ScOAuthBegin): Promise<{ url: string; expires_in: number }>;
  /** A token good for at least five minutes, renewed when it is due. */
  accessToken(options: ScOAuthAccess & { detail: true }): Promise<ScOAuthToken>;
  accessToken(options: ScOAuthAccess & { detail?: false }): Promise<string>;
}
`;
}

/** The declarations for `html` and `mail`: email sent from code, over the
 * run's own `db` — a transcription of `sc-expr`'s `__scHtml` and
 * `__scMakeMail`, on the same terms as {@link llmDeclarations}. */
export function mailDeclarations(): string {
  return `
/** Markup made by the \`html\` tag: every value it inserted was escaped. */
declare class ScHtml {
  private constructor();
  readonly markup: string;
  toString(): string;
}

/** What \`html\` inserts: text is escaped, Html as it stands, an array item by
 * item; null, undefined and false are nothing. */
type ScHtmlValue = ScHtml | string | number | bigint | boolean | Date | null | undefined | ScHtmlValue[];

interface ScHtmlTag {
  (strings: TemplateStringsArray, ...values: ScHtmlValue[]): ScHtml;
  /** Markup this code vouches for, inserted unescaped. */
  raw(markup: string | ScHtml): ScHtml;
  /** The text, escaped, as a string. */
  escape(text: unknown): string;
  isHtml(value: unknown): value is ScHtml;
}

/** One attachment: its bytes, or a file of a store (read at the handle's
 * authority). */
type ScMailAttachment =
  | ScFile
  | { filename: string; content: string | Uint8Array | ArrayBuffer | ScFile; contentType?: string };

/** One message. Values are data: nothing in it is a template. */
interface ScMailMessage {
  /** An address, a comma-separated list, or an array of either. */
  to?: string | string[];
  cc?: string | string[];
  bcc?: string | string[];
  /** Leave it out to send as Settings → Email's address. */
  from?: string;
  subject: string;
  text?: string;
  /** Built with \`html\`, never a plain string. */
  html?: ScHtml;
  attachments?: ScMailAttachment[];
}

/** What was sent (or, from \`preview\`, would be). */
interface ScMailResult {
  sent: boolean;
  from: string | null;
  to: string[];
  cc: string[];
  bcc: string[];
  subject: string;
  attachments: { filename: string; content_type: string; bytes: number }[];
  /** \`preview\` only: the bodies as they would be sent. */
  text?: string | null;
  html?: string | null;
}

/** Where an application's page is printed from, and as whom. */
interface ScPdfPage {
  /** The application's subdomain. */
  app: string;
  /** The page, starting with /. */
  path: string;
  /** The user it is opened as (default: the run's user), under \`db.asUser\`'s rule. */
  as?: string | null;
}

/** \`pdf.render\`'s options. An option not listed is refused by name. */
interface ScPdfOptions {
  /** The file to write, at the handle's authority. Replaced if it is there. */
  to: ScFile;
  owner?: string | null;
  minRole?: number | null;
  filename?: string;
  /** Default: the file's name. */
  title?: string;
  lang?: string;
  /** A4 with 2 cm margins by default; an \`@page\` rule in the CSS wins. */
  page?: { size?: "A3" | "A4" | "A5" | "Letter" | "Legal" | "Tabloid"; landscape?: boolean; margin?: string };
  css?: string;
  /** Images, fonts and stylesheets, by the URL the HTML uses. */
  assets?: Record<string, ScFile>;
  /** On HTML: the application its relative URLs belong to. */
  app?: string;
  /** On an application's page: a selector to wait for. */
  waitFor?: string;
  /** The creation date to record; left out, the file carries none. */
  date?: Date | string;
  /** HTML laid over every page, the page's size, \`position: relative\`:
   * \`<span data-page>\`, \`<span data-pages>\` and \`<span data-part>\` show this
   * page's number, the pages and the title. */
  stamp?: ScHtml;  /** PDF/A-2a and PDF/UA-1. Needs \`title\`, \`lang\` and an \`alt\` on every image. */
  archival?: boolean;
  /** Seal the stored file with the server's key (Settings → System → PDF seal).
   * The answer then has \`content_sha256\` too. */
  seal?: boolean;
}

interface ScPdfResult {
  /** The handle given as \`to\`. */
  file: ScFile;
  pages: number;
  /** Of the file as stored. */
  sha256: string;
  /** With \`seal\`: of the document before it was sealed. */
  content_sha256?: string;
}

/** One part of a pack: printed HTML, an application's page, a PDF file, or
 * the contents (the titled parts after it, with their pages). */
type ScPdfPart = {
  /** Letters, digits, - and _; unique in the pack. Default: part-N. What
   * \`data-page-of\` and \`#part:\` links name. */
  id?: string;
  /** Its bookmark, and its line in the contents. */
  title?: string;
  /** Its own stamp in place of the build's; false: none. */
  stamp?: ScHtml | false;
} & (
  | { html: ScHtml; app?: string }
  | { app: string; path: string; as?: string | null; waitFor?: string }
  | { file: ScFile }
  | { contents: true }
);

/** \`pdf.build\`'s options: \`pdf.render\`'s, with the parts. */
interface ScPdfBuildOptions {
  parts: ScPdfPart[];
  to: ScFile;
  owner?: string | null;
  minRole?: number | null;
  filename?: string;
  title?: string;
  lang?: string;
  page?: { size?: "A3" | "A4" | "A5" | "Letter" | "Legal" | "Tabloid"; landscape?: boolean; margin?: string };
  css?: string;
  assets?: Record<string, ScFile>;
  date?: Date | string;
  /** HTML laid over every page of a part with no stamp of its own;
   * \`<span data-part>\` shows the part's title, \`data-page-of\` works too. */
  stamp?: ScHtml;  /** As render's; refuses \`file\` parts, whose content it cannot vouch for. */
  archival?: boolean;
  seal?: boolean;
}

interface ScPdfBuildResult {
  file: ScFile;
  pages: number;
  sha256: string;
  content_sha256?: string;
  /** Where each part landed: its first page and how many it has. */
  parts: { id: string; title: string | null; page: number; pages: number }[];
  /** What was taken out to make the pack safe to hand out. */
  removed: { scripts: number; attachments: number; fields: number };
}

/** What a file is. Never thrown for a file that is not a PDF. */
interface ScPdfInspection {
  /** Whether it is a PDF that can be read. */
  pdf: boolean;
  /** In one word: pdf, word, excel, image, empty, …. */
  kind: string;
  /** In words: "a Word document". */
  what: string;
  /** Why it cannot be used as a PDF, where it cannot. */
  reason: string | null;
  pages: number | null;
  encrypted: boolean;
  scripts: boolean;
  attachments: number;
  forms: boolean;
  title: string | null;
  version: string | null;
  /** Its newest seal, where it has one. */
  sealed?: ScPdfSeal;
}

interface ScPdfSeal {
  /** The signer's name, from its certificate. */
  by: string;
  /** When the seal says it was made, as PDF writes it: D:20261231100000+00'00'. */
  at: string | null;
  certificate: {
    name: string; subject: string; issuer: string; serial: string;
    not_before: string; not_after: string;
    /** Compare with the certificate you seal with. */
    sha256: string;
    self_signed: boolean; algorithm: string;
  } | null;
  /** No byte it covers has changed, and the signature is the certificate's. */
  intact: boolean;
  /** Something was added to the file after it. */
  changed_since: boolean;
  /** Why it is not intact. */
  problem?: string;
}

interface ScPdfPageText {
  /** From 1. */
  page: number;
  /** Lines top to bottom, words and table cells apart, right-to-left text
   * in reading order. Empty for a scanned page with no text layer. */
  text: string;
}

interface ScPdfThumbnailOptions {
  /** The PNG to write: a \`.png\` file. */
  to: ScFile;
  /** From 1; the first page if not given. */
  page?: number;
  /** 16 to 2000 pixels; 300 if not given. */
  width?: number;
  owner?: string | null;
  minRole?: number | null;
  filename?: string;
}

interface ScPdfThumbnail {
  /** The handle given as \`to\`. */
  file: ScFile;
  width: number;
  height: number;
}

interface ScPdf {
  /** Print HTML built with \`html\` (never a plain string), or an application's
   * page, to a PDF in a file store. */
  render(source: ScHtml | ScPdfPage, options: ScPdfOptions): Promise<ScPdfResult>;
  /** Merge parts into one PDF, with bookmarks, a contents page, page numbers
   * across parts and links between them. Files alone need no browser. */
  build(options: ScPdfBuildOptions): Promise<ScPdfBuildResult>;
  /** Say what a file is, and if it is a PDF, its pages and what it carries. */
  inspect(file: ScFile): Promise<ScPdfInspection>;
  /** The text of a PDF's pages, all of them or those named. */
  text(file: ScFile, options?: { pages?: number | number[] }): Promise<ScPdfPageText[]>;
  /** Draw one page of a PDF as a PNG, written to \`to\`. Needs no browser. */
  thumbnail(file: ScFile, options: ScPdfThumbnailOptions): Promise<ScPdfThumbnail>;
}

interface ScMail {
  /** Send through Settings → Email. Not undone if the run is rolled back. */
  send(message: ScMailMessage): Promise<ScMailResult>;
  /** The same checks, nothing sent: the whole message as it would go. */
  preview(message: ScMailMessage): Promise<ScMailResult>;
  /** The \`html\` tag. */
  readonly html: ScHtmlTag;
}
`;
}

/** The TypeScript type one of v1's declared argument types arrives as.
 *
 * v1's own type names, which is the vocabulary `sc_module::spec` already
 * translates for a setting. An undeclared or unrecognised one is `unknown`
 * rather than a confident `string`, for {@link columnType}'s reason. */
function moduleArgType(declared: string | null): string {
  switch (declared) {
    case "String":
    case "string":
      return "string";
    case "Integer":
    case "Float":
    case "Number":
      return "number";
    case "Bool":
    case "Boolean":
      return "boolean";
    default:
      return "unknown";
  }
}

/** One function's parameter list, as TypeScript.
 *
 * A function that declared nothing takes anything: v1 does not require
 * `arguments`, and an empty list here would refuse a call the sandbox accepts. */
function moduleParams(fn: ModuleFunctionInfo): string {
  if (fn.arguments.length === 0) return "...args: unknown[]";
  return fn.arguments
    .map((arg, index) => {
      const name = /^[A-Za-z_$][A-Za-z0-9_$]*$/.test(arg.name) ? arg.name : `arg${index + 1}`;
      return `${name}?: ${moduleArgType(arg.type)}`;
    })
    .join(", ");
}

/** One function's doc comment: what the module said, and which module said it. */
function moduleFnDoc(fn: ModuleFunctionInfo): string {
  const said = fn.description.trim() === "" ? "" : `${fn.description.trim()}\n *\n * `;
  const sync = fn.isAsync
    ? ""
    : " It is a synchronous function in the module, and awaited here because it\n * runs on the module's own isolate.";
  return `/** ${said}From \`${fn.module}\`.${sync} */`;
}

/** The declarations for `modfn`: the functions this server's modules supply.
 *
 * A transcription of `sc-expr`'s `MODULE_FNS_PRELUDE`, on the same terms as
 * {@link triggerDeclarations} — and the one place in this file where the
 * declarations are exact rather than approximate, because the function list is
 * the *same list* the run is handed.
 *
 * Two spellings, as the prelude has: `modfn(module).fn(…)` always works, and
 * `modfn.fn(…)` is the short form for a name only one module supplies. A name
 * two modules supply is deliberately **left out of the short form**, because
 * calling it there throws: completing it would be offering a mistake. */
export function moduleFunctionDeclarations(functions: ModuleFunctionInfo[]): string {
  if (functions.length === 0) return "";
  const modules = [...new Set(functions.map((f) => f.module))].sort();
  const parts: string[] = [];
  const overloads: string[] = [];
  modules.forEach((module, index) => {
    const iface = `ScModuleFns${index}`;
    const members = functions
      .filter((f) => f.module === module)
      .map((f) => `  ${moduleFnDoc(f)}\n  ${propertyKey(f.name)}(${moduleParams(f)}): Promise<any>;`)
      .join("\n");
    parts.push(`/** The functions \`${module}\` supplies. */\ninterface ${iface} {\n${members}\n}`);
    overloads.push(`  (module: ${literal(module)}): ${iface};`);
  });

  // The short form: one entry per name exactly one module supplies.
  const byName = new Map<string, ModuleFunctionInfo[]>();
  for (const fn of functions) {
    const supplying = byName.get(fn.name) ?? [];
    supplying.push(fn);
    byName.set(fn.name, supplying);
  }
  const short = [...byName.entries()]
    .filter(([, supplying]) => supplying.length === 1)
    .map(
      ([, [fn]]) =>
        `  ${moduleFnDoc(fn)}\n  ${propertyKey(fn.name)}(${moduleParams(fn)}): Promise<any>;`,
    )
    .join("\n");

  parts.push(
    `/** This server's module functions. */\ninterface ScModuleFns {\n${overloads.join("\n")}\n` +
      `${short}\n` +
      `  /** Every function this server's modules supply. */\n` +
      `  readonly functions: readonly {\n` +
      `    readonly module: string;\n    readonly name: string;\n` +
      `    readonly isAsync: boolean;\n    readonly description: string;\n` +
      `  }[];\n}`,
  );
  return `\n${parts.join("\n\n")}\n`;
}

/** The declarations for this server's tables: a row interface and a column union
 * per table, and the `db` handle carrying one property per table. */
export function tableDeclarations(tables: TableInfo[]): string {
  const parts: string[] = [];
  for (const table of tables) {
    const name = typeName(table.name);
    const fields = table.columns
      .map((c) => `  ${propertyKey(c.name)}: ${columnType(c)};`)
      .join("\n");
    parts.push(
      `/** A row of \`${table.name}\`. */\ninterface ${name}Row {\n${fields}\n` +
        // A `.select()` with an alias, or a Ⱶ join column, puts keys here that
        // the table itself does not have. Left open rather than enumerated, so
        // reading one is quiet instead of wrong.
        `  [column: string]: any;\n}\n`,
    );
    const columns = columnNames(table, tables).map(literal).join(" | ");
    parts.push(
      `/** A column of \`${table.name}\`, or a \`keyⱵcolumn\` path from it. */\n` +
        `type ${name}Column = ${columns || "never"};\n`,
    );
  }

  const properties = tables
    .map(
      (t) =>
        `  /** The \`${t.name}\` table. */\n` +
        `  ${propertyKey(t.name)}: ScQuery<${typeName(t.name)}Row, ${typeName(t.name)}Column>;`,
    )
    .join("\n");
  // `(string & {})` keeps the literal completions while still accepting a name
  // computed at runtime — `db.table(payload.which)` is legitimate.
  const names = tables.map((t) => literal(t.name)).join(" | ");
  const tableName = names === "" ? "string" : `${names} | (string & {})`;

  parts.push(
    `/** The tables, read and written from a code body. */\ninterface ScDb {\n` +
      `  /** Any table, by name — the general form of \`db.<table>\`. */\n` +
      `  table(name: ${tableName}): ScAnyQuery;\n` +
      // The escape hatch, declared with the same warning the host carries: the
      // text is the author's, so nothing the chain guarantees applies to it.
      `  /** Run SQL this body wrote, and return its rows.\n` +
      `   *\n` +
      `   * The escape hatch for what the chain does not express — a window\n` +
      `   * function, a recursive CTE, an \`ON CONFLICT\`. Values go in \`params\`\n` +
      `   * and are **bound**, never written into the text: \`await db.sql("select\n` +
      `   * * from books where pages > $1", [200])\`.\n` +
      `   *\n` +
      `   * It does not go through the row layer, so no ownership formula filters\n` +
      `   * it, no rich type coerces it, and a write inside one raises **no table\n` +
      `   * event**. \`{ asUser: true }\` (or \`db.asUser().sql(…)\`) runs it at the\n` +
      `   * caller's role and user, which is what row-level security reads. */\n` +
      `  sql(sql: string, params?: ScValue[], options?: ScSqlOptions): Promise<ScRow[]>;\n` +
      `  /** Delegate everything that follows to the person who caused the event, or\n` +
      `   * to the named user (an id or a user row), who may hold no more authority\n` +
      `   * than whoever caused the run. */\n` +
      `  asUser(user?: string | { id: string }): ScDb;\n` +
      `  /** Act as the server (the default). */\n` +
      `  asAdmin(): ScDb;\n` +
      `  /** Make every write that follows **an import**: each statement runs\n` +
      `   * with \`sc.import = '1'\`, so an application's own audit trigger can\n` +
      `   * keep an imported row's \`updated_at\`, and row history shows the run's\n` +
      `   * writes as one import. The change log still records them. */\n` +
      `  asImport(): ScDb;\n${properties}\n}\n`,
  );
  return parts.join("\n");
}

/** The declarations for the event's own bindings, which depend on the trigger.
 *
 * Presence is the whole point: a binding this event does not have is left out,
 * because naming it in the sandbox is a `ReferenceError` and an editor that
 * completed it would be promising something the run refuses. */
export function scopeDeclarations(
  scope: CodeScope,
  tables: TableInfo[],
  functions: ModuleFunctionInfo[] = [],
): string {
  const parts: string[] = [];
  const table = tables.find((t) => t.name === scope.table);
  if (table) {
    const row = `${typeName(table.name)}Row`;
    parts.push(`/** The \`${table.name}\` row the event is about. */\ndeclare const row: ${row};`);
    parts.push(
      `/** The row as it was before this event — null on an insert. */\n` +
        `declare const old: ${row} | null;`,
    );
  } else if (scope.table !== undefined) {
    // A table event whose table has no declarations (it was dropped, or the
    // fetch for it failed): the bindings still exist, so declare them loosely
    // rather than leaving them undeclared and completing nothing.
    parts.push(`/** The row the event is about. */\ndeclare const row: ScRow;`);
    parts.push(`/** The row as it was before this event — null on an insert. */\ndeclare const old: ScRow | null;`);
  }
  parts.push(
    `/** Whoever caused the event, or null for the server's own events. */\n` +
      `declare const user: ScUser | null;`,
  );
  parts.push(
    `/** The application whose request raised the event, at the base URL that\n` +
      ` * request reached it on — or null when no application's request did. */\n` +
      `declare const app: { id: string; url: string; scheme: string | null } | null;`,
  );
  parts.push(
    `/** The caller's guest session, when they are not signed in and the\n` +
      ` * application keeps one — or null. */\n` +
      `declare const session: { id: string } | null;`,
  );
  if (scope.request && scope.bytes) {
    parts.push(
      `/** The raw request body (this query's body type is \`bytes\`). Its\n` +
        ` * declared parameters arrive in \`query\`. */\ndeclare const body: Uint8Array;`,
    );
  } else if (scope.request) {
    parts.push(
      `/** The request's JSON body — \`{}\` when there was none. A declared\n` +
        ` * parameter arrives here, converted to its type, for a method with a\n` +
        ` * body. */\ndeclare const body: any;`,
    );
  }
  if (scope.library) {
    parts.push(
      `/** What this library exports: \`exports.f = …\` makes \`lib("name").f\`. */\n` +
        `declare const exports: Record<string, any>;`,
    );
    parts.push(
      `/** CommonJS's module: \`module.exports = { … }\` replaces the exports. */\n` +
        `declare const module: { exports: any };`,
    );
  } else if (scope.request) {
    parts.push(
      `/** The HTTP request: its method, content type and headers (lower-cased;\n` +
        ` * cookies and credentials removed). */\n` +
        `declare const request: { method: string; contentType: string | null; headers: Record<string, string> };`,
    );
    parts.push(
      `/** The request's query string, one value per key. A declared parameter\n` +
        ` * arrives here, converted to its type, for \`GET\` and \`DELETE\`. */\n` +
        `declare const query: Record<string, any>;`,
    );
  } else {
    parts.push(
      `/** What the trigger was called with: the body posted to a directly-run\n` +
        ` * trigger, or what the event carried. */\n` +
        `declare const payload: Record<string, any>;`,
    );
  }
  if (scope.run) {
    // Only a workflow step has it, so it is declared only for one — naming it
    // in a trigger's own body is a `ReferenceError`, and completing it would be
    // promising something the run refuses.
    parts.push(
      `/** The run so far: what the steps before this one returned, under their\n` +
        ` * own names, plus whatever a \`Set\` step wrote. Only a workflow step\n` +
        ` * has it. */\ndeclare const context: Record<string, any>;`,
    );
  }
  parts.push(
    `/** The tables. Only a code body has this — a formula (an \`only if\`, an\n` +
      ` * ownership rule) evaluates without it. */\ndeclare const db: ScDb;`,
  );
  parts.push(
    `/** The models, by name. \`models.get\` answers a handle on a model's\n` +
      ` * active fit (or \`{ fit: id }\`'s):\n` +
      ` *\n` +
      ` * \`\`\`js\n` +
      ` * const m = await models.get("House prices");\n` +
      ` * const price = await m.predict(row);\n` +
      ` * const r = await models.get("Radon");\n` +
      ` * const alpha = await r.draws("alpha", { keys: [27001] });\n` +
      ` * await r.writePosterior({ variable: "alpha", statistics: { mean: "alpha_mean" } });\n` +
      ` * \`\`\`\n` +
      ` *\n` +
      ` * Each call is a database call of this run, on its budget; a draws answer\n` +
      ` * is at most 500 000 numbers — \`thin\` and \`chains\` keep it under. */\n` +
      `declare const models: ScModels;`,
  );
  parts.push(
    `/** The LLM providers configured on this server. A provider or model left\n` +
      ` * out is the default one:\n` +
      ` *\n` +
      ` * \`\`\`js\n` +
      ` * const summary = await llm.generate("Summarise: " + row.body);\n` +
      ` * const reply = await llm.generate({ system: "Be brief.", messages, model: "gpt-5-mini" });\n` +
      ` * const vector = await llm.embed(row.title);\n` +
      ` * const said = await llm.transcribe(fs("uploads").asUser().open(path));\n` +
      ` * const mp3 = await llm.speak("Hello", { voice: "nova" });\n` +
      ` * \`\`\`\n` +
      ` *\n` +
      ` * Each call is a database call of this run, on its budget, and waits for\n` +
      ` * the model: give the body a \`timeout_ms\` that leaves it time. */\n` +
      `declare const llm: ScLlm;`,
  );
  parts.push(
    `/** A user's OAuth 2.0 tokens for an API, kept in a row's Secret fields:\n` +
      ` *\n` +
      ` * \`\`\`js\n` +
      ` * const { url } = await oauth.begin({ provider: "google", client_id, client_secret,\n` +
      ` *   scope, return_to: "/settings", store });\n` +
      ` * const token = await oauth.accessToken({ provider: "google", client_id, client_secret, store });\n` +
      ` * \`\`\`\n` +
      ` *\n` +
      ` * Each call is a database call of this run, on its budget. */\n` +
      `declare const oauth: ScOAuth;`,
  );
  parts.push(
    `/** Send an email through Settings → Email. Values are data, not templates:\n` +
      ` * the subject and text are sent as they are, and \`html\` takes only markup\n` +
      ` * built with the \`html\` tag, which escapes every value it inserts:\n` +
      ` *\n` +
      ` * \`\`\`js\n` +
      ` * await mail.send({ to: person.email, subject: "Papers for " + meeting.title,\n` +
      ` *   text: "Dear " + person.name + ", …",\n` +
      ` *   html: html\`<p>Dear \${person.name}</p><a href="\${url}">Read the papers</a>\` });\n` +
      ` * \`\`\`\n` +
      ` *\n` +
      ` * Each call is a database call of this run, on its budget. */\n` +
      `declare const mail: ScMail;`,
  );
  parts.push(
    `/** Markup with every inserted value escaped. Nest it for lists and\n` +
      ` * conditions; \`html.raw(s)\` is markup this code vouches for:\n` +
      ` *\n` +
      ` * \`\`\`js\n` +
      ` * html\`<ul>\${items.map((i) => html\`<li>\${i.title}</li>\`)}</ul>\`\n` +
      ` * \`\`\`\n` +
      ` *\n` +
      ` * An unquoted attribute value, and a \`javascript:\` link, are refused. */\n` +
      `declare const html: ScHtmlTag;`,
  );
  parts.push(
    `/** Print HTML, or an application's page, to a PDF in a file store, with\n` +
      ` * the server's own browser. The bytes never enter the body:\n` +
      ` *\n` +
      ` * \`\`\`js\n` +
      ` * const { sha256 } = await pdf.render(html\`<h1>\${meeting.title}</h1>\${body}\`,\n` +
      ` *   { to: fs("records").open("minutes/" + meeting.id + ".pdf"), minRole: 40 });\n` +
      ` * \`\`\`\n` +
      ` *\n` +
      ` * \`pdf.build({ parts, to })\` merges parts into a pack, \`pdf.inspect(file)\`\n` +
      ` * says what a file is, \`pdf.text(file)\` reads its text and\n` +
      ` * \`pdf.thumbnail(file, { to })\` draws a page as a PNG.\n` +
      ` *\n` +
      ` * Rendering is refused inside \`db.transaction()\`. Each call is a database call of this\n` +
      ` * run: give the body a \`timeout_ms\` that leaves it time. */\n` +
      `declare const pdf: ScPdf;`,
  );
  parts.push(
    `/** Call an HTTP endpoint. The web's \`fetch\`, with the web's rules: a\n` +
      ` * non-2xx status is an answer rather than a throw, and only a transport\n` +
      ` * failure rejects (with a \`TypeError\`).\n` +
      ` *\n` +
      ` * \`\`\`js\n` +
      ` * const res = await fetch("https://api.example.com/rates", {\n` +
      ` *   headers: { authorization: "Bearer " + payload.token },\n` +
      ` * });\n` +
      ` * if (!res.ok) throw new Error("rates: " + res.status);\n` +
      ` * const { usd } = await res.json();\n` +
      ` * \`\`\`\n` +
      ` *\n` +
      ` * Bounded like everything else a body reaches: 50 requests per run, each\n` +
      ` * clamped to what is left of this code's \`timeout_ms\`, and a response of\n` +
      ` * at most 8 MB. Only a code body has it — a formula evaluates without\n` +
      ` * it. */\ndeclare function fetch(\n` +
      `  url: string,\n` +
      `  options?: ScFetchOptions,\n` +
      `): Promise<ScResponse>;\n` +
      `declare const Headers: typeof ScHeaders;\n` +
      `declare const Response: typeof ScResponse;`,
  );
  parts.push(
    `/** The file stores. \`fs(name)\` is one store, \`open\` is a reference to a\n` +
      ` * path in it — no I/O, and the path need not exist — and everything that\n` +
      ` * touches bytes is awaited:\n` +
      ` *\n` +
      ` * \`\`\`js\n` +
      ` * const theFile = fs("uploads").open("the_file.txt");\n` +
      ` * if (await theFile.exists()) {\n` +
      ` *   const theString = await theFile.text();\n` +
      ` * }\n` +
      ` * await fs("uploads").open("reports/summary.json").write({ rows: 12 });\n` +
      ` * \`\`\`\n` +
      ` *\n` +
      ` * Bounded like everything else a body reaches: 100 operations per run and\n` +
      ` * 8 MB across the boundary per read or write. Only a code body has it — a\n` +
      ` * formula evaluates without it. */\ndeclare const fs: ScFs;`,
  );
  parts.push(
    `/** This server's other triggers. \`trigger(name)\` is a handle — nothing\n` +
      ` * happens until \`run()\`:\n` +
      ` *\n` +
      ` * \`\`\`js\n` +
      ` * const archived = await trigger("archive_done").run({ before: payload.today });\n` +
      ` * await trigger("send_invoice").asUser().run({ id: row.id });\n` +
      ` * \`\`\`\n` +
      ` *\n` +
      ` * It runs the trigger the admin configured, through the same path every\n` +
      ` * other event takes: its \`only if\` runs, a disabled one stays disabled,\n` +
      ` * and the cascade is bounded — a chain five deep is refused, naming it.\n` +
      ` * Bounded like everything else a body reaches: 20 runs per body, each\n` +
      ` * clamped to what is left of this code's \`timeout_ms\`. Only a code body\n` +
      ` * has it — a formula evaluates without it. */\ndeclare const trigger: ScTriggers;`,
  );
  // Declared only when this server's modules supply something: a handle with
  // nothing on it completes nothing, and would only suggest that a module
  // function exists somewhere.
  if (functions.length > 0) {
    parts.push(
      `/** The functions this server's installed modules supply.\n` +
        ` *\n` +
        ` * \`\`\`js\n` +
        ` * const html = await modfn.md_to_html(row.notes);\n` +
        ` * const lat = await modfn("@saltcorn/nominatim-geocode").geocode_lat(q);\n` +
        ` * \`\`\`\n` +
        ` *\n` +
        ` * **Everything is awaited**, including the functions that are\n` +
        ` * synchronous inside the module: the call crosses to the isolate that\n` +
        ` * module was loaded on, which is where its state is. A name two\n` +
        ` * modules supply has no short form — say which with \`modfn(name)\`.\n` +
        ` * Bounded like everything else a body reaches: 100 calls per run, each\n` +
        ` * clamped to what is left of this code's \`timeout_ms\`. A formula may\n` +
        ` * call one too, but only with columns, Ⱶ-join values and literals as\n` +
        ` * arguments. */\ndeclare const modfn: ScModuleFns;`,
    );
  }
  return `${parts.join("\n\n")}\n`;
}

/** The web globals a code body has (TODO F1.2, F1.3): base64, the UTF-8
 * codecs and \`crypto\`. The editor's lib is \`es2022\` with no DOM, so they are
 * declared here — a transcription of \`sc-expr\`'s \`SETUP\` and fetch
 * prelude, on the same terms as {@link chainDeclarations}. */
export function webDeclarations(): string {
  return `
/** Base64 of a binary string (one character per byte, up to U+00FF). For
 * text, encode it first: \`btoa(String.fromCharCode(...new TextEncoder().encode(text)))\`. */
declare function btoa(data: string): string;
/** The binary string a base64 string encodes. Throws on anything not base64. */
declare function atob(data: string): string;

/** UTF-8, the only encoding there is here. */
declare class TextEncoder {
  readonly encoding: "utf-8";
  encode(input?: string): Uint8Array;
  encodeInto(source: string, destination: Uint8Array): { read: number; written: number };
}

/** UTF-8 only. \`fatal: true\` throws on bytes that are not UTF-8 instead of
 * decoding them as U+FFFD. There is no streaming: decode the whole buffer. */
declare class TextDecoder {
  constructor(label?: "utf-8" | "utf8", options?: { fatal?: boolean; ignoreBOM?: boolean });
  readonly encoding: "utf-8";
  readonly fatal: boolean;
  readonly ignoreBOM: boolean;
  decode(input?: ArrayBuffer | ArrayBufferView): string;
}

type ScHash = "SHA-256" | "SHA-384" | "SHA-512";
type ScBytes = ArrayBuffer | ArrayBufferView;

/** An HMAC key from \`crypto.subtle.importKey\`. Its bytes are not readable
 * from the object. */
declare class CryptoKey {
  readonly type: "secret";
  readonly extractable: boolean;
  readonly algorithm: { name: "HMAC"; hash: { name: ScHash }; length: number };
  readonly usages: ReadonlyArray<"sign" | "verify">;
}

/** The Web Crypto subset this sandbox has: SHA-2 digests and HMAC. */
interface ScSubtle {
  digest(algorithm: ScHash | { name: ScHash }, data: ScBytes): Promise<ArrayBuffer>;
  importKey(
    format: "raw",
    keyData: ScBytes,
    algorithm: { name: "HMAC"; hash: ScHash | { name: ScHash } },
    extractable: boolean,
    keyUsages: Array<"sign" | "verify">,
  ): Promise<CryptoKey>;
  exportKey(format: "raw", key: CryptoKey): Promise<ArrayBuffer>;
  sign(algorithm: "HMAC" | { name: "HMAC" }, key: CryptoKey, data: ScBytes): Promise<ArrayBuffer>;
  /** Compared in constant time. */
  verify(
    algorithm: "HMAC" | { name: "HMAC" },
    key: CryptoKey,
    signature: ScBytes,
    data: ScBytes,
  ): Promise<boolean>;
}

/** Passwords, hashed the way this server hashes its own accounts' (argon2id).
 * The work happens off the JavaScript thread, so it does not count against
 * the body's time slice.
 *
 * \`\`\`js
 * const hash = await crypto.password.hash(body.password); // store this
 * if (!(await crypto.password.verify(body.password, row.hash))) throw httpError(403, "wrong password");
 * \`\`\` */
interface ScPassword {
  hash(password: string): Promise<string>;
  /** False for a wrong password; throws when \`hash\` is not a password hash. */
  verify(password: string, hash: string): Promise<boolean>;
}

/** Answer the HTTP caller with \`status\` (400–599) and \`{ error: message }\`,
 * or \`body\` when given. It throws, so write \`throw httpError(…)\` to say so.
 * Only a body serving a request (a custom query, a trigger called as an
 * endpoint) has a caller to answer; anywhere else it is a failure. */
declare function httpError(status: number, message?: string, body?: unknown): never;

/** What \`response(…)\` answers: return it from the body. */
interface ScHttpAnswer {
  readonly status: number;
  readonly headers: ReadonlyArray<[string, string]>;
  readonly body: unknown;
}

/** A success with a status (200–599) and headers of the body's choosing:
 * \`return response({ status: 201, headers: { "x-id": id }, body: { id } })\`.
 * The server's own headers (\`set-cookie\`, the CSP, framing) are refused, and
 * so is \`content-type\` on a JSON body.
 *
 * A \`Uint8Array\` body is served as raw bytes under the \`content-type\` the
 * headers name. A **file** (\`file: fs(store).open(path)\`) is streamed by the
 * server with Range support and no size limit, named \`filename\` (default: the
 * file's own) and saved rather than shown when \`download\` is true — this is
 * how a query decides who may download a file (a password, an expiry, a
 * revoked share). Set the query's response type to \`bytes\` so its client
 * method returns a \`Blob\`. */
declare function response(init: {
  status?: number;
  headers?: Record<string, string> | [string, string][];
  body?: unknown;
} | {
  file: ScFile;
  filename?: string;
  download?: boolean;
  headers?: Record<string, string> | [string, string][];
}): ScHttpAnswer;

/** Randomness, digests, HMAC and password hashes. Never hand-write SHA or
 * base64 in a body. */
declare const crypto: {
  /** Fill an integer typed array with random values (at most 65 536 bytes)
   * and return it. */
  getRandomValues<T extends Int8Array | Uint8Array | Uint8ClampedArray | Int16Array | Uint16Array | Int32Array | Uint32Array | BigInt64Array | BigUint64Array>(array: T): T;
  /** A random version-4 UUID. */
  randomUUID(): string;
  readonly subtle: ScSubtle;
  readonly password: ScPassword;
};

/** A rate: \`max\` per \`window\` (\`"30s"\`, \`"15m"\`, \`"1h"\`, \`"1d"\`, or
 * milliseconds; default \`"1m"\`). \`max\` is also the burst. */
interface ScRate {
  max: number;
  window?: string | number;
}

/** A token bucket per key, counted in this application's own namespace.
 * \`ratelimit.check("share:" + query.token, { max: 5, window: "15m" })\` is
 * how a password-protected share limits guesses per share. */
declare const ratelimit: {
  /** Count one hit on \`key\`: true while under the limit, false over it. */
  hit(key: string, rate: ScRate): boolean;
  /** Count one hit on \`key\`, and throw \`httpError(429)\` with
   * \`{ error, retry_after }\` when over the limit. */
  check(key: string, rate: ScRate): void;
};

/** A row's collaborative document, as \`live.document(stream, key)\` opens it.
 * Every method answers the text after it. */
interface ScLiveDocument {
  text(): Promise<string>;
  /** The document as HTML, everything typed in it escaped: markup for
   * \`html\`\`…\`\` and \`pdf.render\`. */
  html(): Promise<ScHtml>;
  append(text: string): Promise<string>;
  insert(index: number, text: string): Promise<string>;
  delete(index: number, count: number): Promise<string>;
  edit(index: number, deleteCount: number, insert?: string): Promise<string>;
}

/** What \`live.stream(...)\` answers: return it from a query whose response is
 * a stream. */
interface ScStreamHandle {
  readonly status: number;
}

/** Live updates: publish to an internal stream, edit a collaborative document,
 * or — the answer of a query whose response type is \`stream\` — hand the
 * caller a row's document or topic:
 * \`return live.stream("pad_doc", link.pad, { write: link.mode === "edit" })\`.
 * The query is the access check; it runs again when a table it read (or
 * named in \`watch\`) is written, and a run that no longer returns the same
 * handle ends the page's subscription. */
declare const live: {
  publish(stream: string, topic: string | number | null, value: unknown): string | null;
  publish(stream: string, value: unknown): string | null;
  document(stream: string, key: string | number): ScLiveDocument;
  stream(
    stream: string,
    key: string | number,
    options?: { write?: boolean; watch?: string[] },
  ): ScStreamHandle;
};
`;
}

/** The whole ambient library handed to the editor. */
export function codeLibrary(
  tables: TableInfo[],
  scope: CodeScope,
  functions: ModuleFunctionInfo[] = [],
  libraries: string[] = [],
): string {
  return [
    "// The Saltcorn code sandbox, as types. Generated by the admin UI from this",
    "// server's tables; not a file in any project.",
    "",
    chainDeclarations(),
    webDeclarations(),
    fileDeclarations(),
    triggerDeclarations(),
    modelDeclarations(),
    llmDeclarations(),
    oauthDeclarations(),
    mailDeclarations(),
    moduleFunctionDeclarations(functions),
    tableDeclarations(tables),
    scopeDeclarations(scope, tables, functions),
    libDeclarations(libraries),
  ].join("\n");
}

/** `lib(name)`, the code libraries' import (TODO F3), typed with the names
 * there are. What a library exports is not typed: it is whatever its code
 * assigns, so `any` — a wrong-but-quiet type is worse than an honest one. */
export function libDeclarations(names: string[]): string {
  const unique = [...new Set(names)].sort();
  const param = unique.length > 0 ? unique.map((n) => JSON.stringify(n)).join(" | ") : "string";
  return (
    `/** Import a code library: shared code an admin keeps under Settings →\n` +
    ` * Development → Code library. An application's own library of the name wins\n` +
    ` * over the instance-wide one; a trigger imports instance-wide ones only.\n` +
    ` *\n` +
    ` * \`\`\`js\n` +
    ` * const { requireUser } = lib("auth");\n` +
    ` * \`\`\`\n` +
    ` *\n` +
    ` * The library runs with this run's own \`db\`, \`fs\`, \`fetch\` and \`user\`, once\n` +
    ` * per run however often it is imported. */\n` +
    `declare function lib(name: ${param}): any;\n`
  );
}

/** The catalog the declarations are built from, read once per page.
 *
 * Cached as the *promise*, so two editors opening at once make one round of
 * requests. Not invalidated: a table added in another tab changes what a body
 * can reach, and the admin reloads to see it — the cost of being wrong is a
 * missing completion, and the cost of re-reading the whole catalog on every
 * keystroke-adjacent event is worse. */
let catalogCache: Promise<TableInfo[]> | null = null;

/** Read every table and its fields.
 *
 * One request per table, in parallel, because that is the API the admin UI has
 * (`listFields` is per-table). A table whose fields cannot be read is kept with
 * no columns rather than dropped: `db.<name>` still exists in the sandbox, so it
 * should still exist in the completions. */
export async function loadCatalog(): Promise<TableInfo[]> {
  const tables = await api.listTables();
  return await Promise.all(
    tables.map(async (table): Promise<TableInfo> => {
      try {
        const fields = await api.listFields(table.name);
        return {
          name: table.name,
          columns: fields.map((field) => {
            const kind = field.kind as { type?: string; target_table?: string } | null;
            return {
              name: field.name,
              type: field.type,
              sqlType: field.sql_type,
              required: field.required,
              keyTo: kind?.type === "key" ? kind.target_table : undefined,
            };
          }),
        };
      } catch {
        return { name: table.name, columns: [] };
      }
    }),
  );
}

/** [`loadCatalog`] once per page. */
export function catalog(): Promise<TableInfo[]> {
  catalogCache ??= loadCatalog();
  return catalogCache;
}

/** The module functions, cached like the catalog and for its reasons.
 *
 * Read from `listModules`, which is the API this server already has for the
 * Modules tab: a module that loaded reports what it supplies, and one that did
 * not supplies nothing — which is exactly what should be completed. */
let moduleFunctionCache: Promise<ModuleFunctionInfo[]> | null = null;

/** Every function every loaded module supplies. */
export async function loadModuleFunctions(): Promise<ModuleFunctionInfo[]> {
  try {
    const listed = await api.listModules();
    return listed.modules.flatMap((module) =>
      module.functions.map((fn) => ({
        module: module.name,
        name: fn.name,
        description: fn.description,
        isAsync: fn.is_async,
        arguments: fn.arguments.map((argument) => ({
          name: argument.name,
          type: argument.type ?? null,
        })),
      })),
    );
  } catch {
    // A server built without module support answers this with a configuration
    // error, and an admin editing a body should still get their completions.
    return [];
  }
}

/** [`loadModuleFunctions`] once per page. */
export function moduleFunctions(): Promise<ModuleFunctionInfo[]> {
  moduleFunctionCache ??= loadModuleFunctions();
  return moduleFunctionCache;
}

/** The code libraries' names, cached like the catalog — but forgotten when the
 * Code library screen saves or deletes one, since that screen is in this page. */
let libraryNameCache: Promise<string[]> | null = null;

/** The names `lib()` can import, or none if they cannot be read. */
export function libraryNames(): Promise<string[]> {
  libraryNameCache ??= api
    .listCodeLibraries()
    .then((listed) => listed.map((l) => l.name))
    .catch(() => []);
  return libraryNameCache;
}

/** Read the names again next time — after a library is saved or deleted. */
export function forgetLibraryNames(): void {
  libraryNameCache = null;
}
