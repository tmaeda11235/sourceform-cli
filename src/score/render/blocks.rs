//! Mix dry tracks without retaining a song-length stem.
use super::{channel_gains, level, Error, Event, Project, Result, SampleRate, StereoBuffer, RATE};

const BLOCK: usize = 8192;

pub(super) fn supported(project: &Project) -> bool {
    let score = &project.score;
    !score.tracks.is_empty()
        && score
            .tracks
            .iter()
            .all(|t| t.fx.is_empty() && t.reverb == 0.)
        && score.events.iter().all(|e| e.start < score.frames)
        && score.events.windows(2).all(|w| w[0].start <= w[1].start)
}

struct Note<'a> {
    event: &'a Event,
    audio: StereoBuffer,
}

pub(super) fn render(project: &Project) -> Result<StereoBuffer> {
    let score = &project.score;
    let mut mix = vec![[0.; 2]; score.frames as usize];
    let mut scratch = vec![[0.; 2]; BLOCK];
    let step = score.bpm / (60. * RATE);
    for (index, track) in score.tracks.iter().enumerate() {
        if !score.audible(track) {
            continue;
        }
        let [left, right] = channel_gains(track);
        let mut clips = Vec::new();
        for c in score.recordings.iter().filter(|c| c.track == index) {
            clips.push(project.recorded_clip(c));
        }
        let mut events = score.events.iter().filter(|e| e.track == index).peekable();
        let mut active = Vec::new();
        for (i, output) in mix.chunks_mut(BLOCK).enumerate() {
            let start = i * BLOCK;
            let end = start + output.len();
            // Keep onset order, including ties. Each note runs once so noise,
            // release and automation do not restart at the next block.
            while let Some(&event) = events.peek().filter(|e| e.start < end as u64) {
                active.push(Note {
                    event,
                    audio: project.note(event)?,
                });
                events.next();
            }
            let mut overlapping = clips
                .iter()
                .filter(|c| c.start < end && c.end > start)
                .peekable();
            if active.is_empty() && overlapping.peek().is_none() {
                continue;
            }
            let stem = &mut scratch[..output.len()];
            stem.fill([0.; 2]);
            for clip in overlapping {
                clip.add(start, stem)?;
            }
            for note in &active {
                let e = note.event;
                let onset = e.start as usize;
                let offset = start.saturating_sub(onset);
                let samples = &note.audio.frames()[offset..];
                let gain = e.gain / (e.chord_size as f64).sqrt();
                let lane = e.automation.get("level");
                let dest = &mut stem[onset.saturating_sub(start)..];
                for (n, (target, sample)) in dest.iter_mut().zip(samples).enumerate() {
                    let beat = e.beat + (offset + n) as f64 * step;
                    let volume = gain * lane.map_or(1., |points| level(points, beat));
                    target[0] += volume * sample[0];
                    target[1] += volume * sample[1];
                }
            }
            active.retain(|note| note.audio.frames().len() > end - note.event.start as usize);
            for (target, src) in output.iter_mut().zip(stem) {
                target[0] += src[0] * left;
                target[1] += src[1] * right;
            }
        }
        if events.next().is_some() {
            return Err(Error::invalid("event outside score"));
        }
    }
    StereoBuffer::new(SampleRate::new(RATE as u32)?, mix)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::score::compiler::compile;

    #[test]
    fn repeated_audio_and_instruments_match_full_stems() -> Result<()> {
        let doc = r#"
[project]
bpm=120
order=['A']
[tracks.Mix]
pan=-0.3
[instruments.s]
mode='sampler'
[instruments.tines]
mode='fm'
[patterns.sample]
instrument='s'
notes='E4 - . C4'
step=1
[patterns.fm]
instrument='tines'
notes='C4 . . A4'
step=1
[sections.A]
bars=1
parts.Mix=['sample','fm']
audio=[
    {track='Mix',source='take',start_beat=1,offset_seconds=0.01,repeat=2},
    {track='Mix',source='take',duration_seconds=0.25,repeat=8,gain=0.3}
]
"#
        .parse::<toml::Value>()
        .unwrap();
        let source = std::sync::Arc::new(StereoBuffer::new(
            SampleRate::new(44100)?,
            (0..22050).map(|n| [n as f64 / 22050., -0.4]).collect(),
        )?);
        let p = Project {
            score: compile(&doc)?,
            doc,
            definitions: Default::default(),
            root: Default::default(),
            bank: include_str!("../../../tests/fixtures/sound/tines-hard.toml")
                .parse()
                .unwrap(),
            samples: [(
                "s".into(),
                vec![crate::sampler::Zone::single(60, source.clone())],
            )]
            .into(),
            audio: [("take".into(), source)].into(),
            streams: Default::default(),
            master: None,
        };
        assert!(supported(&p));
        assert_eq!(p.render()?.frames(), p.render_track(0)?.frames());
        Ok(())
    }

    #[test]
    fn dry_blocks_match_full_stems() -> Result<()> {
        let doc = r#"
[project]
bpm=120
order=['A']
[tracks.B]
db=-6
pan=0.2
[tracks.H]
[patterns.b]
voice='bass'
notes='C2 D2 E2 F2'
step=1
[patterns.h]
voice='hat'
notes='x . . .'
step=1
[sections.A]
bars=1
parts.B=['b']
parts.H=['h']
"#
        .parse::<toml::Value>()
        .unwrap();
        let mut p = Project {
            score: compile(&doc)?,
            doc,
            definitions: Default::default(),
            root: Default::default(),
            bank: toml::Value::Table(Default::default()),
            samples: Default::default(),
            audio: Default::default(),
            streams: Default::default(),
            master: None,
        };
        for (event, onset) in p
            .score
            .events
            .iter_mut()
            .zip([0, BLOCK - 1, BLOCK, BLOCK, 88000])
        {
            event.start = onset as u64;
            event
                .automation
                .insert("level".into(), vec![[0., 0.3], [4., 1.]]);
        }
        assert!(supported(&p));
        let reference = p.render_with(|i| p.render_track(i))?;
        assert_eq!(p.render()?.frames(), reference.frames());
        p.score.tracks[0].reverb = 0.2;
        assert!(!supported(&p));
        Ok(())
    }
}
