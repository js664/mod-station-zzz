//! Mod and library menus. Measure the actual actions before positioning the tray.
//! The pointer starts outside the card menu, including along the bottom edge.
use super::*;

const PAD: f32 = 12.;
const GAP: f32 = 5.;
const EDGE: f32 = 8.;
const ROW: f32 = 34.;
const CARD_WIDTH: f32 = 286.;

pub(crate) fn menu_action(
    id: impl Into<ElementId>,
    glyph: &'static str,
    label: &'static str,
    tint: u32,
) -> Stateful<Div> {
    skin::command(id, glyph, tint)
        .flex_none()
        .w_full()
        .h(px(ROW))
        .pr(px(13.))
        .child(
            text(label, 14., if glyph == "trash" { 0xff9c8b } else { WHITE })
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(skin::DISPLAY)
                .font_weight(FontWeight::BLACK)
                .italic(),
        )
}

fn subtitle(hint: &'static str, color: u32) -> Div {
    text(hint, 10., color)
        .font_weight(FontWeight::BLACK)
        .font_family("Segoe UI")
        .not_italic()
        .flex_none()
}

fn axis(anchor: f32, extent: f32, viewport: f32) -> f32 {
    anchor.clamp(EDGE, (viewport - EDGE - extent).max(EDGE))
}

fn card_origin(x: f32, y: f32, height: f32, width: f32, screen_h: f32) -> (f32, f32) {
    // When the menu cannot open rightwards, flip the entire tray. Simply
    // clamping the menu would put an action under the opening mouse button.
    let x = if x + CARD_WIDTH + EDGE * 2. <= width {
        x + EDGE
    } else {
        x - CARD_WIDTH - EDGE
    };
    (axis(x, CARD_WIDTH, width), axis(y - 28., height, screen_h))
}

pub(crate) struct Menu {
    body: Div,
    height: f32,
    width: f32,
}

impl Menu {
    pub(crate) fn new(width: f32) -> Self {
        Self {
            height: 2. * PAD - GAP,
            width,
            body: col()
                .absolute()
                .occlude()
                .p(px(PAD))
                .gap(px(GAP))
                .rounded(px(24.))
                .shadow_lg()
                .w(px(width))
                .child(skin::card(24., None)),
        }
    }

    pub(crate) fn add(mut self, item: impl IntoElement, height: f32) -> Self {
        self.height += height + GAP;
        self.body = self.body.child(item);
        self
    }

    pub(crate) fn action(self, item: impl IntoElement) -> Self {
        self.add(item, ROW)
    }

    pub(crate) fn line(self) -> Self {
        self.add(
            row()
                .h(px(5.))
                .flex_none()
                .mx(px(7.))
                .rounded_full()
                .bg(rgb(0x0b0b0d))
                .child(div().size_full().rounded_full().bg(pattern_slash(
                    rgba(0xffffff29).into(),
                    2.,
                    4.,
                ))),
            5.,
        )
    }

    pub(crate) fn heading(self, title: &'static str) -> Self {
        self.add(
            row()
                .gap(px(7.))
                .h(px(23.))
                .flex_none()
                .px(px(6.))
                .child(skin::slashes(accent()))
                .child(text(title, 16., WHITE).flex_1().min_w_0().truncate()),
            23.,
        )
    }

    pub(crate) fn show(
        self,
        ui: &Ui,
        id: impl Into<ElementId>,
        x: f32,
        y: f32,
        backdrop: Stateful<Div>,
    ) -> Div {
        let left = axis(x, self.width, ui.width);
        let top = axis(y, self.height, ui.tools.height);
        let panel = self.body.left(px(left)).top(px(top));
        let menu = if ui.motion.enabled {
            let from_y = if top >= 15. { -7. } else { 7. };
            panel
                .with_animation(
                    id,
                    Animation::new(Duration::from_millis(154)),
                    move |d, t| {
                        let rest = (1. - t).powi(3);
                        d.top(px(top + rest * from_y))
                    },
                )
                .into_any_element()
        } else {
            panel.into_any_element()
        };
        div().absolute().inset_0().child(backdrop).child(menu)
    }
}

pub(crate) fn menu_backdrop(
    id: &'static str,
    dismiss: fn(&mut Ui),
    cx: &mut Context<Ui>,
) -> Stateful<Div> {
    let mut layer = div()
        .id(id)
        .absolute()
        .inset_0()
        .occlude()
        .bg(rgba(0x0000003c));
    for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
        layer = layer.on_mouse_down(
            button,
            cx.listener(move |s, _, _, cx| {
                cx.stop_propagation();
                dismiss(s);
                cx.notify();
            }),
        );
    }
    layer
}

#[derive(Clone, Copy)]
enum Action {
    Power,
    Star,
    Repair,
    Files,
    Organize,
    Cover,
    Target,
    Archive,
    Delete,
}

impl Ui {
    fn dismiss_mod_menu(&mut self) {
        self.tools.menu = None;
        self.tools.typing = false;
    }

    fn card_action(&self, i: usize, which: Action, cx: &mut Context<Self>) -> Stateful<Div> {
        use self::Action::*;
        let m = &self.mods[i];
        let favorite = self
            .tools
            .settings
            .favorites
            .contains(&collection::key(&m.path));
        let (glyph, name, tint) = match which {
            Power => (
                "power",
                if m.enabled { "Disable" } else { "Enable" },
                accent(),
            ),
            Star => (
                "favorite",
                if favorite { "Unstar" } else { "Favorite" },
                GOLD,
            ),
            Repair => ("repair", "Repair", 0xff8a30),
            Files => ("folder", "Explorer", 0x58d0ff),
            Organize => ("modules", "Organize in folders", 0xffcc40),
            Cover => ("picture", "Change cover", 0x28ccff),
            Target => ("shirt", "Change outfit", 0x74f4cd),
            Archive => ("archive", "Archive", 0xb49bff),
            Delete => (
                "trash",
                if m.enabled {
                    "Disable & review deletion"
                } else if self.tools.settings.skip_delete_confirmation {
                    "Delete"
                } else {
                    "Delete…"
                },
                0xff725d,
            ),
        };
        let original = m.path.clone();
        let mut button = menu_action(("mod-action", which as usize), glyph, name, tint);
        button = match which {
            Power | Star | Repair | Files => {
                button.w(px((CARD_WIDTH - 2. * PAD - GAP) / 2.)).pr(px(8.))
            }
            Cover | Organize | Target => button.child(skin::chevrons()),
            Archive => button.child(subtitle("KEEP FILES", 0xc3acff)),
            Delete => button.when(!m.enabled, |d| d.child(subtitle("PERMANENT", 0xff9386))),
        };
        if m.enabled && matches!(which, Archive) {
            return menu_action(("mod-action", which as usize), glyph, name, DIM)
                .child(subtitle("DISABLE FIRST", DIM)).opacity(0.65).cursor_default()
                .tooltip(|_, cx| cx.new(|_| Tip("Disable this mod in the library first")).into());
        }
        button.on_click(cx.listener(move |s, _, _, cx| {
            cx.stop_propagation();
            s.dismiss_mod_menu();
            if !s.mods.get(i).is_some_and(|item| item.path == original) {
                cx.notify();
                return;
            }
            match which {
                Power => s.switch(i, cx),
                Star => s.pin(i, cx),
                Repair => s.check_mod(i, false, cx),
                Files => {
                    let _ = Command::new("explorer.exe").arg(&original).spawn();
                }
                Organize => s.organize_mods([collection::key(&original)].into(), cx),
                Cover => s.cover(i, cx),
                Target => s.target_menu(i, cx),
                Archive => s.archive_card(i, cx),
                Delete => s.review_delete_one(i, cx),
            }
            cx.notify();
        }))
    }

    fn menu_title(&self, i: usize, cx: &mut Context<Self>) -> Div {
        let m = &self.mods[i];
        let title = card_title(&m.name);
        let short = fitted_label(cx, &title, CARD_WIDTH - 116., 16., FontWeight::BLACK, true);
        let line = row().h(px(36.)).flex_none().gap(px(5.));
        if self.tools.typing {
            let named = self
                .tools
                .settings
                .names
                .contains_key(&collection::key(&m.path));
            return line
                .child(self.draft_box("Display name").cursor_text())
                .when(named, |v| {
                    v.child(
                        skin::command("reset-name", "reset", 0xb9a1ff)
                            .size(px(34.))
                            .px_0()
                            .flex_none()
                            .tooltip(|_, cx| cx.new(|_| Tip("Restore original name")).into())
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.tools.draft.clear();
                                s.apply_name(cx);
                            })),
                    )
                })
                .child(
                    control("save-name", Face::Accent)
                        .child("Save")
                        .flex_none()
                        .on_click(cx.listener(|s, _, _, cx| s.apply_name(cx))),
                );
        }
        let status = if m.enabled { accent() } else { DIM };
        line.child(
            row()
                .id("rename-title")
                .flex_1()
                .min_w_0()
                .cursor_pointer()
                .h_full()
                .gap(px(6.))
                .pl(px(6.))
                .pr(px(3.))
                .rounded_full()
                .hover(|style| style.bg(rgb(0x363639)))
                .active(|style| style.bg(rgb(0x0a0a0a)))
                .tooltip(move |_, cx| cx.new(|_| DetailTip(format!("Rename · {title}"))).into())
                .child(skin::slashes(status))
                .child(text(short, 16., WHITE).flex_1().min_w_0().truncate())
                .child(
                    row()
                        .flex_none()
                        .gap(px(3.))
                        .px(px(6.))
                        .h(px(21.))
                        .rounded_full()
                        .border_1()
                        .border_color(rgb(LINE))
                        .bg(rgb(DARK))
                        .child(div().size(px(5.)).rounded_full().bg(rgb(status)))
                        .child(subtitle(if m.enabled { "ON" } else { "OFF" }, status)),
                )
                .child(
                    svg()
                        .path("pencil")
                        .flex_none()
                        .size(px(15.))
                        .text_color(rgb(WHITE)),
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    let Some(item) = s.mods.get(i) else {
                        return;
                    };
                    s.tools.draft = item.name.clone();
                    s.tools.typing = true;
                    cx.notify();
                })),
        )
    }

    pub fn card_menu(&self, cx: &mut Context<Self>) -> Div {
        use self::Action::*;
        let Some((i, pos)) = self.tools.menu else {
            return div();
        };
        let Some(m) = self.mods.get(i) else {
            return div();
        };
        let pair = |a, b, cx: &mut Context<Self>| {
            row()
                .flex_none()
                .gap(px(GAP))
                .child(self.card_action(i, a, cx))
                .child(self.card_action(i, b, cx))
        };
        let mut menu = Menu::new(CARD_WIDTH)
            .add(self.menu_title(i, cx), 36.)
            .action(pair(Power, Star, cx))
            .action(if self.tools.settings.repair_alpha {
                pair(Repair, Files, cx)
            } else {
                row().flex_none().child(self.card_action(i, Files, cx).w_full())
            })
            .line()
            .action(self.card_action(i, Organize, cx))
            .action(self.card_action(i, Cover, cx));
        if m.target.is_some() && m.walk_proxy.is_none() {
            menu = menu.action(self.card_action(i, Target, cx));
        }
        let menu = menu
            .line()
            .action(self.card_action(i, Archive, cx))
            .action(self.card_action(i, Delete, cx));
        let (x, y) = card_origin(
            pos.x.into(),
            pos.y.into(),
            menu.height,
            self.width,
            self.tools.height,
        );
        menu.show(
            self,
            ("mod-actions", i),
            x,
            y,
            menu_backdrop("close-mod-actions", Self::dismiss_mod_menu, cx),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{CARD_WIDTH, EDGE, card_origin};

    #[test]
    fn context_menus_stay_inside_compact_windows_and_off_the_click() {
        for (width, height) in [(710., 478.), (860., 625.), (1920., 1080.)] {
            for x in [0., 122., width / 2., width - 190., width] {
                for y in [0., 48., height / 2., height - 90., height] {
                    let (left, top) = card_origin(x, y, 360., width, height);
                    assert!(left >= EDGE && left + CARD_WIDTH <= width - EDGE);
                    assert!(top >= EDGE && top + 360. <= height - EDGE);
                    assert!(left > x || left + CARD_WIDTH < x);
                }
            }
        }
    }
}
