// One-pole low-pass. Keep independent left and right state for one song.
fn filter(state: &mut [f32; 2], frames: &mut [[f32; 2]]) -> std::io::Result<()> {
    for frame in frames {
        for (value, previous) in frame.iter_mut().zip(state.iter_mut()) {
            *previous = 0.5 * *previous + 0.5 * *value;
            *value = *previous;
        }
    }
    Ok(())
}

#[cfg(feature = "registered")]
#[path = "../registered.rs"]
mod registered;

fn main() -> std::io::Result<()> {
    let mut state = [0.0; 2];
    #[cfg(feature = "registered")]
    return registered::process(|frames| filter(&mut state, frames));
    #[cfg(not(feature = "registered"))]
    sourceform_fx_sdk::run(|frames| filter(&mut state, frames))
}

#[test]
fn stereo_impulse_response() {
    let mut frames = [[1.0, 0.0], [0.0, -1.0], [0.0, 0.0]];
    let mut state = [0.0; 2];
    filter(&mut state, &mut frames[..1]).unwrap();
    filter(&mut state, &mut frames[1..]).unwrap();
    assert_eq!(frames, [[0.5, 0.0], [0.25, -0.5], [0.125, -0.25]]);
}
