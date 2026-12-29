//! Page motion is driven by actual navigation, never by loading or reordering
//! cards. The sidebar, the preset strip and scroll containers stay mounted.
use super::*;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq)]
enum Route {
    Library(usize),
    Mod(usize, usize),
    Store(Option<usize>, bool, bool),
    Listing(u64),
    Tools(manager::Page),
    Queue,
    Storage,
    Repair,
}

impl Route {
    fn depth(self) -> u8 {
        match self {
            Self::Library(_) => 0,
            Self::Mod(..) | Self::Store(..) | Self::Queue | Self::Storage | Self::Tools(_) => 1,
            Self::Listing(_) | Self::Repair => 2,
        }
    }

    fn direction(self, previous: Self) -> f32 {
        match (previous, self) {
            (Self::Library(old), Self::Library(new)) => {
                if old > new {
                    -1.
                } else {
                    1.
                }
            }
            _ if self.depth() < previous.depth() => -1.,
            _ => 1.,
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    last: Option<Route>,
    start: Option<Instant>,
    sign: f32,
    progress: f32,
}

impl State {
    fn update(&mut self, route: Route, animate: bool, now: Instant) {
        if let Some(old) = self.last.replace(route)
            && route != old
        {
            self.start = Some(now);
            self.sign = route.direction(old);
        }
        if !animate {
            self.start = None;
        }
        self.progress = self.start.map_or(1., |start| {
            (now.saturating_duration_since(start).as_secs_f32() / 0.245).min(1.)
        });
        if self.progress >= 1. {
            self.start = None;
        }
    }
    fn offset(&self) -> f32 {
        let t = self.progress;
        self.sign * 16. * (1. - t).powi(3) * (1. + 1.8 * t)
    }
}

impl Ui {
    pub(super) fn tick_workspace(&mut self, window: &Window) {
        let route = if let Some(page) = self.tools.page {
            Route::Tools(page)
        } else if self.check.open {
            Route::Repair
        } else if self.storage.open {
            Route::Storage
        } else if self.show_queue {
            Route::Queue
        } else if let Some(m) = &self.detail {
            Route::Listing(m.id)
        } else if self.shop {
            Route::Store(
                (!self.general).then_some(self.selected),
                self.catalog.is_some(),
                self.creator.is_some(),
            )
        } else if let Some(m) = self.expanded {
            Route::Mod(self.selected, m)
        } else {
            Route::Library(self.selected)
        };
        self.fx.update(route, self.motion.enabled, Instant::now());
        if self.fx.start.is_some() {
            window.request_animation_frame();
        }
    }

    pub(super) fn workspace_content(&self, view: impl IntoElement) -> Div {
        let t = self.fx.progress;
        let reverse = self.fx.sign < 0.;
        let offset = self.fx.offset();
        col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .relative()
            .overflow_hidden()
            .child(
                col()
                    .relative()
                    .left(px(offset))
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(view),
            )
            .when(t < 1., |d| {
                d.child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, w, _| {
                            let len = f32::from(bounds.size.width);
                            // A short split highlight runs along the existing header seam.
                            let front = 1. - (1. - t).powi(2);
                            let back = t * t;
                            let x = if reverse { 1. - front } else { back };
                            let width = (front - back) * len;
                            if width < 4. {
                                return;
                            }
                            let pos = bounds.origin + point(px(x * len), px(0.));
                            let b = Bounds::new(pos, size(px(width), px(2.)));
                            w.paint_quad(fill(b, rgb(accent())).corner_radii(px(1.)));
                            let tip = width.min(23.);
                            let head = if reverse {
                                pos
                            } else {
                                pos + point(px(width - tip), px(0.))
                            };
                            w.paint_quad(
                                fill(Bounds::new(head, size(px(tip), px(2.))), rgb(WHITE))
                                    .corner_radii(px(1.)),
                            );
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(2.)),
                )
            })
    }

    pub(super) fn active_link(&self) -> Option<usize> {
        if self.tools.page.is_some() {
            (self.tools.page != Some(manager::Page::Folders)).then_some(3)
        } else if self.storage.open {
            Some(2)
        } else if self.show_queue {
            Some(1)
        } else if self.general {
            Some(0)
        } else {
            None
        }
    }

    pub(super) fn selection_light(&self, vertical: bool) -> AnyElement {
        let bead = div()
            .absolute()
            .rounded_full()
            .bg(rgb(accent()))
            .when(vertical, |d| {
                d.left(px(-7.)).top(px(9.)).w(px(4.)).h(px(19.))
            })
            .when(!vertical, |d| {
                d.bottom(px(-4.))
                    .left(relative(0.28))
                    .w(relative(0.44))
                    .h(px(3.))
            });
        self.motion.reorder_only(
            if vertical {
                "active-agent".into()
            } else {
                "active-tool".into()
            },
            bead,
        )
    }
}

// One animated element per loading surface. The stagger is sampled together
// and stops entirely when Windows or app preferences disable motion.
pub(super) fn chase(id: impl Into<ElementId>, width: f32, color: u32, animate: bool) -> AnyElement {
    let ticks = move |d: Div, t: f32| {
        let count = (width / 8.).floor().max(3.) as usize;
        let phase = t * (count + 5) as f32 - 2.;
        d.children((0..count).map(|i| {
            let light = if animate {
                (1. - ((i as f32 - phase) / 3.6).abs()).max(0.)
            } else {
                0.65
            };
            div()
                .flex_1()
                .h(px(7.))
                .rounded(px(1.5))
                .bg(rgb(motion::mix(0x363639, color, light)))
        }))
    };
    let strip = row().w(px(width)).h(px(10.)).gap(px(2.)).flex_none();
    if animate {
        strip
            .with_animation(
                id,
                Animation::new(Duration::from_millis(940)).repeat(),
                move |d, t| ticks(d, t),
            )
            .into_any_element()
    } else {
        ticks(strip, 0.).into_any_element()
    }
}

pub(super) fn loading(
    id: &'static str,
    glyph: &'static str,
    title: &'static str,
    tint: u32,
    animate: bool,
) -> Div {
    let emblem = row()
        .size(px(66.))
        .flex_none()
        .relative()
        .justify_center()
        .rounded_full()
        .bg(rgb(DARK))
        .border_2()
        .border_color(rgb(0x505054))
        .child(
            row()
                .size(px(50.))
                .justify_center()
                .rounded_full()
                .bg(rgb(tint))
                .child(svg().path(glyph).size(px(30.)).text_color(rgb(DARK))),
        );
    col()
        .items_center()
        .justify_center()
        .gap_2()
        .min_h_0()
        .flex_1()
        .child(emblem)
        .child(text(title, 21., WHITE))
        .child(chase(id, 138., tint, animate))
}

#[cfg(test)]
mod tests {
    use super::{Duration, Instant, Route, State};
    #[test]
    fn navigation_only_animates_once_and_respects_reduced_motion() {
        let mut state = State::default();
        let now = Instant::now();
        state.update(Route::Library(1), true, now);
        assert_eq!(state.offset(), 0.);
        state.update(Route::Mod(1, 2), true, now);
        assert!(state.offset() > 0.);
        state.update(Route::Mod(1, 2), true, now + Duration::from_millis(120));
        assert!(state.offset() > 0. && state.offset() < 10.);
        state.update(Route::Library(1), true, now + Duration::from_millis(150));
        assert!(state.offset() < 0.);
        state.update(Route::Storage, false, now + Duration::from_millis(180));
        assert!(state.start.is_none());
        assert_eq!(state.offset(), 0.);
        state.update(Route::Storage, true, now + Duration::from_millis(210));
        assert!(state.start.is_none());
    }
}
