//! A preset is the saved set of enabled folder keys. Live state is an annotation,
//! so disabled and missing members must remain visible in the preview.
use super::*;
use collection::{Preset, Settings};
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct Gallery {
    index: Option<usize>,
    generation: u64,
    result: Option<anyhow::Result<Vec<Card>>>,
}

struct Card {
    name: String,
    agent: String,
    folder: String,
    cover: Option<PathBuf>,
    active: Option<bool>,
}

impl Gallery {
    pub(super) fn missing(&self, index: usize) -> usize {
        match &self.result {
            Some(Ok(cards)) if self.index == Some(index) => {
                cards.iter().filter(|c| c.active.is_none()).count()
            }
            _ => 0,
        }
    }
}

fn members(
    preset: &Preset,
    settings: &Settings,
    mut paths: Vec<PathBuf>,
) -> anyhow::Result<Vec<Card>> {
    let owners = preset
        .enabled
        .iter()
        .filter_map(|k| k.split_once('/').map(|x| x.0))
        .collect::<std::collections::BTreeSet<_>>();
    paths.retain(|p| {
        collection::key(p)
            .split_once('/')
            .is_some_and(|(agent, _)| owners.contains(agent))
    });
    let mut choices = preset_edit::choices(paths, settings)?
        .into_iter()
        .map(|v| (v.key.clone(), v))
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut cards = Vec::with_capacity(preset.enabled.len());
    for key in &preset.enabled {
        let (group, folder) = key.split_once('/').unwrap_or(("", key));
        let mut card = Card {
            name: settings
                .names
                .get(key)
                .cloned()
                .unwrap_or_else(|| folder.to_owned()),
            agent: preset.agent.clone().unwrap_or_else(|| group.to_owned()),
            folder: folder.to_owned(),
            cover: None,
            active: None,
        };
        if let Some(item) = choices.remove(key) {
            card.agent = item.agent;
            card.name = item.name;
            card.active = Some(item.live);
            card.cover = item.cover;
        } else if let Some(custom) = settings
            .covers
            .get(key)
            .filter(|s| queue::safe_component(s))
        {
            let path = home().join("Covers").join(custom);
            if path.is_file() {
                card.cover = Some(path)
            }
        }
        cards.push(card)
    }
    // Surface blockers first, retaining stable character order within each group.
    cards.sort_by_key(|card| card.active.is_some());
    Ok(cards)
}

pub(super) struct CardTip(pub(super) String);
impl Render for CardTip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .p_2()
            .max_w(px(330.))
            .rounded(px(9.))
            .bg(rgb(DARK))
            .text_color(rgb(WHITE))
            .text_size(px(13.))
            .child(self.0.clone())
    }
}

fn tile(index: usize, card: &Card, global: bool, width: f32, cx: &App) -> Stateful<Div> {
    let side = width - 12.;
    let (label, tint) = match card.active {
        None => ("Missing", 0xff9f74),
        Some(true) => ("On now", accent()),
        Some(false) => ("Off now", WHITE),
    };
    let mut image = row()
        .size(px(side))
        .relative()
        .justify_center()
        .rounded(px(10.))
        .bg(rgb(0x18181a))
        .overflow_hidden();
    if let Some(path) = &card.cover {
        image = image
            .child(cover_art(path.clone(), side))
            .child(cover_corners(10., 0x202021))
    } else {
        let letter = card
            .name
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .to_string();
        image = image.child(text(
            letter,
            32.,
            if card.active.is_none() { tint } else { LINE },
        ))
    }
    let mut hint = format!("{} · {} · {}", card.agent, card.name, label);
    if card.folder != card.name {
        hint.push_str(&format!("\n{}", card.folder))
    }
    col()
        .id(("preset-member", index))
        .w(px(width))
        .relative()
        .items_center()
        .pt(px(6.))
        .pb(px(8.))
        .child(skin::card(16., (card.active == Some(true)).then(accent)))
        .flex_none()
        .gap(px(2.))
        .child(
            image.child(
                row()
                    .absolute()
                    .bottom(px(5.))
                    .left(px(5.))
                    .gap_1()
                    .bg(rgba(0x080808ed))
                    .rounded_full()
                    .px(px(7.))
                    .h(px(20.))
                    .child(div().size(px(6.)).rounded_full().bg(rgb(tint)))
                    .child(text(label, 11., tint).font_weight(FontWeight::BOLD)),
            ),
        )
        .child(
            text(
                fitted_label(cx, &card.name, side - 6., 13., FontWeight::BOLD, false),
                13.,
                WHITE,
            )
            .font_weight(FontWeight::BOLD)
            .w(px(side - 6.))
            .truncate(),
        )
        .when(global, |d| {
            d.child(
                text(
                    fitted_label(cx, &card.agent, side - 6., 11.5, FontWeight::NORMAL, false),
                    11.5,
                    DIM,
                )
                .w(px(side - 6.))
                .truncate(),
            )
        })
        .tooltip(move |_, cx| cx.new(|_| CardTip(hint.clone())).into())
}

impl Ui {
    pub(super) fn load_preset_cards(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(preset) = self.tools.settings.presets.get(index).cloned() else {
            return;
        };
        let generation = self.tools.cards.generation.wrapping_add(1);
        self.tools.cards = Gallery {
            index: Some(index),
            generation,
            result: None,
        };
        cx.notify();
        if preset.enabled.is_empty() {
            self.tools.cards.result = Some(Ok(vec![]));
            return;
        }
        let settings = Settings {
            covers: self.tools.settings.covers.clone(),
            names: self.tools.settings.names.clone(),
            ..Default::default()
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { members(&preset, &settings, collection::folders()?) })
                .await;
            let _ = this.update(cx, |ui, cx| {
                let cache = &mut ui.tools.cards;
                if cache.index == Some(index) && cache.generation == generation {
                    cache.result = Some(result);
                    ui.reveal_preset(index);
                    cx.notify()
                }
            });
        })
        .detach()
    }

    pub(super) fn preset_cards(
        &self,
        index: usize,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cache = &self.tools.cards;
        let cards = match cache.result.as_ref().filter(|_| cache.index == Some(index)) {
            Some(Ok(cards)) => cards,
            Some(Err(e)) => {
                return div()
                    .text_size(px(13.))
                    .text_color(rgb(0xff9f74))
                    .child(format!("Unable to preview · {e}"))
                    .into_any_element();
            }
            None => return text("Loading covers…", 13., DIM).into_any_element(),
        };
        if cards.is_empty() {
            return text("This preset turns off every mod in its scope.", 13., DIM)
                .into_any_element();
        }
        let global = self.tools.settings.presets[index].agent.is_none();
        let gap = 10.;
        let columns = ((width + gap) / 132.).floor().max(1.) as usize;
        let side = (((width + gap) / columns as f32).floor() - gap).clamp(72., 150.);
        let grid = col().flex_none().w_full().gap(px(gap)).children(
            cards.chunks(columns).enumerate().map(|(line, group)| {
                row().flex_none().items_start().gap(px(gap)).children(
                    group
                        .iter()
                        .enumerate()
                        .map(|(n, card)| tile(line * columns + n, card, global, side, cx)),
                )
            }),
        );
        if !self.motion.enabled {
            return grid.into_any_element();
        }
        grid.with_animation(
            ("preset-gallery", cache.generation),
            Animation::new(Duration::from_millis(170)),
            |d, t| {
                let rest = (1. - t).powi(3);
                d.relative().top(px(5. * rest)).opacity(1. - 0.5 * rest)
            },
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Preset, Settings, collection, fs, members};
    #[test]
    fn membership_survives_switches_and_missing_folders() -> anyhow::Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path().join("Belle");
        let outfit = root.join("DISABLED_School Day");
        let extra = root.join("Unrelated");
        fs::create_dir_all(&outfit)?;
        fs::create_dir_all(&extra)?;
        fs::write(outfit.join("preview.jpg"), [])?;
        let mut settings = Settings::default();
        settings
            .names
            .insert(collection::key(&outfit), "Uniform".into());
        let p = Preset {
            looks: Default::default(),
            accent: 0,
            name: "Saved".into(),
            agent: None,
            enabled: [collection::key(&outfit), "belle/other".into()].into(),
        };
        let cards = members(&p, &settings, vec![outfit.clone(), extra])?;
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].active, None);
        assert_eq!(cards[1].active, Some(false));
        assert_eq!(cards[1].name, "Uniform");
        assert_eq!(cards[1].agent, "Belle");
        assert_eq!(cards[1].cover, Some(outfit.join("preview.jpg")));
        let enabled = collection::opposite(&outfit)?;
        fs::rename(&outfit, &enabled)?;
        let cards = members(&p, &settings, vec![enabled])?;
        assert_eq!(cards[1].active, Some(true));
        Ok(())
    }
}
