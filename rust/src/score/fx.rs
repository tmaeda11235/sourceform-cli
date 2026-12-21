//! Ordered, deterministic, zero-latency track effects. Only the active stages
//! cross the f32 stereo API boundary; bypass preserves the engine's f64 PCM.
use super::compiler::{array, fields, flag, number};
use crate::{audio::frame_at, Error, Result, SampleRate};
use serde_json::{json, Value as Json};
use toml::Value;

mod automation;
mod legacy;
use legacy::{compress, equalize};

const IDS: [&str; 5] = [
    "fx.drive",
    "fx.delay",
    "fx.eq",
    "fx.compressor",
    "fx.reverb",
];

fn param(unit: &str, min: f64, max: f64, default: f64) -> Json {
    json!({"type":"number","unit":unit,"min":min,"max":max,
        "default":default,"automatable":false})
}

pub fn schema(id: &str) -> Result<Json> {
    let (description, mut params) = match id {
        "fx.eq" => (
            "Linear-phase three-band EQ",
            json!({
                "low_db":param("dB",-18.,18.,0.),
                "mid_db":param("dB",-18.,18.,0.),
                "high_db":param("dB",-18.,18.,0.)
            }),
        ),
        "fx.compressor" => (
            "Stereo linked peak compressor",
            json!({
                "threshold_db":param("dBFS",-60.,0.,-18.),
                "ratio":param("ratio",1.,20.,1.)
            }),
        ),
        "fx.reverb" => (
            "Parallel feedback combs",
            json!({
                "reverb":param("ratio",0.,1.,0.2),
                "decay":param("seconds",0.1,6.,1.5)
            }),
        ),
        "fx.drive" => (
            "Tanh saturation with input gain",
            json!({
                "drive_db":param("dB",0.,36.,6.)
            }),
        ),
        "fx.delay" => (
            "Add finite beat-synced echoes",
            json!({
                "delay_beats":param("beats",0.01,8.,0.5),
                "repeats":{"type":"integer","unit":"count","min":1,"max":16,
                           "default":3,"automatable":false},
                "feedback":param("ratio",0.,1.,0.35),
                "mix":param("ratio",0.,1.,0.2)
            }),
        ),
        _ => return Err(Error::invalid(format!("unknown plugin {id}"))),
    };
    if let Some(key) = match id {
        "fx.drive" => Some("drive_db"),
        "fx.delay" => Some("mix"),
        _ => None,
    } {
        params[key]["automatable"] = json!(true);
    }
    Ok(
        json!({"id":id,"kind":"audio_fx","version":"1.0.0","api_version":1,
        "description":description,"latency_frames":0,"params":params}),
    )
}

pub fn list() -> Json {
    Json::Array(IDS.iter().map(|id| schema(id).unwrap()).collect())
}

#[derive(Clone, Debug)]
pub struct Stage {
    bypass: bool,
    effect: Effect,
    lane: Option<automation::Lane>,
}

#[derive(Clone, Debug)]
enum Effect {
    Eq([f64; 3]),
    Compressor(f64, f64),
    Reverb(f64, f64),
    Drive(f32),
    Delay {
        interval: usize,
        repeats: usize,
        mix: f32,
        feedback: f32,
    },
}

impl Stage {
    fn parse(v: &Value, bpm: f64) -> Result<Self> {
        fields(v, &["plugin", "params", "bypass", "preset", "automation"])?;
        let id = v
            .get("plugin")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::invalid("expected plugin ID"))?;
        let spec = schema(id)?;
        let params = &spec["params"];
        let input = super::presets::resolve(id, v)?;
        for key in input
            .as_table()
            .ok_or_else(|| Error::invalid("expected params table"))?
            .keys()
        {
            if params.get(key).is_none() {
                return Err(Error::invalid(format!("unknown {id} params.{key}")));
            }
        }
        let read = |key: &str| -> Result<f64> {
            let p = &params[key];
            let min = p["min"].as_f64().unwrap();
            let max = p["max"].as_f64().unwrap();
            let value = match input.get(key) {
                None => p["default"].as_f64(),
                Some(x) if p["type"] == "integer" => x.as_integer().map(|n| n as f64),
                Some(x) => number(x).ok(),
            };
            value.filter(|n| (min..=max).contains(n)).ok_or_else(|| {
                Error::invalid(format!(
                    "params.{key}: expected {} in {min}..={max}",
                    p["type"]
                ))
            })
        };
        let effect = match id {
            "fx.eq" => Effect::Eq([read("low_db")?, read("mid_db")?, read("high_db")?]),
            "fx.compressor" => Effect::Compressor(read("threshold_db")?, read("ratio")?),
            "fx.reverb" => Effect::Reverb(read("reverb")?, read("decay")?),
            "fx.drive" => Effect::Drive(10_f32.powf(read("drive_db")? as f32 / 20.)),
            "fx.delay" => Effect::Delay {
                interval: frame_at(SampleRate::new(44100)?, read("delay_beats")? * 60. / bpm)?.get()
                    as usize,
                repeats: read("repeats")? as usize,
                feedback: read("feedback")? as f32,
                mix: read("mix")? as f32,
            },
            _ => unreachable!(),
        };
        Ok(Self {
            bypass: flag(v, "bypass")?,
            lane: automation::Lane::parse(v, params, bpm)?,
            effect,
        })
    }

    pub fn tail_frames(&self) -> usize {
        match self.effect {
            Effect::Delay {
                interval, repeats, ..
            } if !self.bypass => interval * repeats,
            Effect::Reverb(wet, decay) if !self.bypass && wet > 0. => {
                (decay * 44100.).round() as usize
            }
            _ => 0,
        }
    }

    fn apply(&self, frames: &mut Vec<[f64; 2]>) {
        match self.effect {
            Effect::Eq(bands) => equalize(frames, bands),
            Effect::Compressor(threshold, ratio) => compress(frames, threshold, ratio),
            Effect::Reverb(wet, decay) => {
                if wet > 0. {
                    frames.resize(frames.len() + self.tail_frames(), [0.; 2]);
                    for channel in 0..2 {
                        reverb_channel(frames, channel, wet, decay);
                    }
                    for x in frames.iter_mut().flatten() {
                        *x = f64::from(*x as f32);
                    }
                }
            }
            Effect::Drive(gain) => {
                for (i, frame) in frames.iter_mut().enumerate() {
                    let gain = self
                        .lane
                        .as_ref()
                        .map_or(gain, |lane| 10_f32.powf(lane.at(i) / 20.));
                    for x in frame {
                        *x = f64::from((*x as f32 * gain).tanh());
                    }
                }
            }
            Effect::Delay {
                interval,
                repeats,
                feedback,
                mix,
            } => {
                let dry_len = frames.len();
                frames.resize(dry_len + self.tail_frames(), [0.; 2]);
                // Walk backwards, so no echo is ever itself a source.
                for i in (0..dry_len).rev() {
                    let dry = frames[i].map(|x| x as f32);
                    frames[i] = dry.map(f64::from);
                    let mut constant_gain = mix;
                    let mut attenuation = 1.;
                    for k in 1..=repeats {
                        let arrival = i + k * interval;
                        let gain = self
                            .lane
                            .as_ref()
                            .map_or(constant_gain, |lane| lane.at(arrival) * attenuation);
                        let dst = &mut frames[arrival];
                        for (x, sample) in dst.iter_mut().zip(dry) {
                            *x = f64::from(*x as f32 + sample * gain);
                        }
                        constant_gain *= feedback;
                        attenuation *= feedback;
                    }
                }
            }
        }
    }
}

pub(super) fn parse(name: &str, v: &Value, bpm: f64) -> Result<(Vec<Stage>, f64, f64)> {
    let Some(chain) = v.get("fx") else {
        return legacy::expand(v, bpm).map_err(|e| Error::invalid(format!("tracks.{name}: {e}")));
    };
    let path = format!("tracks.{name}.fx");
    for legacy in ["effects", "delay"] {
        if v.get(legacy).is_some() {
            return Err(Error::invalid(format!(
                "{path} cannot be combined with {legacy}"
            )));
        }
    }
    Ok((parse_chain(&path, chain, bpm)?, 0., 1.5))
}

pub(super) fn parse_chain(path: &str, chain: &Value, bpm: f64) -> Result<Vec<Stage>> {
    let chain = array(chain).map_err(|_| Error::invalid(format!("{path}: expected array")))?;
    if chain.len() > 16 {
        return Err(Error::invalid(format!("{path}: maximum 16 stages")));
    }
    chain
        .iter()
        .enumerate()
        .map(|(i, stage)| {
            Stage::parse(stage, bpm).map_err(|e| Error::invalid(format!("{path}[{i}]: {e}")))
        })
        .collect()
}

pub(super) fn process(track: &super::Track, frames: &mut Vec<[f64; 2]>) -> Result<()> {
    if track.fx.is_empty() {
        return Ok(());
    }
    process_chain(&format!("tracks.{}.fx", track.name), &track.fx, frames)
}

pub(super) fn process_chain(
    path: &str,
    stages: &[Stage],
    frames: &mut Vec<[f64; 2]>,
) -> Result<()> {
    for (i, stage) in stages.iter().enumerate() {
        if stage.bypass {
            continue;
        }
        let expected = frames.len() + stage.tail_frames();
        if expected > 600 * 44100 {
            return Err(Error::invalid("FX exceeds 600 seconds"));
        }
        stage.apply(frames);
        if frames.len() != expected || frames.iter().flatten().any(|x| !x.is_finite()) {
            return Err(Error::invalid(format!("{path}[{i}] invalid output")));
        }
    }
    Ok(())
}

pub(super) fn reverb_channel(frames: &mut [[f64; 2]], channel: usize, reverb: f64, decay: f64) {
    const RATE: f64 = 44100.;
    let mut wet = vec![0.; frames.len()];
    for delay in [1117, 1277, 1423, 1559] {
        let delay = delay + channel * 23;
        let feedback = 0.001_f64.powf(delay as f64 / (RATE * decay));
        let mut line = vec![0.; delay];
        for (n, frame) in frames.iter().enumerate() {
            let tap = &mut line[n % delay];
            wet[n] += *tap;
            *tap = frame[channel] + feedback * *tap;
        }
    }
    for (frame, w) in frames.iter_mut().zip(wet) {
        frame[channel] += w * reverb * 0.25;
    }
}
