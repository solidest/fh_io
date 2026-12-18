//! NFR-03 benchmarks: loopback abstraction overhead and batch amortization.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use criterion::{criterion_group, Criterion};
use fh_io::{ChannelConfig, ChannelType, Range, Sample, SampleValue, SimDriver};
use std::hint::black_box;
use std::time::Instant;

const SINGLE_ITERS: usize = 500_000;
const BATCH_READS: usize = 2_000;

fn direct_reference(writes: &mut u64, state: &mut f64) {
    *writes = writes.wrapping_add(1);
    *state = 1.25;
}

fn single_ns() -> (f64, f64) {
    let mut channel = SimDriver::new()
        .open(&ChannelConfig::analog_out(
            "dac0",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .unwrap();
    let sample = Sample::new(SampleValue::Analog(1.25));
    let mut writes: u64 = 0;
    let mut state: f64 = 0.0;
    let reference = common::median7(|| {
        let start = Instant::now();
        for _ in 0..SINGLE_ITERS {
            direct_reference(&mut writes, &mut state);
            black_box(state);
        }
        start.elapsed().as_nanos() as f64 / SINGLE_ITERS as f64
    });
    let single = common::median7(|| {
        let start = Instant::now();
        for _ in 0..SINGLE_ITERS {
            channel.write(&sample).unwrap();
            let read = channel.read().unwrap();
            black_box(read);
        }
        start.elapsed().as_nanos() as f64 / SINGLE_ITERS as f64
    });
    (single, reference)
}

fn batch_per_frame_ns(batch: usize) -> f64 {
    let mut channel = SimDriver::new()
        .open(&ChannelConfig::analog_out(
            "dac0",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .unwrap();
    let samples = vec![Sample::new(SampleValue::Analog(1.25)); batch];
    let mut out = vec![Sample::default_for(&ChannelType::AnalogOut); batch];
    common::median7(|| {
        let start = Instant::now();
        for _ in 0..BATCH_READS {
            channel.write_batch(&samples).unwrap();
            channel.read_batch(&mut out).unwrap();
            black_box(&out);
        }
        let total_ns = start.elapsed().as_nanos() as f64;
        total_ns / (BATCH_READS as f64 * batch as f64)
    })
}

fn gate() {
    let (single, reference) = single_ns();
    let batch64 = batch_per_frame_ns(64);
    let batch256 = batch_per_frame_ns(256);
    let overhead = (single - reference).max(0.0);
    common::emit(
        "loopback",
        &[
            ("single_ns", single),
            ("reference_ns", reference),
            ("overhead_ns", overhead),
            ("batch_64_per_frame_ns", batch64),
            ("batch_256_per_frame_ns", batch256),
        ],
    );
}

fn criterion_benches(c: &mut Criterion) {
    let mut channel = SimDriver::new()
        .open(&ChannelConfig::analog_out(
            "dac0",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .unwrap();
    let sample = Sample::new(SampleValue::Analog(1.25));
    let mut group = c.benchmark_group("loopback");
    group.bench_function("single_write_read", |b| {
        b.iter(|| {
            channel.write(&sample).unwrap();
            black_box(channel.read().unwrap());
        })
    });
    let samples = vec![sample; 64];
    let mut out = vec![Sample::default_for(&ChannelType::AnalogOut); 64];
    group.bench_function("batch_64_roundtrip", |b| {
        b.iter(|| {
            channel.write_batch(&samples).unwrap();
            channel.read_batch(&mut out).unwrap();
            black_box(&out);
        })
    });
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
