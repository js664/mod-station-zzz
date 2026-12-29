//! Area-preserving squarified treemap. The list and the map share the same nodes.
use super::*;

pub(super) fn color(index: usize) -> u32 {
    // All fills are light enough for the same dark ink. The active accent marks selected tiles.
    const COLORS: [u32; 12] = [
        0x4bc5ff, 0xff9659, 0xb9a0ff, 0x51debb, 0xff819c, 0xffd35a, 0x81a8ff, 0x81d899, 0xf29ee8,
        0x52d5dc, 0xff7970, 0xb2d66e,
    ];
    COLORS[index % COLORS.len()]
}

#[derive(Clone, Copy, Debug)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

fn layout(weights: &[u64], width: f64, height: f64) -> Vec<(usize, Rect)> {
    if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
        return Vec::new();
    }
    let mut ids = (0..weights.len())
        .filter(|&i| weights[i] > 0)
        .collect::<Vec<_>>();
    ids.sort_by_key(|&i| std::cmp::Reverse(weights[i]));
    // Exact sums keep the tail stable even for tiny files next to multi-GB archives.
    let mut remaining = weights.iter().map(|&v| u128::from(v)).sum::<u128>();
    let mut out = Vec::with_capacity(ids.len());
    let mut free = Rect {
        x: 0.,
        y: 0.,
        w: width,
        h: height,
    };
    let mut start = 0;
    while start < ids.len() && free.w > 0. && free.h > 0. {
        let vertical = free.w >= free.h;
        let (short, long) = if vertical {
            (free.h, free.w)
        } else {
            (free.w, free.h)
        };
        let scale = remaining as f64 * short / long;
        let max_weight = weights[ids[start]] as f64;
        let mut worst = f64::INFINITY;
        let mut sum = 0u128;
        let mut end = start;
        // Descending order means only the first and last aspect ratios need checking.
        while end < ids.len() {
            let min_weight = weights[ids[end]];
            let next = sum + u128::from(min_weight);
            let area = (next as f64).powi(2) / scale;
            let ratio = (max_weight / area).max(area / min_weight as f64);
            if ratio > worst {
                break;
            }
            worst = ratio;
            sum = next;
            end += 1;
        }
        let thickness = long * (sum as f64 / remaining as f64);
        let mut cursor = 0.;
        let mut consumed = 0u128;
        for &id in &ids[start..end] {
            consumed += u128::from(weights[id]);
            let edge = short * (consumed as f64 / sum as f64);
            let rect = if vertical {
                Rect {
                    x: free.x,
                    y: free.y + cursor,
                    w: thickness,
                    h: edge - cursor,
                }
            } else {
                Rect {
                    x: free.x + cursor,
                    y: free.y,
                    w: edge - cursor,
                    h: thickness,
                }
            };
            out.push((id, rect));
            cursor = edge;
        }
        if vertical {
            free.x += thickness;
            free.w -= thickness;
        } else {
            free.y += thickness;
            free.h -= thickness;
        }
        remaining -= sum;
        start = end;
    }
    out
}

#[derive(Clone)]
struct Tip {
    label: String,
    detail: String,
    color: u32,
    action: &'static str,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        col()
            .w(px(310.))
            .rounded(px(11.))
            .border_2()
            .border_color(rgb(DARK))
            .bg(rgb(PANEL))
            .shadow_lg()
            .p_3()
            .gap_1()
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(WHITE))
                    .line_clamp(3)
                    .child(self.label.clone()),
            )
            .child(text(self.detail.clone(), 13., self.color).font_weight(FontWeight::BOLD))
            .child(text(self.action, 12., DIM))
    }
}

fn caption(n: &Node, w: f32, h: f32, percent: f64) -> Div {
    let spacious = w >= 117. && h >= 62.;
    let two_lines = w >= 80. && h >= 69.;
    let pad = if spacious { 8. } else { 4. };
    let font = if spacious { 14. } else { 12. };
    let mut content = col()
        .size_full()
        .p(px(pad))
        .overflow_hidden()
        .justify_between();
    if w >= 41. && h >= 23. {
        let mut title = row().w_full().gap(px(4.)).overflow_hidden();
        if n.selected && w >= 64. {
            title = title.child(
                row()
                    .size(px(15.))
                    .rounded_full()
                    .bg(rgb(DARK))
                    .justify_center()
                    .flex_none()
                    .child(text("✓", 11., accent()).font_weight(FontWeight::BLACK)),
            );
        }
        title = title.child(
            div()
                .min_w_0()
                .flex_1()
                .text_size(px(font))
                .line_height(px(font + 1.))
                .text_color(rgb(DARK))
                .font_weight(FontWeight::BLACK)
                .italic()
                .when(two_lines, |d| d.line_clamp(2).max_h(px((font + 1.) * 2.)))
                .when(!two_lines, |d| d.truncate())
                .child(n.label.clone()),
        );
        content = content.child(title);
    }
    if w >= 64. && h >= 43. {
        content = content.child(
            row()
                .w_full()
                .justify_between()
                .gap(px(3.))
                .child(
                    text(disk(n.bytes), if spacious { 13. } else { 11. }, DARK)
                        .font_weight(FontWeight::BOLD)
                        .truncate(),
                )
                .when(spacious && w >= 128., |d| {
                    d.child(
                        text(format!("{percent:.1}%"), 11., WHITE)
                            .font_weight(FontWeight::BOLD)
                            .px(px(6.))
                            .rounded_full()
                            .bg(rgb(DARK)),
                    )
                }),
        );
    }
    content
}

pub(super) fn view(rows: &[Node], width: f32, height: f32, cx: &mut Context<Ui>) -> AnyElement {
    let weights = rows.iter().map(|n| n.bytes).collect::<Vec<_>>();
    let total = weights.iter().map(|&w| w as f64).sum::<f64>();
    let width = width.max(0.);
    let height = height.max(0.);
    let tiles = layout(&weights, width as f64, height as f64);
    let mut map = div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(height))
        .overflow_hidden()
        .rounded(px(8.))
        .bg(rgb(DARK));
    if tiles.is_empty() {
        return map
            .flex()
            .items_center()
            .justify_center()
            .child(text("No space used in this view", 13., DIM))
            .into_any_element();
    }
    let mut flecks = vec![];
    for (i, rect) in tiles {
        let n = &rows[i];
        let x = rect.x.round() as f32;
        let y = rect.y.round() as f32;
        let w = (rect.x + rect.w).round() as f32 - x;
        let h = (rect.y + rect.h).round() as f32 - y;
        if w < 1. || h < 1. {
            continue;
        }
        if w.min(h) < 8. {
            // Keep individual pixels visible without allocating a view per tiny file.
            flecks.push((x, y, w, h, if n.selected { accent() } else { n.color }));
            continue;
        }
        let percent = n.bytes as f64 * 100. / total;
        let label = n.label.clone();
        let selected = n.selected;
        let c = n.color;
        let open = n.path.clone();
        let select = open.clone();
        let tip = Tip {
            label,
            color: c,
            detail: format!("{}   ·   {percent:.2}% of view", disk(n.bytes)),
            action: if n.folder {
                "Open folder   ·   Right-click to toggle mod selection"
            } else {
                "File info   ·   Right-click to toggle mod selection"
            },
        };
        let rounded = (w.min(h) * 0.12).clamp(1., 7.);
        let surface = linear_gradient(
            150.,
            linear_color_stop(rgb(motion::mix(c, 0xffffff, 0.19)), 0.),
            linear_color_stop(rgb(motion::mix(c, 0x15151c, 0.11)), 1.),
        );
        let mut tile = div()
            .id(ElementId::Path(n.path.as_path().into()))
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .rounded(px(rounded))
            .overflow_hidden()
            .bg(surface)
            .border(px(if selected { 2. } else { 1. }))
            .border_color(rgb(if selected { accent() } else { DARK }))
            .cursor_pointer()
            .hover(move |d| {
                d.bg(rgb(motion::mix(c, WHITE, 0.26)))
                    .border_color(rgb(WHITE))
            })
            .active(|d| d.bg(rgb(accent())))
            .tooltip(move |_, cx| cx.new(|_| tip.clone()).into())
            .on_click(cx.listener(move |ui, _, _, cx| ui.storage_open_node(open.clone(), cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |ui, _, _, cx| {
                    cx.stop_propagation();
                    ui.storage_select_node(select.clone(), cx)
                }),
            );
        if selected {
            tile = tile.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px((rounded - 1.).max(0.)))
                    .border_1()
                    .border_color(rgb(DARK))
                    .bg(pattern_slash(rgba(0x0000001e).into(), 3., 6.)),
            );
        }
        if w >= 41. && h >= 23. {
            tile = tile.child(caption(n, w, h, percent));
        }
        map = map.child(tile);
    }
    if !flecks.is_empty() {
        map = map.child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    for (x, y, w, h, c) in flecks {
                        let b =
                            Bounds::new(bounds.origin + point(px(x), px(y)), size(px(w), px(h)));
                        window.paint_quad(fill(b, rgb(c)));
                    }
                },
            )
            .absolute()
            .inset_0(),
        );
    }
    if !crate::appearance::motion_enabled() {
        return map.into_any_element();
    }
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    use std::hash::{Hash as _, Hasher as _};
    rows[0].path.parent().hash(&mut hash);
    map.with_animation(
        ("storage-enter", hash.finish()),
        Animation::new(Duration::from_millis(170)),
        |d, t| {
            d.opacity(1. - 0.65 * (1. - t).powi(3))
                .top(px(4. * (1. - t).powi(3)))
        },
    )
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::layout;
    #[test]
    fn exact_area_no_overlap() {
        for (w, h) in [(640., 180.), (300., 720.), (450., 450.)] {
            let sizes = [13, 0, 3, 200, 7, 3, 55, 92, 101, 44, 55, 1];
            let cells = layout(&sizes, w, h);
            assert_eq!(cells.len(), sizes.len() - 1);
            let sum = sizes.iter().sum::<u64>() as f64;
            for (j, &(i, c)) in cells.iter().enumerate() {
                assert!(c.x >= 0. && c.y >= 0. && c.w > 0. && c.h > 0.);
                assert!(c.x + c.w <= w + 1e-8 && c.y + c.h <= h + 1e-8);
                assert!((c.w * c.h - w * h * sizes[i] as f64 / sum).abs() < 1e-7);
                for (_, other) in &cells[..j] {
                    assert!(
                        other.x + other.w <= c.x + 1e-8
                            || c.x + c.w <= other.x + 1e-8
                            || other.y + other.h <= c.y + 1e-8
                            || c.y + c.h <= other.y + 1e-8
                    );
                }
            }
        }
    }
    #[test]
    fn equal_sizes_are_square_and_zero_sizes_omitted() {
        assert!(layout(&[0, 0], 100., 100.).is_empty());
        assert!(layout(&[1], 0., 100.).is_empty());
        for (_, r) in layout(&[1; 16], 128., 128.) {
            assert_eq!((r.w, r.h), (32., 32.));
        }
        let big = layout(&[u64::MAX, u64::MAX], 200., 100.);
        assert_eq!(big.len(), 2);
        assert_eq!(big[0].1.w, 100.);
    }
}
