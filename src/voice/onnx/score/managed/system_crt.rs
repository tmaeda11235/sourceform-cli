//! The three-file runtime uses the machine's serviced x64 VC runtime. Never copy it to the store.
use super::{load, lock, Error, File, Module, Result};
use std::{
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr,
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO,
    },
    System::SystemInformation::GetSystemDirectoryW,
};

const GUIDE: &str = "Microsoft Visual C++ Redistributable x64 v14 を確認してください https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist";

pub(in super::super) fn preflight() -> Result<()> {
    if std::env::current_exe()?
        .canonicalize()?
        .with_extension("exe.local")
        .try_exists()?
    {
        return Err(Error::invalid(
            "DLL redirection is not supported for managed voice",
        ));
    }
    let mut locks = Vec::new();
    load_checked(&mut locks)?;
    Ok(())
}

pub(super) fn load_checked(locks: &mut Vec<File>) -> Result<Vec<Module>> {
    checked(locks).map_err(|e| Error::invalid(format!("{e}; {GUIDE}")))
}

fn checked(locks: &mut Vec<File>) -> Result<Vec<Module>> {
    let mut path = vec![0u16; 32768];
    // SAFETY: the destination has the supplied capacity in UTF-16 units.
    let n = unsafe { GetSystemDirectoryW(path.as_mut_ptr(), path.len() as u32) } as usize;
    if n == 0 || n >= path.len() {
        return Err(Error::invalid("cannot locate System32"));
    }
    let dir = PathBuf::from(OsString::from_wide(&path[..n]));
    let start = locks.len();
    // Windows services these files independently of the application.
    let crt = [
        "vcruntime140.dll",
        "vcruntime140_1.dll",
        "msvcp140.dll",
        "msvcp140_1.dll",
    ];
    for name in crt {
        let file = dir.join(name);
        locks.push(lock(&file, false).map_err(|e| Error::invalid(format!("{name}: {e}")))?);
        if !compatible(version(&file)) {
            return Err(Error::invalid(format!("incompatible System32 {name}")));
        }
    }
    load(&dir, &locks[start..], crt.into_iter())
}

// Earliest x64 v14 file version checked with these adapter sources.
fn compatible(version: Option<(u32, u32)>) -> bool {
    matches!(version,Some((ms,ls)) if ms >> 16 == 14 && (ms,ls) >= ((14<<16)|44,35211<<16))
}

fn version(path: &Path) -> Option<(u32, u32)> {
    let name: Vec<_> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: name is NUL-terminated. The version block remains alive until
    // the fixed-size root record has been checked and copied.
    unsafe {
        let size = GetFileVersionInfoSizeW(name.as_ptr(), ptr::null_mut());
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if GetFileVersionInfoW(name.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let mut info = ptr::null_mut();
        let mut len = 0;
        if VerQueryValueW(
            data.as_ptr().cast(),
            [92u16, 0].as_ptr(),
            &mut info,
            &mut len,
        ) == 0
            || info.is_null()
            || (len as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        let v = info.cast::<VS_FIXEDFILEINFO>().read_unaligned();
        (v.dwSignature == 0xfeef04bd).then_some((v.dwFileVersionMS, v.dwFileVersionLS))
    }
}

#[test]
fn accepts_serviced_v14_only() {
    assert!(compatible(Some((14 << 16 | 44, 35211 << 16))));
    assert!(compatible(Some((14 << 16 | 51, 36247 << 16))));
    assert!(!compatible(None));
    assert!(!compatible(Some((14 << 16 | 44, 35210 << 16))));
    assert!(!compatible(Some((15 << 16, 0))));
}
