//! Only the locally built example runs. No project can choose a worker.
use sourceform_fx_sdk::stream;
use std::process::{Command, Stdio};

fn render(notes: &[&str], block: usize) -> Vec<[f64; 2]> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_note_fx"))
        .args(notes)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (audio, timing) = stream::render(
        child.stdout.take().unwrap(),
        child.stdin.take().unwrap(),
        vec![[0.; 2]; 1024],
        block,
        || Ok(()),
    )
    .unwrap();
    assert!(child.wait().unwrap().success());
    assert_eq!(
        timing,
        stream::Timing {
            latency: 0,
            tail: 441
        }
    );
    assert_eq!(audio.len(), 1465);
    audio
}

#[test]
fn note_clock_survives_block_changes_and_release() {
    let notes = ["63:128:69:60", "64:129:72:90", "65:130:76:120"];
    let audio = render(&notes, 64);
    assert_eq!(audio, render(&notes, 97));
    assert!(audio[..63].iter().all(|f| *f == [0.; 2]));
    assert!(audio[64][0] > 0.);
    assert!(audio[130..571].iter().any(|f| f[0] != 0.));
    assert!(audio[571..].iter().all(|f| *f == [0.; 2]));
}

#[test]
fn overlapping_unisons_end_independently_and_bend_only_one_note() {
    let first = "0:128:69:100";
    let second = "64:1024:69:50:128:2";
    let a = render(&[first], 64);
    let b = render(&[second], 64);
    let both = render(&[first, second], 64);
    for ((x, y), mix) in a.iter().zip(&b).zip(&both) {
        assert!((mix[0] - (x[0] + y[0]) * 0.5).abs() < 1e-7);
        assert_eq!(mix[0], mix[1]);
    }
    let plain = render(&["64:1024:69:100"], 64);
    assert_eq!(2. * b[127][0], plain[127][0]);
    assert_ne!(2. * b[129][0], plain[129][0]);
    assert_eq!(a[600], [0.; 2]);
    assert_ne!(both[600], [0.; 2]);
}

#[test]
fn malformed_notes_are_rejected_before_streaming() {
    for note in [
        "1:1:60:80",
        "0:12:60:0",
        "0:12:60:80:12:1",
        "0:12:60:80:8:-61",
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_note_fx"))
            .arg(note)
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        assert!(String::from_utf8_lossy(&result.stderr).contains("expected start:end"));
    }
}
