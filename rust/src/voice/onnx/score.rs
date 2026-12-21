//! Yoko phrase rendering using only Score-derived inputs after preflight.
use super::{Module, Stage};
use crate::{audio::StereoBuffer, packages, voice, Error, Result};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path};

#[cfg(feature = "voice-runtime-trial")]
mod managed;
mod output;
pub(crate) mod runtime;

fn run(module: &Module, graphs: &Path, name: &'static str, x: Vec<f32>) -> Result<Vec<Vec<f32>>> {
    let (inputs, outputs) = if name == "acoustic" {
        (335, 206)
    } else {
        (331, 1)
    };
    module.infer(&mut Stage {
        rows: x.len() / inputs,
        inputs,
        outputs,
        x,
        name,
        model: packages::read(&graphs.join(format!("{name}.onnx")), 128 << 20)?,
        targets: Vec::new(),
    })
}

/// Synthesize a supported Score phrase on the Yoko 5 ms grid.
/// The validated reference supplies model settings and scalers only.
/// The returned buffer spans the predicted phoneme boundaries.
///
/// # Safety
/// Supply trusted local graphs and DLLs as for [super::render]. Neither
/// the validated files nor their dependencies may change during execution.
pub unsafe fn render_score(
    song: &Path,
    track: &str,
    reference: &Path,
    sha256: &str,
    graphs: &Path,
    ort: &Path,
    world: &Path,
) -> Result<StereoBuffer> {
    // SAFETY: caller supplies trusted adapters, models and dependencies.
    Ok(unsafe { measured(song, track, reference, sha256, graphs, ort, world)? }.audio)
}

struct Rendered {
    audio: StereoBuffer,
    boundaries: Vec<(u64, u64)>,
    hz: Vec<f64>,
    validation_ms: f64,
    inference_ms: f64,
}

unsafe fn measured(
    song: &Path,
    track: &str,
    reference: &Path,
    sha256: &str,
    graphs: &Path,
    ort: &Path,
    world: &Path,
) -> Result<Rendered> {
    let mut labels = voice::labels::yoko(song, track)?;
    let validation = std::time::Instant::now();
    // SAFETY: verify the selected model against the known probe first. No
    // reference outputs, note mask or boundaries flow into the Score pass.
    unsafe {
        super::replay(reference, sha256, graphs, ort)?;
    }
    let validation_ms = validation.elapsed().as_secs_f64() * 1000.;
    let inference = std::time::Instant::now();
    let module = Module::load(ort)?;
    let inputs = voice::timing_inputs::yoko(reference, &labels)?;
    let lag = run(&module, graphs, "timelag", inputs.timelag)?;
    let duration = run(&module, graphs, "duration", inputs.duration)?;
    let boundaries = voice::timing::yoko(reference, &labels, &lag[0], &duration[0], &duration[1])?;
    let phones = voice::questions::yoko(reference, &labels)?;
    let x = voice::conditioning::acoustic(reference, &phones, &boundaries)?;
    let acoustic = run(&module, graphs, "acoustic", x)?;
    let features = voice::mlpg::yoko(reference, &acoustic[0])?;
    let hz = voice::pitch::yoko_f0(&features)?
        .into_iter()
        .map(|p| f64::from(p.hz))
        .collect::<Vec<_>>();
    for ((_, start, end), &(a, b)) in labels.iter_mut().zip(&boundaries) {
        *start = a;
        *end = b;
    }
    let spectra = voice::spectra::from_timing(reference, &features, &labels)?;
    // SAFETY: the caller explicitly supplied the trusted WORLD adapter.
    let audio =
        unsafe { voice::world::synthesize(world, &hz, &spectra.spectrum, &spectra.aperiodicity)? };
    let inference_ms = inference.elapsed().as_secs_f64() * 1000.;
    Ok(Rendered {
        audio,
        boundaries,
        hz,
        validation_ms,
        inference_ms,
    })
}

pub(crate) fn render_command(args: &[String]) -> Result<Value> {
    let Some((song,rest))=args.split_first() else {
        return Err(Error::invalid("expected voice render SONG and local model options"));
    };
    let mut fields = BTreeMap::new();
    let mut trust = false;
    let mut trace = false;
    let mut it = rest.iter();
    while let Some(key) = it.next() {
        match key.as_str() {
            "--trust-local-code" if !trust => trust = true,
            "--trace-pitch" if !trace => trace = true,
            "--track" | "--reference" | "--sha256" | "--graphs" | "--ort" | "--world" | "--out" => {
                let v = it
                    .next()
                    .filter(|v| !v.is_empty() && !v.starts_with("--"))
                    .ok_or_else(|| Error::invalid(format!("missing value for {key}")))?;
                if fields.insert(key.as_str(), v.as_str()).is_some() {
                    return Err(Error::invalid(format!("duplicate {key}")));
                }
            }
            _ => {
                return Err(Error::invalid(format!(
                    "unexpected or duplicate option {key}"
                )))
            }
        }
    }
    let manual = trust || fields.contains_key("--ort") || fields.contains_key("--world");
    if !trust && (manual || !cfg!(feature = "voice-runtime-trial")) {
        return Err(Error::invalid(
            "voice render requires --trust-local-code for native DLLs and graphs",
        ));
    }
    let get = |k: &str| {
        fields
            .get(k)
            .copied()
            .ok_or_else(|| Error::invalid(format!("missing {k}")))
    };
    let out = Path::new(get("--out")?);
    if out.extension().and_then(|s| s.to_str()) != Some("wav") || out.symlink_metadata().is_ok() {
        return Err(Error::invalid("expected a new .wav output path"));
    }
    let track = get("--track")?;
    let song = Path::new(song);
    let Rendered {
        audio,
        boundaries,
        hz,
        validation_ms,
        inference_ms,
    } = if manual {
        let ort = Path::new(get("--ort")?);
        let world = Path::new(get("--world")?);
        for (dll, name) in [(ort, "daw_probe.dll"), (world, "daw_world.dll")] {
            if !dll.is_absolute()
                || dll.file_name() != Some(name.as_ref())
                || !dll.symlink_metadata()?.is_file()
            {
                return Err(Error::invalid(format!(
                    "expected absolute path to trusted {name}"
                )));
            }
        }
        // SAFETY: only this explicit opt-in CLI invocation can select native code;
        // no paths are accepted from the Score or the model itself.
        unsafe {
            measured(
                song,
                track,
                Path::new(get("--reference")?),
                get("--sha256")?,
                Path::new(get("--graphs")?),
                ort,
                world,
            )?
        }
    } else {
        #[cfg(feature = "voice-runtime-trial")]
        {
            managed::render(
                song,
                track,
                Path::new(get("--reference")?),
                get("--sha256")?,
                Path::new(get("--graphs")?),
            )?
        }
        #[cfg(not(feature = "voice-runtime-trial"))]
        unreachable!()
    };
    output::publish(&audio, out)?;
    let mut result = json!({"track":track,"sample_rate":audio.sample_rate().get(),
        "samples":audio.frames().len(),"peak":audio.peak(),"output":out,
        "validation_ms":validation_ms,"inference_ms":inference_ms});
    if trace {
        result["boundaries_100ns"] = json!(boundaries);
        result["f0_hz"] = json!(hz);
    }
    Ok(result)
}
