//! Opt-in, lossless cache for post-fader stems in a trusted local project.
use super::{cache_key, Project};
use crate::{audio::StereoBuffer, Error, Result, SampleRate};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

fn directory(root: &Path) -> Result<PathBuf> {
    let mut dir = root.to_owned();
    for part in [".score-build", "stems-v1"] {
        dir.push(part);
        match fs::create_dir(&dir) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            result => result?,
        }
        if !dir.symlink_metadata()?.is_dir() || dir.canonicalize()? != dir {
            return Err(Error::invalid("unsafe track cache directory"));
        }
    }
    Ok(dir)
}

// Raw stereo f64 LE followed by SHA256(key || PCM). A torn write, a
// misplaced file or invalid samples must never count as a hit.
const BLOCK: usize = 1024;
const BYTES: usize = 16;

fn read(path: &Path, key: &str, count: usize) -> Result<StereoBuffer> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file()
        || meta.len() != count as u64 * BYTES as u64 + 32
        || path.canonicalize()? != path
    {
        return Err(Error::invalid("invalid track cache entry"));
    }
    let mut file = File::open(path)?;
    let mut digest = Sha256::new_with_prefix(key.as_bytes());
    let mut frames = vec![[0.; 2]; count];
    let mut buffer = [0; BLOCK * BYTES];
    for chunk in frames.chunks_mut(BLOCK) {
        let bytes = &mut buffer[..chunk.len() * BYTES];
        file.read_exact(bytes)?;
        digest.update(&*bytes);
        for (sample, encoded) in chunk.iter_mut().flatten().zip(bytes.chunks_exact(8)) {
            *sample = f64::from_le_bytes(encoded.try_into().unwrap());
        }
    }
    let mut expected = [0; 32];
    file.read_exact(&mut expected)?;
    if digest.finalize()[..] != expected {
        return Err(Error::invalid("track cache checksum mismatch"));
    }
    StereoBuffer::new(SampleRate::new(44100)?, frames)
}

fn store(path: &Path, key: &str, stem: &StereoBuffer) -> Result<()> {
    // Other writers and pre-existing entries are never overwritten. Readers
    // treat any incomplete entry as a miss and render their own copy.
    let mut file = OpenOptions::new().create_new(true).write(true).open(path)?;
    let mut digest = Sha256::new_with_prefix(key.as_bytes());
    let mut buffer = [0; BLOCK * BYTES];
    for chunk in stem.frames().chunks(BLOCK) {
        let bytes = &mut buffer[..chunk.len() * BYTES];
        for (sample, encoded) in chunk.iter().flatten().zip(bytes.chunks_exact_mut(8)) {
            encoded.copy_from_slice(&sample.to_le_bytes());
        }
        file.write_all(bytes)?;
        digest.update(&*bytes);
    }
    file.write_all(&digest.finalize())?;
    Ok(())
}

impl Project {
    pub(super) fn render_cached(&self) -> Result<(StereoBuffer, String)> {
        let dir = directory(&self.root)?;
        let mut entries = Vec::new();
        let mix = self.render_with(|index| {
            let track = &self.score.tracks[index];
            let key = cache_key::track(self, index)?;
            let path = dir.join(format!("{key}.pcm"));
            let (stem, status) = match read(&path, &key, self.score.track_frames(track)) {
                Ok(stem) => (stem, "hit"),
                Err(_) => {
                    let stem = self.render_track(index)?;
                    let status = if store(&path, &key, &stem).is_ok() {
                        "stored"
                    } else {
                        "uncached"
                    };
                    (stem, status)
                }
            };
            entries.push(json!({"track":track.name,"key":key,"status":status}));
            Ok(stem)
        })?;
        let report = json!({
            "engine": env!("CARGO_PKG_VERSION"),
            "build_id": cache_key::BUILD_ID,
            "model": null,
            "inference_runtime": null,
            "tracks": entries
        });
        Ok((mix, report.to_string()))
    }
}
