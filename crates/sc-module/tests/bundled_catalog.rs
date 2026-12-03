//! The **real** bundled catalog: `plugins/`, as this repository has it.
//!
//! `bundled.rs`'s unit tests read manifests written by the test, which proves
//! the parser and nothing about what is shipped. This file reads the directory
//! the release tarball copies, so the things that actually go wrong are caught
//! here: a manifest that will not parse, a `name` that has drifted from the
//! package's own, a language whose package is not the shape that language
//! installs, a permission entry that is not a permission.
//!
//! It needs no npm, no pip and no network — everything asserted is a file in
//! this repository — so it runs in every `cargo test`, which is the point of
//! writing it rather than leaving the catalog to the two `#[ignore]`d install
//! tests that reach a registry.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixture: starts the programs a test drives (the server binary, git, npm, a browser) directly"
)]
use std::path::Path;

use sc_module::{BUNDLED_IN_CHECKOUT, BundledModules, ModuleLanguage};

/// The catalog as it ships: read from the checkout, with nothing else on the
/// path that could be standing in for it.
fn catalog() -> BundledModules {
    let catalog = BundledModules::discover(None);
    assert!(
        catalog.root().is_some(),
        "the checkout's bundled catalog was not found at {BUNDLED_IN_CHECKOUT}"
    );
    catalog
}

#[test]
fn every_bundled_manifest_reads() {
    let catalog = catalog();
    assert!(
        catalog.issues().is_empty(),
        "the bundled catalog has unreadable entries: {:?}",
        catalog.issues()
    );
    assert!(
        !catalog.modules().is_empty(),
        "the bundled catalog is empty; plugins/ should hold at least the RSS module"
    );
    // Every entry says what it is for and what it gives, because a card with a
    // heading and nothing under it is a card nobody can decide from.
    for module in catalog.modules() {
        assert!(!module.title.is_empty(), "{}", module.id);
        assert!(!module.description.is_empty(), "{}", module.id);
        assert!(
            !module.supplies.is_empty(),
            "{} declares nothing it supplies",
            module.id
        );
    }
}

/// TODO-imap M4.6: a module that creates tables lists them, and its card's
/// `supplies` names each one — the reader refuses a manifest that does not, so
/// here it is enough that every entry read, and that each listed table is a
/// whole word of some `supplies` line.
#[test]
fn a_manifests_tables_are_listed_in_what_it_supplies() {
    let catalog = catalog();
    assert!(catalog.issues().is_empty(), "{:?}", catalog.issues());
    for module in catalog.modules() {
        for table in &module.tables {
            assert!(
                module.supplies.iter().any(|line| line
                    .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .any(|w| w == table)),
                "{}: the table `{table}` is not named in `supplies`",
                module.id
            );
        }
    }
}

#[test]
fn a_manifests_name_is_the_package_s_own() {
    // The one that silently breaks everything: the row, the loaded set and the
    // "already installed" check all key on the package's own name, so a
    // manifest naming something else produces a module the tab offers to
    // install over and over.
    for module in catalog().modules() {
        let declared = match module.language {
            ModuleLanguage::JavaScript => package_json_name(&module.directory),
            ModuleLanguage::Python => pyproject_name(&module.directory),
        };
        assert_eq!(
            declared, module.name,
            "{}: feldspar-module.json says `{}`, the package says `{declared}`",
            module.id, module.name
        );
    }
}

/// An unsafe module says so twice: in its manifest, which is what the catalog
/// refuses an install by before anything is downloaded, and in its package,
/// which is what the load refuses it by. The two must agree, or a module the
/// card calls safe would be refused at load, or one it calls unsafe would load
/// without the switch.
#[test]
fn a_manifest_and_its_package_agree_on_whether_it_is_unsafe() {
    for module in catalog().modules() {
        if module.language != ModuleLanguage::JavaScript {
            assert!(module.unsafe_reason.is_none(), "{}", module.id);
            continue;
        }
        assert_eq!(
            module.unsafe_reason,
            sc_module::declared_unsafe(&module.directory),
            "{}: feldspar-module.json and package.json disagree about `unsafe`",
            module.id
        );
    }
    let bash = catalog();
    let bash = bash.get("bash").expect("the bash module ships");
    assert_eq!(bash.name, "@feldspar/bash");
    assert!(bash.unsafe_reason.is_some(), "the bash module is unsafe");
    assert!(
        bash.permissions.is_closed(),
        "and it asks for no worker permission"
    );
    assert!(
        bash.description.contains(sc_module::ALLOW_UNSAFE_MODULES),
        "its card names the switch"
    );
}

#[test]
fn a_bundled_module_is_a_package_its_manager_can_install() {
    for module in catalog().modules() {
        match module.language {
            // npm reads `main` (or an `index.js`) — a directory with neither is
            // installed happily and loads as nothing.
            ModuleLanguage::JavaScript => {
                assert!(
                    module.directory.join("package.json").is_file(),
                    "{}: no package.json",
                    module.id
                );
                let package: serde_json::Value = serde_json::from_str(
                    &std::fs::read_to_string(module.directory.join("package.json"))
                        .expect("package.json reads"),
                )
                .expect("package.json is JSON");
                let main = package["main"].as_str().unwrap_or("index.js");
                assert!(
                    module.directory.join(main).is_file(),
                    "{}: no {main}, which its package.json names as `main`",
                    module.id
                );
            }
            ModuleLanguage::Python => {
                assert!(
                    module.directory.join("pyproject.toml").is_file(),
                    "{}: no pyproject.toml",
                    module.id
                );
            }
        }
    }
}

#[test]
fn what_a_bundled_module_installs_is_what_its_package_depends_on() {
    // `installs` is what the tab promises will be downloaded, and the promise is
    // only worth making if it is the truth. Checked against the package's own
    // dependency declaration, so adding a dependency without saying so on the
    // card fails here.
    for module in catalog().modules() {
        let declared = match module.language {
            ModuleLanguage::JavaScript => package_json_dependencies(&module.directory),
            ModuleLanguage::Python => pyproject_dependencies(&module.directory),
        };
        for package in &module.installs {
            assert!(
                declared.iter().any(|d| d == package),
                "{}: the card promises `{package}` is installed, and the package depends on \
                 {declared:?}",
                module.id
            );
        }
        // And the other direction, which is the one that rots: a dependency
        // added later without a line on the card is a download nobody was told
        // about.
        for dependency in &declared {
            assert!(
                module.installs.contains(dependency),
                "{}: the package depends on `{dependency}` and the card does not say it is \
                 downloaded",
                module.id
            );
        }
    }
}

#[test]
fn the_rss_module_is_in_the_catalog_and_asks_for_the_network() {
    let catalog = catalog();
    let rss = catalog.get("rss").expect("the RSS module ships");
    assert_eq!(rss.name, "@feldspar/rss");
    assert_eq!(rss.language, ModuleLanguage::JavaScript);
    assert_eq!(rss.installs, ["rss-parser"]);
    // A feed's host is typed into the *table's* settings, so it cannot be on an
    // allow-list granted when the module is installed. This is the case the
    // wildcard exists for, and the card prints it as "may connect to any host"
    // beside the button that grants it.
    assert!(rss.permissions.any_host(), "{:?}", rss.permissions);
    assert_eq!(rss.permissions.sentences(), ["may connect to any host"]);
}

#[test]
fn the_python_half_of_the_catalog_ships_too() {
    // Both hosts, from one catalog and one Install button (§8): the tab does not
    // know which language it is installing until the manifest says.
    let catalog = catalog();
    let python: Vec<&str> = catalog
        .modules()
        .iter()
        .filter(|m| m.language == ModuleLanguage::Python)
        .map(|m| m.id.as_str())
        .collect();
    assert!(
        python.contains(&"markdown") && python.contains(&"sklearn"),
        "the Python bundled modules are {python:?}"
    );
    let markdown = catalog.get("markdown").expect("the Markdown module ships");
    assert_eq!(markdown.name, "feldspar-markdown");
    // Nothing to grant, and the manifest reader refuses a Python module that
    // asks (there is no sandbox to enforce it).
    assert!(markdown.permissions.is_closed());
}

#[test]
fn the_sklearn_module_ships_and_promises_the_download_it_makes() {
    // The third bundled module, and the one that proves a **model provider** is
    // an extension point: five scikit-learn estimators appear on the model form
    // beside the built-in regressions, and nothing above the seam knows they are
    // Python.
    let catalog = catalog();
    let sklearn = catalog
        .get("sklearn")
        .expect("the scikit-learn module ships");
    assert_eq!(sklearn.name, "feldspar-sklearn");
    assert_eq!(sklearn.language, ModuleLanguage::Python);
    // The whole point of a bundled module: the code is in the tarball and the
    // stack it wraps is not, so a server that never installs it downloads
    // neither scikit-learn nor numpy.
    assert!(sklearn.installs.contains(&"scikit-learn".to_owned()));
    assert!(sklearn.installs.contains(&"numpy".to_owned()));
    assert!(sklearn.permissions.is_closed());
    // Five cards' worth of "what you get", one per provider, so the Install
    // button is pressed by somebody who knows what appears afterwards.
    assert_eq!(sklearn.supplies.len(), 5, "{:?}", sklearn.supplies);
    assert!(
        sklearn
            .supplies
            .iter()
            .all(|line| line.contains("model provider")),
        "{:?}",
        sklearn.supplies
    );
}

/// Run `script` under node with `arg`, answering its stdout — or `None`, said
/// on stderr, when this machine has no `node`.
fn node(script: &str, arg: &Path, what: &str) -> Option<String> {
    let output = match std::process::Command::new("node")
        .args(["-e", script])
        .arg(arg)
        .output()
    {
        Ok(output) => output,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("{what}: skipped, there is no `node`");
            return None;
        }
        Err(e) => panic!("could not run node: {e}"),
    };
    assert!(
        output.status.success(),
        "{what}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// TODO ST1.5: the schema module ships, requests `create` and `edit` on the
/// `ut_` prefix and never `drop`, reaches nothing else, and exports the seven
/// actions its card lists — and its own tests pass.
#[test]
fn the_schema_module_ships_and_requests_create_and_edit_on_a_prefix() {
    let catalog = catalog();
    let schema = catalog.get("schema").expect("the schema module ships");
    assert_eq!(schema.name, "@feldspar/schema");
    assert_eq!(schema.language, ModuleLanguage::JavaScript);
    assert!(
        schema.unsafe_reason.is_none(),
        "it is bounded, so not unsafe"
    );
    assert!(schema.installs.is_empty());
    let grant = schema
        .permissions
        .schema
        .clone()
        .expect("it requests schema edits");
    assert!(grant.create && grant.edit && !grant.drop, "{grant:?}");
    assert_eq!(grant.prefix, "ut_");
    // Nothing a worker would be granted: the schema grant is the server's.
    assert!(schema.permissions.sandbox().is_closed());
    assert_eq!(
        schema.permissions.sentences(),
        ["may create and change tables whose names start with `ut_`; may not drop them"]
    );

    let script = "const m = require(process.argv[1]); \
                  console.log(JSON.stringify(Object.keys(m.actions({})).sort()))";
    let Some(out) = node(
        script,
        &schema.directory.join("index.js"),
        "the schema module",
    ) else {
        return;
    };
    let actions: Vec<String> = serde_json::from_str(&out).expect("JSON");
    assert_eq!(
        actions,
        [
            "add_field",
            "alter_field",
            "create_table",
            "drop_field",
            "drop_table",
            "rename_table",
            "schema_apply"
        ]
    );
    for action in &actions {
        assert!(
            schema
                .supplies
                .iter()
                .any(|line| line.contains(action.as_str())),
            "the card does not mention {action}"
        );
    }
    let output = std::process::Command::new("node")
        .args(["--test", "test/actions.test.js"])
        .current_dir(&schema.directory)
        .output()
        .expect("node ran above");
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// TODO-payments P2.1: the payments module ships, declares the three tables
/// its card lists, the two webhooks and its service, and may reach **exactly**
/// the hosts its adapters name — an allow-list, never `*` (design §9).
#[test]
fn the_payments_module_ships_and_may_reach_only_its_adapters_hosts() {
    let catalog = catalog();
    let payments = catalog.get("payments").expect("the payments module ships");
    assert_eq!(payments.name, "@feldspar/payments");
    assert_eq!(payments.language, ModuleLanguage::JavaScript);
    assert_eq!(
        payments.tables,
        ["pay_accounts", "pay_objects", "pay_events"]
    );
    assert_eq!(payments.webhooks, ["events", "fake"]);
    assert_eq!(payments.services, ["reconcile"]);
    assert!(
        !payments.permissions.any_host(),
        "{:?}",
        payments.permissions
    );

    let script = "const m = require(process.argv[1]); \
                  console.log(JSON.stringify({ tables: m.tables, \
                    webhooks: Object.keys(m.webhooks), \
                    hosts: require(require('path').join(require('path').dirname(process.argv[1]), \
                      'adapters/index.js')).hosts() }))";
    let Some(out) = node(
        script,
        &payments.directory.join("index.js"),
        "the payments module",
    ) else {
        return;
    };
    let declared: serde_json::Value = serde_json::from_str(&out).expect("JSON");
    let tables: Vec<serde_json::Value> = declared["tables"].as_array().unwrap().clone();
    let (decls, issues) = sc_module::tables::parse_declarations(&tables);
    assert!(issues.is_empty(), "{issues:?}");
    let names: Vec<String> = decls.iter().map(|d| d.name.clone()).collect();
    assert_eq!(names, payments.tables);
    assert_eq!(declared["webhooks"], serde_json::json!(payments.webhooks));
    let mut hosts: Vec<String> = serde_json::from_value(declared["hosts"].clone()).unwrap();
    hosts.sort();
    let mut net = payments.permissions.net.clone();
    net.sort();
    assert_eq!(
        net, hosts,
        "the module's net permission is the union of its adapters' hosts"
    );
}

/// TODO-web-analytics WA7.4: what the visits module's card promises is what its package
/// declares: the tables, webhook, services and page scripts, the actions its card names, and a
/// network permission for **exactly** the hosts its platforms' adapters call. Its documents are
/// where the card and the platforms' versions say they are.
#[test]
fn the_visits_module_ships_and_declares_what_its_card_lists() {
    let catalog = catalog();
    let visits = catalog.get("visits").expect("the visits module ships");
    assert_eq!(visits.name, "@feldspar/visits");
    assert_eq!(visits.language, ModuleLanguage::JavaScript);
    assert!(visits.unsafe_reason.is_none());
    assert!(visits.installs.is_empty(), "it depends on nothing");
    assert_eq!(visits.tables.len(), 10, "{:?}", visits.tables);
    assert!(visits.tables.iter().all(|t| t.starts_with("vc_")));
    let mut net = visits.permissions.net.clone();
    net.sort();
    assert_eq!(
        net,
        [
            "datamanager.googleapis.com",
            "graph.facebook.com",
            "oauth2.googleapis.com"
        ]
    );
    // Every host an adapter writes is one the manifest asks for, and the other way round.
    let adapters = ["meta.js", "google.js"].map(|f| read(&visits.directory.join(f)));
    for host in &net {
        assert!(
            adapters
                .iter()
                .any(|a| a.contains(&format!("https://{host}"))),
            "no adapter calls {host}"
        );
    }

    // The operations manual names the API version each adapter is pinned to.
    let operations = read(Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/OPERATIONS.md"
    )));
    for adapter in &adapters {
        let version = adapter
            .split("const API_VERSION = \"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .expect("the adapter pins its API version");
        assert!(
            operations.contains(&format!("`{version}`")),
            "docs/OPERATIONS.md does not name {version}"
        );
    }

    let script = "const m = require(process.argv[1]); const c = {}; \
                  console.log(JSON.stringify({ tables: m.tables, \
                    webhooks: Object.keys(m.webhooks), services: Object.keys(m.services), \
                    page_scripts: Object.keys(m.page_scripts(c)), \
                    actions: Object.keys(m.actions(c)) }))";
    let Some(out) = node(
        script,
        &visits.directory.join("index.js"),
        "the visits module",
    ) else {
        return;
    };
    let declared: serde_json::Value = serde_json::from_str(&out).expect("JSON");
    let tables: Vec<serde_json::Value> = declared["tables"].as_array().unwrap().clone();
    let (decls, issues) = sc_module::tables::parse_declarations(&tables);
    assert!(issues.is_empty(), "{issues:?}");
    let names: Vec<String> = decls.iter().map(|d| d.name.clone()).collect();
    assert_eq!(names, visits.tables);
    assert_eq!(declared["webhooks"], serde_json::json!(visits.webhooks));
    assert_eq!(declared["services"], serde_json::json!(visits.services));
    assert_eq!(
        declared["page_scripts"],
        serde_json::json!(visits.page_scripts)
    );
    let actions: Vec<String> = serde_json::from_value(declared["actions"].clone()).unwrap();
    assert_eq!(
        actions,
        ["record_conversion", "link_visitor", "retract_conversion"]
    );
    for action in &actions {
        assert!(
            visits.supplies.iter().any(|line| line.contains(action)),
            "the card does not name the action `{action}`"
        );
    }
}

/// The payments module's own tests (`plugins/payments/test`): the money, the
/// capabilities, the fake provider, the webhook processing, the checkout's
/// configuration, the Stripe adapter against recorded responses, refunds and
/// the sweep — run here so `cargo test` runs them, and skipped where there is
/// no `node`. (The live Stripe test skips itself without a key.)
#[test]
fn the_payments_modules_own_tests_pass() {
    own_tests_pass("payments");
}

/// The visits module's own Node tests (TODO-web-analytics WA2): regions, consent, sessions,
/// sources and the beacons' webhook over an in-memory db — run here so `cargo test` runs them.
#[test]
fn the_visits_modules_own_tests_pass() {
    own_tests_pass("visits");
}

/// TODO-web-analytics WA10.7: the marketing module declares what its card lists, and may reach no
/// host until an admin allows the properties'.
#[test]
fn the_marketing_module_ships_and_its_own_tests_pass() {
    let catalog = catalog();
    let marketing = catalog.get("marketing").expect("the marketing module ships");
    assert_eq!(marketing.name, "@feldspar/marketing");
    assert!(marketing.unsafe_reason.is_none());
    assert!(marketing.permissions.net.is_empty());
    let script = "const m = require(process.argv[1]); console.log(JSON.stringify({ \
                  tables: m.tables, services: Object.keys(m.services) }))";
    let index = marketing.directory.join("index.js");
    if let Some(out) = node(script, &index, "the marketing module") {
        let declared: serde_json::Value = serde_json::from_str(&out).expect("JSON");
        let tables: Vec<serde_json::Value> = declared["tables"].as_array().unwrap().clone();
        let (decls, issues) = sc_module::tables::parse_declarations(&tables);
        assert!(issues.is_empty(), "{issues:?}");
        let names: Vec<String> = decls.iter().map(|d| d.name.clone()).collect();
        assert_eq!(names, marketing.tables);
        assert_eq!(declared["services"], serde_json::json!(marketing.services));
    }
    own_tests_pass("marketing");
}

/// Run a bundled module's `test/*.test.mjs` with `node --test`, skipped where there is no `node`.
fn own_tests_pass(id: &str) {
    let dir = catalog().get(id).expect("ships").directory.clone();
    let tests: Vec<std::path::PathBuf> = std::fs::read_dir(dir.join("test"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.to_string_lossy().ends_with(".test.mjs"))
        .collect();
    assert!(!tests.is_empty());
    let output = match std::process::Command::new("node")
        .arg("--test")
        .args(&tests)
        .current_dir(&dir)
        .output()
    {
        Ok(output) => output,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("the {id} module's tests: skipped, there is no `node`");
            return;
        }
        Err(e) => panic!("could not run node: {e}"),
    };
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn the_mail_module_ships_and_declares_the_tables_its_card_lists() {
    // TODO-imap M7.1. The card promises four tables; the plugin object is what
    // the server creates them from, so it must declare exactly those, and in a
    // shape the table facility reads without an issue.
    let catalog = catalog();
    let imap = catalog.get("imap").expect("the mail module ships");
    assert_eq!(imap.name, "@feldspar/imap");
    assert_eq!(imap.language, ModuleLanguage::JavaScript);
    assert!(imap.permissions.any_host(), "{:?}", imap.permissions);
    for package in ["imapflow", "nodemailer", "@zone-eu/mailsplit"] {
        assert!(
            imap.installs.iter().any(|p| p == package),
            "{:?}",
            imap.installs
        );
    }
    assert_eq!(
        imap.tables,
        [
            "mail_accounts",
            "mail_folders",
            "mail_messages",
            "mail_attachments"
        ]
    );

    // `index.js` is JavaScript; node evaluates it (it requires nothing that
    // `npm install` would have to fetch first).
    let script = "console.log(JSON.stringify(require(process.argv[1]).tables))";
    let output = match std::process::Command::new("node")
        .args(["-e", script])
        .arg(imap.directory.join("index.js"))
        .output()
    {
        Ok(output) => output,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("the mail module's tables: skipped, there is no `node` to evaluate index.js");
            return;
        }
        Err(e) => panic!("could not run node: {e}"),
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let declared: Vec<serde_json::Value> =
        serde_json::from_slice(&output.stdout).expect("`tables` is JSON");
    let (decls, issues) = sc_module::tables::parse_declarations(&declared);
    assert!(issues.is_empty(), "{issues:?}");
    let names: Vec<&str> = decls.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, imap.tables);
}

#[test]
fn the_astro_module_declares_the_ab_tables_its_card_lists() {
    // TODO-astro W3.3: the exposures and conversions an A/B test records.
    let catalog = catalog();
    let astro = catalog.get("astro").expect("the Astro module ships");
    assert_eq!(astro.tables, ["astro_exposures", "astro_conversions"]);
    // TODO-web-analytics WA9.7: what deletes them by age, when asked to.
    assert_eq!(astro.services, ["retention"]);
    let script = "console.log(JSON.stringify(require(process.argv[1]).tables))";
    let output = match std::process::Command::new("node")
        .args(["-e", script])
        .arg(astro.directory.join("index.js"))
        .output()
    {
        Ok(output) => output,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!(
                "the Astro module's tables: skipped, there is no `node` to evaluate index.js"
            );
            return;
        }
        Err(e) => panic!("could not run node: {e}"),
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let declared: Vec<serde_json::Value> =
        serde_json::from_slice(&output.stdout).expect("`tables` is JSON");
    let (decls, issues) = sc_module::tables::parse_declarations(&declared);
    assert!(issues.is_empty(), "{issues:?}");
    let names: Vec<&str> = decls.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, astro.tables);
    // One exposure per visitor and experiment is what keeps an arm stable.
    assert_eq!(decls[0].unique, [["site", "experiment", "visitor"]]);
}

/// Every mail action declares what an application sends it and gets back, and
/// each declaration lowers — so `api.runMailSend()` and the rest are typed, and
/// no declaration is dropped as "not a type" when the module loads.
#[test]
fn the_mail_actions_declare_types_that_lower() {
    let imap = catalog()
        .get("imap")
        .expect("the mail module ships")
        .clone();
    let script = "const a = require(process.argv[1]).actions({}); \
                  console.log(JSON.stringify(Object.fromEntries(Object.entries(a) \
                  .map(([n, x]) => [n, { payload: x.payload, returns: x.returns }]))))";
    let output = match std::process::Command::new("node")
        .args(["-e", script])
        .arg(imap.directory.join("index.js"))
        .output()
    {
        Ok(output) => output,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("the mail actions' types: skipped, there is no `node` to evaluate index.js");
            return;
        }
        Err(e) => panic!("could not run node: {e}"),
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let actions: serde_json::Map<String, serde_json::Value> =
        serde_json::from_slice(&output.stdout).expect("the actions' types are JSON");
    assert_eq!(actions.len(), 12, "{actions:?}");
    for (name, types) in &actions {
        match sc_api::parse_returns(&types["payload"]) {
            Ok(sc_api::TypeSchema::Struct(_)) => {}
            other => panic!("{name}'s payload: {other:?}"),
        }
        if let Err(e) = sc_api::parse_returns(&types["returns"]) {
            panic!("{name}'s returns: {e}");
        }
    }
}

/// TODO-imap M10.1: the catalog the Modules tab shows is the one
/// `plugins/README.md` documents — each bundled module has its row there, with
/// its directory and its package's name, so a module added to `plugins/` is
/// not one the docs have never heard of.
#[test]
fn every_bundled_module_has_its_row_in_the_plugins_readme() {
    let catalog = catalog();
    let readme = read(
        &catalog
            .root()
            .expect("the catalog has a root")
            .join("README.md"),
    );
    for module in catalog.modules() {
        let row = format!("| `{}/` | `{}` |", module.id, module.name);
        assert!(
            readme.lines().any(|line| line.starts_with(&row)),
            "plugins/README.md has no row starting `{row}`"
        );
    }
    assert!(
        catalog.get("imap").is_some(),
        "the mail module is in the catalog"
    );
}

/// The names in a `package.json`'s `dependencies`.
fn package_json_dependencies(dir: &Path) -> Vec<String> {
    let text = read(&dir.join("package.json"));
    let value: serde_json::Value = serde_json::from_str(&text).expect("package.json is JSON");
    match value.get("dependencies") {
        Some(serde_json::Value::Object(map)) => map.keys().cloned().collect(),
        _ => Vec::new(),
    }
}

/// The names in a `pyproject.toml`'s `[project] dependencies`, with the version
/// specifier taken off — `markdown>=3.5` is a dependency on `markdown`.
///
/// A line scan for the same reason [`pyproject_name`] is one: no TOML dependency
/// in this crate, and the file is one we write.
fn pyproject_dependencies(dir: &Path) -> Vec<String> {
    let text = read(&dir.join("pyproject.toml"));
    let Some(start) = text.find("dependencies = [") else {
        return Vec::new();
    };
    let rest = &text[start..];
    let end = rest.find(']').expect("the dependency list is closed");
    rest[..end]
        .split('"')
        .filter(|part| !part.trim().is_empty() && !part.contains('['))
        .map(|spec| {
            let end = spec.find(|c: char| !c.is_alphanumeric() && c != '_' && c != '-' && c != '.');
            spec[..end.unwrap_or(spec.len())].to_owned()
        })
        .filter(|name| !name.is_empty())
        .collect()
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// `"name": "…"` out of a `package.json`, without a JSON dependency in a test.
fn package_json_name(dir: &Path) -> String {
    let text = read(&dir.join("package.json"));
    let value: serde_json::Value = serde_json::from_str(&text).expect("package.json is JSON");
    value["name"]
        .as_str()
        .expect("package.json has a name")
        .to_owned()
}

/// `name = "…"` out of a `pyproject.toml`'s `[project]` table.
///
/// A line scan rather than a TOML parser: this crate has no TOML dependency,
/// the file is one we write, and what is being checked is that two strings in
/// this repository agree.
fn pyproject_name(dir: &Path) -> String {
    let text = read(&dir.join("pyproject.toml"));
    let mut in_project = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_project = line == "[project]";
            continue;
        }
        if in_project && let Some(rest) = line.strip_prefix("name") {
            let value = rest.trim_start_matches([' ', '=']).trim();
            return value.trim_matches('"').to_owned();
        }
    }
    panic!("{}/pyproject.toml has no [project] name", dir.display());
}
