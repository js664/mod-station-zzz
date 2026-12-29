//! Sidebar order is independent of mod cards and the user's saved section order.
use super::{
    Agent, Context, DARK, DIM, Div, FontWeight, Stateful, Ui, WHITE, accent, accent_light, btn,
    col, icon, polish, primary, root, row, text,
};
use gpui::{prelude::*, px, rgb};
use std::{
    collections::BTreeMap,
    fs,
    os::windows::fs::MetadataExt,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Default)]
pub(super) struct Refresh {
    pub dirty: bool,
    scanning: bool,
}

impl Refresh {
    pub(super) fn new() -> Self {
        Self {
            dirty: true,
            scanning: false,
        }
    }
}
fn visit(dir: &Path, now: SystemTime, newest: &mut SystemTime) {
    let Ok(items) = fs::read_dir(dir) else { return };
    for item in items.flatten() {
        let Ok(meta) = item.metadata() else { continue };
        if meta.file_attributes() & 0x400 != 0 {
            continue;
        }
        let path = item.path();
        if meta.is_dir() {
            if !item.file_name().to_string_lossy().starts_with('.') {
                visit(&path, now, newest);
            }
            continue;
        }
        let name = item.file_name().to_string_lossy().to_ascii_lowercase();
        let data = matches!(
            name.rsplit_once('.').map(|(_, e)| e),
            Some("ini" | "ib" | "buf" | "dds" | "hlsl" | "vb")
        );
        if meta.is_file()
            && (data || name == ".modmanager.json")
            && let Ok(t) = meta.modified()
            && t <= now
        {
            *newest = (*newest).max(t);
        }
    }
}

// Directory writes cover install, remove, update, preset and toggle operations.
// A nested shortcut edit or repair can change only a single INI or asset.
// Ignore cached thumbnails, log files and future-dated archive members.
fn scan(base: &Path) -> BTreeMap<String, SystemTime> {
    let mut found = BTreeMap::new();
    let Ok(chars) = fs::read_dir(base) else {
        return found;
    };
    let now = SystemTime::now();
    for dir in chars.flatten() {
        let name = dir.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.to_ascii_lowercase().starts_with("disabled") {
            continue;
        }
        let Ok(meta) = dir.metadata() else { continue };
        if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 {
            continue;
        }
        let mut newest = meta
            .modified()
            .ok()
            .filter(|v| *v <= now)
            .unwrap_or(UNIX_EPOCH);
        visit(&dir.path(), now, &mut newest);
        found.insert(name, newest);
    }
    found
}

fn sort_selected(
    settings: &super::collection::Settings,
    agents: &mut [Agent],
    selected: usize,
) -> usize {
    let Some(active) = agents.get(selected).map(|a| a.name.clone()) else {
        return 0;
    };
    settings.order(agents);
    agents.iter().position(|a| a.name == active).unwrap_or(0)
}

impl Ui {
    fn reorder_characters(&mut self) {
        let index = sort_selected(&self.tools.settings, &mut self.agents, self.selected);
        if index != self.selected {
            self.selected = index;
            self.reveal_agent();
        }
        self.portrait.hide();
    }
    fn choose_character_order(&mut self, recent: bool, cx: &mut Context<Self>) {
        if self.tools.settings.recent_characters == recent {
            return;
        }
        self.tools.settings.recent_characters = recent;
        self.character_refresh.dirty = recent;
        self.reorder_characters();
        self.save_tools();
        self.chime(false);
        cx.notify();
    }

    pub(super) fn changed_character(&mut self) {
        self.changed_agent(self.agent().name.clone())
    }
    pub(super) fn changed_agent(&mut self, name: String) {
        if !self.tools.settings.recent_characters {
            return;
        }
        self.tools
            .settings
            .changed_at
            .insert(name, SystemTime::now());
        self.reorder_characters();
        if self.character_refresh.scanning {
            self.character_refresh.dirty = true;
        }
    }

    pub(super) fn sync_character_order(&mut self, cx: &mut Context<Self>) {
        if !self.tools.settings.recent_characters
            || self.character_refresh.scanning
            || !self.character_refresh.dirty
        {
            return;
        }
        self.character_refresh.dirty = false;
        self.character_refresh.scanning = true;
        cx.spawn(async move |this, cx| {
            let updates = cx
                .background_executor()
                .spawn(async move { scan(&root()) })
                .await;
            let _ = this.update(cx, |ui, cx| {
                ui.character_refresh.scanning = false;
                // Never let an earlier background scan undo a newer toggle.
                if !ui.character_refresh.dirty
                    && ui.tools.settings.recent_characters
                    && ui.tools.settings.changed_at != updates
                {
                    ui.tools.settings.changed_at = updates;
                    ui.reorder_characters();
                }
                cx.notify()
            });
        })
        .detach();
    }

    pub(super) fn order_chip(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let recent = self.tools.settings.recent_characters;
        row()
            .id("sort-characters")
            .flex_none()
            .h(px(21.))
            .px_2()
            .mr_1()
            .gap_1()
            .rounded_full()
            .border_1()
            .cursor_pointer()
            .border_color(rgb(if recent { accent() } else { 0x414247 }))
            .bg(rgb(if recent { accent() } else { 0x202126 }))
            .text_color(rgb(if recent { DARK } else { WHITE }))
            .hover(move |d| d.bg(rgb(if recent { accent_light() } else { 0x3c3e43 })))
            .child(icon(if recent { "\u{e823}" } else { "\u{e8cb}" }).text_size(px(11.)))
            .child(
                text(
                    if recent { "Recent" } else { "Default" },
                    11.,
                    if recent { DARK } else { WHITE },
                )
                .font_weight(FontWeight::BOLD),
            )
            .tooltip(move |_, cx| {
                cx.new(|_| {
                    polish::Tip(if recent {
                        "Use default character order"
                    } else {
                        "Sort by recently changed mods"
                    })
                })
                .into()
            })
            .on_click(cx.listener(move |s, _, _, cx| {
                cx.stop_propagation();
                s.choose_character_order(!recent, cx);
            }))
    }

    pub(super) fn character_sort_preferences(&self, cx: &mut Context<Self>) -> Div {
        let recent = self.tools.settings.recent_characters;
        let option = |id, active| if active { primary(id) } else { btn(id) };
        row()
            .gap_2()
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(text("Character order", 15., WHITE).font_weight(FontWeight::BOLD))
                    .child(text(
                        "Recent puts the latest mod changes first. Pins stay separate.",
                        12.,
                        DIM,
                    )),
            )
            .child(
                option("order-default", !recent)
                    .child("Default")
                    .on_click(cx.listener(|s, _, _, cx| s.choose_character_order(false, cx))),
            )
            .child(
                option("order-recent", recent)
                    .child("Recently changed")
                    .on_click(cx.listener(|s, _, _, cx| s.choose_character_order(true, cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collection::Settings;
    use std::{fs::File, time::Duration};
    fn stamp(n: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(n)
    }
    #[test]
    fn track_nested_edits_and_ignore_posters_or_future_archive_timestamps() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("Jane Doe");
        let p = root.join("DISABLED_Mod/nested");
        fs::create_dir_all(&p).unwrap();
        let now = SystemTime::now();
        std::thread::sleep(Duration::from_millis(6));
        let path = p.join("outfit.INI");
        fs::write(&path, "[Constants]").unwrap();
        let newest = path.metadata().unwrap().modified().unwrap();
        assert!(newest >= now);
        File::create(p.join("preview.webp")).unwrap();
        File::create(p.join("report.txt")).unwrap();
        File::create(p.join("future.dds"))
            .unwrap()
            .set_modified(now + Duration::from_secs(3600))
            .unwrap();
        assert_eq!(scan(t.path())["Jane Doe"], newest);
        fs::rename(root.join("DISABLED_Mod"), root.join("Mod")).unwrap();
        let changed = root.metadata().unwrap().modified().unwrap().max(newest);
        assert_eq!(scan(t.path())["Jane Doe"], changed);
    }
    #[test]
    fn default_recent_and_reset_keep_the_same_selection_pins_groups_and_ties() {
        let mut opts = Settings::default();
        opts.agents.insert("Belle".into());
        opts.changed_at = BTreeMap::from([
            ("Anby".into(), stamp(10)),
            ("Jane".into(), stamp(20)),
            ("Lucy".into(), stamp(20)),
            ("Ellen".into(), stamp(40)),
        ]);
        let mut agents = [
            ("Belle", 1, 1),
            ("UI", 30395, 2),
            ("Anby", 2, 3),
            ("Jane", 3, 1),
            ("Lucy", 4, 1),
            ("Ellen", 5, 0),
        ]
        .map(|(name, id, count)| Agent {
            name: name.into(),
            id,
            count,
        });
        let names = |v: &[Agent]| {
            v.iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(",")
        };
        let pick = sort_selected(&opts, &mut agents, 2);
        assert_eq!(names(&agents), "Belle,UI,Anby,Jane,Lucy,Ellen");
        opts.recent_characters = true;
        let pick = sort_selected(&opts, &mut agents, pick);
        assert_eq!(names(&agents), "Belle,UI,Jane,Lucy,Anby,Ellen");
        assert_eq!(agents[pick].name, "Anby");
        opts.groups = vec![2, 0, 1];
        opts.changed_at.insert("Anby".into(), stamp(30));
        let pick = sort_selected(&opts, &mut agents, pick);
        assert_eq!(names(&agents), "Anby,Jane,Lucy,Ellen,Belle,UI");
        assert_eq!(agents[pick].name, "Anby");
        let json = serde_json::to_string(&opts).unwrap();
        let read: Settings = serde_json::from_str(&json).unwrap();
        assert!(read.recent_characters && read.changed_at.is_empty());
    }
}
