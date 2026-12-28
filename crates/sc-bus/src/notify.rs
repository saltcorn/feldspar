//! The PostgreSQL `LISTEN`/`NOTIFY` driver (TODO-bus B0.3), and the dual
//! driver that `auto` picks on PostgreSQL: `NOTIFY` with the polled table
//! behind it.
//!
//! The listening connection is one per process, outside the pool
//! ([`sc_db::DatabaseDriver::listen`]). When it drops the driver reconnects
//! with backoff, and after every reconnect it reports a resync: whatever was
//! sent while it was away is gone.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use sc_db::DatabaseDriver;
use sc_error::{Error, Result};
use sc_query::{Statement, TrustedSql, Value};

use crate::poll::{PollDriver, insert_statement};
use crate::{BusDriver, Hub, Message, Pump, spawn_pump};

/// The notification channel.
pub const CHANNEL: &str = "feldspar_bus";

/// The first wait before reconnecting, doubled up to [`MAX_BACKOFF`].
const FIRST_BACKOFF: Duration = Duration::from_millis(100);
const MAX_BACKOFF: Duration = Duration::from_secs(5);

fn notify_statement(message: &Message) -> Statement {
    Statement::raw(
        TrustedSql::composed("SELECT pg_notify($1, $2)".to_owned()),
        vec![
            Value::Text(CHANNEL.to_owned()),
            Value::Text(message.to_json()),
        ],
    )
}

/// Sends with `pg_notify`, receives on a listening connection of its own.
pub struct NotifyDriver {
    db: Arc<dyn DatabaseDriver>,
    hub: Arc<Hub>,
    pump: Pump,
    name: &'static str,
}

impl NotifyDriver {
    /// A driver over `db`, which must be able to
    /// [`listen`](DatabaseDriver::listen).
    pub fn new(db: Arc<dyn DatabaseDriver>) -> Result<NotifyDriver> {
        if !db.capabilities().listen_notify {
            return Err(Error::config(
                "the `notify` bus needs PostgreSQL: this database has no LISTEN/NOTIFY \
                 (use bus = \"poll\")",
            ));
        }
        Ok(NotifyDriver::with_hub(db, Hub::new(), "notify"))
    }

    fn with_hub(db: Arc<dyn DatabaseDriver>, hub: Arc<Hub>, name: &'static str) -> NotifyDriver {
        NotifyDriver {
            db,
            hub,
            pump: Pump::new(),
            name,
        }
    }

    fn start_listening(&self, resync_on_reconnect: bool) {
        let db = self.db.clone();
        let hub = self.hub.clone();
        let name = self.name;
        self.pump
            .start_once(|| spawn_pump(listen_loop(db, hub, name, resync_on_reconnect)));
    }
}

#[async_trait]
impl BusDriver for NotifyDriver {
    fn name(&self) -> &'static str {
        self.name
    }

    async fn publish(&self, message: &Message) -> Result<()> {
        self.db
            .query(&notify_statement(message))
            .await?
            .try_collect()
            .await?;
        Ok(())
    }

    fn start(&self) {
        self.start_listening(true);
    }

    fn hub(&self) -> &Arc<Hub> {
        &self.hub
    }
}

async fn listen_loop(
    db: Arc<dyn DatabaseDriver>,
    hub: Arc<Hub>,
    name: &'static str,
    resync_on_reconnect: bool,
) {
    let mut backoff = FIRST_BACKOFF;
    let mut first = true;
    let mut warned = false;
    loop {
        match db.listen(CHANNEL).await {
            Ok(Some(mut notes)) => {
                hub.set_connected(true);
                backoff = FIRST_BACKOFF;
                if std::mem::take(&mut warned) {
                    sc_log::log_info!("bus: the listening connection is back");
                }
                if !first && resync_on_reconnect {
                    hub.resync(name, "the listening connection reconnected");
                }
                first = false;
                while let Some(payload) = notes.next().await {
                    if let Some(message) = Message::from_json(&payload) {
                        hub.deliver(message);
                    }
                }
                hub.set_connected(false);
                sc_log::log_warn!("bus: the listening connection closed; reconnecting");
                warned = true;
            }
            Ok(None) => {
                sc_log::log_warn!(
                    "bus: this database driver cannot listen; NOTIFY messages are not received"
                );
                hub.set_connected(false);
                return;
            }
            Err(e) => {
                hub.set_connected(false);
                if !warned {
                    sc_log::log_warn!("bus: cannot open the listening connection: {e}");
                    warned = true;
                }
                first = false;
            }
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

/// `NOTIFY` with the polled table behind it: a message goes to both, in one
/// transaction, and arrives by whichever is first; the second copy is dropped
/// by id. While the listening connection is down the table still delivers,
/// within its poll interval.
pub struct DualDriver {
    db: Arc<dyn DatabaseDriver>,
    hub: Arc<Hub>,
    notify: NotifyDriver,
    poll: PollDriver,
}

impl DualDriver {
    /// Both drivers over `db`.
    pub fn new(db: Arc<dyn DatabaseDriver>) -> Result<DualDriver> {
        if !db.capabilities().listen_notify {
            return Err(Error::config(
                "the `notify` bus needs PostgreSQL: this database has no LISTEN/NOTIFY",
            ));
        }
        let hub = Hub::new();
        Ok(DualDriver {
            notify: NotifyDriver::with_hub(db.clone(), hub.clone(), "notify+poll"),
            poll: PollDriver::with_hub(db.clone(), hub.clone()),
            db,
            hub,
        })
    }

    /// Poll the table every `interval` instead of the default.
    pub fn with_poll_interval(mut self, interval: Duration) -> DualDriver {
        self.poll = self.poll.with_interval(interval);
        self
    }
}

#[async_trait]
impl BusDriver for DualDriver {
    fn name(&self) -> &'static str {
        "notify+poll"
    }

    async fn publish(&self, message: &Message) -> Result<()> {
        // One transaction: the row and the notification commit together, and
        // the notification is sent at the commit.
        let mut tx = self.db.begin().await?;
        let result = async {
            tx.query(&insert_statement(false, message))
                .await?
                .try_collect()
                .await?;
            tx.query(&notify_statement(message))
                .await?
                .try_collect()
                .await?;
            Ok::<_, Error>(())
        }
        .await;
        match result {
            Ok(()) => tx.commit().await,
            Err(e) => {
                sc_db::abandon(tx).await;
                Err(e)
            }
        }
    }

    fn start(&self) {
        // The table covers what a reconnect missed, so the reconnect itself is
        // no reason to re-read everything; a gap in the table still is.
        self.notify.start_listening(false);
        self.poll.start_reading("notify+poll");
    }

    fn hub(&self) -> &Arc<Hub> {
        &self.hub
    }
}
