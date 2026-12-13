//! Each submission owns its event stream. Submit from a Tokio runtime.
#[cfg(feature = "mock")]
mod mock;
mod operation;
mod real;
use carryover_types::*;
#[cfg(feature = "mock")]
pub use mock::MockEngine;
use operation::{Operation, Operations};
pub use real::RealEngine;
use tokio::sync::mpsc::Receiver;

pub trait Engine: Send + Sync {
    /// Drop the receiver to stop execution before the next action.
    fn submit(&self, command: EngineCommand) -> Receiver<Event>;
}
