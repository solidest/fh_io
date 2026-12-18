//! NFR-08 benchmark: paired tracing overhead with no subscriber.
//!
//! Compares the instrumented `Loopback` channel against the `bench-support`
//! reference channel (identical hot-path work without tracing calls). Run with
//! `--features bench-support` to produce metrics:
//!
//! `cargo bench --features bench-support --bench tracing_overhead -- --gate`

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use criterion::{criterion_group, Criterion};
use fh_io::{
    Channel, ChannelConfig, Range, Sample, SampleValue, SimDriver, TimestampSource, VirtualClock,
};
use std::hint::black_box;
use std::time::Instant;

const ITERS: usize = 500_000;
const BATCH_FRAMES: usize = 1024;
const BATCH_ITERS: usize = 2_000;

fn hot_config() -> ChannelConfig {
    ChannelConfig::analog_out("dac0", Range::new(-10.0, 10.0).unwrap())
        .with_timestamp(TimestampSource::Virtual)
}

fn instrumented_channel() -> Box<dyn Channel> {
    let clock = std::sync::Arc::new(VirtualClock::new(1_000));
    let config = hot_config();
    SimDriver::new().with_clock(clock).open(&config).unwrap()
}

#[cfg(feature = "bench-support")]
fn reference_channel() -> Box<dyn Channel> {
    let clock = std::sync::Arc::new(VirtualClock::new(1_000));
    let config = hot_config();
    fh_io::bench_support::reference_loopback_channel(&config, clock).unwrap()
}

fn measure(channel: &mut dyn Channel) -> (f64, f64) {
    let sample = Sample::new(SampleValue::Analog(1.25));
    let single = common::median7(|| {
        let start = Instant::now();
        for _ in 0..ITERS {
            channel.write(&sample).unwrap();
            black_box(channel.read().unwrap());
        }
        start.elapsed().as_nanos() as f64 / ITERS as f64
    });
    let samples = vec![sample; BATCH_FRAMES];
    let mut out = vec![Sample::default_for(&fh_io::ChannelType::AnalogOut); BATCH_FRAMES];
    let batch = common::median7(|| {
        let start = Instant::now();
        for _ in 0..BATCH_ITERS {
            channel.write_batch(&samples).unwrap();
            channel.read_batch(&mut out).unwrap();
            black_box(&out);
        }
        start.elapsed().as_nanos() as f64 / BATCH_ITERS as f64
    });
    (single, batch)
}

fn gate() {
    #[cfg(not(feature = "bench-support"))]
    {
        common::emit("tracing_overhead", &[("skipped", 1.0)]);
    }
    #[cfg(feature = "bench-support")]
    {
        let mut reference = black_box(reference_channel());
        let mut instrumented = black_box(instrumented_channel());
        let (ref_single, ref_batch) = measure(reference.as_mut());
        let (inst_single, inst_batch) = measure(instrumented.as_mut());
        let single_ratio = if ref_single > 0.0 {
            inst_single / ref_single
        } else {
            0.0
        };
        let batch_ratio = if ref_batch > 0.0 {
            inst_batch / ref_batch
        } else {
            0.0
        };
        common::emit(
            "tracing_overhead",
            &[
                ("single_instrumented_ns", inst_single),
                ("single_reference_ns", ref_single),
                ("single_overhead_ratio", single_ratio),
                ("batch1024_instrumented_ns", inst_batch),
                ("batch1024_reference_ns", ref_batch),
                ("batch1024_overhead_ratio", batch_ratio),
                ("overhead_ratio", batch_ratio),
            ],
        );
    }
}

#[cfg_attr(feature = "bench-support", allow(unused_variables))]
fn criterion_benches(c: &mut Criterion) {
    let mut instrumented = instrumented_channel();
    let sample = Sample::new(SampleValue::Digital(true));
    let samples = vec![sample.clone(); 64];
    let mut out = vec![Sample::default_for(&fh_io::ChannelType::AnalogOut); 64];
    let mut group = c.benchmark_group("tracing_overhead");
    group.bench_function("instrumented_loopback", |b| {
        b.iter(|| {
            instrumented.write(&sample).unwrap();
            black_box(instrumented.read().unwrap());
        })
    });
    group.bench_function("instrumented_batch64", |b| {
        b.iter(|| {
            instrumented.write_batch(&samples).unwrap();
            instrumented.read_batch(&mut out).unwrap();
            black_box(&out);
        })
    });
    #[cfg(feature = "bench-support")]
    {
        let mut reference = reference_channel();
        group.bench_function("bare_reference", |b| {
            b.iter(|| {
                reference.write(&sample).unwrap();
                black_box(reference.read().unwrap());
            })
        });
    }
    group.finish();
}

fn main() {
    if common::is_gate() {
        gate();
        return;
    }
    let mut criterion = Criterion::default().configure_from_args();
    criterion_benches(&mut criterion);
    criterion.final_summary();
}

criterion_group! {
    name = _unused_group;
    config = Criterion::default();
    targets = dummy_target
}

fn dummy_target(_c: &mut Criterion) {}
