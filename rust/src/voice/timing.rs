//! MDN timing adjustment, on a 5 ms grid.
use super::scalers::{read_array, Scaler, Stage};
use crate::{Error, Result};
use std::path::Path;

const STEP: u64 = 50_000; // 100 ns ticks per frame

// NumPy rounds half-integers to even. f64::round_ties_even needs Rust 1.77.
fn nearest(x: f64) -> i64 {
    let lower = x.floor();
    if x - lower == 0.5 && (lower as i64) % 2 == 0 {
        lower as i64
    } else if x - lower == 0.5 {
        x.ceil() as i64
    } else {
        x.round() as i64
    }
}

pub(super) fn frame(ticks: u64) -> i64 {
    let q = ticks / STEP;
    let r = ticks % STEP;
    (q + u64::from(r > STEP / 2 || (r == STEP / 2 && q % 2 == 1))) as i64
}

fn bounded_lag(context: &str, mean: f64) -> i64 {
    let rest = if context.contains('@') {
        context.contains("-sil") || context.contains("-pau")
    } else {
        matches!(context, "sil" | "pau")
    };
    let limit = if rest { 40 } else { 20 };
    nearest(mean).clamp(-limit, limit)
}

/// Raw HTS labels are (context, start, end) tuples, times in 100 ns ticks.
/// Pass normalized ONNX predictions and the matching inspected yoko package.
/// There is one timelag mean per note and one duration mean/sigma per phone.
pub fn yoko(
    root: &Path,
    labels: &[(String, u64, u64)],
    lag_mean: &[f32],
    duration_mean: &[f32],
    duration_sigma: &[f32],
) -> Result<Vec<(u64, u64)>> {
    let lag = Scaler::yoko(root, Stage::Timelag)?.denormalize(lag_mean)?;
    let mean = Scaler::yoko(root, Stage::Duration)?.denormalize(duration_mean)?;
    predicted(root, labels, &lag, &mean, duration_sigma)
}

pub(super) fn predicted(
    root: &Path,
    labels: &[(String, u64, u64)],
    lag: &[f64],
    mean: &[f64],
    duration_sigma: &[f32],
) -> Result<Vec<(u64, u64)>> {
    let var = read_array(
        &root.join("model/out_duration_scaler_var.npy"),
        "1,",
        1,
        true,
    )?[0];
    if var <= 0. || duration_sigma.iter().any(|v| !v.is_finite() || *v <= 0.) {
        return Err(Error::invalid("invalid duration variance"));
    }
    let variance: Vec<_> = duration_sigma
        .iter()
        .map(|&v| (f64::from(v * v) * var).max(1e-14))
        .collect();
    adjust(labels, lag, mean, &variance)
}

fn adjust(
    labels: &[(String, u64, u64)],
    lag: &[f64],
    mean: &[f64],
    variance: &[f64],
) -> Result<Vec<(u64, u64)>> {
    if labels.is_empty()
        || mean.len() != labels.len()
        || variance.len() != labels.len()
        || lag.iter().chain(mean).any(|v| !v.is_finite())
        || variance.iter().any(|v| !v.is_finite() || *v <= 0.)
    {
        return Err(Error::invalid("invalid timing predictions"));
    }
    let mut notes = Vec::new();
    let mut previous = None;
    for (i, (context, start, end)) in labels.iter().enumerate() {
        let (a, b) = (frame(*start), frame(*end));
        if a >= b || context.trim().is_empty() {
            return Err(Error::invalid("invalid HTS note"));
        }
        if previous == Some((a, b)) {
            continue;
        }
        if previous.is_some_and(|(_, last)| last > a) {
            return Err(Error::invalid("overlapping HTS notes"));
        }
        let raw = lag
            .get(notes.len())
            .ok_or_else(|| Error::invalid("missing timelag"))?;
        notes.push((i, a, b, bounded_lag(context, *raw)));
        previous = Some((a, b));
    }
    if notes.len() != lag.len() {
        return Err(Error::invalid("wrong timelag count"));
    }

    let mut out: Vec<(u64, u64)> = Vec::with_capacity(labels.len());
    for (n, &(i, a, b, shift)) in notes.iter().enumerate() {
        let (j, next) = notes.get(n + 1).map_or((labels.len(), 0), |v| (v.0, v.3));
        let length = (b - a - shift + next).max(1) as f64;
        let mut cursor = (a + shift).min(b - (j - i) as i64).max(0) as u64;
        if let Some(last) = out.last_mut() {
            // The next onset wins over the preceding note's rounding error.
            cursor = cursor.max(last.0 + 1);
            last.1 = cursor;
        }
        let total: f64 = mean[i..j].iter().sum();
        let weight: f64 = variance[i..j].iter().sum();
        let rho = (length - total) / weight;
        if !rho.is_finite() || !weight.is_finite() {
            return Err(Error::invalid("invalid timing weights"));
        }
        let proportional = (i..j).any(|k| mean[k] + rho * variance[k] <= 0.);
        for k in i..j {
            let duration = if proportional {
                length * mean[k] / total
            } else {
                mean[k] + rho * variance[k]
            };
            if !duration.is_finite() || duration.abs() > (u64::MAX / STEP) as f64 {
                return Err(Error::invalid("invalid phone duration"));
            }
            let end = cursor
                .checked_add(nearest(duration).max(1) as u64)
                .filter(|&x| x <= u64::MAX / STEP)
                .ok_or_else(|| Error::invalid("phone time overflow"))?;
            out.push((cursor, end));
            cursor = end;
        }
    }
    Ok(out.into_iter().map(|(a, b)| (a * STEP, b * STEP)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_phones_share_note_and_variance_controls_correction() -> Result<()> {
        let labels = [
            ("s".into(), 0, 100 * STEP),
            ("o".into(), 0, 100 * STEP),
            ("a".into(), 100 * STEP, 200 * STEP),
        ];
        let result = adjust(&labels, &[8., -1.], &[20., 60., 120.], &[1., 3., 2.])?;
        assert_eq!(
            result,
            [
                (8 * STEP, 31 * STEP),
                (31 * STEP, 99 * STEP),
                (99 * STEP, 200 * STEP)
            ]
        );
        Ok(())
    }

    #[test]
    fn proportional_fallback_rounds_even_and_next_note_owns_boundary() -> Result<()> {
        let labels = [
            ("k".into(), 0, 10 * STEP),
            ("a".into(), 0, 10 * STEP),
            ("pau".into(), 10 * STEP, 20 * STEP),
        ];
        let result = adjust(&labels, &[0., 0.], &[2., 38., 1.], &[1.; 3])?;
        assert_eq!(
            result,
            [(0, STEP), (STEP, 10 * STEP), (10 * STEP, 20 * STEP)]
        );
        assert_eq!(frame(5 * STEP / 2), 2);
        assert_eq!(frame(7 * STEP / 2), 4);
        assert_eq!(bounded_lag("v@xx-a+", -2.5), -2);
        assert_eq!(bounded_lag("a", 30.), 20);
        assert_eq!(bounded_lag("p@xx-pau+", -45.), -40);
        Ok(())
    }

    #[test]
    fn reject_malformed_timing_inputs() {
        let labels = [("a".into(), 0, STEP)];
        assert!(adjust(&labels, &[], &[1.], &[1.]).is_err());
        assert!(adjust(&labels, &[0.], &[1.], &[0.]).is_err());
        assert!(adjust(&labels, &[0.], &[f64::NAN], &[1.]).is_err());
        assert!(adjust(&[("a".into(), STEP, 0)], &[0.], &[1.], &[1.]).is_err());
    }
}
