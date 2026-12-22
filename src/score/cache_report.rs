//! Read-only inventory of completed, checksum-valid stems in one project.
use super::{cache_key, Project};
use crate::{Error, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read},
    path::Path,
};

/// Verify v1 without allocating a full stem or following directory entries.
fn verify(path: &Path, key: &str) -> io::Result<Option<u64>> {
    let metadata = path.symlink_metadata()?;
    let bytes = metadata.len();
    if !metadata.is_file() || bytes < 48 || bytes % 16 != 0 || path.canonicalize()? != path {
        return Ok(None);
    }
    let mut file = File::open(path)?;
    let mut hash = Sha256::new_with_prefix(key.as_bytes());
    let mut remaining = bytes - 32;
    let mut buf = [0; 16384];
    while remaining > 0 {
        let n = remaining.min(buf.len() as u64) as usize;
        file.read_exact(&mut buf[..n])?;
        hash.update(&buf[..n]);
        remaining -= n as u64;
    }
    let mut checksum = [0; 32];
    file.read_exact(&mut checksum)?;
    Ok((hash.finalize()[..] == checksum && file.metadata()?.len() == bytes).then_some(bytes))
}

fn key(name: &str) -> Option<&str> {
    let s = name.strip_suffix(".pcm")?;
    (s.len() == 64 && s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))).then_some(s)
}

#[derive(Default)]
struct Inventory {
    entries: BTreeMap<String, u64>,
    skipped: usize,
}

fn inventory(root: &Path) -> Result<Inventory> {
    let mut report = Inventory::default();
    let mut dir = root.to_owned();
    for part in [".score-build", "stems-v1"] {
        dir.push(part);
        let metadata = match dir.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(report),
            result => result?,
        };
        if !metadata.is_dir() || dir.canonicalize()? != dir {
            return Err(Error::invalid("unsafe track cache directory"));
        }
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(k) = name.to_str().and_then(key) {
            if let Ok(Some(bytes)) = verify(&entry.path(), k) {
                report.entries.insert(k.to_owned(), bytes);
                continue;
            }
        }
        report.skipped += 1;
    }
    Ok(report)
}

pub fn run(args: &[String]) -> Result<Value> {
    let (song, dry_run) = match args {
        [cmd, song] if cmd == "stats" => (song, false),
        [cmd, song, flag] if cmd == "prune" && flag == "--dry-run" => (song, true),
        _ => {
            return Err(Error::invalid(
                "expected cache stats SONG or cache prune SONG --dry-run",
            ))
        }
    };
    let project = Project::open(song.as_ref())?;
    let live = (0..project.score.tracks.len())
        .map(|index| cache_key::track(&project, index))
        .collect::<Result<BTreeSet<_>>>()?;
    let report = inventory(&project.root)?;
    let mut total = 0u64;
    let mut reclaimable = 0u64;
    let mut candidates = Vec::new();
    for (key, bytes) in &report.entries {
        total += bytes;
        if !live.contains(key) {
            reclaimable += bytes;
            candidates.push(json!({"file":format!("{key}.pcm"),"bytes":bytes}));
        }
    }
    let mut summary = json!({
        "directory": ".score-build/stems-v1",
        "count": report.entries.len(),
        "bytes": total,
        "skipped": report.skipped,
        "candidate_count": candidates.len(),
        "reclaimable_bytes": reclaimable
    });
    if dry_run {
        summary["dry_run"] = json!(true);
        summary["candidates"] = Value::Array(candidates);
    }
    Ok(summary)
}
