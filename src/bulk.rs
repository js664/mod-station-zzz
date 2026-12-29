use super::*;
use anyhow::{Result, ensure};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub type Batch = BTreeMap<String, PathBuf>;
pub fn manifest() -> PathBuf {
    home().join("last-batch.json")
}
pub fn previous() -> Batch {
    serde_json::from_slice(&fs::read(manifest()).unwrap_or_default()).unwrap_or_default()
}
#[derive(Default)]
pub struct Progress {
    pub stop: Option<Arc<AtomicBool>>,
    pub done: usize,
    pub total: usize,
    pub changes: usize,
    pub failures: usize,
    pub notes: usize,
    pub rows: Vec<(String, String, PathBuf)>,
    pub summary: String,
    pub undoable: bool,
}
fn run(
    paths: Vec<PathBuf>,
    undo: bool,
    stop: Arc<AtomicBool>,
    tx: mpsc::Sender<(String, repair::Report)>,
) -> Result<()> {
    let mut batch = if undo { previous() } else { Batch::new() };
    fs::create_dir_all(home())?;
    for path in paths {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let key = collection::key(&path);
        let history = repair::history(&path);
        if undo
            && (batch.get(&key).is_none() || repair::latest(&history).as_ref() != batch.get(&key))
        {
            let _ = tx.send((
                key,
                repair::Report {
                    title: "Newer repair or backup unavailable".into(),
                    ..Default::default()
                },
            ));
            continue;
        }
        let r = repair::execute(&path, &history, undo, |_, _| {});
        if r.fixes > 0 {
            if undo {
                batch.remove(&key);
            } else {
                batch.insert(key.clone(), r.path.parent().unwrap().to_owned());
            }
            atomic(&manifest(), &serde_json::to_vec(&batch)?)?;
        }
        tx.send((key, r)).map_err(|_| anyhow::anyhow!("Closed"))?;
    }
    Ok(())
}
impl Ui {
    pub fn begin_bulk(&mut self, undo: bool, cx: &mut Context<Self>) {
        if !self.tools.settings.repair_alpha {
            return;
        }
        if let Err(e) = self.bulk_start(undo, cx) {
            self.tools.note = e.to_string()
        }
        cx.notify()
    }
    fn bulk_start(&mut self, undo: bool, cx: &mut Context<Self>) -> Result<()> {
        ensure!(
            self.active.is_none() && self.tools.bulk.stop.is_none(),
            "Wait for downloads or repairs to finish"
        );
        let mut paths = collection::unique(match &self.tools.repair_selection {
            Some(selected) if !undo => selected.clone(),
            _ => self.scope(undo || self.tools.global)?,
        })?;
        if undo {
            let batch = previous();
            paths.retain(|k, _| batch.contains_key(k));
            ensure!(
                paths.len() == batch.len(),
                "Restore missing mods before rolling back"
            );
        }
        ensure!(!paths.is_empty(), "No mods in this selection");
        let stop = Arc::new(AtomicBool::new(false));
        self.tools.bulk = Progress {
            stop: Some(stop.clone()),
            total: paths.len(),
            ..Default::default()
        };
        self.tools.note.clear();
        let (tx, rx) = mpsc::channel();
        let task = std::thread::spawn(move || {
            repair::with_conflict_index(|| run(paths.into_values().collect(), undo, stop, tx))
        });
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(95))
                    .await;
                let done = task.is_finished();
                if this
                    .update(cx, |ui, cx| {
                        let b = &mut ui.tools.bulk;
                        while let Ok((key, r)) = rx.try_recv() {
                            b.done += 1;
                            b.changes += r.fixes;
                            b.notes += r.issues;
                            let ok = r.title == "Done" || r.title.starts_with("Rolled back");
                            if !ok {
                                b.failures += 1
                            }
                            b.rows.push((
                                key,
                                if ok {
                                    if undo {
                                        format!("{} restored", r.fixes)
                                    } else if !r.missing.is_empty() {
                                        format!("{} missing · {} changes", r.missing.len(), r.fixes)
                                    } else {
                                        format!(
                                            "{} changes · {} draws checked · {} notes",
                                            r.fixes, r.verified_draws, r.issues
                                        )
                                    }
                                } else {
                                    r.title
                                },
                                r.path,
                            ));
                        }
                        cx.notify()
                    })
                    .is_err()
                {
                    return;
                }
                if done {
                    break;
                }
            }
            let result = task
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Repair interrupted")));
            let _ = this.update(cx, |ui, cx| {
                let b = &mut ui.tools.bulk;
                b.stop = None;
                b.undoable = !previous().is_empty();
                b.summary = if let Err(e) = result {
                    e.to_string()
                } else if b.done < b.total {
                    "Stopped".into()
                } else if undo {
                    "Rollback complete".into()
                } else {
                    "Finished".into()
                };
                if b.changes > 0 {
                    ui.undo = None;
                    ui.refresh();
                    ui.say("Changes saved · Press F10 and check in ZZZ", false)
                }
                cx.notify()
            });
        })
        .detach();
        Ok(())
    }
}
