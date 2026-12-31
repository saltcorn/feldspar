//! The key PDFs are sealed with (TODO-pdf PD4.3), on SQLite: made at first
//! use and kept, replaced, carried by a backup to another instance, and
//! uploaded as PKCS#12.

#![allow(
    clippy::disallowed_methods,
    reason = "test fixture: runs openssl and verapdf, which know nothing of this code, to check its files"
)]

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use sc_api::pdf_seal_keys::{
    SealKeyOrigin, export_seal_keys, import_seal_keys, list_seal_keys, make_seal_key,
    sealing_signer, upload_seal_key,
};
use sc_catalog::{Catalog, SecretKey};
use sc_db::DatabaseDriver;
use sc_db_sqlite::SqliteDriver;
use sc_error::Result;
use sc_test_harness::Teardown;

async fn catalog(teardown: &Teardown) -> Result<Arc<Catalog>> {
    let driver: Arc<dyn DatabaseDriver> = Arc::new(SqliteDriver::open_in_memory()?);
    let catalog = Arc::new(Catalog::init(driver).await?);
    teardown.add(catalog.teardown_hook());
    catalog.set_secret_key(SecretKey::generate()?);
    Ok(catalog)
}

fn fingerprint(signer: &sc_pdf::Signer) -> String {
    signer.certificate().unwrap().sha256
}

#[tokio::test]
async fn the_key_is_made_at_first_use_and_kept() -> Result<()> {
    let teardown = Teardown::new();
    let catalog = catalog(&teardown).await?;
    assert!(
        list_seal_keys(&catalog).await?.is_empty(),
        "nothing before first use"
    );

    let first = sealing_signer(&catalog).await?;
    let again = sealing_signer(&catalog).await?;
    assert_eq!(fingerprint(&first), fingerprint(&again));

    let keys = list_seal_keys(&catalog).await?;
    assert_eq!(keys.len(), 1);
    let key = &keys[0];
    assert_eq!(key.origin, SealKeyOrigin::Made);
    assert_eq!(key.retired_at, None);
    assert_eq!(key.certificate.name, "Feldspar document seal");
    assert!(key.certificate.self_signed);
    assert_eq!(key.certificate.algorithm, "RSA-2048");
    assert!(key.pem.starts_with("-----BEGIN CERTIFICATE-----"));

    // The private half is stored sealed, never as it is.
    let rows = export_seal_keys(&catalog).await?;
    let stored = rows[0]["private_key"].as_str().unwrap();
    assert!(!stored.contains("MII"), "the PKCS#8 is sealed: {stored}");
    assert!(catalog.secret_key()?.open(stored).is_ok());

    // A new one retires the old, which stays listed.
    let made = make_seal_key(&catalog).await?;
    let keys = list_seal_keys(&catalog).await?;
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0].id, made.id);
    assert!(keys[0].retired_at.is_none() && keys[1].retired_at.is_some());
    assert_eq!(fingerprint(&sealing_signer(&catalog).await?), made.id);
    Ok(())
}

#[tokio::test]
async fn a_key_this_instance_cannot_open_is_retired_and_replaced() -> Result<()> {
    let teardown = Teardown::new();
    let catalog = catalog(&teardown).await?;
    let old = fingerprint(&sealing_signer(&catalog).await?);
    catalog.set_secret_key(SecretKey::generate()?);
    let new = fingerprint(&sealing_signer(&catalog).await?);
    assert_ne!(old, new);
    let keys = list_seal_keys(&catalog).await?;
    let old_row = keys.iter().find(|k| k.id == old).unwrap();
    assert!(old_row.retired_at.is_some());
    Ok(())
}

#[tokio::test]
async fn a_backup_carries_the_keys_to_another_instance() -> Result<()> {
    let teardown = Teardown::new();
    let from = catalog(&teardown).await?;
    let retired = make_seal_key(&from).await?;
    let live = make_seal_key(&from).await?;
    let exported = export_seal_keys(&from).await?;
    assert_eq!(exported.len(), 2);

    let to = catalog(&teardown).await?;
    let here = fingerprint(&sealing_signer(&to).await?);
    let key = from.secret_key()?;
    let open = |sealed: &str| key.open(sealed).ok();
    let report = import_seal_keys(&to, &exported, &open).await?;
    assert_eq!(report.restored.len(), 2);
    assert!(report.kept.is_empty() && report.unreadable.is_empty());

    // The backup's live key seals now; the one made here is retired.
    assert_eq!(fingerprint(&sealing_signer(&to).await?), live.id);
    let keys = list_seal_keys(&to).await?;
    let state = |id: &str| {
        keys.iter()
            .find(|k| k.id == id)
            .unwrap()
            .retired_at
            .is_some()
    };
    assert!(state(&here) && state(&retired.id) && !state(&live.id));
    // Sealed again with this instance's key.
    let rows = export_seal_keys(&to).await?;
    let moved = rows.iter().find(|r| r["id"] == live.id.as_str()).unwrap();
    assert!(
        to.secret_key()?
            .open(moved["private_key"].as_str().unwrap())
            .is_ok()
    );

    // Again: kept. With no way to open them: unreadable.
    let report = import_seal_keys(&to, &exported, &open).await?;
    assert_eq!(report.kept.len(), 2);
    let third = catalog(&teardown).await?;
    let report = import_seal_keys(&third, &exported, &|_: &str| None).await?;
    assert_eq!(report.unreadable.len(), 2);
    assert!(list_seal_keys(&third).await?.is_empty());
    Ok(())
}

/// `openssl` writes a key and certificate as PKCS#12, or `None` where it is
/// not installed.
fn pkcs12(dir: &Path, name: &str, dates: &[&str]) -> Option<Vec<u8>> {
    let key = dir.join(format!("{name}.key"));
    let cert = dir.join(format!("{name}.pem"));
    let p12 = dir.join(format!("{name}.p12"));
    let mut req = Command::new("openssl");
    req.args([
        "req",
        "-x509",
        "-newkey",
        "ec",
        "-pkeyopt",
        "ec_paramgen_curve:P-256",
    ])
    .args(["-nodes", "-subj", &format!("/CN={name}"), "-days", "30"])
    .args(dates)
    .arg("-keyout")
    .arg(&key)
    .arg("-out")
    .arg(&cert);
    if !req.output().ok()?.status.success() {
        return None;
    }
    let out = Command::new("openssl")
        .args(["pkcs12", "-export", "-passout", "pass:board"])
        .arg("-inkey")
        .arg(&key)
        .arg("-in")
        .arg(&cert)
        .arg("-out")
        .arg(&p12)
        .output()
        .ok()?;
    out.status.success().then(|| std::fs::read(&p12).ok())?
}

#[tokio::test]
async fn an_uploaded_key_seals_from_then_on() -> Result<()> {
    let teardown = Teardown::new();
    let catalog = catalog(&teardown).await?;
    let dir = std::env::temp_dir().join(format!("sc-seal-keys-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).map_err(|e| sc_error::Error::msg(e.to_string()))?;
    let made_p12 = pkcs12(&dir, "Clerk of the Board", &[]);
    let lapsed = pkcs12(
        &dir,
        "Lapsed",
        &[
            "-not_before",
            "20200101000000Z",
            "-not_after",
            "20210101000000Z",
        ],
    );
    let _ = std::fs::remove_dir_all(&dir);
    let Some(p12) = made_p12 else {
        eprintln!("skipped: openssl is not installed");
        return Ok(());
    };
    let made = fingerprint(&sealing_signer(&catalog).await?);

    let wrong = upload_seal_key(&catalog, &p12, "not it").await.unwrap_err();
    assert!(wrong.to_string().contains("password is wrong"), "{wrong}");

    let uploaded = upload_seal_key(&catalog, &p12, "board").await?;
    assert_eq!(uploaded.origin, SealKeyOrigin::Uploaded);
    assert_eq!(uploaded.certificate.name, "Clerk of the Board");
    assert_eq!(uploaded.certificate.algorithm, "ECDSA P-256");
    assert_eq!(fingerprint(&sealing_signer(&catalog).await?), uploaded.id);
    let keys = list_seal_keys(&catalog).await?;
    assert!(
        keys.iter()
            .find(|k| k.id == made)
            .unwrap()
            .retired_at
            .is_some()
    );

    let twice = upload_seal_key(&catalog, &p12, "board").await.unwrap_err();
    assert!(twice.to_string().contains("already"), "{twice}");

    // One retired comes back.
    make_seal_key(&catalog).await?;
    let back = upload_seal_key(&catalog, &p12, "board").await?;
    assert_eq!(fingerprint(&sealing_signer(&catalog).await?), back.id);
    assert_eq!(list_seal_keys(&catalog).await?.len(), 3);

    // A lapsed certificate is refused, and nothing changes.
    if let Some(lapsed) = lapsed {
        let err = upload_seal_key(&catalog, &lapsed, "board")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("lapsed on 2021-01-01"), "{err}");
        assert_eq!(list_seal_keys(&catalog).await?.len(), 3);
    }
    Ok(())
}
