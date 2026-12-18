//! Driver factory trait (FR-01, FR-03).

use crate::caps::DriverCaps;
use crate::channel::Channel;
use crate::config::ChannelConfig;
use crate::error::IoError;

/// Factory for hardware or simulated channels.
///
/// Implementations are object-safe and must be `Send + Sync` so a single
/// driver instance can be shared by multiple threads opening channels.
pub trait Driver: Send + Sync {
    /// Unique driver name; must match the name used for registration.
    fn driver_name(&self) -> &str;

    /// Static driver capabilities.
    fn capabilities(&self) -> DriverCaps;

    /// Opens a channel matching `cfg` after validating capabilities.
    fn open(&self, cfg: &ChannelConfig) -> Result<Box<dyn Channel>, IoError>;
}
