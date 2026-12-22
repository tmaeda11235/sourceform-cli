fn gain(frames: &mut [[f32; 2]]) -> std::io::Result<()> {
    for sample in frames.iter_mut().flatten() {
        *sample *= 0.5;
    }
    Ok(())
}

#[cfg(feature = "registered")]
mod registered;

fn main() -> std::io::Result<()> {
    #[cfg(feature = "registered")]
    return registered::process(gain);
    #[cfg(not(feature = "registered"))]
    sourceform_fx_sdk::run(gain)
}

#[test]
fn halve_both_channels() {
    let mut frames = [[0.25, -1.0], [0.0, 0.5]];
    gain(&mut frames).unwrap();
    assert_eq!(frames, [[0.125, -0.5], [0.0, 0.25]]);
}
