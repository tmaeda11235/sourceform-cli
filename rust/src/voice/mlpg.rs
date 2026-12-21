//! Yoko acoustic output scaler and multistream parameter generation.
use crate::{packages, Error, Result};
use std::path::Path;

const INPUT: usize = 206;
const OUTPUT: usize = 70;
type Stats = [f64; INPUT];

fn scaler(data: &[u8]) -> Result<Stats> {
    let invalid = || Error::invalid("expected NumPy v1 little-endian 206-element f64 vector");
    if data.len() < 10 || !data.starts_with(b"\x93NUMPY\x01\x00") {
        return Err(invalid());
    }
    let start = 10 + usize::from(u16::from_le_bytes([data[8], data[9]]));
    if data.len() != start + INPUT * 8
        || std::str::from_utf8(&data[10..start])
            .map_err(|_| invalid())?
            .trim_end()
            != "{'descr': '<f8', 'fortran_order': False, 'shape': (206,), }"
    {
        return Err(invalid());
    }
    let mut out = [0.; INPUT];
    for (v, bytes) in out.iter_mut().zip(data[start..].chunks_exact(8)) {
        *v = f64::from_le_bytes(bytes.try_into().unwrap());
    }
    Ok(out)
}

/// Recover 70 static coefficients per frame from normalized [T,206] predictions.
/// Use only with the matching, previously inspected yoko reference directory.
pub fn yoko(root: &Path, normalized: &[f32]) -> Result<Vec<f32>> {
    let read = |name: &str| {
        let file = root.join(format!("model/out_acoustic_scaler_{name}.npy"));
        scaler(&packages::read(&file, 4096)?)
    };
    generate(normalized, &read("mean")?, &read("scale")?, &read("var")?)
}

// For each column, A = W' P W has only two nonzero off-diagonals
// on either side. Store its upper triangle and RHS, eliminate in place.
#[derive(Clone, Copy, Default)]
struct Row {
    diag: f64,
    one: f64,
    two: f64,
    rhs: f64,
}

fn solve(rows: &mut [Row]) -> Result<()> {
    for t in 0..rows.len() {
        let r = rows[t];
        if !r.diag.is_finite() || r.diag <= 0. {
            return Err(Error::invalid("invalid MLPG pivot"));
        }
        if let Some(next) = rows.get_mut(t + 1) {
            let factor = r.one / r.diag;
            next.diag -= factor * r.one;
            next.one -= factor * r.two;
            next.rhs -= factor * r.rhs;
        }
        if let Some(next) = rows.get_mut(t + 2) {
            let factor = r.two / r.diag;
            next.diag -= factor * r.two;
            next.rhs -= factor * r.rhs;
        }
    }
    let (mut one, mut two) = (0., 0.);
    for row in rows.iter_mut().rev() {
        row.rhs = (row.rhs - row.one * one - row.two * two) / row.diag;
        two = one;
        one = row.rhs;
    }
    Ok(())
}

fn generate(x: &[f32], mean: &Stats, scale: &Stats, var: &Stats) -> Result<Vec<f32>> {
    if x.is_empty()
        || x.len() % INPUT != 0
        || x.iter().any(|v| !v.is_finite())
        || mean.iter().any(|v| !v.is_finite())
        || scale.iter().chain(var).any(|v| !v.is_finite() || *v <= 0.)
    {
        return Err(Error::invalid("invalid yoko predictions or scaler"));
    }
    let frames = x.len() / INPUT;
    let mut output = vec![0f32; frames * OUTPUT];
    let mut rows = vec![Row::default(); frames];
    let value = |t: usize, d: usize| f64::from(x[t * INPUT + d]) * scale[d] + mean[d];
    // (input offset, static width, output offset), each followed by deltas and accelerations.
    for (start, width, target) in [(0, 60, 0), (180, 1, 60), (184, 5, 62), (199, 2, 67)] {
        for j in 0..width {
            let d = start + j;
            let p = 1. / var[d];
            let q = 1. / var[d + width];
            let r = 1. / var[d + 2 * width];
            for (t, row) in rows.iter_mut().enumerate() {
                *row = Row {
                    diag: p,
                    rhs: p * value(t, d),
                    ..Row::default()
                };
            }
            // Interior windows [-.5, 0, .5] and [1, -2, 1].
            // Dynamic precision is zero at the first and last frame.
            for t in 1..frames - 1 {
                let delta = q * value(t, d + width);
                let accel = r * value(t, d + 2 * width);
                rows[t - 1].diag += 0.25 * q + r;
                rows[t].diag += 4. * r;
                rows[t + 1].diag += 0.25 * q + r;
                rows[t - 1].one -= 2. * r;
                rows[t].one -= 2. * r;
                rows[t - 1].two += r - 0.25 * q;
                rows[t - 1].rhs += accel - 0.5 * delta;
                rows[t].rhs -= 2. * accel;
                rows[t + 1].rhs += accel + 0.5 * delta;
            }
            solve(&mut rows)?;
            for (t, row) in rows.iter().enumerate() {
                output[t * OUTPUT + target + j] = row.rhs as f32;
            }
        }
    }
    for (t, row) in output.chunks_exact_mut(OUTPUT).enumerate() {
        row[61] = value(t, 183) as f32;
        row[69] = value(t, 205) as f32;
    }
    if output.iter().any(|v| !v.is_finite()) {
        return Err(Error::invalid("non-finite MLPG output"));
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_frame_delta_and_acceleration_have_closed_form_solutions() -> Result<()> {
        let mut x = [0.; INPUT * 3];
        x[60] = 99.; // Edge dynamic observations are ignored.
        x[INPUT + 60] = 1.;
        x[INPUT + 182] = 1.;
        let out = generate(&x, &[0.; INPUT], &[1.; INPUT], &[1.; INPUT])?;
        for (t, row) in out.chunks_exact(OUTPUT).enumerate() {
            assert!((row[0] - [-1., 0., 1.][t] / 3.).abs() < 1e-6);
            assert!((row[60] - [1., -2., 1.][t] / 7.).abs() < 1e-6);
        }
        Ok(())
    }

    #[test]
    fn single_frame_retains_static_streams_and_rejects_bad_data() -> Result<()> {
        let mut x = [0.; INPUT];
        for (i, v) in x.iter_mut().enumerate() {
            *v = i as f32;
        }
        let run = |a: &[f32], var: &Stats| generate(a, &[1.; INPUT], &[2.; INPUT], var);
        let out = run(&x, &[1.; INPUT])?;
        for (i, d) in [
            (59, 59),
            (60, 180),
            (61, 183),
            (66, 188),
            (68, 200),
            (69, 205),
        ] {
            assert_eq!(out[i], 2. * x[d] + 1.);
        }
        assert!(run(&x, &[0.; INPUT]).is_err());
        assert!(run(&x[..205], &[1.; INPUT]).is_err());
        x[0] = f32::NAN;
        assert!(run(&x, &[1.; INPUT]).is_err());
        assert!(scaler(b"invalid").is_err());
        Ok(())
    }

    #[test]
    fn quadratic_motion_matches_all_windows_for_variable_lengths() -> Result<()> {
        // For a consistent trajectory the weighted residual is zero, even
        // when delta and acceleration have different precisions.
        for frames in [2, 3, 4, 11, 392, 791] {
            let mut x = vec![0.; frames * INPUT];
            let mut var = [1.; INPUT];
            var[201] = 2.;
            var[203] = 0.125;
            for (i, row) in x.chunks_exact_mut(INPUT).enumerate() {
                let t = i as f32;
                row[199] = (0.25 * t - 1.) * t + 1.;
                row[201] = 0.5 * t - 1.;
                row[203] = 0.5;
                if i == 0 || i + 1 == frames {
                    row[201] = -5000.;
                    row[203] = 5000.;
                }
            }
            let out = generate(&x, &[0.; INPUT], &[1.; INPUT], &var)?;
            assert_eq!(out.len(), frames * OUTPUT);
            for (source, target) in x.chunks_exact(INPUT).zip(out.chunks_exact(OUTPUT)) {
                assert!((target[67] - source[199]).abs() < 1e-6);
            }
        }
        Ok(())
    }

    #[test]
    fn malformed_scaler_shape_precision_and_overflow_fail_closed() {
        let header = "{'descr': '<f8', 'fortran_order': False, 'shape': (206,), }";
        let mut data = b"\x93NUMPY\x01\x00".to_vec();
        data.extend((header.len() as u16).to_le_bytes());
        data.extend(header.as_bytes());
        data.extend(1f64.to_le_bytes().repeat(INPUT));
        assert_eq!(scaler(&data).unwrap(), [1.; INPUT]);
        assert!(scaler(&data[..data.len() - 1]).is_err());
        data[10 + header.find("206").unwrap()] = b'1';
        assert!(scaler(&data).is_err());
        data[8..10].copy_from_slice(&u16::MAX.to_le_bytes());
        assert!(scaler(&data).is_err());

        let x = [1.; INPUT * 2];
        let ones = [1.; INPUT];
        assert!(generate(&[], &ones, &ones, &ones).is_err());
        for invalid in [0., -1., f64::INFINITY, f64::NAN] {
            let mut stats = ones;
            stats[0] = invalid;
            assert!(generate(&x, &ones, &stats, &ones).is_err());
            assert!(generate(&x, &ones, &ones, &stats).is_err());
        }
        assert!(generate(&x, &[f64::NAN; INPUT], &ones, &ones).is_err());
        assert!(generate(&x, &ones, &ones, &[f64::from_bits(1); INPUT]).is_err());
        assert!(generate(&x, &ones, &[f64::MAX; INPUT], &ones).is_err());
    }
}
