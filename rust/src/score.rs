//! A compiled score retains definition files and placement indices.
pub mod analyzer;
mod cache;
mod cache_key;
pub mod cache_report;
pub mod compare;
mod compiler;
pub mod fx;
pub mod generator;
pub mod inspect;
pub mod invalidation;
pub mod lint;
mod master;
pub mod measure;
pub mod meters;
mod midi;
mod note_fx;
pub mod notes;
pub mod presets;
pub mod preview;
mod quality;
mod recordings;
mod render;
pub mod serve;
#[cfg(not(feature = "basic-release"))]
pub mod worker;
use crate::{audio::StereoBuffer, Error, Result};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
use toml::{value::Table, Value};

#[derive(Debug)]
pub struct Score {
    #[cfg(not(feature = "basic-release"))]
    worker_schemas: serde_json::Value,
    pub recordings: Vec<Recording>,
    // Local placements paired with section lengths, including unused definitions.
    recording_checks: Vec<(Recording, u64)>,
    pub bars: u64,
    pub beats_per_bar: u64,
    pub bpm: f64,
    pub frames: u64,
    pub sections: Vec<Section>,
    pub tracks: Vec<Track>,
    pub events: Vec<Event>,
}
impl Score {
    pub fn track_frames(&self, track: &Track) -> usize {
        let tail = if self.audible(track) {
            track.fx.iter().map(fx::Stage::tail_frames).sum()
        } else {
            0
        };
        self.frames as usize + tail
    }

    pub fn render_frames(&self) -> usize {
        self.tracks
            .iter()
            .map(|t| self.track_frames(t))
            .max()
            .unwrap_or(self.frames as usize)
    }

    pub fn audible(&self, t: &Track) -> bool {
        !t.mute && (t.solo || !self.tracks.iter().any(|track| track.solo))
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct Recording {
    pub start_beat: f64,
    pub section: usize,
    pub track: usize,
    pub source: String,
    pub start: u64,
    pub offset: u64,
    pub length: Option<u64>,
    pub repeat: usize,
    pub gain: f64,
}
#[derive(Debug, PartialEq)]
pub enum ClipSource {
    Pattern {
        name: String,
        transpose: i16,
        part: bool,
    },
    Recording(usize),
}

/// One arrangement placement, even if all its notes are rests.
#[derive(Debug, PartialEq)]
pub struct Clip {
    pub owner: String,
    pub source_index: usize,
    pub source: ClipSource,
    pub track: usize,
    pub repeat: usize,
    pub gain: f64,
    pub start_beat: f64,
    pub end_beat: f64,
    pub start: u64,
    pub end: u64,
}

#[derive(Debug, PartialEq)]
pub struct Section {
    pub clips: Vec<Clip>,
    pub start_beat: u64,
    pub end_beat: u64,
    pub parents: Vec<String>,
    pub name: String,
    pub start: u64,
    pub end: u64,
}
#[derive(Debug)]
pub struct Track {
    pub(crate) workers: serde_json::Value,
    pub fx: Vec<fx::Stage>,
    pub mute: bool,
    pub solo: bool,
    pub name: String,
    pub db: f64,
    pub pan: f64,
    pub reverb: f64,
    pub decay: f64,
}
#[derive(Debug, PartialEq)]
pub struct Event {
    /// Absolute position and notated gate, before frame rounding.
    pub start_beat: f64,
    pub duration_beats: f64,
    pub chord_size: usize,
    pub section: usize,
    pub track: usize,
    pub pattern: String,
    pub voice: String,
    pub target: Option<String>,
    pub instrument: bool,
    pub midi: u8,
    pub velocity: u8,
    pub start: u64,
    pub gate: u64,
    pub gain: f64,
    pub automation: BTreeMap<String, Vec<[f64; 2]>>,
    pub beat: f64,
}
pub struct Project {
    pub(crate) doc: Value,
    pub score: Score,
    pub definitions: BTreeMap<(String, String), PathBuf>,
    root: PathBuf,
    bank: Value,
    samples: BTreeMap<String, Vec<crate::sampler::Zone>>,
    audio: BTreeMap<String, std::sync::Arc<StereoBuffer>>,
    streams: BTreeMap<String, std::sync::Arc<recordings::Stream>>,
    master: Option<master::Settings>,
}

fn local(root: &Path, name: &str) -> Result<PathBuf> {
    if name.contains(['/', '\\', ':']) || name.ends_with([' ', '.']) || name.is_empty() {
        return Err(Error::invalid(format!("invalid local file: {name}")));
    }
    let path = root.join(name);
    if !path.symlink_metadata().is_ok_and(|m| m.is_file())
        || path.canonicalize()?.parent() != Some(root)
    {
        return Err(Error::invalid(format!(
            "missing or unsafe local file: {name}"
        )));
    }
    Ok(path)
}

fn parse(path: &Path) -> Result<Table> {
    fs::read_to_string(path)?
        .parse::<Value>()
        .map_err(|e| Error::invalid(format!("{}: {e}", path.display())))?
        .as_table()
        .cloned()
        .ok_or_else(|| Error::invalid("expected Score TOML"))
}

fn sources(path: &Path, root: &Path) -> Result<(Value, Definitions)> {
    let mut first = parse(path)?;
    let mut files = vec![];
    if let Some(includes) = first.remove("include") {
        for item in includes
            .as_array()
            .ok_or_else(|| Error::invalid("expected include list"))?
        {
            let name = item
                .as_str()
                .filter(|s| s.ends_with(".toml"))
                .ok_or_else(|| Error::invalid("expected .toml file"))?;
            let file = local(root, name)?.canonicalize()?;
            if file == path || files.iter().any(|(p, _)| p == &file) {
                return Err(Error::invalid("repeated include"));
            }
            let doc = parse(&file)?;
            files.push((file, doc));
        }
    }
    files.push((path.to_owned(), first));
    let mut merged = Table::new();
    let mut defs = BTreeMap::new();
    for (file, tables) in files {
        for (key, value) in tables {
            match key.as_str() {
                "tracks" | "patterns" | "sections" | "instruments" => {
                    let target = merged
                        .entry(key.clone())
                        .or_insert_with(|| Value::Table(Table::new()))
                        .as_table_mut()
                        .unwrap();
                    for (name, body) in value
                        .as_table()
                        .ok_or_else(|| Error::invalid(format!("expected {key} table")))?
                    {
                        if target.insert(name.clone(), body.clone()).is_some() {
                            return Err(Error::invalid(format!("duplicate {key}.{name}")));
                        }
                        defs.insert((key.clone(), name.clone()), file.clone());
                    }
                }
                "project" | "quality" | "master" => {
                    if key == "quality" || key == "project" {
                        defs.insert((key.clone(), String::new()), file.clone());
                    }
                    if merged.insert(key.clone(), value).is_some() {
                        return Err(Error::invalid(format!("duplicate {key}")));
                    }
                }
                _ => return Err(Error::invalid(format!("unsupported table {key}"))),
            }
        }
    }
    Ok((Value::Table(merged), defs))
}
type Definitions = BTreeMap<(String, String), PathBuf>;

impl Project {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with(path, |file| StereoBuffer::read_wav(file))
    }

    fn open_with(
        path: &Path,
        mut decode: impl FnMut(&Path) -> Result<StereoBuffer>,
    ) -> Result<Self> {
        if path.symlink_metadata()?.is_symlink() {
            return Err(Error::invalid("linked score"));
        }
        let path = path.canonicalize()?;
        let root = path
            .parent()
            .ok_or_else(|| Error::invalid("missing project directory"))?;
        let (doc, definitions) = sources(&path, root)?;
        let mut score = compiler::compile_with(&doc, &definitions)?;
        let (aliases, packages) = crate::packages::resolve(root, &path)?;
        #[cfg(not(feature = "basic-release"))]
        {
            let mut schemas = serde_json::json!({});
            for (id, v) in packages.iter().filter(|(k, _)| k.starts_with("fx/")) {
                schemas[id] = serde_json::json!({"version":v.get("version"),"parameters":v.get("parameters"),"presets":v.get("presets")});
            }
            score.worker_schemas = schemas;
        }
        let stages = crate::packages::settings::stages(&doc, score.bpm, &packages)?;
        for track in &mut score.tracks {
            track.workers = stages.get(&track.name).cloned().unwrap_or_default();
        }

        let mut bank = Table::new();
        let mut samples = BTreeMap::new();
        let mut audio = BTreeMap::new();
        let mut cache = BTreeMap::new();
        let resolve = |key: &str| -> Result<PathBuf> {
            Ok(match aliases.get(key) {
                Some(asset) => asset.clone(),
                None => local(root, &format!("{key}.wav"))?.canonicalize()?,
            })
        };
        let mut load = |key: &str| -> Result<std::sync::Arc<StereoBuffer>> {
            let path = resolve(key)?;
            if let std::collections::btree_map::Entry::Vacant(slot) = cache.entry(path.clone()) {
                let pcm = decode(&path)?;
                if pcm.sample_rate().get() != 44100 {
                    return Err(Error::invalid("expected 44100 Hz sample"));
                }
                slot.insert(std::sync::Arc::new(pcm));
            }
            Ok(cache[&path].clone())
        };
        if let Some(patches) = doc.get("instruments") {
            bank.insert("instruments".into(), patches.clone());
            for (name, p) in patches.as_table().unwrap() {
                match p.get("mode").and_then(Value::as_str) {
                    Some("sampler") => {
                        samples.insert(name.clone(), crate::sampler::resolve(p, &mut load)?);
                    }
                    Some("granular") => {
                        let key = crate::instrument::Granular::parse(p)?.source;
                        audio.insert(key.to_owned(), load(key)?);
                    }
                    _ => {}
                }
            }
        }
        // Keep a single decoded copy for assets also used by an instrument.
        let mut streams = BTreeMap::new();
        let mut opened = BTreeMap::new();
        let mut lengths = BTreeMap::new();
        for (clip, end) in &score.recording_checks {
            let key = &clip.source;
            if let std::collections::btree_map::Entry::Vacant(entry) = lengths.entry(key.clone()) {
                let path = resolve(key)?;
                let total = if let Some(pcm) = cache.get(&path) {
                    audio.insert(key.clone(), pcm.clone());
                    pcm.frames().len() as u64
                } else {
                    if let std::collections::btree_map::Entry::Vacant(slot) =
                        opened.entry(path.clone())
                    {
                        slot.insert(std::sync::Arc::new(recordings::Stream::open(&path)?));
                    }
                    let stream = &opened[&path];
                    streams.insert(key.clone(), stream.clone());
                    stream.len
                };
                entry.insert(total);
            }
            let available = lengths[key]
                .checked_sub(clip.offset)
                .ok_or_else(|| Error::invalid("recording offset beyond source"))?;
            let count = clip.length.unwrap_or(available);
            if count == 0 || count > available || clip.start + count * clip.repeat as u64 > *end {
                return Err(Error::invalid(format!(
                    "invalid duration or section overflow: {}",
                    clip.source
                )));
            }
        }
        // Open-ended recordings acquire their final duration only after asset resolution.
        for section in &mut score.sections {
            for clip in &mut section.clips {
                if let ClipSource::Recording(i) = &clip.source {
                    let rec = &score.recordings[*i];
                    let count = rec.length.unwrap_or(lengths[&rec.source] - rec.offset);
                    let duration = count * rec.repeat as u64;
                    clip.end = clip.start + duration;
                    clip.end_beat = clip.start_beat + duration as f64 * score.bpm / (60. * 44100.);
                    if clip.end > section.end {
                        return Err(Error::invalid("recording exceeds placed section"));
                    }
                }
            }
        }
        let master = master::parse(doc.get("master"), &score)?;
        let project = Self {
            doc,
            score,
            definitions,
            root: root.to_owned(),
            bank: Value::Table(bank),
            samples,
            audio,
            streams,
            master,
        };
        project.validate()?;
        Ok(project)
    }
    fn granular(&self, name: &str) -> Result<Option<crate::instrument::Granular<'_>>> {
        self.bank
            .get("instruments")
            .and_then(|bank| bank.get(name))
            .filter(|p| p.get("mode").and_then(Value::as_str) == Some("granular"))
            .map(crate::instrument::Granular::parse)
            .transpose()
    }

    fn exciter(&self, name: &str) -> Option<&str> {
        crate::instrument::physical::patch::source(&self.bank, name)
    }

    fn validate(&self) -> Result<()> {
        quality::rules(self)?;
        if let Some(patterns) = self.doc.get("patterns").and_then(Value::as_table) {
            let mut validated = std::collections::BTreeSet::new();
            for name in patterns
                .values()
                .flat_map(|p| [p.get("instrument"), p.get("target")])
                .flatten()
                .filter_map(Value::as_str)
                .filter(|n| validated.insert(*n))
            {
                if !self.samples.contains_key(name) && self.granular(name)?.is_none() {
                    crate::instrument::validate(&self.bank, name)?;
                }
            }
        }
        let mut checked = std::collections::BTreeSet::new();
        for event in &self.score.events {
            if !event.instrument {
                continue;
            }
            for name in std::iter::once(&event.voice).chain(&event.target) {
                if let Some(zones) = self.samples.get(name) {
                    crate::sampler::Zone::select(zones, event.midi, event.velocity)?;
                } else if event.gate > 30 * 44100 {
                    return Err(Error::invalid("synth gate exceeds 30s"));
                } else if self
                    .bank
                    .get("instruments")
                    .and_then(|b| b.get(name))
                    .and_then(|p| p.get("mode"))
                    .and_then(Value::as_str)
                    == Some("subtractive")
                    && checked.insert((name, event.midi))
                {
                    crate::instrument::validate_at(&self.bank, name, event.midi).map_err(|e| {
                        Error::invalid(format!("instrument {name} (MIDI {}): {e}", event.midi))
                    })?;
                } else if self.exciter(name).is_some() && checked.insert((name, event.midi)) {
                    crate::instrument::physical::patch::Patch::parse(
                        &self.bank,
                        name,
                        event.midi,
                        event.velocity,
                    )?;
                }
            }
        }
        Ok(())
    }
    /// Build into a fresh directory. Never reuse a previous mix as a destination.
    pub fn build(&self, format: &str) -> Result<PathBuf> {
        self.build_with_cache(format, false)
    }

    pub fn build_with_cache(&self, format: &str, cache: bool) -> Result<PathBuf> {
        if cache && format == "midi" {
            return Err(Error::invalid("--cache requires wav or both"));
        }
        if !matches!(format, "wav" | "midi" | "both") {
            return Err(Error::invalid("expected wav, midi or both"));
        }
        let midi = if format != "wav" {
            Some(midi::encode(&self.score)?)
        } else {
            None
        };
        let mut report = None;
        let audio = if format != "midi" {
            let mix = if cache {
                let (mix, log) = self.render_cached()?;
                report = Some(log);
                mix
            } else {
                self.render()?
            };
            Some(master::process(mix, self.master.as_ref())?)
        } else {
            None
        };
        let out = self.new_build_dir()?;
        if let Some(data) = audio {
            data.write_wav24(out.join("mix.wav"))?;
            self.write_snapshot(&out)?;
            if let Some(log) = report {
                fs::write(out.join("cache.json"), log)?;
            }
        }
        if let Some(bytes) = midi {
            fs::write(out.join("song.mid"), bytes)?;
        }
        Ok(out)
    }

    fn new_build_dir(&self) -> Result<PathBuf> {
        let builds = self.root.join(".score-build");
        match fs::create_dir(&builds) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if !builds.symlink_metadata()?.is_dir() || builds.canonicalize()? != builds {
                    return Err(Error::invalid("unsafe build directory"));
                }
            }
            result => result?,
        }
        for i in 0..10000 {
            let out = builds.join(format!("rust-{}-{i}", std::process::id()));
            match fs::create_dir(&out) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                result => result?,
            }
            return Ok(out);
        }
        Err(Error::invalid("no free build directory"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_decode_per_file_per_compile() -> Result<()> {
        let root = std::env::temp_dir().join(format!("daw-decode-{}", std::process::id()));
        fs::create_dir(&root)?;
        let path = root.join("song.toml");
        let sample = root.join("shared.wav");
        let mut song=String::from("[project]\nbpm=120\norder=['A']\n[tracks.T]\n[sections.A]\nbars=1\nparts={T=['p0']}\naudio=[{track='T',source='shared'}]\n");
        for i in 0..32 {
            song.push_str(&format!("[instruments.s{i}]\nmode='sampler'\nsource='shared'\n[patterns.p{i}]\ninstrument='s{i}'\nstep=4\nnotes='C4'\n"));
        }
        fs::write(&path, &song)?;
        for value in [0.25, 0.5] {
            StereoBuffer::new(crate::SampleRate::new(44100)?, vec![[value; 2]; 441])?
                .write_wav24(&sample)?;
            let mut count = 0;
            let project = Project::open_with(&path, |file| {
                count += 1;
                StereoBuffer::read_wav(file)
            })?;
            assert_eq!(count, 1);
            let clip = &project.score.sections[0].clips[1];
            assert_eq!((clip.start, clip.end), (0, 441));
            assert_eq!(clip.end_beat, 0.02);
            let refs = inspect::references(&project, "track", "T")?;
            assert_eq!(refs["uses"][1]["end_frame"], clip.end);
            assert_eq!(refs["uses"][1]["end_beat"], clip.end_beat);
            assert_eq!(project.samples["s31"][0].sample.peak(), value);
            assert!(std::sync::Arc::ptr_eq(
                &project.samples["s0"][0].sample,
                &project.audio["shared"]
            ));
        }
        // An unused patch cannot smuggle in an invalid path.
        fs::write(
            &path,
            song + "[instruments.unused]\nmode='sampler'\nsource='../shared'\n",
        )?;
        assert!(Project::open(&path).is_err());
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
