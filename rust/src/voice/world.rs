//! Optional local WORLD synthesis, Windows x64 only.
use crate::{audio::StereoBuffer, Error, Result, SampleRate};
use std::{ffi::c_void, io, os::windows::ffi::OsStrExt, path::Path, ptr};

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(path: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    fn FreeLibrary(module: *mut c_void) -> i32;
}

type Synthesis =
    unsafe extern "C" fn(*const f64, i32, *const *const f64, *const *const f64, *mut f64) -> i32;
const BINS: usize = 1025;

fn validate(hz: &[f64], spectrum: &[f64], ap: &[f64]) -> Result<()> {
    if !(2..=8192).contains(&hz.len())
        || spectrum.len() != hz.len() * BINS
        || spectrum.len() != ap.len()
    {
        return Err(Error::invalid(
            "expected 2..8192 frames with 1025 spectral bins",
        ));
    }
    if hz.iter().any(|v| *v != 0. && !(40.0..=2000.0).contains(v))
        || spectrum.iter().any(|v| !v.is_finite() || *v <= 0.)
        || ap.iter().any(|v| !(0.0..=1.0).contains(v))
    {
        return Err(Error::invalid("invalid WORLD parameters"));
    }
    Ok(())
}

/// Render a short 48 kHz Yoko phrase as dual mono, peak-normalized to 0.8.
/// Each 5 ms frame has one F0 in Hz and two row-major 1025-bin spectra.
///
/// # Safety
/// The absolute path must name the trusted x64 adapter built from
/// rust/native/voice/world_probe.cpp. Protect it and its dependencies against
/// substitution while calling this function.
pub unsafe fn synthesize(
    dll: &Path,
    hz: &[f64],
    spectrum: &[f64],
    ap: &[f64],
) -> Result<StereoBuffer> {
    validate(hz, spectrum, ap)?;
    if !dll.is_absolute()
        || dll.file_name() != Some("daw_world.dll".as_ref())
        || !dll.symlink_metadata()?.is_file()
    {
        return Err(Error::invalid(
            "expected absolute path to trusted daw_world.dll",
        ));
    }
    let mut wide = dll
        .canonicalize()?
        .as_os_str()
        .encode_wide()
        .collect::<Vec<_>>();
    wide.push(0);
    let rows = |values: &[f64]| {
        values
            .chunks_exact(BINS)
            .map(|row| row.as_ptr())
            .collect::<Vec<_>>()
    };
    let sp = rows(spectrum);
    let noise = rows(ap);
    let mut audio = vec![0.; hz.len() * 240];
    // SAFETY: trusted NUL-terminated path. Only the DLL directory and System32
    // are searched for dependencies. The module lives through the entire call.
    let handle = unsafe { LoadLibraryExW(wide.as_ptr(), ptr::null_mut(), 0x100 | 0x800) };
    if handle.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    let address = unsafe { GetProcAddress(handle, b"daw_world_v1\0".as_ptr()) };
    if address.is_null() {
        let error = io::Error::last_os_error();
        unsafe {
            FreeLibrary(handle);
        }
        return Err(error.into());
    }
    // SAFETY: validated row counts, widths and output length match the v1 ABI.
    // The C++ adapter catches exceptions and does not retain any pointer.
    let status = unsafe {
        let render = std::mem::transmute::<*mut c_void, Synthesis>(address);
        let status = render(
            hz.as_ptr(),
            hz.len() as i32,
            sp.as_ptr(),
            noise.as_ptr(),
            audio.as_mut_ptr(),
        );
        FreeLibrary(handle);
        status
    };
    if status != 0 || audio.iter().any(|x| !x.is_finite()) {
        return Err(Error::invalid("WORLD synthesis failed"));
    }
    let peak = audio.iter().fold(0f64, |p, x| p.max(x.abs()));
    if peak < 1e-10 {
        return Err(Error::invalid("silent WORLD output"));
    }
    StereoBuffer::new(
        SampleRate::new(48000)?,
        audio.into_iter().map(|x| [x / peak * 0.8; 2]).collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_world_parameters() {
        let sp = vec![1.; 2 * BINS];
        assert!(validate(&[0., 440.], &sp, &sp).is_ok());
        assert!(validate(&[f64::NAN, 440.], &sp, &sp).is_err());
        assert!(validate(&[0., 440.], &sp[1..], &sp).is_err());
        assert!(validate(&[0., 440.], &sp, &vec![1.1; 2 * BINS]).is_err());
        assert!(validate(&[440.], &sp[..BINS], &sp[..BINS]).is_err());
    }
}
