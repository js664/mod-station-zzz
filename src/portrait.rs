use super::*;
use std::time::Instant;

const OPEN: f32 = 0.21;
const CLOSE: f32 = 0.13;

#[derive(Default)]
pub(super) struct Lens {
    current: Option<Preview>,
    generation: usize,
    pending: std::collections::HashSet<u64>,
}

#[derive(Clone)]
struct Preview {
    agent: Agent,
    y: f32,
    start: Instant,
    from: f32,
    opening: bool,
    sharp: bool,
}

impl Preview {
    fn amount(&self) -> f32 {
        let duration = if self.opening { OPEN } else { CLOSE };
        let t = (self.start.elapsed().as_secs_f32() / duration).min(1.);
        let target = if self.opening { 1. } else { 0. };
        target + (self.from - target) * (1. - t).powi(3)
    }

    fn draw(&self, height: f32, t: f32) -> Div {
        if t <= 0. {
            return div();
        }
        // Do not magnify a 32px thumbnail while the portrait is loading.
        let size = 27. + if self.sharp { 119. } else { 13. } * t;
        // Grow from the source circle. Keep the name above the bottom edge.
        let top = (self.y - size / 2.).clamp(6., (height - size - 57.).max(6.));
        col()
            .absolute()
            .left(px(17. + 9. * t))
            .top(px(top))
            .items_start()
            .gap_1()
            .opacity(t)
            .child(
                row()
                    .size(px(size))
                    .rounded_full()
                    .bg(rgb(DARK))
                    .border_2()
                    .border_color(rgb(accent()))
                    .shadow_lg()
                    .justify_center()
                    .child(
                        avatar(&self.agent, size - 8.)
                            .text_size(px(size * 0.38))
                            .text_color(rgb(WHITE))
                            .font_weight(FontWeight::BLACK),
                    ),
            )
            .child(
                row()
                    .rounded_full()
                    .bg(rgb(DARK))
                    .px_3()
                    .py_1()
                    .shadow_lg()
                    .border_1()
                    .border_color(rgb(LINE))
                    .opacity((t * 3. - 2.).max(0.))
                    .child(
                        text(self.agent.name.clone(), 15., WHITE)
                            .italic()
                            .font_weight(FontWeight::BLACK),
                    ),
            )
    }
}

impl Lens {
    pub fn hide(&mut self) {
        self.current = None;
    }
}
impl Ui {
    // A new installation has no legacy thumbnail cache. Load the selected
    // character first, then the sidebar in order. Never hold up startup.
    pub(super) fn warm_portraits(&mut self, cx: &mut Context<Self>) {
        let selected = self.agent().id;
        let mut ids: Vec<_> = self.agents.iter().map(|a| a.id)
            .filter(|&id| source_for(id).is_some()).collect();
        ids.sort_by_key(|&id| id != selected);
        for lane in 0..2 {
            let ids: Vec<_> = ids.iter().copied().skip(lane).step_by(2).collect();
            cx.spawn(async move |this, cx| {
                let mut failures = 0;
                for id in ids {
                    if failures >= 3 || this.upgrade().is_none() {
                        break;
                    }
                    if cx.background_executor().spawn(async move {
                        large_path(id).is_file() || portraits(id).is_file()
                    }).await { continue; }
                    if !this.update(cx, |s, _| s.portrait.pending.insert(id)).unwrap_or(false) {
                        continue;
                    }
                    let ok = cx.background_executor().spawn(async move {
                        source_for(id).is_some_and(|source| cache_icon(id, source).is_ok())
                    }).await;
                    if this.update(cx, |s, cx| {
                        s.portrait.pending.remove(&id);
                        if ok {
                            forget(id);
                            if let Some(p) = s.portrait.current.as_mut().filter(|p| p.agent.id == id) {
                                p.sharp = true;
                            }
                            cx.notify();
                        }
                    }).is_err() { break; }
                    failures = if ok { 0 } else { failures + 1 };
                    cx.background_executor().timer(Duration::from_millis(220)).await;
                }
            }).detach();
        }
    }

    fn hover_portrait(&mut self, i: usize, show: bool, w: &Window, cx: &mut Context<Self>) {
        let Some(agent) = self.agents.get(i) else {
            return;
        };
        let id = agent.id;
        let lens = &mut self.portrait;
        let last = lens.current.as_ref().filter(|p| p.agent.name == agent.name);
        if !show && !last.is_some_and(|p| p.opening) {
            return;
        }
        let from = last.map_or(0., Preview::amount);
        let y = if show {
            w.mouse_position().y.into()
        } else {
            last.unwrap().y
        };
        lens.current = if !show && !self.motion.enabled {
            None
        } else {
            Some(Preview {
                agent: agent.clone(),
                y,
                start: Instant::now(),
                from,
                opening: show,
                sharp: large_path(id).is_file(),
            })
        };
        lens.generation = lens.generation.wrapping_add(1);
        if show
            && let Some(source) = source_for(id)
            && !lens.pending.contains(&id)
            && !large_path(id).is_file()
        {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(95))
                    .await;
                let start = this
                    .update(cx, |s, _| {
                        let lens = &mut s.portrait;
                        lens.current
                            .as_ref()
                            .is_some_and(|p| p.opening && p.agent.id == id)
                            && lens.pending.insert(id)
                    })
                    .unwrap_or(false);
                if !start {
                    return;
                }
                let ok = cx
                    .background_executor()
                    .spawn(async move { cache_icon(id, source).is_ok() })
                    .await;
                let _ = this.update(cx, |s, cx| {
                    let lens = &mut s.portrait;
                    // Failed requests may be retried on the next hover.
                    lens.pending.remove(&id);
                    if ok {
                        forget(id)
                    }
                    if ok
                        && let Some(p) = lens.current.as_mut()
                        && p.opening
                        && p.agent.id == id
                    {
                        p.sharp = true;
                        p.from = p.amount() * 13. / 119.;
                        p.start = Instant::now();
                        lens.generation = lens.generation.wrapping_add(1);
                        cx.notify()
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    pub(super) fn sidebar_portrait(
        &self,
        i: usize,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let agent = &self.agents[i];
        let image = row()
            .size(px(29.))
            .justify_center()
            .rounded_full()
            .bg(rgb(if selected { DARK } else { 0x29292c }))
            .flex_none()
            .child(avatar(agent, 25.));
        if categories::is_type(agent.id) {
            return image.into_any_element();
        }
        image
            .id(("avatar-lens", i))
            .on_click(cx.listener(move |s,e:&ClickEvent,_,cx|{
                if let ClickEvent::Mouse(click)=e && click.up.click_count==2 {
                    cx.stop_propagation();s.portrait_press(i,2,cx)
                }
            }))
            .on_hover(cx.listener(move |s, on: &bool, w, cx| s.hover_portrait(i, *on, w, cx)))
            .on_scroll_wheel(cx.listener(move |s, _, w, cx| s.hover_portrait(i, false, w, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, _, w, cx| s.hover_portrait(i, false, w, cx)),
            )
            .into_any_element()
    }

    pub(super) fn portrait_preview(&self) -> Option<AnyElement> {
        let p = self.portrait.current.as_ref()?;
        let height = self.tools.height;
        if !self.motion.enabled {
            return Some(p.draw(height, 1.).into_any_element());
        }
        if !p.opening && p.amount() <= 0. {
            return None;
        }
        let p = p.clone();
        let duration = if p.opening { OPEN } else { CLOSE };
        // This overlay is deliberately passive so the hit target stays the original avatar.
        Some(
            div()
                .with_animation(
                    ("portrait", self.portrait.generation),
                    Animation::new(Duration::from_secs_f32(duration)),
                    move |_, _| p.draw(height, p.amount()),
                )
                .into_any_element(),
        )
    }
}

// GameBanana category IDs mapped to Enka.Network's ZZZ CircleIcon entries.
// Only fetch a portrait when the user rests the pointer on its avatar.
fn icon_number(id: u64) -> Option<&'static str> {
    Some(match id {
        30309 => "18",   // Von Lycaon
        30335 => "22",   // Alexandrina Sebastiane
        30336 => "01",   // Anby Demara
        30337 => "15",   // Anton Ivanov
        30338 => "16",   // Ben Bigger
        30339 => "10",   // Billy Kid
        30340 => "09",   // Corin Wickes
        30341 => "21",   // Ellen Joe
        30342 => "20",   // Grace Howard
        30343 => "14",   // Koleda Belobog
        30344 => "27",   // Luciana de Montefio
        30345 => "11",   // Nekomiya Mana
        30346 => "12",   // Nicole Demara
        30347 => "28",   // Piper Wheel
        30348 => "05",   // Soldier 11
        30349 => "17",   // Soukaku
        30350 => "23",   // Zhu Yuan
        30577 => "30",   // Seth Lowell
        30578 => "29",   // Qingyi
        30579 => "13",   // Hoshimi Miyabi
        30580 => "24",   // Jane Doe
        32164 => "25",   // Caesar King
        32531 => "32",   // Burnice White
        33018 => "31",   // Yanagi Tsukishiro
        33590 => "26",   // Lighter
        34036 => "35",   // Asaba Harumasa
        34740 => "36",   // Astra Yao
        35123 => "37",   // Evelyn Chevalier
        35673 => "38",   // Pulchra Fellini
        35835 => "40",   // Soldier 0 Anby
        36133 => "39",   // Trigger
        36560 => "41",   // Vivian Banshee
        36836 => "42",   // Hugo Vlad
        37289 => "44",   // Yixuan
        37308 => "45",   // Pan Yinhu
        37309 => "43",   // Ju Fufu
        38177 => "47",   // Yuzuha Ukinami
        38196 => "46",   // Alice Thymefield
        39338 => "48",   // Seed
        39946 => "49",   // Orphie Magnusson
        40360 => "51",   // Komano Manato
        40361 => "50",   // Lucia Elowen
        40880 => "52",   // Yidhari Murphy
        41303 => "54",   // Dialyn
        41775 => "53",   // Banyue
        42116 => "55",   // Ye Shunguang
        42118 => "56",   // Zhao
        43003 => "58",   // Sunna
        43004 => "57",   // Aria
        43311 => "59",   // Nangong Yu
        44398 => "60",   // Cissia
        45448 => "61",   // Promeia
        46113 => "62",   // Starlight Billy
        46552 => "65",   // Norma Hollowell
        46553 => "64",   // Velina Airgid
        46646 => "63",   // Pyrois
        47714 => "67",   // Remielle Dan
        47715 => "66",   // Sigrid de L'Azur
        49001 => "1611", // Claret Flint
        49002 => "68",   // Roxy Ifrita Pryce
        50547 => "1641", // Phoenix Reffaella
        50548 => "1631", // Severian Lowell
        52084 => "1601", // Sunbringer
        52088 => "1661", // Robin
        52089 => "1651", // Kafka

        _ => return None,
    })
}
pub fn large_path(id: u64) -> std::path::PathBuf {
    home().join("Portraits").join(format!("{id}.png"))
}
enum Source {
    Circle(&'static str),
    // Belle and Wise have no CircleIcon entry. Use the official character
    // illustrations listed on the Biligame ZZZ wiki, framed around the face.
    Proxy(&'static str, (u32, u32), (u32, u32, u32)),
}
fn source_for(id: u64) -> Option<Source> {
    match id {
        30334 => Some(Source::Proxy(
            "8/85/3hqxmcrfg42v81e57yqsdcwso6v68gc.png",
            (652, 2000),
            (179, 17, 321),
        )),
        30316 => Some(Source::Proxy(
            "c/c8/es9rypltaohgddkbrdnvkxzv99eoqcj.png",
            (892, 2348),
            (181, 17, 346),
        )),
        _ => icon_number(id).map(Source::Circle),
    }
}
fn cache_icon(id: u64, source: Source) -> anyhow::Result<()> {
    use std::io::{Cursor, Read};
    let (url, limit) = match source {
        Source::Circle(n) => (
            format!("https://enka.network/ui/zzz/IconRoleCircle{n}.png"),
            512 * 1024,
        ),
        Source::Proxy(path, ..) => (
            format!("https://patchwiki.biligame.com/images/zzz/{path}"),
            3 * 1024 * 1024,
        ),
    };
    let mut bytes = Vec::new();
    static CLIENT: std::sync::LazyLock<reqwest::Result<reqwest::blocking::Client>> =
        std::sync::LazyLock::new(|| reqwest::blocking::Client::builder()
            .user_agent(concat!("ModStation/", env!("CARGO_PKG_VERSION")))
            .https_only(true)
            .timeout(Duration::from_secs(12))
            .build());
    CLIENT.as_ref().map_err(|e| anyhow::anyhow!("{e}"))?
        .get(url)
        .send()?
        .error_for_status()?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() as u64 <= limit, "Oversize portrait");
    let fmt = ::image::ImageFormat::Png;
    let (w, h) = ::image::ImageReader::with_format(Cursor::new(&bytes), fmt).into_dimensions()?;
    match source {
        Source::Circle(_) => {
            anyhow::ensure!(
                (96..=512).contains(&w) && w == h,
                "Unexpected portrait size"
            );
            ::image::load_from_memory_with_format(&bytes, fmt)?;
        }
        Source::Proxy(_, dims, (x, y, side)) => {
            anyhow::ensure!(dims == (w, h), "Unexpected illustration size");
            let portrait =
                ::image::load_from_memory_with_format(&bytes, fmt)?.crop_imm(x, y, side, side);
            bytes.clear();
            portrait.write_to(&mut Cursor::new(&mut bytes), fmt)?;
        }
    }
    let path = large_path(id);
    fs::create_dir_all(path.parent().unwrap())?;
    atomic(&path, &bytes)
}
#[cfg(test)]
mod tests {
    #[test]
    fn distinct_portraits_for_alternate_characters() {
        let mut icons = std::collections::HashSet::new();
        let data: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("agents.json")).unwrap();
        for a in data {
            assert!(super::source_for(a["_idRow"].as_u64().unwrap()).is_some());
            if let Some(icon) = super::icon_number(a["_idRow"].as_u64().unwrap()) {
                assert!(icons.insert(icon));
            }
        }
        assert_eq!(icons.len(), 65);
    }
}

// Avatars are reused by the sidebar, preset bar and quick window on the UI
// thread. Resolve their files once and retry misses after a short interval.
type CachedPortraits =
    std::collections::HashMap<(u64, bool), (Instant, Option<std::path::PathBuf>)>;
thread_local! {
    static PATHS: std::cell::RefCell<CachedPortraits> = std::cell::RefCell::new(CachedPortraits::new());
}
pub(super) fn cached_path(id: u64, large: bool) -> Option<std::path::PathBuf> {
    PATHS.with_borrow_mut(|cache| {
        let entry = cache.entry((id, large));
        if let std::collections::hash_map::Entry::Occupied(ref v) = entry {
            let (at, path) = v.get();
            let ttl = if path.is_some() { 60 } else { 2 };
            if at.elapsed() < Duration::from_secs(ttl) {
                return path.clone();
            }
        }
        let small = portraits(id);
        let big = large_path(id);
        let order = if large { [big, small] } else { [small, big] };
        let path = order.into_iter().find(|p| p.is_file());
        entry.insert_entry((Instant::now(), path.clone()));
        path
    })
}
fn forget(id: u64) {
    PATHS.with_borrow_mut(|cache| {
        cache.remove(&(id, false));
        cache.remove(&(id, true));
    })
}
