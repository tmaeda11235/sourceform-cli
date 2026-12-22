//! Explicit selection of pinned originals. A single manifest switches all references.
//! Neither local filenames nor the selection file can authorize a model.
use super::download::{fetch_https, Download as Original};
use super::*;
use std::collections::{BTreeMap, BTreeSet};

mod package;
use package::Package;

pub(in super::super) const CANON: Package = Package {
    report: super::super::super::static_world::REPORT_SHA256,
    profile: super::super::super::static_world::PROFILE,
};

#[cfg(any(feature = "basic-release", feature = "voice-runtime-trial"))]
const MODELS: &[Model] = &[Model {
    id: "canon",
    purpose: "synthesis",
    revision: env!("CANON_VERSION"),
    #[cfg(feature = "basic-release")]
    compatible: &[super::super::managed::SYSTEM_VERSION],
    #[cfg(not(feature = "basic-release"))]
    compatible: &[
        super::super::managed::STATIC_VERSION,
        super::super::managed::SYSTEM_VERSION,
    ],
    provider: "local",
    terms: concat!(
        "Canon v1 base weights permit commercial use, including fine-tuning results, ",
        "and redistribution of the base and derived models. Credit is optional. ",
        "Check separate rights for voice databases, recordings and each trained model. ",
        "https://huggingface.co/Canon/nnsvs-wavehax-base/blob/",
        env!("CANON_REVISION"),
        "/THIRD_PARTY_LICENSES.md"
    ),
    commercial: true,
    files: &[],
    package: Some(CANON),
}];
#[cfg(not(any(feature = "basic-release", feature = "voice-runtime-trial")))]
const MODELS: &[Model] = &[];

fn catalog() -> &'static [Model] {
    MODELS
}

const INDEX: &str = "selected.json";
type Selection = BTreeMap<String, String>;

struct Model {
    id: &'static str,
    purpose: &'static str,
    revision: &'static str,
    compatible: &'static [&'static str],
    provider: &'static str,
    terms: &'static str,
    commercial: bool,
    files: &'static [Original],
    package: Option<Package>,
}

impl Model {
    fn key(&self) -> String {
        format!("{}:{}", self.id, self.purpose)
    }
}

type Fetch = fn(&Original, &mut File) -> Result<()>;

impl Original {
    fn path(&self, root: &Path) -> PathBuf {
        root.join(format!("{}.original", self.sha256))
    }

    fn checked(&self, root: &Path) -> Result<File> {
        self.verify(&self.path(root))
    }

    fn verify(&self, path: &Path) -> Result<File> {
        let file = lock(path, false)?;
        if file.metadata()?.len() != self.bytes {
            return Err(Error::invalid(format!("{} size mismatch", self.name)));
        }
        verify_hash(&file, self.name, self.sha256, self.bytes)?;
        Ok(file)
    }

    fn obtain(&self, root: &Path, source: Option<&Path>, fetch: Fetch) -> Result<File> {
        let dest = self.path(root);
        if dest.try_exists()? {
            return self.checked(root);
        }
        let (next, mut out) = temporary(root, self.sha256)?;
        let result = (|| {
            if let Some(source) = source {
                let _source = lock(source, true)?;
                let input = lock(&source.join(self.name), false)?;
                io::copy(&mut input.take(self.bytes + 1), &mut out)?;
            } else {
                fetch(self, &mut out)?;
            }
            out.sync_all()?;
            drop(out);
            self.verify(&next)?;
            if !dest.try_exists()? {
                fs::rename(&next, &dest)?;
            } else {
                fs::remove_file(&next)?;
            }
            self.checked(root)
        })();
        if result.is_err() {
            let _ = fs::remove_file(next);
        }
        result
    }
}

fn selected(root: &Path) -> Result<Selection> {
    let path = root.join(INDEX);
    if !path.try_exists()? {
        return Ok(Selection::new());
    }
    serde_json::from_reader(lock(&path, false)?.take(1024 * 1024))
        .map_err(|_| Error::invalid("invalid voice model selection"))
}

// Only the fixed Canon package next to the product executable can be a
// default. An empty selection file records an explicit removal.
fn bundled_canon(package: &Package) -> Result<Option<PathBuf>> {
    if !cfg!(feature = "basic-release") || package.report != CANON.report {
        return Ok(None);
    }
    let dir = std::env::current_exe()?.with_file_name(concat!("canon-", env!("CANON_VERSION")));
    Ok(dir.try_exists()?.then_some(dir))
}

const RESTORE_CANON: &str = "同梱版の Canon が見つからないか照合できません。同じ MSI で再導入し、voice model list で確認してください。";

fn default_canon(root: &Path, custom: bool, bundled: Option<PathBuf>) -> Result<Option<PathBuf>> {
    if custom || root.join(INDEX).try_exists()? {
        return Ok(None);
    }
    Ok(bundled)
}

fn list(root: &Path, catalog: &[Model]) -> Result<Value> {
    let _guard = if root.try_exists()? {
        Some(lock(root, true)?)
    } else {
        None
    };
    let selected = selected(root)?;
    let mut entries = Vec::new();
    let mut checked = BTreeSet::new();
    let mut sorted: Vec<_> = catalog.iter().collect();
    sorted.sort_by_key(|m| !m.commercial);
    for m in sorted {
        let mut missing = 0;
        let mut total = 0;
        let mut files = vec![];
        let mut counted = BTreeSet::new();
        for f in m.files {
            if counted.insert(f.sha256) {
                total += f.bytes;
                if !f.path(root).try_exists()? {
                    missing += f.bytes;
                } else if checked.insert(f.sha256) {
                    f.checked(root)?;
                }
            }
            files.push(json!({"name":f.name,"url":f.url,"bytes":f.bytes,"sha256":f.sha256}));
        }
        if let Some(package) = &m.package {
            let active = selected.get(&m.key()).is_some_and(|r| r == m.revision);
            let bundled = if let Some(path) = bundled_canon(package)? {
                default_canon(root, location("model")?.1, Some(path))?
            } else {
                None
            };
            if let Some(path) = &bundled {
                package
                    .checked(path)
                    .map_err(|e| recovery(e, RESTORE_CANON))?;
            } else if active {
                package.checked(&package.path(root))?;
            }
            entries.push(json!({"id":m.id,"purpose":m.purpose,"revision":m.revision,
                "compatible":m.compatible.join(" / "),"provider":m.provider,"terms":m.terms,"commercial":m.commercial,
                "selected":active || bundled.is_some(),"bundled":bundled.is_some(),"report_sha256":package.report,"local_only":true}));
            continue;
        }
        entries.push(json!({"id":m.id, "purpose":m.purpose,"revision":m.revision,
            "compatible":m.compatible.join(" / "),"provider":m.provider,"terms":m.terms,"commercial":m.commercial,
            "selected":missing==0 && selected.get(&m.key()).is_some_and(|r| r==m.revision),
            "bytes":total,"missing_bytes":missing,"files":files}));
    }
    Ok(json!({"directory":root,"models":entries}))
}

fn run(root: &Path, args: &[String], catalog: &[Model], fetch: Fetch) -> Result<Value> {
    let (id, purpose, install) = match args {
        [op] if op == "list" => return list(root, catalog),
        [op, id, purpose, rev] if op == "install" => (id, purpose, Some((rev, None))),
        [op, id, purpose, rev, flag, src] if op == "install" && flag == "--from" && !src.is_empty() =>
            (id, purpose, Some((rev, Some(Path::new(src))))),
        [op, id, purpose] if op == "remove" => (id, purpose, None),
        _ => return Err(Error::invalid("expected voice model list, location, install ID PURPOSE REVISION [--from DIR] or remove ID PURPOSE")),
    };
    let model = catalog
        .iter()
        .find(|m| {
            m.id == id && m.purpose == purpose && install.map_or(true, |(r, _)| r == m.revision)
        })
        .ok_or_else(|| Error::invalid("no approved voice model for this purpose and revision"))?;
    let bundled;
    let install = match (&model.package, install) {
        (Some(package), Some((rev, None))) => {
            bundled = bundled_canon(package)?.ok_or_else(|| {
                Error::invalid(if cfg!(feature = "basic-release") {
                    RESTORE_CANON
                } else {
                    "expected --from DIR with the verified converted package"
                })
            })?;
            Some((rev, Some(bundled.as_path())))
        }
        _ => install,
    };
    let _guard = Store::open(root, &[])?;
    let mut selections = selected(root)?;
    // Preserve unknown revisions if a different CLI wrote the selection.
    let mut previous = None;
    let mut keep = BTreeSet::new();
    for (key, rev) in &selections {
        let item = catalog
            .iter()
            .find(|m| &m.key() == key && m.revision == rev)
            .ok_or_else(|| Error::invalid("unknown voice model selection; use its original CLI"))?;
        if *key == model.key() {
            previous = Some(item);
        } else {
            keep.extend(item.files.iter().map(|f| f.sha256));
        }
    }
    let mut handles = vec![];
    if let Some((rev, src)) = install {
        if let (Some(package), Some(source)) = (&model.package, src) {
            handles.extend(package.install(root, source)?);
        }
        for f in model.files {
            handles.push(f.obtain(root, src, fetch)?);
            keep.insert(f.sha256);
        }
        selections.insert(model.key(), rev.clone());
    } else {
        selections.remove(&model.key());
    }
    let remove_package = previous.and_then(|m| m.package.as_ref()).filter(|p| {
        !catalog.iter().any(|m| {
            selections.get(&m.key()).is_some_and(|r| r == m.revision)
                && m.package
                    .as_ref()
                    .is_some_and(|other| other.report == p.report)
        })
    });
    if let Some(p) = remove_package {
        let path = p.path(root);
        p.checked_draws(&path, path.join("noise").try_exists()?)?;
    }
    let stale: Vec<_> = previous
        .into_iter()
        .flat_map(|m| m.files)
        .filter(|f| keep.insert(f.sha256))
        .collect();
    for f in &stale {
        f.checked(root)?;
    }
    replace(
        root,
        INDEX,
        &serde_json::to_vec(&selections).map_err(|e| Error::invalid(e.to_string()))?,
    )?;
    if let Some(p) = remove_package {
        p.remove_files(&p.path(root))?;
    }
    for f in stale {
        fs::remove_file(f.path(root))?;
    }
    Ok(json!({"directory":root,"selected":selections}))
}

pub(crate) fn command(args: &[String]) -> Result<Value> {
    if let Some((op, options)) = args.split_first() {
        if op == "location" {
            return change_location(options, "model");
        }
    }
    run(&location("model")?.0, args, catalog(), fetch_https)
}

fn approved_canon(models: &[Model], runtimes: Catalog) -> Result<&Model> {
    models
        .iter()
        .find(|m| {
            m.id == "canon"
                && m.purpose == "synthesis"
                && m.revision == env!("CANON_VERSION")
                && m.package
                    .as_ref()
                    .is_some_and(|p| p.report == CANON.report && p.profile == CANON.profile)
                && m.compatible
                    .iter()
                    .any(|v| super::pins(runtimes, v).is_ok())
        })
        .ok_or_else(|| Error::invalid("no approved voice model and matching runtime for this CLI"))
}

pub(in super::super) fn selected_canon() -> Result<(PathBuf, &'static [&'static str])> {
    let approved = approved_canon(catalog(), CATALOG)?;
    let (root, custom) = location("model")?;
    let bundled = bundled_canon(&CANON)?;
    let hint = if bundled.is_some() {
        concat!(
            "Canon が未選択です。voice model install canon synthesis ",
            env!("CANON_VERSION"),
            " で登録してください。"
        )
    } else if cfg!(feature = "basic-release") {
        RESTORE_CANON
    } else {
        concat!(
            "run voice model install canon synthesis ",
            env!("CANON_VERSION"),
            " --from DIR"
        )
    };
    if let Some(path) = default_canon(&root, custom, bundled)? {
        return Ok((path, approved.compatible));
    }
    if !root.try_exists()? {
        return Err(Error::invalid(hint));
    }
    let _guard = lock(&root, true)?;
    if !selected(&root)?
        .get(&approved.key())
        .is_some_and(|r| r == approved.revision)
    {
        return Err(Error::invalid(hint));
    }
    Ok((CANON.path(&root), approved.compatible))
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: Original = Original {
        name: "part",
        url: "https://fixture.invalid/part",
        sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        bytes: 3,
    };
    const B: Original = Original {
        name: "next",
        url: "https://fixture.invalid/next",
        sha256: "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
        bytes: 5,
    };
    const fn fixture(
        id: &'static str,
        revision: &'static str,
        files: &'static [Original],
        commercial: bool,
    ) -> Model {
        Model {
            id,
            revision,
            files,
            package: None,
            commercial,
            purpose: "synthesis",
            compatible: &["fixture-1"],
            provider: "local",
            terms: if commercial {
                "commercial"
            } else {
                "non-commercial"
            },
        }
    }
    const FIXTURES: &[Model] = &[
        fixture("second", "1", &[A], false),
        fixture("first", "1", &[A], true),
        fixture("first", "2", &[B], true),
    ];

    #[cfg(any(feature = "basic-release", feature = "voice-runtime-trial"))]
    #[test]
    fn canon_list_scopes_commercial_terms_to_base_weights() -> Result<()> {
        let root = std::env::temp_dir().join(format!("canon-terms-{}", std::process::id()));
        let entries = list(&root, catalog())?;
        let model = &entries["models"][0];
        assert_eq!(model["revision"], env!("CANON_VERSION"));
        assert_eq!(model["commercial"], true);
        assert_eq!(model["local_only"], true);
        let terms = model["terms"].as_str().unwrap();
        assert!(terms.contains("base weights permit commercial use"));
        assert!(terms.contains("separate rights for voice databases"));
        assert!(terms.contains(concat!(env!("CANON_REVISION"), "/")));
        assert!(!terms.contains("Supply"));
        Ok(())
    }

    #[test]
    fn automatic_render_needs_both_matching_catalogs() {
        let mut model = fixture("canon", env!("CANON_VERSION"), &[], false);
        model.package = Some(CANON);
        let mut models = [model];
        const RUNTIMES: Catalog = &[(
            "fixture-1",
            &[
                ("onnxruntime.dll", A.sha256),
                ("daw_probe.dll", B.sha256),
                ("daw_world.dll", A.sha256),
            ],
        )];
        assert!(approved_canon(&models, RUNTIMES).is_ok());
        assert!(approved_canon(&[], RUNTIMES).is_err());
        assert!(approved_canon(&models, &[]).is_err());
        models[0].compatible = &["different-runtime"];
        assert!(approved_canon(&models, RUNTIMES).is_err());
        models[0].compatible = &["fixture-1"];
        models[0].revision = "unknown";
        assert!(approved_canon(&models, RUNTIMES).is_err());
        models[0].revision = env!("CANON_VERSION");
        models[0].package = None;
        assert!(approved_canon(&models, RUNTIMES).is_err());
    }

    #[test]
    fn packaged_model_respects_explicit_selection_and_removal() -> Result<()> {
        let root = std::env::temp_dir().join(format!("model-msi-{}", std::process::id()));
        fs::create_dir(&root)?;
        let bundled = Some(root.join(concat!("canon-", env!("CANON_VERSION"))));
        assert_eq!(default_canon(&root, false, bundled.clone())?, bundled);
        assert!(default_canon(&root, true, bundled.clone())?.is_none());
        for state in [
            serde_json::json!({ "canon:synthesis": env!("CANON_VERSION") }).to_string(),
            "{}".to_owned(),
        ] {
            fs::write(root.join(INDEX), state)?;
            assert!(default_canon(&root, false, bundled.clone())?.is_none());
        }
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn converted_package_uses_only_the_supplied_catalog() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("model-package-{}", std::process::id()));
        let root = dir.join("store");
        let source = dir.join("source");
        for sub in ["model", "graphs"] {
            fs::create_dir_all(source.join(sub))?;
        }
        let report = source.join("graphs/report.json");
        fs::write(&report, b"abc")?;
        let mut item = fixture("example", "1", &[], false);
        item.package = Some(Package {
            report: A.sha256,
            profile: r#"{"model_sha256":{},"graph_sha256":{},"noise_sha256":{}}"#,
        });
        let catalog = [item];
        let install = [
            "install",
            "example",
            "synthesis",
            "1",
            "--from",
            source.to_str().unwrap(),
        ]
        .map(String::from);
        let no_network: Fetch = |_, _| panic!("unexpected transfer");
        assert!(run(&root, &install, &[], no_network)
            .unwrap_err()
            .to_string()
            .contains("no approved"));
        assert!(!root.exists());
        run(&root, &install, &catalog, no_network)?;
        assert_eq!(list(&root, &catalog)?["models"][0]["selected"], true);
        let managed = catalog[0].package.as_ref().unwrap().path(&root);
        assert!(!managed.join("noise").exists());
        fs::write(managed.join("graphs/report.json"), b"bad")?;
        assert!(list(&root, &catalog)
            .unwrap_err()
            .to_string()
            .contains("SHA-256 mismatch"));
        assert_eq!(fs::read(report)?, b"abc");
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[test]
    fn pinned_model_transfer() -> Result<()> {
        let root = std::env::temp_dir().join(format!("model-fetch-{}", std::process::id()));
        fs::create_dir(&root)?;
        let args = ["install", "first", "synthesis", "1"].map(String::from);
        run(&root, &args, FIXTURES, |file, out| {
            assert_eq!(file.url, "https://fixture.invalid/part");
            download::copy_response(&b"abc200"[..], file.bytes, out)
        })?;
        assert_eq!(fs::read(A.path(&root))?, b"abc");
        assert_eq!(list(&root, FIXTURES)?["models"][0]["selected"], true);
        run(&root, &args, FIXTURES, |_, _| {
            panic!("verified original must be reused")
        })?;
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn local_model_selection() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("model-choice-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let root = dir.join("originals");
        let src = dir.to_str().unwrap();
        let call = |args: &[&str]| {
            run(
                &root,
                &args.iter().map(|a| a.to_string()).collect::<Vec<_>>(),
                FIXTURES,
                |_, _| panic!("unexpected download"),
            )
        };
        let entries = call(&["list"])?;
        assert!(!root.exists());
        assert_eq!(entries["models"][0]["id"], "first");
        assert_eq!(entries["models"][0]["missing_bytes"], 3);
        assert_eq!(entries["models"][0]["selected"], false);
        assert_eq!(entries["models"][2]["commercial"], false);
        assert!(call(&["install", "first", "training", "1", "--from", src])
            .unwrap_err()
            .to_string()
            .contains("no approved voice model"));
        assert!(!root.exists());
        fs::write(dir.join("part"), b"abc")?;
        call(&["install", "first", "synthesis", "1", "--from", src])?;
        fs::remove_file(dir.join("part"))?;
        assert_eq!(call(&["list"])?["models"][2]["missing_bytes"], 0);
        call(&["install", "second", "synthesis", "1", "--from", src])?;
        fs::write(dir.join("next"), b"hello")?;
        fs::write(root.join("my-recording.wav"), b"user")?;
        let update = call(&["install", "first", "synthesis", "2", "--from", src])?;
        assert_eq!(update["selected"]["first:synthesis"], "2");
        assert!(A.path(&root).exists() && B.path(&root).exists());
        call(&["remove", "first", "synthesis"])?;
        assert!(A.path(&root).exists() && !B.path(&root).exists());
        call(&["remove", "second", "synthesis"])?;
        assert!(!A.path(&root).exists());
        assert_eq!(fs::read(root.join("my-recording.wav"))?, b"user");
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
