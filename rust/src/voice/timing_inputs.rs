//! Yoko timing model inputs derived from score-aligned HTS labels.
use super::{
    questions,
    scalers::{Scaler, Stage},
    timing::frame,
};
use crate::{Error, Result};
use std::path::Path;

const WIDTH: usize = 331;

pub struct TimingInputs {
    pub timelag: Vec<f32>,
    pub duration: Vec<f32>,
}

// NNSVS converts MIDI to Hz in float32, then takes logs and interpolates
// in float64. Leading and trailing rests extend the nearest pitched note.
fn condition(rows: &mut [f64]) {
    for col in 285..=287 {
        let mut last = None;
        for index in 0..rows.len() / WIDTH {
            let midi = rows[index * WIDTH + col] as f32;
            if midi <= 0. {
                rows[index * WIDTH + col] = 0.;
                continue;
            }
            let hz = 440_f32 * ((midi - 69.) / 12.).exp2();
            let current = f64::from(hz).ln();
            let (left, previous) = last.unwrap_or((0, current));
            for i in left..index {
                let fraction = (i - left) as f64 / (index - left) as f64;
                rows[i * WIDTH + col] = previous + fraction * (current - previous);
            }
            rows[index * WIDTH + col] = current;
            last = Some((index, current));
        }
        if let Some((index, value)) = last {
            for row in rows.chunks_exact_mut(WIDTH).skip(index + 1) {
                row[col] = value;
            }
        }
    }
}

fn note_rows(labels: &[(String, u64, u64)], phones: &[f64]) -> Result<Vec<f64>> {
    if labels.is_empty()
        || labels.len().checked_mul(WIDTH) != Some(phones.len())
        || phones.iter().any(|v| !v.is_finite())
    {
        return Err(Error::invalid("expected 331 finite features per phone"));
    }
    let mut previous = None;
    let mut notes = Vec::new();
    for ((_, start, end), row) in labels.iter().zip(phones.chunks_exact(WIDTH)) {
        let times = (frame(*start), frame(*end));
        if previous == Some(times) {
            continue;
        }
        if times.0 >= times.1 || previous.is_some_and(|(_, until)| until > times.0) {
            return Err(Error::invalid("invalid yoko note interval"));
        }
        notes.extend_from_slice(row);
        previous = Some(times);
    }
    Ok(notes)
}

/// Return row-major [notes,331] and [phones,331] model inputs. No training
/// probe arrays are used. The package must match the inspected yoko voice.
pub fn yoko(root: &Path, labels: &[(String, u64, u64)]) -> Result<TimingInputs> {
    let mut phones = questions::yoko(root, labels)?;
    let mut notes = note_rows(labels, &phones)?;
    // Select onsets before interpolation: a note can have several phonemes.
    condition(&mut notes);
    condition(&mut phones);
    Ok(TimingInputs {
        timelag: Scaler::yoko(root, Stage::Timelag)?.normalize(&notes)?,
        duration: Scaler::yoko(root, Stage::Duration)?.normalize(&phones)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolate_by_note_and_phone_independently() -> Result<()> {
        let labels = [
            ("a".into(), 0, 50000),
            ("s".into(), 50000, 100000),
            ("o".into(), 50000, 100000),
            ("i".into(), 100000, 150000),
        ];
        let mut phones = vec![0.; WIDTH * labels.len()];
        phones[285] = 69.;
        phones[3 * WIDTH + 285] = 81.;
        phones[WIDTH + 286] = 69.;
        phones[WIDTH] = 1.;
        let mut notes = note_rows(&labels, &phones)?;
        assert_eq!(notes.len(), 3 * WIDTH);
        assert_eq!(notes[WIDTH], 1.);
        condition(&mut notes);
        condition(&mut phones);
        let base = 440_f64.ln();
        assert!((notes[WIDTH + 285] - base - 2_f64.ln() / 2.).abs() < 1e-12);
        assert!((phones[WIDTH + 285] - base - 2_f64.ln() / 3.).abs() < 1e-12);
        for row in notes.chunks_exact(WIDTH) {
            assert_eq!(row[286], base);
            assert_eq!(row[287], 0.);
        }
        Ok(())
    }

    #[test]
    fn require_positive_rounded_length_and_matching_rows() {
        let row = [0.; WIDTH];
        let labels = |end| [("a".into(), 0, end)];
        assert!(note_rows(&labels(25001), &row).is_ok());
        let bad = note_rows(&labels(25000), &row).unwrap_err();
        assert!(bad.to_string().contains("note interval"));
        let short = note_rows(&labels(25001), &row[..330]).unwrap_err();
        assert!(short.to_string().contains("331 finite features"));
    }

    #[test]
    #[ignore = "requires local yoko reference and traced label data"]
    fn reproduce_timing_inputs() -> Result<()> {
        use std::{env, path::PathBuf};
        let root = PathBuf::from(env::var_os("DAW_VOICE_REFERENCE").unwrap());
        let graphs = PathBuf::from(env::var_os("DAW_VOICE_GRAPHS").unwrap());
        let hash = env::var("DAW_VOICE_SHA256").unwrap();
        crate::voice::inspect(&root, Some(&hash))?;
        let labels: Vec<(String, u64, u64)> = serde_json::from_slice(&crate::packages::read(
            &graphs.join("scalers/source.json"),
            8 << 20,
        )?)
        .unwrap();
        let inputs = yoko(&root, &labels)?;
        for (name, actual) in [("timelag", inputs.timelag), ("duration", inputs.duration)] {
            let rows = actual.len() / WIDTH;
            let path = graphs.join(format!("{name}.x.npy"));
            let target =
                crate::voice::matrix(&crate::packages::read(&path, 32 << 20)?, rows, WIDTH, true)?;
            let mut max = 0f64;
            for (i, (&a, &b)) in actual.iter().zip(&target).enumerate() {
                let diff = (f64::from(a) - f64::from(b)).abs();
                assert!(
                    diff <= 1e-5 + 1e-5 * f64::from(b).abs(),
                    "{name}[{i}]: {a} != {b}"
                );
                max = max.max(diff);
            }
            println!("{name}: {rows}x{WIDTH}, max abs {max}");
        }
        Ok(())
    }
}
