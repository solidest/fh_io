//! Zero-allocation hot path assertions using a counting global allocator
//! (NFR-03/08, AGENT.md §4/§8).
//!
//! This test crate is a reviewed allocation-accounting helper: the only
//! `unsafe` in the repository lives here to wrap `System` and count
//! allocations. Library crates remain `#![forbid(unsafe_code)]`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

struct CountingAlloc;

static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static COUNTING: AtomicBool = AtomicBool::new(false);

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.load(Ordering::SeqCst) {
            ALLOCS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if COUNTING.load(Ordering::SeqCst) {
            ALLOCS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if COUNTING.load(Ordering::SeqCst) {
            ALLOCS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

fn measure<R>(f: impl FnOnce() -> R) -> (R, usize) {
    ALLOCS.store(0, Ordering::SeqCst);
    COUNTING.store(true, Ordering::SeqCst);
    let result = f();
    COUNTING.store(false, Ordering::SeqCst);
    let count = ALLOCS.load(Ordering::SeqCst);
    (result, count)
}

use fh_io::{
    BusFrame, ChannelConfig, ChannelType, Clock, Range, Sample, SampleValue, Script, ScriptStep,
    SimBackend, SimDriver, TimeFn, TimestampSource, VirtualClock, VirtualConfig,
};
use std::sync::Arc;

#[test]
fn scalar_hot_paths_allocate_zero() {
    // Build all channels/buffers before counting.
    let clock = Arc::new(VirtualClock::new(0));
    let mut loopback = SimDriver::new()
        .with_clock(clock.clone())
        .open(
            &ChannelConfig::analog_out("dac0", Range::new(-10.0, 10.0).unwrap())
                .with_timestamp(TimestampSource::Virtual),
        )
        .unwrap();
    let mut virtual_in = SimDriver::new()
        .with_clock(clock.clone())
        .backend(SimBackend::Virtual(
            VirtualConfig::new().time_fn(TimeFn::Constant(1.0)),
        ))
        .open(
            &ChannelConfig::analog_in("adc0", Range::new(-10.0, 10.0).unwrap())
                .with_timestamp(TimestampSource::Virtual),
        )
        .unwrap();
    let mut virtual_out = SimDriver::new()
        .with_clock(clock.clone())
        .backend(SimBackend::Virtual(VirtualConfig::new()))
        .open(&ChannelConfig::digital_out("d0"))
        .unwrap();
    let mut scripted = SimDriver::new()
        .with_clock(clock.clone())
        .backend(SimBackend::Virtual(
            VirtualConfig::new().script(
                Script::new()
                    .step(ScriptStep::new(SampleValue::Analog(1.0)))
                    .step(ScriptStep::new(SampleValue::Analog(2.0))),
            ),
        ))
        .open(&ChannelConfig::analog_in(
            "adc1",
            Range::new(-10.0, 10.0).unwrap(),
        ))
        .unwrap();
    let mut replay = {
        let mut rec = fh_io::Recorder::new(
            std::io::Cursor::new(Vec::new()),
            fh_io::RecordConfig::new("dac1", ChannelType::AnalogOut),
        )
        .unwrap();
        for i in 0..4u64 {
            rec.record(&Sample {
                value: SampleValue::Analog(i as f64),
                timestamp: Some(fh_io::Timestamp {
                    ns: i,
                    source: TimestampSource::Virtual,
                }),
            })
            .unwrap();
        }
        let bytes = rec.finish().unwrap().into_inner();
        SimDriver::new()
            .with_clock(clock)
            .backend(SimBackend::Replay(fh_io::ReplayConfig::new(
                fh_io::ReplaySource::from(bytes),
            )))
            .open(&ChannelConfig::analog_out(
                "dac1",
                Range::new(-10.0, 10.0).unwrap(),
            ))
            .unwrap()
    };
    let analog_sample = Sample::new(SampleValue::Analog(2.0));
    let digital_sample = Sample::new(SampleValue::Digital(true));
    let mut batch_in: [Sample; 4] = [
        Sample::new(SampleValue::Analog(0.0)),
        Sample::new(SampleValue::Analog(0.0)),
        Sample::new(SampleValue::Analog(0.0)),
        Sample::new(SampleValue::Analog(0.0)),
    ];
    let batch_out: [Sample; 2] = [
        Sample::new(SampleValue::Analog(1.0)),
        Sample::new(SampleValue::Analog(2.0)),
    ];
    let replay_batch: [Sample; 2] = [
        Sample::new(SampleValue::Analog(0.0)),
        Sample::new(SampleValue::Analog(0.0)),
    ];
    let mut replay_batch = replay_batch;
    let bus_dummy = BusFrame::new(0, vec![0u8; 2]);
    drop(bus_dummy);
    let _ = ChannelConfig::bus("can0", 2);

    let ((), count) = measure(|| {
        // Loopback scalar write + read.
        loopback.write(&analog_sample).unwrap();
        let r = loopback.read().unwrap();
        std::hint::black_box(r);
        // Batch write + read on stack buffers.
        loopback.write_batch(&batch_out).unwrap();
        loopback.read_batch(&mut batch_in).unwrap();
        std::hint::black_box(&batch_in);
        // Virtual time function read, output write/read, batch.
        let r = virtual_in.read().unwrap();
        std::hint::black_box(r);
        virtual_out.write(&digital_sample).unwrap();
        let r = virtual_out.read().unwrap();
        std::hint::black_box(r);
        virtual_out
            .write_batch(&[digital_sample.clone(), digital_sample.clone()])
            .unwrap();
        // Scripted scalar read.
        let r = scripted.read().unwrap();
        std::hint::black_box(r);
        // Replay scalar read + batch.
        let r = replay.read().unwrap();
        std::hint::black_box(r);
        replay.read_batch(&mut replay_batch).unwrap();
        std::hint::black_box(&replay_batch);
    });
    assert_eq!(
        count, 0,
        "hot path must not allocate when no subscriber is active"
    );
    // Avoid unused-import warnings for helpers used only in setup above.
    fn _assert_traits<T: Clock>() {}
    _assert_traits::<VirtualClock>();
}
