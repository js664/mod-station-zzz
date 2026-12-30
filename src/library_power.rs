//! Library-wide power control. Only live inventory paths ever reach commit().
use super::*;
use anyhow::{Context as _, Result, ensure};
use collection::{Moves, Settings};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::PathBuf};

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Snapshot {
    enabled: BTreeSet<String>,
    presets: presets::Active,
}
#[derive(PartialEq, Eq)]
pub(crate) struct Review {
    current: Snapshot,
    previous: Option<Snapshot>,
    off: Moves,
    restore: Moves,
    missing: usize,
}
impl Review {
    fn read(settings: &Settings, paths: Vec<PathBuf>) -> Result<Self> {
        let dirs = collection::unique(paths)?;
        let previous = settings.disabled_setup.clone();
        let mut current = Snapshot {
            enabled: BTreeSet::new(),
            presets: settings.active_presets.clone(),
        };
        let mut off = Moves::new();
        let mut restore = Moves::new();
        for (k, p) in &dirs {
            let on = collection::active(p);
            if on {
                current.enabled.insert(k.clone());
                off.push((p.clone(), collection::opposite(p)?));
            }
            if previous
                .as_ref()
                .is_some_and(|s| s.enabled.contains(k) != on)
            {
                restore.push((p.clone(), collection::opposite(p)?));
            }
        }
        let missing = previous.as_ref().map_or(0, |s| {
            s.enabled.iter().filter(|k| !dirs.contains_key(*k)).count()
        });
        restore.sort_by_key(|(p, _)| !collection::active(p));
        Ok(Self {
            current,
            previous,
            off,
            restore,
            missing,
        })
    }
    fn apply(
        &self,
        settings: &mut Settings,
        restore: bool,
        save: impl FnOnce(&Settings) -> Result<()>,
    ) -> Result<()> {
        let mut next = settings.clone();
        let plan = if restore {
            let prev = self.previous.as_ref().context("No saved setup")?;
            for (src,dest) in &self.restore {
                if collection::active(dest) {crate::wardrobe::ensure_allowed(settings,src)?;}
            }
            next.active_presets = prev.presets.clone();
            next.disabled_setup = None;
            &self.restore
        } else {
            ensure!(!self.off.is_empty(), "All mods are already disabled");
            next.active_presets = Default::default();
            next.disabled_setup = Some(self.current.clone());
            &self.off
        };
        let undo = collection::commit(plan)?;
        if let Err(e) = save(&next) {
            collection::commit(&undo).context("Could not roll back. Refresh the library")?;
            return Err(e.context("Could not save your setup. Changes reverted"));
        }
        *settings = next;
        Ok(())
    }
}

impl Ui {
    pub(super) fn power_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let restore = self.tools.settings.disabled_setup.is_some();
        let color = if restore { accent() } else { DIM };
        row()
            .id("library-power")
            .mx_2()
            .px_3()
            .flex_none()
            .h(px(32.))
            .gap_2()
            .rounded_full()
            .cursor_pointer()
            .bg(rgb(if restore { 0x2b2b2e } else { SIDE }))
            .hover(|v| v.bg(rgb(0x363639)))
            .active(|v| v.opacity(0.75))
            .child(icon(if restore { "\u{e7a7}" } else { "\u{e7e8}" }).text_color(rgb(color)))
            .child(
                text(
                    if restore {
                        "Restore mods"
                    } else {
                        "Disable all mods"
                    },
                    13.,
                    color,
                )
                .font_weight(FontWeight::SEMIBOLD)
                .flex_1(),
            )
            .child(icon("\u{e76c}").text_color(rgb(DIM)).text_size(px(11.)))
            .on_click(cx.listener(|s, _, _, cx| s.review_power(cx)))
    }
    fn review_power(&mut self, cx: &mut Context<Self>) {
        if self.preset_locked() {
            return;
        }
        self.field = Field::None;
        self.capture = None;
        self.portrait.hide();
        self.preset_bar.close();
        self.preset_bar.clear_notice();
        self.tools.menu = None;
        self.tools.typing = false;
        self.library_flyout = None;
        self.tools.power = None;
        match collection::folders().and_then(|p| Review::read(&self.tools.settings, p)) {
            Ok(r) if r.off.is_empty() && r.previous.is_none() => {
                self.preset_notice("All mods are already disabled".into(), false, cx)
            }
            Ok(r) => self.tools.power = Some(r),
            Err(e) => self.preset_notice(e.to_string(), true, cx),
        }
        cx.notify();
    }
    fn set_power(&mut self, restore: bool, cx: &mut Context<Self>) {
        let Some(review) = self.tools.power.take() else {
            return;
        };
        let result = (|| -> Result<()> {
            ensure!(!self.preset_locked(), "Finish the current operation first");
            ensure!(
                review == Review::read(&self.tools.settings, collection::folders()?)?,
                "Your library changed. Review it again"
            );
            let plan = if restore {
                &review.restore
            } else {
                &review.off
            };
            ensure!(
                !queue::overlaps(plan, self.active.as_ref()),
                "Wait for the current mod update to finish"
            );
            review.apply(&mut self.tools.settings, restore, Settings::save)
        })();
        if let Err(e) = result {
            self.preset_notice(e.to_string(), true, cx);
        } else {
            self.undo = None;
            self.confirm = false;
            self.exit_selection();
            self.refresh();
            if self.viewing_enabled() { self.scan_folder(cx); }
            self.sync_after_preset(cx);
            self.reload_preset_preview(cx);
            self.tools.scanned = false;
            self.tools.scan = Default::default();
            self.tools.note.clear();
            let msg = if restore {
                "Setup restored · Press F10 in ZZZ"
            } else {
                "All mods disabled · Press F10 in ZZZ"
            };
            self.say(msg, false);
            self.preset_notice(msg.into(), false, cx);
            self.chime(true);
        }
        cx.notify();
    }
    pub(super) fn power_dialog(&self, cx: &mut Context<Self>) -> Div {
        let r = self.tools.power.as_ref().unwrap();
        let restore = r.previous.is_some();
        let count = r.off.len();
        let on = r
            .restore
            .iter()
            .filter(|(p, _)| !collection::active(p))
            .count();
        let off = r.restore.len() - on;
        let summary = if restore {
            format!("{on} to enable    ·    {off} to disable")
        } else {
            format!("{count} enabled across all characters and Other")
        };
        let mut actions = row()
            .gap_2()
            .child(
                btn("power-cancel")
                    .child("Cancel")
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.tools.power = None;
                        cx.notify()
                    })),
            )
            .child(div().flex_1());
        if count > 0 {
            actions = actions.child(
                control(
                    "confirm-off",
                    if restore { Face::Black } else { Face::Accent },
                )
                .child("Disable all mods")
                .on_click(cx.listener(|s, _, _, cx| s.set_power(false, cx))),
            );
        }
        if restore {
            actions = actions.child(
                primary("confirm-restore")
                    .child(if r.missing > 0 {
                        "Restore available"
                    } else {
                        "Restore mods"
                    })
                    .on_click(cx.listener(|s, _, _, cx| s.set_power(true, cx))),
            );
        }
        preferences::modal().child(
            preferences::panel(460.)
                .child(skin::tab("Library"))
                .child(row().justify_center().child(text(
                    if restore {
                        "Restore your previous setup?"
                    } else {
                        "Disable all mods?"
                    },
                    21.,
                    WHITE,
                ).not_italic()))
                .child(text(summary, 14., accent()).font_weight(FontWeight::BOLD))
                .child(text(
                    if restore {
                        "Returns mod switches to their state before you disabled them."
                    } else {
                        "Your files, settings and saved presets stay in place."
                    },
                    13.,
                    WHITE,
                ))
                .when(!restore, |v| {
                    v.child(text(
                        "Use Restore mods in Tools, even after restarting.",
                        13.,
                        DIM,
                    ))
                })
                .when(r.missing > 0, |v| {
                    v.child(text(
                        format!(
                            "{} missing. Restoring will skip them and clear this backup.",
                            r.missing
                        ),
                        13.,
                        0xffb080,
                    ))
                })
                .when(restore && count > 0, |v| {
                    v.child(text(
                        "Disable all mods replaces the backup with the current setup.",
                        13.,
                        DIM,
                    ))
                })
                .child(actions),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{PathBuf, Result, Review, Settings, Snapshot, collection, fs};
    fn dirs(root: &std::path::Path, names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(|n| root.join(n)).collect()
    }
    #[test]
    fn restores_only_previous_mods_and_preset_after_restart() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path();
        let paths = dirs(root, &["Wise/Coat", "Wise/DISABLED_Hat", "Other/HUD"]);
        for p in &paths {
            fs::create_dir_all(p)?;
        }
        fs::write(paths[0].join("user.ini"), "saved=1")?;
        let mut s = Settings::default();
        let preset = collection::Preset {
            name: "Main".into(),
            agent: None,
            accent: 0,
            looks: Default::default(),
            enabled: ["wise/coat".into(), "other/hud".into()].into(),
        };
        s.active_presets.select(&preset);
        s.presets.push(preset);
        let before = Review::read(&s, paths.clone())?;
        let file = root.join("collection.json");
        before.apply(&mut s, false, |st| {
            Ok(fs::write(&file, serde_json::to_vec(st)?)?)
        })?;
        let mut s: Settings = serde_json::from_slice(&fs::read(file)?)?;
        assert!(s.active_presets.is_empty());
        let disabled = dirs(
            root,
            &[
                "Wise/DISABLED_Coat",
                "Wise/DISABLED_Hat",
                "Other/DISABLED_HUD",
            ],
        );
        assert!(disabled.iter().all(|p| p.is_dir()));
        let r = Review::read(&s, disabled)?;
        assert_eq!(r.restore.len(), 2);
        r.apply(&mut s, true, |_| Ok(()))?;
        assert!(s.disabled_setup.is_none() && s.active_presets.uses(&s.presets[0]));
        assert!(paths.iter().all(|p| p.is_dir()));
        assert_eq!(fs::read_to_string(paths[0].join("user.ini"))?, "saved=1");
        Ok(())
    }
    #[test]
    fn rolls_back_both_directions_on_save_error() -> Result<()> {
        let d = tempfile::tempdir()?;
        let paths = dirs(d.path(), &["Test/A", "Test/B"]);
        for p in &paths {
            fs::create_dir_all(p)?;
        }
        let mut s = Settings::default();
        let r = Review::read(&s, paths.clone())?;
        assert!(
            r.apply(&mut s, false, |_| anyhow::bail!("disk full"))
                .is_err()
        );
        assert!(paths.iter().all(|p| p.is_dir()) && s.disabled_setup.is_none());
        r.apply(&mut s, false, |_| Ok(()))?;
        let off = dirs(d.path(), &["Test/DISABLED_A", "Test/DISABLED_B"]);
        let r = Review::read(&s, off.clone())?;
        assert!(
            r.apply(&mut s, true, |_| anyhow::bail!("disk full"))
                .is_err()
        );
        assert!(off.iter().all(|p| p.is_dir()) && s.disabled_setup.is_some());
        Ok(())
    }
    #[test]
    fn detects_missing_and_conflicting_folders_before_restore() -> Result<()> {
        let d = tempfile::tempdir()?;
        let mut s = Settings::default();
        let paths = dirs(d.path(), &["Wise/Coat", "Wise/DISABLED_Coat"]);
        assert!(Review::read(&s, paths).is_err());
        s.disabled_setup = Some(Snapshot {
            enabled: ["wise/gone".into(), "wise/coat".into()].into(),
            presets: Default::default(),
        });
        let r = Review::read(&s, dirs(d.path(), &["Wise/DISABLED_Coat", "Other/New"]))?;
        assert_eq!(r.missing, 1);
        assert_eq!(r.restore.len(), 2);
        assert_eq!(r.off.len(), 1);
        Ok(())
    }
}
