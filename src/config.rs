//! Channel configuration, key-value configuration, resource limits and
//! optional `fh_data::Doc` configuration parsing (FR-03).

use crate::caps::{ChannelType, Range};
use crate::error::{ErrorKind, IoError};
use crate::sample::TimestampSource;

/// Resource limit constants (DESIGN §8.2).
pub mod limits {
    /// Maximum channel name length in bytes.
    pub const MAX_CHANNEL_NAME_LEN: usize = 128;
    /// Maximum bus frame length in bytes.
    pub const MAX_FRAME_LEN: usize = 4096;
    /// Maximum items per batch call.
    pub const MAX_BATCH_ITEMS: usize = 4096;
    /// Maximum configuration nodes.
    pub const MAX_CONFIG_NODES: usize = 4096;
    /// Maximum configuration nesting depth.
    pub const MAX_CONFIG_DEPTH: usize = 16;
    /// Maximum configuration options entries.
    pub const MAX_CONFIG_OPTIONS: usize = 64;
    /// Maximum option key length in bytes.
    pub const MAX_CONFIG_KEY_LEN: usize = 64;
    /// Maximum option value length in bytes.
    pub const MAX_CONFIG_VALUE_LEN: usize = 1024;
    /// Maximum configuration input size in bytes.
    pub const MAX_CONFIG_BYTES: usize = 1024 * 1024;
    /// Maximum replay file size in bytes.
    pub const MAX_REPLAY_BYTES: usize = 64 * 1024 * 1024;
    /// Maximum replay record count.
    pub const MAX_REPLAY_RECORDS: usize = 1_000_000;
    /// Maximum faults per simulated channel.
    pub const MAX_FAULTS_PER_CHANNEL: usize = 64;
    /// Maximum script steps.
    pub const MAX_SCRIPT_STEPS: usize = 1_000_000;
}

/// Tunable copy of all resource limits; tests may shrink values to exercise
/// boundary handling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Maximum channel name length in bytes.
    pub max_channel_name_len: usize,
    /// Maximum bus frame length in bytes.
    pub max_frame_len: usize,
    /// Maximum items per batch call.
    pub max_batch_items: usize,
    /// Maximum configuration nodes.
    pub max_config_nodes: usize,
    /// Maximum configuration nesting depth.
    pub max_config_depth: usize,
    /// Maximum configuration options entries.
    pub max_config_options: usize,
    /// Maximum option key length in bytes.
    pub max_config_key_len: usize,
    /// Maximum option value length in bytes.
    pub max_config_value_len: usize,
    /// Maximum configuration input size in bytes.
    pub max_config_bytes: usize,
    /// Maximum replay file size in bytes.
    pub max_replay_bytes: usize,
    /// Maximum replay record count.
    pub max_replay_records: usize,
    /// Maximum faults per simulated channel.
    pub max_faults_per_channel: usize,
    /// Maximum script steps.
    pub max_script_steps: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_channel_name_len: limits::MAX_CHANNEL_NAME_LEN,
            max_frame_len: limits::MAX_FRAME_LEN,
            max_batch_items: limits::MAX_BATCH_ITEMS,
            max_config_nodes: limits::MAX_CONFIG_NODES,
            max_config_depth: limits::MAX_CONFIG_DEPTH,
            max_config_options: limits::MAX_CONFIG_OPTIONS,
            max_config_key_len: limits::MAX_CONFIG_KEY_LEN,
            max_config_value_len: limits::MAX_CONFIG_VALUE_LEN,
            max_config_bytes: limits::MAX_CONFIG_BYTES,
            max_replay_bytes: limits::MAX_REPLAY_BYTES,
            max_replay_records: limits::MAX_REPLAY_RECORDS,
            max_faults_per_channel: limits::MAX_FAULTS_PER_CHANNEL,
            max_script_steps: limits::MAX_SCRIPT_STEPS,
        }
    }
}

/// Ordered key-value options map used by drivers and configuration entrypoints.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyValueConfig {
    entries: Vec<(String, String)>,
}

impl KeyValueConfig {
    /// Creates an empty options map.
    pub fn new() -> Self {
        KeyValueConfig {
            entries: Vec::new(),
        }
    }

    /// Inserts or replaces a key using the default limits.
    pub fn insert(
        &mut self,
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<(), IoError> {
        self.insert_with_limits(key, value, &Limits::default())
    }

    /// Inserts or replaces a key using explicit limits.
    pub fn insert_with_limits(
        &mut self,
        key: impl Into<String>,
        value: impl Into<String>,
        limits: &Limits,
    ) -> Result<(), IoError> {
        let key = key.into();
        let value = value.into();
        if key.is_empty() {
            return Err(IoError::new(ErrorKind::InvalidArgument, "config")
                .with_detail("option key must not be empty"));
        }
        if key.len() > limits.max_config_key_len {
            return Err(IoError::new(ErrorKind::ResourceLimit, "config")
                .with_detail("option key exceeds MAX_CONFIG_KEY_LEN"));
        }
        if value.len() > limits.max_config_value_len {
            return Err(IoError::new(ErrorKind::ResourceLimit, "config")
                .with_detail("option value exceeds MAX_CONFIG_VALUE_LEN"));
        }
        if let Some(entry) = self.entries.iter_mut().find(|(k, _)| k == &key) {
            entry.1 = value;
            return Ok(());
        }
        if self.entries.len() >= limits.max_config_options {
            return Err(IoError::new(ErrorKind::ResourceLimit, "config")
                .with_detail("options exceed MAX_CONFIG_OPTIONS"));
        }
        self.entries.push((key, value));
        Ok(())
    }

    /// Returns the value of `key`, if present.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns true when there are no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Iterates over key-value pairs in insertion order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// Validates entry count and sizes against `limits`.
    pub fn validate(&self, limits: &Limits) -> Result<(), IoError> {
        if self.entries.len() > limits.max_config_options {
            return Err(IoError::new(ErrorKind::ResourceLimit, "config")
                .with_detail("options exceed MAX_CONFIG_OPTIONS"));
        }
        let mut total = 0usize;
        for (key, value) in &self.entries {
            if key.is_empty() {
                return Err(IoError::new(ErrorKind::InvalidArgument, "config")
                    .with_detail("option key must not be empty"));
            }
            if key.len() > limits.max_config_key_len {
                return Err(IoError::new(ErrorKind::ResourceLimit, "config")
                    .with_detail("option key exceeds MAX_CONFIG_KEY_LEN"));
            }
            if value.len() > limits.max_config_value_len {
                return Err(IoError::new(ErrorKind::ResourceLimit, "config")
                    .with_detail("option value exceeds MAX_CONFIG_VALUE_LEN"));
            }
            total = total
                .checked_add(key.len())
                .and_then(|n| n.checked_add(value.len()))
                .and_then(|n| n.checked_add(2))
                .ok_or_else(|| {
                    IoError::new(ErrorKind::ResourceLimit, "config")
                        .with_detail("options size overflow")
                })?;
            if total > limits.max_config_bytes {
                return Err(IoError::new(ErrorKind::ResourceLimit, "config")
                    .with_detail("options exceed MAX_CONFIG_BYTES"));
            }
        }
        Ok(())
    }
}

/// Parses `key=value` lines (UTF-8) into a [`KeyValueConfig`].
///
/// Empty lines and lines starting with `#` are ignored. Invalid UTF-8, missing
/// `=`, duplicate keys and limit violations are rejected without panicking.
pub fn parse_kv(bytes: &[u8], limits: &Limits) -> Result<KeyValueConfig, IoError> {
    if bytes.len() > limits.max_config_bytes {
        return Err(IoError::new(ErrorKind::ResourceLimit, "config")
            .with_detail("configuration exceeds MAX_CONFIG_BYTES"));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| IoError::new(ErrorKind::Config, "config").with_detail("invalid UTF-8"))?;
    let mut config = KeyValueConfig::new();
    for raw_line in text.split('\n') {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line.split_once('=').ok_or_else(|| {
            IoError::new(ErrorKind::Config, "config").with_detail("line missing '='")
        })?;
        let key = key.trim();
        let value = value.trim();
        if key.is_empty() {
            return Err(IoError::new(ErrorKind::Config, "config").with_detail("empty key"));
        }
        if config.get(key).is_some() {
            return Err(IoError::new(ErrorKind::Config, "config").with_detail("duplicate key"));
        }
        config.insert_with_limits(key, value, limits)?;
    }
    config.validate(limits)?;
    Ok(config)
}

/// Channel configuration passed to `Driver::open` / `DriverRegistry::open`.
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelConfig {
    /// Registered driver name; `None` is allowed only for direct driver open.
    pub driver: Option<String>,
    /// Logical channel name/address (non-empty, ≤ 128 bytes).
    pub channel: String,
    /// Channel type.
    pub kind: ChannelType,
    /// Requested numeric range.
    pub range: Option<Range>,
    /// Requested resolution in bits.
    pub resolution_bits: Option<u8>,
    /// Requested maximum sample rate in Hz.
    pub max_sample_rate_hz: Option<u32>,
    /// Fixed bus frame length; required for `Bus` channels.
    pub frame_len: Option<u16>,
    /// Requested timestamp source.
    pub timestamp: TimestampSource,
    /// Require loopback support.
    pub require_loopback: bool,
    /// Require hardware trigger support.
    pub require_hardware_trigger: bool,
    /// Driver-private key-value options.
    pub options: KeyValueConfig,
}

impl ChannelConfig {
    fn base(channel: impl Into<String>, kind: ChannelType) -> Self {
        ChannelConfig {
            driver: None,
            channel: channel.into(),
            kind,
            range: None,
            resolution_bits: None,
            max_sample_rate_hz: None,
            frame_len: None,
            timestamp: TimestampSource::None,
            require_loopback: false,
            require_hardware_trigger: false,
            options: KeyValueConfig::new(),
        }
    }

    /// Creates a digital input configuration.
    pub fn digital_in(channel: impl Into<String>) -> Self {
        Self::base(channel, ChannelType::DigitalIn)
    }

    /// Creates a digital output configuration.
    pub fn digital_out(channel: impl Into<String>) -> Self {
        Self::base(channel, ChannelType::DigitalOut)
    }

    /// Creates an analog input configuration with the given range.
    pub fn analog_in(channel: impl Into<String>, range: Range) -> Self {
        let mut cfg = Self::base(channel, ChannelType::AnalogIn);
        cfg.range = Some(range);
        cfg
    }

    /// Creates an analog output configuration with the given range.
    pub fn analog_out(channel: impl Into<String>, range: Range) -> Self {
        let mut cfg = Self::base(channel, ChannelType::AnalogOut);
        cfg.range = Some(range);
        cfg
    }

    /// Creates a counter configuration.
    pub fn counter(channel: impl Into<String>) -> Self {
        Self::base(channel, ChannelType::Counter)
    }

    /// Creates a bus configuration with a fixed frame length.
    pub fn bus(channel: impl Into<String>, frame_len: u16) -> Self {
        let mut cfg = Self::base(channel, ChannelType::Bus);
        cfg.frame_len = Some(frame_len);
        cfg
    }

    /// Creates a custom channel configuration.
    pub fn custom(channel: impl Into<String>, type_name: impl Into<String>) -> Self {
        Self::base(channel, ChannelType::Custom(type_name.into()))
    }

    /// Sets the driver name.
    pub fn with_driver(mut self, driver: impl Into<String>) -> Self {
        self.driver = Some(driver.into());
        self
    }

    /// Sets the numeric range.
    pub fn with_range(mut self, range: Range) -> Self {
        self.range = Some(range);
        self
    }

    /// Sets the resolution in bits.
    pub fn with_resolution_bits(mut self, bits: u8) -> Self {
        self.resolution_bits = Some(bits);
        self
    }

    /// Sets the maximum sample rate in Hz.
    pub fn with_max_sample_rate_hz(mut self, hz: u32) -> Self {
        self.max_sample_rate_hz = Some(hz);
        self
    }

    /// Sets the bus frame length.
    pub fn with_frame_len(mut self, frame_len: u16) -> Self {
        self.frame_len = Some(frame_len);
        self
    }

    /// Sets the timestamp source.
    pub fn with_timestamp(mut self, source: TimestampSource) -> Self {
        self.timestamp = source;
        self
    }

    /// Requires loopback support.
    pub fn require_loopback(mut self, required: bool) -> Self {
        self.require_loopback = required;
        self
    }

    /// Requires hardware trigger support.
    pub fn require_hardware_trigger(mut self, required: bool) -> Self {
        self.require_hardware_trigger = required;
        self
    }

    /// Adds a driver-private option.
    pub fn with_option(
        mut self,
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<Self, IoError> {
        self.options.insert(key, value)?;
        Ok(self)
    }

    /// Replaces the options map.
    pub fn with_options(mut self, options: KeyValueConfig) -> Self {
        self.options = options;
        self
    }

    /// Validates the configuration structure against `limits`.
    pub fn validate(&self, limits: &Limits) -> Result<(), IoError> {
        validate_config(self, limits)
    }

    /// Parses a channel configuration from a [`KeyValueConfig`].
    pub fn from_kv(kv: &KeyValueConfig, limits: &Limits) -> Result<Self, IoError> {
        channel_config_from_kv(kv, limits)
    }

    /// Parses a channel configuration from an `fh_data::Doc` (requires feature `doc`).
    #[cfg(feature = "doc")]
    pub fn from_doc(doc: &fh_data::Doc<'_>, limits: &Limits) -> Result<Self, IoError> {
        channel_config_from_doc(doc, limits)
    }
}

fn config_error(detail: &'static str) -> IoError {
    IoError::new(ErrorKind::Config, "config").with_detail(detail)
}

/// Validates configuration structure and limits.
pub fn validate_config(cfg: &ChannelConfig, limits: &Limits) -> Result<(), IoError> {
    if cfg.channel.is_empty() {
        return Err(IoError::new(ErrorKind::InvalidArgument, "config")
            .with_detail("channel name must not be empty"));
    }
    if cfg.channel.len() > limits.max_channel_name_len {
        return Err(IoError::new(ErrorKind::ResourceLimit, "config")
            .with_detail("channel name exceeds MAX_CHANNEL_NAME_LEN"));
    }
    if let Some(driver) = &cfg.driver {
        if driver.is_empty() {
            return Err(IoError::new(ErrorKind::InvalidArgument, "config")
                .with_detail("driver name must not be empty"));
        }
        if driver.len() > limits.max_channel_name_len {
            return Err(IoError::new(ErrorKind::ResourceLimit, "config")
                .with_detail("driver name exceeds MAX_CHANNEL_NAME_LEN"));
        }
    }
    if let ChannelType::Custom(name) = &cfg.kind {
        if name.is_empty() {
            return Err(IoError::new(ErrorKind::InvalidArgument, "config")
                .with_detail("custom channel type name must not be empty"));
        }
        if name.len() > limits.max_channel_name_len {
            return Err(IoError::new(ErrorKind::ResourceLimit, "config")
                .with_detail("custom channel type name exceeds MAX_CHANNEL_NAME_LEN"));
        }
    }
    if let Some(range) = &cfg.range {
        if !range.min.is_finite() || !range.max.is_finite() || range.min >= range.max {
            return Err(IoError::new(ErrorKind::InvalidArgument, "config")
                .with_detail("range must be finite with min < max"));
        }
    }
    if let Some(bits) = cfg.resolution_bits {
        if !(1..=64).contains(&bits) {
            return Err(IoError::new(ErrorKind::InvalidArgument, "config")
                .with_detail("resolution_bits must be in 1..=64"));
        }
    }
    if cfg.max_sample_rate_hz == Some(0) {
        return Err(IoError::new(ErrorKind::InvalidArgument, "config")
            .with_detail("max_sample_rate_hz must be greater than zero"));
    }
    if let Some(frame_len) = cfg.frame_len {
        if frame_len == 0 || frame_len as usize > limits.max_frame_len {
            return Err(IoError::new(ErrorKind::InvalidArgument, "config")
                .with_detail("frame_len must be in 1..=MAX_FRAME_LEN"));
        }
    }
    if matches!(cfg.kind, ChannelType::Bus) && cfg.frame_len.is_none() {
        return Err(IoError::new(ErrorKind::InvalidArgument, "config")
            .with_detail("bus configuration requires frame_len"));
    }
    cfg.options.validate(limits)?;
    Ok(())
}

fn parse_u64_field(value: &str, name: &'static str) -> Result<u64, IoError> {
    value.parse::<u64>().map_err(|_| config_error(name))
}

fn parse_bool_field(value: &str, name: &'static str) -> Result<bool, IoError> {
    match value {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => Err(config_error(name)),
    }
}

/// Parses a [`ChannelConfig`] from a [`KeyValueConfig`].
///
/// Recognized keys: `driver`, `channel`, `type`, `range` (`min,max`),
/// `resolution_bits`, `max_sample_rate_hz`, `frame_len`, `timestamp`,
/// `require_loopback`, `require_hardware_trigger` and `options.<key>`
/// (also accepted as `option.<key>`). Unknown keys are ignored.
pub fn channel_config_from_kv(
    kv: &KeyValueConfig,
    limits: &Limits,
) -> Result<ChannelConfig, IoError> {
    kv.validate(limits)?;
    let channel = kv
        .get("channel")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| config_error("missing channel"))?;
    let type_text = kv.get("type").ok_or_else(|| config_error("missing type"))?;
    let kind = ChannelType::parse(type_text).ok_or_else(|| config_error("invalid type"))?;
    let mut cfg = ChannelConfig::base(channel, kind);

    if let Some(driver) = kv.get("driver") {
        if driver.is_empty() {
            return Err(config_error("empty driver"));
        }
        cfg.driver = Some(driver.to_string());
    }
    if let Some(range_text) = kv.get("range") {
        let (min_text, max_text) = range_text
            .split_once(',')
            .ok_or_else(|| config_error("range must be min,max"))?;
        let min = min_text
            .trim()
            .parse::<f64>()
            .map_err(|_| config_error("invalid range min"))?;
        let max = max_text
            .trim()
            .parse::<f64>()
            .map_err(|_| config_error("invalid range max"))?;
        cfg.range = Some(Range::new(min, max)?);
    }
    if let Some(text) = kv.get("resolution_bits") {
        let value = parse_u64_field(text, "invalid resolution_bits")?;
        let bits = u8::try_from(value).map_err(|_| config_error("invalid resolution_bits"))?;
        cfg.resolution_bits = Some(bits);
    }
    if let Some(text) = kv.get("max_sample_rate_hz") {
        let value = parse_u64_field(text, "invalid max_sample_rate_hz")?;
        let hz = u32::try_from(value).map_err(|_| config_error("invalid max_sample_rate_hz"))?;
        cfg.max_sample_rate_hz = Some(hz);
    }
    if let Some(text) = kv.get("frame_len") {
        let value = parse_u64_field(text, "invalid frame_len")?;
        let len = u16::try_from(value).map_err(|_| config_error("invalid frame_len"))?;
        cfg.frame_len = Some(len);
    }
    if let Some(text) = kv.get("timestamp") {
        cfg.timestamp =
            TimestampSource::parse(text).ok_or_else(|| config_error("invalid timestamp"))?;
    }
    if let Some(text) = kv.get("require_loopback") {
        cfg.require_loopback = parse_bool_field(text, "invalid require_loopback")?;
    }
    if let Some(text) = kv.get("require_hardware_trigger") {
        cfg.require_hardware_trigger = parse_bool_field(text, "invalid require_hardware_trigger")?;
    }
    for (key, value) in kv.iter() {
        let option_key = key
            .strip_prefix("options.")
            .or_else(|| key.strip_prefix("option."));
        if let Some(option_key) = option_key {
            cfg.options.insert_with_limits(option_key, value, limits)?;
        }
    }
    if matches!(cfg.kind, ChannelType::Bus) && cfg.frame_len.is_none() {
        return Err(config_error("missing frame_len for bus"));
    }
    cfg.validate(limits)?;
    Ok(cfg)
}

/// Parses a [`ChannelConfig`] from an `fh_data::Doc` (feature `doc`).
#[cfg(feature = "doc")]
pub fn channel_config_from_doc(
    doc: &fh_data::Doc<'_>,
    limits: &Limits,
) -> Result<ChannelConfig, IoError> {
    if doc.node_count() > limits.max_config_nodes {
        return Err(IoError::new(ErrorKind::ResourceLimit, "config")
            .with_detail("document exceeds MAX_CONFIG_NODES"));
    }
    // Iterative, bounded depth check.
    let root = doc.root();
    let mut stack = vec![(root, 0usize)];
    let mut visited = 0usize;
    while let Some((node, depth)) = stack.pop() {
        visited += 1;
        if visited > limits.max_config_nodes {
            return Err(IoError::new(ErrorKind::ResourceLimit, "config")
                .with_detail("document exceeds MAX_CONFIG_NODES"));
        }
        if depth > limits.max_config_depth {
            return Err(IoError::new(ErrorKind::ResourceLimit, "config")
                .with_detail("document exceeds MAX_CONFIG_DEPTH"));
        }
        if node.is_object() || node.is_array() {
            for child in node.iter() {
                if stack.len() >= limits.max_config_nodes {
                    return Err(IoError::new(ErrorKind::ResourceLimit, "config")
                        .with_detail("document exceeds MAX_CONFIG_NODES"));
                }
                stack.push((child, depth + 1));
            }
        }
    }
    let obj = root
        .as_object()
        .ok_or_else(|| config_error("document root must be an object"))?;

    let channel = match obj.get("channel") {
        Some(node) => node
            .as_str()
            .map_err(|_| config_error("channel must be a string"))?,
        None => return Err(config_error("missing channel")),
    };
    if channel.is_empty() {
        return Err(config_error("empty channel"));
    }
    let type_node = obj
        .get("type")
        .ok_or_else(|| config_error("missing type"))?;
    let type_text = type_node
        .as_str()
        .map_err(|_| config_error("type must be a string"))?;
    let kind = ChannelType::parse(type_text).ok_or_else(|| config_error("invalid type"))?;
    let mut cfg = ChannelConfig::base(channel, kind);

    if let Some(node) = obj.get("driver") {
        let driver = node
            .as_str()
            .map_err(|_| config_error("driver must be a string"))?;
        if driver.is_empty() {
            return Err(config_error("empty driver"));
        }
        cfg.driver = Some(driver.to_string());
    }
    if let Some(node) = obj.get("range") {
        let arr = node
            .as_array()
            .ok_or_else(|| config_error("range must be an array"))?;
        if arr.len() != 2 {
            return Err(config_error("range must have two elements"));
        }
        let min_node = arr
            .get(0)
            .ok_or_else(|| config_error("invalid range min"))?;
        let max_node = arr
            .get(1)
            .ok_or_else(|| config_error("invalid range max"))?;
        let min = min_node
            .as_f64()
            .ok_or_else(|| config_error("invalid range min"))?;
        let max = max_node
            .as_f64()
            .ok_or_else(|| config_error("invalid range max"))?;
        cfg.range = Some(Range::new(min, max)?);
    }
    if let Some(node) = obj.get("resolution_bits") {
        let value = node
            .as_i64()
            .ok_or_else(|| config_error("invalid resolution_bits"))?;
        let bits = u8::try_from(value).map_err(|_| config_error("invalid resolution_bits"))?;
        cfg.resolution_bits = Some(bits);
    }
    if let Some(node) = obj.get("max_sample_rate_hz") {
        let value = node
            .as_i64()
            .ok_or_else(|| config_error("invalid max_sample_rate_hz"))?;
        let hz = u32::try_from(value).map_err(|_| config_error("invalid max_sample_rate_hz"))?;
        cfg.max_sample_rate_hz = Some(hz);
    }
    if let Some(node) = obj.get("frame_len") {
        let value = node
            .as_i64()
            .ok_or_else(|| config_error("invalid frame_len"))?;
        let len = u16::try_from(value).map_err(|_| config_error("invalid frame_len"))?;
        cfg.frame_len = Some(len);
    }
    if let Some(node) = obj.get("timestamp") {
        let text = node
            .as_str()
            .map_err(|_| config_error("timestamp must be a string"))?;
        cfg.timestamp =
            TimestampSource::parse(text).ok_or_else(|| config_error("invalid timestamp"))?;
    }
    if let Some(node) = obj.get("require_loopback") {
        cfg.require_loopback = node
            .as_bool()
            .ok_or_else(|| config_error("require_loopback must be a bool"))?;
    }
    if let Some(node) = obj.get("require_hardware_trigger") {
        cfg.require_hardware_trigger = node
            .as_bool()
            .ok_or_else(|| config_error("require_hardware_trigger must be a bool"))?;
    }
    if let Some(node) = obj.get("options") {
        let opt_obj = node
            .as_object()
            .ok_or_else(|| config_error("options must be an object"))?;
        if opt_obj.len() > limits.max_config_options {
            return Err(IoError::new(ErrorKind::ResourceLimit, "config")
                .with_detail("options exceed MAX_CONFIG_OPTIONS"));
        }
        for (key_bytes, value_node) in opt_obj.entries() {
            let key = std::str::from_utf8(key_bytes)
                .map_err(|_| config_error("option key is not UTF-8"))?;
            let value = value_node
                .as_str()
                .map_err(|_| config_error("option value must be a string"))?;
            cfg.options.insert_with_limits(key, value, limits)?;
        }
    }
    if matches!(cfg.kind, ChannelType::Bus) && cfg.frame_len.is_none() {
        return Err(config_error("missing frame_len for bus"));
    }
    cfg.validate(limits)?;
    Ok(cfg)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn kv_parse_and_errors() {
        let kv = parse_kv(
            b"# comment\nchannel=dac0\ntype=analog_out\nrange=-10,10\n\n",
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(kv.len(), 3);
        assert_eq!(kv.get("channel"), Some("dac0"));
        let cfg = channel_config_from_kv(&kv, &Limits::default()).unwrap();
        assert_eq!(cfg.channel, "dac0");
        assert_eq!(cfg.kind, ChannelType::AnalogOut);
        assert_eq!(cfg.range, Some(Range::new(-10.0, 10.0).unwrap()));

        assert_eq!(
            parse_kv(b"noequals", &Limits::default())
                .unwrap_err()
                .kind(),
            ErrorKind::Config
        );
        assert_eq!(
            parse_kv(b"a=1\na=2", &Limits::default())
                .unwrap_err()
                .kind(),
            ErrorKind::Config
        );
        assert_eq!(
            parse_kv(&[0xff], &Limits::default()).unwrap_err().kind(),
            ErrorKind::Config
        );
        assert_eq!(
            parse_kv(
                &[b'a'; 20],
                &Limits {
                    max_config_bytes: 4,
                    ..Default::default()
                }
            )
            .unwrap_err()
            .kind(),
            ErrorKind::ResourceLimit
        );
    }

    #[test]
    fn kv_config_parsing_all_fields() {
        let kv = KeyValueConfig {
            entries: vec![
                ("driver".into(), "sim".into()),
                ("channel".into(), "can0".into()),
                ("type".into(), "bus".into()),
                ("frame_len".into(), "8".into()),
                ("resolution_bits".into(), "16".into()),
                ("max_sample_rate_hz".into(), "1000".into()),
                ("timestamp".into(), "virtual".into()),
                ("require_loopback".into(), "true".into()),
                ("require_hardware_trigger".into(), "0".into()),
                ("options.baud".into(), "500000".into()),
                ("unknown".into(), "ignored".into()),
            ],
        };
        let cfg = channel_config_from_kv(&kv, &Limits::default()).unwrap();
        assert_eq!(cfg.driver.as_deref(), Some("sim"));
        assert_eq!(cfg.kind, ChannelType::Bus);
        assert_eq!(cfg.frame_len, Some(8));
        assert_eq!(cfg.resolution_bits, Some(16));
        assert_eq!(cfg.max_sample_rate_hz, Some(1000));
        assert_eq!(cfg.timestamp, TimestampSource::Virtual);
        assert!(cfg.require_loopback);
        assert!(!cfg.require_hardware_trigger);
        assert_eq!(cfg.options.get("baud"), Some("500000"));

        let missing = KeyValueConfig::new();
        assert_eq!(
            channel_config_from_kv(&missing, &Limits::default())
                .unwrap_err()
                .kind(),
            ErrorKind::Config
        );
        let bad = parse_kv(b"channel=x\ntype=nope", &Limits::default()).unwrap();
        assert_eq!(
            channel_config_from_kv(&bad, &Limits::default())
                .unwrap_err()
                .kind(),
            ErrorKind::Config
        );
    }

    #[test]
    fn limits_are_enforced() {
        let mut options = KeyValueConfig::new();
        let tiny = Limits {
            max_config_options: 1,
            ..Default::default()
        };
        options.insert_with_limits("a", "1", &tiny).unwrap();
        assert_eq!(
            options
                .insert_with_limits("b", "2", &tiny)
                .unwrap_err()
                .kind(),
            ErrorKind::ResourceLimit
        );
        let long_key = "k".repeat(100);
        assert_eq!(
            KeyValueConfig::new()
                .insert(long_key, "v")
                .unwrap_err()
                .kind(),
            ErrorKind::ResourceLimit
        );
        let mut cfg = ChannelConfig::analog_out("x", Range::new(-1.0, 1.0).unwrap());
        cfg.resolution_bits = Some(0);
        assert_eq!(
            cfg.validate(&Limits::default()).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        cfg.resolution_bits = Some(65);
        assert_eq!(
            cfg.validate(&Limits::default()).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        cfg.resolution_bits = None;
        cfg.max_sample_rate_hz = Some(0);
        assert_eq!(
            cfg.validate(&Limits::default()).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        cfg.max_sample_rate_hz = None;
        cfg.channel = "c".repeat(200);
        assert_eq!(
            cfg.validate(&Limits::default()).unwrap_err().kind(),
            ErrorKind::ResourceLimit
        );
    }

    #[test]
    fn kv_validate_and_insert_edges() {
        let mut kv = KeyValueConfig::new();
        kv.insert("a", "1").unwrap();
        kv.insert("a", "2").unwrap();
        assert_eq!(kv.get("a"), Some("2"));
        assert_eq!(kv.len(), 1);
        assert_eq!(
            KeyValueConfig::new().insert("", "v").unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        let bad_empty = KeyValueConfig {
            entries: vec![(String::new(), "v".into())],
        };
        assert_eq!(
            bad_empty.validate(&Limits::default()).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        let bad_key = KeyValueConfig {
            entries: vec![("k".repeat(100), "v".into())],
        };
        assert_eq!(
            bad_key.validate(&Limits::default()).unwrap_err().kind(),
            ErrorKind::ResourceLimit
        );
        let bad_value = KeyValueConfig {
            entries: vec![("k".into(), "v".repeat(2000))],
        };
        assert_eq!(
            bad_value.validate(&Limits::default()).unwrap_err().kind(),
            ErrorKind::ResourceLimit
        );
        let many = KeyValueConfig {
            entries: vec![("a".into(), "1".into()), ("b".into(), "2".into())],
        };
        assert_eq!(
            many.validate(&Limits {
                max_config_options: 1,
                ..Default::default()
            })
            .unwrap_err()
            .kind(),
            ErrorKind::ResourceLimit
        );
        assert_eq!(
            many.validate(&Limits {
                max_config_bytes: 3,
                ..Default::default()
            })
            .unwrap_err()
            .kind(),
            ErrorKind::ResourceLimit
        );
    }

    #[test]
    fn config_validate_edges() {
        let limits = Limits::default();
        let mut cfg = ChannelConfig::custom("c0", "");
        assert_eq!(
            cfg.validate(&limits).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        cfg.kind = ChannelType::Custom("t".repeat(200));
        assert_eq!(
            cfg.validate(&limits).unwrap_err().kind(),
            ErrorKind::ResourceLimit
        );
        let cfg = ChannelConfig::digital_in("");
        assert_eq!(
            cfg.validate(&limits).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        let mut cfg = ChannelConfig::digital_in("x").with_driver("");
        assert_eq!(
            cfg.validate(&limits).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        cfg.driver = Some("d".repeat(200));
        assert_eq!(
            cfg.validate(&limits).unwrap_err().kind(),
            ErrorKind::ResourceLimit
        );
        let mut cfg = ChannelConfig::digital_in("x");
        cfg.frame_len = Some(5000);
        assert_eq!(
            cfg.validate(&limits).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        let mut cfg = ChannelConfig::digital_in("x");
        cfg.range = Some(Range {
            min: f64::NAN,
            max: 1.0,
        });
        assert_eq!(
            cfg.validate(&limits).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        let mut cfg = ChannelConfig::digital_in("x");
        cfg.options = KeyValueConfig {
            entries: vec![("k".repeat(100), "v".into())],
        };
        assert_eq!(
            cfg.validate(&limits).unwrap_err().kind(),
            ErrorKind::ResourceLimit
        );
    }

    #[test]
    fn option_helpers_and_iter() {
        let cfg = ChannelConfig::digital_in("din0")
            .with_driver("sim")
            .with_timestamp(TimestampSource::System)
            .require_loopback(true)
            .require_hardware_trigger(true)
            .with_resolution_bits(1)
            .with_max_sample_rate_hz(10)
            .with_option("pull", "up")
            .unwrap();
        assert_eq!(cfg.options.iter().collect::<Vec<_>>(), vec![("pull", "up")]);
        assert!(!cfg.options.is_empty());
    }
}
