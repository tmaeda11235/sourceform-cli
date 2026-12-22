//! Fixed HTTPS transport shared by two independent catalogs and stores.
use super::*;

pub(super) struct Download {
    pub(super) name: &'static str,
    pub(super) url: &'static str,
    pub(super) sha256: &'static str,
    pub(super) bytes: u64,
}

// curl writes the response body followed by exactly three HTTP status bytes.
// Bound the pipe independently of both Content-Length and the curl version.
pub(super) fn copy_response(mut response: impl Read, bytes: u64, out: &mut File) -> Result<()> {
    let copied = io::copy(&mut response.by_ref().take(bytes), out)?;
    let mut status = Vec::new();
    response.take(4).read_to_end(&mut status)?;
    if copied != bytes || status.len() != 3 {
        return Err(Error::invalid("download size mismatch"));
    }
    if !matches!(status.as_slice(), [b'2', b'0'..=b'9', b'0'..=b'9']) {
        return Err(Error::invalid("expected a final HTTP 2xx response"));
    }
    Ok(())
}

pub(super) fn fetch_https(file: &Download, out: &mut File) -> Result<()> {
    use std::{
        ffi::OsString,
        os::windows::ffi::OsStringExt,
        process::{Command, Stdio},
    };
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    if !file.url.starts_with("https://") {
        return Err(Error::invalid("expected a fixed HTTPS source"));
    }
    // Use system curl without .curlrc and keep every redirect on HTTPS.
    let mut dir = [0u16; 32768];
    let len = unsafe { GetSystemDirectoryW(dir.as_mut_ptr(), dir.len() as u32) } as usize;
    if len == 0 || len >= dir.len() {
        return Err(Error::invalid("Windows system directory unavailable"));
    }
    let exe = PathBuf::from(OsString::from_wide(&dir[..len])).join("curl.exe");
    let mut child = Command::new(exe)
        .args([
            "--disable",
            "--silent",
            "--fail",
            "--globoff",
            "--proto",
            "=https",
            "--location",
            "--proto-redir",
            "=https",
            "--write-out",
            "%{http_code}",
            "--url",
            file.url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| Error::invalid(format!("Windows curl unavailable: {e}; use --from DIR")))?;
    let transfer = copy_response(child.stdout.take().expect("piped stdout"), file.bytes, out);
    let status = child.wait()?;
    if !status.success() {
        return Err(Error::invalid(format!(
            "{} download failed ({status}); retry install or use --from DIR",
            file.name
        )));
    }
    transfer
}
