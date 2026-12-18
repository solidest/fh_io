//! Property-based robustness tests (NFR-04/05, WP2-3).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use fh_io::{
    decode_replay, parse_kv, ChannelConfig, Limits, Range, RecordConfig, Recorder, ReplayMode,
    Sample, SampleValue, SimBackend, SimDriver, VirtualClock, VirtualConfig,
};
use proptest::prelude::*;
use std::sync::Arc;

proptest! {
    #[test]
    fn analog_loopback_roundtrip(value in -10.0f64..=10.0f64) {
        let mut ch = SimDriver::new()
            .open(&ChannelConfig::analog_out("dac0", Range::new(-10.0, 10.0).unwrap()))
            .unwrap();
        ch.write(&Sample::new(SampleValue::Analog(value))).unwrap();
        let read = ch.read().unwrap();
        match read.value {
            SampleValue::Analog(v) => prop_assert!((v - value).abs() < 1e-12),
            _ => prop_assert!(false, "unexpected value"),
        }
    }

    #[test]
    fn digital_loopback_roundtrip(value in any::<bool>()) {
        let mut ch = SimDriver::new()
            .open(&ChannelConfig::digital_out("d0"))
            .unwrap();
        ch.write(&Sample::new(SampleValue::Digital(value))).unwrap();
        prop_assert_eq!(ch.read().unwrap().value, SampleValue::Digital(value));
    }

    #[test]
    fn virtual_output_roundtrip(
        values in prop::collection::vec(-10.0f64..=10.0f64, 1..16)
    ) {
        let mut ch = SimDriver::new()
            .backend(SimBackend::Virtual(VirtualConfig::new()))
            .open(&ChannelConfig::analog_out("dac0", Range::new(-10.0, 10.0).unwrap()))
            .unwrap();
        for value in &values {
            ch.write(&Sample::new(SampleValue::Analog(*value))).unwrap();
            match ch.read().unwrap().value {
                SampleValue::Analog(v) => prop_assert!((v - value).abs() < 1e-12),
                _ => prop_assert!(false, "unexpected value"),
            }
        }
    }

    #[test]
    fn arbitrary_bytes_never_panic_decode_replay(
        bytes in prop::collection::vec(any::<u8>(), 0..512)
    ) {
        let limits = Limits::default();
        let _ = decode_replay(&bytes, &limits);
        // Also try with tiny limits to exercise boundary checks.
        let tiny = Limits {
            max_replay_bytes: 128,
            max_replay_records: 4,
            max_channel_name_len: 8,
            ..Default::default()
        };
        let _ = decode_replay(&bytes, &tiny);
    }

    #[test]
    fn arbitrary_bytes_never_panic_parse_kv(
        bytes in prop::collection::vec(any::<u8>(), 0..512)
    ) {
        let _ = parse_kv(&bytes, &Limits::default());
        let tiny = Limits {
            max_config_bytes: 64,
            max_config_options: 2,
            max_config_key_len: 4,
            max_config_value_len: 8,
            ..Default::default()
        };
        let _ = parse_kv(&bytes, &tiny);
    }

    #[test]
    fn bit_flips_of_valid_replay_never_panic(
        flips in prop::collection::vec((any::<usize>(), any::<u8>()), 1..6)
    ) {
        // Build a valid recording first.
        let mut rec = Recorder::new(
            std::io::Cursor::new(Vec::new()),
            RecordConfig::new("dac0", fh_io::ChannelType::AnalogOut)
                .with_mode(ReplayMode::ByTime),
        )
        .unwrap();
        for i in 0..8u64 {
            rec.record(&Sample {
                value: SampleValue::Analog((i as f64) - 4.0),
                timestamp: Some(fh_io::Timestamp {
                    ns: i * 10,
                    source: fh_io::TimestampSource::Virtual,
                }),
            })
            .unwrap();
        }
        let mut bytes = rec.finish().unwrap().into_inner();
        for (index, mask) in flips {
            if !bytes.is_empty() {
                let pos = index % bytes.len();
                bytes[pos] ^= mask;
            }
        }
        let _ = decode_replay(&bytes, &Limits::default());
    }

    #[test]
    fn script_time_fn_evaluation_is_deterministic(
        t in any::<u64>(),
        slope in -100.0f64..100.0f64,
        offset in -100.0f64..100.0f64,
    ) {
        let tf = fh_io::TimeFn::Linear { slope, offset };
        let clock = Arc::new(VirtualClock::new(t));
        let d1 = SimDriver::new()
            .with_clock(clock.clone())
            .backend(SimBackend::Virtual(VirtualConfig::new().time_fn(tf.clone())))
            .open(&ChannelConfig::analog_in("adc", Range::new(-1e13, 1e13).unwrap()));
        let d2 = SimDriver::new()
            .with_clock(clock)
            .backend(SimBackend::Virtual(VirtualConfig::new().time_fn(tf)))
            .open(&ChannelConfig::analog_in("adc", Range::new(-1e13, 1e13).unwrap()));
        match (d1, d2) {
            (Ok(mut a), Ok(mut b)) => {
                let va = a.read().unwrap().value;
                let vb = b.read().unwrap().value;
                prop_assert_eq!(va, vb);
            }
            (Err(_), Err(_)) => {}
            _ => prop_assert!(false, "inconsistent open results"),
        }
    }
}

#[cfg(feature = "doc")]
mod doc_props {
    use super::*;
    use fh_io::config::channel_config_from_doc;

    proptest! {
        #[test]
        fn arbitrary_bytes_doc_decode_never_panics(
            bytes in prop::collection::vec(any::<u8>(), 0..256)
        ) {
            if let Ok(doc) = fh_data::decode(&bytes) {
                let _ = channel_config_from_doc(&doc, &Limits::default());
                let tiny = Limits {
                    max_config_nodes: 4,
                    max_config_depth: 2,
                    max_config_options: 1,
                    ..Default::default()
                };
                let _ = channel_config_from_doc(&doc, &tiny);
            }
        }
    }
}
