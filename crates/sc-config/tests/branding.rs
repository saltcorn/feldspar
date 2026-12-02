//! The admin UI's branding against real Postgres: a name and an icon that
//! round-trip, refuse what they cannot be, and go back to the default.

use std::sync::Arc;

use sc_catalog::Catalog;
use sc_config::{
    ADMIN_BRAND_ICON, Branding, bootstrap, brand_icon, branding, clear_brand_icon, set_brand_icon,
    set_brand_name, stored_config,
};
use sc_db::DatabaseDriver;
use sc_db_postgres::PgDriver;
use sc_error::Result;
use sc_test_harness::TestDb;

async fn fixture() -> Result<(Arc<Catalog>, TestDb)> {
    let db = TestDb::new().await?;
    let driver = Arc::new(PgDriver::from_pool(db.pool().clone()));
    let catalog = Arc::new(Catalog::init(driver as Arc<dyn DatabaseDriver>).await?);
    db.on_teardown(catalog.teardown_hook());
    bootstrap(&catalog).await?;
    Ok((catalog, db))
}

const SVG: &[u8] = b"<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" \
viewBox=\"0 0 1 1\"><rect width=\"1\" height=\"1\"/></svg>";

#[tokio::test]
async fn branding_round_trips_and_resets_to_the_default() -> Result<()> {
    let (catalog, _db) = fixture().await?;
    assert_eq!(branding(&catalog).await?, Branding::default());
    assert_eq!(brand_icon(&catalog).await?, None);

    set_brand_name(&catalog, Some("  Acme Ops  ")).await?;
    let stored = set_brand_icon(&catalog, SVG.to_vec()).await?;
    assert_eq!(stored.mime, "image/svg+xml");

    let now = branding(&catalog).await?;
    assert_eq!(now.name.as_deref(), Some("Acme Ops"));
    assert_eq!(now.icon_version.as_deref(), Some(stored.version.as_str()));
    let icon = brand_icon(&catalog).await?.expect("an icon");
    assert_eq!(icon.bytes, SVG);
    assert_eq!(icon.mime, "image/svg+xml");
    assert_eq!(icon.version, stored.version);

    // A blank name and a cleared icon are the default again, with no row left.
    set_brand_name(&catalog, Some("   ")).await?;
    clear_brand_icon(&catalog).await?;
    assert_eq!(branding(&catalog).await?, Branding::default());
    assert_eq!(stored_config(&catalog, ADMIN_BRAND_ICON).await?, None);
    Ok(())
}

#[tokio::test]
async fn what_cannot_be_branding_is_refused_and_nothing_written() -> Result<()> {
    let (catalog, _db) = fixture().await?;
    set_brand_name(&catalog, Some("Acme")).await?;
    set_brand_icon(&catalog, SVG.to_vec()).await?;
    let before = branding(&catalog).await?;

    assert!(
        set_brand_name(&catalog, Some(&"x".repeat(61)))
            .await
            .is_err()
    );
    assert!(set_brand_name(&catalog, Some("two\nlines")).await.is_err());
    assert!(
        set_brand_icon(&catalog, b"<html><body/></html>".to_vec())
            .await
            .is_err()
    );
    let mut huge = b"\x89PNG\r\n\x1a\n".to_vec();
    huge.resize(sc_config::MAX_BRAND_ICON_BYTES + 1, 0);
    assert!(set_brand_icon(&catalog, huge).await.is_err());

    assert_eq!(branding(&catalog).await?, before);
    Ok(())
}
