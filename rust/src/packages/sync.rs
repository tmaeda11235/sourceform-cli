use super::{
    archive, bad, checked, exists, field, filename, fx, identity, store, Config, Table, Value,
};
use crate::Result;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

struct Temp(PathBuf);
impl Temp {
    fn new(base: &Path) -> Result<Self> {
        let path = base.join(format!(".daw-stage-{}", std::process::id()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn encode(table: Table) -> Result<String> {
    let text = toml::to_string(&Value::Table(table)).map_err(|e| bad(e.to_string()))?;
    if text.len() > 1024 * 1024 {
        return Err(bad("package metadata too large"));
    }
    Ok(text)
}

fn document(tables: &[(&str, &Table)]) -> Result<String> {
    let mut doc = Table::new();
    doc.insert("schema".into(), Value::Integer(1));
    for (key, t) in tables {
        doc.insert((*key).into(), Value::Table((*t).clone()));
    }
    encode(doc)
}

/// Stage both project files on their destination volume. If the second
/// replacement fails, restore the previous lock from the staged copy.
fn save(root: &Path, cfg: &Config) -> Result<()> {
    let tmp = Temp::new(root)?;
    let declaration = root.join("daw.toml");
    let lock = root.join("daw.lock");
    let next = tmp.0.join("daw.toml");
    let next_lock = tmp.0.join("daw.lock");
    let old = tmp.0.join("old.lock");
    fs::write(
        &next,
        document(&[
            ("dependencies", &cfg.dependencies),
            ("samples", &cfg.samples),
        ])?,
    )?;
    fs::write(&next_lock, document(&[("packages", &cfg.packages)])?)?;
    let existed = exists(&lock)?;
    if existed {
        fs::copy(&lock, &old)?;
    }
    fs::rename(next_lock, &lock)?;
    if let Err(error) = fs::rename(next, declaration) {
        if existed {
            fs::rename(old, lock)?;
        } else {
            fs::remove_file(lock)?;
        }
        return Err(error.into());
    }
    Ok(())
}

fn project_dir(song: &Path) -> Result<PathBuf> {
    if !song.symlink_metadata()?.is_file() {
        return Err(bad("expected regular Score file"));
    }
    song.canonicalize()?
        .parent()
        .map(Path::to_owned)
        .ok_or_else(|| bad("missing project directory"))
}

fn install(
    song: &Path,
    from: &Path,
    add: Option<(&str, &str)>,
    register_only: bool,
) -> Result<usize> {
    if register_only && !add.is_some_and(|(id, _)| id.starts_with("fx/")) {
        return Err(bad("--register-only requires pkg add fx/name@version"));
    }
    let root = &project_dir(song)?;
    let mut cfg = Config::load(root)?;
    if let Some((id, version)) = add {
        identity(id, version)?;
        if id.starts_with("fx/") {
            cfg.validate()?;
        }
        cfg.dependencies
            .insert(id.into(), Value::String(version.into()));
    } else {
        if !exists(&root.join("daw.lock"))? {
            return Err(bad("sync --locked requires daw.lock"));
        }
        cfg.validate()?;
    }
    if !from.symlink_metadata()?.is_dir() {
        return Err(bad("--from requires a local distribution directory"));
    }
    let from = from.canonicalize()?;
    let store = store()?;
    fs::create_dir_all(&store)?;
    let store = store.canonicalize()?;
    let tmp = Temp::new(&store)?;
    let mut staged = BTreeMap::new();
    for (index, id) in cfg.dependencies.keys().enumerate() {
        let version = field(&cfg.dependencies, id)?;
        identity(id, version)?;
        let distribution = from.join(filename(id, version));
        let adding = add.is_some_and(|(name, _)| name == id);
        let old = cfg.packages.get(id).and_then(Value::as_table);
        let pinned = match old {
            Some(row) if field(row, "version")? == version => Some(field(row, "sha256")?),
            _ if adding => None,
            _ => return Err(bad(format!("missing lock for {id}@{version}"))),
        };
        let cached = if let Some(sha) = pinned {
            exists(&store.join(fx::store_key(id, super::hash(sha)?)))?
        } else {
            false
        };
        if !exists(&distribution)? {
            if cached && !adding {
                continue;
            }
            return Err(bad(format!(
                "missing {id}@{version} at {}",
                distribution.display()
            )));
        }
        if let Some(sha) = pinned.filter(|_| cached) {
            archive::verify_distribution(&distribution, sha)?;
            continue;
        }
        let dir = tmp.0.join(index.to_string());
        let row = archive::stage(&distribution, &dir, id, version, pinned)?;
        if pinned.is_some() && checked(&cfg.packages, id)? != &row {
            return Err(bad(format!(
                "daw.lock metadata mismatch for {id}@{version}"
            )));
        }
        if id.starts_with("fx/") {
            if let Some(previous) = old {
                fx::check_origin(id, previous, &row)?;
            }
        }
        let sha = fx::store_key(id, field(&row, "sha256")?);
        if !exists(&store.join(&sha))? {
            fs::write(dir.join("package.toml"), encode(row.clone())?)?;
            staged.insert(sha, dir);
        }
        if adding {
            cfg.packages.insert(id.clone(), Value::Table(row));
        }
    }
    // Validate all bindings against the combined view before publishing any.
    cfg.resolve(root, &store, &staged)?;
    fx::check_store(&store, &cfg.packages)?;
    for (sha, dir) in &staged {
        fs::rename(dir, store.join(sha))?;
    }
    if add.is_some() {
        save(root, &cfg)?;
        #[cfg(all(windows, target_arch = "x86_64"))]
        if let Some((id, version)) = add.filter(|(id, _)| id.starts_with("fx/") && !register_only) {
            super::trust::installed(root, id, version, checked(&cfg.packages, id)?)?;
        }
    }
    Ok(staged.len())
}

// Only the selected project's registration changes. Other songs can still use the store.
fn unregister(song: &Path, spec: &str) -> Result<()> {
    let (id, version) = spec
        .split_once('@')
        .ok_or_else(|| bad("expected fx/name@x.y.z"))?;
    identity(id, version)?;
    if !id.starts_with("fx/") {
        return Err(bad("only FX registrations can be removed"));
    }
    let root = project_dir(song)?;
    let mut cfg = Config::load(&root)?;
    cfg.validate()?;
    if cfg.dependencies.get(id).and_then(Value::as_str) != Some(version) {
        return Err(bad(format!("not registered: {spec}")));
    }
    cfg.dependencies.remove(id);
    cfg.packages.remove(id);
    save(&root, &cfg)?;
    println!("unregistered={spec}");
    Ok(())
}

pub fn run(args: &[String]) -> Result<()> {
    let (add, options) = match args {
        #[cfg(all(windows, target_arch = "x86_64"))]
        [cmd, op, action, spec, flag, song, extra @ ..]
            if cmd == "pkg" && op == "permission" && flag == "--project" =>
        {
            let expected = match extra {
                [] => None,
                [flag, key] if flag == "--target" => Some(key.as_str()),
                _ => {
                    return Err(bad(
                        "expected --target followed by the value from pkg permission status",
                    ))
                }
            };
            return super::trust::run(&project_dir(Path::new(song))?, spec, action, expected);
        }
        [cmd, op, spec, flag, song] if cmd == "pkg" && op == "remove" && flag == "--project" => {
            return unregister(Path::new(song), spec)
        }
        [cmd, op, spec, rest @ ..] if cmd == "pkg" && op == "add" => (
            Some(
                spec.split_once('@')
                    .ok_or_else(|| bad("expected sample/name@x.y.z or fx/name@x.y.z"))?,
            ),
            rest,
        ),
        [cmd, flag, rest @ ..] if cmd == "sync" && flag == "--locked" => (None, rest),
        _ => {
            return Err(bad(
                "expected pkg add ID@x.y.z, pkg remove fx/name@x.y.z or sync --locked",
            ))
        }
    };
    let register_only = options.first().is_some_and(|s| s == "--register-only");
    let options = if register_only {
        &options[1..]
    } else {
        options
    };
    let mut flags = BTreeMap::new();
    for pair in options.chunks(2) {
        let [key,value]=pair else{return Err(bad("missing package option value"))};
        if !matches!(key.as_str(), "--from" | "--project")
            || value.is_empty()
            || flags.insert(key.as_str(), Path::new(value)).is_some()
        {
            return Err(bad(format!("invalid or duplicate option {key}")));
        }
    }
    let song = flags
        .get("--project")
        .ok_or_else(|| bad("missing --project"))?;
    let from = flags.get("--from").ok_or_else(|| bad("missing --from"))?;
    let changed = install(song, from, add, register_only)?;
    println!("changed={changed}");
    Ok(())
}
