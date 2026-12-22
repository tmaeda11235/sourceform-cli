//! Managed loading from compiled catalogs. No downloaded manifests or model-provided code.
use super::super::{LoadLibraryExW, Module};
use super::runtime::{self, lock, verify};
#[cfg(all(feature = "voice-runtime-trial", not(feature = "basic-release")))]
use super::{measured, Rendered};
#[cfg(all(feature = "voice-runtime-trial", not(feature = "basic-release")))]
use crate::voice;
use crate::{Error, Result};
use std::{
    fs::File,
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::AsRawHandle,
    },
    path::Path,
    ptr,
};

#[cfg(all(feature = "voice-runtime-trial", not(feature = "basic-release")))]
pub(super) const VERSION: &str = "voice-runtime-trial-1";
#[cfg(all(feature = "voice-runtime-trial", not(feature = "basic-release")))]
const REFERENCE: &str = "1d935927943beed55f5df7013406f68973ab061d49766f06792ecb68c026dfba";

#[cfg(any(feature = "voice-runtime-trial", feature = "basic-release"))]
const ORT: (&str, &str) = (
    "onnxruntime.dll",
    "4cb41e89b8bf30578e1dd95e9c40292d61974a4bfcd666409302c4f0c5aa8ce0",
);

// In dependency order. Use the verified x64 VC redistributables with static-CRT daw.
#[cfg(all(feature = "voice-runtime-trial", not(feature = "basic-release")))]
pub(super) const DLLS: &[(&str, &str)] = &[
    (
        "vcruntime140.dll",
        "d5e4d9a3e835fa679450145d6a7d94e36573a509317111904d9b3712c30d9066",
    ),
    (
        "vcruntime140_1.dll",
        "1f2d41c4aa5db0bc33ebf7b66d72943a817d7ce6cbe880502a9403823633093f",
    ),
    (
        "msvcp140.dll",
        "0f885b509a685d2bbfa652fed26b5fb31d88fbdab0a978c641d1c7b8aa460aa9",
    ),
    (
        "msvcp140_1.dll",
        "bfad5aef4c63a669e3c140655cdfdf395b6c979b400a447bd5dcb65ed8826c3d",
    ),
    ORT,
    (
        "daw_probe.dll",
        "7a73548821035c1add6169db45e22cc25bc85ac396c4908d62f9af859a6b219b",
    ),
    (
        "daw_world.dll",
        "86796687f725eef5829148182398ca2808bb684f1ea020687ec6a2642e66ec0b",
    ),
];
#[cfg(all(feature = "voice-runtime-trial", not(feature = "basic-release")))]
pub(super) const STATIC_VERSION: &str = "voice-runtime-trial-2";
#[cfg(all(feature = "voice-runtime-trial", not(feature = "basic-release")))]
pub(super) const STATIC_DLLS: &[(&str, &str)] = &[
    DLLS[0],
    DLLS[1],
    DLLS[2],
    DLLS[3],
    DLLS[4],
    (
        "daw_probe.dll",
        "81b458f619cab58a3f085896dec49350560ebb00b9586f5b25f0d237fdc3dfb7",
    ),
    (
        "daw_world.dll",
        "c667ba26ac10ad16a1dba4e8b98a494319ce9712d45e3a08c55949f90c4af3db",
    ),
];

mod system_crt;
pub(super) use system_crt::preflight;

#[cfg(feature = "basic-release")]
pub(super) const SYSTEM_VERSION: &str = "voice-runtime-1";
#[cfg(all(feature = "voice-runtime-trial", not(feature = "basic-release")))]
pub(super) const SYSTEM_VERSION: &str = "voice-runtime-trial-3";
#[cfg(any(feature = "basic-release", feature = "voice-runtime-trial"))]
pub(super) const SYSTEM_DLLS: &[(&str, &str)] = &[
    ORT,
    (
        "daw_probe.dll",
        #[cfg(all(feature = "basic-release", ci_voice))]
        env!("DAW_PROBE_SHA256"),
        #[cfg(not(all(feature = "basic-release", ci_voice)))]
        "2b95a0ce2a238bcce5613bf177934f19db61f3338afd43ad89a335a37691f49d",
    ),
    (
        "daw_world.dll",
        #[cfg(all(feature = "basic-release", ci_voice))]
        env!("DAW_WORLD_SHA256"),
        #[cfg(not(all(feature = "basic-release", ci_voice)))]
        "a212cd8e8fd5607988920e31d18b60679107be507b864a22fa78b422095dfdb1",
    ),
];

pub(super) struct StaticRuntime {
    pub root: std::path::PathBuf,
    pub extra: Option<std::path::PathBuf>,
    pub ort: std::path::PathBuf,
    pub world: std::path::PathBuf,
    _modules: Vec<Module>,
    _locks: Vec<File>,
}

pub(super) fn static_runtime(
    versions: &[&str],
    reference_draws: bool,
    root: &Path,
    graphs: &Path,
    extra: Option<(&Path, &str)>,
) -> Result<StaticRuntime> {
    let exe = std::env::current_exe()?.canonicalize()?;
    if exe.with_extension("exe.local").try_exists()? {
        return Err(Error::invalid(
            "DLL redirection is not supported for managed voice",
        ));
    }
    let (version, dir, files) = runtime::installed(versions)?
        .ok_or_else(|| Error::invalid(runtime::repair_hint(versions[0])))?;
    let restore = runtime::repair_hint(&version);
    let system = runtime::system_dependencies(files);
    #[cfg(all(feature = "voice-runtime-trial", not(feature = "basic-release")))]
    let bundled = version == STATIC_VERSION;
    #[cfg(any(not(feature = "voice-runtime-trial"), feature = "basic-release"))]
    let bundled = false;
    if !system && !bundled {
        return Err(Error::invalid("unsupported managed voice runtime layout"));
    }
    let mut locks = vec![lock(root, true)?];
    let root = root.canonicalize()?;
    let extra = if let Some((requested, digest)) = extra {
        const HASH: &str = "8e6e5aa02a27e50775c6ae10136e83205df45596a75e880b57d358e1ce63d624";
        let dir = root.with_file_name("extra-lengths");
        if digest != HASH || requested.canonicalize()? != dir {
            return Err(Error::invalid(
                "expected the pinned extra-lengths beside the static trial package",
            ));
        }
        locks.push(lock(&dir, true)?);
        verify(&dir, &[("noise.json", HASH)], &mut locks)?;
        for frames in ["480", "1200"] {
            let rows = dir.join(frames);
            locks.push(lock(&rows, true)?);
            for name in ["mask.npy", "mgc.npy", "bap.npy"] {
                locks.push(lock(&rows.join(name), false)?);
            }
        }
        Some(dir)
    } else {
        None
    };
    if graphs.canonicalize()? != root.join("graphs").canonicalize()? {
        return Err(Error::invalid(
            "expected --graphs inside the pinned static trial package",
        ));
    }
    locks.extend(runtime::model::CANON.checked_draws(&root, reference_draws)?);
    let checked = runtime::check(&dir, files).map_err(|e| recovery(e, &restore))?;
    let mut modules = if system {
        system_crt::load_checked(&mut locks)?
    } else {
        Vec::new()
    };
    modules.extend(
        load(&dir, &checked[1..], files.iter().map(|f| f.0)).map_err(|e| recovery(e, &restore))?,
    );
    locks.extend(checked);
    Ok(StaticRuntime {
        extra,
        root,
        ort: dir.join("daw_probe.dll"),
        world: dir.join("daw_world.dll"),
        _modules: modules,
        _locks: locks,
    })
}

#[cfg(all(feature = "voice-runtime-trial", not(feature = "basic-release")))]
const GRAPHS: &[(&str, &str)] = &[
    (
        "report.json",
        "b71ca8e241a82f5b58d05b1a6070b0fb2ae7c9e772e71024b6cc80771f0486b0",
    ),
    (
        "timelag.onnx",
        "985a01b43feaa811df997deaa9c1e1778df44b985aa97363e8d65c69d68ba578",
    ),
    (
        "timelag.x.npy",
        "33173e110df9433cc732b881a18f9defb2f5d9d8db3bbf6c55577ab1c152d823",
    ),
    (
        "timelag.mean.npy",
        "bc51d36550dd645b4b8be8568f15a75d9a2494c9146f2dc587f1069aa4afa216",
    ),
    (
        "timelag.sigma.npy",
        "86f0c0c0fa761988fda032e4b72ee781b8fc0b3b77c4eea30697a0e100838ba4",
    ),
    (
        "duration.onnx",
        "72cc68e1d0d0ce650add88ec1bed75bf51c9a55f39f9ad8d4b7916f3c38b8a1f",
    ),
    (
        "duration.x.npy",
        "9500a83005eed832d7fa46816b8f880d166ff3b84e2a39cba23697717abc3b17",
    ),
    (
        "duration.mean.npy",
        "02cb5e585a67050888a3f3516c4fd1ef725fbebe989751508e369ff8e13a142f",
    ),
    (
        "duration.sigma.npy",
        "38b1b71f7d13bd69229240c9bf6642aa76b0fb2e115ee0f1c681bb658ed842fc",
    ),
    (
        "acoustic.onnx",
        "b1c863ce2bc16a99c8cb60c640b7661dbbd72f34034af44f0a420bf405967e80",
    ),
    (
        "acoustic.x.npy",
        "e8395f74d20a7343fff6030ee9a6fc880980a6056dd1af446276aecf8778c2f3",
    ),
    (
        "acoustic.features.npy",
        "8938bfda09565c1bec7a69c120b75bc0cddcdbfe676f0265a6620632c9e13883",
    ),
];

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> *mut std::ffi::c_void;
    fn GetModuleFileNameW(module: *mut std::ffi::c_void, buffer: *mut u16, count: u32) -> u32;
    fn GetFileInformationByHandleEx(
        file: *mut std::ffi::c_void,
        class: i32,
        info: *mut FileId,
        size: u32,
    ) -> i32;
}

// FILE_ID_INFO covers NTFS and the full 128-bit identifier used by ReFS.
#[repr(C)]
#[derive(Default, PartialEq)]
struct FileId {
    volume: u64,
    id: [u8; 16],
}

fn file_id(file: &File) -> Result<FileId> {
    let mut id = FileId::default();
    // SAFETY: FileIdInfo (18) takes a FILE_ID_INFO buffer and a valid file handle.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            18,
            &mut id,
            std::mem::size_of::<FileId>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    Ok(id)
}

fn check_loaded(module: &Module, checked: &File, name: &str) -> Result<()> {
    let mut buffer = vec![0u16; 32768];
    // SAFETY: the Module owns this live handle and the buffer has count UTF-16 units.
    let length =
        unsafe { GetModuleFileNameW(module.0, buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if length == 0 || length >= buffer.len() {
        return Err(Error::invalid(format!("cannot resolve loaded {name}")));
    }
    let path = std::ffi::OsString::from_wide(&buffer[..length]);
    let loaded = lock(Path::new(&path), false)?;
    if file_id(&loaded)? != file_id(checked)? {
        return Err(Error::invalid(format!(
            "loaded file identity mismatch: {name}"
        )));
    }
    Ok(())
}

// Reject already-loaded modules (including dynamic CRT) instead of silently
// reusing another copy. Only verified absolute paths and System32 are searched.
fn load(
    runtime: &Path,
    checked: &[File],
    dlls: impl Iterator<Item = &'static str> + Clone,
) -> Result<Vec<Module>> {
    for name in dlls.clone() {
        let wide: Vec<_> = name.encode_utf16().chain(Some(0)).collect();
        // SAFETY: live NUL-terminated name; the borrowed handle is not dereferenced.
        if !unsafe { GetModuleHandleW(wide.as_ptr()) }.is_null() {
            return Err(Error::invalid(format!(
                "already loaded: {name}; use a static CRT trial build"
            )));
        }
    }
    let mut modules = Vec::new();
    for (name, file) in dlls.zip(checked) {
        let wide: Vec<_> = runtime
            .join(name)
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        // SAFETY: the caller verified and locked this exact fixture. Required
        // private dependencies are already loaded; 0x800 restricts OS lookups.
        let handle = unsafe { LoadLibraryExW(wide.as_ptr(), ptr::null_mut(), 0x800) };
        if handle.is_null() {
            return Err(Error::invalid(format!(
                "cannot load {name}: {}",
                io::Error::last_os_error()
            )));
        }
        let module = Module(handle);
        check_loaded(&module, file, name)?;
        modules.push(module);
    }
    Ok(modules)
}

pub(super) fn recovery(err: Error, action: &str) -> Error {
    let reason = match err {
        Error::InvalidInput(message) => message,
        Error::Io(error) => error.to_string(),
    };
    Error::invalid(format!("{reason}; {action}"))
}

#[cfg(all(feature = "voice-runtime-trial", not(feature = "basic-release")))]
pub(super) fn render(
    song: &Path,
    track: &str,
    reference: &Path,
    hash: &str,
    graphs: &Path,
) -> Result<Rendered> {
    if hash != REFERENCE {
        return Err(Error::invalid(
            "unsupported trial reference SHA-256; restore the verified reference",
        ));
    }
    let mut locks = Vec::new();
    let executable = std::env::current_exe()?.canonicalize()?;
    if executable.with_extension("exe.local").try_exists()? {
        return Err(Error::invalid(
            "DLL redirection is not supported for managed voice",
        ));
    }
    let runtime = runtime::installed(&[VERSION])?
        .map(|(_, dir, _)| dir)
        .unwrap_or_else(|| executable.with_file_name(VERSION));
    let reference = reference.canonicalize()?;
    let graphs = graphs.canonicalize()?;
    for dir in [&reference, &graphs] {
        locks.push(lock(dir, true)?);
    }
    for dir in ["dictionary", "model"] {
        locks.push(lock(&reference.join(dir), true)?);
    }
    for name in voice::resources() {
        locks.push(lock(&reference.join(name), false)?);
    }
    voice::inspect(&reference, Some(REFERENCE))?;
    verify(&graphs, GRAPHS, &mut locks)
        .map_err(|e| recovery(e, "restore the verified graph set"))?;
    let recover = |e| {
        recovery(
            e,
            &format!("restore {VERSION} or run voice runtime install {VERSION} --from DIR"),
        )
    };
    let checked = runtime::check(&runtime, DLLS).map_err(recover)?;
    let _modules = load(&runtime, &checked[1..], DLLS.iter().map(|f| f.0)).map_err(recover)?;
    // SAFETY: file handles and the preloaded native modules remain live for
    // both the validation pass and Score pass. No user-selected code is run.
    unsafe {
        measured(
            song,
            track,
            &reference,
            REFERENCE,
            &graphs,
            &runtime.join("daw_probe.dll"),
            &runtime.join("daw_world.dll"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn checked_file_cannot_be_changed_until_release() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("daw-lock-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let path = dir.join("fixture");
        fs::write(&path, b"abc")?;
        const PINS: &[(&str, &str)] = &[(
            "fixture",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        )];
        let locks = runtime::check(&dir, PINS)?;
        assert_eq!(locks.len(), 2);
        assert!(fs::write(&path, b"xyz").is_err());
        assert!(fs::rename(&path, dir.join("moved")).is_err());
        assert_eq!(fs::read(&path)?, b"abc");
        drop(locks);
        fs::write(&path, b"xyz")?;
        assert!(runtime::check(&dir, PINS)
            .unwrap_err()
            .to_string()
            .contains("fixture SHA-256 mismatch"));
        fs::remove_file(&path)?;
        fs::remove_dir(dir)?;
        Ok(())
    }
}
