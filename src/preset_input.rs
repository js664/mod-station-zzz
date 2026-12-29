//! Small single-line editor for saved names and the mod filter. The caret,
//! highlight and mouse hit testing all use the same GPUI shaped line.
use super::*;
use std::{cell::Cell, ops::Range, rc::Rc};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Default, Clone, Copy)]
pub(super) struct Selection {
    anchor: usize,
    head: usize,
}
fn boundary(text: &str, at: usize) -> usize {
    if at >= text.len() {
        return text.len();
    }
    text.grapheme_indices(true)
        .map(|p| p.0)
        .take_while(|i| *i <= at)
        .last()
        .unwrap_or(0)
}
impl Selection {
    pub(super) fn all(value: &str) -> Self {
        Self {
            anchor: 0,
            head: value.len(),
        }
    }
    fn range(self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
    fn place(&mut self, to: usize, extend: bool) {
        self.head = to;
        if !extend {
            self.anchor = to;
        }
    }
    fn horizontal(&mut self, value: &str, right: bool, extend: bool, word: bool) {
        let span = self.range();
        let to = if !extend && !span.is_empty() {
            if right { span.end } else { span.start }
        } else if right && word {
            value[self.head..]
                .unicode_word_indices()
                .find(|p| p.0 > 0)
                .map_or(value.len(), |(i, _)| i + self.head)
        } else if !right && word {
            value[..self.head]
                .unicode_word_indices()
                .next_back()
                .map_or(0, |(i, _)| i)
        } else if right {
            self.head
                + value[self.head..]
                    .graphemes(true)
                    .next()
                    .map_or(0, str::len)
        } else {
            self.head
                - value[..self.head]
                    .graphemes(true)
                    .next_back()
                    .map_or(0, str::len)
        };
        self.place(to, extend);
    }
    fn replace(&mut self, value: &mut String, insert: &str, limit: usize) {
        let range = self.range();
        let remaining = value.chars().count() - value[range.clone()].chars().count();
        let mut available = limit.saturating_sub(remaining);
        let mut new = String::new();
        for cluster in insert.graphemes(true) {
            if cluster.chars().any(char::is_control) {
                continue;
            }
            let n = cluster.chars().count();
            if n > available {
                break;
            }
            available -= n;
            new.push_str(cluster);
        }
        if !insert.is_empty() && new.is_empty() {
            return;
        }
        let to = range.start + new.len();
        value.replace_range(range, &new);
        self.place(boundary(value, to), false);
    }
    pub(super) fn key(
        &mut self,
        v: &mut String,
        k: &Keystroke,
        cx: &mut App,
        limit: usize,
    ) -> bool {
        let key = k.key.as_str();
        let ctrl = k.modifiers.control;
        let shift = k.modifiers.shift;
        self.head = boundary(v, self.head);
        self.anchor = boundary(v, self.anchor);
        match key {
            "a" if ctrl => *self = Self::all(v),
            "c" | "x" if ctrl => {
                if !self.range().is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(v[self.range()].to_owned()));
                    if key == "x" {
                        self.replace(v, "", limit);
                        return true;
                    }
                }
            }
            "left" | "right" => self.horizontal(v, key == "right", shift, ctrl),
            "home" | "end" => self.place(if key == "home" { 0 } else { v.len() }, shift),
            "backspace" | "delete" => {
                if self.range().is_empty() {
                    self.horizontal(v, key == "delete", true, ctrl)
                }
                self.replace(v, "", limit);
                return true;
            }
            _ => {
                let text = if ctrl && key == "v" {
                    cx.read_from_clipboard()
                        .and_then(|v| v.text())
                        .unwrap_or_default()
                } else if ctrl || k.modifiers.alt {
                    return false;
                } else if key == "space" {
                    " ".to_owned()
                } else {
                    k.key_char
                        .clone()
                        .or_else(|| (key.chars().count() == 1).then(|| key.to_owned()))
                        .unwrap_or_default()
                };
                if !text.is_empty() {
                    self.replace(v, &text, limit);
                    return true;
                }
            }
        }
        false
    }
}

impl Editor {
    pub(super) fn focus_field(&mut self, f: Focus) {
        self.focus = f;
        self.selection = Selection::all(match f {
            Focus::Name => &self.draft.name,
            Focus::Search => &self.query,
            Focus::None => "",
        });
    }
    fn place_pointer(&mut self, f: Focus, to: usize, extend: bool) {
        if self.focus != f {
            self.selection = Selection::default();
        }
        let value = if f == Focus::Name {
            &self.draft.name
        } else {
            &self.query
        };
        self.selection
            .place(boundary(value, to), extend && self.focus == f);
        self.focus = f;
    }
}
pub(super) fn field(
    id: &'static str,
    focus: Focus,
    e: &Editor,
    hint: &str,
    animate: bool,
    window: &Window,
    cx: &mut Context<Ui>,
) -> Stateful<Div> {
    let tint = e.draft.accent;
    let active = e.focus == focus;
    let value = if focus == Focus::Name {
        &e.draft.name
    } else {
        &e.query
    };
    let text = if value.is_empty() {
        hint
    } else {
        value.as_str()
    };
    let line = motion::typing::shape(window, text.to_owned().into(), value.is_empty(), false);
    let offset = Rc::new(Cell::new(px(0.)));
    let inside = offset.clone();
    let sel = e.selection;
    let paint = motion::typing::FieldPaint {
        selection: active.then_some((sel.head.min(value.len()), sel.anchor.min(value.len()))),
        hint: value.is_empty(),
        animate,
        tint,
    };
    let pointer = line.clone();
    let hit = move |p: Pixels| pointer.closest_index_for_x(p - offset.get());
    let cursor = hit.clone();
    let text_area = canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            inside.set(paint.paint(&line, bounds, window, cx));
        },
    )
    .size_full();
    row()
        .id(id)
        .flex_1()
        .min_w_0()
        .h(px(34.))
        .px_3()
        .gap_2()
        .rounded_full()
        .cursor_text()
        .bg(rgb(DARK))
        .border_2()
        .border_color(rgb(if active { tint } else { LINE }))
        .child(
            icon(if focus == Focus::Search {
                "\u{e721}"
            } else {
                "\u{e70f}"
            })
            .text_color(rgb(DIM)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h(px(23.))
                .overflow_hidden()
                .child(text_area),
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |s, event: &MouseDownEvent, _, cx| {
                if let Some(ed) = &mut s.preset_edit {
                    if event.click_count >= 2 {
                        ed.focus_field(focus);
                    } else {
                        ed.place_pointer(focus, hit(event.position.x), event.modifiers.shift);
                    }
                    cx.notify()
                }
            }),
        )
        .on_mouse_move(cx.listener(move |s, event: &MouseMoveEvent, _, cx| {
            if event.pressed_button == Some(MouseButton::Left)
                && let Some(ed) = &mut s.preset_edit
                && ed.focus == focus
            {
                ed.place_pointer(focus, cursor(event.position.x), true);
                cx.notify()
            }
        }))
}
#[cfg(test)]
mod tests {
    use super::Selection;
    #[test]
    fn editing_preserves_clusters_and_replaces_only_the_selection() {
        let mut text = "Blue 🌙 e\u{301}".to_owned();
        let mut sel = Selection::all(&text);
        sel.horizontal(&text, true, false, false);
        sel.horizontal(&text, false, true, false);
        assert_eq!(&text[sel.range()], "e\u{301}");
        sel.replace(&mut text, "day", 48);
        assert_eq!(text, "Blue 🌙 day");
        sel.horizontal(&text, false, false, true);
        sel.horizontal(&text, false, false, false);
        sel.horizontal(&text, false, true, false);
        assert_eq!(&text[sel.range()], "🌙");
        sel.replace(&mut text, "sky", 48);
        assert_eq!(text, "Blue sky day");
        sel = Selection::all(&text);
        sel.replace(&mut text, "A\r\nβ🙂!", 3);
        assert_eq!(text, "Aβ🙂");
        sel.replace(&mut text, "extra", 3);
        assert_eq!(text, "Aβ🙂");
    }
}
