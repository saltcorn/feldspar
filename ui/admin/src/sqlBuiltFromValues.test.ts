/**
 * The editor's mark on a `db.sql()` statement built from values
 * (TODO-security-monitoring SM6.6). The cases are the Rust scanner's
 * (`crates/sc-expr/src/code_sql.rs`), so the editor and a save agree.
 */

import { describe, expect, it } from "vitest";

import { sqlBuiltFromValues, sqlBuiltMessage } from "./sqlBuiltFromValues";

const forms = (code: string) => sqlBuiltFromValues(code).map((f) => [f.line, f.form]);

describe("a db.sql() statement built from values", () => {
  it("is found as a template with ${…} or as a + concatenation", () => {
    const code = [
      "const owner = row.owner;",
      "const a = await db.sql(`select * from books where owner = '${owner}'`);",
      `const b = await db.sql("select * from books where owner = '" + owner + "'", []);`,
      "const c = await db",
      "  .sql(",
      "    'select ' + cols + ' from books');",
    ].join("\n");
    expect(forms(code)).toEqual([
      [2, "template"],
      [3, "concatenation"],
      [5, "concatenation"],
    ]);
    expect(sqlBuiltFromValues(code)[0].column).toBe(20);
    expect(sqlBuiltMessage("template")).toContain("$1");
  });

  it("is not a constant with bound values, a comment or a string", () => {
    const code = [
      "// db.sql(`x ${y}`) in a comment",
      `const s = "db.sql('a' + b)";`,
      'await db.sql("select * from books where owner = $1 and pages > $2", [owner, n + 1]);',
      "await db.sql(`select title\n  from books where id = any($1)`, [ids]);",
      "await db.sql(query, [`${owner}`]);",
      "const total = sql + 1;",
    ].join("\n");
    expect(forms(code)).toEqual([]);
  });
});
