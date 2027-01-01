//! The key a PDF is sealed with (§10, TODO-pdf PD4.3).
//!
//! One key seals for the whole instance. It is **made at first use**
//! ([`sealing_signer`]): an RSA-2048 key and a self-signed certificate naming
//! the installation (its brand name, when it has one), valid for thirty years.
//! Adobe Reader shows a self-made signer as unknown (decision 9), so an
//! administrator who wants a signer readers already trust **uploads** a
//! PKCS#12 file from a certificate authority instead ([`upload_seal_key`]).
//!
//! # At rest
//!
//! A row of [`PDF_SEAL_KEYS_TABLE`] holds the certificate chain as PEM and the
//! private key as PKCS#8 **sealed with the instance key**
//! (`sc_catalog::secrets`): a copy of the database alone seals nothing.
//!
//! # Replacing it
//!
//! A new key (made or uploaded) retires the others. A retired key seals no
//! more, but its row stays: a file it sealed carries its own certificate and
//! goes on verifying, and the Settings page goes on saying whose it was.
//!
//! # A key this instance cannot open
//!
//! As with the identity provider's keys: one restored from an instance with
//! another instance key is retired, said so in the log, and a new one made.

use chrono::{DateTime, Utc};
use sc_catalog::{Catalog, DataField};
use sc_db::Row;
use sc_error::{Error, Result};
use sc_pdf::{Certificate, Signer};
use sc_query::{Assignment, Expr, Insert, Select, Source, Statement, UnOp, Update, Value};
use sc_types::{BasicType, TypeRef};
use serde::Serialize;
use serde_json::Value as Json;

/// The sealing keys.
pub const PDF_SEAL_KEYS_TABLE: &str = "_fd_pdf_seal_keys";

const COL_ID: &str = "id";
const COL_CERTIFICATE: &str = "certificate";
const COL_PRIVATE_KEY: &str = "private_key";
const COL_ORIGIN: &str = "origin";
const COL_CREATED_AT: &str = "created_at";
const COL_RETIRED_AT: &str = "retired_at";

/// The name a made certificate carries when the installation has no brand
/// name.
const DEFAULT_NAME: &str = "Feldspar";

fn key_fields() -> Vec<DataField> {
    let text = || TypeRef::Basic(BasicType::Text);
    let timestamp = || TypeRef::Basic(BasicType::Timestamp);
    vec![
        DataField::plain(COL_ID, text()).required().primary_key(),
        DataField::plain(COL_CERTIFICATE, text()).required(),
        DataField::plain(COL_PRIVATE_KEY, text()).required(),
        DataField::plain(COL_ORIGIN, text()).required(),
        DataField::plain(COL_CREATED_AT, timestamp()).required(),
        DataField::plain(COL_RETIRED_AT, timestamp()),
    ]
}

/// Make the table if it is not there: at first use, and before a restore.
/// Cheap when it is.
pub async fn bootstrap_seal_keys(catalog: &Catalog) -> Result<()> {
    catalog
        .bootstrap_table(PDF_SEAL_KEYS_TABLE, &key_fields())
        .await
        .map(|_| ())
}

/// Where a key came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SealKeyOrigin {
    /// Made here, with a self-signed certificate.
    Made,
    /// Uploaded by an administrator as PKCS#12.
    Uploaded,
}

impl SealKeyOrigin {
    fn name(self) -> &'static str {
        match self {
            SealKeyOrigin::Made => "made",
            SealKeyOrigin::Uploaded => "uploaded",
        }
    }

    fn from_name(name: &str) -> Option<SealKeyOrigin> {
        match name {
            "made" => Some(SealKeyOrigin::Made),
            "uploaded" => Some(SealKeyOrigin::Uploaded),
            _ => None,
        }
    }
}

/// One stored key, as the Settings page shows it: its certificate, no
/// private half.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SealKey {
    /// The SHA-256 fingerprint of its certificate.
    pub id: String,
    /// What its certificate says.
    pub certificate: Certificate,
    /// The rest of the chain, the issuer's certificates.
    pub chain: Vec<Certificate>,
    /// The chain as PEM, for an administrator to download and give to a
    /// reader to trust.
    pub pem: String,
    pub origin: SealKeyOrigin,
    pub created_at: DateTime<Utc>,
    /// When it stopped sealing, or `None` while it seals.
    pub retired_at: Option<DateTime<Utc>>,
}

/// A stored row: the key as shown, and its sealed private half.
struct Stored {
    key: SealKey,
    chain: Vec<Vec<u8>>,
    sealed: String,
}

/// The signer documents are sealed with now: the newest live key this
/// instance can open, made first if there is none.
pub async fn sealing_signer(catalog: &Catalog) -> Result<Signer> {
    bootstrap_seal_keys(catalog).await?;
    let instance = catalog.secret_key()?;
    let mut rows = stored(catalog).await?;
    rows.sort_by_key(|s| std::cmp::Reverse(s.key.created_at));
    for row in rows.iter().filter(|s| s.key.retired_at.is_none()) {
        let opened = instance
            .open(&row.sealed)
            .ok()
            .and_then(|b64| decode(&b64))
            .and_then(|pkcs8| Signer::from_parts(row.chain.clone(), &pkcs8).ok());
        match opened {
            Some(signer) => return Ok(signer),
            None => {
                sc_log::log_warn!(
                    "the PDF sealing key `{}` cannot be opened with this instance's key (it was \
                     sealed by another instance, as after restoring a backup without its key); \
                     it is retired and a new key is made",
                    row.key.id
                );
                retire(catalog, Some(&row.key.id)).await?;
            }
        }
    }
    let (signer, _) = make_seal_key_returning(catalog).await?;
    Ok(signer)
}

/// Every key, newest first, live and retired: what the Settings page lists.
pub async fn list_seal_keys(catalog: &Catalog) -> Result<Vec<SealKey>> {
    if catalog.get(PDF_SEAL_KEYS_TABLE)?.is_none() {
        return Ok(Vec::new());
    }
    let mut keys: Vec<SealKey> = stored(catalog).await?.into_iter().map(|s| s.key).collect();
    keys.sort_by_key(|k| std::cmp::Reverse(k.created_at));
    Ok(keys)
}

/// Retire every key and make a new one with a self-signed certificate.
pub async fn make_seal_key(catalog: &Catalog) -> Result<SealKey> {
    bootstrap_seal_keys(catalog).await?;
    retire(catalog, None).await?;
    let (_, key) = make_seal_key_returning(catalog).await?;
    Ok(key)
}

async fn make_seal_key_returning(catalog: &Catalog) -> Result<(Signer, SealKey)> {
    let brand = sc_config::branding(catalog).await.ok().and_then(|b| b.name);
    let name = format!("{} document seal", brand.as_deref().unwrap_or(DEFAULT_NAME));
    let (signer, pkcs8) = Signer::generate(&name, Utc::now())?;
    let key = insert(
        catalog,
        &signer,
        &pkcs8,
        SealKeyOrigin::Made,
        Utc::now(),
        None,
    )
    .await?;
    Ok((signer, key))
}

/// Seal with the key and certificate in a PKCS#12 file from now on, retiring
/// the others. Refused, and nothing changed, when the file does not open, its
/// certificate is not valid now, or it is already the key in use.
pub async fn upload_seal_key(catalog: &Catalog, pkcs12: &[u8], password: &str) -> Result<SealKey> {
    let (signer, pkcs8) = Signer::from_pkcs12(pkcs12, password)?;
    let cert = signer.certificate()?;
    let now = Utc::now();
    if cert.not_after <= now {
        return Err(Error::invalid(format!(
            "the certificate for “{}” lapsed on {}: a seal made with it would not verify",
            cert.name,
            cert.not_after.format("%Y-%m-%d")
        )));
    }
    if cert.not_before > now {
        return Err(Error::invalid(format!(
            "the certificate for “{}” is not valid until {}",
            cert.name,
            cert.not_before.format("%Y-%m-%d")
        )));
    }
    bootstrap_seal_keys(catalog).await?;
    if let Some(here) = stored(catalog)
        .await?
        .into_iter()
        .find(|s| s.key.id == cert.sha256)
    {
        if here.key.retired_at.is_none() {
            return Err(Error::invalid(format!(
                "the certificate for “{}” is already the one documents are sealed with",
                cert.name
            )));
        }
        // Brought back: its old row goes, and it is stored anew.
        let delete = sc_query::Delete::from(PDF_SEAL_KEYS_TABLE)
            .filter(Expr::col(COL_ID).eq(Expr::lit(cert.sha256.as_str())));
        run(catalog, Statement::from(delete)).await?;
    }
    retire(catalog, None).await?;
    insert(catalog, &signer, &pkcs8, SealKeyOrigin::Uploaded, now, None).await
}

async fn insert(
    catalog: &Catalog,
    signer: &Signer,
    pkcs8: &[u8],
    origin: SealKeyOrigin,
    created_at: DateTime<Utc>,
    retired_at: Option<DateTime<Utc>>,
) -> Result<SealKey> {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(pkcs8);
    let sealed = catalog.secret_key()?.seal(&b64)?;
    let pem = sc_pdf::pem_of(signer.chain());
    let key = describe(signer.chain(), &pem, origin, created_at, retired_at)?;
    let insert = Insert::row(
        PDF_SEAL_KEYS_TABLE,
        key_fields().iter().map(|f| f.base.name.clone()).collect(),
        vec![
            Expr::lit(key.id.as_str()),
            Expr::lit(pem.as_str()),
            Expr::lit(sealed),
            Expr::lit(origin.name()),
            Expr::Lit(Value::Timestamp(created_at)),
            Expr::Lit(retired_at.map_or(Value::Null, Value::Timestamp)),
        ],
    );
    run(catalog, Statement::from(insert)).await?;
    Ok(key)
}

fn describe(
    chain: &[Vec<u8>],
    pem: &str,
    origin: SealKeyOrigin,
    created_at: DateTime<Utc>,
    retired_at: Option<DateTime<Utc>>,
) -> Result<SealKey> {
    let mut certs = chain.iter().map(|der| Certificate::read(der));
    let certificate = certs
        .next()
        .ok_or_else(|| Error::invalid("a sealing key has no certificate"))??;
    Ok(SealKey {
        id: certificate.sha256.clone(),
        certificate,
        chain: certs.collect::<Result<_>>()?,
        pem: pem.to_owned(),
        origin,
        created_at,
        retired_at,
    })
}

fn decode(b64: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(b64).ok()
}

/// Every key as a backup carries it: the certificate, and the private half
/// **still sealed** with this instance's key, which the backup carries too.
pub async fn export_seal_keys(catalog: &Catalog) -> Result<Vec<Json>> {
    if catalog.get(PDF_SEAL_KEYS_TABLE)?.is_none() {
        return Ok(Vec::new());
    }
    Ok(stored(catalog)
        .await?
        .into_iter()
        .map(|s| {
            serde_json::json!({
                "id": s.key.id,
                "certificate": s.key.pem,
                "private_key": s.sealed,
                "origin": s.key.origin.name(),
                "created_at": s.key.created_at.to_rfc3339(),
                "retired_at": s.key.retired_at.map(|at| at.to_rfc3339()),
            })
        })
        .collect())
}

/// What [`import_seal_keys`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SealKeyImport {
    /// The keys restored, by fingerprint.
    pub restored: Vec<String>,
    /// Already here, and kept as they are.
    pub kept: Vec<String>,
    /// Ones the backup's key could not open: not restored.
    pub unreadable: Vec<String>,
}

/// Restore sealing keys a backup carried. `open` opens a private half sealed
/// with the backup's key; each is sealed again with this instance's key. A
/// live key restored retires the live ones here, so the backup's key is the
/// one that seals — what restoring settings means.
pub async fn import_seal_keys(
    catalog: &Catalog,
    keys: &[Json],
    open: &(dyn Fn(&str) -> Option<String> + Sync),
) -> Result<SealKeyImport> {
    bootstrap_seal_keys(catalog).await?;
    let mut report = SealKeyImport::default();
    let here: Vec<String> = stored(catalog)
        .await?
        .into_iter()
        .map(|s| s.key.id)
        .collect();
    let mut opened = Vec::new();
    for item in keys {
        let text = |name: &str| item.get(name).and_then(Json::as_str);
        let (Some(id), Some(pem), Some(sealed)) =
            (text("id"), text("certificate"), text("private_key"))
        else {
            return Err(Error::invalid(
                "a PDF sealing key in the backup is missing its id, certificate or private key",
            ));
        };
        if here.iter().any(|k| k == id) {
            report.kept.push(id.to_owned());
            continue;
        }
        let Some(pkcs8) = open(sealed).and_then(|b64| decode(&b64)) else {
            report.unreadable.push(id.to_owned());
            continue;
        };
        // It must load, and be its certificate's key, before it seals.
        let signer = Signer::from_parts(sc_pdf::pem_certificates(pem)?, &pkcs8)?;
        let when = |name: &str| {
            text(name)
                .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
                .map(|at| at.with_timezone(&Utc))
        };
        let origin = text("origin")
            .and_then(SealKeyOrigin::from_name)
            .unwrap_or(SealKeyOrigin::Uploaded);
        opened.push((
            signer,
            pkcs8,
            origin,
            when("created_at"),
            when("retired_at"),
        ));
    }
    if opened.iter().any(|(.., retired)| retired.is_none()) {
        retire(catalog, None).await?;
    }
    for (signer, pkcs8, origin, created, retired) in opened {
        let key = insert(
            catalog,
            &signer,
            &pkcs8,
            origin,
            created.unwrap_or_else(Utc::now),
            retired,
        )
        .await?;
        report.restored.push(key.id);
    }
    Ok(report)
}

/// Retire one live key, or every live key.
async fn retire(catalog: &Catalog, id: Option<&str>) -> Result<()> {
    let live = Expr::unary(UnOp::IsNull, Expr::col(COL_RETIRED_AT));
    let filter = match id {
        Some(id) => live.and(Expr::col(COL_ID).eq(Expr::lit(id))),
        None => live,
    };
    let update = Update::new(
        PDF_SEAL_KEYS_TABLE,
        vec![Assignment::new(
            COL_RETIRED_AT.to_owned(),
            Expr::Lit(Value::Timestamp(Utc::now())),
        )],
    )
    .filter(filter);
    run(catalog, Statement::from(update)).await
}

async fn stored(catalog: &Catalog) -> Result<Vec<Stored>> {
    let select = Select::from(Source::table(PDF_SEAL_KEYS_TABLE));
    let found: Vec<Row> = catalog
        .primary(crate::INTERNAL_TABLES)
        .query(&Statement::from(select))
        .await?
        .try_collect()
        .await?;
    found.iter().map(from_row).collect()
}

fn from_row(row: &Row) -> Result<Stored> {
    let bad = |column: &str| Error::invalid(format!("{PDF_SEAL_KEYS_TABLE}.{column} is malformed"));
    let text = |column: &str| match row.get(column) {
        Some(Value::Text(t)) => Ok(t.clone()),
        _ => Err(bad(column)),
    };
    let pem = text(COL_CERTIFICATE)?;
    let chain = sc_pdf::pem_certificates(&pem)?;
    let origin = SealKeyOrigin::from_name(&text(COL_ORIGIN)?).ok_or_else(|| bad(COL_ORIGIN))?;
    let created_at = match row.get(COL_CREATED_AT) {
        Some(Value::Timestamp(t)) => *t,
        _ => return Err(bad(COL_CREATED_AT)),
    };
    let retired_at = match row.get(COL_RETIRED_AT) {
        Some(Value::Timestamp(t)) => Some(*t),
        Some(Value::Null) | None => None,
        _ => return Err(bad(COL_RETIRED_AT)),
    };
    let key = describe(&chain, &pem, origin, created_at, retired_at)?;
    Ok(Stored {
        key,
        chain,
        sealed: text(COL_PRIVATE_KEY)?,
    })
}

async fn run(catalog: &Catalog, statement: Statement) -> Result<()> {
    let _: Vec<Row> = catalog
        .primary(crate::INTERNAL_TABLES)
        .query(&statement)
        .await?
        .try_collect()
        .await?;
    Ok(())
}
