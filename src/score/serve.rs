//! Sequential, read-only queries over local JSON Lines. Retains one static score.
use super::{notes, Project};
use crate::{Error, Result};
use serde_json::Value;
use std::io::{self, BufRead, Read, Write};

pub fn check(path: &str) -> Result<String> {
    let score = Project::open(path.as_ref())?.score;
    Ok(format!(
        "frames={} events={} tracks={} sections={}",
        score.frames,
        score.events.len(),
        score.tracks.len(),
        score.sections.len()
    ))
}

fn request(line: &[u8], last: &mut Option<notes::Notation>) -> Result<Value> {
    let args: Vec<String> =
        serde_json::from_slice(line).map_err(|e| Error::invalid(e.to_string()))?;
    match args.as_slice() {
        [action, path] if action == "check" => {
            *last = None;
            Ok(Value::String(check(path)?))
        }
        [action, ..] if action == "notes" || action == "analyze" => notes::query(&args, last),
        _ => Err(Error::invalid("expected check SONG, notes or analyze")),
    }
}

const LIMIT: usize = 64 * 1024;

fn serve(mut input: impl BufRead, mut output: impl Write) -> Result<()> {
    let mut line = Vec::new();
    let mut last = None;
    loop {
        line.clear();
        let size = input
            .by_ref()
            .take(LIMIT as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if size == 0 {
            return Ok(());
        }
        let result = if size > LIMIT {
            // Drain the rest without buffering an unbounded or partial next request.
            while !line.ends_with(b"\n") {
                line.clear();
                let mut chunk = input.by_ref().take(LIMIT as u64);
                if chunk.read_until(b'\n', &mut line)? == 0 {
                    break;
                }
            }
            Err(Error::invalid("request exceeds 65536 bytes"))
        } else {
            request(&line, &mut last)
        };
        match result {
            Ok(value) => writeln!(output, r#"{{"ok":true,"result":{value}}}"#)?,
            Err(err) => {
                let message = Value::String(err.to_string());
                writeln!(output, r#"{{"ok":false,"error":{message}}}"#)?;
            }
        }
        output.flush()?;
    }
}

pub fn run() -> Result<()> {
    serve(io::stdin().lock(), io::stdout().lock())
}
