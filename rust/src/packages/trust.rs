//! No grant in a project, package, environment variable or CLI flag.
use super::{archive, bad, checked, field, fx, identity, store, Config, Table};
use crate::Result;
use std::{collections::BTreeMap, fs, path::Path};

mod windows;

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

fn fingerprint(spec: &str, row: &Table, isolated: bool) -> Result<String> {
    let lock = toml::to_string(row).map_err(|e| bad(e.to_string()))?;
    // Increment this policy revision whenever the sandbox contract changes.
    Ok(archive::digest(
        format!("fx-policy-1\n{isolated}\n{spec}\n{lock}").as_bytes(),
    ))
}

trait Consent {
    fn read(&self, key: &str) -> Result<Option<String>>;
    fn confirm(&self, question: &str) -> bool;
    fn save(&mut self, key: &str, value: &str) -> Result<()>;
}

fn decision(
    os: &mut impl Consent,
    id: &str,
    spec: &str,
    row: &Table,
    action: &str,
) -> Result<String> {
    let prior = os.read(id)?;
    let isolated_key = fingerprint(spec, row, true)?;
    let open_key = fingerprint(spec, row, false)?;
    let isolated = !matches!(prior.as_deref(), Some(s) if s==format!("open:{open_key}") || s==format!("allow:{open_key}"));
    let key = if isolated { &isolated_key } else { &open_key };
    let allowed = prior.as_deref() == Some(&format!("allow:{key}"));
    let mode = if isolated {
        "隔離必須"
    } else {
        "非隔離"
    };
    let describe = |name| -> Result<String> {
        let s = field(row, name)?;
        if s.len() > 160 {
            return Err(bad("FX identity too long to display"));
        }
        Ok(s.escape_default().to_string())
    };
    let summary = format!(
        "{spec}\n発行者 {}\n出所 {}\n実体 SHA-256 {}\n\
         単体 FX が音声を処理します。現在の設定は{mode}です。\n\
         隔離未検証のため現在は起動できません。\n\
         非隔離ではファイル・通信・子プロセスを制限できません。",
        describe("publisher")?,
        describe("origin")?,
        field(row, "payload_sha256")?
    );
    let (question, next) = match action {
        "status" => {
            let status = if allowed { "allowed" } else { "denied" };
            return Ok(format!("{summary}\npermission={status} launch=disabled"));
        }
        "allow" => (
            "この PC の同じ利用者について、全曲でこの条件での実行を許可しますか？",
            format!("allow:{key}"),
        ),
        "revoke" => (
            "この ID の実行許可を全曲で撤回しますか？",
            if isolated { "deny".to_owned() } else { format!("open:{open_key}") },
        ),
        "unisolated" => (
            "上級者向け設定です。隔離を解除し、従来の許可を破棄しますか？\n実行には再確認が必要です。",
            format!("open:{open_key}"),
        ),
        "isolate" => (
            "この ID を隔離必須に戻し、実行許可を破棄しますか？",
            "deny".into(),
        ),
        _ => return Err(bad("unknown FX permission action")),
    };
    if !os.confirm(&format!("{summary}\n\n{question}")) {
        return Err(bad("FX permission change cancelled"));
    }
    if os.read(id)? != prior {
        return Err(bad("FX permission changed during confirmation"));
    }
    os.save(id, &next)?;
    Ok(format!("{spec} {action} saved; launch=disabled"))
}

pub(super) fn run(root: &Path, spec: &str, action: &str) -> Result<()> {
    let (id, version) = spec
        .split_once('@')
        .ok_or_else(|| bad("expected fx/name@version"))?;
    identity(id, version)?;
    if !id.starts_with("fx/") {
        return Err(bad("expected FX package"));
    }
    let row = target(root, id, version)?;
    println!("{}", decision(&mut windows::User, id, spec, &row, action)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Mock {
        records: BTreeMap<String, String>,
        yes: bool,
    }
    impl Consent for Mock {
        fn read(&self, key: &str) -> Result<Option<String>> {
            Ok(self.records.get(key).cloned())
        }
        fn confirm(&self, message: &str) -> bool {
            assert!(
                message.contains("発行者")
                    && message.contains("出所")
                    && message.contains("子プロセス")
            );
            self.yes
        }
        fn save(&mut self, key: &str, value: &str) -> Result<()> {
            self.records.insert(key.to_owned(), value.to_owned());
            Ok(())
        }
    }
    fn row() -> Table {
        super::super::read_table(
            b"publisher='alice'\norigin='studio/releases'\npayload_sha256='old'\ndependencies=[]\n",
        )
        .unwrap()
    }
    fn act(os: &mut Mock, action: &str) -> String {
        decision(os, "fx/gain", "fx/gain@1.0.0", &row(), action).unwrap()
    }
    #[test]
    fn opt_out_never_grants_and_switching_back_never_revives_an_old_grant() {
        let mut os = Mock::default();
        assert!(act(&mut os, "status").contains("denied"));
        for action in ["allow", "unisolated", "isolate", "revoke", "yes"] {
            assert!(decision(&mut os, "fx/gain", "fx/gain@1.0.0", &row(), action).is_err());
        }
        assert!(os.records.is_empty());
        os.yes = true;
        act(&mut os, "allow");
        assert!(act(&mut os, "status").contains("allowed"));
        act(&mut os, "unisolated");
        assert!(act(&mut os, "status").contains("denied"));
        act(&mut os, "allow");
        assert!(act(&mut os, "status").contains("allowed"));
        act(&mut os, "revoke");
        assert!(act(&mut os, "status").contains("設定は非隔離"));
        assert!(act(&mut os, "status").contains("denied"));
        act(&mut os, "allow");
        act(&mut os, "isolate");
        assert!(act(&mut os, "status").contains("denied"));
    }
    #[test]
    fn grant_matches_exact_content_not_the_song_or_a_different_user_store() {
        let mut os = Mock {
            yes: true,
            ..Mock::default()
        };
        act(&mut os, "allow");
        assert!(act(&mut os, "status").contains("allowed"));
        assert!(act(&mut Mock::default(), "status").contains("denied"));
        assert!(
            decision(&mut os, "fx/gain", "fx/gain@2.0.0", &row(), "status")
                .unwrap()
                .contains("denied")
        );
        for key in [
            "publisher",
            "origin",
            "payload_sha256",
            "sha256",
            "dependencies",
            "host",
            "sdk",
        ] {
            let mut other = row();
            other.insert(key.into(), toml::Value::String("new".into()));
            assert!(
                decision(&mut os, "fx/gain", "fx/gain@1.0.0", &other, "status")
                    .unwrap()
                    .contains("denied")
            );
        }
    }
}
