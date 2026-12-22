//! Only explicit FX installation and revocation change the local decision.
use super::{archive, bad, checked, field, fx, identity, store, Config, Table};
use crate::Result;
use std::{collections::BTreeMap, fs, path::Path};

#[cfg(not(test))]
mod windows;
// Unit tests never compile the account credential store.
#[cfg(test)]
mod windows {
    pub(super) struct User;

    impl super::Consent for User {
        fn read(&self, _: &str) -> super::Result<Option<String>> {
            Ok(None)
        }

        fn save(&mut self, _: &str, _: &str) -> super::Result<()> {
            Err(super::bad("account writes disabled in unit tests"))
        }
    }
}

fn target(root: &Path, id: &str, version: &str) -> Result<Table> {
    let config = Config::load(root)?;
    let folder = store()?;
    config.resolve(root, &folder, &BTreeMap::new())?;
    let row = checked(&config.packages, id)?;
    if field(row, "version")? != version {
        return Err(bad("FX version not registered"));
    }
    let dir = folder.join(fx::store_key(id, field(row, "sha256")?));
    // Only standalone workers are supported. Never silently inherit extra DLLs.
    for file in fs::read_dir(dir)? {
        let name = file?.file_name();
        if name != "plugin.bin" && name != "package.toml" {
            return Err(bad("unexpected FX dependency"));
        }
    }
    Ok(row.clone())
}

fn fingerprint(spec: &str, row: &Table) -> Result<String> {
    // Match sync::encode: Value emits scalar keys before nested parameters and presets.
    let lock = toml::to_string(&toml::Value::Table(row.clone())).map_err(|e| bad(e.to_string()))?;
    // Increment this policy revision whenever the sandbox contract changes.
    Ok(archive::digest(
        format!("fx-policy-2-appcontainer\ntrue\n{spec}\n{lock}").as_bytes(),
    ))
}

trait Consent {
    fn read(&self, key: &str) -> Result<Option<String>>;
    fn save(&mut self, key: &str, value: &str) -> Result<()>;
}

fn decide(
    os: &mut impl Consent,
    id: &str,
    spec: &str,
    action: &str,
    expected: Option<&str>,
    load: impl Fn() -> Result<Table>,
) -> Result<String> {
    let row = &load()?;
    let prior = os.read(id)?;
    let key = fingerprint(spec, row)?;
    let allowed = prior.as_deref() == Some(&format!("allow:{key}"));
    let describe = |name| -> Result<String> {
        let s = field(row, name)?;
        if s.len() > 160 {
            return Err(bad("FX identity too long to display"));
        }
        Ok(s.escape_default().to_string())
    };
    let operation = if row.get("input").and_then(toml::Value::as_str) == Some("notes") {
        "楽器が区間試聴でも対象トラック全体の音符・音程変化・設定を受け取ります。"
    } else {
        "単体 FX が音声を処理します。"
    };
    let summary = format!(
        "{spec}\n発行者 {}\n出所 {}\n実体 SHA-256 {}\n\
         {operation}隔離必須です。\n\
         登録済み実行は一時 AppContainer 限定です。専用の保存領域、OS が公開する資源や DLL は利用できます。\n\
         通信権限は付与せず、子プロセスの起動を制限します。",
        describe("publisher")?,
        describe("origin")?,
        field(row, "payload_sha256")?
    );
    if action == "status" {
        if expected.is_some() {
            return Err(bad("status does not accept --target"));
        }
        let status = if allowed { "allowed" } else { "denied" };
        let launch = if allowed { "appcontainer" } else { "disabled" };
        return Ok(format!(
            "{summary}\ntarget={key}\npermission={status} launch={launch}"
        ));
    }
    if action != "revoke" {
        return Err(bad("expected pkg permission status or revoke"));
    }
    if expected != Some(key.as_str()) {
        return Err(bad("expected --target from current pkg permission status"));
    }
    // Recheck both the stored bytes and the user's prior record immediately before writing.
    if fingerprint(spec, &load()?)? != key || os.read(id)? != prior {
        return Err(bad(
            "FX target or permission changed; check pkg permission status again",
        ));
    }
    os.save(id, "deny")?;
    Ok(format!("{spec} {action} saved; check permission status"))
}

/// Bind only the exact distribution explicitly selected on the command line.
/// Compare against the validated install result, never just a reloaded song.
pub(super) fn installed(root: &Path, id: &str, version: &str, selected: &Table) -> Result<()> {
    let spec = format!("{id}@{version}");
    let key = fingerprint(&spec, selected)?;
    let prior = windows::User.read(id)?;
    if fingerprint(&spec, &target(root, id, version)?)? != key || windows::User.read(id)? != prior {
        return Err(bad("FX changed during install; repeat pkg add"));
    }
    let record = format!("allow:{key}");
    if prior.as_deref() != Some(record.as_str()) {
        windows::User.save(id, &record)?;
    }
    Ok(())
}

/// No prompts or changes during rendering. Require the exact isolated grant.
pub(crate) fn approved_payload(
    root: &Path,
    spec: &str,
    digest: &str,
) -> Result<std::path::PathBuf> {
    let (id, version) = spec
        .split_once('@')
        .filter(|(id, _)| id.starts_with("fx/"))
        .ok_or_else(|| bad("expected fx/name@version"))?;
    identity(id, version)?;
    let row = target(root, id, version)?;
    if field(&row, "payload_sha256")? != digest {
        return Err(bad("saved payload SHA256 mismatch"));
    }
    let key = fingerprint(spec, &row)?;
    if windows::User.read(id)?.as_deref() != Some(&format!("allow:{key}")) {
        return Err(bad(format!(
            "{spec}: isolated permission required; check pkg permission status"
        )));
    }
    Ok(store()?
        .join(fx::store_key(id, field(&row, "sha256")?))
        .join("plugin.bin")
        .canonicalize()?)
}
pub(super) fn run(root: &Path, spec: &str, action: &str, expected: Option<&str>) -> Result<()> {
    let (id, version) = spec
        .split_once('@')
        .ok_or_else(|| bad("expected fx/name@version"))?;
    identity(id, version)?;
    if !id.starts_with("fx/") {
        return Err(bad("expected FX package"));
    }
    println!(
        "{}",
        decide(&mut windows::User, id, spec, action, expected, || target(
            root, id, version
        ))?
    );
    Ok(())
}
