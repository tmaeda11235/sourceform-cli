//! Full-song acoustic measurements on the mastered, pre-quantization mix.
use super::{master, Project};
use crate::{audio::StereoBuffer, Error, Result};
use serde_json::{json, Value};
use std::{
    io::{self, Write},
    path::Path,
};

fn db(value: f64) -> Option<f64> {
    (value > 0.).then(|| 20. * value.log10())
}

pub(super) fn metrics(audio: &StereoBuffer) -> Value {
    let frames = audio.frames();
    json!({
        "seconds":frames.len() as f64/f64::from(audio.sample_rate().get()),
        "sample_peak_dbfs":db(audio.peak()),
        "true_peak_dbtp":db(master::interpolated_peak(frames)),
        "integrated_lufs":master::integrated(frames).ok()
    })
}

impl Project {
    /// Use the same full mix and master settings as WAV export, without any files.
    pub fn measure(&self) -> Result<Value> {
        let output = master::process(self.render()?, self.master.as_ref())?;
        let mut report = metrics(&output);
        report["frames"] = json!(output.frames().len());
        report["sample_rate"] = json!(output.sample_rate().get());
        report["rms_dbfs"] = json!(db(output.rms()));
        report["point"] = json!("post_master_pre_pcm");
        Ok(report)
    }
}

pub fn run(args: &[String]) -> Result<()> {
    let [song]=args else {return Err(Error::invalid("expected score measure SONG.toml"))};
    let report = Project::open(Path::new(song))?.measure()?;
    writeln!(io::stdout().lock(), "{report}")?;
    Ok(())
}
