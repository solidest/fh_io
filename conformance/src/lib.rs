//! `fh_io-conformance`: shared conformance suite for `fh_io` drivers.
//!
//! The suite exercises trait semantics, capability consistency, structured
//! errors, close idempotency, drop safety, explicit-only safe state and the
//! `fh_io` tracing field contract using a scoped subscriber. It never installs
//! a global subscriber and never writes to stdout/stderr.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use fh_io::caps::{expected_direction, ChannelCaps, ChannelType, Direction, Range};
use fh_io::config::{validate_config, ChannelConfig, Limits};
use fh_io::driver::Driver;
use fh_io::error::{ErrorKind, IoError};
use fh_io::sample::{BusFrame, CustomSample, Sample, SampleValue};
use std::any::Any;
use std::collections::BTreeMap;
use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex, MutexGuard};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id};
use tracing::{Event, Level, Subscriber};

static SUITE_LOCK: Mutex<()> = Mutex::new(());

fn lock_suite() -> MutexGuard<'static, ()> {
    match SUITE_LOCK.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Enabled always-interest subscriber held for the duration of a suite so
/// the global tracing callsite interest cache stays non-`never` even if other
/// test threads register callsites while the scoped capture subscriber is
/// active.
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
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use tracing_subscriber::registry;

const ALLOWED_SPANS: &[&str] = &["fh_io.driver", "fh_io.channel"];
const ALLOWED_EVENTS: &[&str] = &[
    "channel.open",
    "channel.close",
    "channel.error",
    "driver.error",
    "capability.mismatch",
    "driver.register",
    "safe_state.applied",
];

/// One failed conformance check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// Channel being checked, when applicable.
    pub channel: Option<String>,
    /// Short check identifier.
    pub check: String,
    /// Human-readable diagnostic.
    pub message: String,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.channel {
            Some(ch) => write!(f, "[{ch}] {}: {}", self.check, self.message),
            None => write!(f, "{}: {}", self.check, self.message),
        }
    }
}

/// Summary of a successful conformance run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Number of channel configurations checked (including skipped probes).
    pub channels_checked: usize,
    /// Total individual checks that passed.
    pub checks_passed: usize,
    /// Number of auto-probed configurations skipped due to unsupported
    /// capabilities.
    pub skipped: usize,
}

impl Report {
    /// Total passed checks.
    pub fn checks(&self) -> usize {
        self.checks_passed
    }
}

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

#[derive(Clone, Default)]
struct Capture {
    spans: Arc<Mutex<Vec<SpanRecord>>>,
    events: Arc<Mutex<Vec<EventRecord>>>,
}

impl Capture {
    fn subscriber(&self) -> impl Subscriber + Send + Sync {
        registry().with(self.clone())
    }

    fn spans(&self) -> Vec<SpanRecord> {
        match self.spans.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => Vec::new(),
        }
    }

    fn events(&self) -> Vec<EventRecord> {
        match self.events.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => Vec::new(),
        }
    }

    fn events_len(&self) -> usize {
        match self.events.lock() {
            Ok(guard) => guard.len(),
            Err(_) => 0,
        }
    }

    fn events_from(&self, mark: usize) -> Vec<EventRecord> {
        match self.events.lock() {
            Ok(guard) => guard.get(mark..).unwrap_or(&[]).to_vec(),
            Err(_) => Vec::new(),
        }
    }
}

impl<S: Subscriber> Layer<S> for Capture {
    fn on_new_span(&self, attrs: &Attributes<'_>, _id: &Id, _ctx: Context<'_, S>) {
        let mut fields = BTreeMap::new();
        attrs.record(&mut FieldVisitor(&mut fields));
        if let Ok(mut guard) = self.spans.lock() {
            guard.push(SpanRecord {
                name: attrs.metadata().name().to_string(),
                level: *attrs.metadata().level(),
                target: attrs.metadata().target().to_string(),
                fields,
            });
        }
    }

    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let mut fields = BTreeMap::new();
        event.record(&mut FieldVisitor(&mut fields));
        let meta = event.metadata();
        if let Ok(mut guard) = self.events.lock() {
            guard.push(EventRecord {
                name: meta.name().to_string(),
                level: *meta.level(),
                target: meta.target().to_string(),
                fields,
            });
        }
    }
}

/// Conformance suite builder for a single driver instance.
pub struct Suite<'a> {
    driver: &'a dyn Driver,
    configs: Vec<ChannelConfig>,
}

impl<'a> Suite<'a> {
    /// Creates a suite for `driver`.
    pub fn new(driver: &'a dyn Driver) -> Self {
        Suite {
            driver,
            configs: Vec::new(),
        }
    }

    /// Adds an explicit channel configuration to verify.
    pub fn config(mut self, cfg: ChannelConfig) -> Self {
        self.configs.push(cfg);
        self
    }

    /// Runs all configured checks (or auto-probes one default configuration
    /// per supported kind when none was supplied).
    pub fn run(self) -> Result<Report, Vec<Failure>> {
        let _lock = lock_suite();
        let _interest_guard = tracing::Dispatch::new(InterestGuardSubscriber);
        let mut checker = Checker::new();
        let mut report = Report::default();

        match guard(|| self.driver.driver_name().to_string()) {
            Err(msg) => checker.fail("driver_name_no_panic", format!("panicked: {msg}")),
            Ok(name) => {
                checker.check(
                    "driver_name_non_empty",
                    !name.is_empty() && name.len() <= 128,
                    || "driver_name must be 1..=128 bytes".to_string(),
                );
            }
        }
        match guard(|| self.driver.capabilities()) {
            Err(msg) => checker.fail("driver_capabilities_no_panic", format!("panicked: {msg}")),
            Ok(caps) => {
                checker.check(
                    "driver_protocol_version",
                    caps.protocol_version == 1,
                    || format!("expected protocol_version 1, got {}", caps.protocol_version),
                );
                checker.check(
                    "driver_supported_kinds_non_empty",
                    !caps.supported_kinds.is_empty(),
                    || "supported_kinds must not be empty".to_string(),
                );
                checker.check(
                    "driver_name_matches",
                    caps.driver_name == self.driver.driver_name(),
                    || {
                        format!(
                            "capabilities.driver_name {:?} != driver_name {:?}",
                            caps.driver_name,
                            self.driver.driver_name()
                        )
                    },
                );
            }
        }

        let auto = self.configs.is_empty();
        let configs = if auto {
            default_configs(self.driver)
        } else {
            self.configs.clone()
        };
        if configs.is_empty() && !auto {
            checker.fail("configs_present", "suite has no configurations".to_string());
        }
        for mut cfg in configs {
            if cfg.driver.is_none() {
                cfg.driver = Some(self.driver.driver_name().to_string());
            }
            if let Err(err) = validate_config(&cfg, &Limits::default()) {
                checker.fail(
                    "config_valid",
                    format!("invalid configuration {:?}: {err}", cfg.channel),
                );
                continue;
            }
            report.channels_checked += 1;
            check_channel(self.driver, &cfg, auto, &mut checker, &mut report);
        }

        if checker.failures.is_empty() {
            report.checks_passed = checker.passed;
            Ok(report)
        } else {
            Err(checker.failures)
        }
    }
}

/// Runs the conformance suite with automatically generated configurations for
/// every kind the driver advertises.
///
/// Auto-probed configurations whose `open` reports `UnsupportedCapability` are
/// counted as skipped rather than failures.
pub fn run_driver_suite(driver: &dyn Driver) -> Result<Report, Vec<Failure>> {
    Suite::new(driver).run()
}

fn default_configs(driver: &dyn Driver) -> Vec<ChannelConfig> {
    let caps = driver.capabilities();
    let mut out = Vec::new();
    for kind in caps.supported_kinds {
        let cfg = match &kind {
            ChannelType::DigitalIn => ChannelConfig::digital_in("conf.digital_in"),
            ChannelType::DigitalOut => ChannelConfig::digital_out("conf.digital_out"),
            ChannelType::AnalogIn => match Range::new(-10.0, 10.0) {
                Ok(range) => ChannelConfig::analog_in("conf.analog_in", range),
                Err(_) => continue,
            },
            ChannelType::AnalogOut => match Range::new(-10.0, 10.0) {
                Ok(range) => ChannelConfig::analog_out("conf.analog_out", range),
                Err(_) => continue,
            },
            ChannelType::Counter => ChannelConfig::counter("conf.counter"),
            ChannelType::Bus => ChannelConfig::bus("conf.bus", 8),
            ChannelType::Custom(name) => {
                ChannelConfig::custom(format!("conf.custom.{name}"), name.clone())
            }
        };
        out.push(cfg.with_driver(driver.driver_name()));
    }
    out
}

struct Checker {
    channel: Option<String>,
    failures: Vec<Failure>,
    passed: usize,
}

impl Checker {
    fn new() -> Self {
        Checker {
            channel: None,
            failures: Vec::new(),
            passed: 0,
        }
    }

    fn check(&mut self, name: &str, condition: bool, message: impl FnOnce() -> String) {
        if condition {
            self.passed += 1;
        } else {
            self.fail(name, message());
        }
    }

    fn fail(&mut self, name: &str, message: String) {
        self.failures.push(Failure {
            channel: self.channel.clone(),
            check: name.to_string(),
            message,
        });
    }
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_string()
    }
}

fn guard<R>(f: impl FnOnce() -> R) -> Result<R, String> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(value) => Ok(value),
        Err(payload) => Err(panic_message(payload.as_ref())),
    }
}

fn hex_lower(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn check_fh_fields(checker: &mut Checker, record_check: &str, fields: &BTreeMap<String, String>) {
    let trace = fields.get("fh.trace_id").map(String::as_str).unwrap_or("");
    let span = fields.get("fh.span_id").map(String::as_str).unwrap_or("");
    let parent = fields
        .get("fh.parent_span_id")
        .map(String::as_str)
        .unwrap_or("");
    let flags = fields
        .get("fh.trace_flags")
        .map(String::as_str)
        .unwrap_or("");
    let ok = hex_lower(trace, 32)
        && hex_lower(span, 16)
        && hex_lower(parent, 16)
        && flags.parse::<u8>().is_ok();
    checker.check(record_check, ok, || {
        format!(
            "invalid fh.* fields: trace_id={trace:?} span_id={span:?} parent={parent:?} flags={flags:?}"
        )
    });
}

fn validate_tracing(checker: &mut Checker, capture: &Capture) {
    for span in capture.spans() {
        checker.check(
            "span_name_allowed",
            ALLOWED_SPANS.contains(&span.name.as_str()),
            || format!("unexpected span name {:?}", span.name),
        );
        check_fh_fields(checker, "span_fh_fields", &span.fields);
        let _ = (&span.level, &span.target);
    }
    for event in capture.events() {
        checker.check(
            "event_name_allowed",
            ALLOWED_EVENTS.contains(&event.name.as_str()),
            || format!("unexpected event name {:?}", event.name),
        );
        check_fh_fields(checker, "event_fh_fields", &event.fields);
        let _ = (&event.level, &event.target);
    }
}

fn field_is(event: &EventRecord, key: &str, expected: &str) -> bool {
    event.fields.get(key).map(String::as_str) == Some(expected)
}

fn assert_error_event(
    checker: &mut Checker,
    events: &[EventRecord],
    err: &IoError,
    driver_name: &str,
    channel: &str,
    check_name: &str,
) {
    let code = err.code().as_u16().to_string();
    let kind = err.kind().as_str();
    let operation = err.operation();
    let raw = err.raw_code().map(|r| r.to_string());
    let found = events.iter().any(|event| {
        event.name == "channel.error"
            && field_is(event, "operation", operation)
            && field_is(event, "error.kind", kind)
            && field_is(event, "error.code", &code)
            && field_is(event, "driver.name", driver_name)
            && field_is(event, "channel.id", channel)
            && match &raw {
                Some(raw) => field_is(event, "raw_code", raw),
                None => true,
            }
    });
    checker.check(check_name, found, || {
        format!("missing matching channel.error event for error: {err}")
    });
}

fn check_error_structure(checker: &mut Checker, prefix: &str, err: &IoError) {
    checker.check(
        &format!("{prefix}_operation"),
        !err.operation().is_empty(),
        || "error operation must not be empty".to_string(),
    );
    checker.check(
        &format!("{prefix}_channel"),
        err.channel().is_some(),
        || "error must carry channel identity".to_string(),
    );
    checker.check(
        &format!("{prefix}_not_internal"),
        err.kind() != ErrorKind::Internal,
        || format!("internal error returned for normal operation: {err}"),
    );
}

fn call_expect_error(
    checker: &mut Checker,
    capture: &Capture,
    driver_name: &str,
    channel: &str,
    check_name: &str,
    result: Result<Result<(), IoError>, String>,
    allowed: &[ErrorKind],
) {
    let err = match result {
        Err(msg) => {
            checker.fail(check_name, format!("panicked: {msg}"));
            return;
        }
        Ok(Ok(())) => {
            checker.fail(
                check_name,
                "expected error but operation succeeded".to_string(),
            );
            return;
        }
        Ok(Err(err)) => err,
    };
    checker.check(
        &format!("{check_name}_kind"),
        allowed.contains(&err.kind()),
        || format!("unexpected error kind (allowed {allowed:?}): {err}"),
    );
    check_error_structure(checker, check_name, &err);
    let events = capture.events();
    assert_error_event(
        checker,
        &events,
        &err,
        driver_name,
        channel,
        &format!("{check_name}_event"),
    );
}

#[allow(clippy::too_many_arguments)]
fn call_expect_error_from(
    checker: &mut Checker,
    capture: &Capture,
    mark: usize,
    driver_name: &str,
    channel: &str,
    check_name: &str,
    result: Result<Result<(), IoError>, String>,
    allowed: &[ErrorKind],
) {
    let err = match result {
        Err(msg) => {
            checker.fail(check_name, format!("panicked: {msg}"));
            return;
        }
        Ok(Ok(())) => {
            checker.fail(
                check_name,
                "expected error but operation succeeded".to_string(),
            );
            return;
        }
        Ok(Err(err)) => err,
    };
    checker.check(
        &format!("{check_name}_kind"),
        allowed.contains(&err.kind()),
        || format!("unexpected error kind (allowed {allowed:?}): {err}"),
    );
    check_error_structure(checker, check_name, &err);
    let events = capture.events_from(mark);
    assert_error_event(
        checker,
        &events,
        &err,
        driver_name,
        channel,
        &format!("{check_name}_event"),
    );
}

fn valid_value(caps: &ChannelCaps, frame_len: Option<u16>) -> Result<SampleValue, String> {
    match &caps.kind {
        ChannelType::DigitalIn | ChannelType::DigitalOut => Ok(SampleValue::Digital(true)),
        ChannelType::AnalogIn | ChannelType::AnalogOut => {
            let value = match caps.range {
                Some(range) => range.min + (range.max - range.min) * 0.25,
                None => 1.0,
            };
            Ok(SampleValue::Analog(value))
        }
        ChannelType::Counter => Ok(SampleValue::Counter(42)),
        ChannelType::Bus => match frame_len {
            Some(len) => Ok(SampleValue::Bus(BusFrame::new(1, vec![0u8; len as usize]))),
            None => Err("bus channel missing frame_len".to_string()),
        },
        ChannelType::Custom(name) => Ok(SampleValue::Custom(CustomSample {
            type_name: name.clone(),
            data: vec![1, 2].into_boxed_slice(),
        })),
    }
}

fn invalid_value(kind: &ChannelType) -> SampleValue {
    match kind {
        ChannelType::DigitalIn | ChannelType::DigitalOut => SampleValue::Analog(1.0),
        _ => SampleValue::Digital(true),
    }
}

fn value_matches(kind: &ChannelType, value: &SampleValue, frame_len: Option<u16>) -> bool {
    match (kind, value) {
        (ChannelType::DigitalIn | ChannelType::DigitalOut, SampleValue::Digital(_)) => true,
        (ChannelType::AnalogIn | ChannelType::AnalogOut, SampleValue::Analog(v)) => v.is_finite(),
        (ChannelType::Counter, SampleValue::Counter(_)) => true,
        (ChannelType::Bus, SampleValue::Bus(frame)) => frame_len
            .map(|len| frame.data.len() == len as usize)
            .unwrap_or(false),
        (ChannelType::Custom(name), SampleValue::Custom(custom)) => &custom.type_name == name,
        _ => false,
    }
}

fn sample_ok(
    checker: &mut Checker,
    check_name: &str,
    sample: &Sample,
    kind: &ChannelType,
    frame_len: Option<u16>,
) {
    checker.check(
        check_name,
        value_matches(kind, &sample.value, frame_len),
        || {
            format!(
                "sample value {} does not match kind {kind}",
                sample.value.kind_name()
            )
        },
    );
}

#[allow(clippy::too_many_lines)]
fn check_channel(
    driver: &dyn Driver,
    cfg: &ChannelConfig,
    auto: bool,
    checker: &mut Checker,
    report: &mut Report,
) {
    checker.channel = Some(cfg.channel.clone());
    let capture = Capture::default();
    let subscriber = capture.subscriber();
    tracing::subscriber::with_default(subscriber, || {
        run_channel(driver, cfg, auto, &capture, checker, report);
    });
    checker.channel = None;
}

#[allow(clippy::too_many_lines)]
fn run_channel(
    driver: &dyn Driver,
    cfg: &ChannelConfig,
    auto: bool,
    capture: &Capture,
    checker: &mut Checker,
    report: &mut Report,
) {
    let driver_name = driver.driver_name().to_string();
    let channel_name = cfg.channel.clone();

    // Open must not panic.
    let open = guard(|| driver.open(cfg));
    let mut channel = match open {
        Err(msg) => {
            checker.fail("open_no_panic", format!("panicked: {msg}"));
            return;
        }
        Ok(Err(err)) => {
            if auto && err.kind() == ErrorKind::UnsupportedCapability {
                report.skipped += 1;
                checker.passed += 1;
                return;
            }
            checker.fail("open_success", format!("open failed: {err}"));
            check_error_structure(checker, "open_error", &err);
            let events = capture.events();
            assert_error_event(
                checker,
                &events,
                &err,
                &driver_name,
                &channel_name,
                "open_error_event",
            );
            return;
        }
        Ok(Ok(channel)) => channel,
    };
    checker.passed += 1;

    // Open lifecycle tracing.
    let events = capture.events();
    let open_event = events.iter().any(|event| {
        event.name == "channel.open"
            && field_is(event, "driver.name", &driver_name)
            && field_is(event, "channel.id", &channel_name)
    });
    checker.check("channel_open_event", open_event, || {
        "missing channel.open event with driver.name/channel.id".to_string()
    });
    let spans = capture.spans();
    checker.check(
        "fh_io_driver_span",
        spans.iter().any(|span| span.name == "fh_io.driver"),
        || "missing fh_io.driver span".to_string(),
    );
    validate_tracing(checker, capture);

    // Capability consistency.
    let caps = match guard(|| channel.caps()) {
        Ok(caps) => caps,
        Err(msg) => {
            checker.fail("caps_no_panic", format!("panicked: {msg}"));
            return;
        }
    };
    checker.check("caps_kind_matches", caps.kind.matches(&cfg.kind), || {
        format!("caps.kind {:?} != config kind {}", caps.kind, cfg.kind)
    });
    if let Some(expected) = expected_direction(&cfg.kind) {
        let ok =
            caps.direction == expected || (caps.loopback && caps.direction == Direction::InOut);
        checker.check("caps_direction", ok, || {
            format!(
                "caps.direction {:?} incompatible with kind {}",
                caps.direction, cfg.kind
            )
        });
    }
    if let Some(bits) = caps.resolution_bits {
        checker.check(
            "caps_resolution_bits_range",
            (1..=64).contains(&bits),
            || format!("resolution_bits {bits} out of 1..=64"),
        );
    }
    if let Some(range) = caps.range {
        checker.check(
            "caps_range_valid",
            range.min.is_finite() && range.max.is_finite() && range.min < range.max,
            || format!("range {range} invalid"),
        );
        if let Some(req) = cfg.range {
            checker.check(
                "caps_range_covers_config",
                range.contains_range(&req),
                || format!("caps range {range} does not cover {req}"),
            );
        }
    }
    if let Some(req) = cfg.resolution_bits {
        checker.check(
            "caps_resolution_covers_config",
            caps.resolution_bits.map(|v| v >= req).unwrap_or(false),
            || format!("caps resolution {:?} < {req}", caps.resolution_bits),
        );
    }
    if let Some(req) = cfg.max_sample_rate_hz {
        checker.check(
            "caps_rate_covers_config",
            caps.max_sample_rate_hz.map(|v| v >= req).unwrap_or(false),
            || format!("caps rate {:?} < {req}", caps.max_sample_rate_hz),
        );
    }
    if matches!(cfg.kind, ChannelType::Bus) {
        checker.check("caps_frame_len", caps.frame_len == cfg.frame_len, || {
            format!("caps frame_len {:?} != {:?}", caps.frame_len, cfg.frame_len)
        });
    }
    if cfg.timestamp != fh_io::TimestampSource::None {
        checker.check(
            "caps_timestamp",
            caps.timestamp.supported && caps.timestamp.sources.contains(cfg.timestamp),
            || "caps do not support configured timestamp source".to_string(),
        );
    }
    checker.check("caps_max_batch", caps.max_batch != Some(0), || {
        "max_batch must not be zero".to_string()
    });

    let frame_len = caps.frame_len.or(cfg.frame_len);
    let direction = caps.direction;
    let batch_limit = caps.max_batch.unwrap_or(u32::MAX).min(2) as usize;
    let batch_len = batch_limit.max(1);

    // Safe state accessor consistency.
    let has_safe_state = match guard(|| channel.safe_state().is_some()) {
        Ok(has) => has,
        Err(msg) => {
            checker.fail("safe_state_accessor_no_panic", format!("panicked: {msg}"));
            false
        }
    };
    checker.check(
        "safe_state_caps_consistent",
        has_safe_state == caps.safe_state,
        || {
            format!(
                "safe_state() is_some={has_safe_state} but caps.safe_state={}",
                caps.safe_state
            )
        },
    );

    let valid = match valid_value(&caps, frame_len) {
        Ok(value) => Sample::new(value),
        Err(msg) => {
            checker.fail("valid_sample_constructible", msg);
            return;
        }
    };
    let invalid = Sample::new(invalid_value(&caps.kind));

    // Direction-specific read/write semantics.
    if direction == Direction::In {
        let mark = capture.events_len();
        let read = guard(|| channel.read());
        match read {
            Err(msg) => checker.fail("read_no_panic", format!("panicked: {msg}")),
            Ok(Ok(sample)) => sample_ok(
                checker,
                "read_value_matches_kind",
                &sample,
                &caps.kind,
                frame_len,
            ),
            Ok(Err(err)) => {
                check_error_structure(checker, "read_error", &err);
                let events = capture.events_from(mark);
                assert_error_event(
                    checker,
                    &events,
                    &err,
                    &driver_name,
                    &channel_name,
                    "read_error_event",
                );
            }
        }

        // Input channels reject writes with UnsupportedCapability.
        let mark = capture.events_len();
        let write = guard(|| channel.write(&valid).map(|_| ()));
        call_expect_error_from(
            checker,
            capture,
            mark,
            &driver_name,
            &channel_name,
            "input_write_unsupported",
            write,
            &[ErrorKind::UnsupportedCapability],
        );
        let mark = capture.events_len();
        let write_batch = guard(|| {
            channel
                .write_batch(std::slice::from_ref(&valid))
                .map(|_| ())
        });
        call_expect_error_from(
            checker,
            capture,
            mark,
            &driver_name,
            &channel_name,
            "input_write_batch_unsupported",
            write_batch,
            &[ErrorKind::UnsupportedCapability],
        );

        let mut out = vec![Sample::default_for(&caps.kind); 2];
        let mark = capture.events_len();
        match guard(|| channel.read_batch(&mut out)) {
            Err(msg) => checker.fail("input_read_batch_no_panic", format!("panicked: {msg}")),
            Ok(Ok(n)) => checker.check("input_read_batch_count", n <= out.len(), || {
                format!("read_batch returned {n} > {}", out.len())
            }),
            Ok(Err(err)) => {
                check_error_structure(checker, "input_read_batch_error", &err);
                let events = capture.events_from(mark);
                assert_error_event(
                    checker,
                    &events,
                    &err,
                    &driver_name,
                    &channel_name,
                    "input_read_batch_error_event",
                );
            }
        }
    } else {
        // Output / bidirectional channels accept valid writes.
        let mark = capture.events_len();
        match guard(|| channel.write(&valid)) {
            Err(msg) => checker.fail("write_no_panic", format!("panicked: {msg}")),
            Ok(Ok(())) => checker.passed += 1,
            Ok(Err(err)) => {
                checker.fail("write_valid_ok", format!("valid write failed: {err}"));
                check_error_structure(checker, "write_valid_error", &err);
                let events = capture.events_from(mark);
                assert_error_event(
                    checker,
                    &events,
                    &err,
                    &driver_name,
                    &channel_name,
                    "write_valid_error_event",
                );
            }
        }
        let mark = capture.events_len();
        match guard(|| channel.read()) {
            Err(msg) => checker.fail("read_no_panic", format!("panicked: {msg}")),
            Ok(Ok(sample)) => sample_ok(
                checker,
                "read_value_matches_kind",
                &sample,
                &caps.kind,
                frame_len,
            ),
            Ok(Err(err)) => {
                check_error_structure(checker, "read_error", &err);
                let events = capture.events_from(mark);
                assert_error_event(
                    checker,
                    &events,
                    &err,
                    &driver_name,
                    &channel_name,
                    "read_error_event",
                );
            }
        }
        let batch_samples = vec![valid.clone(); batch_len];
        let mark = capture.events_len();
        match guard(|| channel.write_batch(&batch_samples)) {
            Err(msg) => checker.fail("write_batch_no_panic", format!("panicked: {msg}")),
            Ok(Ok(n)) => checker.check("write_batch_count", n == batch_samples.len(), || {
                format!("write_batch returned {n}, expected {}", batch_samples.len())
            }),
            Ok(Err(err)) => {
                check_error_structure(checker, "write_batch_error", &err);
                let events = capture.events_from(mark);
                assert_error_event(
                    checker,
                    &events,
                    &err,
                    &driver_name,
                    &channel_name,
                    "write_batch_error_event",
                );
            }
        }
        let mut out = vec![Sample::default_for(&caps.kind); batch_len];
        let mark = capture.events_len();
        match guard(|| channel.read_batch(&mut out)) {
            Err(msg) => checker.fail("read_batch_no_panic", format!("panicked: {msg}")),
            Ok(Ok(n)) => checker.check("read_batch_count", n <= out.len(), || {
                format!("read_batch returned {n} > {}", out.len())
            }),
            Ok(Err(err)) => {
                check_error_structure(checker, "read_batch_error", &err);
                let events = capture.events_from(mark);
                assert_error_event(
                    checker,
                    &events,
                    &err,
                    &driver_name,
                    &channel_name,
                    "read_batch_error_event",
                );
            }
        }
    }

    // Bus slice paths.
    if matches!(caps.kind, ChannelType::Bus) {
        if let Some(len) = frame_len {
            let payload = vec![0u8; len as usize];
            let mark = capture.events_len();
            let write_bus = guard(|| channel.write_bus(7, &payload));
            if direction == Direction::In {
                call_expect_error_from(
                    checker,
                    capture,
                    mark,
                    &driver_name,
                    &channel_name,
                    "input_write_bus_unsupported",
                    write_bus,
                    &[ErrorKind::UnsupportedCapability],
                );
            } else {
                match write_bus {
                    Err(msg) => checker.fail("write_bus_no_panic", format!("panicked: {msg}")),
                    Ok(Ok(())) => checker.passed += 1,
                    Ok(Err(err)) => {
                        checker.fail("write_bus_ok", format!("write_bus failed: {err}"));
                        check_error_structure(checker, "write_bus_error", &err);
                        let events = capture.events_from(mark);
                        assert_error_event(
                            checker,
                            &events,
                            &err,
                            &driver_name,
                            &channel_name,
                            "write_bus_error_event",
                        );
                    }
                }
            }
            let mut buf = vec![0u8; len as usize];
            let mark = capture.events_len();
            match guard(|| channel.read_bus_into(&mut buf)) {
                Err(msg) => checker.fail("read_bus_into_no_panic", format!("panicked: {msg}")),
                Ok(Ok(read)) => checker.check("read_bus_into_len", read.len <= buf.len(), || {
                    format!("read_bus_into len {} > buffer {}", read.len, buf.len())
                }),
                Ok(Err(err)) => {
                    check_error_structure(checker, "read_bus_into_error", &err);
                    let events = capture.events_from(mark);
                    assert_error_event(
                        checker,
                        &events,
                        &err,
                        &driver_name,
                        &channel_name,
                        "read_bus_into_error_event",
                    );
                }
            }
            let mut small = vec![0u8; if len > 0 { (len - 1) as usize } else { 0 }];
            let result = guard(|| channel.read_bus_into(&mut small).map(|_| ()));
            call_expect_error(
                checker,
                capture,
                &driver_name,
                &channel_name,
                "read_bus_into_small_buffer",
                result,
                &[ErrorKind::InvalidArgument, ErrorKind::UnsupportedCapability],
            );
        }
    }

    // Invalid sample type must yield a structured error and tracing event.
    let mark = capture.events_len();
    let invalid_write = guard(|| channel.write(&invalid));
    call_expect_error_from(
        checker,
        capture,
        mark,
        &driver_name,
        &channel_name,
        "write_invalid_sample",
        invalid_write,
        &[ErrorKind::InvalidArgument, ErrorKind::UnsupportedCapability],
    );

    // Safe state semantics (explicit only; accessor/caps already checked).
    if caps.safe_state {
        let safe_output = guard(|| {
            channel
                .safe_state()
                .and_then(|ss| ss.safe_output().cloned())
        });
        match safe_output {
            Err(msg) => checker.fail("safe_output_no_panic", format!("panicked: {msg}")),
            Ok(None) => checker.check("safe_output_input_none", direction == Direction::In, || {
                "safe_output() returned None for a non-input channel".to_string()
            }),
            Ok(Some(sample)) => {
                checker.check(
                    "safe_output_only_on_output",
                    direction != Direction::In,
                    || "safe_output() returned Some for an input channel".to_string(),
                );
                sample_ok(
                    checker,
                    "safe_output_matches_kind",
                    &sample,
                    &caps.kind,
                    frame_len,
                );
            }
        }
        let mark = capture.events_len();
        let entered = guard(|| match channel.safe_state() {
            Some(ss) => ss.enter_safe_state(),
            None => Err(IoError::new(ErrorKind::Internal, "safe_state")),
        });
        if direction == Direction::In {
            call_expect_error_from(
                checker,
                capture,
                mark,
                &driver_name,
                &channel_name,
                "input_safe_state_unsupported",
                entered,
                &[ErrorKind::UnsupportedCapability],
            );
        } else {
            match entered {
                Err(msg) => checker.fail("safe_state_no_panic", format!("panicked: {msg}")),
                Ok(Ok(())) => {
                    checker.passed += 1;
                    let events = capture.events_from(mark);
                    checker.check(
                        "safe_state_applied_event",
                        events.iter().any(|event| {
                            event.name == "safe_state.applied"
                                && field_is(event, "driver.name", &driver_name)
                                && field_is(event, "channel.id", &channel_name)
                        }),
                        || "missing safe_state.applied event after explicit safe state".to_string(),
                    );
                }
                Ok(Err(err)) => {
                    checker.fail(
                        "safe_state_enter_ok",
                        format!("enter_safe_state failed: {err}"),
                    );
                    check_error_structure(checker, "safe_state_error", &err);
                    let events = capture.events_from(mark);
                    assert_error_event(
                        checker,
                        &events,
                        &err,
                        &driver_name,
                        &channel_name,
                        "safe_state_error_event",
                    );
                }
            }
            // Idempotent second call.
            match guard(|| match channel.safe_state() {
                Some(ss) => ss.enter_safe_state(),
                None => Err(IoError::new(ErrorKind::Internal, "safe_state")),
            }) {
                Err(msg) => {
                    checker.fail("safe_state_idempotent_no_panic", format!("panicked: {msg}"))
                }
                Ok(Ok(())) => checker.passed += 1,
                Ok(Err(err)) => {
                    checker.fail(
                        "safe_state_idempotent_ok",
                        format!("second enter failed: {err}"),
                    );
                }
            }
        }
    }

    // Close idempotency and post-close behavior.
    let mark = capture.events_len();
    match guard(|| channel.close()) {
        Err(msg) => checker.fail("close_no_panic", format!("panicked: {msg}")),
        Ok(Ok(())) => checker.passed += 1,
        Ok(Err(err)) => {
            checker.fail("close_ok", format!("first close failed: {err}"));
        }
    }
    match guard(|| channel.close()) {
        Err(msg) => checker.fail("close_idempotent_no_panic", format!("panicked: {msg}")),
        Ok(Ok(())) => checker.passed += 1,
        Ok(Err(err)) => {
            checker.fail("close_idempotent_ok", format!("second close failed: {err}"));
        }
    }
    let close_events: Vec<_> = capture
        .events_from(mark)
        .into_iter()
        .filter(|event| event.name == "channel.close")
        .collect();
    checker.check(
        "channel_close_event_once",
        close_events.len() == 1
            && field_is(&close_events[0], "driver.name", &driver_name)
            && field_is(&close_events[0], "channel.id", &channel_name),
        || {
            format!(
                "expected exactly one channel.close event, got {}",
                close_events.len()
            )
        },
    );

    let mark = capture.events_len();
    let closed_read = guard(|| channel.read().map(|_| ()));
    call_expect_error_from(
        checker,
        capture,
        mark,
        &driver_name,
        &channel_name,
        "closed_read",
        closed_read,
        &[ErrorKind::Closed],
    );
    let mark = capture.events_len();
    let closed_write = guard(|| channel.write(&valid));
    call_expect_error_from(
        checker,
        capture,
        mark,
        &driver_name,
        &channel_name,
        "closed_write",
        closed_write,
        &[ErrorKind::Closed],
    );
    let mut out = vec![Sample::default_for(&caps.kind); 1];
    let mark = capture.events_len();
    let closed_read_batch = guard(|| channel.read_batch(&mut out).map(|_| ()));
    call_expect_error_from(
        checker,
        capture,
        mark,
        &driver_name,
        &channel_name,
        "closed_read_batch",
        closed_read_batch,
        &[ErrorKind::Closed],
    );
    let mark = capture.events_len();
    let closed_write_batch = guard(|| {
        channel
            .write_batch(std::slice::from_ref(&valid))
            .map(|_| ())
    });
    call_expect_error_from(
        checker,
        capture,
        mark,
        &driver_name,
        &channel_name,
        "closed_write_batch",
        closed_write_batch,
        &[ErrorKind::Closed],
    );
    if matches!(caps.kind, ChannelType::Bus) {
        let len = frame_len.unwrap_or(0) as usize;
        let mut buf = vec![0u8; len];
        let mark = capture.events_len();
        let closed_write_bus = guard(|| channel.write_bus(1, &vec![0u8; len]));
        call_expect_error_from(
            checker,
            capture,
            mark,
            &driver_name,
            &channel_name,
            "closed_write_bus",
            closed_write_bus,
            &[ErrorKind::Closed],
        );
        let mark = capture.events_len();
        let closed_read_bus = guard(|| channel.read_bus_into(&mut buf).map(|_| ()));
        call_expect_error_from(
            checker,
            capture,
            mark,
            &driver_name,
            &channel_name,
            "closed_read_bus",
            closed_read_bus,
            &[ErrorKind::Closed],
        );
    }
    if caps.safe_state && direction != Direction::In {
        let mark = capture.events_len();
        let closed_safe = guard(|| match channel.safe_state() {
            Some(ss) => ss.enter_safe_state(),
            None => Err(IoError::new(ErrorKind::Internal, "safe_state")),
        });
        call_expect_error_from(
            checker,
            capture,
            mark,
            &driver_name,
            &channel_name,
            "closed_safe_state",
            closed_safe,
            &[ErrorKind::Closed],
        );
    }

    validate_tracing(checker, capture);
    drop(channel);

    // Drop safety: repeated open/drop without explicit close must not panic or
    // leak resources.
    for round in 0..4 {
        match guard(|| driver.open(cfg)) {
            Err(msg) => {
                checker.fail(&format!("drop_round_{round}"), format!("panicked: {msg}"));
                break;
            }
            Ok(Ok(ch)) => {
                drop(ch);
                checker.passed += 1;
            }
            Ok(Err(err)) => {
                if auto && err.kind() == ErrorKind::UnsupportedCapability {
                    break;
                }
                checker.fail(
                    &format!("drop_round_{round}"),
                    format!("reopen failed after drop: {err}"),
                );
                break;
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn panic_message_extracts_strings() {
        let s: &str = "boom";
        let payload: &(dyn Any + Send) = &s;
        assert_eq!(panic_message(payload), "boom");
        let owned = String::from("owned");
        let payload: &(dyn Any + Send) = &owned;
        assert_eq!(panic_message(payload), "owned");
        let number = 7u32;
        let payload: &(dyn Any + Send) = &number;
        assert_eq!(panic_message(payload), "non-string panic payload");
    }

    #[test]
    fn valid_and_invalid_samples() {
        let caps = ChannelCaps {
            kind: ChannelType::AnalogOut,
            direction: Direction::Out,
            resolution_bits: Some(64),
            range: Some(Range::new(-10.0, 10.0).unwrap()),
            max_sample_rate_hz: None,
            timestamp: fh_io::TimestampCaps::NONE,
            frame_len: None,
            loopback: false,
            hardware_trigger: false,
            safe_state: false,
            max_batch: None,
            zero_copy_slice: false,
        };
        let valid = valid_value(&caps, None).unwrap();
        assert!(value_matches(&caps.kind, &valid, None));
        let invalid = invalid_value(&caps.kind);
        assert!(!value_matches(&caps.kind, &invalid, None));
        let bus = ChannelCaps {
            kind: ChannelType::Bus,
            frame_len: Some(4),
            ..caps
        };
        assert!(valid_value(&bus, Some(4)).is_ok());
        assert!(valid_value(&bus, None).is_err());
        let custom = ChannelCaps {
            kind: ChannelType::Custom("x".into()),
            ..bus
        };
        assert!(value_matches(
            &custom.kind,
            &valid_value(&custom, None).unwrap(),
            None
        ));
    }
}
