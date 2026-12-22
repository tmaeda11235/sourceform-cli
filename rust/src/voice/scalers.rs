//! Per-column yoko scalers. No clipping: nnsvs.util.MinMaxScaler outputs
//! can exceed [0, 1], and the model consumes these values unchanged.
use crate::{packages, Error, Result};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Timelag,
    Duration,
    Acoustic,
}

impl Stage {
    fn layout(self) -> (&'static str, usize, usize) {
        match self {
            Self::Timelag => ("timelag", 331, 1),
            Self::Duration => ("duration", 331, 1),
            Self::Acoustic => ("acoustic", 335, 206),
        }
    }
}

pub struct Scaler {
    stage: Stage,
    input_scale: Vec<f64>,
    min: Vec<f64>,
    output_scale: Vec<f64>,
    mean: Vec<f64>,
}

// Accept only NumPy v1 contiguous little-endian floating point arrays of
// the expected rank, type and exact dimensions. Never deserialize objects.
pub(super) fn read_array(file: &Path, shape: &str, count: usize, double: bool) -> Result<Vec<f64>> {
    let bytes = packages::read(file, 32 << 20)?;
    parse_array(&bytes, file, shape, count, double)
}

pub(super) fn parse_array(
    bytes: &[u8],
    file: &Path,
    shape: &str,
    count: usize,
    double: bool,
) -> Result<Vec<f64>> {
    let invalid = || Error::invalid(format!("invalid scaler or noise array {}", file.display()));
    let width = if double { 8 } else { 4 };
    let size = count.checked_mul(width).ok_or_else(invalid)?;
    if bytes.len() < 10 || !bytes.starts_with(b"\x93NUMPY\x01\x00") {
        return Err(invalid());
    }
    let start = 10 + usize::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    let header = format!("{{'descr': '<f{width}', 'fortran_order': False, 'shape': ({shape}), }}");
    if bytes.len().checked_sub(start) != Some(size)
        || std::str::from_utf8(&bytes[10..start])
            .map_err(|_| invalid())?
            .trim_end()
            != header
    {
        return Err(invalid());
    }
    bytes[start..]
        .chunks_exact(width)
        .map(|b| {
            let v = if double {
                f64::from_le_bytes(b.try_into().unwrap())
            } else {
                f64::from(f32::from_le_bytes(b.try_into().unwrap()))
            };
            if !v.is_finite() {
                return Err(invalid());
            }
            Ok(v)
        })
        .collect()
}

impl Scaler {
    /// Load only the named stage of a matching, previously inspected package.
    pub fn yoko(root: &Path, stage: Stage) -> Result<Self> {
        let (_, inputs, outputs) = stage.layout();
        Self::load(root, stage, inputs, outputs)
    }

    /// Static WORLD profile, after package verification.
    pub fn static_world(root: &Path, stage: Stage) -> Result<Self> {
        let (inputs, outputs) = if stage == Stage::Acoustic {
            (282, 67)
        } else {
            (278, 1)
        };
        Self::load(root, stage, inputs, outputs)
    }

    fn load(root: &Path, stage: Stage, inputs: usize, outputs: usize) -> Result<Self> {
        let name = stage.layout().0;
        let read = |side: &str, key: &str, cols: usize| {
            let path = root.join(format!("model/{side}_{name}_scaler_{key}.npy"));
            read_array(&path, &format!("{cols},"), cols, side == "out")
        };
        let input_scale = read("in", "scale", inputs)?;
        let output_scale = read("out", "scale", outputs)?;
        if input_scale.iter().chain(&output_scale).any(|v| *v <= 0.) {
            return Err(Error::invalid(format!("nonpositive {name} scale")));
        }
        Ok(Self {
            stage,
            input_scale,
            output_scale,
            min: read("in", "min", inputs)?,
            mean: read("out", "mean", outputs)?,
        })
    }

    fn input(&self, i: usize, value: f64) -> f64 {
        let k = i % self.min.len();
        if self.stage == Stage::Acoustic {
            value * self.input_scale[k] + self.min[k]
        } else {
            f64::from(value as f32 * self.input_scale[k] as f32 + self.min[k] as f32)
        }
    }

    /// Flattened linguistic rows, after pitch conditioning, to model input.
    pub fn normalize(&self, features: &[f64]) -> Result<Vec<f32>> {
        if features.is_empty() || features.len() % self.min.len() != 0 {
            return Err(Error::invalid("wrong yoko input shape"));
        }
        features
            .iter()
            .enumerate()
            .map(|(i, &value)| {
                let v = self.input(i, value) as f32;
                if !v.is_finite() {
                    return Err(Error::invalid("non-finite normalized input"));
                }
                Ok(v)
            })
            .collect()
    }

    /// Invert a mean prediction (not sigma) or the full 206-column acoustic output.
    pub fn denormalize(&self, prediction: &[f32]) -> Result<Vec<f64>> {
        if prediction.is_empty() || prediction.len() % self.mean.len() != 0 {
            return Err(Error::invalid("wrong yoko prediction shape"));
        }
        prediction
            .iter()
            .enumerate()
            .map(|(i, &value)| {
                let k = i % self.mean.len();
                let v = f64::from(value) * self.output_scale[k] + self.mean[k];
                if !v.is_finite() {
                    return Err(Error::invalid("non-finite inverse transform"));
                }
                Ok(v)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_precision_and_unclipped_minmax() -> Result<()> {
        let mut s = Scaler {
            stage: Stage::Duration,
            input_scale: vec![1., 2.],
            min: vec![-1., 0.],
            output_scale: vec![3.],
            mean: vec![1.],
        };
        let value = 1. + 2f64.powi(-25);
        assert_eq!(s.normalize(&[value, 2., -2., 0.])?, [0., 4., -3., 0.]);
        s.stage = Stage::Acoustic;
        assert_eq!(s.normalize(&[value, 2.])?, [2f32.powi(-25), 4.]);
        assert_eq!(s.denormalize(&[-1., 2.])?, [-2., 7.]);
        assert!(s.normalize(&[]).is_err());
        assert!(s.normalize(&[0.]).is_err());
        assert!(s.normalize(&[0., f64::MAX]).is_err());
        assert!(s.denormalize(&[f32::NAN]).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires the local reference and probe_onnx --trace output"]
    fn replay_scalers() -> Result<()> {
        use std::env;
        use std::path::PathBuf;
        let root = PathBuf::from(env::var_os("DAW_VOICE_REFERENCE").unwrap());
        let graphs = PathBuf::from(env::var_os("DAW_VOICE_GRAPHS").unwrap());
        let hash = env::var("DAW_VOICE_SHA256").unwrap();
        let voice = crate::voice::inspect(&root, Some(&hash))?;
        let report: serde_json::Value =
            serde_json::from_slice(&packages::read(&graphs.join("report.json"), 65536)?).unwrap();
        assert_eq!(report["sha256"], hash);
        assert_eq!(report["reference_match"], true);
        for stage in [Stage::Timelag, Stage::Duration, Stage::Acoustic] {
            let (name, inputs, outputs) = stage.layout();
            let rows = report["stages"][name]["input_shape"][1].as_u64().unwrap() as usize;
            assert!(rows > 0 && rows <= voice.shape[0]);
            let scaler = Scaler::yoko(&root, stage)?;
            let load = |suffix: &str, cols: usize, double: bool| {
                let file = graphs.join(format!("scalers/{name}.{suffix}.npy"));
                read_array(&file, &format!("{rows}, {cols}"), rows * cols, double)
            };
            let double = stage == Stage::Acoustic;
            let raw = load("input.before", inputs, double)?;
            let scaled = load("input.after", inputs, double)?;
            for (i, &expected) in scaled.iter().enumerate() {
                assert_eq!(scaler.input(i, raw[i]), expected, "{name} input {i}");
            }
            let normalized = scaler.normalize(&raw)?;
            let model = super::super::matrix(
                &packages::read(&graphs.join(format!("{name}.x.npy")), 32 << 20)?,
                rows,
                inputs,
                true,
            )?;
            assert!(normalized == model, "{name} ONNX input mismatch");
            let prediction: Vec<_> = load("output.before", outputs, false)?
                .into_iter()
                .map(|x| x as f32)
                .collect();
            let expected = load("output.after", outputs, true)?;
            let actual = scaler.denormalize(&prediction)?;
            assert!(actual == expected, "{name} output mismatch");
            println!("{name}: {rows} rows, {inputs} in, {outputs} out, exact match");
        }
        Ok(())
    }
}
