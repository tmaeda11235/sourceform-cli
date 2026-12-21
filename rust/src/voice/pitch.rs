//! Yoko WORLD pitch trajectory, before job-specific pitch edits.
use crate::{Error, Result};

#[derive(Clone, Copy, Debug)]
pub struct Pitch {
    pub log_hz: f32,
    pub vuv: f32,
    pub hz: f32,
}

// Butterworth order 5 at 200 frames/s. Odd reflection, steady initial
// conditions, then forward and reverse filtering as in scipy.signal.filtfilt.
pub(super) fn smooth(values: &mut [f32], cutoff_hz: u8) {
    const PAD: usize = 18;
    let n = values.len();
    if n <= PAD {
        return;
    }
    // scipy.signal.butter(5, cutoff_hz / 100)
    let (gain, a) = if cutoff_hz == 50 {
        (
            0.052786404500042045,
            [
                -4.163336342344337e-16,
                0.6334368540005048,
                -1.318605337420283e-16,
                0.0557280900008412,
                -3.093530431865843e-18,
            ],
        )
    } else if cutoff_hz == 12 {
        (
            0.00013663567547083635,
            [
                -3.7820506762329753,
                5.837478361871282,
                -4.577743759762329,
                1.8192723309180043,
                -0.2925839151789158,
            ],
        )
    } else {
        (
            0.001282581078960685,
            [
                -2.9754221097456828,
                3.8060181193204103,
                -2.5452528683304663,
                0.8811300754378365,
                -0.1254306221553556,
            ],
        )
    };
    let b = [1., 5., 10., 10., 5., 1.].map(|x| x * gain);
    let mut padded = Vec::with_capacity(n + 2 * PAD);
    for i in (1..=PAD).rev() {
        padded.push(f64::from(2. * values[0] - values[i]));
    }
    padded.extend(values.iter().copied().map(f64::from));
    for i in 1..=PAD {
        padded.push(f64::from(2. * values[n - 1] - values[n - 1 - i]));
    }
    for _ in 0..2 {
        let mut state = [0.; 6];
        for i in (0..5).rev() {
            state[i] = state[i + 1] + (b[i + 1] - a[i]) * padded[0];
        }
        for sample in &mut padded {
            let output = b[0] * *sample + state[0];
            for i in 0..5 {
                state[i] = state[i + 1] + b[i + 1] * *sample - a[i] * output;
            }
            *sample = output;
        }
        padded.reverse();
    }
    for (v, y) in values.iter_mut().zip(&padded[PAD..]) {
        *v = *y as f32;
    }
}

// NNSVS 0.1.1 uses the last index as the exclusive endpoint when
// a segment continues all the way to the last frame.
fn segments(active: impl Iterator<Item = bool>) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut first = None;
    let mut last = 0;
    for (i, on) in active.enumerate() {
        last = i;
        if on {
            first.get_or_insert(i);
        } else if let Some(start) = first.take() {
            ranges.push((start, i));
        }
    }
    if let Some(start) = first {
        ranges.push((start, last));
    }
    ranges
}

fn interpolate(values: &mut [f32]) {
    let Some(mut left) = values.iter().position(|x| *x > 0.) else { return; };
    let initial = values[left];
    values[..left].fill(initial);
    for right in left + 1..values.len() {
        if values[right] <= 0. {
            continue;
        }
        let start = f64::from(values[left]);
        let slope = (f64::from(values[right]) - start) / (right - left) as f64;
        for (idx, v) in values[left + 1..right].iter_mut().enumerate() {
            *v = (start + slope * (idx + 1) as f64) as f32;
        }
        left = right;
    }
    let end = values[left];
    values[left + 1..].fill(end);
}

/// Accept only the Yoko static acoustic layout, 70 floats per 5 ms frame.
/// The pitch is absolute log Hz. Columns 67..70 encode sine vibrato.
pub fn yoko_f0(features: &[f32]) -> Result<Vec<Pitch>> {
    if features.is_empty() || features.len() % 70 != 0 || features.iter().any(|v| !v.is_finite()) {
        return Err(Error::invalid("expected finite 70-column Yoko features"));
    }
    let frames = features.chunks_exact(70).collect::<Vec<_>>();
    let mut pitch: Vec<_> = frames
        .iter()
        .map(|row| {
            if row[61] < 0.5 || row[60] == 0. {
                0.
            } else {
                row[60].exp()
            }
        })
        .collect();
    // Earlier smoothing can extend into the next vibrato segment. Each
    // modulation starts from the original prediction, never that filtered tail.
    let original = pitch.clone();
    let voiced = segments(pitch.iter().map(|x| *x > 0.));
    let vibrato = segments(frames.iter().map(|row| row[69] >= 0.5 && row[67] > 0.));
    let mut ends = voiced.into_iter().map(|(_, e)| e).peekable();
    for (start, end) in vibrato {
        for i in start..end {
            let depth = f64::from(frames[i][67].clamp(30., 150.));
            let rate = f64::from(frames[i][68].clamp(3., 8.));
            let phase = std::f64::consts::TAU * rate * (i - start) as f64 / 200.;
            pitch[i] = (f64::from(original[i]) * (depth * phase.sin() / 1200.).exp2()) as f32;
        }
        while ends.peek().is_some_and(|v| *v <= end) {
            ends.next();
        }
        if let Some(&limit) = ends.peek() {
            smooth(&mut pitch[start..limit], 12);
        }
    }
    for hz in &mut pitch {
        if *hz != 0. {
            *hz = hz.ln();
        }
        if !hz.is_finite() {
            return Err(Error::invalid("invalid vibrato trajectory"));
        }
    }
    interpolate(&mut pitch);
    smooth(&mut pitch, 20);
    pitch
        .into_iter()
        .zip(frames)
        .map(|(log_hz, row)| {
            let vuv = row[61];
            let hz = if vuv < 0.5 || log_hz == 0. {
                0.
            } else {
                log_hz.exp()
            };
            if !hz.is_finite() || !log_hz.is_finite() {
                return Err(Error::invalid("invalid pitch trajectory"));
            }
            Ok(Pitch { log_hz, vuv, hz })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_and_interpolation() {
        let mut frames = [[0.; 70]; 5];
        for (i, value) in [(1, 220f32), (3, 440.)] {
            frames[i][60] = value.ln();
            frames[i][61] = 0.5;
        }
        let track = yoko_f0(&frames.concat()).unwrap();
        assert_eq!(track[0].hz, 0.);
        assert_eq!(track[0].log_hz, track[1].log_hz);
        assert_eq!(track[2].hz, 0.);
        assert!((track[2].log_hz - (220f32 * 440.).sqrt().ln()).abs() < 1e-5);
        assert_eq!(track[4].log_hz, track[3].log_hz);
        assert!((track[3].hz - 440.).abs() < 1e-3);
        assert_eq!(yoko_f0(&[0.; 70]).unwrap()[0].hz, 0.);
        assert!(yoko_f0(&[0.; 69]).is_err());
        assert!(yoko_f0(&[f32::NAN; 70]).is_err());
    }

    #[test]
    fn smoothing_preserves_constant_pitch() {
        for n in [18, 19, 80] {
            let mut values = vec![261.62; n];
            smooth(&mut values, 12);
            smooth(&mut values, 20);
            assert_eq!(values, vec![261.62; n]);
        }
    }
}
