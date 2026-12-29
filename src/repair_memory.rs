//! Approved repairs stay beside the existing local rollback snapshots. A match
//! requires the complete active package, including every buffer and shortcut.
//! Never apply an INI template just because a resource ID or title matches.
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const MANIFEST: &str = "repair-memory.json";
type Fingerprint = [u8; 32];
type Files = BTreeMap<PathBuf, Fingerprint>;
type Assets = Vec<(PathBuf, Vec<u8>)>;

#[derive(Serialize, Deserialize)]
struct Record {
    app: String,
    database: u32,
    before: Fingerprint,
    after: Fingerprint,
    normalized: bool,
    fixes: usize,
    draw_fixes: usize,
    verified: usize,
}

fn hash(bytes: &[u8]) -> Fingerprint {
    Sha256::digest(bytes).into()
}

fn package(root: &Path) -> Result<Files> {
    let mut files = Files::new();
    let mut buf = vec![0u8; 128 * 1024];
    use std::io::Read;
    for entry in WalkDir::new(root).into_iter().filter_entry(|e| {
        e.depth() == 0
            || !e
                .file_name()
                .to_string_lossy()
                .to_ascii_lowercase()
                .starts_with("disabled")
    }) {
        let entry = entry?;
        if entry.file_type().is_dir() {
            continue;
        }
        let p = entry.path();
        ensure!(
            entry.file_type().is_file() && p.canonicalize()? == p,
            "External file"
        );
        let rel = p.strip_prefix(root)?;
        if entry
            .file_name()
            .eq_ignore_ascii_case(crate::skin_settings::HELPER)
            || rel == Path::new("preview.jpg")
        {
            continue;
        }
        let mut digest = Sha256::new();
        if rel == Path::new(".modmanager.json") {
            // Installer timestamps and personal favorites vary on reinstall.
            ensure!(entry.metadata()?.len() <= 1024 * 1024, "Oversized receipt");
            let meta: serde_json::Value = serde_json::from_slice(&fs::read(p)?)?;
            let source = &meta["source"];
            digest.update(serde_json::to_vec(&[
                &source["site"],
                &source["modId"],
                &source["fileId"],
                &source["modName"],
            ])?);
        } else {
            let mut file = fs::File::open(p)?;
            loop {
                let read = file.read(&mut buf)?;
                if read == 0 {
                    break;
                }
                digest.update(&buf[..read]);
            }
        }
        files.insert(rel.to_path_buf(), digest.finalize().into());
    }
    Ok(files)
}

fn signature(files: &Files) -> Result<Fingerprint> {
    Ok(hash(&serde_json::to_vec(files)?))
}

// A manifest contains digests, no game data or absolute paths. Write only
// after an actual repair commit. A later unchanged rescan can supply the vote.
pub(super) fn record(dir: &Path, audit: &Audit, job: Option<&Backup>) -> Result<()> {
    let report = &audit.report;
    if report.issues != 0
        || !report.missing.is_empty()
        || audit.root.starts_with(dir)
        || dir.starts_with(&audit.root)
    {
        return Ok(());
    }
    let Some(job) = job else {
        if let Some(after) = audit.previous_output {
            let current = package(&audit.root)?;
            if signature(&current)? == after {
                publish_new(&dir.join("same-result.json"), &serde_json::to_vec(&after)?)?;
            }
        }
        return Ok(());
    };
    let mut contents = package(&audit.root)?;
    let after = signature(&contents)?;
    for change in &job.edits {
        let rel = change.path.strip_prefix(&audit.root)?;
        ensure!(
            contents.insert(rel.to_owned(), hash(&change.before)) == Some(hash(&change.after)),
            "Edited after repair"
        );
    }
    for (p, bytes) in &job.created {
        ensure!(
            contents.remove(p.strip_prefix(&audit.root)?) == Some(hash(bytes)),
            "Generated file changed"
        );
    }
    if report.recovered > 0 {
        let recovered = package(&dir.join("recovered").canonicalize()?)?;
        ensure!(
            recovered.len() == report.recovered,
            "Incomplete recovery history"
        );
        for (rel, digest) in recovered {
            ensure!(contents.remove(&rel) == Some(digest), "Asset changed");
        }
    }
    let item = Record {
        app: env!("CARGO_PKG_VERSION").into(),
        database: recipe_revision(),
        before: signature(&contents)?,
        after,
        normalized: audit.normalize,
        fixes: report.fixes,
        draw_fixes: report.draw_fixes,
        verified: report.verified_draws,
    };
    publish_new(&dir.join(MANIFEST), &serde_json::to_vec(&item)?)
}

fn read_json<T: serde::de::DeserializeOwned>(path: PathBuf) -> Option<T> {
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 8192 {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn vote(dir: &Path) -> Option<bool> {
    let data: serde_json::Value = read_json(dir.join("visual-check.json"))?;
    (data["schema"] == 1
        && data["app"] == env!("CARGO_PKG_VERSION")
        && data["database"] == recipe_revision())
    .then(|| data["looks_correct"].as_bool())
    .flatten()
}

#[derive(Default)]
pub(super) struct Replay {
    record: Option<Record>,
    edits: Vec<Change>,
}

fn snapshots(dir: &Path, kind: &str) -> Result<Assets> {
    let folder = dir.join(kind);
    if !folder.try_exists()? {
        return Ok(Vec::new());
    }
    ensure!(folder.canonicalize()? == folder, "Moved snapshot");
    let mut result = Vec::new();
    let mut bytes = 0u64;
    for entry in WalkDir::new(&folder) {
        let entry = entry?;
        if entry.file_type().is_dir() {
            continue;
        }
        ensure!(
            entry.file_type().is_file() && entry.path().canonicalize()? == entry.path(),
            "Invalid snapshot"
        );
        bytes = bytes.saturating_add(entry.metadata()?.len());
        ensure!(
            bytes <= 512 * 1024 * 1024 && result.len() < 128,
            "Oversized snapshot"
        );
        result.push((
            entry.path().strip_prefix(&folder)?.to_owned(),
            fs::read(entry.path())?,
        ));
    }
    Ok(result)
}

// Authenticate snapshot contents against the original full-package result
// before exposing any recovered file, even temporarily.
fn load(root: &Path, dir: &Path, mut current: Files, item: Record) -> Result<(Replay, Assets)> {
    let root = root.canonicalize()?;
    let dir = dir.canonicalize()?;
    let mut edits = Vec::new();
    let mut assets = Vec::new();
    let generated = dir.join("created").try_exists()?;
    for (rel, bytes) in snapshots(&dir, "recovered")? {
        ensure!(
            recovery::candidate(&rel) && current.insert(rel.clone(), hash(&bytes)).is_none(),
            "Asset already exists"
        );
        assets.push((root.join(rel), bytes));
    }
    for (rel, bytes) in snapshots(&dir, "created")? {
        ensure!(
            current.insert(rel, hash(&bytes)).is_none(),
            "Generated file already exists"
        );
    }
    let mut before = snapshots(&dir, "before")?
        .into_iter()
        .collect::<HashMap<_, _>>();
    let after = snapshots(&dir, "after")?;
    let marker = if assets.is_empty() {
        after.len().to_string()
    } else {
        format!("{}+{}", after.len(), assets.len())
    };
    ensure!(
        fs::read_to_string(dir.join("applied"))? == marker && before.len() == after.len(),
        "Incomplete history"
    );
    for (rel, bytes) in after {
        ensure!(
            rel.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("ini")),
            "Unexpected edit"
        );
        let old = before.remove(&rel).context("Missing INI backup")?;
        ensure!(
            current.insert(rel.clone(), hash(&bytes)) == Some(hash(&old)),
            "INI changed"
        );
        edits.push(Change {
            path: root.join(rel),
            before: old,
            after: bytes,
        });
    }
    // Mutually exclusive variants need the package pass. Generated filenames
    // can vary when rebuilding an original export, so let Repair regenerate it.
    ensure!(
        !generated,
        "Rebuild generated meshes from their original inputs"
    );
    if edits.iter().any(|e| choices::paused(&e.after)) {
        edits.clear();
    }
    ensure!(signature(&current)? == item.after, "Damaged snapshot");
    ensure!(
        !edits.is_empty() || !assets.is_empty() || item.normalized,
        "Empty approval"
    );
    Ok((
        Replay {
            record: Some(item),
            edits,
        },
        assets,
    ))
}

// A previously repaired outfit can lose one or several files *after* its
// INIs were changed. Rehydrate only the exact missing assets when doing so
// reconstructs the complete approved result. Never overwrite a local edit.
fn missing_assets(root: &Path, dir: &Path, current: &Files, item: &Record) -> Result<Assets> {
    let root = root.canonicalize()?;
    let dir = dir.canonicalize()?;
    let mut projected = current.clone();
    let mut assets = vec![];
    for kind in ["created", "recovered"] {
        for (rel, bytes) in snapshots(&dir, kind)? {
            if projected.contains_key(&rel) || !recovery::candidate(&rel) {
                continue;
            }
            projected.insert(rel.clone(), hash(&bytes));
            assets.push((root.join(rel), bytes));
        }
    }
    if assets.is_empty() || signature(&projected)? != item.after {
        return Ok(vec![]);
    }
    let mut requested = HashSet::new();
    for rel in current.keys().filter(|rel| {
        rel.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("ini"))
    }) {
        let ini = root.join(rel);
        for (_, name, _, _) in asset_declarations(&fs::read(&ini)?) {
            if recovery::candidate(Path::new(&name)) {
                requested.insert(
                    ini.parent()
                        .unwrap()
                        .join(name)
                        .to_string_lossy()
                        .to_ascii_lowercase(),
                );
            }
        }
    }
    ensure!(
        assets
            .iter()
            .all(|(p, _)| requested.contains(&p.to_string_lossy().to_ascii_lowercase())),
        "Undo history contains unused files"
    );
    Ok(assets)
}

pub(super) fn lookup(root: &Path, base: &Path, audit: &mut Audit) -> Result<Assets> {
    let mut past = fs::read_dir(base)?
        .flatten()
        .filter(|e| {
            e.file_type().is_ok_and(|t| t.is_dir())
                && e.file_name()
                    .to_string_lossy()
                    .bytes()
                    .all(|b| b.is_ascii_digit())
        })
        .map(|e| e.path())
        .collect::<Vec<_>>();
    past.sort_unstable();
    let mut votes = HashMap::new();
    let mut current = None;
    for dir in past.into_iter().rev() {
        if let Some(after) = read_json::<Fingerprint>(dir.join("same-result.json")) {
            if let Some(ok) = vote(&dir) {
                votes.entry(after).or_insert(ok);
            }
            continue;
        }
        let Some(item) = read_json::<Record>(dir.join(MANIFEST)) else {
            continue;
        };
        if item.app != env!("CARGO_PKG_VERSION") || item.database != recipe_revision() {
            continue;
        }
        if current.is_none() {
            let contents = package(&root.canonicalize()?)?;
            current = Some((signature(&contents)?, contents));
        }
        let (id, files) = current.as_ref().unwrap();
        let approved = votes.get(&item.after).copied().or_else(|| vote(&dir));
        if *id == item.after && dir.join("applied").is_file() {
            audit.previous_output = Some(*id);
            if let Some(ok) = approved {
                audit.report.lines.push(if ok {
                    "Memory   You marked these exact files working in ZZZ.".into()
                } else {
                    "Memory   Previously marked broken. This result is excluded from reuse.".into()
                });
            }
            return Ok(vec![]);
        }
        if *id != item.before {
            if !dir.join("applied").is_file() || approved == Some(false) {
                votes.insert(item.after, false);
            } else if approved == Some(true) {
                let recovered = missing_assets(root, &dir, files, &item)?;
                if !recovered.is_empty() {
                    audit.memory.record = Some(item);
                    return Ok(recovered);
                }
            }
            continue;
        }
        // Rolling back a replay also vetoes older approvals for that input.
        if !dir.join("applied").is_file() || approved == Some(false) {
            break;
        }
        if approved == Some(true) {
            let (replay, files) = load(root, &dir, files.clone(), item)?;
            audit.normalize = replay.record.as_ref().is_some_and(|r| r.normalized);
            audit.memory = replay;
            return Ok(files);
        }
    }
    Ok(Vec::new())
}

pub(super) fn prepare(
    _dir: &Path,
    configs: &mut [(PathBuf, Vec<u8>)],
    audit: &mut Audit,
) -> Replay {
    let replay = std::mem::take(&mut audit.memory);
    if replay.edits.iter().all(|edit| {
        configs
            .iter()
            .any(|(path, data)| *path == edit.path && *data == edit.before)
    }) {
        for edit in &replay.edits {
            let target = configs
                .iter_mut()
                .find(|(path, _)| *path == edit.path)
                .unwrap();
            target.1.clone_from(&edit.after);
        }
    }
    replay
}

impl Replay {
    pub(super) fn reused_assets(&self) -> bool {
        self.record.is_some()
    }

    pub(super) fn merge(
        self,
        configs: &[(PathBuf, Vec<u8>)],
        job: &mut Backup,
        audit: &mut Audit,
    ) -> Result<()> {
        let Some(item) = self.record else {
            return Ok(());
        };
        let r = &mut audit.report;
        ensure!(
            r.issues == 0 && r.missing.is_empty() && r.verified_draws >= item.verified,
            "Saved repair could not be revalidated. No changes were saved."
        );
        let mut files = package(&audit.root)?;
        for (path, data) in configs.iter().chain(job.created.iter()) {
            files.insert(path.strip_prefix(&audit.root)?.to_owned(), hash(data));
        }
        ensure!(
            signature(&files)? == item.after,
            "The package changed. No changes were saved."
        );
        if !self.edits.is_empty() {
            ensure!(
                job.edits.is_empty() && job.created.is_empty(),
                "Repair rules changed"
            );
            job.edits = self.edits;
            r.fixes = item.fixes;
            r.draw_fixes = item.draw_fixes;
        }
        r.lines
            .push("Memory   Reused your confirmed fix and verified the files again.".into());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const INI: &[u8] =
        b"[TextureOverrideFace]\nhash=6cfb2498\nmatch_first_index=7182\n[KeyHair]\nkey=H\n";
    fn mark(report: &Report, ok: bool) -> Result<()> {
        fs::write(
            report.path.with_file_name("visual-check.json"),
            serde_json::to_vec(&serde_json::json!({
                "schema":1,"app":env!("CARGO_PKG_VERSION"),"database":recipe_revision(),"looks_correct":ok
            }))?,
        )?;
        Ok(())
    }
    fn reused(report: &Report) -> bool {
        report
            .lines
            .iter()
            .any(|l| l.starts_with("Memory   Reused"))
    }
    #[test]
    fn exact_reinstall_gets_prior_fix_and_its_own_rollback() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("Outfit");
        fs::create_dir(&root)?;
        let ini = root.join("example.ini");
        fs::write(&ini, INI)?;
        let base = temp.path().join("history");
        let run = |undo| execute(&root, &base, undo, |_, _| {});
        let first = run(false);
        assert!(first.fixes > 0, "{:?}", first.lines);
        assert!(!reused(&first));
        let fixed = fs::read(&ini)?;
        mark(&first, true)?;
        fs::write(&ini, INI)?;
        let replay = run(false);
        assert!(reused(&replay), "{:?}", replay.lines);
        assert_eq!(fs::read(&ini)?, fixed);
        assert_eq!(replay.fixes, first.fixes);
        assert_eq!(run(false).fixes, 0);
        assert!(run(true).title.starts_with("Rolled back"));
        assert_eq!(fs::read(&ini)?, INI);
        assert!(
            !reused(&run(false)),
            "A rollback must override older approval"
        );
        Ok(())
    }
    #[test]
    fn a_later_negative_rescan_overrides_positive_feedback() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("Outfit");
        fs::create_dir(&root)?;
        let ini = root.join("example.ini");
        fs::write(&ini, INI)?;
        let run = || execute(&root, &temp.path().join("history"), false, |_, _| {});
        let first = run();
        mark(&first, true)?;
        let rescan = run();
        assert_eq!(rescan.fixes, 0);
        mark(&rescan, false)?;
        fs::write(&ini, INI)?;
        assert!(!reused(&run()));
        Ok(())
    }
    #[test]
    fn tampered_snapshot_or_custom_files_never_replace_local_choices() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("Outfit");
        fs::create_dir(&root)?;
        let ini = root.join("example.ini");
        fs::write(&ini, INI)?;
        let buf = root.join("body.buf");
        fs::write(&buf, [1; 40])?;
        let run = || execute(&root, &temp.path().join("history"), false, |_, _| {});
        let first = run();
        mark(&first, true)?;
        fs::write(
            &ini,
            String::from_utf8_lossy(INI).replace("key=H", "key=F5"),
        )?;
        assert!(!reused(&run()));
        assert!(fs::read_to_string(&ini)?.contains("key=F5"));
        fs::write(&ini, INI)?;
        fs::write(&buf, [2; 40])?;
        assert!(!reused(&run()));
        fs::write(&buf, [1; 40])?;
        fs::write(&ini, INI)?;
        fs::write(
            first.path.parent().unwrap().join("after/example.ini"),
            "[KeyHair]\nkey=F4",
        )?;
        assert!(!reused(&run()));
        assert!(fs::read_to_string(&ini)?.contains("key=H"));
        Ok(())
    }
    #[test]
    fn a_lost_generated_buffer_returns_only_on_an_exact_approved_match() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("Outfit");
        fs::create_dir(&root)?;
        let ini = root.join("face.ini");
        fs::write(&ini,b"[TextureOverrideFaceTexcoord]\nhash=04cc2dfd\nvb1=ResourceFaceTexcoord\n[ResourceFaceTexcoord]\nstride=36\nfilename=t.buf\n[ResourceFacePosition]\nstride=40\nfilename=p.buf\n[ResourceFaceBlend]\nstride=32\nfilename=b.buf\n")?;
        fs::write(root.join("t.buf"), [7; 36])?;
        fs::write(root.join("p.buf"), [0; 40])?;
        fs::write(root.join("b.buf"), [0; 32])?;
        let run = |undo| execute(&root, &temp.path().join("history"), undo, |_, _| {});
        let first = run(false);
        assert_eq!(first.issues, 0, "{:?}", first.lines);
        mark(&first, true)?;
        let fixed = fs::read(&ini)?;
        let generated = root.join(sections(&fixed)[1].value("filename"));
        let bytes = fs::read(&generated)?;
        assert_eq!(bytes.len(), 48);
        fs::remove_file(&generated)?;
        let restored = run(false);
        assert!(reused(&restored), "{:?}", restored.lines);
        assert_eq!(fs::read(&generated)?, bytes);
        assert_eq!(fs::read(&ini)?, fixed);
        assert!(run(true).title.starts_with("Rolled back"));
        assert!(!generated.exists());
        Ok(())
    }
    #[test]
    fn approved_asset_recovery_is_local_exact_and_reversible() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("Outfit");
        fs::create_dir(&root)?;
        let root = root.canonicalize()?;
        let base = temp.path().join("history");
        let file = root.join("body.ib");
        let ini = root.join("outfit.ini");
        fs::write(&ini, b"[TextureOverrideSample]\nhash=abcdefab\nib=ResourceMesh\ndrawindexed=3,0,0\n[ResourceMesh]\ntype=Buffer\nformat=DXGI_FORMAT_R16_UINT\nfilename=body.ib\n")?;
        let run = |undo| execute(&root, &base, undo, |_, _| {});
        let original = vec![0, 0, 1, 0, 2, 0];
        let first = recover(
            &root,
            &base,
            vec![(file.clone(), original.clone())],
            |_, _| {},
        );
        assert_eq!(first.recovered, 1, "{:?}", first.lines);
        fs::remove_file(&file)?;
        let no_consent = run(false);
        assert!(!file.exists());
        assert_eq!(no_consent.recovered, 0);
        mark(&first, true)?;
        let auto = run(false);
        assert!(reused(&auto), "{:?}", auto.lines);
        assert_eq!(auto.recovered, 1);
        assert_eq!(fs::read(&file)?, original);
        assert!(run(true).title.starts_with("Rolled back"));
        assert!(!file.exists());
        assert_eq!(run(false).recovered, 0);
        Ok(())
    }
}
