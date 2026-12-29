//! ZZMI writes the old persistent values before F10. A mod-local command
//! runs once after the user file, including when a disabled mod is enabled later.
use crate::{
    collection, library,
    transfer::{self, Shortcut},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

pub(crate) const HELPER: &str = "ModStation-Skin.ini";
const HEADER: &str = "; Mod Station preset settings v1 ";
const MARK: &str = "ms_applied";
type Values = BTreeMap<String, f32>;
type Folders = BTreeMap<String, PathBuf>;
pub type Looks = BTreeMap<String, Look>;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Look {
    #[serde(default)]
    pub values: Values,
    #[serde(default)]
    pub shortcuts: Vec<Shortcut>,
    #[serde(default)]
    pub defaults: usize,
}

pub fn summary(looks: &Looks) -> String {
    let count: usize = looks
        .values()
        .map(|l| l.values.len() + l.shortcuts.len())
        .sum();
    let defaults: usize = looks.values().map(|l| l.defaults).sum();
    if defaults == 0 {
        format!("{count} settings")
    } else {
        format!("{count} settings · {defaults} defaults")
    }
}

fn number(n: &str) -> Option<f32> {
    n.trim().parse::<f32>().ok().filter(|v| v.is_finite())
}

fn assignments(text: &str) -> Values {
    text.lines()
        .filter_map(|line| {
            let (key, v) = line.trim().split_once('=')?;
            let key = key.trim().to_lowercase();
            (key.starts_with("$\\") && key.len() <= 4096).then_some((key, number(v)?))
        })
        .collect()
}

// ZZMI can purge unknown settings after a mod is disabled. Preserve the
// last value seen for each fully qualified variable in this library.
fn remembered(root: &Path) -> Result<Values> {
    let file = root
        .parent()
        .context("Missing ZZMI directory")?
        .join("d3dx_user.ini");
    let cache = (root == library::root()).then(|| {
        use sha2::{Digest, Sha256};
        library::home().join(format!(
            "SkinValues-{:x}.json",
            Sha256::digest(root.to_string_lossy().as_bytes())
        ))
    });
    let mut values: Values = cache
        .as_ref()
        .and_then(|p| fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    if file.try_exists()? {
        let data = fs::read(file).context("ZZMI is saving settings. Try again in a moment")?;
        let text = String::from_utf8_lossy(&data);
        ensure!(
            text.trim_end().ends_with(']') || text.contains('\n'),
            "ZZMI is writing settings. Try again in a moment"
        );
        let mut changed = false;
        for (k, v) in assignments(&text) {
            changed |= values.insert(k, v) != Some(v);
        }
        if changed && let Some(p) = cache {
            fs::create_dir_all(p.parent().unwrap())?;
            library::atomic(&p, &serde_json::to_vec(&values)?)?;
        }
    }
    Ok(values)
}

pub fn remember() {
    let _ = remembered(&library::root());
}

fn root_for(mods: &Folders) -> Result<&Path> {
    mods.values()
        .next()
        .and_then(|p| p.parent()?.parent())
        .context("No installed mods")
}

fn file_data(path: &Path) -> Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.file_attributes() & 0x400 == 0 && meta.len() <= 32 * 1024 * 1024,
        "Unsupported settings file {}",
        path.display()
    );
    Ok(fs::read(path)?)
}

fn declarations(data: &[u8], default_ns: &str) -> Vec<(String, String, f32)> {
    let mut result = Vec::new();
    let mut namespace = default_ns.to_owned();
    let mut section = false;
    let mut constants = false;
    for line in String::from_utf8_lossy(data).lines() {
        let line = line
            .trim_start_matches('\u{feff}')
            .split(';')
            .next()
            .unwrap()
            .trim();
        if line.starts_with('[') {
            section = true;
            constants = line.eq_ignore_ascii_case("[constants]");
            continue;
        }
        let (left, right) = line.split_once('=').unwrap_or((line, "0"));
        if !section && left.trim().eq_ignore_ascii_case("namespace") {
            namespace = right.trim().trim_matches('\\').to_lowercase();
        }
        if !constants {
            continue;
        }
        let mut words = left.split_whitespace();
        let (Some(a), Some(b), Some(var), None) =
            (words.next(), words.next(), words.next(), words.next())
        else {
            continue;
        };
        if !a.eq_ignore_ascii_case("global")
            || !(b.eq_ignore_ascii_case("persist") || b.eq_ignore_ascii_case("persistent"))
        {
            continue;
        }
        let Some(name) = var.strip_prefix('$') else {
            continue;
        };
        if name.is_empty()
            || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            || namespace.is_empty()
            || namespace.contains([';', '='])
            || namespace.chars().any(char::is_control)
        {
            continue;
        }
        if let Some(value) = number(right) {
            let name = name.to_lowercase();
            result.push((format!("$\\{namespace}\\{name}"), name, value));
        }
    }
    result
}

fn namespace(dir: &Path) -> Result<String> {
    let active = if collection::active(dir) {
        dir.to_owned()
    } else {
        collection::opposite(dir)?
    };
    let root = active
        .parent()
        .and_then(Path::parent)
        .context("Missing mod root")?;
    Ok(active
        .strip_prefix(root.parent().context("Missing ZZMI folder")?)?
        .to_string_lossy()
        .replace('/', "\\")
        .to_lowercase())
}

fn ini_files(dir: &Path) -> Result<Vec<PathBuf>> {
    ensure!(collection::real(dir), "Mod folder moved or linked");
    let mut paths = Vec::new();
    for e in WalkDir::new(dir)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0
                || (collection::active(e.path())
                    && (!e.file_type().is_dir() || collection::real(e.path())))
        })
    {
        let e = e?;
        if e.file_type().is_file()
            && e.path()
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("ini"))
            && !e.file_name().eq_ignore_ascii_case(HELPER)
        {
            paths.push(e.into_path());
        }
    }
    Ok(paths)
}

fn helper(dir: &Path) -> Result<Option<Vec<u8>>> {
    let file = dir.join(HELPER);
    if !file.try_exists()? {
        return Ok(None);
    }
    let bytes = file_data(&file)?;
    ensure!(
        bytes.starts_with(HEADER.as_bytes()),
        "{} belongs to another tool. No settings overwritten",
        file.display()
    );
    Ok(Some(bytes))
}

fn pending(bytes: Option<&[u8]>, base: &str, values: &Values) -> Values {
    let Some(bytes) = bytes else {
        return Values::new();
    };
    let text = String::from_utf8_lossy(bytes);
    let id = text
        .lines()
        .next()
        .and_then(|l| l.strip_prefix(HEADER))
        .and_then(number);
    let marker = format!("$\\{base}\\{}\\{MARK}", HELPER.to_lowercase());
    if id.is_some() && values.get(&marker).copied() != id {
        assignments(&text)
    } else {
        Values::new()
    }
}

pub fn capture(mods: &Folders) -> Result<Looks> {
    capture_with(mods, &Looks::new())
}

pub fn capture_with(mods: &Folders, previous: &Looks) -> Result<Looks> {
    capture_at(mods, previous, None)
}

// An archived folder still uses the namespace and user values from its live location.
pub(crate) fn capture_one(folder: &Path, live: &Path) -> Result<Option<Look>> {
    let dirs = Folders::from([(String::new(), folder.into())]);
    Ok(capture_at(&dirs, &Looks::new(), Some(live))?.remove(""))
}

fn live_root<'a>(dirs: &'a Folders, live: Option<&'a Path>) -> Result<&'a Path> {
    match live {
        Some(path) => path
            .parent()
            .and_then(Path::parent)
            .context("No library root"),
        None => root_for(dirs),
    }
}

fn capture_at(mods: &Folders, previous: &Looks, live: Option<&Path>) -> Result<Looks> {
    if mods.is_empty() {
        return Ok(Looks::new());
    }
    let saved = remembered(live_root(mods, live)?)?;
    let mut looks = Looks::new();
    for (key, dir) in mods {
        let base = namespace(live.unwrap_or(dir))?;
        let staged = pending(helper(dir)?.as_deref(), &base, &saved);
        let mut look = Look::default();
        for path in ini_files(dir)? {
            let rel = path
                .strip_prefix(dir)?
                .to_string_lossy()
                .replace('\\', "/")
                .to_lowercase();
            let bytes = file_data(&path)?;
            let ns = format!("{base}\\{}", rel.replace('/', "\\"));
            for (full, name, default) in declarations(&bytes, &ns) {
                let id = format!("{rel}:{name}");
                let value = staged
                    .get(&full)
                    .or_else(|| saved.get(&full))
                    .or_else(|| previous.get(key)?.values.get(&id))
                    .copied()
                    .unwrap_or_else(|| {
                        look.defaults += 1;
                        default
                    });
                look.values.insert(id, value);
            }
            for (section, back, occurrence, b) in transfer::shortcut_rows(&path, &bytes) {
                let k = Shortcut {
                    ini: rel.clone(),
                    section,
                    back,
                    occurrence,
                    value: b.raw,
                };
                if transfer::valid_key(&k) {
                    look.shortcuts.push(k)
                }
            }
        }
        if !look.values.is_empty() || !look.shortcuts.is_empty() {
            looks.insert(key.clone(), look);
        }
    }
    Ok(looks)
}

pub(crate) type UpdateControls = BTreeMap<(PathBuf, PathBuf), std::collections::BTreeSet<String>>;

// Resolve both sides with the final enabled folder. Stage a one-shot command
// only for saved values whose original key controls the same variable in the update.
pub(crate) fn stage_update(live: &Path, payload: &Path, matched: &UpdateControls) -> Result<()> {
    let base = namespace(live)?;
    let root = live
        .parent()
        .and_then(Path::parent)
        .context("No library root")?;
    let saved = remembered(root)?;
    let staged = pending(helper(live)?.as_deref(), &base, &saved);
    if saved.is_empty() && staged.is_empty() {
        return Ok(());
    }
    let vars = |dir: &Path, path: &Path| -> Result<_> {
        let rel = path
            .strip_prefix(dir)?
            .to_string_lossy()
            .replace('\\', "/")
            .to_lowercase();
        let ns = format!("{base}\\{}", rel.replace('/', "\\"));
        let data = file_data(path)?;
        Ok((rel, declarations(&data, &ns)))
    };
    let mut look = Look::default();
    for ((before, after), names) in matched {
        let (_, old) = vars(live, before)?;
        let (rel, new) = vars(payload, after)?;
        for (src, name, _) in &old {
            if !names.contains(name) {
                continue;
            }
            let Some(value) = staged.get(src).or_else(|| saved.get(src)) else {
                continue;
            };
            let Some((target, _, _)) = new.iter().find(|(_, n, _)| n == name) else {
                continue;
            };
            if target == src && !staged.contains_key(src) {
                continue;
            }
            let previous = look.values.insert(format!("{rel}:{name}"), *value);
            ensure!(
                previous.is_none_or(|v| v == *value),
                "Conflicting saved values for {name}"
            );
        }
    }
    if !look.values.is_empty() {
        Changes::staged(payload, live, look)?.apply()?;
    }
    Ok(())
}

// Only compare settings saved with this preset. New mod versions may add
// controls. Pending commands take precedence over the pre-reload save.
pub fn edited(mods: &Folders, looks: &Looks) -> Result<bool> {
    let current = capture_with(mods, looks)?;
    Ok(looks.iter().any(|(key, old)| {
        current.get(key).is_some_and(|new| {
            old.values
                .iter()
                .any(|(k, v)| new.values.get(k).is_some_and(|w| w != v))
                || old.shortcuts.iter().any(|k| {
                    new.shortcuts.iter().any(|n| {
                        k.ini == n.ini
                            && k.section == n.section
                            && k.occurrence == n.occurrence
                            && k.back == n.back
                            && k.value != n.value
                    })
                })
        })
    }))
}

// The token must be exactly representable by a 3DMigoto float. Never emit
// raw preset keys or expressions imported from another installation.
fn command(vars: &Values, previous: Option<&[u8]>, last: Option<f32>) -> Vec<u8> {
    let prior = previous
        .and_then(|b| std::str::from_utf8(b).ok())
        .and_then(|t| t.lines().next()?.strip_prefix(HEADER))
        .and_then(number);
    let mut id = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos()
        % 16_000_000)
        + 1;
    while Some(id as f32) == last || Some(id as f32) == prior {
        id += 1;
    }
    let mut text = format!(
        "{HEADER}{id}\r\n[Constants]\r\nglobal persist ${MARK} = 0\r\npost run = CommandListMSApply\r\n\r\n[CommandListMSApply]\r\nif ${MARK} != {id}\r\n"
    );
    for (name, value) in vars {
        text.push_str(&format!("  {name} = {value}\r\n"));
    }
    text.push_str(&format!("  ${MARK} = {id}\r\nendif\r\n"));
    text.into_bytes()
}

struct Edit {
    path: PathBuf,
    before: Option<Vec<u8>>,
    after: Vec<u8>,
    undo: Option<Vec<u8>>,
}
#[derive(Default)]
pub struct Changes {
    edits: Vec<Edit>,
    pub matched: usize,
    pub skipped: usize,
}
impl Changes {
    pub fn changed(&self) -> bool {
        !self.edits.is_empty()
    }
    pub fn prepare(dirs: &Folders, looks: &Looks) -> Result<Self> {
        Self::prepare_at(dirs, looks, None)
    }
    // Apply edits only to the unpublished payload. The generated ZZMI commands
    // must target its final, enabled name, never the temporary staging folder.
    pub(crate) fn staged(payload: &Path, destination: &Path, look: Look) -> Result<Self> {
        let dirs = Folders::from([(String::new(), payload.into())]);
        let looks = Looks::from([(String::new(), look)]);
        Self::prepare_at(&dirs, &looks, Some(destination))
    }
    fn prepare_at(dirs: &Folders, looks: &Looks, live: Option<&Path>) -> Result<Self> {
        let mut changes = Self::default();
        if looks.is_empty() {
            return Ok(changes);
        }
        let saved = remembered(live_root(dirs, live)?)?;
        for (key, look) in looks {
            let count = look.shortcuts.len() + look.values.len();
            // Uninstalled, disabled mods have no settings to restore. Missing enabled mods block the plan earlier.
            let Some(dir) = dirs.get(key) else { continue };
            changes.skipped += count;
            let base = namespace(live.unwrap_or(dir))?;
            let previous = helper(dir)?;
            let staged = pending(previous.as_deref(), &base, &saved);
            let mut vars = Values::new();
            let mut original = Values::new();
            let mut matched = 0;
            for path in ini_files(dir)? {
                let rel = path
                    .strip_prefix(dir)?
                    .to_string_lossy()
                    .replace('\\', "/")
                    .to_lowercase();
                let bytes = file_data(&path)?;
                let ns = format!("{base}\\{}", rel.replace('/', "\\"));
                for (full, name, default) in declarations(&bytes, &ns) {
                    if let Some(&v) = look.values.get(&format!("{rel}:{name}")) {
                        ensure!(v.is_finite(), "Invalid saved setting");
                        let old = staged
                            .get(&full)
                            .or_else(|| saved.get(&full))
                            .copied()
                            .unwrap_or(default);
                        original.insert(full.clone(), old);
                        ensure!(
                            vars.insert(full, v).is_none(),
                            "Ambiguous setting in {}",
                            dir.display()
                        );
                        matched += 1;
                    }
                }
                let mut replacements = Vec::new();
                for (section, back, occurrence, b) in transfer::shortcut_rows(&path, &bytes) {
                    if let Some(k) = look.shortcuts.iter().find(|k| {
                        k.ini == rel
                            && k.section == section
                            && k.back == back
                            && k.occurrence == occurrence
                    }) {
                        ensure!(transfer::valid_key(k), "Invalid saved shortcut");
                        matched += 1;
                        if b.raw != k.value {
                            replacements.push((b.start..b.end, &k.value));
                        }
                    }
                }
                if !replacements.is_empty() {
                    let mut after = bytes.clone();
                    for (range, v) in replacements.into_iter().rev() {
                        after.splice(range, v.bytes());
                    }
                    changes.edits.push(Edit {
                        path,
                        before: Some(bytes),
                        after,
                        undo: None,
                    });
                }
            }
            ensure!(matched <= count, "Ambiguous settings in {}", dir.display());
            changes.matched += matched;
            changes.skipped -= matched;
            if !vars.is_empty() {
                let marker = format!("$\\{base}\\{}\\{MARK}", HELPER.to_lowercase());
                let last = saved.get(&marker).copied();
                let after = command(&vars, previous.as_deref(), last);
                let undo = Some(command(&original, Some(&after), last));
                changes.edits.push(Edit {
                    path: dir.join(HELPER),
                    before: previous,
                    after,
                    undo,
                });
            }
        }
        Ok(changes)
    }

    pub fn apply(&self) -> Result<()> {
        self.write(Mode::Apply)
    }
    pub fn revert(&self) -> Result<()> {
        self.write(Mode::Rollback)
    }
    pub fn restore(&self, moves: &collection::Moves) -> Result<()> {
        let redo = collection::commit(moves)?;
        if let Err(e) = self.write(Mode::Undo) {
            collection::commit(&redo).context("Failed to restore folders after a blocked undo")?;
            return Err(e);
        }
        Ok(())
    }
    fn write(&self, mode: Mode) -> Result<()> {
        for (i, e) in self.edits.iter().enumerate() {
            let result = (|| -> Result<()> {
                let current = if e.path.try_exists()? {
                    Some(file_data(&e.path)?)
                } else {
                    None
                };
                ensure!(
                    current.as_deref() == e.expected(mode),
                    "Settings changed outside Mod Station. Refresh before retrying"
                );
                e.write(e.target(mode))
            })();
            if let Err(err) = result {
                for prior in self.edits[..i].iter().rev() {
                    prior
                        .write(prior.expected(mode))
                        .context("Could not roll back preset settings")?;
                }
                return Err(err.context(format!("Could not update {}", e.path.display())));
            }
        }
        Ok(())
    }
}
#[derive(Clone, Copy)]
enum Mode {
    Apply,
    Rollback,
    Undo,
}
impl Edit {
    fn expected(&self, mode: Mode) -> Option<&[u8]> {
        match mode {
            Mode::Apply => self.before.as_deref(),
            _ => Some(&self.after),
        }
    }
    fn target(&self, mode: Mode) -> Option<&[u8]> {
        match mode {
            Mode::Apply => Some(&self.after),
            Mode::Rollback => self.before.as_deref(),
            Mode::Undo => self.undo.as_deref().or(self.before.as_deref()),
        }
    }
    fn write(&self, data: Option<&[u8]>) -> Result<()> {
        match data {
            Some(b) => library::atomic(&self.path, b),
            None => Ok(fs::remove_file(&self.path)?),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{collection::Preset, presets::Inventory};
    fn fixture() -> Result<(tempfile::TempDir, Folders)> {
        let d = tempfile::tempdir()?;
        let root = d.path().join("Mods/Trigger");
        let a = root.join("Custom  Menu - 10");
        let b = root.join("DISABLED_Other");
        fs::create_dir_all(a.join("Files"))?;
        fs::create_dir_all(&b)?;
        fs::write(
            a.join("Files/Skin.ini"),
            "[Constants]\nglobal persist $look=0\nglobal $held = 0\n[KeySwitch]\nkey = L\nback = K\nkey = H\n",
        )?;
        fs::write(
            a.join("Files/Color.ini"),
            "namespace = ColorControls\\Trigger\n[Constants]\nglobal persistent $tint = 12.5\n",
        )?;
        fs::write(
            b.join("old.ini"),
            "[Constants]\nglobal persist $look=1\n[KeyA]\nkey = O\n",
        )?;
        fs::write(
            d.path().join("d3dx_user.ini"),
            "[Constants]\n$\\mods\\trigger\\custom  menu - 10\\files\\skin.ini\\look = 5\n$\\colorcontrols\\trigger\\tint = -0.75\n$\\mods\\trigger\\other\\old.ini\\look = 3\n",
        )?;
        Ok((d, collection::unique(vec![a, b])?))
    }
    #[test]
    fn both_states_multiple_namespaces_and_shortcuts() -> Result<()> {
        let (d, dirs) = fixture()?;
        let p = Preset::save(
            "A".into(),
            Some("Trigger".into()),
            dirs.values().cloned().collect(),
        )?;
        let a = "trigger/custom  menu - 10";
        let b = "trigger/other";
        assert!(p.enabled.contains(a) && !p.enabled.contains(b));
        assert_eq!(p.looks[a].values.len(), 2);
        assert_eq!(p.looks[a].values["files/skin.ini:look"], 5.);
        assert_eq!(p.looks[a].values["files/color.ini:tint"], -0.75);
        assert_eq!(p.looks[b].values["old.ini:look"], 3.);
        assert_eq!(p.looks[a].shortcuts.len(), 3);
        assert!(!edited(&dirs, &p.looks)?);
        let mut next: Preset = serde_json::from_slice(&serde_json::to_vec(&p)?)?;
        next.looks
            .get_mut(a)
            .unwrap()
            .values
            .insert("files/skin.ini:look".into(), 1.);
        next.looks.get_mut(b).unwrap().shortcuts[0].value = "shift X".into();
        next.looks.get_mut(a).unwrap().shortcuts[2].value = "U".into();
        let delta = Changes::prepare(&dirs, &next.looks)?;
        assert_eq!(delta.skipped, 0);
        delta.apply()?;
        assert_eq!(capture(&dirs)?, next.looks);
        assert!(edited(&dirs, &p.looks)?);
        assert!(!edited(&dirs, &next.looks)?);
        let h = fs::read_to_string(dirs[b].join(HELPER))?;
        assert!(h.contains("$\\mods\\trigger\\other\\old.ini\\look = 3"));
        assert!(!h.contains("disabled_"));
        assert!(h.contains("post run = CommandListMSApply"));
        let h = fs::read_to_string(dirs[a].join(HELPER))?;
        let token = h.lines().next().unwrap().strip_prefix(HEADER).unwrap();
        let file = d.path().join("d3dx_user.ini");
        fs::write(
            &file,
            format!(
                "{}$\\mods\\trigger\\custom  menu - 10\\modstation-skin.ini\\ms_applied = {token}\n$\\mods\\trigger\\custom  menu - 10\\files\\skin.ini\\look = 4\n",
                fs::read_to_string(&file)?
            ),
        )?;
        assert_eq!(capture(&dirs)?[a].values["files/skin.ini:look"], 4.);
        delta.restore(&vec![])?;
        assert_eq!(capture(&dirs)?, p.looks);
        Ok(())
    }
    #[test]
    fn old_presets_unmatched_names_and_injection() -> Result<()> {
        let (_d, dirs) = fixture()?;
        let legacy: Preset = serde_json::from_str(r#"{"name":"old","agent":null,"enabled":[]}"#)?;
        assert!(!Changes::prepare(&dirs, &legacy.looks)?.changed());
        let mut looks = capture(&dirs)?;
        let key = "trigger/other";
        looks.insert("trigger/uninstalled".into(), looks[key].clone());
        let look = looks.get_mut(key).unwrap();
        look.values.insert("old.ini:fake\n[Present]".into(), 10.);
        let tx = Changes::prepare(&dirs, &looks)?;
        assert_eq!(tx.skipped, 1);
        tx.apply()?;
        assert!(!fs::read_to_string(dirs[key].join(HELPER))?.contains("[Present]"));
        tx.revert()?;
        assert!(!dirs[key].join(HELPER).exists());
        looks.get_mut(key).unwrap().shortcuts[0].value = "A\nrun = B".into();
        assert!(Changes::prepare(&dirs, &looks).is_err());
        Ok(())
    }
    #[test]
    fn missing_user_values_keep_previous_skin_settings() -> Result<()> {
        let (d, dirs) = fixture()?;
        let original = capture(&dirs)?;
        fs::remove_file(d.path().join("d3dx_user.ini"))?;
        assert_eq!(capture_with(&dirs, &original)?, original);
        assert_eq!(capture(&dirs)?["trigger/other"].defaults, 1);
        Ok(())
    }
    #[test]
    fn failed_write_rolls_back_every_prior_file() -> Result<()> {
        let (_d, dirs) = fixture()?;
        let saved = capture(&dirs)?;
        let tx = Changes::prepare(&dirs, &saved)?;
        fs::write(dirs["trigger/other"].join(HELPER), "foreign")?;
        assert!(tx.apply().is_err());
        assert!(!dirs["trigger/custom  menu - 10"].join(HELPER).exists());
        assert!(capture(&dirs).is_err());
        Ok(())
    }
    #[test]
    #[ignore = "run on an isolated local ZZMI fixture"]
    fn local_settings_round_trip() -> Result<()> {
        let root = library::root();
        ensure!(
            root.join("fixture-only.txt").is_file(),
            "Requires test-only folder"
        );
        let inv = Inventory::read()?;
        let paths = inv.scope(Some("Trigger"));
        let mut app = collection::Settings::load();
        let pos = app
            .presets
            .iter()
            .position(|p| p.agent.as_deref() == Some("Trigger"))
            .unwrap();
        let looks = capture(&collection::unique(paths)?)?;
        let selected = app.presets[pos].enabled.first().unwrap().clone();
        let look = &looks[&selected];
        assert!(look.values.len() >= 93);
        assert_eq!(look.values["trigger/trigger.ini:bottom"], 5.);
        assert!(look.values.contains_key("trigger/colorcontrols.ini:h1c0"));
        println!(
            "{} Trigger settings, {} shortcuts, {} mods",
            look.values.len(),
            look.shortcuts.len(),
            looks.len()
        );
        app.presets[pos].looks = looks.clone();
        let mut other = app.presets[pos].clone();
        other.name = "Other look".into();
        other
            .looks
            .get_mut(&selected)
            .unwrap()
            .values
            .insert("trigger/trigger.ini:bottom".into(), 0.);
        app.presets.push(other);
        let idx = app.presets.len() - 1;
        let (moves, _, tx) = app.switch_to(idx, &inv, |_| Ok(()))?;
        assert!(moves.is_empty());
        assert_eq!(tx.skipped, 0);
        let dirs = collection::unique(inv.scope(Some("Trigger")))?;
        assert_eq!(
            capture(&dirs)?[&selected].values,
            app.presets[idx].looks[&selected].values
        );
        let (_, _, tx) = app.switch_to(pos, &inv, |_| Ok(()))?;
        assert_eq!(tx.skipped, 0);
        assert_eq!(capture(&dirs)?[&selected].values, look.values);
        app.presets.pop();
        fs::write(
            root.join("captured.json"),
            serde_json::to_vec_pretty(&looks)?,
        )?;
        let all = collection::unique(inv.scope(None))?;
        let snapshot = capture(&all)?;
        let tx = Changes::prepare(&all, &snapshot)?;
        println!(
            "Global snapshot {} mods, {} settings, {} unmatched",
            snapshot.len(),
            tx.matched,
            tx.skipped
        );
        assert_eq!(tx.skipped, 0);
        Ok(())
    }
}
