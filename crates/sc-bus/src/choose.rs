//! Which driver a process uses (TODO-bus B0.4): the `bus` setting of
//! `feldspar.toml`.

use std::sync::Arc;

use sc_db::DatabaseDriver;
use sc_error::{Error, Result};

use crate::{Bus, DualDriver, InProcess, NotifyDriver, PollDriver};

/// The `bus` setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BusSetting {
    /// PostgreSQL: `NOTIFY` with the polled table behind it. SQLite: the
    /// polled table.
    #[default]
    Auto,
    /// `NOTIFY` alone (PostgreSQL only).
    Notify,
    /// The polled table alone: PostgreSQL behind a pooler that cannot `LISTEN`.
    Poll,
    /// No bus between processes: a change made elsewhere arrives at the next
    /// backstop re-read, as it did before there was a bus.
    Off,
}

impl BusSetting {
    /// Read the setting's spelling; `None` (unset) is `auto`.
    pub fn parse(value: Option<&str>) -> Result<BusSetting> {
        match value.map(str::trim) {
            None | Some("") | Some("auto") => Ok(BusSetting::Auto),
            Some("notify") => Ok(BusSetting::Notify),
            Some("poll") => Ok(BusSetting::Poll),
            Some("off") => Ok(BusSetting::Off),
            Some(other) => Err(Error::config(format!(
                "bus = \"{other}\" is not a bus: use \"auto\", \"notify\", \"poll\" or \"off\""
            ))),
        }
    }

    /// The spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            BusSetting::Auto => "auto",
            BusSetting::Notify => "notify",
            BusSetting::Poll => "poll",
            BusSetting::Off => "off",
        }
    }
}

/// The bus `setting` gives on `db`. The table the polled drivers read is made
/// by the bootstrap ([`crate::ensure_table`]).
pub fn choose(db: Arc<dyn DatabaseDriver>, setting: BusSetting) -> Result<Bus> {
    let notify = db.capabilities().listen_notify;
    Ok(match setting {
        BusSetting::Off => Bus::new(Arc::new(InProcess::new())),
        BusSetting::Poll => Bus::new(Arc::new(PollDriver::new(db))),
        BusSetting::Notify => Bus::new(Arc::new(NotifyDriver::new(db)?)),
        BusSetting::Auto if notify => Bus::new(Arc::new(DualDriver::new(db)?)),
        BusSetting::Auto => Bus::new(Arc::new(PollDriver::new(db))),
    })
}
