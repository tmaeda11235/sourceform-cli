//! Stereo FX protocols. No executable discovery or registration.
pub mod stream;
use std::io::{self, Read, Write};
use std::io::{Error, ErrorKind, Result};

const MAGIC: &[u8; 8] = b"DAWFX001";
pub const SAMPLE_RATE: u32 = 44100;
pub const MAX_FRAMES: usize = SAMPLE_RATE as usize * 10;
const HEADER: usize = 16;
const FRAME: usize = 8;

/// Invalid protocol data, distinct from errors returned by the underlying stream.
#[derive(Debug)]
pub struct ProtocolError(&'static str);

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for ProtocolError {}

fn invalid(message: &'static str) -> Error {
    Error::new(ErrorKind::InvalidData, ProtocolError(message))
}

/// Check a message length and rate before allocating audio.
pub fn validate(rate: u32, count: usize) -> Result<()> {
    if rate != SAMPLE_RATE || !(1..=MAX_FRAMES).contains(&count) {
        return Err(invalid("FX expects 1..441000 stereo frames at 44100 Hz"));
    }
    Ok(())
}

/// Read one request or response, requiring EOF after the audio.
pub fn read_frames(mut input: impl Read) -> Result<Vec<[f32; 2]>> {
    let mut header = [0; HEADER];
    input.read_exact(&mut header)?;
    if &header[..8] != MAGIC {
        return Err(invalid("unknown FX protocol"));
    }
    let rate = u32::from_le_bytes(header[8..12].try_into().unwrap());
    let count = u32::from_le_bytes(header[12..].try_into().unwrap()) as usize;
    validate(rate, count)?;
    let mut payload = vec![0; count * FRAME];
    input.read_exact(&mut payload)?;
    if input.read(&mut [0; 1])? != 0 {
        return Err(invalid("trailing FX data"));
    }
    let mut frames = Vec::with_capacity(count);
    for pair in payload.chunks_exact(FRAME) {
        let left = f32::from_le_bytes(pair[..4].try_into().unwrap());
        let right = f32::from_le_bytes(pair[4..].try_into().unwrap());
        if !left.is_finite() || !right.is_finite() {
            return Err(invalid("non-finite FX audio"));
        }
        frames.push([left, right]);
    }
    Ok(frames)
}

/// Write one stereo message and flush. Close the stream to signal EOF.
pub fn write_frames(
    mut output: impl Write,
    frames: impl ExactSizeIterator<Item = [f32; 2]>,
) -> Result<()> {
    let count = frames.len();
    validate(SAMPLE_RATE, count)?;
    let mut bytes = Vec::with_capacity(HEADER + count * FRAME);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    bytes.extend_from_slice(&(count as u32).to_le_bytes());
    for sample in frames.flatten() {
        if !sample.is_finite() {
            return Err(invalid("non-finite FX audio"));
        }
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    if bytes.len() != HEADER + count * FRAME {
        return Err(invalid("FX frame count mismatch"));
    }
    output.write_all(&bytes)?;
    output.flush()?;
    Ok(())
}

fn process(
    input: impl Read,
    output: impl Write,
    effect: impl FnOnce(&mut [[f32; 2]]) -> Result<()>,
) -> Result<()> {
    let mut frames = read_frames(input)?;
    effect(&mut frames)?;
    write_frames(output, frames.into_iter())
}

/// Entry point for a standalone, length-preserving effect. Reserve stdout for PCM.
pub fn run(effect: impl FnOnce(&mut [[f32; 2]]) -> Result<()>) -> Result<()> {
    process(io::stdin().lock(), io::stdout().lock(), effect)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accept_limits_and_reject_wrong_version_or_length_before_effect() -> Result<()> {
        for n in [1, MAX_FRAMES] {
            let mut data = vec![];
            write_frames(&mut data, vec![[1.0, -0.25]; n].into_iter())?;
            let mut out = vec![];
            process(&data[..], &mut out, |_| Ok(()))?;
            assert_eq!(out, data);
        }
        for (magic, count, message) in [
            (b"DAWFX002", 1_u32, "unknown FX protocol"),
            (MAGIC, 0, "1..441000"),
            (MAGIC, MAX_FRAMES as u32 + 1, "1..441000"),
        ] {
            let mut data = magic.to_vec();
            data.extend(SAMPLE_RATE.to_le_bytes());
            data.extend(count.to_le_bytes());
            let mut out = vec![];
            let error =
                process(&data[..], &mut out, |_| panic!("invalid input accepted")).unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
            assert!(out.is_empty());
        }
        Ok(())
    }
}
