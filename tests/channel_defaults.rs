//! Default `Channel` trait implementations for batch and bus slice paths
//! (FR-09).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use fh_io::caps::{ChannelCaps, ChannelType, Direction, Range, TimestampCaps, TimestampSourceMask};
use fh_io::{
    BusFrame, BusRead, Channel, ErrorKind, IoError, Sample, SampleValue, Timestamp, TimestampSource,
};

struct DefaultChannel {
    caps: ChannelCaps,
    read_value: Result<SampleValue, ErrorKind>,
    fail_write_at: Option<usize>,
    writes: usize,
    last: Option<SampleValue>,
}

impl DefaultChannel {
    fn new(kind: ChannelType, read_value: Result<SampleValue, ErrorKind>) -> Self {
        let caps = ChannelCaps {
            kind: kind.clone(),
            direction: Direction::InOut,
            resolution_bits: Some(64),
            range: match kind {
                ChannelType::AnalogIn | ChannelType::AnalogOut => Range::new(-10.0, 10.0).ok(),
                _ => None,
            },
            max_sample_rate_hz: Some(1000),
            timestamp: TimestampCaps {
                supported: true,
                resolution_ns: Some(1),
                sources: TimestampSourceMask::ALL,
            },
            frame_len: match kind {
                ChannelType::Bus => Some(2),
                _ => None,
            },
            loopback: true,
            hardware_trigger: false,
            safe_state: false,
            max_batch: None,
            zero_copy_slice: false,
        };
        DefaultChannel {
            caps,
            read_value,
            fail_write_at: None,
            writes: 0,
            last: None,
        }
    }
}

impl Channel for DefaultChannel {
    fn caps(&self) -> ChannelCaps {
        self.caps.clone()
    }

    fn read(&mut self) -> Result<Sample, IoError> {
        match &self.read_value {
            Ok(value) => Ok(Sample::new(value.clone())),
            Err(kind) => Err(IoError::new(*kind, "read")),
        }
    }

    fn write(&mut self, sample: &Sample) -> Result<(), IoError> {
        if let Some(limit) = self.fail_write_at {
            if self.writes >= limit {
                return Err(IoError::new(ErrorKind::InvalidArgument, "write"));
            }
        }
        match self.caps.kind {
            ChannelType::DigitalIn | ChannelType::DigitalOut
                if !matches!(sample.value, SampleValue::Digital(_)) =>
            {
                return Err(IoError::new(ErrorKind::InvalidArgument, "write"));
            }
            ChannelType::DigitalIn | ChannelType::DigitalOut => {}
            ChannelType::Bus => match &sample.value {
                SampleValue::Bus(frame) if frame.data.len() == 2 => {}
                SampleValue::Bus(_) => {
                    return Err(IoError::new(ErrorKind::InvalidFrame, "write"));
                }
                _ => return Err(IoError::new(ErrorKind::InvalidArgument, "write")),
            },
            _ => {}
        }
        self.writes += 1;
        self.last = Some(sample.value.clone());
        Ok(())
    }

    fn close(&mut self) -> Result<(), IoError> {
        Ok(())
    }
}

#[test]
fn default_safe_state_is_none() {
    let mut channel = DefaultChannel::new(ChannelType::DigitalIn, Ok(SampleValue::Digital(false)));
    assert!(channel.safe_state().is_none());
}

#[test]
fn default_read_batch_reads_until_full_and_bounds() {
    let mut channel = DefaultChannel::new(ChannelType::DigitalOut, Ok(SampleValue::Digital(true)));
    let mut out = vec![Sample::default_for(&ChannelType::DigitalOut); 3];
    assert_eq!(channel.read_batch(&mut out).unwrap(), 3);
    for slot in &out {
        assert_eq!(slot.value, SampleValue::Digital(true));
    }
    let mut empty: [Sample; 0] = [];
    assert_eq!(channel.read_batch(&mut empty).unwrap(), 0);
    let mut too_many = vec![Sample::default_for(&ChannelType::DigitalOut); 4097];
    assert_eq!(
        channel.read_batch(&mut too_many).unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    let mut failing = DefaultChannel::new(ChannelType::DigitalOut, Err(ErrorKind::Timeout));
    let mut one = vec![Sample::default_for(&ChannelType::DigitalOut); 1];
    assert_eq!(
        failing.read_batch(&mut one).unwrap_err().kind(),
        ErrorKind::Timeout
    );
}

#[test]
fn default_write_batch_writes_until_done_and_bounds() {
    let mut channel = DefaultChannel::new(ChannelType::DigitalOut, Ok(SampleValue::Digital(false)));
    let samples = [
        Sample::new(SampleValue::Digital(true)),
        Sample::new(SampleValue::Digital(false)),
    ];
    assert_eq!(channel.write_batch(&samples).unwrap(), 2);
    assert_eq!(channel.writes, 2);
    assert_eq!(channel.write_batch(&[]).unwrap(), 0);
    let too_many = vec![Sample::new(SampleValue::Digital(true)); 4097];
    assert_eq!(
        channel.write_batch(&too_many).unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    let mut failing = DefaultChannel::new(ChannelType::DigitalOut, Ok(SampleValue::Digital(false)));
    failing.fail_write_at = Some(1);
    let err = failing.write_batch(&samples).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidArgument);
    assert_eq!(err.operation(), "write");
    assert_eq!(failing.writes, 1);
}

#[test]
fn default_write_bus_wraps_sample_and_validates_length() {
    let mut channel = DefaultChannel::new(
        ChannelType::Bus,
        Ok(SampleValue::Bus(BusFrame::new(0, vec![0, 0]))),
    );
    channel.write_bus(7, &[1, 2]).unwrap();
    match &channel.last {
        Some(SampleValue::Bus(frame)) => {
            assert_eq!(frame.id, 7);
            assert_eq!(&*frame.data, &[1, 2]);
        }
        other => panic!("unexpected last value: {other:?}"),
    }
    let huge = vec![0u8; 4097];
    assert_eq!(
        channel.write_bus(1, &huge).unwrap_err().kind(),
        ErrorKind::InvalidFrame
    );
    // Frame length mismatch is rejected by the underlying write.
    assert_eq!(
        channel.write_bus(1, &[9]).unwrap_err().kind(),
        ErrorKind::InvalidFrame
    );
}

#[test]
fn default_read_bus_into_copies_and_checks() {
    let value = SampleValue::Bus(BusFrame::new(9, vec![4, 5]));
    let mut channel = DefaultChannel::new(ChannelType::Bus, Ok(value.clone()));
    let mut out = [0u8; 2];
    let read: BusRead = channel.read_bus_into(&mut out).unwrap();
    assert_eq!(read.frame_id, 9);
    assert_eq!(read.len, 2);
    assert_eq!(out, [4, 5]);
    assert_eq!(read.timestamp, None);

    let mut small = [0u8; 1];
    assert_eq!(
        channel.read_bus_into(&mut small).unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );

    let mut digital = DefaultChannel::new(ChannelType::DigitalOut, Ok(SampleValue::Digital(true)));
    let mut buf = [0u8; 2];
    let err = digital.read_bus_into(&mut buf).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::UnsupportedCapability);
    assert_eq!(err.capability(), Some("bus"));

    let mut failing = DefaultChannel::new(ChannelType::Bus, Err(ErrorKind::Closed));
    assert_eq!(
        failing.read_bus_into(&mut buf).unwrap_err().kind(),
        ErrorKind::Closed
    );
}

struct TimestampChannel {
    inner: DefaultChannel,
    timestamp: Timestamp,
}

impl Channel for TimestampChannel {
    fn caps(&self) -> ChannelCaps {
        self.inner.caps()
    }

    fn read(&mut self) -> Result<Sample, IoError> {
        Ok(Sample::with_timestamp(
            SampleValue::Bus(BusFrame::new(3, vec![6, 7])),
            self.timestamp,
        ))
    }

    fn write(&mut self, sample: &Sample) -> Result<(), IoError> {
        self.inner.write(sample)
    }

    fn close(&mut self) -> Result<(), IoError> {
        Ok(())
    }
}

#[test]
fn default_read_bus_into_preserves_timestamp() {
    let ts = Timestamp {
        ns: 99,
        source: TimestampSource::Virtual,
    };
    let mut channel = TimestampChannel {
        inner: DefaultChannel::new(ChannelType::Bus, Ok(SampleValue::Digital(false))),
        timestamp: ts,
    };
    let mut out = [0u8; 4];
    let read = channel.read_bus_into(&mut out).unwrap();
    assert_eq!(read.timestamp, Some(ts));
    assert_eq!(read.frame_id, 3);
    assert_eq!(read.len, 2);
}
