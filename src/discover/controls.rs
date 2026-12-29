use super::*;
const FIRE: u32 = 0xff9949;
impl Ui {
    pub(crate) fn follow_button(&self, id: u64, by: &str, cx: &mut Context<Self>) -> Stateful<Div> {
        self.follow_control(id, by, false, cx)
    }
    pub(crate) fn profile_follow_button(
        &self,
        id: u64,
        by: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        self.follow_control(id, by, true, cx)
    }
    fn follow_control(
        &self,
        id: u64,
        by: &str,
        profile: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let on = self.tools.settings.following.contains_key(&id);
        let name = by.to_owned();
        let hint = format!("{} {}", if on { "Unfollow" } else { "Follow" }, by);
        control(
            ("follow-creator", id),
            if profile && !on {
                Face::Accent
            } else {
                Face::Black
            },
        )
        .h(px(if profile { 34. } else { 26. }))
        .px(px(if profile { 12. } else { 8. }))
        .flex_none()
        .text_size(px(if profile { 14. } else { 12. }))
        .text_color(rgb(if on {
            accent()
        } else if profile {
            DARK
        } else {
            WHITE
        }))
        .child(if on { "✓ Following" } else { "+ Follow" })
        .tooltip(move |_, cx| cx.new(|_| preset_cards::CardTip(hint.clone())).into())
        .on_click(cx.listener(move |s, _, _, cx| {
            cx.stop_propagation();
            let settings = &mut s.tools.settings;
            let old = settings.following.clone();
            let followed = settings.following.remove(&id).is_none();
            if followed {
                settings.following.insert(id, name.clone());
            }
            if let Err(e) = settings.save() {
                settings.following = old;
                s.say(format!("Couldn’t save follows · {e}"), true);
            } else {
                s.discovery.changed = true;
                s.say(
                    format!(
                        "{} {name}",
                        if followed { "Following" } else { "Unfollowed" }
                    ),
                    false,
                );
            }
            cx.notify()
        }))
    }
    pub(crate) fn discovery_tabs(&self, cx: &mut Context<Self>) -> Div {
        let mode = self.discovery.mode;
        let compact = self.layout_width() < 800.;
        let mut tabs = row().flex_none().h(px(50.)).px_4().gap_1();
        for (label, target) in [
            ("For You", Mode::Personal),
            ("Following", Mode::Following),
            ("Browse", Mode::Browse),
            ("Rising", Mode::Rising(0)),
        ] {
            let rising = matches!(target, Mode::Rising(_));
            let selected = mode == target || rising && matches!(mode, Mode::Rising(_));
            tabs = tabs.child(
                control(label, if selected { Face::Accent } else { Face::Black })
                    .px(px(if compact { 8. } else { 13. }))
                    .text_size(px(13.))
                    .when(rising, |v| {
                        v.child(icon("\u{e898}"))
                            .when(!selected, |d| d.text_color(rgb(FIRE)))
                    })
                    .child(label)
                    .when(
                        !compact
                            && target == Mode::Following
                            && !self.tools.settings.following.is_empty(),
                        |v| v.child(self.tools.settings.following.len().to_string()),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !selected {
                            s.choose_feed(target, cx)
                        }
                    })),
            )
        }
        tabs.child(div().flex_1())
            .when(
                mode == Mode::Following
                    && (self.discovery.manage || !self.tools.settings.following.is_empty()),
                |d| {
                    d.child(
                        btn("manage-follows")
                            .px_2()
                            .text_size(px(12.))
                            .child(if self.discovery.manage {
                                "Back"
                            } else {
                                "Creators"
                            })
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.discovery.manage = !s.discovery.manage;
                                if !s.discovery.manage {
                                    s.refresh_following(cx);
                                }
                                cx.notify()
                            })),
                    )
                },
            )
            .child(
                btn("refresh-feed")
                    .size(px(33.))
                    .px_0()
                    .child(icon("\u{e72c}"))
                    .tooltip(|_, cx| cx.new(|_| polish::Tip("Refresh feed")).into())
                    .on_click(cx.listener(|s, _, _, cx| {
                        if !s.busy {
                            s.discovery.refresh = s.ranked_store();
                            s.browse(cx)
                        }
                    })),
            )
    }
    pub(crate) fn discovery_header(&self, cx: &mut Context<Self>) -> Div {
        let mut panel = col().flex_none().px_4().pb_3().gap_2();
        if self.discovery.manage && self.discovery.mode == Mode::Following {
            return div();
        }
        if let Mode::Rising(active) = self.discovery.mode {
            let mut metrics = row().gap_1();
            for (i, key) in ["Overall", "Downloads", "Views", "Likes", "Comments"]
                .into_iter()
                .enumerate()
            {
                metrics = metrics.child(
                    btn(("metric", i))
                        .px_2()
                        .h(px(27.))
                        .text_size(px(12.))
                        .when(active == i, |d| {
                            d.text_color(rgb(FIRE)).border_color(rgb(FIRE))
                        })
                        .child(key)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if active != i {
                                s.choose_feed(Mode::Rising(i), cx)
                            }
                        })),
                )
            }
            panel = panel.child(metrics);
        }
        panel.child(
            row()
                .gap_2()
                .child(self.rating_picker(cx))
                .child(self.hide_control(cx))
                .child(div().flex_1())
                .child(self.bookmark_tab(cx))
                .child(
                    action("back", "back", 0xff6021)
                        .size(px(34.))
                        .px_0()
                        .tooltip(|_, cx| cx.new(|_| polish::Tip("Return to library")).into())
                        .on_click(cx.listener(|s, _, _, cx| s.leave(cx))),
                ),
        )
    }
    pub(crate) fn managing_creators(&self) -> bool {
        self.global_store() && self.discovery.mode == Mode::Following && self.discovery.manage
    }
    pub(crate) fn followed_creators(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.managing_creators() {
            return None;
        }
        let mut list = col()
            .flex_1()
            .min_h_0()
            .gap_2()
            .id("manage-following-list")
            .overflow_y_scroll();
        let mut names = self.tools.settings.following.iter().collect::<Vec<_>>();
        names.sort_by_cached_key(|(_, name)| name.to_lowercase());
        for (&id, name) in names {
            let creator = name.clone();
            list = list.child(
                row()
                    .id(("view-creator", id))
                    .cursor_pointer()
                    .hover(|d| d.border_color(rgb(accent())))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        // Reload Following after leaving management if we interrupted its request.
                        s.discovery.changed |= s.busy || s.page_failed;
                        s.open_creator(0, Some(id), creator.clone(), cx)
                    }))
                    .gap_2()
                    .flex_none()
                    .px_3()
                    .py_2()
                    .rounded(px(13.))
                    .border_2()
                    .border_color(rgb(DARK))
                    .bg(rgb(PANEL))
                    .child(text(name.clone(), 16., WHITE).truncate().min_w_0().flex_1())
                    .child(self.follow_button(id, name, cx)),
            );
        }
        Some(
            col()
                .flex_1()
                .min_h_0()
                .gap_2()
                .child(text("Followed creators", 19., WHITE))
                .child(text("Select a creator to view their profile.", 13., DIM))
                .child(list),
        )
    }
    pub(crate) fn discovery_empty(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.busy || self.error || !self.ranked_store() {
            return None;
        }
        let (heading, body) = match self.discovery.mode {
            Mode::Following if self.tools.settings.following.is_empty() => (
                "Follow your favorite creators",
                "Open a mod and choose + Follow beside its creator.",
            ),
            Mode::Rising(_) if self.discovery.warmup => (
                "Measuring the first changes",
                "Keep Mod Station open. Charts update every 20 minutes.",
            ),
            Mode::Rising(_) => (
                "No gains for this filter",
                "Try another metric or check back after the next sample.",
            ),
            _ => return None,
        };
        Some(
            col()
                .flex_1()
                .justify_center()
                .items_center()
                .gap_2()
                .child(text(heading, 19., WHITE))
                .child(text(body, 13., DIM))
                .child(
                    primary("explore-feed")
                        .mt_2()
                        .child("Explore For You")
                        .on_click(cx.listener(|s, _, _, cx| s.choose_feed(Mode::Personal, cx))),
                ),
        )
    }
    pub(crate) fn feed_badge(&self, id: u64, side: f32) -> Option<Stateful<Div>> {
        let tile = self.discovery.info.get(&id)?;
        let hint = tile.hint.clone();
        let color = if tile.hot { FIRE } else { WHITE };
        Some(
            row()
                .id(("why-feed", id))
                .absolute()
                .left(px(7.))
                .bottom(px(7.))
                .px_2()
                .h(px(22.))
                .max_w(px(side - 14.))
                .bg(rgb(DARK))
                .rounded_full()
                .border_1()
                .border_color(rgb(if tile.hot { FIRE } else { 0x525255 }))
                .child(
                    text(tile.label.clone(), 11., color)
                        .font_weight(FontWeight::BOLD)
                        .truncate(),
                )
                .tooltip(move |_, cx| cx.new(|_| preset_cards::CardTip(hint.clone())).into()),
        )
    }
}
