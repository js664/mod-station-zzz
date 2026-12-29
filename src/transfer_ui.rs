use super::*;
use crate::{
    BG, DARK, DIM, Face, LINE, PANEL, WHITE, accent, btn, col, control, icon, manager, polish,
    preferences, preset_edit, primary, row, size_label, store::Rating, text,
};
use gpui::div;
use gpui::{Context, Div, FontWeight, PathPromptOptions, Stateful, prelude::*, px, relative, rgb};
use std::time::Duration;

#[derive(Default)]
pub(crate) struct Panel {
    pub(crate) open: bool,
    mode: Mode,
    working: Option<Meter>,
    operation: &'static str,
    review: Option<Review>,
    contents: bool,
    warning: String,
    result: String,
    saved: Option<PathBuf>,
    confirm_stop: bool,
}
impl Panel {
    pub(crate) fn busy(&self) -> bool {
        self.working.is_some()
    }
    pub(crate) fn cancel_worker(&self) {
        if let Some(task) = &self.working {
            task.cancel.store(true, Ordering::Release)
        }
    }
}
enum Finished {
    Review(Review),
    Written(PathBuf, Stats),
    Applied(apply::Applied),
}
fn bytes(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.2} GB", n as f64 / 1e9)
    } else {
        size_label(n)
    }
}
fn option(id: &'static str, on: bool, label: &'static str) -> Stateful<Div> {
    row()
        .id(id)
        .flex_none()
        .gap_2()
        .cursor_pointer()
        .child(
            row()
                .size(px(19.))
                .rounded(px(6.))
                .justify_center()
                .bg(rgb(if on { accent() } else { DARK }))
                .border_1()
                .border_color(rgb(if on { accent() } else { LINE }))
                .when(on, |d| {
                    d.child(icon("\u{e73e}").text_color(rgb(DARK)).text_size(px(11.)))
                }),
        )
        .child(text(label, 13., WHITE).font_weight(FontWeight::BOLD))
}
impl Ui {
    fn batch_left(&self) -> usize {
        self.active
            .iter()
            .chain(&self.waiting)
            .filter(|j| j.restore.is_some())
            .count()
    }
    pub(crate) fn transfer_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let full = self.layout_width() >= 834.;
        btn("library-config")
            .px_2()
            .text_size(px(13.))
            .child(icon("\u{e8ab}"))
            .text_color(rgb(accent()))
            .when(full, |v| v.child("Transfer"))
            .when(!full, |v| v.size(px(34.)).px_0())
            .tooltip(|_, cx| {
                cx.new(|_| polish::Tip("Export or import your library and settings"))
                    .into()
            })
            .on_click(cx.listener(|s, _, _, cx| s.open_transfer(cx)))
    }
    pub(crate) fn open_transfer(&mut self, cx: &mut Context<Self>) {
        if self.preset_locked() {
            return;
        }
        self.prefs = false;
        self.tools.typing = false;
        self.field = crate::Field::None;
        self.preset_bar.close();
        self.imports = Panel {
            open: true,
            ..Panel::default()
        };
        cx.notify()
    }
    pub(crate) fn close_transfer(&mut self, cx: &mut Context<Self>) {
        if self.imports.contents {
            self.imports.contents = false;
        } else if !self.imports.busy() {
            self.imports = Panel::default();
        }
        cx.notify()
    }
    fn transfer_work(
        &mut self,
        label: &'static str,
        work: impl FnOnce(&Meter) -> Result<Finished> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.imports.busy() {
            return;
        }
        let meter = Meter::default();
        self.imports.working = Some(meter.clone());
        self.imports.operation = label;
        self.imports.warning.clear();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(125))
                    .await;
                if !this
                    .update(cx, |s, cx| {
                        if !s.imports.busy() {
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { work(&meter) })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.finish_transfer(result, cx);
                cx.notify()
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_transfer(&mut self, result: Result<Finished>, cx: &mut Context<Self>) {
        self.imports.working = None;
        match result {
            Err(e) => self.imports.warning = format!("{e:#}"),
            Ok(Finished::Review(mut review)) => {
                if let Some(batch) = &self.downloads.batch
                    && let Err(e) = review.batch.resume_options(batch)
                {
                    self.imports.warning = e.to_string();
                    return;
                }
                self.imports.review = Some(review);
            }
            Ok(Finished::Written(path, stats)) => {
                let summary = if stats.linked == 0 {
                    "All mod files are included. You can restore this backup offline.".to_owned()
                } else {
                    format!(
                        "GameBanana downloads · {} ({}).\nIncluded · {} and settings ({} before compression).",
                        counted(stats.linked, "mod"),
                        bytes(stats.remote),
                        counted(stats.mods - stats.linked, "local mod"),
                        bytes(stats.payload)
                    )
                };
                self.imports.result = format!(
                    "Saved {} and {} in {}.\n{summary}",
                    counted(stats.mods, "mod"),
                    counted(stats.shortcuts, "shortcut"),
                    bytes(stats.length)
                );
                self.imports.saved = Some(path);
            }
            Ok(Finished::Applied(done)) => {
                self.tools.settings = done.settings;
                self.downloads.batch = None;
                if !self.persist_queue() {
                    self.imports.warning =
                        "Settings saved. Retry saving the queue in Downloads.".into();
                }
                self.undo = None;
                self.refresh();
                preset_edit::remember(&self.tools.settings);
                self.tools.note = done.message.clone();
                if self.tools.page == Some(manager::Page::Presets) {
                    self.reload_preset_preview(cx);
                }
                self.say(
                    if done.changed {
                        "Library imported · Press F10 in ZZZ"
                    } else {
                        "Library settings imported"
                    },
                    false,
                );
                self.imports.review = None;
                self.imports.result = format!(
                    "{}\n{}Backups are saved locally.",
                    done.message,
                    if done.changed {
                        "Press F10 in ZZZ. "
                    } else {
                        ""
                    }
                );
                self.imports.saved = Some(done.backup);
            }
        }
    }

    fn choose_export(&mut self, cx: &mut Context<Self>) {
        let dir = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(home);
        let mode = self.imports.mode;
        let suggested = format!(
            "Mod Station {} {}.mstation",
            if mode == Mode::Offline {
                "Backup"
            } else {
                "Transfer"
            },
            now() / 1000
        );
        let prompt = cx.prompt_for_new_path(&dir, Some(&suggested));
        cx.spawn(async move |this, cx| {
            let chosen = prompt.await;
            let _ = this.update(cx, |s, cx| {
                let mut path = match chosen {
                    Ok(Ok(Some(path))) => path,
                    Ok(Ok(None)) => return,
                    _ => {
                        s.imports.warning = "Could not open Save As".into();
                        cx.notify();
                        return;
                    }
                };
                if !path
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("mstation"))
                {
                    let mut name = path.into_os_string();
                    name.push(".mstation");
                    path = name.into();
                }
                if !s.imports.open {
                    return;
                }
                let settings = s.tools.settings.clone();
                let rating = match s.rating {
                    Rating::All => "all",
                    Rating::Hide => "hide",
                    Rating::Only => "only",
                }
                .to_owned();
                s.transfer_work(
                    "Saving library",
                    move |meter| {
                        let stats = export(&path, mode, settings, rating, meter)?;
                        Ok(Finished::Written(path, stats))
                    },
                    cx,
                )
            });
        })
        .detach()
    }
    fn choose_transfer(&mut self, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open a .mstation file".into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = prompt.await;
            let _ = this.update(cx, |s, cx| match chosen {
                Ok(Ok(Some(paths))) if s.imports.open => {
                    if let Some(path) = paths.into_iter().next() {
                        s.transfer_work(
                            "Checking mods and file versions",
                            move |meter| Ok(Finished::Review(inspect(&path, meter)?)),
                            cx,
                        );
                    }
                }
                Ok(Ok(_)) => (),
                _ => {
                    s.imports.warning = "Could not open the file picker".into();
                    cx.notify();
                }
            });
        })
        .detach()
    }
    fn begin_import(&mut self, cx: &mut Context<Self>) {
        if self.tools.settings.wardrobe.paused.is_some() {
            self.imports.warning = "Restore paused NSFW outfits before importing a full library.".into();
            cx.notify();
            return
        }
        let Some(review) = self.imports.review.as_ref() else {
            return;
        };
        if self.batch_left() > 0 || self.downloads.lock.is_none() {
            self.imports.warning = if self.batch_left() > 0 {
                "Finish the current import first.".into()
            } else if self.downloads.handoff {
                "Reconnecting to your download queue. Try importing again in a moment.".into()
            } else {
                "Check the Downloads page before importing.".into()
            };
            cx.notify();
            return;
        }
        if review
            .jobs
            .iter()
            .any(|j| j.file.id != 0 && self.queued(j.file.id))
        {
            self.imports.warning =
                "A file is already queued. Let it finish, then check the import again.".into();
            cx.notify();
            return;
        }
        if !root().is_dir()
            && let Err(e) = fs::create_dir(root())
        {
            self.imports.warning = format!("Cannot open the ZZMI Mods folder · {e}");
            cx.notify();
            return;
        }
        if review.jobs.is_empty() && (self.active.is_some() || !self.waiting.is_empty()) {
            self.imports.warning =
                "Finish queued downloads before applying settings to existing mods.".into();
            cx.notify();
            return;
        }
        let previous = self.downloads.batch.replace(review.batch.clone());
        let count = review.jobs.len();
        let jobs = review.jobs.clone();
        let before = self.waiting.len();
        self.waiting.extend(jobs);
        if !self.persist_queue() {
            self.waiting.truncate(before);
            self.downloads.batch = previous;
            self.imports.warning = self.downloads.message.clone();
            cx.notify();
            return;
        }
        self.imports.review = None;
        if count > 0 {
            self.start_next(cx);
            self.imports = Default::default();
            self.open_downloads(cx);
        } else if self.active.is_none() && self.waiting.is_empty() {
            self.apply_import(cx)
        }
        cx.notify()
    }
    fn apply_import(&mut self, cx: &mut Context<Self>) {
        if self.active.is_some() || !self.waiting.is_empty() || self.preset_locked() {
            return;
        }
        let Some(batch) = self.downloads.batch.clone() else {
            return;
        };
        let settings = self.tools.settings.clone();
        self.transfer_work(
            "Applying settings",
            move |meter| Ok(Finished::Applied(apply::run(settings, batch, meter)?)),
            cx,
        )
    }
    pub(crate) fn complete_import_job(
        &mut self,
        i: usize,
        job: &Job,
        outcome: Outcome,
        cx: &mut Context<Self>,
    ) {
        if let Some(batch) = &mut self.downloads.batch {
            match outcome {
                Outcome::Installed => {
                    batch.failures.remove(&i);
                    if job.file.id > 0 {
                        self.tools
                            .installed
                            .add(job.listing.id, job.file.id, &job.agent);
                    }
                }
                Outcome::Cancelled => {
                    batch
                        .failures
                        .insert(i, format!("{} · Cancelled", job.listing.name));
                }
                Outcome::Failed(e) => {
                    batch
                        .failures
                        .insert(i, format!("{} · {e}", job.listing.name));
                }
            }
        }
        if self.waiting.is_empty() {
            self.downloads.paused = false;
        }
        if self.downloads.batch.is_some() && self.batch_left() == 0 {
            self.refresh();
            self.filter_installed(cx);
            self.chime(true);
            self.preset_notice(
                "Import ready · Review settings in Downloads".into(),
                false,
                cx,
            );
        }
        if self.persist_queue() {
            self.start_next(cx)
        }
        cx.notify();
    }
    fn stop_import(&mut self, cx: &mut Context<Self>) {
        if !self.imports.confirm_stop {
            self.imports.confirm_stop = true;
            cx.notify();
            return;
        }
        if self.active.as_ref().is_some_and(|j| j.restore.is_some()) {
            if let Some(t) = &self.transfer
                && !t.cancelled()
                && !t.cancel()
            {
                self.imports.warning =
                    "Finishing the current file. Stop again when it completes.".into();
                cx.notify();
                return;
            }
        }
        let before = self.waiting.clone();
        let batch = self.downloads.batch.take();
        self.waiting.retain(|job| job.restore.is_none());
        if self.waiting.is_empty() {
            self.downloads.paused = false;
        }
        if !self.persist_queue() {
            self.waiting = before;
            self.downloads.batch = batch;
            self.imports.warning = self.downloads.message.clone();
            cx.notify();
            return;
        }
        for item in before.iter().filter(|j| j.restore.is_some()) {
            download::discard(&item.file)
        }
        self.downloads.first_bytes = self.waiting.front().map_or(0, |j| download::saved(&j.file));
        self.refresh();
        self.imports = Default::default();
        self.say("Import stopped · Completed mods kept disabled", false);
        cx.notify()
    }
    pub(crate) fn import_strip(&self, cx: &mut Context<Self>) -> Div {
        let Some(batch) = &self.downloads.batch else {
            return div();
        };
        let left = self.batch_left();
        let skipped = batch.failures.len();
        let done = batch.total.saturating_sub(left + skipped);
        let line = if left == 0 {
            "Review settings to finish"
        } else {
            "Installing disabled copies"
        };
        row()
            .flex_none()
            .p_3()
            .gap_2()
            .rounded(px(14.))
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(accent()))
            .child(icon("\u{e8ab}").text_color(rgb(accent())))
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        text(
                            format!("Library import  ·  {done} / {}", batch.total),
                            16.,
                            WHITE,
                        )
                        .truncate(),
                    )
                    .child(
                        text(
                            if skipped == 0 {
                                line.to_owned()
                            } else {
                                format!("{line}   ·   {skipped} skipped")
                            },
                            12.,
                            DIM,
                        )
                        .truncate(),
                    )
                    .when(left > 0, |d| {
                        d.child(
                            div()
                                .mt(px(6.))
                                .h(px(4.))
                                .w_full()
                                .rounded_full()
                                .bg(rgb(DARK))
                                .child(div().h_full().rounded_full().bg(rgb(accent())).w(
                                    relative((done + skipped) as f32 / batch.total.max(1) as f32),
                                )),
                        )
                    }),
            )
            .child(
                control(
                    "review-import",
                    if left == 0 { Face::Accent } else { Face::Black },
                )
                .child(if left == 0 { "Review" } else { "Details" })
                .on_click(cx.listener(|s, _, _, cx| s.open_transfer(cx))),
            )
    }
    fn transfer_contents(&self, review: &Review, width: f32, cx: &mut Context<Self>) -> Div {
        let count = review.entries.len();
        let h = (self.tools.height - 168.)
            .clamp(124., 434.)
            .min(62. * count as f32);
        let list = gpui::uniform_list(
            "transfer-manifest",
            count,
            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                let mut rows = Vec::new();
                if let Some(review) = &s.imports.review {
                    for i in range {
                        let Some(entry) = review.entries.get(i) else {
                            continue;
                        };
                        let warning = review.batch.failures.get(&i);
                        let tint = match entry.kind {
                            "GameBanana" => 0xffd549,
                            "Installed" => 0x7de6bd,
                            "Skipped" => 0xff9967,
                            _ => 0x92cafa,
                        };
                        let detail = match warning {
                            Some(reason) => reason.clone(),
                            None => format!(
                                "{}   ·   {}   ·   {}   ·   {}",
                                entry.agent,
                                if entry.enabled { "On" } else { "Off" },
                                counted(entry.keys, "shortcut"),
                                bytes(entry.bytes)
                            ),
                        };
                        let hint = format!("{}\n{detail}", entry.title);
                        rows.push(
                            col().w_full().h(px(62.)).child(
                                row()
                                    .id(("transfer-entry", i))
                                    .w_full()
                                    .h(px(56.))
                                    .px_3()
                                    .gap_3()
                                    .rounded(px(11.))
                                    .bg(rgb(PANEL))
                                    .child(text((i + 1).to_string(), 12., DIM).w(px(23.)))
                                    .child(
                                        col()
                                            .flex_1()
                                            .min_w_0()
                                            .child(
                                                text(
                                                    crate::fitted_label(
                                                        cx,
                                                        &entry.title,
                                                        width - 214.,
                                                        14.,
                                                        FontWeight::BOLD,
                                                        false,
                                                    ),
                                                    14.,
                                                    WHITE,
                                                )
                                                .font_weight(FontWeight::BOLD)
                                                .truncate(),
                                            )
                                            .child(
                                                text(
                                                    detail,
                                                    12.,
                                                    if warning.is_some() { tint } else { DIM },
                                                )
                                                .truncate(),
                                            ),
                                    )
                                    .child(
                                        text(entry.kind, 12., tint)
                                            .font_weight(FontWeight::BOLD)
                                            .flex_none(),
                                    )
                                    .tooltip(move |_, cx| {
                                        cx.new(|_| polish::DetailTip(hint.clone())).into()
                                    }),
                            ),
                        );
                    }
                }
                rows
            }),
        )
        .w_full()
        .h(px(h))
        .flex_none();
        preferences::modal().child(
            preferences::panel(width)
                .gap_3()
                .child(
                    row()
                        .gap_2()
                        .child(
                            btn("return-manifest")
                                .child(icon("\u{e72b}"))
                                .child("Back")
                                .on_click(cx.listener(|s, _, _, cx| s.close_transfer(cx))),
                        )
                        .child(text("Package contents", 19., WHITE).font_weight(FontWeight::BLACK))
                        .child(div().flex_1())
                        .child(
                            text(counted(count, "mod"), 13., accent())
                                .font_weight(FontWeight::BOLD),
                        ),
                )
                .child(list)
                .child(text(
                    "Each row shows the saved state and installed size.",
                    12.,
                    DIM,
                )),
        )
    }
    pub(crate) fn transfer_view(&self, cx: &mut Context<Self>) -> Div {
        let p = &self.imports;
        let width = (self.width - 44.).min(646.);
        let active = self.downloads.batch.as_ref();
        if p.contents
            && let Some(r) = &p.review
        {
            return self.transfer_contents(r, width, cx);
        }
        let working = p.working.is_some();
        let title = if working {
            p.operation
        } else if !p.result.is_empty() {
            "Transfer complete"
        } else if p.review.is_some() {
            "Review import"
        } else if active.is_some() {
            "Library import"
        } else {
            "Library transfer"
        };
        let mut panel = preferences::panel(width)
            .max_h(px(self.tools.height - 24.))
            .gap_3()
            .child(
                row()
                    .gap_2()
                    .flex_none()
                    .child(
                        row()
                            .size(px(32.))
                            .rounded_full()
                            .bg(rgb(accent()))
                            .text_color(rgb(DARK))
                            .justify_center()
                            .child(icon("\u{e8ab}")),
                    )
                    .child(text(title, 21., WHITE).flex_1().truncate())
                    .when(!working, |d| {
                        d.child(
                            btn("transfer-close")
                                .child(if p.result.is_empty() { "Close" } else { "Done" })
                                .on_click(cx.listener(|s, _, _, cx| s.close_transfer(cx))),
                        )
                    }),
            );
        let mut body = col()
            .id("transfer-body")
            .min_h_0()
            .overflow_y_scroll()
            .gap_3();
        let mut buttons = row().gap_2().flex_none();
        if let Some(task) = &p.working {
            let progress = task.progress();
            body = body.child(
                col()
                    .gap_2()
                    .rounded(px(11.))
                    .p_3()
                    .bg(rgb(PANEL))
                    .child(text(
                        if task.total.load(Ordering::Relaxed) == 0 {
                            "Checking files…".into()
                        } else {
                            format!("{:.0}% complete", progress * 100.)
                        },
                        14.,
                        WHITE,
                    ))
                    .child(
                        div().rounded_full().bg(rgb(LINE)).h(px(6.)).child(
                            div()
                                .h_full()
                                .rounded_full()
                                .bg(rgb(accent()))
                                .w(relative(progress)),
                        ),
                    ),
            );
            buttons = buttons.child(div().flex_1()).child(
                btn("cancel-copy")
                    .child(if task.cancel.load(Ordering::Acquire) {
                        "Stopping…"
                    } else {
                        "Cancel"
                    })
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.imports.cancel_worker();
                        cx.notify()
                    })),
            );
        } else if !p.result.is_empty() {
            body = body.child(div().text_size(px(14.)).child(p.result.clone()));
            if let Some(path) = p.saved.clone() {
                let show = path.clone();
                body = body.child(text(path.display().to_string(), 12., DIM).truncate());
                buttons = buttons.child(div().flex_1()).child(
                    primary("show-export")
                        .child("Show in Explorer")
                        .on_click(cx.listener(move |_, _, _, cx| cx.reveal_path(&show))),
                );
            }
        } else if let Some(batch) = p.review.as_ref().map(|r| &r.batch).or(active) {
            let review = p.review.as_ref();
            let skipped = batch.failures.len();
            let left = self.batch_left();
            let available = batch.total.saturating_sub(skipped);
            let name = batch
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            body = body.child(
                row()
                    .gap_3()
                    .flex_none()
                    .child(text(name, 13., DIM).flex_1().min_w_0().truncate())
                    .when(review.is_some(), |d| {
                        d.child(
                            btn("show-manifest")
                                .child(icon("\u{e8fd}"))
                                .child(format!("View {}", counted(batch.total, "mod")))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.imports.contents = true;
                                    cx.notify()
                                })),
                        )
                    }),
            );
            if let Some(r) = review {
                let line = if r.jobs.is_empty() {
                    format!("{} already installed", counted(r.existing, "mod"))
                } else if r.jobs.len() == r.local {
                    format!(
                        "{} included   ·   {} installed   ·   No downloads needed",
                        r.local, r.existing
                    )
                } else {
                    format!(
                        "{} from GameBanana ({})   ·   {} included   ·   {} installed",
                        r.jobs.len() - r.local,
                        bytes(r.queued_size),
                        r.local,
                        r.existing
                    )
                };
                body = body.child(
                    col()
                        .flex_none()
                        .gap_1()
                        .p_3()
                        .rounded(px(12.))
                        .bg(rgb(PANEL))
                        .child(text(line, 14., WHITE).font_weight(FontWeight::BOLD))
                        .child(text(
                            format!(
                                "{} enabled   ·   {}   ·   {}   ·   {}",
                                r.enabled,
                                counted(r.controls, "shortcut"),
                                counted(r.presets, "preset"),
                                counted(r.bookmarks, "bookmark")
                            ),
                            13.,
                            DIM,
                        ))
                        .child(text(
                            if r.jobs.is_empty() {
                                "No new folders required".to_owned()
                            } else {
                                format!("Allow about {} for new mod folders", bytes(r.disk))
                            },
                            12.,
                            DIM,
                        )),
                );
            } else {
                body = body.child(
                    text(
                        format!(
                            "{} of {} ready   ·   {left} queued   ·   {skipped} skipped",
                            available.saturating_sub(left),
                            batch.total
                        ),
                        16.,
                        WHITE,
                    )
                    .flex_none(),
                );
            }
            if skipped > 0 {
                let mut errors = col()
                    .id("import-errors")
                    .overflow_y_scroll()
                    .gap_1()
                    .p_2()
                    .max_h(px(92.))
                    .flex_none()
                    .bg(rgb(BG))
                    .rounded(px(9.));
                for (id, why) in &batch.failures {
                    errors = errors.child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(0xffbf94))
                            .child(format!("{}. {why}", id + 1)),
                    );
                }
                body = body.child(errors);
            }
            if review.is_some() {
                body = body.child(
                    col()
                        .flex_none()
                        .gap_2()
                        .child(
                            option(
                                "keep-enabled",
                                batch.activate,
                                "Restore enabled and disabled states",
                            )
                            .on_click(cx.listener(|s, _, _, cx| {
                                if let Some(r) = &mut s.imports.review {
                                    r.batch.activate = !r.batch.activate
                                }
                                cx.notify()
                            })),
                        )
                        .child(
                            option(
                                "keep-shortcuts",
                                batch.shortcuts,
                                "Update matching shortcuts on existing mods",
                            )
                            .on_click(cx.listener(|s, _, _, cx| {
                                if let Some(r) = &mut s.imports.review {
                                    r.batch.shortcuts = !r.batch.shortcuts
                                }
                                cx.notify()
                            })),
                        )
                        .child(
                            option(
                                "keep-preferences",
                                batch.preferences,
                                "Bring over appearance and sidebar settings",
                            )
                            .on_click(cx.listener(|s, _, _, cx| {
                                if let Some(r) = &mut s.imports.review {
                                    r.batch.preferences = !r.batch.preferences
                                }
                                cx.notify()
                            })),
                        ),
                );
                body=body.child(div().text_size(px(12.5)).text_color(rgb(DIM)).child(
                    if review.is_some_and(|r| r.jobs.is_empty()) {
                        "Existing folders stay in place. Mod Station backs up settings and any shortcuts it changes."
                    }else{
                        "Only import files you trust. New mods start disabled. Keep this package in place until you apply the settings."
                    }
                ));
                buttons = buttons
                    .child(
                        btn("review-back")
                            .child("Back")
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.imports.review = None;
                                s.imports.warning.clear();
                                cx.notify()
                            })),
                    )
                    .child(div().flex_1())
                    .when(available > 0, |v| {
                        v.child(
                            primary("start-import")
                                .child(if review.unwrap().jobs.is_empty() {
                                    "Apply settings".to_owned()
                                } else {
                                    format!("Queue {}", counted(review.unwrap().jobs.len(), "mod"))
                                })
                                .on_click(cx.listener(|s, _, _, cx| s.begin_import(cx))),
                        )
                    });
            } else {
                if p.confirm_stop {
                    body=body.child(div().text_size(px(13.)).text_color(rgb(0xffbf94)).child("Stop this import? Mods that finished installing stay in the library. Your settings will stay as they are."));
                } else if left > 0 {
                    body=body.child(div().text_size(px(13.)).text_color(rgb(DIM)).child("The Downloads queue can pause or resume this import. Keep the transfer file in place. Review your settings when all files are ready."));
                } else {
                    let states = if batch.activate {
                        "Restore on/off states"
                    } else {
                        "Keep new mods disabled"
                    };
                    let keys = if batch.shortcuts {
                        "Update matching keys"
                    } else {
                        "Keep existing keys"
                    };
                    body=body.child(div().text_size(px(13.)).text_color(rgb(WHITE)).child(format!("{states}   ·   {keys}")))
                        .child(div().text_size(px(13.)).text_color(rgb(DIM)).child("Applying merges folders, presets, bookmarks and favorites. Mods outside this package stay untouched. Mod Station saves a backup before editing existing shortcuts."));
                    if self.active.is_some() || !self.waiting.is_empty() {
                        body = body.child(text(
                            "Finish other downloads before applying settings.",
                            13.,
                            0xffbf94,
                        ));
                    }
                }
                buttons = buttons
                    .child(
                        control(
                            "stop-import",
                            if p.confirm_stop {
                                Face::Red
                            } else {
                                Face::Black
                            },
                        )
                        .child(if p.confirm_stop {
                            "Confirm stop"
                        } else {
                            "Stop import"
                        })
                        .on_click(cx.listener(|s, _, _, cx| s.stop_import(cx))),
                    )
                    .child(div().flex_1());
                if !p.confirm_stop && left == 0 {
                    let path = batch.path.clone();
                    let in_place = path.is_file();
                    buttons = buttons
                        .when(!in_place, |v| {
                            v.child(
                                btn("find-transfer")
                                    .child("Locate file")
                                    .on_click(cx.listener(|s, _, _, cx| s.choose_transfer(cx))),
                            )
                        })
                        .when(skipped > 0 && in_place, |v| {
                            v.child(btn("retry-import").child("Retry skipped").on_click(
                                cx.listener(move |s, _, _, cx| {
                                    let path = path.clone();
                                    s.transfer_work(
                                        "Checking skipped files",
                                        move |meter| Ok(Finished::Review(inspect(&path, meter)?)),
                                        cx,
                                    );
                                }),
                            ))
                        })
                        .when(
                            in_place
                                && available > 0
                                && self.active.is_none()
                                && self.waiting.is_empty(),
                            |v| {
                                v.child(
                                    primary("apply-import")
                                        .child(if skipped > 0 {
                                            "Apply available"
                                        } else {
                                            "Apply settings"
                                        })
                                        .on_click(cx.listener(|s, _, _, cx| s.apply_import(cx))),
                                )
                            },
                        );
                }
            }
        } else {
            body=body.child(div().text_size(px(14.)).text_color(rgb(DIM))
                .child("Move your library, shortcuts, presets, bookmarks and favorites to another PC. Choose how to include mod files."));
            for (id, mode, name, desc) in [
                (
                    "with-queue",
                    Mode::Transfer,
                    "Transfer",
                    "Queue exact GameBanana versions. Include local mods, unavailable files and your INIs in the package.",
                ),
                (
                    "with-all",
                    Mode::Offline,
                    "Offline backup",
                    "Include every installed mod file, including disabled outfits, custom textures and repairs. No downloads needed.",
                ),
            ] {
                let on = p.mode == mode;
                body = body.child(
                    row()
                        .id(id)
                        .flex_none()
                        .p_3()
                        .gap_3()
                        .rounded(px(13.))
                        .bg(rgb(if on { PANEL } else { BG }))
                        .border_2()
                        .border_color(rgb(if on { accent() } else { LINE }))
                        .cursor_pointer()
                        .hover(|v| v.border_color(rgb(WHITE)))
                        .child(
                            row()
                                .size(px(27.))
                                .rounded_full()
                                .bg(rgb(if on { accent() } else { DARK }))
                                .text_color(rgb(if on { DARK } else { WHITE }))
                                .justify_center()
                                .child(icon(if on {
                                    "\u{e73e}"
                                } else if mode == Mode::Transfer {
                                    "\u{e896}"
                                } else {
                                    "\u{eda2}"
                                })),
                        )
                        .child(
                            col()
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .child(text(name, 16., if on { accent() } else { WHITE }))
                                .child(div().text_size(px(13.)).text_color(rgb(DIM)).child(desc)),
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.imports.mode = mode;
                            cx.notify()
                        })),
                );
            }
            body=body.child(div().text_size(px(12.5)).text_color(rgb(DIM)).child("For personal backups. Packages can include mod files and local settings. Import lets you review the contents before installing."));
            buttons = buttons
                .child(
                    btn("pick-import")
                        .child(icon("\u{e8b7}"))
                        .child("Import file")
                        .on_click(cx.listener(|s, _, _, cx| s.choose_transfer(cx))),
                )
                .child(div().flex_1())
                .child(
                    primary("create-export")
                        .child(icon("\u{e74e}"))
                        .child("Export library")
                        .on_click(cx.listener(|s, _, _, cx| s.choose_export(cx))),
                );
        }
        panel = panel.child(body);
        if !p.warning.is_empty() {
            panel = panel.child(
                div()
                    .id("transfer-error")
                    .max_h(px(66.))
                    .flex_none()
                    .overflow_y_scroll()
                    .text_color(rgb(0xffac89))
                    .text_size(px(13.))
                    .child(p.warning.clone()),
            );
        }
        preferences::modal().child(panel.child(buttons))
    }
}
