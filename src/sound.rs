//! Reproducible tines experiment. Use the first 1024 samples of a mono attack.
use crate::{audio::StereoBuffer, instrument::render, Error, FrameLength, Result};
use std::{f64::consts::TAU, fmt, fs, path::Path};

const N: usize = 1024;
pub(crate) fn spectrum(samples: &[f64; N]) -> [f64; 513] {
    let mut window = [0.; N];
    for (i, v) in window.iter_mut().enumerate() {
        *v = samples[i] * (0.5 - 0.5 * (TAU * i as f64 / (N - 1) as f64).cos());
    }
    std::array::from_fn(|k| {
        let (sin, cos) = (TAU * k as f64 / N as f64).sin_cos();
        let (mut re, mut im) = (0_f64, 0_f64);
        for x in window.iter().rev() {
            (re, im) = (x + re * cos - im * sin, re * sin + im * cos);
        }
        re.hypot(im)
    })
}

pub fn centroid(note: &StereoBuffer) -> Result<f64> {
    let attack = note
        .frames()
        .get(..N)
        .ok_or_else(|| Error::invalid("short attack"))?;
    let bins = spectrum(&std::array::from_fn(|i| attack[i][0]));
    let (mut weight, mut sum) = (0., 0.);
    for (k, magnitude) in bins.into_iter().enumerate() {
        weight += magnitude;
        sum += k as f64 * magnitude;
    }
    let hz = sum / weight * f64::from(note.sample_rate().get()) / N as f64;
    if !hz.is_finite() || hz <= 0. {
        return Err(Error::invalid("silent or invalid attack"));
    }
    Ok(hz)
}

pub struct Report {
    soft: [f64; 2],
    hard: [f64; 2],
    soft_delta: f64,
}

impl Report {
    fn preserved(&self) -> bool {
        self.soft_delta <= 1e-6 && (self.soft[1] / self.soft[0] - 1.).abs() <= 0.01
    }
    fn brighter(&self) -> bool {
        self.hard[1] >= 1.2 * self.hard[0]
    }
    pub fn passed(&self) -> bool {
        self.preserved() && self.brighter()
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "tines MIDI=69 gate=44100 rate=44100 attack=0..1024 Hann magnitude centroid (Hz)"
        )?;
        writeln!(
            f,
            "soft v48 {:.3} -> {:.3} peak_difference={:.8} preserved={}",
            self.soft[0],
            self.soft[1],
            self.soft_delta,
            self.preserved()
        )?;
        write!(
            f,
            "hard v112 {:.3} -> {:.3} brighter={}",
            self.hard[0],
            self.hard[1],
            self.brighter()
        )
    }
}

pub(crate) fn check_brightness_target(bank: &str, name: &str) -> Result<()> {
    let parsed = bank
        .parse::<toml::Value>()
        .map_err(|e| Error::invalid(e.to_string()))?;
    if crate::instrument::physical::patch::source(&parsed, name).is_some() {
        return Err(Error::invalid("electric piano brightness checks do not apply here; use score test and sound diagnose for physical instruments"));
    }
    Ok(())
}

pub fn compare(before: &str, after: &str, out: &Path) -> Result<Report> {
    check_brightness_target(before, "tines")?;
    check_brightness_target(after, "tines")?;
    let gate = FrameLength::new(44100)?;
    let note = |bank, velocity| render(bank, "tines", 69, velocity, gate);
    let a = note(before, 48)?;
    let b = note(after, 48)?;
    let c = note(before, 112)?;
    let d = note(after, 112)?;
    if [&a, &b, &c, &d].iter().any(|n| n.peak() >= 1.) {
        return Err(Error::invalid("clipped preview"));
    }
    let report = Report {
        soft: [centroid(&a)?, centroid(&b)?],
        hard: [centroid(&c)?, centroid(&d)?],
        soft_delta: if a.frames().len() != b.frames().len() {
            f64::INFINITY
        } else {
            a.frames()
                .iter()
                .zip(b.frames())
                .map(|(x, y)| (x[0] - y[0]).abs())
                .fold(0., f64::max)
        },
    };
    fs::create_dir(out)?;
    for (name, clip) in [
        ("before-soft", &a),
        ("after-soft", &b),
        ("before-hard", &c),
        ("after-hard", &d),
    ] {
        clip.write_wav24(out.join(format!("{name}.wav")))?;
    }
    fs::write(out.join("report.txt"), format!("{report}\n"))?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gain_does_not_change_centroid() -> Result<()> {
        let note = render(
            include_str!("../tests/fixtures/sound/instruments.toml"),
            "tines",
            69,
            48,
            FrameLength::new(44100)?,
        )?;
        assert!((centroid(&note)? - centroid(&note.gain(1.5)?)?).abs() < 1e-7);
        assert!(centroid(&note.gain(0.)?).is_err());
        Ok(())
    }
}
