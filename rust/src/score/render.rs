//! Render a compiled score into stems with independent FX tails. No file access, normalization or mastering.
mod blocks;
mod morph;
use super::{Event, Project, Track};
use crate::{
    audio::{frame_at, StereoBuffer},
    instrument,
    sampler::SampleNote,
    Error, FrameLength, FramePosition, Result, SampleRate,
};
use std::f64::consts::{FRAC_PI_4, TAU};

const RATE: f64 = 44100.;

// Two independent uniform variates mapped to a Gaussian. Each hat restarts the same sequence.
fn noise(state: &mut u32) -> f64 {
    let mut uniform = || {
        *state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        (f64::from(*state) + 0.5) / 4294967296.
    };
    (-2. * uniform().ln()).sqrt() * (TAU * uniform()).cos()
}

fn builtin(event: &Event) -> Result<StereoBuffer> {
    let rate = SampleRate::new(RATE as u32)?;
    let voice = event.voice.as_str();
    let gate = event.gate as f64 / RATE * 0.96;
    let release = if voice == "bass" { 0.045 } else { 0.23 };
    let duration = match voice {
        "kick" => 0.52,
        "hat" => 0.11,
        "keys" | "bass" => gate + release,
        _ => return Err(Error::invalid("unsupported built-in voice")),
    };
    let count = frame_at(rate, duration)?.get();
    let mut seed = 83;
    let mut previous = 0.;
    let hz = 440. * ((f64::from(event.midi) - 69.) / 12.).exp2();
    let gain = 0.65 * f64::from(event.velocity) / 96.;
    let mut frames = Vec::with_capacity(count as usize);
    for n in 0..count {
        let t = n as f64 / RATE;
        let sample = match voice {
            "kick" => (TAU * (49. * t + 3.2 * (1. - (-45. * t).exp()))).sin() * (-9. * t).exp(),
            "hat" => {
                let next = noise(&mut seed);
                let diff = next - previous;
                previous = next;
                0.13 * diff * (-58. * t).exp()
            }
            _ => {
                let angle = TAU * hz * t;
                let second = (2. * angle).sin();
                let raw = if voice == "keys" {
                    (angle + 0.75 * (-6. * t).exp() * second).sin() * (-1.4 * t).exp()
                } else {
                    (1.5 * angle.sin() + 0.34 * second).tanh()
                };
                raw * (t / 0.005).min(1.) * (1. - (t - gate).max(0.) / release).max(0.).powi(2)
            }
        };
        frames.push([sample * gain; 2]);
    }
    StereoBuffer::new(rate, frames)
}

fn level(lane: &[[f64; 2]], beat: f64) -> f64 {
    match lane.partition_point(|p| p[0] <= beat) {
        0 => lane.first().map_or(1., |p| p[1]),
        n if n == lane.len() => lane[n - 1][1],
        n => {
            let [a, x] = lane[n - 1];
            let [b, y] = lane[n];
            x + (y - x) * ((beat - a) / (b - a))
        }
    }
}

fn channel_gains(track: &Track) -> [f64; 2] {
    let angle = (track.pan + 1.) * FRAC_PI_4;
    let gain = 10_f64.powf(track.db / 20.);
    [gain * angle.cos(), gain * angle.sin()]
}

#[derive(Default, Clone, Copy)]
pub(super) struct Activity {
    pub dry_peak: f64,
    pub fader_peak: f64,
    pub active_frames: u64,
}

// Parallel feedback combs with RT60 in seconds. Cap the tail at the arrangement boundary.
fn process(track: &Track, frames: &mut [[f64; 2]]) {
    for (channel, gain) in channel_gains(track).into_iter().enumerate() {
        if track.reverb > 0. {
            super::fx::reverb_channel(frames, channel, track.reverb, track.decay);
        }
        for frame in frames.iter_mut() {
            frame[channel] *= gain;
        }
    }
}

impl Project {
    fn note(&self, event: &Event) -> Result<StereoBuffer> {
        if !event.instrument {
            return builtin(event);
        }
        let note = self.patch_note(event, &event.voice)?;
        if let Some(target) = &event.target {
            let other = self.patch_note(event, target)?;
            return morph::blend(event, self.score.bpm, &note, &other);
        }
        Ok(note)
    }

    fn patch_note(&self, event: &Event, voice: &str) -> Result<StereoBuffer> {
        let gate = FrameLength::new(event.gate)?;
        if let Some(zones) = self.samples.get(voice) {
            let zone = crate::sampler::Zone::select(zones, event.midi, event.velocity)?;
            return SampleNote {
                root_midi: zone.root_midi,
                midi: event.midi,
                start: FramePosition::new(0)?,
                gate,
                velocity: event.velocity,
                level: 1.,
            }
            .render(&zone.sample);
        }
        if let Some(patch) = self.granular(voice)? {
            return patch.render(&self.audio[patch.source], event.midi, event.velocity, gate);
        }
        instrument::render_parsed(&self.bank, voice, event.midi, event.velocity, gate)
    }

    pub fn render_track(&self, index: usize) -> Result<StereoBuffer> {
        self.render_stem(index, None)
    }

    pub(super) fn render_stem(
        &self,
        index: usize,
        activity: Option<&mut [Activity]>,
    ) -> Result<StereoBuffer> {
        let track = self
            .score
            .tracks
            .get(index)
            .ok_or_else(|| Error::invalid("unknown track index"))?;
        let mut frames = vec![[0.; 2]; self.score.frames as usize];
        if !self.score.audible(track) {
            return StereoBuffer::new(SampleRate::new(RATE as u32)?, frames);
        }
        for clip in self.score.recordings.iter().filter(|c| c.track == index) {
            self.recorded_clip(clip).add(0, &mut frames)?;
        }
        // Recordings are wholly inside their sections. Only quality checks need
        // a parallel dry mix, bounded by one stem irrespective of polyphony.
        let mut local = activity.map(|peaks| (peaks, frames.clone()));
        let step = self.score.bpm / (60. * RATE);
        for event in self.score.events.iter().filter(|e| e.track == index) {
            let dest = frames
                .get_mut(event.start as usize..)
                .ok_or_else(|| Error::invalid("event outside score"))?;
            let note = self.note(event)?;
            let gain = event.gain / (event.chord_size as f64).sqrt();
            let lane = event.automation.get("level");
            for (n, (target, sample)) in dest.iter_mut().zip(note.frames()).enumerate() {
                let volume =
                    gain * lane.map_or(1., |points| level(points, event.beat + n as f64 * step));
                let sample = [volume * sample[0], volume * sample[1]];
                target[0] += sample[0];
                target[1] += sample[1];
                if let Some((_, dry)) = local.as_mut() {
                    let pos = event.start as usize + n;
                    if pos < self.score.sections[event.section].end as usize {
                        dry[pos][0] += sample[0];
                        dry[pos][1] += sample[1];
                    }
                }
            }
        }
        if let Some((peaks, dry)) = local {
            let [l, r] = channel_gains(track);
            for (slot, s) in peaks.iter_mut().zip(&self.score.sections) {
                for [a, b] in &dry[s.start as usize..s.end as usize] {
                    slot.dry_peak = slot.dry_peak.max(a.abs()).max(b.abs());
                    let level = (a * l).abs().max((b * r).abs());
                    slot.fader_peak = slot.fader_peak.max(level);
                    // -100 dBFS. Overlaps count once; earlier tails and reverb count zero.
                    slot.active_frames += u64::from(level >= 1e-5);
                }
            }
        }
        super::fx::process(track, &mut frames)?;
        process(track, &mut frames);
        StereoBuffer::new(SampleRate::new(RATE as u32)?, frames)
    }

    pub fn render(&self) -> Result<StereoBuffer> {
        if blocks::supported(self) {
            return blocks::render(self);
        }
        self.render_with(|i| self.render_track(i))
    }

    pub(super) fn render_with(
        &self,
        stem_for: impl FnMut(usize) -> Result<StereoBuffer>,
    ) -> Result<StereoBuffer> {
        self.mix_stems(None, stem_for)
    }

    pub(super) fn mix_stems(
        &self,
        extended_track: Option<usize>,
        mut stem_for: impl FnMut(usize) -> Result<StereoBuffer>,
    ) -> Result<StereoBuffer> {
        if self.score.tracks.is_empty() {
            return Err(Error::invalid("empty track list"));
        }
        let mut frames = vec![[0.; 2]; self.score.render_frames()];
        for index in 0..self.score.tracks.len() {
            let stem = stem_for(index)?;
            let expected = self.score.track_frames(&self.score.tracks[index]);
            if extended_track == Some(index) && stem.frames().len() >= expected {
                if stem.frames().len() > frames.len() {
                    frames.resize(stem.frames().len(), [0.; 2]);
                }
            } else if stem.frames().len() != expected {
                return Err(Error::invalid("unexpected track length"));
            }
            for (target, src) in frames.iter_mut().zip(stem.frames()) {
                target[0] += src[0];
                target[1] += src[1];
            }
        }
        StereoBuffer::new(SampleRate::new(RATE as u32)?, frames)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::score::compiler::compile;

    fn project(song: &str) -> Result<Project> {
        Ok(Project {
            doc: song.parse().unwrap(),
            score: compile(&song.parse().unwrap())?,
            definitions: Default::default(),
            root: Default::default(),
            bank: toml::Value::Table(Default::default()),
            samples: Default::default(),
            audio: Default::default(),
            streams: Default::default(),
            master: None,
        })
    }

    #[test]
    fn included_tines_matches_standalone_preview() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("daw-tines-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        let bank = include_str!("../../../examples/sound/tines-hard.toml");
        std::fs::write(dir.join("bank.toml"), bank)?;
        let path = dir.join("song.toml");
        std::fs::write(
            &path,
            r#"
include = ["bank.toml"]
[project]
bpm = 100
order = ["A"]
[tracks.Lead]
pan = -1
db = 0
[patterns.line]
instrument = "tines"
step = 1
notes = "A4@48 . A4@112 ."
[sections.A]
bars = 1
parts = {Lead = ["line"]}
"#,
        )?;
        let song = Project::open(&path);
        std::fs::remove_dir_all(dir)?;
        let song = song?;
        let mix = song.render()?;
        for (offset, velocity) in [(0, 48), (52920, 112)] {
            let note = instrument::render(bank, "tines", 69, velocity, FrameLength::new(26460)?)?;
            for (i, frame) in note.frames().iter().enumerate() {
                assert_eq!(mix.frames()[offset + i], [frame[0], 0.]);
            }
        }
        Ok(())
    }

    #[test]
    fn sampler_velocity_gain_rest_and_level() -> Result<()> {
        let mut song = project(
            r#"
[project]
bpm=120
order=['A']
[tracks.Piano]
pan=-1
db=0
[instruments.x]
mode='sampler'
[patterns.line]
instrument='x'
gain=0.5
step=1
notes='C4@48 - . E4@80'
automation={level=[[0,0],[1,1]]}
[sections.A]
bars=1
parts={Piano=['line']}
"#,
        )?;
        let sample = StereoBuffer::new(SampleRate::new(44100)?, vec![[1.; 2]; 44100])?;
        song.samples.insert(
            "x".into(),
            vec![crate::sampler::Zone::single(60, sample.into())],
        );
        let out = song.render()?;
        let f = out.frames();
        assert_eq!(f.len(), 88200);
        assert_eq!(f[0], [0.; 2]);
        assert_eq!(f[11025], [0.125, 0.]);
        assert_eq!(f[44099], [0.25, 0.]);
        assert!(f[44100..66150].iter().all(|x| *x == [0.; 2]));
        assert_eq!(f[66150], [0.5 * 80. / 96., 0.]);
        Ok(())
    }

    #[test]
    fn quality_observation_does_not_change_polyphonic_tails() -> Result<()> {
        let song = project(
            r#"
[project]
bpm=300
order=["A","B","C"]
[tracks.Keys]
[patterns.chord]
voice="keys"
notes="C4+E4+G4+B4+D5+F5+A5+C6"
step=1
[sections.A]
bars=1
parts={Keys=["chord","chord","chord","chord"]}
[sections.B]
bars=1
[sections.C]
extends="A"
"#,
        )?;
        let mut peaks = [Activity::default(); 3];
        let observed = song.render_stem(0, Some(&mut peaks))?;
        assert_eq!(song.render_track(0)?.frames(), observed.frames());
        assert!(peaks[0].dry_peak > 0. && peaks[0].dry_peak == peaks[2].dry_peak);
        assert_eq!(peaks[1].dry_peak, 0.);
        let b = &song.score.sections[1];
        assert!(observed.frames()[b.start as usize..b.end as usize]
            .iter()
            .any(|f| f[0] != 0.));
        Ok(())
    }

    #[test]
    fn deterministic_stems_sum_without_mastering() -> Result<()> {
        let song = project(
            r#"
[project]
bpm=300
order=['A']
[tracks.A]
effects={reverb=0.2,decay=0.5}
[tracks.B]
db=-10
[patterns.x]
voice='keys'
notes='C4+E4'
[patterns.y]
voice='bass'
notes='A2'
[patterns.z]
voice='kick'
notes='x'
[patterns.h]
voice='hat'
notes='x'
[sections.A]
bars=1
clips=[{track='A',pattern='x'},{track='A',pattern='y'},{track='B',pattern='z'},{track='B',pattern='h'}]
"#,
        )?;
        let a = song.render_track(0)?;
        let b = song.render_track(1)?;
        assert!(a.peak() > 0. && b.peak() > 0.);
        assert!(song.render_track(2).is_err());
        let full = song.render()?;
        assert_eq!(full.frames().len(), 35280);
        assert_eq!(full.frames(), a.mix(&b)?.frames());
        Ok(())
    }
}
