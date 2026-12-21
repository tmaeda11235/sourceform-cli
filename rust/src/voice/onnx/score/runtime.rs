//! Windows x64 voice runtime store. Only compiled-in pins authorize a version.
//! A generation is invisible until a single same-volume rename publishes its name.
use crate::{Error, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

type Files = &'static [(&'static str, &'static str)];
type Catalog = &'static [(&'static str, Files)];

#[cfg(not(feature = "voice-runtime-trial"))]
const CATALOG: Catalog = &[];
#[cfg(feature = "voice-runtime-trial")]
const CATALOG: Catalog = &[(super::managed::VERSION, super::managed::DLLS)];

const LIMIT: u64 = 128 << 20;
const REPAIR: &str = "run voice runtime install VERSION --from DIR with a verified copy";

// Hold the checked files and their directories until inference finishes.
// FILE_SHARE_READ excludes overwrites and renames. Never follow a reparse point.
pub(super) fn lock(path: &Path, directory: bool) -> Result<File> {
    open_locked(path, directory, 1)
}

fn open_locked(path: &Path, directory: bool, share: u32) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(share)
        .custom_flags(0x02000000 | 0x00200000) // BACKUP_SEMANTICS | OPEN_REPARSE_POINT
        .open(path)
        .map_err(|e| Error::invalid(format!("{}: {e}", path.display())))?;
    let meta = file.metadata()?;
    if meta.file_attributes() & 0x400 != 0
        || directory != meta.is_dir()
        || (!directory && !meta.is_file())
    {
        return Err(Error::invalid(format!(
            "unexpected file type: {}",
            path.display()
        )));
    }
    Ok(file)
}

pub(super) fn verify(folder: &Path, entries: &[(&str, &str)], locks: &mut Vec<File>) -> Result<()> {
    for &(name, expected) in entries {
        let file = lock(&folder.join(name), false)?;
        let mut digest = Sha256::new();
        let n = io::copy(&mut (&file).take(LIMIT + 1), &mut digest)?;
        if n > LIMIT || format!("{:x}", digest.finalize()) != expected {
            return Err(Error::invalid(format!("{name} SHA-256 mismatch")));
        }
        locks.push(file);
    }
    Ok(())
}

// The first handle guards the directory, followed by the files in pin order.
// Keep all handles through publication or until the loaded modules are dropped.
pub(super) fn check(dir: &Path, files: Files) -> Result<Vec<File>> {
    let mut handles = vec![lock(dir, true)?];
    for entry in fs::read_dir(dir)? {
        let name = entry?.file_name();
        if !files.iter().any(|(n, _)| name == *n) {
            return Err(Error::invalid(format!("unexpected runtime entry {name:?}")));
        }
    }
    verify(dir, files, &mut handles)?;
    Ok(handles)
}

const LOCATION: &str = "voice-runtime-location";
const MAX_PATH_BYTES: u64 = 128 * 1024;

fn settings() -> Result<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join(".headless-daw"))
        .ok_or_else(|| Error::invalid("expected absolute LOCALAPPDATA"))
}

// Keep runtime files in their own namespace, separate from user recordings.
// Validate the stored path again on every use, before opening any runtime.
fn custom(parent: &str) -> Result<PathBuf> {
    use std::path::{Component, Prefix};
    let path = Path::new(parent);
    let mut parts = path.components();
    if parent.len() as u64 > MAX_PATH_BYTES
        || !path.is_absolute()
        || !matches!(parts.next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
        || !matches!(parts.next(), Some(Component::RootDir))
        || parts.any(|p| !matches!(p, Component::Normal(_)))
    {
        return Err(Error::invalid(
            "expected an existing absolute drive directory",
        ));
    }
    let _parent = lock(path, true)?;
    let namespace = path.join(".headless-daw");
    if namespace.try_exists()? {
        lock(&namespace, true)?;
    }
    Ok(namespace.join("voice-runtime"))
}

fn read_location() -> Result<(PathBuf, bool)> {
    let base = settings()?;
    let config = base.join(LOCATION);
    match fs::symlink_metadata(&config) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok((base.join("voice-runtime"), false))
        }
        Err(e) => return Err(e.into()),
        Ok(_) => {}
    }
    let mut parent = String::new();
    lock(&config, false)?
        .take(MAX_PATH_BYTES + 1)
        .read_to_string(&mut parent)?;
    Ok((custom(&parent)?, true))
}

fn change_location(args: &[String]) -> Result<Value> {
    let base = settings()?;
    match args {
        [] => {}
        [flag, parent] if flag == "--set" => {
            let target = custom(parent)?;
            // An existing directory alone does not imply a writable store.
            let _store = Store::open(&target, CATALOG)?;
            fs::create_dir_all(&base)?;
            let _settings = open_locked(&base, true, 3)?;
            replace(&base, LOCATION, parent.as_bytes())?;
        }
        [flag] if flag == "--reset" => match fs::remove_file(base.join(LOCATION)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        },
        _ => {
            return Err(Error::invalid(
                "expected voice runtime location [--set DIR | --reset]",
            ))
        }
    }
    let (directory, custom) = location()?;
    Ok(json!({"directory":directory,"custom":custom}))
}

fn location() -> Result<(PathBuf, bool)> {
    read_location().map_err(|e| {
        Error::invalid(format!(
            "{e}; check voice runtime location or run voice runtime location --reset"
        ))
    })
}

fn replace(root: &Path, name: &str, data: &[u8]) -> Result<()> {
    // A killed writer may have left a temporary file even for the
    // generation we now need to roll back to. Never reuse its contents.
    let (next, mut file) = (0..10000)
        .find_map(|i| {
            let path = root.join(format!("{name}-{i}.next"));
            match OpenOptions::new().create_new(true).write(true).open(&path) {
                Ok(file) => Some(Ok((path, file))),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => None,
                Err(e) => Some(Err(e)),
            }
        })
        .ok_or_else(|| Error::invalid("no free runtime selection file"))??;
    let result = (|| -> Result<()> {
        #[cfg(test)]
        if name == "active" {
            tests::interrupt(root, &mut file, data)?;
        }
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&next, root.join(name))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(next);
    }
    result
}

fn pins(catalog: Catalog, version: &str) -> Result<Files> {
    catalog
        .iter()
        .find(|(v, _)| *v == version)
        .map(|(_, files)| *files)
        .ok_or_else(|| {
            Error::invalid("unsupported runtime version; use a version approved for this CLI")
        })
}

struct Store<'a> {
    root: &'a Path,
    catalog: Catalog,
    _guard: File,
    _directory: File,
}

#[derive(Clone)]
struct Active {
    version: String,
    generation: String,
    recovered: bool,
}

impl<'a> Store<'a> {
    fn open(root: &'a Path, catalog: Catalog) -> Result<Self> {
        fs::create_dir_all(root)?;
        // Renaming the selection opens its parent for writing on Windows.
        // Deny directory deletion while allowing that open.
        let directory = open_locked(root, true, 3)?;
        // No persistent busy marker: Windows releases the handle even on process exit.
        let guard = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .custom_flags(0x00200000)
            .open(root.join("update.lock"))?;
        if guard.metadata()?.file_attributes() & 0x400 != 0 {
            return Err(Error::invalid("unexpected update lock"));
        }
        Ok(Self {
            root,
            catalog,
            _guard: guard,
            _directory: directory,
        })
    }

    fn validate(&self, generation: &str) -> Result<String> {
        let (version, serial) = generation
            .rsplit_once('-')
            .ok_or_else(|| Error::invalid("invalid runtime generation"))?;
        let files = pins(self.catalog, version)?;
        if serial.is_empty() || !serial.bytes().all(|c| c.is_ascii_digit()) {
            return Err(Error::invalid("invalid runtime generation number"));
        }
        check(&self.root.join(generation), files)?;
        Ok(version.to_owned())
    }

    fn select(&self, current: &str, previous: &str) -> Result<()> {
        replace(
            self.root,
            "active",
            format!("{current}\n{previous}\n").as_bytes(),
        )
    }

    fn active(&self) -> Result<Active> {
        let mut state = String::new();
        lock(&self.root.join("active"), false)?
            .take(1025)
            .read_to_string(&mut state)?;
        let mut lines = state.lines();
        let current = lines.next().unwrap_or_default();
        let previous = lines.next().unwrap_or_default();
        if state.len() > 1024 || lines.next().is_some() {
            return Err(Error::invalid("invalid runtime selection"));
        }
        match self.validate(current) {
            Ok(version) => Ok(Active {
                version,
                generation: current.into(),
                recovered: false,
            }),
            Err(error) => {
                let Ok(version) = self.validate(previous) else {
                    return Err(error);
                };
                self.select(previous, "")?;
                Ok(Active {
                    version,
                    generation: previous.into(),
                    recovered: true,
                })
            }
        }
    }

    fn install(&self, version: &str, source: &Path) -> Result<Active> {
        let files = pins(self.catalog, version)?;
        let _source = check(source, files)?;
        self.publish(version, files, |name, dest| {
            io::copy(&mut lock(&source.join(name), false)?.take(LIMIT + 1), dest)?;
            Ok(())
        })
    }

    fn publish(
        &self,
        version: &str,
        files: Files,
        mut write: impl FnMut(&str, &mut File) -> Result<()>,
    ) -> Result<Active> {
        let old = self.active().ok();
        if let Some(active) = old.as_ref().filter(|a| a.version == version) {
            return Ok(active.clone());
        }
        // Never overwrite or delete earlier generations, even after an interrupted repair.
        let (generation, dir) = (0..10000)
            .find_map(|serial| {
                let name = format!("{version}-{serial}");
                let dir = self.root.join(&name);
                match fs::create_dir(&dir) {
                    Ok(()) => Some(Ok((name, dir))),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => None,
                    Err(e) => Some(Err(e)),
                }
            })
            .ok_or_else(|| Error::invalid("no free runtime generation"))??;
        let result = (|| -> Result<()> {
            let _dir = lock(&dir, true)?;
            for (name, _) in files {
                let mut dest = OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(dir.join(name))?;
                write(name, &mut dest)?;
                dest.sync_all()?;
            }
            let _checked = check(&dir, files)?;
            self.select(&generation, old.as_ref().map_or("", |a| &a.generation))
        })();
        if let Err(error) = result {
            for (name, _) in files {
                let _ = fs::remove_file(dir.join(name));
            }
            let _ = fs::remove_dir(dir);
            return Err(error);
        }
        Ok(Active {
            version: version.into(),
            generation,
            recovered: false,
        })
    }
}

pub(crate) fn command(args: &[String]) -> Result<Value> {
    if let Some((command, options)) = args.split_first() {
        if command == "location" {
            return change_location(options);
        }
    }
    let request = match args {
        [op] if op == "status" => None,
        [op, version] if op == "install" => Some((version, None)),
        [op, version, flag, dir] if op == "install" && flag == "--from" && !dir.is_empty() => {
            Some((version, Some(dir)))
        }
        _ => {
            return Err(Error::invalid(
                "expected voice runtime location, status or install VERSION [--from DIR]",
            ))
        }
    };
    if CATALOG.is_empty() {
        return Err(Error::invalid(
            "no approved voice runtime for this CLI; installation disabled",
        ));
    }
    let request = match request {
        Some((version, None)) => {
            pins(CATALOG, version)?;
            return Err(Error::invalid(
                "no approved download source for this runtime",
            ));
        }
        Some((version, Some(dir))) => Some((version, dir)),
        None => None,
    };
    let (base, _) = location()?;
    let store = Store::open(&base, CATALOG)?;
    let active = match request {
        Some((version, dir)) => store.install(version, Path::new(dir))?,
        None => store
            .active()
            .map_err(|e| Error::invalid(format!("{e}; {REPAIR}")))?,
    };
    Ok(
        json!({"version":active.version,"directory":base.join(active.generation),"recovered":active.recovered}),
    )
}

#[cfg(feature = "voice-runtime-trial")]
pub(super) fn installed() -> Result<Option<PathBuf>> {
    let (base, custom) = location()?;
    if !custom && !base.join("active").try_exists()? {
        return Ok(None);
    }
    let active = Store::open(&base, CATALOG)?
        .active()
        .map_err(|e| Error::invalid(format!("{e}; {REPAIR}")))?;
    Ok(Some(base.join(active.generation)))
}
#[cfg(test)]
mod tests {
    use super::*;
    const CATALOG_TEST: Catalog = &[
        (
            "v1",
            &[(
                "part",
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            )],
        ),
        (
            "v2",
            &[(
                "part",
                "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
            )],
        ),
    ];

    #[derive(Clone, Copy)]
    enum Fault {
        DiskFull,
        Pause,
    }
    thread_local! {
        static FAULT: std::cell::Cell<Option<Fault>>=const { std::cell::Cell::new(None) };
    }

    const ERROR_DISK_FULL: i32 = 112;

    // Only lib test binaries contain the fault hooks. Exercise the normal
    // replace/install error paths after a real partial write to the next file.
    pub(super) fn interrupt(root: &Path, file: &mut File, data: &[u8]) -> Result<()> {
        let Some(fault)=FAULT.with(|v|v.take()) else {return Ok(())};
        file.write_all(&data[..1])?;
        file.sync_all()?;
        match fault {
            Fault::DiskFull => Err(io::Error::from_raw_os_error(ERROR_DISK_FULL).into()),
            Fault::Pause => {
                fs::write(root.join("paused"), b"")?;
                // Bound the child's lifetime even if the parent is interrupted.
                std::thread::sleep(std::time::Duration::from_secs(30));
                Err(Error::invalid("parent failed to interrupt update"))
            }
        }
    }

    fn setup(dir: &Path) -> Result<()> {
        fs::create_dir(dir)?;
        let source = dir.join("source");
        fs::create_dir(&source)?;
        fs::write(source.join("part"), b"abc")?;
        Store::open(&dir.join("store"), CATALOG_TEST)?.install("v1", &source)?;
        fs::write(source.join("part"), b"hello")?;
        Ok(())
    }

    fn retry(dir: &Path) -> Result<()> {
        let root = dir.join("store");
        let store = Store::open(&root, CATALOG_TEST)?;
        assert_eq!(store.active()?.version, "v1");
        let update = store.install("v2", &dir.join("source"))?;
        assert_eq!(store.active()?.generation, update.generation);
        assert_eq!(store.active()?.version, "v2");
        drop(store);
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn runtime_simulated_transfer_rejects_disconnect_mismatch_and_redirect_then_retries(
    ) -> Result<()> {
        // Exercise publication with a five-byte in-memory fixture. No transport
        // or endpoint catalogue is linked into the CLI.
        fn transfer(store: &Store<'_>, status: u32, mut body: impl Read) -> Result<Active> {
            store.publish("v2", pins(CATALOG_TEST, "v2")?, |_, dest| {
                if status != 200 {
                    return Err(Error::invalid(format!("HTTP {status}")));
                }
                if io::copy(&mut (&mut body).take(6), dest)? != 5 {
                    return Err(Error::invalid("size mismatch"));
                }
                Ok(())
            })
        }
        let dir = std::env::temp_dir().join(format!("voice-download-{}", std::process::id()));
        setup(&dir)?;
        let root = dir.join("store");
        let store = Store::open(&root, CATALOG_TEST)?;
        let before = fs::read(root.join("active"))?;
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::ConnectionReset.into())
            }
        }
        let failure = transfer(&store, 200, b"he".as_slice().chain(Broken));
        assert!(matches!(failure,Err(Error::Io(e)) if e.kind()==io::ErrorKind::ConnectionReset));
        assert!(!root.join("v2-0").try_exists()?);
        for (status, body, diagnostic) in [
            (302, "hello", "HTTP 302"),
            (206, "hello", "HTTP 206"),
            (200, "hell", "size mismatch"),
            (200, "hello!", "size mismatch"),
            (200, "other", "SHA-256 mismatch"),
        ] {
            let failure = transfer(&store, status, body.as_bytes()).err().unwrap();
            assert!(failure.to_string().contains(diagnostic), "{failure}");
            assert_eq!(fs::read(root.join("active"))?, before);
            assert!(!root.join("v2-0").try_exists()?);
            assert_eq!(store.active()?.version, "v1");
        }
        let installed = transfer(&store, 200, b"hello".as_slice())?;
        assert_eq!(store.active()?.version, "v2");
        assert_eq!(
            transfer(&store, 200, Broken)?.generation,
            installed.generation
        );
        fs::write(root.join(installed.generation).join("part"), b"other")?;
        assert_eq!(store.active()?.version, "v1");
        drop(store);
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn runtime_simulated_disk_full_preserves_selection() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("voice-full-{}", std::process::id()));
        setup(&dir)?;
        let root = dir.join("store");
        let before = fs::read(root.join("active"))?;
        let store = Store::open(&root, CATALOG_TEST)?;
        FAULT.with(|v| v.set(Some(Fault::DiskFull)));
        let failure = store.install("v2", &dir.join("source"));
        assert!(matches!(failure,Err(Error::Io(e)) if e.raw_os_error()==Some(ERROR_DISK_FULL)));
        assert_eq!(fs::read(root.join("active"))?, before);
        assert!(!root.join("active-0.next").try_exists()?);
        assert!(!root.join("v2-0").try_exists()?);
        drop(store);
        retry(&dir)
    }

    #[test]
    fn runtime_killed_updater_keeps_old_version() -> Result<()> {
        use std::{
            env, process,
            time::{Duration, Instant},
        };
        const PARENT: &str = "DAW_TEST_RUNTIME_PARENT_PID";
        let temp = |pid: u32| env::temp_dir().join(format!("voice-kill-{pid}"));
        if let Ok(parent) = env::var(PARENT) {
            let dir = temp(parent.parse().unwrap());
            let root = dir.join("store");
            let store = Store::open(&root, CATALOG_TEST)?;
            FAULT.with(|v| v.set(Some(Fault::Pause)));
            store.install("v2", &dir.join("source"))?;
            panic!("update should have been interrupted");
        }
        let dir = temp(process::id());
        setup(&dir)?;
        let root = dir.join("store");
        let before = fs::read(root.join("active"))?;
        let mut child = process::Command::new(env::current_exe()?)
            .arg("--exact")
            .arg(std::thread::current().name().unwrap())
            .env(PARENT, process::id().to_string())
            .stdout(process::Stdio::null())
            .spawn()?;
        let start = Instant::now();
        while !root.join("paused").exists() && start.elapsed() < Duration::from_secs(15) {
            if let Some(status) = child.try_wait()? {
                panic!("updater exited before checkpoint: {status}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let busy = Store::open(&root, CATALOG_TEST).is_err();
        child.kill()?;
        let exit = child.wait()?;
        assert!(!exit.success() && busy && root.join("paused").exists());
        assert_eq!(fs::read(root.join("active-0.next"))?, b"v");
        assert_eq!(fs::read(root.join("v2-0/part"))?, b"hello");
        assert_eq!(fs::read(root.join("active"))?, before);
        retry(&dir)
    }

    #[test]
    fn runtime_updates_and_recovers_without_trusting_disk_metadata() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("voice-update-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let source = dir.join("source");
        fs::create_dir(&source)?;
        let part = source.join("part");
        fs::write(&part, b"abc")?;
        let root = dir.join("store");
        let store = Store::open(&root, CATALOG_TEST)?;
        assert!(Store::open(&root, CATALOG_TEST).is_err());
        assert!(store.install("../v1", &source).is_err());
        let old = store.install("v1", &source)?;
        assert_eq!(old.generation, store.install("v1", &source)?.generation);
        assert!(store.install("v2", &source).is_err());
        fs::write(&part, b"hello")?;
        fs::write(source.join("extra"), b"fake")?;
        assert!(store.install("v2", &source).is_err());
        fs::remove_file(source.join("extra"))?;
        // Simulate interruption before publication and a Windows replacement failure.
        fs::create_dir(root.join("v2-0"))?;
        fs::write(root.join("active-0.next"), b"partial")?;
        let held = lock(&root.join("active"), false)?;
        assert!(store.install("v2", &source).is_err());
        drop(held);
        drop(store);
        let store = Store::open(&root, CATALOG_TEST)?;
        assert_eq!(store.active()?.generation, old.generation);
        let new = store.install("v2", &source)?;
        assert_eq!(store.active()?.version, "v2");
        fs::write(root.join(new.generation).join("part"), b"changed")?;
        fs::write(root.join("active-1.next"), b"interrupted rollback")?;
        let rollback = store.active()?;
        assert!(rollback.recovered);
        assert_eq!(rollback.generation, old.generation);
        assert!(!store.active()?.recovered);
        let next = store.install("v2", &source)?;
        fs::remove_file(root.join(next.generation).join("part"))?;
        fs::remove_file(root.join(old.generation).join("part"))?;
        assert!(store.active().is_err());
        let repaired = store.install("v2", &source)?;
        assert_eq!(store.active()?.generation, repaired.generation);
        fs::write(root.join("active"), b"v2-../source\nunknown-0")?;
        assert!(store.active().is_err());
        drop(store);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
