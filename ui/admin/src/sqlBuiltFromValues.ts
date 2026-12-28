/**
 * `db.sql()` statements built from values (TODO-security-monitoring SM6.6), for
 * the code editor to mark while the body is written.
 *
 * A port of `sc_expr::sql_built_from_values` (`crates/sc-expr/src/code_sql.rs`):
 * the same scan, so the editor and the save's answer flag the same calls. It
 * skips comments, strings and templates and reads only the top level of the
 * first argument of a call to a method named `sql`. A statement whose text is a
 * template literal with `${…}`, or is joined with `+`, is reported; a constant
 * with bound values (`db.sql("… = $1", [v])`) is not.
 */

export type SqlBuiltForm = "template" | "concatenation";

export interface SqlBuiltFromValues {
  /** 1-based line of the call's `sql`. */
  line: number;
  /** 1-based column of the `sql`. */
  column: number;
  form: SqlBuiltForm;
}

/** The warning the editor shows, in the save's words. */
export function sqlBuiltMessage(form: SqlBuiltForm): string {
  const how = form === "template" ? "a template literal with `${…}`" : "strings joined with `+`";
  return (
    `The statement given to \`db.sql()\` is built from ${how}, so a value becomes part of ` +
    "the SQL (SQL injection when it comes from a caller). Write the statement as one " +
    'constant and pass the values bound: `db.sql("select * from books where owner = $1", [owner])`'
  );
}

const isIdent = (c: string) => /[A-Za-z0-9_$]/.test(c) || c.charCodeAt(0) >= 0x80;

export function sqlBuiltFromValues(code: string): SqlBuiltFromValues[] {
  const found: SqlBuiltFromValues[] = [];
  let i = 0;
  while (i < code.length) {
    const c = code[i];
    if (c === "/" && code[i + 1] === "/") i = lineEnd(code, i);
    else if (c === "/" && code[i + 1] === "*") i = commentEnd(code, i);
    else if (c === "'" || c === '"') i = stringEnd(code, i);
    else if (c === "`") i = templateEnd(code, i)[0];
    else if (isIdent(c)) {
      const start = i;
      while (i < code.length && isIdent(code[i])) i++;
      if (code.slice(start, i) === "sql" && afterDot(code, start)) {
        const open = skipSpace(code, i);
        if (open !== null && code[open] === "(") {
          const form = firstArgument(code, open + 1);
          if (form) {
            const before = code.slice(0, start);
            const line = before.split("\n").length;
            const column = start - before.lastIndexOf("\n");
            found.push({ line, column, form });
          }
        }
      }
    } else i++;
  }
  return found;
}

function afterDot(code: string, start: number): boolean {
  let j = start;
  while (j > 0 && /\s/.test(code[j - 1])) j--;
  return j > 0 && code[j - 1] === "." && !(j > 1 && code[j - 2] === ".");
}

function skipSpace(code: string, i: number): number | null {
  for (;;) {
    if (i >= code.length) return null;
    const c = code[i];
    if (/\s/.test(c)) i++;
    else if (c === "/" && code[i + 1] === "/") i = lineEnd(code, i);
    else if (c === "/" && code[i + 1] === "*") i = commentEnd(code, i);
    else return i;
  }
}

function firstArgument(code: string, i: number): SqlBuiltForm | null {
  let depth = 0;
  let form: SqlBuiltForm | null = null;
  let operand = false;
  while (i < code.length) {
    const c = code[i];
    if (c === "/" && code[i + 1] === "/") i = lineEnd(code, i);
    else if (c === "/" && code[i + 1] === "*") i = commentEnd(code, i);
    else if (c === "'" || c === '"') {
      i = stringEnd(code, i);
      operand = true;
    } else if (c === "`") {
      const [end, substituted] = templateEnd(code, i);
      if (substituted && depth === 0) form ??= "template";
      i = end;
      operand = true;
    } else if (c === "(" || c === "[" || c === "{") {
      depth++;
      i++;
      operand = false;
    } else if (c === ")" || c === "]" || c === "}") {
      if (depth === 0) return form;
      depth--;
      i++;
      operand = true;
    } else if (c === "," && depth === 0) return form;
    else if (c === "+" && code[i + 1] === "+") i += 2;
    else if (c === "+" && code[i + 1] === "=") {
      i += 2;
      operand = false;
    } else if (c === "+") {
      if (operand && depth === 0) form = "concatenation";
      i++;
      operand = false;
    } else if (/\s/.test(c)) i++;
    else if (isIdent(c) || c === ".") {
      i++;
      operand = true;
    } else {
      i++;
      operand = false;
    }
  }
  return form;
}

function lineEnd(code: string, i: number): number {
  const n = code.indexOf("\n", i);
  return n < 0 ? code.length : n;
}

function commentEnd(code: string, i: number): number {
  const n = code.indexOf("*/", i + 2);
  return n < 0 ? code.length : n + 2;
}

function stringEnd(code: string, i: number): number {
  const quote = code[i];
  let j = i + 1;
  while (j < code.length) {
    const c = code[j];
    if (c === "\\") j += 2;
    else if (c === quote) return j + 1;
    else if (c === "\n") return j;
    else j++;
  }
  return code.length;
}

function templateEnd(code: string, i: number): [number, boolean] {
  let j = i + 1;
  let substituted = false;
  while (j < code.length) {
    const c = code[j];
    if (c === "\\") j += 2;
    else if (c === "`") return [j + 1, substituted];
    else if (c === "$" && code[j + 1] === "{") {
      substituted = true;
      j = substitutionEnd(code, j + 2);
    } else j++;
  }
  return [code.length, substituted];
}

function substitutionEnd(code: string, i: number): number {
  let depth = 0;
  while (i < code.length) {
    const c = code[i];
    if (c === "/" && code[i + 1] === "/") i = lineEnd(code, i);
    else if (c === "/" && code[i + 1] === "*") i = commentEnd(code, i);
    else if (c === "'" || c === '"') i = stringEnd(code, i);
    else if (c === "`") i = templateEnd(code, i)[0];
    else if (c === "{") {
      depth++;
      i++;
    } else if (c === "}" && depth === 0) return i + 1;
    else if (c === "}") {
      depth--;
      i++;
    } else i++;
  }
  return code.length;
}
