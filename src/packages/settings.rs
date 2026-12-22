//! Validate static FX metadata and resolve per-instance overrides without running code.
use super::{bad, checked, field, keys, name, Table, Value};
use crate::{audio::frame_at, Result, SampleRate};
use serde_json::{json, Value as Json};

fn numeric(v: &Value, integer: bool) -> Result<f64> {
    v.as_integer()
        .map(|x| x as f64)
        .or_else(|| if integer { None } else { v.as_float() })
        .filter(|n| n.is_finite() && n.abs() <= 9_007_199_254_740_991.)
        .ok_or_else(|| {
            bad(if integer {
                "expected integer"
            } else {
                "expected finite number"
            })
        })
}
fn value(def: &Table, v: &Value) -> Result<f64> {
    let number = |x| numeric(x, field(def, "type")? == "integer");
    let x = number(v)?;
    let min = number(&def["min"])?;
    let max = number(&def["max"])?;
    if !(min..=max).contains(&x) {
        return Err(bad(format!("expected {min}..={max}")));
    }
    Ok(x)
}
fn apply(params: &Table, values: &Table, out: &mut Table) -> Result<()> {
    for (key, v) in values {
        let def = checked(params, key).map_err(|_| bad(format!("unknown parameter {key}")))?;
        value(def, v).map_err(|e| bad(format!("{key}: {e}")))?;
        out.insert(key.clone(), v.clone());
    }
    Ok(())
}
pub(super) fn validate(row: &Table) -> Result<()> {
    if !row.contains_key("parameters") && !row.contains_key("presets") {
        return Ok(());
    }
    let params = checked(row, "parameters")?;
    if !(1..=32).contains(&params.len()) {
        return Err(bad("expected 1..32 parameters"));
    }
    for key in params.keys() {
        let d = checked(params, key)?;
        keys(d, &["type", "unit", "default", "min", "max", "automatable"])?;
        if !name(key)
            || !matches!(field(d, "type")?, "float" | "integer")
            || field(d, "unit")?.chars().any(char::is_control)
            || d.get("automatable").and_then(Value::as_bool).is_none()
            || !["min", "max", "default"].iter().all(|k| d.contains_key(*k))
        {
            return Err(bad(format!("invalid parameter {key}")));
        }
        value(d, &d["default"]).map_err(|e| bad(format!("{key}.default: {e}")))?;
    }
    if row.contains_key("presets") {
        let presets = checked(row, "presets")?;
        for key in presets.keys() {
            if !name(key) {
                return Err(bad("invalid preset name"));
            }
            apply(params, checked(presets, key)?, &mut Table::new())
                .map_err(|e| bad(format!("presets.{key}: {e}")))?;
        }
    }
    Ok(())
}

fn lane(def: &Table, points: &Value, bpm: f64) -> Result<Vec<(u64, f64)>> {
    if def["automatable"].as_bool() != Some(true) {
        return Err(bad("not automatable"));
    }
    let points = points
        .as_array()
        .filter(|p| (1..=512).contains(&p.len()))
        .ok_or_else(|| bad("expected 1..512 points"))?;
    let mut out = vec![];
    for (i, p) in points.iter().enumerate() {
        let pair = p
            .as_array()
            .filter(|p| p.len() == 2)
            .ok_or_else(|| bad(format!("[{i}] expected [beat,value]")))?;
        let beat = numeric(&pair[0], false)?;
        if !(0.0..=bpm * 10.).contains(&beat) {
            return Err(bad(format!("[{i}] beat out of range")));
        }
        let frame = frame_at(SampleRate::new(44100)?, beat * 60. / bpm)?.get();
        if out.last().is_some_and(|&(prev, _)| frame <= prev) {
            return Err(bad(format!("[{i}] expected increasing beats")));
        }
        out.push((
            frame,
            value(def, &pair[1]).map_err(|e| bad(format!("[{i}] {e}")))?,
        ));
    }
    Ok(out)
}

// Score events are stably ordered by onset. Within one onset the
// one-based position distinguishes even two voices playing the same key.
fn pitch_bends(spec: &Value, score: &crate::score::Score, track: &str) -> Result<Json> {
    let bends = spec
        .as_array()
        .ok_or_else(|| bad("expected a list of bends"))?;
    let mut result = json!({});
    for item in bends {
        let item = item
            .as_table()
            .ok_or_else(|| bad("expected start, note, at and semitones"))?;
        keys(item, &["start", "note", "at", "semitones"])?;
        let position = |key: &str| -> Result<u64> {
            let beat = numeric(
                item.get(key).ok_or_else(|| bad(format!("missing {key}")))?,
                false,
            )?;
            Ok(frame_at(SampleRate::new(44100)?, beat * 60. / score.bpm)?.get())
        };
        let start = position("start")?;
        let at = position("at")?;
        let note = item
            .get("note")
            .and_then(Value::as_integer)
            .and_then(|v| usize::try_from(v).ok())
            .and_then(|i| i.checked_sub(1))
            .ok_or_else(|| bad("expected one-based note"))?;
        let (index, event) = score
            .events
            .iter()
            .filter(|e| score.tracks[e.track].name == track)
            .enumerate()
            .filter(|(_, e)| e.start == start)
            .nth(note)
            .ok_or_else(|| bad("no matching note at start"))?;
        let shift = item
            .get("semitones")
            .and_then(Value::as_integer)
            .and_then(|v| i8::try_from(v).ok())
            .filter(|&v| {
                event
                    .midi
                    .checked_add_signed(v)
                    .is_some_and(|pitch| pitch <= 127)
            })
            .ok_or_else(|| bad("expected integer semitones within MIDI range"))?;
        if !(start..start + event.gate).contains(&at) {
            return Err(bad("bend must be inside the note gate"));
        }
        let key = index.to_string();
        if result.get(&key).is_some() {
            return Err(bad("only one bend per note"));
        }
        result[key] = json!([at, shift]);
    }
    Ok(result)
}

fn resolve(
    stage: &Table,
    packages: &Table,
    score: &crate::score::Score,
    track: &str,
) -> Result<Json> {
    keys(
        stage,
        &[
            "plugin",
            "preset",
            "params",
            "automation",
            "bypass",
            "pitch_bend",
        ],
    )?;
    let spec = field(stage, "plugin")?;
    let (id, version) = spec
        .split_once('@')
        .filter(|(id, _)| id.starts_with("fx/"))
        .ok_or_else(|| bad("expected fx/name@version"))?;
    let row = checked(packages, id).map_err(|_| bad(format!("missing locked {spec}")))?;
    if field(row, "version")? != version {
        return Err(bad(format!(
            "{spec} differs from daw.lock; restore the original version"
        )));
    }
    let params = checked(row, "parameters")?;
    let mut values = Table::new();
    for key in params.keys() {
        values.insert(key.clone(), checked(params, key)?["default"].clone());
    }
    if stage.contains_key("preset") {
        let preset = field(stage, "preset")?;
        let preset = checked(row, "presets")
            .and_then(|t| checked(t, preset))
            .map_err(|_| bad(format!("unknown preset {preset}")))?;
        apply(params, preset, &mut values)?;
    }
    if stage.contains_key("params") {
        apply(params, checked(stage, "params")?, &mut values)?;
    }
    let mut lanes = Json::Object(Default::default());
    if stage.contains_key("automation") {
        for (k, p) in checked(stage, "automation")? {
            let def = checked(params, k).map_err(|_| bad(format!("unknown automation.{k}")))?;
            let points =
                lane(def, p, score.bpm).map_err(|e| bad(format!("automation.{k}: {e}")))?;
            lanes[k] = json!({"step":field(def,"type")?=="integer","points":points});
        }
    }
    let bypass = stage
        .get("bypass")
        .map(|v| v.as_bool().ok_or_else(|| bad("bypass: expected boolean")))
        .transpose()?
        .unwrap_or(false);
    let mut settings = json!({"plugin":spec,"sha256":field(row,"payload_sha256")?,"bypass":bypass,"preset":stage.get("preset"),"params":values,"automation":lanes});
    if let Some(input) = row.get("input") {
        settings["input"] = json!(input);
    }
    if let Some(bends) = stage.get("pitch_bend") {
        if settings["input"] != "notes" {
            return Err(bad("pitch_bend requires note input"));
        }
        settings["pitch_bend"] =
            pitch_bends(bends, score, track).map_err(|e| bad(format!("pitch_bend: {e}")))?;
    }
    Ok(settings)
}

pub(crate) fn stages(doc: &Value, score: &crate::score::Score, packages: &Table) -> Result<Json> {
    let mut result = json!({});
    if let Some(tracks) = doc.get("tracks").and_then(Value::as_table) {
        for (track, t) in tracks {
            let Some(chain)=t.get("workers") else{continue};
            let stages = chain
                .as_array()
                .filter(|x| (1..=8).contains(&x.len()))
                .ok_or_else(|| bad(format!("tracks.{track}.workers: expected 1..8 stages")))?;
            let mut chain = vec![];
            for (i, stage) in stages.iter().enumerate() {
                let resolved = stage
                    .as_table()
                    .ok_or_else(|| bad("expected table"))
                    .and_then(|t| resolve(t, packages, score, track))
                    .map_err(|e| bad(format!("tracks.{track}.workers[{i}]: {e}")))?;
                if i != 0 && resolved["input"] == "notes" {
                    return Err(bad(format!(
                        "tracks.{track}.workers[{i}]: note input requires the first stage"
                    )));
                }
                chain.push(resolved);
            }
            result[track] = Json::Array(chain);
        }
    }
    Ok(result)
}
