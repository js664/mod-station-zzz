//! DDS-only add-ons have no overrides of their own. Build a new outfit in
//! staging from an explicitly chosen local base. Never write into that base.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::os::windows::fs::MetadataExt;

pub(crate) const NEEDS_BASE: &str = "Texture pack · ";
pub(crate) const CHOOSE: &str = "Texture pack · Base required";
#[derive(Clone)]
pub(crate) struct Pack(BTreeMap<String, Vec<(PathBuf, PathBuf)>>);

fn ext(path: &Path) -> String {
    path.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}
fn visible(path: &Path) -> bool {
    !path.iter().any(|part| {
        part.to_string_lossy()
            .to_ascii_lowercase()
            .starts_with("disabled")
    })
}
fn dds(path: &Path) -> Result<()> {
    let mut f = fs::File::open(path)?;
    let mut h = [0; 128];
    ensure!(
        f.metadata()?.len() > 128
            && f.read_exact(&mut h).is_ok()
            && &h[..4] == b"DDS "
            && h[4..8] == 124u32.to_le_bytes()
            && h[76..80] == 32u32.to_le_bytes()
            && h[12..16] != [0; 4]
            && h[16..20] != [0; 4],
        "Invalid DDS texture · {}",
        path.file_name().unwrap_or_default().to_string_lossy()
    );
    Ok(())
}

// Called only after all archive path, size, link and signature checks.
pub(super) fn classify(root: &Path, token: &Transfer) -> Result<Pack> {
    let mut files = BTreeMap::<String, Vec<(PathBuf, PathBuf)>>::new();
    for e in WalkDir::new(root) {
        token.check()?;
        let e = e?;
        if !e.file_type().is_file() {
            continue;
        }
        let rel = e.path().strip_prefix(root)?;
        match ext(rel).as_str() {
            "ini" => bail!("All INIs are disabled · Choose the main outfit archive"),
            "dds" if visible(rel) => {
                dds(e.path())?;
                let key = e.file_name().to_string_lossy().to_lowercase();
                files.entry(key).or_default().push((rel.to_owned(), e.into_path()));
            }
            "txt" | "md" | "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" => {}
            _ => bail!("Incomplete mod · Choose the main archive containing the ZZMI INI"),
        }
    }
    if files.is_empty() {
        let skipped = token.warning();
        if !skipped.is_empty() {
            bail!("No usable mod files · {skipped}")
        }
        bail!("No mod files · Choose a main outfit or DDS texture archive")
    }
    // Some authors include a backup next to the active replacement.
    let backups = files.keys().filter(|name| {
        ["bckp", "_backup", "-backup"].iter().any(|tag| {
            name.contains(tag) && files.contains_key(&name.replace(tag, ""))
        })
    }).cloned().collect::<Vec<_>>();
    for key in backups {
        files.remove(&key);
    }
    ensure!(!files.is_empty(), "No active textures");
    Ok(Pack(files))
}

pub(crate) fn bases(agent_dir: &Path) -> Vec<(String, String)> {
    if !crate::collection::real(agent_dir) {
        return vec![];
    }
    let mut rows: Vec<_> = fs::read_dir(agent_dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|p| {
            crate::collection::real(p) && crate::queue::safe_component(&crate::collection::clean(p))
        })
        .map(|p| (crate::collection::key(&p), crate::collection::clean(&p)))
        .collect();
    rows.sort();
    rows
}

fn find_base(agent_dir: &Path, key: &str) -> Result<PathBuf> {
    ensure!(
        crate::collection::real(agent_dir),
        "Base outfit folder unavailable"
    );
    // A persisted selection is an opaque key, never a path from the queue.
    let mut candidates = fs::read_dir(agent_dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| crate::collection::real(p) && crate::collection::key(p) == key);
    let path = candidates
        .next()
        .context("Base outfit moved · Choose another")?;
    ensure!(
        candidates.next().is_none(),
        "Several outfits share this name"
    );
    Ok(path)
}

fn refs(ini: &Path, relative: &Path, targets: &mut BTreeSet<String>) -> Result<()> {
    ensure!(
        ini.metadata()?.len() <= 16 * 1024 * 1024,
        "Base INI is too large"
    );
    let bytes = fs::read(ini)?;
    let text = String::from_utf8_lossy(&bytes);
    let mut resource = false;
    for line in text.lines() {
        let line = line
            .trim_start_matches('\u{feff}')
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        if line.starts_with('[') {
            resource = line.to_ascii_lowercase().starts_with("[resource");
        } else if resource
            && let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("filename")
        {
            let value = value.trim().trim_matches('"');
            if !value.to_ascii_lowercase().ends_with(".dds") {
                continue;
            }
            // Match paths in memory. An INI must never direct a read or write.
            let mut path = relative.parent().unwrap_or(Path::new("")).to_owned();
            let mut valid = true;
            for c in Path::new(value).components() {
                match c {
                    std::path::Component::Normal(s) => path.push(s),
                    std::path::Component::CurDir => {}
                    std::path::Component::ParentDir if path.pop() => {}
                    _ => {
                        valid = false;
                        break;
                    }
                }
            }
            if valid {
                targets.insert(path.to_string_lossy().replace('\\', "/").to_lowercase());
            }
        }
    }
    Ok(())
}

impl Pack {
    pub(crate) fn build(
        self,
        agent_dir: &Path,
        key: Option<&str>,
        dest: &Path,
        token: &Transfer,
    ) -> Result<()> {
        let Some(key) = key else { bail!(CHOOSE) };
        let base = find_base(agent_dir, key).map_err(|e| anyhow::anyhow!("{NEEDS_BASE}{e}"))?;
        self.assemble(&base, dest, token)
    }

    pub(super) fn names(&self) -> impl Iterator<Item = &String> {
        self.0.keys()
    }

    pub(super) fn assemble(&self, base: &Path, dest: &Path, token: &Transfer) -> Result<()> {
        let mut files = Vec::new();
        let mut targets = BTreeSet::new();
        let mut names = BTreeMap::<String, Vec<PathBuf>>::new();
        let mut budget = LIMIT * 2;
        for entry in WalkDir::new(&base).follow_links(false) {
            token.check()?;
            let entry = entry?;
            let path = entry.path();
            let meta = fs::symlink_metadata(path)?;
            ensure!(
                meta.file_attributes() & 0x400 == 0,
                "Base contains a link · Choose another outfit"
            );
            if !meta.is_file() {
                continue;
            }
            let rel = path.strip_prefix(&base)?;
            if rel.iter().any(|p| p.to_string_lossy().starts_with('.'))
                || rel == Path::new("preview.jpg")
                || rel == Path::new(crate::skin_settings::HELPER)
            {
                continue;
            }
            if !admit(&rel.to_string_lossy())? || disguised(path)? {
                token.skip(&rel.to_string_lossy());
                continue;
            }
            ensure!(files.len() < 25000, "Too many base files");
            if visible(rel) && ext(rel) == "ini" {
                refs(path, rel, &mut targets)?
            }
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if ext(rel) == "dds" && self.0.contains_key(&name) {
                names.entry(name).or_default().push(rel.to_owned());
            }
            files.push(rel.to_owned());
        }
        let mut replacements = BTreeMap::new();
        for (name, sources) in &self.0 {
            let paths = names.get(name).with_context(|| format!("{NEEDS_BASE}Missing {name}"))?;
            // Ignore an unused duplicate only if the active INI points at a
            // uniquely matching directory. Never guess between two variants.
            let mut used = BTreeSet::new();
            for rel in paths {
                if !targets.contains(&rel.to_string_lossy().replace('\\', "/").to_lowercase()) {
                    continue;
                }
                let mut best = 0;
                let mut source = None;
                for (relative, file) in sources {
                    let score = rel.iter().rev().zip(relative.iter().rev())
                        .take_while(|(a,b)| a.eq_ignore_ascii_case(b)).count();
                    if score > best {
                        source = Some(file);
                        best = score;
                    } else if score == best {
                        source = None;
                    }
                }
                let file = source.with_context(|| format!("{NEEDS_BASE}Ambiguous texture · {name}"))?;
                ensure!(paths.len() == 1 || best > 1, "{NEEDS_BASE}Ambiguous texture in base");
                ensure!(used.insert(file), "{NEEDS_BASE}Ambiguous base folders");
                replacements.insert(rel.clone(), file.clone());
            }
            ensure!(!used.is_empty(), "{NEEDS_BASE}Base INI does not reference {name}");
            ensure!(sources.iter().all(|(rel, f)| used.contains(f) ||
                (paths.len() > 1 && rel.components().count() <= 2)),
                "{NEEDS_BASE}Several texture variants · {name}");
        }
        fs::create_dir(dest)?;
        for rel in files {
            token.check()?;
            let source = replacements.remove(&rel).unwrap_or_else(|| base.join(&rel));
            let out = dest.join(rel);
            fs::create_dir_all(out.parent().unwrap())?;
            let mut input = fs::File::open(source)?;
            let len = input.metadata()?.len();
            budget = budget
                .checked_sub(len)
                .context("Combined outfit too large")?;
            let mut output = fs::File::create_new(out)?;
            let mut buf = [0u8; 65536];
            let mut left = len;
            while left > 0 {
                token.check()?;
                let n = input.read(&mut buf)?;
                ensure!(n != 0 && n as u64 <= left, "Outfit changed during install");
                output.write_all(&buf[..n])?;
                left -= n as u64;
            }
        }
        ensure!(replacements.is_empty(), "Unmatched texture");
        token.check()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn texture(p: &Path, color: u8) -> Result<()> {
        let mut bytes = [0u8; 144];
        bytes[..4].copy_from_slice(b"DDS ");
        bytes[4] = 124;
        bytes[76] = 32;
        bytes[12] = 2;
        bytes[16] = 2;
        bytes[128] = color;
        fs::write(p, bytes)?;
        Ok(())
    }
    #[test]
    fn variant_uses_explicit_base_and_leaves_original_unchanged() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().join("Belle");
        let base = root.join("DISABLED_Example");
        let pack = t.path().join("pack");
        fs::create_dir_all(base.join("Art"))?;
        fs::create_dir_all(pack.join("red"))?;
        fs::write(
            base.join("Test.ini"),
            "[ResourceCoat]\nfilename = .\\Art\\Coat.DDS ; red\n",
        )?;
        fs::write(base.join("body.buf"), "mesh")?;
        fs::write(base.join("tool.py"), "helper")?;
        fs::write(base.join(".modmanager.json"), "{}")?;
        texture(&base.join("Art/coat.dds"), 1)?;
        texture(&pack.join("red/coat.dds"), 2)?;
        let token = Transfer::default();
        let dst = t.path().join("new");
        let key = crate::collection::key(&base);
        let err = classify(&pack, &token)?
            .build(&root, None, &dst, &token)
            .unwrap_err();
        assert_eq!(err.to_string(), CHOOSE);
        assert!(
            classify(&pack, &token)?
                .build(&root, Some("../Example"), &dst, &token)
                .is_err()
        );
        assert!(!dst.exists());
        classify(&pack, &token)?.build(&root, Some(&key), &dst, &token)?;
        assert_eq!(fs::read(base.join("Art/coat.dds"))?[128], 1);
        assert_eq!(fs::read(dst.join("Art/coat.dds"))?[128], 2);
        assert!(dst.join("Test.ini").is_file() && dst.join("body.buf").is_file());
        assert!(!dst.join("tool.py").exists() && !dst.join(".modmanager.json").exists());
        assert!(token.warning().contains("tool.py"));
        Ok(())
    }
    #[test]
    fn duplicate_names_follow_active_folders_and_skip_backup_textures() -> Result<()> {
        let t = tempfile::tempdir()?;
        let base = t.path().join("base");
        let add = t.path().join("add");
        let dest = t.path().join("out");
        for (root, color) in [(&base,1),(&add,2)] {
            fs::create_dir_all(root.join("Skin/Face"))?;
            texture(&root.join("Skin/Face/diffuse.dds"), color)?;
            texture(&root.join("Skin/diffuse.dds"), 3)?;
        }
        texture(&add.join("Skin/Face/diffuse_backup.dds"), 4)?;
        fs::write(base.join("Skin/Face/main.ini"), "[ResourceFace]\nfilename = diffuse.dds")?;
        let token = Transfer::default();
        classify(&add, &token)?.assemble(&base, &dest, &token)?;
        assert_eq!(fs::read(dest.join("Skin/Face/diffuse.dds"))?[128],2);
        assert_eq!(fs::read(base.join("Skin/Face/diffuse.dds"))?[128],1);
        assert_eq!(fs::read(dest.join("Skin/diffuse.dds"))?[128],3);
        Ok(())
    }
    #[test]
    fn no_partial_unreferenced_or_ambiguous_texture_install() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().join("Test");
        let base = root.join("outfit");
        let pack = t.path().join("textures");
        fs::create_dir_all(base.join("other"))?;
        fs::create_dir(&pack)?;
        let token = Transfer::default();
        let key = crate::collection::key(&base);
        let dst = t.path().join("result");
        let apply = || classify(&pack, &token)?.build(&root, Some(&key), &dst, &token);
        texture(&pack.join("top.dds"), 2)?;
        texture(&base.join("top.dds"), 1)?;
        fs::write(base.join("A.ini"), "[ResourceTop]\n; filename = top.dds")?;
        assert!(apply().is_err());
        fs::write(base.join("A.ini"), "[ResourceTop]\nfilename = top.dds")?;
        texture(&pack.join("extra.dds"), 3)?;
        assert!(apply().is_err());
        fs::remove_file(pack.join("extra.dds"))?;
        texture(&base.join("other/top.dds"), 3)?;
        assert!(apply().is_err());
        assert!(!dst.exists());
        Ok(())
    }
    #[test]
    fn disabled_or_malformed_archives_cannot_become_variants() -> Result<()> {
        let t = tempfile::tempdir()?;
        let token = Transfer::default();
        let file = t.path().join("test.dds");
        fs::write(&file, b"invalid")?;
        assert!(classify(t.path(), &token).is_err());
        texture(&file, 2)?;
        fs::write(t.path().join("DISABLED_main.ini"), b"[Resource]")?;
        assert!(classify(t.path(), &token).is_err());
        Ok(())
    }
}
