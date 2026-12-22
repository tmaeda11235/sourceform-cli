//! Resolve note-dependent physical settings without rendering during score check.
use super::{
    check_source, excite_linear,
    modal::{self, Mode},
    pluck::{Pluck, GATE},
};
use crate::{
    audio::StereoBuffer,
    instrument::{fields, number, validate_at},
    Error, FrameLength, Result,
};
use toml::Value;

pub(crate) fn source<'a>(bank: &'a Value, name: &str) -> Option<&'a str> {
    let patch = bank.get("instruments")?.get(name)?;
    if patch.get("mode")?.as_str()? != "physical" {
        return None;
    }
    patch.get("exciter")?.get("source")?.as_str()
}

enum Resonator {
    String(Pluck),
    Plate { plate: Vec<Mode>, body: Vec<Mode> },
}

pub(crate) struct Patch<'a> {
    source: &'a str,
    mix: f64,
    strike_cutoff: Option<f64>,
    resonator: Resonator,
}

fn modes(table: &Value, key: &str, scale: f64) -> Result<Vec<Mode>> {
    let rows = table
        .get("modes")
        .and_then(Value::as_array)
        .filter(|v| (1..=modal::MAX_MODES).contains(&v.len()))
        .ok_or_else(|| Error::invalid(format!("expected 1..=16 {key} modes")))?;
    rows.iter()
        .map(|v| {
            fields(v, &[key, "gain", "t60"])?;
            Ok(Mode {
                hz: number(v, key, None, 0.01, 44100.)? * scale,
                gain: number(v, "gain", None, 0., 1.)?,
                t60: number(v, "t60", None, 0.01, 5.)?,
            })
        })
        .collect()
}

// Validate the upper layer even when all notes are soft.
fn touch(patch: &Value, velocity: u8, key: &str, min: f64, max: f64) -> Result<Option<f64>> {
    let Some(t)=patch.get("touch") else {return Ok(None)};
    fields(t, &["from_velocity", key]).map_err(|e| Error::invalid(format!("touch: {e}")))?;
    let from = t
        .get("from_velocity")
        .and_then(Value::as_integer)
        .filter(|v| (2..=127).contains(v))
        .ok_or_else(|| Error::invalid("expected touch.from_velocity integer in 2..=127"))?;
    let value =
        number(t, key, None, min, max).map_err(|e| Error::invalid(format!("touch.{key}: {e}")))?;
    Ok((i64::from(velocity) >= from).then_some(value))
}

pub(crate) fn touch_cutoff(patch: &Value, velocity: u8) -> Result<Option<f64>> {
    if patch
        .get("resonator")
        .and_then(|v| v.get("type"))
        .and_then(Value::as_str)
        == Some("modal")
    {
        touch(patch, velocity, "cutoff", 20., 20000.)
    } else {
        Ok(None)
    }
}

impl<'a> Patch<'a> {
    pub(crate) fn parse(bank: &'a Value, name: &str, midi: u8, velocity: u8) -> Result<Self> {
        Self::resolve(bank, name, midi, velocity)
            .map_err(|e| Error::invalid(format!("instrument {name} (MIDI {midi}): {e}")))
    }
    fn resolve(bank: &'a Value, name: &str, midi: u8, velocity: u8) -> Result<Self> {
        let source = source(bank, name).ok_or_else(|| Error::invalid("expected exciter.source"))?;
        let patch = &bank["instruments"][name];
        fields(
            patch,
            &["mode", "exciter", "resonator", "mix", "body", "touch"],
        )?;
        let exciter = &patch["exciter"];
        fields(exciter, &["type", "source"])?;
        if exciter.get("type").and_then(Value::as_str) != Some("instrument") {
            return Err(Error::invalid("expected exciter.type = instrument"));
        }
        check_source(bank, name, source)?;
        let src = &bank["instruments"][source];
        number(src, "release", None, 0.001, 0.01)
            .and_then(|_| validate_at(bank, source, midi))
            .map_err(|e| Error::invalid(format!("exciter.source '{source}': {e}")))?;
        let mix = number(patch, "mix", None, 0., 1.)?;
        let res = patch
            .get("resonator")
            .ok_or_else(|| Error::invalid("missing resonator"))?;
        let mut strike_cutoff = None;
        let resonator = match res.get("type").and_then(Value::as_str) {
            Some("pluck") => {
                if patch.get("body").is_some() {
                    return Err(Error::invalid("body requires a modal plate"));
                }
                fields(
                    res,
                    &["type", "position", "feedback", "tail_seconds", "coupling"],
                )?;
                let position = number(res, "position", None, 0.1, 0.5)?;
                let strong = touch(patch, velocity, "position", 0.1, 0.5)?;
                Resonator::String(
                    Pluck::new(
                        midi,
                        strong.unwrap_or(position),
                        number(res, "feedback", None, 0.9, 0.999)?,
                        number(res, "tail_seconds", None, 0.1, 5.)?,
                    )?
                    .with_coupling(number(
                        res,
                        "coupling",
                        Some(0.),
                        0.,
                        0.5,
                    )?)?,
                )
            }
            Some("modal") => {
                if !(40..=88).contains(&midi) {
                    return Err(Error::invalid("expected MIDI 40..=88 (E2..E6)"));
                }
                fields(res, &["type", "modes"])?;
                strike_cutoff = touch_cutoff(patch, velocity)?;
                let hz = 440. * ((f64::from(midi) - 69.) / 12.).exp2();
                let plate = modes(res, "ratio", hz)?;
                if !plate.iter().any(|m| m.hz < 22050. && m.gain > 0.) {
                    return Err(Error::invalid("expected audible plate mode below Nyquist"));
                }
                let body = if let Some(b) = patch.get("body") {
                    fields(b, &["modes"])?;
                    modes(b, "hz", 1.)?
                } else {
                    vec![]
                };
                Resonator::Plate { plate, body }
            }
            _ => return Err(Error::invalid("expected resonator.type pluck or modal")),
        };
        Ok(Self {
            source,
            mix,
            resonator,
            strike_cutoff,
        })
    }
    pub(crate) fn render(
        &self,
        bank: &Value,
        name: &str,
        midi: u8,
        velocity: u8,
        gate: FrameLength,
    ) -> Result<StereoBuffer> {
        // Each strike has a maximum gate of 10 ms, including the dry path.
        let strike = FrameLength::new(gate.get().min(GATE as u64))?;
        let out = excite_linear(
            name,
            self.mix,
            // The source is validated by resolve. Apply the cutoff only to
            // this note without changing other users of the same source.
            || {
                crate::instrument::prepare(
                    bank,
                    self.source,
                    midi,
                    velocity,
                    strike,
                    false,
                    self.strike_cutoff,
                )?
                .ok_or_else(|| Error::invalid("missing excitation"))
            },
            |input| match &self.resonator {
                Resonator::String(string) => string.resonate(input),
                Resonator::Plate { plate, body } => modal::excite(input, plate, body),
            },
        )?;
        let peak = out.peak();
        if peak == 0. {
            return Err(Error::invalid(format!(
                "{name} MIDI {midi}: silent physical note"
            )));
        }
        if peak >= 1. {
            return Err(Error::invalid(format!(
                "{name} MIDI {midi}: physical note peak {peak} exceeds headroom"
            )));
        }
        Ok(out)
    }
}
