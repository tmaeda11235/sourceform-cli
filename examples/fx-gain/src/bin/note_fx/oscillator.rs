//! Each note has an independent oscillator and release.
use sourceform_fx_sdk::{stream, SAMPLE_RATE};
use std::io::{Error, ErrorKind, Result};

const RELEASE: u32 = SAMPLE_RATE / 100;

pub struct Note {
    start: u32,
    end: u32,
    velocity: u8,
    step: f64,
    phase: f64,
    bend: Option<(u32, f64)>,
}

fn invalid() -> Error {
    Error::new(ErrorKind::InvalidInput,
        "expected start:end:key:velocity[:bend_frame:semitones] in frames, key 0..127, velocity 1..127")
}

fn step(key: u8) -> f64 {
    std::f64::consts::TAU * 440.0 * 2f64.powf((f64::from(key) - 69.0) / 12.0)
        / f64::from(SAMPLE_RATE)
}

impl Note {
    pub fn parse(text: &str) -> Result<Self> {
        let parts: Vec<_> = text.split(':').collect();
        let [start, end, key, velocity, rest @ ..] = parts.as_slice() else {
            return Err(invalid());
        };
        let start = start.parse().map_err(|_| invalid())?;
        let end: u32 = end.parse().map_err(|_| invalid())?;
        let key: u8 = key.parse().map_err(|_| invalid())?;
        let velocity = velocity.parse().map_err(|_| invalid())?;
        if start >= end
            || end.checked_add(RELEASE).is_none()
            || key > 127
            || !(1..=127).contains(&velocity)
        {
            return Err(invalid());
        }
        let bend = match rest {
            [] => None,
            [at, delta] => {
                let at = at.parse().map_err(|_| invalid())?;
                let shifted = key
                    .checked_add_signed(delta.parse().map_err(|_| invalid())?)
                    .ok_or_else(invalid)?;
                if !(start..end).contains(&at) || shifted > 127 {
                    return Err(invalid());
                }
                Some((at, step(shifted)))
            }
            _ => return Err(invalid()),
        };
        Ok(Self {
            start,
            end,
            velocity,
            step: step(key),
            phase: 0.,
            bend,
        })
    }

    fn sample(&mut self, frame: u32) -> f64 {
        if !(self.start..self.end + RELEASE).contains(&frame) {
            return 0.;
        }
        if let Some((at, step)) = self.bend {
            if frame == at {
                self.step = step;
            }
        }
        let gain = 1. - f64::from(frame.saturating_sub(self.end)) / f64::from(RELEASE);
        let value = self.phase.sin() * gain * f64::from(self.velocity) / 127.;
        self.phase = (self.phase + self.step) % std::f64::consts::TAU;
        value
    }
}

pub fn play(mut notes: Vec<(Note, f64)>, gain: f64) -> Result<()> {
    let last = notes.iter().map(|(n, _)| n.end).max().ok_or_else(invalid)?;
    let mut frame = 0u32;
    let gain = gain * 0.5 / notes.len() as f64;
    stream::run(
        stream::Timing {
            latency: 0,
            tail: RELEASE,
        },
        |block| {
            for dst in block {
                let sum: f64 = notes
                    .iter_mut()
                    .map(|(n, level)| n.sample(frame) * *level)
                    .sum();
                *dst = [(sum * gain) as f32; 2];
                frame = frame.checked_add(1).ok_or_else(invalid)?;
            }
            Ok(())
        },
    )?;
    if frame < last + RELEASE {
        return Err(Error::new(
            ErrorKind::UnexpectedEof,
            "note or release truncated",
        ));
    }
    Ok(())
}
