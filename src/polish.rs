#[path = "card_menu.rs"]
mod card_menu;
pub(crate) use card_menu::{Menu, menu_action, menu_backdrop};
use super::*;
use std::sync::LazyLock;
pub struct Tip(pub &'static str);
impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        row()
            .relative()
            .px_4()
            .py_3()
            .child(skin::surface(skin::Surface::Speech, 16.))
            .child(text(self.0, 13., WHITE).font_weight(FontWeight::BLACK).italic())
    }
}
pub(super) struct DetailTip(pub String);
impl Render for DetailTip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .p_3()
            .relative()
            .child(skin::surface(skin::Surface::Speech, 15.))
            .font_weight(FontWeight::BOLD)
            .max_w(px(390.))
            .text_size(px(13.))
            .text_color(rgb(WHITE))
            .child(self.0.clone())
    }
}
const GOLD: u32 = 0xffdb26;

#[derive(Clone, Copy)]
enum Cue { Tap, Done, Navigate, On, Off }

fn tone(volume: u8, cue: Cue) -> Vec<u8> {
    let (n, start_hz, end_hz, decay, gain): (u32,f32,f32,f32,f32) = match cue {
        Cue::Tap => (1450, 900., 540., 105., 58.),
        Cue::Done => (6200, 698., 698., 48., 66.),
        Cue::Navigate => (2700, 380., 710., 68., 44.),
        Cue::On => (3500, 590., 985., 53., 59.),
        Cue::Off => (3200, 700., 370., 59., 54.),
    };
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + n * 2).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(44100u32.to_le_bytes());
    wav.extend(88200u32.to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend((n * 2).to_le_bytes());
    for i in 0..n {
        let t = i as f32 / 44100.;
        let phase = std::f32::consts::TAU * t * (start_hz + 0.5 * (end_hz - start_hz) * i as f32 / n as f32);
        let mut v = (phase.sin() + 0.18 * (phase * 2.01).sin()) * (-t * decay).exp();
        let reply = t - 0.046;
        if matches!(cue,Cue::Done) && reply > 0. {
            v += (reply * std::f32::consts::TAU * 1046.5).sin()
                * (reply * 830.).min(1.) * (-reply * 49.).exp() * 0.76;
        }
        let envelope = (t*980.).min(1.) * (n-i-1).min(180) as f32 / 180.;
        wav.extend(((envelope * v * volume as f32 * gain) as i16).to_le_bytes());
    }
    wav
}
static SOUND: LazyLock<mpsc::SyncSender<(u8, Cue)>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        #[link(name = "winmm")]
        unsafe extern "system" {
            fn PlaySoundW(data: *const u8, module: usize, flags: u32) -> i32;
        }
        for (volume, cue) in rx {
            let wave = tone(volume, cue);
            // SND_MEMORY | SND_NODEFAULT. Synchronous on this worker only.
            unsafe {
                PlaySoundW(wave.as_ptr(), 0, 6);
            }
        }
    });
    tx
});
fn star(on: bool) -> Div {
    row()
        .justify_center()
        .size(px(26.))
        .rounded_full()
        .bg(rgba(0x080808ed))
        .border_1()
        .border_color(rgb(if on { GOLD } else { LINE }))
        .child(
            text(
                if on { "★" } else { "☆" },
                17.,
                if on { GOLD } else { WHITE },
            )
            .not_italic()
            .font_family("Segoe UI Symbol")
            .font_weight(FontWeight::NORMAL),
        )
}
impl Ui {
    fn sound_cue(&self, cue: Cue) {
        let volume=self.tools.settings.volume.unwrap_or(25).min(100);
        if self.tools.settings.sound && volume>0 {
            let _ = SOUND.try_send((volume, cue));
        }
    }
    pub fn chime(&self, success: bool) {
        self.sound_cue(if success { Cue::Done } else { Cue::Tap });
    }
    pub(super) fn navigation_sound(&self){ self.sound_cue(Cue::Navigate); }
    pub(super) fn switch_sound(&self, on:bool){ self.sound_cue(if on {Cue::On} else {Cue::Off}); }
    pub fn agent_avatar(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = self.tools.settings.agents.contains(&self.agent().name);
        row()
            .id("pin-agent")
            .tooltip(|_, cx| cx.new(|_| Tip("Pin or unpin this character")).into())
            .relative()
            .cursor_pointer()
            .flex_none()
            .size(px(38.))
            .child(avatar(self.agent(), 36.))
            .child(
                row()
                    .absolute()
                    .bottom(px(-4.))
                    .right(px(-4.))
                    .justify_center()
                    .size(px(21.))
                    .bg(rgb(DARK))
                    .rounded_full()
                    .child(
                        text(
                            if on { "★" } else { "☆" },
                            15.,
                            if on { GOLD } else { WHITE },
                        )
                        .font_family("Segoe UI Symbol"),
                    ),
            )
            .hover(|s| s.opacity(0.8))
            .on_click(cx.listener(|s, _, _, cx| s.toggle_pin(s.selected, cx)))
    }
    pub fn star_mod(&self, i: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let key = collection::key(&self.mods[i].path);
        let on = self.tools.settings.favorites.contains(&key);
        star(on)
            .id(("star", i))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .tooltip(|_, cx| {
                cx.new(|_| Tip("Favorite · Right-click the cover for more"))
                    .into()
            })
            .absolute()
            .top(px(8.))
            .right(px(8.))
            .cursor_pointer()
            .hover(|s| s.border_color(rgb(GOLD)))
            .on_click(cx.listener(move |s, _, _, cx| {
                cx.stop_propagation();
                s.pin(i, cx)
            }))
    }
    pub(super) fn pin(&mut self, i: usize, cx: &mut Context<Self>) {
        let key = collection::key(&self.mods[i].path);
        if !self.tools.settings.favorites.remove(&key) {
            self.tools.settings.favorites.insert(key);
        }
        self.save_tools();
        self.refresh();
        self.hovered = None;
        self.motion.scroll_home(&self.card_scroll);
        self.chime(false);
        cx.notify()
    }
    pub fn open_card(&mut self, i: usize, pos: Point<Pixels>, cx: &mut Context<Self>) {
        self.portrait.hide();
        self.library_flyout = None;
        self.tools.menu = Some((i, pos));
        self.tools.typing = false;
        self.tools.draft = self.mods[i].name.clone();
        self.field = Field::None;
        self.hovered = None;
        self.chime(false);
        cx.notify()
    }
    pub fn apply_name(&mut self, cx: &mut Context<Self>) {
        self.tools.typing = false;
        if let Some((i, _)) = self.tools.menu {
            let key = collection::key(&self.mods[i].path);
            let name = self.tools.draft.trim();
            if name.is_empty() {
                self.tools.settings.names.remove(&key);
            } else {
                self.tools.settings.names.insert(key, name.into());
            }
            self.save_tools();
            self.refresh();
            cx.notify()
        }
    }

}

// Keep punctuation attached to titles that had been spaced for a store post.
// Original folder names, user aliases and preset keys are never changed.
pub(super) fn card_title(name: &str) -> String {
    name.trim()
        .replace(" !", "!")
        .replace(" ?", "?")
        .replace("-BottomHeavy", " · Bottom Heavy")
        .replace("-HazekerRedux", " · Hazeker Redux")
}
/// Measure with the same heavy italic face as the grid. A second line can
/// end on a whole word or a measured ellipsis, even for long filenames.
pub(super) fn title_lines(cx: &App, raw: &str, width: f32, size: f32, one_line: bool) -> (String, bool) {
    let title = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let fit = |s: &str| fitted_label(cx, s, width - 2., size, FontWeight::BLACK, true);
    let first = fit(&title);
    if first.as_ref() == title.as_str() {
        return (title, false);
    }
    if one_line {
        return (first.to_string(), true);
    }
    let head = first.trim_end_matches('…').trim_end();
    if head.is_empty() || !title.starts_with(head) {
        return (first.to_string(), true);
    }
    // The ellipsis can take up the last letter's space. The first line
    // needs no ellipsis, so measure the complete word before splitting.
    let next = title[head.len()..].find(' ').map(|n| n + head.len());
    let split = next
        .filter(|&n| n == head.len() || fit(&title[..n]).as_ref() == &title[..n])
        .or_else(|| head.rfind(' '))
        .unwrap_or(head.len());
    let tail = title[split..].trim_start();
    let last = fit(tail);
    let shortened = last.as_ref() != tail;
    (format!("{}\n{last}", &title[..split]), shortened)
}
impl Ui {
    pub(super) fn mod_identity(&self, i: usize, side: f32, cx: &mut Context<Self>) -> AnyElement {
        let m = &self.mods[i];
        let narrow = self.layout_width() < 826.;
        let gap = if narrow { 10. } else { 14. };
        let details = self.width - self.rail() - 58. - if m.cover.is_some() { side + gap } else { 0. };
        let size = if narrow { 17. } else { 19. };
        let full = card_title(&m.name);
        let (title, truncated) = title_lines(cx, &full, details, size, false);
        let mut identity = row()
            .w_full()
            .flex_none()
            .relative()
            .rounded(px(22.))
            .child(skin::surface(skin::Surface::Dialog, 22.))
            .p(px(10.))
            .gap(px(gap));
        if let Some(path) = m.cover.clone() {
            let frame = row()
                .relative()
                .flex_none()
                .justify_center()
                .size(px(side))
                .rounded(px(11.))
                .overflow_hidden()
                .child(cover_art(path, side))
                .child(cover_corners(11., 0x0c0c0d))
                .child(
                    row()
                        .absolute()
                        .bottom(px(7.))
                        .right(px(7.))
                        .rounded_full()
                        .size(px(28.))
                        .justify_center()
                        .bg(rgba(0x080808ea))
                        .child(icon("\u{e8a3}").text_size(px(14.))),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(11.))
                        .id(("cover-expand", i))
                        .border_2()
                        .border_color(rgb(DARK))
                        .cursor_pointer()
                        .hover(|d| d.border_color(rgb(accent())))
                        .tooltip(|_, cx| cx.new(|_| Tip("View full cover")).into())
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.capture = None;
                            s.cover_focus = true;
                            cx.notify();
                        })),
                );
            // The slot stays fixed so the title and controls don't reflow.
            let slot = row().size(px(side)).flex_none().justify_center();
            identity = identity.child(if let Some(dest)=self.effects.target(i){
                slot.relative().child(effects::measure(dest)).child(frame.opacity(0.))
            }else if self.motion.enabled {
                slot.child(frame.with_animation(
                    ("cover-in", i),
                    Animation::new(Duration::from_millis(244)),
                    move |d, t| d.size(px(side * (1. - 0.16 * (1. - t).powi(3)))),
                ))
            } else {
                slot.child(frame)
            });
        }
        let enabled = m.enabled;
        let sub = if !m.badge.is_empty() {
            m.badge.clone()
        } else if !m.author.is_empty() {
            m.author.clone()
        } else {
            variant_label(&m.variant)
        };
        let level = self.motion.level(i, enabled);
        let mut info = col()
            .min_w_0()
            .flex_1()
            .gap(px(3.))
            .pr(px(6.))
            .child(
                div()
                    .id("editor-title")
                    .w_full()
                    .font_family(skin::DISPLAY)
                    .text_size(px(size))
                    .line_height(px(22.))
                    .when(truncated, |d| d.tooltip(move |_, cx| cx.new(|_| DetailTip(full.clone())).into()))
                    .font_weight(FontWeight::BLACK)
                    .italic()
                    .child(title),
            );
        if let Some(id) = m.submission {
            info = info.child(
                row().gap_2().min_w_0()
                    .child(self.creator_link(id, &m.author, None, cx))
                    .when(!m.badge.is_empty(), |d| d.child(text(m.badge.clone(), 12., DIM).truncate())),
            );
        } else if !sub.is_empty() && !sub.eq_ignore_ascii_case(&m.name) {
            info = info.child(
                text(sub, 13., DIM)
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate(),
            );
        }
        info = info
            .child(card_meta::line(Some((m.bytes, false)), m.updated))
            .child(
                row()
                    .gap(px(6.))
                    .child(
                        btn("enable")
                            .px_2()
                            .w(px(if details < 296. { 112. } else { 130. }))
                            .child(if enabled { "Enabled" } else { "Disabled" })
                            .child(self.motion.track(i, enabled))
                            .text_color(rgb(motion::mix(DIM, accent(), level)))
                            .on_click(cx.listener(move |s, _, _, cx| s.switch(i, cx))),
                    )
                    .child(self.star_mod(i, cx).relative().top(px(0.)).right(px(0.)))
                    .child(self.description_button(i, details < if self.tools.settings.repair_alpha && m.outdated { 424. } else { 380. }, cx))
                    .child(self.more_button(true,cx))
                    .when(self.tools.settings.repair_alpha && m.outdated, |d| d.child(action("suggest-repair", "repair", 0xff8100)
                        .when(details >= 494., |d|d.child("Repair"))
                        .when(details < 494., |d|d.w(px(35.)).px_0())
                        .tooltip(|_,cx|cx.new(|_|Tip("Older game references detected · Repair")).into())
                        .on_click(cx.listener(move|s,_,_,cx|s.check_mod(i,false,cx))))),
            );
        identity = identity.child(info);
        if self.motion.enabled {
            identity
                .with_animation(
                    ("identity-in", i),
                    Animation::new(Duration::from_millis(215)),
                    |d, t| d.relative().pl(px(10.+18.*(1.-t).powi(3))).pr(px(10.+18.*(1.-t).powi(3))).top(px(8.*(1.-t).powi(3))),
                )
                .into_any_element()
        } else {
            identity.into_any_element()
        }
    }

    pub(super) fn expanded_cover(&self, cx: &mut Context<Self>) -> Div {
        let Some((i, m, path)) = self.expanded.and_then(|i| {
            let m = self.mods.get(i)?;
            Some((i, m, m.cover.clone()?))
        }) else {
            return div();
        };
        let width = (self.width - 42.).clamp(300., 1600.);
        let height = (self.tools.height - 42.).clamp(240., 1250.);
        let photo = col()
            .size_full()
            .justify_center()
            .items_center()
            .child(crate::covers::artwork(path).w_full().h_full().object_fit(ObjectFit::Contain));
        let stage = row()
            .min_h_0()
            .w_full()
            .flex_1()
            .justify_center()
            .overflow_hidden();
        let stage = if self.motion.enabled {
            stage.child(photo.with_animation(
                ("full-cover", i),
                Animation::new(Duration::from_millis(235)),
                move |d, t| {
                    let zoom = 1. - 0.30 * (1. - t).powi(3);
                    d.w(relative(zoom)).h(relative(zoom))
                },
            ))
        } else {
            stage.child(photo)
        };
        let name = if m.badge.is_empty() {
            card_title(&m.name)
        } else {
            format!("{}  ·  {}", m.badge, card_title(&m.name))
        };
        preferences::modal().bg(rgba(0x000000e5)).child(
            row()
                .absolute()
                .inset_0()
                .justify_center()
                .id("cover-lightbox")
                .cursor_pointer()
                .on_click(cx.listener(|s, _, _, cx| {
                    s.cover_focus = false;
                    cx.notify()
                }))
                .child(
                    col()
                        .h(px(height))
                        .w(px(width))
                        .gap_2()
                        .child(
                            row()
                                .flex_none()
                                .gap_3()
                                .child(
                                    text(
                                        fitted_label(
                                            cx,
                                            &name,
                                            width - 122.,
                                            17.,
                                            FontWeight::BLACK,
                                            true,
                                        ),
                                        17.,
                                        WHITE,
                                    )
                                    .min_w_0()
                                    .flex_1()
                                    .truncate(),
                                )
                                .child(
                                    btn("close-cover")
                                        .child(icon("\u{e711}"))
                                        .child("Close")
                                        .on_click(cx.listener(|s, _, _, cx| {
                                            s.cover_focus = false;
                                            cx.notify()
                                        })),
                                ),
                        )
                        .child(stage),
                ),
        )
    }
}
