//! Read-only drill-down. Run scan on the background executor.
use anyhow::{Context, Result, ensure};
use std::{
    cmp::Reverse,
    fs,
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug)]
pub(super) struct Part {
    pub name: String,
    pub path: PathBuf,
    pub bytes: u64,
    pub dir: bool,
    pub files: usize,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Folder {
    pub entries: Vec<Part>,
    pub total: u64,
    pub skipped: usize,
}

const REPARSE_POINT: u32 = 0x400;

fn check_dir(path: &Path) -> Result<()> {
    let m = path
        .symlink_metadata()
        .context("Folder is no longer available")?;
    ensure!(
        m.is_dir() && m.file_attributes() & REPARSE_POINT == 0,
        "Cannot open a linked folder or a file"
    );
    Ok(())
}

// Recheck on every drill-in. A folder may have been replaced by a junction since
// the library was measured, or renamed by a mod toggle.
fn validate(root: &Path, current: &Path) -> Result<()> {
    ensure!(
        root.is_absolute()
            && current.starts_with(root)
            && !current.components().any(|c| c == Component::ParentDir),
        "Choose a folder inside this mod"
    );
    let mut path = PathBuf::new();
    for component in current.components() {
        path.push(component);
        if matches!(component, Component::Normal(_)) {
            check_dir(&path)?;
        }
    }
    ensure!(
        current.canonicalize()?.starts_with(root.canonicalize()?),
        "Folder moved outside this mod"
    );
    Ok(())
}

// Windows directory entries already include size and attributes. Don't open
// individual files, decode assets, or traverse symlinks, junctions or mounts.
fn entry_info(entry: std::io::Result<fs::DirEntry>) -> Option<(PathBuf, fs::Metadata)> {
    let entry = entry.ok()?;
    let info = entry.metadata().ok()?;
    (info.file_attributes() & REPARSE_POINT == 0 && (info.is_file() || info.is_dir()))
        .then(|| (entry.path(), info))
}

fn measure(part: &mut Part, skipped: &mut usize) {
    let mut pending = vec![part.path.clone()];
    while let Some(dir) = pending.pop() {
        let Some(children) = check_dir(&dir).ok().and_then(|_| dir.read_dir().ok()) else {
            *skipped += 1;
            continue;
        };
        for child in children {
            let Some((path, info)) = entry_info(child) else {
                *skipped += 1;
                continue;
            };
            if info.is_dir() {
                pending.push(path);
            } else {
                part.files += 1;
                part.bytes = part.bytes.saturating_add(info.len());
            }
        }
    }
}

/// Return immediate children with recursive logical sizes, matching the library
/// totals. Unreadable children are counted so partial results can be labelled.
pub(super) fn scan(root: &Path, current: &Path) -> Result<Folder> {
    validate(root, current)?;
    let mut folder = Folder::default();
    for entry in current.read_dir().context("Cannot read this folder")? {
        let Some((path, info)) = entry_info(entry) else {
            folder.skipped += 1;
            continue;
        };
        let mut part = Part {
            name: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            path,
            bytes: if info.is_file() { info.len() } else { 0 },
            dir: info.is_dir(),
            files: usize::from(info.is_file()),
        };
        if part.dir {
            measure(&mut part, &mut folder.skipped);
        }
        folder.total = folder.total.saturating_add(part.bytes);
        folder.entries.push(part);
    }
    folder
        .entries
        .sort_by_cached_key(|p| (Reverse(p.bytes), p.name.to_lowercase()));
    Ok(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drill_down_matches_parent_and_keeps_empty_folders() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let textures = root.join("Textures");
        fs::create_dir_all(textures.join("Hair"))?;
        fs::create_dir(root.join("Empty"))?;
        fs::write(textures.join("Hair/color.dds"), [1; 19])?;
        fs::write(textures.join("normal.dds"), [2; 11])?;
        fs::write(root.join("body.ini"), [3; 7])?;
        fs::write(root.join("Avatar.buf"), [4; 7])?;
        let all = scan(root, root)?;
        assert_eq!((all.total, all.skipped), (44, 0));
        assert_eq!(
            all.entries
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["Textures", "Avatar.buf", "body.ini", "Empty"]
        );
        let first = &all.entries[0];
        assert!(first.dir);
        assert_eq!((first.bytes, first.files), (30, 2));
        let inner = scan(root, &first.path)?;
        assert_eq!((inner.entries.len(), inner.total), (2, first.bytes));
        assert_eq!(inner.entries[0].name, "Hair");
        assert!(!inner.entries[1].dir);
        assert_eq!(inner.entries[1].files, 1);
        assert!(scan(root, &root.join("Empty"))?.entries.is_empty());
        Ok(())
    }

    #[test]
    fn reject_other_mod_parent_traversal_and_stale_paths() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("Mod");
        let other = tmp.path().join("Mod 2");
        fs::create_dir(&root)?;
        fs::create_dir(&other)?;
        fs::write(root.join("body.ini"), [])?;
        for path in [
            other,
            root.join("../Mod 2"),
            root.join("gone"),
            root.join("body.ini"),
        ] {
            assert!(scan(&root, &path).is_err());
        }
        Ok(())
    }

    #[test]
    fn linked_subtree_is_not_counted_or_navigable() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("Mod");
        let outside = tmp.path().join("Archive");
        fs::create_dir(&root)?;
        fs::create_dir_all(outside.join("backup"))?;
        fs::write(outside.join("backup/cover.png"), [2; 32])?;
        let link = root.join("link");
        if let Err(e) = std::os::windows::fs::symlink_dir(outside, &link) {
            // Some Windows installations require developer mode to create a link.
            if e.raw_os_error() == Some(1314) {
                return Ok(());
            }
            return Err(e.into());
        }
        let folder = scan(&root, &root)?;
        assert_eq!((folder.skipped, folder.total), (1, 0));
        assert!(scan(&root, &link.join("backup")).is_err());
        Ok(())
    }
}
