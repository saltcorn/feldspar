# Saltcorn v2 — Feedback from building an application with Claude Code (AF1)

What is left of the problems a coding agent ran into while building an application with the IDE's
Claude Code (feedback of 2026-12-26). What was fixed at once is in [CHANGELOG](./CHANGELOG),
"Fixes from building an application with Claude Code", "More fixes from building an application
with Claude Code" and the entries above them. Each item below is a design decision or a
feature of its own.

Legend: `[ ]` todo · `[~]` in progress · `[x]` done.

- [ ] **AF1.1** (Proposed, not decided) Schema changes inside the calling run's transaction.
      `schema_edit::apply` commits its DDL on a connection of its own, then writes the overlay
      rows, reloads the catalog and tells the mounted applications. The catalog is one shared
      value for the whole process, so DDL that is not committed yet cannot be put in it: every
      other request would see tables that may be rolled back, and the run itself needs them there
      for `db.<table>`. It needs a catalog overlay a run carries, with the overlay rows written
      in the same transaction and the reload and notifications moved to `SharedTx::after_commit`.
      It would help only a run that *has* a transaction (`run_code`, a workflow step, or
      `db.transaction`).
- [x] **AF1.2** Several writes of a custom query in one transaction:
      `db.transaction(async (tx) => { … }, options)`, in any code body, rather than a
      `transaction: true` on the query. A query's other `db` calls still commit one by one.
- [ ] **AF1.3** A narrow drop grant for `@feldspar/schema`: a field with no data, or one made by
      the same run. For cleaning up after a failed step without the full `drop` switch.
- [ ] **AF1.4** Libraries kept evaluated between runs, for a library that declares itself pure
      (it is given none of the run's handles). The design evaluates a library per run on purpose:
      its handles are the run's, and its module state must not pass between callers.
- [ ] **AF1.5** `buildApplication` saves libraries from files the build wrote
      (`dist/server/*.js`), so a library cannot fall behind its source. `save_code_library`'s
      `file` reads the file once.
- [ ] **AF1.6** A setting, with a cap, for the one-second compute limit of one query. A body that
      computes holds its isolate, so it would need one of its own.
- [ ] **AF1.7** A run outside a request, for a conversion of a large table that does not fit in
      200 database calls and 60 seconds.
- [x] **AF1.8** `view_app` as a test user of a chosen role instead of the terminal's admin: `user`,
      a check user's email or a role's name. With `session`, two people of two roles can have one
      page open.
- [x] **AF1.9** `run_code` as a given `user` or `role`, to try a query's access rules. Only with
      `rollback: true`.
- [x] **AF1.10** `db.t.updateMany([{ id, values }])`: one database call, all rows or none, that still
      validates, checks ownership and fires triggers. It is one statement per row underneath, so
      the bound is 1000 rows a call.
- [x] **AF1.11** `undo` narrowed to several tables at once: its payload's `table` may be an array. The
      undo changeset records them in a new column, `undo_tables`.
- [ ] **AF1.12** Writes of many rows as one statement. `updateMany` and an `insert` of an array
      write one row at a time (about 4 ms a row on the reporter's machine, against under 1 ms in
      SQL). A set-based path needs the row layer to validate, check ownership, fill defaults and
      collect the old rows for a whole batch, and must fall back to one at a time for a table with
      row-level security, provided rows or a trigger that runs before the write.
- [ ] **AF1.13** Writes of `db.sql` on `table_changes` streams. A stream is fed by the row layer,
      which `db.sql` does not go through; the change log records such a write on a table that keeps
      history. Sending from the log needs a reader of it after each commit that skips what the row
      layer already sent. Until then it is documented.
- [ ] **AF1.14** CSS made per page (a theme a user edits) under the default content security policy,
      which refuses an inline `<style>`: a nonce a page's own server gives it, or a custom query that
      answers a stylesheet from the application's own origin.
- [ ] **AF1.15** Checklist `http.*` steps that POST to a query which only reads still count as
      writing. A step marked read-only by whoever writes it (an agent, often) would undo the guard
      that only a person may lift on production; a custom query declared read-only, and run so by
      the database, would not.
- [ ] **AF1.16** The fields a custom query's refusals carry, declared beside its `returns`, so that
      the generated client types `ClientError.body`. Today it is `any`.
