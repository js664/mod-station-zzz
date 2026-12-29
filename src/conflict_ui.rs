//! Single-mod repair owns the preference. Bulk repair has no preferred
//! outfit, so it only reports overlaps. Folder moves use the usual undo stack.
use super::*;
use std::path::Path;

pub(super) type Plan = Option<anyhow::Result<repair::ConflictPlan>>;

pub(super) fn plan(smart: bool, root: &Path, report: &repair::Report) -> Plan {
    smart.then(|| repair::resolve_active_conflicts(root, report))
}

pub(super) struct Switches {
    undo: collection::Moves,
    names: String,
    notes: Vec<String>,
}

fn persist(r: &mut repair::Report) {
    if let Err(e) = library::atomic(&r.path, r.log().as_bytes()) {
        r.issues += 1;
        r.lines
            .push(format!("Note   Could not save the switch result · {e}"));
    }
}

impl Switches {
    fn record(&self, r: &mut repair::Report) {
        for line in &mut r.lines {
            if self.notes.contains(line) {
                *line = line.replacen("Note   ", "Resolved   ", 1);
                r.issues = r.issues.saturating_sub(1);
            }
        }
        if !r.lines.iter().any(|l| l.starts_with("Note   Shared ")) {
            r.lines.retain(|l| !l.starts_with("Possible conflicts · "));
        }
        r.fixes += self.undo.len();
        for (_, original) in &self.undo {
            r.lines.push(format!(
                "Switch   Turned off {} · Restore with Undo switch or enable it in the library.",
                original.display()
            ));
        }
    }

    fn restore_notes(&self, r: &mut repair::Report) {
        for line in &mut r.lines {
            if let Some(resolved) = line.strip_prefix("Resolved   ") {
                let note = format!("Note   {resolved}");
                if self.notes.contains(&note) {
                    *line = note;
                    r.issues += 1;
                }
            }
        }
        r.fixes = r.fixes.saturating_sub(self.undo.len());
        r.lines
            .push("Switch   Undone · Previously conflicting outfits re-enabled.".into());
    }
}

impl Ui {
    pub(super) fn allow_conflict_switches(&self) -> bool {
        self.check.open
            && !self.tools.settings.manual
            && !categories::is_type(self.agent().id)
            && !self.is_other()
            && self
                .mods
                .iter()
                .any(|m| m.enabled && m.path == self.check.root)
            && !self.storage.deleting
            && !self.outfit.busy
            && self.tools.bulk.stop.is_none()
    }

    pub(super) fn apply_conflict_switches(&mut self, plan: Plan, r: &mut repair::Report) {
        self.check.switches = None;
        let Some(plan) = plan else {
            return;
        };
        if !self.allow_conflict_switches() {
            return;
        }
        let result = (|| -> anyhow::Result<()> {
            let plan = plan?;
            if plan.moves.is_empty() {
                return Ok(());
            }
            let mut names = vec![];
            for (p, _) in &plan.moves {
                let m = self
                    .mods
                    .iter()
                    .find(|m| m.enabled && &m.path == p)
                    .ok_or_else(|| anyhow::anyhow!("Library changed, run Repair again"))?;
                anyhow::ensure!(
                    m.target.as_ref().is_none_or(|t| t.source == t.current),
                    "Outfit target changed"
                );
                names.push(m.name.clone());
            }
            anyhow::ensure!(
                !self.active.iter().chain(self.waiting.iter()).any(|j| {
                    j.replace
                        .as_ref()
                        .is_some_and(|s| s.key == collection::key(&self.check.root))
                        || queue::overlaps(&plan.moves, Some(j))
                }),
                "Wait for mod updates to finish"
            );
            anyhow::ensure!(plan.current(), "Outfit changed, run Repair again");
            let undo = collection::commit(&plan.moves)?;
            let switches = Switches {
                undo: undo.clone(),
                names: names.join(", "),
                notes: plan.notes,
            };
            switches.record(r);
            self.undo = Some(Undo::Batch(undo));
            self.check.switches = Some(switches);
            for (from, to) in &plan.moves {
                self.folder_moved(from, to);
            }
            self.leave_edited_preset();
            self.changed_character();
            persist(r);
            Ok(())
        })();
        if let Err(e) = result {
            r.issues += 1;
            r.lines
                .push(format!("Note   Could not switch conflicting outfits · {e}"));
            persist(r);
        }
    }

    pub(super) fn switched_outfits_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        let switches = self.check.switches.as_ref()?;
        let label = format!(
            "Smart switching turned off {}. Roll back only restores files.",
            switches.names
        );
        if !matches!(&self.undo, Some(Undo::Batch(moves)) if moves==&switches.undo) {
            return Some(
                paragraph(format!("{label} Re-enable from the library."), DIM).flex_none(),
            );
        }
        Some(action_row(
            btn("undo-repair-switch")
                .child("Undo switch")
                .on_click(cx.listener(|s, _, _, cx| {
                    let Some(sw) = s.check.switches.as_ref() else {
                        return;
                    };
                    if !matches!(&s.undo,Some(Undo::Batch(moves)) if moves==&sw.undo) {
                        return;
                    }
                    if s.waiting
                        .iter()
                        .any(|job| queue::overlaps(&sw.undo, Some(job)))
                    {
                        s.say("Wait for the queued update to finish", true);
                        cx.notify();
                        return;
                    }
                    s.undo(cx);
                    if s.undo.is_none()
                        && let Some(sw) = s.check.switches.take()
                    {
                        sw.restore_notes(&mut s.check.result);
                        persist(&mut s.check.result);
                        s.check.summary = Summary::new(&s.check.result);
                        s.check.stage = result_title(&s.check.result).to_owned();
                        s.check.feedback = None;
                    }
                    cx.notify();
                })),
            label,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{Path, Switches, plan, repair};
    #[test]
    fn manual_mode_bypasses_planning_and_undo_restores_only_changed_notes() {
        let mut r = repair::Report {
            title: "Done".into(),
            issues: 2,
            fixes: 5,
            ..Default::default()
        };
        let note = "Note   Shared overrides · Ellen Joe/Rival/config.ini".to_string();
        let pending = "Note   Shared overrides · Ellen Joe/Eyes/eyes.ini".to_string();
        r.lines = vec![note.clone(), pending.clone()];
        assert!(plan(false, Path::new("unused"), &r).is_none());
        let sw = Switches {
            undo: vec![("DISABLED_Rival".into(), "Rival".into())],
            names: "Rival".into(),
            notes: vec![note.clone()],
        };
        sw.record(&mut r);
        assert_eq!((r.fixes, r.issues), (6, 1));
        assert!(r.lines.contains(&pending));
        assert!(!r.lines.contains(&note));
        sw.restore_notes(&mut r);
        assert_eq!((r.fixes, r.issues), (5, 2));
        assert!(r.lines.contains(&note));
        assert!(r.lines.contains(&pending));
    }
}
