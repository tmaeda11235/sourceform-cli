//! One-shot playback of a resolved stereo sample, without looping or release.
use crate::{audio::StereoBuffer, Error, FrameLength, FramePosition, Result};

use std::sync::Arc;
use toml::Value;

pub(crate) struct Zone {
    pub root_midi: u8,
    pub low: u8,
    pub high: u8,
    pub velocity_min: u8,
    pub velocity_max: u8,
    pub sample: Arc<StereoBuffer>,
}

impl Zone {
    pub(crate) fn single(root_midi: u8, sample: Arc<StereoBuffer>) -> Self {
        Self {
            root_midi,
            low: 0,
            high: 127,
            velocity_min: 1,
            velocity_max: 127,
            sample,
        }
    }

    pub(crate) fn select(zones: &[Self], midi: u8, velocity: u8) -> Result<&Self> {
        zones
            .iter()
            .find(|z| {
                (z.low..=z.high).contains(&midi)
                    && (z.velocity_min..=z.velocity_max).contains(&velocity)
            })
            .ok_or_else(|| {
                Error::invalid(format!(
                    "no sampler zone for MIDI {midi}, velocity {velocity}"
                ))
            })
    }
}

pub(crate) fn source(p: &Value) -> Result<&str> {
    p.get("source")
        .and_then(Value::as_str)
        .filter(|s| {
            (1..=80).contains(&s.chars().count())
                && s.chars()
                    .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
        })
        .ok_or_else(|| Error::invalid("invalid sample name"))
}

fn midi(p: &Value, key: &str, default: i64, min: i64) -> Result<u8> {
    p.get(key)
        .map_or(Some(default), Value::as_integer)
        .filter(|n| (min..=127).contains(n))
        .map(|n| n as u8)
        .ok_or_else(|| Error::invalid(format!("invalid {key}")))
}

fn fields(p: &Value, allowed: &[&str]) -> Result<()> {
    let table = p
        .as_table()
        .ok_or_else(|| Error::invalid("expected sampler table"))?;
    if table.keys().any(|k| !allowed.contains(&k.as_str())) {
        return Err(Error::invalid("unsupported sampler setting"));
    }
    Ok(())
}

pub(crate) fn resolve(
    patch: &Value,
    mut load: impl FnMut(&str) -> Result<Arc<StereoBuffer>>,
) -> Result<Vec<Zone>> {
    let Some(entries) = patch.get("zones") else {
        fields(patch, &["mode", "source", "root_midi"])?;
        return Ok(vec![Zone::single(
            midi(patch, "root_midi", 60, 0)?,
            load(source(patch)?)?,
        )]);
    };
    fields(patch, &["mode", "zones"])?;
    let entries = entries
        .as_array()
        .filter(|v| (1..=64).contains(&v.len()))
        .ok_or_else(|| Error::invalid("expected 1..64 sampler zones"))?;
    let mut zones = Vec::new();
    for entry in entries {
        fields(
            entry,
            &[
                "source",
                "root_midi",
                "low",
                "high",
                "velocity_min",
                "velocity_max",
            ],
        )?;
        let low = midi(entry, "low", 0, 0)?;
        let high = midi(entry, "high", 127, 0)?;
        let velocity_min = midi(entry, "velocity_min", 1, 1)?;
        let velocity_max = midi(entry, "velocity_max", 127, 1)?;
        if low > high || velocity_min > velocity_max {
            return Err(Error::invalid("inverted sampler zone"));
        }
        if zones.iter().any(|z: &Zone| {
            low <= z.high
                && z.low <= high
                && velocity_min <= z.velocity_max
                && z.velocity_min <= velocity_max
        }) {
            return Err(Error::invalid("overlapping sampler zones"));
        }
        zones.push(Zone {
            root_midi: midi(entry, "root_midi", -1, 0)?,
            low,
            high,
            velocity_min,
            velocity_max,
            sample: load(source(entry)?)?,
        });
    }
    Ok(zones)
}

#[derive(Debug, Clone, Copy)]
pub struct SampleNote {
    pub root_midi: u8,
    pub midi: u8,
    /// Offset from the start of the output block, in source-rate frames.
    pub start: FramePosition,
    pub gate: FrameLength,
    /// MIDI velocity, unity at 96.
    pub velocity: u8,
    /// Linear gain, applied once together with velocity.
    pub level: f64,
}

impl SampleNote {
    /// Returns silence before the note and ends at the exclusive gate boundary.
    /// Interpolates each channel independently, treating samples past EOF as zero.
    pub fn render(self, source: &StereoBuffer) -> Result<StereoBuffer> {
        if self.root_midi > 127 || self.midi > 127 || !(1..=127).contains(&self.velocity) {
            return Err(Error::invalid("expected MIDI 0..127 and velocity 1..127"));
        }
        let gain = self.level * (f64::from(self.velocity) / 96.0);
        if self.level < 0.0 || !gain.is_finite() {
            return Err(Error::invalid("expected finite nonnegative sampler gain"));
        }
        let end = self.start.checked_end(self.gate)?.get();
        let len = usize::try_from(end).map_err(|_| Error::invalid("sample block too long"))?;
        let mut output = Vec::new();
        output
            .try_reserve_exact(len)
            .map_err(|_| Error::invalid("sample block too long"))?;
        output.resize(len, [0.0; 2]);

        let step = ((f64::from(self.midi) - f64::from(self.root_midi)) / 12.0).exp2();
        let input = source.frames();
        for (n, frame) in output[self.start.get() as usize..].iter_mut().enumerate() {
            let position = n as f64 * step;
            let index = position as usize;
            let Some(a) = input.get(index) else { break };
            let b = input.get(index + 1).copied().unwrap_or([0.0; 2]);
            let t = position.fract();
            for ch in 0..2 {
                frame[ch] = ((1.0 - t) * a[ch] + t * b[ch]) * gain;
            }
        }
        StereoBuffer::new(source.sample_rate(), output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SampleRate;

    fn note() -> Result<SampleNote> {
        Ok(SampleNote {
            root_midi: 60,
            midi: 60,
            start: FramePosition::new(2)?,
            gate: FrameLength::new(2)?,
            velocity: 48,
            level: 0.25,
        })
    }

    #[test]
    fn offset_gate_and_gain_once() -> Result<()> {
        let rate = SampleRate::new(44100)?;
        let source = StereoBuffer::new(rate, vec![[1.0, -0.5], [0.0, 0.5], [1.0, 1.0]])?;
        let audio = note()?.render(&source)?;
        assert_eq!(audio.sample_rate(), rate);
        assert_eq!(
            audio.frames(),
            &[[0.0; 2], [0.0; 2], [0.125, -0.0625], [0.0, 0.0625]]
        );
        Ok(())
    }

    #[test]
    fn octaves_and_zero_padding() -> Result<()> {
        let source =
            StereoBuffer::new(SampleRate::new(44100)?, vec![[0.0; 2], [1.0; 2], [0.5; 2]])?;
        let mut event = SampleNote {
            start: FramePosition::new(0)?,
            gate: FrameLength::new(7)?,
            velocity: 96,
            level: 1.0,
            midi: 48,
            ..note()?
        };
        assert_eq!(
            event.render(&source)?.frames(),
            &[0.0, 0.5, 1.0, 0.75, 0.5, 0.25, 0.0].map(|v| [v; 2])
        );
        event.midi = 72;
        assert_eq!(
            event.render(&source)?.frames(),
            &[0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0].map(|v| [v; 2])
        );
        Ok(())
    }

    #[test]
    fn rejects_invalid_events() -> Result<()> {
        let source = StereoBuffer::new(SampleRate::new(44100)?, vec![[1.0; 2]])?;
        let base = note()?;
        for event in [
            SampleNote { midi: 128, ..base },
            SampleNote {
                root_midi: 128,
                ..base
            },
            SampleNote {
                velocity: 0,
                ..base
            },
            SampleNote {
                level: f64::NAN,
                ..base
            },
            SampleNote {
                start: FramePosition::new(u64::MAX)?,
                ..base
            },
        ] {
            assert!(event.render(&source).is_err());
        }
        Ok(())
    }
}
