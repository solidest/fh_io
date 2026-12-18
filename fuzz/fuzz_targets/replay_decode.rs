#![no_main]

use fh_io::{decode_replay, Limits};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = decode_replay(data, &Limits::default());
    // Exercise tight limits as well so boundary checks never panic.
    let tiny = Limits {
        max_replay_bytes: 256,
        max_replay_records: 8,
        max_channel_name_len: 16,
        max_frame_len: 32,
        ..Default::default()
    };
    let _ = decode_replay(data, &tiny);
});
