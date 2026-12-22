//! Stereo audio in linear amplitude units (1.0 = full scale).
use crate::{Error, FrameLength, FramePosition, Result, SampleRate};

mod wav;
pub use wav::WavReader;

/// Round seconds to the nearest frame, resolving ties to even like the legacy renderer.
pub fn frame_at(rate: SampleRate, seconds: f64) -> Result<FramePosition> {
    let frames = seconds * f64::from(rate.get());
    if !(0.0..u64::MAX as f64).contains(&frames) {
        return Err(Error::invalid("frame position out of range"));
    }
    let lower = frames as u64;
    let fraction = frames.fract();
    let up = fraction > 0.5 || (fraction == 0.5 && lower % 2 == 1);
    FramePosition::new(lower + u64::from(up))
}

/// Nonempty, finite [left, right] frames. Mixing preserves headroom until PCM export.
#[derive(Debug, Clone)]
pub struct StereoBuffer {
    rate: SampleRate,
    frames: Vec<[f64; 2]>,
}

impl StereoBuffer {
    pub fn new(rate: SampleRate, frames: Vec<[f64; 2]>) -> Result<Self> {
        if frames.is_empty() || frames.iter().flatten().any(|v| !v.is_finite()) {
            return Err(Error::invalid("expected nonempty finite stereo audio"));
        }
        Ok(Self { rate, frames })
    }

    pub fn sample_rate(&self) -> SampleRate {
        self.rate
    }

    pub fn frames(&self) -> &[[f64; 2]] {
        &self.frames
    }

    pub(crate) fn into_frames(self) -> Vec<[f64; 2]> {
        self.frames
    }

    pub fn gain(&self, factor: f64) -> Result<Self> {
        let frames = self
            .frames
            .iter()
            .map(|[l, r]| [l * factor, r * factor])
            .collect();
        Self::new(self.rate, frames)
    }

    pub fn mix(&self, other: &Self) -> Result<Self> {
        if self.rate != other.rate || self.frames.len() != other.frames.len() {
            return Err(Error::invalid(
                "mix requires equal sample rates and lengths",
            ));
        }
        let frames = self
            .frames
            .iter()
            .zip(&other.frames)
            .map(|(a, b)| [a[0] + b[0], a[1] + b[1]])
            .collect();
        Self::new(self.rate, frames)
    }

    pub fn slice(&self, start: FramePosition, length: FrameLength) -> Result<Self> {
        let end = start.checked_end(length)?.get();
        if end > self.frames.len() as u64 {
            return Err(Error::invalid("slice exceeds audio length"));
        }
        Self::new(
            self.rate,
            self.frames[start.get() as usize..end as usize].to_vec(),
        )
    }

    pub fn peak(&self) -> f64 {
        self.frames
            .iter()
            .flatten()
            .fold(0.0, |peak, v| peak.max(v.abs()))
    }

    /// RMS across both channels, scaled before squaring to avoid overflow.
    pub fn rms(&self) -> f64 {
        let peak = self.peak();
        if peak == 0.0 {
            return 0.0;
        }
        let sum: f64 = self
            .frames
            .iter()
            .flatten()
            .map(|v| (v / peak).powi(2))
            .sum();
        peak * (sum / (2.0 * self.frames.len() as f64)).sqrt()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_rounding() {
        let rate = SampleRate::new(4).unwrap();
        assert_eq!(frame_at(rate, 0.125).unwrap().get(), 0);
        assert_eq!(frame_at(rate, 0.375).unwrap().get(), 2);
        for seconds in [-1.0, f64::NAN, f64::INFINITY, f64::MAX] {
            assert!(frame_at(rate, seconds).is_err());
        }
    }

    #[test]
    fn impulse_and_silence() -> Result<()> {
        let rate = SampleRate::new(44100)?;
        let silent = StereoBuffer::new(rate, vec![[0.0; 2]; 2])?;
        assert_eq!(silent.rms(), 0.0);
        let pulse = StereoBuffer::new(rate, vec![[0.0; 2], [-1.0, 0.0]])?;
        let mixed = pulse.gain(0.5)?.mix(&silent)?;
        assert_eq!(mixed.peak(), 0.5);
        assert_eq!(mixed.rms(), 0.25);
        assert_eq!(mixed.mix(&mixed)?.frames(), pulse.frames());
        let start = FramePosition::new(1)?;
        let one = mixed.slice(start, FrameLength::new(1)?)?;
        assert_eq!(one.frames(), &[[-0.5, 0.0]]);
        assert!(mixed.slice(start, FrameLength::new(2)?).is_err());
        assert!(mixed.mix(&one).is_err());
        assert!(mixed.gain(f64::NAN).is_err());
        assert!(StereoBuffer::new(rate, vec![[0.0, f64::INFINITY]]).is_err());
        Ok(())
    }

    #[test]
    fn sine_rms() -> Result<()> {
        let frames = (0..100)
            .map(|n| [(std::f64::consts::TAU * n as f64 / 100.0).sin(); 2])
            .collect();
        let sine = StereoBuffer::new(SampleRate::new(44100)?, frames)?;
        assert!((sine.peak() - 1.0).abs() < 1e-12);
        assert!((sine.rms() - 0.5_f64.sqrt()).abs() < 1e-12);
        Ok(())
    }
}
