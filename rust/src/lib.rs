//! Shared time coordinates for sample-accurate events.
pub mod audio;
pub mod diagnose;
pub mod fx_sdk;
pub mod instrument;
pub mod packages;
pub mod regression;
pub mod sampler;
pub mod score;
pub mod sound;
pub mod voice;

use std::fmt;
use std::num::{NonZeroU32, NonZeroU64};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    InvalidInput(String),
    Io(std::io::Error),
}

impl Error {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::InvalidInput(message.into())
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(message) => write!(f, "invalid input: {message}"),
            Self::Io(error) => write!(f, "I/O error: {error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::InvalidInput(_) => None,
        }
    }
}

/// Frames per second, independent of channel count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SampleRate(NonZeroU32);

impl SampleRate {
    pub fn new(hz: u32) -> Result<Self> {
        NonZeroU32::new(hz)
            .map(Self)
            .ok_or_else(|| Error::invalid("sample rate must be positive"))
    }

    pub fn get(self) -> u32 {
        self.0.get()
    }
}

/// A nonempty event duration in frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct FrameLength(NonZeroU64);

impl FrameLength {
    pub fn new(frames: u64) -> Result<Self> {
        NonZeroU64::new(frames)
            .map(Self)
            .ok_or_else(|| Error::invalid("frame length must be positive"))
    }

    pub fn get(self) -> u64 {
        self.0.get()
    }
}

/// A zero-based boundary between frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct FramePosition(u64);

impl FramePosition {
    pub fn new(frame: u64) -> Result<Self> {
        Ok(Self(frame))
    }

    pub fn get(self) -> u64 {
        self.0
    }

    /// Returns the exclusive end of an event starting here.
    pub fn checked_end(self, length: FrameLength) -> Result<Self> {
        self.0
            .checked_add(length.get())
            .map(Self)
            .ok_or_else(|| Error::invalid("end frame overflow"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_event_has_positive_rate_and_duration() {
        assert!(SampleRate::new(0).is_err());
        assert!(FrameLength::new(0).is_err());
        assert_eq!(SampleRate::new(44100).unwrap().get(), 44100);
    }

    #[test]
    fn exclusive_end_never_wraps() -> Result<()> {
        let length = FrameLength::new(u64::MAX)?;
        assert_eq!(FramePosition::new(0)?.checked_end(length)?.get(), u64::MAX);
        assert!(FramePosition::new(1)?.checked_end(length).is_err());
        Ok(())
    }
}
