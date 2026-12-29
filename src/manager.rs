use super::*;
use collection::{Preset, Settings};
use std::{path::PathBuf, sync::atomic::Ordering};
#[derive(Clone, Copy, PartialEq, Default)]
pub enum Page {
    #[default]
    Updates,
    Presets,
    Repair,
    Sound,
    Folders,
}
#[derive(Clone, Copy, PartialEq, Default)]
enum PresetView {
    #[default]
    Character,
    Global,
    Browse,
}

#[derive(Default)]
pub struct Tools {
    pub height: f32,
    pub(crate) power: Option<library_power::Review>,
    pub last_file: Option<u64>,
    pub settings: Settings,
    pub page: Option<Page>,
    pub global: bool,
    pub repair_selection: Option<Vec<PathBuf>>,
    pub cards: crate::preset_cards::Gallery,
    preset_views: std::collections::BTreeMap<Option<String>, presets::Preview>,
    presets_view: PresetView,
    expanded_preset: Option<usize>,
    pub menu: Option<(usize, Point<Pixels>)>,
    pub draft: String,
    pub typing: bool,
    pub note: String,
    pub bulk: bulk::Progress,
    pub installed: install_status::Installed,
    pub indexed: Option<std::time::Instant>,
    pub index_epoch: u64,
    pub scan: updates::Scan,
    pub checking: bool,
    pub checked: Option<u64>,
    pub(super) scanned: bool,
    delete: Option<usize>,
    confirm: Option<usize>,
    scroll: ScrollHandle,
}
impl Tools {
    fn visible_presets(&self, agent: &str) -> Vec<usize> {
        let q = self.draft.trim().to_lowercase();
        let presets = &self.settings.presets;
        let mut ids = presets
            .iter()
            .enumerate()
            .rev()
            .filter_map(|(i, p)| {
                let shown = match self.presets_view {
                    PresetView::Character => p.agent.as_deref() == Some(agent),
                    PresetView::Global => p.agent.is_none(),
                    PresetView::Browse => {
                        q.is_empty()
                            || p.name.to_lowercase().contains(&q)
                            || p.agent
                                .as_deref()
                                .unwrap_or("Global")
                                .to_lowercase()
                                .contains(&q)
                    }
                };
                shown.then_some(i)
            })
            .collect::<Vec<_>>();
        if self.presets_view == PresetView::Browse {
            ids.sort_by_cached_key(|&i| (presets[i].agent.clone(), presets[i].name.to_lowercase()));
        }
        ids.sort_by_key(|&i| !self.settings.active_presets.uses(&presets[i]));
        ids
    }

    pub fn new() -> Self {
        Self {
            settings: Settings::load(),
            ..Default::default()
        }
    }
}
impl Ui {
    pub fn save_tools(&mut self) {
        if let Err(e) = self.tools.settings.save() {
            self.tools.note = format!("Settings not saved · {e}");
            self.say(self.tools.note.clone(), true);
        }
    }
    pub fn scope(&self, all: bool) -> anyhow::Result<Vec<PathBuf>> {
        if all {
            collection::folders()
        } else {
            Ok(self
                .visible_mods()
                .into_iter()
                .map(|i| self.mods[i].path.clone())
                .collect())
        }
    }
    pub(super) fn manage_presets(&mut self, global: bool, create: bool, cx: &mut Context<Self>) {
        if self.preset_locked() {
            return;
        }
        self.preset_bar.close();
        self.open_tools(Page::Presets, cx);
        self.tools.presets_view = if global {
            PresetView::Global
        } else {
            PresetView::Character
        };
        self.tools.typing = create;
        cx.notify();
    }

    pub(super) fn save_snapshot(
        &mut self,
        name: String,
        scope: Option<String>,
    ) -> anyhow::Result<String> {
        anyhow::ensure!(!name.is_empty(), "Enter a preset name");
        anyhow::ensure!(
            !self
                .tools
                .settings
                .presets
                .iter()
                .any(|p| p.agent == scope && p.name.eq_ignore_ascii_case(&name)),
            "Name already in use here. Choose a different name."
        );
        let paths = presets::Inventory::read()?.scope(scope.as_deref());
        let p = Preset::save(name.clone(), scope, paths)?;
        let info = crate::skin_settings::summary(&p.looks);
        self.tools.settings.try_edit(|next| {
            next.active_presets.select(&p);
            next.presets.push(p);
            next.assign_colors();
        })?;
        if matches!(self.undo, Some(Undo::Preset(..))) {
            self.undo = None;
        }
        preset_edit::remember(&self.tools.settings);
        Ok(format!("Saved {name} · {info}"))
    }

    fn save_preset(&mut self, cx: &mut Context<Self>) {
        let global = self.tools.presets_view == PresetView::Global;
        let scope = (!global).then(|| self.agent().name.clone());
        let result = self.save_snapshot(self.tools.draft.trim().to_owned(), scope);
        if result.is_ok() {
            self.tools.draft.clear();
            self.tools.typing = false;
            self.tools.scroll = ScrollHandle::new();
            self.tools.expanded_preset = None;
            self.toggle_preset(self.tools.settings.presets.len() - 1, 0, cx);
        }
        self.tools.note = result.unwrap_or_else(|e| e.to_string());
        cx.notify()
    }

    pub(super) fn apply_preset(&mut self, i: usize, cx: &mut Context<Self>) {
        let quick = self.preset_bar.is_open();
        self.tools.typing = false;
        self.tools.delete = None;
        let result = (|| -> anyhow::Result<_> {
            anyhow::ensure!(!self.preset_locked(), "Finish the current operation first");

            let p = self
                .tools
                .settings
                .presets
                .get(i)
                .ok_or_else(|| anyhow::anyhow!("Preset unavailable"))?;
            let inventory = presets::Inventory::read()?;
            if let Some(name) = &p.agent {
                anyhow::ensure!(
                    self.agents.iter().any(|a| a.name == *name)
                        || !inventory.scope(Some(name)).is_empty(),
                    "Character unavailable · {name}"
                );
            }
            let title = format!("{} · {}", p.agent.as_deref().unwrap_or("Global"), p.name);
            if self
                .active
                .as_ref()
                .is_some_and(|job| job.replace.is_some())
            {
                anyhow::ensure!(
                    !queue::overlaps(&inventory.plan(p)?, self.active.as_ref()),
                    "An update is replacing one of these mods · Try again when it finishes"
                );
            }
            let (undo, prev, settings) =
                self.tools
                    .settings
                    .switch_to(i, &inventory, Settings::save)?;
            let changes = undo.len();
            self.recent_outfits.record(&undo, true);
            let restored = settings.changed();
            let detail = if settings.skipped > 0 {
                format!("{title} · {} unavailable settings", settings.skipped)
            } else {
                format!("Using {title}")
            };
            let report = restored || settings.skipped > 0;
            if changes > 0 || restored || prev != self.tools.settings.active_presets {
                self.undo = Some(Undo::Preset(undo, prev, settings));
            }
            let note = if report {
                format!("{detail} · Press F10 in ZZZ")
            } else if changes > 0 {
                format!("{title} · {changes} changed · Press F10 in ZZZ")
            } else {
                format!("{title} · Active")
            };
            Ok((note, changes, report))
        })();
        match result {
            Ok((note, changes, report)) => {
                self.preset_bar.close();
                self.confirm = false;
                self.exit_selection();
                self.refresh();
                if self.tools.page == Some(Page::Presets) {
                    self.tools.note = note.clone();
                    self.tools.scroll = ScrollHandle::new();
                    if self.tools.expanded_preset == Some(i) {
                        self.load_preset_cards(i, cx);
                    } else {
                        self.tools.expanded_preset = None;
                    }
                }
                if changes > 0 || report {
                    self.sync_after_preset(cx);
                }
                let separate_page = self.tools.page.is_some()
                    || self.show_queue
                    || self.storage.open
                    || self.detail.is_some()
                    || self.shop;
                if quick
                    && (separate_page || self.clean_library())
                    && self.tools.page != Some(Page::Presets)
                {
                    self.preset_notice(note.clone(), false, cx);
                }
                let brief = match changes {
                    _ if report => note,
                    0 => "Preset active · Mods unchanged".to_string(),
                    1 => "1 mod changed · Press F10 in ZZZ".to_string(),
                    n => format!("{n} mods changed · Press F10 in ZZZ"),
                };
                self.say(brief, false);
                self.chime(true)
            }
            Err(e) => {
                // A missing folder should lead directly to its relink action,
                // even if the user pressed Apply on a collapsed preset.
                if !self.preset_locked()
                    && let Some(p) = self.tools.settings.presets.get(i)
                    && let Ok(inv) = presets::Inventory::read()
                    && let Ok(preview) = inv.preview(p.agent.as_deref())
                    && preview.has_missing(p)
                {
                    self.edit_preset(i, cx);
                    return;
                }
                let message = e.to_string();
                if quick {
                    self.preset_bar.error = Some(message.clone());
                } else {
                    self.tools.note = message.clone();
                }
                self.say(message, true);
            }
        }
        cx.notify()
    }

    pub(super) fn sync_after_preset(&mut self, cx: &mut Context<Self>) {
        // Paths to enabled folders have changed. Discard old pending reviews.
        self.check.open = false;
        self.tools.repair_selection = None;
        if self.storage.open {
            self.open_storage(cx)
        }
    }

    /// Returns true if an external change invalidated a previously active choice.
    pub(super) fn reconcile_presets(&mut self) -> bool {
        if self.tools.settings.active_presets.is_empty() {
            return false;
        }
        let should_save = match presets::Inventory::read() {
            Ok(inventory) => {
                if !self.tools.settings.reconcile(&inventory, &self.agents) {
                    return false;
                }
                self.say("Mods changed · Preset off", false);
                true
            }
            Err(_) => {
                // Leave the saved selection intact if the drive is disconnected.
                self.tools.settings.active_presets = Default::default();
                self.say("Library unavailable · Preset status cleared", true);
                false
            }
        };
        // A switch can include many folders. Its old reversal must never
        // change unrelated characters after a manual edit invalidates it.
        if matches!(self.undo, Some(Undo::Preset(..))) {
            self.undo = None;
        }
        self.preset_bar.clear_notice();
        if self.tools.page == Some(Page::Presets) {
            self.tools.note = self.status.clone();
        }
        if should_save {
            self.save_tools();
        }
        true
    }

    pub(super) fn leave_edited_preset(&mut self) {
        self.leave_edited_preset_for(&self.agent().name.clone())
    }
    pub(super) fn leave_edited_preset_for(&mut self, agent: &str) {
        if self.tools.settings.active_presets.edited(agent) {
            self.preset_bar.clear_notice();
            self.save_tools();
        }
    }

    pub fn schedule_updates(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                if this
                    .update(cx, |s, cx| {
                        if s.tools.settings.auto {
                            s.check_updates(cx)
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_secs(6 * 3600))
                    .await;
            }
        })
        .detach()
    }
    fn check_updates(&mut self, cx: &mut Context<Self>) {
        if self.tools.checking {
            return;
        }
        self.tools.checking = true;
        self.tools.note.clear();
        self.tools.confirm = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async { updates::scan() })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.tools.checking = false;
                match result {
                    Ok(scan) => {
                        s.tools.scan = scan;
                        s.tools.scanned = true;
                        if s.tools.settings.auto
                            && !s.imports.busy()
                            && s.downloads.batch.is_none()
                            && !s.check.busy
                            && !s.storage.open
                            && s.tools.bulk.stop.is_none()
                        {
                            s.queue_updates(None, cx)
                        }
                    }
                    Err(e) => s.tools.note = e.to_string(),
                }
                cx.notify()
            });
        })
        .detach();
        cx.notify()
    }
    fn queue_updates(&mut self, one: Option<usize>, cx: &mut Context<Self>) {
        let jobs: Vec<_> = self
            .tools
            .scan
            .offers
            .iter()
            .enumerate()
            .filter(|(i, o)| {
                one.map_or(o.safe && o.index == 0, |n| n == *i)
                    && !self.queued(o.choices[o.index].id)
            })
            .map(|(_, o)| o.job())
            .collect();
        let count = self.add_jobs(jobs, cx);
        self.tools.confirm = None;
        if count > 0 {
            self.tools.note = format!("Queued {count} · Manage in Downloads")
        }
        cx.notify()
    }
    pub fn tools_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) {
        if self.tools.bulk.stop.is_some() {
            return;
        }
        if self.tools.page == Some(Page::Folders) {
            self.folder_key(k,cx);
            return;
        }
        let presets = self.tools.page == Some(Page::Presets);
        if presets && k.modifiers.control && k.key == "f" {
            if self.tools.presets_view != PresetView::Browse {
                self.preset_scope(PresetView::Browse, cx)
            }
            self.tools.typing = true;
            return;
        }
        if k.key == "escape" {
            if presets && self.tools.delete.take().is_some() {
                return;
            }
            if self.tools.typing {
                if presets && self.tools.presets_view != PresetView::Browse {
                    self.tools.draft.clear();
                    self.tools.note.clear();
                }
                self.tools.typing = false
            } else if presets && self.tools.expanded_preset.is_some() {
                self.collapse_preset(cx)
            } else if self.tools.menu.is_some() {
                self.tools.menu = None
            } else {
                self.tools.page = None
            }
            return;
        }
        if !self.tools.typing {
            return;
        }
        if k.key == "enter" {
            if self.tools.menu.is_some() {
                self.apply_name(cx)
            } else if self.tools.presets_view == PresetView::Browse {
                self.tools.typing = false;
                if let Some(&i) = self.tools.visible_presets(&self.agent().name).first() {
                    self.toggle_preset(i, 0, cx)
                }
            } else {
                self.save_preset(cx)
            }
            return;
        }
        if presets && self.tools.presets_view == PresetView::Browse {
            self.tools.scroll = ScrollHandle::new();
            self.tools.expanded_preset = None;
            self.tools.delete = None;
        }
        Self::type_preset_name(&mut self.tools.draft, k, cx);
    }
    pub(super) fn type_preset_name(v: &mut String, k: &Keystroke, cx: &mut Context<Self>) {
        if k.key == "backspace" {
            v.pop();
        } else if k.modifiers.control && k.key == "a" {
            v.clear()
        } else {
            let add = if k.modifiers.control && k.key == "v" {
                cx.read_from_clipboard()
                    .and_then(|i| i.text())
                    .unwrap_or_default()
            } else if k.modifiers.control || k.modifiers.alt {
                return;
            } else if k.key == "space" {
                " ".to_owned()
            } else {
                k.key_char.clone().unwrap_or_else(|| {
                    if k.key.chars().count() == 1 {
                        k.key.clone()
                    } else {
                        String::new()
                    }
                })
            };
            v.extend(
                add.chars()
                    .filter(|c| !c.is_control())
                    .take(48usize.saturating_sub(v.chars().count())),
            );
        }
    }
    // Build the scope previews once when the library changes, outside GPUI rendering.
    pub(super) fn refresh_preset_views(&mut self) {
        self.tools.preset_views.clear();
        if self.tools.page != Some(Page::Presets) {
            return;
        }
        let Ok(inv) = presets::Inventory::read() else {
            return;
        };
        let scopes = self
            .tools
            .settings
            .presets
            .iter()
            .map(|p| p.agent.clone())
            .chain([None, Some(self.agent().name.clone())])
            .collect::<std::collections::BTreeSet<_>>();
        for scope in scopes {
            if let Ok(preview) = inv.preview(scope.as_deref()) {
                self.tools.preset_views.insert(scope, preview);
            }
        }
    }

    pub(super) fn open_tools(&mut self, page: Page, cx: &mut Context<Self>) {
        if (page == Page::Repair && !self.tools.settings.repair_alpha) || self.tools.bulk.stop.is_some() {
            return;
        }
        self.reset_panels();
        self.tools.repair_selection = None;
        self.tools.page = Some(page);
        self.refresh_preset_views();
        self.tools.presets_view =
            if page == Page::Presets && self.tools.settings.active_index(None).is_some() {
                PresetView::Global
            } else {
                PresetView::Character
            };
        self.tools.expanded_preset = None;
        self.tools.typing = false;
        self.tools.draft.clear();
        self.tools.delete = None;
        self.tools.confirm = None;
        self.tools.note.clear();
        self.tools.scroll = ScrollHandle::new();
        self.capture = None;
        self.field = Field::None;
        self.sort_menu = false;
        self.types.open = false;
        self.tools.menu = None;
        self.tools.bulk.undoable = page == Page::Repair && !bulk::previous().is_empty();
        if page == Page::Updates && !self.tools.scanned {
            self.check_updates(cx)
        }
        self.chime(false);
        cx.notify()
    }
    pub fn smart_control(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = !self.tools.settings.manual;
        btn("smart")
            .tooltip(|_, cx| {
                cx.new(|_| polish::Tip("Smart switching · Turn off conflicting mods"))
                    .into()
            })
            .px_2()
            .text_size(px(13.))
            .child("Smart switching")
            .child(self.motion.track(usize::MAX, on))
            .on_click(cx.listener(move |s, _, _, cx| {
                s.tools.settings.manual = on;
                s.save_tools();
                s.motion.flip(usize::MAX, !on);
                s.say(
                    if on {
                        "Smart switching off · Toggle mods independently"
                    } else {
                        "Smart switching on · Overlapping mods switch off"
                    },
                    false,
                );
                s.chime(false);
                cx.notify()
            }))
    }
    pub fn hide_control(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = self.hide_installed();
        btn("hide-installed")
            .px_2()
            .text_size(px(12.))
            .text_color(rgb(if on { accent() } else { WHITE }))
            .child(if on {
                "✓ Hide installed"
            } else {
                "Hide installed"
            })
            .on_click(cx.listener(move |s, _, _, cx| {
                s.set_hide_installed(!on, cx)
            }))
    }
    pub fn draft_box(&self, hint: &str) -> Div {
        let color = if self.tools.typing { accent() } else { LINE };
        row()
            .min_w_0()
            .flex_1()
            .h(px(36.))
            .rounded_full()
            .border_2()
            .border_color(rgb(color))
            .bg(rgb(DARK))
            .px_3()
            .child(
                self.motion
                    .field(&self.tools.draft, hint, self.tools.typing),
            )
    }
    fn preset_scope(&mut self, mode: PresetView, cx: &mut Context<Self>) {
        self.tools.presets_view = mode;
        self.tools.scroll = ScrollHandle::new();
        self.tools.draft.clear();
        self.tools.typing = mode == PresetView::Browse;
        self.tools.expanded_preset = None;
        self.tools.delete = None;
        self.tools.note.clear();
        self.chime(false);
        cx.notify();
    }
    pub(super) fn reload_preset_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(i) = self.tools.expanded_preset {
            self.load_preset_cards(i, cx);
        }
    }
    fn scroll_to_preset(&self, pos: usize) {
        // A newly mounted ScrollHandle has no parent bounds until prepaint.
        // Asking for child 0 in that frame can scroll the new header offscreen.
        if pos == 0 {
            self.tools.scroll.set_offset(Point::default());
        } else {
            self.tools.scroll.scroll_to_top_of_item(pos);
        }
    }
    pub(super) fn reveal_preset(&self, i: usize) {
        if self.tools.page == Some(Page::Presets)
            && self.tools.expanded_preset == Some(i)
            && let Some(pos) = self
                .tools
                .visible_presets(&self.agent().name)
                .iter()
                .position(|&id| id == i)
        {
            self.scroll_to_preset(pos)
        }
    }
    fn collapse_preset(&mut self, cx: &mut Context<Self>) {
        if let Some(i) = self.tools.expanded_preset.take() {
            if let Some(pos) = self
                .tools
                .visible_presets(&self.agent().name)
                .iter()
                .position(|&id| id == i)
            {
                self.tools.scroll.scroll_to_item(pos)
            }
        }
        self.tools.delete = None;
        cx.notify()
    }
    fn toggle_preset(&mut self, i: usize, pos: usize, cx: &mut Context<Self>) {
        self.tools.typing = false;
        self.tools.delete = None;
        if self.tools.expanded_preset == Some(i) {
            self.collapse_preset(cx);
        } else {
            self.tools.expanded_preset = Some(i);
            self.scroll_to_preset(pos);
            self.load_preset_cards(i, cx);
        }
        self.chime(false);
        cx.notify()
    }
    pub(super) fn edited_preset_row(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.tools.page == Some(Page::Presets) {
            self.tools.delete = None;
            if self.tools.presets_view == PresetView::Browse {
                self.tools.draft.clear();
            }
            self.tools.expanded_preset = Some(i);
            self.load_preset_cards(i, cx);
        }
    }
    fn delete_preset(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.tools.delete != Some(i) {
            return;
        }
        let removed = self.tools.settings.presets[i].clone();
        if let Err(e) = self.tools.settings.try_edit(|next| {
            if next.active_presets.uses(&removed) {
                next.active_presets.clear_scope(removed.agent.as_deref());
            }
            next.presets.remove(i);
        }) {
            self.tools.note = format!("Could not delete preset · {e}");
        } else {
            if matches!(self.undo, Some(Undo::Preset(..))) {
                self.undo = None;
            }
            self.tools.note = format!("Deleted preset · {}", removed.name);
            self.tools.expanded_preset = None;
        }
        self.tools.delete = None;
        cx.notify()
    }
    fn preset_row(&self, i: usize, pos: usize, cx: &mut Context<Self>) -> Div {
        let t = &self.tools;
        let preset = &t.settings.presets[i];
        let open = t.expanded_preset == Some(i);
        let active = t.settings.active_presets.uses(preset);
        let erase = t.delete == Some(i);
        let missing = if open { t.cards.missing(i) } else { 0 };
        let count = preset.enabled.len();
        let scope = preset.agent.as_deref().unwrap_or("Global");
        let caption = match count {
            0 => format!("{scope}  ·  All mods off"),
            1 => format!("{scope}  ·  1 mod"),
            _ => format!("{scope}  ·  {count} mods"),
        };
        let caption = if !active && let Some(view) = t.preset_views.get(&preset.agent) {
            let (summary, _) = view.summary(preset);
            let detail = if summary.starts_with("Same mods") && preset.looks.is_empty() {
                "Already matches"
            } else {
                summary.as_str()
            };
            if t.presets_view == PresetView::Browse {
                format!("{scope}  ·  {detail}")
            } else {
                detail.to_string()
            }
        } else {
            caption
        };
        let caption = if active {
            format!("In use  ·  {caption}")
        } else {
            caption
        };
        let badge = if let Some(agent) = self
            .agents
            .iter()
            .find(|a| Some(&a.name) == preset.agent.as_ref())
        {
            avatar(agent, 35.)
        } else {
            row()
                .size(px(35.))
                .justify_center()
                .rounded_full()
                .bg(rgb(DARK))
                .text_color(rgb(preset.accent))
                .child(icon("\u{e774}"))
        };
        let available = self.layout_width()
            - if erase {
                552.
            } else if self.layout_width() >= 810. {
                567.
            } else {
                489.
            };
        let head = row()
            .id(("preset-expand", i))
            .cursor_pointer()
            .flex_1()
            .min_w_0()
            .gap_3()
            .rounded(px(9.))
            .p_1()
            .hover(|h| h.bg(rgb(0x38383c)))
            .child(badge)
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        text(
                            fitted_label(cx, &preset.name, available, 16., FontWeight::BLACK, true),
                            16.,
                            if active || open { preset.accent } else { WHITE },
                        )
                        .truncate(),
                    )
                    .child(
                        text(
                            fitted_label(cx, &caption, available, 12., FontWeight::NORMAL, false),
                            12.,
                            DIM,
                        )
                        .truncate(),
                    ),
            )
            .when(self.layout_width() >= 810. && !erase, |d| {
                d.child(text(
                    if open { "Hide mods" } else { "Show mods" },
                    12.,
                    if open { accent() } else { DIM },
                ))
            })
            .child(
                icon(if open { "\u{e70e}" } else { "\u{e70d}" })
                    .text_color(rgb(if open { accent() } else { WHITE }))
                    .mr_1(),
            )
            .on_click(cx.listener(move |s, _, _, cx| s.toggle_preset(i, pos, cx)));
        let mut line = row().gap_2().child(head);
        if erase {
            line = line
                .child(
                    btn(("keep-preset", i))
                        .child("Cancel")
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.tools.delete = None;
                            cx.notify()
                        })),
                )
                .child(
                    control(("remove-preset", i), Face::Red)
                        .child("Delete preset")
                        .on_click(cx.listener(move |s, _, _, cx| s.delete_preset(i, cx))),
                );
        } else {
            line = line
                .when(active && preset.looks.is_empty(), |d| {
                    d.child(
                        row()
                            .w(px(76.))
                            .h(px(32.))
                            .flex_none()
                            .rounded_full()
                            .justify_center()
                            .gap_1()
                            .bg(rgb(preset.accent))
                            .text_color(rgb(DARK))
                            .child(icon("\u{e73e}").text_size(px(12.)))
                            .child(
                                text("Active", 13., DARK)
                                    .italic()
                                    .font_weight(FontWeight::BLACK),
                            ),
                    )
                })
                .when(!active || !preset.looks.is_empty(), |d| {
                    d.child(
                        control(("use", i), if active { Face::Accent } else { Face::Black })
                            .w(px(76.))
                            .px_0()
                            .child(if active { "Reapply" } else { "Apply" })
                            .when(missing > 0, |d| d.opacity(0.45).cursor_default())
                            .when(missing == 0, |d| {
                                d.on_click(cx.listener(move |s, _, _, cx| s.apply_preset(i, cx)))
                            }),
                    )
                })
                .child(
                    btn(("edit-preset", i))
                        .px_0()
                        .size(px(34.))
                        .child(icon("\u{e70f}"))
                        .tooltip(|_, cx| {
                            cx.new(|_| polish::Tip("Edit, rename or duplicate preset"))
                                .into()
                        })
                        .on_click(cx.listener(move |s, _, _, cx| s.edit_preset(i, cx))),
                );
        }
        let mut card = col()
            .flex_none()
            .min_w_0()
            .p_3()
            .gap_2()
            .rounded(px(18.))
            .relative()
            .child(skin::card(18., if erase {
                Some(0xff9a76)
            } else if active || open {
                Some(preset.accent)
            } else {
                None
            }))
            .child(line);
        if open {
            card = card
                .child(
                    row()
                        .gap_2()
                        .child(text("Saved mods", 13., WHITE).font_weight(FontWeight::BOLD))
                        .child(div().h(px(1.)).bg(rgb(LINE)).flex_1())
                        .child(self.preset_swatch(i, cx))
                        .when(!erase, |d| {
                            d.child(
                                btn(("erase", i))
                                    .px_0()
                                    .h(px(28.))
                                    .px_2()
                                    .text_color(rgb(0xff9a76))
                                    .child("Delete")
                                    .tooltip(|_, cx| {
                                        cx.new(|_| polish::Tip("Delete preset")).into()
                                    })
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.tools.delete = Some(i);
                                        s.tools.typing = false;
                                        cx.notify()
                                    })),
                            )
                        })
                        .when(missing > 0, |d| {
                            d.child(
                                btn(("fix-links", i))
                                    .h(px(28.))
                                    .text_size(px(12.))
                                    .text_color(rgb(0xffb16c))
                                    .child(format!("{missing} missing · Fix links"))
                                    .on_click(cx.listener(move |s, _, _, cx| s.edit_preset(i, cx))),
                            )
                        }),
                )
                .child(self.preset_cards(i, (self.layout_width() - 278.).max(1.), cx));
        }
        card
    }
    pub fn manager_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.tools;
        let page = t.page.unwrap();
        if page == Page::Folders {return self.folder_view(cx)}
        let running = t.bulk.stop.is_some();
        let mut nav = row()
            .gap_2()
            .flex_none()
            .h(px(50.))
            .child(
                action("exit-tools", "back", 0xff6021)
                    .when(self.layout_width() < 800., |d| d.w(px(36.)).px_0())
                    .when(self.layout_width() >= 800., |d| d.child("Back"))
                    .when(running, |d| d.opacity(0.45))
                    .on_click(cx.listener(|s, _, _, cx| {
                        if s.tools.bulk.stop.is_none() {
                            s.tools.page = None;
                            s.tools.typing = false;
                            cx.notify()
                        }
                    })),
            )
            .child(div().flex_1());
        for (i, (tab, title)) in [
            (Page::Updates, "Updates"),
            (Page::Presets, "Presets"),
            (Page::Repair, "Bulk repair"),
            (Page::Sound, "Sound"),
        ]
        .into_iter()
        .enumerate()
        {
            if tab == Page::Repair && !t.settings.repair_alpha {
                continue;
            }
            nav = nav.child(
                control(
                    ("tab", i),
                    if tab == page {
                        Face::Accent
                    } else {
                        Face::Black
                    },
                )
                .px_2()
                .text_size(px(13.))
                .child(title)
                .on_click(cx.listener(move |s, _, _, cx| s.open_tools(tab, cx))),
            )
        }
        let mut top = row().flex_none().gap_1().child(
            text(
                match page {
                    Page::Updates if self.layout_width() < 810. => "Updates",
                    Page::Updates => "Update center",
                    Page::Presets => "Presets",
                    Page::Repair => "Bulk repair · Early alpha",
                    Page::Sound => "Interaction sounds",
                    Page::Folders => unreachable!(),
                },
                22.,
                WHITE,
            )
            .flex_1()
            .min_w_0()
            .truncate(),
        );
        let mut body = col().flex_1().min_h_0().gap_3();
        let mut list = col()
            .id("tool-list")
            .track_scroll(&t.scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_2()
            .pb_3();
        if page == Page::Presets {
            nav = nav.child(self.transfer_button(cx));
        }
        if page == Page::Repair && t.repair_selection.is_some() {
            top = top.child(text(
                format!(
                    "{} selected mods",
                    t.repair_selection.as_ref().unwrap().len()
                ),
                14.,
                accent(),
            ));
        } else if page == Page::Repair {
            for (global, name) in [
                (false, self.agent().name.clone()),
                (true, "All mods".into()),
            ] {
                top = top.child(
                    control(
                        if global { "all" } else { "agent" },
                        if t.global == global {
                            Face::Accent
                        } else {
                            Face::Black
                        },
                    )
                    .max_w(px(165.))
                    .child(div().truncate().child(name))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.tools.bulk.stop.is_none() {
                            s.tools.global = global;
                            s.tools.note.clear();
                            s.tools.delete = None;
                            s.tools.scroll = ScrollHandle::new();
                            cx.notify()
                        }
                    })),
                )
            }
        }
        match page {
            Page::Updates => {
                top = top
                    .child(
                        btn("auto")
                            .child("Auto-update")
                            .child(self.motion.track(usize::MAX - 1, t.settings.auto))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.tools.settings.auto = !s.tools.settings.auto;
                                s.motion.flip(usize::MAX - 1, s.tools.settings.auto);
                                s.save_tools();
                                if s.tools.settings.auto {
                                    s.check_updates(cx)
                                }
                                cx.notify()
                            })),
                    )
                    .child(
                        btn("check")
                            .child(if t.checking {
                                "Checking…"
                            } else {
                                "Check now"
                            })
                            .on_click(cx.listener(|s, _, _, cx| s.check_updates(cx))),
                    );
                let count = t
                    .scan
                    .offers
                    .iter()
                    .filter(|o| o.safe && o.index == 0 && !self.queued(o.choices[o.index].id))
                    .count();
                body = body
                    .child(text(
                        "Checks every 6 hours. Only matching files update automatically.",
                        13.,
                        DIM,
                    ))
                    .child(
                        row()
                            .gap_2()
                            .child(
                                text(
                                    if self.layout_width() < 830. {
                                        format!(
                                            "{} checked · {} local",
                                            t.scan.checked, t.scan.local
                                        )
                                    } else {
                                        format!(
                                            "{} checked   ·   {} local   ·   {} unavailable",
                                            t.scan.checked, t.scan.local, t.scan.failed
                                        )
                                    },
                                    13.,
                                    WHITE,
                                )
                                .flex_1()
                                .truncate(),
                            )
                            .child(
                                btn("update-queue")
                                    .child("Downloads")
                                    .on_click(cx.listener(|s, _, _, cx| s.open_downloads(cx))),
                            )
                            .child(
                                primary("update-all")
                                    .child(format!("Update matched ({count})"))
                                    .when(count == 0 || t.checking, |d| d.opacity(0.5))
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        if !s.tools.checking {
                                            s.queue_updates(None, cx)
                                        }
                                    })),
                            ),
                    );
                if t.checking {
                    list = list.child(text("Checking GameBanana releases…", 16., DIM).mt_5())
                } else if t.scan.offers.is_empty() {
                    list = list.child(
                        text(
                            if t.scan.failed > 0 {
                                "Some releases could not be checked. Try Check now."
                            } else if t.scan.checked == 0 {
                                "No installed mods with GameBanana file IDs"
                            } else {
                                "No newer files found for checked mods"
                            },
                            16.,
                            DIM,
                        )
                        .mt_5(),
                    )
                } else {
                    for (i, o) in t.scan.offers.iter().enumerate() {
                        let f = &o.choices[o.index];
                        let queued = self.queued(f.id);
                        let review = !o.safe || o.index != 0;
                        let label = if queued {
                            "Queued"
                        } else if t.confirm == Some(i) {
                            "Confirm file"
                        } else if review {
                            "Review"
                        } else {
                            "Update"
                        };
                        list=list.child(self.motion.slide(format!("update-{}-{}",o.src.agent,o.src.name),row().gap_2().flex_none().relative().p_3().child(skin::surface(skin::Surface::Dialog, 16.)).child(col().flex_1().min_w_0().gap_1()
                    .child(text(format!("{}  ·  {}",o.src.agent,o.src.listing.name),15.,WHITE).truncate().font_weight(FontWeight::BOLD))
                    .child(text(format!("Installed   {}",o.src.name),12.,DIM).truncate())
                    .child(text(format!("{}   ·   {}",f.name,size_label(f.size)),13.,if review{0xffb56c}else{accent()}).truncate()))
                    .when(o.choices.len()>1,|d|d.child(btn(("variant",i)).child(format!("{}/{}  ›",o.index+1,o.choices.len())).on_click(cx.listener(move|s,_,_,cx|{let o=&mut s.tools.scan.offers[i];o.index=(o.index+1)%o.choices.len();s.tools.confirm=None;cx.notify()}))))
                    .child(btn(("apply-update",i)).child(label).on_click(cx.listener(move|s,_,_,cx|{
                        if queued{return}
                        if review && s.tools.confirm!=Some(i){s.tools.confirm=Some(i);s.tools.note="Check the variant above. Confirm to replace it and archive the original.".into();cx.notify()}else{s.queue_updates(Some(i),cx)}
                    })))))
                    }
                }
            }
            Page::Presets => {
                let mode = t.presets_view;
                let browse = mode == PresetView::Browse;
                for (id, new_mode, title) in [
                    (
                        "preset-agent",
                        PresetView::Character,
                        self.agent().name.clone(),
                    ),
                    ("preset-global", PresetView::Global, "Global".to_owned()),
                    ("preset-browse", PresetView::Browse, "Browse all".to_owned()),
                ] {
                    top = top.child(
                        control(
                            id,
                            if mode == new_mode {
                                Face::Accent
                            } else {
                                Face::Black
                            },
                        )
                        .max_w(px((self.layout_width() - 570.).clamp(126., 230.)))
                        .when(new_mode == PresetView::Character, |d| {
                            d.child(avatar(self.agent(), 20.))
                        })
                        .when(new_mode == PresetView::Global, |d| {
                            d.child(icon("\u{e774}"))
                        })
                        .when(new_mode == PresetView::Browse, |d| {
                            d.child(icon("\u{e721}"))
                        })
                        .child(div().truncate().child(title))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if s.tools.presets_view != new_mode {
                                s.preset_scope(new_mode, cx)
                            }
                        })),
                    );
                }
                let ids = t.visible_presets(&self.agent().name);
                let creating = !browse && (t.typing || !t.draft.is_empty());
                let global = mode == PresetView::Global;
                let mut actions = row().gap_2().flex_none();
                if browse || creating {
                    actions = actions.child(
                        self.draft_box(if browse {
                            "Find a preset or character"
                        } else if global {
                            "Name this global preset"
                        } else {
                            "Name this character preset"
                        })
                        .id("preset-name")
                        .cursor_text()
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.tools.typing = true;
                            s.tools.delete = None;
                            cx.notify()
                        })),
                    );
                    if creating || !t.draft.is_empty() {
                        actions = actions.child(
                            btn("cancel-preset-name")
                                .child(if browse { "Clear" } else { "Cancel" })
                                .on_click(cx.listener(move |s, _, _, cx| s.preset_scope(mode, cx))),
                        );
                    }
                    if creating {
                        actions = actions.child(
                            primary("save")
                                .child("Save & use")
                                .on_click(cx.listener(|s, _, _, cx| s.save_preset(cx))),
                        );
                    }
                } else {
                    let using_global = t.settings.active_index(None).is_some();
                    let description = if global {
                        "All characters and Other"
                    } else if using_global {
                        "Replaces global preset"
                    } else {
                        "This character only"
                    };
                    let current = if global {
                        t.settings.active_index(None)
                    } else {
                        t.settings.current_preset(&self.agent().name)
                    };
                    let status = current
                        .map(|i| {
                            format!(
                                "{} · {}",
                                if using_global { "Global" } else { "Active" },
                                t.settings.presets[i].name
                            )
                        })
                        .unwrap_or_else(|| "Custom setup".into());
                    actions = actions
                        .child(
                            col()
                                .gap(px(2.))
                                .min_w_0()
                                .flex_1()
                                .child(
                                    text(
                                        status,
                                        16.,
                                        if current.is_some() { accent() } else { WHITE },
                                    )
                                    .truncate(),
                                )
                                .child(text(description, 12., DIM).truncate()),
                        )
                        .child(
                            primary("new-preset")
                                .child(icon("\u{e710}").text_size(px(12.)))
                                .child("Save current setup")
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.tools.typing = true;
                                    s.tools.note.clear();
                                    s.tools.delete = None;
                                    cx.notify()
                                })),
                        );
                }
                if !creating && matches!(self.undo, Some(Undo::Preset(..))) {
                    actions = actions.child(btn("preset-undo").child("Undo switch").on_click(
                        cx.listener(|s, _, _, cx| {
                            s.undo(cx);
                            s.tools.note = s.status.clone();
                            if let Some(i) = s.tools.expanded_preset {
                                s.load_preset_cards(i, cx)
                            }
                        }),
                    ));
                }
                body = body.child(actions);
                if creating {
                    body = body.child(text(
                        if global {
                            "New global preset · Press F10 in ZZZ to capture skin settings."
                        } else if t.settings.active_index(None).is_some() {
                            "Saving a character preset ends your global preset."
                        } else {
                            "New character preset · Press F10 in ZZZ to capture skin settings."
                        },
                        12.,
                        DIM,
                    ));
                } else if browse || t.expanded_preset.is_some() {
                    body = body.child(
                        row()
                            .gap_2()
                            .child(text(format!("{} saved", ids.len()), 13., DIM).flex_1())
                            .when(t.expanded_preset.is_some(), |d| {
                                d.child(
                                    btn("collapse-preset")
                                        .h(px(26.))
                                        .text_size(px(12.))
                                        .child(icon("\u{e70e}"))
                                        .child("Collapse")
                                        .on_click(cx.listener(|s, _, _, cx| s.collapse_preset(cx))),
                                )
                            }),
                    );
                }
                if ids.is_empty() {
                    let (title, hint) = if browse && !t.draft.is_empty() {
                        (
                            "No matching presets",
                            "Search by preset name, character or Global.",
                        )
                    } else if browse {
                        (
                            "No presets yet",
                            "Pick a character or Global, then save your setup.",
                        )
                    } else {
                        (
                            "No presets here yet",
                            if creating {
                                "Enter a name above to save the current setup."
                            } else {
                                "Save your current setup to switch back to it later."
                            },
                        )
                    };
                    list = list.child(
                        col()
                            .items_center()
                            .mt_5()
                            .gap_2()
                            .child(text(title, 18., WHITE))
                            .child(text(hint, 13., DIM)),
                    );
                }
                for (pos, i) in ids.into_iter().enumerate() {
                    list = list.child(self.motion.slide(
                        format!(
                            "preset-{:?}-{}",
                            t.settings.presets[i].agent, t.settings.presets[i].name
                        ),
                        self.preset_row(i, pos, cx),
                    ));
                }
            }
            Page::Repair => {
                let b = &t.bulk;
                let mut bar = row().gap_2().child(
                    text(
                        if running {
                            "Applying verified fixes…"
                        } else {
                            if t.repair_selection.is_some() {
                                "Backups saved for changes"
                            } else {
                                "Includes disabled mods"
                            }
                        },
                        13.,
                        DIM,
                    )
                    .flex_1()
                    .truncate(),
                );
                if running {
                    bar = bar.child(
                        btn("stop")
                            .child("Stop after this mod")
                            .on_click(cx.listener(|s, _, _, _| {
                                if let Some(token) = &s.tools.bulk.stop {
                                    token.store(true, Ordering::Release)
                                }
                            })),
                    )
                } else {
                    bar = bar
                        .when(b.undoable, |d| {
                            d.child(
                                btn("rollback-batch")
                                    .child("Roll back last batch")
                                    .on_click(cx.listener(|s, _, _, cx| s.begin_bulk(true, cx))),
                            )
                        })
                        .child(
                            primary("repair-all")
                                .child(if t.repair_selection.is_some() {
                                    "Repair selected"
                                } else if t.global {
                                    "Repair all"
                                } else {
                                    "Repair character"
                                })
                                .on_click(cx.listener(|s, _, _, cx| s.begin_bulk(false, cx))),
                        )
                }
                body = body.child(bar);
                if b.total > 0 {
                    body = body
                        .child(text(
                            format!(
                                "{}   {}/{}   ·   {} changes   ·   {} notes   ·   {} failed",
                                b.summary, b.done, b.total, b.changes, b.notes, b.failures
                            ),
                            14.,
                            accent(),
                        ))
                        .child(
                            div().rounded_full().bg(rgb(LINE)).h(px(5.)).child(
                                div()
                                    .rounded_full()
                                    .h_full()
                                    .bg(rgb(accent()))
                                    .w(relative(b.done as f32 / b.total as f32)),
                            ),
                        );
                }
                for (i, (name, msg, path)) in b.rows.iter().enumerate().rev() {
                    let path = path.clone();
                    list = list.child(
                        self.motion.slide(
                            format!("bulk-{i}-{name}"),
                            row()
                                .flex_none()
                                .gap_2()
                                .rounded(px(10.))
                                .bg(rgb(PANEL))
                                .p_2()
                                .child(text(name.clone(), 13., WHITE).flex_1().truncate())
                                .child(text(msg.clone(), 12., DIM))
                                .when(!path.as_os_str().is_empty(), |d| {
                                    d.child(btn(("report", i)).child("Log").on_click(
                                        move |_, _, _| {
                                            let _ = Command::new("notepad.exe").arg(&path).spawn();
                                        },
                                    ))
                                }),
                        ),
                    )
                }
            }
            Page::Folders => unreachable!(),
            Page::Sound => {
                top = top.child(
                    btn("sound")
                        .child(if t.settings.sound { "On" } else { "Off" })
                        .child(self.motion.track(usize::MAX - 2, t.settings.sound))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.tools.settings.sound = !s.tools.settings.sound;
                            s.motion.flip(usize::MAX - 2, s.tools.settings.sound);
                            s.save_tools();
                            s.chime(true);
                            cx.notify()
                        })),
                );
                let mut volume = row().gap_1().child(text("Volume", 14., WHITE).mr_3());
                for level in [10usize, 25, 50, 75, 100] {
                    volume = volume.child(
                        control(
                            ("volume", level),
                            if t.settings.volume.unwrap_or(25) == level as u8 {
                                Face::Accent
                            } else {
                                Face::Black
                            },
                        )
                        .child(format!("{level}%"))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.tools.settings.volume = Some(level as u8);
                            s.save_tools();
                            s.chime(true);
                            cx.notify()
                        })),
                    )
                }
                body = body
                    .child(text(
                        "Short electronic cues for selections, switches and completed installs.",
                        13.,
                        DIM,
                    ))
                    .child(volume)
            }
        }
        let mut screen = col()
            .size_full()
            .px_4()
            .gap_3()
            .child(nav)
            .child(top)
            .child(body.child(list))
            .when(page==Page::Updates, |d|d.child(self.power_button(cx)));
        if !t.note.is_empty() {
            screen = screen.child(text(t.note.clone(), 13., WHITE).truncate().mb_2())
        }
        if self.transfer.is_some() {
            screen = screen.child(self.transfer_bar(cx))
        }
        screen.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Preset, PresetView, Tools};
    #[test]
    fn browse_keeps_original_ids_across_scopes_and_filters() {
        let mut t = Tools::default();
        for (agent, name) in [
            (Some("Belle"), "School"),
            (None, "Weekend"),
            (Some("Anby"), "School"),
            (Some("Belle"), "Beach"),
        ] {
            t.settings.presets.push(Preset {
                looks: Default::default(),
                accent: 0,
                name: name.into(),
                agent: agent.map(str::to_owned),
                enabled: Default::default(),
            });
        }
        assert_eq!(t.visible_presets("Belle"), vec![3, 0]);
        t.presets_view = PresetView::Global;
        assert_eq!(t.visible_presets("Belle"), vec![1]);
        t.presets_view = PresetView::Browse;
        assert_eq!(t.visible_presets("Belle"), vec![1, 2, 3, 0]);
        t.draft = " SCHOOL ".into();
        assert_eq!(t.visible_presets("Belle"), vec![2, 0]);
        t.draft = "anby".into();
        assert_eq!(t.visible_presets("Belle"), vec![2]);
    }
}
