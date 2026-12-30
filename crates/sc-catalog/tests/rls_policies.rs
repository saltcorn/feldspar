//! Phase 6 integration test: RLS policy generation and the caller-context
//! runner, against a real database (§7.3, §6).
//!
//! The server-level test proves the end-to-end behaviour; this proves the
//! storage-layer primitives directly — that `enable_rls` actually emits the
//! four policies with `FORCE`, that `disable_rls` removes them cleanly, and
//! that `run_in_context` sets the GUCs a policy reads.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use sc_types::Role;
use std::sync::Arc;

use sc_catalog::{
    Catalog, DataFieldKind, FieldMeta, Principal, TableMeta, bootstrap_field_meta,
    bootstrap_table_meta, disable_rls, enable_rls, run_in_context, save_field_meta,
    save_table_meta,
};
use sc_db::DatabaseDriver;
use sc_db_postgres::PgDriver;
use sc_error::Result;
use sc_query::{Projection, Select, Source, Statement};
use sc_test_harness::TestDb;

async fn catalog(db: &TestDb) -> Result<Catalog> {
    // No `users` table here (that lives above this crate, in `sc-auth`): with no
    // user fields declared, a `user.email` reference validates unchecked, which
    // is all this storage-layer test needs.
    let driver = Arc::new(PgDriver::from_pool(db.pool().clone()));
    let catalog = Catalog::init(driver as Arc<dyn DatabaseDriver>).await?;
    bootstrap_table_meta(&catalog).await?;
    Ok(catalog)
}

/// The policy names Postgres reports for a table, sorted.
async fn policies(db: &TestDb, table: &str) -> Vec<String> {
    let client = db.client().await.unwrap();
    let rows = client
        .query(
            "SELECT policyname FROM pg_policies WHERE tablename = $1 ORDER BY policyname",
            &[&table],
        )
        .await
        .unwrap();
    rows.iter().map(|r| r.get::<_, String>(0)).collect()
}

/// Whether the table has RLS enabled and forced.
async fn rls_flags(db: &TestDb, table: &str) -> (bool, bool) {
    let client = db.client().await.unwrap();
    let row = client
        .query_one(
            "SELECT relrowsecurity, relforcerowsecurity FROM pg_class WHERE relname = $1",
            &[&table],
        )
        .await
        .unwrap();
    (row.get(0), row.get(1))
}

async fn configure_formula(catalog: &Catalog, table: &str, formula: &str) -> Result<()> {
    let mut meta = TableMeta::new(table);
    meta.set_ownership_formula(Some(formula));
    meta.set_rls_enabled(true);
    save_table_meta(catalog, &meta).await
}

#[tokio::test]
async fn enable_creates_four_forced_policies_and_disable_removes_them() -> Result<()> {
    let db = TestDb::new().await?;
    db.client()
        .await?
        .batch_execute("CREATE TABLE posts (id bigint primary key, owner text)")
        .await
        .map_err(|e| sc_error::Error::database(e.to_string()))?;
    let catalog = catalog(&db).await?;
    catalog.reload().await?;
    configure_formula(&catalog, "posts", "owner === user.email").await?;

    let table = catalog.require("posts")?;
    enable_rls(&catalog, &table).await?;

    // Four policies, one per command, and both RLS flags set (FORCE is what
    // makes the policies bite for the owning connection at all).
    assert_eq!(
        policies(&db, "posts").await,
        vec![
            "sc_owner_delete",
            "sc_owner_insert",
            "sc_owner_select",
            "sc_owner_update",
        ]
    );
    assert_eq!(rls_flags(&db, "posts").await, (true, true));

    // Enabling again is idempotent — the drop-then-create recreates, never
    // duplicates (a formula edit takes this path).
    let table = catalog.require("posts")?;
    enable_rls(&catalog, &table).await?;
    assert_eq!(policies(&db, "posts").await.len(), 4);

    // Disable leaves no policy debris and clears both flags.
    disable_rls(&catalog, "posts").await?;
    assert!(policies(&db, "posts").await.is_empty());
    assert_eq!(rls_flags(&db, "posts").await, (false, false));
    Ok(())
}

/// Bare operation flags, with no column in the formula, have policies like any
/// other formula: "anybody may read and add rows, nobody may change them".
#[tokio::test]
async fn a_formula_of_bare_operation_flags_becomes_policies() -> Result<()> {
    let db = TestDb::new().await?;
    db.client()
        .await?
        .batch_execute(
            "CREATE TABLE posts (id bigint primary key, owner text); \
             CREATE TABLE notes (id bigint primary key, owner text)",
        )
        .await
        .map_err(|e| sc_error::Error::database(e.to_string()))?;
    let catalog = Arc::new(catalog(&db).await?);
    db.on_teardown(catalog.teardown_hook());
    catalog.reload().await?;
    for (name, formula) in [
        ("posts", "_read || _insert"),
        ("notes", "_read === true || _insert === true"),
    ] {
        configure_formula(&catalog, name, formula).await?;
        let table = catalog.require(name)?;
        enable_rls(&catalog, &table).await?;
        assert_eq!(policies(&db, name).await.len(), 4, "{formula}");
        assert_eq!(rls_flags(&db, name).await, (true, true));

        let client = db.client().await?;
        let rows = client
            .query(
                "SELECT policyname, coalesce(qual, with_check) FROM pg_policies \
                 WHERE tablename = $1 ORDER BY policyname",
                &[&name],
            )
            .await
            .map_err(|e| sc_error::Error::database(e.to_string()))?;
        // What each policy lets a row through on, evaluated by Postgres.
        for row in rows {
            let (name, sql): (String, String) = (row.get(0), row.get(1));
            let allows: bool = client
                .query_one(&format!("SELECT coalesce(({sql}), false)"), &[])
                .await
                .map_err(|e| sc_error::Error::database(e.to_string()))?
                .get(0);
            let expected = matches!(name.as_str(), "sc_owner_select" | "sc_owner_insert");
            assert_eq!(allows, expected, "{formula}: {name} is {sql}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn run_in_context_sets_the_caller_gucs_a_policy_reads() -> Result<()> {
    let db = TestDb::new().await?;
    db.client()
        .await?
        .batch_execute(
            "CREATE TABLE posts (id bigint primary key, owner text); \
             INSERT INTO posts VALUES (1, 'alice@example.com'), (2, 'bob@example.com')",
        )
        .await
        .map_err(|e| sc_error::Error::database(e.to_string()))?;
    let catalog = catalog(&db).await?;
    catalog.reload().await?;
    configure_formula(&catalog, "posts", "owner === user.email").await?;
    let table = catalog.require("posts")?;
    enable_rls(&catalog, &table).await?;

    let select = Statement::Select(Box::new(
        Select::from(Source::table("posts")).columns(vec![Projection::all()]),
    ));

    // Alice's context: only her row is visible through the SELECT policy.
    let alice = Principal::recorded(
        Role::of(80),
        Some(serde_json::json!({ "email": "alice@example.com" })),
    );
    let rows = run_in_context(
        &catalog,
        sc_catalog::Unchecked::vouched(&alice, "test"),
        &select,
    )
    .await?;
    assert_eq!(rows.len(), 1);

    // An admin context (role 1) clears the role floor and sees both rows even
    // though the table is FORCE'd.
    let admin = Principal::recorded(Role::ADMIN, None);
    let rows = run_in_context(
        &catalog,
        sc_catalog::Unchecked::vouched(&admin, "test"),
        &select,
    )
    .await?;
    assert_eq!(rows.len(), 2);

    // An anonymous context (role 100, no user) sees nothing — the policy fails
    // closed when the user GUC is unset.
    let anon = Principal::anonymous();
    let rows = run_in_context(
        &catalog,
        sc_catalog::Unchecked::vouched(&anon, "test"),
        &select,
    )
    .await?;
    assert!(rows.is_empty());
    Ok(())
}

/// The bug report, under RLS: an anonymous caller never owns a row, so the
/// policy for `owner === user.email` must not admit the `owner IS NULL` rows
/// when no user GUC is set — an unset GUC's `user.email` is NULL too.
#[tokio::test]
async fn an_anonymous_context_does_not_own_the_null_owner_rows() -> Result<()> {
    let db = TestDb::new().await?;
    db.client()
        .await?
        .batch_execute(
            "CREATE TABLE strict_posts (id bigint primary key, owner text); \
             INSERT INTO strict_posts VALUES (1, 'alice@example.com'), (2, NULL); \
             CREATE TABLE loose_posts (LIKE strict_posts INCLUDING ALL); \
             INSERT INTO loose_posts SELECT * FROM strict_posts",
        )
        .await
        .map_err(|e| sc_error::Error::database(e.to_string()))?;
    let catalog = catalog(&db).await?;
    catalog.reload().await?;
    let anon = Principal::anonymous();
    let alice = Principal::recorded(
        Role::of(80),
        Some(serde_json::json!({ "email": "alice@example.com" })),
    );
    for (table, formula) in [
        ("strict_posts", "owner === user.email"),
        ("loose_posts", "owner == user.email"),
    ] {
        configure_formula(&catalog, table, formula).await?;
        enable_rls(&catalog, &catalog.require(table)?).await?;
        let select = Statement::Select(Box::new(
            Select::from(Source::table(table)).columns(vec![Projection::all()]),
        ));
        let rows = run_in_context(
            &catalog,
            sc_catalog::Unchecked::vouched(&anon, "test"),
            &select,
        )
        .await?;
        assert!(
            rows.is_empty(),
            "{formula}: anonymous saw {} rows",
            rows.len()
        );
        let rows = run_in_context(
            &catalog,
            sc_catalog::Unchecked::vouched(&alice, "test"),
            &select,
        )
        .await?;
        assert_eq!(rows.len(), 1, "{formula}: alice sees her own row only");
    }
    Ok(())
}

/// The `USING`/`WITH CHECK` expression Postgres stores for a policy.
async fn policy_qual(db: &TestDb, table: &str, policy: &str) -> String {
    let client = db.client().await.unwrap();
    let row = client
        .query_one(
            "SELECT qual FROM pg_policies WHERE tablename = $1 AND policyname = $2",
            &[&table, &policy],
        )
        .await
        .unwrap();
    row.get::<_, Option<String>>(0).unwrap_or_default()
}

async fn add_calc(catalog: &Catalog, table: &str, name: &str, expr: &str) -> Result<()> {
    save_field_meta(
        catalog,
        &FieldMeta::new(table, name).kind(DataFieldKind::Calc {
            expression: expr.into(),
        }),
    )
    .await
}

/// An ownership formula that names a non-stored calculated field has that
/// field's *definition* inlined into the generated policy (Phase 8) — there is
/// no `is_public` column, so the policy must reference `secret` directly.
#[tokio::test]
async fn a_calc_field_is_inlined_into_the_generated_policy() -> Result<()> {
    let db = TestDb::new().await?;
    db.client()
        .await?
        .batch_execute("CREATE TABLE docs (id bigint primary key, secret bigint)")
        .await
        .map_err(|e| sc_error::Error::database(e.to_string()))?;
    let catalog = catalog(&db).await?;
    bootstrap_field_meta(&catalog).await?;
    catalog.reload().await?;
    add_calc(&catalog, "docs", "is_public", "secret === 0").await?;
    configure_formula(&catalog, "docs", "is_public").await?;

    let docs = catalog.require("docs")?;
    enable_rls(&catalog, &docs).await?;

    let qual = policy_qual(&db, "docs", "sc_owner_select").await;
    assert!(qual.contains("secret"), "definition not inlined: {qual}");
    assert!(
        !qual.contains("is_public"),
        "calc column referenced: {qual}"
    );
    Ok(())
}

/// Enabling RLS with a formula that names a calc field whose definition does not
/// translate is refused (Phase 8) — the untranslatable construct surfaces as the
/// reason, rather than emitting a policy that would fail at query time.
#[tokio::test]
async fn enabling_rls_refuses_an_untranslatable_calc_definition() -> Result<()> {
    let db = TestDb::new().await?;
    db.client()
        .await?
        .batch_execute("CREATE TABLE docs (id bigint primary key, tags text)")
        .await
        .map_err(|e| sc_error::Error::database(e.to_string()))?;
    let catalog = catalog(&db).await?;
    bootstrap_field_meta(&catalog).await?;
    catalog.reload().await?;
    // A method call has no SQL form: the calc field is valid but untranslatable.
    add_calc(&catalog, "docs", "tagged", "tags.indexOf(\"x\") >= 0").await?;
    configure_formula(&catalog, "docs", "tagged").await?;

    let docs = catalog.require("docs")?;
    let err = enable_rls(&catalog, &docs).await.unwrap_err().to_string();
    assert!(
        err.contains("translated") || err.contains("function call"),
        "got: {err}"
    );
    Ok(())
}

/// A relation anchored at the row a key leads to (`clientⱵmembersↃclient`)
/// becomes a policy Postgres enforces: a launch, and an ad two links away from
/// its client, are visible to that client's members and to nobody else.
#[tokio::test]
async fn an_anchored_relation_becomes_a_policy() -> Result<()> {
    let db = TestDb::new().await?;
    db.client()
        .await?
        .batch_execute(
            "CREATE TABLE clients (id bigint primary key); \
             CREATE TABLE members (id bigint primary key, \
                 client bigint references clients(id), email text); \
             CREATE TABLE launches (id bigint primary key, \
                 client bigint references clients(id)); \
             CREATE TABLE ads (id bigint primary key, \
                 launch bigint references launches(id)); \
             INSERT INTO clients VALUES (1), (2); \
             INSERT INTO members VALUES (1, 1, 'alice@example.com'), (2, 2, 'bob@example.com'); \
             INSERT INTO launches VALUES (10, 1), (20, 2); \
             INSERT INTO ads VALUES (100, 10), (200, 20), (201, 20)",
        )
        .await
        .map_err(|e| sc_error::Error::database(e.to_string()))?;
    let catalog = catalog(&db).await?;
    catalog.reload().await?;
    configure_formula(
        &catalog,
        "launches",
        "clientⱵmembersↃclient.some(m => m.email === user.email)",
    )
    .await?;
    configure_formula(
        &catalog,
        "ads",
        "launchⱵclientⱵmembersↃclient.some(m => m.email === user.email)",
    )
    .await?;
    catalog.reload().await?;
    enable_rls(&catalog, &catalog.require("launches")?).await?;
    enable_rls(&catalog, &catalog.require("ads")?).await?;

    let ids = |table: &str| {
        Statement::Select(Box::new(
            Select::from(Source::table(table.to_owned())).columns(vec![Projection::all()]),
        ))
    };
    let as_user = |email: &str| {
        Principal::recorded(Role::of(80), Some(serde_json::json!({ "email": email })))
    };
    for (email, launches, ads) in [
        ("alice@example.com", 1, 1),
        ("bob@example.com", 1, 2),
        ("carol@example.com", 0, 0),
    ] {
        let who = as_user(email);
        let seen = run_in_context(
            &catalog,
            sc_catalog::Unchecked::vouched(&who, "test"),
            &ids("launches"),
        )
        .await?;
        assert_eq!(seen.len(), launches, "{email} launches");
        let seen = run_in_context(
            &catalog,
            sc_catalog::Unchecked::vouched(&who, "test"),
            &ids("ads"),
        )
        .await?;
        assert_eq!(seen.len(), ads, "{email} ads");
    }
    Ok(())
}

/// A Ↄ-aggregation policy that queries a child table whose own policy queries
/// back is refused at enablement, naming the cycle (Phase 7) — Postgres would
/// otherwise raise "infinite recursion detected in policy" at query time.
#[tokio::test]
async fn enabling_rls_refuses_a_policy_reference_cycle() -> Result<()> {
    let db = TestDb::new().await?;
    db.client()
        .await?
        .batch_execute(
            "CREATE TABLE documents (id bigint primary key, owner text); \
             CREATE TABLE shares (id bigint primary key, \
                 document bigint references documents(id), shared_with text)",
        )
        .await
        .map_err(|e| sc_error::Error::database(e.to_string()))?;
    let catalog = catalog(&db).await?;
    catalog.reload().await?;

    // documents' policy queries shares (an aggregation); enabling it alone is
    // fine because shares has no policy yet.
    configure_formula(
        &catalog,
        "documents",
        "owner === user.email || sharesↃdocument.some(s => s.shared_with === user.email)",
    )
    .await?;
    catalog.reload().await?;
    let documents = catalog.require("documents")?;
    enable_rls(&catalog, &documents).await?;

    // shares' policy queries documents back (a Ⱶ-join). Enabling it would close
    // the cycle shares → documents → shares, so it is refused by name.
    configure_formula(&catalog, "shares", "documentⱵowner === user.email").await?;
    catalog.reload().await?;
    let shares = catalog.require("shares")?;
    let err = enable_rls(&catalog, &shares).await.unwrap_err().to_string();
    assert!(err.contains("cycle"), "got: {err}");
    assert!(
        err.contains("shares") && err.contains("documents"),
        "got: {err}"
    );
    Ok(())
}

/// §7.3: a caller may always read their own `users` row. The policies are
/// generated from the table's read rule, so under RLS the database grants the
/// self-read exactly as the runtime checks do — ORed with the admin's formula,
/// and only for a select.
#[tokio::test]
async fn the_users_policies_carry_the_self_read() -> Result<()> {
    let db = TestDb::new().await?;
    db.client()
        .await?
        .batch_execute(
            "CREATE TABLE users (id uuid primary key, email text, role integer, department text); \
             INSERT INTO users VALUES \
               ('00000000-0000-4000-8000-00000000000a', 'alice@x', 80, 'ops'), \
               ('00000000-0000-4000-8000-00000000000b', 'bob@x', 80, 'ops'), \
               ('00000000-0000-4000-8000-00000000000c', 'carol@x', 80, 'sales')",
        )
        .await
        .map_err(|e| sc_error::Error::database(e.to_string()))?;
    let catalog = Arc::new(catalog(&db).await?);
    db.on_teardown(catalog.teardown_hook());
    catalog.reload().await?;
    configure_formula(&catalog, "users", "department === user.department").await?;
    let table = catalog.require("users")?;
    enable_rls(&catalog, &table).await?;

    let select = Statement::Select(Box::new(
        Select::from(Source::table("users")).columns(vec![Projection::all()]),
    ));
    let count = |id: &str, department: &str| {
        let caller = Principal::recorded(
            Role::of(80),
            Some(serde_json::json!({ "id": id, "department": department })),
        );
        let catalog = Arc::clone(&catalog);
        let select = select.clone();
        async move {
            run_in_context(
                &catalog,
                sc_catalog::Unchecked::vouched(&caller, "test"),
                &select,
            )
            .await
            .map(|rows| rows.len())
        }
    };
    // The admin's formula grants alice her department; the self-read adds
    // nothing she did not have.
    assert_eq!(
        count("00000000-0000-4000-8000-00000000000a", "ops").await?,
        2
    );
    // Carol's session names a department nobody's row has: the formula grants
    // her nothing, and she still reads herself.
    assert_eq!(
        count("00000000-0000-4000-8000-00000000000c", "marketing").await?,
        1
    );
    // Nobody reads nothing.
    let anon = Principal::anonymous();
    let rows = run_in_context(
        &catalog,
        sc_catalog::Unchecked::vouched(&anon, "test"),
        &select,
    )
    .await?;
    assert!(rows.is_empty());

    // The clause is the select's alone: it folds away in the write policies.
    let select_qual = policy_qual(&db, "users", "sc_owner_select").await;
    let delete_qual = policy_qual(&db, "users", "sc_owner_delete").await;
    assert!(select_qual.contains("'id'"), "{select_qual}");
    assert!(!delete_qual.contains("'id'"), "{delete_qual}");
    Ok(())
}

/// TODO-type-hardening H7.5: a presented value reaches the policy as its
/// `sc.request.<key>` GUC, and `set_caller_context` sets every key a formula
/// reads every time — so on one shared transaction the second caller, who
/// presented nothing, does not reach the row through the first one's token.
/// And a stored formula that uses `_request` outside `column === _request.key`
/// fails closed on load.
#[tokio::test]
async fn a_presented_value_reaches_the_policy_and_does_not_carry_over() -> Result<()> {
    let db = TestDb::new().await?;
    db.client()
        .await?
        .batch_execute(
            "CREATE TABLE shares (id bigint primary key, token text UNIQUE, owner text); \
             INSERT INTO shares VALUES (1, 'secret-1', 'a'), (2, 'secret-2', 'b'); \
             CREATE TABLE notes (id bigint primary key, owner text)",
        )
        .await
        .map_err(|e| sc_error::Error::database(e.to_string()))?;
    let catalog = catalog(&db).await?;
    catalog.reload().await?;
    configure_formula(&catalog, "shares", "_read && token === _request.token").await?;
    catalog.reload().await?;
    let table = catalog.require("shares")?;
    assert!(table.ownership.is_some(), "{:?}", table.ownership_error);
    enable_rls(&catalog, &table).await?;

    let select = Statement::Select(Box::new(
        Select::from(Source::table("shares")).columns(vec![Projection::all()]),
    ));
    let presenting = Principal::anonymous().from_origin(sc_catalog::Origin {
        request: sc_expr::RequestValues::new([("token", "secret-1")])?,
        ..sc_catalog::Origin::default()
    });
    let rows = run_in_context(
        &catalog,
        sc_catalog::Unchecked::vouched(&presenting, "test"),
        &select,
    )
    .await?;
    assert_eq!(rows.len(), 1, "the token's row, and only it");

    let tx = sc_catalog::SharedTx::begin_primary(&catalog)?;
    let first = tx
        .run(sc_catalog::Unchecked::vouched(&presenting, "test"), &select)
        .await?;
    let anonymous = Principal::anonymous();
    let second = tx
        .run(sc_catalog::Unchecked::vouched(&anonymous, "test"), &select)
        .await?;
    tx.commit().await?;
    assert_eq!(first.len(), 1);
    assert!(
        second.is_empty(),
        "the first caller's token did not carry over"
    );

    // A rule on a column that is not unique could reach many rows: refused
    // on load, so the table grants nothing.
    configure_formula(&catalog, "notes", "_read && owner === _request.owner").await?;
    catalog.reload().await?;
    let table = catalog.require("notes")?;
    assert!(table.ownership.is_none());
    let error = table.ownership_error.unwrap_or_default();
    assert!(error.contains("not unique"), "{error}");
    Ok(())
}
