//! Single-line input painting. The shaper supplies the same coordinates for
//! the caret, the highlight, horizontal scrolling and pointer hit testing.
use super::*;
use unicode_segmentation::UnicodeSegmentation;

const PULSE: f32 = 0.118;
const TRAIL: f32 = 0.078;

struct Stroke {
    at: Instant,
    start: usize,
    strength: f32,
}

struct History {
    text: SharedString,
    head: usize,
    stroke: Option<Stroke>,
}

#[derive(Default, Clone, Copy)]
struct Effect {
    pulse: f32,
    travel: f32,
    blur: f32,
    start: usize,
}

impl History {
    fn sample(&mut self, text: SharedString, head: usize, now: Instant) -> Effect {
        if self.text != text || self.head != head {
            // Accept a single inserted grapheme only. Moving the caret, pasting
            // a phrase or deleting a selection must never animate existing text.
            let inserted = text.get(self.head..head).filter(|s| {
                s.graphemes(true).count() == 1
                    && text.get(..self.head) == self.text.get(..self.head)
                    && text.get(head..) == self.text.get(self.head..)
            });
            self.stroke = inserted.map(|s| {
                let speed = self.stroke.as_ref().map_or(0., |prev| {
                    let dt = now.saturating_duration_since(prev.at).as_secs_f32();
                    ((0.145 - dt) / 0.085).clamp(0., 1.)
                });
                Stroke {
                    at: now,
                    start: self.head,
                    strength: if s.trim().is_empty() { 0. } else { speed },
                }
            });
            self.text = text;
            self.head = head;
        }
        let Some(stroke) = &self.stroke else {
            return Effect::default();
        };
        let age = now.saturating_duration_since(stroke.at).as_secs_f32();
        Effect {
            travel: (1. - age / 0.068).max(0.).powi(3),
            pulse: (1. - age / PULSE).max(0.).powi(2),
            blur: stroke.strength * (1. - age / TRAIL).max(0.).powi(2),
            start: stroke.start,
        }
    }
}

fn effect(window: &mut Window, text: SharedString, head: usize) -> Effect {
    // GPUI discards this state when the field loses focus or leaves the view.
    window.with_global_id("typing-effect".into(), |id, window| {
        window.with_element_state(id, |previous: Option<History>, window| {
            let mut state = previous.unwrap_or_else(|| History {
                text: text.clone(),
                head,
                stroke: None,
            });
            let fx = state.sample(text, head, Instant::now());
            if fx.pulse > 0. {
                window.request_animation_frame();
            }
            (fx, state)
        })
    })
}

pub(crate) fn shape(window: &Window, text: SharedString, hint: bool, large: bool) -> ShapedLine {
    let mut face = font("Segoe UI");
    if large {
        face.weight = FontWeight::BOLD;
    }
    let run = TextRun {
        len: text.len(),
        font: face,
        color: rgb(if hint { DIM } else { WHITE }).into(),
        underline: None,
        strikethrough: None,
        background_color: None,
    };
    window
        .text_system()
        .shape_line(text, px(if large { 15. } else { 13. }), &[run], None)
}

// Sample the last glyph from the existing line. The foreground stays sharp
// and earlier glyphs keep their kerning throughout the short directional blur.
fn trail(line: &ShapedLine, origin: Point<Pixels>, end: usize, fx: Effect, window: &mut Window) {
    if fx.blur < 0.03 {
        return;
    }
    let baseline = origin.y + (px(23.) - line.ascent - line.descent) / 2. + line.ascent;
    let left = origin.x + line.x_for_index(fx.start);
    let width = origin.x + line.x_for_index(end) - left;
    if width <= px(0.) {
        return;
    }
    let mask = ContentMask {
        bounds: Bounds::new(point(left, origin.y), size(width, px(23.))),
    };
    window.with_content_mask(Some(mask), |window| {
        for run in &line.runs {
            for glyph in &run.glyphs {
                if glyph.is_emoji || !(fx.start..end).contains(&glyph.index) {
                    continue;
                }
                for (offset, opacity) in [(2.8, 0.075), (1.9, 0.13), (0.95, 0.21)] {
                    let x = origin.x + glyph.position.x - px(offset * fx.blur.sqrt());
                    let _ = window.paint_glyph(
                        point(x, baseline),
                        run.font_id,
                        glyph.id,
                        line.font_size,
                        Hsla::from(rgb(WHITE)).opacity(opacity * fx.blur),
                    );
                }
            }
        }
    });
}

fn geometry(head: f32, width: f32, end: bool, scale: f32) -> (f32, f32) {
    let gap = if end { 1. } else { 0. };
    let available = (width - 4.).max(0.);
    let target = head + gap;
    let shift = (target - available).max(0.);
    (shift, ((target - shift) * scale).round() / scale)
}

#[derive(Clone, Copy)]
pub(crate) struct FieldPaint {
    pub selection: Option<(usize, usize)>,
    pub hint: bool,
    pub animate: bool,
    pub tint: u32,
}

impl FieldPaint {
    pub fn paint(
        &self,
        line: &ShapedLine,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Pixels {
        let focused = self.selection.is_some();
        let (head, anchor) = self.selection.unwrap_or_default();
        let x = line.x_for_index(head);
        let y = line.x_for_index(anchor);
        let show_caret = focused && head == anchor;
        let fx = if show_caret && self.animate {
            effect(
                window,
                if self.hint {
                    SharedString::default()
                } else {
                    line.text.clone()
                },
                head,
            )
        } else {
            Effect::default()
        };
        // A short, bounded reveal keeps the leading edge and the caret
        // together even as an overflowing field scrolls. Never shift a suffix.
        let moving = fx.travel > 0. && head == line.len() && !self.hint;
        let edge = if moving {
            let advance = f32::from(x - line.x_for_index(fx.start));
            x - px((advance * 0.46).clamp(0., 4.5) * fx.travel)
        } else {
            x
        };
        let (shift, caret) = geometry(
            edge.into(),
            bounds.size.width.into(),
            head > 0 && head == line.len(),
            window.scale_factor(),
        );
        let origin = point(bounds.left() - px(shift), bounds.top());
        if focused && head != anchor {
            window.paint_quad(fill(
                Bounds::new(
                    point(origin.x + x.min(y), origin.y + px(2.)),
                    size(x.max(y) - x.min(y), px(19.)),
                ),
                rgb(mix(DARK, self.tint, 0.37)),
            ));
        }
        let mut ink = origin;
        if self.hint && focused {
            ink.x += px(5.);
        }
        let reveal = (moving && x - edge > px(0.25)).then(|| ContentMask {
            bounds: Bounds::new(
                bounds.origin,
                size(
                    (ink.x + edge - bounds.left()).max(px(0.)),
                    bounds.size.height,
                ),
            ),
        });
        window.with_content_mask(reveal, |window| {
            trail(line, ink, head, fx, window);
            let _ = line.paint(ink, px(23.), window, cx);
        });
        if show_caret {
            let h = 16. + 2. * fx.pulse;
            let w = 2.
                + if head == line.len() {
                    fx.pulse * 0.8
                } else {
                    0.
                };
            let pos = point(bounds.left() + px(caret), origin.y + px((23. - h) / 2.));
            window.paint_quad(
                fill(
                    Bounds::new(pos, size(px(w), px(h))),
                    rgb(mix(self.tint, WHITE, 0.40 * fx.pulse)),
                )
                .corner_radii(px(1.)),
            );
        }
        origin.x
    }
}

impl Motion {
    pub fn field(&self, value: &str, hint: &str, active: bool) -> Div {
        self.entry(value, hint, active, false)
    }

    pub fn entry(&self, value: &str, hint: &str, active: bool, large: bool) -> Div {
        let paint = FieldPaint {
            selection: active.then_some((value.len(), value.len())),
            hint: value.is_empty(),
            animate: self.enabled,
            tint: accent(),
        };
        let content = SharedString::from(if paint.hint { hint } else { value }.to_owned());
        div().flex_1().min_w_0().overflow_hidden().h(px(23.)).child(
            canvas(
                move |_, window, _| shape(window, content, paint.hint, large),
                move |bounds, line, window, cx| {
                    paint.paint(&line, bounds, window, cx);
                },
            )
            .size_full(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{History, Instant, geometry};
    use std::time::Duration;

    #[test]
    fn only_a_fast_single_insertion_trails_then_settles() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut h = History {
            text: "".into(),
            head: 0,
            stroke: None,
        };
        let first = h.sample("W".into(), 1, at(0));
        assert_eq!(first.blur, 0.);
        let fast = h.sample("Wi".into(), 2, at(64));
        assert!(fast.blur > 0.9);
        assert_eq!(fast.start, 1);
        let mid = h.sample("Wi".into(), 2, at(89));
        assert!(mid.blur < fast.blur);
        assert!(mid.travel > 0. && mid.travel < fast.travel);
        assert_eq!(h.sample("Wi".into(), 2, at(132)).travel, 0.);
        assert_eq!(h.sample("Wi".into(), 2, at(144)).blur, 0.);
        assert_eq!(h.sample("Wi".into(), 2, at(184)).pulse, 0.);
        assert_eq!(h.sample("Wid".into(), 3, at(260)).blur, 0.);
        assert_eq!(h.sample("Wi".into(), 2, at(285)).pulse, 0.);
        assert_eq!(h.sample("Window".into(), 6, at(319)).blur, 0.);
        assert_eq!(h.sample("Window".into(), 0, at(342)).pulse, 0.);
    }

    #[test]
    fn insertions_use_utf8_offsets_and_preserve_the_suffix() {
        let mut h = History {
            text: "ab".into(),
            head: 1,
            stroke: None,
        };
        let now = Instant::now();
        h.sample("aéb".into(), 3, now);
        let s = "aé日b";
        let fx = h.sample(s.into(), s.len() - 1, now + Duration::from_millis(54));
        assert_eq!(fx.start, 3);
        assert!(fx.blur > 0.);
        assert_eq!(
            h.sample("abc".into(), 3, now + Duration::from_millis(65))
                .blur,
            0.
        );
    }

    #[test]
    fn caret_tracks_measured_advance_and_stays_inside_narrow_fields() {
        for scale in [1., 1.25, 1.5, 2.] {
            for x in [0., 3.2, 12.5, 105., 196.2, 801.] {
                let (shift, caret) = geometry(x, 108., x > 0., scale);
                assert!(caret <= 104.5 && shift >= 0.);
                let gap = caret - (x - shift);
                assert!(if x == 0. {
                    gap == 0.
                } else {
                    (0.49..=1.51).contains(&gap)
                });
            }
        }
        assert_eq!(geometry(21., 90., false, 1.), (0., 21.));
    }
}
