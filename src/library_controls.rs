//! Compact controls for the character library, using the same GPUI state and actions.
use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Flyout {
    Mod(u16, u16),
    Options,
}

impl Ui {
    pub(super) fn clean_library(&self) -> bool {
        self.tools.page.is_none()
            && !self.shop
            && self.expanded.is_none()
            && !self.check.open
            && !self.storage.open
            && !self.show_queue
            && self.detail.is_none()
            && !self.is_other()
    }
    pub(super) fn navigation_item(&self, idx: usize, cx: &mut Context<Self>) -> AnyElement {
        let active = self.active.is_some();
        let jobs = self.waiting.len() + usize::from(active);
        let (glyph, tint, label, selected, badge) = match idx {
            0 => (
                "shop",
                0xff8125,
                "Store",
                self.general && !self.show_queue && !self.storage.open && self.tools.page.is_none(),
                0,
            ),
            1 => (
                "download",
                0x28c5ff,
                if self.downloads.paused && jobs > 0 {
                    "Paused"
                } else {
                    "Downloads"
                },
                self.show_queue,
                jobs,
            ),
            2 => ("storage", 0xa07aff, "Storage", self.storage.open, 0),
            _ => (
                "repair",
                0xffcc40,
                "Tools",
                self.tools.page.is_some() && self.tools.page != Some(manager::Page::Folders),
                self.tools.scan.offers.len(),
            ),
        };
        let face = if selected {
            Face::Accent
        } else {
            Face::Navigation(tint)
        };
        control(("nav-link", idx), face)
            .h(px(36.))
            .w_full()
            .px_0()
            .child(
                svg()
                    .path(glyph)
                    .size(px(19.))
                    .flex_none()
                    .text_color(rgb(if selected { DARK } else { tint })),
            )
            .when(badge > 0, |v| {
                v.child(
                    row()
                        .absolute()
                        .top(px(-3.))
                        .right(px(-2.))
                        .h(px(17.))
                        .min_w(px(17.))
                        .border_2()
                        .border_color(rgb(DARK))
                        .px(px(3.))
                        .rounded_full()
                        .justify_center()
                        .bg(rgb(tint))
                        .child(
                            text(
                                if badge > 99 {
                                    "99+".into()
                                } else {
                                    self.effects.count(if idx==1{1}else{2})
                                },
                                10.,
                                DARK,
                            )
                            .not_italic()
                            .font_weight(FontWeight::BLACK),
                        ),
                )
            })
            .when(idx == 1 && active, |v| {
                v.child(
                    div()
                        .absolute()
                        .bottom(px(-2.))
                        .left(px(6.))
                        .right(px(6.))
                        .h(px(3.))
                        .rounded_full()
                        .bg(rgb(DARK))
                        .child(
                            div()
                                .h_full()
                                .rounded_full()
                                .bg(rgb(tint))
                                .w(relative(self.progress.clamp(0., 1.))),
                        ),
                )
            })
            .tooltip(move |_, cx| {
                cx.new(|_| {
                    polish::Tip(match idx {
                        0 => "Browse GameBanana",
                        1 if label == "Paused" => "Queue paused",
                        1 => "Downloads and history",
                        2 => "Manage storage",
                        _ => "Tools · Updates, presets and more",
                    })
                })
                .into()
            })
            .on_click(cx.listener(move |s, _, _, cx| match idx {
                0 => s.open_store(cx),
                1 => s.open_downloads(cx),
                2 => s.open_storage(cx),
                _ => s.open_tools(manager::Page::Updates, cx),
            }))
            .into_any_element()
    }

    pub(super) fn more_button(&self, editor: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        btn(if editor { "mod-more" } else { "library-more" })
            .px_0()
            .size(px(32.))
            .rounded_full()
            .flex_none()
            .justify_center()
            .gap(px(3.))
            .cursor_pointer()
            .hover(|d| d.bg(rgb(LINE)))
            .active(|d| d.opacity(0.7))
            .children((0..3).map(|_| div().size(px(4.)).rounded_full().bg(rgb(WHITE))))
            .when(self.library_flyout.is_none(), |d| {
                d.tooltip(move |_, cx| {
                    cx.new(|_| {
                        polish::Tip(if editor {
                            "Mod actions"
                        } else {
                            "Library options"
                        })
                    })
                    .into()
                })
            })
            .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                let p = e.position();
                s.library_flyout = Some(if editor {
                    Flyout::Mod(f32::from(p.x) as u16, f32::from(p.y) as u16)
                } else {
                    Flyout::Options
                });
                s.capture = None;
                s.field = Field::None;
                s.hovered = None;
                s.chime(false);
                cx.notify()
            }))
    }

    pub(super) fn character_heading(&self, cx: &mut Context<Self>) -> Div {
        let editor = self.expanded.is_some();
        let other = self.is_other();
        let name = &self.agent().name;
        let count = self.mods.len();
        let n = self.mods.iter().filter(|m| m.enabled).count();
        let title = fitted_label(
            cx,
            name,
            self.layout_width() - if editor { 495. } else { 552. },
            21.,
            FontWeight::BLACK,
            true,
        );
        let full = format!("{name} · {n} enabled out of {count}");
        let folder = self.folders.editor_from_folder;
        let team = !editor && self.team_name().is_some();
        let compact = team && self.layout_width() < 870.;
        row()
            .flex_none()
            .h(px(66.))
            .px_4()
            .gap_2()
            .when(team, |d| {
                let hint = format!("Back to {} · Esc", self.team_name().unwrap_or_default());
                d.child(action("back-to-team","back",0xff6021)
                    .w(px(35.)).px_0().flex_none()
                    .tooltip(move |_, cx| cx.new(|_| polish::DetailTip(hint.clone())).into())
                    .on_click(cx.listener(|s,_,_,cx| s.back_to_team(cx))))
            })
            .when(editor, |d| {
                d.child(
                    action("back-to-mods", "back", 0xff6021)
                        .w(px(35.))
                        .px_0()
                        .flex_none()
                        .tooltip(move |_, cx| {
                            cx.new(|_| {
                                polish::Tip(if folder {
                                    "Return to folder · Esc"
                                } else {
                                    "Return to mods · Esc"
                                })
                            })
                            .into()
                        })
                        .on_click(cx.listener(|s, _, _, cx| s.close_editor(cx))),
                )
            })
            .when(!editor, |d| {
                if other {
                    d.child(avatar(self.agent(), 36.))
                } else {
                    d.child(self.agent_avatar(cx))
                }
            })
            .child(
                row()
                    .id("character-summary")
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(text(title, 21., WHITE).min_w_0().truncate())
                    .child(
                        row()
                            .flex_none()
                            .gap(px(5.))
                            .rounded_full()
                            .bg(rgb(PANEL))
                            .px_2()
                            .h(px(22.))
                            .when(n > 0, |d| {
                                d.child(div().size(px(6.)).rounded_full().bg(rgb(accent())))
                            })
                            .child(
                                text(self.effects.count(0), 12., WHITE).font_weight(FontWeight::BOLD),
                            ),
                    )
                    .tooltip(move |_, cx| cx.new(|_| polish::DetailTip(full.clone())).into()),
            )
            .when(team && !self.picks.active, |d| {
                let Some((prev, next)) = self.adjacent_agents() else { return d };
                d.when(prev != next, |d| d.child(self.quick_agent(prev, false, cx)))
                    .child(self.quick_agent(next, true, cx))
            })
            .child(
                action("character-shop", "banana", 0xffde13)
                    .h(px(36.))
                    .flex_none()
                    .when(compact, |d| d.w(px(38.)).px_0())
                    .when(!compact, |d| d.child("GameBanana"))
                    .tooltip(|_, cx| {
                        cx.new(|_| polish::Tip("Browse GameBanana for this character"))
                            .into()
                    })
                    .on_click(cx.listener(|s, _, _, cx| s.open_library_store(cx))),
            )
            .when(!editor, |d| d.child(self.more_button(false, cx)))
    }
    pub(super) fn library_options(&self, kind: Flyout, cx: &mut Context<Self>) -> Div {
        use polish::{Menu, menu_action, menu_backdrop};
        let width = 246.;
        let (x, y) = match kind {
            Flyout::Mod(x, y) => (x as f32 - width + 34., y as f32 + 15.),
            Flyout::Options => (self.width - width - 16., preset_bar::HEIGHT + 54.),
        };
        let mut menu = Menu::new(width);
        if matches!(kind, Flyout::Mod(..)) {
            let Some(i) = self.expanded.filter(|i| *i < self.mods.len()) else {
                return div();
            };
            let m = &self.mods[i];
            let backup = m.has_repair && m.target.as_ref().is_none_or(|t| t.current == t.source);
            menu = menu.heading("Mod actions");
            if self.tools.settings.repair_alpha {
                menu = menu.action(
                    menu_action("repair", "repair", "Repair", 0xff8100).on_click(cx.listener(
                        move |s, _, _, cx| {
                            s.library_flyout = None;
                            s.check_mod(i, false, cx)
                        },
                    )),
                );
                if backup {
                    menu = menu
                        .action(
                            menu_action("previous-logs", "read", "Repair logs", 0x9fe0ff).on_click(
                                cx.listener(move |s, _, _, cx| {
                                    s.library_flyout = None;
                                    let _ = Command::new("explorer.exe")
                                        .arg(repair::history(&s.mods[i].path))
                                        .spawn();
                                    cx.notify()
                                }),
                            ),
                        )
                        .action(
                            menu_action("restore-mod", "reset", "Roll back repair", 0xffb876).on_click(
                                cx.listener(move |s, _, _, cx| {
                                    s.library_flyout = None;
                                    s.check_mod(i, true, cx)
                                }),
                            ),
                        );
                }
                menu = menu.line();
            }
            menu = menu
                .action(
                    menu_action("folder", "folder", "Open folder", 0x27c6ff).on_click(cx.listener(
                        move |s, _, _, cx| {
                            s.library_flyout = None;
                            let _ = Command::new("explorer.exe").arg(&s.mods[i].path).spawn();
                            cx.notify()
                        },
                    )),
                )
                .action(
                    menu_action("editor-cover", "picture", "Change cover", 0x28ccff)
                        .child(skin::chevrons())
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.library_flyout = None;
                            s.cover(i, cx)
                        })),
                );
            if !m.keys.is_empty() {
                menu = menu.action(
                    self.reset_shortcuts(i, cx)
                        .justify_start()
                        .w_full()
                        .h(px(34.)),
                );
            }
            menu = menu
                .action(self.smart_control(cx).w_full().justify_between().h(px(34.)))
                .line()
                .action(
                    menu_action("archive-mod", "archive", if m.enabled { "Disable to archive" } else { "Archive" }, 0xb49bff)
                    .when(m.enabled, |d| d.opacity(0.55).cursor_default())
                    .when(!m.enabled, |d| d.on_click(
                        cx.listener(move |s, _, _, cx| {
                            s.library_flyout = None;
                            s.archive_card(i, cx)
                        }),
                    )),
                )
                .action(
                    menu_action(
                        "remove",
                        "trash",
                        if m.enabled {
                            "Disable & review deletion"
                        } else if self.tools.settings.skip_delete_confirmation {
                            "Delete"
                        } else {
                            "Delete…"
                        },
                        0xff5348,
                    )
                    .when(!m.enabled, |d| d.child(
                        text("PERMANENT", 10., 0xff9386)
                            .font_weight(FontWeight::BLACK)
                            .font_family("Segoe UI")
                            .not_italic(),
                    ))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.library_flyout = None;
                        s.review_delete_one(i, cx);
                        cx.notify()
                    })),
                );
        } else {
            menu = menu
                .heading("Library options")
                .action(self.smart_control(cx).w_full().justify_between().h(px(34.)));
            if !self.is_other() {
                menu = menu
                    .action(self.recent_button(cx))
                    .action(self.random_button(cx));
            }
            menu = menu.line().action(
                menu_action("select-many", "modules", "Select mods", 0x47cfff).on_click(
                    cx.listener(|s, _, _, cx| {
                        s.library_flyout = None;
                        s.picks.active = true;
                        cx.notify()
                    }),
                ),
            );
            if !self.is_other() {
                menu = menu.action(
                    menu_action("character-archive", "archive", "View archive", 0xb49bff)
                        .child(skin::chevrons())
                        .on_click(cx.listener(|s, _, _, cx| s.open_character_archive(cx))),
                );
            }
            if self.undo.is_some() {
                menu = menu.action(
                    menu_action("undo-library", "reset", "Undo", 0xb3ed94).on_click(cx.listener(
                        |s, _, _, cx| {
                            s.library_flyout = None;
                            s.undo(cx);
                            s.preset_notice(s.status.clone(), s.error, cx)
                        },
                    )),
                );
            }
            menu = menu
                .line()
                .add(
                    text("Grid size", 12., DIM)
                        .ml_2()
                        .line_height(px(17.))
                        .font_weight(FontWeight::BOLD),
                    17.,
                )
                .add(self.grid_picker(cx).justify_between(), 30.);
        }
        menu.show(
            self,
            "library-flyout",
            x,
            y,
            menu_backdrop("close-library-options", |s| s.library_flyout = None, cx),
        )
    }
}
