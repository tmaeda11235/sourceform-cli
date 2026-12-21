//! Exact full-song metering. Selecting a track controls reporting, never routing.
use super::{master, notes::Selection, Project};
use crate::{
    audio::{frame_at, StereoBuffer},
    Error, Result, SampleRate,
};
use serde_json::{json, Value};
use std::{
    io::{self, Write},
    path::Path,
};

fn levels(frames: &[[f64; 2]]) -> Value {
    let peak = frames.iter().flatten().fold(0f64, |p, v| p.max(v.abs()));
    let rms = if peak == 0. {
        0.
    } else {
        let energy: f64 = frames.iter().flatten().map(|v| (v / peak).powi(2)).sum();
        peak * (energy / (2. * frames.len() as f64)).sqrt()
    };
    let db = |v: f64| (v > 0.).then(|| 20. * v.log10());
    json!({"peak":peak,"rms":rms,"peak_dbfs":db(peak),"rms_dbfs":db(rms)})
}

pub(super) fn report(project: &Project, selection: &Selection) -> Result<Value> {
    let score = &project.score;
    if score.tracks.is_empty() {
        return Err(Error::invalid("empty track list"));
    }
    let rate = SampleRate::new(44100)?;
    let frame = |beat: f64| frame_at(rate, beat * 60. / score.bpm).map(|p| p.get() as usize);
    let mut ranges = Vec::new();
    for &(a, b) in &selection.ranges {
        let (start, end) = (frame(a)?, frame(b)?);
        if start >= end || end > score.frames as usize {
            return Err(Error::invalid("meter range contains no complete frame"));
        }
        ranges.push((start, end));
    }
    let total = ranges.len() * (selection.tracks.len() + 1);
    let stop = selection.offset.saturating_add(selection.limit).min(total);
    let mut rows = Vec::new();
    let mut index = 0;
    let mut observe = |frames: &[[f64; 2]], track: Option<usize>| {
        for (i, &(start, end)) in ranges.iter().enumerate() {
            index += 1;
            if index <= selection.offset || index > stop {
                continue;
            }
            let mut row = levels(&frames[start..end]);
            row["range_beats"] = json!(selection.ranges[i]);
            row["start_frame"] = json!(start);
            row["end_frame_exclusive"] = json!(end);
            if let Some(t) = track {
                let info = &score.tracks[t];
                row["kind"] = json!("track");
                row["track"] = json!(info.name);
                row["mute"] = json!(info.mute);
                row["solo"] = json!(info.solo);
                row["audible"] = json!(score.audible(info));
            } else {
                row["kind"] = json!("mix");
            }
            rows.push(row);
        }
    };

    // Retain one stem at a time. Feed the identical post-fader samples to
    // the meter and master, including tails from before the selected interval.
    let mut mix = vec![[0.; 2]; score.render_frames()];
    for i in 0..score.tracks.len() {
        let stem = project.render_track(i)?;
        if selection.tracks.contains(&i) {
            observe(stem.frames(), Some(i));
        }
        for (dst, src) in mix.iter_mut().zip(stem.frames()) {
            dst[0] += src[0];
            dst[1] += src[1];
        }
    }
    let audio = StereoBuffer::new(rate, mix)?;
    // Integrated loudness is undefined on digital silence. There is no gain
    // that would change the samples, so report silence explicitly.
    let silent = audio.peak() == 0.;
    let output = if silent {
        audio
    } else {
        master::process(audio, project.master.as_ref())?
    };
    observe(output.frames(), None);
    Ok(
        json!({"sample_rate":rate.get(),"track_point":"post_fx_post_fader","mix_point":"post_master_pre_pcm",
        "silent_input":silent,"items":rows,"total":total,"offset":selection.offset,"limit":selection.limit,
        "next_offset":(stop<total).then_some(stop)}),
    )
}

pub fn run(args: &[String]) -> Result<()> {
    let [song,flags @ ..]=args else {return Err(Error::invalid("expected SONG [options]"))};
    let project = Project::open(Path::new(song))?;
    let selection = Selection::resolve(&project.score, flags)?;
    writeln!(io::stdout().lock(), "{}", report(&project, &selection)?)?;
    Ok(())
}
