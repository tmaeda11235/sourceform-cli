//! Named built-in settings and standalone plugin inspection.
use super::fx;
use crate::{Error, Result};
use serde_json::{json, Value as Json};
use toml::{value::Table, Value};

fn bank(id: &str) -> Result<Table> {
    let source = match id {
        "fx.drive" => "warm = { drive_db = 3.0 }\ncrunch = { drive_db = 12.0 }",
        "fx.delay" => {
            "slap = { delay_beats = 0.25, repeats = 1, mix = 0.3 }\n\
             dub = { delay_beats = 0.75, repeats = 4, feedback = 0.6 }"
        }
        "fx.eq" => "bright = { low_db = -2.0, high_db = 3.0 }",
        "fx.compressor" => "gentle = { threshold_db = -12.0, ratio = 2.0 }",
        "fx.reverb" => "room = { reverb = 0.15, decay = 0.7 }",
        _ => return Err(Error::invalid(format!("unknown plugin {id}"))),
    };
    toml::from_str(source).map_err(|e| Error::invalid(format!("invalid {id} preset bank: {e}")))
}

// Keep omissions intact: Stage::parse applies the schema defaults and
// validates each resolved field, including explicit overrides.
pub(super) fn resolve(id: &str, stage: &Value) -> Result<Value> {
    let mut values = Table::new();
    if let Some(key) = stage.get("preset") {
        let name = key
            .as_str()
            .ok_or_else(|| Error::invalid("expected preset name"))?;
        values = bank(id)?
            .get(name)
            .and_then(Value::as_table)
            .ok_or_else(|| Error::invalid(format!("unknown {id} preset {name}")))?
            .clone();
    }
    if let Some(params) = stage.get("params") {
        let overrides = params
            .as_table()
            .ok_or_else(|| Error::invalid("expected params table"))?;
        values.extend(overrides.clone());
    }
    Ok(Value::Table(values))
}

fn example(id: &str, preset: &str) -> String {
    format!(
        r#"[project]
bpm = 120
order = ["A"]
[tracks.Keys]
db = -9
[[tracks.Keys.fx]]
plugin = "{id}"
preset = "{preset}"
[patterns.line]
voice = "keys"
step = 1
notes = "C4 E4 G4 C5"
[sections.A]
bars = 1
parts = {{ Keys = ["line"] }}
"#
    )
}

fn test(id: &str, preset: &str) -> Result<Json> {
    let doc = example(id, preset)
        .parse::<Value>()
        .map_err(|e| Error::invalid(e.to_string()))?;
    let chain = &doc["tracks"]["Keys"]["fx"];
    let path = "tracks.Keys.fx";
    let stages = fx::parse_chain(path, chain, 120.)?;
    let tail: usize = stages.iter().map(fx::Stage::tail_frames).sum();
    let mut cases = Vec::new();
    for name in ["silence", "impulse", "phrase"] {
        let mut input = vec![[0.; 2]; 22050];
        if name == "impulse" {
            input[0] = [1., -0.5];
        } else if name == "phrase" {
            for (note, hz) in input.chunks_mut(7350).zip([220., 330., 440.]) {
                for (i, frame) in note.iter_mut().enumerate() {
                    let t = i as f64 / 44100.;
                    let x = 0.5 * (std::f64::consts::TAU * hz * t).sin() * (-12. * t).exp();
                    *frame = [x, x * 0.5];
                }
            }
        }
        let mut a = input.clone();
        let mut b = input;
        fx::process_chain(path, &stages, &mut a)?;
        fx::process_chain(path, &stages, &mut b)?;
        let peak = a.iter().flatten().map(|x| x.abs()).fold(0., f64::max);
        if a != b
            || a.len() != 22050 + tail
            || a.iter().flatten().any(|x| !x.is_finite())
            || (name == "silence") != (peak == 0.)
        {
            return Err(Error::invalid(format!("{id} {preset} failed {name}")));
        }
        cases.push(json!({"name":name, "frames":a.len(), "peak":peak}));
    }
    Ok(json!({"preset":preset, "tail_frames":tail, "cases":cases}))
}

pub fn query(action: &str, id: &str) -> Result<Json> {
    let schema = fx::schema(id)?;
    let presets = bank(id)?;
    match action {
        "info" => Ok(json!({"schema":schema, "presets":presets.keys().collect::<Vec<_>>()})),
        "presets" => Ok(json!(presets)),
        "examples" => Ok(json!(presets
            .keys()
            .map(|name| json!({"preset":name, "toml":example(id, name)}))
            .collect::<Vec<_>>())),
        "test" => {
            let reports = presets
                .keys()
                .map(|name| test(id, name))
                .collect::<Result<Vec<_>>>()?;
            Ok(json!({"id":id, "sample_rate":44100, "ok":true, "results":reports}))
        }
        _ => Err(Error::invalid(format!("unknown plugin command {action}"))),
    }
}
