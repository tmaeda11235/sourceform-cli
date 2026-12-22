//! Shared per-note excitation and resonators.
pub mod modal;
pub(crate) mod patch;
pub mod pluck;

use super::{render_parsed, Error, FrameLength, Result, StereoBuffer, Value};

/// Resolve an instrument exciter in the same bank, before invoking a resonator.
/// The existing renderer owns note bounds, envelope, velocity and release.
pub fn render_source(
    bank: &Value,
    name: &str,
    source: &str,
    midi: u8,
    velocity: u8,
    gate: FrameLength,
) -> Result<StereoBuffer> {
    check_source(bank, name, source)?;
    render_parsed(bank, source, midi, velocity, gate)
        .map_err(|e| Error::invalid(format!("{name}.exciter.source '{source}': {e}")))
}

fn check_source(bank: &Value, name: &str, source: &str) -> Result<()> {
    let invalid = |why: &str| Error::invalid(format!("{name}.exciter.source '{source}': {why}"));
    if source == name {
        return Err(invalid("self reference"));
    }
    let patch = bank
        .get("instruments")
        .and_then(|v| v.get(source))
        .ok_or_else(|| invalid("undefined instrument"))?;
    match patch.get("mode").and_then(Value::as_str) {
        Some("fm" | "additive" | "subtractive") => (),
        Some("physical") => return Err(invalid("physical source is not allowed")),
        _ => return Err(invalid("expected fm, additive or subtractive")),
    }
    Ok(())
}

/// Generate a single dry note and feed it to a fresh resonator (and optional
/// body) supplied by the caller. Preserve the longer tail at intermediate mixes.
/// At either endpoint retain the exact length and samples of the selected path.
pub fn excite_linear(
    name: &str,
    mix: f64,
    generate: impl FnOnce() -> Result<StereoBuffer>,
    resonate: impl FnOnce(&StereoBuffer) -> Result<StereoBuffer>,
) -> Result<StereoBuffer> {
    if !(0.0..=1.0).contains(&mix) {
        return Err(Error::invalid(format!("{name}.mix: expected 0..=1")));
    }
    let dry = generate()?;
    if mix == 0.0 {
        return Ok(dry);
    }
    let wet = resonate(&dry)?;
    let rate = dry.sample_rate();
    if wet.sample_rate() != rate {
        return Err(Error::invalid(format!(
            "{name}: resonator sample rate mismatch"
        )));
    }
    if mix == 1.0 {
        return Ok(wet);
    }
    let mut frames = dry.into_frames();
    frames.resize(frames.len().max(wet.frames().len()), [0.; 2]);
    for (i, frame) in frames.iter_mut().enumerate() {
        let processed = wet.frames().get(i).copied().unwrap_or_default();
        for (sample, other) in frame.iter_mut().zip(processed) {
            *sample = (1. - mix) * *sample + mix * other;
        }
    }
    StereoBuffer::new(rate, frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SampleRate;

    const BANK: &str = "
[instruments.keys]
mode = 'fm'
fm_index_hard = 3.2
release = 0.1
[instruments.bell]
mode = 'additive'
harmonics = [1, 0, 2]
release = 0.2
[instruments.other]
mode = 'physical'
[instruments.waves]
mode = 'subtractive'
oscillators = [{wave='sine'}, {wave='saw'}, {wave='square'}, {wave='triangle'}]
release = 0.01
[instruments.pad]
mode = 'granular'
[instruments.bad]
mode = 'fm'
cutoff = 0
";

    fn delay(input: &StereoBuffer) -> Result<StereoBuffer> {
        let mut frames = vec![[0.; 2]; 25];
        frames.extend_from_slice(input.frames());
        StereoBuffer::new(input.sample_rate(), frames)
    }

    #[test]
    fn delay_preserves_note_and_tail_for_all_sources() -> Result<()> {
        let bank = BANK.parse().unwrap();
        let gate = FrameLength::new(1234)?;
        for source in ["keys", "bell", "waves"] {
            for (midi, velocity) in [(55, 48), (72, 112)] {
                let dry = super::super::render(BANK, source, midi, velocity, gate)?;
                let wet = delay(&dry)?;
                let generate = || render_source(&bank, "plate", source, midi, velocity, gate);
                let note = |mix| excite_linear("plate", mix, generate, delay);
                assert_eq!(note(0.)?.frames(), dry.frames());
                assert_eq!(note(1.)?.frames(), wet.frames());
                for mix in [0.25, 0.5] {
                    let output = note(mix)?;
                    assert_eq!(output.frames().len(), wet.frames().len());
                    for (i, frame) in output.frames().iter().enumerate() {
                        let x = dry.frames().get(i).map_or(0., |v| v[0]);
                        let y = wet.frames()[i][0];
                        assert_eq!(*frame, [(1. - mix) * x + mix * y; 2]);
                    }
                    assert_eq!(note(mix)?.frames(), output.frames());
                }
            }
        }
        Ok(())
    }

    #[test]
    fn rejects_invalid_fields_before_processing() -> Result<()> {
        let bank = BANK.parse().unwrap();
        let gate = FrameLength::new(1)?;
        for (source, reason) in [
            ("unknown", "undefined"),
            ("plate", "self reference"),
            ("other", "physical"),
            ("pad", "fm, additive or subtractive"),
            ("bad", "cutoff"),
        ] {
            let err = excite_linear(
                "plate",
                0.,
                || render_source(&bank, "plate", source, 69, 96, gate),
                |_| panic!(),
            )
            .unwrap_err()
            .to_string();
            assert!(
                err.contains("plate.exciter.source")
                    && err.contains(source)
                    && err.contains(reason),
                "{err}"
            );
        }
        for mix in [-0.001, 1.001, f64::NAN, f64::INFINITY] {
            let err = excite_linear("plate", mix, || panic!(), |_| panic!()).unwrap_err();
            assert!(err.to_string().contains("plate.mix"));
        }
        Ok(())
    }

    #[test]
    fn shorter_stereo_response_and_invalid_rate() -> Result<()> {
        let dry = || StereoBuffer::new(SampleRate::new(44100)?, vec![[1., -1.]; 2]);
        let wet = |hz| StereoBuffer::new(SampleRate::new(hz)?, vec![[0., 0.5]]);
        let output = excite_linear("plate", 0.5, dry, |_| wet(44100))?;
        assert_eq!(output.frames(), &[[0.5, -0.25], [0.5, -0.5]]);
        assert!(excite_linear("plate", 1., dry, |_| wet(48000)).is_err());
        assert_eq!(
            excite_linear("plate", 0., dry, |_| panic!())?.frames(),
            dry()?.frames()
        );
        Ok(())
    }
}
