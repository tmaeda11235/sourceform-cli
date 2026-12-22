//! Staging and validating FX data never runs it or changes local decisions.
use super::{archive, bad, exists, field, hash, keys, read_table, Table, Value};
use crate::Result;
use std::{env::consts, fs, path::Path};

const MAX: u64 = 32 * 1024 * 1024;

pub(super) fn validate(row: &Table) -> Result<()> {
    keys(
        row,
        &[
            "source",
            "sha256",
            "version",
            "publisher",
            "origin",
            "license",
            "os",
            "arch",
            "sdk",
            "host",
            "payload_sha256",
            "dependencies",
            "input",
            "parameters",
            "presets",
        ],
    )?;
    if row.contains_key("input")
        && (field(row, "input")? != "notes" || !row.contains_key("parameters"))
    {
        return Err(bad("expected input=notes with instrument parameters"));
    }
    super::settings::validate(row)?;
    for key in ["publisher", "origin", "license"] {
        let value = field(row, key)?;
        if value.trim() != value || value.chars().any(char::is_control) {
            return Err(bad(format!("invalid FX {key}")));
        }
    }
    hash(field(row, "payload_sha256")?)?;
    for (key, supported) in [
        ("os", consts::OS),
        ("arch", consts::ARCH),
        ("host", env!("CARGO_PKG_VERSION")),
        ("sdk", "0.1.0"),
    ] {
        if field(row, key)? != supported {
            return Err(bad(format!("unsupported FX {key}: expected {supported}")));
        }
    }
    if !row
        .get("dependencies")
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty)
    {
        return Err(bad("expected dependencies = [] for a standalone FX"));
    }
    Ok(())
}

pub(super) fn stage(
    mut row: Table,
    dir: &Path,
    id: &str,
    version: &str,
    sha: String,
    payload: &[u8],
) -> Result<Table> {
    if row.remove("schema") != Some(Value::Integer(1))
        || row.remove("kind") != Some(Value::String("fx".into()))
        || row.remove("id") != Some(Value::String(id.into()))
        || field(&row, "version")? != version
        || row.contains_key("source")
        || row.contains_key("sha256")
    {
        return Err(bad("incorrect FX manifest identity"));
    }
    validate(&row)?;
    if payload.is_empty() || archive::digest(payload) != field(&row, "payload_sha256")? {
        return Err(bad("FX payload SHA-256 mismatch"));
    }
    row.insert("source".into(), Value::String(super::filename(id, version)));
    row.insert("sha256".into(), Value::String(sha));
    fs::create_dir(dir)?;
    fs::write(dir.join("plugin.bin"), payload)?;
    Ok(row)
}

pub(super) fn verify(dir: &Path, row: &Table) -> Result<()> {
    let bytes = archive::read(&dir.join("plugin.bin"), MAX)?;
    if bytes.is_empty() || archive::digest(&bytes) != field(row, "payload_sha256")? {
        return Err(bad("stored FX payload SHA-256 mismatch"));
    }
    Ok(())
}

pub(super) fn store_key(id: &str, sha: &str) -> String {
    match id.strip_prefix("fx/") {
        Some(name) => format!("fx.{name}.{sha}"),
        None => sha.to_owned(),
    }
}

pub(super) fn check_origin(id: &str, previous: &Table, row: &Table) -> Result<()> {
    for k in ["publisher", "origin"] {
        if field(previous, k)? != field(row, k)? {
            return Err(bad(format!("FX ID collision for {id}: different {k}")));
        }
    }
    if field(previous, "version")? == field(row, "version")? && previous != row {
        return Err(bad(format!(
            "FX same-version replacement for {id}: SHA-256 or metadata mismatch"
        )));
    }
    Ok(())
}

// Compare only stored versions of the same ID. A fresh song has no lock yet.
pub(super) fn check_store(store: &Path, packages: &Table) -> Result<()> {
    for (id, value) in packages.iter().filter(|(id, _)| id.starts_with("fx/")) {
        let row = value.as_table().ok_or_else(|| bad("invalid FX lock"))?;
        let prefix = store_key(id, "");
        for entry in fs::read_dir(store)? {
            let entry = entry?;
            let filename = entry.file_name();
            let Some(sha)=filename.to_str().and_then(|s|s.strip_prefix(&prefix)) else {continue};
            hash(sha)?;
            let dir = entry.path();
            if !exists(&dir)? || !dir.is_dir() {
                return Err(bad("invalid FX store entry"));
            }
            let previous = read_table(&archive::read(&dir.join("package.toml"), 1024 * 1024)?)?;
            if field(&previous, "sha256")? != sha {
                return Err(bad("stored FX identity mismatch"));
            }
            check_origin(id, &previous, row)?;
        }
    }
    Ok(())
}
