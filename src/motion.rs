use super::*;
use std::{collections::HashMap, time::Instant};

#[path = "typing.rs"]
pub(crate) mod typing;

#[cfg(windows)]
pub(super) fn animations_enabled() -> bool {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, value: *mut i32, flags: u32) -> i32;
    }
    let mut enabled = 1;
    // SPI_GETCLIENTAREAANIMATION writes a single Windows BOOL.
    unsafe {
        SystemParametersInfoW(0x1042, 0, &mut enabled, 0);
    }
    enabled != 0
}
#[cfg(not(windows))]
pub(super) fn animations_enabled() -> bool {
    true
}

pub(super) fn mix(a: u32, b: u32, t: f32) -> u32 {
    let channel = |shift: u32| {
        let start = ((a >> shift) & 255) as f32;
        let end = ((b >> shift) & 255) as f32;
        ((start + (end - start) * t).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

struct Tween {
    start: Instant,
    from: f32,
    to: f32,
    seconds: f32,
}
impl Tween {
    fn value(&self, now: Instant) -> f32 {
        let t = (now.duration_since(self.start).as_secs_f32() / self.seconds).min(1.);
        self.to + (self.from - self.to) * (1. - t).powi(3)
    }
}
struct HomeScroll {
    handle: ScrollHandle,
    tween: Tween,
    last_y: Pixels,
}
impl HomeScroll {
    fn advance(&mut self, now: Instant) -> bool {
        let current = self.handle.offset();
        // A wheel gesture, focus change or layout clamp took control.
        if current.y != self.last_y {
            return false;
        }
        let y = self.tween.value(now);
        self.last_y = if y.abs() < 0.01 { px(0.) } else { px(y) };
        self.handle.set_offset(point(current.x, self.last_y));
        self.last_y != px(0.)
    }
}
pub(super) struct Motion {
    pub enabled: bool,
    flow: Rc<RefCell<Flow>>,
    scroll: Option<HomeScroll>,
    now: Instant,
    nav: HashMap<usize, Tween>,
    hot: Option<usize>,
    knobs: HashMap<usize, Tween>,
    covers: HashMap<(bool, usize), Tween>,
}
impl Default for Motion {
    fn default() -> Self {
        Self {
            enabled: animations_enabled(),
            flow: Default::default(),
            scroll: None,
            now: Instant::now(),
            nav: HashMap::new(),
            hot: None,
            knobs: HashMap::new(),
            covers: HashMap::new(),
        }
    }
}
impl Motion {
    pub fn clear(&mut self) {
        self.knobs.clear();
        self.covers.clear();
    }
    pub fn tick(&mut self, window: &Window) {
        self.now = Instant::now();
        let mut f = self.flow.borrow_mut();
        let last = f.frame;
        f.items.retain(|_, p| p.frame == last);
        f.frame += 1;
        drop(f);
        if let Some(scroll) = &mut self.scroll {
            if scroll.advance(self.now) {
                window.request_animation_frame()
            } else {
                self.scroll = None
            }
        }
        let live = |t: &Tween| self.now.duration_since(t.start).as_secs_f32() < t.seconds;
        self.knobs.retain(|_, t| live(t));
        self.covers.retain(|_, t| live(t));
        self.nav.retain(|_, t| live(t));
        if !self.nav.is_empty()
            || !self.knobs.is_empty()
            || !self.covers.is_empty()
        {
            window.request_animation_frame();
        }
    }
    fn transition<K: std::hash::Hash + Eq>(
        map: &mut HashMap<K, Tween>,
        key: K,
        on: bool,
        seconds: f32,
    ) {
        let now = Instant::now();
        let to = if on { 1. } else { 0. };
        let from = map.get(&key).map_or(1. - to, |t| t.value(now));
        map.insert(
            key,
            Tween {
                start: now,
                from,
                to,
                seconds,
            },
        );
    }
    pub fn point_at(&mut self, i: usize, on: bool) {
        if on {
            self.hot = Some(i)
        } else if self.hot == Some(i) {
            self.hot = None
        }
        if self.enabled {
            Self::transition(&mut self.nav, i, on, 0.16)
        }
    }
    pub fn nav_level(&self, i: usize) -> f32 {
        self.nav
            .get(&i)
            .map_or((self.hot == Some(i)) as u8 as f32, |t| t.value(self.now))
    }
    pub fn flip(&mut self, index: usize, on: bool) {
        if self.enabled {
            Self::transition(&mut self.knobs, index, on, 0.33)
        }
    }
    pub fn hover(&mut self, shop: bool, index: usize, on: bool) {
        if self.enabled {
            Self::transition(&mut self.covers, (shop, index), on, 0.185)
        }
    }
    pub fn cover_level(&self, shop: bool, index: usize, on: bool) -> f32 {
        self.covers
            .get(&(shop, index))
            .map_or(on as u8 as f32, |t| t.value(self.now))
    }
    pub fn level(&self, index: usize, on: bool) -> f32 {
        self.knobs
            .get(&index)
            .map_or(on as u8 as f32, |t| t.value(self.now))
    }
    pub fn track(&self, index: usize, on: bool) -> Div {
        let t = self.level(index, on);
        // A brief, damped overshoot belongs only to the thumb, not the tint.
        let kick = self.knobs.get(&index).map_or(0., |k| {
            let progress = (self.now.duration_since(k.start).as_secs_f32() / k.seconds).min(1.);
            // Damped step with zero endpoint error. Only the thumb overshoots.
            let z=13. * progress;
            let response=1.-(-0.54*z).exp()*(z.cos()+0.54*z.sin());
            let eased=1.-(1.-progress).powi(3);
            (k.to-k.from)*16.*(response-eased)*(1.-progress.powi(3))
        });
        let stretch = 5. * (1. - (2. * t - 1.).abs());
        row()
            .relative()
            .flex_none()
            .w(px(38.))
            .h(px(22.))
            .rounded_full()
            .bg(rgb(mix(0x555556, accent(), t)))
            .child(div().absolute().left(px(6.)).right(px(6.)).top(px(1.)).h(px(2.)).bg(rgba(0xffffff46)).rounded_full())
            .child(
                div()
                    .absolute()
                    .left(px((3. + 16. * t + kick - stretch / 2.).clamp(0.,22.-stretch)))
                    .top(px(3.))
                    .w(px(16. + stretch))
                    .h(px(16.))
                    .rounded_full()
                    .bg(rgb(mix(0xfafafa, DARK, t)))
                    .shadow_sm(),
            )
    }
}
#[cfg(test)]
mod tests {
    use super::{DEFAULT_ACCENT, Duration, Instant, LINE, Tween, mix};
    #[test]
    fn reversible_controls() {
        let start = Instant::now();
        let t = Tween {
            start,
            from: 0.,
            to: 1.,
            seconds: 0.2,
        };
        assert_eq!(t.value(start), 0.);
        let mid = t.value(start + Duration::from_millis(70));
        assert!(mid > 0. && mid < 1.);
        let back = Tween {
            start,
            from: mid,
            to: 0.,
            seconds: 0.2,
        };
        assert_eq!(back.value(start), mid);
        assert_eq!(back.value(start + Duration::from_secs(1)), 0.);
        assert_eq!(mix(LINE, DEFAULT_ACCENT, 1.), DEFAULT_ACCENT);
    }
}

// Remember layout positions by item identity, independent of list indices.
// Apply the same offset to paint and hit testing, without changing flex layout.
use std::{cell::RefCell, rc::Rc};
#[derive(Default)]
struct Flow {
    items: HashMap<String, Placement>,
    frame: u64,
}
struct Placement {
    target: Point<Pixels>,
    start: Instant,
    from: Point<Pixels>,
    frame: u64,
}
impl Placement {
    fn delta(&self, now: Instant) -> Point<Pixels> {
        let t = (now.duration_since(self.start).as_secs_f32() / 0.29).min(1.);
        let rest = (1. - t).powi(3) * (1. + 2.35 * t);
        point(self.from.x * rest, self.from.y * rest)
    }
    fn move_to(&mut self, pos: Point<Pixels>, now: Instant) -> Point<Pixels> {
        let change = self.target - pos;
        // The child's own entrance animation and pixel rounding can move its
        // layout a few pixels per frame. Don't chase it with a second tween.
        if change.x.abs() > px(7.) || change.y.abs() > px(7.) {
            let offset = self.target + self.delta(now) - pos;
            self.from = point(
                offset.x.clamp(px(-550.), px(550.)),
                offset.y.clamp(px(-430.), px(430.)),
            );
            self.start = now;
        }
        self.target = pos;
        self.delta(now)
    }
}
pub(super) struct Slide {
    flow: Rc<RefCell<Flow>>,
    key: String,
    now: Instant,
    row: Option<f32>,
    child: AnyElement,
}
impl Motion {
    pub fn slide(&self, key: String, child: impl IntoElement) -> AnyElement {
        self.slide_at(key, None, child)
    }
    // The library animates as one unit. Track existing cards for reorders
    // without giving each newly mounted card its own entrance animation.
    pub fn reorder_only(&self, key: String, child: impl IntoElement) -> AnyElement {
        self.slide_at(key, Some(0.), child)
    }
    pub fn slide_row(&self, key: String, row: f32, child: impl IntoElement) -> AnyElement {
        self.slide_at(key, Some(row), child)
    }
    fn slide_at(&self, key: String, row: Option<f32>, child: impl IntoElement) -> AnyElement {
        let child = child.into_any_element();
        if !self.enabled {
            return child;
        }
        Slide {
            flow: self.flow.clone(),
            key,
            now: self.now,
            row,
            child,
        }
        .into_any_element()
    }
    pub fn scroll_home(&mut self, handle: &ScrollHandle) {
        let offset = handle.offset();
        let y: f32 = offset.y.into();
        if self.enabled && y < -1. {
            self.scroll = Some(HomeScroll {
                handle: handle.clone(),
                last_y: offset.y,
                tween: Tween {
                    start: Instant::now(),
                    seconds: 0.28,
                    from: y,
                    to: 0.,
                },
            });
        } else {
            self.scroll = None;
            handle.set_offset(point(offset.x, px(0.)))
        }
    }
}
impl IntoElement for Slide {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}
impl Element for Slide {
    type RequestLayoutState = ();
    type PrepaintState = Point<Pixels>;
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        w: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(w, cx), ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        b: Bounds<Pixels>,
        _: &mut (),
        w: &mut Window,
        cx: &mut App,
    ) -> Point<Pixels> {
        // Uniform lists position each row with prepaint_at, so restore its logical Y.
        let pos = b.origin - w.element_offset() + point(px(0.), px(self.row.unwrap_or_default()));
        let offset = {
            let mut f = self.flow.borrow_mut();
            let frame = f.frame;
            // Duplicate download attempts and names can share a key. Give
            // each occurrence its own placement to avoid an endless tween.
            let mut key = std::mem::take(&mut self.key);
            while f.items.get(&key).is_some_and(|p| p.frame == frame) {
                key.push('\0');
            }
            let p = f.items.entry(key).or_insert_with(|| Placement {
                target: pos,
                frame,
                start: self.now,
                from: if frame <= 1 || self.row.is_some() {
                    Point::default()
                } else {
                    point(px(-12.), px(5.))
                },
            });
            p.frame = frame;
            p.move_to(pos, self.now)
        };
        if offset != Point::default() {
            w.request_animation_frame()
        }
        w.with_element_offset(offset, |w| self.child.prepaint(w, cx));
        offset
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        offset: &mut Point<Pixels>,
        w: &mut Window,
        cx: &mut App,
    ) {
        w.with_element_offset(*offset, |w| self.child.paint(w, cx))
    }
}
#[cfg(test)]
mod flow_tests {
    use super::{Duration, HomeScroll, Instant, Placement, ScrollHandle, Tween, point, px};
    #[test]
    fn scrolling_by_hand_interrupts_return_to_top() {
        let now = Instant::now();
        let h = ScrollHandle::new();
        h.set_offset(point(px(-2.), px(-220.)));
        let mut scroll = HomeScroll {
            handle: h.clone(),
            last_y: h.offset().y,
            tween: Tween {
                start: now,
                seconds: 0.28,
                from: -220.,
                to: 0.,
            },
        };
        assert!(scroll.advance(now + Duration::from_millis(50)));
        assert!(h.offset().y > px(-220.));
        let manual = point(px(-2.), px(-135.));
        h.set_offset(manual);
        assert!(!scroll.advance(now + Duration::from_millis(100)));
        assert_eq!(h.offset(), manual);
    }
    #[test]
    fn moving_again_starts_at_visible_position() {
        let now = Instant::now();
        let a = point(px(30.), px(120.));
        let b = point(px(240.), px(0.));
        let mut p = Placement {
            target: a,
            frame: 1,
            start: now,
            from: Default::default(),
        };
        assert_eq!(b + p.move_to(b, now), a);
        let mid = now + Duration::from_millis(100);
        let at = b + p.delta(mid);
        assert!(at.x > a.x && at.x < b.x);
        assert_eq!(a + p.move_to(a, mid), at);
        assert_eq!(
            p.delta(mid + Duration::from_millis(300)),
            Default::default()
        );
    }
}
