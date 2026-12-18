//! Benchmark-only reference implementations (`bench-support` feature).
//!
//! This module is compiled only with the non-default `bench-support` feature.
//! It returns the same `LoopbackChannel` implementation with its tracing gate
//! disabled so paired benchmarks isolate the no-subscriber tracing overhead
//! on the identical hot path (WP2-4).

use crate::channel::Channel;
use crate::clock::Clock;
use crate::config::ChannelConfig;
use crate::error::IoError;
use crate::sim::{sim_driver_caps, LoopbackChannel, LoopbackConfig};
use std::sync::Arc;

/// Builds a Loopback channel with tracing span/event emission disabled.
///
/// Intended only for paired benchmarking; production code must use
/// [`crate::SimDriver`] so the tracing baseline remains active.
pub fn reference_loopback_channel(
    cfg: &ChannelConfig,
    clock: Arc<dyn Clock>,
) -> Result<Box<dyn Channel>, IoError> {
    let driver_caps = sim_driver_caps();
    let mut channel = LoopbackChannel::open(cfg, clock, LoopbackConfig::new(), &driver_caps)?;
    channel.set_trace_enabled(false);
    Ok(Box::new(channel))
}
