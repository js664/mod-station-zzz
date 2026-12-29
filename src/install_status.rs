//! Store installation state comes from GameBanana receipts, including
//! disabled folders. Titles and cover art are never used as identity.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Clone)]
pub(super) struct Installed {
    // Listing -> archive -> library destinations. Keep multiple copies so
    // replacing one character's copy doesn't hide another one's.
    mods: BTreeMap<u64, BTreeMap<u64, BTreeSet<String>>>,
    // Some older receipts have a file ID but no listing ID.
    legacy: BTreeMap<u64, BTreeSet<String>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Status {
    Installed,
    Partial(usize, usize),
    OtherVersion,
}

impl Status {
    pub(super) fn label(self) -> String {
        match self {
            Self::Installed => "Installed".into(),
            Self::Partial(n, total) => format!("{n}/{total} installed"),
            Self::OtherVersion => "Other version".into(),
        }
    }
}

impl Installed {
    pub(super) fn scan() -> Self {
        let legacy = categories::legacy_dirs()
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let mut index = Self::default();
        for dir in collection::folders().unwrap_or_default() {
            let Some(name) = dir
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
            else {
                continue;
            };
            let agent = legacy.get(&dir).copied().unwrap_or(name);
            let meta = updates::metadata(&dir);
            index.read_receipt(&meta, agent);
        }
        index
    }

    fn read_receipt(&mut self, meta: &serde_json::Value, agent: &str) {
        let s = &meta["source"];
        if s["site"]
            .as_str()
            .is_some_and(|site| !site.eq_ignore_ascii_case("gamebanana"))
        {
            return;
        }
        let Some(file) = s["fileId"].as_u64().filter(|v| *v != 0) else {
            return;
        };
        if let Some(id) = s["modId"].as_u64().filter(|v| *v != 0) {
            self.add(id, file, agent);
        } else {
            self.legacy
                .entry(file)
                .or_default()
                .insert(agent.to_owned());
        }
    }

    pub(super) fn add(&mut self, id: u64, file: u64, agent: &str) {
        if id == 0 || file == 0 {
            return;
        }
        self.mods
            .entry(id)
            .or_default()
            .entry(file)
            .or_default()
            .insert(agent.to_owned());
    }

    pub(super) fn remove(&mut self, id: u64, file: u64, agent: &str) {
        if let Some(files) = self.mods.get_mut(&id) {
            if let Some(copies) = files.get_mut(&file) {
                copies.retain(|a| !a.eq_ignore_ascii_case(agent));
                if copies.is_empty() {
                    files.remove(&file);
                }
            }
            if files.is_empty() {
                self.mods.remove(&id);
            }
        }
    }

    pub(super) fn needs_files(&self, id: u64) -> bool {
        self.mods.contains_key(&id) || !self.legacy.is_empty()
    }

    pub(super) fn destination(&self, id: u64, file: u64, preferred: &str) -> Option<&str> {
        let copies = self
            .mods
            .get(&id)
            .and_then(|files| files.get(&file))
            .or_else(|| self.legacy.get(&file))?;
        copies
            .iter()
            .find(|a| a.eq_ignore_ascii_case(preferred))
            .or_else(|| copies.first())
            .map(String::as_str)
    }

    pub(super) fn summary(&self, item: &Listing, preferred: &str) -> Option<(Status, u64, &str)> {
        let mut selected = None;
        let mut current = 0;
        for &file in &item.archives {
            if let Some(agent) = self.destination(item.id, file, preferred) {
                current += 1;
                if selected.is_none() || agent.eq_ignore_ascii_case(preferred) {
                    selected = Some((file, agent));
                }
            }
        }
        if let Some((file, agent)) = selected {
            let status = if current == item.archives.len() {
                Status::Installed
            } else {
                Status::Partial(current, item.archives.len())
            };
            return Some((status, file, agent));
        }
        let (&file, _) = self.mods.get(&item.id)?.last_key_value()?;
        let status = if item.archives.is_empty() {
            Status::Installed
        } else {
            Status::OtherVersion
        };
        Some((status, file, self.destination(item.id, file, preferred)?))
    }
}

impl Ui {
    pub(super) fn store_install_badge(
        &self,
        item: &Listing,
        side: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let preferred = if self.general {
            ""
        } else {
            self.store_agent().name.as_str()
        };
        let (status, file, agent) = self.tools.installed.summary(item, preferred)?;
        let route = other::route(agent).to_string();
        let badge = match status {
            Status::OtherVersion => 0xffce73,
            _ => accent(),
        };
        let label = status.label();
        let tooltip = format!("{label} · Open in {route}");
        let compact = side
            < if matches!(status, Status::Installed) {
                104.
            } else {
                129.
            };
        let check = row()
            .id(("store-installed", item.id))
            .absolute()
            .bottom(px(7.))
            .left(px(7.))
            .h(px(26.))
            .max_w(px(side - 14.))
            .px(px(4.))
            .gap(px(4.))
            .bg(rgba(0x0b0b0bf5))
            .border_1()
            .border_color(rgb(0x47474a))
            .rounded_full()
            .cursor_pointer()
            .hover(move |d| d.border_color(rgb(badge)).bg(rgb(0x222225)))
            .active(|d| d.opacity(0.78))
            .tooltip(move |_, cx| cx.new(|_| preset_cards::CardTip(tooltip.clone())).into())
            .child(
                row()
                    .size(px(16.))
                    .flex_none()
                    .justify_center()
                    .rounded_full()
                    .bg(rgb(badge))
                    .text_color(rgb(DARK))
                    .child(
                        icon(if status == Status::OtherVersion {
                            "\u{e81c}"
                        } else {
                            "\u{e73e}"
                        })
                        .text_size(px(11.))
                        .font_weight(FontWeight::BOLD),
                    ),
            )
            .when(!compact, |d| {
                d.pr(px(9.)).child(
                    text(label, 11.5, WHITE)
                        .font_weight(FontWeight::BLACK)
                        .italic(),
                )
            })
            .on_click(cx.listener(move |s, _, _, cx| {
                cx.stop_propagation();
                s.goto_mod(&route, file, cx)
            }));
        Some(
            if self.tools.checked == Some(item.id) && self.motion.enabled {
                check
                    .with_animation(
                        ("installed", item.id),
                        Animation::new(Duration::from_millis(330)),
                        |d, t| {
                            d.opacity((t * 3.).min(1.))
                                .bottom(px(7. - (1. - t).powi(3) * 10.))
                        },
                    )
                    .into_any_element()
            } else {
                check.into_any_element()
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Installed, Listing, Status};
    use serde_json::json;
    fn listing(id: u64, files: &[u64]) -> Listing {
        Listing {
            id,
            archives: files.to_vec(),
            name: "Same title".into(),
            by: "".into(),
            sensitive: None,
            updated: 0,
            download_size: None,
            older: false,
            image: "".into(),
            preview: "".into(),
            likes: 0,
        }
    }
    #[test]
    fn listing_badge_survives_unknown_files_and_identifies_another_release() {
        let mut i = Installed::default();
        i.add(2, 7, "Wise");
        assert_eq!(
            i.summary(&listing(2, &[]), ""),
            Some((Status::Installed, 7, "Wise"))
        );
        assert!(!listing(2, &[]).fully_installed(&i));
        assert_eq!(
            i.summary(&listing(2, &[8]), ""),
            Some((Status::OtherVersion, 7, "Wise"))
        );
        assert!(!listing(2, &[8]).fully_installed(&i));
        assert!(i.summary(&listing(3, &[7]), "").is_none());
    }
    #[test]
    fn partial_variants_stay_visible_after_download_and_update() {
        let mut i = Installed::default();
        let card = listing(2, &[7, 8]);
        i.add(2, 7, "Wise");
        i.add(2, 7, "Wise");
        assert_eq!(
            i.summary(&card, ""),
            Some((Status::Partial(1, 2), 7, "Wise"))
        );
        assert!(!card.fully_installed(&i));
        i.add(2, 8, "Wise");
        assert!(card.fully_installed(&i));
        i.remove(2, 8, "Wise");
        i.add(2, 9, "Wise");
        assert!(!card.fully_installed(&i));
        assert_eq!(i.summary(&card, "").unwrap().0, Status::Partial(1, 2));
        assert!(listing(2, &[7, 9]).fully_installed(&i));
    }
    #[test]
    fn opens_the_right_folder_even_when_a_file_has_multiple_destinations() {
        let mut i = Installed::default();
        i.add(2, 7, "Wise");
        i.add(2, 7, "Belle");
        assert_eq!(i.destination(2, 7, "wise"), Some("Wise"));
        i.remove(2, 7, "WISE");
        assert_eq!(i.destination(2, 7, "Wise"), Some("Belle"));
        i.remove(2, 7, "Belle");
        assert_eq!(i.summary(&listing(2, &[7]), ""), None);
    }
    #[test]
    fn only_real_gamebanana_receipts_count() {
        let mut i = Installed::default();
        i.read_receipt(
            &json!({"source":{"site":"not-gamebanana","modId":2,"fileId":7}}),
            "Wise",
        );
        i.read_receipt(&json!({"source":{"modId":2,"fileId":0}}), "Wise");
        i.read_receipt(&json!({"source":null}), "Wise");
        assert!(i.summary(&listing(2, &[7]), "").is_none());
        i.read_receipt(&json!({"source":{"site":"GameBanana","fileId":7}}), "Wise");
        assert_eq!(
            i.summary(&listing(2, &[7]), ""),
            Some((Status::Installed, 7, "Wise"))
        );
        assert!(i.summary(&listing(2, &[]), "").is_none());
        i.read_receipt(&json!({"source":{"modId":2,"fileId":8}}), "Belle");
        assert_eq!(i.destination(2, 8, ""), Some("Belle"));
    }
}
