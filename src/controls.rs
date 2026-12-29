//! App shortcuts run only outside text fields, mod shortcut capture and modal workflows.
use super::*;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
const KEYS: [(&str, &str); 7] = [
    ("Undo last change", "Ctrl + Z"),
    ("Search", "Ctrl + F"),
    ("Refresh", "F5"),
    ("Toggle open mod", "Space"),
    ("Quick switcher", "Ctrl + Shift + Q"),
    ("Random outfit", "Ctrl + Shift + R"),
    ("NSFW outfits", "Ctrl + Shift + N"),
];
const MOUSE: [(&str, &[&str]); 5] = [
    (
        "Middle-click a mod",
        &["Toggle", "Favorite", "Open folder", "Off"],
    ),
    ("Double-click portrait", &["Randomize", "GameBanana", "Off"]),
    ("Hold right-click", &["Action wheel", "Menu"]),
    (
        "Mouse thumb buttons",
        &["Back / Forward", "Reversed", "Off"],
    ),
    ("Ctrl + scroll", &["Resize covers", "Off"]),
];
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Bindings {
    keys: Vec<String>,
    mouse: Vec<usize>,
}
impl Bindings {
    pub(crate) fn mouse(&self, i: usize) -> usize {
        self.mouse
            .get(i)
            .copied()
            .filter(|v| *v < MOUSE[i].1.len())
            .unwrap_or_default()
    }
    fn key(&self, i: usize) -> &str {
        self.keys
            .get(i)
            .filter(|s| !s.is_empty())
            .map(String::as_str)
            .unwrap_or(KEYS[i].1)
    }
    pub(crate) fn matches(&self, i: usize, k: &Keystroke) -> bool {
        chord(k).as_deref() == Some(self.key(i))
    }
}
fn chord(k: &Keystroke) -> Option<String> {
    let m = k.modifiers;
    if m.platform
        || m.function
        || matches!(
            k.key.as_str(),
            "escape"
                | "tab"
                | "enter"
                | "backspace"
                | "delete"
                | "alt"
                | "control"
                | "shift"
                | "up"
                | "down"
                | "left"
                | "right"
        )
    {
        return None;
    }
    let mut s = String::new();
    if m.control {
        s.push_str("Ctrl + ")
    }
    if m.alt {
        s.push_str("Alt + ")
    }
    if m.shift {
        s.push_str("Shift + ")
    }
    if k.key == "space" {
        s.push_str("Space")
    } else if k.key.len() == 1
        && k.key.chars().all(|c| c.is_ascii_alphanumeric())
        && (m.control || m.alt)
        || k.key
            .strip_prefix('f')
            .and_then(|v| v.parse::<usize>().ok())
            .is_some_and(|n| (1..=24).contains(&n))
    {
        s.push_str(&k.key.to_ascii_uppercase())
    } else {
        return None;
    }
    (!matches!(
        s.as_str(),
        "Alt + F4" | "Ctrl + A" | "Ctrl + V" | "Ctrl + C" | "Ctrl + X"
    ))
    .then_some(s)
}
#[derive(Default)]
pub(super) struct State {
    pub(super) settings: bool,
    capture: Option<usize>,
    message: String,
    held: Option<Hold>,
    serial: usize,
}
struct Hold {
    index: usize,
    path: PathBuf,
    point: Point<Pixels>,
    wheel: bool,
}
impl State {
    pub(super) fn radial(&self) -> bool {
        self.held.as_ref().is_some_and(|h| h.wheel)
    }
    pub(super) fn cancel(&mut self) {
        self.held = None;
        self.capture = None
    }
}
impl Ui {
    pub(super) fn binding_input(&mut self, k: &Keystroke, cx: &mut Context<Self>) {
        if k.key == "escape" {
            if self.controls.capture.take().is_none() {
                self.controls.settings = false
            }
            self.controls.message.clear()
        } else if let Some(i) = self.controls.capture {
            let bindings = &mut self.tools.settings.controls;
            if let Some(s) = chord(k) {
                if let Some(j) = (0..KEYS.len()).find(|&j| j != i && bindings.key(j) == s) {
                    self.controls.message = format!("Already assigned to {}", KEYS[j].0)
                } else {
                    bindings.keys.resize(KEYS.len(), String::new());
                    bindings.keys[i] = s;
                    self.controls.capture = None;
                    self.controls.message.clear();
                    self.save_tools();
                    self.chime(false)
                }
            } else {
                self.controls.message =
                    "Use Ctrl or Alt with a letter or number, Space or a function key.".into()
            }
        }
        cx.notify();
    }
    pub(super) fn control_settings(&self, cx: &mut Context<Self>) -> Div {
        let b = &self.tools.settings.controls;
        let mut rows = col()
            .id("control-rows")
            .gap_1()
            .min_h_0()
            .overflow_y_scroll();
        for (i, (label, values)) in MOUSE.iter().enumerate() {
            rows = rows.child(
                row()
                    .h(px(36.))
                    .flex_none()
                    .px_2()
                    .rounded(px(12.))
                    .bg(rgb(0x1b1b1c))
                    .child(text(*label, 13., WHITE).flex_1())
                    .child(
                        btn(("mouse-option", i))
                            .w(px(182.))
                            .child(values[b.mouse(i)])
                            .child(skin::chevrons())
                            .on_click(cx.listener(move |s, _, _, cx| {
                                let b = &mut s.tools.settings.controls;
                                let next = (b.mouse(i) + 1) % MOUSE[i].1.len();
                                b.mouse.resize(MOUSE.len(), 0);
                                b.mouse[i] = next;
                                s.controls.capture = None;
                                s.controls.message.clear();
                                s.save_tools();
                                s.chime(false);
                                cx.notify()
                            })),
                    ),
            )
        }
        rows = rows.child(text("Keyboard", 17., accent()).mt_2().flex_none());
        for (i, (label, _)) in KEYS.iter().enumerate() {
            let capture = self.controls.capture == Some(i);
            rows = rows.child(
                row()
                    .h(px(36.))
                    .flex_none()
                    .px_2()
                    .rounded(px(12.))
                    .bg(rgb(0x1b1b1c))
                    .child(text(*label, 13., WHITE).flex_1())
                    .child(
                        control(
                            ("key-option", i),
                            if capture { Face::Accent } else { Face::Key },
                        )
                        .w(px(182.))
                        .child(if capture {
                            "Press shortcut".to_owned()
                        } else {
                            b.key(i).to_owned()
                        })
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.controls.capture = Some(i);
                            s.controls.message.clear();
                            cx.notify()
                        })),
                    ),
            )
        }
        preferences::modal().child(
            preferences::panel(550.)
                .max_h(px(self.tools.height - 32.))
                .child(
                    row()
                        .gap_2()
                        .flex_none()
                        .child(skin::slashes(accent()))
                        .child(text("Controls", 21., WHITE).flex_1())
                        .child(btn("reset-controls").child("Reset").on_click(cx.listener(
                            |s, _, _, cx| {
                                s.tools.settings.controls = Default::default();
                                s.controls.capture = None;
                                s.controls.message.clear();
                                s.save_tools();
                                cx.notify()
                            },
                        )))
                        .child(primary("controls-done").child("Done").on_click(cx.listener(
                            |s, _, _, cx| {
                                s.controls.settings = false;
                                s.controls.capture = None;
                                cx.notify()
                            },
                        ))),
                )
                .child(
                    text(
                        if self.controls.message.is_empty() {
                            "Click to cycle mouse actions or record a shortcut. Esc cancels."
                                .to_string()
                        } else {
                            self.controls.message.clone()
                        },
                        12.,
                        DIM,
                    )
                    .flex_none(),
                )
                .child(rows),
        )
    }
    pub(super) fn portrait_press(&mut self, i: usize, count: usize, cx: &mut Context<Self>) {
        let mode = self.tools.settings.controls.mouse(1);
        if count != 2 || mode == 2 || self.preset_locked() {
            return;
        }
        self.portrait.hide();
        if self.selected != i || !self.clean_library() {
            self.select(i, cx)
        }
        if mode == 1 {
            self.browse(cx)
        } else {
            self.random_outfit(cx)
        }
    }
    pub(super) fn thumb(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.wardrobe.open()
            || self.controls.settings
            || self.dropped.open()
            || self.controls.radial()
        {
            return;
        }
        let mode = self.tools.settings.controls.mouse(3);
        if mode == 2 {
            return;
        }
        if forward ^ (mode == 1) {
            self.mouse_forward(cx)
        } else {
            self.mouse_back(cx)
        }
    }
    pub(super) fn middle(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.picks.active || self.preset_locked() || self.mods.get(i).is_none() {
            return;
        }
        match self.tools.settings.controls.mouse(0) {
            0 => self.switch(i, cx),
            1 => self.pin(i, cx),
            2 => {
                let _ = Command::new("explorer.exe").arg(&self.mods[i].path).spawn();
            }
            _ => {}
        }
    }
    pub(super) fn hold_card(&mut self, i: usize, p: Point<Pixels>, cx: &mut Context<Self>) {
        if self.tools.settings.controls.mouse(2) == 1 {
            self.open_card(i, p, cx);
            return;
        }
        let Some(m) = self.mods.get(i) else { return };
        self.controls.serial = self.controls.serial.wrapping_add(1);
        let id = self.controls.serial;
        self.controls.held = Some(Hold {
            index: i,
            path: m.path.clone(),
            point: p,
            wheel: false,
        });
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(310))
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.controls.serial == id
                    && let Some(h) = &mut s.controls.held
                {
                    if !s.mods.get(h.index).is_some_and(|m| m.path == h.path) {
                        s.controls.held = None;
                        return;
                    }
                    h.wheel = true;
                    s.hovered = None;
                    s.chime(false);
                    cx.notify();
                }
            });
        })
        .detach()
    }
    pub(super) fn release_card(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = self.controls.held.take() {
            if h.wheel {
                self.controls.held = Some(h);
                return;
            }
            if self.mods.get(h.index).is_some_and(|m| m.path == h.path) {
                self.open_card(h.index, h.point, cx)
            }
        }
    }
    fn radial_action(&mut self, action: usize, cx: &mut Context<Self>) {
        let Some(h) = self.controls.held.take() else {
            return;
        };
        cx.notify();
        let i = h.index;
        if !self.mods.get(i).is_some_and(|m| m.path == h.path) || self.preset_locked() {
            return;
        }
        match action {
            0 => self.switch(i, cx),
            1 => self.pin(i, cx),
            2 => self.cover(i, cx),
            3 => self.organize_mods([collection::key(&h.path)].into(), cx),
            4 => {
                let _ = Command::new("explorer.exe").arg(h.path).spawn();
            }
            5 => self.open_card(i, h.point, cx),
            _ => {}
        }
    }
    pub(super) fn wheel_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let h = self.controls.held.as_ref().unwrap();
        let Some(m) = self.mods.get(h.index) else {
            return div().into_any_element();
        };
        let fav = self
            .tools
            .settings
            .favorites
            .contains(&collection::key(&m.path));
        let x = f32::from(h.point.x).clamp(171., (self.width - 171.).max(171.));
        let y = f32::from(h.point.y).clamp(151., (self.tools.height - 151.).max(151.));
        let original = h.point;
        let mut wheel = div()
            .absolute()
            .left(px(x - 136.))
            .top(px(y - 136.))
            .size(px(272.))
            .rounded_full()
            .bg(rgba(0x080809e8))
            .border_2()
            .border_color(rgb(DARK))
            .shadow_lg()
            .child(
                div()
                    .absolute()
                    .inset(px(28.))
                    .border_2()
                    .border_color(rgb(LINE))
                    .rounded_full(),
            )
            .child(
                col()
                    .absolute()
                    .inset(px(71.))
                    .rounded_full()
                    .bg(rgb(SIDE))
                    .border_2()
                    .border_color(rgb(accent()))
                    .justify_center()
                    .items_center()
                    .gap_1()
                    .child(text("QUICK", 11., accent()).font_weight(FontWeight::BLACK))
                    .child(
                        text(m.name.clone(), 14., WHITE)
                            .w(px(110.))
                            .text_center()
                            .truncate()
                            .font_weight(FontWeight::BOLD),
                    )
                    .child(text("Esc to close", 11., DIM)),
            );
        for (j, (glyph, label, tint)) in [
            (
                "power",
                if m.enabled { "Disable" } else { "Enable" },
                accent(),
            ),
            (
                "favorite",
                if fav { "Unstar" } else { "Favorite" },
                0xffd833,
            ),
            ("picture", "Cover", 0x58d0ff),
            ("modules", "Folders", 0xffac35),
            ("folder", "Explorer", 0xa392ff),
            ("menu", "More", 0xffffff),
        ]
        .into_iter()
        .enumerate()
        {
            let angle = j as f32 * std::f32::consts::PI / 3.;
            let dx = angle.sin() * 119.;
            let dy = -angle.cos() * 109.;
            let mut item = col()
                .id(("wheel-btn", j))
                .absolute()
                .w(px(92.))
                .h(px(61.))
                .rounded(px(26.))
                .items_center()
                .justify_center()
                .gap_1()
                .bg(rgb(0x1e1e21))
                .border_2()
                .border_color(rgb(LINE))
                .hover(move |d| d.border_color(rgb(tint)).bg(rgb(0x313137)))
                .cursor_pointer()
                .child(if j == 5 {
                    icon("\u{e712}").text_color(rgb(tint)).into_any_element()
                } else {
                    svg()
                        .path(glyph)
                        .size(px(20.))
                        .text_color(rgb(tint))
                        .into_any_element()
                })
                .child(
                    text(label, 13., WHITE)
                        .font_weight(FontWeight::BLACK)
                        .italic(),
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    cx.stop_propagation();
                    s.radial_action(j, cx)
                }))
                .on_mouse_up(
                    MouseButton::Right,
                    cx.listener(move |s, e: &MouseUpEvent, _, cx| {
                        cx.stop_propagation();
                        // A clamped wheel near a window edge can open beneath the cursor.
                        // A stationary release must never trigger the command underneath.
                        let d = e.position - original;
                        if f32::from(d.x).hypot(f32::from(d.y)) > 12. {
                            s.radial_action(j, cx)
                        }
                    }),
                );
            item = item.left(px(87. + dx)).top(px(103. + dy));
            wheel = wheel.child(if self.motion.enabled {
                item.with_animation(
                    ("wheel-pop", j),
                    Animation::new(Duration::from_millis(175)),
                    move |d, t| {
                        let k = (1. - t).powi(3);
                        d.left(px(87. + dx * (1. - 0.45 * k)))
                            .top(px(103. + dy * (1. - 0.45 * k)))
                    },
                )
                .into_any_element()
            } else {
                item.into_any_element()
            });
        }
        div()
            .id("radial-back")
            .absolute()
            .inset_0()
            .bg(rgba(0x00000068))
            .occlude()
            .on_click(cx.listener(|s, _, _, cx| {
                s.controls.cancel();
                cx.notify()
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|s, _, _, cx| {
                    s.controls.cancel();
                    cx.notify()
                }),
            )
            .child(wheel)
            .into_any_element()
    }
}
#[cfg(test)]
mod tests {
    use super::{Bindings, chord};
    #[test]
    fn captures_only_app_chords() {
        let k = |s| gpui::Keystroke::parse(s).unwrap();
        assert!(Bindings::default().matches(0, &k("ctrl-z")));
        assert!(Bindings::default().matches(6, &k("ctrl-shift-n")));
        assert!(chord(&k("a")).is_none());
        assert!(chord(&k("alt-f4")).is_none());
    }
}
