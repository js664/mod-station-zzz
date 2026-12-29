//! Virtual library view. Physical category folders remain the source of mod identity.
use super::*;
use std::path::Path;
use std::sync::LazyLock;

pub(super) const NAME: &str = "Other";
pub(super) const ID: u64 = 29874;

static ROSTER: LazyLock<Vec<String>> = LazyLock::new(|| {
    let rows: Vec<serde_json::Value> = serde_json::from_str(include_str!("agents.json")).unwrap();
    rows.iter()
        .map(|r| r["_sName"].as_str().unwrap().to_owned())
        .collect()
});
pub(super) fn character(name: &str) -> bool {
    ROSTER.iter().any(|a| a.eq_ignore_ascii_case(name))
}
pub(super) fn route(name: &str) -> &str {
    if character(name) { name } else { NAME }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Ui,
    Skins,
    Bangboo,
    Misc,
    Unknown,
}
impl Kind {
    pub fn classify(group: &str) -> Self {
        let group = group.trim();
        let top = categories::parent_id(group);
        match top {
            Some(30395) => Self::Ui,
            Some(30305) => Self::Skins,
            Some(30702) => Self::Bangboo,
            Some(29874) => Self::Misc,
            _ if group.eq_ignore_ascii_case("Misc")
                || group.eq_ignore_ascii_case("Miscellaneous") =>
            {
                Self::Misc
            }
            _ if group.eq_ignore_ascii_case("Bangboo") => Self::Bangboo,
            _ => Self::Unknown,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Ui => "UI",
            Self::Skins => "Skins",
            Self::Bangboo => "Bangboo",
            Self::Misc => "Misc",
            Self::Unknown => "Unknown",
        }
    }
    pub fn color(self) -> u32 {
        match self {
            Self::Ui => 0x42d7ff,
            Self::Skins => 0xffb051,
            Self::Bangboo => 0xffdb29,
            Self::Misc => 0xc4a5ff,
            Self::Unknown => 0xbabac1,
        }
    }
    pub(super) fn artwork(self, side: f32) -> Div {
        let glyph = match self {
            Self::Ui => "interface",
            Self::Skins => "shirt",
            Self::Bangboo => "bot",
            Self::Misc => "modules",
            Self::Unknown => "folder",
        };
        let size = (side * 0.42).clamp(46., 98.);
        let ink = self.color();
        row()
            .size(px(side))
            .justify_center()
            .relative()
            .flex_none()
            .bg(rgb(motion::mix(0x19191b, ink, 0.07)))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(pattern_slash(rgba(0xffffff07).into(), 7., 9.)),
            )
            .child(
                row()
                    .size(px(size))
                    .rounded_full()
                    .border_2()
                    .border_color(rgb(motion::mix(0x252528, ink, 0.34)))
                    .bg(rgb(DARK))
                    .justify_center()
                    .child(svg().path(glyph).size(px(size * 0.54)).text_color(rgb(ink))),
            )
    }
    fn store(self) -> u64 {
        match self {
            Self::Ui => 30395,
            Self::Skins => 30305,
            Self::Bangboo => 30702,
            Self::Misc => 29874,
            Self::Unknown => 0,
        }
    }
}

pub(super) fn other_path(dir: &Path, legacy: Option<&str>) -> bool {
    let parent = dir
        .parent()
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
        .unwrap_or("");
    !character(legacy.unwrap_or(parent))
}

// Generated walk packs are filed under Other but target the original proxy.
pub(super) fn walk_proxy(dir: &Path) -> Option<&'static str> {
    let p = dir.join("Walk.ini");
    let meta = p.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 32768 {
        return None;
    }
    let body = fs::read_to_string(p).ok()?;
    match body.lines().next()?.trim() {
        "namespace = MSWalkBelle" => Some("Belle"),
        "namespace = MSWalkWise" => Some("Wise"),
        _ => None,
    }
}

const FILTERS: [Option<Kind>; 6] = [
    None,
    Some(Kind::Ui),
    Some(Kind::Skins),
    Some(Kind::Bangboo),
    Some(Kind::Misc),
    Some(Kind::Unknown),
];
const SORTS: [&str; 4] = ["Default", "A–Z", "Newest", "Largest"];
#[derive(Default)]
pub(super) struct View {
    pub filter: Option<Kind>,
    sort: usize,
}
impl View {
    fn indices(&self, mods: &[Item]) -> Vec<usize> {
        let mut ids: Vec<_> = (0..mods.len())
            .filter(|&i| self.filter.is_none() || mods[i].kind == self.filter)
            .collect();
        match self.sort {
            1 => ids.sort_by_cached_key(|&i| mods[i].name.to_lowercase()),
            2 => ids.sort_by_key(|&i| std::cmp::Reverse(mods[i].updated)),
            3 => ids.sort_by_key(|&i| std::cmp::Reverse(mods[i].bytes)),
            _ => {}
        }
        ids
    }
}

impl Ui {
    pub(super) fn is_other(&self) -> bool {
        self.agent().id == ID
    }
    pub(super) fn visible_mods(&self) -> Vec<usize> {
        if self.is_other() {
            self.other.indices(&self.mods)
        } else {
            (0..self.mods.len()).collect()
        }
    }
    pub(super) fn other_nav(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(i) = self.agents.iter().position(|a| a.id == ID) else {
            return div().into_any_element();
        };
        let selected = self.is_other()
            && !self.shop
            && !self.show_queue
            && !self.storage.open
            && !self.check.open
            && self.tools.page.is_none();
        let ink = if selected { DARK } else { WHITE };
        row()
            .id("other-nav").group("other-count").relative()
            .when(!selected, |d|d.child(skin::surface(skin::Surface::Choice,18.).opacity(0.76)))
            .mx_2()
            .mb(px(5.))
            .px_2()
            .h(px(36.))
            .gap_2()
            .flex_none()
            .rounded_full()
            .border_2()
            .border_color(rgb(if selected { DARK } else { SIDE }))
            .bg(rgb(if selected { accent() } else { SIDE }))
            .cursor_pointer()
            .hover(move |d| {
                d.border_color(rgb(accent()))
                    .bg(rgb(if selected { accent_light() } else { PANEL }))
            })
            .child(
                row()
                    .size(px(23.))
                    .rounded_full()
                    .justify_center()
                    .bg(rgb(DARK))
                    .child(
                        svg()
                            .path("folder")
                            .size(px(15.))
                            .text_color(rgb(if selected { accent() } else { 0x38ceff })),
                    ),
            )
            .child(
                text(NAME, 14., ink).font_family(skin::DISPLAY)
                    .italic()
                    .font_weight(FontWeight::BLACK)
                    .flex_1(),
            )
            .child(
                row()
                    .opacity(0.).group_hover("other-count",|v|v.opacity(1.))
                    .rounded_full()
                    .min_w(px(23.))
                    .h(px(20.))
                    .px_1()
                    .justify_center()
                    .bg(rgb(DARK))
                    .child(
                        text(
                            self.agents[i].count.to_string(),
                            11.5,
                            if selected { accent() } else { WHITE },
                        )
                        .font_weight(FontWeight::BLACK),
                    ),
            )
            .tooltip(|_, cx| {
                cx.new(|_| polish::Tip("UI, uncategorized skins, Bangboo and miscellaneous mods"))
                    .into()
            })
            .on_click(cx.listener(move |s, _, _, cx| {
                s.filter.clear();
                s.select(i, cx)
            }))
            .into_any_element()
    }
    pub(super) fn open_library_store(&mut self, cx: &mut Context<Self>) {
        if self.is_other() {
            self.general = true;
            self.catalog = None;
            self.types = categories::Picker::default();
            self.types.current = self.other.filter.map_or(0, Kind::store);
            self.query.clear();
        }
        self.browse(cx)
    }
    pub(super) fn other_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let narrow = self.layout_width() < 798.;
        let mut line = row().w_full().px_4().gap(px(3.)).flex_none().mb_3();
        for (i, kind) in FILTERS.into_iter().enumerate() {
            let label = kind.map_or("All", Kind::label);
            let active = self.other.filter == kind;
            line = line.child(
                control(
                    ("other-filter", i),
                    if active { Face::Accent } else { Face::Black },
                )
                .h(px(30.))
                .px(px(if narrow { 7. } else { 10. }))
                .text_size(px(if narrow { 12. } else { 13. }))
                .flex_none()
                .child(label)
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.other.filter = kind;
                    s.reset_other_grid(cx)
                })),
            );
        }
        line.child(div().flex_1()).child(
            btn("other-sort")
                .px_2()
                .h(px(30.))
                .text_size(px(12.))
                .flex_none()
                .child(
                    icon("\u{e8cb}")
                        .text_size(px(13.))
                        .text_color(rgb(accent())),
                )
                .child(SORTS[self.other.sort])
                .tooltip(|_, cx| {
                    cx.new(|_| polish::Tip("Cycle sort · Default, A–Z, newest, largest"))
                        .into()
                })
                .on_click(cx.listener(|s, _, _, cx| {
                    s.other.sort = (s.other.sort + 1) % SORTS.len();
                    s.reset_other_grid(cx)
                })),
        )
    }
    fn reset_other_grid(&mut self, cx: &mut Context<Self>) {
        self.field = Field::None;
        self.hovered = None;
        self.card_scroll = ScrollHandle::new();
        self.motion.clear();
        self.chime(false);
        cx.notify()
    }
}

#[cfg(test)]
mod tests {
    use super::{Kind, NAME, Path, View, other_path, route};
    #[test]
    fn filter_and_sort_preserve_the_underlying_card_ids() {
        let item = |kind, name: &str, bytes, updated| crate::library::Item {
            sort_name: name.to_lowercase(),
            kind: Some(kind),
            walk_proxy: None,
            name: name.to_string(),
            bytes,
            updated,
            path: name.into(),
            enabled: false,
            cover: None,
            variant: String::new(),
            badge: String::new(),
            ini_label: String::new(),
            outdated: false,
            older: false,
            author: String::new(),
            submission: None,
            file_id: 0,
            keys: vec![],
            has_repair: false,
            requirement: None,
            target: None,
        };
        let mods = [
            item(Kind::Ui, "Zulu", 33, 8),
            item(Kind::Misc, "Bravo", 100, 500),
            item(Kind::Ui, "Alpha", 1, 22),
        ];
        let mut v = View::default();
        assert_eq!(v.indices(&mods), [0, 1, 2]);
        v.filter = Some(Kind::Ui);
        for (sort, want) in [[0, 2], [2, 0], [2, 0], [0, 2]].into_iter().enumerate() {
            v.sort = sort;
            assert_eq!(v.indices(&mods), want);
        }
        v.filter = Some(Kind::Unknown);
        assert!(v.indices(&mods).is_empty());
    }
    #[test]
    fn other_is_pinned_independently_of_saved_sections() {
        let mut settings = crate::collection::Settings::default();
        settings.groups = vec![2, 0, 1];
        settings.recent_characters = true;
        settings.fold_favorites = true;
        settings.fold_characters = true;
        let mut rows = [("Wise", 30316), ("Belle", 30334), (NAME, super::ID)].map(|(name, id)| {
            crate::library::Agent {
                name: name.into(),
                id,
                count: 0,
            }
        });
        settings.order(&mut rows);
        assert_eq!(rows[0].name, NAME);
        assert!(crate::sidebar_rows(&rows, &settings, "").is_empty());
        assert_eq!(crate::sidebar_rows(&rows, &settings, "other"), [(0, 0)]);
    }
    #[test]
    fn only_character_folders_are_excluded() {
        for group in [
            "UI",
            "Other",
            "Others",
            "Other & Misc",
            "Custom Folder",
            "Character Skins",
            "Bangboo Skins",
        ] {
            let p = Path::new(group).join("DISABLED_Mod");
            assert!(other_path(&p, None));
            assert_eq!(route(group), NAME);
        }
        assert!(!other_path(Path::new("Belle/Blue"), None));
        assert!(!other_path(Path::new("Others/Old"), Some("Wise")));
        assert!(other_path(Path::new("Others/Old"), Some("UI")));
        assert_eq!(route("Jane Doe"), "Jane Doe");
        assert_eq!(Kind::classify("Character UI"), Kind::Ui);
        assert_eq!(Kind::classify("Bangboo Skins"), Kind::Bangboo);
        assert_eq!(Kind::classify("Character Skins"), Kind::Skins);
        assert_eq!(Kind::classify("Other & Misc"), Kind::Misc);
        assert_eq!(Kind::classify("Unexpected"), Kind::Unknown);
    }
}
