//! Unified tracing baseline (FastHIL ARCHITECTURE §8.11, FR-10, NFR-08).
//!
//! Spans are named `fh_io.driver` and `fh_io.channel`; every span and event
//! carries `fh.trace_id` (32 lowercase hex), `fh.span_id` (16 lowercase hex),
//! `fh.parent_span_id` (16 lowercase hex, zeros when absent) and
//! `fh.trace_flags` (u8). Trace identifiers and formatting reuse
//! `fh_data 0.4.1` helpers; this module never installs a subscriber and never
//! writes to stdout/stderr.

use crate::error::IoError;
use ::tracing as tr;
use std::cell::Cell;
use std::str;

pub use fh_data::{format_span_id, format_trace_id, random_span_id, random_trace_id, TraceContext};

/// Trace flag bit: sampled.
const TRACE_FLAG_SAMPLED: u8 = 0x01;

#[derive(Clone, Copy)]
struct TraceIdentity {
    trace_id: u128,
    span_id: u64,
    parent_span_id: Option<u64>,
    trace_flags: u8,
}

thread_local! {
    static CURRENT: Cell<Option<TraceIdentity>> = const { Cell::new(None) };
}

fn current_identity() -> Option<TraceIdentity> {
    CURRENT.try_with(|c| c.get()).ok().flatten()
}

fn set_current_identity(identity: Option<TraceIdentity>) {
    let _ = CURRENT.try_with(|c| c.set(identity));
}

/// Returns the active trace context on this thread, if any.
pub fn current_trace_context() -> Option<TraceContext> {
    current_identity().map(|id| TraceContext {
        trace_id: id.trace_id,
        span_id: id.span_id,
        trace_flags: id.trace_flags,
    })
}

/// Runs `f` with an explicit parent trace context active on this thread and
/// synchronises `fh_data`'s context so nested `fh_data` spans inherit it.
pub fn with_trace_context<R>(ctx: TraceContext, f: impl FnOnce() -> R) -> R {
    let normalized = TraceContext::new(ctx.trace_id, ctx.span_id, ctx.trace_flags);
    struct Restore(Option<TraceIdentity>);
    impl Drop for Restore {
        fn drop(&mut self) {
            set_current_identity(self.0);
        }
    }
    let prev = current_identity();
    let _restore = Restore(prev);
    set_current_identity(Some(TraceIdentity {
        trace_id: normalized.trace_id,
        span_id: normalized.span_id,
        parent_span_id: None,
        trace_flags: normalized.trace_flags,
    }));
    fh_data::with_trace_context(normalized, f)
}

struct SpanFields {
    trace_id_buf: [u8; 32],
    span_id_buf: [u8; 16],
    parent_buf: [u8; 16],
    trace_flags: u8,
    new_identity: TraceIdentity,
    prev: Option<TraceIdentity>,
}

impl SpanFields {
    fn new() -> Self {
        let prev = current_identity();
        let (trace_id, parent, trace_flags) = match prev {
            Some(p) => (p.trace_id, Some(p.span_id), p.trace_flags),
            None => (random_trace_id(), None, TRACE_FLAG_SAMPLED),
        };
        let span_id = random_span_id();
        let trace_id_buf = format_trace_id(trace_id);
        let span_id_buf = format_span_id(span_id);
        let parent_buf = match parent {
            Some(id) => format_span_id(id),
            None => [b'0'; 16],
        };
        SpanFields {
            trace_id_buf,
            span_id_buf,
            parent_buf,
            trace_flags,
            new_identity: TraceIdentity {
                trace_id,
                span_id,
                parent_span_id: parent,
                trace_flags,
            },
            prev,
        }
    }

    fn trace_id_str(&self) -> &str {
        str::from_utf8(&self.trace_id_buf).unwrap_or("")
    }

    fn span_id_str(&self) -> &str {
        str::from_utf8(&self.span_id_buf).unwrap_or("")
    }

    fn parent_str(&self) -> &str {
        str::from_utf8(&self.parent_buf).unwrap_or("")
    }
}

/// Guard for an entered tracing span; restores the previous trace context on
/// drop. When no subscriber enables the span level, `None` is returned and no
/// allocation occurs.
pub struct SpanGuard {
    entered: Option<tr::span::EnteredSpan>,
    prev: Option<TraceIdentity>,
    ctx: TraceContext,
}

impl SpanGuard {
    fn enter(fields: SpanFields, span: tr::Span) -> SpanGuard {
        let prev = fields.prev;
        let ctx = TraceContext {
            trace_id: fields.new_identity.trace_id,
            span_id: fields.new_identity.span_id,
            trace_flags: fields.new_identity.trace_flags,
        };
        let entered = span.entered();
        set_current_identity(Some(fields.new_identity));
        SpanGuard {
            entered: Some(entered),
            prev,
            ctx,
        }
    }

    /// Active trace context of this span.
    pub fn context(&self) -> TraceContext {
        self.ctx
    }
}

impl Drop for SpanGuard {
    fn drop(&mut self) {
        if let Some(entered) = self.entered.take() {
            drop(entered);
        }
        set_current_identity(self.prev);
    }
}

/// Starts an `fh_io.driver` span at `info` level.
#[inline]
pub fn driver_span(driver_name: &str, operation: &'static str) -> Option<SpanGuard> {
    if !tr::span_enabled!(tr::Level::INFO) {
        return None;
    }
    driver_span_slow(driver_name, operation)
}

#[cold]
#[inline(never)]
fn driver_span_slow(driver_name: &str, operation: &'static str) -> Option<SpanGuard> {
    let fields = SpanFields::new();
    let tid = fields.trace_id_str();
    let sid = fields.span_id_str();
    let pid = fields.parent_str();
    let span = tr::span!(
        target: "fh_io",
        tr::Level::INFO,
        "fh_io.driver",
        fh.trace_id = tid,
        fh.span_id = sid,
        fh.parent_span_id = pid,
        fh.trace_flags = fields.trace_flags,
        driver.name = driver_name,
        operation = operation,
    );
    if span.is_disabled() {
        return None;
    }
    Some(SpanGuard::enter(fields, span))
}

/// Starts an `fh_io.channel` lifecycle span (`info`) for open/close/safe_state.
#[inline]
pub fn channel_lifecycle_span(
    driver_name: &str,
    channel: &str,
    kind: &'static str,
    operation: &'static str,
) -> Option<SpanGuard> {
    if !tr::span_enabled!(tr::Level::INFO) {
        return None;
    }
    channel_lifecycle_span_slow(driver_name, channel, kind, operation)
}

#[cold]
#[inline(never)]
fn channel_lifecycle_span_slow(
    driver_name: &str,
    channel: &str,
    kind: &'static str,
    operation: &'static str,
) -> Option<SpanGuard> {
    let fields = SpanFields::new();
    let tid = fields.trace_id_str();
    let sid = fields.span_id_str();
    let pid = fields.parent_str();
    let span = tr::span!(
        target: "fh_io",
        tr::Level::INFO,
        "fh_io.channel",
        fh.trace_id = tid,
        fh.span_id = sid,
        fh.parent_span_id = pid,
        fh.trace_flags = fields.trace_flags,
        driver.name = driver_name,
        channel.id = channel,
        channel.kind = kind,
        operation = operation,
    );
    if span.is_disabled() {
        return None;
    }
    Some(SpanGuard::enter(fields, span))
}

/// Starts the hot-path `fh_io.channel` span at `trace` level. Returns `None`
/// without allocating when the `trace` level is disabled/unsubscribed.
#[inline(always)]
pub fn channel_trace_span(
    driver_name: &str,
    channel: &str,
    kind: &'static str,
    operation: &'static str,
) -> Option<SpanGuard> {
    if !tr::span_enabled!(tr::Level::TRACE) {
        return None;
    }
    channel_trace_span_slow(driver_name, channel, kind, operation)
}

#[cold]
#[inline(never)]
fn channel_trace_span_slow(
    driver_name: &str,
    channel: &str,
    kind: &'static str,
    operation: &'static str,
) -> Option<SpanGuard> {
    let fields = SpanFields::new();
    let tid = fields.trace_id_str();
    let sid = fields.span_id_str();
    let pid = fields.parent_str();
    let span = tr::span!(
        target: "fh_io",
        tr::Level::TRACE,
        "fh_io.channel",
        fh.trace_id = tid,
        fh.span_id = sid,
        fh.parent_span_id = pid,
        fh.trace_flags = fields.trace_flags,
        driver.name = driver_name,
        channel.id = channel,
        channel.kind = kind,
        operation = operation,
    );
    if span.is_disabled() {
        return None;
    }
    Some(SpanGuard::enter(fields, span))
}

struct EventFields {
    trace_id_buf: [u8; 32],
    span_id_buf: [u8; 16],
    parent_buf: [u8; 16],
    trace_flags: u8,
}

impl EventFields {
    fn new() -> Self {
        let identity = current_identity();
        let (trace_id, span_id, parent, trace_flags) = match identity {
            Some(id) => (
                id.trace_id,
                id.span_id,
                id.parent_span_id.unwrap_or(0),
                id.trace_flags,
            ),
            None => (random_trace_id(), random_span_id(), 0, TRACE_FLAG_SAMPLED),
        };
        EventFields {
            trace_id_buf: format_trace_id(trace_id),
            span_id_buf: format_span_id(span_id),
            parent_buf: format_span_id(parent),
            trace_flags,
        }
    }

    fn trace_id_str(&self) -> &str {
        str::from_utf8(&self.trace_id_buf).unwrap_or("")
    }

    fn span_id_str(&self) -> &str {
        str::from_utf8(&self.span_id_buf).unwrap_or("")
    }

    fn parent_str(&self) -> &str {
        str::from_utf8(&self.parent_buf).unwrap_or("")
    }
}

/// Emits the `driver.register` debug event.
pub fn emit_driver_register(driver_name: &str) {
    if !tr::event_enabled!(target: "fh_io", tr::Level::DEBUG) {
        return;
    }
    emit_driver_register_slow(driver_name);
}

#[cold]
#[inline(never)]
fn emit_driver_register_slow(driver_name: &str) {
    let fields = EventFields::new();
    let tid = fields.trace_id_str();
    let sid = fields.span_id_str();
    let pid = fields.parent_str();
    tr::event!(
        name: "driver.register",
        target: "fh_io",
        tr::Level::DEBUG,
        {
            fh.trace_id = tid,
            fh.span_id = sid,
            fh.parent_span_id = pid,
            fh.trace_flags = fields.trace_flags,
            driver.name = driver_name,
        }
    );
}

/// Emits the `channel.open` info event.
pub fn emit_channel_open(driver_name: &str, channel: &str, kind: &'static str) {
    if !tr::event_enabled!(target: "fh_io", tr::Level::INFO) {
        return;
    }
    emit_channel_open_slow(driver_name, channel, kind);
}

#[cold]
#[inline(never)]
fn emit_channel_open_slow(driver_name: &str, channel: &str, kind: &'static str) {
    let fields = EventFields::new();
    let tid = fields.trace_id_str();
    let sid = fields.span_id_str();
    let pid = fields.parent_str();
    tr::event!(
        name: "channel.open",
        target: "fh_io",
        tr::Level::INFO,
        {
            fh.trace_id = tid,
            fh.span_id = sid,
            fh.parent_span_id = pid,
            fh.trace_flags = fields.trace_flags,
            driver.name = driver_name,
            channel.id = channel,
            channel.kind = kind,
        }
    );
}

/// Emits the `channel.close` info event.
pub fn emit_channel_close(driver_name: &str, channel: &str, kind: &'static str) {
    if !tr::event_enabled!(target: "fh_io", tr::Level::INFO) {
        return;
    }
    emit_channel_close_slow(driver_name, channel, kind);
}

#[cold]
#[inline(never)]
fn emit_channel_close_slow(driver_name: &str, channel: &str, kind: &'static str) {
    let fields = EventFields::new();
    let tid = fields.trace_id_str();
    let sid = fields.span_id_str();
    let pid = fields.parent_str();
    tr::event!(
        name: "channel.close",
        target: "fh_io",
        tr::Level::INFO,
        {
            fh.trace_id = tid,
            fh.span_id = sid,
            fh.parent_span_id = pid,
            fh.trace_flags = fields.trace_flags,
            driver.name = driver_name,
            channel.id = channel,
            channel.kind = kind,
        }
    );
}

/// Emits the `safe_state.applied` info event after an explicit safe-state call.
pub fn emit_safe_state_applied(driver_name: &str, channel: &str) {
    if !tr::event_enabled!(target: "fh_io", tr::Level::INFO) {
        return;
    }
    emit_safe_state_applied_slow(driver_name, channel);
}

#[cold]
#[inline(never)]
fn emit_safe_state_applied_slow(driver_name: &str, channel: &str) {
    let fields = EventFields::new();
    let tid = fields.trace_id_str();
    let sid = fields.span_id_str();
    let pid = fields.parent_str();
    tr::event!(
        name: "safe_state.applied",
        target: "fh_io",
        tr::Level::INFO,
        {
            fh.trace_id = tid,
            fh.span_id = sid,
            fh.parent_span_id = pid,
            fh.trace_flags = fields.trace_flags,
            driver.name = driver_name,
            channel.id = channel,
        }
    );
}

/// Emits the `capability.mismatch` warn event.
#[allow(clippy::too_many_arguments)]
pub fn emit_capability_mismatch(
    driver_name: &str,
    channel: &str,
    capability: &str,
    expected: &str,
    actual: &str,
) {
    if !tr::event_enabled!(target: "fh_io", tr::Level::WARN) {
        return;
    }
    emit_capability_mismatch_slow(driver_name, channel, capability, expected, actual);
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn emit_capability_mismatch_slow(
    driver_name: &str,
    channel: &str,
    capability: &str,
    expected: &str,
    actual: &str,
) {
    let fields = EventFields::new();
    let tid = fields.trace_id_str();
    let sid = fields.span_id_str();
    let pid = fields.parent_str();
    tr::event!(
        name: "capability.mismatch",
        target: "fh_io",
        tr::Level::WARN,
        {
            fh.trace_id = tid,
            fh.span_id = sid,
            fh.parent_span_id = pid,
            fh.trace_flags = fields.trace_flags,
            driver.name = driver_name,
            channel.id = channel,
            capability = capability,
            expected = expected,
            actual = actual,
        }
    );
}

#[inline]
fn is_warn_error(err: &IoError) -> bool {
    use crate::error::ErrorKind;
    matches!(
        err.kind(),
        ErrorKind::Timeout | ErrorKind::UnsupportedCapability
    )
}

/// Emits the `channel.error` event with the full `fh.*` field contract.
/// Emits at `warn` for `Timeout`/`UnsupportedCapability`, `error` otherwise.
pub fn emit_channel_error(driver_name: &str, channel: &str, err: &IoError) {
    let warn = is_warn_error(err);
    if warn {
        if !tr::event_enabled!(target: "fh_io", tr::Level::WARN) {
            return;
        }
    } else if !tr::event_enabled!(target: "fh_io", tr::Level::ERROR) {
        return;
    }
    emit_channel_error_slow(warn, driver_name, channel, err);
}

#[cold]
#[inline(never)]
fn emit_channel_error_slow(warn: bool, driver_name: &str, channel: &str, err: &IoError) {
    let fields = EventFields::new();
    let tid = fields.trace_id_str();
    let sid = fields.span_id_str();
    let pid = fields.parent_str();
    let code = err.code().as_u16();
    let kind = err.kind().as_str();
    let operation = err.operation();
    match (warn, err.raw_code()) {
        (true, Some(raw)) => emit_error_fields_warn(
            tid,
            sid,
            pid,
            fields.trace_flags,
            code,
            kind,
            operation,
            driver_name,
            channel,
            raw,
        ),
        (true, None) => emit_error_fields_warn_no_raw(
            tid,
            sid,
            pid,
            fields.trace_flags,
            code,
            kind,
            operation,
            driver_name,
            channel,
        ),
        (false, Some(raw)) => emit_error_fields_error(
            tid,
            sid,
            pid,
            fields.trace_flags,
            code,
            kind,
            operation,
            driver_name,
            channel,
            raw,
        ),
        (false, None) => emit_error_fields_error_no_raw(
            tid,
            sid,
            pid,
            fields.trace_flags,
            code,
            kind,
            operation,
            driver_name,
            channel,
        ),
    }
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn emit_error_fields_warn(
    tid: &str,
    sid: &str,
    pid: &str,
    flags: u8,
    code: u16,
    kind: &str,
    operation: &'static str,
    driver_name: &str,
    channel: &str,
    raw: i32,
) {
    tr::event!(
        name: "channel.error",
        target: "fh_io",
        tr::Level::WARN,
        {
            fh.trace_id = tid,
            fh.span_id = sid,
            fh.parent_span_id = pid,
            fh.trace_flags = flags,
            error.code = code,
            error.kind = kind,
            operation = operation,
            driver.name = driver_name,
            channel.id = channel,
            raw_code = raw,
        }
    );
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn emit_error_fields_warn_no_raw(
    tid: &str,
    sid: &str,
    pid: &str,
    flags: u8,
    code: u16,
    kind: &str,
    operation: &'static str,
    driver_name: &str,
    channel: &str,
) {
    tr::event!(
        name: "channel.error",
        target: "fh_io",
        tr::Level::WARN,
        {
            fh.trace_id = tid,
            fh.span_id = sid,
            fh.parent_span_id = pid,
            fh.trace_flags = flags,
            error.code = code,
            error.kind = kind,
            operation = operation,
            driver.name = driver_name,
            channel.id = channel,
        }
    );
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn emit_error_fields_error(
    tid: &str,
    sid: &str,
    pid: &str,
    flags: u8,
    code: u16,
    kind: &str,
    operation: &'static str,
    driver_name: &str,
    channel: &str,
    raw: i32,
) {
    tr::event!(
        name: "channel.error",
        target: "fh_io",
        tr::Level::ERROR,
        {
            fh.trace_id = tid,
            fh.span_id = sid,
            fh.parent_span_id = pid,
            fh.trace_flags = flags,
            error.code = code,
            error.kind = kind,
            operation = operation,
            driver.name = driver_name,
            channel.id = channel,
            raw_code = raw,
        }
    );
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn emit_error_fields_error_no_raw(
    tid: &str,
    sid: &str,
    pid: &str,
    flags: u8,
    code: u16,
    kind: &str,
    operation: &'static str,
    driver_name: &str,
    channel: &str,
) {
    tr::event!(
        name: "channel.error",
        target: "fh_io",
        tr::Level::ERROR,
        {
            fh.trace_id = tid,
            fh.span_id = sid,
            fh.parent_span_id = pid,
            fh.trace_flags = flags,
            error.code = code,
            error.kind = kind,
            operation = operation,
            driver.name = driver_name,
            channel.id = channel,
        }
    );
}

/// Emits the `driver.error` event for errors returned by a driver.
pub fn emit_driver_error(driver_name: &str, channel: &str, err: &IoError) {
    if !tr::event_enabled!(target: "fh_io", tr::Level::ERROR) {
        return;
    }
    emit_driver_error_slow(driver_name, channel, err);
}

#[cold]
#[inline(never)]
fn emit_driver_error_slow(driver_name: &str, channel: &str, err: &IoError) {
    let fields = EventFields::new();
    let tid = fields.trace_id_str();
    let sid = fields.span_id_str();
    let pid = fields.parent_str();
    let code = err.code().as_u16();
    let kind = err.kind().as_str();
    let operation = err.operation();
    match err.raw_code() {
        Some(raw) => emit_driver_error_fields(
            tid,
            sid,
            pid,
            fields.trace_flags,
            code,
            kind,
            operation,
            driver_name,
            channel,
            raw,
        ),
        None => emit_driver_error_fields_no_raw(
            tid,
            sid,
            pid,
            fields.trace_flags,
            code,
            kind,
            operation,
            driver_name,
            channel,
        ),
    }
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn emit_driver_error_fields(
    tid: &str,
    sid: &str,
    pid: &str,
    flags: u8,
    code: u16,
    kind: &str,
    operation: &'static str,
    driver_name: &str,
    channel: &str,
    raw: i32,
) {
    tr::event!(
        name: "driver.error",
        target: "fh_io",
        tr::Level::ERROR,
        {
            fh.trace_id = tid,
            fh.span_id = sid,
            fh.parent_span_id = pid,
            fh.trace_flags = flags,
            error.code = code,
            error.kind = kind,
            operation = operation,
            driver.name = driver_name,
            channel.id = channel,
            raw_code = raw,
        }
    );
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn emit_driver_error_fields_no_raw(
    tid: &str,
    sid: &str,
    pid: &str,
    flags: u8,
    code: u16,
    kind: &str,
    operation: &'static str,
    driver_name: &str,
    channel: &str,
) {
    tr::event!(
        name: "driver.error",
        target: "fh_io",
        tr::Level::ERROR,
        {
            fh.trace_id = tid,
            fh.span_id = sid,
            fh.parent_span_id = pid,
            fh.trace_flags = flags,
            error.code = code,
            error.kind = kind,
            operation = operation,
            driver.name = driver_name,
            channel.id = channel,
        }
    );
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn context_roundtrip_and_nesting() {
        let ctx = TraceContext::new(0x1234, 0x5678, 1);
        with_trace_context(ctx, || {
            assert_eq!(current_trace_context(), Some(ctx));
        });
        assert_eq!(current_trace_context(), None);
    }

    #[test]
    fn no_subscriber_spans_and_events_are_noops() {
        assert!(driver_span("sim", "open").is_none());
        assert!(channel_lifecycle_span("sim", "dac0", "analog_out", "open").is_none());
        assert!(channel_trace_span("sim", "dac0", "analog_out", "write").is_none());
        emit_driver_register("sim");
        emit_channel_open("sim", "dac0", "analog_out");
        emit_channel_close("sim", "dac0", "analog_out");
        emit_safe_state_applied("sim", "dac0");
        emit_capability_mismatch("sim", "dac0", "kind", "a", "b");
        let err = IoError::new(crate::error::ErrorKind::Timeout, "read").with_raw_code(1);
        emit_channel_error("sim", "dac0", &err);
        let err = IoError::new(crate::error::ErrorKind::Closed, "read");
        emit_driver_error("sim", "dac0", &err);
    }
}
