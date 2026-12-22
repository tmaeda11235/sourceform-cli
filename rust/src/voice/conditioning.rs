//! Frame-level conditioning from phone features and predicted boundaries.
use super::questions::{Layout, YOKO};
use super::scalers::{Scaler, Stage};
use crate::{Error, Result};
use std::path::Path;

fn pitch(rows: &mut [f64], col: usize, width: usize) {
    let mut last: Option<(usize, f64)> = None;
    for i in 0..rows.len() / width {
        let midi = rows[i * width + col];
        if midi <= 0. {
            rows[i * width + col] = 0.;
            continue;
        }
        let value = (440. * ((midi - 69.) / 12.).exp2()).ln();
        rows[i * width + col] = value;
        let (start, from) = last.unwrap_or((0, value));
        for j in start..i {
            rows[j * width + col] =
                from + (value - from) * ((j - start) as f64 / (i - start) as f64);
        }
        last = Some((i, value));
    }
    if let Some((i, value)) = last {
        for row in rows.chunks_exact_mut(width).skip(i + 1) {
            row[col] = value;
        }
    }
}

pub(super) fn expand(layout: Layout, phones: &[f64], times: &[(u64, u64)]) -> Result<Vec<f64>> {
    let width = layout.width + 4;
    if times.is_empty()
        || times.len() > 8192
        || phones.len() != times.len() * layout.width
        || !phones.iter().all(|v| v.is_finite())
    {
        return Err(Error::invalid("invalid phone features"));
    }
    let mut rows = Vec::new();
    let mut previous = times[0].0;
    for (phone, &(begin, end)) in phones.chunks_exact(layout.width).zip(times) {
        if begin != previous || begin >= end || begin % 50000 != 0 || end % 50000 != 0 {
            return Err(Error::invalid("expected contiguous 5 ms boundaries"));
        }
        previous = end;
        let n = (end - begin) / 50000;
        if n > 8192 - (rows.len() / width) as u64 {
            return Err(Error::invalid("phrase exceeds frame limit"));
        }
        for i in 0..n {
            rows.extend_from_slice(phone);
            // NNSVS samples three shifted Gaussian windows on a 600-point grid.
            let j = (200. / n as f64 * i as f64).floor();
            for k in [300., 200., 100.] {
                let z = (-1.5 + 3. * (k + j) / 599.) / 0.4;
                let density = (-0.5 * z * z).exp() / (0.4 * std::f64::consts::TAU.sqrt());
                rows.push(f64::from(density as f32));
            }
            rows.push(n as f64);
        }
    }
    for col in layout.pitch..layout.pitch + 3 {
        pitch(&mut rows, col, width);
    }
    Ok(rows)
}

/// Expand one row per phone to one normalized 335-feature row per 5 ms frame.
/// Boundaries are in 100 ns ticks. The first phone need not start at zero.
pub fn acoustic(root: &Path, phones: &[f64], times: &[(u64, u64)]) -> Result<Vec<f32>> {
    let rows = expand(YOKO, phones, times)?;
    Scaler::yoko(root, Stage::Acoustic)?.normalize(&rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_positions_and_pitch_gaps() -> Result<()> {
        let mut phones = vec![0.; 331 * 3];
        phones[285] = 69.;
        phones[331 * 2 + 285] = 81.;
        let v = expand(
            YOKO,
            &phones,
            &[(50000, 100000), (100000, 200000), (200000, 250000)],
        )?;
        assert_eq!(v.len(), 4 * 335);
        assert!((v[335 + 285] - (440f64.ln() + 2f64.ln() / 3.)).abs() < 1e-12);
        assert_eq!(v[335 + 334], 2.);
        assert_ne!(v[335 + 331], v[670 + 331]);
        assert_eq!(v[286], 0.);
        Ok(())
    }

    #[test]
    fn reject_bad_intervals() {
        for times in [
            [(0, 0), (0, 50000)],
            [(0, 50000), (100000, 150000)],
            [(1, 50000), (50000, 100000)],
            [(0, 50000), (50000, 500000000)],
        ] {
            assert!(expand(YOKO, &[0.; 662], &times).is_err());
        }
    }
}
