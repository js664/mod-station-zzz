//! Library-only projection of the durable queue. No placeholder directories or
//! synthetic Items: installed-mod indices still address the real files.
use super::*;

#[derive(Clone, Copy)]
pub(super) enum Slot<'a> {
    Installed(usize),
    Incoming(&'a Job, Option<usize>),
}

// Merge in library order, leaving pinned mods at the front. During a refresh
// the commit may already be visible on disk before the worker reports Done.
fn reserve<'a>(
    agent: &str,
    mods: &[Item],
    settings: &collection::Settings,
    jobs: impl Iterator<Item = (&'a Job, Option<usize>)>,
) -> Vec<Slot<'a>> {
    let mut slots: Vec<_> = (0..mods.len()).map(Slot::Installed).collect();
    let mut additions = Vec::new();
    for (job, waiting) in jobs.filter(|(job, _)| job.agent.eq_ignore_ascii_case(agent)) {
        if job.file.id != 0 && mods.iter().any(|m| m.file_id == job.file.id) {
            continue;
        }
        let slot = Slot::Incoming(job, waiting);
        if let Some(src) = &job.replace {
            // An update occupies the previous version's slot, including pins.
            if let Some(i) = mods
                .iter()
                .position(|m| collection::key(&m.path) == src.key)
            {
                slots[i] = slot;
            }
        } else {
            additions.push(((job.listing.name.to_lowercase(), job.file.id), slot));
        }
    }
    if additions.is_empty() {
        return slots;
    }
    additions.sort_by(|a, b| a.0.cmp(&b.0));
    let mut result = Vec::with_capacity(slots.len() + additions.len());
    let mut pending = additions.into_iter().peekable();
    for (m, slot) in mods.iter().zip(slots) {
        if !settings.favorites.contains(&collection::key(&m.path)) {
            while let Some((_, entry)) = pending
                .next_if(|((name, id), _)| (name.as_str(), *id) < (m.sort_name.as_str(), m.file_id))
            {
                result.push(entry);
            }
        }
        result.push(slot);
    }
    result.extend(pending.map(|(_, slot)| slot));
    result
}

fn phase(
    status: &str,
    progress: f32,
    paused: bool,
    waiting: Option<usize>,
    finishing: bool,
) -> &'static str {
    if waiting.is_some() {
        if paused { "Paused" } else { "Queued" }
    } else if finishing {
        if paused { "Pausing" } else { "Cancelling" }
    } else if status.starts_with("Unpacking") || status.starts_with("Finishing") {
        "Installing"
    } else if status.starts_with("Restoring") {
        "Restoring"
    } else if status.contains("Retrying") {
        "Retrying"
    } else if status.contains("Waiting for") {
        "Waiting"
    } else if progress >= 1. {
        "Verifying"
    } else if progress > 0. {
        "Downloading"
    } else {
        "Connecting"
    }
}

impl Ui {
    pub(super) fn library_slots(&self) -> Vec<Slot<'_>> {
        // Other has its own filters. Bulk selection always operates on files.
        if self.is_other()
            || self.picks.active
            || (self.active.is_none() && self.waiting.is_empty())
        {
            return self
                .visible_mods()
                .into_iter()
                .map(Slot::Installed)
                .collect();
        }
        let agent = &self.agent().name;
        let jobs = self.active.iter().map(|job| (job, None)).chain(
            self.waiting
                .iter()
                .enumerate()
                .map(|(i, job)| (job, Some(i))),
        );
        reserve(agent, &self.mods, &self.tools.settings, jobs)
    }

    pub(super) fn library_slot(
        &self,
        slot: &Slot<'_>,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match *slot {
            Slot::Installed(i) => {
                let item = &self.mods[i];
                let tile = self.tile(i, false, width, cx);
                let arrived = self.motion.enabled
                    && self
                        .alerts
                        .finished
                        .as_ref()
                        .is_some_and(|(agent, _, file)| {
                            *file == item.file_id && *agent == self.agent().name
                        });
                let tile = if arrived {
                    div()
                        .relative()
                        .child(tile)
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded(px(17.))
                                .border_2()
                                .border_color(rgb(accent()))
                                .with_animation(
                                    ("arrived", i),
                                    Animation::new(Duration::from_millis(800)),
                                    |d, t| d.opacity((1. - t).powi(2)),
                                ),
                        )
                        .into_any_element()
                } else {
                    tile
                };
                self.motion
                    .reorder_only(format!("mod-{}", collection::key(&item.path)), tile)
            }
            Slot::Incoming(job, waiting) => {
                let key = format!("incoming-{}-{}-{:?}", job.agent, job.file.id, job.restore);
                self.motion.reorder_only(
                    key.clone(),
                    self.incoming_card(job, waiting, width, key, cx),
                )
            }
        }
    }

    fn incoming_card(
        &self,
        job: &Job,
        waiting: Option<usize>,
        width: f32,
        key: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let side = width - 12.;
        let label_width = width - 22.;
        let active = waiting.is_none();
        let paused = self.downloads.paused;
        let progress = match waiting {
            None => self.progress,
            Some(0) if self.active.is_none() => {
                self.downloads.first_bytes as f32 / job.file.size.max(1) as f32
            }
            _ => 0.,
        }
        .clamp(0., 1.);
        let stage = phase(
            &self.transfer_status,
            progress,
            paused,
            waiting,
            self.downloads.finishing,
        );
        let tint = if active && !self.downloads.finishing {
            accent()
        } else if paused {
            0xffcc40
        } else {
            0x58ccff
        };
        let moving = active && self.motion.enabled && !self.downloads.finishing;
        let percent = if let Some(i) = waiting.filter(|_| progress == 0.) {
            format!("#{}", i + 1)
        } else {
            format!("{:.0}%", progress * 100.)
        };
        let detail = if active {
            self.transfer_status.clone()
        } else {
            stage.to_owned()
        };
        let hint = format!(
            "{}\n{}\n{}\nOpen Downloads",
            job.listing.name, job.file.name, detail
        );
        let size = (label_width / 8.5).clamp(12., 14.);
        let (title, _) = polish::title_lines(
            cx,
            &polish::card_title(&job.listing.name),
            label_width,
            size,
            false,
        );
        let subtitle = if active && progress > 0. && side >= 133. {
            format!(
                "{} / {}",
                size_label((progress * job.file.size as f32) as u64),
                size_label(job.file.size)
            )
        } else {
            size_label(job.file.size)
        };

        // GPUI caches the file-backed image. A missing thumbnail falls back
        // to the character portrait without starting another network request.
        let id = job.listing.id;
        let mut face = row()
            .size(px(side))
            .relative()
            .flex_none()
            .overflow_hidden()
            .rounded(px(11.))
            .justify_center()
            .bg(rgb(PANEL))
            .child(avatar(self.agent(), (side * 0.68).min(130.)));
        if id > 0 {
            let path = self
                .shop_covers
                .get(&id)
                .cloned()
                .flatten()
                .unwrap_or_else(|| store::wide_thumb(id));
            face = face.child(
                img(path)
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .with_fallback(move || {
                        img(store::thumb(id))
                            .size_full()
                            .object_fit(ObjectFit::Cover)
                            .into_any_element()
                    }),
            );
        }
        let inner = side - 20.;
        let mut bar = div()
            .relative()
            .w(px(inner))
            .h(px(8.))
            .rounded_full()
            .bg(rgb(0x373738))
            .overflow_hidden()
            .child(
                div()
                    .h_full()
                    .rounded_full()
                    .bg(rgb(tint))
                    .w(relative(progress)),
            );
        if moving {
            let travel = if progress == 0. {
                inner
            } else {
                inner * progress
            };
            let n = (travel * 0.24).clamp(0., 24.);
            bar = bar.child(
                div()
                    .absolute()
                    .top_0()
                    .h_full()
                    .w(px(n))
                    .rounded_full()
                    .bg(if progress == 0. {
                        rgb(tint).into()
                    } else {
                        rgba(0xffffffbd)
                    })
                    .with_animation(
                        SharedString::from(format!("{key}-meter")),
                        Animation::new(Duration::from_millis(1200)).repeat(),
                        move |d, t| {
                            d.left(px((travel - n) * t))
                                .opacity((std::f32::consts::PI * t).sin().max(0.))
                        },
                    ),
            );
        }
        face = face
            .child(div().absolute().inset_0().bg(linear_gradient(
                180.,
                linear_color_stop(rgba(0x00000068), 0.),
                linear_color_stop(rgba(0x000000ef), 1.),
            )))
            .child(
                col()
                    .absolute()
                    .inset_0()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .child(
                        text(percent, (side * 0.245).clamp(21., 44.), WHITE)
                            .line_height(px((side * 0.29).clamp(25., 53.))),
                    )
                    .child(
                        text(stage, if side < 119. { 10. } else { 13. }, tint)
                            .font_weight(FontWeight::BLACK)
                            .italic(),
                    ),
            )
            .child(div().absolute().bottom(px(10.)).left(px(10.)).child(bar))
            .child(cover_corners(11., 0x202021))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(11.))
                    .border_2()
                    .border_color(rgb(DARK)),
            );
        let card = col()
            .id(SharedString::from(key.clone()))
            .w(px(width))
            .relative()
            .flex_none()
            .items_center()
            .pt(px(6.))
            .pb(px(9.))
            .cursor_pointer()
            .child(skin::card(17., Some(tint)))
            .child(face)
            .child(
                div()
                    .w(px(label_width))
                    .mt(px(4.))
                    .h(px(38.))
                    .overflow_hidden()
                    .text_size(px(size))
                    .font_family(skin::DISPLAY)
                    .italic()
                    .font_weight(FontWeight::BLACK)
                    .line_height(px(18.))
                    .whitespace_nowrap()
                    .child(title),
            )
            .child(
                row()
                    .w(px(label_width))
                    .mt(px(3.))
                    .h(px(14.))
                    .gap_1()
                    .child(
                        svg()
                            .path("download")
                            .size(px(13.))
                            .flex_none()
                            .text_color(rgb(tint)),
                    )
                    .child(text(subtitle, 11.5, DIM).truncate()),
            )
            .hover(|d| d.opacity(0.88))
            .active(|d| d.opacity(0.76))
            .tooltip(move |_, cx| cx.new(|_| polish::DetailTip(hint.clone())).into())
            .on_click(cx.listener(|s, _, _, cx| s.open_downloads(cx)));
        if self.motion.enabled {
            card.with_animation(
                SharedString::from(format!("{key}-in")),
                Animation::new(Duration::from_millis(210)),
                |d, t| d.top(px(9. * (1. - t).powi(3))),
            )
            .into_any_element()
        } else {
            card.into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Job, Slot, phase, reserve};
    use crate::{collection, library, updates};
    use serde_json::json;
    use std::fs;

    fn job(agent: &str, name: &str, id: u64) -> Job {
        serde_json::from_value(json!({
            "agent": agent,
            "listing": {"updated":0,"older":false,"id":1,"name":name,
                        "by":"","image":"","preview":"","likes":0},
            "file":{"id":id,"name":"test.zip","size":1000,"added":0,"checksum":""}
        }))
        .unwrap()
    }

    #[test]
    fn empty_library_only_reserves_its_own_jobs_and_keeps_queue_numbers() {
        let a = job("Belle", "One", 1);
        let b = job("Robin", "Two", 2);
        let jobs = [(&a, None), (&b, Some(4))];
        let slots = reserve("robin", &[], &Default::default(), jobs.into_iter());
        assert!(matches!(slots.as_slice(), [Slot::Incoming(j, Some(4))] if j.file.id == 2));
    }

    #[test]
    fn variants_updates_pins_and_finished_jobs_keep_their_library_positions() -> anyhow::Result<()>
    {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("Robin");
        for (folder, id) in [("Summer", 4), ("DISABLED_Zenith", 5)] {
            let dir = root.join(folder);
            fs::create_dir_all(&dir)?;
            fs::write(
                dir.join(".modmanager.json"),
                json!({"source":{"fileId":id}}).to_string(),
            )?;
        }
        let mut mods = library::items(root.to_str().unwrap());
        let mut settings = collection::Settings::default();
        settings.favorites.insert("robin/zenith".into());
        settings
            .names
            .insert("robin/summer".into(), "After hours".into());
        settings.decorate(&mut mods);
        let mut update = job("Robin", "Zenith", 6);
        update.replace = Some(updates::Source {
            agent: "Robin".into(),
            name: "Zenith".into(),
            key: "robin/zenith".into(),
            file: 5,
            date: 0,
            listing: update.listing.clone(),
        });
        let before = job("Robin", "Summer", 3);
        let after = job("Robin", "Summer", 7);
        let committed = job("Robin", "Summer", 4);
        let jobs = [
            (&committed, None),
            (&after, Some(0)),
            (&update, Some(1)),
            (&before, Some(2)),
        ];
        let slots = reserve("Robin", &mods, &settings, jobs.into_iter());
        let ids: Vec<_> = slots
            .iter()
            .map(|slot| match slot {
                Slot::Installed(i) => mods[*i].file_id,
                Slot::Incoming(j, _) => j.file.id,
            })
            .collect();
        assert_eq!(ids, [6, 3, 4, 7]);
        assert!(matches!(slots[2], Slot::Installed(1)));
        Ok(())
    }

    #[test]
    fn transfer_phases_keep_waiting_cards_independent_of_the_active_job() {
        assert_eq!(phase("Unpacking…", 1., false, Some(0), false), "Queued");
        assert_eq!(phase("", 0.63, true, Some(0), false), "Paused");
        assert_eq!(phase("", 0.63, false, None, false), "Downloading");
        assert_eq!(phase("Unpacking…", 1., false, None, false), "Installing");
        assert_eq!(phase("", 1., false, None, false), "Verifying");
        assert_eq!(phase("", 0.4, false, None, true), "Cancelling");
    }
}
