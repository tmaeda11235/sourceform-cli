//! Explicit, process-local registration for trusted standalone test workers.
//! No score, package or cache can request registration. This is not a sandbox.
use super::{master, Project};
use crate::{audio::StereoBuffer, fx_sdk, Error, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[cfg(windows)]
mod isolated;
mod stream;

const MAX_EXE: u64 = 128 * 1024 * 1024;

#[derive(Debug)]
pub struct Registration {
    executable: PathBuf,
    digest: String,
}

impl Registration {
    /// The expected hash must come from a trusted build, independently of the song.
    pub fn register(path: &Path, expected_sha256: &str, allow: bool) -> Result<Self> {
        if !allow {
            return Err(Error::invalid("explicit worker permission required"));
        }
        if !path.is_absolute() || !path.symlink_metadata()?.is_file() {
            return Err(Error::invalid("expected absolute worker file"));
        }
        if expected_sha256.len() != 64 || !expected_sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::invalid("expected worker SHA256"));
        }
        let worker = Self {
            executable: path.canonicalize()?,
            digest: expected_sha256.to_ascii_lowercase(),
        };
        worker.check()?;
        Ok(worker)
    }

    fn check(&self) -> Result<File> {
        self.check_source(false)
    }
    fn check_source(&self, _stored: bool) -> Result<File> {
        let path = &self.executable;
        if !path.symlink_metadata()?.is_file() || path.canonicalize()? != *path {
            return Err(Error::invalid("worker path changed"));
        }
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // Never let CreateProcess interpret a batch file or infer an extension.
            let valid = if _stored {
                path.file_name() == Some(std::ffi::OsStr::new("plugin.bin"))
            } else {
                path.extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            };
            if !valid {
                return Err(Error::invalid("expected worker .exe"));
            }
            options.share_mode(1); // FILE_SHARE_READ, deny writes/deletion through launch.
        }
        let mut file = options.open(path)?;
        let mut hash = Sha256::new();
        let size = io::copy(&mut (&mut file).take(MAX_EXE + 1), &mut hash)?;
        if size == 0 || size > MAX_EXE || format!("{:x}", hash.finalize()) != self.digest {
            return Err(Error::invalid("worker size or SHA256 mismatch"));
        }
        Ok(file)
    }

    /// Run a single stage. Each invocation starts with a new process.
    pub fn process(&self, input: &StereoBuffer, timeout: Duration) -> Result<StereoBuffer> {
        self.execute(input, timeout)
            .map_err(|e| Error::invalid(format!("worker[0] {}: {e}", self.executable.display())))
    }

    fn execute(&self, input: &StereoBuffer, timeout: Duration) -> Result<StereoBuffer> {
        if timeout.is_zero() || timeout > Duration::from_secs(60) {
            return Err(Error::invalid("worker timeout must be in (0, 60s]"));
        }
        let mut request = Vec::new();
        fx_sdk::write(&mut request, input)?;
        let output = self.with_child(|child| exchange(child, request, timeout))?;
        if input.frames().len() != output.frames().len() {
            return Err(Error::invalid("worker changed frame count"));
        }
        Ok(output)
    }

    fn with_child<T>(&self, operation: impl FnOnce(&mut Child) -> Result<T>) -> Result<T> {
        let _verified = self.check()?;
        let mut child = Command::new(&self.executable)
            .current_dir(self.executable.parent().unwrap())
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let result = operation(&mut child);
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result
    }
}

// Bound the whole exchange, including a peer which never reads stdin or never
// closes stdout. Only join completed threads, even if an inherited pipe is open.
fn exchange(child: &mut Child, request: Vec<u8>, timeout: Duration) -> Result<StereoBuffer> {
    let start = Instant::now();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let writer = thread::Builder::new().spawn(move || stdin.write_all(&request))?;
    let reader = thread::Builder::new().spawn(move || fx_sdk::read(stdout))?;
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                return Err(Error::invalid(format!("abnormal exit: {status}")));
            }
            if reader.is_finished() && writer.is_finished() {
                writer
                    .join()
                    .map_err(|_| Error::invalid("worker writer failed"))??;
                return reader
                    .join()
                    .map_err(|_| Error::invalid("worker reader failed"))?
                    .map_err(|e| Error::invalid(format!("invalid output: {e}")));
            }
        }
        if start.elapsed() >= timeout {
            return Err(Error::invalid("worker timeout"));
        }
        thread::sleep(Duration::from_millis(2));
    }
}

/// A separate, opt-in path: neither normal builds nor project data select a worker.
pub fn run(args: &[String]) -> Result<()> {
    if let [song, flag] = args {
        if flag == "--settings" {
            let p = Project::open(Path::new(song))?;
            let tracks = p
                .score
                .tracks
                .iter()
                .filter(|t| !t.workers.is_null())
                .map(|t| (t.name.clone(), t.workers.clone()))
                .collect::<serde_json::Map<_, _>>();
            writeln!(
                io::stdout().lock(),
                "{}",
                serde_json::json!({"schemas":p.score.worker_schemas,"tracks":tracks})
            )?;
            return Ok(());
        }
    }

    if cfg!(feature = "basic-release")
        && !matches!(args,[_,flag,_,stream,..,last] if flag=="--track" && stream=="--stream" && last=="--registered")
    {
        return Err(Error::invalid(
            "only isolated --registered workers are supported",
        ));
    }
    if matches!(args,[_,flag,_,stream,..] if flag=="--track" && stream=="--stream") {
        return stream::run(args);
    }
    let usage = || {
        Error::invalid("expected SONG --track NAME --exe ABSOLUTE_PATH --sha256 HEX --allow-worker")
    };
    let [song, track_flag, name, exe_flag, exe, hash_flag, hash, allow] = args else {
        return Err(usage());
    };
    if track_flag != "--track" || exe_flag != "--exe" || hash_flag != "--sha256" {
        return Err(usage());
    }
    let worker = Registration::register(Path::new(exe), hash, allow == "--allow-worker")
        .map_err(|e| Error::invalid(format!("tracks.{name}: worker[0]: {e}")))?;
    let project = Project::open(Path::new(song))?;
    let score = &project.score;
    let index = score
        .tracks
        .iter()
        .position(|t| t.name == *name)
        .ok_or_else(|| Error::invalid(format!("unknown track {name}")))?;
    let track = &score.tracks[index];
    if !score.audible(track) || score.track_frames(track) > fx_sdk::MAX_FRAMES {
        return Err(Error::invalid(format!(
            "tracks.{name}: worker requires an audible track of at most 10 seconds"
        )));
    }
    let mix = project.render_with(|i| {
        let stem = project.render_track(i)?;
        if i == index {
            worker
                .process(&stem, Duration::from_secs(5))
                .map_err(|e| Error::invalid(format!("tracks.{name}: {e}")))
        } else {
            Ok(stem)
        }
    })?;
    let output = master::process(mix, project.master.as_ref())?;
    // Keep an inert receipt. A normal score snapshot would misrepresent this audio.
    let receipt = serde_json::json!({
        "track": name, "sha256": worker.digest, "protocol": "DAWFX001",
        "point": "post_fader_pre_mix", "frames": score.track_frames(track),
    });
    save(&project, &output, "mix.wav", receipt)
}

// Write the receipt last. Nothing from a failed render is a reusable build.
fn save(
    project: &Project,
    output: &StereoBuffer,
    name: &str,
    receipt: serde_json::Value,
) -> Result<()> {
    let dir = project.new_build_dir()?;
    if let Err(err) = write_pair(&dir, output, name, receipt) {
        let _ = fs::remove_dir(&dir);
        return Err(err);
    }
    writeln!(io::stdout().lock(), "{}", dir.display())?;
    Ok(())
}

fn write_pair(
    dir: &Path,
    output: &StereoBuffer,
    name: &str,
    receipt: serde_json::Value,
) -> Result<()> {
    let wav = dir.join(name);
    let json = dir.join("worker.json");
    output.write_wav24(&wav)?;
    let result = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&json)
        .and_then(|mut file| {
            let result = file
                .write_all(receipt.to_string().as_bytes())
                .and_then(|_| file.flush());
            if result.is_err() {
                drop(file);
                let _ = fs::remove_file(&json);
            }
            result
        });
    if let Err(err) = result {
        fs::remove_file(&wav)?;
        return Err(err.into());
    }
    Ok(())
}

#[test]
fn no_partial_worker_receipt_or_audio() -> Result<()> {
    let dir = std::env::temp_dir().join(format!("worker-output-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let receipt = dir.join("worker.json");
    let wav = dir.join("mix.wav");
    let audio = StereoBuffer::new(crate::SampleRate::new(44100)?, vec![[0., 0.]; 2])?;
    let write = || write_pair(&dir, &audio, "mix.wav", serde_json::json!({}));
    fs::create_dir(&wav)?;
    assert!(write().is_err());
    assert!(!receipt.exists());
    fs::remove_dir(&wav)?;
    fs::write(&receipt, "reserved")?;
    assert!(write().is_err());
    assert!(!wav.exists());
    assert_eq!(fs::read_to_string(&receipt)?, "reserved");
    fs::remove_file(&receipt)?;
    write()?;
    assert!(wav.is_file() && receipt.is_file());
    fs::remove_dir_all(&dir)?;
    Ok(())
}
