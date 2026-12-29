//! Public identity above the existing virtualized store grid.
use super::*;

fn count(n: u64) -> String {
    let s = n.to_string();
    let mut formatted = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            formatted.push(',')
        }
        formatted.push(c);
    }
    formatted
}
fn stat(n: u64, label: &'static str) -> Div {
    row()
        .gap(px(4.))
        .flex_none()
        .child(text(count(n), 13., WHITE).font_weight(FontWeight::BOLD))
        .child(text(label, 12., DIM))
}
fn portrait(v: &View, diameter: f32) -> Div {
    let initial = v
        .name
        .chars()
        .next()
        .unwrap_or('?')
        .to_uppercase()
        .collect::<String>();
    row()
        .size(px(diameter))
        .flex_none()
        .rounded_full()
        .bg(rgb(DARK))
        .p(px(4.))
        .child(
            row()
                .size_full()
                .rounded_full()
                .p(px(2.))
                .bg(rgb(accent()))
                .child(
                    row()
                        .size_full()
                        .rounded_full()
                        .overflow_hidden()
                        .justify_center()
                        .bg(rgb(0x252528))
                        .map(|d| {
                            if let Some(path) = v.member.as_ref().and_then(|m| m.avatar.clone()) {
                                d.child(
                                    img(path)
                                        .size_full()
                                        .rounded_full()
                                        .object_fit(ObjectFit::Cover),
                                )
                            } else {
                                d.child(text(initial, diameter * 0.45, accent()))
                            }
                        }),
                ),
        )
}

impl Ui {
    fn banner_height(&self) -> f32 {
        if self.creator.as_ref().is_some_and(|v| v.collapsed) {
            0.
        } else {
            (self.tools.height * 0.14 - 10.).clamp(62., 134.)
        }
    }
    pub(crate) fn creator_header_height(&self) -> f32 {
        self.banner_height()
            + if self.banner_height() == 0. {
                114.
            } else {
                128.
            }
    }
    fn creator_banner(&self, view: &View) -> Div {
        let height = self.banner_height();
        let tint = motion::mix(0x15151a, accent(), 0.24);
        // Only use visible, filtered creator results. No banner request.
        let slots = (((self.width - self.rail()) / 175.).round() as usize).clamp(3, 6);
        let art = self
            .results
            .iter()
            .take(slots)
            .filter(|item| self.rating.matches_flag(item.sensitive))
            .filter(|item| !item.image.is_empty() || !item.preview.is_empty())
            .map(|item| self.shop_covers.get(&item.id).and_then(|p| p.as_ref()))
            .collect::<Vec<_>>();
        let mut cover = row()
            .w_full()
            .h(px(height))
            .rounded_t(px(16.))
            .relative()
            .overflow_hidden()
            .flex_none()
            .bg(linear_gradient(
                110.,
                linear_color_stop(rgb(tint), 0.),
                linear_color_stop(rgb(0x151515), 1.),
            ));
        if art.iter().all(Option::is_none) {
            cover = cover.child(
                text(view.name.to_uppercase(), height * 0.84, accent())
                    .opacity(0.23)
                    .ml(px(85.))
                    .flex_none(),
            );
        } else {
            for path in art {
                cover = cover.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_hidden()
                        .when_some(path, |d, path| {
                            d.child(img(path.clone()).size_full().object_fit(ObjectFit::Cover))
                        }),
                );
            }
        }
        cover
            .child(div().absolute().inset_0().bg(linear_gradient(
                90.,
                linear_color_stop(rgba(0x09090b85), 0.),
                linear_color_stop(rgba(0x09090b0c), 0.56),
            )))
            .child(div().absolute().inset_0().bg(linear_gradient(
                180.,
                linear_color_stop(rgba(0x10101205), 0.25),
                linear_color_stop(rgba(0x15151794), 1.),
            )))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(pattern_slash(rgba(0x0000001c).into(), 1., 5.)),
            )
            .child(div().absolute().bottom_0().w_full().h(px(2.)).bg(rgb(DARK)))
    }
    fn profile_controls(&self, v: &View, cx: &mut Context<Self>) -> Div {
        let collapsed = v.collapsed;
        let wide = self.layout_width() >= 970.;
        row()
            .gap_1()
            .when_some(v.id, |d, id| {
                d.child(
                    action("member-link", "banana", 0xffde13)
                        .flex_none()
                        .when(!wide || collapsed, |d| d.w(px(35.)).px_0())
                        .when(wide && !collapsed, |d| {
                            d.child("GameBanana")
                                .child(icon("\u{e8a7}").text_size(px(12.)))
                        })
                        .tooltip(|_, cx| {
                            cx.new(|_| polish::Tip("Open full profile in browser"))
                                .into()
                        })
                        .on_click(move |_, _, cx| {
                            cx.open_url(&format!("https://gamebanana.com/members/{id}"))
                        }),
                )
            })
            .child(
                btn("profile-fold")
                    .size(px(34.))
                    .px_0()
                    .child(icon(if collapsed { "\u{e70d}" } else { "\u{e70e}" }))
                    .tooltip(move |_, cx| {
                        cx.new(|_| {
                            polish::Tip(if collapsed {
                                "Show cover"
                            } else {
                                "Collapse profile"
                            })
                        })
                        .into()
                    })
                    .on_click(cx.listener(|s, _, _, cx| {
                        if let Some(v) = &mut s.creator {
                            v.collapsed = !v.collapsed
                        }
                        cx.notify()
                    })),
            )
    }
    fn profile_tabs(&self, v: &View, cx: &mut Context<Self>) -> Div {
        let mut tabs = row()
            .flex_none()
            .w_full()
            .h(px(45.))
            .gap_2()
            .px_3()
            .border_t_1()
            .border_color(rgb(0x333336));
        for (label, about) in [("Mods", false), ("About", true)] {
            let active = v.about == about;
            tabs = tabs.child(
                row()
                    .id(label)
                    .relative()
                    .h_full()
                    .px_2()
                    .justify_center()
                    .gap_1()
                    .cursor_pointer()
                    .text_color(rgb(if active { accent() } else { DIM }))
                    .hover(|d| d.text_color(rgb(WHITE)))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_family(skin::DISPLAY)
                            .font_weight(FontWeight::BLACK)
                            .italic()
                            .child(label),
                    )
                    .when(active, |d| {
                        d.child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left(px(5.))
                                .right(px(5.))
                                .h(px(3.))
                                .rounded_full()
                                .bg(rgb(accent())),
                        )
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if let Some(v) = &mut s.creator {
                            v.about = about
                        }
                        s.field = Field::None;
                        s.sort_menu = false;
                        cx.notify()
                    })),
            );
        }
        tabs.child(div().flex_1())
            .when(!v.about, |d| d.child(self.rating_picker(cx)))
            .when(v.about, |d| {
                if let Some(joined) = v.member.as_ref().and_then(|m| m.joined) {
                    d.child(text(
                        format!("Joined {}", card_meta::date(joined)),
                        12.,
                        DIM,
                    ))
                } else {
                    d
                }
            })
    }

    pub(crate) fn creator_heading(&self, v: &View, cx: &mut Context<Self>) -> Div {
        let height = self.banner_height();
        let compact = v.collapsed;
        let diameter = if compact {
            44.
        } else if height < 76. {
            68.
        } else {
            80.
        };
        let identity = if compact { 55. } else { 69. };
        let size = if compact { 18. } else { 22. };
        let back = action("creator-back", "back", 0xff6021)
            .w(px(35.))
            .px_0()
            .flex_none()
            .tooltip(|_, cx| cx.new(|_| polish::Tip("Back · Esc")).into())
            .on_click(cx.listener(|s, _, _, cx| s.leave(cx)));
        let name = v.name.clone();
        let member = v.member.as_ref();
        let short = compact && self.layout_width() < 815.;
        let stats = row()
            .gap(px(if short { 8. } else { 12. }))
            .min_w_0()
            .overflow_hidden()
            .when_some(member.and_then(|m| m.subscribers), |d, n| {
                d.child(stat(
                    n,
                    match (short, n) {
                        (true, 1) => "sub",
                        (true, _) => "subs",
                        (false, 1) => "subscriber",
                        _ => "subscribers",
                    },
                ))
            })
            .when_some(v.count, |d, n| {
                d.child(stat(
                    n,
                    match (short, n) {
                        (true, 1) => "mod",
                        (true, _) => "mods",
                        (false, 1) => "ZZZ mod",
                        _ => "ZZZ mods",
                    },
                ))
            })
            .when(!compact && !v.about && self.layout_width() > 1010., |d| {
                d.when_some(member.and_then(|m| m.joined), |d, n| {
                    d.child(text(format!("Joined {}", card_meta::date(n)), 12., DIM))
                })
            });
        let identity_text = col()
            .min_w_0()
            .flex_1()
            .justify_center()
            .child(
                row()
                    .gap_2()
                    .min_w_0()
                    .child(
                        text(name.clone(), size, WHITE)
                            .truncate()
                            .id("member-info")
                            .tooltip(move |_, cx| {
                                cx.new(|_| preset_cards::CardTip(name.clone())).into()
                            }),
                    )
                    .when(!compact && !v.about && self.layout_width() >= 900., |d| {
                        d.when_some(member.filter(|m| !m.tagline.is_empty()), |d, m| {
                            d.child(
                                text(m.tagline.clone(), 12., DIM)
                                    .max_w(px((self.layout_width() - 690.) * 0.6))
                                    .truncate(),
                            )
                        })
                    }),
            )
            .child(stats);
        let mut panel = col()
            .w_full()
            .relative()
            .flex_none()
            .overflow_hidden()
            .rounded(px(18.))
            .bg(rgb(0x1e1e21))
            .border_2()
            .border_color(rgb(DARK));
        let mut info = row()
            .h(px(identity))
            .flex_none()
            .gap_2()
            .px_3()
            .when(short, |d| d.gap_1().px_2());
        if compact {
            info = info.child(back).child(portrait(v, diameter));
        } else {
            panel = panel.child(self.creator_banner(v)).child(
                row()
                    .absolute()
                    .top(px(7.))
                    .left(px(8.))
                    .right(px(8.))
                    .justify_between()
                    .child(back)
                    .child(self.profile_controls(v, cx)),
            );
            info = info.pl(px(diameter + 22.));
        }
        info = info.child(identity_text).when_some(v.id, |d, id| {
            d.child(self.profile_follow_button(id, &v.name, cx))
        });
        if compact {
            info = info.child(self.profile_controls(v, cx))
        }
        panel = panel.child(info).child(self.profile_tabs(v, cx));
        if !compact {
            panel = panel.child(
                portrait(v, diameter)
                    .absolute()
                    .left(px(12.))
                    .top(px(height + identity - diameter - 11.)),
            );
        }
        col()
            .flex_none()
            .px_4()
            .pt(px(6.))
            .pb(px(4.))
            .h(px(self.creator_header_height()))
            .child(panel)
    }
    pub(crate) fn creator_about(&self, view: &View, cx: &mut Context<Self>) -> Div {
        let Some(m) = view.member.as_ref() else {
            if view.loading || self.busy {
                return feedback::loading(
                    "profile-loading",
                    "banana",
                    "Loading profile…",
                    accent(),
                    self.motion.enabled,
                );
            }
            return col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_2()
                .child(text("Profile details unavailable", 17., WHITE))
                .child(text("Check the Mods tab for public uploads.", 13., DIM))
                .when_some(view.id, |d, id| {
                    d.child(
                        btn("profile-retry")
                            .child("Retry")
                            .on_click(cx.listener(move |s, _, _, cx| s.creator_info(id, None, cx))),
                    )
                });
        };
        let mut about = col()
            .id("profile-about")
            .min_h_0()
            .flex_1()
            .overflow_y_scroll()
            .px_3()
            .pt_2()
            .pb_3()
            .gap_2();
        if !m.tagline.is_empty() {
            about = about.child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(WHITE))
                    .child(m.tagline.clone()),
            );
        }
        about = about.child(
            row()
                .gap_2()
                .py_1()
                .child(skin::slashes(accent()))
                .child(text("Across GameBanana", 16., WHITE)),
        );
        let mut facts = col()
            .rounded(px(14.))
            .px_3()
            .bg(rgb(0x1d1d20))
            .border_2()
            .border_color(rgb(DARK))
            .flex_none();
        let mut shown = 0;
        for (label, n) in [
            ("Submissions", m.submissions),
            ("Featured submissions", m.featured),
            ("Thanks received", m.thanks),
            ("Medals", m.medals),
        ] {
            if let Some(n) = n {
                facts = facts.child(
                    row()
                        .h(px(36.))
                        .justify_between()
                        .when(shown > 0, |d| d.border_t_1().border_color(rgb(LINE)))
                        .child(text(label, 13., DIM))
                        .child(text(count(n), 14., WHITE).font_weight(FontWeight::BOLD)),
                );
                shown += 1
            }
        }
        if shown > 0 {
            about = about.child(facts)
        } else {
            about = about.child(text("No public account stats available.", 13., DIM))
        }
        col().flex_1().min_h_0().child(about)
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn groups_counts_without_rounding() {
        assert_eq!(super::count(0), "0");
        assert_eq!(super::count(999), "999");
        assert_eq!(super::count(21112), "21,112");
        assert_eq!(super::count(1234567), "1,234,567");
    }
}
