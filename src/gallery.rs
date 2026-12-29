use super::*;
use std::path::PathBuf;
use store::Photo;

#[derive(Default)]
pub(super) struct Gallery {
    pub photos: Vec<Photo>,
    pub about: Option<description::Description>,
    reading: bool,
    pub index: usize,
    pub full: bool,
    zoom: bool,
    offset: Point<Pixels>,
    drag: Option<Point<Pixels>>,
    thumbnails: ScrollHandle,
    failed: bool,
    reveal_installed: bool,
}
// Prefer an intentional break over leaving a single character of the
// extension on a line of its own. Preserve every character for inspection.
fn display_filename(cx: &App, s: &str, width: f32) -> String {
    let mut rest = s;
    let mut out = String::new();
    while !rest.is_empty() {
        let fit = fitted_label(cx, rest, width, 13., FontWeight::NORMAL, false);
        if fit.as_ref() == rest {
            out.push_str(rest);
            break;
        }
        let n = fit.trim_end_matches('…').chars().count().max(1);
        let len = rest.chars().count();
        let cut = if len < n + 8 { len.div_ceil(2) } else { n };
        let end = rest.char_indices().nth(cut).map_or(rest.len(), |p| p.0);
        let at = rest[..end]
            .rmatch_indices(['-', '_', ' '])
            .find(|(i, _)| *i >= end / 2)
            .map_or(end, |(i, _)| i + 1);
        if at == 0 {
            out.push_str(rest);
            break;
        }
        out.push_str(&rest[..at]);
        out.push('\n');
        rest = &rest[at..];
    }
    out
}
impl Ui {
    pub(super) fn set_gallery(&mut self, photos: Vec<Photo>, cx: &mut Context<Self>) {
        self.gallery = Gallery {
            reading: self.gallery.reading || photos.is_empty(),
            photos,
            ..Default::default()
        };
        self.pick(0, cx);
    }
    fn pick(&mut self, i: usize, cx: &mut Context<Self>) {
        let g = &mut self.gallery;
        let Some(p) = g.photos.get(i).cloned() else {
            return;
        };
        g.index = i;
        g.zoom = false;
        g.drag = None;
        g.offset = Default::default();
        g.failed = false;
        g.thumbnails.scroll_to_item(i);
        cx.notify();
        if p.path.exists() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let path = p.path.clone();
            let ok = cx
                .background_executor()
                .spawn(async move { store::original(&p).is_ok() })
                .await;
            let _ = this.update(cx, |s, cx| {
                let g = &mut s.gallery;
                if g.photos.get(g.index).is_some_and(|p| p.path == path) {
                    g.failed = !ok && !path.exists();
                    cx.notify()
                }
            });
        })
        .detach();
    }
    fn flip(&mut self, delta: isize, cx: &mut Context<Self>) {
        let n = self.gallery.photos.len();
        if n == 0 {
            return;
        }
        self.pick(
            (self.gallery.index as isize + delta).rem_euclid(n as isize) as usize,
            cx,
        )
    }
    fn expand_photo(&mut self, cx: &mut Context<Self>) {
        self.gallery.full = !self.gallery.full;
        self.gallery.zoom = false;
        self.gallery.offset = Default::default();
        self.gallery.thumbnails.scroll_to_item(self.gallery.index);
        cx.notify()
    }
    pub(super) fn gallery_key(&mut self, k: &str, cx: &mut Context<Self>) {
        if self.gallery.reading {
            if k == "escape" {
                self.gallery.reading = false;
                cx.notify()
            }
            return;
        }
        match k {
            "left" => self.flip(-1, cx),
            "right" => self.flip(1, cx),
            "enter" | "space" | "f" if !self.gallery.photos.is_empty() => self.expand_photo(cx),
            "escape" if self.gallery.full => self.expand_photo(cx),
            "escape" => self.leave(cx),
            "f5" => self.pick(self.gallery.index, cx),
            _ => {}
        }
    }
    fn viewer(&self, width: f32, height: f32, cx: &mut Context<Self>) -> AnyElement {
        let g = &self.gallery;
        let Some(p) = g.photos.get(g.index) else {
            return row()
                .flex_1()
                .justify_center()
                .text_color(rgb(DIM))
                .child(if self.busy {
                    "Loading images…"
                } else {
                    "No pictures available"
                })
                .into_any_element();
        };
        let ready = p.path.is_file();
        let path = if ready {
            p.path.clone()
        } else if p.thumbnail.exists() {
            p.thumbnail.clone()
        } else if g.index == 0 {
            store::card_cover(self.detail.as_ref().unwrap().id)
        } else {
            PathBuf::new()
        };
        let h = (height - 110.).max(96.);
        let zoom = if g.zoom { 2.0 } else { 1. };
        let iw = width * zoom;
        let ih = h * zoom;
        let mut stage = div()
            .id("stage")
            .relative()
            .w(px(width))
            .h(px(h))
            .overflow_hidden()
            .bg(rgb(0x0c0c0c))
            .rounded(px(9.))
            .flex_none()
            .when(!g.full, |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(|s, _, _, cx| s.expand_photo(cx)))
            })
            .when(g.zoom, |d| {
                d.cursor_move()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, e: &MouseDownEvent, _, _| {
                            s.gallery.drag = Some(e.position)
                        }),
                    )
                    .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
                        if !e.dragging() {
                            s.gallery.drag = None;
                            return;
                        }
                        if let Some(from) = s.gallery.drag.replace(e.position) {
                            let o = &mut s.gallery.offset;
                            o.x = (o.x + e.position.x - from.x)
                                .clamp(px(-width / 2.), px(width / 2.));
                            o.y = (o.y + e.position.y - from.y).clamp(px(-h / 2.), px(h / 2.));
                            cx.notify()
                        }
                    }))
            });
        if path.is_file() {
            stage = stage.child(
                img(path)
                    .absolute()
                    .left(px((width - iw) / 2.) + g.offset.x)
                    .top(px((h - ih) / 2.) + g.offset.y)
                    .w(px(iw))
                    .h(px(ih))
                    .min_w(px(iw))
                    .min_h(px(ih))
                    .max_w(px(iw))
                    .max_h(px(ih))
                    .object_fit(ObjectFit::Contain)
                    .map(|photo| {
                        if self.motion.enabled {
                            let top = px((h - ih) / 2.) + g.offset.y;
                            photo
                                .with_animation(
                                    ("picture", g.index),
                                    Animation::new(Duration::from_millis(155)),
                                    move |d, t| d.top(top + px(7. * (1. - t).powi(3))),
                                )
                                .into_any_element()
                        } else {
                            photo.into_any_element()
                        }
                    }),
            )
        }
        if !ready {
            stage = stage.child(
                row()
                    .absolute()
                    .bottom_2()
                    .left_2()
                    .bg(rgba(0x181818ed))
                    .rounded_md()
                    .px_2()
                    .py_1()
                    .child(text(
                        if g.failed {
                            "Couldn’t load original · F5 to retry"
                        } else {
                            "Loading original…"
                        },
                        12.,
                        WHITE,
                    )),
            )
        }
        let mut strip = row()
            .id("film")
            .track_scroll(&g.thumbnails)
            .overflow_x_scroll()
            .w(px(width))
            .h(px(60.))
            .gap_2()
            .flex_none();
        for (i, p) in g.photos.iter().enumerate() {
            let path = if p.thumbnail.is_file() {
                &p.thumbnail
            } else {
                &p.path
            };
            strip = strip.child(
                row()
                    .id(("thumb", i))
                    .w(px(66.))
                    .h(px(52.))
                    .justify_center()
                    .flex_none()
                    .overflow_hidden()
                    .bg(rgb(LINE))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .opacity(if g.index == i { 1. } else { 0.72 })
                    .hover(|s| s.opacity(1.))
                    .map(|d| {
                        if path.is_file() {
                            d.child(
                                img(path.clone())
                                    .w(px(60.))
                                    .h(px(46.))
                                    .object_fit(ObjectFit::Contain),
                            )
                        } else {
                            d.child(text((i + 1).to_string(), 12., DIM))
                        }
                    })
                    .border_2()
                    .border_color(rgb(if i == g.index { accent() } else { LINE }))
                    .on_click(cx.listener(move |s, _, _, cx| s.pick(i, cx))),
            )
        }
        let controls = row()
            .gap_2()
            .h(px(42.))
            .flex_none()
            .child(
                btn("previous")
                    .px_2()
                    .child(icon("\u{e76b}"))
                    .on_click(cx.listener(|s, _, _, cx| s.flip(-1, cx))),
            )
            .child(text(
                format!("{} / {}", g.index + 1, g.photos.len()),
                13.,
                WHITE,
            ))
            .child(
                btn("next")
                    .px_2()
                    .child(icon("\u{e76c}"))
                    .on_click(cx.listener(|s, _, _, cx| s.flip(1, cx))),
            )
            .child(
                text(p.caption.clone(), 12., DIM)
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .when(g.full, |d| {
                d.child(
                    btn("zoom")
                        .child(if g.zoom { "Fit" } else { "2×" })
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.gallery.zoom = !s.gallery.zoom;
                            s.gallery.offset = Default::default();
                            s.gallery.drag = None;
                            cx.notify()
                        })),
                )
            })
            .child(
                btn("expand")
                    .child(icon(if g.full { "\u{e73f}" } else { "\u{e740}" }))
                    .when(width >= 320., |d| {
                        d.child(if g.full { "Close" } else { "Expand" })
                    })
                    .on_click(cx.listener(|s, _, _, cx| s.expand_photo(cx))),
            );
        col()
            .w(px(width))
            .flex_none()
            .gap_1()
            .child(stage)
            .child(controls)
            .child(strip)
            .into_any_element()
    }
    pub(super) fn mod_page(&self, height: f32, cx: &mut Context<Self>) -> AnyElement {
        let m = self.detail.as_ref().unwrap();
        if self.gallery.full {
            return col()
                .size_full()
                .p_3()
                .child(self.viewer(self.width - 24., height - 24., cx))
                .into_any_element();
        }
        let side = ((self.width - self.rail()) * 0.35).clamp(200., 330.);
        let width = self.width - side - self.rail() - 48.;
        let back = action("results", "back", 0xff6021)
            .child(if self.creator.is_some() {
                "Creator"
            } else if self.catalog.is_some() {
                "Saved"
            } else {
                "Results"
            })
            .on_click(cx.listener(|s, _, _, cx| s.leave(cx)));
        let title_width = self.width
            - self.rail()
            - if self.active.is_some() || !self.waiting.is_empty() {
                302.
            } else {
                281.
            };
        let title_hint = m.name.clone();
        let header = row()
            .h(px(70.))
            .flex_none()
            .gap_3()
            .child(back)
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        text(
                            fitted_label(cx, &m.name, title_width, 18., FontWeight::BLACK, true),
                            18.,
                            WHITE,
                        )
                        .font_weight(FontWeight::BLACK)
                        .truncate()
                        .id("listing-title")
                        .tooltip(move |_, cx| {
                            cx.new(|_| preset_cards::CardTip(title_hint.clone())).into()
                        }),
                    )
                    .child(
                        row().gap_2().min_w_0()
                            .child(self.creator_link(m.id, &m.by, self.gallery.about.as_ref().and_then(|d| d.creator), cx))
                            .when_some(self.gallery.about.as_ref().and_then(|d|d.creator),|v,id|v.child(self.follow_button(id,&m.by,cx)))
                            .when(!self.destination.is_empty() && (self.layout_width()>=815. || self.gallery.about.as_ref().and_then(|d|d.creator).is_none()), |d| d.child(
                                text(format!("{}   ·   {} likes", self.destination, m.likes), 12., DIM)
                                    .min_w_0().truncate()
                            )),
                    ),
            )
            .child(self.bookmark_control(m, false, cx))
            .child(self.queue_button(cx));
        let mut files = col()
            .id(("files", m.id))
            .overflow_y_scroll()
            .min_h_0()
            .flex_1()
            .gap_2();
        let installed_count = self
            .files
            .iter()
            .filter(|f| {
                self.tools
                    .installed
                    .destination(m.id, f.id, &self.destination)
                    .is_some()
            })
            .count();
        let mixed = installed_count > 0 && installed_count < self.files.len();
        let hide = mixed && self.tools.settings.hide && !self.gallery.reveal_installed;
        let count = self.files.len() - if hide { installed_count } else { 0 };
        for (i, f) in self.files.iter().enumerate() {
            let location = self
                .tools
                .installed
                .destination(m.id, f.id, &self.destination)
                .map(str::to_owned);
            let installed = location.is_some();
            if hide && installed {
                continue;
            }
            let queued = self.queued(f.id);
            let pending = self.active.as_ref().is_some_and(|j| j.file.id == f.id);
            let label = if installed {
                "Installed"
            } else if pending {
                "Downloading"
            } else if queued {
                "Queued"
            } else if self.active.is_some() {
                "Add to queue"
            } else {
                "Install"
            };
            let filename = display_filename(cx, &f.name, side - 24.);
            let file_hint = f.name.clone();
            files = files.child(
                col()
                    .p_3()
                    .relative()
                    .flex_none()
                    .child(skin::surface(skin::Surface::Dialog, 15.))
                    .gap_2()
                    .when_some(location.as_ref().filter(|a|!a.eq_ignore_ascii_case(&self.destination)),|d,a|{
                        d.child(text(format!("In library · {}",other::route(a)),12.,accent()).truncate())
                    })
                    .child(
                        div()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .child(filename)
                            .id(("file-name", i))
                            .tooltip(move |_, cx| {
                                cx.new(|_| preset_cards::CardTip(file_hint.clone())).into()
                            }),
                    )
                    .when_some(repair::outfit_requirements::archive(m.id, f), |d, r| {
                        let note = if r.kind == repair::outfit_requirements::Kind::Hat {
                            format!("Soaring Crane · {} hat", r.name)
                        } else {
                            format!("Made for {} · Choose Change outfit after installing to use Default", r.name)
                        };
                        d.child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(0xffdf55))
                                .child(note),
                        )
                    })
                    .child(
                        row()
                            .justify_between()
                            .gap_1()
                            .child(text(size_label(f.size), 12., DIM))
                            .child(
                                control(
                                    ("install", i),
                                    if !installed && !queued {
                                        Face::Accent
                                    } else {
                                        Face::Black
                                    },
                                )
                                .h(px(31.))
                                .px(px(11.))
                                .when(label.len()>9 && side<225.,|d| d.text_size(px(12.)))
                                .when(installed, |d| {
                                    let tip=format!("Open in {}",other::route(location.as_deref().unwrap_or_default()));
                                    let d=d.tooltip(move|_,cx|cx.new(|_|preset_cards::CardTip(tip.clone())).into()).text_size(px(12.));

                                    let check = text("✓", 15., accent());
                                    if self.motion.enabled && self.tools.last_file==Some(f.id) {
                                        d.child(check.with_animation(
                                            ("install-tick", f.id),
                                            Animation::new(Duration::from_millis(300)),
                                            |d, t| {
                                                d.relative()
                                                    .top(px(-8. * (1. - t).powi(3)))
                                                    .opacity((t * 3.).min(1.))
                                            },
                                        ))
                                    } else {
                                        d.child(check)
                                    }
                                })
                                .child(label)
                                .on_click(cx.listener(
                                    move |s, _, _, cx| {
                                        let Some(file)=s.files.get(i) else{return};
                                        let id=file.id;
                                        let Some(listing)=s.detail.as_ref() else{return};
                                        if let Some(agent)=s.tools.installed.destination(listing.id,id,&s.destination).map(str::to_owned){
                                            s.goto_mod(&agent,id,cx)
                                        } else {s.download(i,cx)}
                                    },
                                )),
                            ),
                    ),
            )
        }
        if self.files.is_empty() {
            files = files.child(if self.busy {
                row().gap_2().child(feedback::chase("file-loading", 44., accent(), self.motion.enabled))
                    .child(text("Loading files…", 13., DIM))
            } else {
                text(if self.error { "Unable to load files" } else { "No supported files" }, 13., DIM)
            });
            if self.error {
                files = files.child(btn("reload").child("Retry").on_click(cx.listener(
                    |s, _, _, cx| {
                        if let Some(i) = s
                            .results
                            .iter()
                            .position(|m| m.id == s.detail.as_ref().unwrap().id)
                        {
                            s.details(i, cx)
                        }
                    },
                )))
            }
        }
        let pane = col()
            .w(px(side))
            .h_full()
            .gap_2()
            .pb_3()
            .child(
                row()
                    .gap_1()
                    .justify_between()
                    .flex_none()
                    .child(
                        text(format!("Files  ·  {count}"), 15., WHITE)
                            .font_weight(FontWeight::BLACK),
                    )
                    .when(mixed && self.tools.settings.hide, |d| {
                        d.child(
                            btn("reveal-installed")
                                .text_size(px(11.))
                                .h(px(26.))
                                .px_2()
                                .child(if hide {
                                    format!("Show {installed_count} installed")
                                } else {
                                    "Hide installed".into()
                                })
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.gallery.reveal_installed = !s.gallery.reveal_installed;
                                    cx.notify()
                                })),
                        )
                    }),
            )
            .when_some(
                self.tools.installed.summary(m, &self.destination),
                |d, (status, file, agent)| {
                    let location = other::route(agent).to_owned();
                    let label = match status {
                        install_status::Status::OtherVersion => {
                            "Other version in library".to_string()
                        }
                        install_status::Status::Partial(n, total) => {
                            format!("{n} of {total} files installed")
                        }
                        install_status::Status::Installed => format!("Installed · {location}"),
                    };
                    d.child(
                        row()
                            .id("open-installed-listing")
                            .flex_none()
                            .w_full()
                            .gap_1()
                            .cursor_pointer()
                            .text_color(rgb(if status == install_status::Status::OtherVersion {
                                0xffce73
                            } else {
                                accent()
                            }))
                            .hover(|d| d.text_color(rgb(WHITE)))
                            .child(icon("\u{e8da}").text_size(px(13.)))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::BOLD)
                                    .truncate()
                                    .child(label),
                            )
                            .child(icon("\u{e8a7}").text_size(px(11.)))
                            .tooltip(|_, cx| cx.new(|_| polish::Tip("Open in library")).into())
                            .on_click(
                                cx.listener(move |s, _, _, cx| s.goto_mod(&location, file, cx)),
                            ),
                    )
                },
            )
            .when(installed_count < self.files.len(), |d| {
                d.child(text(format!("Install to {}", self.destination), 12., DIM).truncate())
            })
            .child(files);
        let room = height - 78. - if self.transfer.is_some() { 64. } else { 0. };
        let mut tabs = row().flex_none().gap_1();
        for (is_about, label) in [(false, "Gallery"), (true, "Description")] {
            let active = self.gallery.reading == is_about;
            tabs = tabs.child(
                control(
                    ("mod-tab", is_about as usize),
                    if active { Face::Accent } else { Face::Black },
                )
                .h(px(30.))
                .px_2()
                .text_size(px(13.))
                .child(label)
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.gallery.reading = is_about;
                    s.chime(false);
                    cx.notify()
                })),
            );
        }
        let media = col()
            .w(px(width))
            .h_full()
            .pb_2()
            .min_h_0()
            .flex_none()
            .gap_2()
            .child(tabs);
        let media = if self.gallery.reading {
            let mut scroll = col()
                .id(("about-store", m.id))
                .overflow_y_scroll()
                .min_h_0()
                .flex_1();
            if let Some(about) = &self.gallery.about {
                scroll = scroll.child(about.content());
                if about.body.is_empty() {
                    scroll = scroll.child(text("No written description", 13., DIM).p_2())
                }
            } else {
                scroll = scroll.child(
                    text(
                        if self.busy {
                            "Loading description…"
                        } else {
                            "Description unavailable"
                        },
                        13.,
                        DIM,
                    )
                    .p_2(),
                );
            }
            media.child(scroll)
        } else {
            media.child(self.viewer(width, room - 38., cx))
        };
        col()
            .size_full()
            .child(
                col().px_4().flex_1().min_h_0().child(header).child(
                    div()
                        .flex()
                        .gap_4()
                        .flex_1()
                        .min_h_0()
                        .child(media)
                        .child(pane),
                ),
            )
            .when(self.transfer.is_some(), |d| d.child(self.transfer_bar(cx)))
            .into_any_element()
    }
}
