//! Short, event-driven effects. Nothing loops when the library is idle.
use super::*;
use std::{cell::Cell, rc::Rc, time::Instant};
#[derive(Default)]
struct Counter {
    from: f32,
    to: usize,
    at: Option<Instant>,
}
impl Counter {
    fn number(&self, now: Instant) -> f32 {
        let d = self.to as f32;
        self.at.map_or(d, |at| {
            let t = (now.saturating_duration_since(at).as_secs_f32() / 0.32).min(1.);
            d + (self.from - d) * (1. - t).powi(3)
        })
    }
    fn tick(&mut self, n: usize, animate: bool, now: Instant) -> bool {
        if n != self.to {
            self.from = self.number(now);
            self.to = n;
            self.at = Some(now)
        }
        if !animate
            || self
                .at
                .is_some_and(|a| now.saturating_duration_since(a) >= Duration::from_millis(330))
        {
            self.at = None
        }
        self.at.is_some()
    }
}
pub(super) type Rect = Rc<Cell<Option<Bounds<Pixels>>>>;
struct Flight {
    from: Bounds<Pixels>,
    to: Rect,
    i: usize,
    picture: std::path::PathBuf,
    at: Instant,
}
#[derive(Default)]
pub(super) struct State {
    boot: Option<Instant>,
    intro: f32,
    flight: Option<Flight>,
    totals: [Counter; 3],
    character: Option<u64>,
}
impl State {
    pub(super) fn count(&self, id: usize) -> String {
        self.totals[id].number(Instant::now()).round().to_string()
    }
    pub(super) fn dismiss_intro(&mut self) {
        self.intro = 1.;
        self.boot = Some(Instant::now() - Duration::from_secs(2))
    }
    pub(super) fn start_cover(
        &mut self,
        source: &Rect,
        i: usize,
        path: Option<std::path::PathBuf>,
    ) {
        if let (Some(from), Some(picture)) = (source.get(), path) {
            self.flight = Some(Flight {
                from,
                to: Default::default(),
                i,
                picture,
                at: Instant::now(),
            });
        }
    }
    pub(super) fn target(&self, i: usize) -> Option<Rect> {
        self.flight
            .as_ref()
            .filter(|f| f.i == i)
            .map(|f| f.to.clone())
    }
}
pub(super) fn measure(cell: Rect) -> impl IntoElement {
    canvas(move |b, _, _| cell.set(Some(b)), |_, _, _, _| {})
        .absolute()
        .inset_0()
}
impl Ui {
    pub(super) fn tick_effects(&mut self, w: &mut Window) {
        let now = Instant::now();
        let enabled = self.motion.enabled;
        let id = self.agent().id;
        let f = &mut self.effects;
        let start = *f.boot.get_or_insert(now);
        f.intro = if enabled {
            (now.duration_since(start).as_secs_f32() / 0.62).min(1.)
        } else {
            f.boot = Some(now - Duration::from_secs(2));
            1.
        };
        if f.character.replace(id) != Some(id) {
            f.totals[0] = Counter::default()
        }
        let mut live = f.intro < 1.;
        for (c, n) in f.totals.iter_mut().zip([
            self.mods.len(),
            self.waiting.len() + usize::from(self.active.is_some()),
            self.tools.scan.offers.len(),
        ]) {
            live |= c.tick(n, enabled, now)
        }
        if let Some(a) = &f.flight {
            if !enabled
                || self.expanded != Some(a.i)
                || self.shop
                || self.cover_focus
                || a.at.elapsed() >= Duration::from_millis(309)
            {
                f.flight = None
            } else {
                live = true
            }
        }
        if live {
            w.request_animation_frame()
        }
    }
    pub(super) fn moving_cover(&self) -> Option<Div> {
        let f = self.effects.flight.as_ref()?;
        let t = (f.at.elapsed().as_secs_f32() / 0.295).min(1.);
        let k = 1. - (1. - t).powi(3) * (1. + 2. * t);
        let b = f.to.get().unwrap_or(f.from);
        let a = f.from;
        let side = f32::from(a.size.width + (b.size.width - a.size.width) * k);
        let x = a.origin.x + (b.origin.x - a.origin.x) * k;
        let y =
            a.origin.y + (b.origin.y - a.origin.y) * k - px(15. * (std::f32::consts::PI * t).sin());
        Some(
            div()
                .absolute()
                .left(x)
                .top(y)
                .size(px(side))
                .rounded(px(11.))
                .shadow_lg()
                .child(cover_art(f.picture.clone(), side))
                .child(cover_corners(11., DARK))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(11.))
                        .border_2()
                        .border_color(rgb(motion::mix(accent(), DARK, k))),
                ),
        )
    }
    pub(super) fn character_art(&self) -> Option<Div> {
        let opacity = self.tools.settings.artwork.unwrap_or(12).min(40);
        if opacity == 0
            || self.is_other()
            || self.shop
            || self.show_queue
            || self.storage.open
            || self.check.open
            || self.tools.page.is_some()
        {
            return None;
        }
        let image = portrait::cached_path(self.agent().id, true)?;
        let side = ((self.width - self.rail()) * 0.88)
            .min(self.tools.height * 1.16)
            .max(340.);
        Some(
            div().absolute().inset_0().overflow_hidden().child(
                div()
                    .absolute()
                    .right(px(-side * 0.08))
                    .bottom(px(-side * 0.16))
                    .size(px(side))
                    .overflow_hidden()
                    .child(
                        img(image)
                            .size_full()
                            .object_fit(ObjectFit::Cover)
                            .opacity(opacity as f32 / 100.),
                    )
                    .child(div().absolute().inset_0().bg(linear_gradient(
                        90.,
                        linear_color_stop(rgba(0x161617cc), 0.),
                        linear_color_stop(rgba(0x12121300), 0.56),
                    )))
                    .child(div().absolute().inset_0().bg(linear_gradient(
                        180.,
                        linear_color_stop(rgba(0x161617cc), 0.),
                        linear_color_stop(rgba(0x12121300), 0.33),
                    ))),
            ),
        )
    }
    pub(super) fn art_controls(&self, cx: &mut Context<Self>) -> Div {
        let mut line = row().gap_1().child(
            text("Character art", 14., WHITE)
                .font_weight(FontWeight::BOLD)
                .w(px(123.)),
        );
        for (i, (caption, n)) in [("Off", 0), ("12%", 12), ("24%", 24), ("40%", 40)]
            .into_iter()
            .enumerate()
        {
            line = line.child(
                control(
                    ("art-opacity", i),
                    if self.tools.settings.artwork.unwrap_or(12) == n {
                        Face::Accent
                    } else {
                        Face::Black
                    },
                )
                .flex_1()
                .child(caption)
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.tools.settings.artwork = Some(n);
                    s.save_tools();
                    s.chime(false);
                    cx.notify()
                })),
            )
        }
        line
    }
    pub(super) fn startup(&self) -> Option<Div> {
        let t = self.effects.intro;
        if t >= 1. {
            return None;
        }
        let roll = (t / 0.61).min(1.);
        let glide = (1. - roll).powi(3);
        let exit = ((t - 0.64) / 0.36).clamp(0., 1.).powi(2);
        let tint = accent();
        let mut screen = col()
            .absolute()
            .inset_0()
            .justify_center()
            .items_center()
            .overflow_hidden()
            .bg(rgb(0x101011))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(pattern_slash(rgba(0xffffff07).into(), 12., 30.)),
            );
        for (i, c) in [0x232326, 0x303034, tint].into_iter().enumerate() {
            screen = screen.child(
                div()
                    .absolute()
                    .left(px(-self.width * glide * (1. + i as f32 * 0.26)))
                    .right(px(self.width * (0.6 + i as f32 * 0.045)))
                    .h(px(6.))
                    .top(px(self.tools.height / 2. + 60. + i as f32 * 9.))
                    .bg(rgb(c)),
            )
        }
        Some(
            screen
                .left(px(-exit * self.width))
                .right(px(exit * self.width))
                .child(
                    row()
                        .relative()
                        .left(px(glide * 85.))
                        .gap_3()
                        .child(svg().path("logo").size(px(104.)).text_color(rgb(tint)))
                        .child(
                            col()
                                .child(text("Mod Station", 39., WHITE).line_height(px(46.)))
                                .child(text("FOR ZZZ", 18., tint).line_height(px(23.))),
                        ),
                )
                .child(
                    div().absolute().bottom(px(24.)).right(px(24.)).child(
                        text(format!("v{}", env!("CARGO_PKG_VERSION")), 14., DIM)
                            .font_weight(FontWeight::BOLD),
                    ),
                )
                .child(
                    div()
                        .absolute()
                        .right_0()
                        .top_0()
                        .bottom_0()
                        .w(px(7.))
                        .bg(rgb(tint)),
                ),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::{Counter, Duration, Instant};
    #[test]
    fn animation_retargets_without_jumping() {
        let mut c = Counter::default();
        let now = Instant::now();
        assert!(c.tick(50, true, now));
        let next = now + Duration::from_millis(90);
        let before = c.number(next);
        assert!(before > 0. && before < 50.);
        c.tick(3, true, next);
        assert!((before - c.number(next)).abs() < 0.001);
        assert!(!c.tick(8, false, next));
        assert_eq!(c.number(next), 8.)
    }
}
