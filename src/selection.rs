use super::*;
use std::{collections::BTreeSet, path::PathBuf};
#[derive(Default)]
pub(super) struct Selection {
    pub active: bool,
    pub review: bool,
    pub paths: BTreeSet<PathBuf>,
    anchor: Option<PathBuf>,
}
impl Selection {
    fn pick(&mut self, path: &std::path::Path, order: &[&std::path::Path]) {
        if let Some(anchor) = &self.anchor
            && let Some(a) = order.iter().position(|&p| p == anchor)
            && let Some(b) = order.iter().position(|&p| p == path)
        {
            self.paths
                .extend(order[a.min(b)..=a.max(b)].iter().map(|p| p.to_path_buf()));
            return;
        }
        self.anchor = Some(path.to_owned());
        if !self.paths.remove(path) {
            self.paths.insert(path.to_owned());
        }
    }
}
impl Ui {
    pub fn exit_selection(&mut self) {
        self.picks = Selection::default();
    }
    pub fn pick_mod(&mut self, i: usize, range: bool, cx: &mut Context<Self>) {
        let Some(m) = self.mods.get(i) else { return };
        let order = if range {
            self.visible_mods()
                .into_iter()
                .map(|j| self.mods[j].path.as_path())
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        self.picks.pick(&m.path, &order);
        self.picks.active = true;
        self.picks.review = false;
        self.field = Field::None;
        self.chime(false);
        cx.notify();
    }
    pub fn select_all_mods(&mut self) {
        self.picks.anchor = None;
        self.picks.review = false;
        self.picks.active = true;
        let indices = self.visible_mods();
        if self.picks.paths.len() == indices.len() {
            self.picks.paths.clear()
        } else {
            self.picks.paths = indices
                .into_iter()
                .map(|i| self.mods[i].path.clone())
                .collect()
        }
    }
    fn checked_selection(&self) -> anyhow::Result<Vec<PathBuf>> {
        let paths = self
            .visible_mods()
            .into_iter()
            .map(|i| &self.mods[i])
            .filter(|m| self.picks.paths.contains(&m.path))
            .map(|m| m.path.clone())
            .collect::<Vec<_>>();
        anyhow::ensure!(
            !paths.is_empty()
                && paths.len() == self.picks.paths.len()
                && paths.iter().all(|p| p.is_dir()),
            "Selection changed. Refresh and select again."
        );
        anyhow::ensure!(
            self.active.is_none() && self.waiting.is_empty(),
            "Wait for queued downloads to finish"
        );
        Ok(paths)
    }
    pub(super) fn run_picked(&mut self, remove: bool, cx: &mut Context<Self>) {
        if !remove && !self.tools.settings.repair_alpha {
            return;
        }
        let result = (|| -> anyhow::Result<()> {
            let paths = self.checked_selection()?;
            if remove {
                anyhow::ensure!(self.picks.review, "Review the selected mods first");
                self.picks.review = false;
                self.delete_from_library(paths, cx);
            } else {
                self.open_tools(manager::Page::Repair, cx);
                self.tools.global = false;
                self.tools.repair_selection = Some(paths);
                self.begin_bulk(false, cx);
            }
            Ok(())
        })();
        if let Err(e) = result {
            self.picks.review = false;
            self.say(e.to_string(), true)
        }
        cx.notify();
    }
    pub fn pick_bar(&self, cx: &mut Context<Self>) -> Div {
        let n = self.picks.paths.len();
        let enabled = self.picks.paths.iter().any(|path| collection::active(path));
        row()
            .h(px(78.))
            .flex_none()
            .px_4()
            .gap_2()
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(if self.layout_width() < 765. {
                        text(format!("{n} selected"), 14., WHITE)
                            .font_weight(FontWeight::BOLD)
                            .truncate()
                    } else {
                        text(format!("{n} selected"), 17., WHITE).truncate()
                    })
                    .child(text(self.agent().name.clone(), 12., DIM).truncate()),
            )
            .child(
                btn("pick-all")
                    .px_2()
                    .child(if n == self.visible_mods().len() {
                        "Clear"
                    } else {
                        "All"
                    })
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.select_all_mods();
                        cx.notify()
                    })),
            )
            .child(
                action("folder-picked", "folder", 0x58d0ff)
                    .when(self.layout_width() >= 850., |d| d.child("Folders"))
                    .when(self.layout_width() < 850., |d| {
                        d.w(px(36.)).px_0().flex_none()
                    })
                    .tooltip(|_, cx| cx.new(|_| polish::Tip("Organize selected mods")).into())
                    .when(n == 0, |d| d.opacity(0.45))
                    .when(n > 0, |d| {
                        d.on_click(cx.listener(|s, _, _, cx| {
                            s.organize_mods(
                                s.picks.paths.iter().map(|p| collection::key(p)).collect(),
                                cx,
                            )
                        }))
                    }),
            )
            .when(self.tools.settings.repair_alpha, |d| d.child(
                action("repair-picked", "repair", 0xff8a30)
                    .child("Repair")
                    .when(n == 0, |d| d.opacity(0.45))
                    .when(n > 0, |d| {
                        d.on_click(cx.listener(|s, _, _, cx| s.run_picked(false, cx)))
                    }),
            ))
            .child(
                skin::command("remove-picked", "trash", 0xff634a)
                    .pr(px(10.))
                    .child("Delete")
                    .text_color(rgb(0xff996f))
                    .when(n == 0 || enabled, |d| d.opacity(0.45).cursor_default())
                    .when(enabled, |d| d.tooltip(|_, cx| {
                        cx.new(|_| polish::Tip("Deselect enabled mods or disable them first")).into()
                    }))
                    .when(n > 0 && !enabled, |d| {
                        d.on_click(cx.listener(|s, _, _, cx| {
                            match s
                                .checked_selection()
                                .and_then(|paths| s.prepare_deletion(paths))
                            {
                                Ok(()) => s.picks.review = true,
                                Err(e) => s.say(e.to_string(), true),
                            }
                            cx.notify()
                        }))
                    }),
            )
            .child(
                btn("finish-picking")
                    .px_2()
                    .child("Done")
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.exit_selection();
                        cx.notify()
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::Selection;
    use std::path::Path;

    #[test]
    fn shift_selects_in_display_order_in_either_direction() {
        let order = ["Z", "C", "A", "B", "Y"].map(Path::new);
        for (start, end) in [(1, 3), (3, 1)] {
            let mut s = Selection::default();
            s.pick(order[0], &[]);
            s.pick(order[start], &[]);
            s.pick(order[end], &order);
            assert_eq!(
                s.paths,
                order[..4].iter().map(|p| p.to_path_buf()).collect()
            );
            s.pick(order[2], &[]);
            assert!(!s.paths.contains(order[2]));
        }
    }
    #[test]
    fn range_never_includes_filtered_out_cards() {
        let [a, b, c] = ["A", "B", "C"].map(Path::new);
        let mut s = Selection::default();
        s.pick(a, &[]);
        s.pick(c, &[a, c]);
        assert!(!s.paths.contains(b));
        s.pick(b, &[b, c]);
        assert_eq!(s.anchor.as_deref(), Some(b));
    }
}
