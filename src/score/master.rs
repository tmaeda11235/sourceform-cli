//! Offline stereo master at the Score render rate. Loudness and interpolated
//! peaks are estimates; the results are not a bit-exact FFmpeg measurement.
use super::{fx, Score};
use crate::{audio::StereoBuffer, Error, Result};
use toml::Value;

const RATE: usize = 44100;
const HOP: usize = RATE / 10;

pub(super) struct Settings {
    stages: Vec<fx::Stage>,
    normalize: bool,
    target: f64,
    limiter: bool,
    ceiling: f64,
    release_ms: f64,
}

impl Settings {
    fn parse(settings: &Value, bpm: f64) -> Result<Self> {
        let table = settings
            .as_table()
            .ok_or_else(|| Error::invalid("expected [master]"))?;
        for key in table.keys() {
            if !matches!(
                key.as_str(),
                "normalize"
                    | "target_lufs"
                    | "limiter"
                    | "ceiling_dbtp"
                    | "release_ms"
                    | "bypass"
                    | "fx"
            ) {
                return Err(Error::invalid(format!("unsupported master.{key}")));
            }
        }
        let flag = |name: &str| match settings.get(name) {
            None => Ok(false),
            Some(v) => v
                .as_bool()
                .ok_or_else(|| Error::invalid(format!("expected boolean master.{name}"))),
        };
        let number = |name: &str, default: f64, min: f64, max: f64| match settings.get(name) {
            None => Ok(default),
            Some(v) => v
                .as_float()
                .or_else(|| v.as_integer().map(|n| n as f64))
                .filter(|n| (min..=max).contains(n))
                .ok_or_else(|| Error::invalid(format!("expected master.{name} in {min}..={max}"))),
        };
        let bypass = flag("bypass")?;
        let stages = match settings.get("fx") {
            Some(chain) => fx::parse_chain("master.fx", chain, bpm)?,
            None => Vec::new(),
        };
        Ok(Self {
            stages: if bypass { Vec::new() } else { stages },
            normalize: flag("normalize")? && !bypass,
            target: number("target_lufs", -14., -50., -5.)?,
            limiter: flag("limiter")? && !bypass,
            // Leave the same 0.1 dB margin as the legacy renderer.
            ceiling: amplitude(number("ceiling_dbtp", -1., -20., 0.)? - 0.1),
            release_ms: number("release_ms", 100., 10., 1000.)?,
        })
    }
}

pub(super) fn output_frames(score: &Score, settings: Option<&Settings>) -> usize {
    let tail: usize = settings
        .into_iter()
        .flat_map(|s| &s.stages)
        .map(fx::Stage::tail_frames)
        .sum();
    score.render_frames() + tail
}

pub(super) fn parse(value: Option<&Value>, score: &Score) -> Result<Option<Settings>> {
    let settings = value.map(|v| Settings::parse(v, score.bpm)).transpose()?;
    if output_frames(score, settings.as_ref()) > 600 * RATE {
        return Err(Error::invalid("master.fx exceeds 600 seconds"));
    }
    Ok(settings)
}

fn amplitude(db: f64) -> f64 {
    10f64.powf(db / 20.)
}

// K-weighting at 44.1 kHz: high shelf followed by RLB high-pass.
// Each channel has independent delay state, continuous across 100 ms hops.
#[derive(Default)]
struct Weight {
    shelf: [f64; 2],
    high_pass: [f64; 2],
}

impl Weight {
    fn apply(&mut self, x: f64) -> f64 {
        let y = 1.5308412300503476 * x + self.shelf[0];
        self.shelf = [
            -2.650979995154729 * x + 1.6636551132560204 * y + self.shelf[1],
            1.1690790799215869 * x - 0.7125954280732254 * y,
        ];
        let z = y + self.high_pass[0];
        self.high_pass = [
            -2. * y + 1.9891696736297957 * z + self.high_pass[1],
            y - 0.9891990357870394 * z,
        ];
        z
    }
}

pub(super) fn integrated(frames: &[[f64; 2]]) -> Result<f64> {
    let (mut l, mut r) = (Weight::default(), Weight::default());
    let powers: Vec<_> = frames
        .chunks_exact(HOP)
        .map(|chunk| {
            chunk
                .iter()
                .map(|[a, b]| l.apply(*a).powi(2) + r.apply(*b).powi(2))
                .sum::<f64>()
                / HOP as f64
        })
        .collect();
    let mean = |gate: f64| {
        let (sum, n) = powers
            .windows(4)
            .map(|w| w.iter().sum::<f64>() / 4.)
            .filter(|&v| v > gate)
            .fold((0., 0usize), |(s, n), v| (s + v, n + 1));
        if n == 0 || !sum.is_finite() {
            return Err(Error::invalid(
                "master normalization requires 400 ms of audio with measurable loudness",
            ));
        }
        Ok(sum / n as f64)
    };
    let absolute = 10f64.powf((-70. + 0.691) / 10.);
    let relative = mean(absolute)? * 0.1;
    Ok(-0.691 + 10. * mean(absolute.max(relative))?.log10())
}

// Each interpolation endpoint must protect both adjacent blocks. This gives
// one block of lookahead without delaying the output or shifting note starts.
fn limit(frames: &mut [[f64; 2]], settings: &Settings) {
    const BLOCK: usize = 220;
    let release = (-(BLOCK as f64) * 1000. / (RATE as f64 * settings.release_ms)).exp();
    let gains = frames.chunks(BLOCK).map(|block| {
        let peak = block.iter().flatten().fold(0f64, |p, v| p.max(v.abs()));
        settings.ceiling / peak.max(settings.ceiling)
    });
    let mut bounds = Vec::new();
    let mut last = 1f64;
    let mut previous = 1f64;
    for gain in gains.chain([1.]) {
        previous = last.min(gain).min(1. - (1. - previous) * release);
        bounds.push(previous);
        last = gain;
    }
    for (block, ends) in frames.chunks_mut(BLOCK).zip(bounds.windows(2)) {
        for (i, frame) in block.iter_mut().enumerate() {
            let g = ends[0] + (ends[1] - ends[0]) * i as f64 / BLOCK as f64;
            frame[0] *= g;
            frame[1] *= g;
        }
    }
}

// Three fractional phases plus the original samples. Use a 12-tap Lanczos
// kernel with zero extension at both ends to estimate intersample overshoot.
pub(super) fn interpolated_peak(frames: &[[f64; 2]]) -> f64 {
    let phases = [0.25, 0.5, 0.75].map(|fraction| {
        let sinc = |x: f64| x.sin() / x;
        let mut taps: [f64; 12] = std::array::from_fn(|i| {
            let x = std::f64::consts::PI * (i as f64 - 5. - fraction);
            sinc(x) * sinc(x / 6.)
        });
        let sum = taps.iter().sum::<f64>();
        for t in &mut taps {
            *t /= sum;
        }
        taps
    });
    let mut peak = 0f64;
    let mut window = [[0.; 2]; 12];
    for &frame in frames.iter().chain(&[[0.; 2]; 11]) {
        peak = peak.max(frame[0].abs()).max(frame[1].abs());
        window.rotate_left(1);
        window[11] = frame;
        for phase in &phases {
            let (mut l, mut r) = (0f64, 0f64);
            for i in 0..12 {
                l += window[i][0] * phase[i];
                r += window[i][1] * phase[i];
            }
            peak = peak.max(l.abs()).max(r.abs());
        }
    }
    peak
}

pub(super) fn process(audio: StereoBuffer, settings: Option<&Settings>) -> Result<StereoBuffer> {
    let audio = match settings {
        Some(s) if !s.stages.is_empty() => {
            let rate = audio.sample_rate();
            let mut frames = audio.into_frames();
            fx::process_chain("master.fx", &s.stages, &mut frames)?;
            StereoBuffer::new(rate, frames)?
        }
        _ => audio,
    };
    let Some(s) = settings.filter(|s| s.normalize || s.limiter) else {
        let peak = audio.peak();
        return if peak > 0.98 {
            audio.gain(0.98 / peak)
        } else {
            Ok(audio)
        };
    };
    let rate = audio.sample_rate();
    if rate.get() != RATE as u32 {
        return Err(Error::invalid("master requires 44100 Hz"));
    }
    let mut db = if s.normalize {
        s.target - integrated(audio.frames())?
    } else {
        0.
    };
    let mut best = None;
    let mut smallest = f64::INFINITY;
    for _ in 0..6 {
        let gain = amplitude(db);
        let mut frames: Vec<_> = audio
            .frames()
            .iter()
            .map(|[l, r]| [l * gain, r * gain])
            .collect();
        if s.limiter {
            limit(&mut frames, s);
        }
        let peak = interpolated_peak(&frames);
        if peak > s.ceiling {
            let trim = s.ceiling / peak;
            for v in frames.iter_mut().flatten() {
                *v *= trim;
            }
        }
        let error = if s.normalize {
            s.target - integrated(&frames)?
        } else {
            0.
        };
        let improvement = smallest - error.abs();
        if improvement > 0. {
            smallest = error.abs();
            best = Some(frames);
        }
        if smallest <= 0.15 || !s.limiter || improvement < 0.01 {
            break;
        }
        db += error.clamp(-6., 6.);
    }
    StereoBuffer::new(
        rate,
        best.ok_or_else(|| Error::invalid("invalid master gain"))?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SampleRate;

    fn mix() -> Settings {
        let settings = include_str!("../../tests/fixtures/score/mix.toml")
            .parse::<Value>()
            .unwrap();
        Settings::parse(&settings["master"], 120.).unwrap()
    }

    #[test]
    fn normalizes_stereo_sine() -> Result<()> {
        let input: Vec<_> = (0..RATE)
            .map(|i| {
                let phase = std::f64::consts::TAU * 1000. * i as f64 / RATE as f64;
                [0.1 * phase.sin(); 2]
            })
            .collect();
        assert!((integrated(&input)? + 20.).abs() < 0.1);
        let output = process(
            StereoBuffer::new(SampleRate::new(44100)?, input)?,
            Some(&mix()),
        )?;
        assert_eq!(output.frames().len(), RATE);
        assert!((integrated(output.frames())? + 16.).abs() <= 0.15);
        Ok(())
    }

    #[test]
    fn protects_between_samples_without_moving_audio() -> Result<()> {
        let input = vec![[2., -1.], [2., -1.], [-2., 1.], [-2., 1.]];
        assert!(interpolated_peak(&input) > 2.);
        let settings = "limiter=true\nceiling_dbtp=-3".parse::<Value>().unwrap();
        let output = process(
            StereoBuffer::new(SampleRate::new(44100)?, input)?,
            Some(&Settings::parse(&settings, 120.)?),
        )?;
        assert!(interpolated_peak(output.frames()) <= amplitude(-3.));
        assert!(output.frames()[0][0] > 0. && output.frames()[2][0] < 0.);
        for [l, r] in output.frames() {
            assert_eq!(*l, -2. * r);
        }
        Ok(())
    }

    #[test]
    fn rejects_invalid_controls_and_ungated_signal() -> Result<()> {
        for arg in [
            "limiter=1",
            "target_lufs=nan",
            "ceiling_dbtp=1",
            "ratio=2",
            "release_ms=0",
        ] {
            assert!(Settings::parse(&arg.parse::<Value>().unwrap(), 120.).is_err());
        }
        let rate = SampleRate::new(44100)?;
        let silent = StereoBuffer::new(rate, vec![[0.; 2]; RATE])?;
        assert!(process(silent, Some(&mix())).is_err());
        let short = StereoBuffer::new(rate, vec![[1.; 2]; HOP])?;
        assert!(process(short.clone(), Some(&mix())).is_err());
        assert_eq!(process(short, None)?.peak(), 0.98);
        Ok(())
    }
}
