//! NFR-08 benchmark: paired tracing overhead with no subscriber.
//!
//! Compares the instrumented `Loopback` channel against the `bench-support`
//! reference channel (identical `LoopbackChannel` implementation with only the
//! tracing gate disabled). Instrumented and reference measurements are
//! interleaved pairwise and the median of paired ratios is reported to reduce
//! scheduler/frequency drift on shared CI runners.
//!
//! `cargo bench --features bench-support --bench tracing_overhead -- --gate`

#![allow(clippy::unwrap_used, clippy::expect_used)]
#![cfg_attr(not(feature = "bench-support"), allow(dead_code))]

mod common;

use criterion::{criterion_group, Criterion};
use fh_io::{
    Channel, ChannelConfig, Range, Sample, SampleValue, SimDriver, TimestampSource, VirtualClock,
};
use std::hint::black_box;
use std::time::Instant;

const SAMPLES: usize = 7;
const SINGLE_ITERS: usize = 50_000;
const BATCH_FRAMES: usize = 4096;
const BATCH_ITERS: usize = 100;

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

#[inline(never)]
fn time_single(channel: &mut dyn Channel, sample: &Sample) -> f64 {
    let start = Instant::now();
    for _ in 0..SINGLE_ITERS {
        channel.write(sample).unwrap();
        black_box(channel.read().unwrap());
    }
    start.elapsed().as_nanos() as f64 / SINGLE_ITERS as f64
}

#[inline(never)]
fn time_batch(channel: &mut dyn Channel, samples: &[Sample], out: &mut [Sample]) -> f64 {
    let start = Instant::now();
    for _ in 0..BATCH_ITERS {
        channel.write_batch(samples).unwrap();
        channel.read_batch(out).unwrap();
        black_box(&out);
    }
    start.elapsed().as_nanos() as f64 / (BATCH_ITERS * BATCH_FRAMES) as f64
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    values.get(values.len() / 2).copied().unwrap_or(0.0)
}

fn gate() {
    #[cfg(not(feature = "bench-support"))]
    {
        common::emit("tracing_overhead", &[("skipped", 1.0)]);
    }
    #[cfg(feature = "bench-support")]
    {
        let mut instrumented = black_box(instrumented_channel());
        let mut reference = black_box(reference_channel());
        let single_sample = Sample::new(SampleValue::Analog(1.25));
        let batch_samples = vec![single_sample.clone(); BATCH_FRAMES];
        let mut out_inst = vec![Sample::default_for(&fh_io::ChannelType::AnalogOut); BATCH_FRAMES];
        let mut out_ref = vec![Sample::default_for(&fh_io::ChannelType::AnalogOut); BATCH_FRAMES];

        let mut single_inst = Vec::with_capacity(SAMPLES);
        let mut single_ref = Vec::with_capacity(SAMPLES);
        let mut single_ratio = Vec::with_capacity(SAMPLES);
        let mut batch_inst = Vec::with_capacity(SAMPLES);
        let mut batch_ref = Vec::with_capacity(SAMPLES);
        let mut batch_ratio = Vec::with_capacity(SAMPLES);

        for i in 0..SAMPLES {
            // Each sample measures both channels twice in alternating order
            // (I,R,I,R or R,I,R,I) and combines the two blocks; this cancels
            // first-of-pair warmup/frequency bias on shared runners.
            let mut si = 0.0;
            let mut sr = 0.0;
            let mut bi = 0.0;
            let mut br = 0.0;
            if i % 2 == 0 {
                for _ in 0..2 {
                    si += time_single(instrumented.as_mut(), &single_sample);
                    sr += time_single(reference.as_mut(), &single_sample);
                    bi += time_batch(instrumented.as_mut(), &batch_samples, &mut out_inst);
                    br += time_batch(reference.as_mut(), &batch_samples, &mut out_ref);
                }
            } else {
                for _ in 0..2 {
                    sr += time_single(reference.as_mut(), &single_sample);
                    si += time_single(instrumented.as_mut(), &single_sample);
                    br += time_batch(reference.as_mut(), &batch_samples, &mut out_ref);
                    bi += time_batch(instrumented.as_mut(), &batch_samples, &mut out_inst);
                }
            }
            let si = si / 2.0;
            let sr = sr / 2.0;
            let bi = bi / 2.0;
            let br = br / 2.0;
            single_inst.push(si);
            single_ref.push(sr);
            single_ratio.push(if sr > 0.0 { si / sr } else { 0.0 });
            batch_inst.push(bi);
            batch_ref.push(br);
            batch_ratio.push(if br > 0.0 { bi / br } else { 0.0 });
        }

        let ratio = median(&mut batch_ratio);
        let scalar_ratio = median(&mut single_ratio);
        common::emit(
            "tracing_overhead",
            &[
                ("single_instrumented_ns", median(&mut single_inst)),
                ("single_reference_ns", median(&mut single_ref)),
                ("single_overhead_ratio", scalar_ratio),
                ("batch_per_frame_instrumented_ns", median(&mut batch_inst)),
                ("batch_per_frame_reference_ns", median(&mut batch_ref)),
                ("batch_overhead_ratio", ratio),
                ("overhead_ratio", ratio),
            ],
        );
    }
}

#[cfg_attr(feature = "bench-support", allow(unused_variables))]
fn criterion_benches(c: &mut Criterion) {
    let mut instrumented = instrumented_channel();
    let sample = Sample::new(SampleValue::Analog(1.25));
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
