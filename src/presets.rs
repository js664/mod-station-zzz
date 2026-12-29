//! Explicit preset choices. Matching files alone never activates a saved preset.
use crate::{
    categories,
    collection::{self, Moves, Preset, Settings},
    library::Agent,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

// Bright enough for dark buttons and small text. Keep stored RGB values stable
// if swatches are reordered or more choices are added in a later version.
pub const COLORS: [(&str, u32); 12] = [
    ("Sky", 0x54d6ff),
    ("Orchid", 0xc49bff),
    ("Tangerine", 0xffaa52),
    ("Mint", 0x50edb0),
    ("Bubblegum", 0xff8dcc),
    ("Gold", 0xffdc46),
    ("Iris", 0x91afff),
    ("Coral", 0xff9078),
    ("Lagoon", 0x51e9eb),
    ("Pear", 0xaaf96c),
    ("Fuchsia", 0xf099ff),
    ("Station", crate::DEFAULT_ACCENT),
];

fn valid_color(c: u32) -> bool {
    COLORS.iter().any(|&(_, v)| v == c)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Active {
    // Names are unique within each scope. Indices change on deletion.
    global: Option<String>,
    characters: BTreeMap<String, String>,
}

impl Active {
    pub fn is_empty(&self) -> bool {
        self.global.is_none() && self.characters.is_empty()
    }

    pub fn select(&mut self, p: &Preset) {
        if let Some(agent) = &p.agent {
            self.global = None;
            self.characters.insert(agent.clone(), p.name.clone());
        } else {
            self.characters.clear();
            self.global = Some(p.name.clone());
        }
    }

    pub fn name(&self, agent: Option<&str>) -> Option<&str> {
        match agent {
            Some(a) => self.characters.get(a).map(String::as_str),
            None => self.global.as_deref(),
        }
    }

    pub fn uses(&self, p: &Preset) -> bool {
        self.name(p.agent.as_deref()) == Some(&p.name)
    }

    pub fn clear_scope(&mut self, agent: Option<&str>) -> bool {
        match agent {
            Some(a) => self.characters.remove(a).is_some(),
            None => self.global.take().is_some(),
        }
    }

    pub fn edited(&mut self, agent: &str) -> bool {
        self.clear_scope(None) || self.clear_scope(Some(agent))
    }
}

/// A fresh, shallow inventory. Do not trust a stale on-screen card list or
/// turn a character name read from user settings into a filesystem path.
pub struct Inventory {
    folders: Vec<PathBuf>,
    legacy: BTreeMap<PathBuf, &'static str>,
}

impl Inventory {
    pub fn read() -> Result<Self> {
        let folders = collection::folders()?;
        let legacy = categories::legacy_dirs().into_iter().collect();
        Ok(Self { folders, legacy })
    }

    pub fn scope(&self, agent: Option<&str>) -> Vec<PathBuf> {
        self.folders
            .iter()
            .filter(|path| {
                let Some(name) = agent else { return true };
                if name == crate::other::NAME {
                    return crate::other::other_path(path, self.legacy.get(*path).copied());
                }
                let parent = path
                    .parent()
                    .and_then(|p| p.file_name())
                    .and_then(|s| s.to_str());
                self.legacy
                    .get(*path)
                    .copied()
                    .or(parent)
                    .is_some_and(|group| name.eq_ignore_ascii_case(group))
            })
            .cloned()
            .collect()
    }

    pub fn preview(&self, agent: Option<&str>) -> Result<Preview> {
        let paths = collection::unique(self.scope(agent))?;
        let mut current = Preview::default();
        for (k, path) in paths {
            if collection::active(&path) {
                current.enabled.insert(k.clone());
            }
            current.installed.insert(k);
        }
        Ok(current)
    }

    pub fn plan(&self, p: &Preset) -> Result<Moves> {
        let paths = self.scope(p.agent.as_deref());
        ensure!(!paths.is_empty(), "No mods installed for this preset");
        p.plan(paths)
    }
}

#[derive(Default)]
pub struct Preview {
    installed: BTreeSet<String>,
    enabled: BTreeSet<String>,
}

impl Preview {
    pub(super) fn enabled_count(&self) -> usize {
        self.enabled.len()
    }
    pub(super) fn has_missing(&self, p: &Preset) -> bool {
        !p.enabled.is_subset(&self.installed)
    }
    pub fn summary(&self, p: &Preset) -> (String, bool) {
        let missing = p.enabled.difference(&self.installed).count();
        if missing > 0 {
            return (format!("{missing} missing · Fix links"), false);
        }
        if self.installed.is_empty() {
            return ("No mods installed".into(), false);
        }
        let on = p.enabled.difference(&self.enabled).count();
        let off = self.enabled.difference(&p.enabled).count();
        if on + off == 0 {
            if !p.looks.is_empty() {
                return ("Same mods · Restore settings".into(), true);
            }
            return ("Same mods · Use this preset".into(), true);
        }
        (format!("{on} to enable   ·   {off} to disable"), true)
    }
}

impl Settings {
    pub fn active_index(&self, scope: Option<&str>) -> Option<usize> {
        let name = self.active_presets.name(scope)?;
        self.presets
            .iter()
            .position(|p| p.name == name && p.agent.as_deref() == scope)
    }

    pub fn current_preset(&self, agent: &str) -> Option<usize> {
        self.active_index(None)
            .or_else(|| self.active_index(Some(agent)))
    }

    pub fn assign_colors(&mut self) {
        let mut used = [0usize; COLORS.len()];
        for p in &self.presets {
            if let Some(i) = COLORS.iter().position(|&(_, c)| c == p.accent) {
                used[i] += 1;
            }
        }
        for p in &mut self.presets {
            if !valid_color(p.accent) {
                let i = (0..used.len()).min_by_key(|&i| used[i]).unwrap();
                p.accent = COLORS[i].1;
                used[i] += 1;
            }
        }
    }

    pub fn reconcile(&mut self, inventory: &Inventory, agents: &[Agent]) -> bool {
        let mut still_active = Active::default();
        for p in &self.presets {
            if !self.active_presets.uses(p)
                || p.agent.as_ref().is_some_and(|a| {
                    self.active_presets.global.is_some()
                        || (!agents.iter().any(|item| item.name == *a)
                            && inventory.scope(Some(a)).is_empty())
                })
            {
                continue;
            }
            if inventory.plan(p).is_ok_and(|plan| plan.is_empty())
                && (p.looks.is_empty()
                    || !collection::unique(inventory.scope(p.agent.as_deref()))
                        .and_then(|dirs| crate::skin_settings::edited(&dirs, &p.looks))
                        .unwrap_or(false))
            {
                still_active.select(p);
            }
        }
        if still_active == self.active_presets {
            return false;
        }
        self.active_presets = still_active;
        true
    }

    /// Keep a failed settings write from leaving the folders and the bar
    /// describing different presets. The caller retains the old undo on error.
    pub fn switch_to(
        &mut self,
        i: usize,
        inventory: &Inventory,
        save: impl FnOnce(&Self) -> Result<()>,
    ) -> Result<(Moves, Active, crate::skin_settings::Changes)> {
        let p = self.presets.get(i).context("Preset unavailable")?;
        let plan = inventory.plan(p)?;
        for (src,dest) in &plan {
            if collection::active(dest) {crate::wardrobe::ensure_allowed(self,src)?;}
        }
        let paths = collection::unique(inventory.scope(p.agent.as_deref()))?;
        let changes = crate::skin_settings::Changes::prepare(&paths, &p.looks)?;
        changes.apply()?;
        let undo = match collection::commit(&plan) {
            Ok(undo) => undo,
            Err(e) => {
                changes.revert()?;
                return Err(e);
            }
        };
        let prev = self.active_presets.clone();
        self.active_presets.select(p);
        if let Err(e) = save(self) {
            self.active_presets = prev;
            collection::commit(&undo)
                .context("Could not undo a failed preset switch. Refresh the library")?;
            changes.revert()?;
            return Err(e.context("Could not save preset choice. Changes reverted"));
        }
        Ok((undo, prev, changes))
    }

    pub fn try_edit(&mut self, change: impl FnOnce(&mut Self)) -> Result<()> {
        let mut next = self.clone();
        change(&mut next);
        next.save()?;
        *self = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path};

    fn preset(scope: Option<&str>, name: &str, mods: &[&str]) -> Preset {
        Preset {
            looks: Default::default(),
            name: name.into(),
            agent: scope.map(str::to_owned),
            enabled: mods.iter().map(|s| s.to_string()).collect(),
            accent: 0,
        }
    }

    fn settings() -> Settings {
        let mut settings = Settings::default();
        settings.presets = vec![
            preset(None, "Day", &["jane/short", "lucy/red"]),
            preset(Some("Jane"), "Day", &["jane/long"]),
            preset(Some("Lucy"), "Day", &["lucy/red"]),
            preset(Some("Jane"), "Off", &[]),
        ];
        settings.assign_colors();
        settings
    }

    fn roster() -> Vec<Agent> {
        ["Jane", "Lucy"]
            .into_iter()
            .map(|s| Agent {
                name: s.into(),
                count: 1,
                id: 1,
            })
            .collect()
    }
    fn inventory(root: &Path) -> Inventory {
        let folders = fs::read_dir(root)
            .unwrap()
            .flat_map(|d| {
                fs::read_dir(d.unwrap().path())
                    .unwrap()
                    .map(|d| d.unwrap().path())
            })
            .collect();
        Inventory {
            folders,
            legacy: Default::default(),
        }
    }
    fn fixture() -> Result<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        for p in ["Jane/Short", "Jane/DISABLED_Long", "Lucy/Red"] {
            fs::create_dir_all(dir.path().join(p))?;
        }
        Ok(dir)
    }

    #[test]
    fn settings_and_folder_switch_rollback_together() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("Mods");
        for name in ["Short", "DISABLED_Long"] {
            let d = root.join("Jane").join(name);
            fs::create_dir_all(&d)?;
            fs::write(
                d.join("skin.ini"),
                "[Constants]\nglobal persist $look=1\n[KeyA]\nkey=K\n",
            )?;
        }
        let inv = inventory(&root);
        let mut p = Preset::save(
            "Switch".into(),
            Some("Jane".into()),
            inv.scope(Some("Jane")),
        )?;
        p.enabled = ["jane/long".to_owned()].into();
        p.looks.get_mut("jane/long").unwrap().shortcuts[0].value = "X".into();
        let mut settings = Settings::default();
        settings.presets.push(p);
        assert!(
            settings
                .switch_to(0, &inv, |_| anyhow::bail!("disk full"))
                .is_err()
        );
        let off = root.join("Jane/DISABLED_Long");
        assert!(!off.join(crate::skin_settings::HELPER).exists());
        assert!(fs::read_to_string(off.join("skin.ini"))?.contains("key=K"));
        let (undo, _, tx) = settings.switch_to(0, &inv, |_| Ok(()))?;
        assert!(fs::read_to_string(root.join("Jane/Long/skin.ini"))?.contains("key=X"));
        assert!(!settings.reconcile(&inventory(&root), &roster()));
        tx.restore(&undo)?;
        assert!(fs::read_to_string(off.join("skin.ini"))?.contains("key=K"));
        Ok(())
    }
    #[test]
    fn old_presets_get_stable_distinct_colors_and_do_not_auto_activate() -> Result<()> {
        let mut s: Settings = serde_json::from_str(
            r#"{"presets":[
            {"name":"My preset","agent":null,"enabled":["jane/short","lucy/red"]},
            {"name":"Jane","agent":"Jane","enabled":["jane/short"],"accent":1}]}"#,
        )?;
        s.assign_colors();
        let colors: Vec<_> = s.presets.iter().map(|p| p.accent).collect();
        assert_eq!(colors, [COLORS[0].1, COLORS[1].1]);
        s.assign_colors();
        let dir = fixture()?;
        assert!(!s.reconcile(&inventory(dir.path()), &roster()));
        assert!(s.current_preset("Jane").is_none());
        s.presets[0].accent = COLORS[5].1;
        s.active_presets.select(&s.presets[0]);
        let mut restored: Settings = serde_json::from_slice(&serde_json::to_vec(&s)?)?;
        restored.assign_colors();
        assert!(!restored.reconcile(&inventory(dir.path()), &roster()));
        assert_eq!(restored.current_preset("Jane"), Some(0));
        assert_eq!(restored.current_preset("Lucy"), Some(0));
        assert_eq!(restored.presets[0].accent, COLORS[5].1);
        assert_eq!(restored.presets[1].accent, colors[1]);
        Ok(())
    }

    #[test]
    fn scopes_are_distinct_and_global_replaces_all_characters() {
        let mut s = settings();
        s.active_presets.select(&s.presets[1]);
        s.active_presets.select(&s.presets[2]);
        assert_eq!(s.current_preset("Jane"), Some(1));
        assert_eq!(s.current_preset("Lucy"), Some(2));
        assert_eq!(s.current_preset("Anby"), None);
        assert!(s.active_presets.edited("Jane"));
        assert!(!s.active_presets.edited("Anby"));
        assert_eq!(s.current_preset("Jane"), None);
        assert_eq!(s.current_preset("Lucy"), Some(2));
        s.active_presets.select(&s.presets[0]);
        assert!(s.active_presets.characters.is_empty());
        assert_eq!(s.current_preset("Anby"), Some(0));
        assert!(s.active_presets.edited("Anby"));
        assert!(s.active_presets.is_empty());
        s.active_presets.select(&s.presets[0]);
        s.active_presets.select(&s.presets[1]);
        assert_eq!(s.current_preset("Lucy"), None);
        assert_eq!(s.current_preset("Jane"), Some(1));
        s.presets.remove(0);
        assert_eq!(s.current_preset("Jane"), Some(0));
    }

    #[test]
    fn preview_switch_and_undo_respect_the_original_scope() -> Result<()> {
        let d = fixture()?;
        let root = d.path();
        let mut s = settings();
        let inv = inventory(root);
        let before = inv.preview(Some("Jane"))?;
        assert_eq!(
            before.summary(&s.presets[1]),
            ("1 to enable   ·   1 to disable".into(), true)
        );
        let (undo, _, _) = s.switch_to(0, &inv, |_| Ok(()))?;
        assert!(undo.is_empty());
        assert_eq!(s.active_index(None), Some(0));
        let (undo, prev, _) = s.switch_to(1, &inv, |_| Ok(()))?;
        assert_eq!(undo.len(), 2);
        assert!(root.join("Jane/Long").exists() && root.join("Lucy/Red").exists());
        assert_eq!(s.active_index(None), None);
        assert!(!s.reconcile(&inventory(root), &roster()));
        collection::commit(&undo)?;
        s.active_presets = prev;
        assert!(!s.reconcile(&inventory(root), &roster()));
        assert_eq!(s.active_index(None), Some(0));
        assert!(root.join("Jane/Short").exists());
        Ok(())
    }

    #[test]
    fn failed_save_or_missing_member_does_not_change_folders_or_selection() -> Result<()> {
        let d = fixture()?;
        let root = d.path();
        let mut s = settings();
        s.active_presets.select(&s.presets[0]);
        assert!(
            s.switch_to(1, &inventory(root), |_| anyhow::bail!("disk full"))
                .is_err()
        );
        assert!(root.join("Jane/Short").exists() && root.join("Jane/DISABLED_Long").exists());
        assert_eq!(s.active_index(None), Some(0));
        s.presets[1].enabled.insert("jane/missing".into());
        let inv = inventory(root);
        assert!(!inv.preview(Some("Jane"))?.summary(&s.presets[1]).1);
        assert!(s.switch_to(1, &inv, |_| panic!("never saved")).is_err());
        assert!(root.join("Jane/Short").exists());
        assert_eq!(s.active_index(None), Some(0));
        Ok(())
    }

    #[test]
    fn external_change_clears_only_the_affected_scope_and_never_reattaches() -> Result<()> {
        let d = fixture()?;
        let root = d.path();
        let mut s = settings();
        s.switch_to(3, &inventory(root), |_| Ok(()))?;
        s.switch_to(2, &inventory(root), |_| Ok(()))?;
        assert!(!s.reconcile(&inventory(root), &roster()));
        fs::rename(root.join("Jane/DISABLED_Short"), root.join("Jane/Short"))?;
        assert!(s.reconcile(&inventory(root), &roster()));
        assert_eq!(s.current_preset("Jane"), None);
        assert_eq!(s.current_preset("Lucy"), Some(2));
        fs::rename(root.join("Jane/Short"), root.join("Jane/DISABLED_Short"))?;
        assert!(!s.reconcile(&inventory(root), &roster()));
        assert_eq!(s.current_preset("Jane"), None);
        s.presets.remove(2);
        assert!(s.reconcile(&inventory(root), &roster()));
        assert!(s.active_presets.is_empty());
        Ok(())
    }

    #[test]
    fn legacy_scopes_and_duplicates_are_checked_before_writes() -> Result<()> {
        let d = fixture()?;
        let root = d.path();
        let legacy = root.join("Others/Hud");
        fs::create_dir_all(&legacy)?;
        let mut inv = inventory(root);
        inv.legacy.insert(legacy.clone(), "UI");
        assert_eq!(inv.scope(Some("UI")), [legacy]);
        assert!(inv.scope(Some("others")).is_empty());
        assert_eq!(inv.scope(None).len(), 4);
        fs::create_dir(root.join("Jane/DISABLED_Short"))?;
        let inv = inventory(root);
        assert!(inv.preview(Some("Jane")).is_err());
        assert!(inv.plan(&settings().presets[1]).is_err());
        assert!(inv.plan(&settings().presets[2])?.is_empty());
        Ok(())
    }
}
