//! Clock abstraction used for deterministic timestamps (FR-05, NFR-04).

use crate::error::{ErrorKind, IoError};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Monotonic nanosecond clock.
pub trait Clock: Send + Sync {
    /// Returns the current time in nanoseconds.
    fn now_ns(&self) -> u64;
}

/// Deterministic virtual clock that only advances when told to.
#[derive(Debug)]
pub struct VirtualClock {
    now: AtomicU64,
}

impl VirtualClock {
    /// Creates a virtual clock starting at `start_ns`.
    pub fn new(start_ns: u64) -> Self {
        VirtualClock {
            now: AtomicU64::new(start_ns),
        }
    }

    /// Returns the current virtual time in nanoseconds.
    pub fn now_ns(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }

    /// Advances by `delta_ns`; overflow is rejected with `InvalidArgument`.
    pub fn advance_ns(&self, delta_ns: u64) -> Result<u64, IoError> {
        let mut current = self.now.load(Ordering::SeqCst);
        loop {
            let next = current.checked_add(delta_ns).ok_or_else(|| {
                IoError::new(ErrorKind::InvalidArgument, "clock")
                    .with_detail("virtual clock overflow")
            })?;
            match self
                .now
                .compare_exchange_weak(current, next, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => return Ok(next),
                Err(actual) => current = actual,
            }
        }
    }

    /// Sets the virtual time; moving backwards is rejected with `InvalidArgument`.
    pub fn set_ns(&self, ns: u64) -> Result<(), IoError> {
        let mut current = self.now.load(Ordering::SeqCst);
        loop {
            if ns < current {
                return Err(IoError::new(ErrorKind::InvalidArgument, "clock")
                    .with_detail("virtual clock cannot move backwards"));
            }
            match self
                .now
                .compare_exchange_weak(current, ns, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => return Ok(()),
                Err(actual) => current = actual,
            }
        }
    }
}

impl Default for VirtualClock {
    fn default() -> Self {
        VirtualClock::new(0)
    }
}

impl Clock for VirtualClock {
    fn now_ns(&self) -> u64 {
        self.now_ns()
    }
}

/// System monotonic clock anchored at creation time.
#[derive(Clone, Debug)]
pub struct SystemClock {
    start: Instant,
}

impl SystemClock {
    /// Creates a system clock anchored now.
    pub fn new() -> Self {
        SystemClock {
            start: Instant::now(),
        }
    }

    /// Returns elapsed nanoseconds, saturating at `u64::MAX`.
    pub fn now_ns(&self) -> u64 {
        let ns = self.start.elapsed().as_nanos();
        if ns > u64::MAX as u128 {
            u64::MAX
        } else {
            ns as u64
        }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        SystemClock::new()
    }
}

impl Clock for SystemClock {
    fn now_ns(&self) -> u64 {
        self.now_ns()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn virtual_clock_advances_and_validates() {
        let clock = VirtualClock::new(10);
        assert_eq!(clock.now_ns(), 10);
        assert_eq!(clock.advance_ns(5).unwrap(), 15);
        assert_eq!(clock.advance_ns(0).unwrap(), 15);
        assert!(clock.advance_ns(u64::MAX).is_err());
        assert!(clock.set_ns(14).is_err());
        clock.set_ns(15).unwrap();
        clock.set_ns(100).unwrap();
        assert_eq!(clock.now_ns(), 100);
        assert_eq!(<VirtualClock as Clock>::now_ns(&clock), 100);
        let _default = VirtualClock::default();
    }

    #[test]
    fn virtual_clock_is_send_sync_and_dyn_compatible() {
        let clock: Arc<dyn Clock> = Arc::new(VirtualClock::new(1));
        assert_eq!(clock.now_ns(), 1);
        let sys: Arc<dyn Clock> = Arc::new(SystemClock::new());
        let _ = sys.now_ns();
        let _ = SystemClock::default();
    }
}
