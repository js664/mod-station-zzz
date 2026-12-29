//! The persistent preset bar is shared by the library, store and utility pages.
use super::*;
use std::time::Instant;

pub(super) const HEIGHT: f32 = 52.;
const POPUP: f32 = 366.;
const RIGHT: f32 = 16.;

struct PresetTip(String);
impl Render for PresetTip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .p_3()
            .relative()
            .child(skin::surface(skin::Surface::Speech, 15.))
            .font_weight(FontWeight::BOLD)
            .max_w(px(360.))
            .text_color(rgb(WHITE))
            .rounded(px(9.))
            .text_size(px(13.))
            .child(self.0.clone())
    }
}

#[derive(Default)]
pub(super) struct Bar {
    menu: Option<Menu>,
    palette: Option<usize>,
    pub error: Option<String>,
    notice: Option<(String, bool)>,
    serial: usize,
    tint: Option<Tint>,
}

struct Tint {
    start: Instant,
    from: u32,
    to: u32,
}

struct Menu {
    draft: Option<String>,
    scope: Option<String>,
    choices: Vec<usize>,
    covers: std::collections::BTreeMap<usize, std::path::PathBuf>,
    preview: anyhow::Result<presets::Preview>,
    cursor: Option<usize>,
    scroll: ScrollHandle,
}

impl Menu {
    fn new(settings: &collection::Settings, scope: Option<String>) -> Self {
        let mut choices: Vec<_> = (0..settings.presets.len())
            .rev()
            .filter(|&i| settings.presets[i].agent == scope)
            .collect();
        choices.sort_by_key(|&i| !settings.active_presets.uses(&settings.presets[i]));
        let mut covers = std::collections::BTreeMap::new();
        let preview = presets::Inventory::read().and_then(|inventory| {
            let paths = inventory
                .scope(scope.as_deref())
                .into_iter()
                .map(|p| (collection::key(&p), p))
                .collect::<std::collections::BTreeMap<_, _>>();
            for &i in &choices {
                let cover = settings.presets[i].enabled.iter().find_map(|k| {
                    if let Some(custom) =
                        settings.covers.get(k).filter(|s| queue::safe_component(s))
                    {
                        let image = home().join("Covers").join(custom);
                        if image.is_file() {
                            return Some(image);
                        }
                    }
                    let dir = paths.get(k)?;
                    let id = updates::metadata(dir)["source"]["modId"]
                        .as_u64()
                        .unwrap_or(0);
                    mod_cover(dir, &collection::clean(dir), id)
                });
                if let Some(path) = cover {
                    covers.insert(i, path);
                }
            }
            inventory.preview(scope.as_deref())
        });
        Self {
            draft: None,
            scope,
            choices,
            covers,
            preview,
            cursor: None,
            scroll: ScrollHandle::new(),
        }
    }

    fn step(&mut self, down: bool) {
        let n = self.choices.len();
        if n == 0 {
            return;
        }
        let pos = match (self.cursor, down) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(p), true) => (p + 1) % n,
            (Some(p), false) => (p + n - 1) % n,
        };
        self.cursor = Some(pos);
        self.scroll.scroll_to_item(pos);
    }
}

impl Bar {
    pub fn close(&mut self) {
        self.menu = None;
        self.palette = None;
        self.error = None;
    }
    pub fn is_open(&self) -> bool {
        self.menu.is_some() || self.palette.is_some()
    }
    pub fn clear_notice(&mut self) {
        self.notice = None;
    }
    pub fn has_notice(&self) -> bool {
        self.notice.is_some()
    }
    pub fn refresh_menu(&mut self) {
        if let Some(menu) = &mut self.menu {
            menu.preview =
                presets::Inventory::read().and_then(|v| v.preview(menu.scope.as_deref()));
        }
    }
}

fn caption(label: impl Into<SharedString>, color: u32) -> Div {
    text(label, 10., color)
        .font_weight(FontWeight::BLACK)
        .line_height(px(12.))
        .truncate()
}

fn preset_width(workspace: f32) -> f32 {
    (workspace - 2. * RIGHT).clamp(240., 560.)
}

impl Ui {
    pub(super) fn preset_locked(&self) -> bool {
        self.outfit.busy
            || self.tools.bulk.stop.is_some()
            || self.check.busy
            || self.storage.deleting
            || self.imports.busy()
    }

    pub(super) fn tick_accent(&mut self, window: &Window) {
        let settings = &self.tools.settings;
        let target = settings
            .current_preset(&self.agent().name)
            .map(|i| settings.presets[i].accent)
            .unwrap_or_else(|| self.standard_accent());
        let now = Instant::now();
        let tint = self.preset_bar.tint.get_or_insert(Tint {
            start: now,
            from: target,
            to: target,
        });
        if tint.to != target {
            *tint = Tint {
                start: now,
                from: accent(),
                to: target,
            };
        }
        let t = (now.duration_since(tint.start).as_secs_f32() / 0.29).min(1.);
        if self.motion.enabled && t < 1. && tint.from != tint.to {
            FRAME_ACCENT.set(motion::mix(tint.from, tint.to, t * t * (3. - 2. * t)));
            window.request_animation_frame();
        } else {
            FRAME_ACCENT.set(target);
        }
    }

    pub(super) fn toggle_preset_menu(&mut self, global: bool, cx: &mut Context<Self>) {
        if self.preset_locked() {
            return;
        }
        let scope = (!global).then(|| self.agent().name.clone());
        let closing = self
            .preset_bar
            .menu
            .as_ref()
            .is_some_and(|m| m.scope == scope);
        self.preset_bar.close();
        self.preset_bar.notice = None;
        if !closing {
            self.portrait.hide();
            self.tools.menu = None;
            self.tools.typing = false;
            self.capture = None;
            self.field = Field::None;
            self.types.open = false;
            self.sort_menu = false;
            if self.reconcile_presets() {
                self.refresh();
            }
            let scope = (!global).then(|| self.agent().name.clone());
            self.preset_bar.menu = Some(Menu::new(&self.tools.settings, scope));
        }
        self.chime(false);
        cx.notify();
    }

    pub(super) fn preset_bar_key(&mut self, key: &Keystroke, cx: &mut Context<Self>) {
        let bar = &mut self.preset_bar;
        if let Some(menu) = &mut bar.menu
            && let Some(draft) = &mut menu.draft
        {
            bar.error = None;
            match key.key.as_str() {
                "escape" => menu.draft = None,
                "enter" => self.save_current_look(cx),
                _ => Self::type_preset_name(draft, key, cx),
            }
            cx.notify();
            return;
        }
        if key.key == "escape" {
            if bar.palette.take().is_none() {
                bar.close();
            }
            bar.error = None;
        } else if bar.palette.is_none()
            && let Some(menu) = &mut bar.menu
        {
            match key.key.as_str() {
                "up" | "down" => menu.step(key.key == "down"),
                "left" | "right" | "tab" => {
                    let global = menu.scope.is_some();
                    self.toggle_preset_menu(global, cx);
                }
                "enter" => {
                    if let Some(pos) = menu.cursor {
                        let i = menu.choices[pos];
                        if menu
                            .preview
                            .as_ref()
                            .is_ok_and(|preview| preview.summary(&self.tools.settings.presets[i]).1)
                        {
                            self.apply_preset(i, cx)
                        } else {
                            self.edit_preset(i, cx)
                        }
                    }
                }
                _ => {}
            }
        }
        cx.notify();
    }

    fn leave_preset(&mut self, i: usize, cx: &mut Context<Self>) {
        let settings = &mut self.tools.settings;
        let Some(p) = settings.presets.get(i) else {
            return;
        };
        if !settings.active_presets.uses(p) {
            return;
        }
        let scope = p.agent.clone();
        let result = settings.try_edit(|next| {
            next.active_presets.clear_scope(scope.as_deref());
        });
        if let Err(e) = result {
            self.preset_bar.error = Some(format!("Could not save · {e}"));
        } else {
            self.preset_bar.close();
            if matches!(self.undo, Some(Undo::Preset(..))) {
                self.undo = None;
            }
            if self.tools.page == Some(manager::Page::Presets) {
                self.tools.note.clear();
            }
            self.say("Preset off · Mods unchanged", false);
            if self.clean_library()
                || self.tools.page.is_some()
                || self.show_queue
                || self.storage.open
                || self.detail.is_some()
            {
                self.preset_notice(self.status.clone(), false, cx);
            }
            self.chime(false);
        }
        cx.notify();
    }

    pub(super) fn preset_notice(&mut self, message: String, error: bool, cx: &mut Context<Self>) {
        self.preset_bar.notice = Some((message, error));
        self.preset_bar.serial = self.preset_bar.serial.wrapping_add(1);
        let id = self.preset_bar.serial;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |s, cx| {
                if s.preset_bar.serial == id {
                    s.preset_bar.notice = None;
                    cx.notify()
                }
            });
        })
        .detach()
    }

    pub(super) fn preset_feedback(&self, cx: &mut Context<Self>) -> AnyElement {
        let (message, error) = self.preset_bar.notice.as_ref().unwrap();
        let can_undo = (matches!(self.undo, Some(Undo::Preset(..)))
            || (self.clean_library() && matches!(self.undo, Some(Undo::Batch(_)))))
            && self.tools.page != Some(manager::Page::Presets)
            && !self.preset_locked()
            && !matches!(&self.undo,Some(Undo::Preset(moves,_,_)) if crate::queue::overlaps(moves,self.active.as_ref()))
            && !*error;
        let note = row()
            .absolute()
            .bottom(px(49.))
            .right(px(29.))
            .gap_2()
            .max_w(px((self.width - self.rail() - 52.).min(565.)))
            .rounded(px(18.))
            .pl_4()
            .pr(px(29.))
            .py_3()
            .child(skin::surface(skin::Surface::Speech, 18.))
            .child(
                row()
                    .absolute()
                    .top(px(-7.))
                    .right(px(-12.))
                    .size(px(38.))
                    .rounded_full()
                    .bg(rgb(DARK))
                    .border_2()
                    .border_color(rgb(0x393939))
                    .justify_center()
                    .child(avatar(self.agent(), 32.)),
            )
            .shadow_lg()
            .occlude()
            .child(
                icon(if *error { "\u{e7ba}" } else { "\u{e73e}" }).text_color(rgb(if *error {
                    0xff9078
                } else {
                    accent()
                })),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_shrink()
                    .text_size(px(13.))
                    .line_height(px(17.))
                    .text_color(rgb(WHITE))
                    .font_family(skin::DISPLAY)
                    .italic()
                    .font_weight(FontWeight::BLACK)
                    .child(message.clone()),
            )
            .when(can_undo, |d| {
                d.child(
                    btn("bar-undo")
                        .h(px(27.))
                        .text_size(px(12.))
                        .child("Undo")
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.preset_bar.notice = None;
                            s.undo(cx);
                            if s.tools.page == Some(manager::Page::Presets) {
                                s.tools.note = s.status.clone();
                                s.reload_preset_preview(cx);
                            }
                            s.preset_notice(s.status.clone(), s.error, cx);
                        })),
                )
            })
            .child(
                row()
                    .id("notice-close")
                    .size(px(24.))
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(LINE)))
                    .child(icon("\u{e711}").text_size(px(11.)))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.preset_bar.notice = None;
                        cx.notify()
                    })),
            );
        if !self.motion.enabled {
            return note.into_any_element();
        }
        note.with_animation(
            ("preset-feedback", self.preset_bar.serial),
            Animation::new(Duration::from_millis(150)),
            |d, t| d.bottom(px(49. - 10. * (1. - t).powi(3))),
        )
        .into_any_element()
    }

    pub(super) fn brand(&self, cx: &mut Context<Self>) -> Div {
        row()
            .w(px(self.rail()))
            .h_full()
            .flex_none()
            .relative()
            .overflow_hidden()
            .border_r_1()
            .border_color(rgb(LINE))
            .children((0..((self.rail()-216.).max(0.)/8.) as usize).map(|i| {
                div()
                    .absolute()
                    .right(px(50. + i as f32 * 8.))
                    .top(px(13.))
                    .w(px(4.))
                    .h(px(26.))
                    .rounded_full()
                    .bg(rgb(motion::mix(0x404044, SIDE, i as f32 / 7.)))
            }))
            .px(px(12.))
            .gap(px(8.))
            .child(
                svg()
                    .path("logo")
                    .text_color(rgb(accent()))
                    .size(px(if self.rail() < 215. {30.} else {34.}))
                    .flex_none(),
            )
            .child(
                col().flex_1().min_w_0()
                    .child(text("Mod Station", if self.rail()<215. {15.} else {16.}, WHITE).font_family(skin::DISPLAY).font_weight(FontWeight::BLACK).italic().line_height(px(19.)))
                    .map(|v| if self.pending_reload {
                        v.child(row().gap_1().cursor_pointer().id("ack-reload")
                             .tooltip(|_,cx|cx.new(|_|polish::Tip("Press F10 in ZZZ, then click to clear this reminder")).into())
                             .child(caption("F10   PENDING",accent()))
                             .child(icon("\u{e711}").text_size(px(9.)).text_color(rgb(DIM)))
                             .on_click(cx.listener(|s,_,_,cx|s.clear_pending(cx))))
                    }else{v.child(caption("FOR ZZZ",accent()))}),
            )
            .child(btn("quick-switcher").size(px(31.)).px_0().flex_none().child(icon("\u{e8a7}"))
                .tooltip(|_,cx|cx.new(|_|polish::Tip("Floating quick switcher · Ctrl + Shift + Q")).into())
                .on_click(cx.listener(|s,_,_,cx|s.open_quick(cx))))
    }
    pub(super) fn preset_header(&self, cx: &mut Context<Self>) -> Div {
        let settings = &self.tools.settings;
        let global = settings.active_index(None);
        let agent = &self.agent().name;
        let current = settings.active_index(Some(agent));
        let active = global.is_some() || current.is_some();
        let width = preset_width(self.width - self.rail());
        let left = global
            .map(|i| format!("Global · {}", settings.presets[i].name))
            .unwrap_or_else(|| "No global preset".into());
        let right = if global.is_some() {
            format!("{agent} · Using global")
        } else if let Some(i) = current {
            format!("{agent} · {}", settings.presets[i].name)
        } else {
            format!("{agent} · Default")
        };
        let tip = format!("Switch presets · {left}  /  {right}");
        let limit = (width - 116.) * 0.43;
        let left = fitted_label(cx, &left, limit, 13., FontWeight::BOLD, false);
        let right = fitted_label(
            cx,
            &right,
            width - 116. - limit,
            14.,
            FontWeight::BLACK,
            true,
        );
        let open = self.preset_bar.menu.is_some();
        let locked = self.preset_locked();
        let trigger = row()
            .id("preset-switcher")
            .min_w_0()
            .max_w(px(width))
            .h(px(40.))
            .px_4()
            .gap_2()
            .relative()
            .rounded_full()
            .border_2()
            .border_color(rgb(if open { accent() } else { 0x000000 }))
            .child(skin::surface(skin::Surface::Choice, 20.))
            .when(!locked, |d| {
                d.cursor_pointer()
                    .hover(|v| v.border_color(rgb(accent())).bg(rgb(PANEL)))
                    .active(|v| v.opacity(0.75))
            })
            .when(locked, |d| d.opacity(0.6))
            .child(icon("\u{e774}").text_color(rgb(if global.is_some() { accent() } else { DIM })))
            .child(
                text(left, 13., if global.is_some() { accent() } else { DIM })
                    .font_weight(FontWeight::BOLD),
            )
            .child(icon("\u{e76c}").text_size(px(11.)).text_color(rgb(DIM)))
            .child(
                text(right, 14., if current.is_some() { accent() } else { WHITE })
                    .font_family(skin::DISPLAY)
                    .font_weight(FontWeight::BLACK)
                    .italic()
                    .truncate(),
            )
            .when(active, |d| {
                d.child(
                    div()
                        .size(px(6.))
                        .flex_none()
                        .rounded_full()
                        .bg(rgb(accent())),
                )
            })
            .child(
                icon(if open { "\u{e70e}" } else { "\u{e70d}" })
                    .text_size(px(11.))
                    .text_color(rgb(DIM)),
            )
            .when(!open, |d| {
                d.tooltip(move |_, cx| cx.new(|_| PresetTip(tip.clone())).into())
            })
            .on_click(cx.listener(move |s, _, _, cx| {
                if s.preset_bar.is_open() {
                    s.preset_bar.close();
                    cx.notify()
                } else {
                    s.toggle_preset_menu(global.is_some(), cx)
                }
            }));
        row()
            .h(px(HEIGHT))
            .px(px(RIGHT))
            .flex_none()
            .bg(rgb(SIDE))
            .border_b_1()
            .border_color(rgb(0x363639))
            .child(trigger)
    }
    pub(super) fn preset_swatch(&self, i: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let color = self.tools.settings.presets[i].accent;
        row()
            .id(("preset-color", i))
            .size(px(31.))
            .flex_none()
            .justify_center()
            .rounded_full()
            .bg(rgb(DARK))
            .border_1()
            .border_color(rgb(LINE))
            .cursor_pointer()
            .hover(|d| d.border_color(rgb(WHITE)))
            .child(
                row()
                    .size(px(21.))
                    .justify_center()
                    .rounded_full()
                    .bg(rgb(color))
                    .text_color(rgb(DARK))
                    .child(icon("\u{e790}").text_size(px(13.))),
            )
            .tooltip(|_, cx| cx.new(|_| polish::Tip("Change preset color")).into())
            .on_click(cx.listener(move |s, _, _, cx| {
                s.tools.typing = false;
                s.preset_bar.palette = Some(i);
                s.preset_bar.error = None;
                cx.notify()
            }))
    }

    fn set_preset_color(&mut self, i: usize, color: u32, cx: &mut Context<Self>) {
        if i >= self.tools.settings.presets.len() {
            return;
        }
        match self
            .tools
            .settings
            .try_edit(|next| next.presets[i].accent = color)
        {
            Ok(()) => {
                self.preset_bar.palette = None;
                self.preset_bar.error = None;
                self.chime(false);
            }
            Err(e) => self.preset_bar.error = Some(format!("Could not save · {e}")),
        }
        cx.notify();
    }

    fn color_dialog(&self, index: usize, cx: &mut Context<Self>) -> Div {
        let preset = &self.tools.settings.presets[index];
        let mut choices = col().gap_2();
        for group in presets::COLORS.chunks(4) {
            let mut line = row().gap_2();
            for &(label, color) in group {
                let on = color == preset.accent;
                line = line.child(
                    col()
                        .id(label)
                        .w(px(90.))
                        .items_center()
                        .gap_1()
                        .py_2()
                        .rounded(px(11.))
                        .bg(rgb(if on { 0x343436 } else { 0x111113 }))
                        .border_1()
                        .border_color(rgb(if on { color } else { PANEL }))
                        .cursor_pointer()
                        .hover(move |d| d.bg(rgb(0x343436)).border_color(rgb(color)))
                        .child(
                            row()
                                .w(px(60.))
                                .h(px(25.))
                                .rounded_full()
                                .bg(rgb(color))
                                .justify_center()
                                .when(on, |d| d.child(icon("\u{e73e}").text_color(rgb(DARK)))),
                        )
                        .child(text(label, 12., WHITE).font_weight(FontWeight::BOLD))
                        .on_click(
                            cx.listener(move |s, _, _, cx| s.set_preset_color(index, color, cx)),
                        ),
                );
            }
            choices = choices.child(line);
        }
        preferences::modal()
            .child(
                div()
                    .id("color-outside")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.preset_bar.palette = None;
                        s.preset_bar.error = None;
                        cx.notify()
                    })),
            )
            .child(
                preferences::panel(422.)
                    .occlude()
                    .child(
                        row()
                            .gap_3()
                            .child(
                                col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(caption("PRESET COLOR", preset.accent))
                                    .child(
                                        text(
                                            fitted_label(
                                                cx,
                                                &preset.name,
                                                331.,
                                                20.,
                                                FontWeight::BLACK,
                                                true,
                                            ),
                                            20.,
                                            WHITE,
                                        )
                                        .truncate(),
                                    ),
                            )
                            .child(
                                btn("color-close")
                                    .size(px(32.))
                                    .px_0()
                                    .child(icon("\u{e711}"))
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        s.preset_bar.palette = None;
                                        s.preset_bar.error = None;
                                        cx.notify()
                                    })),
                            ),
                    )
                    .child(choices)
                    .child(
                        text(
                            self.preset_bar.error.clone().unwrap_or_else(|| {
                                "This color follows the preset throughout Mod Station.".into()
                            }),
                            13.,
                            if self.preset_bar.error.is_some() {
                                0xff9078
                            } else {
                                DIM
                            },
                        )
                        .truncate(),
                    ),
            )
    }

    fn save_current_look(&mut self, cx: &mut Context<Self>) {
        let Some(m) = self.preset_bar.menu.as_ref() else {
            return;
        };
        let Some(name) = m.draft.as_ref() else { return };
        let scope = m.scope.clone();
        let global = scope.is_none();
        let name = name.trim().to_owned();
        if self.preset_locked() {
            return;
        }
        match self.save_snapshot(name.clone(), scope) {
            Ok(_) => {
                self.preset_bar.close();
                self.preset_notice(format!("Saved and using {name}"), false, cx);
                if self.tools.page == Some(manager::Page::Presets) {
                    self.manage_presets(global, false, cx)
                }
                self.chime(true)
            }
            Err(e) => self.preset_bar.error = Some(e.to_string()),
        }
        cx.notify();
    }

    fn preset_popup(&self, menu: &Menu, cx: &mut Context<Self>) -> Div {
        let settings = &self.tools.settings;
        let global = menu.scope.is_none();
        let using = settings.active_index(menu.scope.as_deref());
        let error = self
            .preset_bar
            .error
            .clone()
            .or_else(|| menu.preview.as_ref().err().map(|e| e.to_string()));
        let left = self.rail() + RIGHT;
        let agent = fitted_label(cx, &self.agent().name, 124., 14., FontWeight::BLACK, true);
        let mut panel = col()
            .absolute()
            .top(px(HEIGHT + 4.))
            .left(px(left))
            .w(px(POPUP))
            .gap_2()
            .p_3()
            .rounded(px(20.))
            .child(skin::surface(skin::Surface::Tray, 20.))
            .occlude()
            .shadow_lg()
            .child(
                row()
                    .gap_2()
                    .child(skin::slashes(accent()))
                    .child(
                        text(
                            if menu.draft.is_some() {
                                "Save current setup"
                            } else {
                                "Switch preset"
                            },
                            19.,
                            WHITE,
                        )
                        .flex_1(),
                    )
                    .child(
                        btn("quick-preset-close")
                            .size(px(28.))
                            .px_0()
                            .child(icon("\u{e711}").text_size(px(11.)))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.preset_bar.close();
                                cx.notify()
                            })),
                    ),
            );
        if let Some(name) = &menu.draft {
            let count = menu.preview.as_ref().ok().map_or(0, |p| p.enabled_count());
            let scope = menu.scope.as_deref().unwrap_or("All characters");
            let label = match count {
                0 => "All mods off".to_owned(),
                1 => "1 mod enabled".into(),
                n => format!("{n} mods enabled"),
            };
            panel = panel
                .child(
                    text(format!("{scope}   ·   {label}"), 13., accent())
                        .font_weight(FontWeight::BOLD)
                        .truncate(),
                )
                .child(text(
                    "Press F10 in ZZZ first to include skin menu changes.",
                    12.,
                    DIM,
                ))
                .child(
                    row()
                        .id("new-setup-name")
                        .h(px(38.))
                        .rounded_full()
                        .px_3()
                        .border_2()
                        .border_color(rgb(accent()))
                        .bg(rgb(DARK))
                        .cursor_text()
                        .child(self.motion.field(name, "Preset name", true)),
                )
                .child(text(
                    "Saves mod switches, skin settings and shortcuts.",
                    12.,
                    DIM,
                ))
                .child(
                    row()
                        .gap_2()
                        .child(btn("cancel-new-setup").child("Back").on_click(cx.listener(
                            |s, _, _, cx| {
                                if let Some(m) = &mut s.preset_bar.menu {
                                    m.draft = None;
                                }
                                s.preset_bar.error = None;
                                cx.notify()
                            },
                        )))
                        .child(div().flex_1())
                        .child(
                            primary("confirm-new-setup")
                                .child("Save & use")
                                .on_click(cx.listener(|s, _, _, cx| s.save_current_look(cx))),
                        ),
                );
        } else {
            let desc = if global {
                "Changes all characters and Other."
            } else if settings.active_index(None).is_some() {
                "A character preset ends your global preset."
            } else {
                "Changes only this character."
            };
            panel = panel
                .child(
                    row()
                        .gap_1()
                        .child(
                            control(
                                "quick-agent",
                                if !global { Face::Accent } else { Face::Black },
                            )
                            .flex_1()
                            .px_1()
                            .child(avatar(self.agent(), 20.))
                            .child(agent)
                            .on_click(cx.listener(
                                move |s, _, _, cx| {
                                    if global {
                                        s.toggle_preset_menu(false, cx)
                                    }
                                },
                            )),
                        )
                        .child(
                            control(
                                "quick-global",
                                if global { Face::Accent } else { Face::Black },
                            )
                            .flex_1()
                            .px_1()
                            .child(icon("\u{e774}"))
                            .child("Global")
                            .on_click(cx.listener(
                                move |s, _, _, cx| {
                                    if !global {
                                        s.toggle_preset_menu(true, cx)
                                    }
                                },
                            )),
                        ),
                )
                .child(text(desc, 13., DIM));
            let count = menu.preview.as_ref().map_or(0, |p| p.enabled_count());
            let status = using
                .map(|i| format!("In use · {}", settings.presets[i].name))
                .or_else(|| {
                    settings
                        .active_presets
                        .name(None)
                        .map(|name| format!("Global · {name}"))
                })
                .unwrap_or_else(|| "Custom setup".into());
            panel = panel.child(
                row()
                    .gap_2()
                    .child(
                        div()
                            .size(px(7.))
                            .flex_none()
                            .rounded_full()
                            .bg(rgb(accent())),
                    )
                    .child(
                        text(status, 13., WHITE)
                            .font_weight(FontWeight::BOLD)
                            .min_w_0()
                            .flex_1()
                            .truncate(),
                    )
                    .child(text(format!("{count} enabled"), 12., DIM)),
            );
            let chrome = 306.
                + if error.is_some() { 42. } else { 0. }
                + if using.is_some() { 36. } else { 0. };
            let mut list = col()
                .id("preset-switch-list")
                .track_scroll(&menu.scroll)
                .overflow_y_scroll()
                .min_h_0()
                .max_h(px((self.tools.height - chrome).clamp(72., 360.)))
                .gap_1();
            if menu.choices.is_empty() {
                list = list.child(
                    col()
                        .bg(rgb(BG))
                        .rounded(px(12.))
                        .p_3()
                        .gap_1()
                        .child(text(
                            if global {
                                "No global presets yet"
                            } else {
                                "No saved looks yet"
                            },
                            16.,
                            WHITE,
                        ))
                        .child(text(
                            "Save your current setup to switch back to it later.",
                            12.,
                            DIM,
                        )),
                );
            }
            for (pos, &i) in menu.choices.iter().enumerate() {
                let p = &settings.presets[i];
                let active = using == Some(i);
                let focused = menu.cursor == Some(pos);
                let (summary, can) = menu
                    .preview
                    .as_ref()
                    .map(|pr| pr.summary(p))
                    .unwrap_or_else(|_| ("Library unavailable".into(), false));
                let same = summary.starts_with("Same mods");
                let count = match p.enabled.len() {
                    0 => "All mods off".to_string(),
                    1 => "1 mod".into(),
                    n => format!("{n} mods"),
                };
                let detail = if !can {
                    summary
                } else if active {
                    format!("Active  ·  {count}")
                } else if same && !p.looks.is_empty() {
                    format!("{count}  ·  Saved settings")
                } else if same {
                    count
                } else {
                    summary
                };
                let label = if !can {
                    "Fix links"
                } else if active {
                    "Reapply"
                } else {
                    "Apply"
                };
                let cover = self
                    .mods
                    .iter()
                    .find(|m| p.enabled.contains(&collection::key(&m.path)) && m.cover.is_some())
                    .and_then(|m| m.cover.clone())
                    .or_else(|| menu.covers.get(&i).cloned());
                let mut thumb = row()
                    .size(px(40.))
                    .flex_none()
                    .rounded(px(9.))
                    .overflow_hidden()
                    .justify_center()
                    .bg(rgb(PANEL));
                thumb = if let Some(path) = cover {
                    thumb.child(cover_art(path, 40.))
                } else {
                    thumb.child(
                        icon(if global { "\u{e774}" } else { "\u{e8b9}" })
                            .text_color(rgb(p.accent)),
                    )
                };
                let title = p.name.clone();
                list = list.child(
                    row()
                        .id(("quick-preset", i))
                        .flex_none()
                        .h(px(62.))
                        .px_2()
                        .gap_2()
                        .rounded(px(12.))
                        .bg(rgb(if active { 0x2d2e31 } else { 0x101012 }))
                        .border_1()
                        .border_color(rgb(if focused {
                            WHITE
                        } else if active {
                            p.accent
                        } else {
                            0x37373b
                        }))
                        .child(thumb)
                        .child(
                            col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.))
                                .child(
                                    row()
                                        .gap_1()
                                        .child(
                                            div()
                                                .size(px(7.))
                                                .flex_none()
                                                .rounded_full()
                                                .bg(rgb(p.accent)),
                                        )
                                        .child(
                                            text(
                                                fitted_label(
                                                    cx,
                                                    &title,
                                                    139.,
                                                    14.,
                                                    FontWeight::BOLD,
                                                    false,
                                                ),
                                                14.,
                                                WHITE,
                                            )
                                            .font_weight(FontWeight::BOLD)
                                            .truncate(),
                                        ),
                                )
                                .child(
                                    text(
                                        detail,
                                        12.,
                                        if !can {
                                            0xffae81
                                        } else if active {
                                            p.accent
                                        } else {
                                            DIM
                                        },
                                    )
                                    .truncate(),
                                ),
                        )
                        .child(
                            btn(("edit-quick", i))
                                .size(px(28.))
                                .px_0()
                                .child(icon("\u{e70f}").text_size(px(12.)))
                                .tooltip(|_, cx| {
                                    cx.new(|_| polish::Tip("Rename, edit or duplicate")).into()
                                })
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    cx.stop_propagation();
                                    s.edit_preset(i, cx)
                                })),
                        )
                        .child(
                            control(
                                ("quick-use", i),
                                if active { Face::Accent } else { Face::Black },
                            )
                            .w(px(70.))
                            .h(px(30.))
                            .px_0()
                            .text_size(px(13.))
                            .child(label),
                        )
                        .cursor_pointer()
                        .hover(|v| v.bg(rgb(0x39393e)))
                        .tooltip(move |_, cx| cx.new(|_| PresetTip(title.clone())).into())
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if can {
                                s.apply_preset(i, cx)
                            } else {
                                s.edit_preset(i, cx)
                            }
                        })),
                );
            }
            panel = panel
                .child(list)
                .when_some(using, |d, i| {
                    d.child(
                        row()
                            .gap_1()
                            .child(text("Keep current switches", 12., DIM).flex_1())
                            .child(
                                btn("leave-preset")
                                    .h(px(27.))
                                    .text_size(px(12.))
                                    .child("Unlink preset")
                                    .on_click(
                                        cx.listener(move |s, _, _, cx| s.leave_preset(i, cx)),
                                    ),
                            ),
                    )
                })
                .child(
                    row()
                        .gap_2()
                        .child(btn("quick-manage").child("Manage").on_click(
                            cx.listener(move |s, _, _, cx| s.manage_presets(global, false, cx)),
                        ))
                        .child(div().flex_1())
                        .child(
                            primary("new-quick")
                                .child(icon("\u{e710}").text_size(px(12.)))
                                .child("Save current setup")
                                .on_click(cx.listener(|s, _, _, cx| {
                                    if let Some(m) = &mut s.preset_bar.menu {
                                        m.draft = Some(String::new());
                                    }
                                    s.preset_bar.error = None;
                                    cx.notify()
                                })),
                        ),
                );
        }
        panel.when_some(error, |d, e| d.child(text(e, 12., 0xffa881).truncate()))
    }

    pub(super) fn preset_overlay(&self, cx: &mut Context<Self>) -> Div {
        if let Some(i) = self.preset_bar.palette {
            return self.color_dialog(i, cx);
        }
        let Some(menu) = &self.preset_bar.menu else {
            return div();
        };
        let popup = self.preset_popup(menu, cx);
        let origin = HEIGHT + 4.;
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("close-preset-menu")
                    .absolute()
                    .top(px(HEIGHT))
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .bg(rgba(0x05050660))
                    .occlude()
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.preset_bar.close();
                        cx.notify()
                    })),
            )
            .map(|d| {
                if self.motion.enabled {
                    d.child(popup.with_animation(
                        if menu.scope.is_none() {
                            "global-in"
                        } else {
                            "local-in"
                        },
                        Animation::new(Duration::from_millis(155)),
                        move |d, t| d.top(px(origin - 8. * (1. - t).powi(3))),
                    ))
                } else {
                    d.child(popup)
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{PANEL, POPUP, RIGHT, preset_width, presets};
    #[test]
    fn header_and_menu_fit_compact_and_wide_windows() {
        for width in [
            710., 760., 799., 800., 860., 968., 1040., 1280., 1920., 3840.,
        ] {
            for request in [0, 204, 256, 308] {
                let room = width - crate::preferences::rail(request, width);
                assert!(preset_width(room) + 2. * RIGHT <= room && POPUP + 2. * RIGHT <= room);
            }
        }
    }
    #[test]
    fn palette_text_contrast_stays_readable() {
        fn luminance(c: u32) -> f64 {
            let f = |shift: u32| {
                let component = f64::from((c >> shift) & 255) / 255.;
                if component <= 0.04045 {
                    component / 12.92
                } else {
                    ((component + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * f(16) + 0.7152 * f(8) + 0.0722 * f(0)
        }
        for (name, color) in presets::COLORS {
            assert!(
                (luminance(color) + 0.05) / (luminance(PANEL) + 0.05) >= 4.5,
                "{name}"
            );
        }
    }
}
