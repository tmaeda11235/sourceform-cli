//! Single-request stereo FX protocol. No executable discovery or registration.
use crate::{audio::StereoBuffer, Error, Result, SampleRate};
use std::io::{self, Read, Write};

use sourceform_fx_sdk::{read_frames, validate, write_frames};
pub use sourceform_fx_sdk::{MAX_FRAMES, SAMPLE_RATE};

pub(crate) fn host_error(error: io::Error) -> Error {
    if error
        .get_ref()
        .is_some_and(|e| e.is::<sourceform_fx_sdk::ProtocolError>())
    {
        Error::invalid(error.to_string())
    } else {
        Error::Io(error)
    }
}

/// Decode exactly one message, including the terminating EOF.
pub fn read(input: impl Read) -> Result<StereoBuffer> {
    let frames = read_frames(input)
        .map_err(host_error)?
        .into_iter()
        .map(|f| f.map(f64::from))
        .collect();
    StereoBuffer::new(SampleRate::new(SAMPLE_RATE)?, frames)
}

/// Send a complete message. Close the pipe after this call.
pub fn write(output: impl Write, audio: &StereoBuffer) -> Result<()> {
    validate(audio.sample_rate().get(), audio.frames().len()).map_err(host_error)?;
    write_frames(output, audio.frames().iter().map(|f| f.map(|x| x as f32))).map_err(host_error)
}

fn process(
    input: impl Read,
    output: impl Write,
    effect: impl FnOnce(&mut [[f32; 2]]) -> Result<()>,
) -> Result<()> {
    let mut frames = read_frames(input).map_err(host_error)?;
    effect(&mut frames)?;
    write_frames(output, frames.into_iter()).map_err(host_error)
}

/// Entry point for a standalone, length-preserving effect. Reserve stdout for PCM.
pub fn run(effect: impl FnOnce(&mut [[f32; 2]]) -> Result<()>) -> Result<()> {
    process(io::stdin().lock(), io::stdout().lock(), effect)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_layout_and_gain() -> Result<()> {
        let mut input = Vec::new();
        let frames = vec![[0.25, -1.], [2., 0.]];
        write(
            &mut input,
            &StereoBuffer::new(SampleRate::new(44100)?, frames)?,
        )?;
        assert_eq!(&input[..16], b"DAWFX001\x44\xac\x00\x00\x02\x00\x00\x00");
        assert_eq!(&input[16..20], &0.25_f32.to_le_bytes());
        assert_eq!(&input[20..24], &(-1_f32).to_le_bytes());
        let mut out = vec![];
        process(&input[..], &mut out, |audio| {
            for x in audio.iter_mut().flatten() {
                *x *= 0.5;
            }
            Ok(())
        })?;
        assert_eq!(read(&out[..])?.frames(), &[[0.125, -0.5], [1., 0.]]);
        Ok(())
    }

    #[test]
    fn preserve_pcm_diagnostics_and_stream_failures() -> Result<()> {
        let rate = SampleRate::new(44100)?;
        let mut data = vec![];
        let valid = StereoBuffer::new(rate, vec![[f64::from(f32::MAX), 0.]])?;
        write(&mut data, &valid)?;
        assert_eq!(read(&data[..])?.frames(), valid.frames());
        let invalid = process(&data[..], io::sink(), |frames| {
            frames[0][0] = f32::NAN;
            Ok(())
        })
        .unwrap_err();
        assert!(matches!(invalid, Error::InvalidInput(_)));
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::InvalidData, "stream failure"))
            }
        }
        assert!(
            matches!(read(Broken), Err(Error::Io(e)) if e.kind() == io::ErrorKind::InvalidData)
        );
        data[16..20].copy_from_slice(&f32::INFINITY.to_le_bytes());
        let invalid = read(&data[..]).unwrap_err();
        assert_eq!(invalid.to_string(), "invalid input: non-finite FX audio");
        assert!(matches!(invalid, Error::InvalidInput(_)));
        let mut output = vec![];
        let large = StereoBuffer::new(rate, vec![[f64::MAX, 0.]])?;
        let invalid = write(&mut output, &large).unwrap_err();
        assert_eq!(invalid.to_string(), "invalid input: non-finite FX audio");
        assert!(matches!(invalid, Error::InvalidInput(_)));
        assert!(output.is_empty());
        assert!(
            matches!(read(&data[..8]), Err(Error::Io(e)) if e.kind() == io::ErrorKind::UnexpectedEof)
        );
        Ok(())
    }

    #[test]
    fn reject_invalid_messages_and_effects_before_writing() -> Result<()> {
        let mut input = vec![];
        write_frames(&mut input, [[0.; 2]].into_iter())?;
        for n in 0..input.len() {
            assert!(read(&input[..n]).is_err());
        }
        for (index, value) in [(0, 0), (8, 1), (12, 0), (15, 255)] {
            let mut bad = input.clone();
            bad[index] = value;
            assert!(read(&bad[..]).is_err());
        }
        let mut out = vec![];
        assert!(process(&input[..], &mut out, |frames| {
            frames[0][0] = f32::INFINITY;
            Ok(())
        })
        .is_err());
        assert!(process(&input[..], &mut out, |_| Err(Error::invalid("stopped"))).is_err());
        let large = StereoBuffer::new(SampleRate::new(44100)?, vec![[f64::MAX; 2]])?;
        assert!(write(&mut out, &large).is_err());
        assert!(out.is_empty());
        input.push(1);
        assert!(read(&input[..]).is_err());
        input.pop();
        input[20..].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(read(&input[..]).is_err());
        Ok(())
    }
}
