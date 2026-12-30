//! A drop adds references to the same folder model as the picker. It never
//! moves a ZZMI directory or toggles an existing membership off.
use super::*;
use std::path::{Path, PathBuf};

struct Drag {
    path: PathBuf,
    title: String,
    selected: usize,
}

struct Preview {
    offset: Point<Pixels>,
    label: SharedString,
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // GPUI places the view at the original card origin. Stay below the
        // cursor so neither the pointer nor its drop target is obscured.
        div()
            .pl(self.offset.x + px(12.))
            .pt(self.offset.y + px(14.))
            .child(
                row()
                    .flex_none()
                    .h(px(36.))
                    .px_3()
                    .gap_2()
                    .rounded_full()
                    .bg(rgb(DARK))
                    .border_2()
                    .border_color(rgb(accent()))
                    .shadow_md()
                    .child(svg().path("folder").size(px(16.)).text_color(rgb(accent())))
                    .child(
                        text(self.label.clone(), 13., WHITE)
                            .font_family(skin::DISPLAY)
                            .italic()
                            .font_weight(FontWeight::BLACK),
                    ),
            )
    }
}

// Keep per-card drag data small even with hundreds of selected mods. Resolve
// the batch only on release and reject stale selections as a single unit.
fn keys<'a>(
    drag: &Drag,
    picks: &BTreeSet<PathBuf>,
    available: impl Iterator<Item = &'a Path>,
) -> Option<BTreeSet<String>> {
    let paths = if drag.selected == 0 {
        BTreeSet::from([drag.path.as_path()])
    } else {
        if picks.len() != drag.selected || !picks.contains(&drag.path) {
            return None;
        }
        picks.iter().map(PathBuf::as_path).collect()
    };
    let keys = available
        .filter(|p| paths.contains(*p) && collection::real(p))
        .map(collection::key)
        .collect::<BTreeSet<_>>();
    (keys.len() == paths.len()).then_some(keys)
}

fn add(folder: &mut Folder, entries: BTreeSet<String>) -> usize {
    if folder.kind == Kind::Characters {
        return folder.add_characters(&entries);
    }
    let before = folder.members.len();
    folder.members.extend(entries);
    folder.members.len() - before
}

impl Ui {
    pub(crate) fn drag_mod(&self, index: usize, card: Stateful<Div>) -> Stateful<Div> {
        let item = &self.mods[index];
        let selected = if self.picks.active && self.picks.paths.contains(&item.path) {
            self.picks.paths.len()
        } else {
            0
        };
        let payload = Drag {
            path: item.path.clone(),
            title: item.name.clone(),
            selected,
        };
        let sidebar = self.sidebar_scroll.clone();
        card.on_drag(payload, move |drag, offset, _, cx| {
            sidebar.scroll_to_top_of_item(0);
            let label = if drag.selected > 1 {
                format!("{} mods", drag.selected).into()
            } else {
                fitted_label(cx, &drag.title, 160., 13., FontWeight::BLACK, true)
            };
            cx.new(|_| Preview { offset, label })
        })
    }

    fn drop_mods(&mut self, drag: &Drag, target: Option<&str>, cx: &mut Context<Self>) {
        if self.storage.deleting || self.tools.bulk.stop.is_some() || self.folders.dialog.is_some()
        {
            return;
        }
        let Some(keys) = keys(
            drag,
            &self.picks.paths,
            self.visible_mods()
                .into_iter()
                .map(|i| self.mods[i].path.as_path()),
        ) else {
            self.say("Library changed · Drag the mods again", true);
            cx.notify();
            return;
        };
        let Some(name) = target else {
            self.organize_mods(keys, cx);
            if matches!(self.folders.dialog, Some(Dialog::Pick)) {
                self.edit_folder(None, cx);
            }
            return;
        };
        let mut next = self.tools.settings.mod_folders.clone();
        let Some(folder) = next.iter_mut().find(|f| f.name == name) else {
            return;
        };
        let count = add(folder, keys);
        if count == 0 {
            self.say(format!("Already in {name}"), false);
        } else if self.save_groups(next, false) {
            self.say(format!("Added {count} to {name}"), false);
            self.chime(false);
            if drag.selected > 0 {
                self.exit_selection();
            }
        }
        cx.notify();
    }
}

pub(super) fn target(
    row: Stateful<Div>,
    folder: Option<&Folder>,
    cx: &mut Context<Ui>,
) -> Stateful<Div> {
    let name = folder.map(|f| f.name.clone());
    let tint = folder.map_or_else(accent, Folder::tint);
    row.drag_over::<Drag>(move |d, _, _, _| {
        d.bg(rgb(motion::mix(DARK, tint, 0.24)))
            .border_color(rgb(tint))
    })
    .on_drop(cx.listener(move |s, drag: &Drag, _, cx| s.drop_mods(drag, name.as_deref(), cx)))
}

#[cfg(test)]
mod tests {
    use super::{BTreeSet, Drag, Folder, add, keys};

    #[test]
    fn drop_adds_only_missing_references_and_keeps_real_paths() -> anyhow::Result<()> {
        let t = tempfile::tempdir()?;
        let a = t.path().join("Ellen Joe/Day");
        let b = t.path().join("Ellen Joe/DISABLED_Night");
        std::fs::create_dir_all(&a)?;
        std::fs::create_dir(&b)?;
        let picks = BTreeSet::from([a.clone(), b.clone()]);
        let mut drag = Drag {
            path: a.clone(),
            title: "Day".into(),
            selected: 2,
        };
        let list = || [a.as_path(), b.as_path()].into_iter();
        let mut folder = Folder {
            name: "Looks".into(),
            kind: Default::default(),
            characters:Default::default(),
            color: 2,
            members: BTreeSet::from(["ellen joe/day".into()]),
        };
        assert_eq!(add(&mut folder, keys(&drag, &picks, list()).unwrap()), 1);
        assert!(folder.members.contains("ellen joe/night"));
        assert_eq!(add(&mut folder, keys(&drag, &picks, list()).unwrap()), 0);
        assert_eq!(folder.members.len(), 2);
        assert!(a.is_dir() && b.is_dir());
        assert!(keys(&drag, &picks, list().take(1)).is_none());
        assert!(keys(&drag, &BTreeSet::new(), list()).is_none());
        drag.selected = 0;
        assert_eq!(keys(&drag, &picks, list()).unwrap().len(), 1);
        Ok(())
    }
}
