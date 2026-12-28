//! The in-process driver: a broadcast channel, reaching this process only.

use std::sync::Arc;

use async_trait::async_trait;
use sc_error::Result;

use crate::{BusDriver, Hub, Message};

/// Delivers a message to every subscription of this process, and nowhere
/// else.
pub struct InProcess {
    hub: Arc<Hub>,
}

impl InProcess {
    /// A driver of its own.
    pub fn new() -> InProcess {
        let hub = Hub::new();
        hub.set_connected(true);
        InProcess { hub }
    }
}

impl Default for InProcess {
    fn default() -> Self {
        InProcess::new()
    }
}

#[async_trait]
impl BusDriver for InProcess {
    fn name(&self) -> &'static str {
        "in-process"
    }

    async fn publish(&self, message: &Message) -> Result<()> {
        self.hub.deliver(message.clone());
        Ok(())
    }

    fn hub(&self) -> &Arc<Hub> {
        &self.hub
    }
}
