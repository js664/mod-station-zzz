//! Small, independent GPUI window. It sends the same actions to the main
//! view so Smart switching, conflict checks, undo and presets stay in sync.
use super::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Mods,
    Character,
    Global,
    Choose,
}
pub(super) struct Quick {
    owner: WeakEntity<Ui>,
    tab: Tab,
    pinned: bool,
    focus: FocusHandle,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn SetWindowPos(
        handle: isize,
        after: isize,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        flags: u32,
    ) -> i32;
}
fn floating(w: &Window, enabled: bool) -> bool {
    let Ok(handle) = HasWindowHandle::window_handle(w) else {
        return false;
    };
    let RawWindowHandle::Win32(win) = handle.as_raw() else {
        return false;
    };
    // Only this application window, no change to position, size or focus.
    unsafe {
        SetWindowPos(
            win.hwnd.get(),
            if enabled { -1 } else { -2 },
            0,
            0,
            0,
            0,
            0x0001 | 0x0002 | 0x0010,
        ) != 0
    }
}
impl Ui {
    pub(super) fn clear_pending(&mut self, cx: &mut Context<Self>) {
        self.pending_reload = false;
        self.say("Reload reminder cleared", false);
        cx.notify();
    }
    pub(super) fn open_quick(&mut self, cx: &mut Context<Self>) {
        if let Some(window) = self.quick
            && window.update(cx, |_, w, _| w.activate_window()).is_ok()
        {
            return;
        }
        self.quick = None;
        cx.spawn(async move |this, cx| {
            let _ = cx.update(|app| {
                let Some(owner) = this.upgrade() else { return };
                let bounds = Bounds::centered(None, size(px(366.), px(414.)), app);
                let result = app.open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        window_min_size: Some(size(px(330.), px(256.))),
                        titlebar: Some(TitlebarOptions {
                            title: Some("Mod Station · Quick switch".into()),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                    |w, cx| {
                        let header = floating(w, true);
                        let view = cx.new(|cx: &mut Context<Quick>| {
                            cx.observe(&owner, |_, _, cx| cx.notify()).detach();
                            cx.observe_release_in(&owner, w, |_, _, window, _| {
                                window.remove_window()
                            })
                            .detach();
                            Quick {
                                owner: owner.downgrade(),
                                tab: Tab::Mods,
                                pinned: header,
                                focus: cx.focus_handle(),
                            }
                        });
                        view.read(cx).focus.focus(w);
                        view
                    },
                );
                owner.update(app, |s, cx| {
                    match result {
                        Ok(handle) => s.quick = Some(handle),
                        Err(e) => s.say(format!("Quick switcher unavailable · {e}"), true),
                    }
                    cx.notify()
                })
            });
        })
        .detach();
    }
}

struct Row {
    i: usize,
    title: String,
    info: String,
    image: Option<std::path::PathBuf>,
    on: bool,
    color: u32,
}
impl Quick {
    fn blocked(s: &Ui) -> bool {
        s.preset_locked()
            || s.downloads.closing
            || s.cover_focus
            || s.prefs
            || s.preset_edit.is_some()
            || s.imports.open
            || s.storage.open
            || s.alerts.open
            || s.app_update.open
            || s.picks.review
            || s.confirm
            || s.capture.is_some()
    }
    fn choose(&mut self, i: usize, cx: &mut Context<Self>) {
        let tab = self.tab;
        let _ = self.owner.update(cx, |s, cx| {
            if Self::blocked(s) {
                return;
            }
            match tab {
                Tab::Choose if i < s.agents.len() => {
                    s.select(i, cx);
                    self.tab = Tab::Mods;
                }
                Tab::Mods if i < s.mods.len() => s.switch(i, cx),
                Tab::Global | Tab::Character if i < s.tools.settings.presets.len() => {
                    s.apply_preset(i, cx)
                }
                _ => {}
            }
        });
        cx.notify()
    }
    fn tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        cx.notify()
    }
}
impl Render for Quick {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label_width = f32::from(window.viewport_size().width) - 128.;
        let Some(owner) = self.owner.upgrade() else {
            return div().into_any_element();
        };
        let ui = owner.read(cx);
        let selected = ui.selected;
        let a = ui.agent().clone();
        let pending = ui.pending_reload;
        let locked = Self::blocked(ui);
        let t = &ui.tools.settings;
        let current = t.current_preset(&a.name).map(|i| &t.presets[i]);
        let active_label = current
            .map(|p| {
                format!(
                    "{} · {}",
                    if p.agent.is_none() {
                        "Global"
                    } else {
                        "Character"
                    },
                    p.name
                )
            })
            .unwrap_or_else(|| format!("{} enabled", ui.mods.iter().filter(|m| m.enabled).count()));
        let rows: Vec<Row> = match self.tab {
            Tab::Mods => ui
                .mods
                .iter()
                .enumerate()
                .map(|(i, m)| Row {
                    i,
                    title: polish::card_title(&m.name),
                    on: m.enabled,
                    color: accent(),
                    info: if !m.badge.is_empty() {
                        m.badge.clone()
                    } else if m.keys.is_empty() {
                        if m.enabled { "On".into() } else { "Off".into() }
                    } else {
                        format!("{} shortcuts", m.keys.len())
                    },
                    image: m.cover.clone(),
                })
                .collect(),
            Tab::Choose => ui
                .agents
                .iter()
                .enumerate()
                .filter(|(_, a)| a.count > 0)
                .map(|(i, a)| Row {
                    i,
                    title: a.name.clone(),
                    info: format!("{} installed", a.count),
                    image: portrait::cached_path(a.id, false),
                    on: i == selected,
                    color: accent(),
                })
                .collect(),
            Tab::Global | Tab::Character => t
                .presets
                .iter()
                .enumerate()
                .rev()
                .filter(|(_, p)| {
                    if self.tab == Tab::Global {
                        p.agent.is_none()
                    } else {
                        p.agent.as_ref() == Some(&a.name)
                    }
                })
                .map(|(i, p)| Row {
                    i,
                    title: p.name.clone(),
                    info: format!("{} mods", p.enabled.len()),
                    image: None,
                    on: t.active_presets.uses(p),
                    color: p.accent,
                })
                .collect(),
        };
        let alert = if locked {
            Some("Finish the current dialog in Mod Station".to_string())
        } else if ui.error {
            Some(ui.status.clone())
        } else {
            None
        };
        let undo = ui.undo.is_some() && !locked;
        let mut shell = col()
            .size_full()
            .relative()
            .bg(rgb(BG))
            .text_color(rgb(WHITE))
            .text_size(px(13.))
            .font_family("Segoe UI")
            .track_focus(&self.focus)
            .child(appearance::backdrop(t, accent()))
            .on_key_down(cx.listener(
                |s, e: &KeyDownEvent, w, cx| match e.keystroke.key.as_str() {
                    "escape" if s.tab == Tab::Choose => s.tab(Tab::Mods, cx),
                    "escape" => w.remove_window(),
                    "1" => s.tab(Tab::Mods, cx),
                    "2" => s.tab(Tab::Character, cx),
                    "3" => s.tab(Tab::Global, cx),
                    _ => {}
                },
            ))
            .child(
                row()
                    .flex_none()
                    .bg(rgb(SIDE))
                    .h(px(63.))
                    .px_3()
                    .gap_2()
                    .child(
                        row()
                            .id("choose")
                            .gap_2()
                            .flex_1()
                            .min_w_0()
                            .cursor_pointer()
                            .child(avatar(&a, 35.))
                            .child(
                                col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        text(
                                            fitted_label(
                                                cx,
                                                &a.name,
                                                label_width - 6.,
                                                17.,
                                                FontWeight::BLACK,
                                                true,
                                            ),
                                            17.,
                                            WHITE,
                                        )
                                        .truncate(),
                                    )
                                    .child(
                                        text(
                                            fitted_label(
                                                cx,
                                                &active_label,
                                                label_width - 6.,
                                                12.,
                                                FontWeight::NORMAL,
                                                false,
                                            ),
                                            12.,
                                            accent(),
                                        )
                                        .truncate(),
                                    ),
                            )
                            .child(icon("\u{e70d}").text_color(rgb(DIM)))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.tab(
                                    if s.tab == Tab::Choose {
                                        Tab::Mods
                                    } else {
                                        Tab::Choose
                                    },
                                    cx,
                                )
                            })),
                    )
                    .child(
                        control(
                            "always-on-top",
                            if self.pinned {
                                Face::Accent
                            } else {
                                Face::Black
                            },
                        )
                        .size(px(32.))
                        .px_0()
                        .child(icon("\u{e718}"))
                        .tooltip(|_, cx| cx.new(|_| polish::Tip("Keep this window on top")).into())
                        .on_click(cx.listener(|s, _, w, cx| {
                            if floating(w, !s.pinned) {
                                s.pinned = !s.pinned;
                                cx.notify()
                            }
                        })),
                    ),
            );
        let mut tabs = row().flex_none().gap_1().px_3().py_2();
        for (i, (tab, label)) in [
            (Tab::Mods, "Mods"),
            (Tab::Character, "Character"),
            (Tab::Global, "Global"),
        ]
        .into_iter()
        .enumerate()
        {
            tabs = tabs.child(
                control(
                    ("quick-tab", i),
                    if self.tab == tab {
                        Face::Accent
                    } else {
                        Face::Black
                    },
                )
                .px_1()
                .h(px(31.))
                .flex_1()
                .text_size(px(13.))
                .child(label)
                .on_click(cx.listener(move |s, _, _, cx| s.tab(tab, cx))),
            );
        }
        let mut list = col()
            .id(("quick-list", selected * 4 + self.tab as usize))
            .px_3()
            .gap_2()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        if rows.is_empty() {
            list = list.child(
                text(
                    if self.tab == Tab::Mods || self.tab == Tab::Choose {
                        "No mods installed"
                    } else {
                        "No saved presets for this tab"
                    },
                    13.,
                    DIM,
                )
                .mt_3(),
            );
        }
        for r in rows {
            let i = r.i;
            let mut cover = row()
                .size(px(44.))
                .rounded(px(9.))
                .flex_none()
                .bg(rgb(DARK))
                .overflow_hidden()
                .justify_center();
            if let Some(p) = r.image {
                cover = cover
                    .relative()
                    .child(cover_art(p, 44.))
                    .child(cover_corners(9., PANEL));
            } else {
                cover = cover.child(
                    icon(if self.tab == Tab::Global {
                        "\u{e774}"
                    } else {
                        "\u{e8b9}"
                    })
                    .text_color(rgb(r.color)),
                );
            }
            let title = fitted_label(cx, &r.title, label_width, 13., FontWeight::BOLD, false);
            let info = fitted_label(cx, &r.info, label_width, 11.5, FontWeight::NORMAL, false);
            let shortened = title.as_ref() != r.title || info.as_ref() != r.info;
            list = list.child(
                row()
                    .id(("quick-item", i))
                    .when(shortened, |d| {
                        let hint = format!("{}\n{}", r.title, r.info);
                        d.tooltip(move |_, cx| cx.new(|_| polish::DetailTip(hint.clone())).into())
                    })
                    .flex_none()
                    .h(px(59.))
                    .pl_1()
                    .pr_2()
                    .gap_2()
                    .rounded(px(12.))
                    .border_2()
                    .border_color(rgb(if r.on { r.color } else { LINE }))
                    .bg(rgb(PANEL))
                    .child(cover)
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                text(title, 13., if r.on { r.color } else { WHITE })
                                    .font_weight(FontWeight::BOLD)
                                    .truncate(),
                            )
                            .child(text(info, 11.5, DIM).truncate()),
                    )
                    .child(
                        row()
                            .justify_center()
                            .size(px(24.))
                            .rounded_full()
                            .bg(rgb(if r.on { r.color } else { DARK }))
                            .text_color(rgb(if r.on { DARK } else { WHITE }))
                            .child(
                                icon(if r.on {
                                    "\u{e73e}"
                                } else if self.tab == Tab::Mods {
                                    "\u{e710}"
                                } else {
                                    "\u{e72a}"
                                })
                                .text_size(px(12.)),
                            ),
                    )
                    .when(locked, |v| v.opacity(0.54))
                    .when(!locked, |v| {
                        v.cursor_pointer()
                            .hover(|h| h.border_color(rgb(WHITE)))
                            .active(|h| h.opacity(0.76))
                            .on_click(cx.listener(move |s, _, _, cx| s.choose(i, cx)))
                    }),
            );
        }
        shell = shell.child(tabs).child(list);
        if let Some(info) = alert {
            shell = shell.child(
                div()
                    .flex_none()
                    .px_3()
                    .pt_2()
                    .text_size(px(12.))
                    .text_color(rgb(0xffad81))
                    .child(info),
            );
        }
        shell
            .child(
                row()
                    .flex_none()
                    .h(px(46.))
                    .gap_2()
                    .px_3()
                    .bg(rgb(SIDE))
                    .child(
                        row()
                            .id("quick-pending")
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(
                                text(
                                    if pending {
                                        "F10 in ZZZ · Pending"
                                    } else {
                                        "F10 in ZZZ to reload"
                                    },
                                    12.,
                                    if pending { accent() } else { DIM },
                                )
                                .truncate(),
                            )
                            .when(pending, |v| {
                                v.cursor_pointer()
                                    .child(icon("\u{e711}").text_size(px(10.)))
                                    .tooltip(|_, cx| {
                                        cx.new(|_| polish::Tip("Clear the reload reminder")).into()
                                    })
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        let _ = s.owner.update(cx, |ui, cx| ui.clear_pending(cx));
                                    }))
                            }),
                    )
                    .when(undo, |v| {
                        v.child(
                            btn("quick-undo")
                                .h(px(29.))
                                .child("Undo")
                                .on_click(cx.listener(|s, _, _, cx| {
                                    let _ = s.owner.update(cx, |ui, cx| {
                                        if !Self::blocked(ui) {
                                            ui.undo(cx)
                                        }
                                    });
                                })),
                        )
                    }),
            )
            .into_any_element()
    }
}
