//! Local-only static WORLD experiment. The export does not yet match
//! the original VUV reference. Never select this path from a model name.
use super::{configuration_difference, Module, Stage};
use crate::{
    packages,
    voice::scalers::{self, Scaler, Stage as Timing},
    Error, Result,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, ffi::c_void, path::Path, ptr};

mod candidate;

type StaticProbe = unsafe extern "C" fn(
    *const u8,
    usize,
    i64,
    i64,
    *mut f32,
    *mut f32,
    *mut f32,
    *mut u8,
    usize,
) -> i32;
pub(super) const REPORT_SHA256: &str = env!("CANON_REPORT_SHA256");
pub(super) const PROFILE: &str = include_str!("../canon_profile.json");

fn verify(bytes: &[u8], expected: &str, name: &str) -> Result<()> {
    if format!("{:x}", Sha256::digest(bytes)) != expected {
        return Err(Error::invalid(format!(
            "{name} SHA-256 mismatch; repack the pinned model"
        )));
    }
    Ok(())
}

fn check(report: &Value) -> Result<Value> {
    let mut profile: Value = serde_json::from_str(PROFILE).map_err(crate::voice::json_error)?;
    // The report cannot include its own digest in its configuration.
    profile.as_object_mut().unwrap().remove("report_sha256");
    for (key, want) in [
        ("configuration", &profile),
        ("graph_sha256", &profile["graph_sha256"]),
        ("noise_sha256", &profile["noise_sha256"]),
    ] {
        if &report[key] != want {
            let reason = configuration_difference(want, &report[key], key);
            return Err(Error::invalid(format!(
                "unsupported static profile: {reason}; rerun pack_canon.py"
            )));
        }
    }
    if report["reference_match"] != false || report["local_only"] != true || report["opset"] != 17 {
        return Err(Error::invalid(
            "expected local trial report from pack_canon.py",
        ));
    }
    Ok(profile)
}

type NoisePins = BTreeMap<usize, BTreeMap<String, String>>;

fn noise_pins(bytes: &[u8], digest: &str) -> Result<NoisePins> {
    verify(bytes, digest, "noise.json")?;
    let pins: NoisePins = serde_json::from_slice(bytes).map_err(crate::voice::json_error)?;
    if pins.is_empty()
        || pins.iter().any(|(&frames, names)| {
            !(1..=8192).contains(&frames)
                || matches!(frames, 400 | 800)
                || names.len() != 3
                || ["mask", "mgc", "bap"].iter().any(|name| {
                    !names.get(*name).is_some_and(|hash| {
                        hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit())
                    })
                })
        })
    {
        return Err(Error::invalid("expected additional frame counts and mask, mgc, bap hashes; rerun pack_canon.py --frames"));
    }
    Ok(pins)
}

pub struct StaticSession {
    module: Module,
    probe: StaticProbe,
    graphs: BTreeMap<String, Vec<u8>>,
    noise: Option<BTreeMap<String, Vec<u8>>>,
    output: Scaler,
}

impl StaticSession {
    /// Only load draws for this phrase. No filenames or graph digests come from the supplement.
    pub(super) fn add_noise(
        &mut self,
        root: &Path,
        digest: &str,
        frames: usize,
    ) -> Result<Vec<usize>> {
        let stored = self
            .noise
            .as_mut()
            .ok_or_else(|| Error::invalid("fixed noise requires an explicit reference package"))?;
        let pins = noise_pins(&packages::read(&root.join("noise.json"), 2 << 20)?, digest)?;
        if let Some(hashes) = pins.get(&frames) {
            let p = frames + 4 - frames % 4;
            for (name, count) in [
                ("mask", p / 4 + 1),
                ("mgc", 101 * 60 * p),
                ("bap", 101 * 5 * p),
            ] {
                let file = format!("{frames}/{name}.npy");
                let bytes = packages::read(&root.join(&file), (4 * count + 65545) as u64)?;
                verify(&bytes, &hashes[name], &file)?;
                stored.insert(file, bytes);
            }
        }
        let mut lengths = vec![400, 800];
        lengths.extend(pins.keys());
        lengths.sort_unstable();
        Ok(lengths)
    }

    /// Verify a fixed local research export before loading the adapter.
    ///
    /// # Safety
    /// The caller must trust the DLL, its dependencies and the report digest,
    /// and keep the local model directory unchanged during use.
    pub unsafe fn open(root: &Path, report_sha256: &str, dll: &Path) -> Result<Self> {
        // SAFETY: same caller requirements as open_with_draws.
        unsafe { Self::open_with_draws(root, report_sha256, dll, true) }
    }

    /// # Safety
    /// Same requirements as open. Only explicit reference runs use stored draws.
    pub(super) unsafe fn open_with_draws(
        root: &Path,
        report_sha256: &str,
        dll: &Path,
        reference: bool,
    ) -> Result<Self> {
        let bytes = packages::read(&root.join("graphs/report.json"), 1 << 20)?;
        verify(&bytes, report_sha256, "report.json")?;
        let profile = check(&serde_json::from_slice(&bytes).map_err(crate::voice::json_error)?)?;
        // All filenames and digests come from the compiled profile.
        let read = |key: &str, dir: &str, suffix: &str| -> Result<BTreeMap<String, Vec<u8>>> {
            profile[key]
                .as_object()
                .unwrap()
                .iter()
                .filter(|(name, _)| reference || dir != "model" || !super::reference_only(name))
                .map(|(name, digest)| {
                    let path = root.join(dir).join(format!("{name}{suffix}"));
                    let bytes = packages::read(&path, 128 << 20)?;
                    verify(&bytes, digest.as_str().unwrap(), name)?;
                    Ok((name.clone(), bytes))
                })
                .collect()
        };
        read("model_sha256", "model", "")?;
        let graphs = read("graph_sha256", "graphs", ".onnx")?;
        let noise = reference
            .then(|| read("noise_sha256", "noise", ""))
            .transpose()?;
        let output = Scaler::static_world(root, Timing::Acoustic)?;
        let module = Module::load(dll)?;
        // SAFETY: trusted adapter retained for every call.
        let address = unsafe { super::GetProcAddress(module.0, b"daw_static_v1\0".as_ptr()) };
        if address.is_null() {
            return Err(Error::invalid(
                "missing daw_static_v1; rebuild the local ORT adapter",
            ));
        }
        let probe = unsafe { std::mem::transmute::<*mut c_void, StaticProbe>(address) };
        Ok(Self {
            module,
            probe,
            graphs,
            noise,
            output,
        })
    }

    /// Normalized timing mean and sigma, in graph order.
    pub fn timing(&self, stage: Timing, x: Vec<f32>) -> Result<Vec<Vec<f32>>> {
        let name = match stage {
            Timing::Timelag => "timelag",
            Timing::Duration => "duration",
            Timing::Acoustic => return Err(Error::invalid("expected a timing model")),
        };
        self.module.infer(&mut Stage {
            name,
            model: self.graphs[name].clone(),
            rows: x.len() / 278,
            inputs: 278,
            outputs: 1,
            x,
            targets: vec![],
        })
    }

    fn run(&self, name: &str, p: usize, x: &mut [f32], extra: &mut [f32]) -> Result<Vec<f32>> {
        // Adapter width discriminates the six fixed tensor layouts.
        let (width, input, other, outputs) = match name {
            "lf0" => (1, p * 282, p / 4 + 1, p),
            "mgc" => (256, p * 283, 0, p * 256),
            "bap" => (128, p * 283, 0, p * 128),
            "mgc-step" => (60, p * 256, 101 * 60 * p, p * 60),
            "bap-step" => (5, p * 128, 101 * 5 * p, p * 5),
            "vuv" => (343, p * 343, 0, p),
            _ => return Err(Error::invalid("unknown static graph")),
        };
        if x.len() != input
            || extra.len() != other
            || x.iter().chain(extra.iter()).any(|v| !v.is_finite())
        {
            return Err(Error::invalid(format!("invalid {name} input")));
        }
        let mut y = vec![f32::NAN; outputs];
        let model = &self.graphs[name];
        let mut error = [0u8; 1024];
        let noise = if extra.is_empty() {
            ptr::null_mut()
        } else {
            extra.as_mut_ptr()
        };
        // SAFETY: pinned graph, checked disjoint slices and matching layout.
        let result = unsafe {
            (self.probe)(
                model.as_ptr(),
                model.len(),
                p as i64,
                width,
                x.as_mut_ptr(),
                noise,
                y.as_mut_ptr(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        if result != 0 {
            return Err(Error::invalid(format!(
                "{name}: {}",
                String::from_utf8_lossy(&error).trim_end_matches('\0')
            )));
        }
        if y.iter().any(|v| !v.is_finite()) {
            return Err(Error::invalid(format!("non-finite {name} output")));
        }
        Ok(y)
    }

    /// Convert normalized 282-column rows into inverse-scaled WORLD features.
    pub fn acoustic(&self, x: Vec<f32>) -> Result<Vec<f64>> {
        self.output.denormalize(&self.predict(x)?)
    }

    fn predict(&self, mut x: Vec<f32>) -> Result<Vec<f32>> {
        let t = x.len() / 282;
        if !(1..=8192).contains(&t) || x.len() != t * 282 {
            return Err(Error::invalid(
                "expected 1..8192 static WORLD frames of 282 columns",
            ));
        }
        if self
            .noise
            .as_ref()
            .is_some_and(|files| !files.contains_key(&format!("{t}/mask.npy")))
        {
            return Err(Error::invalid(format!("missing noise for {t} frames; run pack_canon.py OUTPUT --frames {t} and supply --noise and --noise-sha256")));
        }
        let p = t + 4 - t % 4;
        for _ in t..p {
            x.extend_from_within((t - 1) * 282..t * 282);
        }
        // Reset once per phrase. The reference path keeps the original PyTorch sequence.
        let mut seed = 42;
        let mut noise = |name: &str, shape: String, count| -> Result<Vec<f32>> {
            let Some(files) = &self.noise else {
                return Ok(draws(&mut seed, name == "mask", count));
            };
            let file = format!("{t}/{name}.npy");
            Ok(
                scalers::parse_array(&files[&file], Path::new(&file), &shape, count, false)?
                    .into_iter()
                    .map(|v| v as f32)
                    .collect(),
            )
        };
        let mut mask = noise("mask", format!("{}, 1", p / 4 + 1), p / 4 + 1)?;
        if mask.iter().any(|&v| v != 0. && v != 2.) {
            return Err(Error::invalid(
                "invalid dropout mask; rerun pack_canon.py --frames",
            ));
        }
        let lf0 = self.run("lf0", p, &mut x, &mut mask)?;
        let mut condition = Vec::new();
        for (row, f) in x.chunks_exact(282).zip(&lf0) {
            condition.extend_from_slice(row);
            condition.push(*f);
        }
        let mut diffuse = |name: &str, c: usize| -> Result<Vec<f32>> {
            let enc = self.run(name, p, &mut condition, &mut [])?;
            let mut context = transpose(&enc, p);
            let mut draws = noise(name, format!("101, {c}, {p}"), 101 * c * p)?;
            let state = self.run(&format!("{name}-step"), p, &mut context, &mut draws)?;
            Ok(transpose(&state, c).into_iter().map(|v| v * 10.).collect())
        };
        let mgc = diffuse("mgc", 60)?;
        let bap = diffuse("bap", 5)?;
        let mut vuv_input = Vec::new();
        for i in 0..p {
            vuv_input.extend_from_slice(&x[i * 282..(i + 1) * 282]);
            vuv_input.extend_from_slice(&mgc[i * 60..(i + 1) * 60]);
            vuv_input.push(lf0[i]);
        }
        let vuv = self.run("vuv", p, &mut vuv_input, &mut [])?;
        let mut result = Vec::new();
        for i in 0..t {
            result.extend_from_slice(&mgc[i * 60..(i + 1) * 60]);
            result.extend([lf0[i], vuv[i]]);
            result.extend_from_slice(&bap[i * 5..(i + 1) * 5]);
        }
        Ok(result)
    }
}

fn draws(seed: &mut u32, mask: bool, count: usize) -> Vec<f32> {
    if mask {
        (0..count)
            .map(|_| {
                if crate::noise::uniform(seed) < 0.5 {
                    0.
                } else {
                    2.
                }
            })
            .collect()
    } else {
        (0..count)
            .map(|_| crate::noise::normal(seed) as f32)
            .collect()
    }
}

fn transpose(data: &[f32], rows: usize) -> Vec<f32> {
    let cols = data.len() / rows;
    (0..data.len())
        .map(|i| data[(i % rows) * cols + i / rows])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn runtime_draws_restart_per_phrase_and_continue_across_stages() {
        let phrase = || {
            let mut seed = 42;
            let p = 484;
            (
                draws(&mut seed, true, p / 4 + 1),
                draws(&mut seed, false, 101 * 60 * p),
                draws(&mut seed, false, 101 * 5 * p),
            )
        };
        let (mask, mgc, bap) = phrase();
        let (m, a, b) = phrase();
        assert_eq!(mask, m);
        assert_eq!(mgc, a);
        assert_eq!(bap, b);
        assert_ne!(&mgc[..bap.len()], bap);
        assert!(mask.iter().all(|&x| x == 0. || x == 2.));
        assert!(mask.contains(&0.) && mask.contains(&2.));
        for values in [mgc, bap] {
            let n = values.len() as f64;
            let mean = values.iter().map(|&v| v as f64).sum::<f64>() / n;
            let second = values.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>() / n;
            assert!(mean.abs() < 0.02 && (second - 1.).abs() < 0.02);
        }
    }

    #[test]
    fn supplements_only_describe_new_noise() {
        let digest = |data: &[u8]| format!("{:x}", Sha256::digest(data));
        let hash = "a".repeat(64);
        let bundle = |frames: usize, key: &str| {
            serde_json::to_vec(&serde_json::json!({
                (frames.to_string()):{"mask":hash, "bap":hash, (key):hash}
            }))
            .unwrap()
        };
        for n in [1, 480, 1200, 8192] {
            let data = bundle(n, "mgc");
            assert!(noise_pins(&data, &digest(&data)).unwrap().contains_key(&n));
            assert!(noise_pins(&data, &hash)
                .unwrap_err()
                .to_string()
                .contains("SHA-256"));
        }
        for data in [
            bundle(0, "mgc"),
            bundle(400, "mgc"),
            bundle(800, "mgc"),
            bundle(8193, "mgc"),
            bundle(480, "../vuv.onnx"),
        ] {
            assert!(noise_pins(&data, &digest(&data))
                .unwrap_err()
                .to_string()
                .contains("additional frame"));
        }
    }
    #[test]
    fn reject_changed_columns_and_noise() {
        let mut profile: Value = serde_json::from_str(PROFILE).unwrap();
        assert_eq!(profile["report_sha256"], REPORT_SHA256);
        assert_eq!(
            profile["model_sha256"]["qst.hed"],
            env!("ETK_QUESTIONS_SHA256")
        );
        profile.as_object_mut().unwrap().remove("report_sha256");
        let report = serde_json::json!({"configuration":profile,"graph_sha256":profile["graph_sha256"],"noise_sha256":profile["noise_sha256"],"local_only":true,"reference_match":false,"opset":17});
        check(&report).unwrap();
        let mut changed = report.clone();
        changed["configuration"]["report_sha256"] = REPORT_SHA256.into();
        assert!(check(&changed).is_err());
        let mut changed = report.clone();
        changed["configuration"]["acoustic"]["streams"]
            .as_array_mut()
            .unwrap()
            .swap(1, 2);
        assert!(check(&changed)
            .unwrap_err()
            .to_string()
            .contains("streams[1]"));
        let mut changed = report;
        changed["noise_sha256"]["400/mask.npy"] = Value::Null;
        assert!(check(&changed).is_err());
        assert!(verify(b"changed", "wrong", "timelag").is_err());
        assert_eq!(
            transpose(&[1., 2., 3., 4., 5., 6.], 2),
            [1., 4., 2., 5., 3., 6.]
        );
    }

    #[test]
    #[ignore = "requires trusted pinned local static trial and native adapters"]
    fn replay_static_graphs() -> Result<()> {
        let root = std::path::PathBuf::from(std::env::var_os("STATIC_TRIAL").unwrap());
        let dll = std::path::PathBuf::from(std::env::var_os("STATIC_PROBE").unwrap());
        let session =
            unsafe { StaticSession::open(&root.join("windows-preview"), REPORT_SHA256, &dll)? };
        for (song, t) in [("short", 400), ("higher", 400), ("long", 800)] {
            let timed = root.join("timed").join(song);
            let load = |file: &Path, rows, cols, batch| {
                crate::voice::matrix(&std::fs::read(file)?, rows, cols, batch)
            };
            let score = Path::new("tests/fixtures/score/vocal").join(format!("{song}.toml"));
            let x = crate::voice::timing_inputs::static_world(
                &root.join("windows-preview"),
                &score,
                "Lead",
                |stage, x| {
                    let name = if stage == Timing::Timelag {
                        "timelag"
                    } else {
                        "duration"
                    };
                    let path = |key| timed.join(format!("{name}.{key}.npy"));
                    let rows = x.len() / 278;
                    let out = session.timing(stage, x)?;
                    for (values, key) in out.iter().zip(["mean", "sigma"]) {
                        super::super::compare(key, &load(&path(key), rows, 1, true)?, values)?;
                    }
                    Ok(out)
                },
            )?;
            super::super::compare(song, &load(&timed.join("acoustic.npy"), t, 282, false)?, &x)?;
            let actual = session.predict(x)?;
            let expected = load(&root.join(format!("steps3/{song}.npy")), t, 67, false)?;
            let features = session.output.denormalize(&actual)?;
            let reference = session.output.denormalize(&expected)?;
            // The local profile explicitly records the raw VUV mismatch.
            // Compare the binary decision that WORLD consumes separately.
            for (i, (a, b)) in actual
                .chunks_exact(67)
                .zip(expected.chunks_exact(67))
                .enumerate()
            {
                super::super::compare(song, &b[..61], &a[..61])?;
                super::super::compare(song, &b[62..], &a[62..])?;
                let j = i * 67 + 61;
                assert_eq!(features[j] < 0.5, reference[j] < 0.5, "{song} VUV at {i}");
            }
            let world = std::path::PathBuf::from(std::env::var_os("STATIC_WORLD").unwrap());
            let audio = unsafe { crate::voice::world::synthesize_static(&world, &features)? };
            assert_eq!(audio.frames().len(), t * 240);
            assert!(audio.frames().iter().any(|f| f[0] != 0.));
            if let Some(dir) = std::env::var_os("STATIC_OUTPUT") {
                audio.write_wav24(std::path::PathBuf::from(dir).join(format!("{song}.wav")))?;
            }
        }
        Ok(())
    }
}
