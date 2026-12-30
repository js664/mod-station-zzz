//! Mouse gestures share the existing selection, Escape and grid actions. Keep
//! IDs instead of row numbers: pinning, filtering and renames can reorder rows.
use super::*;
use std::time::{Duration, Instant};

const CAPACITY: usize = 48;

#[derive(Default)]
struct Trail {
    ids: Vec<u64>,
    cursor: usize,
}

impl Trail {
    fn visit(&mut self, id: u64) -> bool {
        if self.ids.get(self.cursor) == Some(&id) {
            return false;
        }
        self.ids.truncate(self.cursor + 1);
        if self.ids.len() == CAPACITY {
            self.ids.remove(0);
        }
        self.ids.push(id);
        self.cursor = self.ids.len() - 1;
        true
    }

    fn step(&mut self, forward: bool, available: impl Fn(u64) -> bool) -> Option<u64> {
        let mut next = self.cursor;
        loop {
            next = if forward {
                next.checked_add(1)?
            } else {
                next.checked_sub(1)?
            };
            let id = *self.ids.get(next)?;
            if available(id) {
                self.cursor = next;
                return Some(id);
            }
        }
    }
}

enum Resume {
    Editor(String),
    Listing(u64),
    Fullscreen(u64),
    Store { general: bool, query: String },
}

#[derive(Clone, Copy, PartialEq)]
enum Target {
    Gallery,
    Grid,
}

#[derive(Default)]
struct Wheel {
    last: Option<(Instant, Target)>,
    travel: f32,
}
impl Wheel {
    // One notch can represent 1, 3 or more lines on Windows. Do not equate
    // lines with steps. Accumulate small trackpad events until a deliberate
    // change, and drop momentum when changing direction or surface.
    fn consume(&mut self, target: Target, delta: ScrollDelta, now: Instant) -> Option<bool> {
        let (distance, threshold) = match delta {
            ScrollDelta::Lines(d) => (d.y, 1.0),
            ScrollDelta::Pixels(d) => (f32::from(d.y) / 42., 1.0),
        };
        if !distance.is_finite() || distance == 0. {
            return None;
        }
        if self.last.is_none_or(|(time, t)| {
            t != target || now.saturating_duration_since(time) > Duration::from_millis(210)
        }) || self.travel.signum() != distance.signum()
        {
            self.travel = 0.;
        }
        self.last = Some((now, target));
        self.travel += distance;
        if self.travel.abs() < threshold {
            return None;
        }
        self.travel = 0.;
        Some(distance > 0.)
    }
}

#[derive(Default)]
pub(super) struct State {
    trail: Trail,
    resume: Option<Resume>,
    wheel: Wheel,
}

fn next_grid(value: u16, larger: bool) -> u16 {
    let i = preferences::grid_index(value);
    let next = if larger { i + 1 } else { i.saturating_sub(1) };
    preferences::GRID_SIZES
        .get(next)
        .filter(|_| next != i)
        .map_or(value, |size| size.1)
}

impl Ui {
    // Never intercept gestures intended for a dialog, popup, search field
    // or a pending selection. Back still delegates those to the normal handler.
    fn mouse_workspace(&self) -> bool {
        !self.wardrobe.open() && !self.dropped.open() && !self.controls.radial() && !self.controls.settings && !self.downloads.closing
            && !self.delete_popup_open()
            && self.tools.power.is_none()
            && self.cover_editor.is_none()
            && !self.cover_focus
            && !self.imports.open
            && self.folders.dialog.is_none()
            && self.preset_edit.is_none()
            && !self.prefs
            && !self.app_update.open
            && !self.alerts.open
            && !self.preset_bar.is_open()
            && !self.recent_outfits.is_open()
            && self.library_flyout.is_none()
            && self.tools.menu.is_none()
            && self.tools.page.is_none()
            && !self.types.open
            && !self.sort_menu
            && !self.check.open
            && !self.storage.open
            && !self.show_queue
            && !self.picks.active
            && self.capture.is_none()
            && self.field == Field::None
            && !self.preset_locked()
    }

    pub(super) fn track_navigation(&mut self) {
        if self.shop
            || self.tools.page.is_some()
            || self.folders.editor_from_folder
            || self.team_name().is_some()
            || self.check.open
            || self.storage.open
            || self.show_queue
        {
            return;
        }
        let id = self.agent().id;
        if self.mouse.trail.visit(id) || self.expanded.is_some() {
            self.mouse.resume = None;
        }
    }

    fn mouse_character(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.track_navigation();
        let agents = &self.agents;
        let Some(id) = self
            .mouse
            .trail
            .step(forward, |id| agents.iter().any(|a| a.id == id))
        else {
            return;
        };
        if let Some(i) = agents.iter().position(|a| a.id == id) {
            self.mouse.resume = None;
            self.select(i, cx);
        }
    }

    pub(super) fn mouse_back(&mut self, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if cx.has_active_drag() {
            return;
        }
        if !self.mouse_workspace() || self.folders.editor_from_folder || self.team_name().is_some() {
            self.go_back(cx);
            return;
        }
        if let Some(id) = self.detail.as_ref().map(|m| m.id) {
            let full = self.gallery.full;
            self.go_back(cx);
            if self.detail.is_none() && self.shop {
                self.mouse.resume = Some(Resume::Listing(id));
            } else if full && !self.gallery.full {
                self.mouse.resume = Some(Resume::Fullscreen(id));
            }
        } else if self.shop {
            let general = self.general;
            let query = self.active_query.clone();
            self.go_back(cx);
            if !self.shop {
                self.mouse.resume = Some(Resume::Store { general, query });
            }
        } else if let Some(i) = self.expanded {
            let key = self.mods.get(i).map(|m| collection::key(&m.path));
            self.go_back(cx);
            if self.expanded.is_none() {
                self.mouse.resume = key.map(Resume::Editor);
            }
        } else {
            self.mouse_character(false, cx);
        }
    }

    pub(super) fn mouse_forward(&mut self, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if cx.has_active_drag() || !self.mouse_workspace() || self.folders.editor_from_folder || self.team_name().is_some() {
            return;
        }
        if let Some(m) = &self.detail {
            if !self.gallery.full
                && matches!(self.mouse.resume, Some(Resume::Fullscreen(id)) if id == m.id)
            {
                self.mouse.resume = None;
                self.gallery_key("f", cx);
            }
            return;
        }
        if self.shop {
            if let Some(Resume::Listing(id)) = self.mouse.resume
                && let Some(i) = self.results.iter().position(|m| m.id == id)
            {
                self.mouse.resume = None;
                self.details(i, cx);
            }
            return;
        }
        if self.expanded.is_some() {
            return;
        }
        match self.mouse.resume.take() {
            Some(Resume::Editor(key)) => {
                if let Some(i) = self
                    .visible_mods()
                    .into_iter()
                    .find(|&i| collection::key(&self.mods[i].path) == key)
                {
                    self.hovered = None;
                    self.outfit.dismiss();
                    self.expanded = Some(i);
                    self.shortcut_anchor = None;
                    self.confirm = false;
                    self.say("Click a shortcut to change it · Esc to return", false);
                    cx.notify();
                }
            }
            Some(Resume::Store { general, query }) => {
                self.general = general;
                self.query = query;
                self.catalog = None;
                self.discard_creator();
                self.browse(cx);
            }
            _ => self.mouse_character(true, cx),
        }
    }

    // Register before the scrolling children. A captured Ctrl+wheel event
    // must not also move the grid behind the user's pointer.
    pub(super) fn mouse_layer(&self, cx: &mut Context<Self>) -> AnyElement {
        let watch = cx.listener(|s, e: &ScrollWheelEvent, w, cx| {
            if !s.mouse_workspace() || e.alt || e.platform || e.shift || cx.has_active_drag() {
                return;
            }
            let target = if s.detail.is_some()
                && s.gallery.full
                && !e.control
                && s.gallery.photos.len() > 1
                && e.position.y < w.viewport_size().height - px(118.)
            {
                Target::Gallery
            } else if e.control && s.tools.settings.controls.mouse(4)==0
                && s.detail.is_none()
                && (s.shop || s.expanded.is_none())
                && e.position.x >= px(s.rail())
                && e.position.y >= px(preset_bar::HEIGHT)
            {
                Target::Grid
            } else {
                return;
            };
            cx.stop_propagation();
            let Some(up) = s.mouse.wheel.consume(target, e.delta, Instant::now()) else {
                return;
            };
            match target {
                Target::Grid => s.set_grid(next_grid(s.tools.settings.grid_px, up), cx),
                Target::Gallery => s.gallery_key(if up { "left" } else { "right" }, cx),
            }
        });
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                window.on_mouse_event(move |e: &ScrollWheelEvent, phase, window, cx| {
                    if phase.capture() {
                        watch(e, window, cx);
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{CAPACITY, Target, Trail, Wheel, next_grid};
    use gpui::{ScrollDelta, point, px};
    use std::time::{Duration, Instant};

    #[test]
    fn history_ignores_rerenders_and_forgets_future_after_branching() {
        let mut h = Trail::default();
        for id in [11, 12, 12, 13] {
            h.visit(id);
        }
        assert_eq!(h.ids, [11, 12, 13]);
        assert_eq!(h.step(false, |_| true), Some(12));
        assert!(!h.visit(12));
        assert_eq!(h.step(true, |_| true), Some(13));
        assert_eq!(h.step(false, |id| id != 12), Some(11));
        assert_eq!(h.step(false, |_| true), None);
        h.visit(44);
        assert_eq!(h.step(true, |_| true), None);
        assert_eq!(h.ids, [11, 44]);
        for id in 100..200 {
            h.visit(id);
        }
        assert_eq!(h.ids.len(), CAPACITY);
        assert_eq!(h.step(false, |_| true), Some(198));
    }

    #[test]
    fn zoom_clamps_to_saved_sizes_with_zero_as_medium() {
        assert_eq!(
            [126, 0, 211, 258].map(|s| next_grid(s, true)),
            [0, 211, 258, 258]
        );
        assert_eq!(
            [126, 0, 211, 258].map(|s| next_grid(s, false)),
            [126, 126, 0, 211]
        );
    }

    #[test]
    fn wheel_accumulates_only_contiguous_gestures() {
        let mut w = Wheel::default();
        let now = Instant::now();
        let pixels = |y| ScrollDelta::Pixels(point(px(0.), px(y)));
        let lines = |y| ScrollDelta::Lines(point(0., y));
        assert_eq!(w.consume(Target::Grid, lines(3.), now), Some(true));
        assert_eq!(w.consume(Target::Grid, lines(-1.), now), Some(false));
        assert_eq!(w.consume(Target::Grid, pixels(-25.), now), None);
        assert_eq!(w.consume(Target::Grid, pixels(25.), now), None);
        assert_eq!(w.consume(Target::Gallery, pixels(25.), now), None);
        let later = now + Duration::from_secs(1);
        assert_eq!(w.consume(Target::Gallery, pixels(25.), later), None);
        assert_eq!(w.consume(Target::Gallery, pixels(25.), later), Some(true));
    }
}
