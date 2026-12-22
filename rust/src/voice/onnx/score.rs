//! Yoko phrase rendering using only Score-derived inputs after preflight.
use super::{Module, Stage};
use crate::{audio::StereoBuffer, packages, voice, Error, Result};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path};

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
            "--track" | "--reference" | "--sha256" | "--graphs" | "--ort" | "--world" | "--out"
            | "--noise" | "--noise-sha256" | "--candidate" => {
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
    let candidate = fields.remove("--candidate").map(Path::new);
    if (cfg!(feature = "basic-release") || candidate.is_some())
        && (manual
            || fields.len() != 2
            || !fields.contains_key("--track")
            || !fields.contains_key("--out"))
    {
        return Err(Error::invalid("use voice render SONG --track NAME --out WAV with the installed model and approved voice runtime; remove manual DLL and model options"));
    }
    let (reference, graphs);
    let mut compatible: &[&str] = &[];
    if !manual
        && fields.contains_key("--track")
        && fields.contains_key("--out")
        && !["--reference", "--graphs", "--sha256"]
            .iter()
            .any(|key| fields.contains_key(key))
    {
        (reference, compatible) = runtime::model::selected_canon()?;
        graphs = reference.join("graphs");
        fields.insert(
            "--reference",
            reference
                .to_str()
                .ok_or_else(|| Error::invalid("invalid model location"))?,
        );
        fields.insert(
            "--graphs",
            graphs
                .to_str()
                .ok_or_else(|| Error::invalid("invalid model location"))?,
        );
        fields.insert("--sha256", super::static_world::REPORT_SHA256);
    }
    if fields.contains_key("--noise") || fields.contains_key("--noise-sha256") {
        if !compatible.is_empty() {
            return Err(Error::invalid(
                "fixed noise requires explicit --reference, --graphs and --sha256",
            ));
        }
        if (!trust && (manual || !cfg!(feature = "voice-runtime-trial")))
            || !fields.contains_key("--noise")
            || !fields.contains_key("--noise-sha256")
            || !fields
                .get("--sha256")
                .is_some_and(|v| v.eq_ignore_ascii_case(super::static_world::REPORT_SHA256))
        {
            return Err(Error::invalid("expected --noise and --noise-sha256 only for the pinned local static trial (manual DLLs require --trust-local-code)"));
        }
    }
    let managed_allowed = cfg!(all(
        feature = "voice-runtime-trial",
        not(feature = "basic-release")
    )) || !compatible.is_empty();
    if !trust && (manual || !managed_allowed) {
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
    let reference_draws = compatible.is_empty();
    let locked =
        if !manual && get("--sha256")?.eq_ignore_ascii_case(super::static_world::REPORT_SHA256) {
            #[cfg(all(feature = "voice-runtime-trial", not(feature = "basic-release")))]
            let compatible = if compatible.is_empty() {
                &[managed::STATIC_VERSION, managed::SYSTEM_VERSION]
            } else {
                compatible
            };
            Some(managed::static_runtime(
                compatible,
                reference_draws,
                Path::new(get("--reference")?),
                Path::new(get("--graphs")?),
                fields
                    .get("--noise")
                    .zip(fields.get("--noise-sha256"))
                    .map(|(path, digest)| (Path::new(path), *digest)),
            )?)
        } else {
            None
        };
    let installed = locked
        .as_ref()
        .map(|r| (r.ort.as_path(), r.world.as_path()));
    let adapters = if manual {
        Some((Path::new(get("--ort")?), Path::new(get("--world")?)))
    } else {
        installed
    };
    let Rendered {
        audio,
        boundaries,
        hz,
        validation_ms,
        inference_ms,
    } = if let Some((ort, world)) = adapters {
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
        if get("--sha256")?.eq_ignore_ascii_case(super::static_world::REPORT_SHA256) {
            let root = Path::new(get("--reference")?);
            let root = locked.as_ref().map_or(root, |r| r.root.as_path());
            if Path::new(get("--graphs")?).canonicalize()? != root.join("graphs").canonicalize()? {
                return Err(Error::invalid(
                    "expected --graphs inside the pinned static trial package",
                ));
            }
            // SAFETY: manual DLLs require explicit trust. Managed DLLs remain locked and verified. All model inputs
            // are pinned to this local trial, independent of the song.
            let mut session = unsafe {
                super::StaticSession::open_with_draws(
                    root,
                    super::static_world::REPORT_SHA256,
                    ort,
                    reference_draws,
                )?
            };
            let projection = candidate
                .map(|dir| session.apply_candidate(root, dir))
                .transpose()?;
            let score = voice::timing_inputs::static_score(root, song, track, |stage, x| {
                session.timing(stage, x)
            })?;
            let noise = fields.get("--noise").map(Path::new);
            let noise = match &locked {
                Some(guard) => guard.extra.as_deref(),
                None => noise,
            };
            let supported = match noise {
                Some(path) => {
                    session.add_noise(path, get("--noise-sha256")?, score.frames.len() / 282)?
                }
                None if reference_draws => vec![400, 800],
                None => vec![],
            };
            let features = session.acoustic(score.frames)?;
            // SAFETY: the same trust checks cover the WORLD adapter.
            let audio = unsafe { voice::world::synthesize_static(world, &features)? };
            let mut result = json!({
                "track":track,"sample_rate":audio.sample_rate().get(),"samples":audio.frames().len(),"output":out,
                "local_only":true,"reference_match":false,

                "warning":"Static WORLD local trial only. Raw VUV predictions differ from the reference."
            });
            if reference_draws {
                result["supported_frames"] = json!(supported);
            } else {
                result["frames"] = json!(features.len() / 67);
                result["warning"] = if cfg!(feature = "basic-release") {
                    json!("この歌声は手元での試聴用です。元の歌声と発音や声の響きが異なる場合があります。公開・配布の前にモデルの利用条件を確認してください。")
                } else {
                    json!("Local trial. Runtime draws differ from PyTorch. Raw VUV predictions differ from the reference.")
                };
            }
            if let Some(hash) = projection {
                result["candidate_mgc_sha256"] = json!(hash);
            }
            if trace {
                result["boundaries_100ns"] = json!(score.boundaries);
                result["f0_hz"] = json!(voice::world::static_pitch(&features)?);
            }
            output::publish(&audio, out)?;
            return Ok(result);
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
        #[cfg(all(feature = "voice-runtime-trial", not(feature = "basic-release")))]
        {
            managed::render(
                song,
                track,
                Path::new(get("--reference")?),
                get("--sha256")?,
                Path::new(get("--graphs")?),
            )?
        }
        #[cfg(any(feature = "basic-release", not(feature = "voice-runtime-trial")))]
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
