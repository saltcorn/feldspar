# Saltcorn v2 — Feedback from building an application with Claude Code (AF1)

What is left of the problems a coding agent ran into while building an application with the IDE's
Claude Code (feedback of 2026-12-26). What was fixed at once is in [CHANGELOG](./CHANGELOG),
"Fixes from building an application with Claude Code" and "More fixes from building an application
with Claude Code". Each item below is a design decision or a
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
- [ ] **AF1.8** `view_app` as a test user of a chosen role instead of the terminal's admin.
      `signed_out` and `within` are what there is now, and the terminal's `session`, whose
      pages are all the same admin's. Two people of two roles on one page needs this.
- [ ] **AF1.9** `run_code` as a given user or role, to try a query's access rules.
- [ ] **AF1.10** A set-based write in the row layer, `db.t.updateMany([{ id, values }])`: one database
      call that still validates, checks ownership and fires triggers. Until then one `db.sql`
      statement does many rows in one call and one undo step, without those.
- [ ] **AF1.11** `undo` narrowed to several tables at once (its payload's `table` is one name). An undo
      changeset records one `undo_table`, so this needs a list there, and `undone` and
      `session_undo_target` reading it.
