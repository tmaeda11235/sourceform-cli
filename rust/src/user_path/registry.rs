//! MSI commit runs only after the installation script succeeds. Commit PATH
//! and its receipt in a single Windows registry transaction in the user context.
use super::{append, append_entry, normalized, owned, remove, Value};
use std::{
    io,
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, HANDLE, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{CommitTransaction, CreateTransaction},
    System::{Environment::ExpandEnvironmentStringsW, Registry::*},
    UI::{
        Shell::{SHGetFolderPathW, CSIDL_LOCAL_APPDATA},
        WindowsAndMessaging::*,
    },
};

const SETTINGS: &str = r"Software\Headless DAW";
const RECEIPT: &str = "PathReceipt";
const MAX: usize = 32767;
struct Transaction(HANDLE);
struct Key(HKEY);

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn check(code: u32) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32))
    }
}

fn invalid() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}

impl Transaction {
    fn start() -> io::Result<Self> {
        let tx = unsafe { CreateTransaction(null_mut(), null_mut(), 0, 0, 0, 0, null()) };
        if tx == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(tx))
    }

    fn open(&self, name: &str) -> io::Result<Key> {
        let mut key = 0;
        unsafe {
            check(RegOpenKeyTransactedW(
                HKEY_CURRENT_USER,
                wide(name).as_ptr(),
                0,
                KEY_QUERY_VALUE | KEY_SET_VALUE | KEY_WOW64_64KEY,
                &mut key,
                self.0,
                null(),
            ))?;
        }
        Ok(Key(key))
    }

    fn commit(self) -> io::Result<()> {
        if unsafe { CommitTransaction(self.0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for Transaction {
    fn drop(&mut self) {
        // Closing the last handle also rolls back an uncommitted transaction.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}

impl Key {
    fn read(&self, name: &str) -> io::Result<Option<Value>> {
        let mut buf = vec![0u16; MAX];
        let mut bytes = (buf.len() * 2) as u32;
        let mut kind = 0;
        let status = unsafe {
            RegQueryValueExW(
                self.0,
                wide(name).as_ptr(),
                null(),
                &mut kind,
                buf.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        check(status)?;
        if bytes % 2 != 0 || !matches!(kind, REG_SZ | REG_EXPAND_SZ) {
            return Err(invalid());
        }
        buf.truncate(bytes as usize / 2);
        if buf.pop() != Some(0) || buf.contains(&0) {
            return Err(invalid());
        }
        let text = String::from_utf16(&buf).map_err(|_| invalid())?;
        Ok(Some(Value { kind, text }))
    }

    fn replace(&self, name: &str, prior: Option<&Value>, next: Option<&Value>) -> io::Result<()> {
        if self.read(name)?.as_ref() != prior {
            return Err(invalid());
        }
        let key = wide(name);
        unsafe {
            if let Some(value) = next {
                let data = wide(&value.text);
                check(RegSetValueExW(
                    self.0,
                    key.as_ptr(),
                    0,
                    value.kind,
                    data.as_ptr().cast(),
                    (data.len() * 2) as u32,
                ))?;
            } else {
                check(RegDeleteValueW(self.0, key.as_ptr()))?;
            }
        }
        if self.read(name)?.as_ref() != next {
            return Err(invalid());
        }
        Ok(())
    }

    fn delete_if_empty(&self, tx: &Transaction) -> io::Result<()> {
        let (mut children, mut values) = (0, 0);
        unsafe {
            check(RegQueryInfoKeyW(
                self.0,
                null_mut(),
                null_mut(),
                null(),
                &mut children,
                null_mut(),
                null_mut(),
                &mut values,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            ))?;
            if children == 0 && values == 0 {
                check(RegDeleteKeyTransactedW(
                    HKEY_CURRENT_USER,
                    wide(SETTINGS).as_ptr(),
                    KEY_WOW64_64KEY,
                    0,
                    tx.0,
                    null(),
                ))?;
            }
        }
        Ok(())
    }
}

fn directory() -> io::Result<String> {
    let mut buf = [0u16; 260];
    if unsafe { SHGetFolderPathW(0, CSIDL_LOCAL_APPDATA as i32, 0, 0, buf.as_mut_ptr()) } != 0 {
        return Err(invalid());
    }
    let end = buf.iter().position(|&c| c == 0).ok_or_else(invalid)?;
    let folder = String::from_utf16(&buf[..end]).map_err(|_| invalid())?;
    if !Path::new(&folder).is_absolute() || folder.contains([';', '%', '"']) {
        return Err(invalid());
    }
    Ok(format!(r"{folder}\Programs\Headless DAW"))
}

fn expanded(value: &str) -> Option<String> {
    let mut buf = vec![0u16; MAX];
    let len =
        unsafe { ExpandEnvironmentStringsW(wide(value).as_ptr(), buf.as_mut_ptr(), MAX as u32) }
            as usize;
    if len == 0 || len > MAX {
        return None;
    }
    String::from_utf16(&buf[..len - 1]).ok()
}

// Compare the two persisted scopes, without enumerating or opening PATH entries.
fn machine_path() -> io::Result<Option<Value>> {
    let mut key = 0;
    let location = wide(r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment");
    unsafe {
        check(RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            location.as_ptr(),
            0,
            KEY_QUERY_VALUE | KEY_WOW64_64KEY,
            &mut key,
        ))?;
    }
    Key(key).read("Path")
}

fn should_skip(dir: &str, path: Option<&Value>) -> bool {
    let Ok(machine) = machine_path() else {return true};
    let machine = machine.as_ref().map_or("", |v| v.text.as_str());
    let raw = path.map_or("", |v| v.text.as_str());
    skip_persisted(dir, machine, raw)
}

fn skip_persisted(dir: &str, machine: &str, raw: &str) -> bool {
    let Some(machine) = expanded(machine) else {return true};
    let Some(user) = expanded(raw) else {return true};
    let target = normalized(dir);
    if machine
        .split(';')
        .chain(user.split(';'))
        .any(|entry| Path::new(&normalized(entry)) == Path::new(&target))
    {
        return true;
    }
    let combined = append_entry(&machine, &user);
    wide(&append_entry(&combined, dir)).len() > MAX || wide(&append_entry(raw, dir)).len() > MAX
}

pub(super) fn apply(mode: &str) -> io::Result<()> {
    let dir = directory()?;
    let tx = Transaction::start()?;
    let settings = tx.open(SETTINGS)?;
    let saved = settings.read(RECEIPT)?;
    let install = settings.read("InstallDir")?;
    let mut changed = false;
    if mode == "remove" {
        if install.is_some() {
            return Ok(());
        }
        let Some(receipt) = saved else { return Ok(()); };
        if owned(&receipt, &dir).is_some() {
            let env = tx.open("Environment")?;
            if let Some(current) = env.read("Path")? {
                if let Some(previous) = remove(&current, &receipt, &dir) {
                    env.replace("Path", Some(&current), previous.as_ref())?;
                    changed = true;
                }
            }
        } else if receipt.kind != REG_SZ || !matches!(receipt.text.as_str(), "off" | "skipped") {
            return Ok(());
        }
        settings.replace(RECEIPT, Some(&receipt), None)?;
        settings.delete_if_empty(&tx)?;
    } else {
        if saved.is_some() {
            return Ok(());
        }
        let installed = install.ok_or_else(invalid)?;
        if normalized(&installed.text) != normalized(&dir) {
            return Err(invalid());
        }
        let receipt = if mode == "skip" {
            Value::string("off")
        } else {
            let env = tx.open("Environment")?;
            let before = env.read("Path")?;
            if should_skip(&dir, before.as_ref()) {
                Value::string("skipped")
            } else {
                let (new, receipt) = append(before.as_ref(), &dir);
                env.replace("Path", before.as_ref(), Some(&new))?;
                changed = true;
                receipt
            }
        };
        settings.replace(RECEIPT, None, Some(&receipt))?;
    }
    drop(settings);
    tx.commit()?;
    if changed {
        unsafe {
            SendMessageTimeoutW(
                0xffff,
                WM_SETTINGCHANGE,
                0,
                wide("Environment").as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                200,
                null_mut(),
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_in_either_scope_after_expansion() {
        let target = expanded(r"%LOCALAPPDATA%\Programs\Headless DAW").unwrap();
        for entry in [
            r"%LOCALAPPDATA%\Programs\Headless DAW",
            r#""%localappdata%/PROGRAMS/./Headless Daw/""#,
            r"C:\bin;%LOCALAPPDATA%\\Programs\Headless DAW\;D:\bin",
        ] {
            assert!(skip_persisted(&target, entry, ""));
            assert!(skip_persisted(&target, "", entry));
        }
    }

    #[test]
    fn other_commands_and_inaccessible_directories_do_not_block_registration() {
        let dir = directory().unwrap();
        let temp = std::env::temp_dir().join(format!("daw-path-{}", std::process::id()));
        std::fs::create_dir(&temp).unwrap();
        let other = temp.join("daw.exe");
        std::fs::write(&other, b"not executable").unwrap();
        let entries = format!(
            r"{};\\offline\share;C:relative;%UNKNOWN%\tools;?:\unreadable",
            temp.display()
        );
        let user = Value::string(&entries);
        assert!(!skip_persisted(&dir, &entries, ""));
        assert!(!skip_persisted(&dir, "", &entries));
        let (after, receipt) = append(Some(&user), &dir);
        assert_eq!(after.text, format!("{entries};{dir}"));
        assert_eq!(remove(&after, &receipt, &dir), Some(Some(user)));
        assert_eq!(std::fs::read(&other).unwrap(), b"not executable");
        std::fs::remove_file(other).unwrap();
        std::fs::remove_dir(temp).unwrap();
    }

    #[test]
    fn combined_size_includes_separators_and_terminator() {
        let dir = r"C:\Music";
        let machine = r"C:\Windows";
        let user = format!("D:\\{}", "x".repeat(MAX - machine.len() - dir.len() - 6));
        assert!(!skip_persisted(dir, machine, &user));
        assert!(skip_persisted(dir, machine, &format!("{user}x")));
    }
}
