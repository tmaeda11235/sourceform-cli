//! Read the compiled arrangement without decoding samples or running the mixer.
use super::{compiler, sources, Definitions, Event, Score};
use crate::{Error, Result};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    path::Path,
};

pub(super) struct Selection {
    pub(super) tracks: BTreeSet<usize>,
    pub(super) ranges: Vec<(f64, f64)>,
    pub(super) offset: usize,
    pub(super) limit: usize,
}

fn parse<T: std::str::FromStr>(text: &str, name: &str) -> Result<T> {
    text.parse()
        .map_err(|_| Error::invalid(format!("invalid {name}: {text}")))
}

impl Selection {
    /// Ranges are ordered, disjoint half-open intervals in absolute beats.
    pub(super) fn resolve(score: &Score, args: &[String]) -> Result<Self> {
        let mut tracks = BTreeSet::new();
        let mut options = BTreeMap::new();
        for pair in args.chunks(2) {
            let [flag,value]=pair else {return Err(Error::invalid("missing option value"))};
            match flag.as_str() {
                "--track" => {
                    let index = score
                        .tracks
                        .iter()
                        .position(|t| t.name == *value)
                        .ok_or_else(|| Error::invalid(format!("unknown track {value}")))?;
                    tracks.insert(index);
                }
                "--section" | "--occurrence" | "--bars" | "--beats" | "--limit" | "--offset" => {
                    if options.insert(flag.as_str(), value.as_str()).is_some() {
                        return Err(Error::invalid(format!("duplicate {flag}")));
                    }
                }
                _ => return Err(Error::invalid(format!("unknown option {flag}"))),
            }
        }
        if tracks.is_empty() {
            tracks.extend(0..score.tracks.len());
        }
        let integer = |name: &str| {
            options
                .get(name)
                .map(|s| parse::<usize>(s, name))
                .transpose()
        };
        let offset = integer("--offset")?.unwrap_or(0);
        let limit = integer("--limit")?.unwrap_or(100);
        if !(1..=500).contains(&limit) {
            return Err(Error::invalid("expected --limit 1..500"));
        }
        let occurrence = integer("--occurrence")?;
        if occurrence.is_some() && !options.contains_key("--section") {
            return Err(Error::invalid("--occurrence requires --section"));
        }
        let end = (score.bars * score.beats_per_bar) as f64;
        let pair = |s: &'static str| {
            options[s]
                .split_once(':')
                .ok_or_else(|| Error::invalid(format!("expected {s} A:B")))
        };
        let ranges = match (
            options.get("--section"),
            options.get("--bars"),
            options.get("--beats"),
        ) {
            (Some(&name), None, None) => {
                let mut ranges = Vec::new();
                // Section boundaries fall on whole beats, even if their frame
                // positions were rounded for non-integral frames per beat.
                let beat = |frame: u64| (frame as f64 * score.bpm / (60. * 44100.)).round();
                for (i, s) in score.sections.iter().filter(|s| s.name == name).enumerate() {
                    if occurrence.is_none() || occurrence == Some(i + 1) {
                        ranges.push((beat(s.start), beat(s.end)));
                    }
                }
                if ranges.is_empty() {
                    return Err(Error::invalid(format!(
                        "unknown section or occurrence: {name}"
                    )));
                }
                ranges
            }
            (None, Some(_), None) => {
                let (a, b) = pair("--bars")?;
                let (a, b) = (parse::<u64>(a, "bar")?, parse::<u64>(b, "bar")?);
                if a == 0 || b < a || b > score.bars {
                    return Err(Error::invalid("invalid bar range"));
                }
                vec![(
                    ((a - 1) * score.beats_per_bar) as f64,
                    (b * score.beats_per_bar) as f64,
                )]
            }
            (None, None, Some(_)) => {
                let (a, b) = pair("--beats")?;
                let (a, b) = (parse::<f64>(a, "beat")?, parse::<f64>(b, "beat")?);
                if !(0. <= a && a < b && b <= end) {
                    return Err(Error::invalid("invalid beat range"));
                }
                vec![(a, b)]
            }
            (None, None, None) => vec![(0., end)],
            _ => return Err(Error::invalid("choose one of --section, --bars, --beats")),
        };
        Ok(Self {
            tracks,
            ranges,
            offset,
            limit,
        })
    }

    fn events<'a>(&'a self, score: &'a Score) -> impl Iterator<Item = (&'a Event, f64, f64)> {
        score.events.iter().filter_map(move |e| {
            if !self.tracks.contains(&e.track) {
                return None;
            }
            let i = self.ranges.partition_point(|&(_, end)| end <= e.start_beat);
            let &(start, end) = self.ranges.get(i)?;
            let left = start.max(e.start_beat);
            let right = end.min(e.start_beat + e.duration_beats);
            (left < right).then_some((e, left, right))
        })
    }

    fn page(&self, rows: impl Iterator<Item = Value>) -> Value {
        let mut items: Vec<_> = rows.skip(self.offset).take(self.limit + 1).collect();
        let next = if items.len() > self.limit {
            items.pop();
            Some(self.offset + self.limit)
        } else {
            None
        };
        json!({"items":items,"offset":self.offset,"limit":self.limit,"next_offset":next})
    }
}

fn drum(event: &Event) -> bool {
    !event.instrument && matches!(event.voice.as_str(), "hat" | "kick")
}

struct Singing {
    singer: String,
    transpose: i16,
    step: f64,
    cells: usize,
    lyrics: BTreeMap<usize, (usize, String)>,
}

type Vocals = BTreeMap<String, Singing>;

fn syllables(text: &str, count: usize) -> Result<Vec<String>> {
    let mut words: Vec<_> = text.split_whitespace().map(String::from).collect();
    if count > 1 && words.len() == 1 {
        let text = words.pop().unwrap();
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            let mut word = c.to_string();
            if let Some(small) = chars.next_if(|c| "ゃゅょぁぃぅぇぉャュョァィゥェォ".contains(*c))
            {
                word.push(small);
            }
            words.push(word);
        }
    }
    if words.len() != count
        || count == 0
        || text.chars().count() > 4096
        || words
            .iter()
            .flat_map(|w| w.chars())
            .any(|c| !matches!(c,'ぁ'..='ゖ'|'ァ'..='ヺ'|'ー'))
    {
        return Err(Error::invalid(format!(
            "expected {count} kana lyrics, one per vocal onset"
        )));
    }
    Ok(words)
}

// Keep singing metadata outside the audio compiler. Compile only a private
// notation copy using the ordinary pitched-cell grammar. Nothing is rendered.
fn extract_vocals(doc: &mut toml::Value) -> Result<Vocals> {
    use toml::Value as Toml;
    let mut vocals = Vocals::new();
    let Some(patterns)=doc.get_mut("patterns").and_then(Toml::as_table_mut) else {return Ok(vocals)};
    for (name, pattern) in patterns {
        if pattern.get("voice").and_then(Toml::as_str) != Some("vocal") {
            continue;
        }
        let table = pattern.as_table_mut().unwrap();
        let Some(Toml::Table(v))=table.remove("vocal") else {
            return Err(Error::invalid("unsupported voice vocal without vocal.lyrics"));
        };
        for field in v.keys() {
            if !matches!(
                field.as_str(),
                "singer" | "lyrics" | "transpose" | "style" | "overrides" | "offset_ms"
            ) {
                return Err(Error::invalid(format!("unsupported vocal field {field}")));
            }
        }
        let singer = v
            .get("singer")
            .map_or(Some("yoko"), Toml::as_str)
            .filter(|s| {
                (1..=80).contains(&s.chars().count())
                    && s.chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
            })
            .ok_or_else(|| Error::invalid("invalid singer name"))?;
        let transpose = v
            .get("transpose")
            .map_or(Some(0), Toml::as_integer)
            .filter(|n| (-36..=36).contains(n))
            .ok_or_else(|| Error::invalid("invalid vocal transpose"))?;
        let step = table
            .get("step")
            .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|n| n as f64)))
            .unwrap_or(0.25);
        let notes = table
            .get("notes")
            .and_then(Toml::as_str)
            .ok_or_else(|| Error::invalid("expected vocal notes"))?;
        if notes.contains('+') {
            return Err(Error::invalid("vocal notes must be monophonic"));
        }
        let cells = notes.split_whitespace().count();
        let starts: Vec<_> = notes
            .split_whitespace()
            .enumerate()
            .filter_map(|(i, c)| (!matches!(c, "-" | ".")).then_some(i))
            .collect();
        let text = v
            .get("lyrics")
            .and_then(Toml::as_str)
            .ok_or_else(|| Error::invalid("missing vocal.lyrics"))?;
        let lyrics = starts
            .iter()
            .copied()
            .zip(syllables(text, starts.len())?.into_iter().enumerate())
            .collect();
        vocals.insert(
            name.to_owned(),
            Singing {
                singer: singer.to_owned(),
                transpose: transpose as i16,
                step,
                cells,
                lyrics,
            },
        );
        table.insert("voice".to_owned(), Toml::String("keys".to_owned()));
    }
    Ok(vocals)
}

fn apply_vocals(score: &mut Score, vocals: &Vocals) -> Result<()> {
    for event in &mut score.events {
        if let Some(v) = vocals.get(&event.pattern) {
            let pitch = i16::from(event.midi) + v.transpose;
            if !(0..=127).contains(&pitch) {
                return Err(Error::invalid("vocal transposition outside MIDI range"));
            }
            event.voice = "vocal".to_owned();
            event.midi = pitch as u8;
        }
    }
    Ok(())
}

pub(crate) struct VocalPhrase {
    pub bpm: usize,
    pub notes: Vec<(u8, String, usize)>,
}

/// Use the same notation compiler and syllable indexing as score notes.
pub(crate) fn vocal_phrase(path: &Path, track: &str, static_world: bool) -> Result<VocalPhrase> {
    if path.symlink_metadata()?.is_symlink() {
        return Err(Error::invalid("linked score"));
    }
    let path = path.canonicalize()?;
    let root = path
        .parent()
        .ok_or_else(|| Error::invalid("missing project directory"))?;
    let (mut doc, _) = sources(&path, root)?;
    let original = doc.clone();
    let vocals = extract_vocals(&mut doc)?;
    let mut score = compiler::compile(&doc)?;
    apply_vocals(&mut score, &vocals)?;
    if static_world {
        // The Score compiler bounds BPM to 30..=300. HTS encodes integer
        // tempo, and a minute contains 12,000 frames on the 5 ms grid.
        if score.beats_per_bar != 4 || score.bpm.fract() != 0. || 12_000 % score.bpm as u64 != 0 {
            return Err(Error::invalid(
                "expected 4/4 and integer BPM with a whole number of 5 ms frames per beat",
            ));
        }
        // The predicted length is checked again against the actual noise pack.
        if score.bars > 8192 / (4 * (12_000 / score.bpm as u64)) {
            return Err(Error::invalid("static WORLD score exceeds 8192 frames"));
        }
    } else if score.bpm != 120. || score.beats_per_bar != 4 || !(1..=2).contains(&score.bars) {
        return Err(Error::invalid("expected one or two bars of 4/4 at 120 BPM"));
    }
    if score.tracks.len() != 1
        || score.tracks[0].name != track
        || !score.audible(&score.tracks[0])
        || score.sections.len() != 1
        || score.sections[0].clips.len() != 1
        || !score.recordings.is_empty()
    {
        return Err(Error::invalid(
            "expected a single audible vocal clip on the requested track",
        ));
    }
    if !original["tracks"][track].as_table().unwrap().is_empty() || original.get("master").is_some()
    {
        return Err(Error::invalid("unsupported vocal track or master settings"));
    }
    let mut next = 1.;
    let mut phrase = Vec::new();
    for e in &score.events {
        let v = vocals
            .get(&e.pattern)
            .ok_or_else(|| Error::invalid("expected a vocal pattern"))?;
        let settings = &original["patterns"][e.pattern.as_str()]["vocal"];
        if settings.get("singer").is_none() {
            return Err(Error::invalid("expected explicit singer"));
        }
        if settings
            .as_table()
            .unwrap()
            .keys()
            .any(|key| !matches!(key.as_str(), "singer" | "lyrics" | "transpose"))
            || e.gain != 1.
            || e.velocity != 96
        {
            return Err(Error::invalid("unsupported vocal expression settings"));
        }
        if v.step != 1.
            || e.start_beat != next
            || (e.duration_beats != 1. && e.duration_beats != 2.)
            || e.start_beat % 4. + e.duration_beats > 4.
        {
            return Err(Error::invalid(
                "expected consecutive one or two beat notes within each bar",
            ));
        }
        let cell = (e.beat / v.step).round() as usize % v.cells;
        let (_, lyric) = v
            .lyrics
            .get(&cell)
            .ok_or_else(|| Error::invalid("missing vocal onset"))?;
        phrase.push((e.midi, lyric.clone(), e.duration_beats as usize));
        next += e.duration_beats;
    }
    if phrase.is_empty() || next + 1. != (score.bars * 4) as f64 {
        return Err(Error::invalid(
            "expected a vocal phrase with one beat of rest at either end",
        ));
    }
    Ok(VocalPhrase {
        bpm: score.bpm as usize,
        notes: phrase,
    })
}

fn notes(score: &Score, defs: &Definitions, selection: &Selection, vocals: &Vocals) -> Value {
    let mut counts = BTreeMap::new();
    let occurrence: Vec<_> = score
        .sections
        .iter()
        .map(|s| {
            let n = counts.entry(&s.name).or_insert(0usize);
            *n += 1;
            *n
        })
        .collect();
    let mut report = selection.page(selection.events(score).map(|(e, _, _)| {
        let path = &defs[&("patterns".to_owned(), e.pattern.clone())];
        let mut row = json!({
            "track":score.tracks[e.track].name,"section":score.sections[e.section].name,
            "occurrence":occurrence[e.section],"pattern":e.pattern,
            "file":path.file_name().map(|n|n.to_string_lossy()),
            "kind":if drum(e) {"drum"} else {"note"},"voice":e.voice,
            "midi":e.midi,"velocity":e.velocity,"start_beat":e.start_beat,
            "duration_beats":e.duration_beats,"start_frame":e.start,"gate_frames":e.gate
        });
        if let Some(target) = &e.target {
            row["target"] = json!(target);
            row["morph"] = json!(e.automation.get("morph"));
        }
        if let Some(v) = vocals.get(&e.pattern) {
            // e.beat is local to the clip and advances across its repeats.
            let cell = (e.beat / v.step).round() as usize % v.cells;
            let (onset, lyric) = &v.lyrics[&cell];
            row["kind"] = json!("vocal");
            row["onset"] = json!(onset);
            row["lyric"] = json!(lyric);
            row["singer"] = json!(v.singer);
        }
        row
    }));
    report["ranges_beats"] = json!(selection.ranges);
    report
}

const NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

// Same Krumhansl–Kessler profiles as the legacy note query. The correlation
// measures shape similarity, not a probability of hearing the reported key.
fn key(weights: [f64; 12]) -> Value {
    let profiles = [
        (
            "major",
            [
                6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
            ],
        ),
        (
            "minor",
            [
                6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
            ],
        ),
    ];
    if weights.iter().filter(|&&w| w > 0.).count() < 3 {
        return Value::Null;
    }
    let center = |values: [f64; 12]| {
        let mean = values.iter().sum::<f64>() / 12.;
        values.map(|x| x - mean)
    };
    let norm = |v: [f64; 12]| v.iter().map(|x| x * x).sum::<f64>().sqrt();
    let w = center(weights);
    let size = norm(w);
    if size < 1e-9 {
        return Value::Null;
    }
    let mut best = -1.;
    let mut result = Value::Null;
    for (mode, profile) in profiles {
        let p = center(profile);
        for (root, name) in NAMES.iter().enumerate() {
            let dot = (0..12).map(|i| p[i] * w[(i + root) % 12]).sum::<f64>();
            let correlation = (dot / (size * norm(p))).clamp(-1., 1.);
            if correlation > best {
                best = correlation;
                result = json!({"name":format!("{name} {mode}"),"correlation":correlation});
            }
        }
    }
    result
}

fn candidates(active: &[i64; 12]) -> Vec<String> {
    const TYPES: &[(&str, &[usize])] = &[
        ("", &[0, 4, 7]),
        ("m", &[0, 3, 7]),
        ("dim", &[0, 3, 6]),
        ("aug", &[0, 4, 8]),
        ("sus4", &[0, 5, 7]),
        ("7", &[0, 4, 7, 10]),
        ("maj7", &[0, 4, 7, 11]),
        ("m7", &[0, 3, 7, 10]),
        ("m7b5", &[0, 3, 6, 10]),
    ];
    let count = active.iter().filter(|&&n| n > 0).count();
    let mut names = Vec::new();
    if (3..=4).contains(&count) {
        for (root, name) in NAMES.iter().enumerate() {
            for &(suffix, intervals) in TYPES {
                if intervals.len() == count && intervals.iter().all(|i| active[(root + i) % 12] > 0)
                {
                    names.push(format!("{name}{suffix}"));
                }
            }
        }
    }
    names
}

const TICKS: f64 = 1e9;
fn chords(changes: BTreeMap<u64, [i64; 12]>, selection: &Selection) -> Value {
    let mut active = [0; 12];
    let mut changes = changes.into_iter().peekable();
    let rows = std::iter::from_fn(move || {
        while let Some((start, delta)) = changes.next() {
            let end = changes.peek()?.0;
            for i in 0..12 {
                active[i] += delta[i];
            }
            let names = candidates(&active);
            if !names.is_empty() {
                return Some(json!({"start_beat":start as f64/TICKS,
                    "duration_beats":(end-start) as f64/TICKS,"candidates":names}));
            }
        }
        None
    });
    selection.page(rows)
}

fn analyze(score: &Score, selection: &Selection) -> Value {
    let mut weights = [0.; 12];
    let mut changes = BTreeMap::new();
    let mut low = None::<u8>;
    let mut high = None::<u8>;
    let mut pitched = 0usize;
    let mut drums = 0usize;
    let mut onsets = 0usize;
    let audible: Vec<_> = score.tracks.iter().map(|t| score.audible(t)).collect();
    for (e, left, right) in selection.events(score) {
        if !audible[e.track] || e.gain == 0. {
            continue;
        }
        if e.start_beat == left {
            onsets += 1;
        }
        if drum(e) {
            drums += 1;
            continue;
        }
        pitched += 1;
        low = Some(low.map_or(e.midi, |n| n.min(e.midi)));
        high = Some(high.map_or(e.midi, |n| n.max(e.midi)));
        let class = usize::from(e.midi % 12);
        weights[class] += right - left;
        // Group fractional boundaries at 1e-9 beat, preserving duplicate notes.
        for (at, delta) in [(left, 1), (right, -1)] {
            changes
                .entry((at * TICKS).round() as u64)
                .or_insert([0i64; 12])[class] += delta;
        }
    }
    let duration: f64 = selection.ranges.iter().map(|(a, b)| b - a).sum();
    json!({"ranges_beats":selection.ranges,"duration_beats":duration,
        "notes":pitched+drums,"pitched_notes":pitched,"drums":drums,
        "min_midi":low,"max_midi":high,"onsets":onsets,"onsets_per_beat":onsets as f64/duration,
        "pitch_class_beats":weights,"key":key(weights),"chords":chords(changes,selection)})
}

// Only the static compiler is reusable. Compare its entire input before removing
// singing metadata, and include definition locations because notes reports them.
pub(super) struct Notation {
    path: std::path::PathBuf,
    source: toml::Value,
    defs: Definitions,
    score: Score,
    vocals: Vocals,
}

pub(super) fn query(args: &[String], last: &mut Option<Notation>) -> Result<Value> {
    let [action,song,flags @ ..]=args else { return Err(Error::invalid("expected notes or analyze, SONG and options")) };
    let previous = last.take();
    let path = Path::new(song);
    if path.symlink_metadata()?.is_symlink() {
        return Err(Error::invalid("linked score"));
    }
    let path = path.canonicalize()?;
    let root = path
        .parent()
        .ok_or_else(|| Error::invalid("missing project directory"))?;
    let (source, defs) = sources(&path, root)?;
    let previous = previous.filter(|old| old.path == path && old.defs == defs);
    let current = match previous {
        Some(old) if old.source == source => old,
        prior => {
            let mut doc = source.clone();
            let vocals = extract_vocals(&mut doc)?;
            // Vocal events have been transposed after compilation. Never feed
            // those changes back into the ordinary pattern compiler.
            let mut score = match prior {
                Some(old) if old.vocals.is_empty() && vocals.is_empty() => {
                    compiler::compile_incremental(&doc, &old.source, old.score)?
                }
                _ => compiler::compile(&doc)?,
            };
            apply_vocals(&mut score, &vocals)?;
            Notation {
                path,
                source,
                defs,
                score,
                vocals,
            }
        }
    };
    let selection = Selection::resolve(&current.score, flags)?;
    let report = match action.as_str() {
        "notes" => notes(&current.score, &current.defs, &selection, &current.vocals),
        "analyze" => analyze(&current.score, &selection),
        _ => return Err(Error::invalid("expected notes or analyze")),
    };
    *last = Some(current);
    Ok(report)
}

pub fn run(args: &[String]) -> Result<()> {
    let report = query(args, &mut None)?;
    writeln!(io::stdout().lock(), "{report}")?;
    Ok(())
}
