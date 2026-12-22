//! Embed a cache namespace without relying on Git or the build tree at runtime.
use sha2::{Digest, Sha256};
use std::{env, fs, io, path::Path, process::Command};

fn field(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

fn sources(hash: &mut Sha256, path: &Path) -> io::Result<()> {
    if path.is_dir() {
        let mut entries = fs::read_dir(path)?
            .map(|e| e.map(|entry| entry.path()))
            .collect::<io::Result<Vec<_>>>()?;
        entries.sort();
        for entry in entries {
            if !entry.is_symlink() {
                sources(hash, &entry)?;
            }
        }
    } else {
        field(hash, path.to_string_lossy().as_bytes());
        field(hash, &fs::read(path)?);
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let revision = include_str!("src/voice/canon_revision.txt").trim();
    assert!(revision.len() == 40 && revision.bytes().all(|b| b.is_ascii_hexdigit()));
    println!("cargo:rustc-env=CANON_REVISION={revision}");
    println!("cargo:rustc-env=CANON_VERSION={}", &revision[..7]);

    let profile: serde_json::Value =
        serde_json::from_slice(include_bytes!("src/voice/canon_profile.json")).unwrap();
    let runtime: serde_json::Value =
        serde_json::from_slice(include_bytes!("src/voice/windows_runtime.json")).unwrap();
    for (name, pin) in [
        ("CANON_REPORT_SHA256", &profile["report_sha256"]),
        ("ETK_QUESTIONS_SHA256", &profile["model_sha256"]["qst.hed"]),
        (
            "PINNED_ONNXRUNTIME_SHA256",
            &runtime["sha256"]["onnxruntime"],
        ),
        ("PINNED_DAW_PROBE_SHA256", &runtime["sha256"]["daw_probe"]),
        ("PINNED_DAW_WORLD_SHA256", &runtime["sha256"]["daw_world"]),
    ] {
        let value = pin.as_str().expect("missing voice checksum");
        assert!(value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()));
        println!("cargo:rustc-env={name}={value}");
    }

    let mut hash = Sha256::new();
    for path in ["Cargo.toml", "Cargo.lock", "build.rs", "src"] {
        println!("cargo:rerun-if-changed={path}");
        sources(&mut hash, Path::new(path))?;
    }
    for key in [
        "TARGET",
        "PROFILE",
        "OPT_LEVEL",
        "DEBUG",
        "CARGO_ENCODED_RUSTFLAGS",
        "CARGO_CFG_TARGET_FEATURE",
    ] {
        field(&mut hash, env::var(key).unwrap_or_default().as_bytes());
    }
    let rustc = Command::new(env::var_os("RUSTC").unwrap())
        .arg("-vV")
        .output()?;
    assert!(rustc.status.success(), "could not identify rustc");
    field(&mut hash, &rustc.stdout);
    println!("cargo:rustc-env=DAW_BUILD_ID={:x}", hash.finalize());
    Ok(())
}
