use super::*;
use collection::Settings;
pub const NAV: [&str; 4] = ["Store", "Downloads", "Storage", "Tools"];
pub const GROUPS: [&str; 3] = ["Favorites", "Other", "Characters"];
pub fn group_color(group: usize) -> u32 {
    [0xffdc28, 0x00c5ff, accent()][group]
}
pub fn normalized(order: &[usize], n: usize) -> Vec<usize> {
    let mut ids = Vec::new();
    for id in order.iter().copied().chain(0..n) {
        if id < n && !ids.contains(&id) {
            ids.push(id);
            if ids.len() == n {
                break;
            }
        }
    }
    ids
}
impl Settings {
    fn reset_sidebar(&mut self) {
        self.navigation.clear();
        self.groups.clear();
        self.fold_characters = false;
        self.recent_characters = false;
        self.fold_favorites = false;
        self.show_types = false;
    }
    pub fn group(&self, a: &Agent) -> usize {
        if self.agents.contains(&a.name) {
            0
        } else if categories::is_type(a.id) {
            1
        } else {
            2
        }
    }
    pub fn folded(&self, g: usize) -> bool {
        match g {
            0 => self.fold_favorites,
            1 => !self.show_types,
            _ => self.fold_characters,
        }
    }
    pub fn flip_group(&mut self, g: usize) {
        let b = match g {
            0 => &mut self.fold_favorites,
            1 => &mut self.show_types,
            _ => &mut self.fold_characters,
        };
        *b = !*b;
    }
}
pub fn modal() -> Div {
    row()
        .absolute()
        .inset_0()
        .justify_center()
        .bg(rgba(0x000000b8))
        .occlude()
}
pub fn panel(w: f32) -> Div {
    col()
        .w(px(w))
        .p_4()
        .gap_3()
        .relative()
        .rounded(px(22.))
        .child(skin::surface(skin::Surface::Dialog, 22.))
        .shadow_lg()
}
impl Ui {
    fn sidebar_changed(&mut self, groups_changed: bool, cx: &mut Context<Self>) {
        if groups_changed {
            let name = self.agent().name.clone();
            self.tools.settings.order(&mut self.agents);
            self.selected = self.agents.iter().position(|a| a.name == name).unwrap_or(0);
            self.sidebar_scroll = ScrollHandle::new();
            if self.filter.is_empty() {
                self.reveal_agent();
            }
        }
        self.save_tools();
        self.chime(false);
        cx.notify()
    }
    pub fn fold_group(&mut self, g: usize, cx: &mut Context<Self>) {
        self.tools.settings.flip_group(g);
        self.save_tools();
        self.chime(false);
        cx.notify()
    }
    fn order_group(&self, groups: bool, cx: &mut Context<Self>) -> Div {
        let t = &self.tools.settings;
        let (names, order) = if groups {
            (&GROUPS[..], &t.groups)
        } else {
            (&NAV[..], &t.navigation)
        };
        let mut section = col().flex_1().gap_1().child(
            text(
                if groups {
                    "Library sections"
                } else {
                    "Navigation"
                },
                15.,
                WHITE,
            )
            .italic()
            .font_weight(FontWeight::BLACK)
            .mb_1(),
        );
        // Preserve the saved group IDs. Slot 1 is now pinned above the list.
        let visible = normalized(order, names.len())
            .into_iter()
            .filter(|&i| !groups || i != 1)
            .collect::<Vec<_>>();
        let count = visible.len();
        for (pos, id) in visible.into_iter().enumerate() {
            let index = id + if groups { 10 } else { 0 };
            let mut line = row()
                .gap_1()
                .h(px(38.))
                .relative()
                .px_3()
                .child(skin::surface(skin::Surface::Choice, 19.))
                .child(
                    div()
                        .size(px(7.))
                        .bg(rgb(if groups {
                            group_color(id)
                        } else {
                            [0xff7500, 0x00c5ff, 0x9462ff, accent()][id]
                        }))
                        .rounded_full(),
                )
                .child(
                    text(names[id], 13., WHITE)
                        .font_weight(FontWeight::BOLD)
                        .flex_1(),
                );
            if groups {
                line = line.child(
                    btn(("fold-setting", id))
                        .h(px(25.))
                        .px_2()
                        .text_size(px(11.))
                        .child(if t.folded(id) { "Expand" } else { "Collapse" })
                        .on_click(cx.listener(move |s, _, _, cx| s.fold_group(id, cx))),
                );
            }
            for up in [true, false] {
                let ok = if up { pos > 0 } else { pos + 1 < count };
                line = line.child(
                    btn((if up { "up" } else { "down" }, index))
                        .size(px(25.))
                        .px_0()
                        .child(icon(if up { "\u{e70e}" } else { "\u{e70d}" }))
                        .when(!ok, |d| d.opacity(0.25))
                        .when(ok, |d| {
                            d.on_click(cx.listener(move |s, _, _, cx| {
                                let t = &mut s.tools.settings;
                                let (v, n) = if groups {
                                    (&mut t.groups, GROUPS.len())
                                } else {
                                    (&mut t.navigation, NAV.len())
                                };
                                *v = normalized(v, n);
                                if groups {
                                    v.retain(|&i| i != 1);
                                    v.push(1);
                                }
                                v.swap(pos, if up { pos - 1 } else { pos + 1 });
                                s.sidebar_changed(groups, cx)
                            }))
                        }),
                );
            }
            section = section.child(self.motion.slide(format!("pref-{index}"), line))
        }
        section
    }
    fn set_repair_alpha(&mut self, enable: bool, cx: &mut Context<Self>) {
        if enable && !self.repair_prompt {
            return;
        }
        self.repair_prompt = false;
        if self.check.busy || self.check.updating_rules || self.tools.bulk.stop.is_some() {
            self.say("Wait for the current task to finish", true);
            cx.notify();
            return;
        }
        let previous = self.tools.settings.repair_alpha;
        self.tools.settings.repair_alpha = enable;
        if let Err(e) = self.tools.settings.save() {
            self.tools.settings.repair_alpha = previous;
            self.say(format!("Couldn't save settings · {e}"), true);
        } else if !enable {
            self.check = repair_ui::Panel::default();
            self.tools.repair_selection = None;
            if self.tools.page == Some(manager::Page::Repair) {
                self.tools.page = None;
                self.tools.note.clear();
            }
        }
        cx.notify();
    }

    fn repair_preference(&self, cx: &mut Context<Self>) -> Div {
        let on = self.tools.settings.repair_alpha;
        row().gap_2().child(
            col().flex_1()
                .child(row().gap_2()
                    .child(text("Mod repair", 15., WHITE).font_weight(FontWeight::BOLD))
                    .child(text("EARLY ALPHA", 11., 0xffb16c).font_weight(FontWeight::BOLD)))
                .child(text("Show experimental tools for fixing outdated mods.", 12., DIM))
        ).child(
            btn("repair-opt-in").child(if on { "On" } else { "Off" })
                .child(self.motion.track(usize::MAX - 41, on))
                .on_click(cx.listener(|s, _, _, cx| {
                    if s.tools.settings.repair_alpha {
                        s.set_repair_alpha(false, cx);
                    } else {
                        s.repair_prompt = true;
                        cx.notify();
                    }
                }))
        )
    }

    fn repair_warning(&self, cx: &mut Context<Self>) -> Div {
        modal().child(panel(432.)
            .child(text("EARLY ALPHA", 12., 0xffb16c).font_weight(FontWeight::BOLD))
            .child(text("Enable mod repair?", 22., WHITE).font_weight(FontWeight::BOLD))
            .child(div().text_size(px(15.)).text_color(rgb(WHITE))
                .child("Repair rarely works yet. It can miss broken outfits or make a working mod look worse."))
            .child(div().text_size(px(13.)).text_color(rgb(DIM))
                .child("Running Repair changes mod files. Back them up first and test one outfit at a time. Turning this off hides the tools and keeps your changes."))
            .child(row().gap_2().justify_end()
                .child(btn("cancel-repair-alpha").child("Keep off")
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.repair_prompt = false;
                        cx.notify();
                    })))
                .child(primary("confirm-repair-alpha").child("Enable alpha")
                    .on_click(cx.listener(|s, _, _, cx| s.set_repair_alpha(true, cx))))))
    }

    pub fn preferences_view(&self, cx: &mut Context<Self>) -> Div {
        let warnings = !self.tools.settings.mute_conflicts;
        let mut header = row()
            .gap_1()
            .flex_none()
            .child(icon("\u{e713}").text_color(rgb(accent())))
            .child(text("Settings", 21., WHITE).flex_1());
        for (i, label) in ["Sidebar", "Appearance"].into_iter().enumerate() {
            header = header.child(
                control(
                    ("pref-view", i),
                    if self.appearance == (i == 1) {
                        Face::Accent
                    } else {
                        Face::Black
                    },
                )
                .child(label)
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.appearance = i == 1;
                    s.chime(false);
                    cx.notify()
                })),
            );
        }
        header = header
            .child(
                btn("settings-controls").child("Controls")
                    .on_click(cx.listener(|s,_,_,cx|{s.controls.settings=true;cx.notify()})),
            )
            .child(
                btn("settings-transfer")
                    .child(icon("\u{e8ab}"))
                    .child("Transfer")
                    .on_click(cx.listener(|s, _, _, cx| s.open_transfer(cx))),
            )
            .child(
                btn("settings-done")
                    .child("Done")
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.prefs = false;
                        cx.notify()
                    })),
            );
        let main = if self.appearance {
            self.appearance_options(cx)
        } else {
            col().gap_2()
              .child(row().gap_2().child(text("Use the arrows to reorder. Changes save automatically.",13.,DIM).flex_1())
                .child(btn("reset-sidebar").h(px(27.)).text_size(px(12.)).child("Reset sidebar").on_click(cx.listener(|s,_,_,cx|{
                    s.tools.settings.reset_sidebar();
                    s.sidebar_changed(true, cx)
                }))))
              .child(row().gap_3().items_start().child(self.order_group(false,cx)).child(self.order_group(true,cx)))
              .child(div().h(px(1.)).bg(rgb(LINE)))
              .child(setup::settings(cx))
              .child(self.character_sort_preferences(cx))
              .child(self.deletion_preferences(cx))
              .child(self.repair_preference(cx))
              .child(self.swap_options(cx))
              .child(row().gap_2().child(col().flex_1().child(text("Conflict warnings",15.,WHITE).font_weight(FontWeight::BOLD))
                .child(text("Warn when enabled mods overlap and keep a reminder in the sidebar.",12.,DIM)))
                .child(btn("conflict-toggle").child(if warnings{"On"}else{"Off"}).child(self.motion.track(usize::MAX-4,warnings))
                    .on_click(cx.listener(|s,_,_,cx|s.toggle_warnings(cx)))))
        };
        modal().child(
            panel(660.)
                .max_h(px(self.tools.height - 24.))
                .child(header)
                .when(!self.appearance, |view| view.child(self.creator_credit_options(cx)))
                .child(div().h(px(1.)).bg(rgb(LINE)).flex_none())
                .child(
                    col()
                        .id(if self.appearance { "appearance-scroll" } else { "settings-scroll" })
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(main.flex_none()),
                ),
        ).when(self.repair_prompt, |d| d.child(self.repair_warning(cx)))
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn repair_requires_consent_on_fresh_and_upgraded_installs() {
        use super::Settings;
        assert!(!Settings::default().repair_alpha);
        let mut settings: Settings = serde_json::from_str(r#"{"manual":true}"#).unwrap();
        assert!(!settings.repair_alpha);
        for on in [true, false] {
            settings.repair_alpha = on;
            let stored = serde_json::to_vec(&settings).unwrap();
            let loaded: Settings = serde_json::from_slice(&stored).unwrap();
            assert_eq!(loaded.repair_alpha, on);
        }
    }
    #[test]
    fn grid_options_fit_and_always_grow() {
        for width in 710..=3840 {
            for rail in [0, 204, 258, 302] {
                let w = width as f32;
                let usable = w - super::rail(rail, w) - 32.;
                let mut last = 0.;
                for (_, v) in super::GRID_SIZES {
                    let (n, side) = super::grid(usable, v);
                    assert!(
                        side >= 104. && side > last,
                        "width {width}, rail {rail}, grid {v}, {last} to {side}"
                    );
                    assert!(side * n as f32 + 14. * (n - 1) as f32 <= usable);
                    last = side;
                }
            }
        }
        assert_eq!(super::grid(610., 0), (3, 194.));
        assert_eq!(super::GRID_SIZES[super::grid_index(0)].0, "Medium");
    }
    #[test]
    fn sidebar_order_recovers_from_bad_values() {
        assert_eq!(super::normalized(&[2, 1, 1, 8], 4), [2, 1, 0, 3]);
        assert_eq!(super::normalized(&[], 3), [0, 1, 2]);
        assert_eq!(super::normalized(&[2, 2, 8, 1, 0], 3), [2, 1, 0]);
    }
    #[test]
    fn sidebar_round_trip_and_reset_keep_pins_and_other_preferences() {
        let mut settings: super::Settings =
            serde_json::from_str(r#"{"agents":["Belle"],"app_auto":true,"show_types":true}"#)
                .unwrap();
        assert_eq!([0, 1, 2].map(|g| settings.folded(g)), [false; 3]);
        settings.navigation = vec![3, 0, 2, 1];
        settings.groups = vec![2, 1, 0];
        for g in 0..3 {
            settings.flip_group(g);
        }
        let bytes = serde_json::to_vec_pretty(&settings).unwrap();
        let mut loaded: super::Settings = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(loaded.navigation, [3, 0, 2, 1]);
        assert_eq!([0, 1, 2].map(|g| loaded.folded(g)), [true; 3]);
        let mut agents =
            [("Belle", 1), ("UI", 30395), ("Anby", 2), ("Jane", 3)].map(|(name, id)| {
                super::Agent {
                    name: name.into(),
                    id,
                    count: 0,
                }
            });
        loaded.order(&mut agents);
        assert_eq!(
            agents.each_ref().map(|a| a.name.as_str()),
            ["Anby", "Jane", "UI", "Belle"]
        );
        loaded.recent_characters = true;
        loaded.reset_sidebar();
        assert!(!loaded.recent_characters);
        loaded.order(&mut agents);
        assert_eq!(
            agents.each_ref().map(|a| a.name.as_str()),
            ["Belle", "UI", "Anby", "Jane"]
        );
        assert!(loaded.navigation.is_empty() && loaded.groups.is_empty());
        assert_eq!([0, 1, 2].map(|g| loaded.folded(g)), [false, true, false]);
        assert!(loaded.app_auto && loaded.agents.contains("Belle"));
    }
}
pub(super) fn rail(request: u16, width: f32) -> f32 {
    let want = if request == 0 {
        218.
    } else {
        f32::from(request).clamp(204., 308.)
    };
    want.min((width - 492.).max(204.))
}
// Stored values also appear in exported settings. Zero is the recommended size.
pub(super) const GRID_SIZES: [(&str, u16); 4] = [
    ("Small", 126),
    ("Medium", 0),
    ("Large", 211),
    ("Extra large", 258),
];
pub(super) fn grid_index(value: u16) -> usize {
    match value {
        1..=144 => 0,
        186..=234 => 2,
        235.. => 3,
        _ => 1,
    }
}
const GAP: f32 = 14.;
pub(super) fn grid(width: f32, request: u16) -> (usize, f32) {
    // Limit cover growth at breakpoints. Large and XL used to produce
    // identical two-column grids at the normal window width.
    let (pitch, min_cols, max_side) = match grid_index(request) {
        0 => (132., 4, 153.),
        1 => (174., 3, 202.),
        2 => (222., 2, 246.),
        _ => (276., 1, 332.),
    };
    let cols = (((width + GAP) / pitch).floor() as usize).max(min_cols);
    let side = (((width + GAP) / cols as f32) - GAP)
        .floor()
        .clamp(1., max_side);
    (cols, side)
}

impl Ui {
    pub(super) fn grid_inset(&self, columns: usize, side: f32) -> f32 {
        let width = self.width - self.rail() - 32.;
        ((width + GAP - (side + GAP) * columns as f32) * 0.5)
            .floor()
            .max(0.)
    }

    pub(super) fn set_grid(&mut self, value: u16, cx: &mut Context<Self>) {
        if value == self.tools.settings.grid_px {
            return;
        }
        let (old_cols, old_side) = self.columns();
        self.tools.settings.grid_px = value;
        let (cols, _) = self.columns();
        // Keep the first visible mod in view while regrouping rows.
        if self.shop && !self.results.is_empty() {
            let y: f32 = self.feed.0.borrow().base_handle.offset().y.into();
            let top = (-y / (old_side + card_meta::STORE_ROW_EXTRA)).floor() as usize;
            let index = (top * old_cols).min(self.results.len() - 1);
            self.feed
                .scroll_to_item_strict(index / cols, ScrollStrategy::Top);
        } else if !self.shop && self.expanded.is_none() {
            let top = self.card_scroll.top_item();
            self.card_scroll
                .scroll_to_top_of_item(top * old_cols / cols);
        }
        self.hovered = None;
        self.sidebar_changed(false, cx)
    }

    pub(super) fn grid_picker(&self, cx: &mut Context<Self>) -> Div {
        let index = grid_index(self.tools.settings.grid_px);
        let mut glyph = col().gap(px(2.));
        for _ in 0..2 {
            glyph = glyph.child(
                row()
                    .gap(px(2.))
                    .children((0..2).map(|_| div().size(px(5.)).rounded(px(1.)).bg(rgb(DIM)))),
            );
        }
        let mut picker = row()
            .flex_none()
            .h(px(30.))
            .gap(px(2.))
            .pr(px(2.))
            .pl(px(10.))
            .rounded_full()
            .bg(rgb(DARK))
            .border_1()
            .border_color(rgb(LINE))
            .child(glyph.mr(px(4.)))
            .when(self.shop && self.layout_width() >= 940., |v| {
                v.child(
                    text("Grid size", 12., DIM)
                        .font_weight(FontWeight::BOLD)
                        .mr(px(6.)),
                )
            });
        for (i, (name, value)) in GRID_SIZES.into_iter().enumerate() {
            let active = i == index;
            picker = picker.child(
                row()
                    .id(("grid-size", i))
                    .h(px(24.))
                    .w(px(31.))
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .bg(rgb(if active { accent() } else { DARK }))
                    .when(!active, |v| v.hover(|v| v.bg(rgb(LINE))))
                    .active(|v| v.opacity(0.78))
                    .tooltip(move |_, cx| {
                        cx.new(|_| {
                            polish::Tip(if value == 0 {
                                "Medium · Recommended"
                            } else {
                                name
                            })
                        })
                        .into()
                    })
                    .child(
                        text(
                            ["S", "M", "L", "XL"][i],
                            12.,
                            if active { DARK } else { WHITE },
                        )
                        .italic()
                        .font_weight(FontWeight::BLACK),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| s.set_grid(value, cx))),
            );
        }
        picker
    }
    pub(super) fn rail(&self) -> f32 {
        rail(self.tools.settings.sidebar_px, self.width)
    }
    // The existing responsive breakpoints use the original 218px rail.
    pub(super) fn layout_width(&self) -> f32 {
        self.width + 218. - self.rail()
    }
    pub(super) fn size_options(&self, sidebar: bool, cx: &mut Context<Self>) -> Div {
        let t = &self.tools.settings;
        let current = if sidebar {
            t.sidebar_px
        } else {
            GRID_SIZES[grid_index(t.grid_px)].1
        };
        let caption = if sidebar {
            "Sidebar width"
        } else {
            "Grid size"
        };
        let options = if sidebar {
            [
                ("Slim", 204),
                ("Default", 0),
                ("Wide", 258),
                ("Extra wide", 302),
            ]
        } else {
            GRID_SIZES
        };
        let mut line = row().gap_1().child(
            text(caption, 14., WHITE)
                .font_weight(FontWeight::BOLD)
                .w(px(122.)),
        );
        for (i, (label, value)) in options.into_iter().enumerate() {
            line = line.child(
                control(
                    (if sidebar { "set-sidebar" } else { "set-grid" }, i),
                    if value == current {
                        Face::Accent
                    } else {
                        Face::Black
                    },
                )
                .child(label)
                .flex_1()
                .min_w_0()
                .px_1()
                .text_size(px(13.))
                .on_click(cx.listener(move |s, _, _, cx| {
                    if sidebar {
                        s.tools.settings.sidebar_px = value;
                    } else {
                        return s.set_grid(value, cx);
                    }
                    s.sidebar_changed(false, cx)
                })),
            );
        }
        line
    }
}
