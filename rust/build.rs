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
