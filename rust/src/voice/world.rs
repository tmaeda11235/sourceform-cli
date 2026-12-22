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

unsafe fn load(dll: &Path, symbol: &[u8]) -> Result<(*mut c_void, *mut c_void)> {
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
    // SAFETY: trusted NUL-terminated path. Only the DLL directory and System32
    // are searched for dependencies. The module lives through the entire call.
    let handle = unsafe { LoadLibraryExW(wide.as_ptr(), ptr::null_mut(), 0x100 | 0x800) };
    if handle.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    let address = unsafe { GetProcAddress(handle, symbol.as_ptr()) };
    if address.is_null() {
        let error = io::Error::last_os_error();
        unsafe {
            FreeLibrary(handle);
        }
        return Err(Error::invalid(format!(
            "missing WORLD export {}, rebuild daw_world.dll with build_world.cmd: {error}",
            String::from_utf8_lossy(&symbol[..symbol.len() - 1])
        )));
    }
    Ok((handle, address))
}
type Decode = unsafe extern "C" fn(
    *const *const f64,
    *const *const f64,
    i32,
    *mut *mut f64,
    *mut *mut f64,
) -> i32;

pub(super) fn static_pitch(features: &[f64]) -> Result<Vec<f64>> {
    if !(2..=8192).contains(&(features.len() / 67))
        || features.len() % 67 != 0
        || features.iter().any(|v| !v.is_finite())
    {
        return Err(Error::invalid(
            "expected 2..8192 finite 67-column WORLD frames",
        ));
    }
    features
        .chunks_exact(67)
        .map(|frame| {
            if frame[61] < 0.5 || frame[60] == 0. {
                return Ok(0.);
            }
            let f0 = frame[60].exp();
            if !(40.0..=2000.0).contains(&f0) {
                return Err(Error::invalid("invalid static WORLD F0"));
            }
            Ok(f0)
        })
        .collect()
}

/// Decode de-normalized static rows (60 coded envelope, LF0, VUV, 5 BAP)
/// and render with the same 48 kHz synthesis path as the dynamic model.
///
/// # Safety
/// The caller must satisfy the trust and path requirements of [synthesize].
/// Build with world_codec.cpp for the additional daw_world_decode_v1 export.
pub unsafe fn synthesize_static(dll: &Path, features: &[f64]) -> Result<StereoBuffer> {
    let hz = static_pitch(features)?;
    let mut spectrum = vec![0.; hz.len() * BINS];
    let mut ap = vec![0.; spectrum.len()];
    let rows = |offset: usize| {
        features
            .chunks_exact(67)
            .map(|r| r[offset..].as_ptr())
            .collect::<Vec<_>>()
    };
    let spectral = rows(0);
    let noise = rows(62);
    let output = |data: &mut [f64]| {
        data.chunks_exact_mut(BINS)
            .map(|row| row.as_mut_ptr())
            .collect::<Vec<_>>()
    };
    let mut sp_rows = output(&mut spectrum);
    let mut ap_rows = output(&mut ap);
    // SAFETY: 67 columns leave exactly five coefficients after offset 62.
    // Each output row owns 1025 bins and the adapter retains no pointers.
    let (handle, address) = unsafe { load(dll, b"daw_world_decode_v1\0") }?;
    let status = unsafe {
        let decode = std::mem::transmute::<*mut c_void, Decode>(address);
        let status = decode(
            spectral.as_ptr(),
            noise.as_ptr(),
            hz.len() as i32,
            sp_rows.as_mut_ptr(),
            ap_rows.as_mut_ptr(),
        );
        FreeLibrary(handle);
        status
    };
    if status != 0 || ap.iter().any(|x| !x.is_finite()) {
        return Err(Error::invalid("WORLD codec failed"));
    }
    for (row, frame) in ap.chunks_exact_mut(BINS).zip(features.chunks_exact(67)) {
        if frame[61] < 0.5 {
            row[0] = 1.;
        }
        for x in row {
            *x = x.clamp(0., 1.);
        }
    }
    // SAFETY: same trusted adapter, with decoded values revalidated by synthesize.
    unsafe { synthesize(dll, &hz, &spectrum, &ap) }
}

/// Render a short 48 kHz phrase as dual mono, peak-normalized to 0.8.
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
    let rows = |values: &[f64]| {
        values
            .chunks_exact(BINS)
            .map(|row| row.as_ptr())
            .collect::<Vec<_>>()
    };
    let sp = rows(spectrum);
    let noise = rows(ap);
    let mut audio = vec![0.; hz.len() * 240];
    let (handle, address) = unsafe { load(dll, b"daw_world_v1\0") }?;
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
    fn static_world_layout() {
        let mut rows = [0.; 134];
        rows[60] = 440f64.ln();
        rows[61] = 0.5;
        rows[127] = 220f64.ln();
        rows[128] = 0.49;
        let hz = static_pitch(&rows).unwrap();
        assert!(hz[0] > 0. && hz[1] == 0.);
        rows[60] = 0.;
        assert_eq!(static_pitch(&rows).unwrap(), [0., 0.]);
        assert!(static_pitch(&rows[..133]).is_err());
        rows[60] = f64::MAX;
        assert!(static_pitch(&rows).is_err());
        rows[60] = 0.;
        rows[133] = f64::NAN;
        assert!(static_pitch(&rows).is_err());
    }

    #[test]
    #[ignore = "requires the trusted local WORLD codec adapter and de-normalized static frames"]
    fn static_world_phrase() -> Result<()> {
        let dll = std::env::var_os("DAW_WORLD_DLL").expect("DAW_WORLD_DLL");
        let root = std::env::var_os("DAW_STATIC_ROWS").expect("DAW_STATIC_ROWS");
        for name in ["short", "higher", "long"] {
            let bytes = std::fs::read(Path::new(&root).join(format!("{name}.f64le")))?;
            assert_eq!(bytes.len() % 8, 0);
            let rows = bytes
                .chunks_exact(8)
                .map(|b| f64::from_le_bytes(b.try_into().unwrap()))
                .collect::<Vec<_>>();
            // SAFETY: explicit opt-in to the trusted locally built adapter.
            let result = unsafe { synthesize_static(Path::new(&dll), &rows) }?;
            assert_eq!(result.frames().len(), rows.len() / 67 * 240);
            assert_eq!(result.sample_rate().get(), 48000);
        }
        Ok(())
    }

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
