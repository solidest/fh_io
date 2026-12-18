#![no_main]

use fh_io::config::channel_config_from_doc;
use fh_io::Limits;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(doc) = fh_data::decode(data) {
        let _ = channel_config_from_doc(&doc, &Limits::default());
        let tiny = Limits {
            max_config_nodes: 8,
            max_config_depth: 3,
            max_config_options: 2,
            ..Default::default()
        };
        let _ = channel_config_from_doc(&doc, &tiny);
    }
});
