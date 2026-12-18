//! Driver registry and configuration-driven channel opening (FR-03).

use crate::caps::validate_driver_compat;
use crate::channel::Channel;
use crate::config::validate_config;
use crate::config::{channel_config_from_kv, ChannelConfig, KeyValueConfig, Limits};
use crate::driver::Driver;
use crate::error::{ChannelId, ErrorKind, IoError};
use crate::tracing::{
    emit_capability_mismatch, emit_channel_error, emit_driver_error, emit_driver_register,
};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

/// Thread-safe map of driver name to driver instance.
pub struct DriverRegistry {
    drivers: RwLock<HashMap<Arc<str>, Arc<dyn Driver>>>,
}

impl Default for DriverRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl DriverRegistry {
    /// Creates an empty registry.
    pub fn new() -> Self {
        DriverRegistry {
            drivers: RwLock::new(HashMap::new()),
        }
    }

    /// Creates a registry with the built-in `"sim"` driver registered.
    pub fn with_builtin_sim() -> Self {
        let mut registry = Self::new();
        let _ = registry.register("sim", crate::sim::SimDriver::new());
        registry
    }

    fn validate_name(name: &str) -> Result<(), IoError> {
        if name.is_empty() || name.len() > crate::config::limits::MAX_CHANNEL_NAME_LEN {
            return Err(IoError::new(ErrorKind::InvalidArgument, "register")
                .with_detail("driver name must be 1..=MAX_CHANNEL_NAME_LEN bytes"));
        }
        Ok(())
    }

    /// Registers a driver under `name`. The name must equal `driver.driver_name()`
    /// and must not already be registered.
    pub fn register<D: Driver + 'static>(
        &mut self,
        name: impl Into<String>,
        driver: D,
    ) -> Result<(), IoError> {
        self.register_arc(name, Arc::new(driver))
    }

    /// Registers a shared driver instance under `name`.
    pub fn register_arc(
        &mut self,
        name: impl Into<String>,
        driver: Arc<dyn Driver>,
    ) -> Result<(), IoError> {
        let name = name.into();
        Self::validate_name(&name)?;
        if driver.driver_name() != name {
            return Err(IoError::new(ErrorKind::InvalidArgument, "register")
                .with_detail("registration name must match Driver::driver_name()"));
        }
        let key: Arc<str> = Arc::from(name);
        let mut map = self.drivers.write().map_err(|_| {
            IoError::new(ErrorKind::Internal, "register").with_detail("registry lock poisoned")
        })?;
        if map.contains_key(&key) {
            return Err(IoError::new(ErrorKind::InvalidArgument, "register")
                .with_detail("driver name already registered"));
        }
        let _span = crate::tracing::driver_span(driver.driver_name(), "register");
        emit_driver_register(driver.driver_name());
        map.insert(key, driver);
        Ok(())
    }

    /// Replaces an existing driver (or inserts when absent), returning the
    /// previous driver if any.
    pub fn replace<D: Driver + 'static>(
        &mut self,
        name: impl Into<String>,
        driver: D,
    ) -> Result<Option<Arc<dyn Driver>>, IoError> {
        self.replace_arc(name, Arc::new(driver))
    }

    /// Replaces an existing driver instance, returning the previous one.
    pub fn replace_arc(
        &mut self,
        name: impl Into<String>,
        driver: Arc<dyn Driver>,
    ) -> Result<Option<Arc<dyn Driver>>, IoError> {
        let name = name.into();
        Self::validate_name(&name)?;
        if driver.driver_name() != name {
            return Err(IoError::new(ErrorKind::InvalidArgument, "register")
                .with_detail("registration name must match Driver::driver_name()"));
        }
        let key: Arc<str> = Arc::from(name);
        let mut map = self.drivers.write().map_err(|_| {
            IoError::new(ErrorKind::Internal, "register").with_detail("registry lock poisoned")
        })?;
        emit_driver_register(driver.driver_name());
        Ok(map.insert(key, driver))
    }

    /// Looks up a registered driver.
    pub fn get(&self, name: &str) -> Option<Arc<dyn Driver>> {
        let map = self.drivers.read().ok()?;
        map.get(name).cloned()
    }

    /// Number of registered drivers.
    pub fn len(&self) -> usize {
        self.drivers.read().map(|m| m.len()).unwrap_or(0)
    }

    /// Returns true when the registry has no drivers.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Looks up the driver named by the configuration, validates structure and
    /// driver-level compatibility, then delegates channel creation to it.
    pub fn open(&self, cfg: &ChannelConfig) -> Result<Box<dyn Channel>, IoError> {
        let driver_name = match &cfg.driver {
            Some(name) if !name.is_empty() => name.clone(),
            _ => {
                let err = IoError::new(ErrorKind::InvalidArgument, "open")
                    .with_detail("registry open requires cfg.driver");
                emit_channel_error("", &cfg.channel, &err);
                return Err(err);
            }
        };
        let channel_id = ChannelId::new(driver_name.clone(), cfg.channel.clone());
        let driver = match self.get(&driver_name) {
            Some(driver) => driver,
            None => {
                let err = IoError::new(ErrorKind::NotFound, "open")
                    .with_detail("driver not registered")
                    .with_channel(channel_id);
                emit_channel_error(&driver_name, &cfg.channel, &err);
                return Err(err);
            }
        };
        if let Err(mut err) = validate_config(cfg, &Limits::default()) {
            err = err.with_channel(channel_id);
            emit_channel_error(&driver_name, &cfg.channel, &err);
            return Err(err);
        }
        let caps = driver.capabilities();
        if let Err(mut err) = validate_driver_compat(cfg, &caps) {
            err = err.with_channel(channel_id);
            if err.kind() == ErrorKind::UnsupportedCapability {
                if let Some(capability) = err.capability() {
                    emit_capability_mismatch(
                        &driver_name,
                        &cfg.channel,
                        capability,
                        err.expected().unwrap_or(""),
                        err.actual().unwrap_or(""),
                    );
                }
            }
            emit_channel_error(&driver_name, &cfg.channel, &err);
            return Err(err);
        }
        match driver.open(cfg) {
            Ok(channel) => Ok(channel),
            Err(mut err) => {
                if err.channel().is_none() {
                    err = err.with_channel(channel_id);
                }
                emit_driver_error(&driver_name, &cfg.channel, &err);
                Err(err)
            }
        }
    }

    /// Opens a channel from a key-value configuration.
    pub fn open_from_kv(&self, kv: &KeyValueConfig) -> Result<Box<dyn Channel>, IoError> {
        let cfg = channel_config_from_kv(kv, &Limits::default())?;
        self.open(&cfg)
    }

    /// Opens a channel from an `fh_data::Doc` configuration (feature `doc`).
    #[cfg(feature = "doc")]
    pub fn open_from_config(&self, doc: &fh_data::Doc<'_>) -> Result<Box<dyn Channel>, IoError> {
        let cfg = crate::config::channel_config_from_doc(doc, &Limits::default())?;
        self.open(&cfg)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::sim::SimDriver;

    fn expect_err<T>(result: Result<T, IoError>) -> IoError {
        match result {
            Err(err) => err,
            Ok(_) => panic!("expected error"),
        }
    }

    #[test]
    fn register_duplicate_and_replace() {
        let mut reg = DriverRegistry::new();
        assert!(reg.is_empty());
        reg.register("sim", SimDriver::new()).unwrap();
        assert_eq!(reg.len(), 1);
        assert!(reg.get("sim").is_some());
        assert_eq!(
            reg.register("sim", SimDriver::new()).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        assert_eq!(
            reg.register("other", SimDriver::new()).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        assert_eq!(
            reg.register("", SimDriver::new()).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        let old = reg.replace("sim", SimDriver::new()).unwrap();
        assert!(old.is_some());
        assert!(reg.replace("newsim", SimDriver::new()).is_err());
    }

    #[test]
    fn open_requires_driver_and_found() {
        let reg = DriverRegistry::with_builtin_sim();
        let cfg = ChannelConfig::digital_out("dout0");
        let err = expect_err(reg.open(&cfg));
        assert_eq!(err.kind(), ErrorKind::InvalidArgument);
        let cfg = cfg.with_driver("missing");
        let err = expect_err(reg.open(&cfg));
        assert_eq!(err.kind(), ErrorKind::NotFound);
        assert_eq!(err.channel().unwrap().driver(), "missing");
    }

    #[test]
    fn open_kv_and_unknown_kind() {
        let reg = DriverRegistry::with_builtin_sim();
        let kv = crate::config::parse_kv(
            b"driver=sim\nchannel=dac0\ntype=analog_out\nrange=-10,10\n",
            &Limits::default(),
        )
        .unwrap();
        let channel = reg.open_from_kv(&kv).unwrap();
        assert_eq!(channel.caps().kind, crate::caps::ChannelType::AnalogOut);
        let kv = crate::config::parse_kv(
            b"driver=sim\nchannel=x\ntype=custom:foo",
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(
            expect_err(reg.open_from_kv(&kv)).kind(),
            ErrorKind::UnsupportedCapability
        );
    }
}
