//! Publish only a completed WAV and never replace a concurrent writer's output.
use crate::{audio::StereoBuffer, Error, Result};
use std::{fs, io, os::windows::ffi::OsStrExt, path::Path};

#[link(name = "kernel32")]
extern "system" {
    fn MoveFileExW(source: *const u16, destination: *const u16, flags: u32) -> i32;
}

fn move_new(source: &Path, destination: &Path) -> Result<()> {
    let wide = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    let src = wide(source);
    let dst = wide(destination);
    if dst[..dst.len() - 1].contains(&0) || src[..src.len() - 1].contains(&0) {
        return Err(Error::invalid("invalid voice output path"));
    }
    // SAFETY: both UTF-16 buffers are NUL-terminated and live through the
    // synchronous call. Zero flags prohibit replacement and cross-volume copy.
    if unsafe { MoveFileExW(src.as_ptr(), dst.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

pub(super) fn publish(audio: &StereoBuffer, out: &Path) -> Result<()> {
    for n in 0..128 {
        let dir = out.with_file_name(format!(".voice-{}-{n}.tmp", std::process::id()));
        match fs::create_dir(&dir) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            other => other?,
        }
        let tmp = dir.join("audio.wav");
        let result = audio.write_wav24(&tmp).and_then(|_| move_new(&tmp, out));
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        let _ = fs::remove_dir(dir);
        return result.map_err(|e| Error::invalid(format!("publish voice WAV: {e}")));
    }
    Err(Error::invalid("no free voice staging directory"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SampleRate;

    #[test]
    fn collision_and_late_destination_preserve_existing_files() -> Result<()> {
        let pid = std::process::id();
        let dir = std::env::temp_dir().join(format!("daw-publish-{pid}"));
        fs::create_dir(&dir)?;
        let occupied = dir.join(format!(".voice-{pid}-0.tmp"));
        fs::create_dir(&occupied)?;
        let sentinel = occupied.join("audio.wav");
        fs::write(&sentinel, b"keep")?;
        // Even the old staging filename must be a valid user destination.
        let out = dir.join(format!(".voice-{pid}-8.wav"));
        let audio = StereoBuffer::new(SampleRate::new(48000)?, vec![[0.5; 2]; 8])?;
        publish(&audio, &out)?;
        // Simulate a competing writer winning between preflight and publication.
        assert!(publish(&audio.gain(0.5)?, &out).is_err());
        assert_eq!(StereoBuffer::read_wav(&out)?.frames(), audio.frames());
        assert_eq!(fs::read(sentinel)?, b"keep");
        assert_eq!(fs::read_dir(&dir)?.count(), 2);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
