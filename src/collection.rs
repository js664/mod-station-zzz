//! Stable identities, named outfits and reversible multi-folder changes.
use crate::library::*;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    pub manual: bool,
    // Local consent. Transfer imports deliberately leave this preference alone.
    pub repair_alpha: bool,
    pub wardrobe: crate::wardrobe::Policy,
    pub controls: crate::controls::Bindings,
    pub artwork: Option<u8>,
    pub disable_swap_reserve: bool,
    pub show_types: bool,
    pub fold_characters: bool,
    pub recent_characters: bool,
    #[serde(skip)]
    pub changed_at: BTreeMap<String, std::time::SystemTime>,
    pub fold_favorites: bool,
    pub fold_folders: bool,
    pub mod_folders: Vec<crate::folders::Folder>,
    pub mute_conflicts: bool,
    pub hide_creator_credits: bool,
    pub skip_delete_confirmation: bool,
    pub forget_deleted_settings: bool,
    pub groups: Vec<usize>,
    pub navigation: Vec<usize>,
    pub app_auto: bool,
    pub auto: bool,
    pub hide: bool,
    pub sidebar_px: u16,
    pub grid_px: u16,
    pub color: u32,
    pub background: u8,
    pub reduced_motion: bool,
    pub bookmarks: Vec<crate::store::Listing>,
    pub following: BTreeMap<u64,String>,
    pub sound: bool,
    pub volume: Option<u8>,
    pub agents: BTreeSet<String>,
    pub favorites: BTreeSet<String>,
    pub names: BTreeMap<String, String>,
    pub covers: BTreeMap<String, String>,
    pub presets: Vec<Preset>,
    pub active_presets: crate::presets::Active,
    #[serde(skip_serializing_if="Option::is_none")]
    pub(crate) disabled_setup: Option<crate::library_power::Snapshot>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Preset {
    #[serde(default)]
    pub accent: u32,
    pub name: String,
    pub agent: Option<String>,
    pub enabled: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub looks: crate::skin_settings::Looks,
}
impl Settings {
    pub fn load() -> Self {
        let mut settings: Self = fs::read(home().join("collection.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        settings.assign_colors();
        settings
    }
    pub fn save(&self) -> Result<()> {
        fs::create_dir_all(home())?;
        atomic(
            &home().join("collection.json"),
            &serde_json::to_vec_pretty(self)?,
        )
    }
    pub fn decorate(&self, mods: &mut [Item]) {
        for m in mods.iter_mut() {
            let id = key(&m.path);
            if let Some(n) = self.names.get(&id) {
                m.name = n.clone()
            }
            if let Some(c) = self.covers.get(&id) {
                let file = home().join("Covers").join(c);
                if file.is_file() {
                    m.cover = Some(file)
                }
            }
        }
        distinguish(mods);
        mods.sort_by_cached_key(|m| !self.favorites.contains(&key(&m.path)));
    }
    pub fn order(&self, agents: &mut [Agent]) {
        let groups = crate::preferences::normalized(&self.groups, 3);
        // Recreate the default order even when switching back in place.
        // The fixed Other shortcut stays above both reorderable groups.
        agents.sort_by_cached_key(|a| {
            let group = self.group(a);
            let recent = (self.recent_characters && group == 2)
                .then(|| self.changed_at.get(&a.name).copied())
                .flatten();
            (
                a.id != crate::other::ID,
                groups.iter().position(|g| *g == group),
                crate::categories::TYPES
                    .iter()
                    .position(|row| row.0 == a.id)
                    .unwrap_or(usize::MAX),
                a.count == 0,
                std::cmp::Reverse(recent),
                a.name.to_lowercase(),
            )
        })
    }
}
pub fn active(p: &Path) -> bool {
    !p.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
        .starts_with("disabled")
}
pub(super) fn clean(p: &Path) -> String {
    let n = p.file_name().unwrap_or_default().to_string_lossy();
    if active(p) {
        n.into_owned()
    } else {
        n[8..].trim_start_matches(['_', ' ', '-']).to_string()
    }
}
pub fn key(p: &Path) -> String {
    format!(
        "{}/{}",
        p.parent()
            .and_then(Path::file_name)
            .unwrap_or_default()
            .to_string_lossy(),
        clean(p)
    )
    .to_lowercase()
}
pub(super) fn real(p: &Path) -> bool {
    p.symlink_metadata()
        .is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0)
}
pub fn folders() -> Result<Vec<PathBuf>> {
    let mut list = vec![];
    for e in WalkDir::new(root())
        .max_depth(2)
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0
                || (real(e.path())
                    && !e.file_name().to_string_lossy().starts_with('.')
                    && (e.depth() == 2 || active(e.path())))
        })
    {
        let e = e?;
        if e.depth() == 2 && real(e.path()) && !clean(e.path()).is_empty() {
            list.push(e.into_path())
        }
    }
    list.sort();
    Ok(list)
}
pub fn unique(list: Vec<PathBuf>) -> Result<BTreeMap<String, PathBuf>> {
    let mut map = BTreeMap::new();
    for p in list {
        ensure!(
            map.insert(key(&p), p).is_none(),
            "Duplicate enabled and disabled folders. Resolve duplicates first"
        )
    }
    Ok(map)
}
pub fn opposite(p: &Path) -> Result<PathBuf> {
    let n = clean(p);
    ensure!(
        !n.is_empty() && n != "." && n != ".." && !n.to_ascii_lowercase().starts_with("disabled"),
        "Invalid mod folder name"
    );
    Ok(p.with_file_name(if active(p) {
        format!("DISABLED_{n}")
    } else {
        n
    }))
}
pub type Moves = Vec<(PathBuf, PathBuf)>;
// Switching a mod renames its folder without rebuilding the catalog. Generated
// ZZMI references to that folder must be refreshed even for a one-click switch.
static FOLDER_REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub(super) fn folder_revision() -> u64 {
    FOLDER_REVISION.load(std::sync::atomic::Ordering::Relaxed)
}
pub fn commit(plan: &[(PathBuf, PathBuf)]) -> Result<Moves> {
    let mut seen = BTreeSet::new();
    for (from, to) in plan {
        ensure!(
            real(from)
                && real(from.parent().unwrap())
                && from.parent() == to.parent()
                && !to.try_exists()?
                && seen.insert(to.to_string_lossy().to_lowercase()),
            "Folder missing, linked or already exists. Refresh and retry"
        );
    }
    let result = move_checked(plan);
    if !plan.is_empty() {
        FOLDER_REVISION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    result
}
fn move_checked(plan: &[(PathBuf, PathBuf)]) -> Result<Moves> {
    let mut undo = Moves::new();
    for (from, to) in plan {
        if let Err(e) = fs::rename(from, to) {
            let mut failed = false;
            for (p, q) in undo.iter().rev() {
                failed |= fs::rename(p, q).is_err()
            }
            ensure!(
                !failed,
                "A folder is locked. Check the library after partial rollback"
            );
            return Err(e.into());
        }
        undo.push((to.clone(), from.clone()))
    }
    undo.reverse();
    Ok(undo)
}
impl Preset {
    pub fn save(name: String, agent: Option<String>, list: Vec<PathBuf>) -> Result<Self> {
        let mods = unique(list)?;
        ensure!(!mods.is_empty(), "No installed mods in this scope");
        Ok(Self {
            accent: 0,
            name,
            agent,
            looks: crate::skin_settings::capture(&mods)?,
            enabled: mods
                .into_iter()
                .filter(|(_, p)| active(p))
                .map(|(k, _)| k)
                .collect(),
        })
    }
    pub fn plan(&self, list: Vec<PathBuf>) -> Result<Moves> {
        let mods = unique(list)?;
        for k in &self.enabled {
            mods.get(k)
                .with_context(|| format!("Missing {k}. No changes made"))?;
        }
        let mut plan = vec![];
        for (k, p) in mods {
            if active(&p) != self.enabled.contains(&k) {
                let to = opposite(&p)?;
                plan.push((p, to))
            }
        }
        plan.sort_by_key(|(p, _)| !active(p));
        Ok(plan)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preset_and_undo() -> Result<()> {
        let d = tempfile::tempdir()?;
        let a = d.path().join("one");
        let b = d.path().join("DISABLED_two");
        fs::create_dir(&a)?;
        fs::create_dir(&b)?;
        let orig = vec![a.clone(), b.clone()];
        let p = Preset::save("test".into(), None, orig.clone())?;
        let inverse = commit(&[(a.clone(), opposite(&a)?), (b.clone(), opposite(&b)?)])?;
        assert_eq!(key(&a), key(&opposite(&a)?));
        assert!(p.plan(vec![opposite(&b)?]).is_err());
        let plan = p.plan(vec![opposite(&a)?, opposite(&b)?])?;
        assert_eq!(plan, inverse);
        let back = commit(&plan)?;
        assert!(a.exists() && b.exists());
        fs::create_dir(opposite(&b)?)?;
        assert!(commit(&back).is_err());
        assert!(a.exists());
        Ok(())
    }
}
