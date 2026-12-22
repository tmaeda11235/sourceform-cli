//! A package keeps its verified relative layout for the existing static renderer.
//! Only the compiled catalog determines names and digests, never the input directory.
use super::*;

pub(in super::super::super) struct Package {
    pub(super) report: &'static str,
    pub(super) profile: &'static str,
}

const DIRS: &[&str] = &["graphs", "model"];
const REFERENCE_DIRS: &[&str] = &["noise", "noise/400", "noise/800"];

impl Package {
    pub(super) fn path(&self, root: &Path) -> PathBuf {
        root.join(format!("{}.package", self.report))
    }

    fn entries(&self, reference: bool) -> Result<BTreeMap<String, String>> {
        let profile: Value = serde_json::from_str(self.profile)
            .map_err(|_| Error::invalid("invalid compiled voice profile"))?;
        let mut entries = BTreeMap::from([("graphs/report.json".into(), self.report.into())]);
        for (key, folder, suffix) in [
            ("model_sha256", "model", ""),
            ("graph_sha256", "graphs", ".onnx"),
            ("noise_sha256", "noise", ""),
        ] {
            if folder == "noise" && !reference {
                continue;
            }
            for (name, digest) in profile[key]
                .as_object()
                .ok_or_else(|| Error::invalid("invalid compiled voice profile"))?
            {
                if !reference && folder == "model" && crate::voice::onnx::reference_only(name) {
                    continue;
                }
                entries.insert(
                    format!("{folder}/{name}{suffix}"),
                    digest
                        .as_str()
                        .ok_or_else(|| Error::invalid("invalid compiled voice hash"))?
                        .into(),
                );
            }
        }
        Ok(entries)
    }

    pub(in super::super::super) fn checked(&self, dir: &Path) -> Result<Vec<File>> {
        self.checked_draws(dir, false)
    }

    pub(in super::super::super) fn checked_draws(
        &self,
        dir: &Path,
        reference: bool,
    ) -> Result<Vec<File>> {
        let mut handles = vec![lock(dir, true)?];
        for sub in DIRS {
            handles.push(lock(&dir.join(sub), true)?);
        }
        if reference {
            for sub in REFERENCE_DIRS {
                handles.push(lock(&dir.join(sub), true)?);
            }
        }
        for (name, digest) in self.entries(reference)? {
            verify(dir, &[(&name, &digest)], &mut handles)?;
        }
        Ok(handles)
    }

    pub(super) fn install(&self, root: &Path, source: &Path) -> Result<Vec<File>> {
        let dest = self.path(root);
        if dest.try_exists()? {
            return self.checked(&dest);
        }
        let _inputs = self.checked(source)?;
        let next = root.join(format!("{}.{}.next", self.report, std::process::id()));
        fs::create_dir(&next)?;
        let result = (|| {
            for dir in DIRS {
                fs::create_dir(next.join(dir))?;
            }
            for name in self.entries(false)?.keys() {
                let mut input = lock(&source.join(name), false)?;
                let mut out = OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(next.join(name))?;
                io::copy(&mut input, &mut out)?;
                out.sync_all()?;
            }
            self.checked(&next)?;
            fs::rename(&next, &dest)?;
            self.checked(&dest)
        })();
        if result.is_err() {
            let _ = self.remove_files(&next);
        }
        result
    }

    pub(super) fn remove_files(&self, dir: &Path) -> Result<()> {
        // Hold each parent while removing only catalog entries. Never follow
        // a replacement junction, including during cleanup of a partial copy.
        let root = open_locked(dir, true, 3)?;
        // Older installations may also contain the six pinned reference files.
        let legacy = dir.join("noise").try_exists()?;
        if legacy {
            self.checked_draws(dir, true)?;
        }
        let mut parents = Vec::new();
        for sub in DIRS.iter().chain(if legacy { REFERENCE_DIRS } else { &[] }) {
            let path = dir.join(sub);
            if path.try_exists()? {
                parents.push((path.clone(), open_locked(&path, true, 3)?));
            }
        }
        for name in self.entries(legacy)?.keys() {
            let file = dir.join(name);
            if file.try_exists()? {
                fs::remove_file(file)?;
            }
        }
        while let Some((sub, guard)) = parents.pop() {
            drop(guard);
            fs::remove_dir(sub)?;
        }
        drop(root);
        fs::remove_dir(dir)?;
        Ok(())
    }
}

#[cfg(all(test, not(feature = "basic-release")))]
mod tests {
    #[test]
    fn managed_layout_keeps_only_synthesis_inputs() {
        let current = super::super::CANON.entries(false).unwrap();
        let reference = super::super::CANON.entries(true).unwrap();
        assert_eq!(current.len(), 23);
        assert_eq!(reference.len(), 37);
        assert!(current.contains_key("model/out_duration_scaler_var.npy"));
        assert!(current
            .iter()
            .all(|(name, digest)| reference.get(name) == Some(digest)
                && !name.starts_with("noise/")
                && !name.ends_with(".yaml")));
    }
}
