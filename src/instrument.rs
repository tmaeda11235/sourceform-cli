//! Deterministic FM, additive and oscillator preview, and Score granular synthesis.
mod oscillators;
pub mod physical;
use crate::audio::{frame_at, StereoBuffer};
use crate::{Error, FrameLength, Result, SampleRate};
use std::f64::consts::TAU;
use toml::Value;

fn fields(value: &Value, allowed: &[&str]) -> Result<()> {
    let table = value
        .as_table()
        .ok_or_else(|| Error::invalid("expected a table"))?;
    for key in table.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(Error::invalid(format!("unsupported field: {key}")));
        }
    }
    Ok(())
}

fn number(table: &Value, key: &str, default: Option<f64>, min: f64, max: f64) -> Result<f64> {
    let value = match table.get(key) {
        Some(v) => v.as_float().or_else(|| v.as_integer().map(|i| i as f64)),
        None => default,
    };
    value
        .filter(|x| (min..=max).contains(x))
        .ok_or_else(|| Error::invalid(format!("expected {key} in {min}..={max}")))
}

struct Envelope {
    attack: f64,
    decay: f64,
    sustain: f64,
    release: f64,
}

impl Envelope {
    fn parse(v: &Value) -> Result<Self> {
        Ok(Self {
            attack: number(v, "attack", Some(0.01), 0., 10.)?,
            decay: number(v, "decay", Some(0.15), 0., 10.)?,
            sustain: number(v, "sustain", Some(0.7), 0., 1.)?,
            release: number(v, "release", Some(0.2), 0.001, 10.)?,
        })
    }

    fn at(&self, t: f64, gate: f64) -> f64 {
        let held = t.min(gate);
        let level = if held < self.attack {
            held / self.attack
        } else if held < self.attack + self.decay {
            1. - (1. - self.sustain) * (held - self.attack) / self.decay
        } else {
            self.sustain
        };
        level * (1. - (t - gate).max(0.) / self.release).max(0.).powi(2)
    }
}

pub(crate) struct Granular<'a> {
    pub source: &'a str,
    root: u8,
    position: f64,
    grain_ms: f64,
    amp: Envelope,
    cutoff: f64,
}

impl<'a> Granular<'a> {
    pub(crate) fn parse(p: &'a Value) -> Result<Self> {
        fields(
            p,
            &[
                "mode",
                "source",
                "root_midi",
                "position",
                "grain_ms",
                "attack",
                "decay",
                "sustain",
                "release",
                "cutoff",
            ],
        )?;
        let root = p
            .get("root_midi")
            .map_or(Some(60), Value::as_integer)
            .filter(|n| (0..=127).contains(n))
            .ok_or_else(|| Error::invalid("invalid root_midi"))?;
        Ok(Self {
            source: crate::sampler::source(p)?,
            root: root as u8,
            position: number(p, "position", Some(0.5), 0., 1.)?,
            grain_ms: number(p, "grain_ms", Some(80.), 5., 500.)?,
            amp: Envelope::parse(p)?,
            cutoff: number(p, "cutoff", Some(10000.), 20., 20000.)?,
        })
    }

    pub(crate) fn render(
        &self,
        source: &StereoBuffer,
        midi: u8,
        velocity: u8,
        gate: FrameLength,
    ) -> Result<StereoBuffer> {
        let rate = source.sample_rate();
        let hz = f64::from(rate.get());
        let gate = gate.get() as f64 / hz;
        if gate > 30. || midi > 127 || !(1..=127).contains(&velocity) {
            return Err(Error::invalid("invalid granular note"));
        }
        let count = frame_at(rate, gate + self.amp.release)?.get() as usize;
        let mut frames = vec![[0.; 2]; count];
        let input = source.frames();
        let size = (hz * self.grain_ms / 1000.).round() as usize;
        let step = ((f64::from(midi) - f64::from(self.root)) / 12.).exp2();
        let window: Vec<_> = (0..size)
            .map(|i| 0.5 - 0.5 * (TAU * i as f64 / (size - 1) as f64).cos())
            .collect();
        // Independent deterministic jitter for each note. The two channels
        // share grain positions and wrap linearly across the end of the WAV.
        let mut seed = 975u32;
        for at in (0..count).step_by(size / 2) {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let jitter = 0.12 * f64::from(seed) / 4294967296. - 0.06;
            let start = (self.position + jitter) * input.len() as f64;
            for (i, (dst, weight)) in frames[at..].iter_mut().zip(&window).enumerate() {
                let pos = (start + i as f64 * step).rem_euclid(input.len() as f64);
                let a = pos as usize % input.len();
                let b = (a + 1) % input.len();
                for (ch, output) in dst.iter_mut().enumerate() {
                    *output +=
                        weight * (input[a][ch] + pos.fract() * (input[b][ch] - input[a][ch]));
                }
            }
        }
        let gain = 0.65 * f64::from(velocity) / 96.;
        let a = (-TAU * self.cutoff / hz).exp();
        let mut state = [0.; 2];
        for (i, frame) in frames.iter_mut().enumerate() {
            let level = gain * self.amp.at(i as f64 / hz, gate);
            for (sample, prev) in frame.iter_mut().zip(&mut state) {
                *prev = (1. - a) * *sample + a * *prev;
                *sample = level * *prev;
            }
        }
        StereoBuffer::new(rate, frames)
    }
}

struct Tremolo {
    hz: f64,
    depth: f64,
    phase: f64,
}

fn modulations(patch: &Value) -> Result<Vec<Tremolo>> {
    let Some(value) = patch.get("modulations") else {return Ok(Vec::new())};
    let mods = value
        .as_array()
        .filter(|m| m.len() <= 8)
        .ok_or_else(|| Error::invalid("expected up to 8 modulations"))?;
    mods.iter()
        .map(|m| {
            fields(m, &["target", "wave", "hz", "phase", "depth"])?;
            if m.get("target").and_then(Value::as_str) != Some("level")
                || m.get("wave").is_some_and(|v| v.as_str() != Some("sine"))
            {
                return Err(Error::invalid("only sine level modulation is supported"));
            }
            Ok(Tremolo {
                hz: number(m, "hz", None, f64::MIN_POSITIVE, 40.)?,
                depth: number(m, "depth", None, -24., 24.)?,
                phase: number(m, "phase", Some(0.), 0., 1.)?,
            })
        })
        .collect()
}

pub(crate) fn validate(bank: &Value, name: &str) -> Result<()> {
    validate_at(bank, name, 40)
}

pub(crate) fn validate_at(bank: &Value, name: &str, midi: u8) -> Result<()> {
    prepare(bank, name, midi, 96, FrameLength::new(1)?, true, None).map(|_| ())
}

pub fn render(
    bank: &str,
    name: &str,
    midi: u8,
    velocity: u8,
    gate: FrameLength,
) -> Result<StereoBuffer> {
    let bank = bank
        .parse::<Value>()
        .map_err(|e| Error::invalid(e.to_string()))?;
    render_parsed(&bank, name, midi, velocity, gate)
}

pub(crate) fn render_parsed(
    bank: &Value,
    name: &str,
    midi: u8,
    velocity: u8,
    gate: FrameLength,
) -> Result<StereoBuffer> {
    prepare(bank, name, midi, velocity, gate, false, None)?
        .ok_or_else(|| Error::invalid("missing audio"))
}

fn prepare(
    bank: &Value,
    name: &str,
    midi: u8,
    velocity: u8,
    gate: FrameLength,
    validate_only: bool,
    strike_cutoff: Option<f64>,
) -> Result<Option<StereoBuffer>> {
    let rate = SampleRate::new(44100)?;
    let hz = f64::from(rate.get());
    if midi > 127 || !(1..=127).contains(&velocity) || gate.get() > u64::from(rate.get()) * 30 {
        return Err(Error::invalid(
            "expected MIDI 0..127, velocity 1..127 and gate up to 30 s",
        ));
    }
    fields(bank, &["instruments"])?;
    let p = bank
        .get("instruments")
        .and_then(|v| v.get(name))
        .ok_or_else(|| Error::invalid(format!("missing instrument: {name}")))?;
    if p.get("mode").and_then(Value::as_str) == Some("physical") {
        let patch = physical::patch::Patch::parse(bank, name, midi, velocity)?;
        return if validate_only {
            Ok(None)
        } else {
            patch.render(bank, name, midi, velocity, gate).map(Some)
        };
    }
    let frequency = 440. * ((f64::from(midi) - 69.) / 12.).exp2();
    let mode = p.get("mode").and_then(Value::as_str);
    if mode != Some("subtractive") && p.get("oscillators").is_some() {
        return Err(Error::invalid("oscillators require mode = subtractive"));
    }
    let partials = match mode {
        Some("fm") if p.get("harmonics").is_none() => None,
        Some("subtractive")
            if ["harmonics", "fm_ratio", "fm_index", "fm_index_hard"]
                .iter()
                .all(|k| p.get(*k).is_none()) =>
        {
            Some(oscillators::partials(p, frequency, hz / 2.)?)
        }
        Some("additive")
            if ["fm_ratio", "fm_index", "fm_index_hard"]
                .iter()
                .all(|k| p.get(*k).is_none()) =>
        {
            let h = p
                .get("harmonics")
                .and_then(Value::as_array)
                .filter(|a| (1..=64).contains(&a.len()))
                .ok_or_else(|| Error::invalid("expected 1..64 harmonics"))?;
            let weights = h
                .iter()
                .map(|v| {
                    v.as_float()
                        .or_else(|| v.as_integer().map(|n| n as f64))
                        .filter(|x| x.is_finite() && *x >= 0.)
                        .ok_or_else(|| Error::invalid("invalid harmonic"))
                })
                .collect::<Result<Vec<_>>>()?;
            let total = weights.iter().sum::<f64>();
            if !total.is_finite() || total == 0. {
                return Err(Error::invalid("invalid harmonic sum"));
            }
            Some(
                weights
                    .into_iter()
                    .enumerate()
                    .map(|(n, w)| ((n + 1) as f64, w / total))
                    .take_while(|(k, _)| k * frequency < hz / 2.)
                    .collect(),
            )
        }
        _ => {
            return Err(Error::invalid(
                "unsupported synthesis mode or incompatible fields",
            ))
        }
    };
    fields(
        p,
        &[
            "mode",
            "harmonics",
            "oscillators",
            "fm_index",
            "fm_index_hard",
            "fm_ratio",
            "attack",
            "decay",
            "sustain",
            "release",
            "filter_env",
            "modulations",
            "cutoff",
        ],
    )?;
    let amp = Envelope::parse(p)?;
    let mods = modulations(p)?;
    let cutoff = strike_cutoff.unwrap_or(number(p, "cutoff", Some(10000.), 20., 20000.)?);
    let filter = if let Some(f) = p.get("filter_env") {
        fields(f, &["attack", "decay", "sustain", "release", "octaves"])?;
        Some((Envelope::parse(f)?, number(f, "octaves", None, -10., 10.)?))
    } else {
        None
    };
    let ratio = number(p, "fm_ratio", Some(2.), 0.1, 16.)?;
    let base = number(p, "fm_index", Some(2.), 0., 20.)?;
    let hard = number(p, "fm_index_hard", Some(base), 0., 20.)?;
    if validate_only {
        return Ok(None);
    }
    let index = base + (hard - base) * (f64::from(velocity.saturating_sub(64)) / 63.);
    let gain = 0.65 * f64::from(velocity) / 96.;
    let gate = gate.get() as f64 / hz;
    let count = frame_at(rate, gate + amp.release)?.get() as usize;
    let mut frames = Vec::with_capacity(count);
    let mut filtered = 0.;
    for i in 0..count {
        let t = i as f64 / hz;
        let angle = TAU * frequency * t;
        let raw = if let Some(weights) = &partials {
            weights.iter().map(|(k, w)| w * (k * angle).sin()).sum()
        } else {
            (angle + index * (angle * ratio).sin()).sin()
        };
        let octaves = filter
            .as_ref()
            .map_or(0., |(env, depth)| env.at(t, gate) * depth);
        let fc = (cutoff * octaves.exp2()).clamp(20., 20000.);
        let a = (-TAU * fc / hz).exp();
        filtered = (1. - a) * raw + a * filtered;
        let level = mods.iter().fold(1., |level, m| {
            level + m.depth * (TAU * (t * m.hz + m.phase)).sin()
        });
        let sample = filtered * amp.at(t, gate) * level.clamp(0., 2.) * gain;
        frames.push([sample; 2]);
    }
    StereoBuffer::new(rate, frames).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BANK: &str = include_str!("../tests/fixtures/sound/instruments.toml");

    #[test]
    fn tines_velocity_is_applied_once() -> Result<()> {
        let gate = FrameLength::new(44100)?;
        let soft = render(BANK, "tines", 69, 48, gate)?;
        let hard = render(BANK, "tines", 69, 96, gate)?;
        assert_eq!(soft.frames().len(), 44100 + 24255);
        assert!(soft.frames().iter().any(|v| v[0].abs() > 0.1));
        for ([left, right], strong) in soft.frames().iter().zip(hard.frames()) {
            assert_eq!(left, right);
            assert_eq!(2. * left, strong[0]);
        }
        Ok(())
    }

    #[test]
    fn hard_index_preserves_soft_notes_and_interpolates() -> Result<()> {
        let gate = FrameLength::new(441)?;
        let note = |index: &str, velocity| {
            render(
                &format!("[instruments.x]\nmode='fm'\nfm_index={index}"),
                "x",
                69,
                velocity,
                gate,
            )
        };
        for (velocity, expected) in [(32, "1"), (64, "1"), (85, "2"), (127, "4")] {
            assert_eq!(
                note("1\nfm_index_hard=4", velocity)?.frames(),
                note(expected, velocity)?.frames()
            );
        }
        Ok(())
    }

    #[test]
    fn unsupported_or_invalid_input_is_rejected() -> Result<()> {
        let gate = FrameLength::new(441)?;
        for bad in [
            "unknown=5",
            "fm_index=nan",
            "fm_index_hard=21",
            "filter_env={bad=1}",
            "modulations=[{target='pitch', hz=1,depth=1}]",
        ] {
            assert!(render(
                &format!("[instruments.x]\nmode='fm'\n{bad}"),
                "x",
                69,
                96,
                gate
            )
            .is_err());
        }
        for (name, midi, velocity) in [
            ("crystal", 69, 96),
            ("missing", 69, 96),
            ("tines", 128, 96),
            ("tines", 69, 0),
        ] {
            assert!(render(BANK, name, midi, velocity, gate).is_err());
        }
        assert!(render(BANK, "tines", 69, 96, FrameLength::new(u64::MAX)?).is_err());
        Ok(())
    }
}
