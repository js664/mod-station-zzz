#![windows_subsystem = "windows"]
mod alerts;
mod appearance;
mod covers;
mod recent;
mod mouse;
mod feedback;
mod discover;
mod wardrobe;
mod controls;
mod drop_install;
mod effects;
mod app_updates;
mod bookmarks;
mod bulk;
mod card_meta;
mod categories;
mod character_order;
mod collection;
mod creator;
mod description;
mod download;
mod gallery;
mod folders;
mod install_status;
mod instance;
mod key_defaults;
mod library;
mod library_controls;
mod library_downloads;
mod library_power;
mod library_watch;
mod manager;
mod motion;
mod original_files;
mod polish;
mod portrait;
mod preferences;
mod preset_bar;
mod preset_cards;
mod preset_edit;
mod presets;
mod queue;
mod quick;
mod selection;
mod shortcut_grid;
mod skin;
mod setup;
mod skin_settings;
mod transfer;
mod updates;
use skin::{Face, action, control};
mod other;
mod outfit_ui;
mod repair;
mod repair_ui;
mod storage;
mod swap_ui;
use std::collections::VecDeque;
mod store;
use gpui::{AnimationExt, prelude::*, *};
use library::*;
use std::{
    fs,
    process::Command,
    sync::mpsc::{self, Receiver},
    time::Duration,
};
use store::{FileChoice, Listing, Msg, Rating, StoreSort};

const BG: u32 = 0x121213;
const SIDE: u32 = 0x151515;
const PANEL: u32 = 0x303030;
const LINE: u32 = 0x3c3c3c;
const DIM: u32 = 0xbcbcbf;
const WHITE: u32 = 0xffffff;
pub const DEFAULT_ACCENT: u32 = 0xd4fc00;
// Native button canvases and GPUI views are painted on the same UI thread.
// Set the frame color once before building the single application window.
thread_local! {
    static FRAME_ACCENT: std::cell::Cell<u32> = const { std::cell::Cell::new(DEFAULT_ACCENT) };
}
fn accent() -> u32 {
    FRAME_ACCENT.get()
}
fn accent_light() -> u32 {
    motion::mix(accent(), WHITE, 0.4)
}
const DARK: u32 = 0x080808;
fn row() -> Div {
    div().flex().items_center()
}
fn col() -> Div {
    div().flex().flex_col()
}
fn text(s: impl Into<SharedString>, sz: f32, c: u32) -> Div {
    div()
        .when(sz >= 16., |d| d.font_family(skin::DISPLAY).italic().font_weight(FontWeight::BLACK))
        .text_size(px(sz))
        .text_color(rgb(c))
        .whitespace_nowrap()
        .child(s.into())
}
// GPUI 0.2 can clip the end of a bold run inside a shrinking flex item
// before it inserts the ellipsis. Match the font used to draw the label.
fn fitted_label(
    cx: &App,
    value: &str,
    width: f32,
    size: f32,
    weight: FontWeight,
    italic: bool,
) -> SharedString {
    let mut font = font(if italic && weight == FontWeight::BLACK { skin::DISPLAY } else { "Segoe UI" });
    font.weight = weight;
    if italic {
        font = font.italic();
    }
    let mut wrapper = cx.text_system().line_wrapper(font, px(size));
    wrapper.truncate_line(
        value.to_owned().into(),
        px((width - 3.).max(20.)),
        "…",
        &mut vec![],
    )
}
fn icon(s: &'static str) -> Div {
    div()
        .font_family("Segoe Fluent Icons")
        .not_italic()
        .font_weight(FontWeight::NORMAL)
        .text_size(px(15.))
        .child(s)
}
fn btn(id: impl Into<ElementId>) -> Stateful<Div> {
    control(id, Face::Black)
}
fn primary(id: &'static str) -> Stateful<Div> {
    control(id, Face::Accent)
}
fn avatar(a: &Agent, n: f32) -> Div {
    if categories::is_type(a.id) {
        return row()
            .size(px(n))
            .flex_none()
            .rounded(px(7.))
            .bg(rgb(PANEL))
            .justify_center()
            .text_color(rgb(accent()))
            .child(icon(categories::glyph(a.id)));
    }
    let path = portrait::cached_path(a.id, n > 46.);
    row()
        .size(px(n))
        .flex_none()
        .rounded(px(n / 2.))
        .overflow_hidden()
        .justify_center()
        .bg(rgb(0x343434))
        .map(|d| {
            if let Some(p) = path {
                d.child(
                    img(p)
                        .size_full()
                        .rounded(px(n / 2.))
                        .object_fit(ObjectFit::Cover),
                )
            } else {
                d.child(a.name.chars().next().unwrap_or('?').to_string())
            }
        })
}
#[derive(Clone, Copy, PartialEq)]
enum Field {
    None,
    Library,
    Search,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Job {
    #[serde(default)]
    restore: Option<usize>,
    #[serde(default)]
    retried: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    skipped: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    texture_base: Option<String>,
    replace: Option<updates::Source>,
    agent: String,
    listing: Listing,
    file: FileChoice,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
enum Outcome {
    Installed,
    Failed(String),
    Cancelled,
}
fn size_label(n: u64) -> String {
    if n < 1_000_000 {
        format!("{} KB", n.div_ceil(1000))
    } else {
        format!("{:.1} MB", n as f64 / 1e6)
    }
}
// Preserve the upper part of portrait covers. GPUI computes the natural
// height from the absolute width once the image is ready. The minimum
// height keeps landscape images filling the square with a centered crop.
fn cover_art(path: std::path::PathBuf, side: f32) -> Div {
    row()
        .flex_none()
        .size(px(side))
        .items_start()
        .justify_center()
        .overflow_hidden()
        .child(
            covers::artwork(path)
                .flex_none()
                .w(px(side))
                .min_h(px(side))
                .object_fit(ObjectFit::Cover),
        )
}
// GPUI clips an overflowing image to a rectangle. Mask just the corners
// so the image and the selection ring keep the same silhouette on zoom.
fn cover_corners(radius: f32, surface: u32) -> Div {
    div()
        .absolute()
        .left(px(-12.))
        .right(px(-12.))
        .top(px(-12.))
        .bottom(px(-12.))
        .rounded(px(radius + 12.))
        .border_12()
        .border_color(rgb(surface))
}
fn job_cover(j: &Job) -> Div {
    let path = store::card_cover(j.listing.id);
    let frame = row()
        .size(px(44.))
        .justify_center()
        .overflow_hidden()
        .flex_none()
        .rounded(px(9.))
        .bg(rgb(DARK));
    let art = if j.listing.id > 0 && path.is_file() {
        frame
            .relative()
            .child(cover_art(path, 44.))
            .child(cover_corners(9., DARK))
    } else if j.file.id == 0 {
        frame.child(
            icon("\u{eda2}")
                .text_size(px(19.))
                .text_color(rgb(0x86cfff)),
        )
    } else {
        frame.child(svg().path("banana").size(px(22.)).text_color(rgb(0xffdb26)))
    };
    row().flex_none().relative().size(px(52.)).justify_center()
        .child(skin::card(13., None)).child(art)
}
fn job_info(j: &Job, status: &str, offset: usize, width: f32, cx: &App) -> impl IntoElement {
    let title = format!("{}  ·  {}", j.agent, j.listing.name);
    let warning = status == "Installed" && !j.skipped.is_empty();
    let detail = if warning {
        format!("Installed · {}   /   {}", j.skipped, j.file.name)
    } else {
        format!("{status}   /   {}", j.file.name)
    };
    let hint = format!("{title}\n{detail}");
    row()
        .id(("job-hint", offset))
        .flex_1()
        .min_w_0()
        .gap_3()
        .tooltip(move |_, cx| cx.new(|_| polish::DetailTip(hint.clone())).into())
        .child(job_cover(j))
        .child(
            col()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    text(
                        fitted_label(cx, &title, width, 14., FontWeight::BOLD, false),
                        14.,
                        WHITE,
                    )
                    .truncate()
                    .font_weight(FontWeight::BOLD),
                )
                .child(
                    text(
                        fitted_label(cx, &detail, width, 12., FontWeight::NORMAL, false),
                        12.,
                        if warning { 0xffb565 } else { 0xd0d0d2 },
                    )
                    .truncate(),
                ),
        )
}
fn outfit_hint(needed: repair::outfit_requirements::Requirement) -> Div {
    row()
        .gap_2()
        .px_3()
        .py_2()
        .flex_none()
        .min_w_0()
        .bg(rgb(0x252621))
        .rounded(px(11.))
        .child(icon("\u{e946}").text_color(rgb(0xffdf55)))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .text_size(px(13.))
                .font_weight(FontWeight::BOLD)
                .line_height(px(18.))
                .text_color(rgb(WHITE))
                .child(needed.guidance()),
        )
}

fn progress_label(n: u64, total: u64, speed: f64) -> String {
    if n == total {
        return "Verifying archive…".into();
    }
    if speed <= 0. {
        return format!("{} / {}", size_label(n), size_label(total));
    }
    let eta = ((total.saturating_sub(n)) as f64 / speed.max(1.)).ceil() as u64;
    let time = if eta >= 60 {
        format!("{}m {}s", eta / 60, eta % 60)
    } else {
        format!("{eta}s")
    };
    format!(
        "{:.0}%    {} / {}   ·   {}/s   ·   {time} left",
        100. * n as f64 / total as f64,
        size_label(n),
        size_label(total),
        size_label(speed as u64)
    )
}

struct Ui {
    tools: manager::Tools,
    wardrobe: wardrobe::State,
    controls: controls::State,
    dropped: drop_install::State,
    effects: effects::State,
    folders: folders::State,
    preset_bar: preset_bar::Bar,
    preset_edit: Option<preset_edit::Editor>,
    picks: selection::Selection,
    cover_editor: Option<covers::Editor>,
    recent_outfits: recent::State,
    mouse: mouse::State,
    fx: feedback::State,
    app_update: app_updates::Updater,
    prefs: bool,
    repair_prompt: bool,
    quick: Option<WindowHandle<quick::Quick>>,
    appearance: bool,
    pending_reload: bool,
    cover_focus: bool,
    alerts: alerts::Alerts,
    swaps: swap_ui::Swaps,
    reading: description::Reading,
    outfit: outfit_ui::Picker,
    portrait: portrait::Lens,
    types: categories::Picker,
    other: other::View,
    motion: motion::Motion,
    check: repair_ui::Panel,
    gallery: gallery::Gallery,
    active: Option<Job>,
    waiting: VecDeque<Job>,
    downloads: queue::Downloads,
    imports: transfer::Panel,
    recent: VecDeque<(Job, Outcome)>,
    show_queue: bool,
    general: bool,
    destination: String,
    storage: storage::Storage,
    deletion: storage::Deletion,

    focus: FocusHandle,
    agents: Vec<Agent>,
    character_refresh: character_order::Refresh,
    sidebar_scroll: ScrollHandle,
    card_scroll: ScrollHandle,
    selected: usize,
    mods: Vec<Item>,
    expanded: Option<usize>,
    shortcut_anchor: Option<(std::path::PathBuf, usize)>,
    capture: Option<(usize, usize)>,
    undo: Option<Undo>,
    toggles: VecDeque<collection::Moves>,
    status: String,
    error: bool,
    field: Field,
    filter: String,
    shop: bool,
    query: String,
    page: usize,
    sort: StoreSort,
    library_flyout: Option<library_controls::Flyout>,
    sort_menu: bool,
    rating: Rating,
    next: bool,
    discovery: discover::State,
    creator: Option<creator::View>,
    catalog: Option<bookmarks::CatalogView>,
    results: Vec<Listing>,
    pending_covers: std::collections::BTreeSet<u64>,
    shop_covers: std::collections::BTreeMap<u64, Option<std::path::PathBuf>>,
    detail: Option<Listing>,
    files: Vec<FileChoice>,
    rx: Option<Receiver<Msg>>,
    busy: bool,
    transfer: Option<store::Transfer>,
    ticket: usize,
    transfer_status: String,
    transfer_title: String,
    feed: UniformListScrollHandle,
    active_query: String,
    hovered: Option<(bool, usize)>,
    width: f32,
    confirm: bool,
    page_failed: bool,
    serial: usize,
    progress: f32,
}
// A section header takes a scroll slot even if all its rows are folded.
// Search temporarily exposes matching rows without changing saved folds.
fn sidebar_rows(
    agents: &[Agent],
    settings: &collection::Settings,
    filter: &str,
) -> Vec<(usize, usize)> {
    let query = filter.to_lowercase();
    let mut slot = 0;
    let mut previous = None;
    let mut visible = Vec::new();
    for (index, agent) in agents.iter().enumerate() {
        if !query.is_empty() && !agent.name.to_lowercase().contains(&query) {
            continue;
        }
        // The fixed shortcut lives outside the scrollable list. It can still
        // be reached by typing its name and pressing Enter.
        if agent.id == other::ID {
            if !query.is_empty() {
                visible.push((index, 0));
            }
            continue;
        }
        let group = settings.group(agent);
        if previous != Some(group) {
            previous = Some(group);
            slot += 1;
        }
        if query.is_empty() && settings.folded(group) {
            continue;
        }
        visible.push((index, slot));
        slot += 1;
    }
    visible
}

#[cfg(test)]
mod sidebar_tests {
    #[test]
    fn navigation_accounts_for_folded_headers_and_search() {
        let mut settings = super::collection::Settings::default();
        settings.agents.insert("Belle".into());
        settings.show_types = false;
        let agents = [("Belle", 1), ("UI", 30395), ("Anby", 2), ("Jane", 3)].map(|(name, id)| {
            super::Agent {
                name: name.into(),
                id,
                count: 0,
            }
        });
        assert_eq!(
            super::sidebar_rows(&agents, &settings, ""),
            [(0, 1), (2, 4), (3, 5)]
        );
        settings.fold_favorites = true;
        settings.fold_characters = true;
        assert!(super::sidebar_rows(&agents, &settings, "").is_empty());
        assert_eq!(
            super::sidebar_rows(&agents, &settings, "E"),
            [(0, 1), (3, 3)]
        );
        assert_eq!(super::sidebar_rows(&agents, &settings, "ui"), [(1, 1)]);
    }
}

impl Ui {
    fn new(cx: &mut Context<Self>) -> Self {
        let tools = manager::Tools::new();
        let mut agents = agents();
        tools.settings.order(&mut agents);
        Self::classify(cx);
        let last = fs::read_to_string(home().join("selected")).unwrap_or("Jane Doe".into());
        let selected = agents
            .iter()
            .position(|a| a.name.eq_ignore_ascii_case(other::route(last.trim())))
            .unwrap_or(0);
        let mut mods = items(&agents[selected].name);
        tools.settings.decorate(&mut mods);
        let mut ui = Self {
            tools,
            wardrobe: Default::default(),
            controls: Default::default(),
            dropped: Default::default(),
            effects: Default::default(),
            folders: Default::default(),
            preset_bar: Default::default(),
            preset_edit: None,
            picks: Default::default(),
            cover_editor: None,
            recent_outfits: recent::State::load(),
            mouse: Default::default(),
            fx: Default::default(),
            app_update: Default::default(),
            prefs: false,
            repair_prompt: false,
            quick: None,
            appearance: false,
            pending_reload: false,
            cover_focus: false,
            alerts: alerts::Alerts::new(),
            swaps: Default::default(),
            reading: Default::default(),
            outfit: Default::default(),
            portrait: Default::default(),
            motion: Default::default(),
            check: Default::default(),
            focus: cx.focus_handle(),
            gallery: Default::default(),
            active: None,
            waiting: VecDeque::new(),
            downloads: Default::default(),
            imports: Default::default(),
            recent: VecDeque::new(),
            show_queue: false,
            general: false,
            types: Default::default(),
            other: Default::default(),
            destination: String::new(),
            deletion: Default::default(),
            storage: Default::default(),
            agents,
            character_refresh: character_order::Refresh::new(),
            sidebar_scroll: ScrollHandle::new(),
            card_scroll: ScrollHandle::new(),
            selected,
            expanded: None,
            shortcut_anchor: None,
            mods,
            capture: None,
            undo: None,
            toggles: Default::default(),
            status: if root().is_dir() {
                "Press F10 in ZZZ to apply changes".into()
            } else {
                "ZZMI Mods folder unavailable".into()
            },
            error: !root().is_dir(),
            field: Field::None,
            filter: String::new(),
            shop: false,
            query: String::new(),
            page: 1,
            sort: StoreSort::Newest,
            library_flyout: None,
            sort_menu: false,
            rating: Rating::load(),
            next: false,
            discovery: Default::default(),
            creator: None,
            catalog: None,
            results: vec![],
            pending_covers: Default::default(),
            shop_covers: Default::default(),
            detail: None,
            files: vec![],
            rx: None,
            busy: false,
            transfer: None,
            ticket: 0,
            transfer_status: String::new(),
            transfer_title: String::new(),
            feed: UniformListScrollHandle::new(),
            active_query: String::new(),
            hovered: None,
            width: 778.,
            confirm: false,
            page_failed: false,
            serial: 0,
            progress: 0.,
        };
        skin_settings::remember();
        ui.reconcile_presets();
        preset_edit::remember(&ui.tools.settings);
        ui.reveal_agent();
        if let Some(message) = setup::channel_notice() {
            ui.preset_notice(message.into(), false, cx);
        }
        ui
    }
    fn agent(&self) -> &Agent {
        &self.agents[self.selected]
    }
    fn say(&mut self, s: impl Into<String>, err: bool) {
        self.status = s.into();
        if !err && self.status.contains("· Press F10") {
            self.pending_reload = true;
        }
        self.error = err
    }
    fn refresh(&mut self) {
        self.tools.indexed = None;
        self.tools.index_epoch = self.tools.index_epoch.wrapping_add(1);
        self.alerts.dirty = true;
        self.character_refresh.dirty = true;
        let name = self.agent().name.clone();
        let expanded = self
            .expanded
            .and_then(|i| self.mods.get(i))
            .map(|m| m.path.clone());
        self.agents = agents();
        self.tools.settings.order(&mut self.agents);
        self.selected = self.agents.iter().position(|a| a.name == name).unwrap_or(0);
        self.motion.clear();
        self.mods = items(&self.agent().name);
        self.tools.settings.decorate(&mut self.mods);
        self.refresh_preset_views();
        self.reconcile_presets();
        self.preset_bar.refresh_menu();
        if self.picks.active
            && self.picks.paths.iter().any(|p| {
                !self.mods.iter().any(|m| {
                    &m.path == p
                        && (!self.is_other()
                            || self.other.filter.is_none()
                            || self.other.filter == m.kind)
                })
            })
        {
            self.exit_selection();
        }
        self.tools.menu = None;
        self.library_flyout = None;
        self.expanded = expanded.and_then(|p| self.mods.iter().position(|m| m.path == p));
        if self.expanded.is_none() {
            self.cover_focus = false;
        }
        self.capture = None;
    }
    fn reset_panels(&mut self) {
        self.recent_outfits.dismiss();
        self.library_flyout = None;
        self.outfit.dismiss();
        self.preset_bar.close();
        self.preset_bar.clear_notice();
        self.cover_focus = false;
        self.tools.page = None;
        self.tools.typing = false;
        self.tools.menu = None;
        self.check.open = false;
        self.storage.open = false;
        self.show_queue = false;
        self.exit_selection();
        self.field = Field::None;
        self.capture = None;
        self.confirm = false;
    }
    fn reveal_agent(&self) {
        if self.is_other() {
            return;
        }
        if let Some((_, row)) = sidebar_rows(&self.agents, &self.tools.settings, &self.filter)
            .into_iter()
            .find(|&(i, _)| i == self.selected)
        {
            self.sidebar_scroll.scroll_to_item(row + usize::from(self.folder_section_visible()));
        }
    }
    fn navigate_sidebar(&mut self, key: &str, cx: &mut Context<Self>) {
        let rows = sidebar_rows(&self.agents, &self.tools.settings, &self.filter);
        if key == "enter" && !self.filter.is_empty() && let Some(i) = self.first_folder_hit(rows.is_empty()) {
            self.filter.clear();
            self.open_folder(i,cx);
            return;
        }
        let no_match = !self.filter.is_empty() && !rows.iter().any(|&(i, _)| i == self.selected);
        let next = match key {
            "enter" => rows.first(),
            "up" => rows
                .iter()
                .rev()
                .find(|&&(i, _)| no_match || i < self.selected),
            "down" => rows.iter().find(|&&(i, _)| no_match || i > self.selected),
            _ => None,
        };
        if let Some(&(i, _)) = next {
            self.select(i, cx);
        }
    }
    fn toggle_pin(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(a) = self.agents.get(i) else { return };
        if a.id == other::ID {
            return;
        }
        let name = a.name.clone();
        let current = self.agent().name.clone();
        if !self.tools.settings.agents.remove(&name) {
            self.tools.settings.agents.insert(name);
        }
        self.save_tools();
        self.agents = agents();
        self.tools.settings.order(&mut self.agents);
        self.selected = self
            .agents
            .iter()
            .position(|a| a.name == current)
            .unwrap_or(0);
        self.portrait.hide();
        self.motion.scroll_home(&self.sidebar_scroll);
        self.chime(false);
        cx.notify();
    }
    fn select(&mut self, i: usize, cx: &mut Context<Self>) {
        self.select_library(i, false, cx)
    }
    fn select_library(&mut self, i: usize, from_folder: bool, cx: &mut Context<Self>) {
        self.folders.team = None;
        self.folders.editor_from_folder = false;
        self.alerts.dirty = true;
        if self.selected != i || self.shop || self.expanded.is_some() {
            self.navigation_sound();
        }
        self.portrait.hide();
        // A sidebar selection always navigates to local mods, even from a character store.
        self.show_queue = false;
        self.busy = false;
        self.discard_creator();
        self.shop = false;
        self.catalog = None;
        self.general = false;
        self.results.clear();
        self.rx = None;
        self.detail = None;
        self.serial = self.serial.wrapping_add(1);
        self.reset_panels();
        self.selected = i;
        if self.is_other() {
            self.other.filter = None;
        }
        self.card_scroll = ScrollHandle::new();
        if !from_folder {
            self.reveal_agent();
        }
        self.capture = None;
        self.field = Field::None;
        self.motion.clear();
        self.mods = items(&self.agent().name);
        self.tools.settings.decorate(&mut self.mods);
        self.reconcile_presets();
        self.tools.menu = None;
        self.expanded = None;
        self.confirm = false;
        self.hovered = None;
        self.page = 1;
        self.query.clear();
        let _ = fs::create_dir_all(home());
        let _ = fs::write(home().join("selected"), &self.agent().name);
        self.say("Press F10 in ZZZ to apply changes", false);
        cx.notify()
    }
    fn switch(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.outfit.busy || self.storage.deleting {
            self.say("Finish the current mod operation first", true);
            cx.notify();
            return;
        }
        self.switch_in(i, None, cx)
    }
    // A folder spans several characters. Resolve the mod in its own library so smart
    // switching and presets use that character without navigating away from the grid.
    fn switch_in(&mut self, i: usize, source: Option<(usize, &[Item])>, cx: &mut Context<Self>) {
        let (agent_index, mods) = source.unwrap_or((self.selected, &self.mods));
        let agent = &self.agents[agent_index];
        let name = agent.name.clone();
        let state = !mods[i].enabled;
        let needed = mods[i].requirement.filter(|_| state);
        let result = (|| -> anyhow::Result<_> {
            let m = &mods[i];
            if state {wardrobe::ensure_allowed(&self.tools.settings,&m.path)?;}
            let mut ids =
                if state && !self.tools.settings.manual && !categories::is_type(agent.id) {
                    repair::conflicting(
                        &m.path,
                        mods
                            .iter()
                            .enumerate()
                            .filter(|(_, o)| o.enabled)
                            .map(|(i, o)| (i, o.path.clone()))
                            .collect(),
                    )?
                } else {
                    vec![]
                };
            if state
                && mods.iter().enumerate().any(|(j, o)| {
                    o.enabled
                        && !ids.contains(&j)
                        && m.keys.first().is_some_and(|k| {
                            o.keys.iter().any(|x| {
                                x.file.file_name() == k.file.file_name()
                                    && fs::read(&x.file).ok() == fs::read(&k.file).ok()
                            })
                        })
                })
            {
                anyhow::bail!("Identical mod already enabled")
            }
            ids.push(i);
            let plan = ids
                .iter()
                .map(|&j| {
                    let p = &mods[j].path;
                    Ok((p.clone(), collection::opposite(p)?))
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            anyhow::ensure!(
                !queue::overlaps(&plan, self.active.as_ref()),
                "Wait for this mod update to finish"
            );
            skin_settings::remember();
            let undo = collection::commit(&plan)?;
            Ok((plan, undo))
        })();
        match result {
            Ok((plan, undo)) => {
                self.alerts.dirty = true;
                if !matches!(&self.undo,Some(Undo::Batch(previous)) if self.toggles.back()==Some(previous)){self.toggles.clear()}
                if self.toggles.len()==20{self.toggles.pop_front();}
                self.toggles.push_back(undo.clone());
                self.undo = Some(Undo::Batch(undo));
                let count = plan.len() - 1;
                self.recent_outfits.record(&plan, false);
                for (from, to) in plan {
                    self.folder_moved(&from, &to);
                    if let Some(j) = self.mods.iter().position(|m| m.path == from) {
                        self.mods[j].moved(to);
                        self.motion.flip(j, self.mods[j].enabled);
                    }
                }
                self.capture = None;
                self.confirm = false;
                self.leave_edited_preset_for(&name);
                self.changed_agent(name);
                self.switch_sound(state);
                let label = if count > 0 {
                    format!("Switched off {count}")
                } else if state {
                    "Enabled".into()
                } else {
                    "Disabled".into()
                };
                if let Some(needed) = needed {
                    let name = match needed.kind {
                        repair::outfit_requirements::Kind::Hat => {
                            format!("Soaring Crane + {}", needed.name)
                        }
                        _ => format!("Equip {}", needed.name),
                    };
                    self.say(format!("{name} · Press F10 in ZZZ"), false);
                } else {
                    self.say(format!("{label} · Press F10 in ZZZ"), false)
                }
            }
            Err(e) => self.say(e.to_string(), true),
        }
        if self.clean_library() {
            self.preset_notice(self.status.clone(), self.error, cx);
        }
        cx.notify()
    }
    fn undo(&mut self, cx: &mut Context<Self>) {
        if matches!(self.undo, Some(Undo::Preset(..))) {
            // Validate again even if an external editor changed a folder
            // while this window stayed active.
            if self.reconcile_presets() {
                self.refresh();
                cx.notify();
                return;
            }
        }
        if matches!(&self.undo,Some(Undo::Preset(moves,_,_)|Undo::Batch(moves)) if queue::overlaps(moves,self.active.as_ref()))
        {
            self.say("An update is replacing this mod · Wait to undo", true);
            cx.notify();
            return;
        }
        if let Some(op) = self.undo.take() {
            self.preset_bar.clear_notice();
            let expanded = self
                .expanded
                .and_then(|i| self.mods.get(i))
                .map(|m| collection::key(&m.path));
            self.alerts.dirty = true;
            match (|| -> anyhow::Result<()> {
                if let Undo::Preset(plan, ..) | Undo::Batch(plan) = &op {
                    for (src,dest) in plan {
                        if collection::active(dest) { wardrobe::ensure_allowed(&self.tools.settings, src)?; }
                    }
                }
                op.restore()
            })() {
                Ok(()) => {
                    if let Undo::Preset(moves, ..) | Undo::Batch(moves) = &op {
                        self.recent_outfits.record(moves, false);
                    }
                    if let Undo::Batch(moves)=&op && self.toggles.back()==Some(moves){
                        self.toggles.pop_back();
                        self.undo=self.toggles.back().cloned().map(Undo::Batch);
                    }else{self.toggles.clear();}
                    if let Undo::Preset(_, previous, _) = &op {
                        self.tools.settings.active_presets = previous.clone();
                    }
                    self.refresh();
                    if let Undo::Preset(moves, _, _) = &op {
                        self.save_tools();
                        if !moves.is_empty() {
                            self.sync_after_preset(cx);
                        }
                    }
                    if let Some(key) = expanded {
                        self.expanded = self
                            .mods
                            .iter()
                            .position(|m| collection::key(&m.path) == key)
                    }
                    if matches!(&op, Undo::Preset(moves, _, settings) if moves.is_empty() && !settings.changed())
                    {
                        self.say("Preset choice restored · Mods unchanged", false)
                    } else {
                        self.say("Restored · Press F10 in ZZZ", false)
                    }
                }
                Err(e) => {
                    self.undo = Some(op);
                    self.say(e.to_string(), true)
                }
            }
        }
        cx.notify()
    }
    fn request(
        &mut self,
        cx: &mut Context<Self>,
        job: impl FnOnce(mpsc::Sender<Msg>) -> anyhow::Result<()> + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.serial += 1;
        let seq = self.serial;
        self.busy = true;
        std::thread::spawn(move || {
            if let Err(e) = job(tx.clone()) {
                let _ = tx.send(Msg::Error(e.to_string()));
            }
        });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(65))
                    .await;
                let again = this
                    .update(cx, |s, cx| {
                        if s.serial != seq {
                            return false;
                        }
                        loop {
                            let Some(rx) = &s.rx else { return false };
                            match rx.try_recv() {
                                Ok(msg) => {
                                    if let Msg::Results(rows, _, _) = &msg {
                                        s.load_metadata(rows, cx)
                                    }
                                    s.receive(msg, cx);
                                    cx.notify()
                                }
                                Err(mpsc::TryRecvError::Empty) => return true,
                                Err(_) => {
                                    s.rx = None;
                                    s.busy = false;

                                    cx.notify();
                                    return false;
                                }
                            }
                        }
                    })
                    .unwrap_or(false);
                if !again {
                    break;
                }
            }
        })
        .detach();
        cx.notify()
    }

    fn receive(&mut self, msg: Msg, cx: &mut Context<Self>) {
        match msg {
            Msg::Ranked(page) => self.receive_discovery(*page,cx),
            Msg::Results(rows, more, page) => {
                self.page = page;
                let old = self.results.len();
                self.refresh_bookmarks(&rows);
                for m in rows {
                    if !self.results.iter().any(|r| r.id == m.id) {
                        self.results.push(m)
                    }
                }
                self.next = more && old != self.results.len();
                self.busy = false;
                self.say(
                    if self.next {
                        "Scroll for more mods"
                    } else {
                        "End of results"
                    },
                    false,
                )
            }
            Msg::Creator(id, count) => self.creator_info(id, count, cx),
            Msg::Profile(id, files, photos, cat, about) => {
                if self.detail.as_ref().is_none_or(|d| d.id != id) {
                    return;
                }
                if let Some(detail) = self.detail.as_mut() {
                    detail.set_files(&files);
                    if let Some(row) = self.results.iter_mut().find(|r| r.id == detail.id) {
                        row.set_files(&files);
                    }
                }
                self.destination = if self.general
                    || self.catalog.is_some()
                    || categories::is_type(self.agent().id)
                {
                    let group = categories::destination(cat);
                    self.agents
                        .iter()
                        .find(|a| a.name.eq_ignore_ascii_case(group))
                        .map(|a| a.name.clone())
                        .unwrap_or_else(|| group.to_owned())
                } else {
                    self.agent().name.clone()
                };
                self.set_gallery(photos, cx);
                self.gallery.about = Some(about);
                self.files = files;
                self.busy = false;
                let present = self.files.iter().any(|f| {
                    self.tools
                        .installed
                        .destination(id, f.id, &self.destination)
                        .is_some()
                });
                self.say(
                    if present {
                        "Click Installed to open the mod in your library"
                    } else {
                        "Choose a file · New mods start disabled"
                    },
                    false,
                )
            }
            Msg::Error(err) => {
                self.page_failed = self.page > 1 && self.detail.is_none();
                self.busy = false;
                self.say(err, true)
            }
            _ => {}
        }
    }
    fn browse(&mut self, cx: &mut Context<Self>) {
        self.reset_panels();
        self.shop = true;
        self.confirm = false;
        self.field = Field::None;
        self.capture = None;
        self.page = 1;
        self.next = false;
        self.results.clear();
        self.shop_covers.clear();
        self.detail = None;
        self.files.clear();
        self.hovered = None;
        self.feed = UniformListScrollHandle::new();
        self.active_query = self.query.clone();
        self.load_catalog(cx)
    }
    fn load_catalog(&mut self, cx: &mut Context<Self>) {
        // Reading each folder's metadata can take a while on an external
        // drive. Keep the window responsive, and reuse the result across
        // searches, sort changes and Store / Bookmarks navigation.
        if self
            .tools
            .indexed
            .is_none_or(|t| t.elapsed() > Duration::from_secs(30))
        {
            self.serial = self.serial.wrapping_add(1);
            let serial = self.serial;
            let epoch = self.tools.index_epoch;
            self.busy = true;
            self.rx = None;
            self.say("Checking installed mods…", false);
            cx.spawn(async move |this, cx| {
                let index = cx
                    .background_executor()
                    .spawn(async { install_status::Installed::scan() })
                    .await;
                let _ = this.update(cx, |s, cx| {
                    if !s.shop || s.serial != serial {
                        return;
                    }
                    if epoch == s.tools.index_epoch {
                        s.tools.indexed = Some(std::time::Instant::now());
                        s.tools.installed = index;
                    }
                    s.load_catalog(cx);
                    cx.notify()
                });
            })
            .detach();
            cx.notify();
            return;
        }
        if self.catalog.is_some() {
            self.show_bookmarks(cx)
        } else {
            self.load_page(cx)
        }
    }
    fn load_page(&mut self, cx: &mut Context<Self>) {
        if self.ranked_store(){self.load_discovery(cx);return}
        self.say(
            if self.page == 1 {
                "Loading GameBanana…"
            } else {
                "Loading more mods…"
            },
            false,
        );
        let (id, q, page, sort) = (
            if self.general {
                self.types.current
            } else {
                self.agent().id
            },
            self.active_query.clone(),
            self.page,
            self.sort,
        );
        self.page_failed = false;
        let rating = self.rating;
        let hidden = self.hide_installed().then(|| self.tools.installed.clone());
        let target = self.creator.as_ref().map(|view| (view.submission, view.id));
        self.request(cx, move |tx| {
            let member = match target {
                Some((submission, None)) => {
                    let profile = store::profile_data(submission)?;
                    Some(store::submitter(&profile).ok_or_else(|| anyhow::anyhow!("Creator profile unavailable"))?)
                }
                Some((_, id)) => id,
                None => None,
            };
            if let Some(member) = member {
                tx.send(Msg::Creator(member, None))?;
            }
            let mut cursor = page;
            loop {
                let (mut rows, more, count) = store::listings(id, member, &q, cursor, sort, rating)?;
                if let Some(member) = member && cursor == 1 && q.trim().is_empty() {
                    tx.send(Msg::Creator(member, count))?;
                }
                if let Some(ids) = &hidden {
                    bookmarks::remove_installed(&mut rows, ids);
                }
                if !rows.is_empty() || !more {
                    tx.send(Msg::Results(rows, more, cursor))?;
                    break;
                }
                // A filtered page can be empty. Stop scanning if the view was replaced.
                tx.send(Msg::Images)?;
                cursor += 1;
            }
            Ok(())
        });
    }
    fn load_metadata(&self, rows: &[Listing], cx: &mut Context<Self>) {
        let ids = rows
            .iter()
            .filter(|m| m.archives.is_empty())
            .map(|m| m.id)
            .collect::<Vec<_>>();
        if !ids.is_empty() {
            self.load_sizes(ids, cx)
        }
    }
    // Start work for visible cards plus one row ahead. A large bookmark
    // collection or a quick scroll should not start hundreds of requests.
    fn visible_covers(&mut self, start: usize, end: usize, cx: &mut Context<Self>) {
        for i in start..end.min(self.results.len()) {
            let item = &self.results[i];
            let id = item.id;
            if self.pending_covers.contains(&id) || self.shop_covers.contains_key(&id) {
                continue;
            }
            let existing = store::card_cover(id);
            let loaded = existing.is_file();
            let improve = !item.preview.is_empty()
                && item.preview != item.image
                && existing == store::thumb(id);
            if loaded && !improve {
                self.shop_covers.insert(id, Some(existing));
                continue;
            }
            if self.pending_covers.len() >= 4 {
                continue;
            }
            self.pending_covers.insert(id);
            if loaded {
                self.shop_covers.insert(id, Some(existing));
            }
            let image = item.image.clone();
            let preview = item.preview.clone();
            cx.spawn(async move |this, cx| {
                let path = cx
                    .background_executor()
                    .spawn(async move {
                        let wide = store::wide_thumb(id);
                        if !preview.is_empty()
                            && preview != image
                            && store::picture(&preview, &wide).is_ok()
                            && wide.is_file()
                        {
                            return Some(wide);
                        }
                        let small = store::thumb(id);
                        let _ = store::picture(&image, &small);
                        small.is_file().then_some(small)
                    })
                    .await;
                let _ = this.update(cx, |s, cx| {
                    s.pending_covers.remove(&id);
                    if s.shop {
                        if s.results.iter().any(|m| m.id == id) {
                            s.shop_covers.insert(id, path);
                        }
                        cx.notify()
                    }
                });
            })
            .detach();
        }
    }

    fn filter_installed(&mut self, cx: &mut Context<Self>) {
        if self.shop && self.detail.is_none() && self.hide_installed() {
            self.results
                .retain(|m| !m.fully_installed(&self.tools.installed));
            if self.results.is_empty() && self.next && !self.busy {
                self.page += 1;
                self.load_page(cx);
            }
        }
    }
    fn leave(&mut self, cx: &mut Context<Self>) {
        if self.creator.is_some() && self.detail.is_none() {
            self.return_from_creator(cx);
            return;
        }
        self.hovered = None;
        self.rx = None;
        self.busy = false;
        self.field = Field::None;
        if self.detail.is_some() && self.page_failed {
            self.page = self.page.saturating_sub(1).max(1)
        }
        self.page_failed = false;
        if self.detail.take().is_none() {
            if self.catalog.is_some() {
                self.restore_catalog(cx);
                return;
            }
            self.shop = false;
            self.general = false;
            self.page = 1;
            self.query.clear();
            self.refresh();
            self.say("Press F10 in ZZZ to apply changes", false)
        } else {
            if self.catalog.is_some() {
                self.results
                    .retain(|m| self.tools.settings.bookmarks.iter().any(|b| b.id == m.id));
            }
            if self.refresh_following(cx){return}
            self.filter_installed(cx);
            self.load_metadata(&self.results, cx);
            self.shop_covers.retain(|_, p| p.is_some());
            self.say("Select a mod to view its downloads", false)
        }
        cx.notify()
    }
    fn details(&mut self, i: usize, cx: &mut Context<Self>) {
        if (self.busy || self.page_failed) && !self.results.is_empty() && self.page > 1 {
            self.page_failed = false;
            self.page -= 1;
        }
        let m = self.results[i].clone();
        let id = m.id;
        self.gallery = Default::default();
        self.destination.clear();
        self.detail = Some(m);
        self.files.clear();
        self.field = Field::None;
        self.say("Loading mod…", false);
        self.request(cx, move |tx| {
            let (files, photos, category, about) = store::profile(id)?;
            tx.send(Msg::Profile(id, files, photos.clone(), category, about))?;
            for batch in photos.chunks(4) {
                std::thread::scope(|scope| {
                    for p in batch {
                        scope.spawn(move || {
                            let _ = store::picture(&p.small, &p.thumbnail);
                        });
                    }
                });
                tx.send(Msg::Images)?;
            }
            Ok(())
        })
    }

    fn download(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(listing) = self.detail.clone() else {
            return;
        };
        let job = Job {
            restore: None,
            retried: false,
            skipped: String::new(),
            texture_base: None,
            replace: None,
            agent: self.destination.clone(),
            listing,
            file: self.files[i].clone(),
        };
        self.enqueue(job, cx)
    }
    fn queued(&self, id: u64) -> bool {
        self.active
            .iter()
            .chain(self.waiting.iter())
            .any(|j| j.file.id == id)
    }
    fn enqueue(&mut self, mut job: Job, cx: &mut Context<Self>) {
        job.retried = false;
        if self.queued(job.file.id) {
            self.open_downloads(cx);
            return;
        }
        self.add_jobs([job], cx);
    }
    fn finish(&mut self, outcome: Outcome, cx: &mut Context<Self>) {
        if matches!(outcome, Outcome::Installed) {
            self.tools.index_epoch = self.tools.index_epoch.wrapping_add(1);
        }
        let finished = self.transfer.take();
        self.downloads.finishing = false;
        if let Some(mut job) = self.active.take() {
            job.skipped.clear();
            if matches!(outcome, Outcome::Installed) && let Some(token) = finished {
                job.skipped = token.warning();
            }
            if !self.waiting.iter().any(|j| j.same_archive(&job.file)) {
                download::release(&job.file, matches!(&outcome, Outcome::Failed(_)));
            }
            if let Outcome::Failed(message) = &outcome {
                self.downloads.failures.push_back((job.clone(), message.clone()));
            }
            if let Some(ix) = job.restore {
                self.complete_import_job(ix, &job, outcome, cx);
                return;
            }
            match &outcome {
                Outcome::Installed => {
                    // Legacy updates keep their physical Other(s) directory, but
                    // the library displays them under their GameBanana category.
                    if let Some(src) = &job.replace {
                        if matches!(job.agent.as_str(), "Other" | "Others")
                            && let Some((_, category)) = categories::legacy_dirs()
                                .into_iter()
                                .find(|(path, _)| collection::key(path) == src.key)
                        {
                            job.agent = category.to_owned();
                        }
                        self.tools
                            .installed
                            .remove(src.listing.id, src.file, &job.agent);
                    }
                    self.tools.checked = Some(job.listing.id);
                    self.tools.last_file = Some(job.file.id);
                    self.alerts.finished =
                        Some((job.agent.clone(), job.listing.name.clone(), job.file.id));
                    let completed = job.file.id;
                    let completed_agent = job.agent.clone();
                    cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_secs(12))
                            .await;
                        let _ = this.update(cx, |s, cx| {
                            if s.alerts.finished.as_ref().is_some_and(|(agent, _, id)| {
                                *id == completed && *agent == completed_agent
                            }) {
                                s.alerts.finished = None;
                                cx.notify()
                            }
                        });
                    })
                    .detach();
                    self.tools
                        .installed
                        .add(job.listing.id, job.file.id, &job.agent);
                    self.storage_installed(&job, cx);
                    if self.tools.page == Some(manager::Page::Folders) { self.scan_folder(cx); }
                    self.filter_installed(cx);
                    self.tools
                        .scan
                        .offers
                        .retain(|o| o.src.key != job.replace.as_ref().map_or("", |s| &s.key));
                    self.chime(true);
                    self.refresh();
                    if job.replace.is_some() {
                        preset_edit::remember(&self.tools.settings);
                        self.undo = None;
                        self.tools.note = "Updated · Previous version in Archive".into();
                        self.say("Updated · Press F10 in ZZZ", false)
                    } else {
                        self.say(
                            format!("{} installed · Enable in Library", other::route(&job.agent)),
                            false,
                        )
                    }
                }
                Outcome::Failed(e) => {
                    self.tools.note = e.clone();
                    self.say(e.clone(), true)
                }
                Outcome::Cancelled => self.say("Download cancelled", false),
            }
            if !job.skipped.is_empty() {
                self.say(format!("Installed · {}", job.skipped), false);
            }
            self.recent.retain(|(j, _)| j.file.id != job.file.id);
            self.recent.push_front((job, outcome));
            while self.recent.len() > 20 {
                if let Some((old, _)) = self.recent.pop_back()
                    && !self.queued(old.file.id)
                {
                    download::discard(&old.file);
                }
            }
        }
        if self.waiting.is_empty() {
            self.downloads.paused = false;
        }
        if self.persist_queue() {
            self.start_next(cx)
        }
        cx.notify();
    }
    fn start_next(&mut self, cx: &mut Context<Self>) {
        if self.downloads.lock.is_none()
            || self.active.is_some()
            || self.downloads.paused
            || self.downloads.closing
        {
            return;
        }
        let Some(job) = self.waiting.pop_front() else {
            return;
        };
        self.active = Some(job.clone());
        let work = job
            .restore
            .map(|_| (self.downloads.batch.clone(), job.clone()));
        let Job {
            restore: _,
            retried,
            skipped: _,
            texture_base,
            replace,
            file,
            agent,
            listing: m,
        } = job;
        let token = store::Transfer::default();
        self.ticket += 1;
        let ticket = self.ticket;
        self.transfer = Some(token.clone());
        self.transfer_title = format!("{}  ·  {}", agent, file.name);
        self.downloads.finishing = false;
        let saved = download::saved(&file);
        self.transfer_status = if saved > 0 {
            format!("Resuming from {}…", size_label(saved))
        } else {
            if retried {
                "Retrying connection…".into()
            } else {
                "Connecting…".into()
            }
        };
        self.progress = saved as f32 / file.size.max(1) as f32;
        if work.is_some() && file.id == 0 {
            self.transfer_title = format!("{} · {}", agent, m.name);
            self.transfer_status = "Restoring local files…".into();
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let result = match work {
                Some((Some(batch), job)) => {
                    transfer::restore_member(&root(), &batch, &job, &tx, &token)
                }
                Some((None, _)) => Err(anyhow::anyhow!("Missing import session")),
                None => store::install_or_update(&agent, &m, &file, &tx, &token, replace.as_ref(), texture_base.as_deref()),
            };
            let end = match result {
                Ok(_) => Msg::Done,
                Err(err) => download::failure(err),
            };
            let _ = tx.send(end);
        });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(70))
                    .await;
                if !this
                    .update(cx, |s, cx| {
                        if s.ticket != ticket || s.transfer.is_none() {
                            return false;
                        }
                        loop {
                            let msg = match rx.try_recv() {
                                Ok(m) => m,
                                Err(mpsc::TryRecvError::Empty) => return true,
                                Err(_) => Msg::Error("Download stopped unexpectedly".into()),
                            };
                            cx.notify();
                            match msg {
                                Msg::Status(line) => s.transfer_status = line,
                                Msg::Retrying => {
                                    s.transfer_status = "Connection interrupted · Retrying…".into()
                                }
                                Msg::Progress(now, total, speed) => {
                                    s.progress = now as f32 / total as f32;
                                    s.transfer_status = progress_label(now, total, speed);
                                }
                                Msg::Done => {
                                    s.finish(Outcome::Installed, cx);
                                    return false;
                                }
                                Msg::Delayed(err) => {
                                    if !s.stop_worker(cx) && !s.defer_interrupted(cx) {
                                        s.finish(Outcome::Failed(err), cx)
                                    }
                                    return false;
                                }
                                Msg::Error(err) => {
                                    if s.stop_worker(cx) {
                                        return false;
                                    }
                                    s.finish(Outcome::Failed(err), cx);
                                    return false;
                                }
                                _ => {}
                            }
                        }
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
        cx.notify()
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(t) = &self.transfer {
            if t.cancel() {
                if let Some(j) = self.active.as_ref()
                    && let Some(ix) = j.restore
                    && let Some(batch) = &mut self.downloads.batch
                {
                    batch
                        .failures
                        .insert(ix, format!("{} · Cancelled", j.listing.name));
                }
                self.downloads.finishing = true;
                self.transfer_status = "Cancelling…".into();
                self.persist_queue();
            } else {
                self.transfer_status = "Finishing installation…".into()
            }
        }
        cx.notify()
    }
    fn open_downloads(&mut self, cx: &mut Context<Self>) {
        self.reset_panels();
        self.tools.typing = false;
        self.show_queue = true;
        self.downloads.texture_picker = None;
        self.field = Field::None;
        self.capture = None;
        self.confirm = false;
        self.sort_menu = false;
        self.types.open = false;
        self.hovered = None;
        self.chime(false);
        cx.notify();
    }
    fn close_downloads(&mut self, cx: &mut Context<Self>) {
        self.show_queue = false;
        self.downloads.texture_picker = None;
        self.field = Field::None;
        cx.notify();
    }
    fn queue_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let count = self.waiting.len() + usize::from(self.active.is_some());
        btn("queue")
            .px_2()
            .child(icon("\u{e896}"))
            .child(if count > 0 {
                format!("Queue  {count}")
            } else {
                "Queue".to_string()
            })
            .on_click(cx.listener(|s, _, _, cx| s.open_downloads(cx)))
    }
    fn download_row(&self, offset: usize, cx: &mut Context<Self>) -> AnyElement {
        const JOB_PX: f32 = 76.;
        if let Some(j) = self.waiting.get(offset) {
            let i = offset;
            let file_id = j.uid();
            let item = row()
                .gap_3()
                .flex_none()
                .h(px(66.))
                .px_3()
                .relative()
                .child(skin::card(20., None))
                .child(skin::number(i + 1))
                .child(job_info(
                    j,
                    &if self.downloads.paused && i == 0 && self.downloads.first_bytes > 0 {
                        format!(
                            "{} of {} saved",
                            size_label(self.downloads.first_bytes),
                            size_label(j.file.size)
                        )
                    } else if j.retried {
                        format!("Retry · {}", size_label(j.file.size))
                    } else {
                        size_label(j.file.size)
                    },
                    offset,
                    self.width - self.rail() - if i > 0 { 337. } else { 239. },
                    cx,
                ))
                .when(i > 0, |d| {
                    d.child(btn(("first", i)).child("Move up").on_click(cx.listener(
                        move |s, _, _, cx| {
                            if s.waiting.get(i).is_some_and(|job| job.uid() == file_id) {
                                s.waiting.swap(i - 1, i);
                                if !s.persist_queue() {
                                    s.waiting.swap(i - 1, i)
                                }
                                s.downloads.first_bytes =
                                    s.waiting.front().map_or(0, |j| download::saved(&j.file));
                            }
                            cx.notify()
                        },
                    )))
                })
                .child(btn(("drop", i)).child("Cancel").on_click(cx.listener(
                    move |s, _, _, cx| {
                        if let Some(pos) = s.waiting.iter().position(|job| job.uid() == file_id) {
                            s.drop_waiting(pos, cx);
                        }
                        cx.notify()
                    },
                )));
            // A small local restore can finish faster than a transition. Don't
            // accumulate offsets across rows that are continuously advancing.
            return if self
                .active
                .as_ref()
                .is_some_and(|job| job.restore.is_some() && job.file.id == 0)
            {
                item.into_any_element()
            } else {
                self.motion
                    .slide_row(format!("waiting-{file_id:?}"), i as f32 * JOB_PX, item)
            };
        }
        let rest = offset - self.waiting.len();
        if !self.waiting.is_empty() && rest == 0 {
            return row()
                .h(px(66.))
                .gap_3()
                .child(text("Recent downloads", 14., DIM).font_weight(FontWeight::BOLD))
                .child(div().h(px(1.)).bg(rgb(LINE)).flex_1())
                .into_any_element();
        }
        let i = rest - usize::from(!self.waiting.is_empty());
        let Some((j, state)) = self.recent.get(i) else {
            return div().into_any_element();
        };
        let agent = j.agent.clone();
        let id = j.file.id;
        let needs_base = matches!(state, Outcome::Failed(msg) if msg.starts_with(store::textures::NEEDS_BASE));
        let failed = matches!(state, Outcome::Failed(_));
        let status = match state {
            Outcome::Installed => "Installed",
            Outcome::Failed(msg) => msg.as_str(),
            Outcome::Cancelled => "Cancelled",
        };
        self.motion.slide_row(
            format!("recent-{id}-{i}"),
            offset as f32 * JOB_PX,
            row()
                .gap_3()
                .flex_none()
                .h(px(66.))
                .px_3()
                .relative()
                .child(skin::card(20., None))
                .child(job_info(
                    j,
                    status,
                    offset,
                    self.width - self.rail() - 257.,
                    cx,
                ))
                .when(matches!(state, Outcome::Installed), |d| {
                    d.child(
                        btn(("showmod", i))
                            .child("View in library")
                            .on_click(cx.listener(move |s, _, _, cx| s.goto_mod(&agent, id, cx))),
                    )
                })
                .when(
                    !matches!(state, Outcome::Installed) && !self.queued(j.file.id),
                    |d| {
                        d.when(failed, |d| {
                            d.child(btn(("download-info", i)).child("Details")
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if let Some((job, Outcome::Failed(message))) = s.recent.iter().find(|(j, _)| j.file.id == id) {
                                        s.downloads.failures.push_back((job.clone(), message.clone()));
                                        cx.notify();
                                    }
                                })))
                        }).child(btn(("retryjob", i)).child(if needs_base { "Choose base" } else { "Retry" }).on_click(cx.listener(
                            move |s, _, _, cx| {
                                if let Some((job, _)) =
                                    s.recent.iter().find(|(j, _)| j.file.id == id)
                                {
                                    if needs_base {
                                        s.choose_texture_base(&job.clone(), cx);
                                    } else {
                                        s.enqueue(job.clone(), cx)
                                    }
                                }
                            },
                        )))
                    },
                ),
        )
    }
    fn queue_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut list = col()
            .id("jobs")
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .px_4()
            .pb_4()
            .gap_2();
        if self.downloads.batch.is_some() {
            list = list.child(self.import_strip(cx));
        }
        if self.active.is_some() {
            list = list
                .child(text(
                    if self
                        .active
                        .as_ref()
                        .is_some_and(|j| j.restore.is_some() && j.file.id == 0)
                    {
                        "Restoring backup"
                    } else {
                        "Downloading"
                    },
                    14.,
                    accent(),
                ))
                .child(self.transfer_bar(cx));
        }
        let count = self.waiting.len()
            + self.recent.len()
            + usize::from(!self.waiting.is_empty() && !self.recent.is_empty());
        if count > 0 {
            let header = if self.waiting.is_empty() {
                "Recent downloads".to_string()
            } else {
                format!("Up next  ·  {}", self.waiting.len())
            };
            // Rebuild visible rows only. A long import can contain hundreds of
            // mods while the active progress meter is refreshing many times/s.
            list = list
                .child(
                    text(header, 14., DIM)
                        .font_weight(FontWeight::BOLD)
                        .mt_1()
                        .flex_none(),
                )
                .child(
                    uniform_list(
                        "download-rows",
                        count,
                        cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                            range
                                .map(|pos| col().h(px(76.)).w_full().child(s.download_row(pos, cx)))
                                .collect::<Vec<_>>()
                        }),
                    )
                    .flex_1()
                    .min_h_0()
                    .w_full(),
                );
        }
        let empty = self.active.is_none()
            && self.waiting.is_empty()
            && self.recent.is_empty()
            && self.downloads.batch.is_none();
        let mut pane = col().flex_1().min_w_0().min_h_0().child(
            row()
                .px_4()
                .h(px(72.))
                .gap_3()
                .flex_none()
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .child(text("Downloads", 21., WHITE))
                        .child(
                            text(
                                if self.downloads.paused {
                                    format!(
                                        "Paused   ·   {} queued",
                                        self.waiting.len() + usize::from(self.active.is_some())
                                    )
                                } else if self.active.is_some() {
                                    format!(
                                        "1 active   ·   {} waiting   ·   Queue saved",
                                        self.waiting.len()
                                    )
                                } else if self.downloads.handoff {
                                    if self.waiting.is_empty() {
                                        "Reconnecting to your queue…".into()
                                    } else {
                                        format!(
                                            "{} saved   ·   Starting automatically…",
                                            self.waiting.len()
                                        )
                                    }
                                } else if empty {
                                    "No active transfers".into()
                                } else {
                                    "Recent activity".into()
                                },
                                12.,
                                DIM,
                            )
                            .truncate(),
                        ),
                )
                .when(self.active.is_some() || !self.waiting.is_empty(), |d| {
                    let paused = self.downloads.paused;
                    d.child(
                        control(
                            "pause-jobs",
                            if paused { Face::Accent } else { Face::Black },
                        )
                        .child(icon(if paused { "\u{e768}" } else { "\u{e769}" }))
                        .child(if paused { "Resume" } else { "Pause" })
                        .when(self.downloads.finishing, |v| v.opacity(0.55))
                        .on_click(cx.listener(|s, _, _, cx| s.pause_queue(cx))),
                    )
                })
                .child(
                    action("closequeue", "back", 0xff6021)
                        .child("Back")
                        .on_click(cx.listener(|s, _, _, cx| s.close_downloads(cx))),
                ),
        );
        if !self.downloads.message.is_empty() {
            pane = pane.child(self.queue_warning(cx));
        }
        if let Some((id, options)) = &self.downloads.texture_picker
            && let Some((job, _)) = self.recent.iter().find(|(j, _)| j.file.id == *id)
        {
            return pane.child(self.texture_choices(job, options, cx)).into_any_element();
        }
        if empty {
            pane = pane.child(
                col()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .pb_12()
                    .child(
                        row()
                            .size(px(56.))
                            .justify_center()
                            .rounded_full()
                            .bg(rgb(DARK))
                            .border_2()
                            .border_color(rgb(LINE))
                            .child(
                                svg()
                                    .path("download")
                                    .size(px(26.))
                                    .text_color(rgb(0x00c5ff)),
                            ),
                    )
                    .child(text("No downloads yet", 19., WHITE))
                    .child(text(
                        "Choose a mod in the store and select Install.",
                        13.,
                        DIM,
                    ))
                    .child(
                        action("downloads-store", "shop", 0xff7500)
                            .mt_2()
                            .child("Browse store")
                            .on_click(cx.listener(|s, _, _, cx| s.open_store(cx))),
                    ),
            );
        } else {
            pane = pane.child(list)
        }
        pane.into_any_element()
    }
    fn open_store(&mut self, cx: &mut Context<Self>) {
        self.folders.team = None;
        self.discard_creator();
        self.general = true;
        self.catalog = None;
        self.discovery = Default::default();
        self.types = categories::Picker::load();
        self.query.clear();
        self.browse(cx)
    }
    fn goto_mod(&mut self, agent: &str, file_id: u64, cx: &mut Context<Self>) {
        if self
            .alerts
            .finished
            .as_ref()
            .is_some_and(|(name, _, id)| *id == file_id && name.eq_ignore_ascii_case(agent))
        {
            self.alerts.finished = None;
        }
        if let Some(i) = self
            .agents
            .iter()
            .position(|a| a.name.eq_ignore_ascii_case(other::route(agent)))
        {
            self.filter.clear();
            self.gallery = Default::default();
            self.sort_menu = false;
            self.types.open = false;
            let team = self.folders.team.clone().filter(|_| self.selected == i);
            self.select_library(i, team.is_some(), cx);
            self.folders.team = team;
            self.expanded = self.mods.iter().position(|m| m.file_id == file_id);
            if self.expanded.is_none() {
                self.say("This download is no longer installed", true)
            }
        } else {
            self.say("The character folder is unavailable", true)
        }
        cx.notify()
    }
    fn transfer_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let compact = !self.show_queue;
        let width = (self.width - self.rail() - if compact { 259. } else { 228. }).max(124.);
        let title = self
            .active
            .as_ref()
            .filter(|_| !compact)
            .map(|j| format!("{}  ·  {}", j.agent, j.listing.name))
            .unwrap_or_else(|| self.transfer_title.clone());
        let hint = format!("{}\n{}", self.transfer_title, self.transfer_status);
        let weight = if compact {
            FontWeight::NORMAL
        } else {
            FontWeight::BOLD
        };
        let sz = if compact { 13. } else { 14. };
        let bar = div()
            .rounded_full()
            .bg(rgb(LINE))
            .h(px(if compact { 3. } else { 5. }))
            .overflow_hidden();
        let meter = if self.progress == 0. && self.motion.enabled && !self.downloads.finishing {
            bar.child(
                div()
                    .h_full()
                    .relative()
                    .bg(rgb(accent()))
                    .rounded_full()
                    .w(relative(0.28))
                    .with_animation(
                        "connecting",
                        Animation::new(Duration::from_millis(1580)).repeat(),
                        |d, t| d.left(relative((1. - (std::f32::consts::TAU * t).cos()) * 0.36)),
                    ),
            )
        } else {
            bar.child(
                div()
                    .h_full()
                    .bg(rgb(accent()))
                    .rounded_full()
                    .w(relative(self.progress.clamp(0., 1.))),
            )
        };
        col()
            .flex_none()
            .px_4()
            .pt_2()
            .pb_2()
            .gap_1()
            .bg(rgb(PANEL))
            .when(compact, |v| v.border_t_1().border_color(rgb(LINE)))
            .when(!compact, |v| {
                v.rounded(px(17.))
                    .relative().py_3().child(skin::card(17., Some(accent())))
                    .gap_2()
            })
            .child(
                row()
                    .gap_2()
                    .when_some(self.active.as_ref().filter(|_| !compact), |d, j| {
                        d.child(job_cover(j))
                    })
                    .child(
                        col()
                            .id("transfer-detail")
                            .flex_1()
                            .min_w_0()
                            .tooltip(move |_, cx| {
                                cx.new(|_| polish::DetailTip(hint.clone())).into()
                            })
                            .child(
                                text(
                                    fitted_label(cx, &title, width, sz, weight, false),
                                    sz,
                                    WHITE,
                                )
                                .font_weight(weight)
                                .truncate(),
                            )
                            .child(
                                text(
                                    fitted_label(
                                        cx,
                                        &self.transfer_status,
                                        width,
                                        12.,
                                        FontWeight::NORMAL,
                                        false,
                                    ),
                                    12.,
                                    accent(),
                                )
                                .truncate(),
                            ),
                    )
                    .when(compact && self.detail.is_none(), |d| {
                        d.child(self.queue_button(cx))
                    })
                    .child(
                        btn("cancel")
                            .child(icon("\u{e711}"))
                            .child("Cancel")
                            .when(self.downloads.finishing, |v| v.opacity(0.55))
                            .on_click(cx.listener(|s, _, _, cx| s.cancel(cx))),
                    ),
            )
            .child(meter)
    }
    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &e.keystroke;
        if self.controls.settings||self.dropped.open()||self.controls.radial()||self.wardrobe.open(){
            self.handle_key(key,e.is_held,cx);
            cx.stop_propagation();
            return
        }
        if key.key == "escape" && cx.stop_active_drag(window) {
            cx.stop_propagation();
            return;
        }
        if self.cover_editor.is_some() {
            self.cover_key(&key.key, cx);
            cx.stop_propagation();
            return;
        }
        if key.modifiers.alt && matches!(key.key.as_str(), "left" | "right") && self.capture.is_none() {
            cx.stop_propagation();
            if !e.is_held {
                if key.key == "left" { self.mouse_back(cx); } else { self.mouse_forward(cx); }
            }
            return;
        }
        self.handle_key(key, e.is_held, cx)
    }
    fn go_back(&mut self, cx: &mut Context<Self>) {
        if self.cover_editor.is_some() { self.close_cover_editor(cx); return; }
        self.handle_key(&Keystroke::parse("escape").expect("valid escape key"), false, cx)
    }
    fn handle_key(&mut self, key: &Keystroke, held: bool, cx: &mut Context<Self>) {
        let k = key.key.as_str();
        if !self.downloads.failures.is_empty() {
            if k == "escape" && !held {
                self.downloads.failures.pop_front();
                cx.notify();
            }
            return;
        }
        let m = key.modifiers;
        if self.controls.settings {if !held{self.binding_input(key,cx)}return}
        if self.dropped.open() || self.controls.radial() || self.wardrobe.open(){
            if k=="escape"{
                self.cancel_drop();self.controls.cancel();self.wardrobe=wardrobe::State::closed_after(&self.wardrobe);cx.notify();
            }
            return
        }
        if held && self.capture.is_some() {
            return;
        }
        cx.notify();
        if self.delete_popup_open() {
            if k == "escape" { self.keep_mod(cx); }
            return;
        }
        if self.tools.power.is_some() {
            if k == "escape" {
                self.tools.power = None;
            }
            return;
        }
        if self.downloads.closing || self.outfit.busy {
            return;
        }
        if self.cover_focus {
            if matches!(k, "escape" | "space" | "enter") {
                self.cover_focus = false;
            }
            return;
        }
        if self.imports.open {
            if k == "escape" {
                self.close_transfer(cx);
            }
            return;
        }
        if self.folders.dialog.is_some() {
            self.folder_key(key,cx);
            return;
        }
        if self.preset_edit.is_some() {
            self.editor_key(key, cx);
            return;
        }
        if self.prefs && self.repair_prompt {
            if k == "escape" {
                self.repair_prompt = false;
                cx.notify();
            }
            return;
        }
        if self.prefs || self.app_update.open || self.alerts.open {
            if k == "escape" {
                self.prefs = false;
                self.app_update.open = false;
                self.alerts.open = false;
            }
            return;
        }
        if self.recent_outfits.dismiss() { cx.notify(); return; }
        if self.library_flyout.take().is_some() {
            cx.notify();
            return;
        }
        if self.preset_bar.is_open() {
            self.preset_bar_key(key, cx);
            return;
        }
        if self.tools.settings.controls.matches(4,key) && self.capture.is_none() && self.field==Field::None && !self.tools.typing && !held {
            self.open_quick(cx);
            return;
        }
        if self.field == Field::Library && self.tools.menu.is_none() {
            if k == "escape" {
                self.field = Field::None;
                return;
            }
            self.edit_search(key, cx);
            return;
        }
        if self.tools.page.is_some() || self.tools.menu.is_some() {
            self.tools_key(key, cx);
            return;
        }
        if self.types.open {
            self.types.open = false;
            if k == "escape" {
                return;
            }
        }
        if self.sort_menu {
            self.sort_menu = false;
            if k == "escape" {
                return;
            }
        }
        if self.check.open {
            if k == "escape" && !self.check.busy {
                self.check.open = false;
            }
            return;
        }
        if self.storage.open {
            self.storage_key(key, cx);
            return;
        }
        if self.show_queue {
            if k == "escape" {
                if self.field == Field::Library {
                    self.field = Field::None
                } else {
                    self.close_downloads(cx)
                }
                return;
            }
            if self.tools.settings.controls.matches(1,key) {
                self.field = Field::Library;
                return;
            }
            if self.field != Field::Library || (m.control && k == "z") || k == "f5" {
                return;
            }
        }
        if self.detail.is_some() && !self.show_queue {
            self.gallery_key(k, cx);
            return;
        }
        if self.picks.active {
            if k == "escape" {
                self.exit_selection()
            }
            if m.control && k == "a" {
                self.select_all_mods()
            }
            return;
        }
        if k == "escape" && self.expanded.is_some() && self.outfit.dismiss() {
            return;
        }
        if k == "escape" {
            if self.capture.take().is_some() {
                self.say("Shortcut unchanged", false)
            } else if self.field != Field::None {
                self.field = Field::None
            } else if self.shop {
                self.leave(cx)
            } else if self.expanded.is_none() && self.team_name().is_some() {
                self.back_to_team(cx)
            } else {
                self.close_editor(cx)
            }
            return;
        }
        if let Some((i, j)) = self.capture {
            let Some(code) = code(k) else {
                self.say("Choose a letter, number, function or navigation key", true);
                return;
            };
            if k.eq_ignore_ascii_case("f10") || m.platform || (m.alt && k == "f4") {
                self.say("That shortcut is reserved. Choose another key.", true);
                return;
            }
            let combo = format!(
                "{}ctrl {}shift {}alt {code}",
                if m.control { "" } else { "no_" },
                if m.shift { "" } else { "no_" },
                if m.alt { "" } else { "no_" }
            );
            if self
                .active
                .as_ref()
                .and_then(|j| j.replace.as_ref())
                .is_some_and(|job| collection::key(&self.mods[i].path) == job.key)
            {
                self.say("Wait for this update before editing shortcuts", true);
                self.capture = None;
                return;
            }
            let b = &self.mods[i].keys[j];
            let target = human(&combo);
            if self.mods[i]
                .keys
                .iter()
                .enumerate()
                .any(|(n, x)| n != j && human(&x.raw) == target)
            {
                self.say("Already bound in this mod · Choose another shortcut", true);
                return;
            }
            match change(b, &combo) {
                Ok(u) => {
                    self.undo = Some(u);
                    self.leave_edited_preset();
                    self.refresh();
                    self.say(format!("Saved {target} · Press F10 in ZZZ"), false)
                }
                Err(e) => {
                    self.say(e.to_string(), true);
                    self.capture = None
                }
            }
            return;
        }
        if self.field == Field::None && self.tools.settings.controls.matches(6,key) {
            if !held {self.review_wardrobe(cx)} return
        }
        if self.field == Field::None && !self.shop && self.tools.settings.controls.matches(5,key) {
            if !held {self.random_outfit(cx)} return
        }
        if self.tools.settings.controls.matches(1,key) {
            if self.ranked_store() && self.detail.is_none(){self.choose_feed(discover::Mode::Browse,cx)}
            if let Some(creator)=&mut self.creator{creator.about=false;}
            self.field = if self.shop && self.detail.is_none() {
                Field::Search
            } else {
                Field::Library
            };
            return;
        }
        if self.tools.settings.controls.matches(0,key) && !self.shop && self.field==Field::None {
            if !held {self.undo(cx);}
            return;
        }
        if self.tools.settings.controls.matches(2,key) && !held {
            self.tools.indexed = None;
            if self.shop {
                self.browse(cx)
            } else {
                self.refresh()
            }
            return;
        }
        if self.field == Field::None {
            if m.control && matches!(k, "left" | "right") && self.clean_library()
                && let Some((prev, next)) = self.adjacent_agents()
            {
                if !held { self.jump_agent(if k == "left" {prev} else {next}, cx); }
                return;
            }
            if k == "tab" && !self.shop && !self.picks.active {
                let indices = self.visible_mods();
                if !indices.is_empty() {
                    let current = self
                        .expanded
                        .and_then(|i| indices.iter().position(|&id| i == id));
                    let n = match current {
                        Some(pos) if m.shift => (pos + indices.len() - 1) % indices.len(),
                        Some(pos) => (pos + 1) % indices.len(),
                        None if m.shift => indices.len() - 1,
                        None => 0,
                    };
                    self.expanded = Some(indices[n]);
                    self.confirm = false;
                }
                return;
            }
            if self.tools.settings.controls.matches(3,key) && !held && !self.shop {
                if let Some(n) = self.expanded {
                    self.switch(n, cx)
                }
                return;
            }
            if !self.general && (k == "up" || k == "down") {
                self.navigate_sidebar(k, cx)
            }
            return;
        }
        self.edit_search(key, cx)
    }
    fn edit_search(&mut self, key: &Keystroke, cx: &mut Context<Self>) {
        let k = key.key.as_str();
        let m = key.modifiers;
        let search = self.field == Field::Search;
        if !search && matches!(k, "enter" | "up" | "down") {
            self.navigate_sidebar(k, cx);
            return;
        }
        if search && k == "enter" {
            self.page = 1;
            self.browse(cx);
            return;
        }
        if !search {
            self.sidebar_scroll.set_offset(point(px(0.), px(0.)))
        }
        let field = if search {
            &mut self.query
        } else {
            &mut self.filter
        };
        if k == "backspace" {
            field.pop();
        } else if m.control && k == "a" {
            field.clear()
        } else if m.control && k == "v" {
            if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
                field.push_str(
                    &t.chars()
                        .filter(|c| !c.is_control())
                        .take(100)
                        .collect::<String>(),
                )
            }
        } else if !m.control && !m.alt && field.len() < 100 {
            if k == "space" {
                field.push(' ')
            } else if let Some(c) = key
                .key_char
                .as_ref()
                .filter(|c| !c.chars().any(char::is_control))
            {
                field.push_str(c)
            } else if k.chars().count() == 1 {
                field.push_str(k)
            }
        }
        if search && self.catalog.is_some() {
            self.active_query = self.query.clone();
            self.feed = UniformListScrollHandle::new();
            self.results =
                bookmarks::filtered(&self.tools.settings.bookmarks, &self.query, self.rating);
            if self.tools.settings.hide {
                self.filter_installed(cx)
            }
        }
    }
    fn input(&self, f: Field, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.field == f;
        let search = f == Field::Search;
        let value = if search { &self.query } else { &self.filter };
        let placeholder = if search && self.creator.is_some() {
            "Search creator’s mods"
        } else if search && self.catalog.is_some() {
            "Title or creator"
        } else if search && self.general && self.types.current == 0 {
            "Search all ZZZ mods"
        } else if search {
            "Search these mods"
        } else {
            "Character or folder…"
        };
        row()
            .id(if search { "query" } else { "filter" })
            .h(px(34.))
            .flex_1()
            .min_w_0()
            .px_2()
            .gap_2()
            .rounded_full()
            .bg(rgb(0x050505))
            .border_2()
            .border_color(rgb(if active { accent() } else { LINE }))
            .text_color(rgb(DIM))
            .cursor_text()
            .map(|d| {
                if search
                    && self.catalog.is_none()
                    && self.layout_width() < 990.
                    && !value.is_empty()
                {
                    d.child(
                        row()
                            .id("search-now")
                            .cursor_pointer()
                            .size(px(23.))
                            .justify_center()
                            .rounded_full()
                            .bg(rgb(accent()))
                            .text_color(rgb(DARK))
                            .hover(|v| v.bg(rgb(accent_light())))
                            .child(icon("\u{e721}").text_size(px(13.)))
                            .tooltip(|_, cx| cx.new(|_| polish::Tip("Search · Enter")).into())
                            .on_click(cx.listener(|s, _, _, cx| {
                                cx.stop_propagation();
                                s.browse(cx)
                            })),
                    )
                } else {
                    d.child(icon("\u{e721}").text_color(rgb(if active { accent() } else { DIM })))
                }
            })
            .child(self.motion.field(value, placeholder, active))
            .on_click(cx.listener(move |s, _, _, cx| {
                s.capture = None;
                s.tools.typing = false;
                s.field = f;
                cx.notify()
            }))
            .when(!value.is_empty(), |d| {
                d.child(
                    div()
                        .id(if search { "clear-q" } else { "clear-f" })
                        .cursor_pointer()
                        .child(icon("\u{e711}"))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if search {
                                s.query.clear();
                                s.page = 1;
                                s.browse(cx)
                            } else {
                                s.filter.clear();
                                s.reveal_agent();
                            }
                            cx.notify()
                        })),
                )
            })
    }
    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let marker = |label: &'static str, tint: u32| {
            row()
                .gap_2()
                .flex_none()
                .mx_2()
                .mt_1()
                .mb_1()
                .child(skin::slashes(tint))
                .child(
                    text(label, 10.5, WHITE)
                        .font_family(skin::DISPLAY)
                        .italic()
                        .font_weight(FontWeight::BLACK),
                )
                .child(div().flex_1())
        };
        let mut list = col()
            .id("agents")
            .track_scroll(&self.sidebar_scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .pb_2()
            .gap(px(2.));
        let active_link = self.active_link();
        let folder_hits = cx.has_active_drag() || self.folder_section_visible();
        if folder_hits { list=list.child(self.folder_section(cx)); }
        let mut previous = None;
        let mut shown = 0;
        let q = self.filter.to_lowercase();
        for (i, a) in self.agents.iter().enumerate() {
            if a.id == other::ID {
                continue;
            }
            if !a.name.to_lowercase().contains(&q) {
                continue;
            }
            let pinned = self.tools.settings.agents.contains(&a.name);
            let group = self.tools.settings.group(a);
            let folded = self.tools.settings.folded(group) && q.is_empty();
            if previous != Some(group) {
                previous = Some(group);
                let label = if group == 0 {
                    "FAVORITES"
                } else {
                    "CHARACTERS"
                };
                list = list.child(
                    self.motion.slide(
                        format!("section-{group}"),
                        row()
                            .id(("section", group))
                            .flex_none()
                            .rounded(px(7.))
                            .cursor_pointer()
                            .hover(|h| h.bg(rgb(PANEL)))
                            .child(
                                marker(label, preferences::group_color(group))
                                    .min_w_0()
                                    .flex_1(),
                            )
                            .when(group == 2, |head| head.child(self.order_chip(cx)))
                            .child(
                                icon(if folded { "\u{e70d}" } else { "\u{e70e}" })
                                    .mr_2()
                                    .text_color(rgb(DIM)),
                            )
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if !s.filter.is_empty() {
                                    s.filter.clear();
                                    s.sidebar_scroll = ScrollHandle::new();
                                    if s.tools.settings.folded(group) {
                                        cx.notify();
                                        return;
                                    }
                                }
                                s.fold_group(group, cx)
                            })),
                    ),
                );
            }
            if folded {
                continue;
            }
            let sel = self.tools.page.is_none() && self.team_name().is_none() && !self.general && !self.show_queue && !self.storage.open && i == self.selected;
            let t = self.motion.nav_level(i);
            let weight = FontWeight::BLACK;
            // The portrait and name never move. Reserve trailing space only
            // while actions are visible, keeping long names readable at rest.
            let show_pin = t > 0. && !categories::is_type(a.id);
            let show_store = show_pin && a.id != 0;
            let name_width = self.rail() - 71. - if show_pin { 28. } else { 0. }
                - if show_store { 30. } else { 0. };
            let name = fitted_label(cx, &a.name, name_width, 12.5, weight, true);
            let clipped = name.as_ref() != a.name.as_str();
            shown += 1;
            list = list.child(
                self.motion.slide(
                    format!("agent-{}", a.name),
                    row()
                        .id(("agent", i))
                        .drag_over::<ExternalPaths>(|d,_,_,_|d.border_color(rgb(accent())).bg(rgb(0x424329)))
                        .on_drop(cx.listener(move|s,files:&ExternalPaths,_,cx|{
                            cx.stop_propagation();s.review_drop(Some(i),files.paths(),cx)
                        }))
                        .flex_none()
                        .h(px(39.))
                        .gap(px(7.))
                        .pl(px(6.))
                        .pr(px(7.))
                        .rounded_full()
                        .cursor_pointer()
                        .bg(rgb(if sel {
                            motion::mix(accent(), accent_light(), t)
                        } else {
                            motion::mix(SIDE, 0x353538, t)
                        }))
                        .relative()
                        .border_1()
                        .border_color(rgb(if sel { DARK } else { motion::mix(SIDE, accent(), t) }))
                        .when(!sel, |d| d.child(
                            skin::surface(skin::Surface::Choice, 20.).opacity(0.58 + 0.42 * t)
                        ))
                        .when(sel, |d| d.child(self.selection_light(true)).child(
                            div().absolute().inset_0().rounded_full()
                                .bg(pattern_slash(rgba(0x0000000d).into(), 2., 6.))
                        ))
                        .on_hover(cx.listener(move |s, on: &bool, _, cx| {
                            s.motion.point_at(i, *on);
                            cx.notify()
                        }))
                        .child(
                            div()
                                .relative()
                                .flex_none()
                                .size(px(29.))
                                .child(self.sidebar_portrait(i, sel, cx))
                                .when(a.count > 0 && t > 0., |d| {
                                    // Anchor the count to the portrait so names stay still on hover.
                                    d.child(
                                        row()
                                            .absolute()
                                            .bottom(px(-3.))
                                            .right(px(-4.))
                                            .h(px(15.))
                                            .min_w(px(15.))
                                            .px(px(3.))
                                            .justify_center()
                                            .rounded_full()
                                            .bg(rgb(DARK))
                                            .opacity(t)
                                            .child(
                                                text(a.count.to_string(), 10., WHITE)
                                                    .font_weight(FontWeight::BOLD),
                                            ),
                                    )
                                }),
                        )
                        .child(
                            text(
                                name,
                                12.5,
                                if sel { DARK } else { WHITE },
                            )
                            .flex_1()
                            .truncate()
                            .font_family(skin::DISPLAY)
                            .italic()
                            .font_weight(weight)
                            .id(("agent-label", i))
                            .when(clipped, |d| {
                                let full = a.name.clone();
                                d.tooltip(move |_, cx| cx.new(|_| polish::DetailTip(full.clone())).into())
                            }),
                        )
                        .when(show_store, |d|d.child(
                            row().id(("sidebar-store",i)).size(px(23.)).opacity(t).justify_center()
                                .rounded_full().bg(rgb(DARK)).flex_none()
                                .child(svg().path("banana").size(px(16.)).text_color(rgb(0xffde13)))
                                .hover(|v|v.bg(rgb(0x513300)))
                                .tooltip(|_,cx|cx.new(|_|polish::Tip("Open GameBanana for this character")).into())
                                .on_click(cx.listener(move|s,_,_,cx|{
                                    cx.stop_propagation();
                                    s.select(i,cx);
                                    s.browse(cx)
                                }))
                        ))
                        .when(show_pin, |d| {
                            d.child(
                                row()
                                    .id(("sidebar-pin", i))
                                    .opacity(t)
                                    .size(px(21.))
                                    .flex_none()
                                    .rounded_full()
                                    .justify_center()
                                    .text_color(rgb(if sel {
                                        DARK
                                    } else if pinned {
                                        0xffda23
                                    } else {
                                        0x929297
                                    }))
                                    .hover(|v| v.bg(rgb(DARK)).text_color(rgb(0xffda23)))
                                    .child(icon(if pinned { "\u{e735}" } else { "\u{e734}" }))
                                    .tooltip(|_, cx| {
                                        cx.new(|_| polish::Tip("Pin or unpin character")).into()
                                    })
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        cx.stop_propagation();
                                        s.toggle_pin(i, cx)
                                    })),
                            )
                        })
                        .on_mouse_down(MouseButton::Right, cx.listener(move |s, e: &MouseDownEvent, _, cx| s.character_menu(i, e.position, cx)))
                        .on_click(cx.listener(move |s, _, _, cx| s.select(i, cx))),
                ),
            )
        }
        if shown == 0 && !folder_hits && !q.is_empty() && !other::NAME.to_lowercase().contains(&q) {
            list = list.child(text("No matching results", 13., DIM).m_2())
        }
        col()
            .flex_1()
            .min_h_0()
            .w(px(self.rail()))
            .bg(rgb(SIDE))
            .border_r_1()
            .border_color(rgb(LINE))
            .pt(px(6.))
            .child(
                row().flex_none().mx_2().px(px(5.)).py(px(5.)).gap(px(3.)).mb_2()
                    .relative().child(skin::surface(skin::Surface::Tray, 23.)).children(
                    preferences::normalized(&self.tools.settings.navigation, 4)
                        .into_iter()
                        .map(|idx| {
                            div().flex_1().relative().min_w_0().child(
                                self.motion
                                    .slide(format!("nav-{idx}"), self.navigation_item(idx, cx)),
                            ).when(active_link==Some(idx),|d|d.child(self.selection_light(false)))
                        }),
                ),
            )
            .child(row().mx_3().mb_2().child(self.input(Field::Library, cx)))
            .child(self.other_nav(cx))
            .child(list)
            .child(self.alert_reminder(cx))
            .child(self.app_button(cx))
    }

    fn columns(&self) -> (usize, f32) {
        preferences::grid(
            (self.width - self.rail() - 32.).max(330.),
            self.tools.settings.grid_px,
        )
    }
    fn tile(&self, i: usize, shop: bool, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let side = width - 12.;
        let label_width = width - 22.;
        let (title, path, enabled, caption) = if shop {
            let r = &self.results[i];
            (
                r.name.clone(),
                self.shop_covers.get(&r.id).cloned().flatten(),
                false,
                String::new(),
            )
        } else {
            let m = &self.mods[i];
            let sub = if !m.badge.is_empty() {
                m.badge.clone()
            } else {
                format!(
                    "{} shortcut{}",
                    m.keys.len(),
                    if m.keys.len() == 1 { "" } else { "s" }
                )
            };
            (polish::card_title(&m.name), m.cover.clone(), m.enabled, sub)
        };
        let required = if shop {
            None
        } else {
            self.mods[i]
                .target
                .as_ref()
                .filter(|t| t.source != t.current)
                .map(|t| format!("Target · {}", repair::targets::label(&t.current)))
                .or_else(|| self.mods[i].requirement.map(|r| r.badge()))
        };
        let variant = if shop {
            None
        } else {
            let variant = Some(&self.mods[i].badge).filter(|s| !s.is_empty());
            if self.mods[i]
                .requirement
                .is_some_and(|r| r.kind == repair::outfit_requirements::Kind::Hat)
            {
                required.as_ref().or(variant)
            } else {
                variant.or(required.as_ref())
            }
        };
        let kind = if shop { None } else { self.mods[i].kind };
        let kind_label = kind.map(|k| match variant {
            Some(label) => format!("{} · {label}", k.label()),
            None => k.label().to_string(),
        });
        let variant = kind_label.as_ref().or(variant);
        let title_size = (label_width / 8.5).clamp(12., 14.);
        let (shown_title, shortened) =
            polish::title_lines(cx, &title, label_width, title_size, variant.is_some());
        let hot = self.hovered == Some((shop, i));
        let hover = self.motion.cover_level(shop, i, hot);
        let level = if shop {
            0.
        } else {
            self.motion.level(i, enabled)
        };
        let id = if shop { "shop-tile" } else { "library-tile" };
        let source=effects::Rect::default();
        let mut frame = row()
            .size(px(side))
            .when(!shop && self.motion.enabled,|d|d.child(effects::measure(source.clone())))
            .flex_none()
            .relative()
            .justify_center()
            .rounded(px(11.))
            .overflow_hidden()
            .bg(rgb(PANEL));
        // Both cover sources validate files when loaded. Never stat every
        // visible tile again for every frame of a hover or accent animation.
        if let Some(path) = path {
            frame = frame.child(cover_art(path, side));
        } else if shop {
            let loading = !self.shop_covers.contains_key(&self.results[i].id);
            let placeholder = col().items_center().gap_2()
                .child(svg().path("banana").size(px(34.)).text_color(rgb(if loading { 0xffd725 } else { LINE })));
            frame = if loading {
                frame.child(placeholder.child(feedback::chase(
                    ("cover-loading", self.results[i].id), 54., 0xffd725, self.motion.enabled,
                )))
            } else {
                frame.child(placeholder.child(text("No cover", 12., DIM)))
            };
        } else if let Some(kind) = kind {
            frame = frame.child(kind.artwork(side));
        } else {
            frame = frame.child(
                col()
                    .items_center()
                    .gap_2()
                    .text_color(rgb(DIM))
                    .child(avatar(self.agent(), 46.))
                    .child(text("No preview", 12., DIM)),
            )
        }
        frame = frame.child(cover_corners(11., 0x202021));
        frame = frame.child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(11.))
                .border_color(rgb(DARK))
                .border_2(),
        );
        let outdated = self.tools.settings.repair_alpha && !shop && self.mods[i].outdated;
        let older = if shop {
            self.results[i].older
        } else {
            self.mods[i].older
        };
        if !shop && (outdated || older) && !self.has_conflict(&self.mods[i]) && !self.picks.active {
            frame = frame.child(
                row()
                    .absolute()
                    .left(px(9.))
                    .bottom(px(11.))
                    .rounded_full()
                    .h(px(23.))
                    .px(px(5.))
                    .gap_1()
                    .bg(rgba(0x0b0b0be6))
                    .child(svg().path("warn").size(px(13.)).text_color(rgb(0xffac54)))
                    .when(hot && side >= 170., |d| {
                        d.child(text(
                            if outdated { "Outdated" } else { "Older mod" },
                            11.,
                            0xffbd76,
                        ))
                    }),
            );
        }
        if shop && (outdated || older) {
            frame = frame.child(
                col()
                    .absolute()
                    .left(px(7.))
                    .top(px(7.))
                    .rounded(px(7.))
                    .p(px(2.))
                    .bg(rgba(0x080808ef))
                    .text_color(rgb(0xff656e))
                    .child(svg().path("warn").size(px(22.)).text_color(rgb(0xff3527)))
                    .when(hover > 0.01 && side >= 148., |d| {
                        d.child(
                            text(
                                if outdated {
                                    "Outdated"
                                } else {
                                    "Possibly outdated"
                                },
                                11.,
                                0xff9299,
                            )
                            .opacity(hover),
                        )
                        .child(text("May not work", 11., 0xffffff).opacity(hover))
                    }),
            );
        }
        if !shop && self.picks.active {
            let picked = self.picks.paths.contains(&self.mods[i].path);
            frame = frame
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(11.))
                        .border(px(3.))
                        .border_color(rgb(if picked { accent() } else { LINE }))
                        .when(!picked, |d| d.bg(rgba(0x00000059))),
                )
                .child(
                    row()
                        .absolute()
                        .top(px(8.))
                        .right(px(8.))
                        .size(px(28.))
                        .justify_center()
                        .rounded_full()
                        .border_2()
                        .border_color(rgb(if picked { accent() } else { WHITE }))
                        .bg(rgb(if picked { accent() } else { DARK }))
                        .text_color(rgb(DARK))
                        .when(picked, |d| d.child(icon("\u{e73e}"))),
                );
        } else if !shop {
            if hot
                || self
                    .tools
                    .settings
                    .favorites
                    .contains(&collection::key(&self.mods[i].path))
            {
                frame = frame.child(self.star_mod(i, cx));
            }
            if hot {
                frame = frame.child(
                    row()
                        .id(("pick-cover", i))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .absolute()
                        .top(px(8.))
                        .left(px(8.))
                        .rounded_full()
                        .size(px(25.))
                        .bg(rgba(0x080808de))
                        .justify_center()
                        .child(
                            div()
                                .size(px(15.))
                                .rounded_full()
                                .border_2()
                                .border_color(rgb(WHITE)),
                        )
                        .tooltip(|_, cx| cx.new(|_| polish::Tip("Ctrl+click to select / Shift+click for a range")).into())
                        .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            s.pick_mod(i, e.modifiers().shift, cx)
                        })),
                );
            }
            frame = frame.child(
                row()
                    .id(("toggle", i))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .absolute()
                    .right(px(8.))
                    .bottom(px(8.))
                    .p(px(4.))
                    .rounded_full()
                    .border_2().border_color(rgb(0x030303))
                    .bg(rgb(0x303030))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(0x51582c)))
                    .active(|d| d.opacity(0.82))
                    .child(self.motion.track(i, enabled))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        cx.stop_propagation();
                        s.switch(i, cx)
                    })),
            );
            if hover > 0.
                && side >= 148.
                && !older
                && !outdated
                && !self.has_conflict(&self.mods[i])
            {
                frame = frame.child(
                    row()
                        .absolute()
                        .left(px(8.))
                        .bottom(px(10.))
                        .max_w(px(side - 69.))
                        .rounded(px(7.))
                        .px_2()
                        .py_1()
                        .bg(rgba(0x080808ee))
                        .opacity(hover)
                        .child(text(caption, 11., WHITE).truncate()),
                );
            }
        }
        if !shop && !self.picks.active && self.has_conflict(&self.mods[i]) {
            frame = frame.child(
                text("Conflict", 12., 0xffc48a)
                    .absolute()
                    .bottom(px(11.))
                    .left(px(7.))
                    .px_2()
                    .py_1()
                    .rounded_full()
                    .bg(rgb(0x492111))
                    .font_weight(FontWeight::BOLD),
            );
        }
        if shop && let Some(badge) = self.store_install_badge(&self.results[i], side, cx) {
            frame = frame.child(badge);
        } else if shop && self.ranked_store(){frame=frame.children(self.feed_badge(self.results[i].id,side));}
        let picked = !shop && self.picks.active && self.picks.paths.contains(&self.mods[i].path);
        let edge = if picked {
            Some(accent())
        } else if level > 0. || hover > 0. {
            Some(motion::mix(0x494949, accent(), level.max(hover)))
        } else {
            None
        };
        let mut card = col()
            .id((id, i))
            .w(px(width))
            .relative()
            .flex_none()
            .items_center()
            .pt(px(if shop { 4. } else { 6. }))
            .pb(px(9.))
            .child(skin::card(17., edge))
            .when(shop, |d| {
                let item = &self.results[i];
                d.child(row().w(px(side)).h(px(27.)).flex_none()
                    .rounded_t(px(11.)).pl_2().pr(px(3.)).gap_1()
                    .bg(linear_gradient(180.,linear_color_stop(rgb(0x393939),0.),linear_color_stop(rgb(0x191919),1.)))
                    .child(svg().path("like").size(px(15.)).text_color(rgb(0xeeeeee)))
                    .child(text(item.likes.to_string(),14.,WHITE)
                        .font_family(skin::DISPLAY).font_weight(FontWeight::BLACK)
                        .flex_1().min_w_0().truncate())
                    .child(self.bookmark_control(item,true,cx)))
            })
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                    if !shop && !s.picks.active {
                        s.hold_card(i, e.position, cx)
                    }
                }),
            )
            .when(!shop,|d|d.on_mouse_down(MouseButton::Middle,cx.listener(move |s,_,_,cx|{cx.stop_propagation();s.middle(i,cx)})))
            .child(frame)
            .child(
                div()
                    .w(px(label_width))
                    .mt(px(4.))
                    .id((if shop { "listing-name" } else { "mod-title" }, i))
                    .when(shortened, |v| {
                        v.tooltip(move |_, cx| cx.new(|_| polish::DetailTip(title.clone())).into())
                    })
                    .whitespace_nowrap()
                    .h(px(if variant.is_some() {
                        18.
                    } else if shop {
                        32.
                    } else {
                        38.
                    }))
                    .overflow_hidden()
                    .text_size(px(title_size))
                    .font_family(skin::DISPLAY)
                    .italic()
                    .font_weight(FontWeight::BLACK)
                    .line_height(px(if shop { 16. } else { 18. }))
                    .text_color(rgb(motion::mix(WHITE, accent(), hover.max(level * 0.85))))
                    .child(shown_title),
            )
            .when_some(variant, |d, label| {
                d.child(
                    text(
                        fitted_label(cx, label, label_width, 12.5, FontWeight::BOLD, false),
                        12.5,
                        if enabled {
                            accent()
                        } else {
                            kind.map_or(0xb3dbf3, other::Kind::color)
                        },
                    )
                    .font_weight(FontWeight::BOLD)
                    .w(px(label_width))
                    .h(px(20.))
                    .truncate(),
                )
            })
            .on_hover(cx.listener(move |s, on: &bool, _, cx| {
                if (*on) != (s.hovered == Some((shop, i))) {
                    s.motion.hover(shop, i, *on);
                }
                if *on {
                    s.hovered = Some((shop, i))
                } else if s.hovered == Some((shop, i)) {
                    s.hovered = None
                }
                cx.notify()
            }))
            .on_click(cx.listener(move |s, event: &ClickEvent, _, cx| {
                let modifiers = event.modifiers();
                s.hovered = None;
                s.capture = None;
                s.field = Field::None;
                if shop {
                    s.details(i, cx)
                } else if s.picks.active || modifiers.control || modifiers.shift {
                    s.pick_mod(i, modifiers.shift, cx)
                } else {
                    s.outfit.dismiss();
                    if s.motion.enabled{s.effects.start_cover(&source,i,s.mods[i].cover.clone());}
                    s.expanded = Some(i);
                    s.shortcut_anchor = None;
                    s.say("Click a shortcut to change it · Esc to return", false);
                    s.confirm = false;
                    cx.notify()
                }
            }));
        let (size, updated) = if shop {
            let m = &self.results[i];
            (m.download_size, m.updated)
        } else {
            let m = &self.mods[i];
            (Some((m.bytes, false)), m.updated)
        };
        card = card.child(
            card_meta::tile_line(size, updated, label_width)
                .w(px(label_width)).mt(px(3.)),
        );
        if !shop { card = self.drag_mod(i, card); }
        if !shop || !self.motion.enabled || i >= 8 {
            return card.into_any_element();
        }
        card.with_animation(
            ("shop-in", i),
            Animation::new(Duration::from_millis(180 + 16 * (i % 4) as u64)),
            |d, t| d.relative().top(px(9. * (1. - t).powi(3))),
        )
        .into_any_element()
    }
    fn library(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.expanded.is_some() {
            return self.editor(cx).into_any_element();
        }
        let mut list = col()
            .id(("library", self.selected))
            .flex_1()
            .min_h_0()
            .track_scroll(&self.card_scroll)
            .overflow_y_scroll()
            .px_4()
            .pb_4()
            .gap_4();
        let visible = self.library_slots();
        let count = visible.len();
        if count == 0 && !self.is_other() {
            return col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_3()
                .child(text("No mods installed", 18., WHITE))
                .child(
                    action("empty-browse", "banana", 0xffde13)
                        .child("Browse GameBanana")
                        .on_click(cx.listener(|s, _, _, cx| s.open_library_store(cx))),
                )
                .into_any_element();
        }
        if count == 0 {
            return col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_2()
                .child(svg().path("folder").size(px(34.)).text_color(rgb(DIM)))
                .child(text(
                    if self.other.filter.is_some() {
                        "No mods in this category"
                    } else {
                        "No other mods installed"
                    },
                    17.,
                    WHITE,
                ))
                .when(self.other.filter.is_some(), |d| {
                    d.child(
                        btn("show-all-other")
                            .child("Show all")
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.other.filter = None;
                                s.card_scroll = ScrollHandle::new();
                                cx.notify()
                            })),
                    )
                })
                .into_any_element();
        }
        let (cols, side) = self.columns();
        let inset = self.grid_inset(cols, side);
        for start in (0..count).step_by(cols) {
            let mut line = row().items_start().flex_none().pl(px(inset)).gap(px(14.));
            for slot in &visible[start..(start + cols).min(count)] {
                line = line.child(self.library_slot(slot, side, cx));
            }
            list = list.child(line)
        }
        list.into_any_element()
    }
    fn editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let i = self.expanded.unwrap();
        let m = &self.mods[i];
        let extra = if m.walk_proxy.is_some() || (m.requirement.is_some() && m.target.is_none()) {
            98.
        } else if m.target.is_some() {
            60.
        } else {
            0.
        };
        let layout = shortcut_grid::Layout::new(
            self.width - self.rail(), self.tools.height, extra, m.keys.len(),
        );
        let panel = col().min_h_0().flex_1();
        let description = self.mod_description(i);
        let mut card = col().id(("editor", i * 2 + usize::from(description.is_some())))
            .min_h_0().flex_1().overflow_y_scroll().px_4().pb(px(6.)).gap(px(8.));
        if let Some(proxy) = m.walk_proxy {
            card=card.child(col().rounded(px(16.)).p_3().border_2().border_color(rgb(DARK)).bg(rgb(PANEL)).flex_none().gap_1()
                .child(text(format!("{proxy} · Default outfit"),16.,accent()))
                .child(div().text_size(px(13.)).text_color(rgb(WHITE)).child(format!("Turn off other {proxy} outfits first. Press F10 and reload the area once. Cycle and reset the appearance with the shortcuts below."))));
        } else if let Some(t) = &m.target {
            card = card.child(self.outfit_control(i, t, cx));
        } else if let Some(needed) = m.requirement {
            card = card.child(col().gap_1().flex_none().child(outfit_hint(needed))
                .child(div().px_2().text_size(px(12.)).text_color(rgb(DIM)).child("Changing the outfit is unavailable for this model. No compatible conversion was found.")));
        }
        card = card.child(self.mod_identity(i, layout.side, cx));
        if let Some(content) = description {
            return panel.child(card.child(content));
        }
        let keys_box = self.shortcut_grid(i, &layout, cx);
        if !self.motion.enabled {
            return panel.child(card.child(keys_box));
        }
        card = card.child(keys_box.with_animation(
            ("open", i),
            Animation::new(Duration::from_millis(155)),
            |d, t| d.relative().top(px(11. * (1. - t).powi(3))),
        ));
        panel.child(card)
    }
    fn rating_picker(&self, cx: &mut Context<Self>) -> Div {
        let mut group = row()
            .flex_none()
            .h(px(32.))
            .rounded_full()
            .bg(rgb(DARK))
            .border_1()
            .border_color(rgb(LINE))
            .p(px(2.))
            .gap(px(2.))
            .child(
                text("NSFW", 11., DIM)
                    .italic()
                    .font_weight(FontWeight::BLACK)
                    .px(px(6.)),
            );
        for (label, mode) in [
            ("Hide", Rating::Hide),
            ("All", Rating::All),
            ("Only", Rating::Only),
        ] {
            let selected = mode == self.rating;
            group = group.child(
                row()
                    .id(label)
                    .w(px(42.))
                    .h(px(26.))
                    .justify_center()
                    .cursor_pointer()
                    .rounded_full()
                    .when(selected, |d| d.bg(rgb(accent())))
                    .when(!selected, |d| d.hover(|d| d.bg(rgb(LINE))))
                    .child(
                        text(label, 12., if selected { DARK } else { WHITE })
                            .italic()
                            .font_weight(FontWeight::BLACK),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.rating != mode {
                            s.rating = mode;
                            s.browse(cx);
                            if s.creator.is_none() && mode.save().is_err() {
                                s.say("Could not save your filter preference", true);
                            }
                        }
                    })),
            );
        }
        group
    }
    fn sort_choices(&self, cx: &mut Context<Self>) -> Div {
        let top=if self.creator.is_some(){self.creator_header_height()+39.}else if self.global_store(){149.}else{117.};
        let mut menu = col()
            .absolute()
            .top(px(top))
            .right_4()
            .w(px(204.))
            .bg(rgb(PANEL))
            .border_2()
            .border_color(rgb(DARK))
            .rounded(px(21.))
            .shadow_lg()
            .p_1()
            .gap(px(2.))
            .occlude();
        for order in StoreSort::OPTIONS {
            let active = order == self.sort;
            menu = menu.child(
                control(
                    order.label(),
                    if active { Face::Accent } else { Face::Black },
                )
                .px_3()
                .h(px(32.))
                .justify_between()
                .text_size(px(13.))
                .child(order.label())
                .when(active, |d| d.child(icon("\u{e73e}")))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.sort_menu = false;
                    if s.sort != order {
                        s.sort = order;
                        s.browse(cx);
                    }
                    cx.notify()
                })),
            );
        }
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .id("close-sort")
                    .occlude()
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.sort_menu = false;
                        cx.notify()
                    })),
            )
            .map(|d| {
                if self.motion.enabled {
                    d.child(menu.with_animation(
                        "order-in",
                        Animation::new(Duration::from_millis(160)),
                        move |menu, t| {
                            let remain = (1. - t).powi(3);
                            menu.top(px(top - remain * 6.)).opacity(1. - 0.65 * remain)
                        },
                    ))
                } else {
                    d.child(menu)
                }
            })
    }
    fn shop(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = col().min_h_0().flex_1().px_4().gap_3();
        if let Some(view)=self.creator.as_ref().filter(|v|v.about){return body.child(self.creator_about(view,cx))}
        if let Some(list)=self.followed_creators(cx){return body.child(list)}
        if !self.ranked_store(){body =
            body.child(
                row()
                    .gap_2()
                    .child(self.input(Field::Search, cx))
                    .child(self.hide_control(cx))
                    .when(self.creator.is_none(), |d| d.child(self.bookmark_tab(cx)))
                    .when(self.layout_width() >= 990. && self.catalog.is_none() && self.creator.is_none(), |d| {
                        d.child(btn("submit").child("Search").on_click(cx.listener(
                            |s, _, _, cx| {
                                s.page = 1;
                                s.browse(cx)
                            },
                        )))
                    })
                    .when(self.catalog.is_none(), |d| {
                        d.child(
                            btn("sort")
                                .flex_none()
                                .child(icon("\u{e8cb}"))
                                .child(self.sort.label())
                                .child(icon(if self.sort_menu {
                                    "\u{e70e}"
                                } else {
                                    "\u{e70d}"
                                }))
                                .when(self.sort_menu, |d| d.text_color(rgb(accent())))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.sort_menu = true;
                                    s.field = Field::None;
                                    cx.notify();
                                })),
                        )
                    }),
            );

        }
        if self.results.is_empty() {
            return body.child(self.discovery_empty(cx).unwrap_or_else(||self.store_empty(cx)));
        }
        let (cols, side) = self.columns();
        let inset = self.grid_inset(cols, side);
        let lines = self.results.len().div_ceil(cols);
        let seq = self.serial;
        let list = uniform_list(
            "store-grid",
            lines,
            cx.processor(move |s, range: std::ops::Range<usize>, window, cx| {
                s.visible_covers(range.start * cols, (range.end + 1) * cols, cx);
                if range.end + 1 >= lines && s.next && !s.busy && !s.page_failed {
                    let view = cx.weak_entity();
                    window.on_next_frame(move |_, cx| {
                        let _ = view.update(cx, |s, cx| {
                            if s.serial == seq
                                && s.shop
                                && s.detail.is_none()
                                && !s.busy
                                && s.next
                                && !s.page_failed
                            {
                                s.page += 1;
                                s.load_page(cx)
                            }
                        });
                    });
                }
                range
                    .map(|line| {
                        let mut strip = row()
                            .items_start()
                            .pl(px(inset))
                            .h(px(side + card_meta::STORE_ROW_EXTRA))
                            .gap(px(14.));
                        for idx in line * cols..((line + 1) * cols).min(s.results.len()) {
                            strip = strip.child(s.motion.slide_row(
                                format!("shop-{}", s.results[idx].id),
                                line as f32 * (side + card_meta::STORE_ROW_EXTRA),
                                s.tile(idx, true, side, cx),
                            ))
                        }
                        strip
                    })
                    .collect()
            }),
        )
        .track_scroll(self.feed.clone())
        .flex_1()
        .min_h_0()
        .w_full();
        body.child(list).when(self.page_failed, |d| {
            d.child(
                btn("retry")
                    .mb_2()
                    .child("Retry loading more")
                    .on_click(cx.listener(|s, _, _, cx| s.load_page(cx))),
            )
        })
    }
}
fn code(key: &str) -> Option<String> {
    let upper = key.to_ascii_uppercase();
    let s = upper.as_str();
    if s.len() == 1 && s.as_bytes()[0].is_ascii_alphanumeric() {
        return Some(upper);
    }
    if s.strip_prefix('F')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n))
    {
        return Some(format!("VK_{s}"));
    }
    let name = match s {
        "UP" | "DOWN" | "LEFT" | "RIGHT" | "SPACE" | "HOME" | "END" | "DELETE" | "INSERT"
        | "TAB" => s,
        "ENTER" => "RETURN",
        "BACKSPACE" => "BACK",
        "PAGEUP" => "PRIOR",
        "PAGEDOWN" => "NEXT",
        "-" => "OEM_MINUS",
        "=" => "OEM_PLUS",
        "," => "OEM_COMMA",
        "." => "OEM_PERIOD",
        "/" => "OEM_2",
        ";" => "OEM_1",
        "[" => "OEM_4",
        "]" => "OEM_6",
        "'" => "OEM_7",
        _ => return None,
    };
    Some(format!("VK_{name}"))
}
impl Render for Ui {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_motion_preference();
        self.sync_swaps(cx);
        self.sync_alerts(cx);
        self.sync_character_order(cx);
        self.motion.tick(window);
        self.tick_accent(window);
        self.width = window.viewport_size().width.into();
        self.track_navigation();
        self.tick_workspace(window);
        let height: f32 = window.viewport_size().height.into();
        self.tools.height = height;
        self.tick_effects(window);
        let content_height = (height - preset_bar::HEIGHT).max(1.);
        let base = div()
            .flex()
            .size_full()
            .overflow_hidden()
            .bg(rgb(BG))
            .text_color(rgb(WHITE))
            .text_size(px(14.))
            .font_family("Segoe UI")
            .relative()
            .child(appearance::backdrop(&self.tools.settings, accent()))
            .children(self.character_art())
            .child(self.mouse_layer(cx))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left,cx.listener(|s,_,_,_|s.effects.dismiss_intro()))
            .on_mouse_up(MouseButton::Right,cx.listener(|s,_,_,cx|s.release_card(cx)))
            .on_drop(cx.listener(|s,files:&ExternalPaths,_,cx|s.review_drop(None,files.paths(),cx)))
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|s, _, _, cx| {
                    cx.stop_propagation();
                    s.thumb(false,cx)
                }))
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|s, _, _, cx| {
                    cx.stop_propagation();
                    s.thumb(true,cx)
                }));
        if self.downloads.closing {
            return base.child(feedback::loading("closing", "logo",
                if self.transfer.is_some() { "Saving download progress…" } else { "Finishing transfer…" },
                accent(), self.motion.enabled)).into_any_element();
        }
        let page = if self.tools.page.is_some() {
            Some(self.manager_view(cx))
        } else if self.tools.settings.repair_alpha && self.check.open {
            Some(self.check_view(cx))
        } else if self.storage.open {
            Some(self.storage_view(content_height, cx))
        } else if self.show_queue {
            Some(self.queue_view(cx))
        } else if self.detail.is_some() {
            if self.gallery.full {
                return base.child(self.mod_page(height, cx)).into_any_element();
            }
            Some(self.mod_page(content_height, cx))
        } else {
            None
        };
        let quiet = self.clean_library() || matches!(self.tools.page,Some(manager::Page::Presets|manager::Page::Folders));
        // The sidebar never changes parent or vertical origin during navigation.
        // Only the workspace on the right can gain or lose the preset strip.
        let rail = col()
            .flex_none()
            .relative()
            .bg(rgb(SIDE))
            .child(self.brand(cx).h(px(preset_bar::HEIGHT)).border_b_1())
            .child(self.sidebar(cx))
            .when(page.is_some() && self.preset_locked(), |d| {
                d.child(div().absolute().inset_0().occlude().bg(rgba(0x00000066)))
            });
        let base = base.child(rail);
        let workspace = col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when(!matches!(self.tools.page,Some(manager::Page::Presets|manager::Page::Folders)), |d| d.child(self.preset_header(cx)));
        if let Some(page) = page {
            return base
                .child(workspace.child(self.workspace_content(page)))
                .child(self.overlays(window, cx))
                .into_any_element();
        }
        let header=if self.shop && let Some(view)=&self.creator{
            self.creator_heading(view,cx)
        }else if self.ranked_store(){
            self.discovery_header(cx)
        }else if self.shop {
            row().flex_none().h(px(if self.global_store(){60.}else{78.})).px_4().gap_3()
                .map(|d|{
                    if self.catalog.is_some(){return d.child(col().flex_1().min_w_0()
                        .child(text("Bookmarks",21.,WHITE).truncate())
                        .child(text(format!("{} saved",self.tools.settings.bookmarks.len()),12.,DIM)))}
                    if self.general{return d.child(self.category_button(cx))}
                    d.child(self.agent_avatar(cx)).child(col().flex_1().min_w_0()
                        .child(text("GameBanana",21.,WHITE).truncate())
                        .child(text(self.agent().name.clone(),12.,DIM).truncate()))
                })
                .child(self.rating_picker(cx))
                .when(self.creator.is_none(),|d|d.child(action("back","back",0xff6021)
                    .when(self.layout_width()<780.,|d|d.w(px(37.)).px_0())
                    .when(self.layout_width()>=780.,|d|d.child("Library"))
                    .on_click(cx.listener(|s,_,_,cx|{s.catalog=None;s.leave(cx)}))))
        }else{self.character_heading(cx)};
        let footer = row()
            .bg(rgb(SIDE))
            .flex_none()
            .h(px(40.))
            .border_t_1()
            .border_color(rgb(LINE))
            .gap_2()
            .px_4()
            .map(|d| {
                if !self.error && self.status.contains("Press F10") {
                    let prefix = self
                        .status
                        .split_once(" · Press F10")
                        .map(|(a, _)| a.to_owned());
                    d.when_some(prefix, |v, p| {
                        v.child(
                            text(p, 12., accent())
                                .font_weight(FontWeight::BOLD)
                                .max_w(px(224.))
                                .truncate(),
                        )
                    })
                    .child(
                        row()
                            .rounded_full()
                            .bg(rgb(DARK))
                            .border_1()
                            .border_color(rgb(0x454545))
                            .h(px(21.))
                            .px(px(6.))
                            .child(
                                text(
                                    "F10",
                                    12.,
                                    if self.pending_reload { accent() } else { WHITE },
                                )
                                .font_weight(FontWeight::BLACK),
                            ),
                    )
                    .child(
                        text("Apply changes in ZZZ", 12., DIM)
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                } else {
                    d.child(div().size(px(6.)).rounded_full().bg(rgb(if self.error {
                        0xff997c
                    } else {
                        accent()
                    })))
                    .child(
                        text(
                            self.status.clone(),
                            12.,
                            if self.error { 0xffad9c } else { DIM },
                        )
                        .flex_1()
                        .truncate(),
                    )
                }
            })
            .when(
                self.shop && !self.picks.review && !self.creator.as_ref().is_some_and(|v|v.about),
                |d| d.child(self.grid_picker(cx)),
            )
            .when(self.undo.is_some() && !self.shop, |d| {
                d.child(
                    btn("undo")
                        .child(icon("\u{e7a7}"))
                        .h(px(26.))
                        .child("Undo")
                        .on_click(cx.listener(|s, _, _, cx| s.undo(cx))),
                )
            });
        base.child(
            workspace.child(self.workspace_content(
                col()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .when(self.global_store(),|d|d.child(self.discovery_tabs(cx)))
                    .child(if self.picks.active {
                        self.pick_bar(cx)
                    } else {
                        header
                    })
                    .when(
                        self.is_other()
                            && !self.shop
                            && self.expanded.is_none()
                            && !self.picks.active,
                        |d| d.child(self.other_toolbar(cx)),
                    )
                    .map(|d| {
                        if self.shop {
                            d.child(self.shop(cx))
                        } else {
                            d.child(self.library(cx))
                        }
                    })
                    .when(self.transfer.is_some(), |d| d.child(self.transfer_bar(cx)))
                    .when(self.error || (!quiet && !self.creator.as_ref().is_some_and(|v|v.about)), |d| d.child(footer))
                    .when(self.general && self.types.open, |d| {
                        d.child(self.category_menu(cx))
                    })
                    .when(self.shop && self.sort_menu, |d| {
                        d.child(self.sort_choices(cx))
                    }),
            )),
        )
        .children(self.moving_cover())
        .when_some(self.library_flyout, |d, k| {
            d.child(self.library_options(k, cx))
        })
        .when(self.tools.menu.is_some(), |d| d.child(self.card_menu(cx)))
        .child(self.overlays(window, cx))
        .children(self.startup())
        .into_any_element()
    }
}
impl Drop for Ui {
    fn drop(&mut self) {
        self.imports.cancel_worker();
        self.auto_install_on_exit();
        if let Some(token) = &self.transfer {
            token.pause();
        }
    }
}
fn main() {
    let Some(instance) = instance::Instance::acquire(&home()) else {
        return;
    };
    Application::new().with_assets(skin::Icons).run(move |cx| {
        skin::register_fonts(cx);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(860.), px(628.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(710.), px(478.))),
            titlebar: Some(TitlebarOptions {
                title: Some("Mod Station for ZZZ".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        if let Some(wizard) = setup::Wizard::startup() {
            cx.open_window(options, move |win, cx| wizard.open(instance, win, cx)).unwrap();
        } else {
            cx.open_window(options, move |win, cx| open_library(instance, win, cx, false)).unwrap();
        }
        cx.activate(true)
    })
}

fn open_library(instance: instance::Instance, win: &mut Window, cx: &mut App, replace: bool) -> Entity<Ui> {
    instance.tag(win);
    let build = move |win: &mut Window, cx: &mut Context<Ui>| {
        cx.observe_window_activation(win, |ui, w, cx| {
            if !w.is_window_active(){ui.controls.cancel();cx.notify();}
            if w.is_window_active() {
                skin_settings::remember();
            }
            if w.is_window_active() && !ui.shop {
                ui.refresh();
                cx.notify()
            } else if w.is_window_active() {
                if ui.reconcile_presets() {
                    ui.refresh();
                } else {
                    ui.preset_bar.refresh_menu();
                }
                cx.notify()
            } else if ui.capture.take().is_some() {
                ui.say("Shortcut unchanged", false);
                cx.notify()
            }
        })
        .detach();
        let mut ui = Ui::new(cx);
        ui.downloads.instance = Some(instance);
        ui
    };
    let view = if replace {
        win.replace_root(cx, build)
    } else {
        cx.new(|cx| build(win, cx))
    };
    let closing = view.downgrade();
    win.on_window_should_close(cx, move |window, cx| {
        closing
            .update(cx, |s, cx| s.prepare_close(window, cx))
            .unwrap_or(true)
    });
    view.update(cx, |ui, cx| {
        ui.warm_portraits(cx);
        ui.watch_library(cx);
        ui.resume_downloads(cx);
        ui.schedule_updates(cx);
        ui.watch_charts(cx);
        ui.schedule_app_updates(cx)
    });
    view.read(cx).focus.focus(win);
    view
}
