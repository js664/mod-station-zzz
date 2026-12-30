use super::*;
use anyhow::{Context as _, Result, ensure};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Source {
    pub key: String,
    pub file: u64,
    pub name: String,
    pub date: u64,
    pub listing: Listing,
    pub agent: String,
}
pub(super) fn metadata(p: &Path) -> Value {
    fs::read(p.join(".modmanager.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
pub(super) fn source(p: &Path) -> Option<Source> {
    let v = metadata(p);
    let s = &v["source"];
    let id = s["modId"].as_u64().filter(|n| *n > 0)?;
    let file = s["fileId"].as_u64().filter(|n| *n > 0)?;
    if s["site"]
        .as_str()
        .is_some_and(|x| !x.eq_ignore_ascii_case("gamebanana"))
    {
        return None;
    }
    Some(Source {
        key: collection::key(p),
        file,
        name: s["fileName"].as_str().unwrap_or("").into(),
        date: s["fileAdded"].as_u64().unwrap_or(0),
        agent: p.parent()?.file_name()?.to_string_lossy().to_string(),
        listing: Listing {
            sensitive: None,
            archives: vec![],
            id,
            name: s["modName"].as_str().unwrap_or("Unnamed").into(),
            by: s["author"].as_str().unwrap_or("").into(),
            image: String::new(),
            preview: String::new(),
            likes: 0,
            older: false,
            updated: 0,
            download_size: None,
        },
    })
}
pub(super) fn file_exists(agent: &str, id: u64) -> bool {
    fs::read_dir(root().join(agent))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .chain(
            categories::legacy_dirs()
                .into_iter()
                .filter(|(_, name)| name.eq_ignore_ascii_case(agent))
                .map(|(p, _)| p),
        )
        .any(|p| metadata(&p)["source"]["fileId"] == id)
}
pub struct Offer {
    pub src: Source,
    pub choices: Vec<FileChoice>,
    pub safe: bool,
    pub index: usize,
}
impl Offer {
    pub fn job(&self) -> Job {
        Job {
            restore: None,
            retried: false,
            skipped: String::new(),
            texture_base: None,
            agent: self.src.agent.clone(),
            file: self.choices[self.index].clone(),
            listing: self.src.listing.clone(),
            replace: Some(self.src.clone()),
        }
    }
}
#[derive(Default)]
pub struct Scan {
    pub offers: Vec<Offer>,
    pub checked: usize,
    pub local: usize,
    pub failed: usize,
}
fn stem(name: &str) -> String {
    let mut s = name.rsplit_once('.').map_or(name, |v| v.0).to_lowercase();
    // GameBanana appends a five-digit hex suffix to colliding uploads.
    if let Some((base, suffix)) = s.rsplit_once('_')
        && suffix.len() == 5
        && suffix.bytes().all(|c| c.is_ascii_hexdigit())
    {
        s = base.to_owned()
    }
    if let Some((base, v)) = s.rsplit_once("_v")
        && !v.is_empty()
        && v.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    {
        s = base.to_owned()
    }
    s
}
fn candidates(src: Source, files: &[FileChoice], existing: &BTreeSet<u64>) -> Option<Offer> {
    let stamp = files
        .iter()
        .find(|f| f.id == src.file)
        .map_or(src.date, |f| f.added);
    let mut newer: Vec<_> = files
        .iter()
        .filter(|f| {
            !existing.contains(&f.id)
                && f.size > 0
                && f.added > stamp
                && (stamp > 0 || f.id > src.file)
        })
        .cloned()
        .collect();
    if newer.is_empty() {
        return None;
    }
    newer.sort_by_key(|f| std::cmp::Reverse(f.added));
    let same = |f: &FileChoice| !src.name.is_empty() && stem(&f.name) == stem(&src.name);
    let matching = newer.iter().filter(|f| same(f)).count();
    let current = files.iter().any(|f| f.id == src.file);
    if current && matching == 0 {
        return None;
    }
    newer.sort_by_key(|f| !same(f));
    let safe = matching == 1
        && !current
        && stamp > 0
        && newer[0].checksum.len() == 32
        && files.iter().filter(|f| same(f)).count() == 1;
    Some(Offer {
        src,
        choices: newer,
        safe,
        index: 0,
    })
}
pub fn scan() -> Result<Scan> {
    let dirs = collection::folders()?;
    let sources: Vec<_> = dirs.iter().filter_map(|p| source(p)).collect();
    let mut out = Scan {
        local: dirs.len() - sources.len(),
        ..Default::default()
    };
    let ids = sources
        .iter()
        .map(|s| s.listing.id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let used = sources.iter().map(|s| s.file).collect();
    let remote = store::file_index(&ids);
    for src in sources {
        if let Some(files) = remote.get(&src.listing.id) {
            out.checked += 1;
            if let Some(offer) = candidates(src, files, &used) {
                out.offers.push(offer)
            }
        } else {
            out.failed += 1
        }
    }
    Ok(out)
}

// Exact INI matches take priority. For a section moved between files, require
// a one-to-one match on the command as well as section, direction and occurrence.
type ShortcutId = (String, String, bool, usize);
struct Shortcut {
    binding: Binding,
    command: Option<Vec<String>>,
}

fn command(bytes: &[u8], offset: usize) -> Option<Vec<String>> {
    let line = bytes[..offset].iter().rposition(|b| *b == b'\n')? + 1;
    let clean = |b: &[u8]| {
        std::str::from_utf8(b.split(|&v| v == b';').next().unwrap())
            .ok()
            .map(|s| s.trim().trim_start_matches('\u{feff}').to_ascii_lowercase())
    };
    let mut body = Vec::new();
    for b in bytes[..line - 1].rsplit(|&v| v == b'\n') {
        let s = clean(b)?;
        if s.starts_with('[') {
            break;
        }
        body.push(s);
    }
    body.reverse();
    for b in bytes[line..].split(|&v| v == b'\n') {
        let s = clean(b)?;
        if s.starts_with('[') {
            break;
        }
        body.push(s);
    }
    let mut action = false;
    let mut signature = Vec::new();
    for s in body {
        if s.is_empty() {
            continue;
        }
        if let Some((lhs, rhs)) = s.split_once('=') {
            let name = lhs.trim();
            if matches!(name, "key" | "back") {
                continue;
            }
            action |= name.starts_with('$') || name == "run";
            signature.push(format!("{}={}", name, rhs.trim()));
        } else {
            signature.push(s);
        }
    }
    action.then_some(signature)
}

fn shortcuts(dir: &Path) -> Result<BTreeMap<ShortcutId, Shortcut>> {
    let mut map = BTreeMap::new();
    for e in WalkDir::new(dir).into_iter().filter_entry(|e| {
        e.depth() == 0
            || !e
                .file_name()
                .to_string_lossy()
                .to_ascii_lowercase()
                .starts_with("disabled")
    }) {
        let e = e?;
        if !e.file_type().is_file()
            || !e
                .path()
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("ini"))
        {
            continue;
        }
        let bytes = fs::read(e.path())?;
        let file = e.file_name().to_string_lossy().to_lowercase();
        for (section, back, index, binding) in transfer::shortcut_rows(e.path(), &bytes) {
            let id = (file.clone(), section, back, index);
            let shortcut = Shortcut {
                command: command(&bytes, binding.start),
                binding,
            };
            ensure!(
                map.insert(id, shortcut).is_none(),
                "Ambiguous shortcuts. Update skipped"
            )
        }
    }
    Ok(map)
}

fn preserve(old: &Path, new: &Path) -> Result<()> {
    let mut controls = skin_settings::UpdateControls::new();
    let previous = shortcuts(old)?;
    let incoming = shortcuts(new)?;
    let mut edits: BTreeMap<PathBuf, Vec<_>> = BTreeMap::new();
    for (id, old) in &previous {
        let target = if let Some(exact) = incoming.get(id) {
            exact
        } else {
            let same = |other: &ShortcutId| other.1 == id.1 && other.2 == id.2 && other.3 == id.3;
            let mut candidates = incoming.iter().filter(|(k, _)| same(k));
            let (new_id, moved) = candidates.next().with_context(|| {
                format!("{} is missing in the new release. Original retained", id.1)
            })?;
            ensure!(
                candidates.next().is_none()
                    && !previous.contains_key(new_id)
                    && previous.keys().filter(|k| same(k)).count() == 1,
                "Ambiguous shortcut {}. Original retained",
                id.1
            );
            ensure!(
                old.command.is_some() && old.command == moved.command,
                "Shortcut {} changed actions. Original retained",
                id.1
            );
            moved
        };
        let b = &old.binding;
        // A versioned folder or relocated INI changes the namespace ZZMI uses
        // for persistent values. Only move values for unchanged commands.
        if let Some(lines) = &old.command
            && target.command.as_ref() == Some(lines)
        {
            for line in lines {
                if let Some((name, _)) = line.split_once('=')
                    && let Some(var) = name.strip_prefix('$')
                {
                    controls
                        .entry((b.file.clone(), target.binding.file.clone()))
                        .or_default()
                        .insert(var.to_owned());
                }
            }
        }
        let target = &target.binding;
        if b.raw != target.raw {
            edits
                .entry(target.file.clone())
                .or_default()
                .push((target.start..target.end, b.raw.clone()))
        }
    }
    for (p, mut changes) in edits {
        let mut bytes = fs::read(&p)?;
        changes.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
        for (r, value) in changes {
            bytes.splice(r, value.bytes());
        }
        fs::write(p, bytes)?;
    }
    if !controls.is_empty() {
        skin_settings::stage_update(old, new, &controls)?;
    }
    Ok(())
}
pub fn replace(
    src: &Source,
    payload: &Path,
    file: &FileChoice,
    token: &store::Transfer,
    texture_base: Option<&str>,
) -> Result<()> {
    replace_in(
        &root(),
        &home().join("Archive"),
        collection::folders()?,
        src,
        payload,
        file,
        token,
        texture_base,
    )
}
fn replace_in(
    base: &Path,
    archive: &Path,
    dirs: Vec<PathBuf>,
    src: &Source,
    payload: &Path,
    file: &FileChoice,
    token: &store::Transfer,
    texture_base: Option<&str>,
) -> Result<()> {
    ensure!(
        !dirs
            .iter()
            .any(|d| metadata(d)["source"]["fileId"] == file.id),
        "Already installed"
    );
    let path = collection::unique(
        dirs.into_iter()
            .filter(|d| collection::key(d) == src.key)
            .collect(),
    )?
    .remove(&src.key)
    .context("Original mod moved or removed")?;
    let current = source(&path).context("Missing original metadata")?;
    ensure!(
        current.file == src.file && current.listing.id == src.listing.id,
        "Original version changed"
    );
    token.check()?;
    preserve(&path, payload)?;
    let mut v = metadata(&path);
    if let Some(key) = texture_base {
        if key != src.key || v["textureBase"].is_null() {
            v["textureBase"] = key.into();
        }
    } else if let Some(obj) = v.as_object_mut() {
        obj.remove("textureBase");
    }
    v["source"]["fileId"] = file.id.into();
    v["source"]["fileAdded"] = file.added.into();
    v["source"]["fileName"] = file.name.clone().into();
    v["source"]["installedAt"] = ((now() / 1000) as u64).into();
    fs::write(
        payload.join(".modmanager.json"),
        serde_json::to_vec_pretty(&v)?,
    )?;
    for name in [
        "preview.jpg",
        "preview.webp",
        "preview.png",
        "cover.jpg",
        "cover.png",
    ] {
        if path.join(name).is_file() && !payload.join(name).exists() {
            fs::copy(path.join(name), payload.join(name))?;
        }
    }
    let backup = archive
        .join(now().to_string())
        .join(path.strip_prefix(base)?);
    token.commit()?;
    fs::create_dir_all(backup.parent().unwrap())?;
    swap(&path, payload, &backup)
}
fn swap(path: &Path, new: &Path, backup: &Path) -> Result<()> {
    fs::rename(path, backup).context("Could not archive current version")?;
    if let Err(e) = fs::rename(new, path) {
        fs::rename(backup, path)
            .with_context(|| format!("Original saved at {}", backup.display()))?;
        return Err(e.into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::{
        FileChoice, Result, candidates, fs, preserve, replace_in, scan, source, store, swap,
    };
    #[test]
    fn staged_update_keeps_state_and_original() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path().join("Mods");
        let archive = d.path().join("archive");
        let p = root.join("Alice/DISABLED_Look");
        fs::create_dir_all(&p)?;
        fs::write(p.join(".modmanager.json"),br#"{"source":{"site":"gamebanana","modId":22,"fileId":1,"fileAdded":123,"fileName":"look_v1_78c62.zip"},"favorite":true}"#)?;
        fs::write(p.join("main.ini"), "[KeyJacket]\nkey = ctrl k")?;
        let src = source(&p).unwrap();
        let f = FileChoice {
            id: 2,
            name: "look_v2_8910c.zip".into(),
            added: 234,
            size: 12,
            checksum: "a".repeat(32),
        };
        let other = FileChoice {
            name: "other_variant.zip".into(),
            id: 3,
            ..f.clone()
        };
        let offer =
            |files: &[FileChoice]| candidates(src.clone(), files, &Default::default()).unwrap();
        assert!(!offer(&[other.clone()]).safe);
        assert!(offer(&[other.clone(), f.clone()]).safe);
        assert!(!offer(&[f.clone(), FileChoice { id: 4, ..f.clone() }]).safe);
        let stage = d.path().join("payload");
        fs::create_dir(&stage)?;
        fs::write(stage.join("main.ini"), "[KeyJacket]\nkey = z\n$variant=2")?;
        let cancel = store::Transfer::default();
        cancel.cancel();
        let replace = |token| replace_in(&root, &archive, vec![p.clone()], &src, &stage, &f, token, None);
        assert!(replace(&cancel).is_err());
        assert!(!archive.exists());
        assert_eq!(source(&p).unwrap().file, 1);
        replace(&store::Transfer::default())?;
        assert_eq!(source(&p).unwrap().file, 2);
        assert_eq!(super::metadata(&p)["favorite"], true);
        assert_eq!(
            fs::read_to_string(p.join("main.ini"))?,
            "[KeyJacket]\nkey = ctrl k\n$variant=2"
        );
        assert!(
            fs::read_dir(archive)?
                .flatten()
                .any(|e| source(&e.path().join("Alice/DISABLED_Look")).unwrap().file == 1)
        );
        Ok(())
    }

    #[test]
    fn robin_v03_moves_hair_controls_and_preserves_custom_chords() -> Result<()> {
        let d = tempfile::tempdir()?;
        let old = d.path().join("v02");
        let new = d.path().join("v03");
        fs::create_dir(&old)?;
        fs::create_dir(&new)?;
        let makeup = "[Keymakeup]\nkey=no_ctrl 9\n$makeup=0,1\n";
        let base = "[KeySwap_0]\nkey=no_ctrl right\n$swap=0,1\n";
        let hair = "[Keyhaircolor]\ncondition = $active == 1\nkey = no_ctrl up\ntype = cycle\n$haircolor = 0,1,2\n\n[Keyhairgloss]\ncondition = $active == 1\nkey = ctrl up\ntype = cycle\n$hairgloss = 0,1,2\n";
        let custom = hair
            .replace("no_ctrl up", "alt k")
            .replace("ctrl up", "shift 7");
        fs::write(old.join("Robin.ini"), format!("{base}{custom}"))?;
        fs::write(old.join("Robin Makeup.ini"), makeup)?;
        fs::write(new.join("Robin.ini"), base)?;
        let target = new.join("Robin Makeup.ini");
        fs::write(
            &target,
            format!("{makeup}{hair}; v03 only\n[TextureOverrideFaceIB]\nhash=abcdef12"),
        )?;
        preserve(&old, &new)?;
        assert_eq!(
            fs::read_to_string(&target)?,
            format!("{makeup}{custom}; v03 only\n[TextureOverrideFaceIB]\nhash=abcdef12")
        );
        assert_eq!(fs::read_to_string(new.join("Robin.ini"))?, base);
        Ok(())
    }

    #[test]
    fn versioned_update_carries_saved_look_into_new_namespace() -> Result<()> {
        let d = tempfile::tempdir()?;
        let old = d.path().join("Mods/Robin/DISABLED_Look");
        let new = d.path().join("payload");
        fs::create_dir_all(old.join("v02"))?;
        fs::create_dir_all(new.join("v03"))?;
        let body = "[Constants]\nglobal persist $hairgloss = 0\nglobal persist $other=2\n[KeyHairGloss]\nkey=ctrl up\ntype=cycle\n$hairgloss=0,1,2\n";
        fs::write(old.join("v02/Robin.ini"), body)?;
        fs::write(new.join("v03/Robin Makeup.ini"), body)?;
        let values = "$\\mods\\robin\\look\\v02\\robin.ini\\hairgloss = 2\n$\\mods\\robin\\look\\v02\\robin.ini\\other = 1\n";
        fs::write(d.path().join("d3dx_user.ini"), values)?;
        preserve(&old, &new)?;
        let helper = fs::read_to_string(new.join(crate::skin_settings::HELPER))?;
        assert!(helper.contains(r"$\mods\robin\look\v03\robin makeup.ini\hairgloss = 2"));
        assert!(!helper.contains("other") && !helper.contains("payload"));
        assert_eq!(fs::read_to_string(d.path().join("d3dx_user.ini"))?, values);
        assert_eq!(fs::read_to_string(new.join("v03/Robin Makeup.ini"))?, body);
        Ok(())
    }

    #[test]
    fn relocated_keys_need_one_compatible_destination_before_writing() -> Result<()> {
        let d = tempfile::tempdir()?;
        let old = d.path().join("old");
        let new = d.path().join("new");
        fs::create_dir(&old)?;
        fs::create_dir(&new)?;
        let prior = "[KeyCycle]\nkey=k\nback=ctrl j\n$color=0,1\n";
        let revised = "[KEYCYCLE] ; moved\r\nkey = u ; keep\r\nback = j\r\n$color = 0,1\r\n";
        fs::write(old.join("body.ini"), prior)?;
        let p = new.join("face.ini");
        for bad in [
            revised.replace("$color", "$gloss"),
            revised.replace("back = j", "key = j"),
            String::new(),
        ] {
            fs::write(&p, &bad)?;
            assert!(preserve(&old, &new).is_err());
            assert_eq!(fs::read_to_string(&p)?, bad);
        }
        fs::write(&p, revised)?;
        let extra = new.join("other.ini");
        fs::write(&extra, revised)?;
        assert!(preserve(&old, &new).is_err());
        assert_eq!(fs::read_to_string(&p)?, revised);
        fs::rename(extra, new.join("DISABLED_other.ini"))?;
        preserve(&old, &new)?;
        assert_eq!(
            fs::read_to_string(&p)?,
            revised.replace("= u", "= k").replace("= j", "= ctrl j")
        );
        Ok(())
    }

    #[test]
    fn merged_controls_cannot_overwrite_the_same_binding_twice() -> Result<()> {
        let d = tempfile::tempdir()?;
        let old = d.path().join("old");
        let new = d.path().join("new");
        fs::create_dir(&old)?;
        fs::create_dir(&new)?;
        let incoming = "[KeyCycle]\nkey=ctrl shift k\n$color=0,1\n";
        fs::write(old.join("body.ini"), incoming.replace("ctrl shift k", "j"))?;
        fs::write(old.join("face.ini"), incoming.replace("ctrl shift k", "u"))?;
        for name in ["body.ini", "merged.ini"] {
            let target = new.join(name);
            fs::write(&target, incoming)?;
            assert!(preserve(&old, &new).is_err());
            assert_eq!(fs::read_to_string(&target)?, incoming);
            fs::remove_file(target)?;
        }
        Ok(())
    }

    #[test]
    fn retains_bindings_and_recovers() -> Result<()> {
        let d = tempfile::tempdir()?;
        let a = d.path().join("old");
        let b = d.path().join("new");
        fs::create_dir(&a)?;
        fs::create_dir(&b)?;
        fs::write(a.join("x.ini"), "[KeyTest]\nkey = a\nback = shift b")?;
        fs::write(b.join("x.ini"), "[KeyTest]\nkey = f ; new\nback = c\n$x=2")?;
        preserve(&a, &b)?;
        assert_eq!(
            fs::read_to_string(b.join("x.ini"))?,
            "[KeyTest]\nkey = a ; new\nback = shift b\n$x=2"
        );
        assert!(swap(&a, &d.path().join("absent"), &d.path().join("backup")).is_err());
        assert!(a.is_dir());
        Ok(())
    }
    #[test]
    #[ignore = "Read-only live GameBanana check"]
    fn check_library() -> Result<()> {
        let s = scan()?;
        println!(
            "checked {}, manual {}, failed {}, local {}, safe {}",
            s.checked,
            s.offers.iter().filter(|x| !x.safe).count(),
            s.failed,
            s.local,
            s.offers.iter().filter(|x| x.safe).count()
        );
        Ok(())
    }
}
