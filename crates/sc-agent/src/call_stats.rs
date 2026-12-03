//! What a run measures about each of its tool calls, for profiling a run
//! (the run's page and its token profile).
//!
//! The provider reports tokens per model call, never per tool call, so the
//! token figures here are **estimates**: the text heuristic of
//! [`sc_llm::estimate`], calibrated by what the provider reported for the run's
//! requests. They are good enough to say which calls are heavy, not to bill.
//!
//! The stats are kept beside the transcript, by tool call id, and never reach
//! a request. A new measure is a new field with a serde default, so runs
//! stored before it still load.

use serde::{Deserialize, Serialize};

/// What one tool call cost and how its result was used.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallStats {
    /// The model call that asked for it.
    #[serde(default)]
    pub step: u32,
    /// How long the tool ran, in milliseconds, when the driver timed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
    /// The estimated tokens of the arguments the model wrote: part of its
    /// step's output.
    #[serde(default)]
    pub args_tokens: u64,
    /// The estimated tokens of the result as sent back, images included.
    #[serde(default)]
    pub result_tokens: u64,
    /// The model calls that read the result in full, the first one included.
    /// Each read it as input again; one that met it elided or summarised does
    /// not count.
    #[serde(default)]
    pub reads: u32,
}

impl CallStats {
    /// The estimated input tokens the result cost over the run: its size times
    /// the model calls that read it.
    pub fn read_tokens(&self) -> u64 {
        self.result_tokens.saturating_mul(u64::from(self.reads))
    }
}
