//! Which driver a process uses (TODO-bus B0.4): the `bus` setting of
//! `feldspar.toml`.

use std::sync::Arc;

use sc_db::DatabaseDriver;
use sc_error::{Error, Result};

use crate::{Bus, DualDriver, InProcess, NotifyDriver, PollDriver, RedisDualDriver, RedisUrl};

/// The `bus` setting.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum BusSetting {
    /// PostgreSQL: `NOTIFY` with the polled table behind it. SQLite: the
    /// polled table.
    #[default]
    Auto,
    /// `NOTIFY` alone (PostgreSQL only).
    Notify,
    /// The polled table alone: PostgreSQL behind a pooler that cannot `LISTEN`.
    Poll,
    /// Redis publish/subscribe with the polled table behind it (TODO-bus
    /// B6.1), at the `redis_url` of the configuration file. Never `auto`'s
    /// choice.
    Redis(RedisUrl),
    /// No bus between processes: a change made elsewhere arrives at the next
    /// backstop re-read, as it did before there was a bus.
    Off,
}

impl BusSetting {
    /// Read the setting's spelling; `None` (unset) is `auto`. `redis_url` is
    /// the file's `redis_url`, which `redis` needs and nothing else reads.
    pub fn parse(value: Option<&str>, redis_url: Option<&str>) -> Result<BusSetting> {
        match value.map(str::trim) {
            None | Some("") | Some("auto") => Ok(BusSetting::Auto),
            Some("notify") => Ok(BusSetting::Notify),
            Some("poll") => Ok(BusSetting::Poll),
            Some("off") => Ok(BusSetting::Off),
            Some("redis") => match redis_url.map(str::trim).filter(|u| !u.is_empty()) {
                Some(url) => Ok(BusSetting::Redis(RedisUrl::parse(url)?)),
                None => Err(Error::config(
                    "bus = \"redis\" needs `redis_url = \"redis://…\"` in the same environment",
                )),
            },
            Some(other) => Err(Error::config(format!(
                "bus = \"{other}\" is not a bus: use \"auto\", \"notify\", \"poll\", \"redis\" \
                 or \"off\""
            ))),
        }
    }

    /// The spelling.
    pub fn as_str(&self) -> &'static str {
        match self {
            BusSetting::Auto => "auto",
            BusSetting::Notify => "notify",
            BusSetting::Poll => "poll",
            BusSetting::Redis(_) => "redis",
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
        BusSetting::Redis(url) => Bus::new(Arc::new(RedisDualDriver::new(db, url))),
        BusSetting::Auto if notify => Bus::new(Arc::new(DualDriver::new(db)?)),
        BusSetting::Auto => Bus::new(Arc::new(PollDriver::new(db))),
    })
}

/// How two processes on two drivers hear each other (TODO-bus B6.2): a node
/// whose `bus` differs from the others' is shown in `/health/ready`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Hearing {
    /// By `NOTIFY` or Redis, in milliseconds.
    AtOnce,
    /// Only by the polled table, within its interval (a second).
    ThroughTheTable,
    /// Not at all: a change made on one reaches the other at its backstop.
    Not,
}

/// Whether a driver named `name` ([`crate::BusStatus::driver`]) reads and
/// writes the table, and its fast route; `None` for a name it does not know.
fn routes(name: &str) -> Option<(bool, Option<&'static str>)> {
    Some(match name {
        "in-process" => (false, None),
        "poll" => (true, None),
        "notify" => (false, Some("notify")),
        "notify+poll" => (true, Some("notify")),
        "redis" => (false, Some("redis")),
        "redis+poll" => (true, Some("redis")),
        _ => return None,
    })
}

/// How processes on drivers `a` and `b` hear each other: each publishes on
/// every route it has and reads every one, so a route in common is enough.
/// `None` when either name is unknown (a newer release's driver).
pub fn hearing(a: &str, b: &str) -> Option<Hearing> {
    let (a_table, a_fast) = routes(a)?;
    let (b_table, b_fast) = routes(b)?;
    Some(match (a_fast, b_fast) {
        (Some(x), Some(y)) if x == y => Hearing::AtOnce,
        _ if a_table && b_table => Hearing::ThroughTheTable,
        _ => Hearing::Not,
    })
}

#[cfg(test)]
mod tests {
    use super::{Hearing, hearing};

    #[test]
    fn two_drivers_hear_each_other_by_a_route_in_common() {
        assert_eq!(hearing("notify+poll", "notify"), Some(Hearing::AtOnce));
        assert_eq!(hearing("redis+poll", "redis+poll"), Some(Hearing::AtOnce));
        assert_eq!(
            hearing("redis+poll", "notify+poll"),
            Some(Hearing::ThroughTheTable)
        );
        assert_eq!(
            hearing("poll", "notify+poll"),
            Some(Hearing::ThroughTheTable)
        );
        assert_eq!(hearing("poll", "notify"), Some(Hearing::Not));
        assert_eq!(hearing("redis", "notify+poll"), Some(Hearing::Not));
        assert_eq!(hearing("in-process", "in-process"), Some(Hearing::Not));
        assert_eq!(hearing("kafka", "poll"), None);
    }
}
