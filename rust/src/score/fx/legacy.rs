//! Python score compatibility. Preserve Rust's bounded legacy reverb.
use super::{Effect, Stage};
use crate::score::compiler::{fields, flag, int, num};
use crate::Result;
use std::f64::consts::PI;
use toml::Value;

pub(super) fn expand(track: &Value, bpm: f64) -> Result<(Vec<Stage>, f64, f64)> {
    let delay = num(track, "delay", 0., 0., 1.)?;
    let empty = Value::Table(Default::default());
    let fx = track.get("effects").unwrap_or(&empty);
    fields(
        fx,
        &[
            "bypass",
            "low_db",
            "mid_db",
            "high_db",
            "threshold_db",
            "ratio",
            "drive",
            "delay_beats",
            "repeats",
            "feedback",
            "reverb",
            "decay",
        ],
    )?;
    let bypass = flag(fx, "bypass")?;
    let bands = [
        num(fx, "low_db", 0., -18., 18.)?,
        num(fx, "mid_db", 0., -18., 18.)?,
        num(fx, "high_db", 0., -18., 18.)?,
    ];
    let threshold = num(fx, "threshold_db", -18., -60., 0.)?;
    let ratio = num(fx, "ratio", 1., 1., 20.)?;
    let drive = num(fx, "drive", 0., 0., 24.)?;
    let beats = num(fx, "delay_beats", 0.75, 0.03125, 8.)?;
    let feedback = num(fx, "feedback", 0.43, 0., 0.95)?;
    let repeats = int(fx, "repeats", 4, 1, 16)?;
    let reverb = num(fx, "reverb", 0., 0., 1.)?;
    let decay = num(fx, "decay", 1.5, 0.1, 6.)?;
    let mut stages = Vec::new();
    let mut add = |effect| {
        stages.push(Stage {
            effect,
            bypass,
            lane: None,
        })
    };
    if bands != [0.; 3] {
        add(Effect::Eq(bands));
    }
    if ratio > 1. {
        add(Effect::Compressor(threshold, ratio));
    }
    if drive > 0. {
        add(Effect::Drive(10_f32.powf(drive as f32 / 20.)));
    }
    if delay > 0. {
        add(Effect::Delay {
            interval: crate::audio::frame_at(crate::SampleRate::new(44100)?, beats * 60. / bpm)?
                .get() as usize,
            repeats: if feedback > 0. { repeats as usize } else { 1 },
            mix: delay as f32,
            feedback: feedback as f32,
        });
    }
    Ok((stages, if bypass { 0. } else { reverb }, decay))
}

fn lowpass(hz: f64) -> [f64; 513] {
    let mut taps = [0.; 513];
    for (i, tap) in taps.iter_mut().enumerate() {
        let t = i as f64 - 256.;
        let x = 2. * PI * hz / 44100. * t;
        let sinc = if t == 0. { 1. } else { x.sin() / x };
        *tap = sinc * (0.5 + 0.5 * (PI * t / 256.).cos());
    }
    let sum: f64 = taps.iter().sum();
    taps.map(|tap| tap / sum)
}

pub(super) fn equalize(frames: &mut [[f64; 2]], bands: [f64; 3]) {
    if bands == [0.; 3] {
        return;
    }
    let [low, mid, high] = bands.map(|db| 10_f64.powf(db / 20.));
    let mut kernel = lowpass(250.);
    for (a, b) in kernel.iter_mut().zip(lowpass(4000.)) {
        *a = (low - mid) * *a + (mid - high) * b;
    }
    kernel[256] += high;
    // Center the FIR on the dry frame. The zero padding compensates its delay.
    let mut dry = vec![[0.; 2]; frames.len() + 512];
    dry[256..256 + frames.len()].copy_from_slice(frames);
    for (dst, window) in frames.iter_mut().zip(dry.windows(513)) {
        let mut pair = [0.; 2];
        for (src, gain) in window.iter().zip(&kernel) {
            pair[0] += src[0] * gain;
            pair[1] += src[1] * gain;
        }
        *dst = pair.map(|v| f64::from(v as f32));
    }
}

pub(super) fn compress(frames: &mut [[f64; 2]], threshold: f64, ratio: f64) {
    const HOP: usize = 88;
    let attack = (-88_f64 / 220.5).exp();
    let release = (-88_f64 / 4410.).exp();
    let mut reduction = 0.;
    let mut gain = 1.;
    for block in frames.chunks_mut(HOP) {
        let peak = block.iter().flatten().fold(1e-9_f64, |p, x| p.max(x.abs()));
        let target = (20. * peak.log10() - threshold).max(0.) * (1. - 1. / ratio);
        let coeff = if target > reduction { attack } else { release };
        reduction = coeff * reduction + (1. - coeff) * target;
        let next = 10_f64.powf(-reduction / 20.);
        for (i, frame) in block.iter_mut().enumerate() {
            let amplitude = gain + (next - gain) * i as f64 / HOP as f64;
            *frame = frame.map(|v| f64::from((v * amplitude) as f32));
        }
        gain = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::score::fx::{parse, process_chain};

    fn run(source: &str, mut input: Vec<[f64; 2]>) -> Result<Vec<[f64; 2]>> {
        let (stages, wet, _) = parse("Keys", &source.parse().unwrap(), 120.)?;
        assert_eq!(wet, 0.);
        process_chain("Keys", &stages, &mut input)?;
        Ok(input)
    }

    #[test]
    fn expanded_order_matches_explicit_chain() -> Result<()> {
        let old = "delay=0.4\neffects={low_db=2,ratio=4,drive=6,feedback=0}";
        let new = r#"
            fx = [
                {plugin="fx.eq",params={low_db=2}},
                {plugin="fx.compressor",params={ratio=4}},
                {plugin="fx.drive"},
                {plugin="fx.delay",params={delay_beats=0.75,repeats=1,mix=0.4}}
            ]"#;
        let dry = vec![[0.8, -0.2]; 440];
        let actual = run(old, dry.clone())?;
        assert_eq!(actual, run(new, dry.clone())?);
        assert_eq!(
            run(
                &old.replace("low_db", "bypass=true,reverb=0.5,low_db"),
                dry.clone()
            )?,
            dry
        );
        for bad in [
            "delay=1.1",
            "effects={bypass=true,drive=25}",
            "effects={ratio=0}",
            "effects={foo=3}",
        ] {
            assert!(run(bad, dry.clone()).is_err());
        }
        Ok(())
    }

    #[test]
    fn eq_alignment_and_linked_gain() {
        let mut audio = vec![[0.; 2]; 513];
        audio[256] = [1., 0.];
        equalize(&mut audio, [6.; 3]);
        assert!((audio[256][0] - 10_f64.powf(0.3)).abs() < 1e-6);
        audio[256] = [0.; 2];
        assert!(audio.iter().flatten().all(|x| *x == 0.));
        audio.fill([1., 0.25]);
        compress(&mut audio, -18., 4.);
        assert_eq!(audio[0], [1., 0.25]);
        assert!(audio[512][0] < 0.4);
        assert_eq!(audio[512][0], audio[512][1] * 4.);
    }

    #[test]
    fn reverb_retains_last_note_tail() -> Result<()> {
        let output = run(
            "fx=[{plugin='fx.reverb',params={decay=0.1}}]",
            vec![[1., 0.]],
        )?;
        assert_eq!(output.len(), 4411);
        assert!(output[1117][0] > 0.);
        assert!(output.iter().all(|p| p[1] == 0.));
        Ok(())
    }
}
