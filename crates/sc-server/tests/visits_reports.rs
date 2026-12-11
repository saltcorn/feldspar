//! The visits dashboards (TODO-web-analytics WA6): over a fixture of two applications and two ad
//! platforms, on Postgres and on SQLite.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use sc_analytics::Workspace;
use sc_analytics::crossfilter::Condition;
use sc_analytics::panel::{Panel, RenderedPanel, render_panel_in};
use sc_analytics::visits::{CONVERSIONS, EXPERIMENTS, TRAFFIC, ensure_visits, site_filter};
use sc_catalog::Catalog;
use sc_dataset::Caller;
use serde_json::{Value, json};

use crate::visits_module::{Backend, Server, setup};

/// Two applications; a Google visit that buys in the other application, a Meta visit that buys
/// where it landed and is refunded, a newsletter visit that bounces, and an anonymous sale.
const FIXTURE: &str = r#"
const day = "2026-11-30";
const at = (m) => `2026-11-30T10:${String(m).padStart(2, "0")}:00Z`;
let n = 0;
const google = { platform: "google", source: "google", medium: "cpc", campaign: "spring", campaign_id: "111", adgroup_id: "222", ad_id: "333" };
const meta = { platform: "meta", source: "facebook", medium: "paid", campaign: "autumn", campaign_id: "900", adgroup_id: "901", ad_id: "902" };
const view = (site, session, minute, more) => db.vc_pageviews.insert({
  page_id: "p" + ++n, site, path: "/" + minute, session, identity: session, entry: false,
  country: "GB", device: "desktop", browser: "Firefox", regime: "none", engaged_ms: 20000, day, created_at: at(minute), ...more });
await view("blog", "s1", 1, { entry: true, visitor: "v1", ...google });
await view("shop", "s1", 3, { visitor: "v1" });
await view("shop", "s2", 5, { entry: true, visitor: "v2", country: "US", regime: "opt_out", ...meta });
await view("shop", "s2", 6, { visitor: "v2", country: "US", regime: "opt_out" });
await view("blog", "s3", 7, { entry: true, engaged_ms: 1000, source: "newsletter", medium: "email" });
await db.vc_pageviews.insert({ page_id: "now", site: "shop", path: "/now", session: "s4", identity: "s4",
  entry: true, day: new Date().toISOString().slice(0, 10), created_at: new Date().toISOString() });
await db.vc_events.insert({ name: "cta", site: "shop", session: "s1", day, created_at: at(4) });
const pre = (p, o) => Object.fromEntries(Object.entries(o).map(([k, v]) => [p + k, v]));
const sale = (fields) => db.vc_conversions.insert({ site: "shop", name: "purchase", via: "trigger", day, regime: "none", ...fields });
const won = await sale({ order_ref: "1", value: 50, currency: "GBP", visitor: "v1", session: "s1", landing_site: "blog",
  attribution: "ad_click", created_at: at(8), ...pre("last_", google), ...pre("first_", meta) });
await sale({ order_ref: "2", value: 20, currency: "USD", visitor: "v2", session: "s2", landing_site: "shop", retracted_at: at(12),
  attribution: "ad_click", created_at: at(9), ...pre("last_", meta), ...pre("first_", meta) });
await sale({ order_ref: "3", value: 30, restated_value: 25, currency: "USD", session: "s3", attribution: "no_consent", regime: "opt_in", created_at: at(10) });
await sale({ order_ref: "4", value: 7, currency: "USD", attribution: "no_visitor", created_at: at(11) });
// A funnel event is not a conversion.
await db.vc_conversions.insert({ site: "shop", name: "PageView", kind: "pageview", value: 999, currency: "USD", session: "s2", day, created_at: at(5) });
const destination = await db.vc_destinations.insert({ name: "Our Meta", platform: "meta", enabled: true });
const delivery = (fields) => db.vc_deliveries.insert({ conversion: won.id, destination: destination.id, attempts: 1, day, created_at: at(8), ...fields });
await delivery({ kind: "conversion", status: "sent", with_click: 1, with_email: 0 });
await delivery({ kind: "retraction", status: "failed" });
await db.vc_consents.insert({ regime: "opt_in", method: "banner", analytics: true, advertising: false, day, created_at: at(1) });
await db.vc_consents.insert({ regime: "opt_in", method: "banner", analytics: true, advertising: true, day, created_at: at(2) });
"#;

/// A dashboard's tile, drawn over `conditions`.
async fn draw(catalog: &Catalog, of: &Workspace, id: &str, conditions: &Value) -> RenderedPanel {
    let tile = of.state["tiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == id)
        .unwrap_or_else(|| panic!("no tile {id}"));
    let panel = Panel::from_json(&tile["panel"]).unwrap();
    let conditions = Condition::read_list(conditions).unwrap();
    render_panel_in(catalog, &Caller::system("test"), &panel, &conditions)
        .await
        .unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// The same, as text.
async fn drawn(catalog: &Catalog, of: &Workspace, id: &str, conditions: &Value) -> String {
    let rendered = draw(catalog, of, id, conditions).await;
    serde_json::to_string(&rendered).unwrap()
}

/// A condition on the application, as the Analytics UI sends one: with the columns the dashboard
/// links to it.
async fn only(catalog: &Catalog, of: &Workspace, site: &str) -> Value {
    let mut conditions = site_filter(catalog, of, site).await.unwrap();
    let dataset = conditions[0]["dataset"].clone();
    let group = of.state["links"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| {
            g.as_array()
                .unwrap()
                .iter()
                .any(|l| l["dataset"] == dataset && l["column"] == "site")
        })
        .unwrap();
    conditions[0]["also"] = group.clone();
    conditions
}

#[allow(clippy::too_many_lines)]
async fn reports(backend: Backend, tag: &str) {
    let server: Server = setup(backend, tag, &[("shop", &["v"]), ("blog", &["v"])])
        .await
        .unwrap();
    let catalog = &server.catalog;
    server.code(FIXTURE).await;

    let made = ensure_visits(catalog, Some(uuid::Uuid::new_v4()))
        .await
        .unwrap()
        .expect("the module is installed");
    let again = ensure_visits(catalog, None).await.unwrap().unwrap();
    assert_eq!(made.traffic.id, again.traffic.id, "made once");
    assert_eq!(made.conversions.id, again.conversions.id);
    let names: Vec<String> = sc_analytics::list_workspaces(catalog)
        .await
        .unwrap()
        .into_iter()
        .map(|w| w.name)
        .collect();
    for name in [TRAFFIC, CONVERSIONS] {
        assert_eq!(names.iter().filter(|n| *n == name).count(), 1, "{names:?}");
    }
    assert!(!names.iter().any(|n| n == EXPERIMENTS), "no Astro module");

    // Every tile draws.
    let none = json!([]);
    for dashboard in [&made.traffic, &made.conversions] {
        for tile in dashboard.state["tiles"].as_array().unwrap() {
            let id = tile["id"].as_str().unwrap();
            let rendered = draw(catalog, dashboard, id, &none).await;
            let text = serde_json::to_string(&rendered).unwrap();
            assert!(!text.contains("\"error\""), "{id}: {text}");
        }
    }

    // Traffic, over both applications.
    let body = |rows: Value| format!("\"rows\":{rows}");
    for (id, expected) in [
        ("live", "\"value\":1.0".to_owned()),
        ("visitors", "\"value\":4.0".to_owned()),
        ("views", "\"value\":6.0".to_owned()),
        ("sessions", "\"value\":4.0".to_owned()),
        ("bounce", "\"value\":0.5".to_owned()),
        ("engaged", "\"value\":27.0".to_owned()),
        (
            "sites",
            body(json!([
                ["blog", 2, 2, 0.5, 20.5],
                ["shop", 2, 2, 0.5, 40.0]
            ])),
        ),
        (
            "campaigns",
            "[\"google\",\"google\",\"cpc\",\"spring\",1,1,0.0,40.0]".to_owned(),
        ),
        ("events", body(json!([["shop", "cta", 1, 1]]))),
    ] {
        let text = drawn(catalog, &made.traffic, id, &none).await;
        assert!(text.contains(&expected), "{id}: {text}");
    }

    // Conversions: the funnel event left out, the refund not counted, the currencies apart.
    for (id, expected) in [
        ("count", "\"value\":3.0".to_owned()),
        ("rate", "\"value\":0.5".to_owned()),
        ("no_consent", "\"value\":0.25".to_owned()),
        (
            "by_name",
            body(json!([
                ["shop", "purchase", "GBP", 1, 1.0, 50.0],
                ["shop", "purchase", "USD", 3, 2.0, 32.0]
            ])),
        ),
        // By last click Google, by first source Meta.
        (
            "last_campaign",
            "[\"google\",\"spring\",\"111\",\"GBP\",1,1.0,50.0]".to_owned(),
        ),
        (
            "first_campaign",
            "[\"meta\",\"autumn\",\"900\",\"GBP\",1,1.0,50.0]".to_owned(),
        ),
        (
            "last_ad",
            "[\"google\",\"111\",\"222\",\"333\",\"GBP\",1,1.0,50.0]".to_owned(),
        ),
        ("journeys", "[\"blog\",\"shop\",1,1.0]".to_owned()),
        (
            "funnel",
            body(json!([
                ["step_1_landed", 4.0],
                ["step_2_engaged", 2.0],
                ["step_3_converted", 2.0]
            ])),
        ),
        (
            "deliveries",
            "[\"Our Meta\",\"retraction\",\"failed\",1,1]".to_owned(),
        ),
        (
            "coverage",
            body(json!([["Our Meta", 2, 1.0, null, null, 0.0, null]])),
        ),
        ("attribution", "[\"opt_in\",\"no_consent\",1,1]".to_owned()),
        (
            "choices",
            body(json!([["opt_in", "banner", 2, 2, 1.0, 0.5]])),
        ),
    ] {
        let text = drawn(catalog, &made.conversions, id, &none).await;
        assert!(text.contains(&expected), "{id}: {text}");
    }

    // Filtered to one application, across the datasets the dashboard links.
    let blog = only(catalog, &made.traffic, "blog").await;
    for (id, expected) in [
        ("views", "\"value\":2.0"),
        ("sessions", "\"value\":2.0"),
        ("events", "\"rows\":[]"),
    ] {
        let text = drawn(catalog, &made.traffic, id, &blog).await;
        assert!(text.contains(expected), "{id}: {text}");
    }
    let blog = only(catalog, &made.conversions, "blog").await;
    let text = drawn(catalog, &made.conversions, "rate", &blog).await;
    assert!(text.contains("\"value\":1.0"), "{text}");
    let text = drawn(catalog, &made.conversions, "choices", &blog).await;
    assert!(
        text.contains("\"skipped\""),
        "a consent choice has no application: {text}"
    );

    // The A/B tests, once the Astro module's table is there.
    {
        use sc_api::schema_edit::{self, ApplyOptions, FieldSpec, Operation, TableSettings};
        let field = |name: &str, type_name: &str| FieldSpec {
            name: name.into(),
            type_name: type_name.into(),
            ..FieldSpec::default()
        };
        let mut fields = vec![FieldSpec {
            primary_key: true,
            ..field("id", "int")
        }];
        for name in ["site", "experiment", "variant", "visitor", "path"] {
            fields.push(field(name, "text"));
        }
        fields.push(field("converted", "int"));
        fields.push(field("created_at", "timestamp"));
        schema_edit::apply(
            catalog,
            &[Operation::CreateTable {
                name: "astro_exposures".into(),
                database: String::new(),
                settings: TableSettings::default(),
                fields,
            }],
            &ApplyOptions::default(),
        )
        .await
        .unwrap();
    }
    server.code(EXPOSURES).await;
    let made = ensure_visits(catalog, None).await.unwrap().unwrap();
    let experiments = made.experiments.expect("the Astro module's table");
    for (id, expected) in [
        (
            "variants",
            body(json!([["hero", "a", 1, 1, 1.0], ["hero", "b", 2, 2, 0.0]])),
        ),
        ("revenue", body(json!([["hero", "a", "GBP", 1, 1, 50.0]]))),
        (
            "ads",
            body(json!([[
                "hero", "a", "google", "111", "333", "GBP", 1, 1, 50.0
            ]])),
        ),
        (
            "campaigns",
            body(json!([[
                "hero", "a", "google", "spring", "GBP", 1, 1, 50.0
            ]])),
        ),
    ] {
        let text = drawn(catalog, &experiments, id, &none).await;
        assert!(text.contains(&expected), "{id}: {text}");
    }
}

/// An application's page asks for its links (WA6.5): the dashboards, made once, each with the
/// condition that filters it to the application.
async fn links(backend: Backend, tag: &str) {
    let server = setup(backend, tag, &[("shop", &["v"])]).await.unwrap();
    let apps = server.admin("GET", "/api/applications", None).await.json();
    let id = apps[0]["id"].as_str().expect("the application").to_owned();
    let path = format!("/api/applications/{id}/visits-dashboards");
    let first = server.admin("POST", &path, Some(json!({}))).await;
    assert_eq!(first.status, axum::http::StatusCode::OK, "{}", first.text);
    let first = first.json();
    let kinds: Vec<&str> = first["dashboards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["traffic", "conversions"]);
    assert_eq!(
        first["dashboards"][0]["filter"][0]["values"],
        json!(["shop"])
    );
    let again = server.admin("POST", &path, Some(json!({}))).await.json();
    assert_eq!(first, again, "made once");
}

#[tokio::test]
async fn links_on_postgres() {
    if crate::payments_module::have_npm() {
        links(Backend::Postgres, "links-pg").await;
    }
}

#[tokio::test]
async fn links_on_sqlite() {
    if crate::payments_module::have_npm() {
        links(Backend::Sqlite, "links-sqlite").await;
    }
}

/// v1 saw `a` before buying; v2's sale was refunded; v3 saw `b` and did nothing.
const EXPOSURES: &str = r#"
const add = (variant, visitor) => db.astro_exposures.insert({ site: "blog", experiment: "hero",
  variant, visitor, converted: 0, created_at: "2026-11-30T10:00:00Z" });
await add("a", "v1");
await add("b", "v2");
await add("b", "v3");
"#;

#[tokio::test]
async fn reports_on_postgres() {
    if !crate::payments_module::have_npm() {
        return;
    }
    reports(Backend::Postgres, "reports-pg").await;
}

#[tokio::test]
async fn reports_on_sqlite() {
    if !crate::payments_module::have_npm() {
        return;
    }
    reports(Backend::Sqlite, "reports-sqlite").await;
}
