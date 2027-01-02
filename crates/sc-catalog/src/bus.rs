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

    /// Make `_fd_leases` if it is not there (the bootstrap's step) and install
    /// the leases this process takes, as a new holder (TODO-bus B3.1).
    pub async fn install_leases(&self) -> Result<Arc<sc_bus::Leases>> {
        sc_bus::ensure_leases_table(self.primary_driver().as_ref()).await?;
        let leases = Arc::new(sc_bus::Leases::new(
            self.primary_driver().clone(),
            sc_bus::holder_id(),
        ));
        self.set_leases(Some(leases.clone()));
        Ok(leases)
    }

    /// Make `_fd_live_outbox` and `_fd_nodes` if they are not there (the
    /// bootstrap's step), start this server's outbox on the bus and install it
    /// (TODO-bus B5.1). What `serve` calls: a command that serves no pages has
    /// no subscribers to relay for, and is not a node.
    ///
    /// Needs the bus installed first: the node's id is the bus's origin.
    pub async fn install_live_outbox(&self) -> Result<Arc<sc_bus::LiveOutbox>> {
        let bus = self.bus().ok_or_else(|| {
            sc_error::Error::invalid("the live outbox needs the bus installed first")
        })?;
        self.ensure_live_outbox_tables().await?;
        let outbox = sc_bus::LiveOutbox::start(self.primary_driver().clone(), bus);
        self.set_live_outbox(Some(outbox.clone()));
        Ok(outbox)
    }

    /// Make `_fd_live_outbox` and `_fd_nodes` if they are not there: the
    /// bootstrap's step, for every command.
    pub async fn ensure_live_outbox_tables(&self) -> Result<()> {
        sc_bus::ensure_outbox_tables(self.primary_driver().as_ref()).await
    }

    /// Install the outbox (or remove it with `None`).
    pub fn set_live_outbox(&self, outbox: Option<Arc<sc_bus::LiveOutbox>>) {
        self.install(|services| services.live_outbox = outbox);
    }

    /// The outbox, when this process is a server with one.
    pub fn live_outbox(&self) -> Option<Arc<sc_bus::LiveOutbox>> {
        self.service(|services| services.live_outbox.clone())
            .ok()
            .flatten()
    }

    /// Install the leases (or remove them with `None`).
    pub fn set_leases(&self, leases: Option<Arc<sc_bus::Leases>>) {
        self.install(|services| services.leases = leases);
    }

    /// The leases, when they are installed. Without them a job runs here
    /// whoever else might run it: a single server.
    pub fn leases(&self) -> Option<Arc<sc_bus::Leases>> {
        self.service(|services| services.leases.clone())
            .ok()
            .flatten()
    }

    /// Run `work` holding the lease `name` for `ttl`, renewed while it runs
    /// (TODO-bus §4). `None` when another node holds it. Without leases
    /// installed the work always runs: a single server.
    ///
    /// A lease that cannot be claimed because the database failed is an
    /// error, and the work does not run: the job runs at the next chance.
    pub async fn with_lease<T>(
        &self,
        name: &str,
        ttl: std::time::Duration,
        work: impl std::future::Future<Output = T>,
    ) -> Result<Option<T>> {
        match self.leases() {
            Some(leases) => leases.hold(name, ttl, work).await,
            None => Ok(Some(work.await)),
        }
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
