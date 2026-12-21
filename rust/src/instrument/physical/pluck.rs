//! Experimental Karplus-Strong resonance for single-note trials.
use crate::{audio::StereoBuffer, Error, Result, SampleRate};

const RATE: usize = 44100;
/// Fixed gate in frames (10 ms).
pub const GATE: usize = RATE / 100;
const SEED: u32 = 127;

fn frequency(midi: u8) -> f64 {
    440. * ((f64::from(midi) - 69.) / 12.).exp2()
}

/// Fixed-seed zero-mean noise burst for one note.
pub fn noise() -> Result<StereoBuffer> {
    let mut state = SEED;
    let mut burst = [0.; 16];
    for x in &mut burst {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        *x = f64::from(state) / f64::from(u32::MAX) - 0.5;
    }
    let dc = burst.iter().sum::<f64>() / burst.len() as f64;
    StereoBuffer::new(
        SampleRate::new(RATE as u32)?,
        burst.iter().map(|x| [x - dc; 2]).collect(),
    )
}

/// Validated parameters. Delay state is reset on every call to resonate.
pub struct Pluck {
    midi: u8,
    position: f64,
    feedback: f64,
    coupling: f64,
    tail: usize,
}
impl Pluck {
    /// E2..E6, fractional pluck position, gain per period and post-gate seconds.
    pub fn new(midi: u8, position: f64, feedback: f64, tail_seconds: f64) -> Result<Self> {
        if !(40..=88).contains(&midi) {
            return Err(Error::invalid("expected MIDI 40..=88 (E2..E6)"));
        }
        for (key, x, min, max) in [
            ("position", position, 0.1, 0.5),
            ("feedback", feedback, 0.9, 0.999),
            ("tail_seconds", tail_seconds, 0.1, 5.),
        ] {
            if !(min..=max).contains(&x) {
                return Err(Error::invalid(format!("expected {key} in {min}..={max}")));
            }
        }
        Ok(Self {
            midi,
            position,
            feedback,
            coupling: 0.,
            tail: (tail_seconds * RATE as f64).round() as usize,
        })
    }

    pub(super) fn with_coupling(mut self, amount: f64) -> Result<Self> {
        if !(0.0..=0.5).contains(&amount) {
            return Err(Error::invalid("expected coupling in 0..=0.5"));
        }
        self.coupling = amount;
        Ok(self)
    }

    /// Dual-mono excitation at 44100 Hz, at most 20 ms including release.
    pub fn resonate(&self, input: &StereoBuffer) -> Result<StereoBuffer> {
        if input.sample_rate().get() != RATE as u32 {
            return Err(Error::invalid("expected 44100 Hz excitation"));
        }
        if input.frames().len() > 2 * GATE {
            return Err(Error::invalid("expected at most 882 excitation frames"));
        }
        if input.frames().iter().any(|[l, r]| l != r) {
            return Err(Error::invalid("expected mono excitation on both channels"));
        }
        let Self {
            midi,
            position,
            feedback,
            coupling,
            tail,
        } = *self;
        // Minimum output length 4851 exceeds maximum burst + offset (882 + 268).
        let period = RATE as f64 / frequency(midi);
        let offset = (position * period).round() as usize;
        let mut y = vec![0.; GATE + tail];
        // Both candidate sources are mono. A delayed inverted copy selects the
        // pluck position. Attenuate sustained excitation over multiple round trips.
        let scale = 0.5 / (input.frames().len() as f64 / period).ceil();
        for (i, frame) in input.frames().iter().enumerate() {
            y[i] += scale * frame[0];
            y[i + offset] -= scale * frame[0];
        }
        let primary = LoopDelay::new(period);
        if coupling == 0. {
            for i in primary.n..y.len() {
                y[i] += primary.returning(&y, i, feedback);
            }
        } else {
            let mut other = vec![0.; y.len()];
            primary.couple(&mut y, &mut other, feedback, coupling);
            for (x, z) in y.iter_mut().zip(other) {
                *x += 0.5 * z;
            }
        }
        for (i, x) in y.iter_mut().rev().take(GATE).enumerate() {
            *x *= i as f64 / (GATE - 1) as f64;
        }
        StereoBuffer::new(input.sample_rate(), y.into_iter().map(|x| [x; 2]).collect())
    }
}

struct LoopDelay {
    n: usize,
    f: f64,
    period: f64,
}

impl LoopDelay {
    fn new(period: f64) -> Self {
        // The two-point averaging filter contributes half a frame of delay.
        let delay = period - 0.5;
        Self {
            n: delay.floor() as usize,
            f: delay.fract(),
            period,
        }
    }

    fn returning(&self, y: &[f64], i: usize, feedback: f64) -> f64 {
        let Some(j) = i.checked_sub(self.n) else { return 0. };
        let previous = if j > 0 { y[j - 1] } else { 0. };
        let older = if j > 1 { y[j - 2] } else { 0. };
        let f = self.f;
        0.5 * feedback * ((1. - f) * y[j] + previous + f * older)
    }

    fn couple(&self, y: &mut [f64], z: &mut [f64], feedback: f64, c: f64) {
        // Eight cents sharp. Both returns use past samples only. Each row
        // sums to one before loop loss, so coupling cannot add loop gain.
        let other = Self::new(self.period / (8.0_f64 / 1200.).exp2());
        for i in other.n..y.len() {
            let a = self.returning(y, i, feedback);
            let b = other.returning(z, i, feedback);
            y[i] += (1. - c) * a + c * b;
            z[i] = c * a + (1. - c) * b;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coupling_partial_transfer_matches_both_paths() {
        let delay = LoopDelay::new(RATE as f64 / frequency(69));
        let mut a = [0.; 400];
        a[0] = 1.;
        let mut b = [0.; 400];
        let c = 0.02;
        let gain = 0.995;
        delay.couple(&mut a, &mut b, gain, c);
        // At n+1 the central tap contributes exactly half the loop gain.
        assert_eq!(a[delay.n + 1], (1. - c) * gain * 0.5);
        assert_eq!(b[delay.n + 1], c * gain * 0.5);
        let other = LoopDelay::new(delay.period / (8.0_f64 / 1200.).exp2());
        let i = delay.n + other.n + 2;
        let one_way = (1. - c) * delay.returning(&a, i, gain);
        let returned = c * other.returning(&b, i, gain);
        assert!(returned > 0.);
        assert_eq!(a[i], one_way + returned);
    }

    #[test]
    fn coupling_transfers_then_returns_and_decays_before_fade() {
        let peak = |x: &[f64]| x.iter().map(|s| s.abs()).fold(0., f64::max);
        for midi in [40, 69, 88] {
            let delay = LoopDelay::new(RATE as f64 / frequency(midi));
            let mut a = vec![0.; 5 * RATE + GATE];
            a[0] = 1.;
            let mut b = vec![0.; a.len()];
            delay.couple(&mut a, &mut b, 0.999, 0.5);
            // Same transfer loss in the first loop but suppress only the
            // second string's return. The first echo alone proves no return.
            let mut one_way = vec![0.; 3 * delay.n];
            one_way[0] = 1.;
            for i in delay.n..one_way.len() {
                one_way[i] += 0.5 * delay.returning(&one_way, i, 0.999);
            }
            assert_eq!(peak(&b[..delay.n]), 0.);
            assert_eq!(&a[..delay.n + 3], &one_way[..delay.n + 3]);
            let returned = a
                .iter()
                .zip(one_way)
                .map(|(x, y)| (x - y).abs())
                .fold(0., f64::max);
            let transfer = peak(&b[..2 * delay.n]);
            assert!(transfer > 0.2 && returned > 0.05);
            for x in [&a, &b] {
                let first = peak(&x[GATE..RATE]);
                let last = peak(&x[4 * RATE..5 * RATE]);
                eprintln!("MIDI {midi}: transfer {transfer:.6}, return {returned:.6}, peak {first:.6} -> {last:.6}");
                assert!(x.iter().all(|v| v.is_finite() && v.abs() <= 1.));
                assert!(first > 0. && last < first * 0.5);
            }
        }
    }

    #[test]
    fn excitation_bounds_and_reset() -> Result<()> {
        let burst = |hz, n, frame| StereoBuffer::new(SampleRate::new(hz)?, vec![frame; n]);
        let string = Pluck::new(40, 0.5, 0.9, 0.1)?;
        let valid = burst(44100, 882, [0.25; 2])?;
        let wet = string.resonate(&valid)?;
        assert_eq!(wet.frames().len(), 4851);
        assert_eq!(wet.frames(), string.resonate(&valid)?.frames());
        for (input, why) in [
            (burst(48000, 1, [0.; 2])?, "44100"),
            (burst(44100, 883, [0.; 2])?, "882"),
            (burst(44100, 5000, [0.; 2])?, "882"),
            (burst(44100, 1, [0., 1.])?, "mono"),
        ] {
            assert!(string
                .resonate(&input)
                .unwrap_err()
                .to_string()
                .contains(why));
        }
        Ok(())
    }

    #[test]
    fn parameter_bounds() -> Result<()> {
        let wet = Pluck::new(88, 0.1, 0.999, 5.)?.resonate(&noise()?)?;
        assert_eq!(wet.frames().len(), 220941);
        assert_eq!(wet.frames().last(), Some(&[0.; 2]));
        for midi in [39, 89, 255] {
            assert!(Pluck::new(midi, 0.2, 0.99, 1.).is_err());
        }
        for x in [f64::NAN, f64::INFINITY, 0.099, 0.501] {
            assert!(Pluck::new(69, x, 0.99, 1.).is_err());
        }
        for x in [f64::NAN, f64::INFINITY, 0.899, 1.] {
            assert!(Pluck::new(69, 0.2, x, 1.).is_err());
        }
        for x in [f64::NAN, f64::INFINITY, 0.099, 5.001] {
            assert!(Pluck::new(69, 0.2, 0.99, x).is_err());
        }
        Ok(())
    }
}
