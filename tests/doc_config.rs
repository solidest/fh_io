//! `doc` feature configuration parsing tests (FR-03, WP1-6).

#![cfg(feature = "doc")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use fh_io::config::{channel_config_from_doc, parse_kv};
use fh_io::{
    ChannelConfig, ChannelType, DriverRegistry, ErrorKind, IoError, KeyValueConfig, Limits, Range,
    Sample, SampleValue, TimestampSource,
};

fn build<F: FnOnce(&mut fh_data::DocBuilder)>(f: F) -> fh_data::Doc<'static> {
    let mut builder = fh_data::DocBuilder::new();
    f(&mut builder);
    builder.finish().unwrap()
}

fn valid_doc() -> fh_data::Doc<'static> {
    build(|b| {
        b.begin_object().unwrap();
        b.key("driver").unwrap();
        b.str("sim").unwrap();
        b.key("channel").unwrap();
        b.str("dac0").unwrap();
        b.key("type").unwrap();
        b.str("analog_out").unwrap();
        b.key("range").unwrap();
        b.begin_array().unwrap();
        b.dec(-10.0).unwrap();
        b.dec(10.0).unwrap();
        b.end_array().unwrap();
        b.key("resolution_bits").unwrap();
        b.int(16).unwrap();
        b.key("max_sample_rate_hz").unwrap();
        b.int(1000).unwrap();
        b.key("timestamp").unwrap();
        b.str("virtual").unwrap();
        b.key("require_loopback").unwrap();
        b.bool(true).unwrap();
        b.key("require_hardware_trigger").unwrap();
        b.bool(false).unwrap();
        b.key("options").unwrap();
        b.begin_object().unwrap();
        b.key("baud").unwrap();
        b.str("500000").unwrap();
        b.end_object().unwrap();
        b.key("unknown_field").unwrap();
        b.str("ignored").unwrap();
        b.end_object().unwrap();
    })
}

#[test]
fn open_from_config_reads_all_fields() {
    let doc = valid_doc();
    let cfg = channel_config_from_doc(&doc, &Limits::default()).unwrap();
    assert_eq!(cfg.driver.as_deref(), Some("sim"));
    assert_eq!(cfg.channel, "dac0");
    assert_eq!(cfg.kind, ChannelType::AnalogOut);
    assert_eq!(cfg.range, Some(Range::new(-10.0, 10.0).unwrap()));
    assert_eq!(cfg.resolution_bits, Some(16));
    assert_eq!(cfg.max_sample_rate_hz, Some(1000));
    assert_eq!(cfg.timestamp, TimestampSource::Virtual);
    assert!(cfg.require_loopback);
    assert!(!cfg.require_hardware_trigger);
    assert_eq!(cfg.options.get("baud"), Some("500000"));

    let registry = DriverRegistry::with_builtin_sim();
    let mut channel = registry.open_from_config(&doc).unwrap();
    assert_eq!(channel.caps().kind, ChannelType::AnalogOut);
    channel
        .write(&Sample::new(SampleValue::Analog(4.5)))
        .unwrap();
    assert_eq!(channel.read().unwrap().value, SampleValue::Analog(4.5));
    channel.close().unwrap();
}

#[test]
fn doc_and_kv_configs_are_equivalent() {
    let doc_cfg = channel_config_from_doc(&valid_doc(), &Limits::default()).unwrap();
    let kv = parse_kv(
        b"driver=sim\nchannel=dac0\ntype=analog_out\nrange=-10,10\nresolution_bits=16\nmax_sample_rate_hz=1000\ntimestamp=virtual\nrequire_loopback=true\nrequire_hardware_trigger=false\noptions.baud=500000\n",
        &Limits::default(),
    )
    .unwrap();
    let kv_cfg = ChannelConfig::from_kv(&kv, &Limits::default()).unwrap();
    assert_eq!(doc_cfg, kv_cfg);
}

#[test]
fn malformed_documents_return_config_errors() {
    let limits = Limits::default();
    // Root not an object.
    let doc = build(|b| {
        b.begin_array().unwrap();
        b.int(1).unwrap();
        b.end_array().unwrap();
    });
    assert_eq!(
        channel_config_from_doc(&doc, &limits).unwrap_err().kind(),
        ErrorKind::Config
    );

    // Missing channel and missing type.
    for doc in [
        build(|b| {
            b.begin_object().unwrap();
            b.key("type").unwrap();
            b.str("digital_in").unwrap();
            b.end_object().unwrap();
        }),
        build(|b| {
            b.begin_object().unwrap();
            b.key("channel").unwrap();
            b.str("x").unwrap();
            b.end_object().unwrap();
        }),
    ] {
        assert_eq!(
            channel_config_from_doc(&doc, &limits).unwrap_err().kind(),
            ErrorKind::Config
        );
    }

    // Wrong value types.
    let doc = build(|b| {
        b.begin_object().unwrap();
        b.key("channel").unwrap();
        b.int(5).unwrap();
        b.key("type").unwrap();
        b.str("digital_in").unwrap();
        b.end_object().unwrap();
    });
    assert_eq!(
        channel_config_from_doc(&doc, &limits).unwrap_err().kind(),
        ErrorKind::Config
    );

    let doc = build(|b| {
        b.begin_object().unwrap();
        b.key("channel").unwrap();
        b.str("x").unwrap();
        b.key("type").unwrap();
        b.str("digital_in").unwrap();
        b.key("range").unwrap();
        b.int(1).unwrap();
        b.end_object().unwrap();
    });
    assert_eq!(
        channel_config_from_doc(&doc, &limits).unwrap_err().kind(),
        ErrorKind::Config
    );

    let doc = build(|b| {
        b.begin_object().unwrap();
        b.key("channel").unwrap();
        b.str("x").unwrap();
        b.key("type").unwrap();
        b.str("digital_in").unwrap();
        b.key("range").unwrap();
        b.begin_array().unwrap();
        b.dec(0.0).unwrap();
        b.end_array().unwrap();
        b.end_object().unwrap();
    });
    assert_eq!(
        channel_config_from_doc(&doc, &limits).unwrap_err().kind(),
        ErrorKind::Config
    );

    let doc = build(|b| {
        b.begin_object().unwrap();
        b.key("channel").unwrap();
        b.str("x").unwrap();
        b.key("type").unwrap();
        b.str("digital_in").unwrap();
        b.key("require_loopback").unwrap();
        b.str("yes").unwrap();
        b.end_object().unwrap();
    });
    assert_eq!(
        channel_config_from_doc(&doc, &limits).unwrap_err().kind(),
        ErrorKind::Config
    );

    let doc = build(|b| {
        b.begin_object().unwrap();
        b.key("channel").unwrap();
        b.str("x").unwrap();
        b.key("type").unwrap();
        b.str("digital_in").unwrap();
        b.key("options").unwrap();
        b.begin_object().unwrap();
        b.key("k").unwrap();
        b.int(1).unwrap();
        b.end_object().unwrap();
        b.end_object().unwrap();
    });
    assert_eq!(
        channel_config_from_doc(&doc, &limits).unwrap_err().kind(),
        ErrorKind::Config
    );

    // Bus requires frame_len.
    let doc = build(|b| {
        b.begin_object().unwrap();
        b.key("channel").unwrap();
        b.str("can0").unwrap();
        b.key("type").unwrap();
        b.str("bus").unwrap();
        b.end_object().unwrap();
    });
    assert_eq!(
        channel_config_from_doc(&doc, &limits).unwrap_err().kind(),
        ErrorKind::Config
    );

    // Invalid type string / timestamp string.
    let doc = build(|b| {
        b.begin_object().unwrap();
        b.key("channel").unwrap();
        b.str("x").unwrap();
        b.key("type").unwrap();
        b.str("nope").unwrap();
        b.end_object().unwrap();
    });
    assert_eq!(
        channel_config_from_doc(&doc, &limits).unwrap_err().kind(),
        ErrorKind::Config
    );
    let doc = build(|b| {
        b.begin_object().unwrap();
        b.key("channel").unwrap();
        b.str("x").unwrap();
        b.key("type").unwrap();
        b.str("digital_in").unwrap();
        b.key("timestamp").unwrap();
        b.str("tomorrow").unwrap();
        b.end_object().unwrap();
    });
    assert_eq!(
        channel_config_from_doc(&doc, &limits).unwrap_err().kind(),
        ErrorKind::Config
    );
}

#[test]
fn doc_limits_are_enforced() {
    let doc = valid_doc();
    assert_eq!(
        channel_config_from_doc(
            &doc,
            &Limits {
                max_config_nodes: 2,
                ..Default::default()
            }
        )
        .unwrap_err()
        .kind(),
        ErrorKind::ResourceLimit
    );
    assert_eq!(
        channel_config_from_doc(
            &doc,
            &Limits {
                max_config_depth: 1,
                ..Default::default()
            }
        )
        .unwrap_err()
        .kind(),
        ErrorKind::ResourceLimit
    );
    assert_eq!(
        channel_config_from_doc(
            &doc,
            &Limits {
                max_config_options: 0,
                ..Default::default()
            }
        )
        .unwrap_err()
        .kind(),
        ErrorKind::ResourceLimit
    );
    assert_eq!(
        channel_config_from_doc(
            &doc,
            &Limits {
                max_config_key_len: 3,
                ..Default::default()
            }
        )
        .unwrap_err()
        .kind(),
        ErrorKind::ResourceLimit
    );
    assert_eq!(
        channel_config_from_doc(
            &doc,
            &Limits {
                max_config_value_len: 2,
                ..Default::default()
            }
        )
        .unwrap_err()
        .kind(),
        ErrorKind::ResourceLimit
    );
}

#[test]
fn open_from_config_propagates_registry_errors() {
    let registry = DriverRegistry::with_builtin_sim();
    let doc = build(|b| {
        b.begin_object().unwrap();
        b.key("driver").unwrap();
        b.str("missing").unwrap();
        b.key("channel").unwrap();
        b.str("x").unwrap();
        b.key("type").unwrap();
        b.str("digital_in").unwrap();
        b.end_object().unwrap();
    });
    let err: IoError = match registry.open_from_config(&doc) {
        Err(err) => err,
        Ok(_) => panic!("expected error"),
    };
    assert_eq!(err.kind(), ErrorKind::NotFound);
    // Byte counts for [min,max] via doc with ints (dec/integer acceptance).
    let doc = build(|b| {
        b.begin_object().unwrap();
        b.key("driver").unwrap();
        b.str("sim").unwrap();
        b.key("channel").unwrap();
        b.str("adc0").unwrap();
        b.key("type").unwrap();
        b.str("analog_in").unwrap();
        b.key("range").unwrap();
        b.begin_array().unwrap();
        b.int(-5).unwrap();
        b.int(5).unwrap();
        b.end_array().unwrap();
        b.key("options").unwrap();
        b.begin_object().unwrap();
        b.end_object().unwrap();
        b.end_object().unwrap();
    });
    let mut ch = registry.open_from_config(&doc).unwrap();
    assert_eq!(ch.caps().kind, ChannelType::AnalogIn);
    assert_eq!(ch.caps().range, Some(Range::new(-5.0, 5.0).unwrap()));
    ch.write(&Sample::new(SampleValue::Analog(1.0))).unwrap();
    // KeyValueConfig::insert_with_limits path.
    let mut kv = KeyValueConfig::new();
    kv.insert("a", "b").unwrap();
    assert_eq!(kv.get("a"), Some("b"));
}

#[test]
fn doc_field_type_and_value_errors() {
    let limits = Limits::default();
    let bad_docs = vec![
        // driver wrong type / empty
        build(|b| {
            b.begin_object().unwrap();
            b.key("driver").unwrap();
            b.int(1).unwrap();
            b.key("channel").unwrap();
            b.str("x").unwrap();
            b.key("type").unwrap();
            b.str("digital_in").unwrap();
            b.end_object().unwrap();
        }),
        build(|b| {
            b.begin_object().unwrap();
            b.key("driver").unwrap();
            b.str("").unwrap();
            b.key("channel").unwrap();
            b.str("x").unwrap();
            b.key("type").unwrap();
            b.str("digital_in").unwrap();
            b.end_object().unwrap();
        }),
        // channel empty
        build(|b| {
            b.begin_object().unwrap();
            b.key("channel").unwrap();
            b.str("").unwrap();
            b.key("type").unwrap();
            b.str("digital_in").unwrap();
            b.end_object().unwrap();
        }),
        // range wrong element types / count / bounds
        build(|b| {
            b.begin_object().unwrap();
            b.key("channel").unwrap();
            b.str("x").unwrap();
            b.key("type").unwrap();
            b.str("analog_in").unwrap();
            b.key("range").unwrap();
            b.begin_array().unwrap();
            b.str("-1").unwrap();
            b.dec(1.0).unwrap();
            b.end_array().unwrap();
            b.end_object().unwrap();
        }),
        build(|b| {
            b.begin_object().unwrap();
            b.key("channel").unwrap();
            b.str("x").unwrap();
            b.key("type").unwrap();
            b.str("analog_in").unwrap();
            b.key("range").unwrap();
            b.begin_array().unwrap();
            b.dec(1.0).unwrap();
            b.dec(-1.0).unwrap();
            b.end_array().unwrap();
            b.end_object().unwrap();
        }),
        // non-integer / too large numeric fields
        build(|b| {
            b.begin_object().unwrap();
            b.key("channel").unwrap();
            b.str("x").unwrap();
            b.key("type").unwrap();
            b.str("digital_in").unwrap();
            b.key("resolution_bits").unwrap();
            b.str("16").unwrap();
            b.end_object().unwrap();
        }),
        build(|b| {
            b.begin_object().unwrap();
            b.key("channel").unwrap();
            b.str("x").unwrap();
            b.key("type").unwrap();
            b.str("digital_in").unwrap();
            b.key("resolution_bits").unwrap();
            b.int(300).unwrap();
            b.end_object().unwrap();
        }),
        build(|b| {
            b.begin_object().unwrap();
            b.key("channel").unwrap();
            b.str("x").unwrap();
            b.key("type").unwrap();
            b.str("digital_in").unwrap();
            b.key("max_sample_rate_hz").unwrap();
            b.int(-1).unwrap();
            b.end_object().unwrap();
        }),
        build(|b| {
            b.begin_object().unwrap();
            b.key("channel").unwrap();
            b.str("x").unwrap();
            b.key("type").unwrap();
            b.str("digital_in").unwrap();
            b.key("frame_len").unwrap();
            b.int(70000).unwrap();
            b.end_object().unwrap();
        }),
        // timestamp wrong type
        build(|b| {
            b.begin_object().unwrap();
            b.key("channel").unwrap();
            b.str("x").unwrap();
            b.key("type").unwrap();
            b.str("digital_in").unwrap();
            b.key("timestamp").unwrap();
            b.int(1).unwrap();
            b.end_object().unwrap();
        }),
        // bool fields wrong type
        build(|b| {
            b.begin_object().unwrap();
            b.key("channel").unwrap();
            b.str("x").unwrap();
            b.key("type").unwrap();
            b.str("digital_in").unwrap();
            b.key("require_hardware_trigger").unwrap();
            b.str("true").unwrap();
            b.end_object().unwrap();
        }),
        // options not object / value not string
        build(|b| {
            b.begin_object().unwrap();
            b.key("channel").unwrap();
            b.str("x").unwrap();
            b.key("type").unwrap();
            b.str("digital_in").unwrap();
            b.key("options").unwrap();
            b.int(1).unwrap();
            b.end_object().unwrap();
        }),
        build(|b| {
            b.begin_object().unwrap();
            b.key("channel").unwrap();
            b.str("x").unwrap();
            b.key("type").unwrap();
            b.str("digital_in").unwrap();
            b.key("options").unwrap();
            b.begin_object().unwrap();
            b.key("k").unwrap();
            b.bool(true).unwrap();
            b.end_object().unwrap();
            b.end_object().unwrap();
        }),
    ];
    for doc in bad_docs {
        let kind = channel_config_from_doc(&doc, &limits).unwrap_err().kind();
        assert!(
            matches!(kind, ErrorKind::Config | ErrorKind::InvalidArgument),
            "unexpected error kind {kind:?}"
        );
    }
    // Valid bus config with frame_len and custom type.
    let doc = build(|b| {
        b.begin_object().unwrap();
        b.key("channel").unwrap();
        b.str("can0").unwrap();
        b.key("type").unwrap();
        b.str("bus").unwrap();
        b.key("frame_len").unwrap();
        b.int(8).unwrap();
        b.end_object().unwrap();
    });
    let cfg = channel_config_from_doc(&doc, &limits).unwrap();
    assert_eq!(cfg.kind, ChannelType::Bus);
    assert_eq!(cfg.frame_len, Some(8));
    let doc = build(|b| {
        b.begin_object().unwrap();
        b.key("channel").unwrap();
        b.str("c0").unwrap();
        b.key("type").unwrap();
        b.str("custom:vendor").unwrap();
        b.end_object().unwrap();
    });
    let cfg = channel_config_from_doc(&doc, &limits).unwrap();
    assert_eq!(cfg.kind, ChannelType::Custom("vendor".into()));
}
