//! Preview only a trained Canon projection. All executable inputs come from the
//! managed session, including the ONNX graph structure and all other initializers.
use super::{
    packages, verify, Digest, Error, Path, Result, Sha256, StaticSession, Value, REPORT_SHA256,
};
use std::ops::Range;

// For this exact digest, onnx.load_model_from_string(base).graph.initializer
// has unique raw_data strings for model.denoise_fn.output_projection.{weight,bias}.
// base.index(t.raw_data) gives these offsets. Shapes: float32 [60,256,1], [60].
const BASE: &str = "7f38f349f8717decfe110662953cb333846a5b387733bc8ee0a705f1093a3705";
const WEIGHT: Range<usize> = 60_435_661..60_497_101;
const BIAS: Range<usize> = 60_497_152..60_497_392;

fn projection(base: &mut [u8], new: &[u8], weight: Range<usize>, bias: Range<usize>) -> Result<()> {
    if base.len() != new.len()
        || new.len() < bias.end
        || base[..weight.start] != new[..weight.start]
        || base[weight.end..bias.start] != new[weight.end..bias.start]
        || base[bias.end..] != new[bias.end..]
    {
        return Err(Error::invalid(
            "candidate changes more than the Canon MGC projection",
        ));
    }
    for range in [weight.clone(), bias.clone()] {
        if new[range]
            .chunks_exact(4)
            .any(|bytes| !f32::from_le_bytes(bytes.try_into().unwrap()).is_finite())
        {
            return Err(Error::invalid("non-finite Canon MGC projection"));
        }
    }
    for range in [weight, bias] {
        base[range.clone()].copy_from_slice(&new[range]);
    }
    Ok(())
}

impl StaticSession {
    pub(in super::super) fn apply_candidate(&mut self, root: &Path, dir: &Path) -> Result<String> {
        let base = self
            .graphs
            .get_mut("mgc-step")
            .ok_or_else(|| Error::invalid("missing Canon MGC graph"))?;
        verify(base, BASE, "Canon MGC base")?;
        let bytes = packages::read(&root.join("graphs/report.json"), 1 << 20)?;
        verify(&bytes, REPORT_SHA256, "Canon base report")?;
        let mut expected: Value =
            serde_json::from_slice(&bytes).map_err(crate::voice::json_error)?;
        let graphs = dir.join("graphs");
        let new = packages::read(&graphs.join("mgc-step.onnx"), base.len() as u64)?;
        let digest = format!("{:x}", Sha256::digest(&new));
        for key in [
            "/configuration/graph_sha256/mgc-step",
            "/graph_sha256/mgc-step",
        ] {
            *expected
                .pointer_mut(key)
                .ok_or_else(|| Error::invalid("missing Canon graph digest"))? =
                Value::String(digest.clone());
        }
        let report: Value =
            serde_json::from_slice(&packages::read(&graphs.join("report.json"), 1 << 20)?)
                .map_err(crate::voice::json_error)?;
        if report != expected {
            return Err(Error::invalid(
                "candidate report does not match the Canon base and trained MGC graph",
            ));
        }
        projection(base, &new, WEIGHT, BIAS)?;
        Ok(digest)
    }
}

#[test]
fn only_finite_projection_values_may_change() {
    let mut new = [0u8; 11];
    new[1..5].copy_from_slice(&1f32.to_le_bytes());
    new[6..10].copy_from_slice(&(-2f32).to_le_bytes());
    let mut base = [0u8; 11];
    projection(&mut base, &new, 1..5, 6..10).unwrap();
    assert_eq!(base, new);
    for index in [0, 5, 10] {
        let mut bad = new;
        bad[index] = 1;
        assert!(projection(&mut base, &bad, 1..5, 6..10)
            .unwrap_err()
            .to_string()
            .contains("changes more"));
    }
    for (range, value) in [(1..5, f32::NAN), (6..10, f32::INFINITY)] {
        let mut bad = new;
        bad[range].copy_from_slice(&value.to_le_bytes());
        assert!(projection(&mut base, &bad, 1..5, 6..10)
            .unwrap_err()
            .to_string()
            .contains("non-finite"));
    }
    assert_eq!(base, new);
}
