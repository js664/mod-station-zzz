//! Outfit history stores only collection keys, never files or executable paths.
//! Re-resolve every action against the current library before switching.
use super::*;
use std::hash::{BuildHasher, RandomState};

const LIMIT: usize = 512;
const ROWS: usize = 10;
const HISTORY: &str = "recent-outfits.json";

#[derive(Default)]
pub(super) struct State {
    keys: Vec<String>,
    popup: Option<Popup>,
}

struct Popup {
    character: String,
    x: f32,
    y: f32,
    history: bool,
}
impl State {
    pub(super) fn load() -> Self {
        let path = home().join(HISTORY);
        let mut keys: Vec<String> = fs::symlink_metadata(&path)
            .ok()
            .filter(|m| m.is_file() && m.len() <= 1024 * 1024)
            .and_then(|_| fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        keys.truncate(LIMIT);
        Self { keys, popup: None }
    }

    pub(super) fn dismiss(&mut self) -> bool {
        self.popup.take().is_some()
    }

    pub(super) fn is_open(&self) -> bool {
        self.popup.is_some()
    }

    // Only successful commits call this method. Presets return their *undo*
    // moves, while toggles and Undo itself supply forward moves.
    pub(super) fn record(&mut self, moves: &collection::Moves, inverted: bool) {
        if self.remember(moves, inverted) {
            let _ = self.write();
        }
    }

    fn write(&self) -> anyhow::Result<()> {
        fs::create_dir_all(home())?;
        library::atomic(&home().join(HISTORY), &serde_json::to_vec(&self.keys)?)
    }

    fn remember(&mut self, moves: &collection::Moves, inverted: bool) -> bool {
        let mut enabled = Vec::new();
        let mut disabled = Vec::new();
        for (from, to) in moves {
            if collection::active(from) == collection::active(to)
                || collection::key(from) != collection::key(to)
            {
                continue;
            }
            // Remember a previously active outfit on the first switch too.
            let key = collection::key(to);
            if collection::active(to) != inverted {
                enabled.push(key);
            } else {
                disabled.push(key);
            }
        }
        if enabled.is_empty() && disabled.is_empty() {
            return false;
        }
        let mut seen = std::collections::HashSet::new();
        let next: Vec<_> = enabled
            .into_iter()
            .chain(disabled)
            .chain(self.keys.iter().cloned())
            .filter(|k| seen.insert(k.clone()))
            .take(LIMIT)
            .collect();
        if self.keys == next {
            return false;
        }
        self.keys = next;
        true
    }
}

// History cannot reference a removed, moved or duplicate folder. Never use
// the raw JSON key to construct a path.
fn visible(history: &[String], installed: &[(String, bool)]) -> Vec<usize> {
    let mut by_key = std::collections::HashMap::new();
    for (i, (k, _)) in installed.iter().enumerate() {
        by_key.entry(k).and_modify(|v| *v = None).or_insert(Some(i));
    }
    let mut used = std::collections::HashSet::new();
    history
        .iter()
        .chain(
            installed
                .iter()
                .filter(|(_, enabled)| *enabled)
                .map(|(k, _)| k),
        )
        .filter_map(|k| by_key.get(k).copied().flatten())
        .filter(|i| used.insert(*i))
        .take(ROWS)
        .collect()
}

// Prefer the default game outfit when possible, and avoid immediately
// repeating a choice when there's another option.
fn pick(choices: &[(usize, bool)], previous: Option<usize>, seed: u64) -> Option<usize> {
    let default = choices.iter().any(|(_, alt)| !alt);
    let mut pool: Vec<_> = choices
        .iter()
        .filter(|(_, alt)| !default || !alt)
        .map(|(i, _)| *i)
        .collect();
    if pool.len() > 1 {
        pool.retain(|i| Some(*i) != previous);
    }
    (!pool.is_empty()).then(|| pool[(seed % pool.len() as u64) as usize])
}

impl Ui {
    pub(super) fn character_menu(&mut self, i: usize, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(agent) = self.agents.get(i) else {
            return;
        };
        if agent.id == other::ID || categories::is_type(agent.id) {
            return;
        }
        self.recent_outfits.popup = Some(Popup {
            character: agent.name.clone(),
            x: pos.x.into(),
            y: pos.y.into(),
            history: false,
        });
        self.portrait.hide();
        self.tools.menu = None;
        self.library_flyout = None;
        self.capture = None;
        self.field = Field::None;
        self.chime(false);
        cx.notify();
    }

    fn outfit_target_index(&mut self) -> Option<usize> {
        self.library_flyout = None;
        match self.recent_outfits.popup.take() {
            Some(m) => self.agents.iter().position(|a| a.name == m.character),
            None => Some(self.selected),
        }
    }

    fn prepare_outfits(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(i) = self.outfit_target_index() else {
            cx.notify();
            return false;
        };
        if self.preset_locked() {
            self.say("Finish the current mod operation first", true);
            self.preset_notice(self.status.clone(), true, cx);
            cx.notify();
            return false;
        }
        if i != self.selected || !self.clean_library() || self.picks.active {
            self.select(i, cx);
        }
        !self.is_other() && !categories::is_type(self.agent().id)
    }

    pub(super) fn recent_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        polish::menu_action("recent-outfits", "history", "Recently used", 0x49ceff).on_click(
            cx.listener(|s, _, _, cx| {
                if !s.prepare_outfits(cx) {
                    return;
                }
                s.recent_outfits.popup = Some(Popup {
                    character: s.agent().name.clone(),
                    x: s.width - 339.,
                    y: preset_bar::HEIGHT + 54.,
                    history: true,
                });
                s.chime(false);
                cx.notify();
            }),
        )
    }

    pub(super) fn random_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        polish::menu_action("random-outfit", "shuffle", "Randomize outfit", 0xffb636)
            .on_click(cx.listener(|s, _, _, cx| s.random_outfit(cx)))
    }

    pub(super) fn random_outfit(&mut self, cx: &mut Context<Self>) {
        if !self.prepare_outfits(cx) {
            return;
        }
        let choices: Vec<_> = self
            .mods
            .iter()
            .enumerate()
            .filter(|(_, m)| !m.enabled && !m.ini_label.is_empty() && m.kind.is_none() && wardrobe::ensure_allowed(&self.tools.settings,&m.path).is_ok())
            .map(|(i, m)| (i, m.requirement.is_some()))
            .collect();
        let installed: Vec<_> = self
            .mods
            .iter()
            .map(|m| (collection::key(&m.path), m.enabled))
            .collect();
        let previous = visible(&self.recent_outfits.keys, &installed)
            .into_iter()
            .find(|&i| !installed[i].1);
        let Some(i) = pick(
            &choices,
            previous,
            RandomState::new().hash_one(self.selected),
        ) else {
            self.preset_notice("No other installed outfit to enable".into(), false, cx);
            cx.notify();
            return;
        };
        self.wear_recent(i, cx);
    }

    fn wear_recent(&mut self, i: usize, cx: &mut Context<Self>) {
        let m = &self.mods[i];
        if m.enabled {
            self.outfit.dismiss();
            self.expanded = Some(i);
            self.shortcut_anchor = None;
            self.say("Click a shortcut to change it · Esc to return", false);
            cx.notify();
            return;
        }
        let key = collection::key(&m.path);
        if self
            .active
            .iter()
            .chain(self.waiting.iter())
            .any(|j| j.replace.as_ref().is_some_and(|update| update.key == key))
        {
            self.preset_notice("Wait for this outfit to finish updating".into(), true, cx);
            cx.notify();
            return;
        }
        let name = m.name.clone();
        let show_name = m.requirement.is_none();
        self.switch(i, cx);
        if !self.error && show_name {
            self.say(format!("Enabled {name} · Press F10 in ZZZ"), false);
            self.preset_notice(self.status.clone(), false, cx);
        }
    }

    fn outfit_history_list(&self, cx: &mut Context<Self>) -> (Div, f32) {
        let installed = self
            .mods
            .iter()
            .map(|m| (collection::key(&m.path), m.enabled))
            .collect::<Vec<_>>();
        let indices = visible(&self.recent_outfits.keys, &installed);
        let height = (indices.len() as f32 * 54.).min((self.tools.height - 185.).clamp(110., 324.));
        if indices.is_empty() {
            return (
                row().h(px(50.)).justify_center().child(text(
                    "Enable an outfit to start your history.",
                    12.,
                    DIM,
                )),
                50.,
            );
        }
        let mut list = col()
            .id("recent-list")
            .h(px(height))
            .flex_none()
            .overflow_y_scroll();
        for index in indices {
            let item = &self.mods[index];
            let key = installed[index].0.clone();
            let title = if item.badge.is_empty() {
                item.name.clone()
            } else {
                format!("{} · {}", item.name, item.badge)
            };
            let name = fitted_label(cx, &title, 211., 13., FontWeight::BOLD, false);
            let tint = if item.enabled { accent() } else { DIM };
            let cover = row()
                .flex_none()
                .size(px(38.))
                .rounded(px(9.))
                .overflow_hidden()
                .bg(rgb(DARK))
                .justify_center()
                .map(|d| {
                    if let Some(path) = &item.cover {
                        d.child(crate::covers::artwork(path.clone()).size_full().object_fit(ObjectFit::Cover))
                    } else {
                        d.child(svg().path("shirt").size(px(20.)).text_color(rgb(DIM)))
                    }
                });
            list = list.child(
                row()
                    .id(("recent-entry", index))
                    .flex_none()
                    .h(px(50.))
                    .my(px(2.))
                    .gap_2()
                    .px(px(6.))
                    .rounded(px(13.))
                    .border_1()
                    .border_color(rgb(LINE))
                    .bg(rgb(PANEL))
                    .cursor_pointer()
                    .hover(|d| d.border_color(rgb(accent())).bg(rgb(0x343438)))
                    .active(|d| d.bg(rgb(DARK)))
                    .child(cover)
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                text(name, 13., WHITE)
                                    .font_weight(FontWeight::BOLD)
                                    .truncate(),
                            )
                            .child(text(
                                if item.enabled {
                                    "Enabled · Open settings"
                                } else {
                                    "Enable outfit"
                                },
                                11.,
                                tint,
                            )),
                    )
                    .child(svg().path("forward").size(px(13.)).text_color(rgb(tint)))
                    .tooltip(move |_, cx| cx.new(|_| polish::DetailTip(title.clone())).into())
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !s.prepare_outfits(cx) {
                            return;
                        }
                        if let Some(i) = s.mods.iter().position(|m| collection::key(&m.path) == key)
                        {
                            s.wear_recent(i, cx)
                        } else {
                            s.preset_notice("Outfit no longer available".into(), true, cx);
                            cx.notify();
                        }
                    })),
            );
        }
        (div().child(list), height)
    }

    pub(super) fn character_popup(&self, cx: &mut Context<Self>) -> Option<Div> {
        let popup = self.recent_outfits.popup.as_ref()?;
        let agent = self.agents.iter().find(|a| a.name == popup.character)?;
        let pinned = self.tools.settings.agents.contains(&agent.name);
        let width = if popup.history { 323. } else { 241. };
        let label = fitted_label(cx, &agent.name, width - 77., 16., FontWeight::BLACK, true);
        let header = row()
            .h(px(42.))
            .gap_2()
            .px_1()
            .child(avatar(agent, 31.))
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        text(
                            if popup.history {
                                "RECENTLY USED"
                            } else {
                                "CHARACTER"
                            },
                            10.,
                            accent(),
                        )
                        .font_weight(FontWeight::BLACK),
                    )
                    .child(text(label, 16., WHITE).truncate()),
            );
        let panel = polish::Menu::new(width).add(header, 42.);
        let panel = if popup.history {
            let (list, h) = self.outfit_history_list(cx);
            panel.add(list, h).action(self.random_button(cx))
        } else {
            panel
                .action(self.random_button(cx))
                .action(self.recent_button(cx))
                .action(
                    polish::menu_action("character-shop-direct", "banana", "GameBanana", 0xffde13)
                        .on_click(cx.listener(|s, _, _, cx| {
                            if s.prepare_outfits(cx) {
                                s.open_library_store(cx);
                            }
                        })),
                )
                .action(
                    polish::menu_action(
                        "character-pin-direct",
                        "favorite",
                        if pinned {
                            "Unpin character"
                        } else {
                            "Pin character"
                        },
                        0xffd645,
                    )
                    .on_click(cx.listener(|s, _, _, cx| {
                        if let Some(i) = s.outfit_target_index() {
                            s.toggle_pin(i, cx);
                        }
                        cx.notify();
                    })),
                )
        };
        let backdrop = polish::menu_backdrop(
            "close-agent-menu",
            |s| {
                s.recent_outfits.dismiss();
            },
            cx,
        );
        Some(panel.show(
            self,
            if popup.history {
                "recent-panel"
            } else {
                "agent-commands"
            },
            popup.x + 8.,
            popup.y,
            backdrop,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{LIMIT, State, pick, visible};
    #[test]
    fn history_uses_stable_keys_and_successful_switch_direction() {
        let mut s = State::default();
        let moves = vec![
            ("Belle/Dress".into(), "Belle/DISABLED_Dress".into()),
            ("Belle/DISABLED_Hoodie".into(), "Belle/Hoodie".into()),
        ];
        assert!(s.remember(&moves, false));
        assert_eq!(s.keys, ["belle/hoodie", "belle/dress"]);
        assert!(!s.remember(&moves, false));
        assert!(s.remember(&moves, true));
        assert_eq!(s.keys, ["belle/dress", "belle/hoodie"]);
        assert!(!s.remember(
            &vec![("Belle/Hoodie".into(), "Archive/Hoodie".into())],
            false
        ));
        let many = (0..LIMIT + 4)
            .map(|i| {
                (
                    format!("Wise/DISABLED_{i}").into(),
                    format!("Wise/{i}").into(),
                )
            })
            .collect();
        assert!(s.remember(&many, false));
        assert_eq!(s.keys.len(), LIMIT);
    }
    #[test]
    fn deleted_or_ambiguous_entries_disappear_and_current_outfits_are_shown() {
        let used = [
            "wise/coat",
            "belle/missing",
            "belle/old",
            "belle/old",
            "belle/duplicate",
        ]
        .map(String::from);
        let installed = vec![
            ("belle/now".into(), true),
            ("belle/old".into(), false),
            ("belle/duplicate".into(), false),
            ("belle/duplicate".into(), true),
        ];
        assert_eq!(visible(&used, &installed), vec![1, 0]);
        assert_eq!(visible(&[], &installed), vec![0]);
    }
    #[test]
    fn shuffle_avoids_an_immediate_repeat_and_prefers_standard_skin() {
        assert_eq!(pick(&[], None, 0), None);
        assert_eq!(pick(&[(3, true)], Some(3), 1), Some(3));
        assert_eq!(pick(&[(3, true), (4, false)], None, 0), Some(4));
        for seed in 0..10 {
            assert_eq!(
                pick(&[(1, false), (2, false), (3, true)], Some(2), seed),
                Some(1)
            );
        }
    }
}
