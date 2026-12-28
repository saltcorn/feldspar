//! The catalog's message bus (TODO-bus B0.5, TECHNICAL_DESIGN §8.1): one
//! [`Bus`] per process, a field of the installed services, so that what
//! publishes a hint needs only the catalog it already has.
//!
//! Without a bus installed everything here is a no-op: a process on its own
//! has nobody to tell, and the stored state is the record either way.

use std::sync::Arc;

use sc_bus::Bus;
use sc_error::Result;
use serde_json::Value as Json;

use crate::{Catalog, SharedTx};

impl sc_bus::OnCommit for SharedTx {
    fn on_commit(&self, callback: Box<dyn FnOnce() + Send>) {
        self.after_commit(callback);
    }
}

impl Catalog {
    /// Make the bus table if it is not there (the bootstrap's step), choose
    /// the driver `setting` gives on the primary database, and install it.
    /// Opens nothing until something [subscribes](Bus::subscribe).
    pub async fn install_bus(&self, setting: sc_bus::BusSetting) -> Result<Arc<Bus>> {
        sc_bus::ensure_table(self.primary_driver().as_ref()).await?;
        let bus = Arc::new(sc_bus::choose(self.primary_driver().clone(), setting)?);
        self.set_bus(Some(bus.clone()));
        Ok(bus)
    }

    /// Install the bus: `serve` and every command-line command, at start.
    pub fn set_bus(&self, bus: Option<Arc<Bus>>) {
        self.install(|services| services.bus = bus);
    }

    /// The bus, when one is installed.
    pub fn bus(&self) -> Option<Arc<Bus>> {
        self.service(|services| services.bus.clone()).ok().flatten()
    }

    /// Publish a hint of `topic` now, from a task of its own: a change made
    /// outside a transaction, already written. Nothing without a bus.
    ///
    /// An error is a hint that cannot be a message (over 1 KiB): the caller's
    /// bug, reported rather than lost.
    pub fn publish(&self, topic: &str, payload: Json) -> Result<()> {
        match self.bus() {
            Some(bus) => bus.publish_detached(topic, payload),
            None => Ok(()),
        }
    }

    /// [`publish`](Catalog::publish), logging rather than returning a hint
    /// that could not be sent: what a writer calls after its change is made,
    /// when the change must not fail for want of its hint (subscribers have a
    /// backstop).
    pub fn announce(&self, topic: &str, payload: Json) {
        if let Err(e) = self.publish(topic, payload) {
            sc_log::log_warn!("bus: a `{topic}` hint was not sent: {e}");
        }
    }

    /// Publish a hint of `topic` once `tx` commits, and never if it rolls
    /// back. Nothing without a bus.
    pub fn publish_after_commit(&self, tx: &SharedTx, topic: &str, payload: Json) -> Result<()> {
        match self.bus() {
            Some(bus) => bus.publish_after_commit(tx, topic, payload),
            None => Ok(()),
        }
    }
}
