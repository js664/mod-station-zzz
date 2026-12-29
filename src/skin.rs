//! Native, scalable controls. Each button keeps its feedback state only while mounted.
use super::*;
use std::{
    borrow::Cow,
    cell::Cell,
    rc::Rc,
    sync::{Arc, LazyLock},
    time::Instant,
};

pub struct Icons;
impl AssetSource for Icons {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let shape = match path {
            "like" => {
                r#"<path d="M2 10h4v12H2q-1 0-1-1V11q0-1 1-1Zm6 0c3-2 4-5 4-8q0-2 2-1c3 1 3 4 2 7h5q3 0 2 4l-2 8q-.6 2-3 2h-7l-3-1Z"/>"#
            }
            "forward" => {
                r#"<path d="M1 1Q0 0 3 0H9Q11 0 12 2L17 10Q18 12 17 14L12 22Q11 24 9 24H3Q0 24 1 22L7 12Z"/>"#
            }
            "read" => {
                r#"<path fill-rule="evenodd" d="M4 1h11l6 6v16H4Zm3 8h7V6H7Zm0 5h11v-3H7Zm0 5h11v-3H7Z"/>"#
            }
            "banana" => {
                r#"<path fill-rule="evenodd" d="M1 16Q12 17 16 6l-2-4 4-1 1 4C26 17 11 26 2 19ZM5 19Q15 20 19 9Q17 21 5 19Z"/>"#
            }
            "bookmark" => {
                r#"<path fill-rule="evenodd" d="M4 4Q4 1 7 1H17Q20 1 20 4V23L12 18 4 23ZM7 4V17.7L12 14.5 17 17.7V4Z"/>"#
            }
            "bookmarked" => r#"<path d="M4 4Q4 1 7 1H17Q20 1 20 4V23L12 18 4 23Z"/>"#,
            "interface" => {
                r#"<path fill-rule="evenodd" d="M1 3h22v18H1Zm3 3v12h16V6Zm2 2h12v3H6Zm0 5h4v3H6Zm6 0h6v3h-6Z"/>"#
            }
            "shirt" => r#"<path d="M1 6 8 2q4 6 8 0l7 4-2 6-4-1v11H7V11l-4 1Z"/>"#,
            "modules" => r#"<path d="M2 3h9v9H2zm12 0h8v9h-8zM2 15h9v7H2zm12 0h8v7h-8z"/>"#,
            "bot" => {
                r#"<path fill-rule="evenodd" d="M10 1h4v3h-1v2h5q4 0 4 4v7q0 4-4 4H6q-4 0-4-4v-7q0-4 4-4h5V4h-1ZM6 10v7h12v-7Zm2 2h2v3H8Zm6 0h2v3h-2Z"/>"#
            }
            "shop" => {
                r#"<path d="M3 3h18l3 7q-2.5 4-6 0-3 4-6 0-3 4-6 0-3.5 4-6 0ZM3 13q1 1 3 0 3 2 6 0 3 2 6 0 2 1 3 0v9h-18Zm4 3v4h5v-4Z" fill-rule="evenodd"/>"#
            }
            "download" => r#"<path d="M9 1h6v9h6l-9 8-9-8h6ZM2 17h3v2h14v-2h3v5H2Z"/>"#,
            "storage" => {
                r#"<path fill-rule="evenodd" d="M5 3h14l4 9H1ZM1 14h22v7H1Zm15 2v3h4v-3ZM4 16v3h2v-3Zm4 0v3h2v-3Z"/>"#
            }
            "repair" => {
                r#"<path fill-rule="evenodd" d="M22 6a7 7 0 0 1-8 9l-7 7a3.6 3.6 0 0 1-5-5l7-7A7 7 0 0 1 18 2l-5 5 4 4ZM4 19a1.4 1.4 0 1 0 2.8 0A1.4 1.4 0 0 0 4 19Z"/>"#
            }
            "archive" => r#"<path fill-rule="evenodd" d="M1 3h22v5H1Zm2 7h18v11H3Zm5 2v3h8v-3Z"/>"#,
            "favorite" => {
                r#"<path d="M12 1l3.4 7 7.6 1-5.5 5.4 1.3 7.6-6.8-3.6L5.2 22l1.3-7.6L1 9l7.6-1Z"/>"#
            }
            "power" => r#"<path d="M10 1h4v11h-4ZM7 3v4a7 7 0 1 0 10 0V3a10.5 10.5 0 1 1-10 0Z"/>"#,
            "pencil" => r#"<path d="M2 16 15 3l6 6L8 22l-7 1Zm15-15q2-2 4 0l2 2q2 2 0 4l-1 1-6-6ZM4 17l-1 4 4-1Z" fill-rule="evenodd"/>"#,
            "picture" => {
                r#"<path fill-rule="evenodd" d="M1 3h22v18H1Zm3 3v11l5-6 4 4 3-3 4 5V6Zm11 3a1.8 1.8 0 1 1 3.6 0 1.8 1.8 0 1 1-3.6 0Z"/>"#
            }
            "reset" => r#"<path d="M1 2v10h10L7 8a6 6 0 1 1-1 7H2a10 10 0 1 0 2-10Z"/>"#,
            "folder" => r#"<path d="M1 4h8l3 3h9v2H5L1 19Zm5 7h18l-3 10H2Z"/>"#,
            "trash" => {
                r#"<path fill-rule="evenodd" d="M2 5h6V2h8v3h6v3H2Zm2 5h16l-1 12H5Zm4 2v7h2v-7Zm6 0v7h2v-7Z"/>"#
            }
            "back" => r#"<path d="M11 2 1 12l10 10v-6h11V8H11Z"/>"#,
            "reload" => r#"<path d="M22 1v10H12l4-4a6.6 6.6 0 1 0 2 8h4a10.6 10.6 0 1 1-3-11Z"/>"#,
            "history" => r#"<path d="M1 3v8h8L6 8a7 7 0 1 1-1 6H2a10.4 10.4 0 1 0 2-8L1 3ZM11 7h3v5l3 2-2 2-4-3Z"/>"#,
            "shuffle" => r#"<path d="M1 5h4q3 0 5 3l.7 1-2.2 3L7 10Q6 8 4 8H1ZM17 1l6 5-6 5V8h-1c-4 0-5 11-12 11H1v-3h3C8 16 10 5 16 5h1ZM14 13l1 2q.5 1 2 1v-3l6 5-6 5v-4h-1q-3 0-5-3Z"/>"#,
            "warn" => {
                r#"<path fill-rule="evenodd" d="M4 3h16q4 0 2 4l-8 14q-2 3-4 0L2 7Q0 3 4 3Z M10 6h4l-1 7h-2Z M10.5 14h3v3h-3Z"/>"#
            }
            "logo" => return Ok(Some(Cow::Borrowed(include_bytes!("../assets/mark.svg")))),
            _ => return Ok(None),
        };
        // GPUI uses the alpha channel of SVGs as a mask.

        Ok(Some(Cow::Owned(
            format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">{shape}</svg>"#)
                .into_bytes(),
        )))
    }
    fn list(&self, _: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(vec![])
    }
}
type Badge = (&'static str, u32);
fn badge(
    w: &mut Window,
    cx: &App,
    b: Bounds<Pixels>,
    (path, color): Badge,
    t: f32,
    pulse: f32,
    pressed: bool,
) {
    let spot = if b.size.width < px(46.) {
        b.center()
    } else {
        point(b.left() + px(18.), b.center().y)
    };
    let kick = if pressed { -2. } else { pulse };
    let circle = |d: f32| {
        let half = px(d / 2.);
        Bounds::new(spot - point(half, half), size(px(d), px(d)))
    };
    let fruit = path == "banana";
    let refresh = path == "reload";
    if !refresh {
        let d = (f32::from(b.size.height) - 3.).clamp(23., 34.) + kick;
        pill(w, circle(d), 0x343434);
        pill(w, circle(d - 4.), 0x000000);
        if !fruit {
            pill(w, circle(d - 12.), motion::mix(color, WHITE, 0.20 * t))
        }
    }
    let d = if fruit {
        20.
    } else if refresh {
        16.
    } else {
        (f32::from(b.size.height) * 0.36).clamp(10., 14.)
    };
    let bounds = circle(d + kick);
    let pivot = spot.scale(w.scale_factor());
    let angle = if !appearance::motion_enabled() {
        0.
    } else if refresh {
        pulse * 1.7
    } else if path == "download" {
        0.
    } else {
        0.14 * kick
    };
    let transform = TransformationMatrix::unit()
        .translate(pivot)
        .rotate(radians(angle))
        .translate(point(-spot.x, -spot.y).scale(w.scale_factor()));
    let ink = if fruit || refresh { color } else { 0x000000 };
    let _ = w.paint_svg(bounds, path.into(), transform, rgb(ink).into(), cx);
}
pub const DISPLAY: &str = "Poppins";
pub fn register_fonts(cx: &App) {
    // The font collection is private to this process.
    if let Err(e) = cx.text_system().add_fonts(vec![
        Cow::Borrowed(include_bytes!("../assets/poppins/Poppins-Black.ttf")),
        Cow::Borrowed(include_bytes!("../assets/poppins/Poppins-BlackItalic.ttf")),
    ]) {
        eprintln!("Unable to load display fonts: {e}");
    }
}
pub fn backdrop() -> Div {
    div()
        .absolute()
        .inset_0()
        .bg(gradient(0x19191b, 0x0d0d0e))
        .child(
            div()
                .absolute()
                .inset_0()
                .bg(pattern_slash(rgba(0xffffff02).into(), 54., 120.)),
        )
}
fn gradient(top: u32, bottom: u32) -> Background {
    linear_gradient(
        180.,
        linear_color_stop(rgb(top), 0.),
        linear_color_stop(rgb(bottom), 1.),
    )
}
#[derive(Clone, Copy, PartialEq)]
pub enum Face {
    Black,
    Accent,
    Yellow,
    Red,
    Key,
    Navigation(u32),
}
#[derive(Default)]
struct Response {
    selected:bool,
    shine:Option<Instant>,
    hover: f32,
    last: Option<Instant>,
    down: Rc<Cell<bool>>,
    released: Rc<Cell<Option<Instant>>>,
}
// At compact scale a cell is two pixels wide. Use width buckets so the
// checker pitch stays constant from circular icons to full-width choices.
static WEAVE: LazyLock<Vec<Arc<RenderImage>>> = LazyLock::new(|| {
    [false, true]
        .into_iter()
        .flat_map(|lighter| {
            (1..=48).map(move |i| {
                let grid = image::RgbaImage::from_fn(i * 16, 28, |x, y| {
                    let v = match (lighter, ((x / 2) ^ (y / 2)) & 1) {
                        (false, 0) => 0,
                        (false, _) => 18,
                        (true, 0) => 22,
                        (true, _) => 41,
                    };
                    image::Rgba([v, v, v, 255])
                });
                Arc::new(RenderImage::new([image::Frame::new(grid)]))
            })
        })
        .collect()
});
fn weave(w: &mut Window, area: Bounds<Pixels>, radius: Pixels, lighter: bool) {
    let i = ((f32::from(area.size.width) / 16.).round() as usize).clamp(1, 48) - 1;
    let _ = w.paint_image(
        area,
        radius.into(),
        WEAVE[i + if lighter { 48 } else { 0 }].clone(),
        0,
        false,
    );
}
#[derive(Clone, Copy)]
pub enum Surface {
    Tray,
    Dialog,
    Speech,
    Choice,
}
/// Draw nested rims in one canvas, keeping content layout and hitboxes independent.
pub fn surface(kind: Surface, radius: f32) -> Div {
    div().absolute().inset_0().child(
        canvas(
            |_, _, _| (),
            move |b, _, w, _| {
                if b.size.width < px(13.) || b.size.height < px(13.) {
                    return;
                }
                let r = px(radius).min(b.size.height / 2.).min(b.size.width / 2.);
                let layer = |w: &mut Window, inset: f32, fill_color: Background| {
                    w.paint_quad(
                        fill(b.inset(px(inset)), fill_color)
                            .corner_radii((r - px(inset)).max(px(0.))),
                    );
                };
                layer(w, 0., rgb(0x000000).into());
                layer(w, 1.8, gradient(0x494949, 0x242424));
                match kind {
                    Surface::Tray => layer(w, 3., gradient(0x343434, 0x292929)),
                    Surface::Dialog => {
                        layer(w, 3., gradient(0x292929, 0x1e1e1e));
                        layer(w, 6., gradient(0x111113, 0x030304));
                    }
                    Surface::Speech | Surface::Choice => {
                        layer(w, 3., rgb(0x313131).into());
                        layer(w, 4.5, rgb(0x000000).into());
                        weave(
                            w,
                            b.inset(px(5.5)),
                            (r - px(5.5)).max(px(0.)),
                            matches!(kind, Surface::Speech),
                        );
                    }
                }
            },
        )
        .size_full(),
    )
}
/// Quiet text surface with a black keyline, a lit top bevel and an inset well.
/// The frame is painted behind the content, independent of scrolling and clicks.
pub fn card(radius: f32, edge: Option<u32>) -> Div {
    div().absolute().inset_0().child(
        canvas(
            |_, _, _| (),
            move |b, _, w, _| {
                if b.size.width < px(14.) || b.size.height < px(14.) {
                    return;
                }
                let r = px(radius).min(b.size.height / 2.).min(b.size.width / 2.);
                let layer = |w: &mut Window, i: f32, color: Background| {
                    w.paint_quad(fill(b.inset(px(i)), color).corner_radii(r - px(i)));
                };
                layer(w, 0., rgb(0x000000).into());
                layer(
                    w,
                    2.4,
                    gradient(edge.unwrap_or(0x595959), edge.unwrap_or(0x292929)),
                );
                layer(w, 4.5, rgb(0x060606).into());
                layer(w, 5.5, gradient(0x232325, 0x151516));
            },
        )
        .size_full(),
    )
}
pub fn tab(label: &'static str) -> Div {
    row().justify_center().h(px(17.)).flex_none().child(
        row()
            .relative()
            .top(px(-13.))
            .h(px(29.))
            .px_4()
            .rounded_full()
            .border_2()
            .border_color(rgb(0x030303))
            .bg(gradient(0x363636, 0x151515))
            .child(
                text(label, 14., WHITE)
                    .font_family(DISPLAY)
                    .font_weight(FontWeight::BLACK),
            ),
    )
}
pub fn number(n: usize) -> Div {
    row()
        .flex_none()
        .size(px(23.))
        .justify_center()
        .rounded_full()
        .border_2()
        .border_color(rgb(0x3c3c3c))
        .bg(rgb(0x000000))
        .child(
            text(n.to_string(), 12., WHITE)
                .not_italic()
                .font_family(DISPLAY)
                .font_weight(FontWeight::BLACK),
        )
}
pub fn chevrons() -> Div {
    row().gap(px(1.)).children([WHITE, 0x686868].map(|color| {
        svg()
            .path("forward")
            .w(px(9.))
            .h(px(15.))
            .text_color(rgb(color))
    }))
}
fn pill(w: &mut Window, b: Bounds<Pixels>, color: u32) {
    w.paint_quad(fill(b, rgb(color)).corner_radii(b.size.height / 2.));
}
fn shell(
    b: Bounds<Pixels>,
    face: Face,
    icon: Option<Badge>,
    hit: Hitbox,
    w: &mut Window,
    cx: &App,
) {
    w.with_global_id("skin-response".into(), |id, w| {
        w.with_element_state(id, |state: Option<Response>, w| {
            let mut state = state.unwrap_or_default();
            let now = Instant::now();
            let hot = hit.is_hovered(w) && w.is_window_active();
            let selected=matches!(face,Face::Accent|Face::Yellow);
            if selected && (!state.selected || (hot&&state.hover==0.)) && appearance::motion_enabled() {
                state.shine=Some(now)
            }
            state.selected=selected;
            let target = if hot { 1. } else { 0. };
            let dt = state
                .last
                .map_or(0., |t| now.duration_since(t).as_secs_f32())
                .min(0.032);
            state.last = Some(now);
            state.hover = if appearance::motion_enabled() {
                state.hover + (target - state.hover).clamp(-dt * 8., dt * 10.)
            } else {
                target
            };
            if !hot {
                state.down.set(false)
            }
            let down = state.down.clone();
            let released = state.released.clone();
            if hot {
                w.on_mouse_event(move |e: &MouseDownEvent, phase, w, _| {
                    if phase.capture() && e.button == MouseButton::Left && hit.is_hovered(w) {
                        down.set(true);
                        released.set(None);
                        w.refresh();
                    }
                });
            }
            {
                let down = state.down.clone();
                let released = state.released.clone();
                w.on_mouse_event(move |e: &MouseUpEvent, phase, w, _| {
                    if phase.capture() && e.button == MouseButton::Left && down.replace(false) {
                        released.set(Some(Instant::now()));
                        w.refresh()
                    }
                });
            }
            let t = state.hover;
            let release = if appearance::motion_enabled() {
                state
                    .released
                    .get()
                    .map_or(1., |r| (now.duration_since(r).as_secs_f32() / 0.18).min(1.))
            } else {
                1.
            };
            if t != target || release < 1. {
                w.request_animation_frame()
            }
            let pulse = (std::f32::consts::PI * release).sin().max(0.);
            let press = state.down.get();
            let rim = if let Face::Navigation(tint) = face {
                tint
            } else if face == Face::Red || matches!(icon, Some(("trash", _))) {
                0xff5634
            } else {
                accent()
            };
            let scale = if press { 1.5 } else { -0.8 * pulse };
            if b.size.width > px(14.) && b.size.height > px(14.) {
                let mut outer = b.inset(px(scale));
                if press {
                    outer.origin.y += px(1.);
                }
                let mut shadow = outer;
                shadow.origin.y += px(1.5);
                pill(w, shadow, 0x030303);
                pill(w, outer, motion::mix(0x000000, rim, t));
                let bevel = outer.inset(px(1.8));
                let (lip, band, depth) = match face {
                    // Carry the icon color around the entire key, including at rest.
                    Face::Navigation(tint) => (
                        gradient(
                            motion::mix(tint, WHITE, 0.52),
                            motion::mix(tint, DARK, 0.56),
                        ),
                        motion::mix(tint, WHITE, t * 0.4),
                        5.,
                    ),
                    _ => (
                        gradient(motion::mix(0x4a4a4a, 0x1d1d1d, t), 0x282828),
                        motion::mix(0x313131, 0x1b1b1b, t),
                        if face == Face::Key { 3.8 } else { 4.4 },
                    ),
                };
                w.paint_quad(fill(bevel, lip).corner_radii(bevel.size.height / 2.));
                pill(w, outer.inset(px(3.)), band);
                let inner = outer.inset(px(depth));
                let shade = match face {
                    Face::Yellow => motion::mix(0xffda19, 0xffef79, t),
                    Face::Accent => motion::mix(accent(), accent_light(), t),
                    Face::Red => motion::mix(0xff8461, 0xffac8e, t),
                    _ => 0x000000,
                };
                pill(w, inner, shade);
                if matches!(face, Face::Accent | Face::Yellow | Face::Red) {
                    // Fixed printed texture, independent of hover geometry.
                    let ink = if press { 0x00000024 } else { 0x0000000c };
                    w.paint_quad(
                        fill(inner, pattern_slash(rgba(ink).into(), 2., 6.))
                            .corner_radii(inner.size.height / 2.),
                    );
                }
                if matches!(face, Face::Black | Face::Key | Face::Navigation(_)) {
                    let area = inner.inset(px(1.));
                    weave(w, area, area.size.height / 2., false);
                    if t > 0. {
                        let light = if press {
                            0xffffff34
                        } else {
                            0xffffff00 | ((t * 20. + pulse * 32.) as u32)
                        };
                        w.paint_quad(fill(area, rgba(light)).corner_radii(area.size.height / 2.));
                    }
                }
                if release < 1. && inner.size.width > inner.size.height {
                    let len = (inner.size.width - inner.size.height) * 0.32;
                    let x = inner.origin.x
                        + inner.size.height * 0.5
                        + (inner.size.width - inner.size.height - len) * release;
                    let p = point(x, inner.origin.y + px(2.));
                    w.paint_quad(
                        fill(
                            Bounds::new(p, size(len, px(2.))),
                            rgba(0xffffff00 | (pulse * 205.) as u32),
                        )
                        .corner_radii(px(1.)),
                    );
                }
                if selected && appearance::motion_enabled() && let Some(start)=state.shine {
                    let k=now.saturating_duration_since(start).as_secs_f32()/0.485;
                    if k>=1.{state.shine=None}
                    else {
                        w.request_animation_frame();
                        let width=f32::from(inner.size.width);
                        let height=f32::from(inner.size.height);
                        let sweep=(width+height+40.)*k-20.;
                        // Scanlines follow the exact rounded ends of the pill.
                        for j in 0..height as i32 {
                            let mid=height*0.5;
                            let dy=j as f32+0.5-mid;
                            let edge=mid-(mid*mid-dy*dy).max(0.).sqrt()+0.6;
                            for (start,end,alpha) in [(-14.,-10.,0x32),(-6.,6.,0x79),(6.,14.,0x31)] {
                                let left=(sweep+start-j as f32*0.57).max(edge);
                                let right=(sweep+end-j as f32*0.57).min(width-edge);
                                if right>left {
                                    w.paint_quad(fill(Bounds::new(inner.origin+point(px(left),px(j as f32)),size(px(right-left),px(1.))),rgba(0xffffff00|alpha)));
                                }
                            }
                        }
                    }
                }
                if let Some(ic) = icon {
                    badge(w, cx, outer, ic, t, pulse, press)
                }
            }
            ((), state)
        })
    });
}
pub fn control(id: impl Into<ElementId>, face: Face) -> Stateful<Div> {
    button(id, face, None)
}
pub fn command(id: impl Into<ElementId>, path: &'static str, color: u32) -> Stateful<Div> {
    button(id, Face::Black, Some((path, color)))
        .pl(px(38.))
        .pr(px(16.))
        .justify_center()
}
// Paired racing stripes used on section headings and command panels.
pub fn slashes(tint: u32) -> Div {
    row().flex_none().gap(px(2.)).children(
        [tint, motion::mix(tint, DARK, 0.46)]
            .map(|color| div().w(px(4.)).h(px(10.)).rounded(px(1.)).bg(rgb(color))),
    )
}
pub fn action(id: &'static str, path: &'static str, color: u32) -> Stateful<Div> {
    button(id, Face::Black, Some((path, color))).pl(px(39.))
}
fn button(id: impl Into<ElementId>, face: Face, icon: Option<Badge>) -> Stateful<Div> {
    row()
        .id(id)
        .relative()
        .justify_center()
        .gap(px(6.))
        .px(px(13.))
        .h(px(34.))
        .rounded_full()
        .text_size(px(14.))
        .font_family(DISPLAY)
        .font_weight(FontWeight::BLACK)
        .italic()
        .text_color(rgb(
            if matches!(face, Face::Accent | Face::Yellow | Face::Red) {
                DARK
            } else {
                WHITE
            },
        ))
        .cursor_pointer()
        .hover(|s| s.cursor_pointer())
        .active(|s| s.pt(px(2.)))
        .child(
            canvas(
                |b, w, _| w.insert_hitbox(b, HitboxBehavior::Normal),
                move |b, h, w, cx| shell(b, face, icon, h, w, cx),
            )
            .absolute()
            .inset_0(),
        )
}
