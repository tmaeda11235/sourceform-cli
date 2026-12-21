//! Per-note, parallel damped sinusoids for plate and body listening trials.
use crate::{audio::StereoBuffer, Error, Result};
use std::f64::consts::TAU;

pub const MAX_MODES: usize = 16;

#[derive(Clone, Copy)]
pub struct Mode {
    pub hz: f64,
    pub gain: f64,
    /// Seconds for a 60 dB drop in amplitude.
    pub t60: f64,
}

struct Resonance {
    cos: f64,
    sin: f64,
    gain: f64,
    x: [f64; 2],
    y: [f64; 2],
}

fn prepare(modes: &[Mode], rate: f64) -> Result<Vec<Resonance>> {
    if modes.len() > MAX_MODES {
        return Err(Error::invalid("expected at most 16 modes per bank"));
    }
    let mut active = Vec::new();
    for &Mode { hz, gain, t60 } in modes {
        if !hz.is_finite() || hz <= 0. {
            return Err(Error::invalid("expected positive finite mode frequency"));
        }
        if !(0.0..=1.).contains(&gain) {
            return Err(Error::invalid("expected mode gain in 0..=1"));
        }
        if !(0.01..=5.).contains(&t60) {
            return Err(Error::invalid("expected t60 in 0.01..=5 seconds"));
        }
        if hz >= rate / 2. {
            continue;
        }
        let radius = 0.001_f64.powf(1. / (rate * t60));
        let (sin, cos) = (TAU * hz / rate).sin_cos();
        active.push(Resonance {
            cos: radius * cos,
            sin: radius * sin,
            gain,
            x: [0.; 2],
            y: [0.; 2],
        });
    }
    Ok(active)
}

fn tick(bank: &mut [Resonance], input: f64, ch: usize) -> f64 {
    let mut sum = 0.;
    for m in bank {
        // A decaying rotation: the response to an impulse is a damped sine.
        let (x, y) = (m.x[ch], m.y[ch]);
        m.x[ch] = m.cos * x - m.sin * y + m.gain * input;
        m.y[ch] = m.sin * x + m.cos * y;
        sum += m.y[ch];
    }
    sum
}

/// Match the single-note trial and Score. Attenuate only the resonant
/// path by the square root of the excitation length, leaving dry audio intact.
pub fn excite(input: &StereoBuffer, plate: &[Mode], body: &[Mode]) -> Result<StereoBuffer> {
    let scaled = input.gain(1. / (input.frames().len() as f64).sqrt())?;
    resonate(&scaled, plate, body)
}

/// Excite the plate once and add the optional body's response to that plate.
/// Frequencies are already resolved in Hz. State starts at zero on every call.
pub fn resonate(input: &StereoBuffer, plate: &[Mode], body: &[Mode]) -> Result<StereoBuffer> {
    let rate = input.sample_rate().get() as usize;
    if rate != 44100 {
        return Err(Error::invalid("expected 44100 Hz modal input"));
    }
    let mut plate = prepare(plate, rate as f64)?;
    let mut body = prepare(body, rate as f64)?;
    if plate.is_empty() {
        return Err(Error::invalid("expected a plate mode below Nyquist"));
    }
    let source = input.frames();
    let mut out = vec![[0.; 2]; source.len() + 5 * rate];
    for (i, frame) in out.iter_mut().enumerate() {
        for (ch, sample) in frame.iter_mut().enumerate() {
            let x = source.get(i).map_or(0., |p| p[ch]);
            let y = tick(&mut plate, x, ch);
            *sample = y + tick(&mut body, y, ch);
        }
    }
    let fade = (rate / 100).max(2);
    for (k, frame) in out.iter_mut().rev().take(fade).enumerate() {
        for sample in frame {
            *sample *= k as f64 / (fade - 1) as f64;
        }
    }
    StereoBuffer::new(input.sample_rate(), out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SampleRate;

    #[test]
    fn mode_limits_nyquist_decay_and_stereo() -> Result<()> {
        let hit = StereoBuffer::new(SampleRate::new(44100)?, vec![[1., 0.]])?;
        let m = Mode {
            hz: 880.,
            t60: 5.,
            gain: 0.01,
        };
        assert_eq!(prepare(&[m; 16], 44100.)?.len(), 16);
        let over = resonate(&hit, &[m; 17], &[]).unwrap_err();
        assert!(over.to_string().contains("16 modes"));
        assert!(resonate(&hit, &[m], &[m; 17])
            .unwrap_err()
            .to_string()
            .contains("16 modes"));
        for t60 in [0., -1., 0.009, 5.001, f64::NAN, f64::INFINITY] {
            let err = resonate(&hit, &[Mode { t60, ..m }], &[]).unwrap_err();
            assert!(err.to_string().contains("t60"));
        }
        let a = resonate(&hit, &[m], &[])?;
        assert!(a.frames().iter().all(|f| f[1] == 0.));
        let high = [Mode { hz: 22050., ..m }, Mode { hz: 36000., ..m }];
        let b = resonate(&hit, &[m, high[0], high[1]], &high)?;
        assert_eq!(a.frames(), b.frames());
        assert_eq!(b.frames().last(), Some(&[0., 0.]));
        assert!(resonate(&hit, &high, &[])
            .unwrap_err()
            .to_string()
            .contains("Nyquist"));
        Ok(())
    }
}
