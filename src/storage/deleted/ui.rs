use super::*;

const RED: u32 = 0xff634a;
const BLUE: u32 = 0x4bcaff;

fn thumb(art: Option<PathBuf>, glyph: &'static str, color: u32, side: f32) -> Div {
    row()
        .flex_none()
        .relative()
        .size(px(side))
        .justify_center()
        .child(skin::card(15., None))
        .child(
            row()
                .relative()
                .size(px(side - 10.))
                .overflow_hidden()
                .rounded(px(11.))
                .justify_center()
                .bg(rgb(DARK))
                .child(svg().path(glyph).size(px(24.)).text_color(rgb(color)))
                .when_some(art, |d, p| {
                    d.child(
                        crate::covers::artwork(p)
                            .absolute()
                            .inset_0()
                            .size_full()
                            .object_fit(ObjectFit::Cover),
                    )
                    .child(cover_corners(11., DARK))
                }),
        )
}

impl Ui {
    pub(crate) fn delete_popup_open(&self) -> bool {
        self.confirm || self.picks.review || (self.storage.open && self.storage.confirm)
    }

    pub(crate) fn keep_mod(&mut self, cx: &mut Context<Self>) {
        self.deletion.cancel_wait();
        self.confirm = false;
        self.picks.review = false;
        self.storage.confirm = false;
        self.deletion.skip = false;
        self.deletion.reviewed.clear();
        cx.notify();
    }
    pub(in crate::storage) fn confirm_mod_delete(&mut self, cx: &mut Context<Self>) {
        if !self.deletion.ready() {
            self.wait_for_reload(cx);
            return;
        }
        if self.confirm && self.deletion.archive {
            self.finish_archive(cx);
            return;
        }
        if self.storage.open && self.storage.confirm {
            let mut paths: Vec<_> = self.storage.selected.iter().cloned().collect();
            if let Some(view) = &self.storage.duplicates {
                paths.extend(view.keepers(&self.storage.rows, &self.storage.selected));
            }
            if let Err(e) = self.deletion_allowed(&paths) {
                self.storage.confirm = false;
                self.storage.issue = true;
                self.storage.note = e.to_string();
                self.preset_notice(e.to_string(), true, cx);
                cx.notify();
            } else {
                self.scan_storage(true, cx);
            }
            return;
        }
        if self.picks.review {
            self.run_picked(true, cx);
            return;
        }
        if !self.confirm {
            return;
        }
        let [entry] = self.deletion.reviewed.as_slice() else {
            self.keep_mod(cx);
            return;
        };
        let path = entry.dir.clone();
        self.confirm = false;
        self.delete_from_library(vec![path], cx);
        cx.notify();
    }
    pub(crate) fn delete_dialog(&self, cx: &mut Context<Self>) -> Div {
        if let Some((_, status)) = &self.deletion.waiting {
            return self.reload_progress(*status, cx);
        }
        if !self.confirm {
            return self.bulk_delete_dialog(cx);
        }
        let Some(entry) = self.deletion.reviewed.first() else {
            return div();
        };
        let archive = self.deletion.archive;
        let checked = self.deletion.skip;
        let name = fitted_label(cx, &entry.name, 292., 17., FontWeight::BLACK, true);
        preferences::modal().child(
            preferences::panel(424.)
                .child(row().gap_2().child(skin::slashes(RED)).child(text(
                    if archive { "Archive this mod?" } else { "Delete this mod?" },
                    24.,
                    WHITE,
                )))
                .child(
                    row()
                        .relative()
                        .h(px(84.))
                        .px_2()
                        .gap_3()
                        .child(skin::card(18., None))
                        .child(thumb(entry.cover.clone(), "shirt", WHITE, 68.))
                        .child(
                            col()
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .child(text(name, 17., WHITE).truncate())
                                .child(
                                    text(
                                        format!("{}   /   {}", entry.agent, disk(entry.size)),
                                        13.,
                                        DIM,
                                    )
                                    .truncate(),
                                ),
                        ),
                )
                .child(text(
                    if archive { "Files are kept. Restoring leaves the mod disabled." }
                    else { "Files will be permanently deleted from this PC." },
                    14.,
                    0xffb49e,
                ))
                .when(!archive, |d| d.child(
                    row()
                        .id("skip-delete")
                        .cursor_pointer()
                        .gap_2()
                        .h(px(28.))
                        .child(
                            row()
                                .size(px(21.))
                                .justify_center()
                                .rounded(px(7.))
                                .border_2()
                                .border_color(rgb(if checked { accent() } else { 0x77777b }))
                                .bg(rgb(if checked { accent() } else { DARK }))
                                .when(checked, |d| {
                                    d.child(
                                        icon("\u{e73e}").text_size(px(13.)).text_color(rgb(DARK)),
                                    )
                                }),
                        )
                        .child(text(
                            "Don’t ask again for single mods",
                            14.,
                            if checked { WHITE } else { DIM },
                        ))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.deletion.skip = !s.deletion.skip;
                            s.chime(false);
                            cx.notify()
                        })),
                ))
                .child(self.delete_actions(cx)),
        )
    }

    fn wait_for_reload(&mut self, cx: &mut Context<Self>) {
        use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
        use reload::Progress;
        if self.deletion.waiting.is_some() { return; }
        let cancel = Arc::new(AtomicBool::new(false));
        self.deletion.waiting = Some((cancel.clone(), Progress::Switch));
        cx.notify();
        cx.spawn(async move |view, cx| {
            let mut wait = cx.background_executor().spawn(async move {
                reload::Wait::new(&root())
            }).await;
            loop {
                if wait.listening() {
                    for _ in 0..15 {
                        cx.background_executor().timer(std::time::Duration::from_millis(30)).await;
                        if cancel.load(Ordering::Acquire) || wait.manual_press() { break; }
                    }
                } else {
                    cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                }
                if cancel.load(Ordering::Acquire) || view.upgrade().is_none() {
                    break;
                }
                let (next, status) = cx.background_executor().spawn(async move {
                    let status = wait.poll();
                    (wait, status)
                }).await;
                wait = next;
                let ongoing = view.update(cx, |s, cx| {
                    if !s.delete_popup_open() { return false; }
                    let Some((token, previous)) = &mut s.deletion.waiting else { return false; };
                    if !Arc::ptr_eq(token, &cancel) { return false; }
                    if status == Progress::Ready {
                        s.deletion.waiting = None;
                        s.deletion.reload_confirmed = true;
                        s.pending_reload = false;
                        s.confirm_mod_delete(cx);
                        cx.notify();
                        return false;
                    }
                    if *previous != status {
                        *previous = status;
                        cx.notify();
                    }
                    true
                });
                if !matches!(ongoing, Ok(true)) { break; }
            }
        }).detach();
    }

    fn reload_progress(&self, status: reload::Progress, cx: &mut Context<Self>) -> Div {
        use reload::Progress;
        let (heading, detail) = match status {
            Progress::Switch => ("Switch to ZZZ", "Mod Station will press F10 once when ZZZ is in front. You can leave the keyboard alone."),
            Progress::Saving => ("Waiting for ZZMI", "Reload requested. Keep ZZZ running for a few seconds. No second F10 needed."),
            Progress::Manual => ("Waiting for ZZMI", "Use your reload shortcut once in ZZZ. If confirmation never arrives, closing ZZZ also finishes this safely."),
            Progress::Exit => ("Waiting for ZZZ to close", "Mod Station could not verify a reload. Your files will stay in place until the game closes."),
            Progress::Ready => unreachable!(),
        };
        preferences::modal().child(preferences::panel(406.)
            .child(row().gap_2().child(skin::slashes(accent())).child(text(heading, 21., WHITE)))
            .child(div().text_size(px(14.)).text_color(rgb(WHITE)).child(detail))
            .child(div().text_size(px(13.)).text_color(rgb(DIM))
                .child("Files stay in place until the reload is confirmed or ZZZ exits."))
            .child(btn("cancel-safe-removal").child("Cancel and keep files")
                .on_click(cx.listener(|s, _, _, cx| s.keep_mod(cx)))))
    }

    fn delete_actions(&self, cx: &mut Context<Self>) -> Div {
        let reload = !self.deletion.ready();
        let archive = self.deletion.archive;
        row()
            .gap_3()
            .child(
                action("keep-mod", "back", BLUE)
                    .h(px(44.))
                    .flex_1()
                    .text_size(px(18.))
                    .child("Keep")
                    .on_click(cx.listener(|s, _, _, cx| s.keep_mod(cx))),
            )
            .child(
                control("delete-mod", if archive { Face::Accent } else { Face::Red })
                    .h(px(44.))
                    .flex_1()
                    .text_size(px(18.))
                    .child(svg().path(if archive { "archive" } else { "trash" }).size(px(17.)).text_color(rgb(DARK)))
                    .when(reload, |d| d.text_size(px(14.)))
                    .child(match (archive, reload) {
                        (true, true) => "Reload & archive",
                        (false, true) => "Reload & delete",
                        (true, false) => "Archive",
                        (false, false) => "Delete",
                    })
                    .on_click(cx.listener(|s, _, _, cx| s.confirm_mod_delete(cx))),
            )
    }

    fn bulk_delete_dialog(&self, cx: &mut Context<Self>) -> Div {
        let storage = self.storage.open && self.storage.confirm;
        let duplicates = storage && self.storage.duplicates.is_some();
        let (rows, ids, hidden) = if storage {
            let st = &self.storage;
            let shown = st
                .view()
                .iter()
                .filter(|&&i| st.selected.contains(&st.rows[i].dir))
                .count();
            (
                &st.rows,
                st.visible(),
                st.selected.len().saturating_sub(shown),
            )
        } else {
            let rows = &self.deletion.reviewed;
            (rows, (0..rows.len()).collect(), 0)
        };
        let count = ids.len();
        let size = ids.iter().map(|&i| rows[i].size).sum();
        let title = if duplicates {
            if count == 1 { "Delete this copy?".into() } else { format!("Delete {count} copies?") }
        } else if count == 1 {
            "Delete this mod?".into()
        } else {
            format!("Delete {count} mods?")
        };
        // Keep both actions in view and away from the original Delete button.
        let reserve = 280.;
        let height = (count as f32 * 74.).min((self.tools.height - reserve).clamp(74., 330.));
        let mut info = vec![];
        if hidden > 0 {
            info.push(format!("{hidden} outside the current filter"));
        }
        if height < count as f32 * 74. {
            info.push(format!("Scroll to see all {count}"));
        }
        let list = uniform_list(
            "delete-preview",
            count,
            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                let rows = if storage {
                    &s.storage.rows
                } else {
                    &s.deletion.reviewed
                };
                range
                    .filter_map(|i| {
                        let entry = rows.get(*ids.get(i)?)?;
                        let tint = match entry.state {
                            "Enabled" => accent(),
                            "Archived" => 0xb49bff,
                            _ => DIM,
                        };
                        let detail = if duplicates {
                            entry.dir.file_name().unwrap_or_default().to_string_lossy().into_owned()
                        } else {
                            entry.name.clone()
                        };
                        let title = fitted_label(cx, &detail, 265., 16., FontWeight::BLACK, true);
                        let clipped = title.as_ref() != detail.as_str();
                        Some(
                            row()
                                .id(("delete-preview-row", i))
                                .relative()
                                .w_full()
                                .h(px(74.))
                                .gap_2()
                                .px_2()
                                .child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .my(px(2.))
                                        .child(skin::card(17., None)),
                                )
                                .child(thumb(entry.cover.clone(), "shirt", WHITE, 56.))
                                .child(
                                    col()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .child(text(title, 16., WHITE).truncate())
                                        .child(
                                            row()
                                                .gap_2()
                                                .child(
                                                    text(entry.agent.clone(), 12.5, DIM).truncate(),
                                                )
                                                .child(text("·", 12., DIM))
                                                .child(text(entry.state, 12.5, tint).flex_none()),
                                        ),
                                )
                                .child(
                                    text(disk(entry.size), 13., WHITE)
                                        .font_weight(FontWeight::BOLD)
                                        .flex_none()
                                        .mr_2(),
                                )
                                .when(clipped, |d| {
                                    d.tooltip(move |_, cx| {
                                        cx.new(|_| polish::DetailTip(detail.clone())).into()
                                    })
                                }),
                        )
                    })
                    .collect()
            }),
        )
        .track_scroll(self.deletion.scroll.clone())
        .w_full()
        .h(px(height))
        .flex_none();
        preferences::modal().child(
            preferences::panel(460.)
                .child(
                    row()
                        .gap_2()
                        .child(skin::slashes(RED))
                        .child(text(title, 24., WHITE).flex_1().truncate())
                        .child(text(disk(size), 16., 0xffac91)),
                )
                .child(list)
                .when(!info.is_empty(), |d| {
                    d.child(
                        text(
                            info.join("   ·   "),
                            12.5,
                            if hidden > 0 { 0xffc867 } else { DIM },
                        )
                        .truncate(),
                    )
                })
                .child(text(
                    if duplicates { "Delete permanently. Each group keeps a verified copy." }
                    else { "Files will be permanently deleted from this PC." },
                    14.,
                    0xffb49e,
                ))
                .child(self.delete_actions(cx)),
        )
    }

    pub(crate) fn deletion_preferences(&self, cx: &mut Context<Self>) -> Div {
        let mut group = col().gap_2().py_2().flex_none().child(
            row()
                .gap_2()
                .child(skin::slashes(RED))
                .child(text("Deleting mods", 17., WHITE)),
        );
        let settings = &self.tools.settings;
        for (i, (title, note, on)) in [
            (
                "Confirm before deleting",
                "Single mods only. Bulk deletes still ask. Reload protection stays on.",
                !settings.skip_delete_confirmation,
            ),
            (
                "Keep mod settings",
                "Restore shortcuts and outfit options on the same download. Up to 32 KB per mod.",
                !settings.forget_deleted_settings,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            group = group.child(
                row()
                    .gap_2()
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .child(text(title, 15., WHITE).font_weight(FontWeight::BOLD))
                            .child(div().text_size(px(12.)).text_color(rgb(DIM)).child(note)),
                    )
                    .child(
                        btn(("delete-pref", i))
                            .child(if on { "On" } else { "Off" })
                            .child(self.motion.track(usize::MAX - 42 - i, on))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                let t = &mut s.tools.settings;
                                if i == 0 {
                                    t.skip_delete_confirmation = on
                                } else {
                                    t.forget_deleted_settings = on
                                }
                                if let Err(e) = t.save() {
                                    if i == 0 {
                                        t.skip_delete_confirmation = !on
                                    } else {
                                        t.forget_deleted_settings = !on
                                    }
                                    s.say(format!("Could not save setting · {e}"), true);
                                } else {
                                    s.chime(false)
                                }
                                cx.notify()
                            })),
                    ),
            );
        }
        group.child(div().h(px(1.)).bg(rgb(LINE)))
    }

    pub(crate) fn open_deleted(&mut self, cx: &mut Context<Self>) {
        let st = &mut self.storage;
        if st.busy || st.confirm {
            return;
        }
        let previous_query = st
            .deleted
            .take()
            .map(|view| view.previous_query)
            .unwrap_or_else(|| std::mem::take(&mut st.query));
        st.deleted = Some(View {
            previous_query,
            loading: true,
            ..Default::default()
        });
        st.generation = now();
        let generation = st.generation;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (rows, index, covers) = cx
                .background_executor()
                .spawn(async {
                    let rows = read(&home().join(HISTORY));
                    let covers = rows
                        .iter()
                        .flatten()
                        .filter_map(|row| {
                            let id = row.source.as_ref()?.listing.id;
                            let path = store::card_cover(id);
                            path.is_file().then_some((id, path))
                        })
                        .collect();
                    (rows, install_status::Installed::scan(), covers)
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if !s.storage.open || s.storage.generation != generation {
                    return;
                }
                let Some(v) = s.storage.deleted.as_mut() else {
                    return;
                };
                v.loading = false;
                v.installed = index;
                v.covers = covers;
                match rows {
                    Ok(rows) => v.rows = rows,
                    Err(_) => v.message = "Couldn’t read deletion history".into(),
                }
                cx.notify()
            });
        })
        .detach()
    }

    fn deleted_store(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(view) = self.storage.deleted.as_ref() else {
            return;
        };
        let Some(r) = view.rows.get(i) else { return };
        let listing = r.source.as_ref().map(|src| src.listing.clone());
        let search = r.name.clone();
        self.tools.installed = view.installed.clone();
        self.discard_creator();
        self.general = true;
        self.catalog = None;
        self.types = categories::Picker::default();
        if let Some(listing) = listing {
            self.reset_panels();
            self.shop = true;
            self.query.clear();
            self.active_query.clear();
            self.page = 1;
            self.next = false;
            self.results = vec![listing];
            self.feed = UniformListScrollHandle::new();
            self.details(0, cx)
        } else {
            self.query = search;
            self.browse(cx)
        }
    }

    fn reinstall(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(view) = self.storage.deleted.as_mut() else {
            return;
        };
        let Some(r) = view.rows.get(i) else { return };
        let Some(src) = r.source.as_ref() else { return };
        let agent = r.agent.clone();
        let listing = src.listing.clone();
        let file_id = src.file;
        if !view.checking.insert(file_id) {
            return;
        }
        view.message.clear();
        let cached = self
            .recent
            .iter()
            .find(|(j, outcome)| {
                matches!(outcome, Outcome::Installed)
                    && j.file.id == file_id
                    && j.listing.id == listing.id
                    && j.restore.is_none()
            })
            .map(|(j, _)| j.file.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let id = listing.id;
            let result = cx
                .background_executor()
                .spawn(async move {
                    if let Some(file) = cached {
                        return Ok(file);
                    }
                    store::profile_data(id)
                        .map(|p| store::archive_choices(&p))
                        .map_err(|_| "Couldn’t reach GameBanana. Try again.")?
                        .into_iter()
                        .find(|f| f.id == file_id)
                        .ok_or("File unavailable. Open the title to choose another version.")
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if let Some(v) = s.storage.deleted.as_mut() {
                    v.checking.remove(&file_id);
                }
                let result = match result {
                    Ok(file) => {
                        let j = Job {
                            agent,
                            listing,
                            file,
                            restore: None,
                            retried: false,
                            skipped: String::new(),
                            texture_base: None,
                            replace: None,
                        };
                        if s.queued(file_id) || s.add_jobs([j], cx) > 0 {
                            Ok(())
                        } else {
                            Err("Couldn’t add the file. Check Downloads.")
                        }
                    }
                    Err(e) => Err(e),
                };
                if let Err(e) = result {
                    if let Some(v) = s.storage.deleted.as_mut().filter(|_| s.storage.open) {
                        v.message = e.into()
                    } else {
                        s.say(e, true)
                    }
                }
                cx.notify()
            });
        })
        .detach()
    }

    fn deleted_row(&self, i: usize, r: &Record, v: &View, cx: &mut Context<Self>) -> AnyElement {
        let age = (now() / 1000) as u64;
        let age = match age.saturating_sub(r.time) {
            0..60 => "Just now".into(),
            n @ 60..3600 => format!("{} min ago", n / 60),
            n @ 3600..86400 => format!("{} h ago", n / 3600),
            _ => card_meta::date(r.time),
        };
        let src = r.source.as_ref();
        let art = src.and_then(|s| v.covers.get(&s.listing.id)).cloned();
        let installed = src.is_some_and(|s| {
            v.installed
                .destination(s.listing.id, s.file, &r.agent)
                .is_some_and(|a| a.eq_ignore_ascii_case(&r.agent))
        });
        let queued = src.is_some_and(|s| self.queued(s.file));
        let busy = src.is_some_and(|s| v.checking.contains(&s.file));
        let (glyph, tint, label) = if installed {
            ("folder", accent(), "Open")
        } else if queued {
            ("download", BLUE, "Queue")
        } else if busy {
            ("reload", BLUE, "Checking")
        } else if src.is_none() {
            ("banana", 0xffde13, "Search")
        } else {
            ("download", BLUE, "Reinstall")
        };
        let agent = r.agent.clone();
        let file = src.map_or(0, |s| s.file);
        let hint = if let Some(source) = src {
            format!("{}\n{}\nOpen on GameBanana", r.name, source.name)
        } else {
            format!("{}\nLocal mod · Search GameBanana", r.name)
        };
        let line = if src.is_none() {
            "Local mod".to_owned()
        } else if installed {
            "Installed".to_owned()
        } else if r.count() == 0 {
            "GameBanana".to_owned()
        } else if self.tools.settings.forget_deleted_settings {
            "Restore off".to_owned()
        } else {
            format!(
                "{} saved",
                if r.count() == 1 {
                    "1 setting".into()
                } else {
                    format!("{} settings", r.count())
                }
            )
        };
        let tile = row()
            .relative()
            .flex_none()
            .h(px(96.))
            .gap_2()
            .px_3()
            .child(skin::card(20., None))
            .child(
                row()
                    .id(("deleted-title", i))
                    .gap_3()
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .child(thumb(
                        art,
                        if src.is_some() { "banana" } else { "folder" },
                        if src.is_some() { 0xffde13 } else { BLUE },
                        72.,
                    ))
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                row()
                                    .gap_1()
                                    .child(skin::slashes(accent()))
                                    .child(
                                        text(r.agent.to_uppercase(), 11., accent())
                                            .font_weight(FontWeight::BLACK)
                                            .truncate(),
                                    )
                                    .child(text(format!("  /  {age}"), 11.5, DIM).flex_none()),
                            )
                            .child(text(polish::card_title(&r.name), 16., WHITE).truncate())
                            .child(
                                text(format!("{}   ·   {line}", disk(r.size)), 12., DIM).truncate(),
                            ),
                    )
                    .hover(|d| d.opacity(0.82))
                    .tooltip(move |_, cx| cx.new(|_| polish::DetailTip(hint.clone())).into())
                    .on_click(cx.listener(move |s, _, _, cx| s.deleted_store(i, cx))),
            )
            .child(
                skin::command(("reinstall", i), glyph, tint)
                    .child(label)
                    .when(busy, |d| d.opacity(0.6))
                    .when(!busy, |d| {
                        d.on_click(cx.listener(move |s, _, _, cx| {
                            if installed {
                                s.goto_mod(&agent, file, cx)
                            } else if queued {
                                s.open_downloads(cx)
                            } else if file == 0 {
                                s.deleted_store(i, cx)
                            } else {
                                s.reinstall(i, cx)
                            }
                        }))
                    }),
            );
        self.motion.slide_row(
            format!("deleted-{}-{}", r.key, r.time),
            i as f32 * 104.,
            tile,
        )
    }
    pub(in crate::storage) fn deleted_view(&self, v: &View, cx: &mut Context<Self>) -> AnyElement {
        let q = &self.storage.query;
        let search = q.trim().to_lowercase();
        let mut list = col()
            .id("recently-deleted")
            .gap_2()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&v.scroll);
        let mut count = 0;
        for (i, r) in v.rows.iter().enumerate() {
            if !search.is_empty()
                && !r.name.to_lowercase().contains(&search)
                && !r.agent.to_lowercase().contains(&search)
                && !r
                    .source
                    .as_ref()
                    .is_some_and(|s| s.name.to_lowercase().contains(&search))
            {
                continue;
            }
            list = list.child(self.deleted_row(i, r, v, cx));
            count += 1;
        }
        let empty = if v.loading {
            "Loading history…"
        } else if v.rows.is_empty() {
            "No deleted mods yet"
        } else {
            "No matching mods"
        };
        if count == 0 {
            list = list.child(
                col()
                    .flex_1()
                    .justify_center()
                    .items_center()
                    .gap_2()
                    .child(svg().path("trash").size(px(34.)).text_color(rgb(DIM)))
                    .child(text(empty, 18., WHITE)),
            );
        }
        let note = if !v.message.is_empty() {
            v.message.as_str()
        } else if self.tools.settings.forget_deleted_settings {
            "Keep mod settings is off. You can turn it on in Settings."
        } else {
            "Last 100 deletions. Reinstalls start disabled."
        };
        col()
            .size_full()
            .px_4()
            .pb_2()
            .gap_2()
            .child(
                row()
                    .flex_none()
                    .h(px(52.))
                    .gap_2()
                    .child(
                        action("deleted-back", "back", 0xff7926)
                            .child("Back")
                            .on_click(cx.listener(|s, _, _, cx| s.storage_back(cx))),
                    )
                    .child(text("Recently deleted", 21., WHITE).flex_1().truncate())
                    .child(skin::number(count)),
            )
            .child(
                row()
                    .flex_none()
                    .h(px(34.))
                    .rounded_full()
                    .border_2()
                    .border_color(rgb(LINE))
                    .bg(rgb(0x0b0b0c))
                    .px_3()
                    .gap_2()
                    .text_color(rgb(DIM))
                    .child(icon("\u{e721}"))
                    .child(
                        self.motion
                            .field(q, "Type a mod or character name…", !q.is_empty()),
                    )
                    .when(!q.is_empty(), |d| {
                        d.child(
                            div()
                                .id("clear-deleted-filter")
                                .cursor_pointer()
                                .child(icon("\u{e711}"))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.storage.query.clear();
                                    cx.notify()
                                })),
                        )
                    }),
            )
            .child(list)
            .child(
                row()
                    .gap_2()
                    .flex_none()
                    .h(px(26.))
                    .child(skin::slashes(if v.message.is_empty() { BLUE } else { RED }))
                    .child(
                        text(
                            note.to_owned(),
                            12.,
                            if v.message.is_empty() { DIM } else { 0xffb49e },
                        )
                        .truncate(),
                    ),
            )
            .into_any_element()
    }
}
