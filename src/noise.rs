//! Deterministic audio draws. The caller owns the stream for a note or phrase.
pub(crate) fn uniform(state: &mut u32) -> f64 {
    *state = state.wrapping_mul(1664525).wrapping_add(1013904223);
    (f64::from(*state) + 0.5) / 4294967296.
}

pub(crate) fn normal(state: &mut u32) -> f64 {
    (-2. * uniform(state).ln()).sqrt() * (std::f64::consts::TAU * uniform(state)).cos()
}
