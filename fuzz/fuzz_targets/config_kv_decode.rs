#![no_main]

use fh_io::config::{channel_config_from_kv, parse_kv};
use fh_io::Limits;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let limits = Limits::default();
    if let Ok(kv) = parse_kv(data, &limits) {
        let _ = channel_config_from_kv(&kv, &limits);
    }
    let tiny = Limits {
        max_config_bytes: 128,
        max_config_options: 4,
        max_config_key_len: 8,
        max_config_value_len: 16,
        ..Default::default()
    };
    if let Ok(kv) = parse_kv(data, &tiny) {
        let _ = channel_config_from_kv(&kv, &tiny);
    }
});
