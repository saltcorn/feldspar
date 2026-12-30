//! `feldspar backup FILE` and `feldspar restore FILE`, driven through the **real
//! binary** against two **real Postgres** databases: what one installation
//! holds, written to a file from a terminal, comes back in another — all of it
//! but the TLS settings, which the backup leaves out.
#![allow(
    clippy::cast_possible_truncation,
    reason = "test code: casts over test data whose range the test chose"
)]
#![allow(
    clippy::disallowed_methods,
    reason = "test fixture: starts the programs a test drives (the server binary, git, npm, a browser) directly"
)]

use std::path::{Path, PathBuf};
use std::process::Command;

use sc_catalog::{Catalog, DataField};
use sc_cli::{DbConfig, connect_catalog};
use sc_query::{Expr, Insert, Select, Source, Statement, Value};
use sc_test_harness::TestDb;
use sc_types::{BasicType, TypeRef};

/// A scratch directory removed when the guard drops.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> TempDir {
        let path = std::env::temp_dir().join(format!("sc-cli-backup-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).expect("temp dir");
        TempDir(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// Run `feldspar <args…>`, returning (success, stdout, stderr).
fn feldspar(args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_feldspar"))
        .args(args)
        .output()
        .expect("run the feldspar binary");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The titles in `books` with their covers' bytes, sorted by title.
async fn titles(catalog: &Catalog) -> sc_error::Result<Vec<(String, Vec<u8>)>> {
    let rows = catalog
        .provider(
            &catalog.require("books")?,
            sc_catalog::Unchecked::system("test"),
        )?
        .query(&Select::from(Source::table("books")))
        .await?
        .try_collect()
        .await?;
    let mut titles: Vec<(String, Vec<u8>)> = rows
        .iter()
        .map(|row| match (row.get("title"), row.get("cover")) {
            (Some(Value::Text(title)), Some(Value::Bytes(cover))) => (title.clone(), cover.clone()),
            other => panic!("a title and a cover, got {other:?}"),
        })
        .collect();
    titles.sort();
    Ok(titles)
}

/// A cover's bytes: every byte value, and enough of them to be more than one
/// read's worth.
fn cover(seed: u8) -> Vec<u8> {
    (0..200_000u32)
        .map(|i| (i as u8).wrapping_mul(seed))
        .collect()
}

#[tokio::test]
async fn a_backup_from_the_cli_restores_everything_but_tls_into_another_database()
-> sc_error::Result<()> {
    let tmp = TempDir::new();
    let file = tmp.path().join("site.zip");
    let file_arg = file.display().to_string();

    // --- an installation with a table, rows and two kinds of setting ----------
    let source_db = TestDb::new().await?;
    let source_url = source_db.url();
    let source = connect_catalog(&DbConfig::from_url(&source_url)).await?;
    source
        .create_table(
            "books",
            &[
                DataField::plain("id", TypeRef::Basic(BasicType::Int))
                    .required()
                    .primary_key()
                    .generated(sc_db::ColumnGenerator::Identity),
                DataField::plain("title", TypeRef::Basic(BasicType::Text)).required(),
                // A binary column, which the backup writes as base64 and the
                // restore decodes by the column's type.
                DataField::plain("cover", TypeRef::Basic(BasicType::Bytes)).required(),
            ],
        )
        .await?;
    source.reload().await?;
    for (title, seed) in [("Orlando", 3), ("The Waves", 7)] {
        source
            .provider(
                &source.require("books")?,
                sc_catalog::Unchecked::system("test"),
            )?
            .write(&Statement::from(Insert::row(
                "books",
                vec!["title".into(), "cover".into()],
                vec![Expr::lit(title), Expr::lit(Value::Bytes(cover(seed)))],
            )))
            .await?
            .try_collect()
            .await?;
    }
    sc_config::set_config(&source, sc_config::SMTP_HOST, "mail.example.com".into()).await?;
    sc_config::set_config(
        &source,
        sc_config::ACME_CONTACT_EMAIL,
        "ops@example.com".into(),
    )
    .await?;

    // --- backup ---------------------------------------------------------------
    let (ok, _, stderr) = feldspar(&["backup", &file_arg, "--database-url", &source_url]);
    assert!(ok, "{stderr}");
    assert!(
        stderr.contains("site.zip"),
        "it says what it wrote: {stderr}"
    );
    let (contents, _) = sc_backup::inspect(&file, None)?;
    assert!(!contents.ssl, "the TLS settings are left out");
    assert!(contents.settings, "the other settings are in");
    let books = contents
        .tables
        .iter()
        .find(|t| t.name == "books")
        .expect("the table is in the backup");
    assert_eq!(books.count, Some(2), "with its rows");
    assert!(
        !tmp.path().join(".site.zip.partial").exists(),
        "the partial file is renamed into place"
    );

    // --- the same backup down a pipe, with no file of its own -------------------
    let piped = Command::new(env!("CARGO_BIN_EXE_feldspar"))
        .args(["backup", "-", "--database-url", &source_url])
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run the feldspar binary");
    let stderr = String::from_utf8_lossy(&piped.stderr);
    assert!(piped.status.success(), "{stderr}");
    assert!(
        stderr.contains("stdout"),
        "it says where it wrote: {stderr}"
    );
    assert!(
        piped.stdout.starts_with(b"PK\x03\x04"),
        "stdout is the zip and only the zip"
    );
    let piped_file = tmp.path().join("piped.zip");
    std::fs::write(&piped_file, &piped.stdout)?;
    let (piped_contents, _) = sc_backup::inspect(&piped_file, None)?;
    assert!(!piped_contents.ssl);
    assert_eq!(
        piped_contents
            .tables
            .iter()
            .find(|t| t.name == "books")
            .and_then(|t| t.count),
        Some(2),
        "the rows are in the streamed zip too"
    );
    assert_eq!(
        std::fs::read_dir(tmp.path())?.count(),
        2,
        "nothing but the two zips in the directory"
    );

    // --- restore the streamed one into an empty installation --------------------
    let target_db = TestDb::new().await?;
    let target_url = target_db.url();
    let modules = tmp.path().join("modules");
    let stan_cache = tmp.path().join("stan-cache");
    let (ok, stdout, stderr) = feldspar(&[
        "restore",
        &piped_file.display().to_string(),
        "--database-url",
        &target_url,
        "--modules-dir",
        &modules.display().to_string(),
        "--stan-cache-dir",
        &stan_cache.display().to_string(),
        "--python",
        "off",
    ]);
    assert!(ok, "{stderr}");
    assert!(
        stdout.contains("books"),
        "the report names the table: {stdout}"
    );

    let target = connect_catalog(&DbConfig::from_url(&target_url)).await?;
    assert_eq!(
        titles(&target).await?,
        [
            ("Orlando".to_owned(), cover(3)),
            ("The Waves".to_owned(), cover(7))
        ]
    );
    assert_eq!(
        sc_config::stored_config(&target, sc_config::SMTP_HOST).await?,
        Some("mail.example.com".into())
    );
    assert_eq!(
        sc_config::stored_config(&target, sc_config::ACME_CONTACT_EMAIL).await?,
        None,
        "a TLS setting does not travel"
    );

    // --- a file that is not a backup is refused before anything is touched -----
    let junk = tmp.path().join("junk.zip");
    std::fs::write(&junk, b"not a zip")?;
    let (ok, _, stderr) = feldspar(&[
        "restore",
        &junk.display().to_string(),
        "--database-url",
        &target_url,
    ]);
    assert!(!ok, "a junk file is refused");
    assert!(stderr.starts_with("error:"), "{stderr}");

    // --- and each command says what it needs ------------------------------------
    let (ok, _, stderr) = feldspar(&["backup", "--database-url", &source_url]);
    assert!(!ok);
    assert!(stderr.contains("backup FILE"), "{stderr}");
    Ok(())
}

/// A file the store cannot open — here a name on disk that is not UTF-8 — is
/// left out of `feldspar backup` rather than failing it, and the command says
/// which file, on stderr beside its summary line.
#[cfg(unix)]
#[tokio::test]
async fn the_cli_names_each_file_a_backup_left_out() -> sc_error::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let tmp = TempDir::new();
    let files = tmp.path().join("cases");
    std::fs::create_dir_all(&files)?;
    std::fs::write(files.join("scan 09:20:34.pdf"), "colon")?;
    std::fs::write(
        files.join(std::ffi::OsStr::from_bytes(b"M\xe4rz.txt")),
        "latin-1",
    )?;
    let db = TestDb::new().await?;
    let url = db.url();
    let catalog = connect_catalog(&DbConfig::from_url(&url)).await?;
    db.on_teardown(catalog.teardown_hook());
    sc_catalog::save_file_store(
        &catalog,
        &sc_files::FileStoreDef::local("cases", files.to_string_lossy()),
    )
    .await?;

    let file = tmp.path().join("site.zip");
    let (ok, _, stderr) = feldspar(&[
        "backup",
        &file.display().to_string(),
        "--database-url",
        &url,
    ]);
    assert!(ok, "the backup still succeeds: {stderr}");
    let warning = stderr
        .lines()
        .find(|l| l.starts_with("warning: left out"))
        .unwrap_or_else(|| panic!("a warning for the skipped file: {stderr}"));
    assert!(
        warning.contains("file store `cases`") && warning.contains("rz.txt"),
        "{warning}"
    );
    assert_eq!(
        stderr.matches("left out `").count(),
        1,
        "said once: {stderr}"
    );
    assert!(
        stderr.contains("1 item left out, see the warning above"),
        "the summary counts it: {stderr}"
    );
    let (contents, _) = sc_backup::inspect(&file, None)?;
    let store = contents
        .file_stores
        .iter()
        .find(|s| s.name == "cases")
        .expect("the store is in the backup");
    assert_eq!(store.count, Some(1), "with the file it could read");
    Ok(())
}

// --- a whole instance -----------------------------------------------------------

/// Run `feldspar <args…>` as an instance whose data directory is `data`.
fn feldspar_in(data: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_feldspar"))
        .args(args)
        .env("SC_DATA_DIR", data)
        .env_remove("FELDSPAR_BACKUP_PASSWORD")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run the feldspar binary")
}

fn stderr(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// `feldspar restore FILE …` into the database at `url`, whose data directory is
/// `data`.
fn restore_into(data: &Path, url: &str, file: &Path, more: &[&str]) -> std::process::Output {
    let (file, modules, stan) = (
        file.display().to_string(),
        data.join("modules").display().to_string(),
        data.join("stan-cache").display().to_string(),
    );
    let mut args = vec!["restore", &file, "--database-url", url];
    args.extend(["--modules-dir", &modules, "--stan-cache-dir", &stan]);
    args.extend(["--python", "off"]);
    args.extend(more);
    feldspar_in(data, &args)
}

/// Start a server on the database at `url` and stop it once it answers.
fn serve_once(data: &Path, url: &str) {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a free port")
        .port();
    let bind = format!("127.0.0.1:{port}");
    let log = data.with_extension("serve.log");
    let to_log = std::fs::File::create(&log).expect("the server's log");
    let mut server = Command::new(env!("CARGO_BIN_EXE_feldspar"))
        .args([
            "serve",
            "--database-url",
            url,
            "--bind",
            &bind,
            "--python",
            "off",
        ])
        .env("SC_DATA_DIR", data)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(to_log)
        .spawn()
        .expect("start the feldspar binary");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let answers = loop {
        if std::net::TcpStream::connect(&bind).is_ok() {
            break true;
        }
        if server.try_wait().ok().flatten().is_some() || std::time::Instant::now() > deadline {
            break false;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let _ = server.kill();
    let _ = server.wait();
    assert!(
        answers,
        "the server started: {}",
        std::fs::read_to_string(&log).unwrap_or_default()
    );
}

/// Every `const …_TABLE: &str = "_fd_…"` in the workspace's sources.
fn tables_in_the_sources() -> std::collections::BTreeSet<String> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found = std::collections::BTreeSet::new();
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(crates)
        .expect("the crates")
        .filter_map(|entry| Some(entry.ok()?.path().join("src")))
        .filter(|src| src.is_dir())
        .collect();
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir)
            .expect("a source directory")
            .flatten()
        {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).expect("a source file");
                for line in text.lines() {
                    if let Some((_, name)) = line.split_once("_TABLE: &str = \"")
                        && name.starts_with("_fd_")
                        && let Some((name, _)) = name.split_once('"')
                    {
                        found.insert(name.to_owned());
                    }
                }
            }
        }
    }
    found
}

/// The command as an operator runs it: down a pipe with nothing beside the zip,
/// a warning when nothing protects it, and into a new instance, which then has
/// every system table there is, so that none in a backup is ever without a place.
#[tokio::test]
async fn a_whole_instance_goes_through_the_cli() -> sc_error::Result<()> {
    let tmp = TempDir::new();
    let (old, new) = (tmp.path().join("old"), tmp.path().join("new"));
    let source_db = TestDb::new().await?;
    let source = connect_catalog(&DbConfig::from_url(source_db.url())).await?;
    source_db.on_teardown(source.teardown_hook());
    sc_auth::create_user(
        &source,
        "admin@example.com",
        "hunter2pass",
        sc_types::Role::ADMIN,
    )
    .await?;

    let out = feldspar_in(
        &old,
        &[
            "backup",
            "--everything",
            "-",
            "--database-url",
            &source_db.url(),
        ],
    );
    let said = stderr(&out);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("not protected by a password"), "{said}");
    assert!(out.stdout.starts_with(b"PK\x03\x04"), "only the zip");
    let piped = tmp.path().join("piped.zip");
    std::fs::write(&piped, &out.stdout)?;
    assert!(sc_backup::is_everything(
        &sc_backup::inspect(&piped, None)?.1
    ));

    let file = tmp.path().join("site.zip");
    let file_arg = file.display().to_string();
    let out = feldspar_in(
        &old,
        &[
            "backup",
            &file_arg,
            "--everything",
            "--password",
            "a password",
            "--database-url",
            &source_db.url(),
        ],
    );
    let said = stderr(&out);
    assert!(out.status.success(), "{said}");
    assert!(out.stdout.is_empty(), "nothing on stdout");
    assert!(!said.contains("not protected by a password"), "{said}");

    // The instance restored into has been started once, as an installer leaves it.
    let target_db = TestDb::new().await?;
    serve_once(&new, &target_db.url());
    let password = ["--everything", "--password", "a password"];
    let out = restore_into(&new, &target_db.url(), &file, &password);
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        std::fs::read(new.join("secrets.key"))?,
        std::fs::read(old.join("secrets.key"))?,
        "the instance key is the backup's"
    );
    let target = connect_catalog(&DbConfig::from_url(target_db.url())).await?;
    target_db.on_teardown(target.teardown_hook());
    assert_eq!(
        sc_auth::load_user_by_email(&target, "admin@example.com")
            .await?
            .map(|u| u.id()),
        sc_auth::load_user_by_email(&source, "admin@example.com")
            .await?
            .map(|u| u.id()),
        "the same account, id and all"
    );

    let excluded = |name: &str| {
        sc_backup::everything::EXCLUDED_TABLES
            .iter()
            .any(|(table, _)| *table == name)
    };
    let known = tables_in_the_sources();
    assert!(known.len() > 50, "the scan finds them: {known:?}");
    for name in known.iter().filter(|name| !excluded(name)) {
        assert!(
            target.get(name)?.is_some(),
            "a restored instance has no `{name}`: make it in \
             `RestoreHost::bootstrap_lazy_tables`, or say in `EXCLUDED_TABLES` why no backup \
             holds it"
        );
    }

    // Not twice into one place, and not a flag without what it belongs to.
    let out = restore_into(&new, &target_db.url(), &file, &password);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("not empty"), "{}", stderr(&out));
    let out = restore_into(&new, &target_db.url(), &piped, &["--with-host-settings"]);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("goes with --everything"));
    let out = feldspar_in(
        &old,
        &["backup", "--everything", "--structure-only", &file_arg],
    );
    assert!(!out.status.success());
    Ok(())
}

/// A file and a whole store that cannot be read: `--everything` writes the rest,
/// names them, and fails; an ordinary backup names them and does not.
#[cfg(unix)]
#[tokio::test]
async fn a_whole_backup_with_something_missing_fails_after_writing_the_rest() -> sc_error::Result<()>
{
    use std::os::unix::ffi::OsStrExt;
    let tmp = TempDir::new();
    let data = tmp.path().join("data");
    let files = tmp.path().join("cases");
    std::fs::create_dir_all(&files)?;
    std::fs::write(
        files.join(std::ffi::OsStr::from_bytes(b"M\xe4rz.txt")),
        "latin-1",
    )?;
    let db = TestDb::new().await?;
    let catalog = connect_catalog(&DbConfig::from_url(db.url())).await?;
    db.on_teardown(catalog.teardown_hook());
    let gone = tmp.path().join("gone");
    std::fs::create_dir_all(&gone)?;
    for (name, dir) in [("cases", &files), ("elsewhere", &gone)] {
        let def = sc_files::FileStoreDef::local(name, dir.to_string_lossy());
        sc_catalog::save_file_store(&catalog, &def).await?;
    }
    std::fs::remove_dir(&gone)?;

    for (flag, succeeds) in [(Some("--everything"), false), (None, true)] {
        let file = tmp.path().join("site.zip");
        let (path, url) = (file.display().to_string(), db.url());
        let mut args = vec!["backup", &path, "--database-url", &url];
        args.extend(flag);
        let out = feldspar_in(&data, &args);
        let said = stderr(&out);
        assert_eq!(out.status.success(), succeeds, "{said}");
        let (_, manifest) = sc_backup::inspect(&file, None)?;
        let skipped = manifest["skipped"].to_string();
        for name in ["rz.txt", "`elsewhere`"] {
            assert!(said.contains(name), "{name} on stderr: {said}");
            assert!(skipped.contains(name), "{name} in the manifest: {skipped}");
        }
        std::fs::remove_file(&file)?;
    }
    Ok(())
}

/// The backup of format version `version` kept with these tests.
fn fixture(version: i64) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(format!("backup-format-{version}.zip"))
}

/// Every format version a release wrote is still read, whole and additively.
#[tokio::test]
async fn a_backup_of_every_format_version_still_restores() -> sc_error::Result<()> {
    for version in sc_backup::OLDEST_FORMAT_VERSION..=sc_backup::FORMAT_VERSION {
        let file = fixture(version);
        assert!(
            file.exists(),
            "no `{}`: write one with this release, by the ignored test below",
            file.display()
        );
        for flags in [vec!["--everything"], vec![]] {
            let tmp = TempDir::new();
            let db = TestDb::new().await?;
            let out = restore_into(tmp.path(), &db.url(), &file, &flags);
            assert!(
                out.status.success(),
                "{version} {flags:?}: {}",
                stderr(&out)
            );
            let catalog = connect_catalog(&DbConfig::from_url(db.url())).await?;
            db.on_teardown(catalog.teardown_hook());
            let books = db
                .client()
                .await?
                .query("SELECT title FROM books ORDER BY title", &[])
                .await
                .map_err(|e| sc_error::Error::database(e.to_string()))?;
            let books: Vec<String> = books.iter().map(|row| row.get(0)).collect();
            assert_eq!(books, ["Orlando", "The Waves"], "{version} {flags:?}");
            assert_eq!(
                sc_config::stored_config(&catalog, sc_config::SMTP_HOST).await?,
                Some("mail.example.com".into())
            );
            assert!(
                sc_auth::load_user_by_email(&catalog, "admin@example.com")
                    .await?
                    .is_some()
            );
        }
    }
    Ok(())
}

/// Writes the fixture of the current format version. Run it once when the
/// version is raised, and never again for that version: the file is what a
/// release wrote.
#[tokio::test]
#[ignore = "writes a file into the source tree"]
async fn write_the_fixture_of_this_format_version() -> sc_error::Result<()> {
    let file = fixture(sc_backup::FORMAT_VERSION);
    assert!(!file.exists(), "`{}` is there already", file.display());
    let tmp = TempDir::new();
    let db = TestDb::new().await?;
    let catalog = connect_catalog(&DbConfig::from_url(db.url())).await?;
    db.on_teardown(catalog.teardown_hook());
    let fields = [
        DataField::plain("id", TypeRef::Basic(BasicType::Int))
            .required()
            .primary_key()
            .generated(sc_db::ColumnGenerator::Identity),
        DataField::plain("title", TypeRef::Basic(BasicType::Text)).required(),
    ];
    catalog.create_table("books", &fields).await?;
    db.execute("INSERT INTO books (title) VALUES ('Orlando'), ('The Waves')")
        .await?;
    sc_config::set_config(&catalog, sc_config::SMTP_HOST, "mail.example.com".into()).await?;
    sc_auth::create_user(
        &catalog,
        "admin@example.com",
        "hunter2pass",
        sc_types::Role::ADMIN,
    )
    .await?;
    std::fs::create_dir_all(file.parent().expect("a directory"))?;
    let out = feldspar_in(
        tmp.path(),
        &[
            "backup",
            "--everything",
            &file.display().to_string(),
            "--database-url",
            &db.url(),
        ],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    Ok(())
}
