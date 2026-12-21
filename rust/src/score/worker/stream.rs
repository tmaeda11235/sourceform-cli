//! A stage runs in one trusted process. Bound each round-trip, not the song.
use super::{fx_sdk, thread, Child, Duration, Error, Instant, Registration, Result, StereoBuffer};
use sourceform_fx_sdk::stream::{self, Timing};
use std::io;
use std::sync::mpsc::{sync_channel, RecvTimeoutError};

impl Registration {
    pub fn process_blocks(
        &self,
        input: StereoBuffer,
        block: usize,
        timeout: Duration,
    ) -> Result<(StereoBuffer, Timing)> {
        self.configured(input, block, timeout, None)
    }
    fn configured(
        &self,
        input: StereoBuffer,
        block: usize,
        timeout: Duration,
        settings: Option<&serde_json::Value>,
    ) -> Result<(StereoBuffer, Timing)> {
        if timeout.is_zero() || timeout > Duration::from_secs(60) {
            return Err(Error::invalid("worker timeout must be in (0, 60s]"));
        }
        if input.sample_rate().get() != fx_sdk::SAMPLE_RATE {
            return Err(Error::invalid("FX expects 44100 Hz"));
        }
        stream::validate_block(block).map_err(fx_sdk::host_error)?;
        let mut prefix = vec![];
        if let Some(s) = settings {
            prefix.extend_from_slice(b"DAWSET01");
            serde_json::to_writer(&mut prefix, s).map_err(io::Error::from)?;
            prefix.push(b'\n');
        }
        self.with_child(|child| exchange(child, input, block, timeout, prefix))
    }
}

fn exchange(
    child: &mut Child,
    input: StereoBuffer,
    block: usize,
    timeout: Duration,
    prefix: Vec<u8>,
) -> Result<(StereoBuffer, Timing)> {
    let rate = input.sample_rate();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = sync_channel(1);
    // No join on timeout: a descendant could still be holding an inherited pipe.
    let worker = thread::Builder::new().spawn(move || {
        use std::io::Write;
        stdin.write_all(&prefix)?;
        stream::render(stdout, stdin, input.into_frames(), block, || {
            tx.send(())
                .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))
        })
    })?;
    loop {
        match rx.recv_timeout(timeout) {
            Ok(()) => continue,
            Err(RecvTimeoutError::Timeout) => {
                return Err(Error::invalid("worker timeout waiting for FX block"))
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let (frames, timing) = worker
        .join()
        .map_err(|_| Error::invalid("worker exchange failed"))?
        .map_err(|e| Error::invalid(format!("invalid FX stream: {e}")))?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                return Err(Error::invalid(format!("abnormal exit: {status}")));
            }
            break;
        }
        if start.elapsed() >= timeout {
            return Err(Error::invalid("worker timeout waiting for exit"));
        }
        thread::sleep(Duration::from_millis(2));
    }
    Ok((StereoBuffer::new(rate, frames)?, timing))
}

use super::{master, save, Path, Project};
use crate::score::notes::Selection;

fn stage_error(track: &str, index: usize, error: impl std::fmt::Display) -> Error {
    Error::invalid(format!("tracks.{track}: worker[{index}]: {error}"))
}

pub(super) fn run(args: &[String]) -> Result<()> {
    let usage = || {
        Error::invalid("expected SONG --track NAME --stream FRAMES [--beats START:END] --exe PATH --sha256 HEX [--bypass] ... --allow-worker")
    };
    let [song, _, name, _, size, mut_args @ ..] = args else { return Err(usage()) };
    let block = size
        .parse::<usize>()
        .map_err(|_| stage_error(name, 0, "expected block size"))?;
    stream::validate_block(block).map_err(|e| stage_error(name, 0, e))?;
    let Some((allow, mut rest)) = mut_args.split_last() else { return Err(usage()) };
    if allow != "--allow-worker" {
        return Err(stage_error(name, 0, "explicit worker permission required"));
    }
    let beats = if rest.first().is_some_and(|x| x == "--beats") {
        let range = rest.get(..2).ok_or_else(usage)?;
        rest = &rest[2..];
        Some(range)
    } else {
        None
    };
    let saved = rest.first().is_some_and(|s| s == "--saved");
    if saved {
        rest = &rest[1..];
    }
    let mut stages = Vec::new();
    while !rest.is_empty() {
        let index = stages.len();
        if index >= 8 {
            return Err(stage_error(name, index, "at most 8 workers"));
        }
        let [exe_flag, exe, hash_flag, hash, next @ ..] = rest else { return Err(stage_error(name,index,usage())) };
        if exe_flag != "--exe" || hash_flag != "--sha256" {
            return Err(stage_error(name, index, usage()));
        }
        let worker = Registration::register(Path::new(exe), hash, true)
            .map_err(|e| stage_error(name, index, e))?;
        let bypass = next.first().is_some_and(|x| x == "--bypass");
        stages.push((worker, bypass));
        rest = &next[usize::from(bypass)..];
    }
    if stages.is_empty() {
        return Err(usage());
    }
    let project = Project::open(Path::new(song))?;
    let score = &project.score;
    let index = score
        .tracks
        .iter()
        .position(|t| t.name == *name)
        .ok_or_else(|| Error::invalid(format!("unknown track {name}")))?;
    if !score.audible(&score.tracks[index]) {
        return Err(stage_error(name, 0, "expected audible track"));
    }
    let settings = &score.tracks[index].workers;
    if saved {
        if settings.as_array().map(Vec::len) != Some(stages.len()) {
            return Err(stage_error(
                name,
                0,
                "expected one executable per saved stage",
            ));
        }
        for (i, (worker, bypass)) in stages.iter_mut().enumerate() {
            if *bypass {
                return Err(stage_error(name, i, "set bypass in Score with --saved"));
            }
            if settings[i]["sha256"] != worker.digest {
                return Err(stage_error(name, i, "saved payload SHA256 mismatch"));
            }
            *bypass = settings[i]["bypass"] == true;
        }
    }
    let range = beats
        .map(|flags| {
            let selection = Selection::resolve(score, flags)?;
            let &[(a, b)] = selection.ranges.as_slice() else { return Err(usage()) };
            project.preview_range(a, b)
        })
        .transpose()?;
    let mut reports = vec![];
    let mix = project.mix_stems(Some(index), |i| {
        let mut stem = project.render_track(i)?;
        if i != index {
            return Ok(stem);
        }
        for (j, (worker, bypass)) in stages.iter().enumerate() {
            let timing = if *bypass {
                Timing {
                    latency: 0,
                    tail: 0,
                }
            } else {
                let (out, timing) = worker
                    .configured(stem, block, Duration::from_secs(5),settings.get(j).filter(|_| saved))
                    .map_err(|e| stage_error(name, j, e))?;
                stem = out;
                timing
            };
            reports.push(serde_json::json!({
                "settings":settings.get(j).filter(|_| saved), "sha256": worker.digest, "bypass": bypass,
                "latency": timing.latency, "tail": timing.tail
            }));
        }
        Ok(stem)
    })?;
    let output = master::process(mix, project.master.as_ref())?;
    let (filename, output) = match range {
        Some((start, len)) => ("preview.wav", output.slice(start, len)?),
        None => ("mix.wav", output),
    };
    let receipt = serde_json::json!({
        "track": name, "protocol": "DAWFX002", "point": "post_fader_pre_mix",
        "block": block, "stages": reports, "frames": output.frames().len(),
        "beats": beats.map(|v| &v[1])
    });
    save(&project, &output, filename, receipt)
}
