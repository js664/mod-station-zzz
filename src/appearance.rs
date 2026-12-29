//! Accent, wallpaper and feedback controls. A preset can temporarily override
//! the workspace tint. The settings preview always shows the saved default.
use super::*;
use std::sync::{Arc, LazyLock};

const STYLES: [&str; 4] = ["Stripes", "Halftone", "Grid", "Plain"];
const REDUCE: usize = usize::MAX - 41;
const SOUND: usize = usize::MAX - 2;
const TILE: u32 = 256;

// All windows are drawn on the same thread. Honor Windows' preference even
// when the app toggle is off, without calling SystemParametersInfo per frame.
static SYSTEM_ANIMATIONS: LazyLock<bool> = LazyLock::new(motion::animations_enabled);
thread_local! {
    static REDUCED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
pub(super) fn motion_enabled() -> bool {
    *SYSTEM_ANIMATIONS && !REDUCED.get()
}

fn style(id: u8) -> usize {
    if (id as usize) < STYLES.len() {
        id as usize
    } else {
        0
    }
}

// Use two cached, transparent tiles. Painting one quad per dot would make
// the number of scene primitives depend on the size of the user's screen.
fn ink(which: usize, x: u32, y: u32) -> u8 {
    match which {
        1 => {
            let dx = ((x + (y / 8 % 2) * 4) % 8) as i32 - 4;
            let dy = (y % 8) as i32 - 4;
            match dx * dx + dy * dy {
                0 => 10,
                1 => 6,
                2 => 3,
                _ => 0,
            }
        }
        2 => {
            let dx = (x % 32).abs_diff(16);
            let dy = (y % 32).abs_diff(16);
            if dx == 0 || dy == 0 {
                if dx + dy <= 2 { 16 } else { 4 }
            } else {
                0
            }
        }
        _ => 0,
    }
}
static PRINTS: LazyLock<[Arc<RenderImage>; 2]> = LazyLock::new(|| {
    [1, 2].map(|mode| {
        let tile = image::RgbaImage::from_fn(TILE, TILE, |x, y| {
            image::Rgba([255, 255, 255, ink(mode, x, y)])
        });
        Arc::new(RenderImage::new([image::Frame::new(tile)]))
    })
});

fn paper(mode: usize, color: u32) -> Div {
    if mode == 0 {
        return skin::backdrop();
    }
    let area = div().absolute().inset_0().overflow_hidden();
    if mode == 3 {
        return area.bg(rgb(BG));
    }
    let shade = motion::mix(0x18181b, color, 0.024);
    let tile = PRINTS[mode - 1].clone();
    area.bg(linear_gradient(
        160.,
        linear_color_stop(rgb(shade), 0.),
        linear_color_stop(rgb(0x0d0d0e), 1.),
    ))
    .child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let step = px(TILE as f32);
                let mut y = bounds.top();
                while y < bounds.bottom() {
                    let mut x = bounds.left();
                    while x < bounds.right() {
                        let area = Bounds::new(point(x, y), size(step, step));
                        let _ = window.paint_image(area, px(0.).into(), tile.clone(), 0, false);
                        x += step;
                    }
                    y += step;
                }
            },
        )
        .size_full(),
    )
}

pub(super) fn backdrop(t: &collection::Settings, color: u32) -> Div {
    paper(style(t.background), color)
}

fn parse_hex(raw: &str) -> Option<u32> {
    let raw = raw.trim();
    let digits = raw.strip_prefix('#').unwrap_or(raw);
    if !matches!(digits.len(), 3 | 6) || !digits.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let c = u32::from_str_radix(digits, 16).ok()?;
    Some(if digits.len() == 3 {
        ((c & 0xf00) << 8 | (c & 0xf0) << 4 | (c & 0xf)) * 17
    } else {
        c
    })
}
fn luminance(rgb: u32) -> f32 {
    let channel = |shift: u32| {
        let x = ((rgb >> shift) & 255) as f32 / 255.;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
}

// Keep even dark pasted colors legible as small type on a charcoal surface.
// Store the adjusted value so future lookups remain cheap.
fn readable(rgb: u32) -> u32 {
    let required = 4.5 * (luminance(PANEL) + 0.05) - 0.05;
    (0..=100)
        .map(|step| motion::mix(rgb, WHITE, step as f32 / 100.))
        .find(|&v| luminance(v) >= required)
        .unwrap_or(WHITE)
}

impl Ui {
    pub(super) fn sync_motion_preference(&mut self) {
        REDUCED.set(self.tools.settings.reduced_motion);
        self.motion.enabled = motion_enabled();
    }
    pub(super) fn standard_accent(&self) -> u32 {
        match self.tools.settings.color {
            1..=0xffffff => readable(self.tools.settings.color),
            _ => DEFAULT_ACCENT,
        }
    }

    fn set_accent(&mut self, value: u32, cx: &mut Context<Self>) {
        let bright = readable(value);
        self.tools.settings.color = bright;
        self.save_tools();
        if value != bright {
            self.say(format!("Lightened to #{bright:06X} for contrast"), false);
        }
        self.chime(false);
        cx.notify();
    }
    fn colors(&self, cx: &mut Context<Self>) -> Div {
        let chosen = self.standard_accent();
        let mut line = row().gap(px(6.)).child(
            text("Default accent", 14., WHITE)
                .font_weight(FontWeight::BOLD)
                .w(px(120.)),
        );
        for (i, &(name, c)) in presets::COLORS.iter().enumerate() {
            line = line.child(
                row()
                    .id(("default-color", i))
                    .size(px(28.))
                    .rounded_full()
                    .justify_center()
                    .bg(rgb(c))
                    .text_color(rgb(DARK))
                    .border_2()
                    .border_color(rgb(if chosen == c { WHITE } else { DARK }))
                    .cursor_pointer()
                    .hover(|h| h.border_color(rgb(WHITE)))
                    .active(|d| d.opacity(0.78))
                    .tooltip(move |_, cx| cx.new(|_| polish::Tip(name)).into())
                    .when(chosen == c, |d| d.child(icon("\u{e73e}")))
                    .on_click(cx.listener(move |s, _, _, cx| s.set_accent(c, cx))),
            );
        }
        line.child(
            btn("paste-color")
                .flex_1()
                .min_w_0()
                .px_1()
                .text_size(px(12.))
                .child("Paste hex")
                .tooltip(|_, cx| {
                    cx.new(|_| {
                        polish::Tip(
                            "Paste #RGB or #RRGGBB. Dark colors are lightened for contrast.",
                        )
                    })
                    .into()
                })
                .on_click(cx.listener(|s, _, _, cx| {
                    if let Some(rgb) = cx
                        .read_from_clipboard()
                        .and_then(|i| i.text())
                        .and_then(|v| parse_hex(&v))
                    {
                        s.set_accent(rgb, cx);
                    } else {
                        s.say("Copy a hex color first, for example #54D6FF", true);
                        cx.notify();
                    }
                })),
        )
    }

    fn pattern_choice(&self, cx: &mut Context<Self>) -> Div {
        let active = style(self.tools.settings.background);
        let mut line = row().gap_1().child(
            text("Background", 14., WHITE)
                .font_weight(FontWeight::BOLD)
                .w(px(122.)),
        );
        for (i, label) in STYLES.into_iter().enumerate() {
            line = line.child(
                control(
                    ("pick-pattern", i),
                    if active == i {
                        Face::Accent
                    } else {
                        Face::Black
                    },
                )
                .flex_1()
                .px_1()
                .text_size(px(13.))
                .child(label)
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.tools.settings.background = i as u8;
                    s.save_tools();
                    s.chime(false);
                    cx.notify();
                })),
            );
        }
        line
    }

    fn feedback_controls(&self, cx: &mut Context<Self>) -> Div {
        let t = &self.tools.settings;
        let mut controls = row().gap_2();
        for (id, label, on) in [
            (REDUCE, "Reduce motion", t.reduced_motion),
            (SOUND, "Sound effects", t.sound),
        ] {
            controls = controls.child(
                btn(("appearance-feedback", id))
                    .flex_1()
                    .child(label)
                    .child(self.motion.track(id, on))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if id == SOUND {
                            s.tools.settings.sound = !on;
                        } else {
                            s.tools.settings.reduced_motion = !on;
                            s.sync_motion_preference();
                        }
                        s.motion.flip(id, !on);
                        s.save_tools();
                        s.chime(true);
                        cx.notify();
                    })),
            );
        }
        col().gap_2().child(controls).when(t.sound, |pane| {
            let mut line = row().gap_1().child(
                text("Volume", 14., WHITE)
                    .font_weight(FontWeight::BOLD)
                    .w(px(122.)),
            );
            for level in [10usize, 25, 50, 75, 100] {
                line = line.child(
                    control(
                        ("appearance-volume", level),
                        if t.volume.unwrap_or(25) == level as u8 {
                            Face::Accent
                        } else {
                            Face::Black
                        },
                    )
                    .flex_1()
                    .px_1()
                    .child(format!("{level}%"))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.tools.settings.volume = Some(level as u8);
                        s.save_tools();
                        s.chime(true);
                        cx.notify();
                    })),
                );
            }
            pane.child(line)
        })
    }

    fn style_preview(&self, chosen: u32, columns: usize, side: f32, cx: &mut Context<Self>) -> Div {
        let count = columns.clamp(1, 8);
        let rail = (self.rail() * 0.70).clamp(148., 208.);
        let width = (side * 0.40)
            .min(76.)
            .min((596. - rail - 8. * count as f32) / count as f32);
        let mut preview = row()
            .h(px(100.))
            .flex_none()
            .rounded(px(18.))
            .border_2()
            .border_color(rgb(DARK))
            .relative()
            .overflow_hidden()
            .gap_2()
            .pr_2()
            .child(backdrop(&self.tools.settings, chosen))
            .child(
                col()
                    .justify_center()
                    .gap_1()
                    .w(px(rail))
                    .px_3()
                    .h_full()
                    .bg(rgb(SIDE))
                    .child(
                        row()
                            .gap_1()
                            .child(skin::slashes(chosen))
                            .child(text("Library", 16., WHITE)),
                    )
                    .child(
                        row()
                            .rounded_full()
                            .bg(rgb(chosen))
                            .px_2()
                            .h(px(25.))
                            .gap_1()
                            .child(icon("\u{e73e}").text_color(rgb(DARK)))
                            .child(
                                text(self.agent().name.clone(), 13., DARK)
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .font_weight(FontWeight::BOLD),
                            ),
                    )
                    .child(
                        row()
                            .id("copy-accent")
                            .cursor_pointer()
                            .gap_1()
                            .tooltip(|_, cx| cx.new(|_| polish::Tip("Copy accent color")).into())
                            .child(
                                text(format!("#{chosen:06X}"), 12., chosen)
                                    .font_weight(FontWeight::BOLD),
                            )
                            .child(icon("\u{e8c8}").text_color(rgb(DIM)).text_size(px(11.)))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(format!(
                                    "#{chosen:06X}"
                                )));
                                s.say("Accent color copied", false);
                                cx.notify()
                            })),
                    ),
            );
        for i in 0..count {
            let thumb = self.mods.get(i).and_then(|m| m.cover.clone());
            preview = preview.child(
                row()
                    .size(px(width))
                    .rounded(px(9.))
                    .justify_center()
                    .bg(rgb(PANEL))
                    .border_2()
                    .border_color(rgb(if i == 0 { chosen } else { DARK }))
                    .overflow_hidden()
                    .map(|d| {
                        if let Some(path) = thumb {
                            d.child(cover_art(path, width - 4.))
                        } else {
                            d.child(icon("\u{e8b9}").text_color(rgb(DIM)))
                        }
                    }),
            );
        }
        preview
    }

    pub(super) fn appearance_options(&self, cx: &mut Context<Self>) -> Div {
        let (cols, side) = self.columns();
        let chosen = self.standard_accent();
        let preset = self
            .tools
            .settings
            .current_preset(&self.agent().name)
            .is_some();
        col()
            .gap_2()
            .child(self.style_preview(chosen, cols, side, cx))
            .child(
                row()
                    .gap_1()
                    .child(text(
                        format!(
                            "{:.0} px sidebar  ·  {cols} columns  ·  {side:.0} px covers",
                            self.rail()
                        ),
                        12.,
                        DIM,
                    ))
                    .child(div().flex_1())
                    .child(text(
                        if preset {
                            "Preset color active  ·  Preview shows default"
                        } else {
                            "Ctrl + wheel to resize covers"
                        },
                        12.,
                        if preset { accent() } else { DIM },
                    )),
            )
            .child(self.colors(cx))
            .child(self.pattern_choice(cx))
            .child(self.art_controls(cx))
            .child(div().h(px(1.)).bg(rgb(LINE)))
            .child(self.size_options(true, cx))
            .child(self.size_options(false, cx))
            .child(self.feedback_controls(cx))
            .child(
                row()
                    .gap_2()
                    .child(
                        btn("reset-appearance")
                            .child("Reset appearance")
                            .on_click(cx.listener(|s, _, _, cx| {
                                let t = &mut s.tools.settings;
                                t.sidebar_px = 0;
                                t.grid_px = 0;
                                t.color = 0;
                                t.background = 0;
                                t.artwork = None;
                                s.save_tools();
                                s.chime(false);
                                cx.notify()
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        btn("open-mini-settings")
                            .child(icon("\u{e8a7}"))
                            .child("Open quick switcher")
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.prefs = false;
                                s.open_quick(cx)
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{STYLES, TILE, ink, luminance, parse_hex, readable, style};
    use crate::{DARK, PANEL, collection::Settings, presets};

    #[test]
    fn hex_and_contrast_keep_dark_text_and_panels_readable() {
        assert_eq!(parse_hex(" #4ad \n"), Some(0x44aadd));
        assert_eq!(parse_hex("F08bBc"), Some(0xf08bbc));
        for invalid in ["#ffee", "##fff", "+ff", "123456ab", "http://test", "#xyz"] {
            assert_eq!(parse_hex(invalid), None);
        }
        for &(_, color) in &presets::COLORS {
            assert_eq!(readable(color), color);
        }
        for c in [0x000000, 0x0000fe, 0x800000, 0x123456, 0x4284f4, 0xffffff] {
            let color = readable(c);
            for surface in [PANEL, DARK] {
                assert!((luminance(color) + 0.05) / (luminance(surface) + 0.05) >= 4.5);
            }
            assert_eq!(readable(color), color);
        }
    }

    #[test]
    fn old_preferences_and_custom_styles_round_trip() {
        let mut settings: Settings = serde_json::from_str("{}").unwrap();
        assert!(!settings.reduced_motion && !settings.sound);
        assert_eq!(style(settings.background), 0);
        assert_eq!(style(255), 0);
        settings.reduced_motion = true;
        settings.color = 0x9befb0;
        for i in 0..STYLES.len() {
            settings.background = i as u8;
            let stored: Settings =
                serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
            assert!(stored.reduced_motion && !stored.sound);
            assert_eq!(style(stored.background), i);
            assert_eq!(stored.color, settings.color);
        }
    }

    #[test]
    fn wallpaper_tiles_repeat_and_remain_subtle() {
        for mode in [1, 2] {
            for y in 0..TILE {
                for x in 0..TILE {
                    let opacity = ink(mode, x, y);
                    assert!(opacity <= 16);
                    assert_eq!(opacity, ink(mode, x + TILE, y + TILE));
                }
            }
        }
    }
}
