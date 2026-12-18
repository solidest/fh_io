//! Deterministic output digests (FR-05/06, NFR-04).
//!
//! Uses a fixed `VirtualClock` and fixed script; no real sleeps or random
//! seeds. The digest is FNV-1a 64 over a canonical little-endian encoding of
//! the produced samples (type tag, value bytes, optional timestamp).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use fh_io::{
    ChannelConfig, ChannelType, Range, Sample, SampleValue, Script, ScriptStep, SimBackend,
    SimDriver, Timestamp, TimestampSource, VirtualClock, VirtualConfig,
};
use std::sync::Arc;

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn feed_hash(hash: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        *hash ^= *byte as u64;
        *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
}

fn encode_sample(hash: &mut u64, sample: &Sample) {
    match &sample.value {
        SampleValue::Digital(v) => {
            feed_hash(hash, &[0x01, u8::from(*v)]);
        }
        SampleValue::Analog(v) => {
            feed_hash(hash, &[0x02]);
            feed_hash(hash, &v.to_le_bytes());
        }
        SampleValue::Counter(v) => {
            feed_hash(hash, &[0x03]);
            feed_hash(hash, &v.to_le_bytes());
        }
        SampleValue::Bus(frame) => {
            feed_hash(hash, &[0x04]);
            feed_hash(hash, &frame.id.to_le_bytes());
            feed_hash(hash, &(frame.data.len() as u16).to_le_bytes());
            feed_hash(hash, &frame.data);
        }
        SampleValue::Custom(custom) => {
            feed_hash(hash, &[0x05]);
            feed_hash(hash, &custom.data);
        }
    }
    match sample.timestamp {
        Some(ts) => {
            feed_hash(hash, &[0x01]);
            feed_hash(hash, &ts.ns.to_le_bytes());
        }
        None => feed_hash(hash, &[0x00]),
    }
}

fn loopback_digest() -> u64 {
    let clock = Arc::new(VirtualClock::new(0));
    let mut ch = SimDriver::new()
        .with_clock(clock.clone())
        .open(
            &ChannelConfig::analog_out("dac0", Range::new(-10.0, 10.0).unwrap())
                .with_timestamp(TimestampSource::Virtual),
        )
        .unwrap();
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for i in 0..100 {
        let value = (i as f64) * 0.1 - 5.0;
        ch.write(&Sample::new(SampleValue::Analog(value))).unwrap();
        clock.advance_ns(1_000_000).unwrap();
        encode_sample(&mut hash, &ch.read().unwrap());
    }
    hash
}

fn virtual_digest() -> u64 {
    let clock = Arc::new(VirtualClock::new(0));
    let script = Script::new()
        .step(ScriptStep::new(SampleValue::Analog(1.0)).at(0))
        .step(ScriptStep::new(SampleValue::Analog(2.0)).at(1_000))
        .step(ScriptStep::new(SampleValue::Analog(3.0)).at(2_000));
    let mut ch = SimDriver::new()
        .with_clock(clock.clone())
        .backend(SimBackend::Virtual(
            VirtualConfig::new()
                .script(script)
                .fault(fh_io::Fault::TimeoutOnRead { nth: 2 }),
        ))
        .open(
            &ChannelConfig::analog_in("adc0", Range::new(-10.0, 10.0).unwrap())
                .with_timestamp(TimestampSource::Virtual),
        )
        .unwrap();
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for step in 0..3 {
        clock.set_ns(step as u64 * 1_000).unwrap();
        for _ in 0..2 {
            match ch.read() {
                Ok(sample) => {
                    feed_hash(&mut hash, &[0xAA]);
                    encode_sample(&mut hash, &sample);
                }
                Err(err) => {
                    feed_hash(&mut hash, &[0xEE, err.kind().code().as_u16() as u8]);
                    feed_hash(&mut hash, &[err.raw_code().unwrap_or(0) as u8]);
                }
            }
        }
    }
    hash
}

fn replay_digest() -> u64 {
    // Build a deterministic recording via Cursor, then replay it with a fixed clock.
    let samples: Vec<Sample> = (0..16)
        .map(|i| Sample {
            value: SampleValue::Analog((i as f64) * 0.5 - 4.0),
            timestamp: Some(Timestamp {
                ns: i as u64 * 100,
                source: TimestampSource::Virtual,
            }),
        })
        .collect();
    let mut recorder = fh_io::Recorder::new(
        std::io::Cursor::new(Vec::new()),
        fh_io::RecordConfig::new("dac0", ChannelType::AnalogOut),
    )
    .unwrap();
    for sample in &samples {
        recorder.record(sample).unwrap();
    }
    let bytes = recorder.finish().unwrap().into_inner();
    let clock = Arc::new(VirtualClock::new(0));
    let mut ch = SimDriver::new()
        .with_clock(clock)
        .backend(SimBackend::Replay(fh_io::ReplayConfig::new(
            fh_io::ReplaySource::from(bytes),
        )))
        .open(
            &ChannelConfig::analog_out("dac0", Range::new(-10.0, 10.0).unwrap())
                .with_timestamp(TimestampSource::Virtual),
        )
        .unwrap();
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    while let Ok(sample) = ch.read() {
        encode_sample(&mut hash, &sample);
    }
    hash
}

#[test]
fn deterministic_digests_are_stable_across_100_runs() {
    let lb = loopback_digest();
    let vt = virtual_digest();
    let rp = replay_digest();
    for _ in 0..100 {
        assert_eq!(loopback_digest(), lb);
        assert_eq!(virtual_digest(), vt);
        assert_eq!(replay_digest(), rp);
    }
    // Fixed expected digests freeze deterministic behavior across processes.
    assert_eq!(lb, LOOPBACK_DIGEST);
    assert_eq!(vt, VIRTUAL_DIGEST);
    assert_eq!(rp, REPLAY_DIGEST);
    // Keep raw FNV helper referenced/ exercised directly.
    assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
}

// Filled from the first run; kept as cross-process determinism anchors.
const LOOPBACK_DIGEST: u64 = 3800150167561235410;
const VIRTUAL_DIGEST: u64 = 14620044820386503739;
const REPLAY_DIGEST: u64 = 11373382146164673988;
