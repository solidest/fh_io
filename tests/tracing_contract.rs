//! Tracing field/span/event contract tests (FR-10, NFR-08, DESIGN §9).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use fh_io::{
    ChannelConfig, DriverRegistry, Fault, Range, Sample, SampleValue, SimBackend, SimDriver,
    TraceContext, VirtualConfig, RAW_CODE_FAULT_TIMEOUT,
};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id};
use tracing::{Event, Level, Subscriber};

static SUBSCRIBER_LOCK: Mutex<()> = Mutex::new(());

/// Keeps the global callsite interest cache from being cached as `never` by
/// other threads while a scoped capture subscriber is active (tracing-core
/// computes cached interest across registered dispatchers; with a single
/// scoped dispatcher a registration from a no-subscriber thread would poison
/// the shared cache).
struct InterestGuardSubscriber;

impl Subscriber for InterestGuardSubscriber {
    fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _span: &Id, _values: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}
    fn event(&self, _event: &Event<'_>) {}
    fn enter(&self, _span: &Id) {}
    fn exit(&self, _span: &Id) {}
}

fn lock_test() -> MutexGuard<'static, ()> {
    match SUBSCRIBER_LOCK.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use tracing_subscriber::registry;

#[derive(Clone, Debug)]
struct SpanRecord {
    name: String,
    level: Level,
    target: String,
    fields: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
struct EventRecord {
    name: String,
    level: Level,
    target: String,
    fields: BTreeMap<String, String>,
}

#[derive(Clone, Default)]
struct Capture {
    spans: Arc<Mutex<Vec<SpanRecord>>>,
    events: Arc<Mutex<Vec<EventRecord>>>,
}

struct FieldVisitor<'a>(&'a mut BTreeMap<String, String>);

impl Visit for FieldVisitor<'_> {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.0.insert(field.name().to_string(), value.to_string());
    }
    fn record_u64(&mut self, field: &Field, value: u64) {
        self.0.insert(field.name().to_string(), value.to_string());
    }
    fn record_i64(&mut self, field: &Field, value: i64) {
        self.0.insert(field.name().to_string(), value.to_string());
    }
    fn record_bool(&mut self, field: &Field, value: bool) {
        self.0.insert(field.name().to_string(), value.to_string());
    }
    fn record_f64(&mut self, field: &Field, value: f64) {
        self.0.insert(field.name().to_string(), value.to_string());
    }
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.0
            .insert(field.name().to_string(), format!("{value:?}"));
    }
}

impl<S: Subscriber> Layer<S> for Capture {
    fn on_new_span(&self, attrs: &Attributes<'_>, _id: &Id, _ctx: Context<'_, S>) {
        let mut fields = BTreeMap::new();
        attrs.record(&mut FieldVisitor(&mut fields));
        self.spans.lock().unwrap().push(SpanRecord {
            name: attrs.metadata().name().to_string(),
            level: *attrs.metadata().level(),
            target: attrs.metadata().target().to_string(),
            fields,
        });
    }

    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let mut fields = BTreeMap::new();
        event.record(&mut FieldVisitor(&mut fields));
        let meta = event.metadata();
        self.events.lock().unwrap().push(EventRecord {
            name: meta.name().to_string(),
            level: *meta.level(),
            target: meta.target().to_string(),
            fields,
        });
    }
}

impl Capture {
    fn subscriber(&self) -> impl Subscriber + Send + Sync {
        registry().with(self.clone())
    }
    fn spans(&self) -> Vec<SpanRecord> {
        self.spans.lock().unwrap().clone()
    }
    fn events(&self) -> Vec<EventRecord> {
        self.events.lock().unwrap().clone()
    }
    fn clear(&self) {
        self.spans.lock().unwrap().clear();
        self.events.lock().unwrap().clear();
    }
}

fn run_with<F: FnOnce()>(capture: &Capture, f: F) {
    let _lock = lock_test();
    let _interest_guard = tracing::Dispatch::new(InterestGuardSubscriber);
    let subscriber = capture.subscriber();
    tracing::subscriber::with_default(subscriber, f);
}

fn is_lower_hex(s: &str, expected_len: usize) -> bool {
    s.len() == expected_len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn assert_fh_fields(fields: &BTreeMap<String, String>) -> (String, String, String, u8) {
    let trace_id = fields
        .get("fh.trace_id")
        .unwrap_or_else(|| panic!("missing fh.trace_id in {fields:?}"));
    let span_id = fields
        .get("fh.span_id")
        .unwrap_or_else(|| panic!("missing fh.span_id in {fields:?}"));
    let parent = fields
        .get("fh.parent_span_id")
        .unwrap_or_else(|| panic!("missing fh.parent_span_id in {fields:?}"));
    let flags = fields
        .get("fh.trace_flags")
        .unwrap_or_else(|| panic!("missing fh.trace_flags in {fields:?}"));
    assert!(is_lower_hex(trace_id, 32), "trace_id={trace_id}");
    assert!(is_lower_hex(span_id, 16), "span_id={span_id}");
    assert!(is_lower_hex(parent, 16), "parent={parent}");
    let flags: u8 = flags.parse().unwrap();
    (trace_id.clone(), span_id.clone(), parent.clone(), flags)
}

fn assert_error_event(event: &EventRecord) {
    let (_, _, _, _) = assert_fh_fields(&event.fields);
    assert!(event.fields.contains_key("error.code"), "{event:?}");
    assert!(event.fields.contains_key("error.kind"), "{event:?}");
    assert!(event.fields.contains_key("operation"), "{event:?}");
    assert!(event.fields.contains_key("driver.name"), "{event:?}");
    assert!(event.fields.contains_key("channel.id"), "{event:?}");
}

fn hex_trace_id(id: u128) -> String {
    format!("{id:032x}")
}

fn hex_span_id(id: u64) -> String {
    format!("{id:016x}")
}

#[test]
fn open_read_write_close_emit_spans_and_events() {
    let capture = Capture::default();
    let mut channel = {
        let mut channel_holder = None;
        run_with(&capture, || {
            let reg = DriverRegistry::with_builtin_sim();
            let ch = reg
                .open(
                    &ChannelConfig::analog_out("dac0", Range::new(-10.0, 10.0).unwrap())
                        .with_driver("sim"),
                )
                .unwrap();
            channel_holder = Some(ch);
        });
        channel_holder.unwrap()
    };

    let spans = capture.spans();
    let events = capture.events();
    assert!(spans.iter().any(|s| s.name == "fh_io.driver"
        && s.level == Level::INFO
        && s.fields.get("operation").map(String::as_str) == Some("open")
        && s.fields.get("driver.name").map(String::as_str) == Some("sim")));
    let open_span = spans
        .iter()
        .find(|s| {
            s.name == "fh_io.channel"
                && s.fields.get("operation").map(String::as_str) == Some("open")
        })
        .expect("channel open span");
    assert_eq!(open_span.level, Level::INFO);
    assert_eq!(
        open_span.fields.get("channel.id").map(String::as_str),
        Some("dac0")
    );
    assert_eq!(
        open_span.fields.get("channel.kind").map(String::as_str),
        Some("analog_out")
    );
    assert_eq!(
        open_span.fields.get("driver.name").map(String::as_str),
        Some("sim")
    );
    for span in &spans {
        assert_eq!(span.target, "fh_io");
        assert!(
            span.name == "fh_io.driver" || span.name == "fh_io.channel",
            "unexpected span name {}",
            span.name
        );
        assert_fh_fields(&span.fields);
    }
    let open_event = events
        .iter()
        .find(|e| e.name == "channel.open")
        .expect("channel.open event");
    assert_eq!(open_event.level, Level::INFO);
    assert_eq!(
        open_event.fields.get("driver.name").map(String::as_str),
        Some("sim")
    );
    assert_eq!(
        open_event.fields.get("channel.id").map(String::as_str),
        Some("dac0")
    );
    assert_eq!(
        open_event.fields.get("channel.kind").map(String::as_str),
        Some("analog_out")
    );
    assert_fh_fields(&open_event.fields);
    for event in &events {
        assert_eq!(event.target, "fh_io");
        assert_fh_fields(&event.fields);
    }

    // Hot-path spans: trace level, no success events.
    capture.clear();
    run_with(&capture, || {
        channel
            .write(&Sample::new(SampleValue::Analog(1.0)))
            .unwrap();
        let _ = channel.read().unwrap();
    });
    let spans = capture.spans();
    let events = capture.events();
    assert!(
        events.is_empty(),
        "success path must not emit events: {events:?}"
    );
    let write_span = spans
        .iter()
        .find(|s| s.fields.get("operation").map(String::as_str) == Some("write"))
        .expect("write trace span");
    assert_eq!(write_span.level, Level::TRACE);
    assert_eq!(write_span.name, "fh_io.channel");
    assert_eq!(
        write_span.fields.get("channel.id").map(String::as_str),
        Some("dac0")
    );
    let read_span = spans
        .iter()
        .find(|s| s.fields.get("operation").map(String::as_str) == Some("read"))
        .expect("read trace span");
    assert_eq!(read_span.level, Level::TRACE);

    // Close emits lifecycle span and close event.
    capture.clear();
    run_with(&capture, || {
        channel.close().unwrap();
        // Idempotent second close emits nothing more.
        channel.close().unwrap();
    });
    let spans = capture.spans();
    let events = capture.events();
    let close_span = spans
        .iter()
        .find(|s| s.fields.get("operation").map(String::as_str) == Some("close"))
        .expect("close span");
    assert_eq!(close_span.level, Level::INFO);
    assert_eq!(
        events.iter().filter(|e| e.name == "channel.close").count(),
        1
    );
    assert_eq!(events[0].level, Level::INFO);
    assert_fh_fields(&events[0].fields);
}

#[test]
fn error_events_carry_fields_and_levels() {
    let capture = Capture::default();
    let mut channel = {
        let mut holder = None;
        run_with(&capture, || {
            holder = Some(
                SimDriver::new()
                    .open(&ChannelConfig::analog_out(
                        "dac0",
                        Range::new(-10.0, 10.0).unwrap(),
                    ))
                    .unwrap(),
            );
        });
        holder.unwrap()
    };
    capture.clear();
    run_with(&capture, || {
        // Invalid kind -> error level.
        let err = channel
            .write(&Sample::new(SampleValue::Digital(true)))
            .unwrap_err();
        assert_eq!(err.operation(), "write");
        // Out of range -> error level.
        let _ = channel
            .write(&Sample::new(SampleValue::Analog(99.0)))
            .unwrap_err();
    });
    let events = capture.events();
    let errors: Vec<_> = events
        .iter()
        .filter(|e| e.name == "channel.error")
        .collect();
    assert_eq!(errors.len(), 2);
    for event in &errors {
        assert_eq!(event.level, Level::ERROR);
        assert_error_event(event);
        assert_eq!(
            event.fields.get("driver.name").map(String::as_str),
            Some("sim")
        );
        assert_eq!(
            event.fields.get("channel.id").map(String::as_str),
            Some("dac0")
        );
    }
    assert_eq!(
        errors[0].fields.get("error.kind").map(String::as_str),
        Some("invalid_argument")
    );
    assert_eq!(
        errors[0].fields.get("error.code").map(String::as_str),
        Some("4101")
    );
    assert_eq!(
        errors[1].fields.get("error.kind").map(String::as_str),
        Some("out_of_range")
    );

    // Timeout fault -> warn level with raw_code.
    let capture2 = Capture::default();
    let mut faulted = {
        let mut holder = None;
        run_with(&capture2, || {
            holder = Some(
                SimDriver::new()
                    .backend(SimBackend::Virtual(
                        VirtualConfig::new()
                            .initial(0.0)
                            .fault(Fault::TimeoutOnWrite { nth: 1 }),
                    ))
                    .open(&ChannelConfig::analog_out(
                        "dac1",
                        Range::new(-10.0, 10.0).unwrap(),
                    ))
                    .unwrap(),
            );
        });
        holder.unwrap()
    };
    capture2.clear();
    run_with(&capture2, || {
        let _ = faulted
            .write(&Sample::new(SampleValue::Analog(1.0)))
            .unwrap_err();
    });
    let events = capture2.events();
    let event = events
        .iter()
        .find(|e| e.name == "channel.error")
        .expect("timeout channel.error");
    assert_eq!(event.level, Level::WARN);
    assert_error_event(event);
    let raw = RAW_CODE_FAULT_TIMEOUT.to_string();
    assert_eq!(
        event.fields.get("raw_code").map(String::as_str),
        Some(raw.as_str())
    );
}

#[test]
fn capability_mismatch_and_driver_register_events() {
    let capture = Capture::default();
    run_with(&capture, || {
        let mut reg = DriverRegistry::new();
        reg.register("sim", SimDriver::new()).unwrap();
        let mismatch = reg.open(
            &ChannelConfig::digital_out("d0")
                .with_driver("sim")
                .require_hardware_trigger(true),
        );
        assert!(mismatch.is_err());
        let missing = reg.open(&ChannelConfig::digital_out("d0").with_driver("missing"));
        assert!(missing.is_err());
    });
    let events = capture.events();
    let register = events
        .iter()
        .find(|e| e.name == "driver.register")
        .expect("driver.register event");
    assert_eq!(register.level, Level::DEBUG);
    assert_eq!(
        register.fields.get("driver.name").map(String::as_str),
        Some("sim")
    );
    assert_fh_fields(&register.fields);

    let mismatch = events
        .iter()
        .find(|e| e.name == "capability.mismatch")
        .expect("capability.mismatch event");
    assert_eq!(mismatch.level, Level::WARN);
    assert_eq!(
        mismatch.fields.get("capability").map(String::as_str),
        Some("hardware_trigger")
    );
    assert_eq!(
        mismatch.fields.get("expected").map(String::as_str),
        Some("true")
    );
    assert_eq!(
        mismatch.fields.get("actual").map(String::as_str),
        Some("false")
    );
    assert_eq!(
        mismatch.fields.get("driver.name").map(String::as_str),
        Some("sim")
    );
    assert_eq!(
        mismatch.fields.get("channel.id").map(String::as_str),
        Some("d0")
    );
    assert_fh_fields(&mismatch.fields);

    // All channel.error events are well formed, including registry failures.
    for event in events.iter().filter(|e| e.name == "channel.error") {
        assert_error_event(event);
    }
    let spans = capture.spans();
    assert!(
        spans.iter().any(|s| s.name == "fh_io.driver"
            && s.fields.get("operation").map(String::as_str) == Some("register")),
        "spans={spans:?} events={events:?}"
    );
    for span in &spans {
        assert_fh_fields(&span.fields);
    }
}

#[test]
fn with_trace_context_propagates_ids_and_parent() {
    let capture = Capture::default();
    let ctx = TraceContext::new(
        0x0123_4567_89ab_cdef_fedc_ba98_7654_3210,
        0x1234_5678_9abc_def0,
        1,
    );
    run_with(&capture, || {
        fh_io::with_trace_context(ctx, || {
            let mut ch = SimDriver::new()
                .open(&ChannelConfig::digital_out("d0"))
                .unwrap();
            ch.write(&Sample::new(SampleValue::Digital(true))).unwrap();
        });
    });
    let spans = capture.spans();
    let events = capture.events();
    let expected_trace = hex_trace_id(ctx.trace_id);
    let expected_parent = hex_span_id(ctx.span_id);
    let driver_span = spans
        .iter()
        .find(|s| s.name == "fh_io.driver")
        .expect("driver span");
    let (trace_id, span_id, parent, flags) = assert_fh_fields(&driver_span.fields);
    assert_eq!(trace_id, expected_trace);
    assert_eq!(parent, expected_parent);
    assert_ne!(span_id, expected_parent);
    assert_eq!(flags, ctx.trace_flags);
    // Nested channel span inherits the driver span id as parent.
    let channel_open = spans
        .iter()
        .find(|s| {
            s.name == "fh_io.channel"
                && s.fields.get("operation").map(String::as_str) == Some("open")
        })
        .expect("channel open span");
    let (trace2, _, parent2, flags2) = assert_fh_fields(&channel_open.fields);
    assert_eq!(trace2, expected_trace);
    assert_eq!(parent2, span_id);
    assert_eq!(flags2, ctx.trace_flags);
    // Events inside the span inherit trace_id and span_id chain.
    let open_event = events.iter().find(|e| e.name == "channel.open").unwrap();
    let (trace3, span3, parent3, _) = assert_fh_fields(&open_event.fields);
    assert_eq!(trace3, expected_trace);
    assert_eq!(
        span3,
        channel_open.fields.get("fh.span_id").unwrap().as_str()
    );
    assert_eq!(parent3, span_id);

    // Trace context is restored after the closure.
    capture.clear();
    run_with(&capture, || {
        let mut ch = SimDriver::new()
            .open(&ChannelConfig::digital_out("d1"))
            .unwrap();
        let _ = ch.read();
    });
    let spans = capture.spans();
    let driver_span = spans.iter().find(|s| s.name == "fh_io.driver").unwrap();
    let (trace_id, _, _, _) = assert_fh_fields(&driver_span.fields);
    assert_ne!(trace_id, expected_trace);
}

#[test]
fn safe_state_applied_event_and_span() {
    let capture = Capture::default();
    let mut ch = {
        let mut holder = None;
        run_with(&capture, || {
            holder = Some(
                SimDriver::new()
                    .backend(SimBackend::Virtual(
                        VirtualConfig::new().initial(0.0).safe_state(1.0),
                    ))
                    .open(&ChannelConfig::analog_out(
                        "dac0",
                        Range::new(-10.0, 10.0).unwrap(),
                    ))
                    .unwrap(),
            );
        });
        holder.unwrap()
    };
    capture.clear();
    run_with(&capture, || {
        ch.safe_state().unwrap().enter_safe_state().unwrap();
    });
    let events = capture.events();
    let applied = events
        .iter()
        .find(|e| e.name == "safe_state.applied")
        .expect("safe_state.applied event");
    assert_eq!(applied.level, Level::INFO);
    assert_eq!(
        applied.fields.get("driver.name").map(String::as_str),
        Some("sim")
    );
    assert_eq!(
        applied.fields.get("channel.id").map(String::as_str),
        Some("dac0")
    );
    assert_fh_fields(&applied.fields);
    let spans = capture.spans();
    assert!(spans.iter().any(|s| s.name == "fh_io.channel"
        && s.fields.get("operation").map(String::as_str) == Some("safe_state")));
    for span in &spans {
        assert_fh_fields(&span.fields);
    }
}

#[test]
fn error_with_raw_code_and_driver_error_events() {
    let capture = Capture::default();
    let mut channel = {
        let mut holder = None;
        run_with(&capture, || {
            holder = Some(
                SimDriver::new()
                    .backend(SimBackend::Virtual(VirtualConfig::new().fault(
                        Fault::OutOfRange {
                            nth: 1,
                            value: 99.0,
                        },
                    )))
                    .open(&ChannelConfig::analog_out(
                        "dac0",
                        Range::new(-10.0, 10.0).unwrap(),
                    ))
                    .unwrap(),
            );
        });
        holder.unwrap()
    };
    capture.clear();
    run_with(&capture, || {
        let err = channel
            .write(&Sample::new(SampleValue::Analog(1.0)))
            .unwrap_err();
        assert_eq!(err.raw_code(), Some(fh_io::RAW_CODE_FAULT_OUT_OF_RANGE));
        let guard = fh_io::tracing::driver_span("sim", "manual").unwrap();
        assert_ne!(guard.context().trace_id, 0);
    });
    let events = capture.events();
    let error = events
        .iter()
        .find(|e| e.name == "channel.error")
        .expect("channel.error with raw code");
    assert_eq!(error.level, Level::ERROR);
    assert_error_event(error);
    let raw = fh_io::RAW_CODE_FAULT_OUT_OF_RANGE.to_string();
    assert_eq!(
        error.fields.get("raw_code").map(String::as_str),
        Some(raw.as_str())
    );

    // driver.error with a raw OS code is emitted by the registry when a driver
    // open fails with an I/O error.
    let capture2 = Capture::default();
    run_with(&capture2, || {
        let driver = SimDriver::new().backend(SimBackend::Replay(fh_io::ReplayConfig::new(
            fh_io::ReplaySource::File(std::path::PathBuf::from("/nonexistent/fh_io_missing.bin")),
        )));
        let mut registry = DriverRegistry::new();
        registry.register("sim", driver).unwrap();
        let result = registry.open(
            &ChannelConfig::analog_out("dac0", Range::new(-10.0, 10.0).unwrap()).with_driver("sim"),
        );
        assert!(result.is_err());
    });
    let events = capture2.events();
    let driver_error = events
        .iter()
        .find(|e| e.name == "driver.error")
        .expect("driver.error event");
    assert!(driver_error.fields.contains_key("raw_code"));
    assert!(driver_error.fields.contains_key("error.code"));
    assert_fh_fields(&driver_error.fields);
    for event in events.iter().filter(|e| e.name == "channel.error") {
        assert_error_event(event);
    }
}

#[test]
fn no_subscriber_operations_are_silent_noops() {
    let _lock = lock_test();
    // With no subscriber installed, spans are disabled and operations work.
    let mut ch = SimDriver::new()
        .open(&ChannelConfig::digital_out("d0"))
        .unwrap();
    assert!(fh_io::tracing::driver_span("sim", "open").is_none());
    assert!(fh_io::tracing::channel_trace_span("sim", "d0", "digital_out", "read").is_none());
    ch.write(&Sample::new(SampleValue::Digital(true))).unwrap();
    assert_eq!(ch.read().unwrap().value, SampleValue::Digital(true));
    ch.close().unwrap();
}
