use super::{Error, FrameLength, FramePosition, Result, SampleRate, StereoBuffer};
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

const SCALE: f64 = 8388608.0;

fn malformed() -> Error {
    Error::invalid("invalid or unsupported WAV (expected stereo PCM16/24)")
}

fn read_bytes<const N: usize>(input: &mut impl Read) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn read_format(input: &mut impl Read) -> Result<(SampleRate, u16)> {
    if read_bytes::<4>(input)? != [1, 0, 2, 0] {
        return Err(malformed());
    }
    let rate = u32::from_le_bytes(read_bytes(input)?);
    let bytes_per_second = u32::from_le_bytes(read_bytes(input)?);
    let stride = u16::from_le_bytes(read_bytes(input)?);
    let bits = u16::from_le_bytes(read_bytes(input)?);
    if !matches!(bits, 16 | 24)
        || stride != bits / 4
        || rate.checked_mul(u32::from(stride)) != Some(bytes_per_second)
    {
        return Err(malformed());
    }
    Ok((SampleRate::new(rate)?, stride))
}

/// Seekable stereo PCM reader. The open handle is reused across frame ranges.
/// The caller must keep the file contents unchanged while reading.
///
/// ```no_run
/// use daw::{audio::WavReader, FrameLength, FramePosition};
/// # fn example() -> daw::Result<()> {
/// let mut reader = WavReader::open("take.wav")?;
/// let end = reader.frame_count().get();
/// let mut start = 0;
/// while start < end {
///     let len = FrameLength::new((end - start).min(8192))?;
///     let block = reader.read_range(FramePosition::new(start)?, len)?;
///     println!("{}", block.peak());
///     start += len.get();
/// }
/// # Ok(())
/// # }
/// ```
pub struct WavReader {
    input: BufReader<File>,
    rate: SampleRate,
    stride: u16,
    data_start: u64,
    frames: FrameLength,
}

impl WavReader {
    /// Validate the complete RIFF chunk layout without allocating a PCM buffer.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        let mut input = BufReader::new(file);
        if read_bytes::<4>(&mut input)? != *b"RIFF"
            || u64::from(u32::from_le_bytes(read_bytes(&mut input)?)) + 8 != size
            || read_bytes::<4>(&mut input)? != *b"WAVE"
        {
            return Err(malformed());
        }
        let mut format = None;
        let mut data = None;
        let mut offset = 12;
        while offset < size {
            let tag = read_bytes::<4>(&mut input)?;
            let length = u64::from(u32::from_le_bytes(read_bytes(&mut input)?));
            offset += 8;
            let next = offset + length + length % 2;
            if next > size {
                return Err(malformed());
            }
            match &tag {
                b"fmt " if format.is_none() && length >= 16 => {
                    format = Some(read_format(&mut input)?);
                }
                b"data" if data.is_none() => data = Some((offset, length)),
                b"fmt " | b"data" => return Err(malformed()),
                _ => {}
            }
            input.seek(SeekFrom::Start(next))?;
            offset = next;
        }
        let (rate, stride) = format.ok_or_else(malformed)?;
        let (start, length) = data.ok_or_else(malformed)?;
        if length == 0 || length % u64::from(stride) != 0 {
            return Err(malformed());
        }
        Ok(Self {
            input,
            rate,
            stride,
            data_start: start,
            frames: FrameLength::new(length / u64::from(stride))?,
        })
    }

    pub fn sample_rate(&self) -> SampleRate {
        self.rate
    }

    pub fn frame_count(&self) -> FrameLength {
        self.frames
    }

    pub(crate) fn metadata(&self) -> Result<fs::Metadata> {
        Ok(self.input.get_ref().metadata()?)
    }

    /// Decode exactly [start, start + length). Never pad or clip at EOF.
    pub fn read_range(
        &mut self,
        start: FramePosition,
        length: FrameLength,
    ) -> Result<StereoBuffer> {
        if start.checked_end(length)?.get() > self.frames.get() {
            return Err(Error::invalid("frame range outside WAV"));
        }
        // Validated RIFF data chunks have a 32-bit byte length.
        let stride = self.stride;
        let offset = self.data_start + start.get() * u64::from(stride);
        self.input.seek(SeekFrom::Start(offset))?;
        let count = usize::try_from(length.get()).map_err(|_| Error::invalid("WAV too large"))?;
        let mut frames = Vec::new();
        frames
            .try_reserve_exact(count)
            .map_err(|_| Error::invalid("WAV too large"))?;
        let mut sample = || -> Result<f64> {
            if stride == 4 {
                Ok(f64::from(i16::from_le_bytes(read_bytes(&mut self.input)?)) / 32768.0)
            } else {
                let [a, b, c] = read_bytes(&mut self.input)?;
                Ok(f64::from(i32::from_le_bytes([0, a, b, c]) >> 8) / SCALE)
            }
        };
        for _ in 0..count {
            frames.push([sample()?, sample()?]);
        }
        StereoBuffer::new(self.rate, frames)
    }
}

impl StereoBuffer {
    pub fn read_wav(path: impl AsRef<Path>) -> Result<Self> {
        let mut reader = WavReader::open(path)?;
        reader.read_range(FramePosition::new(0)?, reader.frame_count())
    }

    /// Saturate to signed PCM24, rounding to nearest (half steps away from zero).
    pub fn write_wav24(&self, path: impl AsRef<Path>) -> Result<()> {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let path = path.as_ref();
        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_file_name(format!(".daw-{}-{serial}.tmp", std::process::id()));
        let file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        let result = self
            .encode(BufWriter::new(file))
            .and_then(|_| Ok(fs::rename(&tmp, path)?));
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }

    fn encode(&self, mut out: impl Write) -> Result<()> {
        let bytes = u32::try_from(self.frames.len())
            .ok()
            .and_then(|n| n.checked_mul(6))
            .ok_or_else(malformed)?;
        let size = bytes.checked_add(36).ok_or_else(malformed)?;
        let rate = self.rate.get();
        let byte_rate = rate.checked_mul(6).ok_or_else(malformed)?;
        out.write_all(b"RIFF")?;
        out.write_all(&size.to_le_bytes())?;
        out.write_all(b"WAVEfmt ")?;
        out.write_all(&16u32.to_le_bytes())?;
        out.write_all(&[1, 0, 2, 0])?;
        out.write_all(&rate.to_le_bytes())?;
        out.write_all(&byte_rate.to_le_bytes())?;
        out.write_all(&[6, 0, 24, 0])?;
        out.write_all(b"data")?;
        out.write_all(&bytes.to_le_bytes())?;
        for &sample in self.frames.iter().flatten() {
            let value = (sample * SCALE).round().clamp(-SCALE, SCALE - 1.0) as i32;
            out.write_all(&value.to_le_bytes()[..3])?;
        }
        out.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_ranges_match_full_decode_across_chunks_and_block_boundaries() -> Result<()> {
        let path = std::env::temp_dir().join(format!("daw-ranges-{}.wav", std::process::id()));
        let rate = SampleRate::new(48000)?;
        let data: Vec<_> = (0..8195)
            .map(|i| {
                let x = (i * 17 % 32768) as f64 / 32768.;
                [x, -x]
            })
            .collect();
        let original = StereoBuffer::new(rate, data)?;
        let mut bytes = Vec::new();
        original.encode(&mut bytes)?;
        // Odd-length unknown chunk and its padding before data.
        bytes.splice(36..36, *b"JUNK\x01\x00\x00\x00!\x00");
        for stride in [6u16, 4] {
            if stride == 4 {
                bytes.truncate(54);
                bytes[28..32].copy_from_slice(&(rate.get() * 4).to_le_bytes());
                bytes[32..36].copy_from_slice(&[4, 0, 16, 0]);
                for sample in original.frames().iter().flatten() {
                    bytes.extend_from_slice(&((*sample * 32768.) as i16).to_le_bytes());
                }
            }
            let size = bytes.len() as u32;
            bytes[4..8].copy_from_slice(&(size - 8).to_le_bytes());
            bytes[50..54].copy_from_slice(&(size - 54).to_le_bytes());
            fs::write(&path, &bytes)?;
            let full = StereoBuffer::read_wav(&path)?;
            assert_eq!(full.frames(), original.frames());
            let mut reader = WavReader::open(&path)?;
            assert_eq!(reader.sample_rate(), rate);
            assert_eq!(reader.frame_count().get(), 8195);
            for (start, len) in [(8194, 1), (0, 8192), (8192, 3), (8191, 3), (0, 1)] {
                let start = FramePosition::new(start)?;
                let len = FrameLength::new(len)?;
                let part = reader.read_range(start, len)?;
                assert_eq!(part.sample_rate(), rate);
                assert_eq!(part.frames(), full.slice(start, len)?.frames());
            }
            for (start, len) in [(8195, 1), (8194, 2), (u64::MAX, 1), (1, u64::MAX)] {
                assert!(reader
                    .read_range(FramePosition::new(start)?, FrameLength::new(len)?)
                    .is_err());
            }
        }
        fs::remove_file(path)?;
        Ok(())
    }

    #[test]
    fn stereo_round_trip_and_invalid_io() -> Result<()> {
        let path = std::env::temp_dir().join(format!("daw-test-{}.wav", std::process::id()));
        let rate = SampleRate::new(44100)?;
        let audio = StereoBuffer::new(rate, vec![[-1.0, 0.5], [0.33, -0.123]])?;
        audio.write_wav24(&path)?;
        let bytes = fs::read(&path)?;
        assert_eq!(bytes.len(), 44 + 12);
        assert_eq!(&bytes[44..50], &[0, 0, 128, 0, 0, 64]);
        let decoded = StereoBuffer::read_wav(&path)?;
        assert_eq!(decoded.sample_rate(), rate);
        assert_eq!(decoded.frames().len(), 2);
        for (a, b) in decoded
            .frames()
            .iter()
            .flatten()
            .zip(audio.frames().iter().flatten())
        {
            assert!((a - b).abs() <= 0.5 / SCALE);
        }
        let invalid = StereoBuffer::new(SampleRate::new(u32::MAX)?, vec![[0.0; 2]])?;
        assert!(invalid.write_wav24(&path).is_err());
        assert_eq!(fs::read(&path)?, bytes);
        for index in [0, 4, 16, 22, 28, 32, 34, 40] {
            let mut damaged = bytes.clone();
            damaged[index] ^= 1;
            fs::write(&path, &damaged)?;
            assert!(StereoBuffer::read_wav(&path).is_err());
            assert_eq!(fs::read(&path)?, damaged);
        }
        fs::remove_file(path)?;
        Ok(())
    }
}
