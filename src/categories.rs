use super::*;
use std::{collections::BTreeMap, path::PathBuf, sync::LazyLock};
pub const TYPES: [(u64, &str); 4] = [
    (30305, "Character Skins"),
    (30395, "UI"),
    (30702, "Bangboo Skins"),
    (29874, "Other & Misc"),
];
static SUB: LazyLock<Vec<(u64, String, u64)>> =
    LazyLock::new(|| serde_json::from_str(include_str!("mod_types.json")).unwrap());
pub fn is_type(id: u64) -> bool {
    TYPES.iter().any(|r| r.0 == id)
}
fn label(id: u64) -> &'static str {
    TYPES
        .iter()
        .find(|r| r.0 == id)
        .map(|r| r.1)
        .or_else(|| SUB.iter().find(|r| r.0 == id).map(|r| r.1.as_str()))
        .unwrap_or("All mods")
}
pub fn glyph(id: u64) -> &'static str {
    match id {
        30305 => "\u{e77b}",
        30395 => "\u{e8a9}",
        30702 => "\u{e7fc}",
        29874 => "\u{e8f1}",
        _ => "\u{e80a}",
    }
}
pub(super) fn parent_id(name: &str) -> Option<u64> {
    TYPES
        .iter()
        .find(|r| r.1.eq_ignore_ascii_case(name))
        .map(|r| r.0)
        .or_else(|| {
            SUB.iter()
                .find(|r| r.1.eq_ignore_ascii_case(name))
                .map(|r| r.2)
        })
}
pub fn destination(id: u64) -> &'static str {
    if is_type(id) {
        return label(id);
    }
    match SUB.iter().find(|r| r.0 == id) {
        Some((_, name, 30305)) => name.as_str(),
        Some((_, _, parent)) => label(*parent),
        None => "Other & Misc",
    }
}

// Existing folders keep their paths so ZZMI references and repair histories stay valid.
fn cache() -> PathBuf {
    home().join("mod-categories.json")
}
pub(super) fn mapping() -> BTreeMap<u64, u64> {
    serde_json::from_slice(&fs::read(cache()).unwrap_or_default()).unwrap_or_default()
}
fn uncategorized() -> Vec<(PathBuf, u64)> {
    let mut rows = vec![];
    for dir in ["Others", "Other"] {
        for e in fs::read_dir(root().join(dir))
            .into_iter()
            .flatten()
            .flatten()
        {
            if !e.file_type().is_ok_and(|t| t.is_dir())
                || e.file_name().to_string_lossy().starts_with('.')
            {
                continue;
            }
            let meta = fs::read(e.path().join(".modmanager.json")).unwrap_or_default();
            let id = serde_json::from_slice::<serde_json::Value>(&meta)
                .ok()
                .and_then(|v| v["source"]["modId"].as_u64())
                .unwrap_or(0);
            rows.push((e.path(), id))
        }
    }
    rows
}
pub fn legacy_dirs() -> Vec<(PathBuf, &'static str)> {
    let known = mapping();
    uncategorized()
        .into_iter()
        .map(|(dir, id)| {
            (
                dir,
                known
                    .get(&id)
                    .copied()
                    .map(destination)
                    .unwrap_or("Unknown"),
            )
        })
        .collect()
}
fn identify() -> anyhow::Result<bool> {
    let mut map = mapping();
    let ids = uncategorized()
        .into_iter()
        .map(|v| v.1)
        .filter(|id| *id > 0 && !map.contains_key(id))
        .collect::<Vec<_>>();
    if ids.is_empty() {
        return Ok(false);
    }
    for batch in ids.chunks(10) {
        let rows: Vec<serde_json::Value> = store::client()
            .get("https://gamebanana.com/apiv11/Mod/Multi")
            .query(&[
                (
                    "_csvRowIds",
                    batch
                        .iter()
                        .map(u64::to_string)
                        .collect::<Vec<_>>()
                        .join(","),
                ),
                ("_csvProperties", "_idRow,_aCategory".into()),
            ])
            .timeout(Duration::from_secs(8))
            .send()?
            .error_for_status()?
            .json()?;
        for v in rows {
            if let (Some(id), Some(cat)) =
                (v["_idRow"].as_u64(), v["_aCategory"]["_idRow"].as_u64())
            {
                if batch.contains(&id) {
                    map.insert(id, cat);
                }
            }
        }
    }
    fs::create_dir_all(home())?;
    atomic(&cache(), &serde_json::to_vec(&map)?)?;
    Ok(true)
}

#[derive(Default)]
pub(super) struct Picker {
    pub current: u64,
    pub open: bool,
    remember: bool,
    parent: u64,
}
impl Picker {
    pub fn load() -> Self {
        Self::read(&home().join("store-category"))
    }
    fn read(path: &std::path::Path) -> Self {
        let choice = fs::read_to_string(path)
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|id| *id == 0 || is_type(*id) || SUB.iter().any(|r| r.0 == *id));
        Self {
            current: choice.unwrap_or_default(),
            remember: choice.is_some(),
            ..Default::default()
        }
    }
    fn save(&self) -> anyhow::Result<()> {
        fs::create_dir_all(home())?;
        self.write(&home().join("store-category"))
    }
    fn write(&self, path: &std::path::Path) -> anyhow::Result<()> {
        atomic(
            path,
            if self.remember {
                self.current.to_string()
            } else {
                String::new()
            }
            .as_bytes(),
        )
    }
}

impl Ui {
    pub(super) fn classify(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            if cx
                .background_executor()
                .spawn(async { identify().unwrap_or(false) })
                .await
            {
                let _ = this.update(cx, |s, cx| {
                    s.refresh();
                    if s.shop && s.detail.is_none() {
                        s.browse(cx)
                    }
                    cx.notify()
                });
            }
        })
        .detach()
    }
    pub(super) fn category_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let id = self.types.current;
        col()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(text("GameBanana", 11., DIM))
            .child(
                btn("store-category")
                    .w_full()
                    .max_w(px(226.))
                    .justify_start()
                    .px_2()
                    .bg(rgb(if self.types.open { LINE } else { PANEL }))
                    .text_color(rgb(accent()))
                    .child(icon(glyph(id)))
                    .child(text(label(id), 14., accent()).min_w_0().flex_1().truncate())
                    .child(icon(if self.types.open {
                        "\u{e70e}"
                    } else {
                        "\u{e70d}"
                    }))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.types.parent = 0;
                        s.types.open = true;
                        s.field = Field::None;
                        cx.notify()
                    })),
            )
            .into_any_element()
    }
    fn pick_category(&mut self, id: u64, cx: &mut Context<Self>) {
        self.types.open = false;
        self.types.current = id;
        let failed = self.types.remember && self.types.save().is_err();
        self.browse(cx);
        if failed {
            self.say("Could not save category", true)
        }
        cx.notify()
    }
    pub(super) fn category_menu(&self, cx: &mut Context<Self>) -> Div {
        let parent = self.types.parent;
        let mut rows = col()
            .id(("category-list", parent as usize))
            .min_h_0()
            .max_h(px(258.))
            .overflow_y_scroll()
            .gap(px(2.));
        let mut choices = vec![];
        if parent == 0 {
            choices.push((0, "All mods"));
            choices.extend(TYPES)
        } else {
            rows = rows.child(
                btn("category-up")
                    .flex_none()
                    .justify_start()
                    .child(icon("\u{e72b}"))
                    .child("All categories")
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.types.parent = 0;
                        cx.notify()
                    })),
            );
            choices.push((parent, label(parent)));
            choices.extend(
                SUB.iter()
                    .filter(|v| v.2 == parent)
                    .map(|v| (v.0, v.1.as_str())),
            );
        }
        for (id, name) in choices {
            let selected = self.types.current == id;
            let nested = parent == 0 && id != 0;
            rows = rows.child(
                row()
                    .gap_1()
                    .flex_none()
                    .child(
                        btn(("pick-type", id as usize))
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .justify_start()
                            .bg(rgb(if selected { DARK } else { PANEL }))
                            .text_color(rgb(if selected { accent() } else { WHITE }))
                            .when(parent == 0, |d| d.child(icon(glyph(id))))
                            .child(div().min_w_0().flex_1().truncate().child(
                                if parent != 0 && id == parent {
                                    format!("All {name}")
                                } else {
                                    name.to_string()
                                },
                            ))
                            .when(selected, |d| d.child(icon("\u{e73e}")))
                            .on_click(cx.listener(move |s, _, _, cx| s.pick_category(id, cx))),
                    )
                    .when(nested, |d| {
                        d.child(
                            btn(("sub-types", id as usize))
                                .px_2()
                                .bg(rgb(SIDE))
                                .child(icon("\u{e76c}"))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    s.types.parent = id;
                                    cx.notify()
                                })),
                        )
                    }),
            );
        }
        let menu = col()
            .absolute()
            .left(px(16.))
            .top(px(if self.global_store(){102.}else{70.}))
            .w(px(250.))
            .rounded(px(11.))
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL))
            .p_2()
            .gap_2()
            .shadow_lg()
            .occlude()
            .child(rows)
            .child(
                btn("remember-category")
                    .justify_start()
                    .px_2()
                    .bg(rgb(SIDE))
                    .child(icon(if self.types.remember {
                        "\u{e73a}"
                    } else {
                        "\u{e739}"
                    }))
                    .when(self.types.remember, |d| d.text_color(rgb(accent())))
                    .child("Remember choice")
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.types.remember = !s.types.remember;
                        if s.types.save().is_err() {
                            s.types.remember = !s.types.remember;
                            s.say("Could not save preference", true)
                        }
                        cx.notify()
                    })),
            );
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .id("close-category")
                    .occlude()
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.types.open = false;
                        cx.notify()
                    })),
            )
            .child(menu)
    }
}

#[cfg(test)]
mod tests {
    use super::{Picker, SUB, TYPES, destination, identify, legacy_dirs, store};
    #[test]
    fn routing() {
        assert_eq!(destination(30580), "Jane Doe");
        assert_eq!(destination(37775), "UI");
        assert_eq!(destination(30704), "Bangboo Skins");
        assert_eq!(destination(33758), "Other & Misc");
        assert_eq!(destination(30305), "Character Skins");
        assert_eq!(SUB.len(), 91);
        for (id, _, parent) in SUB.iter() {
            assert!(TYPES.iter().any(|r| r.0 == *parent));
            assert!(!destination(*id).contains(['\\', '/', ':']));
        }
    }
    #[test]
    fn preferences() -> anyhow::Result<()> {
        let t = tempfile::tempdir()?;
        let file = t.path().join("choice");
        assert_eq!(Picker::read(&file).current, 0);
        let mut p = Picker {
            current: 37775,
            remember: true,
            ..Default::default()
        };
        p.write(&file)?;
        assert_eq!(Picker::read(&file).current, 37775);
        p.remember = false;
        p.write(&file)?;
        assert_eq!(Picker::read(&file).current, 0);
        Ok(())
    }
    #[test]
    #[ignore = "Live GameBanana filters and installed category lookup"]
    fn catalog() -> anyhow::Result<()> {
        identify()?;
        for (dir, name) in legacy_dirs() {
            println!("{:?} -> {name}", dir.file_name().unwrap())
        }
        for id in [0, 30305, 30395, 30702, 29874, 37775, 30580] {
            let (rows, _) = store::browse(id, "", 1, store::StoreSort::Newest, store::Rating::All)?;
            assert!(!rows.is_empty());
            println!("{id} returned {} entries", rows.len());
        }
        Ok(())
    }
}
