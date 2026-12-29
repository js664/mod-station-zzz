//! Plain text only. No scripts, external images, or embedded web content.
use super::*;
use ego_tree::iter::Edge;
use scraper::{Html, Node};
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Description {
    #[serde(default)]
    pub(super) creator: Option<u64>,
    title: String,
    details: String,
    pub(super) body: String,
}

pub(super) fn plain(html: &str) -> String {
    let bounded = html
        .get(..html.floor_char_boundary(html.len().min(256 * 1024)))
        .unwrap_or_default();
    let doc = Html::parse_fragment(bounded);
    let mut hidden = 0usize;
    let mut out = String::new();
    let mut space = false;
    for edge in doc.tree.root().traverse() {
        let (node, open) = match edge {
            Edge::Open(n) => (n, true),
            Edge::Close(n) => (n, false),
        };
        match node.value() {
            Node::Element(el) => {
                let tag = el.name();
                if matches!(
                    tag,
                    "style" | "script" | "template" | "noscript" | "iframe" | "svg" | "object"
                ) || el.attr("hidden").is_some()
                {
                    if open {
                        hidden += 1
                    } else {
                        hidden = hidden.saturating_sub(1)
                    }
                }
                if hidden > 0 {
                    continue;
                }
                if matches!(
                    tag,
                    "ul" | "ol"
                        | "li"
                        | "p"
                        | "div"
                        | "pre"
                        | "blockquote"
                        | "tr"
                        | "h1"
                        | "h2"
                        | "h3"
                        | "h4"
                        | "h5"
                        | "h6"
                ) || (open && matches!(tag, "hr" | "br"))
                {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n')
                    }
                    space = false;
                    if open && tag == "li" {
                        out.push_str("• ")
                    }
                } else if matches!(tag, "td" | "th") {
                    space = true
                }
            }
            Node::Text(s) if open && hidden == 0 => {
                for ch in s.chars() {
                    if ch.is_whitespace() {
                        space = true;
                    } else if !ch.is_control()
                        && !matches!(ch,'\u{200b}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                    {
                        if space && !out.is_empty() && !out.ends_with(['\n', ' ']) {
                            out.push(' ')
                        }
                        out.push(ch);
                        space = false;
                    }
                }
            }
            _ => {}
        }
    }
    out.trim().to_owned()
}

fn cache(id: u64) -> PathBuf {
    home().join("Descriptions").join(format!("{id}.json"))
}
impl Description {
    pub(crate) fn from_profile(id: u64, v: &Value) -> Self {
        let body = ["_sText", "_sDescription", "_sBlurb"]
            .iter()
            .filter_map(|&k| v[k].as_str())
            .map(plain)
            .find(|s| !s.is_empty())
            .unwrap_or_default();
        let mut info = Vec::new();
        if let Some(name) = v["_aSubmitter"]["_sName"].as_str() {
            info.push(format!("By {name}"))
        }
        if let Some(ver) = v["_sVersion"].as_str().filter(|v| !v.is_empty()) {
            info.push(format!("Version {ver}"))
        }
        if let Some(n) = v["_nDownloadCount"].as_u64() {
            info.push(format!("{n} downloads"))
        }
        if let Some(d) = v["_tsDateUpdated"].as_u64().filter(|&n| n > 0) {
            info.push(format!("Updated {}", card_meta::date(d)))
        }
        let result = Self {
            creator: store::submitter(v),
            title: v["_aCategory"]["_sName"]
                .as_str()
                .unwrap_or("GameBanana")
                .to_owned(),
            details: info.join("   ·   "),
            body,
        };
        let path = cache(id);
        if fs::create_dir_all(path.parent().unwrap()).is_ok()
            && let Ok(data) = serde_json::to_vec(&result)
        {
            let _ = atomic(&path, &data);
        }
        result
    }
    fn local(root: &Path) -> Option<Self> {
        let mut paths = walkdir::WalkDir::new(root)
            .max_depth(3)
            .into_iter()
            .flatten()
            .filter(|e| {
                e.file_type().is_file()
                    && matches!(
                        e.file_name().to_string_lossy().to_lowercase().as_str(),
                        "readme.txt"
                            | "readme.md"
                            | "description.txt"
                            | "instructions.txt"
                            | "read me.txt"
                    )
                    && e.metadata().is_ok_and(|m| m.len() <= 256 * 1024)
            })
            .map(|e| e.into_path())
            .collect::<Vec<_>>();
        paths.sort_by_key(|p| p.components().count());
        paths.into_iter().find_map(|p| {
            let s = fs::read_to_string(&p).ok()?;
            let body = s.trim_start_matches('\u{feff}').trim().to_owned();
            (!body.is_empty()).then(|| Self {
                creator: None,
                title: "Included with this mod".into(),
                details: p.file_name().unwrap().to_string_lossy().into(),
                body,
            })
        })
    }
    fn load(root: &Path) -> Self {
        let meta = updates::metadata(root);
        let source = &meta["source"];
        let id = source["modId"].as_u64().filter(|&i| {
            i != 0
                && source["site"]
                    .as_str()
                    .is_none_or(|s| s.eq_ignore_ascii_case("gamebanana"))
        });
        if let Some(id) = id {
            let path = cache(id);
            let cached = fs::read(&path)
                .ok()
                .and_then(|b| serde_json::from_slice::<Self>(&b).ok());
            if let Some(d) = &cached
                && !d.body.is_empty()
                && path
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|t| t.as_secs() < 86400)
            {
                return d.clone();
            }
            match store::profile_data(id) {
                Ok(v) => {
                    let d = Self::from_profile(id, &v);
                    if !d.body.is_empty() {
                        return d;
                    }
                }
                Err(_) => {
                    if let Some(mut d) = cached.filter(|c| !c.body.is_empty()) {
                        d.title.push_str("   ·   Offline copy");
                        return d;
                    }
                }
            }
        }
        if let Some(d) = Self::local(root) {
            return d;
        }
        for v in [&meta["description"], &source["description"]] {
            if let Some(s) = v.as_str() {
                let body = plain(s);
                if !body.is_empty() {
                    return Self {
                        title: "Mod notes".into(),
                        body,
                        ..Default::default()
                    };
                }
            }
        }
        Self {
            title: if id.is_some() {
                "GameBanana description unavailable. Close and reopen to retry."
            } else {
                "No GameBanana link or included readme found."
            }
            .into(),
            ..Default::default()
        }
    }
    pub(super) fn content(&self) -> Div {
        let mut section = col()
            .flex_none()
            .w_full()
            .min_w_0()
            .p_3()
            .gap_2()
            .relative()
            .child(skin::surface(skin::Surface::Dialog, 16.))
            .child(
                div()
                    .text_size(px(15.))
                    .line_height(px(19.))
                    .text_color(rgb(accent()))
                    .font_weight(FontWeight::BLACK)
                    .italic()
                    .child(self.title.clone()),
            );
        if !self.details.is_empty() {
            section = section.child(
                div()
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(rgb(DIM))
                    .child(self.details.clone()),
            )
        }
        if !self.body.is_empty() {
            let body = self.body.clone();
            section = section
                .child(div().h(px(1.)).bg(rgb(LINE)))
                .child(
                    div()
                        .text_size(px(14.))
                        .line_height(px(21.))
                        .text_color(rgb(WHITE))
                        .child(self.body.clone()),
                )
                .child(
                    row().child(
                        btn("copy-description")
                            .child(icon("\u{e8c8}").text_size(px(12.)))
                            .child("Copy text")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(body.clone()))
                            }),
                    ),
                );
        }
        section
    }
}

#[derive(Default)]
pub(super) struct Reading {
    path: Option<PathBuf>,
    serial: usize,
    data: Option<Description>,
}

impl Ui {
    pub(super) fn description_button(&self, i: usize, compact: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let open = self.reading.path.as_ref() == Some(&self.mods[i].path);
        let label = match (open, self.mods[i].keys.is_empty()) {
            (false, _) => "Description",
            (true, false) => "Shortcuts",
            (true, true) => "Back",
        };
        action("show-description", if open { "back" } else { "read" }, 0x00baff)
                .flex_none()
                .when(compact, |d| d.w(px(35.)).px_0())
                .when(!compact, |d| d.w(px(157.)).text_size(px(13.)).child(label)
                    .when(!open, |d| d.child(skin::chevrons())))
                .tooltip(move |_, cx| cx.new(|_| polish::Tip(label)).into())
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.capture = None;
                    s.reading.serial = s.reading.serial.wrapping_add(1);
                    let serial = s.reading.serial;
                    s.reading.data = None;
                    s.reading.path = None;
                    if !open {
                        let path = s.mods[i].path.clone();
                        s.reading.path = Some(path.clone());
                        cx.spawn(async move |view, cx| {
                            let data = cx
                                .background_executor()
                                .spawn(async move { Description::load(&path) })
                                .await;
                            let _ = view.update(cx, |s, cx| {
                                if serial == s.reading.serial {
                                    s.reading.data = Some(data);
                                    cx.notify()
                                }
                            });
                        })
                        .detach();
                    }
                    cx.notify()
                }))
    }

    pub(super) fn mod_description(&self, i: usize) -> Option<Div> {
        (self.reading.path.as_ref() == Some(&self.mods[i].path)).then(|| {
            self.reading.data.as_ref().map(Description::content)
                .unwrap_or_else(|| text("Loading description…", 13., DIM).p_2())
        })
    }
}
#[cfg(test)]
mod tests {
    use super::{Description, fs, plain};
    #[test]
    fn description_is_text() {
        assert_eq!(
            plain(
                "<p>A &amp; B,<b> hello</b>!</p><script>x()</script><style>body{}</style><br>Key <b>K</b><ul><li>Shoes</li><li>Hat</li></ul>"
            ),
            "A & B, hello!\nKey K\n• Shoes\n• Hat"
        );
        assert_eq!(
            plain(
                "切换键&nbsp;=&nbsp;K<br>Click <a href='https://example.com'>here</a>.<img src=x>"
            ),
            "切换键 = K\nClick here."
        );
    }
    #[test]
    fn readme_fallback() -> anyhow::Result<()> {
        let d = tempfile::tempdir()?;
        fs::create_dir(d.path().join("pack"))?;
        fs::write(d.path().join("pack/README.txt"), "Press J")?;
        assert_eq!(Description::load(d.path()).body, "Press J");
        Ok(())
    }
}
