//! `feldspar backup --everything` and the restore of a whole instance, over
//! real databases: every system table comes back row for row, the sign-ins
//! still work, and an older release's backup is brought forward.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use sc_backup::everything::{EXCLUDED_CONFIG, EXCLUDED_TABLES};
use sc_backup::{FullRestore, FullRestoreOptions, RestoreHost as _, RestoreReport};

use super::*;

/// A scratch directory removed when the guard drops.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        Scratch(temp_dir())
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// A server with every system table a real one has, those made on first use
/// included.
async fn whole_server(first_user: bool) -> sc_error::Result<Server> {
    let db = TestDb::new().await?;
    let server = if first_user {
        setup_in(db).await?
    } else {
        empty_server(db).await?
    };
    let catalog = &server.catalog;
    sc_catalog::bootstrap_code_libraries(catalog).await?;
    sc_catalog::bootstrap_change_log(catalog).await?;
    sc_agent_builtins::bootstrap_agent_memory(catalog).await?;
    sc_check::bootstrap_checklists(catalog).await?;
    sc_sync::bootstrap(catalog).await?;
    sc_auth::bootstrap_role_grants(catalog).await?;
    sc_auth::bootstrap_credits(catalog).await?;
    server.apps.bootstrap_lazy_tables(catalog).await?;
    catalog.reload().await?;
    Ok(server)
}

/// The names of the system tables of a server.
fn system_tables(server: &Server) -> BTreeSet<String> {
    server
        .catalog
        .tables()
        .unwrap()
        .into_iter()
        .filter(|t| t.is_system() && t.database == sc_catalog::DbId::primary())
        .map(|t| t.name)
        .collect()
}

fn is_excluded(table: &str) -> bool {
    EXCLUDED_TABLES.iter().any(|(name, _)| *name == table)
}

/// Every row of `table` as the database spells it, in an order of its own.
async fn dump(server: &Server, table: &str) -> Vec<Value> {
    let rows = server
        .db
        .client()
        .await
        .unwrap()
        .query(
            &format!("SELECT to_jsonb(t)::text FROM \"{table}\" t ORDER BY 1"),
            &[],
        )
        .await
        .unwrap();
    rows.iter()
        .map(|row| serde_json::from_str(row.get(0)).unwrap())
        .collect()
}

/// Put a made-up row in every backed-up system table that has none, a value
/// for every column by its type, so that no table's round trip goes untested.
async fn fill_empty_tables(server: &Server) {
    for name in system_tables(server) {
        if is_excluded(&name) || !dump(server, &name).await.is_empty() {
            continue;
        }
        let table = server.catalog.require(&name).unwrap();
        let client = server.db.client().await.unwrap();
        let columns = client
            .query(
                "SELECT column_name, data_type, is_identity FROM information_schema.columns \
                 WHERE table_schema = current_schema() AND table_name = $1",
                &[&name],
            )
            .await
            .unwrap();
        let mut names = Vec::new();
        let mut values = Vec::new();
        for column in &columns {
            let (column, kind, identity): (String, String, String) =
                (column.get(0), column.get(1), column.get(2));
            if identity == "YES" {
                continue;
            }
            assert!(table.field(&column).is_some(), "{name}.{column}");
            // Columns whose readers know the values there are.
            let known = match (name.as_str(), column.as_str()) {
                ("_fd_modules", "language") => Some("'javascript'"),
                ("_fd_modules", "source") => Some("'local'"),
                ("_fd_modules", "permissions") => Some("'{\"net\": [\"example.com\"]}'"),
                ("_fd_mcp_servers", "transport") => Some("'sse'"),
                _ => None,
            };
            if let Some(known) = known {
                values.push(known.to_owned());
                names.push(column);
                continue;
            }
            values.push(match kind.as_str() {
                "uuid" => "gen_random_uuid()".to_owned(),
                "text" | "character varying" => format!("'some {column}'"),
                "json" | "jsonb" => "'{\"a\": \"x\"}'".to_owned(),
                "boolean" => "true".to_owned(),
                "bytea" => "'\\x00ff10'".to_owned(),
                "date" => "'2026-03-04'".to_owned(),
                kind if kind.starts_with("timestamp") => {
                    "'2026-03-04 05:06:07.123456+00'".to_owned()
                }
                "ARRAY" => "'{}'".to_owned(),
                _ => "7".to_owned(),
            });
            names.push(format!("\"{column}\""));
        }
        let sql = format!(
            "INSERT INTO \"{name}\" ({}) VALUES ({})",
            names.join(", "),
            values.join(", ")
        );
        client
            .batch_execute(&sql)
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e:?}"));
    }
}

async fn write(
    server: &Server,
    data_dir: &Path,
    file: &Path,
    password: Option<&str>,
) -> Vec<String> {
    let out = std::fs::File::create(file).unwrap();
    sc_backup::write_everything_to(&server.catalog, data_dir, password, out)
        .await
        .unwrap()
        .skipped
}

async fn restore(
    target: &Server,
    file: &Path,
    password: Option<&str>,
    data_dir: &Path,
    with_host_settings: bool,
) -> sc_error::Result<RestoreReport> {
    let options = FullRestoreOptions {
        data_dir: data_dir.to_owned(),
        with_host_settings,
    };
    FullRestore::prepare(&target.catalog, file, password, options)
        .await?
        .run(
            &target.catalog,
            target.apps.as_ref(),
            sc_catalog::Editor::Delegated("a test"),
        )
        .await
}

/// The zip at `file` with each entry passed through `change`: `None` drops it.
fn rewrite(file: &Path, to: &Path, change: impl Fn(&str, Vec<u8>) -> Option<Vec<u8>>) {
    use std::io::Write as _;
    let mut from = zip::ZipArchive::new(std::fs::File::open(file).unwrap()).unwrap();
    let mut out = zip::ZipWriter::new(std::fs::File::create(to).unwrap());
    for i in 0..from.len() {
        let mut entry = from.by_index(i).unwrap();
        let name = entry.name().unwrap().into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        if let Some(bytes) = change(&name, bytes) {
            out.start_file(name.as_str(), zip::write::SimpleFileOptions::default())
                .unwrap();
            out.write_all(&bytes).unwrap();
        }
    }
    out.finish().unwrap();
}

/// The manifest with `change` made to it.
fn with_manifest(file: &Path, to: &Path, change: impl Fn(&mut Value)) {
    rewrite(file, to, |name, bytes| {
        if name != "manifest.json" {
            return Some(bytes);
        }
        let mut manifest: Value = serde_json::from_slice(&bytes).unwrap();
        change(&mut manifest);
        Some(serde_json::to_vec(&manifest).unwrap())
    });
}

fn code(secret: &str, steps: i64) -> String {
    sc_auth::totp_at(
        &sc_auth::TotpSecret::from_base32(secret).unwrap(),
        chrono::Utc::now().timestamp() + steps * sc_auth::STEP_SECONDS,
    )
}

/// Sign in to `server` as the admin, whose second factor is on, with `code`.
async fn sign_in(server: &Server, code: &str) -> StatusCode {
    let mut browser = Client {
        router: server.client.router.clone(),
        cookies: HashMap::new(),
    };
    browser.send("GET", "/api/auth/status", None).await;
    let (status, answer) = browser
        .send(
            "POST",
            "/api/login",
            Some(json!({ "email": ADMIN, "password": PASSWORD })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let token = &answer["second_factor"]["token"];
    assert!(token.is_string(), "a second factor is asked for: {answer}");
    let (status, _) = browser
        .send(
            "POST",
            "/_feldspar/second-factor/verify",
            Some(json!({ "token": token, "code": code })),
        )
        .await;
    status
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn a_whole_instance_comes_back_row_for_row_and_its_users_sign_in() -> sc_error::Result<()> {
    let scratch = Scratch::new();
    let (old_data, new_data) = (scratch.join("old"), scratch.join("new"));
    let mut source = whole_server(true).await?;
    source
        .catalog
        .set_secret_key(sc_catalog::SecretKey::generate()?);
    furnish(&mut source).await?;
    furnish_the_rest(&mut source).await?;
    furnish_llm(&mut source).await?;

    // --- a second factor, its recovery codes, and an API token ----------------
    let (status, setup) = source
        .client
        .send(
            "POST",
            "/_feldspar/second-factor/setup",
            Some(json!({ "password": PASSWORD })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{setup}");
    let secret = setup["secret"].as_str().unwrap().to_owned();
    let (status, enabled) = source
        .client
        .send(
            "POST",
            "/_feldspar/second-factor/enable",
            Some(json!({ "code": code(&secret, -1) })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{enabled}");
    let recovery = enabled["recovery_codes"][0].as_str().unwrap().to_owned();
    let admin = user_id(&source, ADMIN).await;
    let token = sc_auth::mint_api_token(
        &source.catalog,
        sc_auth::NewApiToken {
            user_id: admin,
            label: "ci".to_owned(),
            grants: sc_types::Attrs::default(),
            expires_at: None,
        },
    )
    .await?
    .secret;

    // --- a deploy key the source-control link names by its path ----------------
    let key = old_data.join("keys/deploy-1");
    std::fs::create_dir_all(key.parent().unwrap())?;
    std::fs::write(&key, "a private key")?;
    let shots = old_data.join("checklist-screenshots/run");
    std::fs::create_dir_all(&shots)?;
    std::fs::write(shots.join("1.png"), "a picture")?;
    // A real key: its readers parse the certificate, so no made-up row will do.
    sc_api::pdf_seal_keys::make_seal_key(&source.catalog).await?;
    fill_empty_tables(&source).await;
    source
        .db
        .execute(&format!(
            "UPDATE _fd_sync SET credential_ref = '{}'",
            key.display()
        ))
        .await?;
    let module = scratch.join("module");
    std::fs::create_dir_all(&module)?;
    std::fs::write(module.join("package.json"), "{\"name\": \"some-name\"}")?;
    source
        .db
        .execute(&format!(
            "UPDATE _fd_modules SET location = '{}'",
            module.display()
        ))
        .await?;
    sc_config::set_config(&source.catalog, sc_config::ADMIN_SUBDOMAIN, "ops".into()).await?;
    // One nobody listed anywhere, which is in for that reason.
    source
        .db
        .execute("INSERT INTO _fd_config (key, value) VALUES ('of_a_later_release', '\"on\"')")
        .await?;
    // Ones no backup holds.
    sc_config::set_config(&source.catalog, sc_config::STARTUP_HISTORY, json!([1])).await?;

    let file = scratch.join("whole.zip");
    let skipped = write(&source, &old_data, &file, Some("a password")).await;
    assert!(skipped.is_empty(), "{skipped:?}");
    // Taken after the backup, which itself writes nothing.
    let mut before = BTreeMap::new();
    for table in system_tables(&source) {
        if !is_excluded(&table) {
            let rows = dump(&source, &table).await;
            assert!(!rows.is_empty(), "`{table}` has a row to compare");
            before.insert(table, rows);
        }
    }

    // --- into an empty instance -------------------------------------------------
    let target = whole_server(false).await?;
    let report = restore(&target, &file, Some("a password"), &new_data, true).await?;
    // This server installs no modules, which is said; the module's row comes back
    // all the same, so that it can be installed later.
    let (module, others): (Vec<_>, Vec<_>) = report
        .warnings
        .iter()
        .partition(|w| w.starts_with("modules:"));
    assert_eq!(module.len(), 1, "{module:#?}");
    // A build with SC_BUILD_ADMIN off has no bundle to serve `shop` with.
    let others: Vec<_> = others
        .into_iter()
        .filter(|w| !w.contains("without the Saltcorn UI bundle"))
        .collect();
    assert!(others.is_empty(), "{others:#?}");

    let new_key = new_data.join("keys/deploy-1");
    assert_eq!(std::fs::read(&new_key)?, b"a private key");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        for secret in [&new_key, &new_data.join("secrets.key")] {
            let mode = std::fs::metadata(secret)?.permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{}", secret.display());
        }
    }
    assert_eq!(
        std::fs::read(new_data.join("checklist-screenshots/run/1.png"))?,
        b"a picture"
    );
    assert_eq!(
        dump(&target, "_fd_sync").await[0]["credential_ref"],
        json!(new_key.to_string_lossy())
    );

    let mut different = Vec::new();
    for (table, mut rows) in before {
        let mut now = dump(&target, &table).await;
        let host_only = |row: &Value| {
            table == sc_config::CONFIG_TABLE
                && EXCLUDED_CONFIG
                    .iter()
                    .any(|(key, _)| row["key"] == json!(key))
        };
        rows.retain(|row| !host_only(row));
        now.retain(|row| !host_only(row));
        for row in rows.iter_mut().chain(&mut now) {
            if table == "_fd_sync" {
                row["credential_ref"] = Value::Null;
            }
        }
        if rows != now {
            different.push(format!("`{table}`:\n  was {rows:?}\n  now {now:?}"));
        }
    }
    assert!(different.is_empty(), "{}", different.join("\n"));

    // --- the sign-ins -----------------------------------------------------------
    assert_eq!(user_id(&target, ADMIN).await, admin, "the same id");
    assert_eq!(sign_in(&target, &code(&secret, 1)).await, StatusCode::OK);
    assert_eq!(sign_in(&target, &recovery).await, StatusCode::OK);
    let caller = sc_auth::authenticate_api_token(&target.catalog, &token).await;
    assert!(caller.is_ok(), "{caller:?}");

    // --- and not into one that has something --------------------------------------
    let again = restore(&target, &file, Some("a password"), &new_data, true).await;
    let refusal = again.expect_err("refused").to_string();
    assert!(refusal.contains("not empty"), "{refusal}");
    Ok(())
}

/// Without `with_host_settings` the old host's names and certificates stay
/// behind, are named, and this host's own are left as they are.
#[tokio::test]
async fn the_old_hosts_settings_stay_behind_unless_asked_for() -> sc_error::Result<()> {
    let scratch = Scratch::new();
    let source = whole_server(true).await?;
    source
        .catalog
        .set_secret_key(sc_catalog::SecretKey::generate()?);
    sc_config::set_config(&source.catalog, sc_config::ADMIN_SUBDOMAIN, "ops".into()).await?;
    sc_config::set_config(
        &source.catalog,
        sc_config::SMTP_HOST,
        "mail.example.com".into(),
    )
    .await?;
    let file = scratch.join("whole.zip");
    write(&source, &scratch.join("old"), &file, None).await;

    let target = whole_server(false).await?;
    sc_config::set_config(&target.catalog, sc_config::ADMIN_SUBDOMAIN, "mine".into()).await?;
    let data = scratch.join("new");
    std::fs::create_dir_all(&data)?;
    std::fs::write(data.join("secrets.key"), [7u8; 32])?;
    let report = restore(&target, &file, None, &data, false).await?;
    assert!(report.warnings.is_empty(), "{:#?}", report.warnings);
    let left_out = report.left_out.join("\n");
    assert!(left_out.contains(sc_config::ADMIN_SUBDOMAIN), "{left_out}");
    assert_eq!(
        stored_config(&target.catalog, sc_config::ADMIN_SUBDOMAIN).await?,
        Some("mine".into())
    );
    assert_eq!(
        stored_config(&target.catalog, sc_config::SMTP_HOST).await?,
        Some("mail.example.com".into())
    );
    // The key that was here is kept, under another name that the report gives.
    let kept: Vec<PathBuf> = std::fs::read_dir(&data)?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.to_string_lossy().contains("before-restore"))
        .collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(std::fs::read(&kept[0])?, [7u8; 32]);
    assert!(left_out.contains(&*kept[0].to_string_lossy()), "{left_out}");
    Ok(())
}

/// A backup of a release whose tables differ: a column it did not have gets
/// its default, one that is gone and a table that is gone are named, and none
/// of it is a failure. A migration it had not had is applied to its rows.
#[tokio::test]
async fn an_older_releases_backup_is_brought_forward() -> sc_error::Result<()> {
    let scratch = Scratch::new();
    let mut source = whole_server(true).await?;
    source
        .catalog
        .set_secret_key(sc_catalog::SecretKey::generate()?);
    furnish(&mut source).await?;
    let file = scratch.join("now.zip");
    write(&source, &scratch.join("old"), &file, None).await;

    let older = scratch.join("older.zip");
    rewrite(&file, &older, |name, bytes| match name {
        "system/_fd_triggers.ndjson" => {
            let mut out = Vec::new();
            for line in bytes.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
                let mut row: Value = serde_json::from_slice(line).unwrap();
                let row = row.as_object_mut().unwrap();
                assert!(row.remove("description").is_some(), "{row:?}");
                row.insert("colour".to_owned(), json!("green"));
                out.extend(serde_json::to_vec(&row).unwrap());
                out.push(b'\n');
            }
            Some(out)
        }
        "manifest.json" => {
            let mut manifest: Value = serde_json::from_slice(&bytes).unwrap();
            manifest["feldspar_version"] = json!("0.3.1");
            manifest["everything"]["migrations"] = json!([]);
            manifest["everything"]["system_tables"]["_fd_forgotten"] = json!(3);
            Some(serde_json::to_vec(&manifest).unwrap())
        }
        _ => Some(bytes),
    });
    let target = whole_server(false).await?;
    let report = restore(&target, &older, None, &scratch.join("new"), false).await?;
    assert!(report.warnings.is_empty(), "{:#?}", report.warnings);
    let left_out = report.left_out.join("\n");
    assert!(left_out.contains("`_fd_triggers.colour`"), "{left_out}");
    assert!(left_out.contains("`_fd_forgotten`"), "{left_out}");
    let restored = report.restored.join("\n");
    assert!(
        restored.contains("`_fd_triggers.description`"),
        "{restored}"
    );
    assert_eq!(
        dump(&target, "_fd_triggers").await.len(),
        dump(&source, "_fd_triggers").await.len()
    );
    Ok(())
}

/// A backup from a newer release, whichever way it shows, says to upgrade
/// first, and an ordinary backup is not taken for a whole instance.
#[tokio::test]
async fn a_backup_this_release_cannot_read_whole_is_refused() -> sc_error::Result<()> {
    let scratch = Scratch::new();
    let source = whole_server(true).await?;
    source
        .catalog
        .set_secret_key(sc_catalog::SecretKey::generate()?);
    let file = scratch.join("now.zip");
    write(&source, &scratch.join("old"), &file, None).await;
    let target = whole_server(false).await?;
    let changed = scratch.join("changed.zip");
    let newer: [fn(&mut Value); 3] = [
        |m| m["version"] = json!(99),
        |m| m["feldspar_version"] = json!("99.0.0"),
        |m| m["everything"]["migrations"] = json!(["2999-01-01-later"]),
    ];
    for change in newer {
        with_manifest(&file, &changed, change);
        let error = restore(&target, &changed, None, &scratch.join("new"), false)
            .await
            .expect_err("refused")
            .to_string();
        assert!(error.contains("upgrade"), "{error}");
    }
    with_manifest(&file, &changed, |m| {
        m.as_object_mut().unwrap().remove("everything");
    });
    let error = restore(&target, &changed, None, &scratch.join("new"), false)
        .await
        .expect_err("refused")
        .to_string();
    assert!(error.contains("--everything"), "{error}");
    assert!(
        !scratch.join("new").join("secrets.key").exists(),
        "nothing was changed"
    );
    Ok(())
}

/// What cannot be read is named, in the answer and in the manifest, and does
/// not stop the rest: a file store that is not connected, a file nobody may
/// open.
#[cfg(unix)]
#[tokio::test]
async fn what_a_whole_backup_could_not_read_is_named() -> sc_error::Result<()> {
    let scratch = Scratch::new();
    let source = whole_server(true).await?;
    source
        .catalog
        .set_secret_key(sc_catalog::SecretKey::generate()?);
    let data = scratch.join("old");
    std::fs::create_dir_all(data.join("keys"))?;
    // A link to nothing cannot be opened, by root either.
    std::os::unix::fs::symlink("nowhere", data.join("keys/deploy-1"))?;
    sc_catalog::save_file_store(
        &source.catalog,
        &FileStoreDef::local("gone", scratch.join("gone").to_string_lossy()),
    )
    .await?;
    source.catalog.disconnect_file_store("gone")?;
    let file = scratch.join("whole.zip");
    let skipped = write(&source, &data, &file, None).await;
    let archive = std::fs::read(&file)?;
    let manifest: Value = serde_json::from_str(&entry(&archive, "manifest.json")).unwrap();
    assert_eq!(manifest["skipped"], json!(skipped));
    for name in ["`gone`", "deploy-1"] {
        assert!(
            skipped.iter().any(|line| line.contains(name)),
            "{name}: {skipped:?}"
        );
    }
    Ok(())
}
