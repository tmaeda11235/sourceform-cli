//! Score lint checks written placements, never sample levels or rendered activity.
use super::{ClipSource, Project};
use crate::{Error, Result};
use serde_json::{json, Value as Json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
    path::Path,
};
use toml::Value;

fn key(name: &str) -> String {
    if name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        name.into()
    } else {
        json!(name).to_string()
    }
}

// The merged document remembers the original file. Use a table header as the
// line anchor when unambiguous. Inline tables still get the full logical path.
#[derive(Default)]
struct Diagnostics {
    headers: BTreeMap<(String, String), Vec<usize>>,
    rows: Vec<Json>,
}

impl Diagnostics {
    fn new(p: &Project) -> Result<Self> {
        let mut out = Self::default();
        for file in p.definitions.values().collect::<BTreeSet<_>>() {
            let base = file.file_name().unwrap().to_string_lossy();
            let text = fs::read_to_string(file)?;
            for (i, line) in text.lines().enumerate() {
                let line = line.trim_start();
                if !line.starts_with('[') {
                    continue;
                }
                let header = line.split('#').next().unwrap().trim();
                if header.ends_with(']') {
                    out.headers
                        .entry((base.to_string(), header.to_owned()))
                        .or_default()
                        .push(i + 1);
                }
            }
        }
        Ok(out)
    }

    fn warn(
        &mut self,
        p: &Project,
        code: &str,
        group: &str,
        name: &str,
        suffix: &str,
        message: String,
    ) {
        let file = p.definitions[&(group.into(), name.into())]
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let (path, line) = if group == "quality" {
            let line = self
                .headers
                .get(&(file.clone(), "[[quality.sections]]".into()))
                .and_then(|lines| lines.get(suffix.parse::<usize>().unwrap()))
                .copied();
            (format!("quality.sections[{suffix}]"), line)
        } else {
            let table = format!("{group}.{}", key(name));
            let line = self
                .headers
                .get(&(file.clone(), format!("[{table}]")))
                .filter(|lines| lines.len() == 1)
                .map(|lines| lines[0]);
            (format!("{table}{suffix}"), line)
        };
        self.rows.push(json!({"severity":"warning","code":code,"file":file,"line":line,"path":path,"message":message}));
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Source<'a> {
    Pattern(&'a str, i16),
    Audio(&'a str, u64),
}

pub fn lint(p: &Project) -> Result<Json> {
    let mut out = Diagnostics::new(p)?;
    let mut patterns = BTreeSet::new();
    let mut instruments = BTreeSet::new();
    let mut active = vec![false; p.score.sections.len()];
    for event in &p.score.events {
        active[event.section] = true;
    }
    for (index, sec) in p.score.sections.iter().enumerate() {
        let mut seen = BTreeSet::new();
        for clip in &sec.clips {
            let track = &p.score.tracks[clip.track].name;
            let i = clip.source_index;
            let (source, path) = match &clip.source {
                ClipSource::Pattern {
                    name,
                    transpose,
                    part,
                } => {
                    patterns.insert(name.as_str());
                    let pattern = &p.doc["patterns"][name.as_str()];
                    for field in ["instrument", "target"] {
                        if let Some(name) = pattern.get(field).and_then(Value::as_str) {
                            instruments.insert(name);
                            instruments.extend(p.exciter(name));
                        }
                    }
                    let suffix = if *part {
                        format!(".parts.{}[{i}]", key(track))
                    } else {
                        format!(".clips[{i}]")
                    };
                    (Source::Pattern(name, *transpose), suffix)
                }
                ClipSource::Recording(r) => {
                    active[index] = true;
                    let rec = &p.score.recordings[*r];
                    (
                        Source::Audio(&rec.source, rec.offset),
                        format!(".audio[{i}]"),
                    )
                }
            };
            if !seen.insert((clip.track, clip.start, clip.end, clip.repeat, source)) {
                out.warn(
                    p,
                    "DUPLICATE_PLACEMENT",
                    "sections",
                    &clip.owner,
                    &path,
                    format!(
                        "Duplicate on {track} at frame {} in {} (order {})",
                        clip.start,
                        sec.name,
                        index + 1
                    ),
                );
            }
        }
        if !active[index] {
            out.warn(
                p,
                "EMPTY_SECTION",
                "sections",
                &sec.name,
                "",
                format!(
                    "{} (order {}) has no notes or recordings",
                    sec.name,
                    index + 1
                ),
            );
        }
    }
    for (group, name) in p.definitions.keys() {
        let code = match group.as_str() {
            "patterns" if !patterns.contains(name.as_str()) => "UNUSED_PATTERN",
            "instruments" if !instruments.contains(name.as_str()) => "UNUSED_INSTRUMENT",
            _ => continue,
        };
        out.warn(
            p,
            code,
            group,
            name,
            "",
            format!("{name} is unused in the arrangement"),
        );
    }
    if let Some(rules) = p
        .doc
        .get("quality")
        .and_then(|q| q.get("sections"))
        .and_then(Value::as_array)
    {
        for (i, rule) in rules.iter().enumerate() {
            if rule.get("include_derived").is_some() {
                continue;
            }
            let name = rule["name"].as_str().unwrap();
            for (index, section) in p.score.sections.iter().enumerate() {
                if section.parents.iter().any(|parent| parent == name) {
                    out.warn(p,"QUALITY_DERIVED_EXCLUDED","quality","",&i.to_string(),
                        format!("{name} excludes derived section {} (order {}). Set include_derived explicitly.",section.name,index+1));
                }
            }
        }
    }
    Ok(json!({"diagnostics":out.rows,"warning_count":out.rows.len(),"audio_measured":false}))
}

pub fn run(args: &[String]) -> Result<()> {
    let [file]=args else {return Err(Error::invalid("expected SONG.toml"))};
    let report = lint(&Project::open(Path::new(file))?)?;
    writeln!(io::stdout().lock(), "{report}")?;
    Ok(())
}
