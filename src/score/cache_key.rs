//! A stem depends on the compiled performance and decoded assets, not file
//! timestamps or the final mix. Debug representations are local to one build.
use super::{Project, StereoBuffer};
use crate::{Error, Result};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub(super) const BUILD_ID: &str = env!("DAW_BUILD_ID");

fn field(hash: &mut Sha256, value: &str) {
    hash.update((value.len() as u64).to_le_bytes());
    hash.update(value.as_bytes());
}

fn pcm(hash: &mut Sha256, buffer: &StereoBuffer) {
    hash.update(buffer.sample_rate().get().to_le_bytes());
    hash.update((buffer.frames().len() as u64).to_le_bytes());
    for [left, right] in buffer.frames() {
        hash.update(left.to_le_bytes());
        hash.update(right.to_le_bytes());
    }
}

pub(super) fn track(project: &Project, index: usize) -> Result<String> {
    let score = &project.score;
    let track = score
        .tracks
        .get(index)
        .ok_or_else(|| Error::invalid("unknown track index"))?;
    let mut hash = Sha256::new();
    field(&mut hash, BUILD_ID);
    hash.update(score.frames.to_le_bytes());
    hash.update(score.bpm.to_le_bytes());
    hash.update([u8::from(score.audible(track))]);
    field(&mut hash, &format!("{track:?}"));

    let mut instruments = BTreeSet::new();
    for e in score.events.iter().filter(|e| e.track == index) {
        // Exclude the numeric track index and section/pattern labels: inserting
        // another track or renaming a pattern need not invalidate this stem.
        field(&mut hash, "event");
        field(&mut hash, &e.voice);
        hash.update([u8::from(e.instrument), e.midi, e.velocity]);
        hash.update(e.start.to_le_bytes());
        hash.update(e.gate.to_le_bytes());
        hash.update(e.gain.to_le_bytes());
        hash.update(e.chord_size.to_le_bytes());
        hash.update(e.beat.to_le_bytes());
        field(&mut hash, &format!("{:?}", e.automation));
        if e.instrument {
            instruments.insert(e.voice.as_str());
            field(&mut hash, e.target.as_deref().unwrap_or(""));
            if let Some(target) = &e.target {
                instruments.insert(target.as_str());
            }
        }
    }
    for name in instruments {
        field(&mut hash, "instrument");
        field(&mut hash, name);
        if let Some(zones) = project.samples.get(name) {
            field(&mut hash, "sampler");
            hash.update([zones.len() as u8]);
            for zone in zones {
                hash.update([
                    zone.root_midi,
                    zone.low,
                    zone.high,
                    zone.velocity_min,
                    zone.velocity_max,
                ]);
                pcm(&mut hash, &zone.sample);
            }
        } else {
            let patch = project
                .bank
                .get("instruments")
                .and_then(|bank| bank.get(name))
                .ok_or_else(|| Error::invalid("missing instrument"))?;
            field(&mut hash, "synth");
            field(&mut hash, &format!("{patch:?}"));
            if let Some(source) = project.exciter(name) {
                field(&mut hash, "exciter");
                field(
                    &mut hash,
                    &format!("{:?}", project.bank["instruments"].get(source)),
                );
            }
            if let Some(grains) = project.granular(name)? {
                field(&mut hash, "granular");
                pcm(&mut hash, &project.audio[grains.source]);
            }
        }
    }

    let mut recordings = BTreeSet::new();
    for clip in score.recordings.iter().filter(|c| c.track == index) {
        field(&mut hash, "clip");
        field(&mut hash, &clip.source);
        hash.update(clip.start.to_le_bytes());
        hash.update(clip.offset.to_le_bytes());
        hash.update(clip.length.unwrap_or(u64::MAX).to_le_bytes());
        hash.update(clip.repeat.to_le_bytes());
        hash.update(clip.gain.to_le_bytes());
        recordings.insert(&clip.source);
    }
    for name in recordings {
        field(&mut hash, "recording");
        field(&mut hash, name);
        if let Some(stream) = project.streams.get(name) {
            stream.hash_pcm(&mut hash)?;
        } else {
            pcm(&mut hash, &project.audio[name]);
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SampleRate;
    use std::fs;

    #[test]
    fn decoded_assets_and_solo_affect_only_dependent_tracks() -> Result<()> {
        assert_eq!(BUILD_ID.len(), 64);
        let root = std::env::temp_dir().join(format!("daw-key-{}", std::process::id()));
        fs::create_dir(&root)?;
        let path = root.join("song.toml");
        fs::write(
            &path,
            r#"
[project]
bpm = 120
order = ["A"]
[tracks.A]
[tracks.B]
[instruments.hit]
mode = "sampler"
source = "hit"
[patterns.note]
instrument = "hit"
notes = "C4"
[sections.A]
bars = 1
parts = { A = ["note"] }
audio = [{track="B", source="take"}]
"#,
        )?;
        let write = |name: &str, value| {
            StereoBuffer::new(SampleRate::new(44100)?, vec![[value; 2]; 441])?
                .write_wav24(root.join(name))
        };
        write("hit.wav", 0.25)?;
        write("take.wav", 0.25)?;
        let first = Project::open(&path)?;
        let a = track(&first, 0)?;
        let b = track(&first, 1)?;
        write("hit.wav", 0.5)?;
        let second = Project::open(&path)?;
        assert_eq!(track(&first, 0)?, a);
        assert_ne!(track(&second, 0)?, a);
        assert_eq!(track(&second, 1)?, b);
        let changed_a = track(&second, 0)?;
        // Windows does not allow atomic replacement of an open recording.
        drop((first, second));
        write("take.wav", 0.5)?;
        let mut third = Project::open(&path)?;
        assert_eq!(changed_a, track(&third, 0)?);
        assert_ne!(track(&third, 1)?, b);
        third.score.tracks[1].solo = true;
        assert_ne!(changed_a, track(&third, 0)?);
        drop(third);
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn all_sampler_zones_contribute_even_when_not_played() -> Result<()> {
        let root = std::env::temp_dir().join(format!("daw-zones-{}", std::process::id()));
        fs::create_dir(&root)?;
        let path = root.join("song.toml");
        let song = r#"
[project]
bpm = 120
order = ["A"]
[tracks.A]
pan = -1
db = 0
[tracks.B]
[instruments.keys]
mode = "sampler"
zones = [
    {source="soft", root_midi=60, high=60, velocity_max=64},
    {source="hard", root_midi=60, high=60, velocity_min=65},
    {source="upper", root_midi=72, low=61},
]
[patterns.note]
instrument = "keys"
step = 1
notes = "C4@64 C4@65 . ."
[sections.A]
bars = 1
parts = { A = ["note"] }
"#;
        fs::write(&path, song)?;
        let write = |name: &str, value| {
            StereoBuffer::new(SampleRate::new(44100)?, vec![[value; 2]; 441])?
                .write_wav24(root.join(name))
        };
        write("soft.wav", 0.25)?;
        write("hard.wav", -0.25)?;
        assert!(Project::open(&path).is_err());
        write("upper.wav", 0.125)?;
        let first = Project::open(&path)?;
        let stem = first.render_track(0)?;
        assert!(stem.frames()[0][0] > 0.);
        assert!(stem.frames()[22050][0] < 0.);
        write("upper.wav", 0.5)?;
        let second = Project::open(&path)?;
        assert_ne!(track(&first, 0)?, track(&second, 0)?);
        assert_eq!(track(&first, 1)?, track(&second, 1)?);
        assert_eq!(stem.frames(), second.render_track(0)?.frames());
        fs::write(&path, song.replace("low=61", "low=62"))?;
        assert_ne!(track(&second, 0)?, track(&Project::open(&path)?, 0)?);
        for invalid in [
            song.replace("low=61", "low=60"),
            song.replace("velocity_max=64", "velocity_max=63"),
            song.replace("velocity_min=65", "velocity_min=0"),
            song.replace("root_midi=72, ", ""),
            song.replace("low=61", "low=61, high=60"),
            song.replace("zones =", "source='soft'\nzones ="),
            song.replace("upper", "../upper"),
        ] {
            fs::write(&path, invalid)?;
            assert!(Project::open(&path).is_err());
        }
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn granular_tracks_depend_on_decoded_source_and_grain_settings() -> Result<()> {
        let root = std::env::temp_dir().join(format!("daw-grains-{}", std::process::id()));
        fs::create_dir(&root)?;
        let path = root.join("song.toml");
        let song = r#"
[project]
bpm = 120
order = ["A"]
[tracks.A]
[tracks.B]
[instruments.cloud]
mode = "granular"
source = "wind"
grain_ms = 5
position = 0
root_midi = 72
release = 0.1
[patterns.note]
instrument = "cloud"
step = 1
notes = "C4 . . ."
[sections.A]
bars = 1
parts = { A = ["note"] }
"#;
        fs::write(&path, song)?;
        let write = |value: f64| {
            StereoBuffer::new(SampleRate::new(44100)?, vec![[value, -value]; 11])?
                .write_wav24(root.join("wind.wav"))
        };
        assert!(Project::open(&path).is_err());
        write(0.25)?;
        let first = Project::open(&path)?;
        let stem = first.render_track(0)?;
        let frames = stem.frames();
        assert_eq!(frames, first.render_track(0)?.frames());
        assert!(frames[1024][0] > 0. && frames[1024][1] < 0.);
        assert!(frames[23000][0] > 0.);
        assert_eq!(frames[26460], [0.; 2]);
        write(-0.25)?;
        let second = Project::open(&path)?;
        assert!(second.render_track(0)?.frames()[1024][0] < 0.);
        assert_ne!(track(&first, 0)?, track(&second, 0)?);
        assert_eq!(track(&first, 1)?, track(&second, 1)?);
        fs::write(&path, song.replace("grain_ms = 5", "grain_ms = 500"))?;
        assert_ne!(track(&second, 0)?, track(&Project::open(&path)?, 0)?);
        for invalid in [
            song.replace("grain_ms = 5", "grain_ms = 4"),
            song.replace("position = 0", "position = 1.1"),
            song.replace("root_midi = 72", "root_midi = 128"),
            song.replace("wind", "../wind"),
        ] {
            fs::write(&path, invalid)?;
            assert!(Project::open(&path).is_err());
        }
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
