//! Only used by the copy embedded in the MSI. Never run another PATH entry.
use sha2::{Digest, Sha256};
use std::{io, path::Path};
use windows_sys::Win32::System::Registry::{REG_EXPAND_SZ, REG_SZ};

mod registry;

#[derive(Debug, Clone, PartialEq)]
struct Value {
    kind: u32,
    text: String,
}

impl Value {
    fn string(text: &str) -> Self {
        Self {
            kind: REG_SZ,
            text: text.to_owned(),
        }
    }
}

fn append(before: Option<&Value>, dir: &str) -> (Value, Value) {
    let prior = before.map_or("", |v| v.text.as_str());
    let kind = before.map_or(REG_EXPAND_SZ, |v| v.kind);
    let separator = if prior.is_empty() || prior.ends_with(';') {
        ""
    } else {
        ";"
    };
    let text = format!("{prior}{separator}{dir}");
    // Keep no copy of the user's PATH. An unchanged prefix proves where we appended.
    let hash = Sha256::digest(text.as_bytes());
    let receipt = format!(
        "v1:{}:{}:{hash:x}:{dir}",
        before.map_or(0, |v| v.kind),
        prior.len()
    );
    (Value { kind, text }, Value::string(&receipt))
}

fn owned(receipt: &Value, dir: &str) -> Option<(u32, usize)> {
    let mut fields = receipt.text.splitn(5, ':');
    if receipt.kind != REG_SZ || fields.next()? != "v1" {
        return None;
    }
    let kind: u32 = fields.next()?.parse().ok()?;
    let len: usize = fields.next()?.parse().ok()?;
    let hash = fields.next()?;
    if !matches!(kind, 0 | REG_SZ | REG_EXPAND_SZ)
        || (kind == 0 && len != 0)
        || hash.len() != 64
        || !hash.bytes().all(|b| b.is_ascii_hexdigit())
        || fields.next()? != dir
    {
        return None;
    }
    Some((kind, len))
}

// None = don't touch this PATH. Some(None) = restore the absence of Path.
fn remove(current: &Value, receipt: &Value, dir: &str) -> Option<Option<Value>> {
    if current
        .text
        .split(';')
        .filter(|part| normalized(part) == normalized(dir))
        .count()
        != 1
    {
        return None;
    }
    let (kind, len) = owned(receipt, dir)?;
    let prefix = current.text.get(..len)?;
    let mut before = (kind != 0).then(|| Value {
        kind,
        text: prefix.to_owned(),
    });
    let (expected, token) = append(before.as_ref(), dir);
    if &token != receipt || current.kind != expected.kind {
        return None;
    }
    let suffix = current.text.strip_prefix(&expected.text)?;
    if !suffix.is_empty() {
        let rest = suffix.strip_prefix(';')?;
        let value = before.get_or_insert_with(|| Value {
            kind: current.kind,
            text: String::new(),
        });
        value
            .text
            .push_str(if prefix.is_empty() || prefix.ends_with(';') {
                rest
            } else {
                suffix
            });
    }
    Some(before)
}

// Expand only for comparisons. Never re-serialize existing entries.
fn normalized(entry: &str) -> String {
    entry
        .trim()
        .trim_matches('"')
        .replace('/', r"\")
        .trim_end_matches('\\')
        .to_lowercase()
}

fn conflicts(path: &str, dir: &str, probe: impl Fn(&Path) -> bool) -> bool {
    let target = normalized(dir);
    path.split(';').filter(|s| !s.is_empty()).any(|raw| {
        let entry = normalized(raw);
        entry == target
            || entry.contains('%')
            || entry.starts_with(r"\\")
            || !Path::new(&entry).is_absolute()
            || probe(Path::new(&entry))
    })
}

fn contains_command(folder: &Path, target: &Path) -> bool {
    if folder.canonicalize().is_ok_and(|p| p == target) {
        return true;
    }
    ["daw.exe", "daw.cmd", "daw.bat", "daw.com", "daw.ps1", "daw"]
        .iter()
        .any(|name| folder.join(name).try_exists().unwrap_or(true))
}

pub(super) fn run(mode: &str) -> io::Result<()> {
    if !matches!(mode, "skip" | "add" | "remove") {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    registry::apply(mode)
}

#[cfg(test)]
mod tests {
    use super::*;
    const DIR: &str = r"C:\Users\作曲 家\AppData\Local\Programs\Headless DAW";

    #[test]
    fn absent_empty_and_expanding_path_round_trip_exactly() {
        for before in [
            None,
            Some(Value::string("")),
            Some(Value::string(r"C:\tools;D:\楽器")),
            Some(Value::string(r"C:\tools;")),
            Some(Value {
                kind: REG_EXPAND_SZ,
                text: r"%USERPROFILE%\bin;;D:\楽器;".into(),
            }),
        ] {
            let (after, receipt) = append(before.as_ref(), DIR);
            if let Some(ref path) = before {
                assert_eq!(path.kind, after.kind);
                assert!(after.text.starts_with(&path.text));
            }
            assert!(!receipt.text.contains("tools"));
            assert_eq!(remove(&after, &receipt, DIR), Some(before));
        }
    }

    #[test]
    fn preserve_user_additions_and_ambiguous_edits() {
        let original = Value::string(r"C:\tools");
        let (mut path, receipt) = append(Some(&original), DIR);
        path.text.push_str(r";D:\extras");
        assert_eq!(
            remove(&path, &receipt, DIR),
            Some(Some(Value::string(r"C:\tools;D:\extras")))
        );
        for modified in [
            path.text.replace("tools", "tools2"),
            path.text.replace("DAW", "Daw"),
            path.text.replace("DAW", "DAW2"),
            format!("{};{}", path.text, DIR.to_lowercase()),
        ] {
            assert_eq!(remove(&Value::string(&modified), &receipt, DIR), None);
        }
        path.kind = REG_EXPAND_SZ;
        assert_eq!(remove(&path, &receipt, DIR), None);
        assert_eq!(remove(&original, &Value::string("foreign"), DIR), None);
    }

    #[test]
    fn identical_and_conflicting_commands_are_never_started() {
        let probe = |entry: &Path| entry.ends_with("other");
        assert!(!conflicts(r"C:\tools;D:\楽器", DIR, probe));
        assert!(conflicts(r"C:\tools;D:\other", DIR, probe));
        assert!(conflicts(
            &format!("C:\\tools;\"{}/\"", DIR.to_lowercase()),
            DIR,
            probe
        ));
        assert!(conflicts(r"%UNKNOWN%\tools", DIR, probe));
        assert!(conflicts(r"\\server\share", DIR, probe));
        assert!(conflicts(r"C:relative", DIR, probe));
    }
}
