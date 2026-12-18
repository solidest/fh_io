//! Channel trait with batch and zero-copy bus default implementations
//! (FR-01, FR-09).

use crate::caps::ChannelCaps;
use crate::config::limits::{MAX_BATCH_ITEMS, MAX_FRAME_LEN};
use crate::error::{ErrorKind, IoError};
use crate::safe_state::SafeState;
use crate::sample::{BusFrame, Sample, SampleValue, Timestamp};

/// Result of a zero-copy bus read into a caller-provided buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BusRead {
    /// Bus frame identifier.
    pub frame_id: u32,
    /// Number of bytes written into the caller buffer.
    pub len: usize,
    /// Optional read timestamp.
    pub timestamp: Option<Timestamp>,
}

/// Open channel handle. Owned exclusively by one thread (`Send`, not `Sync`).
pub trait Channel: Send {
    /// Static capabilities of this channel instance.
    fn caps(&self) -> ChannelCaps;

    /// Reads one sample.
    fn read(&mut self) -> Result<Sample, IoError>;

    /// Writes one sample.
    fn write(&mut self, sample: &Sample) -> Result<(), IoError>;

    /// Reads up to `out.len()` samples; `Ok(n)` with `n < out.len()` means no
    /// more data is immediately available. Default implementation reads one
    /// frame at a time and stops on the first error.
    fn read_batch(&mut self, out: &mut [Sample]) -> Result<usize, IoError> {
        if out.len() > MAX_BATCH_ITEMS {
            return Err(IoError::new(ErrorKind::InvalidArgument, "read_batch")
                .with_detail("batch exceeds MAX_BATCH_ITEMS"));
        }
        let mut count = 0usize;
        for slot in out.iter_mut() {
            match self.read() {
                Ok(sample) => {
                    *slot = sample;
                    count += 1;
                }
                Err(err) => return Err(err),
            }
        }
        Ok(count)
    }

    /// Writes all samples; stops on the first error (already written prefix is
    /// not rolled back). Default implementation writes one frame at a time.
    fn write_batch(&mut self, samples: &[Sample]) -> Result<usize, IoError> {
        if samples.len() > MAX_BATCH_ITEMS {
            return Err(IoError::new(ErrorKind::InvalidArgument, "write_batch")
                .with_detail("batch exceeds MAX_BATCH_ITEMS"));
        }
        let mut count = 0usize;
        for sample in samples {
            self.write(sample)?;
            count += 1;
        }
        Ok(count)
    }

    /// Writes a bus frame by borrowing the payload slice. Default wraps it
    /// into an owned frame and delegates to [`Channel::write`].
    fn write_bus(&mut self, id: u32, payload: &[u8]) -> Result<(), IoError> {
        if payload.len() > MAX_FRAME_LEN {
            return Err(IoError::new(ErrorKind::InvalidFrame, "write_bus")
                .with_detail("payload exceeds MAX_FRAME_LEN"));
        }
        let sample = Sample::new(SampleValue::Bus(BusFrame::new(id, payload.to_vec())));
        self.write(&sample)
    }

    /// Reads a bus frame into the caller-provided buffer. Default allocates a
    /// sample via [`Channel::read`] and copies the payload.
    fn read_bus_into(&mut self, out: &mut [u8]) -> Result<BusRead, IoError> {
        let sample = self.read()?;
        match sample.value {
            SampleValue::Bus(frame) => {
                if out.len() < frame.data.len() {
                    return Err(IoError::new(ErrorKind::InvalidArgument, "read_bus_into")
                        .with_detail("buffer smaller than frame_len"));
                }
                out[..frame.data.len()].copy_from_slice(&frame.data);
                Ok(BusRead {
                    frame_id: frame.id,
                    len: frame.data.len(),
                    timestamp: sample.timestamp,
                })
            }
            _ => {
                Err(
                    IoError::new(ErrorKind::UnsupportedCapability, "read_bus_into")
                        .with_capability("bus", "bus frame", "non-bus sample"),
                )
            }
        }
    }

    /// Returns the channel's safe-state object, when supported.
    fn safe_state(&mut self) -> Option<&mut dyn SafeState> {
        None
    }

    /// Closes the channel. Calling `close` again is idempotent and returns
    /// `Ok(())`; operations after close return `Closed`.
    fn close(&mut self) -> Result<(), IoError>;
}
