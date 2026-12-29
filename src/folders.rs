//! Sidebar collections refer to stable mod identities. Physical paths remain
//! under their original character so ZZMI, presets and rollback stay intact.
use super::*;
use preset_edit::Choice;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[path = "folder_drag.rs"]
mod drag;

const COLORS: [u32; 7] = [
    0xffcc40, 0x55d7ff, 0xbf98ff, 0xff9161, 0x69edb1, 0xff89bd, 0xc0ed30,
];
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    #[default]
    Mods,
    Characters,
}

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Self::Mods => "Mods",
            Self::Characters => "Characters",
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Self::Mods => "\u{e8a9}",
            Self::Characters => "\u{e716}",
        }
    }
}

#[path = "folder_browser.rs"]
mod browser;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Folder {
    pub name: String,
    #[serde(default)]
    kind: Kind,
    #[serde(default)]
    pub color: usize,
    #[serde(default)]
    pub members: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub characters: BTreeSet<String>,
}
impl Folder {
    // A roster entry may deliberately have no linked mods. Older folders
    // derive their characters from links until their first roster edit.
    fn roster(&self) -> BTreeMap<String, String> {
        let mut names = self
            .characters
            .iter()
            .map(|n| (n.to_lowercase(), n.clone()))
            .collect::<BTreeMap<_, _>>();
        for key in &self.members {
            if let Some((name, _)) = key.split_once('/') {
                names
                    .entry(name.to_lowercase())
                    .or_insert_with(|| name.to_owned());
            }
        }
        names
    }
    fn set_roster(&mut self, names: &BTreeMap<String, String>) {
        self.characters = names.values().cloned().collect();
        self.members.retain(|key| {
            key.split_once('/')
                .is_some_and(|(agent, _)| names.contains_key(&agent.to_lowercase()))
        });
    }
    fn tint(&self) -> u32 {
        COLORS[self.color % COLORS.len()]
    }
    fn apply(&mut self, keys: &BTreeSet<String>) {
        if keys.is_subset(&self.members) {
            self.members.retain(|k| !keys.contains(k))
        } else {
            self.members.extend(keys.iter().cloned())
        }
    }
}
pub(super) fn merge(
    local: &mut Vec<Folder>,
    incoming: &[Folder],
    links: &BTreeMap<String, String>,
) {
    for f in incoming {
        let keys = f.members.iter().map(|k| links.get(k).unwrap_or(k).clone());
        if let Some(old) = local
            .iter_mut()
            .find(|row| row.name.to_lowercase() == f.name.to_lowercase())
        {
            old.members.extend(keys);
            old.characters.extend(f.characters.iter().cloned());
        } else {
            local.push(Folder {
                name: f.name.clone(),
                color: f.color,
                kind: f.kind,
                members: keys.collect(),
                characters: f.characters.clone(),
            });
        }
    }
}

fn folder_knob(i: usize) -> usize {
    usize::MAX / 2 + i
}

pub(super) enum Dialog {
    Edit(Option<usize>),
    Delete(usize),
    Pick,
}
#[derive(Default)]
pub(super) struct State {
    index: usize,
    position: usize,
    generation: u64,
    catalog: Option<Vec<Choice>>,
    failure: Option<String>,
    pub dialog: Option<Dialog>,
    keys: BTreeSet<String>,
    draft: String,
    color: usize,
    kind: Kind,
    scope: browser::Scope,
    before_pick: Option<(browser::Scope, String, ScrollHandle)>,
    warning: String,
    feedback: Option<(String, bool)>,
    notice_id: u64,
    pub(super) editor_from_folder: bool,
    pub(super) store_from_folder: bool,
    picked_agents: BTreeMap<String, String>,
    query: String,
    choosing: bool,
    pending: BTreeSet<String>,
    typing: bool,
    scroll: ScrollHandle,
}

impl State {
    fn moved(&mut self, from: &std::path::Path, to: &std::path::Path) -> Option<(usize, bool)> {
        // An older background scan must never replace a just-toggled state.
        self.generation = self.generation.wrapping_add(1);
        let key = collection::key(from);
        if let Some((i, row)) = self
            .catalog
            .iter_mut()
            .flatten()
            .enumerate()
            .find(|(_, r)| r.key == key)
        {
            if let Some(rel) = row.cover.as_ref().and_then(|p| p.strip_prefix(from).ok()) {
                row.cover = Some(to.join(rel));
            }
            row.live = collection::active(to);
            return Some((folder_knob(i), row.live));
        }
        None
    }
}
fn name_ok(name: &str, all: &[Folder], edit: Option<usize>) -> Result<String, &'static str> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 48 || name.chars().any(|c| c.is_control()) {
        return Err("Enter a folder name up to 48 characters.");
    }
    if all
        .iter()
        .enumerate()
        .any(|(i, f)| Some(i) != edit && f.name.to_lowercase() == name.to_lowercase())
    {
        return Err("A folder already has that name.");
    }
    Ok(name.into())
}
impl Ui {
    fn viewing_folder(&self) -> bool {
        self.tools.page == Some(manager::Page::Folders)
    }
    pub(super) fn first_folder_hit(&self, partial: bool) -> Option<usize> {
        let q = self.filter.to_lowercase();
        self.tools.settings.mod_folders.iter().position(|f| {
            if partial {
                f.name.to_lowercase().contains(&q)
            } else {
                f.name.to_lowercase() == q
            }
        })
    }
    pub(super) fn folder_section_visible(&self) -> bool {
        self.filter.is_empty() || self.first_folder_hit(true).is_some()
    }
    fn save_groups(&mut self, next: Vec<Folder>, expand: bool) -> bool {
        let settings = &mut self.tools.settings;
        let old = std::mem::replace(&mut settings.mod_folders, next);
        let folded = settings.fold_folders;
        if expand {
            settings.fold_folders = false
        }
        if let Err(e) = settings.save() {
            settings.mod_folders = old;
            settings.fold_folders = folded;
            self.folders.warning = format!("Could not save folders · {e}");
            self.say(self.folders.warning.clone(), true);
            return false;
        }
        self.folders.warning.clear();
        true
    }
    pub(super) fn open_folder(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.tools.bulk.stop.is_some()
            || self.check.busy
            || self.storage.deleting
            || self.tools.settings.mod_folders.get(i).is_none()
        {
            return;
        }
        if self.folders.editor_from_folder {
            self.expanded = None;
            self.folders.editor_from_folder = false;
        }
        if self.folders.store_from_folder {
            self.return_to_folder_picker(cx);
        } else {
            self.open_tools(manager::Page::Folders, cx);
        }
        self.folders.index = i;
        self.folders.store_from_folder = false;
        self.folders.feedback = None;
        self.folders.dialog = None;
        self.folders.keys.clear();
        self.folders.reset_scope();
        self.folders.before_pick = None;
        self.folders.pending.clear();
        self.folders.picked_agents.clear();
        self.folders.choosing = false;
        self.folders.warning.clear();
        self.reload_folder(cx);
    }
    fn reload_folder(&mut self, cx: &mut Context<Self>) {
        self.folders.catalog = None;
        self.scan_folder(cx);
    }
    pub(super) fn scan_folder(&mut self, cx: &mut Context<Self>) {
        self.folders.generation = self.folders.generation.wrapping_add(1);
        let generation = self.folders.generation;
        self.folders.failure = None;
        let settings = self.tools.settings.clone();
        cx.spawn(async move |this, cx| {
            let rows = cx
                .background_executor()
                .spawn(async move { preset_edit::choices(collection::folders()?, &settings) })
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.folders.generation != generation {
                    return;
                }
                match rows {
                    Ok(rows) => s.folders.catalog = Some(rows),
                    Err(e) => s.folders.failure = Some(e.to_string()),
                }
                cx.notify()
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn folder_moved(&mut self, from: &std::path::Path, to: &std::path::Path) {
        if self.tools.page != Some(manager::Page::Folders) {
            return;
        }
        if let Some((id, on)) = self.folders.moved(from, to) {
            self.motion.flip(id, on);
        }
    }
    fn folder_feedback(&mut self, cx: &mut Context<Self>) {
        self.folders.feedback = Some((self.status.clone(), self.error));
        self.folders.notice_id = self.folders.notice_id.wrapping_add(1);
        let id = self.folders.notice_id;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |s, cx| {
                if s.folders.notice_id == id {
                    s.folders.feedback = None;
                    cx.notify()
                }
            });
        })
        .detach()
    }
    fn toggle_member(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.outfit.busy || self.storage.deleting || self.folders.choosing {
            return;
        }
        let Some(row) = self.folders.catalog.iter().flatten().find(|r| r.key == key) else {
            return;
        };
        let name = other::route(&row.agent);
        let Some(agent) = self
            .agents
            .iter()
            .position(|a| a.name.eq_ignore_ascii_case(name))
        else {
            return;
        };
        let group = items(name);
        if let Some(i) = group
            .iter()
            .position(|m| collection::key(&m.path) == key && m.enabled == row.live)
        {
            self.switch_in(i, Some((agent, &group)), cx);
        } else {
            self.say("Mod changed elsewhere · Refreshing folder", true);
            self.reload_folder(cx);
        }
        self.folder_feedback(cx);
        cx.notify();
    }
    fn visit_member(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(row) = self.folders.catalog.as_ref().and_then(|v| v.get(index)) else {
            return;
        };
        let key = row.key.clone();
        let Some(i) = self
            .agents
            .iter()
            .position(|a| a.name.eq_ignore_ascii_case(other::route(&row.agent)))
        else {
            self.say("Character unavailable · Refresh this folder", true);
            cx.notify();
            return;
        };
        self.select_library(i, true, cx);
        self.expanded = self
            .mods
            .iter()
            .position(|m| collection::key(&m.path) == key);
        self.folders.feedback = None;
        if self.expanded.is_none() {
            self.folders.feedback = Some(("Mod unavailable · Check Archive".into(), true));
            self.close_editor(cx);
        }
        cx.notify()
    }
    pub(super) fn close_editor(&mut self, cx: &mut Context<Self>) {
        self.capture = None;
        self.confirm = false;
        self.expanded = None;
        self.outfit.dismiss();
        if std::mem::take(&mut self.folders.editor_from_folder)
            && self.folders.index < self.tools.settings.mod_folders.len()
        {
            self.open_tools(manager::Page::Folders, cx);
            // Keep the existing grid mounted until refreshed covers, paths and
            // enabled flags arrive. Its search and ScrollHandle belong to the folder.
            self.scan_folder(cx);
        }
        cx.notify()
    }
    pub(super) fn organize_mods(&mut self, keys: BTreeSet<String>, cx: &mut Context<Self>) {
        if keys.is_empty() {
            return;
        }
        self.tools.menu = None;
        self.tools.typing = false;
        self.field = Field::None;
        self.folders.keys = keys;
        self.folders.warning.clear();
        self.folders.dialog = Some(Dialog::Pick);
        if self.tools.settings.mod_folders.is_empty() {
            self.edit_folder(None, cx)
        }
        cx.notify()
    }
    fn edit_folder(&mut self, id: Option<usize>, cx: &mut Context<Self>) {
        self.field = Field::None;
        self.folders.warning.clear();
        if self.folders.dialog.is_none() {
            self.folders.keys.clear()
        }
        let all = &self.tools.settings.mod_folders;
        let old = id.and_then(|i| all.get(i));
        self.folders.position = id.unwrap_or(all.len());
        self.folders.kind = old.map_or(Kind::Mods, |f| f.kind);
        self.folders.color = old.map_or(all.len() % COLORS.len(), |f| f.color);
        self.folders.draft = old.map_or(String::new(), |f| f.name.clone());
        self.folders.dialog = Some(Dialog::Edit(id));
        cx.notify()
    }
    fn apply_folder_edit(&mut self, cx: &mut Context<Self>) {
        let mut next = self.tools.settings.mod_folders.clone();
        let i = match self.folders.dialog {
            Some(Dialog::Edit(id)) => {
                let name = match name_ok(&self.folders.draft, &next, id) {
                    Ok(name) => name,
                    Err(msg) => {
                        self.folders.warning = msg.into();
                        cx.notify();
                        return;
                    }
                };
                if let Some(i) = id {
                    let Some(f) = next.get_mut(i) else { return };
                    f.name = name;
                    f.color = self.folders.color;
                    f.kind = self.folders.kind;
                    let dest = self.folders.position.min(next.len() - 1);
                    let moved = next.remove(i);
                    next.insert(dest, moved);
                    dest
                } else {
                    next.push(Folder {
                        name,
                        color: self.folders.color,
                        kind: self.folders.kind,
                        members: self.folders.keys.clone(),
                        characters: Default::default(),
                    });
                    next.len() - 1
                }
            }
            Some(Dialog::Delete(i)) if i < next.len() => {
                next.remove(i);
                if self.save_groups(next, false) {
                    self.folders.dialog = None;
                    self.tools.page = None;
                    self.say("Folder removed · Mods kept", false)
                }
                cx.notify();
                return;
            }
            _ => return,
        };
        let create = matches!(self.folders.dialog, Some(Dialog::Edit(None)));
        let changed_kind = !create
            && self
                .tools
                .settings
                .mod_folders
                .get(self.folders.index)
                .is_some_and(|f| f.kind != self.folders.kind);
        if self.save_groups(next, true) {
            self.folders.dialog = None;
            if !create {
                self.folders.index = i;
                if changed_kind {
                    self.folders.reset_scope();
                }
            }
            if create {
                self.filter.clear();
                self.sidebar_scroll.scroll_to_item(0);
                if self.folders.keys.is_empty() {
                    self.open_folder(i, cx);
                    if self.viewing_folder() {
                        self.choose_members(true, cx);
                    }
                } else {
                    self.say(
                        format!("Saved to {}", self.tools.settings.mod_folders[i].name),
                        false,
                    );
                    self.exit_selection();
                }
            }
            self.folders.keys.clear();
        }
        cx.notify();
    }
    fn pick_folder(&mut self, i: usize, cx: &mut Context<Self>) {
        let mut next = self.tools.settings.mod_folders.clone();
        let Some(folder) = next.get_mut(i) else {
            return;
        };
        folder.apply(&self.folders.keys);
        if self.save_groups(next, true) {
            self.chime(false);
        }
        cx.notify()
    }
    fn choose_members(&mut self, on: bool, cx: &mut Context<Self>) {
        if on {
            let Some(f) = self.tools.settings.mod_folders.get(self.folders.index) else {
                return;
            };
            self.folders.pending = f.members.clone();
            self.folders.picked_agents = f.roster();
            self.folders.begin_pick();
        } else {
            self.folders.end_pick(false);
        }
        self.folders.warning.clear();
        self.field = Field::None;
        cx.notify()
    }
    fn finish_members(&mut self, cx: &mut Context<Self>) {
        let mut next = self.tools.settings.mod_folders.clone();
        let Some(f) = next.get_mut(self.folders.index) else {
            return;
        };
        let scoped = self.folders.scope.agent.clone();
        if f.kind == Kind::Characters && scoped.is_none() {
            f.set_roster(&self.folders.picked_agents);
        } else {
            f.members = self.folders.pending.clone();
            if let Some(name) = &scoped {
                f.characters.insert(name.clone());
            }
        }
        if self.save_groups(next, false) {
            self.folders.end_pick(scoped.is_none());
            if scoped.is_some() {
                self.folders.query.clear();
                self.folders.scroll = ScrollHandle::new();
            }
            self.field = Field::None;
            self.chime(true);
        }
        cx.notify()
    }
    pub(super) fn folder_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) {
        if let Some(dialog) = &self.folders.dialog {
            if k.key == "escape" {
                self.folders.dialog = None
            } else if matches!(dialog, Dialog::Edit(_)) {
                if k.key == "enter" {
                    self.apply_folder_edit(cx)
                } else {
                    Self::type_preset_name(&mut self.folders.draft, k, cx);
                    self.folders.warning.clear()
                }
            }
        } else if k.key == "escape" {
            if self.folders.scope.agent.is_some() && self.folders.choosing {
                self.choose_members(false, cx);
            } else if self.folders.scope.agent.is_some() {
                self.folders.back_to_agents();
            } else if !self.folders.query.is_empty() {
                self.folders.query.clear();
                self.folders.scroll = ScrollHandle::new()
            } else if self.folders.choosing {
                self.choose_members(false, cx)
            } else {
                self.tools.page = None
            }
        } else if k.modifiers.control
            && k.key == "z"
            && !self.folders.choosing
            && self.undo.is_some()
        {
            self.undo(cx);
            self.folder_feedback(cx);
            self.reload_folder(cx);
        } else if k.modifiers.control
            && matches!(k.key.as_str(), "left" | "right")
            && !self.folders.choosing
        {
            if let Some((prev, next)) = self.adjacent_agents() {
                self.jump_agent(if k.key == "left" { prev } else { next }, cx);
            }
        } else if k.modifiers.control && k.key == "f" {
            self.folders.typing = true
        } else if k.key == "enter" {
            if k.modifiers.control && self.folders.choosing {
                self.finish_members(cx);
            } else if let Some(f) = self.tools.settings.mod_folders.get(self.folders.index)
                && let Some(rows) = self.folders.catalog.as_deref()
            {
                let keys = if self.folders.choosing {
                    &self.folders.pending
                } else {
                    &f.members
                };
                let hits = browser::visible(
                    rows,
                    keys,
                    self.folders.choosing,
                    self.folders.scope.agent.as_deref(),
                    &self.folders.query,
                );
                if f.kind == Kind::Characters && self.folders.scope.agent.is_none() {
                    if let Some((name, _)) = self
                        .roster_cards(rows, &hits, f, self.folders.choosing, &self.folders.query)
                        .into_iter()
                        .next()
                    {
                        self.choose_agent(name, cx)
                    }
                } else if let [i] = hits.as_slice() {
                    if self.folders.choosing {
                        let key = rows[*i].key.clone();
                        if !self.folders.pending.remove(&key) {
                            self.folders.pending.insert(key);
                        }
                    } else if self.folders.scope.agent.is_some() {
                        let key = rows[*i].key.clone();
                        self.toggle_member(&key, cx);
                    } else {
                        self.visit_member(*i, cx);
                    }
                }
            }
        } else if self.field == Field::None {
            self.folders.typing = true;
            Self::type_preset_name(&mut self.folders.query, k, cx);
            self.folders.scroll = ScrollHandle::new()
        }
        cx.notify()
    }
    pub(super) fn folder_section(&self, cx: &mut Context<Self>) -> Div {
        let dragging = cx.has_active_drag();
        let q = if dragging {
            String::new()
        } else {
            self.filter.to_lowercase()
        };
        let settings = &self.tools.settings;
        let folded = !dragging && settings.fold_folders && q.is_empty();
        let header = row()
            .group("folder-create-row")
            .h(px(26.))
            .gap_1()
            .child(
                row()
                    .id("fold-collections")
                    .flex_1()
                    .gap_2()
                    .pl_2()
                    .h_full()
                    .items_center()
                    .cursor_pointer()
                    .rounded(px(7.))
                    .hover(|d| d.bg(rgb(PANEL)))
                    .child(skin::slashes(COLORS[0]))
                    .child(
                        text("FOLDERS", 10.5, WHITE)
                            .font_family(skin::DISPLAY)
                            .font_weight(FontWeight::BLACK)
                            .italic(),
                    )
                    .child(div().flex_1().h(px(4.)).bg(pattern_slash(
                        rgba(0xffffff29).into(),
                        2.,
                        3.,
                    )))
                    .child(
                        icon(if folded { "\u{e70d}" } else { "\u{e70e}" })
                            .text_color(rgb(DIM))
                            .mr_1(),
                    )
                    .on_click(cx.listener(|s, _, _, cx| {
                        if !s.filter.is_empty() {
                            s.filter.clear();
                            s.tools.settings.fold_folders = false
                        } else {
                            s.tools.settings.fold_folders = !s.tools.settings.fold_folders
                        }
                        s.save_tools();
                        cx.notify()
                    })),
            )
            .child(
                row()
                    .id("create-folder")
                    .opacity(0.85)
                    .group_hover("folder-create-row", |v| v.opacity(1.))
                    .size(px(24.))
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .text_color(rgb(COLORS[0]))
                    .bg(rgb(DARK))
                    .tooltip(|_, cx| cx.new(|_| polish::Tip("Create a folder")).into())
                    .hover(|d| d.bg(rgb(COLORS[0])).text_color(rgb(DARK)))
                    .child(icon("\u{e710}"))
                    .on_click(cx.listener(|s, _, _, cx| s.edit_folder(None, cx))),
            );
        let header = if dragging {
            drag::target(
                row()
                    .id("drop-new-folder")
                    .h(px(30.))
                    .px_2()
                    .gap_2()
                    .rounded_full()
                    .border_2()
                    .border_color(rgb(LINE))
                    .bg(rgb(DARK))
                    .child(icon("\u{e710}").text_color(rgb(accent())))
                    .child(
                        text("New folder", 13., WHITE)
                            .font_family(skin::DISPLAY)
                            .font_weight(FontWeight::BLACK)
                            .italic(),
                    ),
                None,
                cx,
            )
            .into_any_element()
        } else {
            header.into_any_element()
        };
        let mut group = col().flex_none().gap(px(2.)).child(header);
        if !folded {
            for (i, f) in settings.mod_folders.iter().enumerate() {
                if !f.name.to_lowercase().contains(&q) {
                    continue;
                }
                let selected = (self.viewing_folder()
                    || (self.folders.store_from_folder
                        && self.shop
                        && self.tools.page.is_none()
                        && !self.show_queue
                        && !self.storage.open
                        && !self.check.open))
                    && self.folders.index == i;
                let fg = if selected { DARK } else { WHITE };
                let title =
                    fitted_label(cx, &f.name, self.rail() - 99., 13., FontWeight::BLACK, true);
                let clipped = title.as_ref() != f.name.as_str();
                let full = f.name.clone();
                let item = row()
                    .id(("folder-link", i))
                    .group("folder-count")
                    .w_full()
                    .h(px(33.))
                    .gap_2()
                    .px_2()
                    .rounded_full()
                    .cursor_pointer()
                    .relative()
                    .bg(rgb(if selected { f.tint() } else { SIDE }))
                    .when(!selected && !dragging, |d| {
                        d.child(skin::surface(skin::Surface::Choice, 17.).opacity(0.62))
                    })
                    .when(!selected, |d| d.hover(|h| h.bg(rgb(0x303033))))
                    .child(if f.kind == Kind::Characters {
                        icon(f.kind.icon()).w(px(17.)).text_color(rgb(if selected {
                            DARK
                        } else {
                            f.tint()
                        }))
                    } else {
                        div().size(px(17.)).child(
                            svg()
                                .path("folder")
                                .size(px(17.))
                                .text_color(rgb(if selected { DARK } else { f.tint() })),
                        )
                    })
                    .child(
                        text(title, 13., fg)
                            .font_family(skin::DISPLAY)
                            .italic()
                            .font_weight(FontWeight::BLACK)
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden(),
                    )
                    .child(
                        row()
                            .opacity(0.)
                            .group_hover("folder-count", |v| v.opacity(1.))
                            .h(px(20.))
                            .min_w(px(22.))
                            .px_1()
                            .bg(rgb(DARK))
                            .rounded_full()
                            .justify_center()
                            .child(
                                text(
                                    if f.kind == Kind::Characters {
                                        f.roster().len()
                                    } else {
                                        f.members.len()
                                    }
                                    .to_string(),
                                    11.,
                                    WHITE,
                                )
                                .font_weight(FontWeight::BOLD),
                            ),
                    )
                    .when(clipped, |r| {
                        r.tooltip(move |_, cx| cx.new(|_| polish::DetailTip(full.clone())).into())
                    })
                    .on_click(cx.listener(move |s, _, _, cx| s.open_folder(i, cx)));
                let item = if dragging {
                    drag::target(
                        item.border_2().border_color(rgb(LINE)).px(px(6.)),
                        Some(f),
                        cx,
                    )
                } else {
                    item
                };
                group = group.child(self.motion.slide(format!("collection-{}", f.name), item));
            }
        }
        group
    }
    pub(super) fn folder_dialog(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.folders;
        let all = &self.tools.settings.mod_folders;
        let mut panel = preferences::panel(400.).on_mouse_down_out(cx.listener(|s, _, _, cx| {
            s.folders.dialog = None;
            cx.notify()
        }));
        let cancel = btn("folder-cancel")
            .child("Cancel")
            .on_click(cx.listener(|s, _, _, cx| {
                s.folders.dialog = None;
                cx.notify()
            }));
        let confirm =
            primary("folder-ok").on_click(cx.listener(|s, _, _, cx| s.apply_folder_edit(cx)));
        match state.dialog {
            Some(Dialog::Pick) => {
                let mut list = col()
                    .id("folder-destinations")
                    .gap_1()
                    .max_h(px(250.))
                    .overflow_y_scroll();
                for (i, f) in all.iter().enumerate() {
                    let count = state.keys.intersection(&f.members).count();
                    let all_in = count == state.keys.len();
                    let label = if all_in {
                        "Remove"
                    } else if count > 0 {
                        "Add rest"
                    } else {
                        "Add"
                    };
                    list = list.child(
                        skin::command(("destination", i), "folder", f.tint())
                            .flex_none()
                            .child(
                                text(
                                    fitted_label(cx, &f.name, 192., 13., FontWeight::BOLD, false),
                                    13.,
                                    WHITE,
                                )
                                .flex_1()
                                .font_weight(FontWeight::BOLD),
                            )
                            .child(text(label, 12., if all_in { 0xffad98 } else { accent() }))
                            .on_click(cx.listener(move |s, _, _, cx| s.pick_folder(i, cx))),
                    );
                }
                panel = panel
                    .child(text("Organize in folders", 21., WHITE))
                    .child(text(
                        format!("{} selected  ·  Changes save immediately", state.keys.len()),
                        13.,
                        DIM,
                    ))
                    .child(list)
                    .child(
                        row()
                            .child(
                                btn("new-collection")
                                    .child("+ New folder")
                                    .on_click(cx.listener(|s, _, _, cx| s.edit_folder(None, cx))),
                            )
                            .child(div().flex_1())
                            .child(primary("done-organize").child("Done").on_click(cx.listener(
                                |s, _, _, cx| {
                                    s.folders.dialog = None;
                                    s.exit_selection();
                                    cx.notify()
                                },
                            ))),
                    );
            }
            Some(Dialog::Delete(i)) => {
                panel = panel
                    .child(text("Remove folder?", 21., WHITE))
                    .child(text(
                        fitted_label(cx, &all[i].name, 340., 16., FontWeight::BLACK, true),
                        16.,
                        all[i].tint(),
                    ))
                    .child(text(
                        "All mods and their settings will stay in your library.",
                        13.,
                        DIM,
                    ))
                    .child(
                        row()
                            .gap_2()
                            .child(div().flex_1())
                            .child(cancel)
                            .child(confirm.child("Remove folder")),
                    );
            }
            Some(Dialog::Edit(id)) => {
                let mut dots = row().gap_2();
                for (j, &color) in COLORS.iter().enumerate() {
                    dots = dots.child(
                        row()
                            .id(("folder-color", j))
                            .size(px(32.))
                            .rounded_full()
                            .justify_center()
                            .cursor_pointer()
                            .bg(rgb(color))
                            .hover(|d| d.border_2().border_color(rgb(WHITE)))
                            .when(j == state.color, |d| {
                                d.child(icon("\u{e73e}").text_color(rgb(DARK)))
                            })
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.folders.color = j;
                                cx.notify()
                            })),
                    )
                }
                panel = panel
                    .child(text(
                        if id.is_some() {
                            "Edit folder"
                        } else {
                            "New folder"
                        },
                        21.,
                        WHITE,
                    ))
                    .child(
                        row()
                            .rounded_full()
                            .h(px(42.))
                            .px_3()
                            .bg(rgb(DARK))
                            .gap_2()
                            .border_1()
                            .border_color(rgb(COLORS[state.color % COLORS.len()]))
                            .child(
                                svg()
                                    .path("folder")
                                    .size(px(17.))
                                    .text_color(rgb(COLORS[state.color % COLORS.len()])),
                            )
                            .child(self.motion.entry(&state.draft, "Folder name", true, true)),
                    )
                    .child(self.kind_picker(cx))
                    .child(dots);
                if let Some(i) = id {
                    let pos = state.position;
                    let count = all.len();
                    panel = panel.child(
                        row()
                            .gap_1()
                            .child(
                                btn("folder-earlier")
                                    .child("↑ Up")
                                    .when(pos == 0, |d| d.opacity(0.35))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.folders.position = pos.saturating_sub(1);
                                        cx.notify()
                                    })),
                            )
                            .child(
                                btn("folder-later")
                                    .child("↓ Down")
                                    .when(pos + 1 == count, |d| d.opacity(0.35))
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.folders.position = (pos + 1).min(count - 1);
                                        cx.notify()
                                    })),
                            )
                            .child(text(format!("{} / {}", pos + 1, count), 12., DIM).ml_1())
                            .child(div().flex_1())
                            .child(
                                btn("forget-folder")
                                    .text_color(rgb(0xff9473))
                                    .child("Remove…")
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.folders.dialog = Some(Dialog::Delete(i));
                                        cx.notify()
                                    })),
                            ),
                    );
                } else if !state.keys.is_empty() {
                    panel = panel.child(text(
                        format!("Include {} selected", state.keys.len()),
                        13.,
                        DIM,
                    ))
                }
                panel = panel.child(
                    row()
                        .gap_2()
                        .child(div().flex_1())
                        .child(cancel)
                        .child(confirm.child(if id.is_some() { "Save" } else { "Create" })),
                );
            }
            None => {}
        }
        if !state.warning.is_empty() {
            panel = panel.child(text(state.warning.clone(), 12., 0xff9975))
        }
        preferences::modal().child(panel)
    }
    fn repair_group(&mut self, cx: &mut Context<Self>) {
        if !self.tools.settings.repair_alpha {
            return;
        }
        let Some(f) = self.tools.settings.mod_folders.get(self.folders.index) else {
            return;
        };
        let Ok(map) = collection::folders().and_then(collection::unique) else {
            self.folders.failure = Some("Could not read the mod library".into());
            cx.notify();
            return;
        };
        let paths = f
            .members
            .iter()
            .filter(|key| {
                self.folders.scope.agent.as_ref().is_none_or(|a| {
                    key.split_once('/')
                        .is_some_and(|(name, _)| name.eq_ignore_ascii_case(a))
                })
            })
            .filter_map(|k| map.get(k).cloned())
            .collect::<Vec<_>>();
        if paths.is_empty() {
            self.folders.failure = Some("No installed mods in this folder".into());
            cx.notify();
            return;
        }
        self.open_tools(manager::Page::Repair, cx);
        self.tools.global = false;
        self.tools.repair_selection = Some(paths);
        cx.notify()
    }
    pub(super) fn folder_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.folders;
        let Some(f) = self.tools.settings.mod_folders.get(state.index) else {
            return text("Choose another folder", 16., DIM)
                .m_4()
                .into_any_element();
        };
        let choices = state.catalog.as_deref().unwrap_or_default();
        let choosing = state.choosing;
        let selected = if choosing { &state.pending } else { &f.members };
        let live = choices.iter().filter(|v| selected.contains(&v.key)).count();
        let missing = selected.len().saturating_sub(live);
        let scope = state.scope.agent.as_deref();
        let grouped = f.kind == Kind::Characters && scope.is_none();
        let label = if choosing && grouped {
            let count = state.picked_agents.len();
            format!(
                "{count} {} selected",
                if count == 1 {
                    "character"
                } else {
                    "characters"
                }
            )
        } else if choosing && scope.is_some() {
            let count = choices
                .iter()
                .filter(|r| Some(r.agent.as_str()) == scope && selected.contains(&r.key))
                .count();
            format!("{}  /  Add mods  ·  {count} selected", f.name)
        } else if choosing {
            format!(
                "{} {} selected",
                state.pending.len(),
                if state.pending.len() == 1 {
                    "mod"
                } else {
                    "mods"
                }
            )
        } else if state.catalog.is_none() {
            "Reading library…".to_string()
        } else if let Some(agent) = scope {
            let count = choices
                .iter()
                .filter(|v| v.agent.eq_ignore_ascii_case(agent) && selected.contains(&v.key))
                .count();
            format!(
                "{}  ·  {count} {}",
                f.name,
                if count == 1 { "mod" } else { "mods" }
            )
        } else if missing > 0 {
            format!("{live} installed  ·  {missing} unavailable")
        } else if grouped {
            let count = f.roster().len();
            format!(
                "{count} {}  ·  {live} {}",
                if count == 1 {
                    "character"
                } else {
                    "characters"
                },
                if live == 1 { "mod" } else { "mods" }
            )
        } else {
            format!(
                "{} {}  ·  {} enabled",
                live,
                if live == 1 { "mod" } else { "mods" },
                choices
                    .iter()
                    .filter(|v| v.live && selected.contains(&v.key))
                    .count()
            )
        };
        let short = self.layout_width() < 815.;
        let space = self.width
            - self.rail()
            - if choosing {
                235.
            } else if short {
                244.
            } else {
                330.
            };
        let mut top = row()
            .flex_none()
            .gap_2()
            .map(|d| {
                if scope.is_some() {
                    d.child(
                        action("folder-back", "back", 0xff8a30)
                            .px_0()
                            .w(px(39.))
                            .tooltip(move |_, cx| {
                                cx.new(|_| {
                                    polish::Tip(if choosing {
                                        "Cancel selection · Esc"
                                    } else {
                                        "Back to characters · Esc"
                                    })
                                })
                                .into()
                            })
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.field = Field::None;
                                if s.folders.choosing {
                                    s.choose_members(false, cx)
                                } else {
                                    s.folders.back_to_agents();
                                }
                                cx.notify()
                            })),
                    )
                } else {
                    d.child(
                        row()
                            .size(px(42.))
                            .flex_none()
                            .rounded(px(14.))
                            .border_2()
                            .border_color(rgb(DARK))
                            .bg(rgb(f.tint()))
                            .justify_center()
                            .child(icon(f.kind.icon()).text_size(px(21.)).text_color(rgb(DARK))),
                    )
                }
            })
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(text(
                        fitted_label(
                            cx,
                            scope.unwrap_or(&f.name),
                            space,
                            20.,
                            FontWeight::BLACK,
                            true,
                        ),
                        20.,
                        WHITE,
                    ))
                    .child(
                        if let Some((msg, error)) = state.feedback.as_ref().filter(|_| !choosing) {
                            text(msg.clone(), 12., if *error { 0xff9975 } else { DIM }).truncate()
                        } else {
                            text(label, 12., DIM).truncate()
                        },
                    ),
            );
        if choosing {
            top = top
                .child(
                    btn("folder-cancel-list")
                        .child("Cancel")
                        .on_click(cx.listener(|s, _, _, cx| s.choose_members(false, cx))),
                )
                .child(
                    primary("save-folder-list")
                        .tooltip(|_, cx| {
                            cx.new(|_| polish::Tip("Save selection · Ctrl+Enter"))
                                .into()
                        })
                        .child("Save")
                        .on_click(cx.listener(|s, _, _, cx| s.finish_members(cx))),
                );
        } else {
            top = top
                .when(scope.is_none(), |t| {
                    t.child(btn("customize-folder").px_2().child("Edit").on_click(
                        cx.listener(|s, _, _, cx| s.edit_folder(Some(s.folders.index), cx)),
                    ))
                })
                .when(
                    self.tools.settings.repair_alpha && choices.iter().any(|r| {
                        selected.contains(&r.key)
                            && scope.is_none_or(|a| a.eq_ignore_ascii_case(&r.agent))
                    }),
                    |t| {
                        t.child(
                            action("repair-folder", "repair", 0xff8a30)
                                .when(short, |d| d.w(px(36.)).px_0())
                                .when(!short, |d| d.child("Repair"))
                                .tooltip(|_, cx| {
                                    cx.new(|_| polish::Tip("Review mods for repair")).into()
                                })
                                .on_click(cx.listener(|s, _, _, cx| s.repair_group(cx))),
                        )
                    },
                )
                .map(|t| {
                    let add = primary("folder-members")
                        .child(icon("\u{e710}").text_size(px(13.)))
                        .child(if grouped {
                            if short {
                                "Characters"
                            } else {
                                "Add characters"
                            }
                        } else {
                            "Add mods"
                        })
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.choose_members(true, cx);
                            s.scan_folder(cx);
                        }));
                    t.child(add)
                });
        }
        let mut page = col().flex_1().min_w_0().min_h_0().p_4().gap_3().child(top);
        if choosing && scope.is_some() {
            page = page.child(self.folder_tabs(false, cx));
        }
        if let Some(message) = &state.failure {
            return page
                .child(text(message.clone(), 13., 0xff9975))
                .child(
                    btn("retry-folder")
                        .child("Refresh")
                        .on_click(cx.listener(|s, _, _, cx| s.reload_folder(cx))),
                )
                .into_any_element();
        }
        if state.catalog.is_none() {
            return page.into_any_element();
        }
        if !state.warning.is_empty() && state.dialog.is_none() {
            page = page.child(text(state.warning.clone(), 12., 0xff9975).truncate());
        }
        let focused = state.typing && self.field == Field::None;
        let indices = browser::visible(choices, selected, choosing, scope, &state.query);
        let hint = if scope.is_some() {
            "Search this character’s mods"
        } else if choosing && grouped {
            "Search characters or installed mods"
        } else if choosing {
            "Search installed mods or characters"
        } else {
            "Search characters or mods"
        };
        let search = row()
            .id("search-folder")
            .flex_1()
            .min_w_0()
            .h(px(32.))
            .gap_2()
            .rounded_full()
            .bg(rgb(DARK))
            .border_1()
            .border_color(rgb(if focused { f.tint() } else { LINE }))
            .px_3()
            .cursor_text()
            .child(icon("\u{e721}").text_color(rgb(DIM)))
            .child(self.motion.field(&state.query, hint, focused))
            .when(!state.query.is_empty(), |d| {
                d.child(
                    row()
                        .id("clear-folder")
                        .cursor_pointer()
                        .child(icon("\u{e711}"))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.field = Field::None;
                            s.folders.typing = true;
                            s.folders.query.clear();
                            s.folders.scroll = ScrollHandle::new();
                            cx.notify()
                        })),
                )
            })
            .on_click(cx.listener(|s, _, _, cx| {
                s.field = Field::None;
                s.folders.typing = true;
                cx.notify()
            }));
        let mut line = row().gap_2().flex_none().child(search);
        if choosing && !indices.is_empty() && !grouped {
            let all = indices.iter().all(|&i| selected.contains(&choices[i].key));
            let ids = indices.clone();
            line = line.child(
                btn("select-folder-filter")
                    .child(if all { "Clear shown" } else { "Select shown" })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if let Some(rows) = s.folders.catalog.as_ref() {
                            for &i in &ids {
                                if let Some(v) = rows.get(i) {
                                    if all {
                                        s.folders.pending.remove(&v.key);
                                    } else {
                                        s.folders.pending.insert(v.key.clone());
                                    }
                                }
                            }
                        }
                        cx.notify()
                    })),
            );
        } else if !choosing {
            if let Some((prev, next)) = self.adjacent_agents() {
                if prev != next {
                    line = line.child(self.quick_agent(prev, false, cx));
                }
                line = line.child(self.quick_agent(next, true, cx));
            }
            line = line.child(
                btn("refresh-collection")
                    .px_2()
                    .child(icon("\u{e72c}"))
                    .tooltip(|_, cx| cx.new(|_| polish::Tip("Refresh folder")).into())
                    .on_click(cx.listener(|s, _, _, cx| s.reload_folder(cx))),
            );
        }
        page = page.child(line);
        if choosing && missing > 0 && f.kind == Kind::Mods {
            page = page.child(
                row()
                    .gap_2()
                    .flex_none()
                    .child(text(format!("{missing} archived or missing links"), 12., DIM).flex_1())
                    .child(
                        btn("drop-missing")
                            .child("Unlink unavailable")
                            .on_click(cx.listener(|s, _, _, cx| {
                                if let Some(rows) = &s.folders.catalog {
                                    let installed =
                                        rows.iter().map(|r| &r.key).collect::<BTreeSet<_>>();
                                    s.folders.pending.retain(|k| installed.contains(k));
                                }
                                cx.notify()
                            })),
                    ),
            );
        }
        page.child(self.folder_grid(choices, &indices, selected, f, grouped, cx))
            .into_any_element()
    }
}
#[cfg(test)]
mod tests {
    use super::{BTreeSet, Folder, collection, merge, name_ok};
    #[test]
    fn checkbox_follows_moved_cover_and_smart_switch_sibling() {
        use std::path::PathBuf;
        let old = PathBuf::from("Belle/Blue");
        let new = PathBuf::from("Belle/DISABLED_Red");
        let other = PathBuf::from("Trigger/Blue");
        let mut choices = super::preset_edit::choices(
            vec![old.clone(), new.clone(), other.clone()],
            &collection::Settings::default(),
        )
        .unwrap();
        choices[0].cover = Some(old.join("preview.jpg"));
        choices[1].cover = Some(PathBuf::from("Covers/red.jpg"));
        let mut state = super::State {
            catalog: Some(choices),
            query: "Belle".into(),
            ..Default::default()
        };
        let disabled = collection::opposite(&old).unwrap();
        let enabled = collection::opposite(&new).unwrap();
        let scan = state.generation;
        assert_eq!(
            state.moved(&old, &disabled),
            Some((super::folder_knob(0), false))
        );
        assert_eq!(
            state.moved(&new, &enabled),
            Some((super::folder_knob(1), true))
        );
        assert_ne!(scan, state.generation);
        assert_eq!(state.query, "Belle");
        let rows = state.catalog.unwrap();
        assert_eq!(rows[0].cover, Some(disabled.join("preview.jpg")));
        assert_eq!(rows[1].cover, Some(PathBuf::from("Covers/red.jpg")));
        assert!(!rows[0].live && rows[1].live && rows[2].live);
    }
    #[test]
    fn stable_across_toggles_and_multi_select() {
        let a = collection::key(std::path::Path::new("Belle/DISABLED_School"));
        assert_eq!(a, collection::key(std::path::Path::new("Belle/School")));
        let mut f = Folder {
            name: "Play".into(),
            color: 1,
            characters: Default::default(),
            kind: super::Kind::Mods,
            members: [a.clone()].into(),
        };
        let set: BTreeSet<String> = [a, "wise/blue".into()].into();
        f.apply(&set);
        assert_eq!(f.members, set);
        f.apply(&set);
        assert!(f.members.is_empty());
    }
    #[test]
    fn identity_and_backup_roundtrip() {
        let all = vec![Folder {
            name: "Travel".into(),
            color: 5,
            characters: Default::default(),
            kind: super::Kind::Characters,
            members: ["jane/hat".into()].into(),
        }];
        assert!(name_ok(" TRAVEL ", &all, None).is_err());
        assert!(name_ok(" Travel ", &all, Some(0)).is_ok());
        let mut groups = Vec::new();
        let links = [("jane/hat".into(), "jane/hat2".into())].into();
        merge(&mut groups, &all, &links);
        merge(&mut groups, &all, &links);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].members, BTreeSet::from(["jane/hat2".to_string()]));
        let s = collection::Settings {
            mod_folders: groups,
            fold_folders: true,
            ..Default::default()
        };
        let after: collection::Settings =
            serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
        assert_eq!(s.mod_folders, after.mod_folders);
        assert!(after.fold_folders);
    }
}
