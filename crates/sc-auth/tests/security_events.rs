//! Integration test: the administration events (TODO-security-monitoring
//! SM6.1) are written when an account is made an administrator, has its role
//! changed and is disabled — each naming the account by its pseudonym, never by
//! its email.

use sc_types::Role;
use std::collections::BTreeMap;

use sc_auth::{
    NewUser, RoleDef, UserUpdate, bootstrap, create_first_user, create_user_with, save_role,
    set_user_disabled, update_user,
};
use sc_error::Result;
use sc_test_harness::{TestDb, TestServer};
use serde_json::Value;

/// The security events written on this thread since the last call, of `kind`.
fn events(kind: &str) -> Vec<Value> {
    sc_log::capture::take()
        .iter()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|l| l["feldspar_event"].is_number() && l["type"] == kind)
        .collect()
}

#[tokio::test]
async fn administration_is_recorded_by_pseudonym() -> Result<()> {
    sc_events::set_pseudonym_key(b"sc-auth administration events".to_vec());
    let db = TestDb::new().await?;
    let cat = TestServer::builder().build_on(&db).await?;
    bootstrap(&cat).await?;
    save_role(&cat, &RoleDef::new(Role::of(40), "Staff")).await?;
    let _log = sc_log::capture::guard(sc_log::Verbosity::Error);

    let admin = create_first_user(&cat, "first@example.com", "adminpass").await?;
    let created = events("admin_created");
    assert_eq!(created.len(), 1, "{created:?}");
    assert_eq!(created[0]["how"], "first_user");
    assert_eq!(
        created[0]["account"],
        Value::from(sc_events::account(&admin.id().to_string()))
    );

    let staff = create_user_with(
        &cat,
        NewUser {
            email: "staff@example.com".into(),
            password: "correct-horse".into(),
            role: Role::of(40),
            language: None,
            extra: BTreeMap::new(),
        },
    )
    .await?
    .user;
    assert!(
        events("admin_created").is_empty(),
        "staff is not an administrator"
    );

    // No session store here, so the epoch bump the change asks for has no one to tell.
    let _ = update_user(
        &cat,
        staff.id(),
        UserUpdate {
            role: Some(Role::ADMIN),
            ..UserUpdate::default()
        },
    )
    .await?;
    let lines = sc_log::capture::take();
    let of = |kind: &str| -> Vec<Value> {
        lines
            .iter()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|l| l["type"] == kind)
            .collect()
    };
    let changed = of("role_changed");
    assert_eq!(changed.len(), 1, "{lines:?}");
    assert_eq!(changed[0]["from"], 40);
    assert_eq!(changed[0]["to"], i64::from(Role::ADMIN));
    let promoted = of("admin_created");
    assert_eq!(promoted.len(), 1, "{lines:?}");
    assert_eq!(promoted[0]["how"], "promoted");
    assert!(
        !lines.iter().any(|l| l.contains("staff@example.com")),
        "an event never carries the email: {lines:?}"
    );

    let _ = set_user_disabled(&cat, staff.id(), true).await?;
    let disabled = events("user_disabled");
    assert_eq!(disabled.len(), 1);
    assert_eq!(disabled[0]["disabled"], true);
    assert_eq!(
        disabled[0]["account"],
        Value::from(sc_events::account(&staff.id().to_string()))
    );
    Ok(())
}
