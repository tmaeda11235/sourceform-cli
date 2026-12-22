//! Explicit Score creation. The renderer only sees ordinary, editable patterns.
use crate::{Error, Result};
use serde_json::{json, Value};
use std::{fs::OpenOptions, io::Write, path::Path};

pub const ID: &str = "generator.keys";
const VERSION: &str = "1.0.0";
const DEFAULT_BPM: u32 = 120;
const MIN_BPM: u32 = 30;
const MAX_BPM: u32 = 300;

pub fn schema() -> Value {
    json!({
        "id": ID, "version": VERSION, "api_version": 1, "kind": "generator",
        "description": "Two bars of broken chords for the built-in keys voice",
        "deterministic": true,
        "params": {
            "bpm": {"type":"integer","unit":"BPM","min":MIN_BPM,"max":MAX_BPM,
                "default":DEFAULT_BPM,"automatable":false},
            "seed": {"type":"integer","unit":"seed","min":0,"max":u32::MAX,
                "default":0,"automatable":false}
        }
    })
}

// A stable sequence of voicings, independent of platform and RNG library versions.
fn phrase(chord: [&str; 4], state: &mut u32) -> String {
    let [root, third, fifth, seventh] = chord;
    *state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    match *state >> 30 {
        0 => format!("{root} - {fifth} {seventh} . {third} {fifth} -"),
        1 => format!("{root} {third} {fifth} - . {seventh} {fifth} -"),
        2 => format!("{root} - . {third} {seventh} - {fifth} {third}"),
        _ => format!("{root} {fifth} . {third} {seventh} {fifth} - ."),
    }
}

pub fn generate(bpm: u32, seed: u32) -> Result<String> {
    if !(MIN_BPM..=MAX_BPM).contains(&bpm) {
        return Err(Error::invalid(format!(
            "expected bpm {MIN_BPM}..={MAX_BPM}"
        )));
    }
    let mut state = seed.wrapping_mul(0x9e37_79b9);
    let call = phrase(["F3", "A3", "C4", "E4"], &mut state);
    let answer = phrase(["C3", "E3", "G3", "B3"], &mut state);
    let text = format!(
        r#"# {ID} {VERSION}, seed = {seed}
[project]
bpm = {bpm}
order = ["A", "B"]

[tracks.Keys]
db = -9

[patterns.call]
voice = "keys"
step = 0.5
velocity = 92
notes = "{call}"

[patterns.answer]
voice = "keys"
step = 0.5
velocity = 80
notes = "{answer}"

[sections.A]
bars = 1
parts = {{ Keys = ["call"] }}

[sections.B]
bars = 1
parts = {{ Keys = ["answer"] }}
"#
    );
    let doc = toml::from_str(&text).map_err(|err| Error::invalid(format!("score: {err}")))?;
    super::compiler::compile(&doc)?;
    Ok(text)
}

pub fn run(args: &[String]) -> Result<()> {
    let [id, file, options @ ..] = args else {
        return Err(Error::invalid("expected generator ID and new TOML path"));
    };
    if id != ID {
        return Err(Error::invalid(format!("unknown generator {id}")));
    }
    let path = Path::new(file);
    if path.extension().and_then(|s| s.to_str()) != Some("toml") {
        return Err(Error::invalid("expected a new .toml path"));
    }
    let mut bpm = None;
    let mut seed = None;
    for pair in options.chunks(2) {
        let [flag, value] = pair else {
            return Err(Error::invalid("missing generator option value"));
        };
        let slot = match flag.as_str() {
            "--bpm" if bpm.is_none() => &mut bpm,
            "--seed" if seed.is_none() => &mut seed,
            _ => {
                return Err(Error::invalid(format!(
                    "unknown or duplicate option {flag}"
                )))
            }
        };
        *slot = Some(
            value
                .parse()
                .map_err(|_| Error::invalid(format!("expected unsigned integer for {flag}")))?,
        );
    }
    let text = generate(bpm.unwrap_or(DEFAULT_BPM), seed.unwrap_or(0))?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?
        .write_all(text.as_bytes())?;
    Ok(())
}
