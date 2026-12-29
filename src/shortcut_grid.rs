//! The mod summary and bindings share one viewport. Keep each binding's
//! original index so page changes and resize cannot edit a different key.
use super::*;

pub(super) struct Layout {
    pub side: f32,
    columns: usize,
    step: f32,
    capacity: usize,
}

impl Layout {
    pub(super) fn new(width: f32, height: f32, extra: f32, count: usize) -> Self {
        // Exclude the preset strip, character heading, footer, outer gaps,
        // frame padding and shortcut tab. Each binding needs a 32px hit area.
        let space = height - preset_bar::HEIGHT - 66. - 40. - extra - 21. - 31. - 20.;
        let room = (space - 124.).max(35.);
        let max_cols = ((width - 48.) / 258.).floor().clamp(1., 4.) as usize;
        let columns = if count <= 6 && count as f32 * 37. <= room {
            1
        } else {
            max_cols.min(count.max(1))
        };
        let rows = count.div_ceil(columns).max(1);
        let visible = rows.min((room / 35.).floor() as usize);
        let step = (room / visible as f32).floor().clamp(35., 43.);
        let side =
            (space - step * visible as f32).clamp(124., ((width - 64.) * 0.30).clamp(124., 185.));
        Self {
            side,
            columns,
            step,
            capacity: columns * visible,
        }
    }
}

impl Ui {
    pub(super) fn shortcut_grid(&self, i: usize, layout: &Layout, cx: &mut Context<Self>) -> Div {
        let m = &self.mods[i];
        let mut panel = col()
            .relative()
            .flex_none()
            .mt(px(7.))
            .rounded(px(18.))
            .shadow_sm()
            .child(skin::surface(skin::Surface::Dialog, 18.))
            .px(px(11.))
            .pt(px(6.))
            .pb(px(8.));
        if m.keys.is_empty() {
            return panel.child(text("No editable shortcuts", 13., DIM).py_3().text_center());
        }
        let pages = m.keys.len().div_ceil(layout.capacity);
        let anchor = self
            .capture
            .filter(|&(item, _)| item == i)
            .map(|(_, key)| key)
            .or_else(|| {
                self.shortcut_anchor
                    .as_ref()
                    .filter(|(p, _)| p == &m.path)
                    .map(|(_, k)| *k)
            })
            .unwrap_or(0);
        let page = (anchor / layout.capacity).min(pages - 1);
        let first = page * layout.capacity;
        let last = (first + layout.capacity).min(m.keys.len());
        let mut heading = skin::tab("Shortcuts");
        if pages > 1 {
            let arrow =
                |id: &'static str, glyph: &'static str, next: usize, cx: &mut Context<Self>| {
                    let index = next * layout.capacity;
                    btn(id)
                        .size(px(28.))
                        .px_0()
                        .child(icon(glyph).text_size(px(12.)))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.capture = None;
                            s.shortcut_anchor = Some((s.mods[i].path.clone(), index));
                            s.say("Click a shortcut to change it · Esc to return", false);
                            cx.notify()
                        }))
                };
            heading = heading.relative().child(
                row()
                    .absolute()
                    .right_0()
                    .top(px(-15.))
                    .gap_1()
                    .child(arrow(
                        "keys-back",
                        "\u{e76b}",
                        (page + pages - 1) % pages,
                        cx,
                    ))
                    .child(
                        text(format!("{} / {}", page + 1, pages), 12., WHITE)
                            .bg(rgb(DARK))
                            .rounded_full()
                            .px_2()
                            .font_weight(FontWeight::BOLD),
                    )
                    .child(arrow("keys-next", "\u{e76c}", (page + 1) % pages, cx)),
            );
        }
        panel = panel.child(heading);
        for start in (first..last).step_by(layout.columns) {
            let mut line = row().w_full().flex_none().gap(px(7.)).mt(px(3.));
            for j in start..start + layout.columns {
                let cell = row().min_w_0().flex_1();
                line = line.child(if j < last {
                    cell.child(self.key_button(i, j, layout, cx))
                } else {
                    cell
                });
            }
            panel = panel.child(line);
        }
        panel
    }

    fn key_button(
        &self,
        i: usize,
        j: usize,
        layout: &Layout,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let keys = &self.mods[i].keys;
        let key = &keys[j];
        let edit = self.capture == Some((i, j));
        let shortcut = if edit {
            "Press keys…".into()
        } else {
            human(&key.raw)
        };
        let mut label = if key.label.trim().is_empty() {
            format!("Shortcut {}", j + 1)
        } else {
            key.label.clone()
        };
        if keys
            .iter()
            .any(|k| k.label == key.label && k.file != key.file)
        {
            label.push_str(&format!(
                "  ·  {}",
                key.file.file_stem().unwrap_or_default().to_string_lossy()
            ))
        }
        let tip = format!("{label}  ·  {shortcut}");
        let compact = layout.columns > 1;
        let font_size = if compact { 13. } else { 14. };
        let width = (self.width - self.rail() - 54. - (layout.columns - 1) as f32 * 7.)
            / layout.columns as f32;
        let cap = ((shortcut.chars().count() as f32 * 7.5 + 15.).ceil())
            .clamp(if compact { 42. } else { 78. }, (width * 0.45).max(82.));
        let title = fitted_label(
            cx,
            &label,
            width - cap - 54.,
            font_size,
            FontWeight::BLACK,
            true,
        );
        let binding = fitted_label(cx, &shortcut, cap - 8., 13., FontWeight::BLACK, false);
        control(("key", j), if edit { Face::Accent } else { Face::Key })
            .h(px(layout.step - 3.))
            .w_full()
            .px(px(8.))
            .gap(px(6.))
            .child(skin::number(j + 1))
            .child(
                text(title, font_size, if edit { DARK } else { WHITE })
                    .font_family(skin::DISPLAY)
                    .italic()
                    .font_weight(FontWeight::BLACK)
                    .flex_1()
                    .min_w_0()
                    .when(!compact, |d| d.text_center())
                    .truncate(),
            )
            .child(
                row()
                    .justify_center()
                    .rounded_full()
                    .bg(rgb(DARK))
                    .border_1()
                    .border_color(rgb(LINE))
                    .flex_none()
                    .h(px(23.))
                    .w(px(cap))
                    .child(
                        text(binding, 13., if edit { accent() } else { WHITE })
                            .font_family("Segoe UI")
                            .not_italic()
                            .font_weight(FontWeight::BLACK),
                    ),
            )
            .tooltip(move |_, cx| cx.new(|_| polish::DetailTip(tip.clone())).into())
            .on_click(cx.listener(move |s, _, _, cx| {
                s.capture = (!edit).then_some((i, j));
                s.field = Field::None;
                s.say(
                    if edit {
                        "Shortcut unchanged"
                    } else {
                        "Press a shortcut · Esc to cancel"
                    },
                    false,
                );
                cx.notify()
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::Layout;

    #[test]
    fn soldier_shortcuts_fit_default_and_screenshot() {
        for (width, height) in [(642., 628.), (632., 620.), (622., 600.)] {
            let layout = Layout::new(width, height, 0., 13);
            assert_eq!(layout.columns, 2);
            assert!(layout.capacity >= 13);
            assert!(230. + layout.side + 7. * layout.step <= height);
        }
    }

    #[test]
    fn small_windows_and_very_large_lists_have_bounded_pages() {
        let layout = Layout::new(492., 478., 60., 86);
        assert!(layout.capacity > 0 && layout.capacity < 86);
        assert_eq!(Layout::new(642., 628., 0., 4).columns, 1);
        assert!(Layout::new(1200., 800., 0., 20).columns >= 3);
    }
}
