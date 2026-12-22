//! Compare the score, placed performances and mastered samples independently.
use super::{compiler, local, master, Project, Score, Section};
use crate::{audio::StereoBuffer, Error, Result};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
    path::Path,
};

impl Project {
    pub(super) fn write_snapshot(&self, out: &Path) -> Result<()> {
        // Freeze the expanded includes. Reloading must never reopen the source
        // project, audio assets or any path named inside the saved document.
        let saved = json!({"version":1, "score":self.doc});
        fs::write(out.join("snapshot.json"), saved.to_string())?;
        Ok(())
    }
}

struct Mix {
    audio: StereoBuffer,
    score: Option<(Score, toml::Value)>,
    tolerance: f64,
}

impl Mix {
    fn render(path: &Path) -> Result<Self> {
        let project = Project::open(path)?;
        Ok(Self {
            audio: master::process(project.render()?, project.master.as_ref())?,
            score: Some((project.score, project.doc)),
            tolerance: 0.,
        })
    }

    fn baseline(path: &Path) -> Result<Self> {
        if path.symlink_metadata()?.is_symlink() {
            return Err(Error::invalid("linked baseline"));
        }
        let directory = path.is_dir();
        if !directory && path.extension().and_then(|s| s.to_str()) != Some("wav") {
            return Self::render(path);
        }
        let path = path.canonicalize()?;
        let wav = if directory {
            local(&path, "mix.wav")?
        } else {
            path.clone()
        };
        let audio = StereoBuffer::read_wav(wav)?;
        if audio.sample_rate().get() != 44100 {
            return Err(Error::invalid("baseline WAV must be 44100 Hz"));
        }
        let mut score = None;
        if directory {
            match fs::symlink_metadata(path.join("snapshot.json")) {
                Ok(_) => {
                    let file = local(&path, "snapshot.json")?;
                    let bad = || Error::invalid("invalid or incompatible score snapshot");
                    let mut saved: Value =
                        serde_json::from_slice(&fs::read(file)?).map_err(|_| bad())?;
                    if saved.get("version").and_then(Value::as_u64) != Some(1) {
                        return Err(bad());
                    }
                    let doc: toml::Value =
                        serde_json::from_value(saved["score"].take()).map_err(|_| bad())?;
                    let compiled = compiler::compile(&doc)?;
                    let settings = master::parse(doc.get("master"), &compiled)?;
                    if master::output_frames(&compiled, settings.as_ref()) != audio.frames().len() {
                        return Err(bad());
                    }
                    score = Some((compiled, doc));
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(Self {
            audio,
            score,
            tolerance: 1. / 8388608.,
        })
    }

    fn metrics(&self) -> Value {
        super::measure::metrics(&self.audio)
    }
}

fn differs(a: &[[f64; 2]], b: &[[f64; 2]], tolerance: f64) -> bool {
    a.len() != b.len()
        || a.iter()
            .flatten()
            .zip(b.iter().flatten())
            .any(|(x, y)| (x - y).abs() > tolerance)
}

// Use a multiset so simultaneous identical notes are counted independently.
// Names of sections and patterns have no bearing on note identity.
type Note = (u64, u64, u8, u8);
#[derive(Default, PartialEq, Eq, PartialOrd, Ord)]
struct Part {
    notes: BTreeMap<Note, usize>,
    expression: Vec<String>,
    recordings: Vec<String>,
}
type Parts = BTreeMap<String, Part>;

struct Placement<'a> {
    section: &'a Section,
    occurrence: usize,
    parts: Parts,
}

fn placements(score: &Score) -> Vec<Placement<'_>> {
    let mut counts = BTreeMap::new();
    let mut rows: Vec<_> = score
        .sections
        .iter()
        .map(|s| {
            let occurrence = counts.entry(&s.name).or_insert(0);
            *occurrence += 1;
            Placement {
                section: s,
                occurrence: *occurrence,
                parts: Parts::new(),
            }
        })
        .collect();
    for e in &score.events {
        let row = &mut rows[e.section];
        let key = (e.start - row.section.start, e.gate, e.midi, e.velocity);
        let part = row
            .parts
            .entry(score.tracks[e.track].name.clone())
            .or_default();
        *part.notes.entry(key).or_default() += 1;
        part.expression.push(
            json!([
                key,
                e.voice,
                e.target,
                e.instrument,
                e.gain,
                e.chord_size,
                e.automation,
                (!e.automation.is_empty()).then_some(e.beat)
            ])
            .to_string(),
        );
    }
    for r in &score.recordings {
        let row = &mut rows[r.section];
        let part = row
            .parts
            .entry(score.tracks[r.track].name.clone())
            .or_default();
        part.recordings.push(
            json!([
                r.start - row.section.start,
                r.source,
                r.offset,
                r.length,
                r.repeat,
                r.gain
            ])
            .to_string(),
        );
    }
    for part in rows.iter_mut().flat_map(|row| row.parts.values_mut()) {
        part.expression.sort();
        part.recordings.sort();
    }
    rows
}

#[derive(Debug)]
pub(super) struct Pair {
    pub before: Option<usize>,
    pub after: Option<usize>,
    pub ambiguous: bool,
}

// Weighted sequence alignment preserves context across insertions. Equal best
// paths through repeated sections are alternatives, not evidence of a rename.
fn align(left: &[Placement<'_>], right: &[Placement<'_>]) -> Vec<Pair> {
    let mut ids = BTreeMap::new();
    for row in left.iter().chain(right) {
        let n = ids.len();
        ids.entry(&row.parts).or_insert(n);
    }
    let a: Vec<_> = left.iter().map(|r| ids[&r.parts]).collect();
    let b: Vec<_> = right.iter().map(|r| ids[&r.parts]).collect();
    let weight = |i: usize, j: usize| -> u32 {
        let x = left[i].section;
        let y = right[j].section;
        if x.name == y.name {
            8
        } else if x.parents.contains(&y.name) || y.parents.contains(&x.name) {
            5
        } else if a[i] == b[j] {
            3
        } else if x.start == y.start {
            1
        } else {
            0
        }
    };
    let (n, m) = (left.len(), right.len());
    let mut best = vec![vec![0; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            best[i][j] = best[i + 1][j]
                .max(best[i][j + 1])
                .max(weight(i, j) + best[i + 1][j + 1]);
        }
    }
    let mut pairs = Vec::new();
    let mut used = vec![false; m];
    let mut j = 0;
    for i in 0..n {
        let mut matches =
            (j..m).filter(|&k| weight(i, k) > 0 && weight(i, k) + best[i + 1][k + 1] == best[i][j]);
        let after = matches.next();
        let ambiguous =
            after.is_some() && (matches.next().is_some() || best[i + 1][j] == best[i][j]);
        if let Some(k) = after {
            used[k] = true;
            j = k + 1;
        }
        pairs.push(Pair {
            before: Some(i),
            after,
            ambiguous,
        });
    }
    // Resolve moves that cross an otherwise order-preserving alignment.
    for (i, p) in pairs
        .iter_mut()
        .enumerate()
        .filter(|(_, p)| p.after.is_none())
    {
        let mut moved =
            (0..m).filter(|&k| !used[k] && left[i].section.name == right[k].section.name);
        if let Some(k) = moved.next() {
            p.after = Some(k);
            p.ambiguous = moved.next().is_some();
            used[k] = true;
        }
    }
    for (k, matched) in used.into_iter().enumerate() {
        if !matched {
            pairs.push(Pair {
                before: None,
                after: Some(k),
                ambiguous: false,
            });
        }
    }
    pairs
}

fn difference(a: &Part, b: &Part) -> (usize, Vec<Value>) {
    let mut count = 0;
    let mut examples = Vec::new();
    for (&key, &copies) in &a.notes {
        let extra = copies.saturating_sub(b.notes.get(&key).copied().unwrap_or(0));
        count += extra;
        let (frame, gate, midi, velocity) = key;
        for _ in 0..extra.min(8 - examples.len()) {
            examples.push(
                json!({"offset_frames":frame,"gate_frames":gate,"midi":midi,"velocity":velocity}),
            );
        }
    }
    (count, examples)
}

fn label(p: &Placement<'_>, index: usize) -> Value {
    let s = p.section;
    json!({"index":index,"section":s.name,"occurrence":p.occurrence,"parents":s.parents,
        "start_frame":s.start,"end_frame":s.end})
}

fn definition_changes(a: &toml::Value, b: &toml::Value) -> Vec<Value> {
    let mut changes = Vec::new();
    for group in ["tracks", "sections", "patterns", "instruments"] {
        let left = a.get(group).and_then(toml::Value::as_table);
        let right = b.get(group).and_then(toml::Value::as_table);
        let names: BTreeSet<_> = left
            .into_iter()
            .chain(right)
            .flat_map(|t| t.keys())
            .collect();
        for name in names {
            let x = left.and_then(|t| t.get(name));
            let y = right.and_then(|t| t.get(name));
            if x != y {
                let status = if x.is_none() {
                    "added"
                } else if y.is_none() {
                    "removed"
                } else {
                    "changed"
                };
                changes.push(json!({"group":group,"name":name,"status":status}));
            }
        }
    }
    changes
}

struct Scope<'a> {
    section: &'a str,
    occurrence: usize,
    track: &'a str,
    violations: Vec<Value>,
    unknown: Vec<Value>,
}

impl<'a> Scope<'a> {
    fn parse(args: &'a [String]) -> Result<Option<Self>> {
        if args.is_empty() {
            return Ok(None);
        }
        let mut options = BTreeMap::new();
        for pair in args.chunks(2) {
            let [key,value]=pair else{return Err(Error::invalid("missing scope value"))};
            if !matches!(
                key.as_str(),
                "--allow-section" | "--occurrence" | "--allow-track"
            ) || value.trim().is_empty()
                || options.insert(key.as_str(), value.as_str()).is_some()
            {
                return Err(Error::invalid(format!(
                    "invalid or duplicate scope option {key}"
                )));
            }
        }
        let required = |key: &str| {
            options
                .get(key)
                .copied()
                .ok_or_else(|| Error::invalid(format!("missing {key}")))
        };
        Ok(Some(Self {
            section: required("--allow-section")?,
            occurrence: required("--occurrence")?
                .parse::<usize>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(|| Error::invalid("expected positive occurrence"))?,
            track: required("--allow-track")?,
            violations: vec![],
            unknown: vec![],
        }))
    }
    fn report(&self) -> Value {
        let status = if !self.unknown.is_empty() {
            "indeterminate"
        } else if self.violations.is_empty() {
            "passed"
        } else {
            "failed"
        };
        json!({"status":status,"passed":status=="passed",
            "allowed":{"section":self.section,"occurrence":self.occurrence,"track":self.track},
            "violations":self.violations,"unknown":self.unknown})
    }
}

fn compare(before: &Mix, after: &Mix, mut scope: Option<Scope<'_>>) -> Value {
    let old = before.metrics();
    let new = after.metrics();
    let mut delta = json!({});
    for key in [
        "seconds",
        "sample_peak_dbfs",
        "true_peak_dbtp",
        "integrated_lufs",
    ] {
        delta[key] = json!(new[key].as_f64().zip(old[key].as_f64()).map(|(b, a)| b - a));
    }
    let a = before.audio.frames();
    let b = after.audio.frames();
    let mut report = json!({"before":old,"after":new,"delta":delta,
        "audio":{"changed":differs(a,b,before.tolerance),"absolute_tolerance":before.tolerance},
        "structure":null,"performance":null,"ambiguous":null,"sections":null});
    let (Some((score_a,doc_a)),Some((score_b,doc_b)))=(&before.score,&after.score) else {
        if let Some(s)=scope.as_mut(){
            s.unknown.push(json!({"reason":"missing_score_snapshot"}));
            report["scope"]=s.report();
        }
        return report;
    };
    let left = placements(score_a);
    let right = placements(score_b);
    if let Some(s) = scope.as_mut() {
        if !left
            .iter()
            .any(|p| p.section.name == s.section && p.occurrence == s.occurrence)
        {
            s.unknown.push(json!({"reason":"unknown_baseline_section"}));
        }
        if !score_a.tracks.iter().any(|t| t.name == s.track) {
            s.unknown.push(json!({"reason":"unknown_baseline_track"}));
        }
    }
    let mut sections = Vec::new();
    let mut ambiguous = false;
    let mut changed = false;
    let (mut added, mut removed) = (0, 0);
    let empty = Parts::new();
    let silence = Part::default();
    for pair in align(&left, &right) {
        ambiguous |= pair.ambiguous;
        let x = pair.before.map(|i| &left[i]);
        let y = pair.after.map(|i| &right[i]);
        let from = pair.before.map(|i| label(&left[i], i));
        let to = pair.after.map(|i| label(&right[i], i));
        let u = x.map_or(&empty, |r| &r.parts);
        let v = y.map_or(&empty, |r| &r.parts);
        // A position-only alignment is useful for displaying a diff, but cannot
        // authorize replacing an unrelated section with a different performance.
        let uncertain = match (x, y) {
            _ if pair.ambiguous => Some("ambiguous_alignment"),
            (Some(p), Some(q))
                if p.section.name != q.section.name
                    && !p.section.parents.contains(&q.section.name)
                    && !q.section.parents.contains(&p.section.name)
                    && u != v =>
            {
                Some("position_only")
            }
            (None, _) | (_, None) => Some("unmatched_section"),
            _ => None,
        };
        if let (Some(s), Some(reason)) = (scope.as_mut(), uncertain) {
            s.unknown
                .push(json!({"reason":reason,"before":from,"after":to}));
        }
        let mut tracks = json!({});
        for track in u.keys().chain(v.keys()).collect::<BTreeSet<_>>() {
            let previous = u.get(track).unwrap_or(&silence);
            let current = v.get(track).unwrap_or(&silence);
            if previous == current {
                continue;
            }
            changed = true;
            let (plus, added_sample) = difference(current, previous);
            let (minus, removed_sample) = difference(previous, current);
            added += plus;
            removed += minus;
            tracks[track.as_str()] = json!({
                "notes_added":plus,"notes_removed":minus,
                "added_sample":added_sample,"removed_sample":removed_sample,
                "expression_changed":previous.expression!=current.expression,
                "recordings_changed":previous.recordings!=current.recordings,
            });
            if let (Some(s), Some(p), None) = (scope.as_mut(), x, uncertain) {
                if p.section.name != s.section || p.occurrence != s.occurrence || track != s.track {
                    s.violations.push(json!({"before":from,"after":to,"track":track,"changes":tracks[track.as_str()]}));
                }
            }
        }
        let audio_changed = match (x, y) {
            (Some(x), Some(y)) => differs(
                &a[x.section.start as usize..x.section.end as usize],
                &b[y.section.start as usize..y.section.end as usize],
                before.tolerance,
            ),
            _ => true,
        };
        if from != to || u != v || audio_changed || pair.ambiguous {
            let p = y
                .or(x)
                .expect("each section correspondence has at least one side");
            let mut row = json!({"section":p.section.name,"occurrence":p.occurrence,
                "before":from,"after":to,"ambiguous":pair.ambiguous,"audio_changed":audio_changed});
            if u != v {
                row["tracks"] = tracks;
            }
            sections.push(row);
        }
    }
    let definitions = definition_changes(doc_a, doc_b);
    report["structure"] = json!({"changed":doc_a!=doc_b,"definitions":definitions,
        "order_changed":doc_a["project"]["order"]!=doc_b["project"]["order"],
        "project_changed":doc_a.get("project")!=doc_b.get("project"),
        "master_changed":doc_a.get("master")!=doc_b.get("master"),
        "quality_changed":doc_a.get("quality")!=doc_b.get("quality")});
    report["performance"] = json!({"changed":changed,"notes_added":added,"notes_removed":removed});
    report["ambiguous"] = json!(ambiguous);
    report["sections"] = json!(sections);
    if let Some(s) = scope {
        report["scope"] = s.report();
    }
    report
}

pub fn run(args: &[String]) -> Result<()> {
    let [song,flag,baseline,tail @ ..]=args else {return Err(Error::invalid("expected SONG --baseline PATH"))};
    if flag != "--baseline" {
        return Err(Error::invalid("expected --baseline"));
    }
    let scope = Scope::parse(tail)?;
    let before = Mix::baseline(Path::new(baseline))?;
    let after = Mix::render(Path::new(song))?;
    let report = compare(&before, &after, scope);
    writeln!(io::stdout().lock(), "{}", report)?;
    if report["scope"]["passed"] == false {
        return Err(Error::invalid("performance scope failed or indeterminate"));
    }
    Ok(())
}
