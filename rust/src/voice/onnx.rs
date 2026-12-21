//! Offline replay of the training probe’s normalized inputs on Windows x64.
use crate::{packages, Error, Result};
use serde_json::{json, Value};
use std::{ffi::c_void, io, os::windows::ffi::OsStrExt, path::Path, ptr, time::Instant};

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(path: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    fn FreeLibrary(module: *mut c_void) -> i32;
}

type Probe = unsafe extern "C" fn(
    *const u8,
    usize,
    *mut f32,
    i64,
    i64,
    *mut f32,
    *mut f32,
    i64,
    *mut u8,
    usize,
) -> i32;

mod score;
pub(crate) use score::render_command;
pub use score::render_score;
pub(crate) use score::runtime;

struct Module(*mut c_void);

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: one successful LoadLibraryExW per Module, no calls after drop.
        unsafe {
            FreeLibrary(self.0);
        }
    }
}

impl Module {
    fn load(path: &Path) -> Result<Self> {
        if !path.is_absolute()
            || path.file_name() != Some("daw_probe.dll".as_ref())
            || !path.symlink_metadata()?.is_file()
        {
            return Err(Error::invalid(
                "expected absolute path to trusted daw_probe.dll",
            ));
        }
        let mut wide = path
            .canonicalize()?
            .as_os_str()
            .encode_wide()
            .collect::<Vec<_>>();
        wide.push(0);
        // SAFETY: canonical Windows path, NUL terminated. Only search the
        // specified DLL directory and System32 for native dependencies.
        let handle = unsafe { LoadLibraryExW(wide.as_ptr(), ptr::null_mut(), 0x100 | 0x800) };
        if handle.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        Ok(Self(handle))
    }

    fn infer(&self, stage: &mut Stage) -> Result<Vec<Vec<f32>>> {
        if !(1..=8192).contains(&stage.rows)
            || stage.x.len() != stage.rows * stage.inputs
            || stage.x.iter().any(|v| !v.is_finite())
        {
            return Err(Error::invalid(format!("invalid {} input", stage.name)));
        }
        // SAFETY: the caller supplied the trusted v1 adapter. The module
        // stays loaded throughout the synchronous call.
        let address = unsafe { GetProcAddress(self.0, b"daw_probe_v1\0".as_ptr()) };
        if address.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let probe = unsafe { std::mem::transmute::<*mut c_void, Probe>(address) };
        let buffers = if stage.name == "acoustic" { 1 } else { 2 };
        let mut actual = vec![vec![f32::NAN; stage.rows * stage.outputs]; buffers];
        let second = actual.get_mut(1).map_or(ptr::null_mut(), Vec::as_mut_ptr);
        let mut error = [0u8; 1024];
        // SAFETY: checked rows * columns and allocated each output above.
        // All slices are disjoint and live until the adapter destroys its session.
        let status = unsafe {
            probe(
                stage.model.as_ptr(),
                stage.model.len(),
                stage.x.as_mut_ptr(),
                stage.rows as i64,
                stage.inputs as i64,
                actual[0].as_mut_ptr(),
                second,
                stage.outputs as i64,
                error.as_mut_ptr(),
                error.len(),
            )
        };
        if status != 0 {
            return Err(Error::invalid(format!(
                "{}: {}",
                stage.name,
                String::from_utf8_lossy(&error).trim_end_matches('\0')
            )));
        }
        if actual.iter().flatten().any(|v| !v.is_finite()) {
            return Err(Error::invalid(format!(
                "non-finite {} prediction",
                stage.name
            )));
        }
        Ok(actual)
    }

    fn evaluate(
        &self,
        mut stage: Stage,
        root: &Path,
        voice: &super::Reference,
    ) -> Result<(Value, Vec<Vec<f32>>)> {
        let start = Instant::now();
        let mut actual = self.infer(&mut stage)?;
        let mut result = json!({"session_and_run_ms": start.elapsed().as_secs_f64() * 1000.});
        for ((key, expected), values) in stage.targets.iter().zip(&actual) {
            let max = compare(&format!("{}.{key}", stage.name), expected, values)?;
            result[*key] = json!({"max_abs":max,"shape":[1,stage.rows,stage.outputs]});
        }
        if stage.name == "acoustic" {
            let start = Instant::now();
            let features = super::mlpg::yoko(root, &actual[0])?;
            let ms = start.elapsed().as_secs_f64() * 1000.;
            let diff = compare("mlpg", &voice.features, &features)?;
            result["mlpg"] = json!({"shape":[stage.rows,70], "max_abs":diff, "ms":ms});
            let hz = |data: &[f32]| -> Result<Vec<f32>> {
                Ok(super::pitch::yoko_f0(data)?
                    .into_iter()
                    .map(|f| f.hz)
                    .collect())
            };
            let pitch_diff = compare("pitch", &hz(&voice.features)?, &hz(&features)?)?;
            result["pitch"] = json!({"frames":stage.rows, "max_abs_hz":pitch_diff});
            actual[0] = features;
        }
        Ok((result, actual))
    }
}
fn compare(label: &str, expected: &[f32], actual: &[f32]) -> Result<f64> {
    if expected.len() != actual.len() {
        return Err(Error::invalid(format!("{label} length mismatch")));
    }
    let mut max = 0f64;
    for (i, (&a, &b)) in expected.iter().zip(actual).enumerate() {
        let delta = (f64::from(a) - f64::from(b)).abs();
        if !delta.is_finite() || delta > 1e-5 + 1e-5 * f64::from(a).abs() {
            return Err(Error::invalid(format!(
                "{label}[{i}] expected {a}, got {b}"
            )));
        }
        max = max.max(delta);
    }
    Ok(max)
}

struct Stage {
    name: &'static str,
    model: Vec<u8>,
    x: Vec<f32>,
    rows: usize,
    inputs: usize,
    outputs: usize,
    targets: Vec<(&'static str, Vec<f32>)>,
}

impl Stage {
    fn replace_input(&mut self, input: Vec<f32>) -> Result<()> {
        if input.len() != self.x.len() {
            return Err(Error::invalid(format!(
                "{} input length mismatch",
                self.name
            )));
        }
        if let Some(i) = input.iter().zip(&self.x).position(|(x, y)| x != y) {
            return Err(Error::invalid(format!(
                "{} input mismatch at {i}: {} != {}",
                self.name, input[i], self.x[i]
            )));
        }
        self.x = input;
        Ok(())
    }

    fn read(root: &Path, name: &'static str, rows: usize) -> Result<Self> {
        let (inputs, outputs, keys) = if name == "acoustic" {
            (335, 206, &["features"][..])
        } else {
            (331, 1, &["mean", "sigma"][..])
        };
        let read = |key: &str, width| {
            let file = root.join(format!("{name}.{key}.npy"));
            super::matrix(&packages::read(&file, 32 << 20)?, rows, width, true)
        };
        let mut targets = Vec::new();
        for &key in keys {
            targets.push((key, read(key, outputs)?));
        }
        Ok(Self {
            name,
            rows,
            inputs,
            outputs,
            targets,
            x: read("x", inputs)?,
            model: packages::read(&root.join(format!("{name}.onnx")), 128 << 20)?,
        })
    }
}

// Follow the trusted profile so the diagnostic points at the first incompatible
// setting or column. Never interpret the supplied values as paths or code.
fn configuration_difference(expected: &Value, actual: &Value, path: &str) -> String {
    match (expected, actual) {
        (Value::Object(fields), Value::Object(values)) => {
            for (key, want) in fields {
                let Some(got) = values.get(key) else {
                    return format!("missing {path}.{key}");
                };
                if want != got {
                    return configuration_difference(want, got, &format!("{path}.{key}"));
                }
            }
            if let Some(extra) = values.keys().find(|k| !fields.contains_key(*k)) {
                return format!("unexpected {path}[{extra:?}]");
            }
        }
        (Value::Array(columns), Value::Array(values)) => {
            for (index, want) in columns.iter().enumerate() {
                let Some(got) = values.get(index) else {
                    return format!("missing {path}[{index}]");
                };
                if want != got {
                    return configuration_difference(want, got, &format!("{path}[{index}]"));
                }
            }
            return format!("unexpected {path}[{}]", columns.len());
        }
        _ => {}
    }
    format!("mismatch at {path}")
}

fn check_report_profile(profile: &Value, report: &Value) -> Result<()> {
    let incomplete = |field: &str| {
        Error::invalid(format!(
            "incomplete report: missing {field}; rerun probe_onnx.py"
        ))
    };
    let (config, hashes) = match (report.get("configuration"), report.get("graph_sha256")) {
        (None, None) => return Ok(()),
        (None, _) => return Err(incomplete("configuration")),
        (_, None) => return Err(incomplete("graph_sha256")),
        (Some(config), Some(hashes)) => (config, hashes),
    };
    if config != profile {
        let reason = configuration_difference(profile, config, "configuration");
        return Err(Error::invalid(format!(
            "unsupported WORLD configuration: {reason}; rerun probe_onnx.py"
        )));
    }
    for stage in ["timelag", "duration", "acoustic"] {
        if hashes.get(stage).is_none() {
            return Err(incomplete(&format!("graph_sha256.{stage}")));
        }
    }
    if hashes.as_object().is_some_and(|h| h.len() != 3) {
        return Err(Error::invalid(
            "unexpected graph_sha256 entry; rerun probe_onnx.py",
        ));
    }
    Ok(())
}

// Validate against a compiled-in profile, never paths or code from a report.
// Legacy reports predate both configuration and graph digests.
fn check_profile(root: &Path, report: &Value) -> Result<()> {
    use sha2::{Digest, Sha256};
    let profile: Value =
        serde_json::from_str(include_str!("../../../training/src/world_profile.json"))
            .map_err(super::json_error)?;
    check_report_profile(&profile, report)?;
    for (name, expected) in profile["model_sha256"].as_object().unwrap() {
        let bytes = packages::read(&root.join("model").join(name), 1 << 20)?;
        if *expected != format!("{:x}", Sha256::digest(bytes)) {
            return Err(Error::invalid(format!(
                "unsupported WORLD configuration: {name}; check training files and repack"
            )));
        }
    }
    Ok(())
}

fn check_stage(stage: &Stage, report: &Value) -> Result<()> {
    use sha2::{Digest, Sha256};
    let name = stage.name;
    if let Some(hashes) = report.get("graph_sha256") {
        if hashes[name] != format!("{:x}", Sha256::digest(&stage.model)) {
            return Err(Error::invalid(format!(
                "{name}.onnx SHA-256 mismatch; rerun probe_onnx.py"
            )));
        }
    }
    let details = &report["stages"][name];
    if details["input_shape"] != json!([1, stage.rows, stage.inputs])
        || stage
            .targets
            .iter()
            .any(|(key, _)| details[*key]["shape"] != json!([1, stage.rows, stage.outputs]))
    {
        return Err(Error::invalid(format!(
            "unexpected {name} input or output shape"
        )));
    }
    Ok(())
}

/// Compare each stage to PyTorch expectations using its own saved input.
/// The reference hash does not cover the separately generated graphs.
///
/// # Safety
/// Supply a trusted local probe directory and an absolute path to the DLL
/// built from rust/native/voice/ort_probe.cpp with its matching ORT dependencies.
/// These files must not be modified or substituted during execution.
pub unsafe fn replay(reference: &Path, sha256: &str, graphs: &Path, dll: &Path) -> Result<Value> {
    // SAFETY: the caller accepts the same trust requirements as predictions().
    Ok(unsafe { predictions(reference, sha256, graphs, dll)? }.report)
}

pub struct Predictions {
    pub report: Value,
    pub lag_mean: Vec<f32>,
    pub duration_mean: Vec<f32>,
    pub duration_sigma: Vec<f32>,
    /// Actual acoustic model output after MLPG, row-major 70 columns.
    pub features: Vec<f32>,
}

/// Run and check three graphs, retaining their actual outputs.
///
/// # Safety
/// The trust and immutability requirements of [replay] apply.
pub unsafe fn predictions(
    reference: &Path,
    sha256: &str,
    graphs: &Path,
    dll: &Path,
) -> Result<Predictions> {
    // SAFETY: caller supplies trusted files as specified above.
    unsafe { predict(reference, sha256, graphs, dll, false) }
}

unsafe fn predict(
    reference: &Path,
    sha256: &str,
    graphs: &Path,
    dll: &Path,
    timed: bool,
) -> Result<Predictions> {
    let voice = super::inspect(reference, Some(sha256))?;
    if voice.sample_rate.get() != 48000 || voice.frame_period_ms != 5. || voice.shape[1] != 70 {
        return Err(Error::invalid("expected 48 kHz Yoko, 5 ms, 70 features"));
    }
    let report: Value =
        serde_json::from_slice(&packages::read(&graphs.join("report.json"), 65536)?)
            .map_err(super::json_error)?;
    if report["sha256"] != sha256 || report["opset"] != 17 || report["reference_match"] != true {
        return Err(Error::invalid("incompatible or failed conversion"));
    }
    check_profile(reference, &report)?;
    let notes = report["stages"]["timelag"]["input_shape"][1]
        .as_u64()
        .filter(|n| *n > 0 && *n <= voice.boundaries.len() as u64)
        .ok_or_else(|| Error::invalid("invalid note count"))?;
    let stages = [
        Stage::read(graphs, "timelag", notes as usize)?,
        Stage::read(graphs, "duration", voice.boundaries.len())?,
        Stage::read(graphs, "acoustic", voice.shape[0])?,
    ];
    for stage in &stages {
        check_stage(stage, &report)?;
    }
    let [mut lag, mut duration, mut acoustic] = stages;
    let labels = if timed {
        let file = graphs.join("scalers/source.json");
        let labels: Vec<(String, u64, u64)> =
            serde_json::from_slice(&packages::read(&file, 1 << 20)?).map_err(super::json_error)?;
        if labels.len() != voice.boundaries.len() {
            return Err(Error::invalid("unexpected phone count"));
        }
        let inputs = super::timing_inputs::yoko(reference, &labels)?;
        lag.replace_input(inputs.timelag)?;
        duration.replace_input(inputs.duration)?;
        Some(labels)
    } else {
        None
    };
    let module = Module::load(dll)?;
    let (lag_report, mut lag_values) = module.evaluate(lag, reference, &voice)?;
    let (duration_report, mut duration_values) = module.evaluate(duration, reference, &voice)?;
    if let Some(labels) = labels {
        rebuild_acoustic(
            reference,
            &labels,
            &voice,
            &lag_values[0],
            &duration_values,
            &mut acoustic,
        )?;
    }
    let (acoustic_report, mut acoustic_values) = module.evaluate(acoustic, reference, &voice)?;
    Ok(Predictions {
        report: json!({"timelag":lag_report,"duration":duration_report,"acoustic":acoustic_report}),
        lag_mean: lag_values.remove(0),
        duration_mean: duration_values.remove(0),
        duration_sigma: duration_values.remove(0),
        features: acoustic_values.remove(0),
    })
}

/// Synthesize from verified normalized probe inputs using the actual ONNX
/// predictions. Reference arrays serve only as comparison targets.
///
/// # Safety
/// Supply trusted files as required by [predictions] and [super::world::synthesize].
pub unsafe fn render(
    reference: &Path,
    sha256: &str,
    graphs: &Path,
    ort: &Path,
    world: &Path,
) -> Result<crate::audio::StereoBuffer> {
    // SAFETY: caller provides trusted adapters and probe files.
    let prediction = unsafe { predictions(reference, sha256, graphs, ort)? };
    unsafe { synthesize(reference, world, &prediction) }
}

unsafe fn synthesize(
    reference: &Path,
    world: &Path,
    prediction: &Predictions,
) -> Result<crate::audio::StereoBuffer> {
    let hz = super::pitch::yoko_f0(&prediction.features)?
        .into_iter()
        .map(|p| f64::from(p.hz))
        .collect::<Vec<_>>();
    let spectra = super::spectra::yoko_spectra(reference, &prediction.features)?;
    unsafe { super::world::synthesize(world, &hz, &spectra.spectrum, &spectra.aperiodicity) }
}

fn rebuild_acoustic(
    root: &Path,
    labels: &[(String, u64, u64)],
    voice: &super::Reference,
    lag: &[f32],
    duration: &[Vec<f32>],
    stage: &mut Stage,
) -> Result<()> {
    let phones = super::questions::yoko(root, labels)?;
    let times = super::timing::yoko(root, labels, lag, &duration[0], &duration[1])?;
    if times != voice.boundaries {
        return Err(Error::invalid("predicted boundaries differ from reference"));
    }
    stage.replace_input(super::conditioning::acoustic(root, &phones, &times)?)
}

/// Reconstruct all three model inputs from score-aligned HTS labels.
/// The saved normalized inputs are used only for exact comparison.
/// # Safety
/// The caller must satisfy the trust requirements of [render].
pub unsafe fn render_timed(
    reference: &Path,
    sha256: &str,
    graphs: &Path,
    ort: &Path,
    world: &Path,
) -> Result<crate::audio::StereoBuffer> {
    // SAFETY: the caller explicitly supplies the trusted adapters and graphs.
    let prediction = unsafe { predict(reference, sha256, graphs, ort, true)? };
    unsafe { synthesize(reference, world, &prediction) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_rejects_reordered_or_unknown_columns_before_io() {
        let profile: Value =
            serde_json::from_str(include_str!("../../../training/src/world_profile.json")).unwrap();
        let report = json!({"configuration": profile, "graph_sha256": {"timelag":"", "duration":"", "acoustic":""}});
        check_report_profile(&profile, &report).unwrap();
        check_report_profile(&profile, &json!({})).unwrap();
        let check = |changed: &Value, reason: &str| {
            let message = check_report_profile(&profile, changed)
                .unwrap_err()
                .to_string();
            assert!(message.contains(reason), "{message}");
            assert!(message.contains("rerun probe_onnx.py"));
        };
        let mut changed = report.clone();
        changed["configuration"]["acoustic"]["streams"]
            .as_array_mut()
            .unwrap()
            .swap(2, 5);
        check(&changed, "mismatch at configuration.acoustic.streams[2]");
        let mut changed = report.clone();
        changed["configuration"]["acoustic"]["method"] = json!("diffusion");
        check(&changed, "mismatch at configuration.acoustic.method");
        let mut changed = report.clone();
        changed["configuration"]["acoustic"]["widths"]
            .as_array_mut()
            .unwrap()
            .pop();
        check(&changed, "missing configuration.acoustic.widths[5]");
        let mut changed = report.clone();
        changed["configuration"]["pitch_columns"]
            .as_object_mut()
            .unwrap()
            .remove("current");
        check(&changed, "missing configuration.pitch_columns.current");
        let mut changed = report.clone();
        changed["graph_sha256"]
            .as_object_mut()
            .unwrap()
            .remove("duration");
        check(&changed, "missing graph_sha256.duration");
        for key in ["configuration", "graph_sha256"] {
            let mut changed = report.clone();
            changed.as_object_mut().unwrap().remove(key);
            check(&changed, &format!("incomplete report: missing {key}"));
        }
    }

    #[test]
    fn graph_and_stage_must_match_conversion() -> Result<()> {
        use sha2::{Digest, Sha256};
        let mut stage = Stage {
            name: "duration",
            inputs: 331,
            outputs: 1,
            rows: 4,
            x: vec![],
            model: vec![1, 2],
            targets: vec![("mean", vec![])],
        };
        let mut report =
            json!({"stages":{"duration":{"input_shape":[1,4,331],"mean":{"shape":[1,4,1]}}}});
        check_stage(&stage, &report)?;
        report["graph_sha256"] =
            json!({ "duration": format!("{:x}", Sha256::digest(&stage.model)) });
        check_stage(&stage, &report)?;
        stage.model.reverse();
        assert!(check_stage(&stage, &report)
            .unwrap_err()
            .to_string()
            .contains("SHA-256"));
        stage.model.reverse();
        stage.inputs = 278;
        assert!(check_stage(&stage, &report)
            .unwrap_err()
            .to_string()
            .contains("shape"));
        Ok(())
    }

    #[test]
    fn no_relative_dll_search() {
        assert!(Module::load(Path::new("daw_probe.dll")).is_err());
    }
}
