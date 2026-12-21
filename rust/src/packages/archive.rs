//! Validate untrusted ZIP names, metadata and decompressed bytes before publishing.
//! No archive entry name is ever joined to a filesystem path.
use super::{bad, checked, field, name, read_table, schema, Table, Value};
use crate::{audio::StereoBuffer, Result};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Cursor, Read},
    path::Path,
};

const TOTAL: u64 = 128 * 1024 * 1024;
const FILE: u64 = 32 * 1024 * 1024;

pub(super) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub(super) fn verify_distribution(path: &Path, expected: &str) -> Result<()> {
    if digest(&read(path, TOTAL)?) != expected {
        return Err(bad(format!("SHA-256 mismatch for {}", path.display())));
    }
    Ok(())
}

pub(crate) fn read(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() > limit {
        return Err(bad(format!("unsafe or oversized file {}", path.display())));
    }
    let mut data = vec![];
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut data)?;
    if data.len() as u64 != meta.len() {
        return Err(bad("file changed during read"));
    }
    Ok(data)
}

pub(super) fn verify_file(path: &Path, hash: &str) -> Result<()> {
    if digest(&read(path, FILE)?) != hash {
        return Err(bad(format!("stored WAV hash mismatch {}", path.display())));
    }
    Ok(())
}

fn safe_component(part: &str) -> bool {
    if part.is_empty()
        || part.starts_with('.')
        || part.ends_with('.')
        || !part
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return false;
    }
    let stem = part.split('.').next().unwrap().to_ascii_uppercase();
    !matches!(stem.as_str(), "CON" | "NUL" | "PRN" | "AUX")
        && !(stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
}

fn unpack(bytes: &[u8], fx: bool) -> Result<BTreeMap<String, Vec<u8>>> {
    let err = |e: zip::result::ZipError| bad(format!("invalid ZIP: {e}"));
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(err)?;
    if zip.len() > 256 {
        return Err(bad("too many ZIP entries"));
    }
    let mut remaining = TOTAL;
    let mut seen = BTreeSet::new();
    let mut files = BTreeMap::new();
    let mut directories = BTreeSet::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(err)?;
        let raw = std::str::from_utf8(entry.name_raw()).map_err(|_| bad("non-UTF8 ZIP entry"))?;
        let dir = raw.ends_with('/');
        let path = raw.strip_suffix('/').unwrap_or(raw).to_owned();
        let key = path.to_ascii_lowercase();
        let kind = entry.unix_mode().unwrap_or(0) & 0o170000;
        if path.len() > 240
            || !path.split('/').all(safe_component)
            || !seen.insert(key.clone())
            || (kind != 0 && kind != if dir { 0o040000 } else { 0o100000 })
        {
            return Err(bad(format!("unsafe, linked or duplicate ZIP entry {path}")));
        }
        for (n, _) in key.match_indices('/') {
            directories.insert(key[..n].to_owned());
        }
        if dir {
            if entry.size() != 0 {
                return Err(bad("nonempty ZIP directory"));
            }
            directories.insert(key);
            continue;
        }
        let limit = match path.as_str() {
            "manifest.toml" => 65536,
            "plugin.bin" if fx => FILE,
            _ if !fx && path.ends_with(".wav") => FILE,
            _ => return Err(bad(format!("unsupported ZIP entry {path}"))),
        }
        .min(remaining);
        let size = entry.size();
        if size > limit {
            return Err(bad("ZIP expansion exceeds limit"));
        }
        let mut data = vec![];
        entry.by_ref().take(size + 1).read_to_end(&mut data)?;
        if data.len() as u64 != size {
            return Err(bad("incorrect ZIP size"));
        }
        remaining -= size;
        files.insert(path, data);
    }
    if files
        .keys()
        .any(|k| directories.contains(&k.to_ascii_lowercase()))
    {
        return Err(bad("conflicting ZIP paths"));
    }
    Ok(files)
}

pub(super) fn stage(
    path: &Path,
    dir: &Path,
    id: &str,
    version: &str,
    expected: Option<&str>,
) -> Result<Table> {
    let bytes = read(path, TOTAL)?;
    let hash = digest(&bytes);
    if expected.is_some_and(|h| h != hash) {
        return Err(bad(format!("SHA-256 mismatch for {id}@{version}")));
    }
    let fx = id.starts_with("fx/");
    let mut files = unpack(&bytes, fx)?;
    let manifest = read_table(
        &files
            .remove("manifest.toml")
            .ok_or_else(|| bad("missing manifest.toml"))?,
    )?;
    if fx {
        let payload = files
            .remove("plugin.bin")
            .ok_or_else(|| bad("missing plugin.bin"))?;
        return super::fx::stage(manifest, dir, id, version, hash, &payload);
    }
    schema(
        &manifest,
        &["schema", "kind", "id", "version", "license", "assets"],
    )?;
    if field(&manifest, "kind")? != "sample"
        || field(&manifest, "id")? != id
        || field(&manifest, "version")? != version
    {
        return Err(bad("incorrect manifest identity"));
    }
    let license = field(&manifest, "license")?;
    let assets = checked(&manifest, "assets")?;
    if assets.is_empty() {
        return Err(bad("empty sample package"));
    }
    fs::create_dir(dir)?;
    let mut hashes = Table::new();
    let mut used = BTreeSet::new();
    for (key, v) in assets {
        let file = v
            .as_str()
            .filter(|_| name(key))
            .ok_or_else(|| bad("invalid asset"))?;
        let data = files
            .get(file)
            .ok_or_else(|| bad(format!("missing WAV {file}")))?;
        used.insert(file);
        let sha = digest(data);
        let dest = dir.join(format!("{sha}.wav"));
        if !dest.try_exists()? {
            fs::write(&dest, data)?;
            if StereoBuffer::read_wav(&dest)?.sample_rate().get() != 44100 {
                return Err(bad("expected 44100 Hz WAV"));
            }
        }
        hashes.insert(key.clone(), Value::String(sha));
    }
    if used.len() != files.len() {
        return Err(bad("undeclared WAV in package"));
    }
    let mut row = Table::new();
    for (k, v) in [
        ("version", version),
        ("license", license),
        ("source", &super::filename(id, version)),
        ("sha256", &hash),
    ] {
        row.insert(k.into(), Value::String(v.to_owned()));
    }
    row.insert("assets".into(), Value::Table(hashes));
    Ok(row)
}
