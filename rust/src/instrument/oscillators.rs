//! Fixed-pitch, band-limited partials for the legacy oscillator list.
use super::{fields, number, Error, Result, Value};

/// Return (frequency multiplier, amplitude) pairs for the additive renderer.
pub(super) fn partials(p: &Value, hz: f64, nyquist: f64) -> Result<Vec<(f64, f64)>> {
    let rows = p
        .get("oscillators")
        .and_then(Value::as_array)
        .filter(|v| (1..=4).contains(&v.len()))
        .ok_or_else(|| Error::invalid("expected 1..=4 oscillators"))?;
    let mut parts = Vec::new();
    let mut total = 0.;
    for row in rows {
        fields(row, &["wave", "semitones", "cents", "gain"])?;
        let wave = row.get("wave").and_then(Value::as_str);
        let (limit, step) = match wave {
            Some("sine") => (1, 1),
            Some("saw") => (64, 1),
            Some("square" | "triangle") => (64, 2),
            _ => {
                return Err(Error::invalid(
                    "expected oscillator wave sine, saw, square or triangle",
                ))
            }
        };
        let semitones = number(row, "semitones", Some(0.), -48., 48.)?;
        let cents = number(row, "cents", Some(0.), -100., 100.)?;
        let ratio = ((semitones + cents / 100.) / 12.).exp2();
        let gain = number(row, "gain", Some(1.), 0., 4.)?;
        if gain == 0. {
            continue;
        }
        total += gain;
        for k in (1..=limit).step_by(step) {
            let n = f64::from(k);
            if n * ratio * hz >= nyquist {
                break;
            }
            let weight = if wave == Some("triangle") {
                let sign = if k % 4 == 1 { 1. } else { -1. };
                sign / (n * n)
            } else {
                1. / n
            };
            parts.push((n * ratio, gain * weight));
        }
    }
    if total == 0. {
        return Err(Error::invalid("expected a positive oscillator gain"));
    }
    if parts.is_empty() {
        return Err(Error::invalid("no active oscillator below Nyquist"));
    }
    for (_, amplitude) in &mut parts {
        *amplitude /= total.max(1.);
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{instrument::render, FrameLength};
    use std::f64::consts::TAU;

    #[test]
    fn offsets_gain_and_silent_lists() -> Result<()> {
        let parse = |rows: &str| {
            partials(
                &format!("oscillators=[{rows}]").parse().unwrap(),
                440.,
                22050.,
            )
        };
        let parts = parse("{wave='sine',semitones=-48,cents=-100,gain=4},{wave='sine',gain=1},{wave='square',gain=0}")?;
        assert_eq!(parts.len(), 2);
        assert!((parts[0].0 - (-49.0_f64 / 12.).exp2()).abs() < 1e-12);
        assert_eq!(parts[0].1, 0.8);
        assert_eq!(parts[1], (1., 0.2));
        assert_eq!(parse("{wave='sine',gain=0.25}")?, [(1., 0.25)]);
        for (rows, reason) in [
            ("", "1..=4"),
            ("{wave='saw',gain=0}", "positive"),
            ("{wave='sine',gain=nan}", "gain"),
        ] {
            assert!(parse(rows).unwrap_err().to_string().contains(reason));
        }
        Ok(())
    }

    #[test]
    fn waveform_spectra_and_foldback() -> Result<()> {
        for (wave, second, third) in [
            ("sine", 0., 0.),
            ("saw", 0.5, 1. / 3.),
            ("square", 0., 1. / 3.),
            ("triangle", 0., -1. / 9.),
        ] {
            for (shift, hz) in [(0, 440.), (48, 7040.)] {
                let bank = format!("[instruments.o]\nmode='subtractive'\nattack=0\ndecay=0\nsustain=1\nrelease=0.001\noscillators=[{{wave='{wave}', semitones={shift}}}]");
                let note = render(&bank, "o", 69, 96, FrameLength::new(8820)?)?;
                // Measure 100 ms of steady state. Undo the known one-pole
                // filter and fixed velocity gain to check signed coefficients.
                let a = (-TAU * 10000. / 44100.).exp();
                let coefficient = |f: f64| {
                    (4410..8820)
                        .map(|i: usize| {
                            let x = note.frames()[i][0] - a * note.frames()[i - 1][0];
                            x * (TAU * f * i as f64 / 44100.).sin()
                        })
                        .sum::<f64>()
                        * 2.
                        / (4410. * 0.65 * (1. - a))
                };
                for (f, expected) in [
                    (hz, 1.),
                    (hz * 2., second),
                    (hz * 3., third),
                    (hz - 10., 0.),
                    (hz + 10., 0.),
                ] {
                    assert!((coefficient(f) - expected).abs() < 1e-10, "{wave} {f}");
                }
                if shift == 48 {
                    for folded in [15940., 8900.] {
                        let leaked = coefficient(folded);
                        eprintln!("{wave} at {hz} Hz: folded {folded} Hz = {leaked:e}");
                        assert!(leaked.abs() < 1e-10);
                    }
                }
            }
        }
        Ok(())
    }
}
