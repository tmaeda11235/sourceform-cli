use super::{level, Event, StereoBuffer, RATE};
use crate::{Error, Result};

/// Both patches start together. Keep the longer release and treat the shorter
/// patch as silent after its last frame. The shared level lane runs afterwards.
pub(super) fn blend(
    event: &Event,
    bpm: f64,
    source: &StereoBuffer,
    target: &StereoBuffer,
) -> Result<StereoBuffer> {
    let lane = event
        .automation
        .get("morph")
        .ok_or_else(|| Error::invalid("missing morph lane"))?;
    let step = bpm / (60. * RATE);
    let n = source.frames().len().max(target.frames().len());
    let mut frames = Vec::with_capacity(n);
    for i in 0..n {
        let mix = level(lane, event.beat + i as f64 * step);
        let a = source.frames().get(i).copied().unwrap_or_default();
        let b = target.frames().get(i).copied().unwrap_or_default();
        frames.push([
            a[0] * (1. - mix) + b[0] * mix,
            a[1] * (1. - mix) + b[1] * mix,
        ]);
    }
    StereoBuffer::new(source.sample_rate(), frames)
}
