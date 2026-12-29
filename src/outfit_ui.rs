use super::*;
use repair::targets::{self, Choice, Review};
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct Picker {
    open: Option<PathBuf>,
    pub(super) busy: bool,
    pending: Option<(String, Review)>,
    problem: Option<String>,
    variant: Option<String>,
}
impl Picker {
    pub(super) fn dismiss(&mut self) -> bool {
        if self.busy {
            return true;
        }
        let opened = self.open.is_some();
        *self = Self::default();
        opened
    }
}
enum Outcome {
    Checked(Review),
    Saved,
}
impl Ui {
    pub(super) fn target_menu(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.outfit.busy {
            return;
        }
        self.outfit = Picker {
            open: Some(self.mods[i].path.clone()),
            ..Default::default()
        };
        self.expanded = Some(i);
        self.capture = None;
        self.confirm = false;
        self.field = Field::None;
        self.say("Choose the outfit you wear in ZZZ", false);
        self.chime(false);
        cx.notify();
    }
    fn choose_target(&mut self, i: usize, dest: String, confirm: bool, cx: &mut Context<Self>) {
        if self.outfit.busy {
            return;
        }
        let Some(m) = self.mods.get(i) else { return };
        let Some(mut choice) = m.target.clone() else {
            return;
        };
        if let Some(source) = self
            .outfit
            .variant
            .as_ref()
            .filter(|v| choice.variants.contains(v))
        {
            choice.source = source.clone();
            choice.current = source.clone();
        }
        if choice.current == dest {
            return;
        }
        let path = m.path.clone();
        let key = collection::key(&path);
        if self.preset_locked()
            || self
                .active
                .iter()
                .chain(self.waiting.iter())
                .any(|j| j.replace.as_ref().is_some_and(|s| s.key == key))
        {
            self.outfit.problem = Some("Finish the current mod operation first.".into());
            cx.notify();
            return;
        }
        let agent = self.agent().name.clone();
        let others = self
            .mods
            .iter()
            .filter(|o| o.enabled && o.path != path)
            .map(|o| (o.name.clone(), o.path.clone()))
            .collect::<Vec<_>>();
        let mut prior = None;
        if confirm {
            let Some((selected, review)) = self.outfit.pending.take() else {
                return;
            };
            if selected != dest || self.outfit.open.as_ref() != Some(&path) {
                return;
            }
            prior = Some(review);
        }
        self.outfit = Picker {
            open: Some(path.clone()),
            busy: true,
            variant: self.outfit.variant.clone(),
            ..Default::default()
        };
        self.capture = None;
        self.confirm = false;
        self.say(
            if confirm {
                "Saving outfit…"
            } else {
                "Checking compatibility…"
            },
            false,
        );
        cx.notify();
        cx.spawn(async move |view, cx| {
            let title = targets::label(&dest);
            let selected = dest.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let result = if let Some(review) = prior {
                        targets::commit(&path, &choice, &dest, &review).map(|_| Outcome::Saved)
                    } else {
                        targets::review(&path, &choice, &dest, &others).map(Outcome::Checked)
                    };
                    result.map_err(|e| e.to_string())
                })
                .await;
            let _ = view.update(cx, |s, cx| {
                s.outfit.busy = false;
                match result {
                    Ok(Outcome::Checked(review)) => {
                        s.outfit.pending = Some((selected, review));
                        s.say("Review the change before applying", false);
                    }
                    Ok(Outcome::Saved) => {
                        s.outfit.dismiss();
                        if s.tools.settings.active_presets.edited(&agent) {
                            s.preset_bar.clear_notice();
                            s.save_tools();
                        }
                        s.refresh();
                        if s.agent().name == agent {
                            s.changed_character()
                        }
                        s.chime(true);
                        s.say(
                            format!("{title} · Press F10 in ZZZ and reload the area once"),
                            false,
                        );
                    }
                    Err(e) => {
                        s.outfit.problem = Some(e.clone());
                        s.say(e, true);
                    }
                }
                cx.notify()
            });
        })
        .detach();
    }

    pub(super) fn outfit_control(&self, i: usize, t: &Choice, cx: &mut Context<Self>) -> Div {
        let open = self.outfit.open.as_ref() == Some(&self.mods[i].path);
        let busy = self.outfit.busy;
        let original = t.source == t.current;
        let current = if !t.variants.is_empty() {
            "Outfit pack"
        } else {
            targets::label(&t.current)
        };
        let source = targets::label(&t.source);
        let header = row()
            .gap_2()
            .px_1()
            .child(icon("\u{e8ab}").text_color(rgb(accent())))
            .child(
                text("Replaces", 15., WHITE)
                    .font_weight(FontWeight::BLACK)
                    .italic(),
            )
            .child(
                text(current, 14., accent())
                    .font_weight(FontWeight::BOLD)
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .child(
                control(
                    "target-current",
                    if open { Face::Black } else { Face::Accent },
                )
                .h(px(31.))
                .px_3()
                .child(if open { "Close" } else { "Change outfit" })
                .on_click(cx.listener(move |s, _, _, cx| {
                    if open {
                        s.outfit.dismiss();
                        cx.notify()
                    } else {
                        s.target_menu(i, cx)
                    }
                })),
            );
        let block = col()
            .flex_none()
            .min_w_0()
            .bg(rgb(0x242425))
            .border_2()
            .border_color(rgb(DARK))
            .rounded(px(16.))
            .p_2()
            .gap_2()
            .child(header);
        let note = |value: String, tint: u32| {
            div()
                .px_1()
                .text_size(px(13.))
                .line_height(px(18.))
                .text_color(rgb(tint))
                .child(value)
        };
        if !open {
            let message = if !t.variants.is_empty() {
                "Choose a look from this pack to wear on Default.".into()
            } else if original {
                if let Some(req) = self.mods[i].requirement {
                    req.guidance()
                } else {
                    "Choose which in-game outfit displays this mod.".to_string()
                }
            } else {
                format!(
                    "Made for {source}. Wear {current} in ZZZ, press F10 and reload the area once."
                )
            };
            return block.child(note(message, DIM));
        }
        let mut block = block;
        let mut selection = t.clone();
        if !t.variants.is_empty() {
            let mut looks = row().flex_wrap().gap_2().px_1();
            if let Some(src) = self
                .outfit
                .variant
                .as_ref()
                .filter(|v| t.variants.contains(v))
            {
                selection.source = src.clone();
                selection.current = src.clone();
            }
            for (id, variant) in t.variants.iter().enumerate() {
                let chosen = selection.source == *variant;
                let variant = variant.clone();
                looks = looks.child(
                    control(
                        ("outfit-variant", id),
                        if chosen { Face::Accent } else { Face::Black },
                    )
                    .px_3()
                    .h(px(31.))
                    .text_size(px(13.))
                    .child(targets::label(&variant))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !s.outfit.busy && !chosen {
                            s.outfit.variant = Some(variant.clone());
                            s.outfit.pending = None;
                            s.outfit.problem = None;
                            cx.notify();
                        }
                    })),
                );
            }
            block = block
                .child(note("Choose a look from the pack".into(), DIM))
                .child(looks)
                .child(note("Wear it on".into(), DIM));
        }
        let t = &selection;
        let mut list = row().flex_wrap().gap_2().px_1();
        for (index, dest) in std::iter::once(&t.source)
            .chain(t.options.iter())
            .enumerate()
        {
            if index == 0 && !t.variants.is_empty() {
                continue;
            }
            let name = targets::label(dest);
            let selected = self
                .outfit
                .pending
                .as_ref()
                .map_or(dest == &t.current, |(d, _)| d == dest);
            let dest = dest.clone();
            let is_current = dest == t.current;
            list = list.child(
                control(
                    ("target-option", index),
                    if selected { Face::Accent } else { Face::Black },
                )
                .px_3()
                .h(px(31.))
                .text_size(px(13.))
                .when(is_current, |d| d.child(icon("\u{e73e}").text_size(px(10.))))
                .child(if index == 0 {
                    format!("{name} · Original")
                } else {
                    name.into()
                })
                .on_click(cx.listener(move |s, _, _, cx| {
                    if busy {
                        return;
                    }
                    if is_current {
                        s.outfit.pending = None;
                        s.outfit.problem = None;
                        cx.notify()
                    } else if !selected {
                        s.choose_target(i, dest.clone(), false, cx)
                    }
                })),
            );
        }
        let mut body = col().gap_2().child(list);
        if busy {
            body = body.child(note(self.status.clone(), accent()))
        } else if let Some(e) = &self.outfit.problem {
            body = body.child(note(format!("No change made. {e}"), 0xffae81))
        } else if let Some((dest, review)) = &self.outfit.pending {
            let restore = dest == &t.source;
            let details = if restore {
                "Restore the original outfit and keep edited shortcuts.".into()
            } else if review.triangles == 0 {
                "Only the compatible face or texture overrides will move.".into()
            } else {
                format!(
                    "{} triangles checked   ·   {} additional space",
                    review.triangles,
                    size_label(review.bytes)
                )
            };
            body = body.child(note(details, DIM));
            if review.stock_passes > 0 {
                body = body.child(note(
                    "Textures for parts drawn only by the original outfit stay with that outfit."
                        .into(),
                    DIM,
                ));
            }
            if review.companions > 0 {
                body = body.child(note(
                    if restore {
                        "This also restores the pack’s Default look."
                    } else {
                        "This replaces the pack’s Default look until you restore Original."
                    }
                    .into(),
                    0xffce73,
                ));
            }
            if review.approximate {
                body = body.child(note(
                    "Experimental fit. Check movement, seams and accessories after reloading."
                        .into(),
                    0xffce73,
                ))
            }
            if let Some(first) = review.conflicts.first() {
                let extra = review.conflicts.len() - 1;
                let suffix = if extra == 0 {
                    String::new()
                } else {
                    format!(" and {extra} more")
                };
                body = body.child(note(
                    format!("Overlaps {first}{suffix}. Turn off competing mods before use."),
                    0xffae81,
                ));
            }
            let name = targets::label(dest);
            let dest = dest.clone();
            body = body.child(
                row()
                    .gap_2()
                    .px_1()
                    .child(
                        text(format!("{current}  →  {name}"), 13., WHITE)
                            .font_weight(FontWeight::BOLD)
                            .min_w_0()
                            .flex_1()
                            .truncate(),
                    )
                    .child(
                        primary("confirm-target")
                            .child(if restore {
                                "Restore original"
                            } else {
                                "Apply change"
                            })
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.choose_target(i, dest.clone(), true, cx)
                            })),
                    ),
            );
        } else {
            body = body.child(note(
                "Choose an outfit to check the fit. Applying saves a backup.".into(),
                DIM,
            ));
        }
        if self.motion.enabled {
            block.child(body.with_animation(
                "target-in",
                Animation::new(Duration::from_millis(170)),
                |d, t| d.relative().top(px(-6. * (1. - t).powi(3))),
            ))
        } else {
            block.child(body)
        }
    }
}
