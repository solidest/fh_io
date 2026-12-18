//! Optional safe-state interface (FR-08).
//!
//! The library never enters safe state automatically. Only an explicit
//! `enter_safe_state` call from the upper layer (e.g. FH execution node) may
//! apply the safe output.

use crate::error::IoError;
use crate::sample::Sample;

/// Safe-state contract for a channel.
pub trait SafeState {
    /// Returns the configured safe output sample, or `None` for input channels.
    fn safe_output(&self) -> Option<&Sample>;

    /// Applies the safe output explicitly. Returns `Closed` after close and
    /// `UnsupportedCapability` when the channel has no safe output action.
    fn enter_safe_state(&mut self) -> Result<(), IoError>;
}
