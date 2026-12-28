//! The installation's key for the pseudonyms security events name people by
//! (TODO-security-monitoring SM1.2, decision D7).
//!
//! An event says `"account": "h:5b1e…"`, never an email: what people type into
//! an email box is sometimes their password. The pseudonym is an HMAC under a
//! key that is this installation's alone, made on first use and kept in
//! `_fd_config`. A backup carries none of `_fd_config` but its `ssl` section, so
//! the key stays with the installation, and a restored copy elsewhere makes its
//! own: the same person gets a different pseudonym on another installation,
//! and a log shipped off the host cannot be joined with another one's.
//!
//! `feldspar user find PSEUDONYM` turns one back into a user, by computing the
//! pseudonym of every user, for an operator holding the database.

use sc_catalog::Catalog;
use sc_error::{Error, Result};
use sc_types::{BasicType, FormField};
use serde_json::Value as Json;

use crate::defs::ConfigDef;

/// The `_fd_config` key the pseudonym key is stored under, as hex.
pub const PSEUDONYM_KEY: &str = "security_event_pseudonym_key";

/// The key's declaration, for [`crate::internal_defs`]: secret, so Settings
/// shows it masked.
pub fn pseudonym_key_def() -> ConfigDef {
    ConfigDef::new(
        FormField::new(PSEUDONYM_KEY, BasicType::Text)
            .label("Key for the pseudonyms in security events")
            .secret(),
    )
}

/// The installation's pseudonym key, made and stored if there is none yet.
///
/// Two nodes starting together against a new database may each make one; the
/// later write wins and the other node reads it at its next start. The only
/// cost is that the first node's early events name people under a key no
/// longer stored, which `user find` then cannot reverse.
pub async fn pseudonym_key(catalog: &Catalog) -> Result<Vec<u8>> {
    if let Some(Json::String(hex)) = crate::stored_config(catalog, PSEUDONYM_KEY).await? {
        if let Some(key) = from_hex(&hex) {
            return Ok(key);
        }
    }
    let key = sc_events::new_pseudonym_key();
    crate::set_config(catalog, PSEUDONYM_KEY, Json::String(to_hex(&key))).await?;
    Ok(key)
}

/// Read or make the key, and make it this process's ([`sc_events::set_pseudonym_key`]).
pub async fn apply_pseudonym_key(catalog: &Catalog) -> Result<()> {
    let key = pseudonym_key(catalog).await?;
    sc_events::set_pseudonym_key(key);
    Ok(())
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(hex: &str) -> Option<Vec<u8>> {
    if hex.len() % 2 != 0 || hex.len() < 32 {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect()
}

/// Refuse a pseudonym that is not one: `h:` and 32 hex digits.
pub fn check_pseudonym(text: &str) -> Result<&str> {
    let hex = text.strip_prefix("h:").unwrap_or("");
    if hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(text)
    } else {
        Err(Error::invalid(format!(
            "`{text}` is not a pseudonym: one is `h:` and 32 hex digits, as a security event's \
             `account` field shows it"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_round_trips_through_hex() {
        let key = sc_events::new_pseudonym_key();
        assert_eq!(from_hex(&to_hex(&key)), Some(key));
        assert_eq!(from_hex("abc"), None);
        assert_eq!(from_hex("zz"), None);
    }

    #[test]
    fn a_pseudonym_is_checked_for_shape() {
        assert!(check_pseudonym("h:0123456789abcdef0123456789abcdef").is_ok());
        assert!(check_pseudonym("ann@example.com").is_err());
        assert!(check_pseudonym("h:0123").is_err());
    }
}
