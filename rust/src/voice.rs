//! Read the training exporter’s reference format. Never execute a checkpoint.
use crate::{packages, Error, Result, SampleRate};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::Path};

fn format_v1() -> Value {
    json!({
        "format_version":1,"engine":"nnsvs-world-reference",
        "model":"model","dictionary":"dictionary","license":"LICENSE",
        "dictionary_license":"dictionary/COPYING","preprocessing":"model/config.yaml",
        "questions":"model/qst.hed","input":"phrase.xml","input_format":"Japanese MusicXML",
        "timing":"timing.json","timing_format":"HTS context, start and end in 100 ns ticks",
        "acoustic":"acoustic.npy","acoustic_format":"float32 [frame, feature], before WORLD postprocessing",
        "seed":42,"atol":1e-5,"rtol":1e-5
    })
}

fn resources() -> Vec<String> {
    let mut files = [
        "LICENSE",
        "manifest.json",
        "timing.json",
        "acoustic.npy",
        "phrase.xml",
        "model/config.yaml",
        "model/qst.hed",
        "dictionary/COPYING",
        "dictionary/japanese.macron",
    ]
    .map(String::from)
    .to_vec();
    for enc in ["utf_8", "euc_jp", "shift_jis"] {
        for ext in ["conf", "table"] {
            files.push(format!("dictionary/japanese.{enc}.{ext}"));
        }
    }
    for stage in ["timelag", "duration", "acoustic"] {
        for ext in ["pth", "yaml"] {
            files.push(format!("model/{stage}_model.{ext}"));
        }
        for (side, stat) in [
            ("in", "min"),
            ("in", "scale"),
            ("out", "mean"),
            ("out", "scale"),
            ("out", "var"),
        ] {
            files.push(format!("model/{side}_{stage}_scaler_{stat}.npy"));
        }
    }
    files
}

fn absolute(line: &str) -> bool {
    let code = line.split('#').next().unwrap_or_default();
    code.split(|c: char| c.is_whitespace() || "'\"[,".contains(c))
        .any(|s| {
            s.starts_with('/')
                || s.starts_with("\\\\")
                || matches!(
                    s.as_bytes(),
                    [b'a'..=b'z' | b'A'..=b'Z', b':', b'/' | b'\\', ..]
                )
        })
}

// Match export_voice.inspect_voice: root files first, then dictionary, then model.
// Paths come exclusively from the fixed v1 inventory, never from manifest values.
fn inventory(root: &Path) -> Result<(String, BTreeMap<String, Vec<u8>>)> {
    let mut names = resources();
    names.sort_by_key(|s| (s.contains('/'), s.clone()));
    for folder in ["", "dictionary", "model"] {
        let dir = root.join(folder);
        if !dir.symlink_metadata()?.is_dir() || dir.canonicalize()? != dir {
            return Err(Error::invalid(format!("invalid directory {folder}")));
        }
        for item in fs::read_dir(dir)? {
            let entry = item?;
            let name = entry.file_name();
            if folder.is_empty() && (name == "dictionary" || name == "model") {
                continue;
            }
            if !names.iter().any(|n| root.join(n) == entry.path()) {
                return Err(Error::invalid(format!("unexpected entry {name:?}")));
            }
        }
    }
    let mut digest = Sha256::new();
    let mut data = BTreeMap::new();
    for name in names {
        let path = root.join(&name);
        let limit = match name.as_str() {
            "manifest.json" => 64 * 1024,
            "timing.json" | "LICENSE" => 1024 * 1024,
            _ => 128 * 1024 * 1024,
        };
        let bytes =
            packages::read(&path, limit).map_err(|e| Error::invalid(format!("{name}: {e}")))?;
        if path.canonicalize()? != path
            || (bytes.is_empty() && name != "dictionary/japanese.macron")
        {
            return Err(Error::invalid(format!("invalid resource {name}")));
        }
        if name.ends_with(".yaml") || name == "LICENSE" {
            let text = std::str::from_utf8(&bytes)
                .map_err(|_| Error::invalid(format!("expected UTF-8 in {name}")))?;
            if text.trim().is_empty() || (name.ends_with(".yaml") && text.lines().any(absolute)) {
                return Err(Error::invalid(format!("empty or nonportable {name}")));
            }
        }
        digest.update(name.as_bytes());
        digest.update([0]);
        digest.update(Sha256::digest(&bytes));
        if matches!(
            name.as_str(),
            "manifest.json" | "timing.json" | "acoustic.npy"
        ) {
            data.insert(name, bytes);
        }
    }
    Ok((format!("{:x}", digest.finalize()), data))
}

// Only the exporter’s little-endian, C-order NumPy 1.0 matrix encoding.
fn matrix(bytes: &[u8], rows: usize, cols: usize, batched: bool) -> Result<Vec<f32>> {
    if bytes.len() < 10 || !bytes.starts_with(b"\x93NUMPY\x01\x00") {
        return Err(Error::invalid("expected NumPy v1.0"));
    }
    let end = 10 + usize::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    let header = std::str::from_utf8(
        bytes
            .get(10..end)
            .ok_or_else(|| Error::invalid("truncated header"))?,
    )
    .map_err(|_| Error::invalid("bad header"))?;
    let batch = if batched { "1, " } else { "" };
    let expected =
        format!("{{'descr': '<f4', 'fortran_order': False, 'shape': ({batch}{rows}, {cols}), }}");
    let data = &bytes[end..];
    if header.trim_end() != expected
        || rows == 0
        || cols == 0
        || rows.checked_mul(cols).and_then(|n| n.checked_mul(4)) != Some(data.len())
    {
        return Err(Error::invalid("wrong matrix type, shape or length"));
    }
    data.chunks_exact(4)
        .map(|b| {
            let sample = f32::from_le_bytes(b.try_into().unwrap());
            if !sample.is_finite() {
                return Err(Error::invalid("non-finite acoustic value"));
            }
            Ok(sample)
        })
        .collect()
}

#[derive(Debug)]
pub struct Reference {
    pub sha256: String,
    pub sample_rate: SampleRate,
    pub frame_period_ms: f64,
    /// HTS start and exclusive end in 100 ns ticks.
    pub boundaries: Vec<(u64, u64)>,
    pub shape: [usize; 2],
    /// Row-major expected acoustic features, before WORLD processing.
    pub features: Vec<f32>,
}

fn json_error(e: serde_json::Error) -> Error {
    Error::invalid(e.to_string())
}

/// Validate an unpacked local reference, optionally pinned by the exporter’s SHA-256.
pub fn inspect(root: &Path, expected_sha256: Option<&str>) -> Result<Reference> {
    if !root.symlink_metadata()?.is_dir() {
        return Err(Error::invalid("expected voice directory"));
    }
    let (sha256, files) = inventory(&root.canonicalize()?)?;
    if expected_sha256.is_some_and(|v| v != sha256) {
        return Err(Error::invalid("voice package SHA-256 mismatch"));
    }
    let manifest: Value = serde_json::from_slice(&files["manifest.json"]).map_err(json_error)?;
    if manifest["format_version"] != 1 {
        return Err(Error::invalid("unknown format version"));
    }
    let fields = format_v1();
    let fields = fields.as_object().unwrap();
    if manifest.as_object().unwrap().len() != fields.len() + 3 {
        return Err(Error::invalid("unexpected voice manifest fields"));
    }
    for (key, value) in fields {
        if manifest.get(key) != Some(value) {
            return Err(Error::invalid(format!("unexpected {key}")));
        }
    }
    let [rows, cols]: [usize; 2] =
        serde_json::from_value(manifest["acoustic_shape"].clone()).map_err(json_error)?;
    let period = manifest["frame_period_ms"]
        .as_f64()
        .filter(|p| *p > 0. && (*p * 10000.).is_finite())
        .ok_or_else(|| Error::invalid("invalid frame period"))?;
    let sample_rate = SampleRate::new(
        serde_json::from_value(manifest["sample_rate"].clone()).map_err(json_error)?,
    )?;
    let timing: Vec<(String, u64, u64)> =
        serde_json::from_slice(&files["timing.json"]).map_err(json_error)?;
    let mut boundaries = Vec::new();
    let mut previous = 0;
    for (label, start, end) in timing {
        if label.trim().is_empty() || label.contains("-xx+") || start < previous || start >= end {
            return Err(Error::invalid("invalid phoneme boundary"));
        }
        previous = end;
        boundaries.push((start, end));
    }
    let first = boundaries
        .first()
        .ok_or_else(|| Error::invalid("no phonemes"))?
        .0;
    if ((previous - first) as f64 / (period * 10000.) - rows as f64).abs() > 0.5 {
        return Err(Error::invalid("timing and acoustic duration disagree"));
    }
    let features = matrix(&files["acoustic.npy"], rows, cols, false)?;
    Ok(Reference {
        sha256,
        sample_rate,
        frame_period_ms: period,
        boundaries,
        shape: [rows, cols],
        features,
    })
}

pub fn run(args: &[String]) -> Result<Value> {
    #[cfg(all(windows, target_arch = "x86_64"))]
    if args.first().is_some_and(|s| s == "runtime") {
        return onnx::runtime::command(&args[1..]);
    }
    #[cfg(all(windows, target_arch = "x86_64"))]
    if args.first().is_some_and(|s| s == "render") {
        if cfg!(feature = "basic-release") {
            return Err(Error::invalid(
                "voice render unavailable in the basic release; remove manual DLL and trust options and use a release with an approved voice runtime; voice inspect remains available",
            ));
        }
        return onnx::render_command(&args[1..]);
    }
    let (root, hash) = match args {
        [cmd, dir] if cmd == "inspect" => (dir, None),
        [cmd, dir, flag, hash] if cmd == "inspect" && flag == "--sha256" => {
            (dir, Some(hash.as_str()))
        }
        _ => return Err(Error::invalid("expected voice inspect DIR [--sha256 HEX]")),
    };
    let reference = inspect(Path::new(root), hash)?;
    Ok(json!({
        "engine": "nnsvs-world-reference",
        "native_inference": false,
        "sha256": reference.sha256,
        "sample_rate": reference.sample_rate.get(),
        "frame_period_ms": reference.frame_period_ms,
        "phones": reference.boundaries.len(),
        "acoustic_shape": reference.shape,
    }))
}

pub mod conditioning;
pub mod labels;
pub mod mlpg;
#[cfg(all(windows, target_arch = "x86_64"))]
pub mod onnx;
pub mod pitch;
pub mod questions;
pub mod scalers;
pub mod spectra;
pub mod timing;
pub mod timing_inputs;
#[cfg(all(windows, target_arch = "x86_64"))]
pub mod world;
