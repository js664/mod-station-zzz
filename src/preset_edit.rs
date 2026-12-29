//! Edit saved sets without toggling any folders. Keep a local index of stable
//! file identities so a folder rename can be repaired with explicit consent.
use super::*;
#[path = "preset_input.rs"]
mod input;
use anyhow::{Context as _, Result, ensure};
use collection::{Preset, Settings};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize, PartialEq, Eq, Clone, Debug, Default)]
struct Link {
    listing: u64,
    file: u64,
    created: u64,
}
impl Link {
    fn read(path: &Path, meta: &serde_json::Value) -> Self {
        Self {
            listing: meta["source"]["modId"].as_u64().unwrap_or_default(),
            file: meta["source"]["fileId"].as_u64().unwrap_or_default(),
            created: path
                .metadata()
                .map(|m| m.creation_time())
                .unwrap_or_default(),
        }
    }
    fn matches(&self, new: &Link) -> bool {
        if self.file != 0 {
            self.file == new.file && self.listing > 0 && self.listing == new.listing
        } else {
            new.file == 0 && self.created > 0 && self.created == new.created
        }
    }
}
type Index = BTreeMap<String, Link>;
fn index_links() -> Index {
    fs::read(home().join("preset-links.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
pub(super) fn remember(settings: &Settings) {
    let keys = settings
        .presets
        .iter()
        .flat_map(|p| p.enabled.iter())
        .collect::<BTreeSet<_>>();
    if keys.is_empty() {
        return;
    }
    let mut links = index_links();
    let before = links.clone();
    if let Ok(paths) = collection::folders() {
        for p in paths {
            let k = collection::key(&p);
            if keys.contains(&k) {
                links.insert(k, Link::read(&p, &updates::metadata(&p)));
            }
        }
        links.retain(|k, _| keys.contains(k));
        if links != before
            && let Ok(json) = serde_json::to_vec(&links)
        {
            let _ = atomic(&home().join("preset-links.json"), &json);
        }
    }
}
pub(super) struct Choice {
    pub key: String,
    pub name: String,
    pub agent: String,
    pub cover: Option<PathBuf>,
    search: String,
    link: Link,
    pub live: bool,
}
// Share the same duplicate labels in the editor and saved previews. Look for
// readable INI stems only in a group with more than one identical title.
pub(super) fn choices(paths: Vec<PathBuf>, s: &Settings) -> Result<Vec<Choice>> {
    let mut rows = vec![];
    let mut variants = Vec::new();
    let mut groups = BTreeMap::<(String, String), Vec<usize>>::new();
    for (key, path) in collection::unique(paths)? {
        let metadata = updates::metadata(&path);
        let source = &metadata["source"];
        let link = Link::read(&path, &metadata);
        let clean = collection::clean(&path);
        let name = s
            .names
            .get(&key)
            .cloned()
            .or_else(|| {
                source["modName"]
                    .as_str()
                    .filter(|n| !n.trim().is_empty())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| clean.clone());
        let agent = path
            .parent()
            .and_then(Path::file_name)
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let cover = s
            .covers
            .get(&key)
            .filter(|c| queue::safe_component(c))
            .map(|c| home().join("Covers").join(c))
            .filter(|p| p.is_file())
            .or_else(|| mod_cover(&path, &clean, link.listing));
        let variant = source["fileName"]
            .as_str()
            .and_then(|v| v.rsplit_once('.'))
            .map(|(stem, _)| stem.to_owned())
            .unwrap_or_default();
        let search = format!("{agent} {name} {} {key}", variant_label(&variant)).to_lowercase();
        groups
            .entry((agent.to_lowercase(), variant_group(&name)))
            .or_default()
            .push(rows.len());
        rows.push(Choice {
            key,
            name: polish::card_title(&name),
            agent,
            search,
            cover,
            link,
            live: collection::active(&path),
        });
        variants.push((variant, path));
    }
    for indices in groups.values().filter(|v| v.len() > 1) {
        let labels = folder_variant_labels(indices.iter().map(|&i| {
            (
                variants[i].1.as_path(),
                variants[i].0.as_str(),
                rows[i].link.file,
            )
        }));
        for (&i, badge) in indices.iter().zip(labels) {
            let item = &mut rows[i];
            item.search.push_str(&format!(" {}", badge.to_lowercase()));
            item.name = format!("{badge} · {}", item.name);
        }
    }
    Ok(rows)
}

fn suggestion<'a>(
    key: &str,
    links: &Index,
    rows: &'a [Choice],
    selected: &BTreeSet<String>,
) -> Option<&'a Choice> {
    let owner = key.split_once('/')?.0;
    let known = links.get(key);
    // Previous installations already recorded the GameBanana file ID in the
    // folder name. A suggestion still requires confirmation and is reversible.
    let old_id = key
        .rsplit_once(" - ")
        .and_then(|(_, s)| s.parse::<u64>().ok())
        .filter(|n| *n > 0);
    let mut hits = rows.iter().filter(|c| {
        !selected.contains(&c.key)
            && c.key.split_once('/').is_some_and(|(a, _)| a == owner)
            && known.map_or_else(|| old_id == Some(c.link.file), |old| old.matches(&c.link))
    });
    let first = hits.next()?;
    hits.next().is_none().then_some(first)
}
fn copy_name(settings: &Settings, p: &Preset) -> String {
    for i in 1.. {
        let suffix = if i == 1 {
            " copy".into()
        } else {
            format!(" copy {i}")
        };
        let candidate = format!(
            "{}{}",
            p.name
                .chars()
                .take(48 - suffix.len())
                .collect::<String>()
                .trim_end(),
            suffix
        );
        if !settings
            .presets
            .iter()
            .any(|c| c.agent == p.agent && c.name.eq_ignore_ascii_case(&candidate))
        {
            return candidate;
        }
    }
    unreachable!()
}
fn update(
    settings: &mut Settings,
    i: usize,
    mut next: Preset,
    duplicate: bool,
    unchanged_live: bool,
) -> Result<usize> {
    let old = settings
        .presets
        .get(i)
        .context("Preset unavailable")?
        .clone();
    next.name = next.name.trim().to_owned();
    ensure!(
        !next.name.is_empty()
            && next.name.chars().count() <= 48
            && !next.name.chars().any(|c| c.is_control()),
        "Enter a name of up to 48 characters"
    );
    ensure!(
        old.agent == next.agent,
        "The character changed. Reopen this preset"
    );
    ensure!(
        !settings
            .presets
            .iter()
            .enumerate()
            .any(|(j, p)| (duplicate || j != i)
                && p.agent == next.agent
                && p.name.eq_ignore_ascii_case(&next.name)),
        "Name already used in this scope"
    );
    if duplicate {
        settings.presets.push(next);
        return Ok(settings.presets.len() - 1);
    }
    if settings.active_presets.uses(&old) {
        if unchanged_live {
            settings.active_presets.select(&next);
        } else {
            settings.active_presets.clear_scope(old.agent.as_deref());
        }
    }
    settings.presets[i] = next;
    Ok(i)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Name,
    Search,
    None,
}
pub(super) struct Editor {
    index: usize,
    old: Preset,
    draft: Preset,
    rows: Vec<Choice>,
    links: Index,
    available: BTreeSet<String>,
    query: String,
    copy: bool,
    focus: Focus,
    selection: input::Selection,
    selected_only: bool,
    replacing: bool,
    message: String,
    scroll: UniformListScrollHandle,
}
impl Editor {
    fn new(index: usize, s: &Settings) -> Result<Self> {
        let old = s.presets.get(index).context("Unknown preset")?.clone();
        let rows = choices(presets::Inventory::read()?.scope(old.agent.as_deref()), s)?;
        let available = rows.iter().map(|c| c.key.clone()).collect();
        Ok(Self {
            index,
            old: old.clone(),
            draft: old,
            rows,
            links: index_links(),
            available,
            query: String::new(),
            copy: false,
            focus: Focus::None,
            selection: input::Selection::default(),
            selected_only: false,
            replacing: false,
            message: String::new(),
            scroll: UniformListScrollHandle::new(),
        })
    }
    fn missing(&self) -> Option<&String> {
        self.draft.enabled.difference(&self.available).next()
    }
    fn set_choice(&mut self, key: &str) {
        self.message.clear();
        if self.replacing {
            if self.draft.enabled.contains(key) {
                self.message = "Already included · Choose another mod".into();
                return;
            }
            if let Some(old) = self.missing().cloned() {
                if let Some(v) = self.draft.looks.remove(&old) {
                    self.draft.looks.insert(key.to_string(), v);
                }
                self.draft.enabled.remove(&old);
                self.draft.enabled.insert(key.to_string());
            }
            self.replacing = false;
            return;
        }
        if !self.draft.enabled.remove(key) {
            self.draft.enabled.insert(key.to_string());
        }
    }
    fn shown(&self) -> Vec<usize> {
        let search = self.query.trim().to_lowercase();
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                (!self.selected_only || self.draft.enabled.contains(&r.key))
                    && r.search.contains(&search)
            })
            .map(|(i, _)| i)
            .collect()
    }
    fn reset_scroll(&mut self) {
        self.scroll = UniformListScrollHandle::new();
    }
    fn save(&self, s: &mut Settings) -> Result<usize> {
        ensure!(
            s.presets
                .get(self.index)
                .is_some_and(|p| p.agent == self.old.agent
                    && p.name == self.old.name
                    && p.looks == self.old.looks
                    && p.enabled == self.old.enabled),
            "This preset changed. Reopen it before saving"
        );
        let inv = presets::Inventory::read()?;
        let current = collection::unique(inv.scope(self.draft.agent.as_deref()))?;
        for key in &self.draft.enabled {
            ensure!(
                current.contains_key(key)
                    || (!self.available.contains(key) && self.old.enabled.contains(key)),
                "A mod moved while editing. Reopen the preset"
            );
        }
        let mut draft = self.draft.clone();
        // Keep saved looks on rename/duplicate. Backfill controls on legacy
        // presets and mods installed since the original snapshot.
        let missing = current
            .iter()
            .filter(|(k, _)| !draft.looks.contains_key(*k))
            .map(|(k, p)| (k.clone(), p.clone()))
            .collect();
        draft.looks.extend(crate::skin_settings::capture(&missing)?);
        let matches_live = inv.plan(&self.draft).is_ok_and(|plan| plan.is_empty());
        let mut next = s.clone();
        let i = update(&mut next, self.index, draft, self.copy, matches_live)?;
        next.save()?;
        *s = next;
        Ok(i)
    }
}
impl Ui {
    pub(super) fn edit_preset(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.preset_locked() {
            return;
        }
        match Editor::new(i, &self.tools.settings) {
            Ok(editor) => {
                self.preset_bar.close();
                self.tools.typing = false;
                self.field = Field::None;
                self.preset_edit = Some(editor);
                self.chime(false);
            }
            Err(e) => {
                self.tools.note = e.to_string();
                self.say(e.to_string(), true);
                self.preset_notice(e.to_string(), true, cx);
            }
        }
        cx.notify();
    }
    fn commit_preset_edit(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.preset_edit.as_mut() else {
            return;
        };
        match ed.save(&mut self.tools.settings) {
            Err(e) => ed.message = e.to_string(),
            Ok(i) => {
                let line = format!(
                    "Saved {} · {}",
                    self.tools.settings.presets[i].name,
                    crate::skin_settings::summary(&self.tools.settings.presets[i].looks)
                );
                self.preset_edit = None;
                if matches!(self.undo, Some(Undo::Preset(..))) {
                    self.undo = None;
                }
                remember(&self.tools.settings);
                self.edited_preset_row(i, cx);
                self.tools.note = line.clone();
                self.say(line.clone(), false);
                if self.tools.page != Some(manager::Page::Presets) {
                    self.preset_notice(line, false, cx)
                }
                self.chime(true);
            }
        }
        cx.notify()
    }
    pub(super) fn editor_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) {
        let Some(e) = self.preset_edit.as_mut() else {
            return;
        };
        if k.key == "escape" {
            self.preset_edit = None;
            return;
        }
        if k.modifiers.control && k.key == "f" {
            e.focus_field(Focus::Search);
            return;
        }
        if k.key == "tab" {
            e.focus_field(if e.focus == Focus::Name {
                Focus::Search
            } else {
                Focus::Name
            });
            return;
        }
        if k.key == "enter" {
            if e.focus != Focus::Search || k.modifiers.control {
                self.commit_preset_edit(cx)
            } else if let [i] = e.shown().as_slice() {
                let key = e.rows[*i].key.clone();
                e.set_choice(&key);
            }
            return;
        }
        let v = match e.focus {
            Focus::Name => &mut e.draft.name,
            Focus::Search => &mut e.query,
            Focus::None => return,
        };
        let limit = if e.focus == Focus::Search { 120 } else { 48 };
        if !e.selection.key(v, k, cx, limit) {
            return;
        }
        e.message.clear();
        if e.focus == Focus::Search {
            e.reset_scroll();
        }
    }
    pub(super) fn preset_edit_view(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let e = self.preset_edit.as_ref().unwrap();
        let width = (self.width - 40.).clamp(460., 842.);
        let height = (self.tools.height - 32.).clamp(420., 712.);
        let inner = width - 36.;
        let tint = e.draft.accent;
        let scope = e.draft.agent.as_deref().unwrap_or("Global");
        let selected = e.draft.enabled.len();
        let added = e.draft.enabled.difference(&e.old.enabled).count();
        let removed = e.old.enabled.difference(&e.draft.enabled).count();
        let changes = if added + removed > 0 {
            format!("{selected} selected   ·   +{added}  −{removed}")
        } else {
            format!("{selected} selected")
        };
        let mut panel = preferences::panel(width)
            .h(px(height))
            .gap_2()
            .child(
                row()
                    .flex_none()
                    .gap_2()
                    .child(div().size(px(12.)).rounded_full().bg(rgb(tint)))
                    .child(text(
                        if e.copy {
                            "Duplicate preset"
                        } else {
                            "Edit preset"
                        },
                        21.,
                        WHITE,
                    ))
                    .child(text(scope.to_owned(), 13., DIM).flex_1().truncate())
                    .child(
                        btn("copy-preset")
                            .child(icon("\u{e8c8}"))
                            .child(if e.copy { "Edit original" } else { "Duplicate" })
                            .on_click(cx.listener(|s, _, _, cx| {
                                if let Some(ed) = &mut s.preset_edit {
                                    ed.copy = !ed.copy;
                                    ed.draft.name = if ed.copy {
                                        copy_name(&s.tools.settings, &ed.old)
                                    } else {
                                        ed.old.name.clone()
                                    };
                                    ed.focus_field(Focus::Name);
                                    ed.message.clear();
                                }
                                cx.notify()
                            })),
                    ),
            )
            .child(
                row()
                    .flex_none()
                    .gap_2()
                    .child(input::field(
                        "preset-edit-name",
                        Focus::Name,
                        e,
                        "Preset name",
                        self.motion.enabled,
                        window,
                        cx,
                    ))
                    .children(
                        presets::COLORS
                            .iter()
                            .enumerate()
                            .map(|(i, &(name, color))| {
                                row()
                                    .id(("edit-color", i))
                                    .size(px(21.))
                                    .flex_none()
                                    .rounded_full()
                                    .bg(rgb(color))
                                    .text_color(rgb(DARK))
                                    .cursor_pointer()
                                    .justify_center()
                                    .border_2()
                                    .border_color(rgb(if tint == color { WHITE } else { DARK }))
                                    .hover(|v| v.border_color(rgb(WHITE)))
                                    .when(tint == color, |v| {
                                        v.child(icon("\u{e73e}").text_size(px(11.)))
                                    })
                                    .tooltip(move |_, cx| cx.new(|_| polish::Tip(name)).into())
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        if let Some(ed) = &mut s.preset_edit {
                                            ed.draft.accent = color;
                                        }
                                        cx.notify()
                                    }))
                            }),
                    ),
            )
            .child(
                row()
                    .gap_2()
                    .flex_none()
                    .child(
                        btn("capture-settings")
                            .child("Capture settings")
                            .on_click(cx.listener(|s, _, _, cx| {
                                if let Some(ed) = &mut s.preset_edit {
                                    let result = presets::Inventory::read()
                                        .and_then(|inv| {
                                            collection::unique(inv.scope(ed.draft.agent.as_deref()))
                                        })
                                        .and_then(|map| {
                                            ensure!(
                                                map.keys().eq(ed.available.iter()),
                                                "Library changed. Reopen this editor."
                                            );
                                            crate::skin_settings::capture_with(
                                                &map,
                                                &ed.draft.looks,
                                            )
                                        });
                                    match result {
                                        Ok(looks) => {
                                            ed.draft.looks.extend(looks);
                                            ed.message = format!(
                                                "Captured {} · Save to keep",
                                                crate::skin_settings::summary(&ed.draft.looks)
                                            );
                                        }
                                        Err(e) => ed.message = e.to_string(),
                                    }
                                    cx.notify()
                                }
                            })),
                    )
                    .child(
                        text(
                            "Press F10 in ZZZ first · Includes enabled and disabled mods",
                            12.,
                            DIM,
                        )
                        .flex_1()
                        .truncate(),
                    ),
            )
            .child(
                row()
                    .gap_2()
                    .flex_none()
                    .child(input::field(
                        "preset-edit-search",
                        Focus::Search,
                        e,
                        "Find a mod or character",
                        self.motion.enabled,
                        window,
                        cx,
                    ))
                    .child(
                        control(
                            "selected-only",
                            if e.selected_only {
                                Face::Accent
                            } else {
                                Face::Black
                            },
                        )
                        .child(format!("Selected  {selected}"))
                        .on_click(cx.listener(|s, _, _, cx| {
                            if let Some(ed) = &mut s.preset_edit {
                                ed.replacing = false;
                                ed.selected_only = !ed.selected_only;
                                ed.reset_scroll()
                            }
                            cx.notify()
                        })),
                    )
                    .child(
                        btn("from-enabled")
                            .child("Use enabled mods")
                            .tooltip(|_, cx| {
                                cx.new(|_| {
                                    polish::Tip("Replace the draft with the mods enabled now")
                                })
                                .into()
                            })
                            .on_click(cx.listener(|s, _, _, cx| {
                                if let Some(ed) = &mut s.preset_edit {
                                    match presets::Inventory::read().and_then(|v| {
                                        collection::unique(v.scope(ed.draft.agent.as_deref()))
                                    }) {
                                        Ok(map) => {
                                            if map.keys().ne(ed.available.iter()) {
                                                ed.message =
                                                    "Library changed. Reopen this editor.".into();
                                            } else {
                                                ed.draft.enabled = map
                                                    .iter()
                                                    .filter(|(_, path)| collection::active(path))
                                                    .map(|(key, _)| key.clone())
                                                    .collect();
                                                match crate::skin_settings::capture_with(
                                                    &map,
                                                    &ed.draft.looks,
                                                ) {
                                                    Ok(looks) => {
                                                        ed.draft.looks.extend(looks);
                                                        ed.message.clear();
                                                    }
                                                    Err(e) => ed.message = e.to_string(),
                                                }
                                                ed.replacing = false;
                                                ed.reset_scroll();
                                            }
                                        }
                                        Err(e) => ed.message = e.to_string(),
                                    }
                                }
                                cx.notify()
                            })),
                    ),
            );
        if let Some(key) = e.missing() {
            let count = e.draft.enabled.difference(&e.available).count();
            let missing = key.clone();
            let repair = suggestion(key, &e.links, &e.rows, &e.draft.enabled);
            let name = key.split_once('/').map_or(key.as_str(), |v| v.1);
            let prompt = format!("{count} missing · {name}");
            let details = if e.replacing {
                "Select a replacement below".to_owned()
            } else if let Some(c) = repair {
                format!("Found {} · {}", c.agent, c.name)
            } else {
                "Choose a replacement or remove the link".to_owned()
            };
            let hint = format!("{prompt}\n{details}");
            let room = inner
                - if e.replacing || repair.is_some() {
                    304.
                } else {
                    375.
                };
            let found = repair.map(|c| c.key.clone());
            let old = key.clone();
            panel = panel.child(
                row()
                    .gap_2()
                    .flex_none()
                    .bg(rgb(0x392c21))
                    .rounded(px(9.))
                    .px_2()
                    .py_1()
                    .child(
                        col()
                            .id("fix-missing-details")
                            .flex_1()
                            .min_w_0()
                            .tooltip(move |_, cx| {
                                cx.new(|_| preset_cards::CardTip(hint.clone())).into()
                            })
                            .child(
                                text(
                                    fitted_label(cx, &prompt, room, 12.5, FontWeight::BOLD, false),
                                    12.5,
                                    0xffbe82,
                                )
                                .font_weight(FontWeight::BOLD)
                                .truncate(),
                            )
                            .child(
                                text(
                                    fitted_label(
                                        cx,
                                        &details,
                                        room,
                                        12.,
                                        FontWeight::NORMAL,
                                        false,
                                    ),
                                    12.,
                                    WHITE,
                                )
                                .truncate(),
                            ),
                    )
                    .child(
                        btn("repair-link")
                            .child(if e.replacing {
                                "Cancel link"
                            } else if repair.is_some() {
                                "Reconnect"
                            } else {
                                "Choose replacement"
                            })
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if let Some(ed) = &mut s.preset_edit {
                                    if let Some(target) = &found {
                                        if let Some(v) = ed.draft.looks.remove(&old) {
                                            ed.draft.looks.insert(target.clone(), v);
                                        }
                                        ed.draft.enabled.remove(&old);
                                        ed.draft.enabled.insert(target.clone());
                                        ed.replacing = false;
                                    } else {
                                        ed.replacing = !ed.replacing;
                                        ed.selected_only = false;
                                        ed.query.clear();
                                        ed.focus_field(Focus::Search);
                                        ed.reset_scroll();
                                    }
                                }
                                cx.notify()
                            })),
                    )
                    .child(
                        btn("remove-missing")
                            .child(if width < 715. {
                                "Remove link"
                            } else {
                                "Remove from preset"
                            })
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if let Some(ed) = &mut s.preset_edit {
                                    ed.draft.enabled.remove(&missing);
                                    ed.replacing = false;
                                }
                                cx.notify()
                            })),
                    ),
            );
        }
        let visible = e.shown();
        let columns = ((inner + 10.) / 134.).floor().max(3.) as usize;
        let side = ((inner - (columns - 1) as f32 * 10.) / columns as f32).floor();
        if visible.is_empty() {
            panel = panel.child(row().flex_1().justify_center().child(text(
                "No matching mods",
                14.,
                DIM,
            )));
        } else {
            panel = panel.child(
                uniform_list(
                    "edit-presets-grid",
                    visible.len().div_ceil(columns),
                    cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|line| {
                                let mut strip = row().gap(px(10.)).items_start().h(px(side + 49.));
                                if let Some(ed) = s.preset_edit.as_ref() {
                                    for &i in visible.iter().skip(line * columns).take(columns) {
                                        let Some(r) = ed.rows.get(i) else { continue };
                                        let on = ed.draft.enabled.contains(&r.key);
                                        let tint = ed.draft.accent;
                                        let hint = format!("{} · {}", r.agent, r.name);
                                        let width = side;
                                        let side = width - 12.;
                                        let mut image = row()
                                            .size(px(side))
                                            .justify_center()
                                            .rounded(px(12.))
                                            .overflow_hidden()
                                            .bg(rgb(PANEL))
                                            .relative();
                                        if let Some(path) = &r.cover {
                                            image = image
                                                .child(cover_art(path.clone(), side))
                                                .child(cover_corners(12., 0x202021))
                                        } else {
                                            image = image.child(
                                                icon("\u{e8b9}")
                                                    .text_size(px(30.))
                                                    .text_color(rgb(DIM)),
                                            )
                                        }
                                        image = image
                                            .child(
                                                div()
                                                    .absolute()
                                                    .inset_0()
                                                    .rounded(px(12.))
                                                    .border(px(if on { 3. } else { 1. }))
                                                    .border_color(rgb(if on {
                                                        tint
                                                    } else {
                                                        LINE
                                                    })),
                                            )
                                            .child(
                                                row()
                                                    .absolute()
                                                    .right(px(7.))
                                                    .top(px(7.))
                                                    .size(px(25.))
                                                    .rounded_full()
                                                    .justify_center()
                                                    .border_2()
                                                    .border_color(rgb(if on {
                                                        DARK
                                                    } else {
                                                        WHITE
                                                    }))
                                                    .bg(rgb(if on { tint } else { DARK }))
                                                    .text_color(rgb(if on { DARK } else { WHITE }))
                                                    .child(
                                                        icon(if on {
                                                            "\u{e73e}"
                                                        } else {
                                                            "\u{e710}"
                                                        })
                                                        .text_size(px(12.)),
                                                    ),
                                            );
                                        strip = strip.child(
                                            col()
                                                .id(("pick-preset-card", i))
                                                .w(px(width)).relative().items_center().pt(px(6.)).pb(px(8.))
                                                .child(skin::card(16., on.then_some(tint)))
                                                .cursor_pointer()
                                                .gap(px(2.))
                                                .hover(|v| v.opacity(0.88))
                                                .rounded(px(16.))
                                                .active(|v| v.opacity(0.8))
                                                .tooltip(move |_, cx| {
                                                    cx.new(|_| preset_cards::CardTip(hint.clone()))
                                                        .into()
                                                })
                                                .child(image)
                                                .child(
                                                    text(
                                                        fitted_label(
                                                            cx,
                                                            &r.name,
                                                            side-6.,
                                                            13.,
                                                            FontWeight::BOLD,
                                                            false,
                                                        ),
                                                        13.,
                                                        if on { tint } else { WHITE },
                                                    )
                                                    .font_weight(FontWeight::BOLD)
                                                    .truncate(),
                                                )
                                                .child(
                                                    text(
                                                        fitted_label(
                                                            cx,
                                                            &format!(
                                                                "{}{}",
                                                                r.agent,
                                                                if r.live {
                                                                    "  ·  On now"
                                                                } else {
                                                                    ""
                                                                }
                                                            ),
                                                            side-6.,
                                                            11.5,
                                                            FontWeight::NORMAL,
                                                            false,
                                                        ),
                                                        11.5,
                                                        DIM,
                                                    )
                                                    .truncate(),
                                                )
                                                .on_click(cx.listener(move |s, _, _, cx| {
                                                    if let Some(ed) = &mut s.preset_edit {
                                                        let k = ed.rows[i].key.clone();
                                                        ed.set_choice(&k);
                                                    }
                                                    s.chime(false);
                                                    cx.notify()
                                                })),
                                        );
                                    }
                                }
                                strip
                            })
                            .collect()
                    }),
                )
                .track_scroll(e.scroll.clone())
                .min_h_0()
                .flex_1()
                .w_full(),
            );
        }
        let note = if e.message.is_empty() {
            format!(
                "{changes}   ·   {}",
                crate::skin_settings::summary(&e.draft.looks)
            )
        } else {
            e.message.clone()
        };
        panel = panel.child(
            row()
                .gap_2()
                .flex_none()
                .child(
                    text(note, 12., if e.message.is_empty() { DIM } else { 0xff997c })
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
                .child(btn("discard-preset").child("Cancel").on_click(cx.listener(
                    |s, _, _, cx| {
                        s.preset_edit = None;
                        cx.notify()
                    },
                )))
                .child(
                    primary("save-edit")
                        .child(if e.copy { "Save copy" } else { "Save changes" })
                        .on_click(cx.listener(|s, _, _, cx| s.commit_preset_edit(cx))),
                ),
        );
        preferences::modal().child(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::{Choice, Index, Link, Preset, Settings, copy_name, suggestion, update};
    fn preset(name: &str, agent: Option<&str>) -> Preset {
        Preset {
            looks: Default::default(),
            name: name.into(),
            accent: 0x54d6ff,
            agent: agent.map(str::to_string),
            enabled: ["wise/mod".to_string()].into(),
        }
    }
    fn choice(key: &str, file: u64, created: u64) -> Choice {
        Choice {
            key: key.into(),
            name: key.into(),
            agent: "Wise".into(),
            cover: None,
            link: Link {
                listing: 4,
                file,
                created,
            },
            search: String::new(),
            live: false,
        }
    }
    #[test]
    fn rename_copy_and_membership_changes_preserve_other_scopes() {
        let mut s = Settings::default();
        s.presets = vec![
            preset("Main", None),
            preset("Main", Some("Wise")),
            preset("Main copy", None),
        ];
        s.active_presets.select(&s.presets[0]);
        assert_eq!(copy_name(&s, &s.presets[0]), "Main copy 2");
        assert!(update(&mut s, 0, preset("MAIN COPY", None), false, true).is_err());
        assert!(update(&mut s, 0, preset("Main", Some("Lucy")), false, true).is_err());
        assert!(update(&mut s, 0, preset(" Main ", None), true, true).is_err());
        assert!(update(&mut s, 0, preset("   ", None), false, true).is_err());
        let next = preset("Work", None);
        update(&mut s, 0, next.clone(), false, true).unwrap();
        assert_eq!(s.active_presets.name(None), Some("Work"));
        let mut copy = preset("Night", None);
        copy.enabled.clear();
        assert_eq!(update(&mut s, 0, copy.clone(), true, false).unwrap(), 3);
        assert!(s.presets[3].enabled.is_empty());
        assert_eq!(s.active_presets.name(None), Some("Work"));
        let mut cleared = next;
        cleared.enabled.clear();
        update(&mut s, 0, cleared, false, false).unwrap();
        assert!(s.active_presets.is_empty());
        assert_eq!(s.presets[1].name, "Main");
    }
    #[test]
    fn relink_requires_one_unambiguous_scoped_unselected_file() {
        let mut links = Index::new();
        let k = "wise/old - 1";
        let mut rows = vec![
            choice("wise/renamed", 1, 65),
            choice("lucy/wrong character", 1, 65),
        ];
        let chosen = Default::default();
        assert_eq!(
            suggestion(k, &links, &rows, &chosen).unwrap().key,
            "wise/renamed"
        );
        assert!(suggestion(k, &links, &rows, &["wise/renamed".to_owned()].into()).is_none());
        links.insert(
            k.to_owned(),
            Link {
                listing: 5,
                file: 1,
                created: 65,
            },
        );
        assert!(suggestion(k, &links, &rows, &chosen).is_none());
        links.insert(k.to_owned(), rows[0].link.clone());
        rows.push(choice("wise/second", 1, 64));
        assert!(suggestion(k, &links, &rows, &chosen).is_none());
        let local = choice("wise/moved local", 0, 89);
        links.insert("wise/local".into(), local.link.clone());
        assert!(suggestion("wise/local", &links, &[local], &chosen).is_some());
    }
    #[test]
    fn copied_and_managed_variants_keep_separate_labels_and_exact_keys() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("Wise");
        let a = root.join("DISABLED_Dinahs Hat - Leisurely Summer - 1824270");
        let b = root.join("Reconnected");
        std::fs::create_dir_all(&a)?;
        std::fs::create_dir_all(&b)?;
        std::fs::write(a.join("LSHatMod.ini"), "")?;
        std::fs::write(b.join("Dinah'sShroomyWealth.ini"), "")?;
        std::fs::write(b.join(".modmanager.json"), br#"{"source":{"modName":"Dinah's Hat - Leisurely Summer","fileName":"dinah_sshroomywealthmod.zip","modId":719975,"fileId":1824277}}"#)?;
        let rows = super::choices(vec![b, a], &Settings::default())?;
        assert_eq!(rows.len(), 2);
        assert!(rows[0].name.starts_with("LS Hat · "));
        assert!(rows[1].name.starts_with("Dinah's Shroomy Wealth · "));
        assert_eq!(rows[0].key, "wise/dinahs hat - leisurely summer - 1824270");
        assert_eq!(rows[1].key, "wise/reconnected");
        assert!(rows[0].search.contains("ls hat"));
        assert_ne!(
            super::variant_group("Summer - 2025"),
            super::variant_group("Summer - 2026")
        );
        Ok(())
    }

    #[test]
    fn variant_text_splits_packed_ini_stems() {
        assert_eq!(crate::library::variant_label("LSHatMod"), "LS Hat");
        assert_eq!(
            crate::library::variant_label("Dinah'sShroomyWealth"),
            "Dinah's Shroomy Wealth"
        );
        assert_eq!(
            crate::library::variant_label("dark_shoes_3b2ca"),
            "Dark Shoes"
        );
    }
}
