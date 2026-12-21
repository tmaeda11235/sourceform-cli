//! Navigation over validated definitions and compiled section occurrences.
//! Keep direct references separate from inherited placements, including rests.
use super::{ClipSource, Project, Section};
use crate::{Error, Result};
use serde_json::{json, Value as Json};
use std::{
    collections::BTreeMap,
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

fn location(p: &Project, group: &str, name: &str) -> Json {
    let file = p
        .definitions
        .get(&(group.into(), name.into()))
        .and_then(|f| f.file_name())
        .and_then(|s| s.to_str());
    let path = if name.is_empty() {
        group.to_owned()
    } else {
        format!("{group}.{}", key(name))
    };
    json!({"file":file,"path":path})
}

struct Placement<'a> {
    owner: &'a str,
    track: &'a str,
    pattern: Option<&'a str>,
    clip: Option<&'a Value>,
    path: String,
}

// Direct references include unused sections. Never expand inheritance here.
fn direct_placements<'a>(p: &'a Project, owner: &'a str) -> Vec<Placement<'a>> {
    let doc = &p.doc["sections"][owner];
    let mut rows = vec![];
    if let Some(parts) = doc.get("parts").and_then(Value::as_table) {
        for (track, ids) in parts {
            for (i, id) in ids.as_array().unwrap().iter().enumerate() {
                rows.push(Placement {
                    owner,
                    track,
                    pattern: id.as_str(),
                    clip: None,
                    path: format!("sections.{}.parts.{}[{i}]", key(owner), key(track)),
                });
            }
        }
    }
    for group in ["clips", "audio"] {
        if let Some(list) = doc.get(group) {
            for (i, c) in list.as_array().unwrap().iter().enumerate() {
                rows.push(Placement {
                    owner,
                    track: c["track"].as_str().unwrap(),
                    pattern: c.get("pattern").and_then(Value::as_str),
                    clip: Some(c),
                    path: format!("sections.{}.{group}[{i}]", key(owner)),
                });
            }
        }
    }
    rows
}
impl Placement<'_> {
    fn reference(&self, p: &Project) -> Json {
        let mut row = location(p, "sections", self.owner);
        row["path"] = json!(self.path);
        row["section"] = json!(self.owner);
        row["track"] = json!(self.track);
        if let Some(id) = self.pattern {
            row["pattern"] = json!(id);
        } else if let Some(c) = self.clip {
            row["audio"] = json!(c["source"]);
        }
        row
    }
}

fn chain(s: &Section) -> impl Iterator<Item = &str> {
    std::iter::once(s.name.as_str()).chain(s.parents.iter().map(String::as_str))
}

fn section_row(
    p: &Project,
    index: usize,
    occurrence: usize,
    summary: bool,
    definitions: &mut Json,
) -> Result<Json> {
    let s = &p.score.sections[index];
    let meter = p.score.beats_per_bar as f64;
    let mut row = location(p, "sections", &s.name);
    let mut tracks = json!({});
    row["name"] = json!(s.name);
    row["occurrence"] = json!(occurrence);
    row["order_index"] = json!(index);
    row["start_bar"] = json!(s.start_beat / p.score.beats_per_bar + 1);
    row["end_bar"] = json!(s.end_beat / p.score.beats_per_bar);
    row["start_beat"] = json!(s.start_beat);
    row["end_beat"] = json!(s.end_beat);
    row["start_frame"] = json!(s.start);
    row["end_frame"] = json!(s.end);
    row["parents"] = json!(s.parents);
    if let Some(parent) = s.parents.first() {
        row["extends"] = json!(parent);
    }

    if summary {
        let mut counts = BTreeMap::new();
        for item in &s.clips {
            *counts
                .entry(&p.score.tracks[item.track].name)
                .or_insert(0usize) += 1;
        }
        row["track_counts"] = json!(counts);
        return Ok(row);
    }
    for name in chain(s) {
        definitions["sections"][name] = location(p, "sections", name);
    }

    for item in &s.clips {
        let track = p.score.tracks[item.track].name.as_str();
        definitions["tracks"][track] = location(p, "tracks", track);
        let entries = tracks
            .as_object_mut()
            .unwrap()
            .entry(track)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .unwrap();
        let mut info = location(p, "sections", &item.owner);
        info["track"] = json!(track);
        info["repeat"] = json!(item.repeat);
        let owner = key(&item.owner);
        let n = item.source_index;
        info["section"] = json!(s.name);
        info["occurrence"] = json!(occurrence);
        info["clip_index"] = json!(entries.len());
        match &item.source {
            ClipSource::Pattern {
                name,
                transpose,
                part,
            } => {
                let id = name.as_str();
                info["pattern"] = json!(id);
                if *part {
                    info["path"] = json!(format!("sections.{owner}.parts.{}[{n}]", key(track)));
                } else {
                    info["path"] = json!(format!("sections.{owner}.clips[{n}]"));
                    info["transpose"] = json!(transpose);
                    info["gain"] = json!(item.gain);
                }
                let pat = &p.doc["patterns"][id];
                let def = location(p, "patterns", id);
                definitions["patterns"][id] = def.clone();
                info["definition"] = def;
                for field in ["instrument", "voice", "target"] {
                    if let Some(v) = pat.get(field).and_then(Value::as_str) {
                        info[field] = json!(v);
                        if field != "voice" {
                            definitions["instruments"][v] = location(p, "instruments", v);
                            if let Some(source) = p.exciter(v) {
                                definitions["instruments"][source] =
                                    location(p, "instruments", source);
                            }
                        }
                    }
                }
            }
            ClipSource::Recording(i) => {
                let rec = &p.score.recordings[*i];
                info["path"] = json!(format!("sections.{owner}.audio[{n}]"));
                info["audio"] = json!(rec.source);
                info["offset_seconds"] = json!(rec.offset as f64 / 44100.);
                info["duration_seconds"] = json!(rec.length.map(|x| x as f64 / 44100.));
                info["gain"] = json!(item.gain);
            }
        }
        let (a, b, first, last) = (item.start_beat, item.end_beat, item.start, item.end);
        info["start_beat"] = json!(a);
        info["end_beat"] = json!(b);
        info["start_frame"] = json!(first);
        info["end_frame"] = json!(last);
        info["start_bar"] = json!((a / meter).floor() as u64 + 1);
        info["end_bar"] = json!(((b / meter) - 1e-10).ceil() as u64);
        entries.push(info);
    }
    row["tracks"] = tracks;
    Ok(row)
}

pub fn inspect(
    p: &Project,
    section: Option<&str>,
    occurrence: Option<usize>,
    summary: bool,
    all: bool,
) -> Result<Json> {
    if (section.is_none() && occurrence.is_some()) || (summary && all) {
        return Err(Error::invalid(
            "--occurrence requires --section; choose either --summary or --definitions",
        ));
    }
    let mut counts = BTreeMap::new();
    let mut defs = json!({});
    let mut sections = vec![];
    for (i, s) in p.score.sections.iter().enumerate() {
        let count = counts.entry(&s.name).or_insert(0usize);
        *count += 1;
        if section.is_some_and(|n| n != s.name) || occurrence.is_some_and(|n| n != *count) {
            continue;
        }
        sections.push(section_row(p, i, *count, summary, &mut defs)?);
    }
    if sections.is_empty() {
        return Err(Error::invalid("no matching section occurrence"));
    }
    if all {
        for (group, name) in p.definitions.keys().filter(|(_, n)| !n.is_empty()) {
            defs[group.as_str()][name.as_str()] = location(p, group, name);
        }
    }
    let mut result = json!({"beats_per_bar":p.score.beats_per_bar,"sections":sections});
    if !summary {
        result["definitions"] = defs;
    }
    Ok(result)
}

pub fn references(p: &Project, kind: &str, name: &str) -> Result<Json> {
    let group = format!("{kind}s");
    if !matches!(kind, "section" | "track" | "instrument" | "pattern")
        || !p.definitions.contains_key(&(group.clone(), name.into()))
    {
        return Err(Error::invalid(format!("unknown {kind} {name}")));
    }
    let mut direct = vec![];
    if kind == "section" {
        for (i, _) in p
            .score
            .sections
            .iter()
            .enumerate()
            .filter(|(_, s)| s.name == name)
        {
            let mut r = location(p, "project", "");
            r["path"] = json!(format!("project.order[{i}]"));
            r["order_index"] = json!(i);
            direct.push(r);
        }
    }
    if kind == "instrument" {
        if let Some(patches) = p.bank.get("instruments").and_then(Value::as_table) {
            for id in patches.keys().filter(|id| p.exciter(id) == Some(name)) {
                let mut r = location(p, "instruments", id);
                r["path"] = json!(format!("instruments.{}.exciter.source", key(id)));
                r["instrument"] = json!(name);
                direct.push(r);
            }
        }
        if let Some(patterns) = p.doc.get("patterns").and_then(Value::as_table) {
            for (id, pat) in patterns {
                for field in ["instrument", "target"] {
                    if pat.get(field).and_then(Value::as_str) != Some(name) {
                        continue;
                    }
                    let mut r = location(p, "patterns", id);
                    r["path"] = json!(format!("patterns.{}.{field}", key(id)));
                    r["pattern"] = json!(id);
                    r["instrument"] = json!(name);
                    direct.push(r);
                }
            }
        }
    } else {
        for (id, doc) in p.doc["sections"].as_table().unwrap() {
            if kind == "section" {
                if doc.get("extends").and_then(Value::as_str) == Some(name) {
                    let mut r = location(p, "sections", id);
                    r["path"] = json!(format!("sections.{}.extends", key(id)));
                    r["derived"] = json!(id);
                    direct.push(r);
                }
            } else {
                for item in direct_placements(p, id) {
                    if (kind == "track" && item.track == name)
                        || (kind == "pattern" && item.pattern == Some(name))
                    {
                        direct.push(item.reference(p));
                    }
                }
            }
        }
    }
    let mut uses = vec![];
    let mut counts = BTreeMap::new();
    for (i, s) in p.score.sections.iter().enumerate() {
        let count = counts.entry(&s.name).or_insert(0usize);
        *count += 1;
        if kind == "section" && s.name != name {
            continue;
        }
        let mut row = section_row(p, i, *count, false, &mut json!({}))?;
        if kind == "section" {
            uses.push(row);
        } else {
            for list in row["tracks"].as_object_mut().unwrap().values_mut() {
                for info in list.as_array_mut().unwrap() {
                    if info[kind] == name
                        || (kind == "instrument"
                            && (info["target"] == name
                                || ["instrument", "target"].iter().any(|&field| {
                                    info[field].as_str().and_then(|id| p.exciter(id)) == Some(name)
                                })))
                    {
                        uses.push(info.take());
                    }
                }
            }
        }
    }
    Ok(
        json!({"kind":kind,"name":name,"definition":location(p,&group,name),"references":direct,"uses":uses}),
    )
}

fn print(result: Json) -> Result<()> {
    writeln!(io::stdout().lock(), "{result}")?;
    Ok(())
}

pub fn run(args: &[String]) -> Result<()> {
    let Some((file,flags))=args.split_first() else {return Err(Error::invalid("expected SONG.toml"))};
    let (mut section, mut occurrence, mut summary, mut all) = (None, None, false, false);
    let mut flags = flags.iter();
    while let Some(flag) = flags.next() {
        match flag.as_str() {
            "--section" if section.is_none() => {
                section = Some(
                    flags
                        .next()
                        .ok_or_else(|| Error::invalid("expected section"))?
                        .as_str(),
                )
            }
            "--occurrence" if occurrence.is_none() => {
                occurrence = Some(
                    flags
                        .next()
                        .and_then(|s| s.parse().ok())
                        .filter(|n| *n > 0)
                        .ok_or_else(|| Error::invalid("expected positive occurrence"))?,
                )
            }
            "--summary" if !summary => summary = true,
            "--definitions" if !all => all = true,
            _ => {
                return Err(Error::invalid(format!(
                    "unknown or duplicate option {flag}"
                )))
            }
        }
    }
    print(inspect(
        &Project::open(Path::new(file))?,
        section,
        occurrence,
        summary,
        all,
    )?)
}

pub fn refs(args: &[String]) -> Result<()> {
    let [file,flag,name]=args else{return Err(Error::invalid("expected SONG.toml --section|--track|--pattern|--instrument NAME"))};
    let kind = flag
        .strip_prefix("--")
        .ok_or_else(|| Error::invalid("expected reference option"))?;
    print(references(&Project::open(Path::new(file))?, kind, name)?)
}
