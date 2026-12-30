//! Regular folders store explicit picks. Teams show the current installed
//! catalog for each roster member, including future downloads.
use super::*;

fn normalized(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn words(raw: &str) -> Vec<String> {
    raw.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(normalized)
        .collect()
}

fn matches(row: &Choice, terms: &[String]) -> bool {
    if terms.is_empty() {
        return true;
    }
    let agent = normalized(&row.agent);
    let name = normalized(&row.name);
    let key = normalized(&row.key);
    terms
        .iter()
        .all(|word| agent.contains(word) || name.contains(word) || key.contains(word))
}

pub(super) fn visible(
    rows: &[Choice],
    selected: &BTreeSet<String>,
    choosing: bool,
    agent: Option<&str>,
    query: &str,
) -> Vec<usize> {
    let terms = words(query);
    rows.iter()
        .enumerate()
        .filter(|(_, r)| {
            (choosing || selected.contains(&r.key))
                && agent.is_none_or(|a| a.eq_ignore_ascii_case(&r.agent))
                && matches(r, &terms)
        })
        .map(|(i, _)| i)
        .collect()
}

pub(super) fn grouped(rows: &[Choice], indices: &[usize]) -> BTreeMap<String, Vec<usize>> {
    let mut groups = BTreeMap::<String, Vec<usize>>::new();
    for &i in indices {
        let row = &rows[i];
        groups.entry(row.agent.to_lowercase()).or_default().push(i);
    }
    groups
}

impl State {
    pub(super) fn begin_pick(&mut self) {
        self.before_pick = Some((
            std::mem::take(&mut self.query),
            std::mem::take(&mut self.scroll),
        ));
        self.choosing = true;
        self.typing = true;
    }
    pub(super) fn end_pick(&mut self, saved: bool) {
        self.choosing = false;
        self.typing = true;
        self.pending.clear();
        self.picked_agents.clear();
        let original = self.before_pick.take();
        if !saved && let Some(view) = original {
            (self.query, self.scroll) = view;
        } else {
            self.reset_scope();
        }
    }

    pub(super) fn reset_scope(&mut self) {
        self.scroll = ScrollHandle::new();
        self.query.clear();
        self.typing = true;
    }
}

impl Ui {
    pub(super) fn kind_picker(&self, cx: &mut Context<Self>) -> Div {
        let mut line = row().gap_2();
        for kind in [Kind::Mods, Kind::Characters] {
            let on = self.folders.kind == kind;
            let tint = COLORS[self.folders.color % COLORS.len()];
            let fg = if on { DARK } else { WHITE };
            let chip = row()
                .id(("folder-kind", kind as usize))
                .relative()
                .h(px(42.))
                .flex_1()
                .min_w_0()
                .gap_2()
                .justify_center()
                .rounded_full()
                .bg(rgb(if on { tint } else { DARK }))
                .border_2()
                .border_color(rgb(if on { DARK } else { LINE }))
                .hover(|d| d.border_color(rgb(tint)))
                .cursor_pointer()
                .child(icon(kind.icon()).text_color(rgb(fg)).text_size(px(17.)))
                .child(
                    text(kind.title(), 14., fg)
                        .font_family(skin::DISPLAY)
                        .italic()
                        .font_weight(FontWeight::BLACK),
                )
                .when(on, |d| {
                    d.child(icon("\u{e73e}").text_color(rgb(DARK)).text_size(px(12.)))
                })
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.folders.kind = kind;
                    cx.notify()
                }));
            line = line.child(chip);
        }
        col().gap_1().child(line).child(
            text(
                match self.folders.kind {
                    Kind::Mods => "One grid of mods from any character.",
                    Kind::Characters => {
                        "Pick characters to see all their installed mods automatically."
                    }
                },
                12.,
                DIM,
            )
            .ml_1(),
        )
    }
}

enum Card {
    Browse,
    Character(String, Vec<usize>),
    Mod(usize),
}

pub(super) fn roster<'a>(
    names: impl Iterator<Item = &'a str>,
    rows: &[Choice],
    hits: &[usize],
    folder: &Folder,
    choosing: bool,
    query: &str,
) -> Vec<(String, Vec<usize>)> {
    let mut groups = grouped(rows, hits);
    let mut agents = folder.roster();
    let terms = words(query);
    for name in names {
        let key = name.to_lowercase();
        if choosing || agents.contains_key(&key) {
            agents.insert(key, name.to_owned());
        }
    }
    for (key, indices) in &groups {
        if !choosing {
            agents.insert(key.clone(), rows[indices[0]].agent.clone());
        }
    }
    agents
        .into_iter()
        .filter_map(|(key, name)| {
            let matching = groups.remove(&key).unwrap_or_default();
            let label = normalized(&name);
            (!matching.is_empty() || terms.iter().all(|term| label.contains(term)))
                .then_some((name, matching))
        })
        .collect()
}

fn neighbors(agents: &[String], current: &str) -> Option<(String, String)> {
    let n = agents.len();
    if n < 2 {
        return None;
    }
    let pos = agents
        .iter()
        .position(|a| a.eq_ignore_ascii_case(current))?;
    Some((
        agents[(pos + n - 1) % n].clone(),
        agents[(pos + 1) % n].clone(),
    ))
}

impl Ui {
    pub(super) fn roster_cards(
        &self,
        rows: &[Choice],
        hits: &[usize],
        f: &Folder,
        choosing: bool,
        query: &str,
    ) -> Vec<(String, Vec<usize>)> {
        roster(
            self.agents
                .iter()
                .filter(|a| a.id != other::ID)
                .map(|a| a.name.as_str()),
            rows,
            hits,
            f,
            choosing,
            query,
        )
    }

    // A team is a return destination, not a second mod browser. Use the same
    // selected agent, item list, live downloads and commands as the sidebar.
    pub(crate) fn team_name(&self) -> Option<&str> {
        if self.tools.page.is_some()
            || self.show_queue
            || self.storage.open
            || self.general
            || self.check.open
        {
            return None;
        }
        let name = self.folders.team.as_deref()?;
        let f = self.tools.settings.mod_folders.get(self.folders.index)?;
        (f.kind == Kind::Characters && f.name == name).then_some(name)
    }

    pub(crate) fn adjacent_agents(&self) -> Option<(String, String)> {
        self.team_name()?;
        let f = self.tools.settings.mod_folders.get(self.folders.index)?;
        let agents = self
            .roster_cards(&[], &[], f, false, "")
            .into_iter()
            .map(|(name, _)| name)
            .filter(|n| self.agents.iter().any(|a| a.name.eq_ignore_ascii_case(n)))
            .collect::<Vec<_>>();
        neighbors(&agents, &self.agent().name)
    }

    pub(crate) fn back_to_team(&mut self, cx: &mut Context<Self>) {
        if self.team_name().is_none() || self.preset_locked() {
            return;
        }
        self.folders.team = None;
        self.expanded = None;
        self.open_tools(manager::Page::Folders, cx);
        self.scan_folder(cx);
    }

    pub(super) fn choose_agent(&mut self, agent: String, cx: &mut Context<Self>) {
        self.field = Field::None;
        self.folders.feedback = None;
        if self.folders.choosing {
            let key = agent.to_lowercase();
            if self.folders.picked_agents.remove(&key).is_none() {
                self.folders.picked_agents.insert(key, agent);
            }
        } else {
            self.jump_agent(agent, cx);
            return;
        }
        self.chime(false);
        cx.notify();
    }
    pub(crate) fn jump_agent(&mut self, agent: String, cx: &mut Context<Self>) {
        if self.preset_locked() {
            return;
        }
        let Some(f) = self.tools.settings.mod_folders.get(self.folders.index) else {
            return;
        };
        if f.kind != Kind::Characters || !f.roster().contains_key(&agent.to_lowercase()) {
            return;
        }
        let Some(i) = self
            .agents
            .iter()
            .position(|a| a.name.eq_ignore_ascii_case(&agent))
        else {
            self.folders.feedback =
                Some(("Character unavailable · Refresh this folder".into(), true));
            cx.notify();
            return;
        };
        let team = f.name.clone();
        self.select_library(i, true, cx);
        self.folders.team = Some(team);
        self.folders.feedback = None;
    }

    pub(crate) fn quick_agent(
        &self,
        agent: String,
        next: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let hint = format!("{} · Ctrl+{}", agent, if next { "Right" } else { "Left" });
        let portrait = self
            .agents
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(&agent))
            .map(|a| avatar(a, 25.));
        let glyph = icon(if next { "\u{e76c}" } else { "\u{e76b}" })
            .text_size(px(11.))
            .text_color(rgb(WHITE));
        let mut chip = row()
            .id(("folder-neighbor", usize::from(next)))
            .h(px(33.))
            .flex_none()
            .rounded_full()
            .border_2()
            .border_color(rgb(LINE))
            .bg(rgb(DARK))
            .px(px(5.))
            .gap_1()
            .cursor_pointer()
            .hover(|d| d.border_color(rgb(accent())).bg(rgb(0x303033)))
            .active(|d| d.bg(rgb(0x080809)));
        if next {
            chip = chip.children(portrait).child(glyph)
        } else {
            chip = chip.child(glyph).children(portrait)
        }
        chip.tooltip(move |_, cx| cx.new(|_| polish::DetailTip(hint.clone())).into())
            .on_click(cx.listener(move |s, _, _, cx| s.jump_agent(agent.clone(), cx)))
    }

    pub(super) fn folder_grid(
        &self,
        rows: &[Choice],
        hits: &[usize],
        selected: &BTreeSet<String>,
        f: &Folder,
        characters: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let choosing = self.folders.choosing;
        let mut list = Vec::new();
        let with_browse = self.folders.index != ENABLED && !choosing && (!characters || f.roster().is_empty());
        if with_browse {
            list.push(Card::Browse);
        }
        if characters {
            list.extend(
                self.roster_cards(rows, hits, f, choosing, &self.folders.query)
                    .into_iter()
                    .map(|(name, ids)| Card::Character(name, ids)),
            );
        } else {
            list.extend(hits.iter().copied().map(Card::Mod));
        }
        let (mut cols, mut width) = self.columns();
        // Keep a full-size toggle and legible labels at narrow widths.
        if width < 122. {
            let room = (self.width - self.rail() - 32.).max(122.);
            cols = (((room + 14.) / 136.).floor() as usize).max(1);
            width = ((room + 14.) / cols as f32 - 14.).floor();
        }
        let mut grid = col()
            .flex_1()
            .min_h_0()
            .id(("folder-grid", self.folders.index))
            .gap(px(14.))
            .track_scroll(&self.folders.scroll)
            .overflow_y_scroll();
        for group in list.chunks(cols) {
            let mut line = row()
                .flex_none()
                .items_start()
                .pl(px(self.grid_inset(cols, width)))
                .gap(px(14.));
            for card in group {
                let item = match card {
                    Card::Browse => self.browse_square(width, f, cx).into_any_element(),
                    Card::Character(name, group) => {
                        self.character_square(name.clone(), group, rows, width, f, cx)
                    }
                    Card::Mod(i) => {
                        self.mod_square(*i, &rows[*i], selected.contains(&rows[*i].key), width, cx)
                    }
                };
                line = line.child(item);
            }
            grid = grid.child(line);
        }
        if list.len() == usize::from(with_browse)
            && (!with_browse || !self.folders.query.trim().is_empty())
        {
            let label = if self.folders.query.trim().is_empty() {
                if self.folders.index == ENABLED {
                    "No mods enabled. Turn one on in a character library or Other."
                } else {
                    "No installed mods"
                }
            } else {
                "No matches"
            };
            grid = grid.child(text(label, 13., DIM).ml_1());
        }
        grid
    }

    fn browse_square(&self, width: f32, f: &Folder, cx: &mut Context<Self>) -> Stateful<Div> {
        let tint = f.tint();
        let size = (width * 0.31).clamp(35., 70.);
        let small = width < 169.;
        let characters = f.kind == Kind::Characters;
        let label = if characters {
            if small { "Add" } else { "Add characters" }
        } else if small {
            "Browse"
        } else {
            "Browse installed"
        };
        let sub = if characters {
            if small {
                "Characters"
            } else {
                "Choose your team"
            }
        } else if small {
            "Installed mods"
        } else {
            "All characters"
        };
        let hint = if characters {
            "Pick characters, including those with no mods"
        } else if self.folders.query.is_empty() {
            "Choose installed mods for this folder"
        } else {
            "Search installed mods with this filter"
        };
        let face = col()
            .relative()
            .flex_1()
            .w_full()
            .items_center()
            .justify_center()
            .rounded_t(px(12.))
            .bg(rgb(motion::mix(0x19191c, tint, 0.055)))
            .group_hover("folder-add", |d| {
                d.bg(rgb(motion::mix(0x19191c, tint, 0.14)))
            })
            .child(
                row()
                    .relative()
                    .size(px(size))
                    .rounded_full()
                    .border_2()
                    .border_color(rgb(DARK))
                    .justify_center()
                    .bg(rgb(tint))
                    .child(
                        icon("\u{e710}")
                            .text_size(px(size * 0.52))
                            .text_color(rgb(DARK)),
                    ),
            );
        square("folder-browse", width, Some(tint))
            .group("folder-add")
            .child(face)
            .child(caption(label, sub, tint, width, cx))
            .tooltip(move |_, cx| cx.new(|_| polish::Tip(hint)).into())
            .on_click(cx.listener(|s, _, _, cx| {
                let query = s.folders.query.clone();
                s.choose_members(true, cx);
                s.folders.query = query;
                s.scan_folder(cx);
            }))
    }

    fn character_square(
        &self,
        agent: String,
        group: &[usize],
        rows: &[Choice],
        width: f32,
        f: &Folder,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = agent.to_lowercase();
        let count = group.len();
        let choosing = self.folders.choosing;
        let picked = self.folders.picked_agents.contains_key(&key);
        let enabled = group.iter().filter(|&&i| rows[i].live).count();
        let checked = if choosing { picked } else { enabled > 0 };
        let tint = if checked { accent() } else { f.tint() };
        let preview = self
            .agents
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(&agent))
            .and_then(|a| portrait::cached_path(a.id, true))
            .or_else(|| group.iter().find_map(|&i| rows[i].cover.clone()));
        let status = if count > 0
            && !self.folders.query.is_empty()
            && (count == 1
                || !words(&self.folders.query)
                    .iter()
                    .all(|w| normalized(&agent).contains(w)))
        {
            format!(
                "{}{}",
                rows[group[0]].name,
                if count > 1 {
                    format!(" +{}", count - 1)
                } else {
                    String::new()
                }
            )
        } else if choosing {
            format!("{count} installed")
        } else if count == 0 {
            "No mods installed".to_owned()
        } else {
            format!(
                "{count} {} · {enabled} on",
                if count == 1 { "mod" } else { "mods" }
            )
        };
        let tip = if choosing && picked && count > 0 {
            format!(
                "{agent} · Deselect to unlink this character and their mods. Files stay installed."
            )
        } else {
            format!("{agent} · {status}")
        };
        let face = artwork(preview, &agent, width, f.tint()).child(
            row()
                .absolute()
                .top_1()
                .right_1()
                .rounded_full()
                .size(px(25.))
                .bg(rgb(if choosing && picked { accent() } else { DARK }))
                .justify_center()
                .child(
                    icon(if choosing {
                        if picked { "\u{e73e}" } else { "\u{e710}" }
                    } else {
                        "\u{e76c}"
                    })
                    .text_size(px(13.))
                    .text_color(rgb(if choosing && picked { DARK } else { tint })),
                ),
        );
        let item = square(
            SharedString::from(format!("roster-{key}")),
            width,
            checked.then_some(tint),
        )
        .child(face)
        .child(caption(
            &agent,
            &status,
            if checked { tint } else { WHITE },
            width,
            cx,
        ))
        .tooltip(move |_, cx| cx.new(|_| polish::DetailTip(tip.clone())).into())
        .on_click(cx.listener(move |s, _, _, cx| s.choose_agent(agent.clone(), cx)));
        self.motion
            .reorder_only(format!("folder-agent-{key}"), item)
    }

    fn mod_square(
        &self,
        i: usize,
        c: &Choice,
        on: bool,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let choosing = self.folders.choosing;
        let checked = if choosing { on } else { c.live };
        let tint = if checked { accent() } else { WHITE };
        let mut face = artwork(c.cover.clone(), &c.name, width, LINE);
        let key = c.key.clone();
        if choosing {
            face = face.child(
                row()
                    .absolute()
                    .top_1()
                    .right_1()
                    .size(px(27.))
                    .rounded_full()
                    .bg(rgb(if on { accent() } else { DARK }))
                    .border_2()
                    .border_color(rgb(DARK))
                    .justify_center()
                    .child(
                        icon(if on { "\u{e73e}" } else { "\u{e710}" }).text_color(rgb(if on {
                            DARK
                        } else {
                            WHITE
                        })),
                    ),
            );
        } else {
            face = face.child(
                row()
                    .id(("folder-switch", i))
                    .absolute()
                    .top_1()
                    .right_1()
                    .p(px(4.))
                    .bg(rgba(0x080808ee))
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(0x51582c)))
                    .active(|d| d.opacity(0.82))
                    .child(self.motion.track(folder_knob(i), c.live))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        cx.stop_propagation();
                        s.toggle_member(&key, cx)
                    })),
            );
        }
        let status = c.agent.as_str();
        let hint = format!("{} · {}", c.agent, c.name);
        let item = square(("folder-mod", i), width, checked.then_some(tint))
            .child(face)
            .child(caption(&c.name, status, tint, width, cx))
            .tooltip(move |_, cx| cx.new(|_| polish::DetailTip(hint.clone())).into())
            .on_click(cx.listener(move |s, _, _, cx| {
                if !choosing {
                    s.visit_member(i, cx);
                    return;
                }
                if let Some(r) = s.folders.catalog.as_ref().and_then(|v| v.get(i)) {
                    if !s.folders.pending.remove(&r.key) {
                        s.folders.pending.insert(r.key.clone());
                    }
                }
                cx.notify()
            }));
        self.motion
            .reorder_only(format!("folder-member-{}", c.key), item)
    }
}

fn square(id: impl Into<ElementId>, width: f32, edge: Option<u32>) -> Stateful<Div> {
    col()
        .id(id)
        .relative()
        .size(px(width))
        .flex_none()
        .p(px(5.))
        .rounded(px(18.))
        .overflow_hidden()
        .cursor_pointer()
        .child(skin::card(18., edge))
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(18.))
                .border_2()
                .border_color(rgba(0x00000000))
                .group_hover("folder-square", |d| {
                    d.border_color(rgb(edge.unwrap_or(WHITE)))
                }),
        )
        .group("folder-square")
        .active(|d| d.opacity(0.83))
}

fn artwork(path: Option<std::path::PathBuf>, name: &str, width: f32, tint: u32) -> Div {
    let side = width - 10.;
    row()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_hidden()
        .justify_center()
        .bg(rgb(motion::mix(0x202023, tint, 0.12)))
        .map(|d| {
            if let Some(path) = path {
                d.child(crate::covers::artwork(path).size_full().object_fit(ObjectFit::Cover))
            } else {
                d.child(text(
                    name.chars().next().unwrap_or('?').to_string(),
                    side * 0.28,
                    WHITE,
                ))
            }
        })
        .child(cover_corners(12., 0x060606))
}

fn caption(title: &str, subtitle: &str, tint: u32, width: f32, cx: &App) -> Div {
    let size = if width < 164. || title.chars().count() > 20 {
        12.5
    } else {
        14.
    };
    let label = fitted_label(cx, title, width - 25., size, FontWeight::BLACK, true);
    let sub = fitted_label(cx, subtitle, width - 25., 11.5, FontWeight::NORMAL, false);
    col()
        .relative()
        .w_full()
        .h(px(43.))
        .flex_none()
        .justify_center()
        .px(px(7.))
        .bg(rgb(0x111113))
        .rounded_b(px(12.))
        .child(
            text(label, size, tint)
                .font_family(skin::DISPLAY)
                .font_weight(FontWeight::BLACK)
                .italic()
                .truncate(),
        )
        .child(text(sub, 11.5, DIM).truncate())
}

#[cfg(test)]
mod tests {
    use super::{grouped, visible};
    use crate::{
        collection,
        folders::{Folder, Kind, State},
        preset_edit,
    };
    use std::{collections::BTreeSet, path::PathBuf};
    #[test]
    fn legacy_defaults_to_mods_and_character_exports_remap_only_explicit_links() {
        let old: Folder =
            serde_json::from_str(r#"{"name":"old","members":["belle/red"]}"#).unwrap();
        assert_eq!(old.kind, Kind::Mods);
        let incoming = Folder {
            kind: Kind::Characters,
            ..old.clone()
        };
        let mut dest = Vec::new();
        crate::folders::merge(
            &mut dest,
            &[incoming],
            &[("belle/red".into(), "belle/school".into())].into(),
        );
        let copy: Vec<Folder> =
            serde_json::from_slice(&serde_json::to_vec(&dest).unwrap()).unwrap();
        assert_eq!(copy[0].kind, Kind::Characters);
        assert_eq!(
            copy[0].members,
            BTreeSet::from(["belle/school".to_string()])
        );
    }
    #[test]
    fn queries_span_character_title_and_mod_key_without_expanding_membership() {
        let paths = [
            "Belle/DISABLED_School Day - 1234567",
            "Belle/Red",
            "Jane Doe/Blue",
            "Jane Doe/School",
        ];
        let rows = preset_edit::choices(
            paths.map(PathBuf::from).to_vec(),
            &collection::Settings::default(),
        )
        .unwrap();
        let selected = BTreeSet::from(["jane doe/blue".to_string(), "belle/red".to_string()]);
        let lookup = |editing, agent, q| visible(&rows, &selected, editing, agent, q);
        assert_eq!(lookup(false, None, "  "), vec![0, 2]);
        assert_eq!(lookup(false, None, "school"), Vec::<usize>::new());
        assert_eq!(lookup(true, None, " DAY belle "), vec![1]);
        assert_eq!(lookup(true, None, "school-day"), vec![1]);
        assert_eq!(lookup(true, None, "janedoe BLuE"), vec![2]);
        assert_eq!(lookup(true, Some("Belle"), "school"), vec![1]);
        assert_eq!(lookup(false, Some("Belle"), ""), vec![0]);
        assert_eq!(lookup(true, None, "1234567"), vec![1]);
        assert_eq!(grouped(&rows, &lookup(false, None, "")).len(), 2);
    }
    #[test]
    fn cancel_restores_folder_search_and_save_reveals_every_pick() {
        let mut state = State {
            query: "red".into(),
            ..Default::default()
        };
        state.begin_pick();
        state.query = "blue".into();
        state.end_pick(false);
        assert_eq!(state.query, "red");
        state.begin_pick();
        state.end_pick(true);
        assert!(state.query.is_empty());
        assert!(!state.choosing);
    }

    #[test]
    fn team_includes_future_downloads_without_saving_extra_keys() {
        let mut folder: Folder =
            serde_json::from_str(r#"{"name":"Team","kind":"characters","members":["belle/red"]}"#)
                .unwrap();
        let all = ["Belle", "Soldier 11", "Jane Doe"];
        let hits = super::roster(all.into_iter(), &[], &[], &folder, true, "soldier11");
        assert_eq!(hits, vec![("Soldier 11".to_owned(), vec![])]);
        let mut names = folder.roster();
        names.insert("soldier 11".into(), "Soldier 11".into());
        folder.set_roster(&names);
        let folder: Folder = serde_json::from_slice(&serde_json::to_vec(&folder).unwrap()).unwrap();
        let rows = preset_edit::choices(
            vec![PathBuf::from("Soldier 11/Blue")],
            &collection::Settings::default(),
        )
        .unwrap();
        let keys = folder.installed(rows.iter().map(|r| &r.key));
        let visible = super::visible(&rows, &keys, false, None, "");
        assert_eq!(visible, [0]);
        let shown = super::roster(all.into_iter(), &rows, &visible, &folder, false, "");
        assert_eq!(
            shown,
            vec![
                ("Belle".to_owned(), vec![]),
                ("Soldier 11".to_owned(), vec![0])
            ]
        );
        assert_eq!(folder.members.len(), 1);
    }
    #[test]
    fn teams_include_active_and_inactive_mods_only_for_their_roster() {
        let mut folder: Folder = serde_json::from_str(
            r#"{"name":"Default team","kind":"characters","members":["zhu yuan/old"],"characters":["Robin","Trigger","Zhu Yuan"]}"#
        ).unwrap();
        let paths = [
            "Robin/Red",
            "Trigger/DISABLED_Red",
            "Trigger/Blue",
            "Zhu Yuan/New",
            "Belle/Red",
        ];
        let rows =
            preset_edit::choices(paths.map(PathBuf::from).to_vec(), &Default::default()).unwrap();
        let keys = folder.installed(rows.iter().map(|r| &r.key));
        assert_eq!(keys.len(), 4);
        assert!(keys.contains("trigger/red"));
        assert!(!keys.contains("belle/red"));
        assert!(!keys.contains("zhu yuan/old"));
        assert_eq!(visible(&rows, &keys, false, None, "red").len(), 2);
        let mut roster = folder.roster();
        roster.remove("trigger");
        folder.set_roster(&roster);
        assert_eq!(folder.installed(rows.iter().map(|r| &r.key)).len(), 2);
        folder.kind = Kind::Mods;
        assert_eq!(
            folder.installed(rows.iter().map(|r| &r.key)).as_ref(),
            &folder.members
        );
        assert_eq!(folder.members.len(), 1);
    }

    #[test]
    fn removing_one_character_unlinks_only_their_own_picks() {
        let mut folder:Folder=serde_json::from_str(r#"{"name":"Team","kind":"characters","members":["belle/red","belle/old","jane doe/day"]}"#).unwrap();
        let mut roster = folder.roster();
        roster.remove("belle");
        folder.set_roster(&roster);
        assert_eq!(folder.members, BTreeSet::from(["jane doe/day".to_owned()]));
        assert_eq!(folder.roster(), roster);
    }
    #[test]
    fn switching_wraps_without_a_second_copy_of_the_current_character() {
        let rows = ["Belle".to_owned(), "Jane".to_owned(), "Trigger".to_owned()];
        assert!(super::neighbors(&rows[..1], "Belle").is_none());
        assert_eq!(
            super::neighbors(&rows, "belle"),
            Some(("Trigger".into(), "Jane".into()))
        );
        assert_eq!(
            super::neighbors(&rows, "Trigger"),
            Some(("Jane".into(), "Belle".into()))
        );
    }
}
