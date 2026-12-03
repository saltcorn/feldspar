//! `plugins/visits` — the bundled Visits & conversions module (TODO-web-analytics WA2.1–WA3.4) —
//! installed from the directory it ships in and loaded on a worker, and its tables created on
//! Postgres and on SQLite.
//!
//! The regions, regimes and click ids are `plugins/visits/test/` (Node). What only this side can
//! check: that the package loads in the sandbox with no issue, that what it declares is tables
//! the server accepts on both databases, and that a rule its settings cannot read reaches the card.

#![cfg(feature = "deno-host")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use crate::common;

use std::sync::Arc;

use common::{have_npm, temp_root};
use sc_catalog::{
    Catalog, ConstraintKind, DataFieldKind, ModuleTables, bootstrap_field_meta,
    bootstrap_table_meta,
};
use sc_db::DatabaseDriver;
use sc_module::tables::{parse_declarations, sync};
use sc_module::{
    BundledModules, Installer, ModuleHost, ModuleManifest, ModulePermissions, ModuleSource,
    TableDecl,
};
use sc_types::Role;
use serde_json::{Value as Json, json};

const TABLES: [&str; 10] = [
    "vc_visitors",
    "vc_clicks",
    "vc_pageviews",
    "vc_events",
    "vc_consents",
    "vc_salts",
    "vc_conversions",
    "vc_destinations",
    "vc_mappings",
    "vc_deliveries",
];

/// The bundled module, installed into a throwaway root and loaded with `configuration`.
async fn load(tag: &str, configuration: Json) -> ModuleManifest {
    let catalog = BundledModules::discover(None);
    let entry = catalog.get("visits").expect("the visits module ships");
    assert_eq!(entry.name, "@feldspar/visits");
    assert_eq!(entry.tables, TABLES);
    let root = temp_root(tag);
    let installer = Installer::new(&root);
    let package = installer
        .install(ModuleSource::Local, &entry.directory.display().to_string())
        .await
        .unwrap_or_else(|e| panic!("installing plugins/visits: {e}"));
    assert_eq!(package.name, entry.name);
    let host = Arc::new(ModuleHost::new(&root));
    let manifest = host
        .load(
            &package.name,
            &installer.package_dir(&package.name),
            &configuration,
            &ModulePermissions::closed(),
        )
        .await
        .expect("the bundled visits module loads");
    host.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
    manifest
}

fn declarations(manifest: &ModuleManifest) -> Vec<TableDecl> {
    let (decls, issues) = parse_declarations(&manifest.tables);
    assert!(issues.is_empty(), "{issues:?}");
    decls
}

/// What a created catalog must hold, on either database.
async fn check_tables(catalog: &Catalog, decls: &[TableDecl]) {
    sc_auth::bootstrap(catalog).await.unwrap();
    sc_auth::bootstrap_roles(catalog).await.unwrap();
    bootstrap_table_meta(catalog).await.unwrap();
    bootstrap_field_meta(catalog).await.unwrap();

    let first = sync(catalog, "@feldspar/visits", decls, &ModuleTables::new()).await;
    assert!(first.issues.is_empty(), "{:?}", first.issues);
    assert_eq!(first.tables_created, TABLES);
    let again = sync(catalog, "@feldspar/visits", decls, &ModuleTables::new()).await;
    assert!(again.issues.is_empty(), "{:?}", again.issues);
    assert!(
        again.tables_created.is_empty()
            && again.fields_added.is_empty()
            && again.constraints_added.is_empty(),
        "a second load changes nothing: {again:?}"
    );

    for name in TABLES {
        let table = catalog.require(name).unwrap();
        // Admins only, both ways.
        assert_eq!(table.access.min_role_read, Role::ADMIN, "{name}");
        assert_eq!(table.access.min_role_write, Role::ADMIN, "{name}");
    }
    let visitors = catalog.require("vc_visitors").unwrap();
    assert!(visitors.is_unique("visitor"));
    assert!(matches!(
        &visitors.field("user_id").unwrap().kind,
        DataFieldKind::Key { target_table, .. } if target_table == "users"
    ));
    assert!(
        catalog
            .require("vc_pageviews")
            .unwrap()
            .is_unique("page_id")
    );
    let salts = catalog.require("vc_salts").unwrap();
    assert!(salts.is_unique("day"));
    assert!(salts.field("salt").unwrap().is_secret());
    let clicks = catalog.require("vc_clicks").unwrap();
    assert!(clicks.constraints.iter().any(|c| matches!(
        &c.kind,
        ConstraintKind::Unique { fields } if fields == &["visitor", "kind", "click_id"]
    )));
    let indexed = |table: &str, fields: &[&str]| {
        catalog
            .require(table)
            .unwrap()
            .constraints
            .iter()
            .any(|c| matches!(&c.kind, ConstraintKind::Index { fields: f, .. } if f == fields))
    };
    assert!(indexed("vc_pageviews", &["site", "created_at"]));
    assert!(indexed("vc_pageviews", &["identity", "created_at"]));
    assert!(indexed("vc_events", &["name", "created_at"]));

    // The conversions (WA3.1): one per name and order; a delivery per conversion and
    // destination, referring to both; a destination's credentials kept secret.
    let unique = |table: &str, fields: &[&str]| {
        catalog
            .require(table)
            .unwrap()
            .constraints
            .iter()
            .any(|c| matches!(&c.kind, ConstraintKind::Unique { fields: f } if f == fields))
    };
    assert!(unique("vc_conversions", &["name", "order_ref"]));
    assert!(unique(
        "vc_deliveries",
        &["conversion", "destination", "kind"]
    ));
    assert!(unique("vc_mappings", &["event", "destination"]));
    let refers = |table: &str, field: &str, target: &str| {
        matches!(
            &catalog.require(table).unwrap().field(field).unwrap().kind,
            DataFieldKind::Key { target_table, .. } if target_table == target
        )
    };
    assert!(refers("vc_deliveries", "conversion", "vc_conversions"));
    assert!(refers("vc_deliveries", "destination", "vc_destinations"));
    assert!(refers("vc_mappings", "destination", "vc_destinations"));
    assert!(refers("vc_conversions", "user_id", "users"));
    assert!(
        catalog
            .require("vc_destinations")
            .unwrap()
            .field("credentials")
            .unwrap()
            .is_secret()
    );
    assert!(indexed("vc_deliveries", &["status", "next_attempt"]));
}

#[tokio::test]
async fn the_visits_module_loads_and_its_tables_are_created_on_both_databases() {
    skip_without!(have_npm(), "npm is not on the PATH");
    let manifest = load("visits", json!({})).await;
    assert!(manifest.issues.is_empty(), "{:?}", manifest.issues);
    let decls = declarations(&manifest);
    assert_eq!(
        decls.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(),
        TABLES
    );
    // The settings: regions (WA2.3), consent (WA2.4), collection (WA2.5, WA2.6, WA2.11),
    // retention (WA2.9), the banner (WA2.10) and conversions (WA3).
    let fields: Vec<&str> = manifest
        .config_fields
        .iter()
        .filter_map(|f| f["name"].as_str())
        .collect();
    assert_eq!(
        fields,
        [
            "regions",
            "unknown_region",
            "before_consent",
            "consent_days",
            "dnt_opt_in",
            "dnt_opt_out",
            "dnt_none",
            "session_minutes",
            "fingerprinting",
            "keep_params",
            "exclude_paths",
            "exclude_ips",
            "track_outbound",
            "track_downloads",
            "download_extensions",
            "retention_days",
            "click_days",
            "banner_position",
            "banner_background",
            "banner_text",
            "banner_accent",
            "banner_texts",
            "visitor_field",
            "default_currency",
            "calling_code",
            "browser_conversions",
        ]
    );
    // The actions (WA3.2, WA3.3, WA3.5), typed for a caller.
    assert_eq!(
        manifest
            .actions
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>(),
        ["record_conversion", "link_visitor", "retract_conversion"]
    );
    let record = &manifest.actions[0];
    assert!(record.payload.is_some() && record.returns.is_some());
    assert!(
        record
            .config_fields
            .iter()
            .any(|f| f["name"] == "name" && f["required"] == true)
    );
    // A payment's amount is in cents (WA3.6).
    assert!(
        record
            .config_fields
            .iter()
            .any(|f| f["name"] == "minor_units")
    );
    let retract = &manifest.actions[2];
    assert!(retract.payload.is_some() && retract.returns.is_some());
    assert!(
        retract
            .config_fields
            .iter()
            .any(|f| f["name"] == "order_ref" && f["default"] == "id")
    );
    // The page scripts (WA2.8, WA2.10): `v`, which asks the card to warn without a shared
    // visitor cookie or a location source, and the banner; each parses and is well under the cap.
    let (scripts, issues) =
        sc_module::read_page_scripts("@feldspar/visits", &manifest.page_scripts);
    assert!(issues.is_empty(), "{issues:?}");
    assert_eq!(
        scripts.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["v", "consent"]
    );
    assert_eq!(
        scripts[0].needs,
        ["shared_visitor_cookie", "visitor_location"]
    );
    assert!(scripts[1].needs.is_empty());
    for script in &scripts {
        assert!(
            script.source.len() < 8 * 1024,
            "{}: {}",
            script.name,
            script.source.len()
        );
        assert!(
            script.cookies.is_empty(),
            "the tag carries no cookie: pages stay cacheable"
        );
    }
    // The services: retention (WA2.9) and delivery (WA3.5).
    assert_eq!(
        manifest
            .services
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["retention", "delivery"]
    );
    // The destinations page (WA4.5).
    let [page] = manifest.routes.as_slice() else {
        panic!("one route: {:?}", manifest.routes);
    };
    assert_eq!(
        (page.method.as_str(), page.url.as_str()),
        ("GET", "/destinations")
    );
    // The beacons' webhook (WA2.5): told the visitor, and its own consent cookie, which its
    // `vc_` prefix lets it have.
    let [hook] = manifest.webhooks.as_slice() else {
        panic!("one webhook: {:?}", manifest.webhooks);
    };
    assert_eq!(hook.name, "e");
    assert!(hook.visitor);
    assert_eq!(hook.cookies, ["vc_consent"]);

    // Postgres.
    let db = sc_test_harness::TestDb::new().await.unwrap();
    let driver = Arc::new(sc_db_postgres::PgDriver::from_pool(db.pool().clone()));
    let catalog = Arc::new(
        Catalog::init(driver as Arc<dyn DatabaseDriver>)
            .await
            .unwrap(),
    );
    db.on_teardown(catalog.teardown_hook());
    check_tables(&catalog, &decls).await;

    // SQLite.
    let dir = temp_root("visits-sqlite");
    std::fs::create_dir_all(&dir).unwrap();
    let driver = Arc::new(sc_db_sqlite::SqliteDriver::open(dir.join("visits.db")).unwrap());
    let catalog = Arc::new(
        Catalog::init(driver as Arc<dyn DatabaseDriver>)
            .await
            .unwrap(),
    );
    let teardown = sc_test_harness::Teardown::new();
    teardown.add(catalog.teardown_hook());
    check_tables(&catalog, &decls).await;
    drop(teardown);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_regions_rule_the_module_cannot_read_is_an_issue_on_its_card() {
    skip_without!(have_npm(), "npm is not on the PATH");
    let manifest = load(
        "visits-bad-rules",
        json!({ "regions": "@eea = opt_in\nUS-CA = sometimes" }),
    )
    .await;
    assert_eq!(manifest.issues.len(), 1, "{:?}", manifest.issues);
    assert!(
        manifest.issues[0].contains(
            "the Regions and regimes setting: line 2 (\"US-CA = sometimes\") names the regime \
             \"sometimes\""
        ),
        "{:?}",
        manifest.issues
    );
}
