//! This switch affects actual ZZMI directories. Never derive paths from a saved key.
use super::*;
use anyhow::{Result, ensure};
use collection::{Moves, Settings};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(default)]
pub(crate) struct Policy {
    pub(crate) paused: Option<BTreeSet<String>>,
    labels: BTreeMap<String, bool>,
    ratings: BTreeMap<u64, bool>,
    presets: presets::Active,
}
impl Policy {
    pub(crate) fn saved(&self, k: &str) -> bool {
        self.paused.as_ref().is_some_and(|p| p.contains(k)) || self.labels.contains_key(k)
    }
}
#[derive(Clone, PartialEq, Eq)]
struct Entry {
    key: String,
    path: PathBuf,
    name: String,
    agent: String,
    id: u64,
    flag: Option<bool>,
    hint: bool,
}
fn hint(name: &str) -> bool {
    let s = name.to_lowercase();
    let words = s.split(|c: char| !c.is_alphanumeric()).collect::<Vec<_>>();
    if words.contains(&"sfw") && !words.contains(&"nsfw") {
        return false;
    }
    [
        "nsfw",
        "nude",
        "naked",
        "topless",
        "nudes",
        "lewd",
        "uncensored",
        "bottomless",
        "r18",
        "nudity",
        "lingerie",
        "pantsu",
        "thicc",
        "thicker",
        "thiccer",
        "cleavage",
    ]
    .iter()
    .any(|w| words.contains(w))
        || [
            "bottomheavy",
            "bottom heavy",
            "bottom-heavy",
            "bottom_heavy",
            "18+",
            "r-18",
            "hazekerredux",
            "hazeker redux",
        ]
        .iter()
        .any(|w| s.contains(w))
}
impl Entry {
    fn read(path: PathBuf) -> Self {
        let meta: serde_json::Value = fs::read(path.join(".modmanager.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let name = collection::clean(&path);
        let source = &meta["source"];
        let agent = path
            .parent()
            .and_then(Path::file_name)
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        Self {
            key: collection::key(&path),
            hint: hint(&name),
            name,
            agent,
            id: source["modId"].as_u64().unwrap_or(0),
            flag: source["sensitive"].as_bool(),
            path,
        }
    }
    fn label(&self, p: &Policy) -> (bool, &'static str) {
        if let Some(&v) = p.labels.get(&self.key) {
            return (v, "Your label");
        }
        if let Some(v) = self.flag.or_else(|| p.ratings.get(&self.id).copied()) {
            if v || !self.hint {
                return (v, "GameBanana");
            }
        }
        if self.hint {
            (true, "Name match")
        } else {
            (false, "Unrated")
        }
    }
}
pub(super) fn ensure_allowed(s: &Settings, path: &Path) -> Result<()> {
    if let Some(saved) = &s.wardrobe.paused {
        let e = Entry::read(path.to_owned());
        ensure!(
            !saved.contains(&e.key) && !e.label(&s.wardrobe).0,
            "NSFW outfits are paused. Use the sidebar switch to restore them."
        );
    }
    Ok(())
}
#[derive(Default)]
pub(super) struct State {
    review: Option<Review>,
    generation: usize,
}
struct Review {
    entries: Vec<Entry>,
    policy: Policy,
    all: bool,
    remaining: usize,
    note: String,
}
impl State {
    pub(super) fn closed_after(old: &Self) -> Self {
        Self {
            review: None,
            generation: old.generation,
        }
    }
    pub(super) fn open(&self) -> bool {
        self.review.is_some()
    }
}
fn inventory() -> Result<Vec<Entry>> {
    let mut list = collection::unique(collection::folders()?)?
        .into_values()
        .map(Entry::read)
        .collect::<Vec<_>>();
    list.sort_by_key(|e| (!collection::active(&e.path), e.key.clone()));
    Ok(list)
}
fn apply(
    s: &mut Settings,
    mut policy: Policy,
    list: &[Entry],
    save: impl FnOnce(&Settings) -> Result<()>,
) -> Result<(usize, usize)> {
    let mut next = s.clone();
    let mut plan = Moves::new();
    let restore = policy.paused.take();
    let mut paused = BTreeSet::new();
    let mut missing = restore.clone().unwrap_or_default();
    if restore.is_none() {
        policy.presets = s.active_presets.clone()
    }
    for e in list {
        let on = collection::active(&e.path);
        let change = if restore.is_some() {
            missing.remove(&e.key) && !on
        } else {
            on && e.label(&policy).0
        };
        if !change {
            continue;
        }
        if on {
            paused.insert(e.key.clone());
        }
        plan.push((e.path.clone(), collection::opposite(&e.path)?));
    }
    if restore.is_none() {
        policy.paused = Some(paused)
    } else if next.active_presets.is_empty() {
        next.active_presets = std::mem::take(&mut policy.presets)
    }
    next.wardrobe = policy;
    let undo = collection::commit(&plan)?;
    if let Err(e) = save(&next) {
        collection::commit(&undo)?;
        return Err(e.context("Settings unavailable. Folder changes reverted"));
    }
    *s = next;
    Ok((plan.len(), missing.len()))
}
impl Ui {
    pub(super) fn wardrobe_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = self.tools.settings.wardrobe.paused.is_none();
        row()
            .id("wardrobe")
            .flex_1()
            .min_w_0()
            .h(px(30.))
            .rounded_full()
            .gap_1()
            .justify_center()
            .bg(rgb(DARK))
            .border_1()
            .border_color(rgb(LINE))
            .cursor_pointer()
            .hover(|v| v.border_color(rgb(accent())))
            .child(
                text("NSFW", 12., if on { WHITE } else { DIM })
                    .font_weight(FontWeight::BLACK)
                    .italic(),
            )
            .child(self.motion.track(usize::MAX - 108, on))
            .tooltip(|_, cx| {
                cx.new(|_| polish::Tip("Pause or restore NSFW outfits in ZZZ"))
                    .into()
            })
            .on_click(cx.listener(|s, _, _, cx| s.review_wardrobe(cx)))
    }
    pub(super) fn review_wardrobe(&mut self, cx: &mut Context<Self>) {
        if self.preset_locked() {
            return;
        }
        let mut policy = self.tools.settings.wardrobe.clone();
        let entries = match inventory() {
            Ok(v) => v,
            Err(e) => {
                self.preset_notice(e.to_string(), true, cx);
                return;
            }
        };
        for item in &self.tools.settings.bookmarks {
            if let Some(v) = item.sensitive {
                policy.ratings.entry(item.id).or_insert(v);
            }
        }
        // The inventory is already ordered with active outfits first.
        let mut scheduled = BTreeSet::new();
        let ids = entries
            .iter()
            .filter(|e| {
                policy.paused.is_none()
                    && e.id > 0
                    && e.flag.is_none()
                    && !policy.labels.contains_key(&e.key)
                    && !policy.ratings.contains_key(&e.id)
                    && scheduled.insert(e.id)
            })
            .map(|e| e.id)
            .collect::<Vec<_>>();
        self.wardrobe.generation += 1;
        let generation = self.wardrobe.generation;
        self.wardrobe.review = Some(Review {
            entries,
            policy,
            all: false,
            remaining: ids.len(),
            note: String::new(),
        });
        self.capture = None;
        self.field = Field::None;
        self.portrait.hide();
        self.preset_bar.clear_notice();
        cx.notify();
        if ids.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            let executor = cx.background_executor().clone();
            let requests = futures::stream::iter(ids)
                .map(move |id| {
                    executor.spawn(async move {
                        let rating = store::profile_data(id).ok().and_then(|data| {
                            match data["_sInitialVisibility"].as_str() {
                                Some("warn" | "hide") => Some(true),
                                Some("show") => Some(false),
                                _ => data["_bHasContentRatings"].as_bool(),
                            }
                        });
                        (id, rating)
                    })
                })
                .buffer_unordered(3);
            futures::pin_mut!(requests);
            while let Some((id, rating)) = requests.next().await {
                if !this
                    .update(cx, |s, cx| {
                        if s.wardrobe.generation != generation {
                            return false;
                        }
                        let Some(v) = &mut s.wardrobe.review else {
                            return false;
                        };
                        if let Some(value) = rating {
                            v.policy.ratings.insert(id, value);
                        }
                        v.remaining -= 1;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
    }
    fn apply_wardrobe(&mut self, save_only: bool, cx: &mut Context<Self>) {
        let Some(mut view) = self.wardrobe.review.take() else {
            return;
        };
        let restore = view.policy.paused.is_some();
        let result = (|| -> Result<_> {
            ensure!(
                !self.preset_locked() && self.active.is_none(),
                "Wait for the current operation to finish."
            );
            if save_only {
                let mut next = self.tools.settings.clone();
                next.wardrobe = view.policy.clone();
                next.save()?;
                self.tools.settings = next;
                return Ok((0, 0));
            }
            ensure!(
                inventory()? == view.entries,
                "Library changed. Close this panel and review again."
            );
            ensure!(
                self.tools.settings.disabled_setup.is_none(),
                "Restore all mods first from Updates."
            );
            skin_settings::remember();
            apply(
                &mut self.tools.settings,
                view.policy.clone(),
                &view.entries,
                Settings::save,
            )
        })();
        match result {
            Err(e) => {
                view.note = e.to_string();
                self.wardrobe.review = Some(view);
            }
            Ok((n, missing)) => {
                if !save_only {
                    self.undo = None;
                    self.exit_selection();
                    self.refresh();
                    self.motion.flip(usize::MAX - 108, restore);
                    self.pending_reload |= n > 0;
                    self.sync_after_preset(cx);
                    self.reload_preset_preview(cx);
                    self.tools.scanned = false;
                    self.tools.scan = Default::default();
                    self.alerts.dirty = true;
                }
                let msg = if save_only {
                    "Outfit labels saved".into()
                } else if missing > 0 {
                    format!("{n} restored · {missing} missing · F10 in ZZZ")
                } else {
                    format!(
                        "{n} outfits {} · F10 in ZZZ",
                        if restore { "restored" } else { "paused" }
                    )
                };
                self.say(msg.clone(), false);
                self.preset_notice(msg, false, cx);
                self.chime(true);
            }
        }
        cx.notify()
    }
    pub(super) fn wardrobe_view(&self, cx: &mut Context<Self>) -> Div {
        let v = self.wardrobe.review.as_ref().unwrap();
        let saved = v.policy.paused.as_ref();
        let restore = saved.is_some();
        let selected =
            |e: &Entry| saved.map_or_else(|| e.label(&v.policy).0, |p| p.contains(&e.key));
        let n = v
            .entries
            .iter()
            .filter(|e| selected(e) && collection::active(&e.path) != restore)
            .count();
        let mut list = col()
            .id(("wardrobe-list", usize::from(v.all)))
            .gap_1()
            .min_h_0()
            .overflow_y_scroll();
        let mut any = false;
        for (i, e) in v.entries.iter().enumerate() {
            let active = collection::active(&e.path);
            if if restore {
                !selected(e)
            } else {
                !active && !v.all
            } {
                continue;
            }
            any = true;
            let tag = selected(e);
            let tint = if tag { 0xffb472 } else { DIM };
            let label = if restore {
                "Paused"
            } else {
                e.label(&v.policy).1
            };
            let item = row()
                .flex_none()
                .gap_2()
                .h(px(42.))
                .px_3()
                .bg(rgb(0x19191b))
                .rounded(px(11.))
                .child(div().size(px(6.)).rounded_full().bg(rgb(if active {
                    accent()
                } else {
                    LINE
                })))
                .child(text(e.agent.clone(), 12., DIM).w(px(108.)).truncate())
                .child(
                    text(e.name.clone(), 13., WHITE)
                        .font_weight(FontWeight::BOLD)
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                )
                .child(text(label, 11., tint))
                .when(!restore, |d| {
                    d.child(
                        text(
                            if tag { "NSFW" } else { "Allow" },
                            12.,
                            if tag { DARK } else { WHITE },
                        )
                        .font_weight(FontWeight::BOLD)
                        .w(px(65.))
                        .text_center()
                        .rounded_full()
                        .bg(rgb(if tag { tint } else { LINE }))
                        .py_1(),
                    )
                });
            list = list.child(item.id(("wardrobe-item", i)).when(!restore, |d| {
                d.cursor_pointer()
                    .hover(|v| v.bg(rgb(PANEL)))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if let Some(r) = &mut s.wardrobe.review {
                            let e = &r.entries[i];
                            let manual = !e.label(&r.policy).0;
                            r.policy.labels.insert(e.key.clone(), manual);
                            r.note.clear();
                        }
                        cx.notify()
                    }))
            }));
        }
        if !any {
            list = list.child(text("No matching outfits", 14., DIM).p_3())
        }
        let info = if !v.note.is_empty() {
            v.note.clone()
        } else if restore {
            "Only outfits paused by this switch will return. Other changes stay in place.".into()
        } else if v.remaining > 0 {
            format!(
                "Checking GameBanana · {} left. Review labels or apply current choices.",
                v.remaining
            )
        } else {
            "Click a row to change its label. Name matches are estimates. Check unrated outfits."
                .into()
        };
        preferences::modal().child(
            preferences::panel(644.)
                .max_h(px(self.tools.height - 36.))
                .child(
                    row()
                        .flex_none()
                        .gap_2()
                        .child(skin::slashes(accent()))
                        .child(
                            text(
                                if restore {
                                    "Restore NSFW outfits"
                                } else {
                                    "NSFW outfits"
                                },
                                21.,
                                WHITE,
                            )
                            .flex_1(),
                        )
                        .when(!restore, |d| {
                            d.child(
                                btn("all-wardrobe")
                                    .child(if v.all { "Show active" } else { "Show all" })
                                    .on_click(cx.listener(|s, _, _, cx| {
                                        if let Some(v) = &mut s.wardrobe.review {
                                            v.all = !v.all
                                        };
                                        cx.notify()
                                    })),
                            )
                        })
                        .child(btn("wardrobe-close").child("Cancel").on_click(cx.listener(
                            |s, _, _, cx| {
                                s.wardrobe.review = None;
                                cx.notify()
                            },
                        ))),
                )
                .child(text(info, 13., if v.note.is_empty() { DIM } else { 0xff985b }).flex_none())
                .child(list)
                .child(
                    row()
                        .flex_none()
                        .gap_2()
                        .child(text("F10 in ZZZ to reload", 12., DIM).flex_1())
                        .when(!restore, |d| {
                            d.child(
                                btn("save-wardrobe").child("Save labels").on_click(
                                    cx.listener(|s, _, _, cx| s.apply_wardrobe(true, cx)),
                                ),
                            )
                        })
                        .child(
                            primary("toggle-wardrobe")
                                .child(if restore {
                                    format!("Restore {n}")
                                } else if n == 0 {
                                    "Pause NSFW".into()
                                } else {
                                    format!("Pause {n}")
                                })
                                .on_click(cx.listener(|s, _, _, cx| s.apply_wardrobe(false, cx))),
                        ),
                ),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::{Entry, Settings, apply, ensure_allowed};
    #[test]
    fn pause_persists_and_only_restores_original_outfits() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let make = |k: &str| {
            let p = root.join(k);
            std::fs::create_dir_all(&p).unwrap();
            Entry::read(p)
        };
        let mut s = Settings::default();
        let list = [
            make("A/NSFW"),
            make("B/Unrated"),
            make("B/Plain"),
            make("A/DISABLED_Nude"),
        ];
        let mut p = s.wardrobe.clone();
        p.labels.insert(list[1].key.clone(), true);
        assert!(apply(&mut s, p.clone(), &list, |_| anyhow::bail!("disk full")).is_err());
        assert!(list.iter().all(|e| e.path.exists()));
        assert_eq!(apply(&mut s, p, &list, |_| Ok(()))?, (2, 0));
        let mut s: Settings = serde_json::from_slice(&serde_json::to_vec(&s)?)?;
        assert!(ensure_allowed(&s, &root.join("A/DISABLED_NSFW")).is_err());
        assert!(ensure_allowed(&s, &list[3].path).is_err());
        let next = [
            make("A/DISABLED_NSFW"),
            make("B/DISABLED_Unrated"),
            make("B/Plain"),
            make("A/DISABLED_Nude"),
            make("A/Another"),
        ];
        let p = s.wardrobe.clone();
        assert_eq!(apply(&mut s, p, &next, |_| Ok(()))?, (2, 0));
        assert!(list.iter().all(|e| e.path.exists()) && next[4].path.exists());
        Ok(())
    }
}
