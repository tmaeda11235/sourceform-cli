//! Render the full mix before extracting one contiguous listening interval.
use super::{master, notes::Selection, Project};
use crate::{audio::frame_at, Error, FrameLength, Result, SampleRate};
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
};

impl Project {
    /// Write a mastered stereo preview for one half-open absolute beat range.
    pub fn preview(&self, start: f64, end: f64) -> Result<PathBuf> {
        let (first, len) = self.preview_range(start, end)?;
        let mix = master::process(self.render()?, self.master.as_ref())?;
        let preview = mix.slice(first, len)?;
        let file = self.new_build_dir()?.join("preview.wav");
        preview.write_wav24(&file)?;
        Ok(file)
    }

    pub(super) fn preview_range(
        &self,
        start: f64,
        end: f64,
    ) -> Result<(crate::FramePosition, FrameLength)> {
        let score = &self.score;
        if !(0. <= start && start < end && end <= (score.bars * score.beats_per_bar) as f64) {
            return Err(Error::invalid("invalid preview beat range"));
        }
        let rate = SampleRate::new(44100)?;
        let first = frame_at(rate, start * 60. / score.bpm)?;
        let stop = frame_at(rate, end * 60. / score.bpm)?;
        let len = FrameLength::new(stop.get() - first.get())?;
        Ok((first, len))
    }
}

pub fn run(args: &[String]) -> Result<()> {
    let [song, flags @ ..] = args else {
        return Err(Error::invalid("expected score preview SONG.toml RANGE"));
    };
    if flags.is_empty()
        || flags.chunks(2).any(|pair| {
            !matches!(
                pair[0].as_str(),
                "--section" | "--occurrence" | "--bars" | "--beats"
            )
        })
    {
        return Err(Error::invalid("expected --section, --bars or --beats"));
    }
    let project = Project::open(Path::new(song))?;
    let selection = Selection::resolve(&project.score, flags)?;
    let &[(a, b)] = selection.ranges.as_slice() else {
        return Err(Error::invalid("repeated section requires --occurrence"));
    };
    let path = project.preview(a, b)?;
    writeln!(io::stdout().lock(), "{}", path.display())?;
    Ok(())
}
