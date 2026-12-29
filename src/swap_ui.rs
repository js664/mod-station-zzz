use super::*;
#[path = "creator_credits.rs"]
mod credits;

#[derive(Default)]
struct Notices {
    last: Option<(u64, u64, bool)>,
    running: bool,
    count: usize,
    dormant: usize,
    error: Option<String>,
}

#[derive(Default)]
pub(super) struct Swaps {
    notices: Notices,
    epoch: Option<(u64, bool)>,
    running: bool,
    summary: Option<repair::reserve::Summary>,
    error: Option<String>,
}

impl Swaps {
    pub fn covers(&self, path: &std::path::Path) -> bool {
        self.error.is_none()
            && self
                .summary
                .as_ref()
                .is_some_and(|s| s.outfits.contains(&collection::key(path)))
    }
}
impl Ui {
    fn sync_creator_credits(&mut self, cx: &mut Context<Self>) {
        let on = self.tools.settings.hide_creator_credits;
        let key = if on {
            (self.tools.index_epoch, collection::folder_revision(), true)
        } else {
            (0, 0, false)
        };
        let state = &mut self.swaps.notices;
        if state.running
            || state.last == Some(key)
            || self.check.busy
            || self.outfit.busy
            || self.storage.deleting
            || self.tools.bulk.stop.is_some()
            || self.imports.busy()
        {
            return;
        }
        state.last = Some(key);
        state.running = true;
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { credits::sync(&root(), on).map_err(|e| e.to_string()) })
                .await;
            let _ = view.update(cx, |s, cx| {
                let state = &mut s.swaps.notices;
                state.running = false;
                match result {
                    Ok((count, dormant, changed)) => {
                        state.error = None;
                        state.count = count;
                        state.dormant = dormant;
                        s.pending_reload |= changed;
                    }
                    Err(error) => state.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn creator_credit_options(&self, cx: &mut Context<Self>) -> Div {
        let on = self.tools.settings.hide_creator_credits;
        let state = &self.swaps.notices;
        let hint = if let Some(error) = &state.error {
            format!("Could not change creator notices · {error}")
        } else if state.running {
            "Checking the whole library…".into()
        } else if on {
            match (state.count, state.dormant) {
                (0, 0) => "No active credit scripts. New mods are checked automatically.".into(),
                (0, n) => format!("No active popups · {n} credit scripts covered when enabled."),
                (n, d) => format!("{n} active · {d} disabled · Press F10 in ZZZ to apply."),
            }
        } else {
            "Hide “Created by” and “Made by” popups in ZZZ. Press F10 after changes.".into()
        };
        row()
            .gap_2()
            .flex_none()
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        text("Hide creator popups in all mods", 15., WHITE)
                            .font_weight(FontWeight::BOLD),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(rgb(if state.error.is_some() { 0xffad81 } else { DIM }))
                            .child(hint),
                    ),
            )
            .when(state.error.is_some(), |d| {
                d.child(
                    btn("credits-retry")
                        .child("Retry")
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.swaps.notices.last = None;
                            cx.notify();
                        })),
                )
            })
            .child(
                btn("credits-toggle")
                    .child(if on { "On" } else { "Off" })
                    .child(self.motion.track(usize::MAX - 10, on))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if let Err(e) = s
                            .tools
                            .settings
                            .try_edit(|next| next.hide_creator_credits = !on)
                        {
                            s.swaps.notices.error = Some(format!("Settings not saved · {e}"));
                        } else {
                            s.swaps.notices.error = None;
                            s.swaps.notices.last = None;
                            s.motion.flip(usize::MAX - 10, !on);
                        }
                        cx.notify()
                    })),
            )
    }

    pub(super) fn sync_swaps(&mut self, cx: &mut Context<Self>) {
        self.sync_creator_credits(cx);
        let enabled = !self.tools.settings.disable_swap_reserve;
        let key = (self.tools.index_epoch, enabled);
        if self.swaps.running
            || self.swaps.epoch == Some(key)
            || self.check.busy
            || self.storage.deleting
            || self.tools.bulk.stop.is_some()
            || self.imports.busy()
        {
            return;
        }
        self.swaps.running = true;
        self.swaps.epoch = Some(key);
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let base = root();
                    if !base.is_dir() {
                        return Ok(repair::reserve::Summary::default());
                    }
                    repair::reserve::sync(&base, enabled).map_err(|e| e.to_string())
                })
                .await;
            let _ = view.update(cx, |s, cx| {
                s.swaps.running = false;
                match result {
                    Ok(stats) => {
                        if stats.changed {
                            s.pending_reload = true;
                        }
                        s.swaps.summary = Some(stats);
                        s.swaps.error = None;
                    }
                    Err(e) => {
                        s.swaps.error = Some(e);
                    }
                }
                cx.notify()
            });
        })
        .detach();
    }

    pub(super) fn swap_options(&self, cx: &mut Context<Self>) -> Div {
        let on = !self.tools.settings.disable_swap_reserve;
        let detail = if let Some(error) = self.swaps.error.as_ref() {
            format!("Could not update protection · {error}")
        } else if self.swaps.running || self.swaps.summary.is_none() {
            "Checking installed mesh sizes…".to_string()
        } else if !on {
            "Reserve space for larger outfits before you switch.".to_string()
        } else {
            let info = self.swaps.summary.as_ref().unwrap();
            if info.checked == 0 {
                "Applies automatically when you install compatible outfits.".into()
            } else {
                let mut note = format!("{} meshes across {} mods", info.meshes, info.outfits.len());
                if info.skipped > 0 {
                    note.push_str(&format!(" · {} unverified", info.skipped));
                }
                note.push_str(". Press F10 and reload the area once after adding a larger outfit.");
                note
            }
        };
        row()
            .gap_2()
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(text("F10 swap protection", 15., WHITE).font_weight(FontWeight::BOLD))
                    .child(text(
                        detail,
                        12.,
                        if self.swaps.error.is_some() {
                            0xffad81
                        } else {
                            DIM
                        },
                    )),
            )
            .when(self.swaps.error.is_some(), |d| {
                d.child(
                    btn("refresh-swaps")
                        .child("Retry")
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.swaps.epoch = None;
                            cx.notify();
                        })),
                )
            })
            .child(
                btn("swaps-toggle")
                    .child(if on { "On" } else { "Off" })
                    .child(self.motion.track(usize::MAX - 9, on))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if let Err(e) = s.tools.settings.try_edit(|next| {
                            next.disable_swap_reserve = on;
                        }) {
                            s.swaps.error = Some(format!("Settings not saved · {e}"));
                        } else {
                            s.motion.flip(usize::MAX - 9, !on);
                            s.swaps.epoch = None;
                        }
                        cx.notify();
                    })),
            )
    }
}
