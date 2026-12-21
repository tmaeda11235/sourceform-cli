//! Locked, local-only sample and FX packages. Score loading never reads a distribution ZIP.
mod archive;
mod fx;
pub(crate) mod settings;
mod sync;
#[cfg(all(windows, target_arch = "x86_64", not(feature = "basic-release")))]
mod trust;
use crate::{Error, Result};
pub(crate) use archive::read;
use std::{
    collections::BTreeMap,
    env,
    path::{Path, PathBuf},
};
pub use sync::run;
use toml::{value::Table, Value};

fn bad(message: impl Into<String>) -> Error {
    Error::invalid(message)
}
fn read_table(bytes: &[u8]) -> Result<Table> {
    let doc = std::str::from_utf8(bytes)
        .map_err(|_| bad("expected UTF-8 TOML"))?
        .parse::<Value>()
        .map_err(|e| bad(e.to_string()))?;
    match doc {
        Value::Table(t) => Ok(t),
        _ => Err(bad("expected TOML table")),
    }
}
fn checked<'a>(t: &'a Table, k: &str) -> Result<&'a Table> {
    t.get(k)
        .and_then(Value::as_table)
        .ok_or_else(|| bad(format!("expected table {k}")))
}
fn field<'a>(t: &'a Table, k: &str) -> Result<&'a str> {
    t.get(k)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| bad(format!("expected {k}")))
}
fn keys(t: &Table, allowed: &[&str]) -> Result<()> {
    if let Some(k) = t.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(bad(format!("unknown package field {k}")));
    }
    Ok(())
}
fn schema(t: &Table, allowed: &[&str]) -> Result<()> {
    keys(t, allowed)?;
    if t.get("schema").and_then(Value::as_integer) != Some(1) {
        return Err(bad("expected package schema = 1"));
    }
    Ok(())
}
fn name(s: &str) -> bool {
    (1..=80).contains(&s.chars().count())
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
}
fn identity(id: &str, version: &str) -> Result<()> {
    if !id
        .strip_prefix("sample/")
        .or_else(|| id.strip_prefix("fx/"))
        .is_some_and(|s| name(s) && s.bytes().all(|c| !c.is_ascii_uppercase() && c.is_ascii()))
        || version.split('.').count() != 3
        || !version
            .split('.')
            .all(|s| s.parse::<u32>().is_ok_and(|x| x.to_string() == s))
    {
        return Err(bad(format!(
            "expected sample/name@x.y.z or fx/name@x.y.z, got {id}@{version}"
        )));
    }
    Ok(())
}
fn filename(id: &str, version: &str) -> String {
    match id.strip_prefix("fx/") {
        Some(name) => format!("fx.{name}-{version}.zip"),
        None => format!("{}-{version}.zip", &id[7..]),
    }
}
fn hash(s: &str) -> Result<&str> {
    if s.len() != 64
        || !s
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        return Err(bad("invalid SHA-256"));
    }
    Ok(s)
}
fn exists(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(m) if m.is_symlink() => Err(bad(format!("linked path {}", path.display()))),
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
fn store() -> Result<PathBuf> {
    let path = env::var_os("DAW_STORE")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os(if cfg!(windows) {
                "LOCALAPPDATA"
            } else {
                "HOME"
            })
            .map(|s| PathBuf::from(s).join(".headless-daw").join("samples"))
        })
        .ok_or_else(|| bad("set DAW_STORE to an absolute directory"))?;
    if !path.is_absolute() {
        return Err(bad("DAW_STORE must be absolute"));
    }
    if exists(&path)? && !path.is_dir() {
        return Err(bad("invalid store"));
    }
    Ok(path)
}

#[derive(Default)]
struct Config {
    dependencies: Table,
    samples: Table,
    packages: Table,
}
impl Config {
    fn load(root: &Path) -> Result<Self> {
        let mut cfg = Self::default();
        let config = root.join("daw.toml");
        let lock = root.join("daw.lock");
        if exists(&config)? {
            let t = read_table(&archive::read(&config, 1024 * 1024)?)?;
            schema(&t, &["schema", "dependencies", "samples"])?;
            if t.contains_key("dependencies") {
                cfg.dependencies = checked(&t, "dependencies")?.clone();
            }
            if t.contains_key("samples") {
                cfg.samples = checked(&t, "samples")?.clone();
            }
        }
        if exists(&lock)? {
            let t = read_table(&archive::read(&lock, 1024 * 1024)?)?;
            schema(&t, &["schema", "packages"])?;
            cfg.packages = checked(&t, "packages")?.clone();
        }
        Ok(cfg)
    }
    fn validate(&self) -> Result<()> {
        for id in self.dependencies.keys() {
            let version = field(&self.dependencies, id)?;
            identity(id, version)?;
            let row = checked(&self.packages, id)
                .map_err(|_| bad(format!("daw.lock missing {id}@{version}")))?;

            if field(row, "version")? != version || field(row, "source")? != filename(id, version) {
                return Err(bad(format!("daw.lock mismatch for {id}@{version}")));
            }
            hash(field(row, "sha256")?)?;
            field(row, "license")?;
            if id.starts_with("fx/") {
                fx::validate(row)?;
                continue;
            }
            keys(row, &["source", "sha256", "assets", "version", "license"])?;
            let assets = checked(row, "assets")?;
            if assets.is_empty() {
                return Err(bad("empty locked package"));
            }
            for key in assets.keys() {
                if !name(key) {
                    return Err(bad("invalid asset name"));
                }
                hash(field(assets, key)?)?;
            }
        }
        if self.dependencies.len() != self.packages.len() {
            return Err(bad("daw.lock contains undeclared package"));
        }
        Ok(())
    }

    fn resolve(
        &self,
        root: &Path,
        store: &Path,
        staged: &BTreeMap<String, PathBuf>,
    ) -> Result<BTreeMap<String, PathBuf>> {
        self.validate()?;
        let mut aliases = BTreeMap::new();
        let mut folders = BTreeMap::new();
        for id in self.dependencies.keys() {
            let row = checked(&self.packages, id)?;
            let sha = field(row, "sha256")?;
            let key = fx::store_key(id, sha);
            let dir = staged
                .get(&key)
                .cloned()
                .unwrap_or_else(|| store.join(&key));
            let version = field(row, "version")?;
            let refs = self
                .samples
                .iter()
                .filter(|(_, v)| v.get("package").and_then(Value::as_str) == Some(id.as_str()))
                .map(|(k, _)| format!("samples.{k}"))
                .collect::<Vec<_>>()
                .join(", ");
            let verify = || -> Result<()> {
                if !exists(&dir)? || !dir.is_dir() {
                    return Err(bad("missing package"));
                }
                if read_table(&archive::read(&dir.join("package.toml"), 1024 * 1024)?)? != *row {
                    return Err(bad("stored package metadata differs from daw.lock"));
                }
                if id.starts_with("fx/") {
                    return fx::verify(&dir, row);
                }
                let assets = checked(row, "assets")?;
                let mut verified = std::collections::BTreeSet::new();
                for key in assets.keys() {
                    let sha = field(assets, key)?;
                    if verified.insert(sha) {
                        archive::verify_file(&dir.join(format!("{sha}.wav")), sha)?;
                    }
                }
                Ok(())
            };
            verify()
                .map_err(|e| bad(format!("{id}@{version} daw.toml dependencies {refs}: {e}")))?;
            if id.starts_with("sample/") {
                folders.insert(id.as_str(), dir);
            }
        }
        for alias in self.samples.keys() {
            let binding = checked(&self.samples, alias)?;
            keys(binding, &["package", "asset"])?;
            let id = field(binding, "package")?;
            let key = field(binding, "asset")?;
            let dir = folders
                .get(id)
                .ok_or_else(|| bad(format!("undeclared package {id} at samples.{alias}")))?;
            let version = field(&self.dependencies, id)?;
            let assets = checked(checked(&self.packages, id)?, "assets")?;
            let sha = field(assets, key).map_err(|_| {
                bad(format!(
                    "missing {id}@{version} asset {key} at samples.{alias}"
                ))
            })?;
            if !name(alias) || exists(&root.join(format!("{alias}.wav")))? {
                return Err(bad(format!(
                    "invalid or conflicting WAV alias samples.{alias}"
                )));
            }
            aliases.insert(alias.clone(), dir.join(format!("{sha}.wav")));
        }
        Ok(aliases)
    }
}

pub(crate) fn resolve(root: &Path, song: &Path) -> Result<(BTreeMap<String, PathBuf>, Table)> {
    let result = || {
        let cfg = Config::load(root)?;
        if cfg.dependencies.is_empty() && cfg.packages.is_empty() && cfg.samples.is_empty() {
            return Ok((BTreeMap::new(), Table::new()));
        }
        Ok::<_, Error>((
            cfg.resolve(root, &store()?, &BTreeMap::new())?,
            cfg.packages,
        ))
    };
    result().map_err(|e| {
        bad(format!(
            "{e}; restore with daw sync --locked --from ./packs --project \"{}\"",
            song.display()
        ))
    })
}
