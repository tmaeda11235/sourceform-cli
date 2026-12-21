//! Recorded audio is read in aligned blocks; instruments still need random
//! access to their entire source. Never reopen a path between fingerprinting
//! and rendering, and reject inconsistent rereads of the same PCM block.
use super::{Project, Recording};
use crate::{audio::WavReader, Error, FrameLength, FramePosition, Result};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path, sync::Mutex, time::SystemTime};

const BLOCK: usize = 8192;

struct Input {
    reader: WavReader,
    seen: BTreeMap<usize, [u8; 32]>,
}

pub(super) struct Stream {
    pub(super) len: u64,
    bytes: u64,
    modified: SystemTime,
    input: Mutex<Input>,
}

impl Stream {
    pub(super) fn open(path: &Path) -> Result<Self> {
        let reader = WavReader::open(path)?;
        if reader.sample_rate().get() != 44100 {
            return Err(Error::invalid("expected 44100 Hz recording"));
        }
        let meta = reader.metadata()?;
        Ok(Self {
            len: reader.frame_count().get(),
            bytes: meta.len(),
            modified: meta.modified()?,
            input: Mutex::new(Input {
                reader,
                seen: BTreeMap::new(),
            }),
        })
    }

    fn check(&self, reader: &WavReader) -> Result<()> {
        let meta = reader.metadata()?;
        if meta.len() != self.bytes || meta.modified()? != self.modified {
            return Err(Error::invalid("recording changed; reopen the score"));
        }
        Ok(())
    }

    fn block(&self, start: usize) -> Result<crate::audio::StereoBuffer> {
        let mut input = self
            .input
            .lock()
            .map_err(|_| Error::invalid("recording lock failed"))?;
        self.check(&input.reader)?;
        let len = (self.len as usize - start).min(BLOCK);
        let block = input.reader.read_range(
            FramePosition::new(start as u64)?,
            FrameLength::new(len as u64)?,
        )?;
        self.check(&input.reader)?;
        let mut hash = Sha256::new();
        update(&mut hash, block.frames());
        let digest: [u8; 32] = hash.finalize().into();
        if *input.seen.entry(start).or_insert(digest) != digest {
            return Err(Error::invalid("recording block changed; reopen the score"));
        }
        Ok(block)
    }

    // Same canonical PCM bytes as a fully decoded source, including unused
    // ranges. An uncached render only reads blocks intersecting placements.
    pub(super) fn hash_pcm(&self, hash: &mut Sha256) -> Result<()> {
        hash.update(44100u32.to_le_bytes());
        hash.update(self.len.to_le_bytes());
        for start in (0..self.len as usize).step_by(BLOCK) {
            update(hash, self.block(start)?.frames());
        }
        Ok(())
    }
}

fn update(hash: &mut Sha256, frames: &[[f64; 2]]) {
    let mut bytes = [0; 4096];
    for block in frames.chunks(bytes.len() / 16) {
        let buffer = &mut bytes[..block.len() * 16];
        for (dst, sample) in buffer.chunks_exact_mut(8).zip(block.iter().flatten()) {
            dst.copy_from_slice(&sample.to_le_bytes());
        }
        hash.update(&*buffer);
    }
}

enum Source<'a> {
    File(&'a Stream),
    Memory(&'a [[f64; 2]]),
}

pub(super) struct Clip<'a> {
    pub(super) start: usize,
    pub(super) end: usize,
    offset: usize,
    len: usize,
    gain: f64,
    source: Source<'a>,
}

impl Project {
    pub(super) fn recorded_clip(&self, clip: &Recording) -> Clip<'_> {
        let (source, total) = if let Some(file) = self.streams.get(&clip.source) {
            (Source::File(file), file.len as usize)
        } else {
            let frames = self.audio[&clip.source].frames();
            (Source::Memory(frames), frames.len())
        };
        let offset = clip.offset as usize;
        let len = clip.length.map_or(total - offset, |n| n as usize);
        let start = clip.start as usize;
        Clip {
            start,
            end: start + len * clip.repeat,
            offset,
            len,
            gain: clip.gain,
            source,
        }
    }
}

impl Clip<'_> {
    pub(super) fn add(&self, start: usize, stem: &mut [[f64; 2]]) -> Result<()> {
        let mut at = self.start.max(start);
        let end = self.end.min(start + stem.len());
        let mut last = None;
        let mut buffer = None;
        while at < end {
            let within = (at - self.start) % self.len;
            let pos = self.offset + within;
            let samples = match self.source {
                Source::Memory(frames) => &frames[pos..],
                Source::File(file) => {
                    let block = pos / BLOCK * BLOCK;
                    if last != Some(block) {
                        buffer = Some(file.block(block)?);
                        last = Some(block);
                    }
                    &buffer.as_ref().unwrap().frames()[pos - block..]
                }
            };
            let count = (self.len - within).min(end - at).min(samples.len());
            let first = at - start;
            for (dst, src) in stem[first..first + count].iter_mut().zip(samples) {
                dst[0] += src[0] * self.gain;
                dst[1] += src[1] * self.gain;
            }
            at += count;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{audio::StereoBuffer, SampleRate};
    use std::fs;

    #[test]
    fn partial_recording_matches_shared_full_decode_and_rejects_edits() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("daw-partial-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let path = dir.join("song.toml");
        let wav = dir.join("take.wav");
        let song = r#"
[project]
bpm=120
order=["A"]
[tracks.Mix]
pan=0.2
[sections.A]
bars=1
audio=[
    {track="Mix",source="take",offset_seconds=0.01,duration_seconds=0.25,repeat=3},
    {track="Mix",source="take",start_beat=1,gain=0.3,duration_seconds=0.1}
]
"#;
        fs::write(&path, song)?;
        let frames = (0..66000).map(|n| [n as f64 / 66000., -0.4]).collect();
        StereoBuffer::new(SampleRate::new(44100)?, frames)?.write_wav24(&wav)?;
        let partial = Project::open(&path)?;
        assert!(partial.audio.is_empty());
        let actual = partial.render()?;
        {
            let input = partial.streams["take"].input.lock().unwrap();
            assert_eq!(input.seen.keys().copied().collect::<Vec<_>>(), [0, BLOCK]);
        }
        // A sampler sharing the recording forces the eager path.
        fs::write(
            &path,
            format!("{song}\n[instruments.shared]\nmode='sampler'\nsource='take'\n"),
        )?;
        let full = Project::open(&path)?;
        assert!(full.streams.is_empty());
        assert_eq!(actual.frames(), full.render()?.frames());
        assert_eq!(actual.frames(), partial.render_track(0)?.frames());
        assert_eq!(partial.test()?, full.test()?);
        let (stored, report) = partial.render_cached()?;
        assert_eq!(actual.frames(), stored.frames());
        assert!(report.contains("stored"));
        let (cached, report) = full.render_cached()?;
        assert!(report.contains("hit"));
        assert_eq!(cached.frames(), actual.frames());

        let mut data = fs::read(&wav)?;
        data[44 + 441 * 6] ^= 1;
        fs::write(&wav, &data)?;
        assert!(partial.render().is_err());
        assert!(partial.render_cached().is_err());
        fs::write(&path, song)?;
        let changed = Project::open(&path)?;
        assert!(changed.render_cached()?.1.contains("stored"));
        fs::write(&wav, &data[..44])?;
        assert!(changed.render_track(0).is_err());
        assert!(Project::open(&path).is_err());
        drop((partial, changed));
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
