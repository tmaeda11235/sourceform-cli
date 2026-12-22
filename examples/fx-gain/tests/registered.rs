#![cfg(feature = "registered")]
use sourceform_fx_sdk::stream;
use std::io::Write;
use std::process::{Command, Stdio};

fn render(exe: &str) -> Vec<[f64; 2]> {
    let mut child = Command::new(exe)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut pipe = child.stdin.take().unwrap();
    pipe.write_all(b"DAWSET01{\"params\":{\"ratio\":0.5}}\n")
        .unwrap();
    let (audio, timing) = stream::render(
        child.stdout.take().unwrap(),
        pipe,
        vec![[1., 0.], [0., -1.], [0., 0.]],
        1,
        || Ok(()),
    )
    .unwrap();
    assert!(child.wait().unwrap().success());
    assert_eq!((timing.latency, timing.tail), (0, 0));
    audio
}

#[test]
fn registered_examples_keep_state_across_blocks() {
    assert_eq!(
        render(env!("CARGO_BIN_EXE_gain_fx")),
        [[0.5, 0.], [0., -0.5], [0., 0.]]
    );
    assert_eq!(
        render(env!("CARGO_BIN_EXE_filter_fx")),
        [[0.5, 0.], [0.25, -0.5], [0.125, -0.25]]
    );
}
