//! Restore only missing files from the exact archive, keeping enough history
//! to undo a restore even if it did not require a configuration change.
use super::*;

pub(super) fn candidate(path: &Path) -> bool {
    path.components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "buf" | "ib" | "dds"))
        && !path.to_string_lossy().contains(':')
}

fn target(root: &Path, rel: &Path) -> Result<PathBuf> {
    ensure!(candidate(rel), "Invalid asset path");
    let file = root.join(rel);
    let parent = file.parent().context("Missing asset folder")?;
    ensure!(
        parent.canonicalize()? == parent && parent.starts_with(root),
        "Asset folder has moved"
    );
    Ok(file)
}

#[derive(Default)]
pub(super) struct Recovery {
    inserted: Vec<(PathBuf, Vec<u8>)>,
    directories: Vec<PathBuf>,
    initial: Vec<(PathBuf, Vec<u8>)>,
    keep: bool,
}
impl Recovery {
    pub(super) fn stage(
        root: &Path,
        backup: &Path,
        files: Vec<(PathBuf, Vec<u8>)>,
    ) -> Result<Self> {
        let mut pending = Self::default();
        if files.is_empty() {
            return Ok(pending);
        }
        let root = root.canonicalize()?;
        ensure!(
            files.len() <= 128
                && files.iter().map(|(_, b)| b.len() as u64).sum::<u64>() <= 512 * 1024 * 1024,
            "Too many assets to restore at once"
        );
        let mut expected = HashSet::new();
        for entry in WalkDir::new(&root).into_iter().filter_entry(|e| {
            e.depth() == 0
                || !e
                    .file_name()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .starts_with("disabled")
        }) {
            let entry = entry?;
            let ini = entry.path();
            if !entry.file_type().is_file()
                || !ini
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("ini"))
            {
                continue;
            }
            ensure!(
                ini.canonicalize()? == ini,
                "Mod folder changed during recovery"
            );
            let data = fs::read(ini)?;
            for (_, name, _, _) in asset_declarations(&data) {
                if !candidate(Path::new(&name)) {
                    continue;
                }
                let path = ini.parent().unwrap().join(name);
                expected.insert(path.to_string_lossy().to_ascii_lowercase());
            }
            pending.initial.push((ini.to_path_buf(), data));
        }
        let mut staged = vec![];
        for (file, bytes) in files {
            let rel = file.strip_prefix(&root)?;
            ensure!(candidate(rel), "Invalid asset path");
            let dest = crate::original_files::location(&root, rel)?;
            ensure!(
                !bytes.is_empty() && expected.remove(&dest.to_string_lossy().to_ascii_lowercase()),
                "The outfit no longer requests this file"
            );
            ensure!(
                fs::symlink_metadata(&dest)
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
                "A local asset exists. Kept your file."
            );
            let guard = backup.join("recovered").join(rel);
            fs::create_dir_all(guard.parent().unwrap())?;
            publish_new(&guard, &bytes)?;
            staged.push((dest, bytes))
        }
        // Save the complete recovery set before a new file becomes visible.
        for (file, bytes) in staged {
            let rel = file.strip_prefix(&root)?;
            let mut parent = root.clone();
            for component in rel.parent().context("Missing asset folder")?.components() {
                parent.push(component);
                if !parent.try_exists()? {
                    fs::create_dir(&parent)?;
                    pending.directories.push(parent.clone());
                }
                ensure!(
                    crate::collection::real(&parent) && parent.canonicalize()? == parent,
                    "Asset folder changed"
                );
            }
            ensure!(target(&root, rel)? == file, "Asset folder moved");
            publish_new(&file, &bytes)?;
            pending.inserted.push((file, bytes))
        }
        Ok(pending)
    }
    pub(super) fn record(&self, root: &Path, report: &mut Report) -> Result<()> {
        for (path, _) in &self.inserted {
            report.lines.push(format!(
                "Change   Restored {} from the original GameBanana file",
                path.strip_prefix(root)?.display()
            ));
            report.fixes += 1;
            report.recovered += 1;
        }
        Ok(())
    }
    pub(super) fn commit(&mut self) {
        self.keep = true
    }
}
impl Drop for Recovery {
    fn drop(&mut self) {
        if self.keep {
            return;
        }
        // In the event of a concurrent edit or partial I/O failure, a live
        // INI may now rely on these bytes. Never delete them in that case.
        if self
            .initial
            .iter()
            .any(|(p, old)| !fs::read(p).is_ok_and(|v| v == *old))
        {
            return;
        }
        for (path, expected) in &self.inserted {
            if fs::read(path).is_ok_and(|v| v == *expected) {
                let _ = fs::remove_file(path);
            }
        }
        for path in self.directories.iter().rev() {
            let _ = fs::remove_dir(path);
        }
    }
}

pub(super) fn rollback_files(root: &Path, backup: &Path, job: &mut Backup) -> Result<usize> {
    let marker = fs::read_to_string(backup.join("applied"))?;
    let (ini_count, file_count) = marker.split_once('+').unwrap_or((&marker, "0"));
    let count = file_count.parse::<usize>()?;
    ensure!(
        job.edits.len() == ini_count.parse::<usize>()?
            && (!job.edits.is_empty() || count > 0)
            && count <= 128,
        "Incomplete backup"
    );
    if count == 0 {
        return Ok(0);
    }
    let folder = backup.join("recovered");
    let mut found = 0;
    for entry in WalkDir::new(&folder) {
        let entry = entry?;
        if !entry.file_type().is_file() {
            continue;
        }
        let rel = entry.path().strip_prefix(&folder)?;
        let dest = target(root, rel)?;
        let expected = fs::read(entry.path())?;
        ensure!(
            dest.canonicalize()? == dest && fs::read(&dest)? == expected,
            "Restored asset {} changed since repair. Kept your edits.",
            rel.display()
        );
        job.created.push((dest, expected));
        found += 1;
    }
    ensure!(found == count, "Incomplete asset backup");
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_files_without_ini_edits_can_be_undone() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path().join("mod");
        fs::create_dir(&root)?;
        let root = root.canonicalize()?;
        let base = d.path().join("history");
        let ini = root.join("outfit.ini");
        let file = root.join("body.ib");
        let text=b"[TextureOverrideSample]\nhash=abcdefab\nib=ResourceMesh\ndrawindexed=3,0,0\n[ResourceMesh]\ntype=Buffer\nformat=DXGI_FORMAT_R16_UINT\nfilename=body.ib\n[KeyHair]\nkey=H\n";
        fs::write(&ini, text)?;
        let initial = execute(&root, &base, false, |_, _| {});
        assert_eq!(initial.missing, vec![file.clone()]);
        let bytes = vec![0, 0, 1, 0, 2, 0];
        let restored = recover(&root, &base, vec![(file.clone(), bytes.clone())], |_, _| {});
        assert_eq!(restored.title, "Done", "{:?}", restored.lines);
        assert!(restored.missing.is_empty());
        assert_eq!(restored.recovered, 1);
        assert_eq!(fs::read(&file)?, bytes);
        assert_eq!(fs::read(&ini)?, text);
        fs::write(&file, b"local edit")?;
        assert_eq!(
            execute(&root, &base, true, |_, _| {}).title,
            "Operation stopped"
        );
        assert_eq!(fs::read(&file)?, b"local edit");
        fs::write(&file, &bytes)?;
        let undone = execute(&root, &base, true, |_, _| {});
        assert!(
            undone.title.starts_with("Rolled back"),
            "{:?}",
            undone.lines
        );
        assert!(!file.exists());
        assert_eq!(fs::read(ini)?, text);
        Ok(())
    }
    #[test]
    fn cannot_insert_over_existing_files_or_outside_root() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path().join("mod");
        fs::create_dir(&root)?;
        let root = root.canonicalize()?;
        let base = d.path().join("history");
        let file = root.join("a.buf");
        let missing = root.join("b.buf");
        fs::write(root.join("mod.ini"),b"[ResourceA]\nfilename=a.buf\n[ResourceB]\nfilename=b.buf\n[ResourceC]\nfilename=../a.buf\n")?;
        fs::write(&file, b"local")?;
        for path in [
            file.clone(),
            root.join("../a.buf"),
            root.join("a.exe"),
            root.join("unexpected.buf"),
        ] {
            let r = recover(
                &root,
                &base,
                vec![(missing.clone(), vec![2]), (path, vec![1])],
                |_, _| {},
            );
            assert_eq!(r.title, "Operation stopped");
            assert_eq!(fs::read(&file)?, b"local");
            assert!(!missing.exists());
            assert!(latest(&base).is_none());
        }
        Ok(())
    }
}
