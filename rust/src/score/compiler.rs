//! Compile the merged score without reading files or rendering audio.
mod reuse;
use super::{Clip, ClipSource, Event, Recording, Score, Section, Track};
use crate::{audio::frame_at, Error, Result, SampleRate};
use std::collections::BTreeMap;
use toml::{value::Table, Value};

fn table(v: &Value) -> Result<&Table> {
    v.as_table()
        .ok_or_else(|| Error::invalid("expected a table"))
}
pub(super) fn fields(v: &Value, allowed: &[&str]) -> Result<()> {
    for k in table(v)?.keys() {
        if !allowed.contains(&k.as_str()) {
            return Err(Error::invalid(format!("unsupported score field {k}")));
        }
    }
    Ok(())
}
fn get<'a>(v: &'a Value, k: &str) -> Result<&'a Value> {
    v.get(k)
        .ok_or_else(|| Error::invalid(format!("missing {k}")))
}
pub(super) fn text(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| Error::invalid("expected non-empty string"))
}
pub(super) fn array(v: &Value) -> Result<&[Value]> {
    v.as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| Error::invalid("expected array"))
}
pub(super) fn number(v: &Value) -> Result<f64> {
    v.as_float()
        .or_else(|| v.as_integer().map(|n| n as f64))
        .filter(|n| n.is_finite())
        .ok_or_else(|| Error::invalid("expected finite number"))
}
pub(super) fn num(v: &Value, k: &str, default: f64, lo: f64, hi: f64) -> Result<f64> {
    let x = v.get(k).map(number).transpose()?.unwrap_or(default);
    if !(lo..=hi).contains(&x) {
        return Err(Error::invalid(format!("expected {k} in {lo}..={hi}")));
    }
    Ok(x)
}
pub(super) fn int(v: &Value, k: &str, default: i64, lo: i64, hi: i64) -> Result<i64> {
    let x = match v.get(k) {
        None => Some(default),
        Some(x) => x.as_integer(),
    };
    x.filter(|n| (lo..=hi).contains(n))
        .ok_or_else(|| Error::invalid(format!("expected integer {k} in {lo}..={hi}")))
}

pub(super) fn flag(v: &Value, key: &str) -> Result<bool> {
    v.get(key)
        .map_or(Some(false), Value::as_bool)
        .ok_or_else(|| Error::invalid(format!("expected boolean {key}")))
}

fn track(name: &str, v: &Value, bpm: f64) -> Result<Track> {
    let (fx, reverb, decay) = super::fx::parse(name, v, bpm)?;
    fields(
        v,
        &[
            "db", "pan", "effects", "delay", "mute", "solo", "fx", "note_fx", "workers",
        ],
    )?;
    Ok(Track {
        workers: Default::default(),
        fx,
        mute: flag(v, "mute")?,
        solo: flag(v, "solo")?,
        name: name.into(),
        db: num(v, "db", -6., -96., 12.)?,
        pan: num(v, "pan", 0., -1., 1.)?,
        reverb,
        decay,
    })
}

type Automation = BTreeMap<String, Vec<[f64; 2]>>;
fn automation(v: &Value) -> Result<Automation> {
    fields(v, &["level", "morph"])?;
    let mut lanes = Automation::new();
    for (name, points) in table(v)? {
        let points = array(points)?;
        if !(1..=512).contains(&points.len()) {
            return Err(Error::invalid("expected 1..512 points"));
        }
        let mut prev = -1.;
        let mut lane = Vec::new();
        for point in points {
            let [beat,level]=array(point)? else {return Err(Error::invalid("expected [beat, level]"))};
            let (beat, level) = (number(beat)?, number(level)?);
            let max = if name == "morph" { 1. } else { 2. };
            if beat < 0. || beat <= prev || !(0.0..=max).contains(&level) {
                return Err(Error::invalid(format!(
                    "expected increasing beats and {name} in 0..{max}"
                )));
            }
            lane.push([beat, level]);
            prev = beat;
        }
        lanes.insert(name.clone(), lane);
    }
    Ok(lanes)
}

struct Note {
    chord_size: usize,
    cell: usize,
    length: usize,
    midi: u8,
    velocity: u8,
}
struct Pattern<'a> {
    name: &'a str,
    voice: &'a str,
    target: Option<&'a str>,
    instrument: bool,
    drum: bool,
    step: f64,
    beats: f64,
    gain: f64,
    notes: Vec<Note>,
    automation: Automation,
}

fn pitch(note: &str) -> Option<u8> {
    let (key, alter, oct) = match note.as_bytes() {
        [key, oct] => (*key, 0i16, *oct),
        [key, b'#', oct] => (*key, 1, *oct),
        [key, b'b', oct] => (*key, -1, *oct),
        _ => return None,
    };
    if !(b'0'..=b'8').contains(&oct) || !(b'A'..=b'G').contains(&key) {
        return None;
    }
    let offset = "C D EF G A B".find(key as char)? as i16;
    Some((12 * i16::from(oct - b'0' + 1) + offset + alter) as u8)
}

fn pattern<'a>(name: &'a str, p: &'a Value, doc: &Value) -> Result<Pattern<'a>> {
    fields(
        p,
        &[
            "instrument",
            "voice",
            "notes",
            "step",
            "gain",
            "velocity",
            "automation",
            "target",
            "morph",
        ],
    )?;
    let (voice, instrument, drum) = match (p.get("instrument"), p.get("voice")) {
        (Some(v), None) => {
            let id = text(v)?;
            get(get(doc, "instruments")?, id)?;
            (id, true, None)
        }
        (None, Some(v)) => {
            let id = text(v)?;
            let drum = match id {
                "keys" | "bass" => None,
                "kick" => Some(36),
                "hat" => Some(42),
                _ => return Err(Error::invalid(format!("unsupported voice {id}"))),
            };
            (id, false, drum)
        }
        _ => return Err(Error::invalid("choose one of instrument or voice")),
    };
    let mut lanes = p
        .get("automation")
        .map(automation)
        .transpose()?
        .unwrap_or_default();
    if !instrument && !lanes.is_empty() {
        return Err(Error::invalid("automation requires an instrument"));
    }
    let target = p.get("target").map(text).transpose()?;
    if let Some(name) = target {
        if !instrument {
            return Err(Error::invalid("target requires instrument"));
        }
        get(get(doc, "instruments")?, name)?;
        let mix = num(p, "morph", 0., 0., 1.)?;
        lanes
            .entry("morph".into())
            .or_insert_with(|| vec![[0., mix]]);
    } else if p.get("morph").is_some() || lanes.contains_key("morph") {
        return Err(Error::invalid("morph requires target"));
    }
    let step = num(p, "step", 0.25, 0.03125, 16.)?;
    let default = int(p, "velocity", 96, 1, 127)? as u8;
    let notes = text(get(p, "notes")?)?;
    if notes.len() > 4096 {
        return Err(Error::invalid("notes too long"));
    }
    let cells: Vec<_> = notes.split_whitespace().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < cells.len() {
        let cell = cells[i];
        if cell == "." {
            i += 1;
            continue;
        }
        if cell == "-" {
            return Err(Error::invalid("tie must follow a note"));
        }
        let mut length = 1;
        while cells.get(i + length) == Some(&"-") {
            length += 1;
        }
        for (j, token) in cell.split('+').enumerate() {
            let bad = || Error::invalid(format!("invalid note at cell {i}: {cell}"));
            if j >= 8 {
                return Err(bad());
            }
            let (note, velocity) = match token.split_once('@') {
                Some((note, s)) if s.len() <= 3 && s.bytes().all(|c| c.is_ascii_digit()) => (
                    note,
                    s.parse::<u8>()
                        .ok()
                        .filter(|n| (1..=127).contains(n))
                        .ok_or_else(bad)?,
                ),
                Some(_) => return Err(bad()),
                None => (token, default),
            };
            let midi = match drum {
                Some(n) if note == "x" && j == 0 => n,
                Some(_) => return Err(bad()),
                None => pitch(note).ok_or_else(bad)?,
            };
            out.push(Note {
                chord_size: cell.split('+').count(),
                cell: i,
                length,
                midi,
                velocity,
            });
        }
        i += length;
    }
    Ok(Pattern {
        name,
        voice,
        target,
        instrument,
        drum: drum.is_some(),
        step,
        beats: cells.len() as f64 * step,
        gain: num(p, "gain", 1., 0., 2.)?,
        notes: out,
        automation: lanes,
    })
}
struct Placement<'a> {
    source_index: usize,
    part: bool,
    track: usize,
    pattern: &'a Pattern<'a>,
    offset: f64,
    repeat: usize,
    transpose: i16,
    gain: f64,
}

fn section<'a>(
    v: &Value,
    tracks: &[Track],
    patterns: &'a BTreeMap<&str, Pattern<'a>>,
    meter: f64,
) -> Result<(f64, Vec<Placement<'a>>)> {
    fields(v, &["bars", "parts", "clips", "audio"])?;
    let beats = int(v, "bars", 0, 1, 3000)? as f64 * meter;
    let find_track = |name: &str| {
        tracks
            .iter()
            .position(|t| t.name == name)
            .ok_or_else(|| Error::invalid(format!("unknown track {name}")))
    };
    let find_pattern = |name: &str| {
        patterns
            .get(name)
            .ok_or_else(|| Error::invalid(format!("unknown pattern {name}")))
    };
    let mut placements = vec![];
    if let Some(parts) = v.get("parts") {
        for (name, list) in table(parts)? {
            let track = find_track(name)?;
            for (source_index, id) in array(list)?.iter().enumerate() {
                let pattern = find_pattern(text(id)?)?;
                let n = (beats / pattern.beats).round();
                if !(1.0..=256.).contains(&n) || (n * pattern.beats - beats).abs() > beats * 1e-9 {
                    return Err(Error::invalid(format!(
                        "{} must fill {beats} beats in 1..256 repeats",
                        pattern.name
                    )));
                }
                placements.push(Placement {
                    source_index,
                    part: true,
                    track,
                    pattern,
                    offset: 0.,
                    repeat: n as usize,
                    transpose: 0,
                    gain: pattern.gain,
                });
            }
        }
    }
    if let Some(clips) = v.get("clips") {
        for (source_index, c) in array(clips)?.iter().enumerate() {
            fields(
                c,
                &[
                    "track",
                    "pattern",
                    "bar",
                    "beat",
                    "repeat",
                    "gain",
                    "transpose",
                ],
            )?;
            let track = find_track(text(get(c, "track")?)?)?;
            let pattern = find_pattern(text(get(c, "pattern")?)?)?;
            let beat = num(c, "beat", 0., 0., meter)?;
            let offset = (int(c, "bar", 1, 1, 3000)? - 1) as f64 * meter + beat;
            let repeat = int(c, "repeat", 1, 1, 256)? as usize;
            let transpose = int(c, "transpose", 0, -127, 127)? as i16;
            let gain = num(c, "gain", 1., 0., 2.)? * pattern.gain;
            if beat >= meter || offset + pattern.beats * repeat as f64 > beats + 1e-9 || gain > 2. {
                return Err(Error::invalid("clip exceeds section, beat or gain limits"));
            }
            if transpose != 0
                && (pattern.drum
                    || pattern
                        .notes
                        .iter()
                        .any(|n| !(12..=119).contains(&(i16::from(n.midi) + transpose))))
            {
                return Err(Error::invalid(
                    "transpose requires pitched notes within C0..B8",
                ));
            }
            placements.push(Placement {
                source_index,
                part: false,
                track,
                pattern,
                offset,
                repeat,
                transpose,
                gain,
            });
        }
    }
    Ok((beats, placements))
}

// Follow the single inheritance chain without recursive stack growth.
// Parts override per track. Clips and recordings replace the complete inherited list.
#[derive(Default)]
struct Origins {
    parts: BTreeMap<String, String>,
    clips: String,
    audio: String,
}

fn inherit(name: &str, sections: &Table) -> Result<(Value, Vec<String>, Origins)> {
    let mut chain = vec![name.to_owned()];
    let mut seen = std::collections::BTreeSet::new();
    let mut current = name;
    loop {
        if !seen.insert(current) {
            return Err(Error::invalid(format!("section cycle at {current}")));
        }
        let raw = sections
            .get(current)
            .ok_or_else(|| Error::invalid(format!("unknown parent {current}")))?;
        let Some(parent) = raw.get("extends") else {break};
        current = text(parent)?;
        chain.push(current.to_owned());
    }
    let mut merged = Table::new();
    let mut parts = Table::new();
    let mut origins = Origins::default();
    for id in chain.iter().rev() {
        for (key, value) in table(&sections[id.as_str()])? {
            match key.as_str() {
                "extends" => (),
                "parts" => {
                    for (track, ids) in table(value)? {
                        origins.parts.insert(track.clone(), id.clone());
                        parts.insert(track.clone(), ids.clone());
                    }
                }
                _ => {
                    if key == "clips" {
                        origins.clips = id.clone();
                    }
                    if key == "audio" {
                        origins.audio = id.clone();
                    }
                    merged.insert(key.clone(), value.clone());
                }
            }
        }
    }
    merged.insert("parts".into(), Value::Table(parts));
    Ok((
        Value::Table(merged),
        chain.into_iter().skip(1).collect(),
        origins,
    ))
}

fn recording(c: &Value, tracks: &[Track], bpm: f64) -> Result<Recording> {
    fields(
        c,
        &[
            "track",
            "source",
            "start_beat",
            "offset_seconds",
            "duration_seconds",
            "gain",
            "repeat",
        ],
    )?;
    let source = text(get(c, "source")?)?;
    if !(1..=80).contains(&source.chars().count())
        || !source
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
    {
        return Err(Error::invalid("invalid recording name"));
    }
    let name = text(get(c, "track")?)?;
    let track = tracks
        .iter()
        .position(|t| t.name == name)
        .ok_or_else(|| Error::invalid(format!("unknown track {name}")))?;
    let rate = SampleRate::new(44100)?;
    let frames = |s: f64| frame_at(rate, s).map(|f| f.get());
    let length = if c.get("duration_seconds").is_some() {
        Some(frames(num(c, "duration_seconds", 0., 0., 600.)?)?)
    } else {
        None
    };
    let start_beat = num(c, "start_beat", 0., 0., 4096.)?;
    Ok(Recording {
        start_beat,
        section: 0,
        track,
        source: source.to_owned(),
        start: frames(start_beat * 60. / bpm)?,
        offset: frames(num(c, "offset_seconds", 0., 0., 86400.)?)?,
        length,
        repeat: int(c, "repeat", 1, 1, 256)? as usize,
        gain: num(c, "gain", 1., 0., 2.)?,
    })
}

pub fn compile(doc: &Value) -> Result<Score> {
    compile_with(doc, &Default::default())
}

pub(super) fn compile_with(doc: &Value, defs: &super::Definitions) -> Result<Score> {
    compile_inner(doc, defs, None)
}

/// Accept only the previous static compilation of `before`, before any vocal edits.
pub(super) fn compile_incremental(doc: &Value, before: &Value, old: Score) -> Result<Score> {
    compile_inner(doc, &Default::default(), reuse::plan(doc, before, old))
}

fn compile_inner(
    doc: &Value,
    defs: &super::Definitions,
    mut previous: Option<Vec<reuse::Slot>>,
) -> Result<Score> {
    fields(
        doc,
        &[
            "project",
            "tracks",
            "patterns",
            "sections",
            "instruments",
            "quality",
            "master",
        ],
    )?;
    let project = get(doc, "project")?;
    fields(project, &["bpm", "beats_per_bar", "order"])?;
    let bpm = num(project, "bpm", 0., 30., 300.)?;
    let meter = int(project, "beats_per_bar", 4, 1, 32)? as f64;
    let order = array(get(project, "order")?)?;
    if order.is_empty() {
        return Err(Error::invalid("empty project.order"));
    }
    let mut tracks = vec![];
    for (name, t) in table(get(doc, "tracks")?)? {
        if name.trim().is_empty() {
            return Err(Error::invalid("empty track name"));
        }
        tracks.push(track(name, t, bpm).map_err(|e| {
            match defs.get(&("tracks".to_owned(), name.clone())) {
                Some(file) => Error::invalid(format!("{}: {e}", file.display())),
                None => e,
            }
        })?);
    }
    let mut patterns = BTreeMap::new();
    let empty = Value::Table(Table::new());
    for (name, p) in table(doc.get("patterns").unwrap_or(&empty))? {
        patterns.insert(
            name.as_str(),
            pattern(name, p, doc).map_err(|e| Error::invalid(format!("patterns.{name}: {e}")))?,
        );
    }
    // Validate definitions even when they are not used in this arrangement.
    let mut templates = BTreeMap::new();
    let definitions = table(get(doc, "sections")?)?;
    let mut recording_checks = vec![];
    let mut recordings = vec![];
    for name in definitions.keys() {
        let (s, parents, origins) = inherit(name, definitions)?;
        let start = recording_checks.len();
        let (beats, clips) = section(&s, &tracks, &patterns, meter)
            .map_err(|e| Error::invalid(format!("sections.{name}: {e}")))?;
        if let Some(audio) = s.get("audio") {
            let end = frame_at(SampleRate::new(44100)?, beats * 60. / bpm)?.get();
            for c in array(audio)? {
                recording_checks.push((recording(c, &tracks, bpm)?, end));
            }
        }
        templates.insert(
            name.as_str(),
            (
                parents,
                origins,
                (beats, clips),
                start..recording_checks.len(),
            ),
        );
    }
    let rate = SampleRate::new(44100)?;
    let frame = |beat: f64| frame_at(rate, beat * 60. / bpm).map(|f| f.get());
    let mut reused_sections = 0;
    let mut sections = Vec::new();
    let mut events = Vec::new();
    let mut cursor = 0.;
    for (section, id) in order.iter().enumerate() {
        let name = text(id)?;
        let (parents, origins, (length, placements), audio_range) = templates
            .get(name)
            .ok_or_else(|| Error::invalid(format!("unknown section {name}")))?;
        let next = cursor + length;
        if next > 10. * bpm {
            return Err(Error::invalid("arrangement exceeds 600 seconds"));
        }
        let reused = previous
            .as_mut()
            .and_then(|slots| slots.get_mut(section))
            .and_then(|slot| slot.take(cursor, next));
        let mut clips = Vec::with_capacity(placements.len() + audio_range.len());
        for placement in placements {
            let p = placement.pattern;
            let start_beat = cursor + placement.offset;
            let end_beat = if placement.part {
                next
            } else {
                start_beat + p.beats * placement.repeat as f64
            };
            clips.push(Clip {
                owner: if placement.part {
                    origins.parts[&tracks[placement.track].name].clone()
                } else {
                    origins.clips.clone()
                },
                source_index: placement.source_index,
                source: ClipSource::Pattern {
                    name: p.name.into(),
                    transpose: placement.transpose,
                    part: placement.part,
                },
                track: placement.track,
                repeat: placement.repeat,
                gain: placement.gain,
                start_beat,
                end_beat,
                start: frame(start_beat)?,
                end: frame(end_beat)?,
            });
            if reused.is_some() {
                continue;
            }
            for rep in 0..placement.repeat {
                for n in &p.notes {
                    // Round absolute boundaries so adjacent events share the same frame.
                    let beat = rep as f64 * p.beats + n.cell as f64 * p.step;
                    let position = cursor + placement.offset + beat;
                    let start = frame(position)?;
                    let duration_beats = n.length as f64 * p.step;
                    let gate = frame(position + duration_beats)? - start;
                    events.push(Event {
                        start_beat: position,
                        duration_beats,
                        chord_size: n.chord_size,
                        section,
                        track: placement.track,
                        pattern: p.name.into(),
                        voice: p.voice.into(),
                        target: p.target.map(str::to_owned),
                        instrument: p.instrument,
                        midi: (i16::from(n.midi) + placement.transpose) as u8,
                        velocity: n.velocity,
                        start,
                        gate,
                        gain: placement.gain,
                        automation: p.automation.clone(),
                        beat,
                    });
                }
            }
        }
        if let Some(saved) = reused {
            reused_sections += 1;
            events.extend(saved);
        }
        for (source_index, (local, _)) in recording_checks[audio_range.clone()].iter().enumerate() {
            let mut rec = local.clone();
            rec.section = section;
            rec.start += frame(cursor)?;
            rec.start_beat += cursor;
            clips.push(Clip {
                owner: origins.audio.clone(),
                source_index,
                source: ClipSource::Recording(recordings.len()),
                track: rec.track,
                repeat: rec.repeat,
                gain: rec.gain,
                start_beat: rec.start_beat,
                end_beat: rec.start_beat,
                start: rec.start,
                end: rec.start,
            });
            recordings.push(rec);
        }
        sections.push(Section {
            clips,
            start_beat: cursor as u64,
            end_beat: next as u64,
            parents: parents.clone(),
            name: name.into(),
            start: frame(cursor)?,
            end: frame(next)?,
        });
        cursor = next;
    }
    super::note_fx::apply(doc, &tracks, &sections, &mut events, bpm)?;
    events.sort_by_key(|e| (e.start, e.track));
    let frames = frame(cursor)?;
    for track in &tracks {
        let tail: usize = track.fx.iter().map(super::fx::Stage::tail_frames).sum();
        if frames as usize + tail > 600 * 44100 {
            return Err(Error::invalid(format!(
                "tracks.{}.fx exceeds 600 seconds",
                track.name
            )));
        }
    }
    if std::env::var("DAW_TRACE_COMPILE").as_deref() == Ok("1") {
        eprintln!("sections={} reused={reused_sections}", sections.len());
    }
    Ok(Score {
        #[cfg(not(feature = "basic-release"))]
        worker_schemas: Default::default(),
        recording_checks,
        recordings,
        bars: (cursor / meter) as u64,
        beats_per_bar: meter as u64,
        bpm,
        frames,
        sections,
        tracks,
        events,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    const SONG: &str = r#"
[project]
bpm=120
order=["A"]
[tracks.Lead]
[instruments.piano]
mode="sampler"
source="C4"
root_midi=60
[patterns.line]
instrument="piano"
notes="C4 - . E4@80"
step=1
[sections.A]
bars=1
parts={Lead=["line"]}
"#;
    fn parse(song: &str) -> Result<Score> {
        compile(&song.parse().unwrap())
    }

    #[test]
    fn inherited_rest_and_fractional_clip_keep_compiled_coordinates() -> Result<()> {
        let score = parse(
            r#"
[project]
bpm = 137
order = ['B','B']
[tracks.T]
[patterns.silent]
voice = "keys"
notes = "."
step = 1
[patterns.line]
voice = "keys"
notes = "C4"
step = 0.125
[sections.A]
bars = 1
parts = {T=['silent']}
clips = [{track='T',pattern='line',beat=0.125,repeat=3}]
[sections.B]
extends = "A"
"#,
        )?;
        let s = &score.sections[1];
        assert_eq!((s.start_beat, s.end_beat), (4, 8));
        let rest = &s.clips[0];
        assert_eq!(rest.owner, "A");
        assert_eq!((rest.start, rest.end, rest.repeat), (s.start, s.end, 4));
        let clip = &s.clips[1];
        assert_eq!(
            (clip.start_beat, clip.end_beat, clip.repeat),
            (4.125, 4.5, 3)
        );
        assert_eq!(clip.start, score.events[3].start);
        assert_eq!(clip.end, score.events[5].start + score.events[5].gate);
        Ok(())
    }

    #[test]
    fn one_bar_sampler() -> Result<()> {
        let score = parse(SONG)?;
        assert_eq!(score.frames, 88200);
        assert_eq!(score.events.len(), 2);
        let c = &score.events[0];
        let e = &score.events[1];
        assert_eq!((c.start, c.gate, c.midi, c.velocity), (0, 44100, 60, 96));
        assert_eq!(
            (e.start, e.gate, e.midi, e.velocity),
            (66150, 22050, 64, 80)
        );
        Ok(())
    }

    #[test]
    fn example_after_include_expansion() -> Result<()> {
        let mut doc = include_str!("../../../examples/score/song.toml")
            .parse::<Value>()
            .unwrap();
        let root = doc.as_table_mut().unwrap();
        root.remove("include");
        for part in [
            include_str!("../../../examples/score/patterns.toml"),
            include_str!("../../../examples/score/mix.toml"),
            include_str!("../../../examples/score/sections.toml"),
        ] {
            root.extend(part.parse::<Value>().unwrap().as_table().unwrap().clone());
        }
        let s = compile(&doc)?;
        assert_eq!(s.sections.len(), 4);
        assert_eq!(s.tracks.len(), 3);
        assert_eq!(s.frames, 784000);
        assert_eq!(s.sections[3].start, 588000);
        assert_eq!(
            s.events
                .iter()
                .filter(|e| e.section == 3 && e.pattern == "offbeat" && e.velocity == 65)
                .count(),
            8
        );
        assert_eq!(s.events.iter().filter(|e| e.start == 0).count(), 3);
        Ok(())
    }

    #[test]
    fn clip_repeats_advance_level_lane() -> Result<()> {
        let song = SONG
            .replace("C4 - . E4@80", "Db4+E4")
            .replace("step=1", "step=1\nautomation={level=[[0,0],[2,1]]}")
            .replace(
                "parts={Lead=[\"line\"]}",
                r#"clips=[{track="Lead",pattern="line",beat=1,transpose=12,repeat=2,gain=0.5}]"#,
            );
        let score = parse(&song)?;
        assert_eq!(score.events.len(), 4);
        let e = &score.events[2];
        assert_eq!((e.start, e.midi, e.gain, e.beat), (44100, 73, 0.5, 1.));
        assert_eq!(e.automation["level"][1], [2., 1.]);
        Ok(())
    }

    #[test]
    fn malformed_inputs_are_rejected() {
        for song in [
            SONG.replace("C4 -", "C4 . -"),
            SONG.replace("E4@80", "E4@0"),
            SONG.replace("step=1", "step=0.3"),
            SONG.replace("step=1", "step=nan"),
            SONG.replace("step=1", "step=1\nunknown=true"),
            SONG.replace("step=1", "step=1\nautomation={level=[[1,0],[1,2]]}"),
            SONG.replace("Lead=", "Missing="),
            SONG.replace("patterns.line", "patterns.other"),
        ] {
            assert!(parse(&song).is_err(), "{song}");
        }
    }
}
