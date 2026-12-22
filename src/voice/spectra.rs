//! Restore the two WORLD spectra for Yoko's 48 kHz, 5 ms frame layout.
use crate::{packages, Error, Result};
use std::path::Path;

const BINS: usize = 1025;
const ORDER: usize = 60;
pub struct Spectra {
    pub spectrum: Vec<f64>,
    pub aperiodicity: Vec<f64>,
}

fn note_mask(timing: &[(String, u64, u64)], count: usize) -> Result<Vec<bool>> {
    let mut mask = Vec::with_capacity(count);
    let mut previous = None;
    for &(ref label, start, end) in timing {
        if previous.is_some_and(|p| p != start)
            || end <= start
            || start % 50000 != 0
            || end % 50000 != 0
        {
            return Err(Error::invalid("expected contiguous 5 ms timing"));
        }
        previous = Some(end);
        let field = label
            .split_once("/E:")
            .and_then(|(_, s)| s.split_once(']'))
            .map(|(note, _)| note)
            .ok_or_else(|| Error::invalid("missing HTS note"))?;
        let note = match field.as_bytes() {
            b"xx" => false,
            [b'A'..=b'G', b'0'..=b'9'] | [b'A'..=b'G', b'#' | b'b', b'0'..=b'9'] => true,
            _ => return Err(Error::invalid("unsupported HTS note")),
        };
        let length = ((end - start) / 50000) as usize;
        if length > count - mask.len() {
            return Err(Error::invalid("timing longer than features"));
        }
        mask.resize(mask.len() + length, note);
    }
    if mask.len() != count {
        return Err(Error::invalid("timing shorter than features"));
    }
    Ok(mask)
}

fn variance(root: &Path) -> Result<Vec<f64>> {
    let bytes = packages::read(&root.join("model/out_acoustic_scaler_var.npy"), 4096)?;
    if !bytes.starts_with(b"\x93NUMPY\x01\x00") || bytes.len() < 10 {
        return Err(Error::invalid("expected NumPy 1.0 scaler"));
    }
    let end = 10 + usize::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    if bytes.len() != end + 206 * 8
        || std::str::from_utf8(&bytes[10..end])
            .unwrap_or_default()
            .trim_end()
            != "{'descr': '<f8', 'fortran_order': False, 'shape': (206,), }"
    {
        return Err(Error::invalid("expected Yoko variance vector"));
    }
    let values = bytes[end..]
        .chunks_exact(8)
        .take(ORDER)
        .map(|b| f64::from_le_bytes(b.try_into().unwrap()))
        .collect::<Vec<_>>();
    if values.iter().any(|x| !x.is_finite() || *x <= 0.) {
        return Err(Error::invalid("invalid spectral variance"));
    }
    Ok(values)
}

fn scale(values: &mut [f32], mask: &[bool], gv: f64) -> Result<()> {
    let notes = values
        .iter()
        .zip(mask)
        .filter_map(|(&v, &note)| note.then_some(v));
    let n = notes.clone().count();
    if n == 0 {
        return Ok(());
    }
    let mean = notes.clone().sum::<f32>() / n as f32;
    let variance = notes.map(|x| (x - mean).powi(2)).sum::<f32>() / n as f32;
    if variance <= 0. || !variance.is_finite() {
        return Err(Error::invalid("degenerate note variance"));
    }
    let gain = (gv / f64::from(variance)).sqrt();
    for (value, &note) in values.iter_mut().zip(mask) {
        if note {
            *value = (gain * f64::from(*value - mean) + f64::from(mean)) as f32;
        }
    }
    Ok(())
}

fn noise(frame: &[f32], ap: &mut Vec<f64>) {
    let mut db = [0.; 7];
    db[0] = -60.;
    db[6] = -1e-12;
    for (x, v) in db[1..6].iter_mut().zip(&frame[62..67]) {
        *x = f64::from(v.clamp(-60., 0.));
    }
    let unvoiced = db[1..6].iter().sum::<f64>() > -2.5;
    for bin in 0..BINS {
        let band = (bin / 128).min(5);
        let fraction = (bin - band * 128) as f64 / if band == 5 { 384. } else { 128. };
        let level = db[band] + (db[band + 1] - db[band]) * fraction;
        ap.push(if bin == 0 && frame[61] < 0.5 {
            1.
        } else if unvoiced {
            1. - 1e-12
        } else {
            10f64.powf(level / 20.)
        });
    }
}

fn basis() -> Vec<[f64; ORDER]> {
    // Evaluate the mel cepstrum directly on the all-pass warped grid.
    // 0.554 is the 48 kHz coefficient used by the reference.
    (0..BINS)
        .map(|bin| {
            let angle = std::f64::consts::PI * bin as f64 / 1024.;
            let warped = angle + 2. * (0.554 * angle.sin()).atan2(1. - 0.554 * angle.cos());
            std::array::from_fn(|i| 2. * (i as f64 * warped).cos())
        })
        .collect()
}

/// Supply the verified local Yoko reference directory (timing and scaler)
/// and the row-major static MLPG features, 70 coefficients per frame.
pub fn yoko_spectra(root: &Path, features: &[f32]) -> Result<Spectra> {
    let timing: Vec<(String, u64, u64)> =
        serde_json::from_slice(&packages::read(&root.join("timing.json"), 1 << 20)?)
            .map_err(super::json_error)?;
    from_timing(root, features, &timing)
}

pub(super) fn from_timing(
    root: &Path,
    features: &[f32],
    timing: &[(String, u64, u64)],
) -> Result<Spectra> {
    let n = features.len() / 70;
    if !(2..=8192).contains(&n)
        || features.len() != n * 70
        || !features.iter().all(|v| v.is_finite())
    {
        return Err(Error::invalid("expected 2..8192 finite Yoko frames"));
    }
    let mask = note_mask(timing, n)?;
    let gv = variance(root)?;
    let mut frames = features.to_vec();
    for column in (0..ORDER).chain(62..67) {
        let mut values = features
            .chunks_exact(70)
            .map(|row| row[column])
            .collect::<Vec<_>>();
        if (2..ORDER).contains(&column) {
            scale(&mut values, &mask, gv[column])?;
        }
        super::pitch::smooth(&mut values, 50);
        for (row, v) in frames.chunks_exact_mut(70).zip(values) {
            row[column] = v;
        }
    }
    let mut spectrum = Vec::with_capacity(n * BINS);
    let mut aperiodicity = Vec::with_capacity(n * BINS);
    let grid = basis();
    for row in frames.chunks_exact(70) {
        for weights in &grid {
            let log_power = row
                .iter()
                .zip(weights)
                .map(|(c, w)| f64::from(*c) * w)
                .sum::<f64>();
            let power = f64::from(log_power.exp() as f32);
            if !power.is_finite() || power <= 0. {
                return Err(Error::invalid("invalid spectral envelope"));
            }
            spectrum.push(power);
        }
        noise(row, &mut aperiodicity);
    }
    Ok(Spectra {
        spectrum,
        aperiodicity,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variance_applies_only_to_notes() {
        let mut x = [100., -1., 1., -100.];
        scale(&mut x, &[false, true, true, false], 4.).unwrap();
        assert_eq!(x, [100., -2., 2., -100.]);
        assert!(scale(&mut [1.; 2], &[true; 2], 1.).is_err());
    }

    #[test]
    fn noise_interpolates_in_decibels() {
        let mut row = [0.; 70];
        row[62..67].fill(-20.);
        let mut ap = Vec::new();
        noise(&row, &mut ap);
        assert_eq!(ap.len(), BINS);
        assert_eq!(ap[0], 1.);
        assert!((ap[128] - 0.1).abs() < 1e-12);
        assert!((ap[832] - 10f64.powf(-0.5)).abs() < 1e-12);
    }
}
