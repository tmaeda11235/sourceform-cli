//! Timing model inputs derived from score-aligned HTS labels.
use super::{
    questions::{self, Layout, YOKO},
    scalers::{Scaler, Stage},
    timing::frame,
};
use crate::{Error, Result};
use std::path::Path;

#[cfg(test)]
const WIDTH: usize = YOKO.width;

pub struct TimingInputs {
    pub timelag: Vec<f32>,
    pub duration: Vec<f32>,
}

// NNSVS converts MIDI to Hz in float32, then takes logs and interpolates
// in float64. Leading and trailing rests extend the nearest pitched note.
fn condition(layout: Layout, rows: &mut [f64]) {
    for col in layout.pitch..layout.pitch + 3 {
        let mut last = None;
        for index in 0..rows.len() / layout.width {
            let midi = rows[index * layout.width + col] as f32;
            if midi <= 0. {
                rows[index * layout.width + col] = 0.;
                continue;
            }
            let hz = 440_f32 * ((midi - 69.) / 12.).exp2();
            let current = f64::from(hz).ln();
            let (left, previous) = last.unwrap_or((0, current));
            for i in left..index {
                let fraction = (i - left) as f64 / (index - left) as f64;
                rows[i * layout.width + col] = previous + fraction * (current - previous);
            }
            rows[index * layout.width + col] = current;
            last = Some((index, current));
        }
        if let Some((index, value)) = last {
            for row in rows.chunks_exact_mut(layout.width).skip(index + 1) {
                row[col] = value;
            }
        }
    }
}

fn note_rows(layout: Layout, labels: &[(String, u64, u64)], phones: &[f64]) -> Result<Vec<f64>> {
    if labels.is_empty()
        || labels.len().checked_mul(layout.width) != Some(phones.len())
        || phones.iter().any(|v| !v.is_finite())
    {
        return Err(Error::invalid(format!(
            "expected {} finite features per phone",
            layout.width
        )));
    }
    let mut previous = None;
    let mut notes = Vec::new();
    for ((_, start, end), row) in labels.iter().zip(phones.chunks_exact(layout.width)) {
        let times = (frame(*start), frame(*end));
        if previous == Some(times) {
            continue;
        }
        if times.0 >= times.1 || previous.is_some_and(|(_, until)| until > times.0) {
            return Err(Error::invalid("invalid note interval"));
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
    let mut notes = note_rows(YOKO, labels, &phones)?;
    // Select onsets before interpolation: a note can have several phonemes.
    condition(YOKO, &mut notes);
    condition(YOKO, &mut phones);
    Ok(TimingInputs {
        timelag: Scaler::yoko(root, Stage::Timelag)?.normalize(&notes)?,
        duration: Scaler::yoko(root, Stage::Duration)?.normalize(&phones)?,
    })
}

/// Produce row-major [frames,282] acoustic inputs from the supported Score
/// subset. The caller supplies the inspected static WORLD package and its
/// matching timing session. No reference labels or feature arrays are read.
pub fn static_world(
    root: &Path,
    song: &Path,
    track: &str,
    infer: impl Fn(Stage, Vec<f32>) -> Result<Vec<Vec<f32>>>,
) -> Result<Vec<f32>> {
    Ok(static_score(root, song, track, infer)?.frames)
}

pub(super) struct StaticScore {
    pub frames: Vec<f32>,
    #[cfg(all(windows, target_arch = "x86_64"))]
    pub boundaries: Vec<(u64, u64)>,
}

pub(super) fn static_score(
    root: &Path,
    song: &Path,
    track: &str,
    infer: impl Fn(Stage, Vec<f32>) -> Result<Vec<Vec<f32>>>,
) -> Result<StaticScore> {
    use super::{conditioning, labels, questions::ETK, timing};
    let labels = labels::static_world(song, track)?;
    let phones = questions::load(ETK, root, &labels)?;
    let predict = |stage, mut rows: Vec<f64>| -> Result<(Vec<f64>, Vec<f32>)> {
        condition(ETK, &mut rows);
        let scaler = Scaler::static_world(root, stage)?;
        let output = infer(stage, scaler.normalize(&rows)?)?;
        let [mean, sigma]: [Vec<f32>; 2] = output
            .try_into()
            .map_err(|_| Error::invalid("expected timing mean and sigma"))?;
        if mean.len() != rows.len() / ETK.width
            || sigma.len() != mean.len()
            || sigma.iter().any(|v| !v.is_finite() || *v <= 0.)
        {
            return Err(Error::invalid("invalid timing output"));
        }
        Ok((scaler.denormalize(&mean)?, sigma))
    };
    let (lag, _) = predict(Stage::Timelag, note_rows(ETK, &labels, &phones)?)?;
    let (mean, sigma) = predict(Stage::Duration, phones.clone())?;
    let times = timing::predicted(root, &labels, &lag, &mean, &sigma)?;
    let frames = conditioning::expand(ETK, &phones, &times)?;
    Ok(StaticScore {
        frames: Scaler::static_world(root, Stage::Acoustic)?.normalize(&frames)?,
        #[cfg(all(windows, target_arch = "x86_64"))]
        boundaries: times,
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
        let mut notes = note_rows(YOKO, &labels, &phones)?;
        assert_eq!(notes.len(), 3 * WIDTH);
        assert_eq!(notes[WIDTH], 1.);
        condition(YOKO, &mut notes);
        condition(YOKO, &mut phones);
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
        assert!(note_rows(YOKO, &labels(25001), &row).is_ok());
        let bad = note_rows(YOKO, &labels(25000), &row).unwrap_err();
        assert!(bad.to_string().contains("note interval"));
        let short = note_rows(YOKO, &labels(25001), &row[..330]).unwrap_err();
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

    #[test]
    fn etk_pitch_and_frame_columns() -> Result<()> {
        use super::super::{conditioning, questions::ETK};
        let mut phones = vec![0.; 278 * 2];
        phones[264] = 69.;
        phones[277] = -1.;
        let rows = conditioning::expand(ETK, &phones, &[(0, 50000), (50000, 150000)])?;
        assert_eq!(rows.len(), 282 * 3);
        assert_eq!(rows[277], -1.);
        assert_eq!(rows[281], 1.);
        assert_eq!(rows[282 + 281], 2.);
        condition(ETK, &mut phones);
        for row in rows.chunks_exact(282).chain(phones.chunks_exact(278)) {
            assert_eq!(&row[263..266], &[0., 440_f64.ln(), 0.]);
        }
        assert!(conditioning::expand(YOKO, &phones, &[(0, 50000), (50000, 150000)]).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires local static WORLD package and timing traces"]
    fn static_score_inputs() -> Result<()> {
        use crate::voice::scalers::read_array;
        use std::{env, path::PathBuf};
        let dir = PathBuf::from(env::var_os("DAW_STATIC_REFERENCE").unwrap());
        let root = dir.join("windows-preview");
        let same = |actual: &[f32], expected: Vec<f64>| {
            assert_eq!(actual.len(), expected.len());
            for (i, (&a, b)) in actual.iter().zip(expected).enumerate() {
                assert!(
                    (f64::from(a) - b).abs() <= 1e-5,
                    "input {i}: {a} expected {b}"
                );
            }
        };
        for (case, frames) in [("short", 400), ("higher", 400), ("long", 800)] {
            let song = Path::new("tests/fixtures/score/vocal").join(format!("{case}.toml"));
            let trace = dir.join("timed").join(case);
            let source: Vec<(String, u64, u64)> = serde_json::from_slice(&crate::packages::read(
                &trace.join("source.json"),
                1 << 20,
            )?)
            .unwrap();
            assert_eq!(crate::voice::labels::yoko(&song, "Lead")?, source);
            let actual = static_world(&root, &song, "Lead", |stage, x| {
                let n = x.len() / 278;
                let name = match stage {
                    Stage::Timelag => "timelag",
                    Stage::Duration => "duration",
                    _ => unreachable!(),
                };
                let read = |suffix: &str, width: usize| {
                    read_array(
                        &trace.join(format!("{name}.{suffix}.npy")),
                        &format!("1, {n}, {width}"),
                        n * width,
                        false,
                    )
                };
                same(&x, read("x", 278)?);
                ["mean", "sigma"]
                    .iter()
                    .map(|name| Ok(read(name, 1)?.into_iter().map(|v| v as f32).collect()))
                    .collect()
            })?;
            same(
                &actual,
                read_array(
                    &trace.join("acoustic.npy"),
                    &format!("{frames}, 282"),
                    frames * 282,
                    false,
                )?,
            );
        }
        Ok(())
    }
}
