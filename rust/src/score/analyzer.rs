//! Compare one named time window without writing a render or modifying the score.
use super::{meters, notes::Selection, Project};
use crate::{Error, Result};
use serde_json::{json, Value};
use std::io::{self, Write};
use std::path::Path;

fn selection(project: &Project, flags: &[String]) -> Result<Selection> {
    let mut selected = Selection::resolve(&project.score, flags)?;
    if selected.ranges.len() != 1 {
        return Err(Error::invalid("specify --occurrence for repeated sections"));
    }
    // Return every selected channel, including the mix, in a single report.
    selected.limit = selected.tracks.len() + 1;
    Ok(selected)
}

fn delta(old: &Value, new: &Value, field: &str) -> Option<f64> {
    Some(new[field].as_f64()? - old[field].as_f64()?)
}

pub fn compare(before: &Path, after: &Path, flags: &[String]) -> Result<Value> {
    let mut name = None;
    for pair in flags.chunks(2) {
        match pair[0].as_str() {
            "--section" => name = pair.get(1),
            "--occurrence" | "--track" => {}
            _ => return Err(Error::invalid("unsupported analyzer option")),
        }
    }
    let name = name.ok_or_else(|| Error::invalid("expected --section NAME"))?;
    let a = Project::open(before)?;
    let b = Project::open(after)?;
    let left = selection(&a, flags)?;
    let right = selection(&b, flags)?;
    let count = |p: &Project| p.score.sections.iter().filter(|s| &s.name == name).count();
    if a.score.bpm != b.score.bpm
        || a.score.beats_per_bar != b.score.beats_per_bar
        || left.ranges != right.ranges
        || count(&a) != count(&b)
    {
        return Err(Error::invalid("section timing or repetition changed"));
    }
    let old = meters::report(&a, &left)?;
    let new = meters::report(&b, &right)?;
    let rows = old["items"].as_array().unwrap();
    let others = new["items"].as_array().unwrap();
    let mismatch = || Error::invalid("track set changed, select common tracks with --track");
    if rows.len() != others.len() {
        return Err(mismatch());
    }
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let next = others
            .iter()
            .find(|v| v["kind"] == row["kind"] && v["track"] == row["track"])
            .ok_or_else(mismatch)?;
        items.push(json!({
            "before": row, "after": next,
            "delta": {
                "peak": delta(row, next, "peak"),
                "rms": delta(row, next, "rms"),
                "peak_db": delta(row, next, "peak_dbfs"),
                "rms_db": delta(row, next, "rms_dbfs")
            }
        }));
    }
    Ok(json!({
        "section": name, "sample_rate": old["sample_rate"],
        "track_point": old["track_point"], "mix_point": old["mix_point"],
        "items": items
    }))
}

pub fn run(args: &[String]) -> Result<()> {
    if args.len() < 2 {
        return Err(Error::invalid("expected BEFORE AFTER --section NAME"));
    }
    let report = compare(Path::new(&args[0]), Path::new(&args[1]), &args[2..])?;
    writeln!(io::stdout().lock(), "{report}")?;
    Ok(())
}
