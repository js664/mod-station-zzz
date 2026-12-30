use super::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
struct Pair {
    agent: String,
    left: String,
    right: String,
    left_name: String,
    right_name: String,
    reason: String,
    unseen: bool,
}
#[derive(Default)]
pub(super) struct Alerts {
    pub dirty: bool,
    scanning: bool,
    pairs: Vec<Pair>,
    pub open: bool,
    pub finished: Option<(String, String, u64)>,
}
fn title(dir: &Path) -> String {
    let metadata = fs::read(dir.join(".modmanager.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    metadata
        .as_ref()
        .and_then(|v| v["source"]["modName"].as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            dir.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        })
}
fn scan() -> anyhow::Result<(Vec<Pair>, usize)> {
    let mut groups = BTreeMap::<String, (String, Vec<PathBuf>)>::new();
    let legacy: BTreeMap<_, _> = categories::legacy_dirs().into_iter().collect();
    for dir in collection::folders()? {
        if collection::active(&dir) {
            let agent = legacy
                .get(&dir)
                .map(|name| name.to_string())
                .unwrap_or_else(|| {
                    dir.parent()
                        .unwrap()
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned()
                });
            let agent = if !other::character(&agent) {
                other::walk_proxy(&dir).map(str::to_owned).unwrap_or(agent)
            } else {
                agent
            };
            let (_, paths) = groups
                .entry(agent.to_lowercase())
                .or_insert_with(|| (agent, vec![]));
            paths.push(dir)
        }
    }
    let mut out = vec![];
    let mut skipped = 0;
    for (agent, paths) in groups.into_values() {
        if paths.len() < 2 {
            continue;
        }
        let (pairs, missed) = repair::active_overlaps(&paths);
        skipped += missed;
        let mut names = BTreeMap::new();
        for (i, j, reason) in pairs {
            out.push(Pair {
                agent: agent.clone(),
                left: collection::key(&paths[i]),
                right: collection::key(&paths[j]),
                left_name: names.entry(i).or_insert_with(|| title(&paths[i])).clone(),
                right_name: names.entry(j).or_insert_with(|| title(&paths[j])).clone(),
                reason,
                unseen: true,
            })
        }
    }
    Ok((out, skipped))
}
impl Alerts {
    pub fn new() -> Self {
        Self {
            dirty: true,
            ..Default::default()
        }
    }
    fn replace(&mut self, mut pairs: Vec<Pair>) {
        // A dismissed pair stays dismissed through renames and rechecks, until resolved.
        let previous: BTreeMap<_, _> = self
            .pairs
            .drain(..)
            .map(|p| ((p.left, p.right), p.unseen))
            .collect();
        for p in &mut pairs {
            p.unseen = !self.open
                && previous
                    .get(&(p.left.clone(), p.right.clone()))
                    .copied()
                    .unwrap_or(true);
        }
        if pairs.is_empty() {
            self.open = false;
        }
        self.pairs = pairs;
    }
    fn show(&mut self) {
        self.open = !self.pairs.is_empty();
        for p in &mut self.pairs {
            p.unseen = false;
        }
    }
}
impl Ui {
    pub fn toggle_warnings(&mut self, cx: &mut Context<Self>) {
        let t = &mut self.tools.settings;
        t.mute_conflicts = !t.mute_conflicts;
        self.motion.flip(usize::MAX - 4, !t.mute_conflicts);
        self.alerts.dirty = true;
        self.alerts.open = false;
        self.save_tools();
        cx.notify()
    }
    pub fn sync_alerts(&mut self, cx: &mut Context<Self>) {
        if self.tools.settings.mute_conflicts {
            self.alerts.pairs.clear();
            self.alerts.open = false;
            self.alerts.dirty = false;
            return;
        }
        // Coalesce rapid toggles. A mutation during a scan requests one fresh pass.
        if self.alerts.scanning {
            return;
        }
        if self.alerts.dirty {
            self.alerts.dirty = false;
            self.alerts.scanning = true;
            cx.spawn(async move |this, cx| {
                let result = cx.background_executor().spawn(async move { scan() }).await;
                let _ = this.update(cx, |s, cx| {
                    s.alerts.scanning = false;
                    cx.notify();
                    if s.alerts.dirty || s.tools.settings.mute_conflicts {
                        return;
                    }
                    match result {
                        Ok((pairs, skipped)) => {
                            s.alerts.replace(pairs);
                            if skipped != 0 {
                                let noun = if skipped == 1 { "mod" } else { "mods" };
                                s.say(format!("Conflict check skipped {skipped} unreadable {noun}. Refresh to retry."), true);
                            }
                        }
                        Err(_) => {
                            s.alerts.replace(vec![]);
                            s.say("Could not check for mod conflicts. Refresh to retry.", true);
                        }
                    }
                });
            })
            .detach();
            return;
        }
        if self.alerts.pairs.iter().any(|p| p.unseen)
            && !self.app_update.open
            && !self.prefs
            && !self.check.busy
            && !self.storage.deleting
            && self.tools.bulk.stop.is_none()
            && !self.tools.typing
            && !self.preset_bar.is_open()
            && !self.picks.active
            && self.tools.menu.is_none()
            && self.cover_editor.is_none()
            && self.capture.is_none()
            && !self.gallery.full
        {
            self.alerts.show();
        }
    }
    pub fn alert_reminder(&self, cx: &mut Context<Self>) -> Div {
        let n = self.alerts.pairs.len();
        let mut line = col().flex_none();
        if n > 0 {
            line = line.child(
                action("review-conflicts", "warn", 0xff8a30)
                    .h(px(30.))
                    .mx_3()
                    .text_size(px(13.))
                    .text_color(rgb(0xffbb87))
                    .child(if n == 1 {
                        "1 possible conflict".into()
                    } else {
                        format!("{n} possible conflicts")
                    })
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.alerts.show();
                        cx.notify()
                    })),
            )
        }
        line
    }
    pub fn has_conflict(&self, m: &Item) -> bool {
        if !m.enabled || self.alerts.pairs.is_empty() {
            return false;
        }
        let k = collection::key(&m.path);
        self.alerts
            .pairs
            .iter()
            .any(|p| p.left == k || p.right == k)
    }
    fn conflict_dialog(&self, cx: &mut Context<Self>) -> Div {
        let mut list = col()
            .id("pairs")
            .gap_2()
            .max_h(px(216.))
            .overflow_y_scroll();
        let name = |key: &str, fallback: &str| {
            self.tools
                .settings
                .names
                .get(key)
                .cloned()
                .unwrap_or_else(|| fallback.to_owned())
        };
        for (i, p) in self.alerts.pairs.iter().enumerate() {
            let agent = p.agent.clone();
            list =
                list.child(
                    row()
                        .gap_2()
                        .p_3()
                        .flex_none()
                        .rounded(px(11.))
                        .bg(rgb(PANEL))
                        .child(
                            col()
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .child(
                                    text(format!("{}  ·  {}", agent, p.reason), 12., 0xffb676)
                                        .truncate(),
                                )
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .text_color(rgb(WHITE))
                                        .font_weight(FontWeight::BOLD)
                                        .child(format!(
                                            "{}  +  {}",
                                            name(&p.left, &p.left_name),
                                            name(&p.right, &p.right_name)
                                        )),
                                ),
                        )
                        .child(
                            btn(("fix-pair", i))
                                .child("Show mods")
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if let Some(idx) = s.agents.iter().position(|a| {
                                        a.name.eq_ignore_ascii_case(other::route(&agent))
                                    }) {
                                        s.alerts.open = false;
                                        s.shop = false;
                                        s.filter.clear();
                                        s.select(idx, cx);
                                    } else {
                                        s.alerts.open = false;
                                        s.refresh();
                                        s.say("Mod folder changed. Library refreshed.", true);
                                        cx.notify();
                                    }
                                })),
                        ),
                )
        }
        preferences::modal().child(preferences::panel(570.)
            .child(row().gap_2().child(svg().path("warn").size(px(26.)).text_color(rgb(0xff962d))).child(text("Possible mod conflicts",21.,WHITE)))
            .child(div().text_size(px(13.)).text_color(rgb(DIM)).child("These enabled mods change the same game resources. If you see glitches, turn one off and press F10."))
            .child(list)
            .child(row().gap_2().child(btn("mute-conflicts").child("Turn off warnings").on_click(cx.listener(|s,_,_,cx|s.toggle_warnings(cx))))
                .child(div().flex_1()).child(primary("dismiss-conflicts").child("Dismiss").on_click(cx.listener(|s,_,_,cx|{s.alerts.open=false;cx.notify()})))))
    }
    fn dialog_in(&self, key: &'static str, dialog: Div) -> AnyElement {
        if !self.motion.enabled {
            return dialog.into_any_element();
        }
        dialog
            .with_animation(key, Animation::new(Duration::from_millis(170)), |d, t| {
                let rest = (1. - t).powi(3);
                d.opacity(1. - rest * 0.68).pt(px(26. * rest))
            })
            .into_any_element()
    }
    pub fn overlays(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let mut layer = div().absolute().inset_0();
        if !self.downloads.failures.is_empty() {
            return layer.child(self.dialog_in("download-issue", self.failure_dialog(cx)));
        }
        if self.dropped.open(){return layer.child(self.dialog_in("local-install",self.drop_view(cx)))}
        if self.wardrobe.open(){return layer.child(self.dialog_in("wardrobe",self.wardrobe_view(cx)))}
        if self.controls.settings{return layer.child(self.dialog_in("controls",self.control_settings(cx)))}
        if self.controls.radial(){return layer.child(self.wheel_menu(cx))}
        if self.delete_popup_open() {
            return layer.child(self.dialog_in("delete-mods", self.delete_dialog(cx)));
        }
        if self.tools.power.is_some() {
            return layer.child(self.dialog_in("library-power", self.power_dialog(cx)));
        }
        if let Some(editor) = &self.cover_editor {
            return layer.child(self.dialog_in("cover-editor", self.cover_view(editor, cx)));
        }
        if self.cover_focus {
            return layer.child(self.expanded_cover(cx));
        }
        if self.imports.open {
            return layer.child(self.dialog_in("library-transfer", self.transfer_view(cx)));
        }
        if self.folders.dialog.is_some() {
            return layer.child(self.dialog_in("folder-editor",self.folder_dialog(cx)));
        }
        if self.preset_edit.is_some() {
            return layer.child(self.dialog_in("preset-editor", self.preset_edit_view(window, cx)));
        }
        if self.prefs {
            return layer.child(self.dialog_in("preferences_view", self.preferences_view(cx)));
        }
        if self.app_update.open {
            return layer.child(self.dialog_in("app_overlay", self.app_overlay(cx)));
        }
        if self.alerts.open {
            return layer.child(self.dialog_in("conflict_dialog", self.conflict_dialog(cx)));
        }
        if self.preset_bar.is_open() {
            return layer.child(self.preset_overlay(cx));
        }
        if let Some(menu) = self.character_popup(cx) {
            return layer.child(menu);
        }
        layer = layer.children(self.portrait_preview());
        if self.preset_bar.has_notice() {
            return layer.child(self.preset_feedback(cx));
        }
        if let Some((agent, name, id)) = &self.alerts.finished
            && !self.check.busy
            && !self.storage.deleting
            && self.tools.bulk.stop.is_none()
            && !self.picks.review
        {
            let agent = agent.clone();
            let id = *id;
            let skipped = self.recent.iter().find(|(j, _)| j.file.id == id)
                .map(|(j, _)| j.skipped.as_str()).filter(|s| !s.is_empty());
            layer = layer.child(
                self.motion.slide(
                    format!("completed-{id}"),
                    row()
                        .absolute()
                        .right(px(14.))
                        .bottom(px(49.))
                        .w(px(416.))
                        .gap_2()
                        .rounded(px(15.))
                        .p_3()
                        .bg(rgb(0x1e1e21))
                        .border_2()
                        .border_color(rgb(LINE))
                        .shadow_lg()
                        .occlude()
                        .child(
                            col()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    if let Some(note) = skipped {
                                        text(format!("Installed · {}", note.split(" · ").next().unwrap_or(note)), 12., 0xffb565).truncate()
                                    } else {
                                        text(format!("Installed · {agent}"), 12., accent()).truncate()
                                    },
                                )
                                .child(
                                    text(name.clone(), 14., WHITE)
                                        .font_weight(FontWeight::BOLD)
                                        .truncate(),
                                ),
                        )
                        .child(
                            primary("open-finished").child("Open mod").on_click(
                                cx.listener(move |s, _, _, cx| s.goto_mod(&agent, id, cx)),
                            ),
                        )
                        .child(
                            btn("hide-finished")
                                .px_0()
                                .size(px(28.))
                                .child(icon("\u{e711}"))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.alerts.finished = None;
                                    cx.notify()
                                })),
                        ),
                ),
            )
        }
        layer
    }
}

#[cfg(test)]
mod tests {
    use super::{Alerts, Pair, title};

    fn pair(other: &str) -> Pair {
        Pair {
            agent: "Belle".into(),
            left: "belle/a".into(),
            right: format!("belle/{other}"),
            left_name: "A".into(),
            right_name: other.into(),
            reason: "indexed mesh".into(),
            unseen: true,
        }
    }

    #[test]
    fn dismissal_and_resolution_are_per_pair() {
        let mut a = Alerts::new();
        a.replace(vec![pair("b")]);
        assert!(a.pairs[0].unseen);
        a.show();
        a.open = false;
        a.replace(vec![pair("b"), pair("c")]);
        assert!(!a.pairs[0].unseen && a.pairs[1].unseen);
        a.replace(vec![pair("b")]);
        assert!(!a.pairs[0].unseen);
        a.show();
        a.replace(vec![]);
        assert!(!a.open);
        a.replace(vec![pair("b")]);
        assert!(a.pairs[0].unseen);
    }

    #[test]
    fn offscreen_title_keeps_case_and_uses_gamebanana_name() -> anyhow::Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("School Day - 123");
        std::fs::create_dir(&path)?;
        assert_eq!(title(&path), "School Day - 123");
        std::fs::write(
            path.join(".modmanager.json"),
            r#"{"source":{"modName":"School Day"}}"#,
        )?;
        assert_eq!(title(&path), "School Day");
        Ok(())
    }
}
