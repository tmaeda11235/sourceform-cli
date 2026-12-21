//! Transform the common event stream before MIDI and audio diverge.
//! Preserve local pattern coordinates for automation and lyric lookup.
use super::compiler::{array, fields, flag, int, number, text};
use super::{Event, Section, Track};
use crate::{audio::frame_at, Error, Result, SampleRate};
use toml::Value;

enum Transform {
    Transpose(i64),
    Velocity(i64),
    Shift(f64),
}

fn parse(stage: &Value) -> Result<Option<Transform>> {
    fields(stage, &["plugin", "params", "bypass"])?;
    let plugin = text(
        stage
            .get("plugin")
            .ok_or_else(|| Error::invalid("missing plugin"))?,
    )?;
    let params = stage
        .get("params")
        .ok_or_else(|| Error::invalid("missing params"))?;
    let key = match plugin {
        "note.transpose" => "semitones",
        "note.velocity" => "offset",
        "note.shift" => "beats",
        _ => return Err(Error::invalid(format!("unknown note plugin {plugin}"))),
    };
    fields(params, &[key])?;
    let value = params
        .get(key)
        .ok_or_else(|| Error::invalid(format!("missing params.{key}")))?;
    let effect = match plugin {
        "note.transpose" => Transform::Transpose(int(params, key, 0, -127, 127)?),
        "note.velocity" => Transform::Velocity(int(params, key, 0, -126, 126)?),
        _ => {
            let beats = number(value)?;
            if !(-4.0..=4.).contains(&beats) {
                return Err(Error::invalid("expected beats in -4..=4"));
            }
            Transform::Shift(beats)
        }
    };
    Ok((!flag(stage, "bypass")?).then_some(effect))
}

impl Transform {
    fn process(&self, e: &mut Event, section: &Section, bpm: f64) -> Result<()> {
        match *self {
            Self::Transpose(n) => {
                if !e.instrument && matches!(e.voice.as_str(), "kick" | "hat") {
                    return Err(Error::invalid("cannot transpose drum keys"));
                }
                let pitch = i64::from(e.midi) + n;
                if !(0..=127).contains(&pitch) {
                    return Err(Error::invalid("transposed pitch outside MIDI 0..=127"));
                }
                e.midi = pitch as u8;
            }
            Self::Velocity(n) => e.velocity = (i64::from(e.velocity) + n).clamp(1, 127) as u8,
            Self::Shift(beats) => {
                let start = e.start_beat + beats;
                let end = start + e.duration_beats;
                if start < section.start_beat as f64 - 1e-9 || end > section.end_beat as f64 + 1e-9
                {
                    return Err(Error::invalid("shift crosses section boundary"));
                }
                let start = start.max(section.start_beat as f64);
                let end = end.min(section.end_beat as f64);
                let rate = SampleRate::new(44100)?;
                e.start_beat = start;
                e.start = frame_at(rate, start * 60. / bpm)?.get();
                e.gate = frame_at(rate, end * 60. / bpm)?.get() - e.start;
            }
        }
        Ok(())
    }
}

pub(super) fn apply(
    doc: &Value,
    tracks: &[Track],
    sections: &[Section],
    events: &mut [Event],
    bpm: f64,
) -> Result<()> {
    let mut chains = Vec::with_capacity(tracks.len());
    for track in tracks {
        let mut stages = Vec::new();
        if let Some(v) = doc["tracks"][track.name.as_str()].get("note_fx") {
            let path = format!("tracks.{}.note_fx", track.name);
            let chain = array(v).map_err(|e| Error::invalid(format!("{path}: {e}")))?;
            if chain.len() > 16 {
                return Err(Error::invalid(format!("{path}: maximum 16 stages")));
            }
            for (i, stage) in chain.iter().enumerate() {
                let path = format!("{path}[{i}]");
                if let Some(effect) =
                    parse(stage).map_err(|e| Error::invalid(format!("{path}: {e}")))?
                {
                    stages.push((path, effect));
                }
            }
        }
        chains.push(stages);
    }
    for event in events {
        for (path, effect) in &chains[event.track] {
            effect
                .process(event, &sections[event.section], bpm)
                .map_err(|e| Error::invalid(format!("{path} (pattern {}): {e}", event.pattern)))?;
        }
    }
    Ok(())
}
