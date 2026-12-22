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
        let prefix = prefix(settings)?;
        self.with_child(|child| exchange(child, input, block, timeout, prefix))
    }
}

pub(super) fn prefix(settings: Option<&serde_json::Value>) -> Result<Vec<u8>> {
    let mut prefix = vec![];
    if let Some(s) = settings {
        prefix.extend_from_slice(b"DAWSET01");
        serde_json::to_writer(&mut prefix, s).map_err(io::Error::from)?;
        prefix.push(b'\n');
    }
    Ok(prefix)
}

pub(super) trait Peer {
    type Input: io::Write + Send + 'static;
    type Output: io::Read + Send + 'static;
    fn pipes(&mut self) -> (Self::Input, Self::Output);
    fn poll(&mut self) -> io::Result<Option<std::process::ExitStatus>>;
}
impl Peer for Child {
    type Input = std::process::ChildStdin;
    type Output = std::process::ChildStdout;
    fn pipes(&mut self) -> (Self::Input, Self::Output) {
        (self.stdin.take().unwrap(), self.stdout.take().unwrap())
    }
    fn poll(&mut self) -> io::Result<Option<std::process::ExitStatus>> {
        self.try_wait()
    }
}
pub(super) fn exchange(
    child: &mut impl Peer,
    input: StereoBuffer,
    block: usize,
    timeout: Duration,
    prefix: Vec<u8>,
) -> Result<(StereoBuffer, Timing)> {
    let rate = input.sample_rate();
    let (mut stdin, stdout) = child.pipes();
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
        if let Some(status) = child.poll()? {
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
    run_with(args, Project::open, registered_fx)
}

#[cfg(all(windows, target_arch = "x86_64"))]
fn registered_fx(
    root: &Path,
    stage: &serde_json::Value,
    input: StereoBuffer,
    block: usize,
    timeout: Duration,
) -> Result<(StereoBuffer, Timing, bool)> {
    let spec = stage["plugin"]
        .as_str()
        .ok_or_else(|| Error::invalid("missing FX identity"))?;
    let digest = stage["sha256"]
        .as_str()
        .ok_or_else(|| Error::invalid("missing FX digest"))?;
    let executable = crate::packages::trust::approved_payload(root, spec, digest)?;
    let worker = Registration {
        executable,
        digest: digest.to_owned(),
    };
    let (out, timing) = worker.isolated_stream(input, block, timeout, Some(stage))?;
    Ok((out, timing, true))
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
fn registered_fx(
    _: &Path,
    _: &serde_json::Value,
    _: StereoBuffer,
    _: usize,
    _: Duration,
) -> Result<(StereoBuffer, Timing, bool)> {
    Err(Error::invalid("registered FX unavailable"))
}

// Send the full track so a preview starts with the correct active notes.
fn note_stage(
    project: &Project,
    index: usize,
    stage: &serde_json::Value,
) -> Result<serde_json::Value> {
    let score = &project.score;
    if score.recordings.iter().any(|r| r.track == index) {
        return Err(Error::invalid(
            "note input requires a track without recordings",
        ));
    }
    let mut notes = Vec::new();
    for e in score.events.iter().filter(|e| e.track == index) {
        if !e.automation.is_empty()
            || e.target.is_some()
            || (!e.instrument && matches!(e.voice.as_str(), "kick" | "hat"))
        {
            return Err(Error::invalid(
                "note input requires pitched events without morph or pattern automation",
            ));
        }
        notes.push(serde_json::json!([
            e.start,
            e.start + e.gate,
            e.midi,
            e.velocity,
            e.gain
        ]));
    }
    if notes.is_empty() {
        return Err(Error::invalid("expected note events"));
    }
    let mut settings = stage.clone();
    settings["notes"] = serde_json::Value::Array(notes);
    Ok(settings)
}

// Private so only the in-module audio fixture can supply a simulated grant.
fn run_with(
    args: &[String],
    open: impl FnOnce(&Path) -> Result<Project>,
    mut apply: impl FnMut(
        &Path,
        &serde_json::Value,
        StereoBuffer,
        usize,
        Duration,
    ) -> Result<(StereoBuffer, Timing, bool)>,
) -> Result<()> {
    let usage = || {
        if cfg!(feature = "basic-release") {
            return Error::invalid(
                "expected SONG --track NAME --stream FRAMES [--beats START:END] --registered",
            );
        }
        Error::invalid("expected SONG --track NAME --stream FRAMES [--beats START:END] --exe PATH --sha256 HEX [--bypass] ... --allow-worker")
    };
    let [song, _, name, _, size, mut_args @ ..] = args else { return Err(usage()) };
    let block = size
        .parse::<usize>()
        .map_err(|_| stage_error(name, 0, "expected block size"))?;
    stream::validate_block(block).map_err(|e| stage_error(name, 0, e))?;
    let Some((allow, mut rest)) = mut_args.split_last() else { return Err(usage()) };
    let registered = cfg!(all(windows, target_arch = "x86_64")) && allow == "--registered";
    if !registered && allow != "--allow-worker" {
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
    if registered && (saved || !rest.is_empty()) {
        return Err(usage());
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
    if stages.is_empty() && !registered {
        return Err(usage());
    }
    let project = open(Path::new(song))?;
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
    let count = if registered {
        settings
            .as_array()
            .filter(|stages| !stages.is_empty())
            .ok_or_else(|| stage_error(name, 0, "expected saved FX stages"))?
            .len()
    } else {
        stages.len()
    };
    let range = beats
        .map(|flags| {
            let selection = Selection::resolve(score, flags)?;
            let &[(a, b)] = selection.ranges.as_slice() else { return Err(usage()) };
            project.preview_range(a, b)
        })
        .transpose()?;
    let instrument = if (saved || registered)
        && settings[0]["input"] == "notes"
        && settings[0]["bypass"] != true
    {
        Some(note_stage(&project, index, &settings[0]).map_err(|e| stage_error(name, 0, e))?)
    } else {
        None
    };
    let mut reports = vec![];
    let mix = project.mix_stems(Some(index), |i| {
        if i != index {
            return project.render_track(i);
        }
        let mut stem = if instrument.is_some() {
            StereoBuffer::new(
                crate::SampleRate::new(fx_sdk::SAMPLE_RATE)?,
                vec![[0.; 2]; score.frames as usize],
            )?
        } else {
            project.render_track(i)?
        };
        for j in 0..count {
            let stage = settings.get(j).filter(|_| saved || registered);
            let (bypass, digest) = if registered {
                let hash = settings[j]["sha256"]
                    .as_str()
                    .ok_or_else(|| stage_error(name, j, "missing FX digest"))?;
                (settings[j]["bypass"] == true, hash)
            } else {
                (stages[j].1, stages[j].0.digest.as_str())
            };
            let (timing, isolated) = if bypass {
                (
                    Timing {
                        latency: 0,
                        tail: 0,
                    },
                    false,
                )
            } else {
                let timeout = Duration::from_secs(5);
                let payload = if j == 0 {
                    instrument.as_ref().or(stage)
                } else {
                    stage
                };
                let result = if registered {
                    // Only the event payload changes. Resolve and authorize every stage as usual.
                    apply(
                        &project.root,
                        payload.unwrap_or(&settings[j]),
                        stem,
                        block,
                        timeout,
                    )
                } else {
                    stages[j]
                        .0
                        .configured(stem, block, timeout, payload)
                        .map(|(out, timing)| (out, timing, false))
                };
                let (out, timing, isolated) = result.map_err(|e| stage_error(name, j, e))?;
                stem = if j == 0 && instrument.is_some() {
                    Project::finish_stem(&score.tracks[i], out.into_frames())?
                } else {
                    out
                };
                (timing, isolated)
            };
            reports.push(serde_json::json!({
                "settings":stage, "sha256": digest, "bypass": bypass, "isolated":isolated,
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
        "track": name, "protocol": "DAWFX002", "point": if instrument.is_some() {"instrument_pre_fx"}else{"post_fader_pre_mix"},
        "block": block, "stages": reports, "frames": output.frames().len(),
        "beats": beats.map(|v| &v[1])
    });
    save(&project, &output, filename, receipt)
}

#[cfg(all(test, windows, target_arch = "x86_64"))]
#[test]
#[ignore = "build the SDK gain_fx with --features registered into this target directory (docs/building.md)"]
fn registered_audio_fixture() -> Result<()> {
    use sha2::{Digest, Sha256};
    use std::fs;
    let exe = std::env::current_exe()?
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("gain_fx.exe");
    let hash = format!("{:x}", Sha256::digest(fs::read(&exe)?));
    let root = std::env::temp_dir().join(format!("daw-fx-song-{}", std::process::id()));
    fs::create_dir(&root)?;
    let song = root.join("song.toml");
    fs::write(
        &song,
        r#"[project]
bpm=120
order=["a"]
[tracks.Lead]
db=-6
[patterns.line]
voice="keys"
step=1
notes="C4 E4 G4 C5"
[sections.a]
bars=1
parts={Lead=["line"]}
"#,
    )?;
    let mut calls = 0;
    for range in ["", "--beats 0:1 "] {
        let mut args = vec![song.to_string_lossy().to_string()];
        args.extend(
            format!("--track Lead --stream 256 {range}--registered")
                .split_whitespace()
                .map(str::to_owned),
        );
        run_with(
            &args,
            |path| {
                let mut project = Project::open(path)?;
                project.score.tracks[0].workers = serde_json::json!([{
                    "plugin":"fx/demo-gain@0.1.0","sha256":hash,"bypass":false,
                    "params":{"ratio":0.5},"automation":{}
                }]);
                Ok(project)
            },
            |_, stage, input, block, timeout| {
                // Only this test's known example receives the resolved settings.
                assert_eq!(stage["plugin"], "fx/demo-gain@0.1.0");
                assert_eq!(stage["sha256"], hash);
                // gain_fx consumes the settings line but uses a fixed factor.
                // Check the wire payload independently of its output samples.
                let header = prefix(Some(stage))?;
                let json = header
                    .strip_prefix(b"DAWSET01")
                    .unwrap()
                    .strip_suffix(b"\n")
                    .unwrap();
                let sent: serde_json::Value = serde_json::from_slice(json).unwrap();
                assert_eq!(&sent, stage);
                assert_eq!(sent["params"]["ratio"], 0.5);
                let worker = Registration::register(&exe, &hash, true)?;
                let first = input
                    .frames()
                    .iter()
                    .position(|f| f[0].abs() > 0.001)
                    .unwrap();
                let expected = input.frames()[first][0] as f32 * 0.5;
                let (out, timing) = worker.configured(input, block, timeout, Some(stage))?;
                assert_eq!(out.frames()[first][0], f64::from(expected));
                calls += 1;
                Ok((out, timing, false))
            },
        )?;
    }
    assert_eq!(calls, 2);
    let mut mix = Vec::new();
    let mut preview = Vec::new();
    for folder in fs::read_dir(root.join(".score-build"))? {
        let path = folder?.path();
        if path.join("mix.wav").is_file() {
            mix = fs::read(path.join("mix.wav"))?;
        }
        if path.join("preview.wav").is_file() {
            preview = fs::read(path.join("preview.wav"))?;
        }
    }
    assert!(mix.len() > preview.len() && preview.len() > 44);
    assert_eq!(&mix[44..preview.len()], &preview[44..]);
    fs::remove_dir_all(root)?;
    Ok(())
}
