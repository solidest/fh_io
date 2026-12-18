//! Unified tracing baseline (FastHIL ARCHITECTURE §8.11 / ADR 0003).
//!
//! `tracing` is a required dependency; the library never installs a global
//! subscriber, never writes to stdout/stderr and performs no heap allocation
//! on the `trace`-disabled fast path. Span fields follow the FH baseline:
//! `fh.trace_id` (32 lowercase hex), `fh.span_id` (16 lowercase hex),
//! `fh.parent_span_id` (16 lowercase hex, optional), `fh.trace_flags` (u8).

use crate::error::{Error, ErrorCode, Result};
use core::cell::Cell;
use core::str;
use tracing::span::EnteredSpan;
use tracing::{Level, Span};

/// Sampled flag bit used by the FH trace context wire format.
pub(crate) const TRACE_FLAG_SAMPLED: u8 = 0x01;

/// Portable trace context exchanged by upper layers (25-byte wire layout:
/// `trace_id: u128`, `span_id: u64`, `trace_flags: u8`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TraceContext {
    /// 128-bit trace identifier.
    pub trace_id: u128,
    /// 64-bit span identifier.
    pub span_id: u64,
    /// Trace flags bit field (bit 0 = sampled).
    pub trace_flags: u8,
}

impl TraceContext {
    /// Length of the portable little-endian wire layout in bytes
    /// (`trace_id: u128`, `span_id: u64`, `trace_flags: u8`).
    pub const LEN: usize = 25;
    /// Alias for [`TraceContext::LEN`].
    pub const WIRE_LEN: usize = 25;

    /// Creates a trace context, normalizing zero identifiers to 1.
    pub const fn new(trace_id: u128, span_id: u64, trace_flags: u8) -> Self {
        TraceContext {
            trace_id: if trace_id == 0 { 1 } else { trace_id },
            span_id: if span_id == 0 { 1 } else { span_id },
            trace_flags,
        }
    }

    /// Creates a trace context with raw identifiers (zero preserved).
    pub const fn from_raw(trace_id: u128, span_id: u64, trace_flags: u8) -> Self {
        TraceContext {
            trace_id,
            span_id,
            trace_flags,
        }
    }

    /// Returns true when the sampled flag bit is set.
    #[inline]
    pub const fn is_sampled(&self) -> bool {
        self.trace_flags & TRACE_FLAG_SAMPLED != 0
    }

    /// Encodes the 25-byte little-endian wire layout shared with `fh_rpc`.
    pub fn encode(&self) -> [u8; Self::LEN] {
        let mut out = [0u8; Self::LEN];
        out[0..16].copy_from_slice(&self.trace_id.to_le_bytes());
        out[16..24].copy_from_slice(&self.span_id.to_le_bytes());
        out[24] = self.trace_flags;
        out
    }

    /// Decodes a 25-byte little-endian wire context. Returns `Truncated` when
    /// the slice is not exactly 25 bytes.
    pub fn decode(src: &[u8]) -> Result<Self> {
        if src.len() != Self::LEN {
            return Err(Error::simple(ErrorCode::Truncated));
        }
        let mut t = [0u8; 16];
        t.copy_from_slice(&src[0..16]);
        let mut s = [0u8; 8];
        s.copy_from_slice(&src[16..24]);
        Ok(TraceContext {
            trace_id: u128::from_le_bytes(t),
            span_id: u64::from_le_bytes(s),
            trace_flags: src[24],
        })
    }

    /// Returns the lowercase 32-byte hex representation of `trace_id`.
    pub fn trace_id_hex(&self) -> [u8; 32] {
        format_trace_id(self.trace_id)
    }

    /// Returns the lowercase 16-byte hex representation of `span_id`.
    pub fn span_id_hex(&self) -> [u8; 16] {
        format_span_id(self.span_id)
    }

    /// Creates a child context with a fresh non-zero random span id.
    pub fn child(&self) -> Self {
        TraceContext {
            trace_id: self.trace_id,
            span_id: random_span_id(),
            trace_flags: self.trace_flags,
        }
    }

    /// Creates a fresh sampled root context with random non-zero identifiers.
    pub fn random_root() -> Self {
        TraceContext {
            trace_id: random_trace_id(),
            span_id: random_span_id(),
            trace_flags: TRACE_FLAG_SAMPLED,
        }
    }
}

/// Generates a random non-zero 128-bit trace id.
pub fn random_trace_id() -> u128 {
    let mut buf = [0u8; 16];
    if getrandom::fill(&mut buf).is_err() {
        return 1;
    }
    let v = u128::from_le_bytes(buf);
    if v == 0 {
        1
    } else {
        v
    }
}

/// Generates a random non-zero 64-bit span id.
pub fn random_span_id() -> u64 {
    let mut buf = [0u8; 8];
    if getrandom::fill(&mut buf).is_err() {
        return 1;
    }
    let v = u64::from_le_bytes(buf);
    if v == 0 {
        1
    } else {
        v
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

/// Formats a 128-bit identifier as 32 lowercase hex bytes.
pub fn format_trace_id(mut v: u128) -> [u8; 32] {
    let mut out = [b'0'; 32];
    for i in (0..32).rev() {
        out[i] = HEX[(v & 0x0f) as usize];
        v >>= 4;
    }
    out
}

/// Formats a 64-bit identifier as 16 lowercase hex bytes.
pub fn format_span_id(mut v: u64) -> [u8; 16] {
    let mut out = [b'0'; 16];
    for i in (0..16).rev() {
        out[i] = HEX[(v & 0x0f) as usize];
        v >>= 4;
    }
    out
}

thread_local! {
    static CURRENT_TRACE: Cell<Option<TraceContext>> = const { Cell::new(None) };
}

/// Runs `f` with an explicit parent trace context active on the current thread.
///
/// `fh_data` spans created inside `f` inherit the context's `trace_id` and
/// `trace_flags`, and record `span_id` as their `fh.parent_span_id`. Nested
/// calls inherit the innermost active context. This is the explicit context
/// injection mechanism used when crossing library boundaries (the `tracing`
/// API exposes no field getters on a `tracing::Span`).
pub fn with_trace_context<R>(ctx: TraceContext, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<TraceContext>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let prev = self.0;
            let _ = CURRENT_TRACE.try_with(|c| c.set(prev));
        }
    }
    let ctx = TraceContext::new(ctx.trace_id, ctx.span_id, ctx.trace_flags);
    let prev = CURRENT_TRACE
        .try_with(|c| c.replace(Some(ctx)))
        .unwrap_or(None);
    let _restore = Restore(prev);
    f()
}

#[inline]
fn current_trace_context() -> Option<TraceContext> {
    CURRENT_TRACE.try_with(|c| c.get()).unwrap_or(None)
}

#[inline]
fn set_current_trace_context(ctx: Option<TraceContext>) {
    let _ = CURRENT_TRACE.try_with(|c| c.set(ctx));
}

struct TraceFields {
    trace_id_buf: [u8; 32],
    span_id_buf: [u8; 16],
    parent_id_buf: [u8; 16],
    has_parent: bool,
    trace_flags: u8,
    new_ctx: TraceContext,
    prev_ctx: Option<TraceContext>,
}

impl TraceFields {
    fn new() -> TraceFields {
        let prev = current_trace_context();
        let (trace_id, span_id, parent_span_id, trace_flags) = match prev {
            Some(p) => (p.trace_id, random_span_id(), Some(p.span_id), p.trace_flags),
            None => (
                random_trace_id(),
                random_span_id(),
                None,
                TRACE_FLAG_SAMPLED,
            ),
        };
        let trace_id_buf = format_trace_id(trace_id);
        let span_id_buf = format_span_id(span_id);
        let parent_id_buf = match parent_span_id {
            Some(parent) => format_span_id(parent),
            None => [b'0'; 16],
        };
        TraceFields {
            trace_id_buf,
            span_id_buf,
            parent_id_buf,
            has_parent: parent_span_id.is_some(),
            trace_flags,
            new_ctx: TraceContext {
                trace_id,
                span_id,
                trace_flags,
            },
            prev_ctx: prev,
        }
    }

    #[inline]
    fn trace_id_str(&self) -> &str {
        str::from_utf8(&self.trace_id_buf).unwrap_or("")
    }

    #[inline]
    fn span_id_str(&self) -> &str {
        str::from_utf8(&self.span_id_buf).unwrap_or("")
    }

    #[inline]
    fn parent_span_id_str(&self) -> Option<&str> {
        if self.has_parent {
            str::from_utf8(&self.parent_id_buf).ok()
        } else {
            None
        }
    }
}

pub(crate) struct SpanGuard {
    entered: Option<EnteredSpan>,
    prev_ctx: Option<TraceContext>,
}

impl SpanGuard {
    fn enter(fields: TraceFields, span: Span) -> SpanGuard {
        let prev_ctx = fields.prev_ctx;
        let new_ctx = fields.new_ctx;
        let entered = span.entered();
        set_current_trace_context(Some(new_ctx));
        SpanGuard {
            entered: Some(entered),
            prev_ctx,
        }
    }
}

impl Drop for SpanGuard {
    fn drop(&mut self) {
        set_current_trace_context(self.prev_ctx);
        if let Some(entered) = self.entered.take() {
            drop(entered);
        }
    }
}

macro_rules! define_span_fn {
    ($(#[$meta:meta])* $fn_name:ident, $slow_name:ident => $name:literal) => {
        $(#[$meta])*
        #[inline(always)]
        pub(crate) fn $fn_name() -> Option<SpanGuard> {
            if !tracing::span_enabled!(Level::TRACE) {
                return None;
            }
            $slow_name()
        }

        $(#[$meta])*
        #[cold]
        #[inline(never)]
        fn $slow_name() -> Option<SpanGuard> {
            let fields = TraceFields::new();
            let span = tracing::span!(
                Level::TRACE,
                $name,
                fh.trace_id = fields.trace_id_str(),
                fh.span_id = fields.span_id_str(),
                fh.parent_span_id = fields.parent_span_id_str(),
                fh.trace_flags = fields.trace_flags,
            );
            Some(SpanGuard::enter(fields, span))
        }
    };
}

define_span_fn!(span_decode, span_decode_slow => "fh_data.decode");
define_span_fn!(span_encode, span_encode_slow => "fh_data.encode");
define_span_fn!(#[cfg(feature = "json")] span_from_json, span_from_json_slow => "fh_data.from_json");
define_span_fn!(#[cfg(feature = "json")] span_to_json, span_to_json_slow => "fh_data.to_json");
define_span_fn!(#[cfg(feature = "toml")] span_from_toml, span_from_toml_slow => "fh_data.from_toml");
define_span_fn!(#[cfg(feature = "toml")] span_to_toml, span_to_toml_slow => "fh_data.to_toml");
define_span_fn!(#[cfg(feature = "msgpack")] span_from_msgpack, span_from_msgpack_slow => "fh_data.from_msgpack");
define_span_fn!(#[cfg(feature = "msgpack")] span_to_msgpack, span_to_msgpack_slow => "fh_data.to_msgpack");

#[cold]
#[inline(never)]
fn emit_error(operation: &'static str, format: &'static str, bytes: Option<usize>, err: &Error) {
    let code = err.code().name();
    let pos = err.position().map(|p| p as u64);
    match err.code() {
        ErrorCode::InvalidStructure | ErrorCode::LengthOverflow | ErrorCode::InvalidOperation => {
            tracing::error!(
                target: "fh_data",
                operation,
                format,
                code,
                pos,
                bytes,
                "fh_data.error"
            );
        }
        _ => {
            tracing::warn!(
                target: "fh_data",
                operation,
                format,
                code,
                pos,
                bytes,
                "fh_data.error"
            );
        }
    }
}

#[inline(always)]
pub(crate) fn record_result<T>(
    operation: &'static str,
    format: &'static str,
    bytes: Option<usize>,
    result: &Result<T>,
) {
    if let Err(err) = result {
        record_error(operation, format, bytes, err);
    }
}

#[cold]
#[inline(never)]
fn record_error(operation: &'static str, format: &'static str, bytes: Option<usize>, err: &Error) {
    emit_error(operation, format, bytes, err);
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::hint::black_box;
    use std::time::Instant;

    fn med_ns<F: FnMut()>(mut f: F, iters: usize, samples: usize) -> f64 {
        for _ in 0..100 {
            f();
        }
        let mut vals = Vec::with_capacity(samples);
        for _ in 0..samples {
            let t = Instant::now();
            for _ in 0..iters {
                f();
            }
            vals.push(t.elapsed().as_nanos() as f64 / iters as f64);
        }
        vals.sort_by(|a, b| a.partial_cmp(b).unwrap());
        vals[vals.len() / 2]
    }

    fn wrapper_cost(span: fn() -> Option<SpanGuard>) -> f64 {
        med_ns(
            || {
                let guard = span();
                black_box(&guard);
                let r: Result<()> = Ok(());
                record_result("op", "fmt", None, &r);
                black_box(&r);
                drop(guard);
            },
            20_000,
            7,
        )
    }

    #[test]
    fn tracing_overhead_probe() {
        assert!(
            !tracing::span_enabled!(Level::TRACE),
            "test requires no subscriber"
        );
        assert!(span_decode().is_none());
        assert!(span_encode().is_none());
        if std::env::var_os("FH_TRACING_OVERHEAD_REPORT").is_none() {
            return;
        }
        let typical = {
            let mut b = crate::DocBuilder::new();
            b.begin_array().unwrap();
            for i in 0..1000u32 {
                b.begin_object().unwrap();
                b.key(b"id").unwrap();
                b.int(i as i64).unwrap();
                b.key(b"name").unwrap();
                let name = format!("telemetry-device-{i:06}-temperature-sensor-sample-payload");
                b.str(&name).unwrap();
                b.key(b"value").unwrap();
                b.dec(20.0 + (i as f64) * 0.125).unwrap();
                b.key(b"reading").unwrap();
                b.dec(-3.5 - (i as f64) * 0.5).unwrap();
                b.key(b"enabled").unwrap();
                b.bool(i % 2 == 0).unwrap();
                b.key(b"tags").unwrap();
                b.begin_array().unwrap();
                b.str("temperature-sensor").unwrap();
                b.str("telemetry").unwrap();
                b.end_array().unwrap();
                b.end_object().unwrap();
            }
            b.end_array().unwrap();
            b.finish().unwrap()
        };
        let typical_wire = typical.encode_fhbin().unwrap();
        let ints = {
            let mut b = crate::DocBuilder::new();
            b.begin_array().unwrap();
            for i in 0..100_000i64 {
                b.int(i).unwrap();
            }
            b.end_array().unwrap();
            b.finish().unwrap()
        };
        let ints_wire = ints.encode_fhbin().unwrap();
        #[cfg(any(feature = "json", feature = "toml", feature = "msgpack"))]
        let config = {
            let mut b = crate::DocBuilder::new();
            b.begin_object().unwrap();
            b.key(b"name").unwrap();
            b.str("telemetry-gateway").unwrap();
            b.key(b"version").unwrap();
            b.int(3).unwrap();
            b.key(b"debug").unwrap();
            b.bool(false).unwrap();
            b.key(b"notes").unwrap();
            b.str("primary telemetry gateway for the lab cluster")
                .unwrap();
            b.key(b"endpoints").unwrap();
            b.begin_array().unwrap();
            for i in 0..12 {
                b.begin_object().unwrap();
                b.key(b"host").unwrap();
                let host = format!("10.0.{}.{}", i / 4, 10 + i);
                b.str(&host).unwrap();
                b.key(b"port").unwrap();
                b.int(8000 + i).unwrap();
                b.key(b"tls").unwrap();
                b.bool(i % 2 == 0).unwrap();
                b.end_object().unwrap();
            }
            b.end_array().unwrap();
            b.end_object().unwrap();
            b.finish().unwrap()
        };
        #[cfg(feature = "json")]
        let json_src = config.to_json_string().unwrap();
        #[cfg(feature = "json")]
        let json_doc = crate::Doc::from_json(&json_src).unwrap();
        #[cfg(feature = "toml")]
        let toml_src = config.to_toml_string().unwrap();
        #[cfg(feature = "toml")]
        let toml_doc = crate::Doc::from_toml(&toml_src).unwrap();
        #[cfg(feature = "msgpack")]
        let mp_wire = config.to_msgpack_vec().unwrap();
        #[cfg(feature = "msgpack")]
        let mp_doc = crate::Doc::from_msgpack(&mp_wire).unwrap();

        let mut metrics = Vec::new();
        let mut add = |name: &str, op_ns: f64, span: fn() -> Option<SpanGuard>| {
            let w = wrapper_cost(span);
            metrics.push((name.to_string(), op_ns, w));
        };
        add(
            "decode_typical",
            med_ns(
                || {
                    let d = black_box(crate::decode(black_box(&typical_wire)).unwrap());
                    black_box(d.node_count());
                },
                200,
                7,
            ),
            span_decode,
        );
        add(
            "encode_typical",
            med_ns(
                || {
                    let v = black_box(typical.encode_fhbin().unwrap());
                    black_box(v.len());
                },
                200,
                7,
            ),
            span_encode,
        );
        add(
            "decode_ints_100k",
            med_ns(
                || {
                    let d = black_box(crate::decode(black_box(&ints_wire)).unwrap());
                    black_box(d.node_count());
                },
                50,
                7,
            ),
            span_decode,
        );
        add(
            "encode_ints_100k",
            med_ns(
                || {
                    let v = black_box(ints.encode_fhbin().unwrap());
                    black_box(v.len());
                },
                50,
                7,
            ),
            span_encode,
        );
        #[cfg(feature = "json")]
        add(
            "from_json_config",
            med_ns(
                || {
                    let d = black_box(crate::Doc::from_json(black_box(&json_src)).unwrap());
                    black_box(d.node_count());
                },
                2000,
                7,
            ),
            span_from_json,
        );
        #[cfg(feature = "json")]
        add(
            "to_json_config",
            med_ns(
                || {
                    let s = black_box(json_doc.to_json_string().unwrap());
                    black_box(s.len());
                },
                2000,
                7,
            ),
            span_to_json,
        );
        #[cfg(feature = "toml")]
        add(
            "from_toml_config",
            med_ns(
                || {
                    let d = black_box(crate::Doc::from_toml(black_box(&toml_src)).unwrap());
                    black_box(d.node_count());
                },
                200,
                7,
            ),
            span_from_toml,
        );
        #[cfg(feature = "toml")]
        add(
            "to_toml_config",
            med_ns(
                || {
                    let s = black_box(toml_doc.to_toml_string().unwrap());
                    black_box(s.len());
                },
                2000,
                7,
            ),
            span_to_toml,
        );
        #[cfg(feature = "msgpack")]
        add(
            "from_msgpack_config",
            med_ns(
                || {
                    let d = black_box(crate::Doc::from_msgpack(black_box(&mp_wire)).unwrap());
                    black_box(d.node_count());
                },
                2000,
                7,
            ),
            span_from_msgpack,
        );
        #[cfg(feature = "msgpack")]
        add(
            "to_msgpack_config",
            med_ns(
                || {
                    let v = black_box(mp_doc.to_msgpack_vec().unwrap());
                    black_box(v.len());
                },
                2000,
                7,
            ),
            span_to_msgpack,
        );
        print!("TRACING_OVERHEAD_JSON:{{\"metrics\":{{");
        for (i, (name, op_ns, wrapper_ns)) in metrics.iter().enumerate() {
            if i > 0 {
                print!(",");
            }
            let pct = wrapper_ns / op_ns * 100.0;
            print!(
                "\"{name}\":{{\"op_ns\":{op_ns:.3},\"wrapper_ns\":{wrapper_ns:.3},\"overhead_pct\":{pct:.6}}}"
            );
        }
        println!("}}}}");
    }
}
