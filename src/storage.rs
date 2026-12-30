use super::*;
use anyhow::{Result, ensure};
use std::{
    collections::HashSet,
    hash::{Hash, Hasher},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;
pub(crate) mod deleted;
mod duplicates;
mod reload;

#[derive(Clone, Debug)]
struct Entry {
    dir: PathBuf,
    name: String,
    agent: String,
    state: &'static str,
    size: u64,
    stamp: u64,
    changed: Option<u64>,
    cover: Option<PathBuf>,
}
#[derive(Default)]
pub(super) struct Storage {
    pub open: bool,
    deleted: Option<deleted::View>,
    duplicates: Option<duplicates::View>,
    history_changed: bool,
    archive_agent: Option<String>,
    rows: Vec<Entry>,
    selected: HashSet<PathBuf>,
    pub(super) query: String,
    filter: usize,
    sort: usize,
    busy: bool,
    pub(super) deleting: bool,
    generation: u128,
    issue: bool,
    confirm: bool,
    note: String,
    restored: bool,
    scroll: UniformListScrollHandle,
}
fn disk(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.2} GB", n as f64 / 1e9)
    } else {
        size_label(n)
    }
}
fn check_dir(d: &Path) -> Result<()> {
    let m = d.symlink_metadata()?;
    ensure!(
        m.is_dir() && m.file_attributes() & 0x400 == 0,
        "Link or non-directory"
    );
    Ok(())
}
fn inspect(base: &Path, dir: &Path, archived: bool) -> Result<Entry> {
    let rel = dir.strip_prefix(base)?;
    ensure!(
        rel.components().count() == if archived { 3 } else { 2 },
        "Invalid mod location"
    );
    check_dir(base)?;
    let mut here = base.to_owned();
    for c in rel.components() {
        ensure!(
            matches!(c, std::path::Component::Normal(_)),
            "Invalid component"
        );
        here.push(c);
        check_dir(&here)?;
    }
    ensure!(
        dir.canonicalize()?.starts_with(base.canonicalize()?),
        "Outside mod directory"
    );
    let mut bytes = 0;
    let mut stamp = std::collections::hash_map::DefaultHasher::new();
    let mut recognized = false;
    for f in WalkDir::new(dir).follow_links(false).sort_by_file_name() {
        let f = f?;
        let m = f.path().symlink_metadata()?;
        ensure!(m.file_attributes() & 0x400 == 0, "Linked file");
        f.path().hash(&mut stamp);
        m.creation_time().hash(&mut stamp);
        m.last_write_time().hash(&mut stamp);
        m.len().hash(&mut stamp);
        if m.is_file() {
            bytes += m.len();
            let lower = f.file_name().to_string_lossy().to_ascii_lowercase();
            recognized |= lower.ends_with(".ini") || lower == ".modmanager.json";
        }
    }
    ensure!(recognized, "Unknown directory");
    let raw = dir.file_name().unwrap().to_string_lossy();
    let disabled = !collection::active(dir);
    let changed = reload::changed(dir);
    changed.hash(&mut stamp);
    let name = if disabled {
        raw[8..].trim_start_matches(['_', ' ', '-']).to_owned()
    } else {
        raw.to_string()
    };
    Ok(Entry {
        dir: dir.into(),
        name,
        agent: dir
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into(),
        state: if archived {
            "Archived"
        } else if disabled {
            "Disabled"
        } else {
            "Enabled"
        },
        size: bytes,
        stamp: stamp.finish(),
        changed,
        cover: None,
    })
}
#[cfg(test)]
fn scan(root: &Path, archive: &Path) -> (Vec<Entry>, usize) {
    scan_for(root, archive, None)
}

fn scan_for(root: &Path, archive: &Path, agent: Option<&str>) -> (Vec<Entry>, usize) {
    let mut rows = vec![];
    let mut skipped = 0;
    // A character archive only reads its own archived packages. The live
    // library may contain many thousands of files and needn't be measured.
    let groups = if agent.is_none() {
        crate::categories::legacy_dirs()
    } else {
        vec![]
    };
    let legacy = crate::categories::mapping();
    for (base, archived, depth) in [(root, false, 2), (archive, true, 3)] {
        if agent.is_some() && !archived {
            continue;
        }
        if archived && !base.exists() {
            continue;
        }
        if check_dir(base).is_err() {
            skipped += 1;
            continue;
        }
        for d in WalkDir::new(base)
            .min_depth(depth)
            .max_depth(depth)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| {
                e.depth() == 0
                    || (!e.file_name().to_string_lossy().starts_with('.')
                        && !(e.depth() == 1
                            && archived
                            && !e
                                .file_name()
                                .to_string_lossy()
                                .chars()
                                .all(|c| c.is_ascii_digit())))
            })
        {
            match d {
                Ok(d) if d.file_type().is_dir() => {
                    let owner = d
                        .path()
                        .parent()
                        .and_then(Path::file_name)
                        .and_then(|n| n.to_str())
                        .unwrap_or_default();
                    let legacy_archive = archived
                        && ["Other", "Others"]
                            .iter()
                            .any(|name| owner.eq_ignore_ascii_case(name));
                    if !legacy_archive && agent.is_some_and(|a| !owner.eq_ignore_ascii_case(a)) {
                        continue;
                    }
                    match inspect(base, d.path(), archived) {
                        Ok(mut r) => {
                            if legacy_archive {
                                if let Some(category) = updates::metadata(&r.dir)["source"]["modId"]
                                    .as_u64()
                                    .and_then(|id| legacy.get(&id))
                                {
                                    r.agent = crate::categories::destination(*category).to_owned();
                                }
                            } else if let Some((_, group)) =
                                groups.iter().find(|(path, _)| path == &r.dir)
                            {
                                r.agent = group.to_string();
                            }
                            if agent.is_none_or(|a| r.agent.eq_ignore_ascii_case(a)) {
                                rows.push(r)
                            }
                        }
                        Err(_) => skipped += 1,
                    }
                }
                Err(_) => skipped += 1,
                _ => {}
            }
        }
    }
    (rows, skipped)
}
// Always check the on-disk state. Menu availability and a reviewed label can be stale.
const DISABLE_FIRST: &str = "Disable enabled mods before deleting or archiving.";
fn require_inactive(entry: &Entry) -> Result<()> {
    ensure!(entry.state == "Archived" || (entry.state == "Disabled" && !collection::active(&entry.dir)), DISABLE_FIRST);
    Ok(())
}
fn recheck(base: &Path, entry: &Entry) -> Result<()> {
    let fresh = inspect(base, &entry.dir, entry.state == "Archived")?;
    require_inactive(&fresh)?;
    ensure!(
        fresh.state == entry.state && fresh.stamp == entry.stamp && fresh.size == entry.size,
        "Folder changed. Review the selection again."
    );
    Ok(())
}
// Archiving is a separate, reversible move. Never fall back to copy/delete.
fn move_archive(root: &Path, archive: &Path, entry: &Entry) -> Result<()> {
    let restore = entry.state == "Archived";
    let source = if restore { archive } else { root };
    recheck(source, entry)?;
    let character = entry.dir.parent().unwrap().file_name().unwrap();
    let dest = if restore {
        check_dir(root)?;
        let parent = root.join(character);
        if !parent.try_exists()? {
            fs::create_dir(&parent)?;
        }
        check_dir(&parent)?;
        let original = parent.join(entry.dir.file_name().unwrap());
        let name = collection::clean(&original);
        ensure!(
            !name.is_empty()
                && name != "."
                && name != ".."
                && !name.to_ascii_lowercase().starts_with("disabled"),
            "Invalid mod name"
        );
        let key = collection::key(&original);
        for other in fs::read_dir(&parent)? {
            ensure!(
                collection::key(&other?.path()) != key,
                "Already installed. Rename the existing folder first."
            );
        }
        parent.join(format!("DISABLED_{name}"))
    } else {
        if !archive.try_exists()? {
            fs::create_dir(archive)?;
        }
        check_dir(archive)?;
        let mut stamp = now();
        let group = loop {
            let dir = archive.join(stamp.to_string());
            match fs::create_dir(&dir) {
                Ok(()) => break dir,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => stamp += 1,
                Err(e) => return Err(e.into()),
            }
        };
        let parent = group.join(character);
        fs::create_dir(&parent)?;
        parent.join(entry.dir.file_name().unwrap())
    };
    ensure!(!dest.try_exists()?, "Destination already exists");
    fs::rename(&entry.dir, &dest)?;
    if !restore {
        let _ = crate::repair::unprotect(&entry.dir);
    }
    Ok(())
}

#[cfg(test)]
fn delete_reviewed(base: &Path, entry: &Entry) -> Result<()> {
    delete_tracked(base, entry, &mut deleted::Batch::default())
}
fn delete_tracked(base: &Path, entry: &Entry, history: &mut deleted::Batch) -> Result<()> {
    // Re-scan immediately before deletion. Never follow junctions or reuse stale selections.
    recheck(base, entry)?;
    let record = history.capture(entry);
    recheck(base, entry)?;
    fs::remove_dir_all(&entry.dir)?;
    history.removed(record);
    if entry.state != "Archived" {
        let _ = crate::repair::unprotect(&entry.dir);
    }
    Ok(())
}
#[derive(Default)]
pub(super) struct Deletion {
    reviewed: Vec<Entry>,
    archive: bool,
    reload_required: bool,
    reload_confirmed: bool,
    waiting: Option<(std::sync::Arc<std::sync::atomic::AtomicBool>, reload::Progress)>,
    scroll: UniformListScrollHandle,
    skip: bool,
    busy: bool,
}
impl Deletion {
    fn start<'a>(&mut self, mut entries: impl Iterator<Item=&'a Entry>) {
        let start = reload::session();
        self.archive = false;
        self.cancel_wait();
        self.reload_required = entries.any(|e| e.state != "Archived" && reload::needs_confirmation(start, e.changed));
        self.reload_confirmed = false;
        self.skip = false;
        self.scroll = UniformListScrollHandle::new();
    }
    fn cancel_wait(&mut self) {
        if let Some((pending, _)) = self.waiting.take() {
            pending.store(true, std::sync::atomic::Ordering::Release);
        }
    }
    fn ready(&self) -> bool {
        !self.reload_required || self.reload_confirmed
    }
}
fn review(base: &Path, paths: &[PathBuf]) -> Result<Vec<Entry>> {
    ensure!(!paths.is_empty(), "Choose at least one mod");
    let mut seen = HashSet::new();
    paths
        .iter()
        .map(|p| {
            ensure!(
                seen.insert(p.to_string_lossy().to_lowercase()),
                "Duplicate mod selection"
            );
            let item = inspect(base, p, false)?;
            require_inactive(&item)?;
            Ok(item)
        })
        .collect()
}
#[cfg(test)]
fn delete_selection(base: &Path, entries: &[Entry]) -> Result<(usize, usize)> {
    remove_batch(base, entries, &mut deleted::Batch::default())
}
fn remove_batch(base: &Path, entries: &[Entry], history: &mut deleted::Batch) -> Result<(usize, usize)> {
    // Reject a stale batch before deleting any member. Re-check each path
    // again immediately before the filesystem operation.
    for e in entries {
        ensure!(e.state != "Archived", "Selection changed");
        recheck(base, e)?;
    }
    let removed = entries
        .iter()
        .filter(|e| delete_tracked(base, e, history).is_ok())
        .count();
    Ok((removed, entries.len() - removed))
}
impl Ui {
    pub(super) fn archive_card(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(item) = self.mods.get(i) else { return };
        let path = item.path.clone();
        if let Err(e) = self.prepare_deletion(vec![path]) {
            self.say(e.to_string(), true);
            self.preset_notice(e.to_string(), true, cx);
        } else if self.deletion.reload_required {
            self.deletion.archive = true;
            self.confirm = true;
        } else {
            self.finish_archive(cx);
        }
        cx.notify();
    }
    fn finish_archive(&mut self, cx: &mut Context<Self>) {
        if !self.deletion.ready() { return; }
        self.confirm = false;
        let [entry] = self.deletion.reviewed.as_slice() else { return };
        let result = self.deletion_allowed(std::slice::from_ref(&entry.dir))
            .and_then(|_| move_archive(&root(), &home().join("Archive"), entry));
        match result {
            Ok(()) => {
                self.undo = None;
                self.confirm = false;
                self.deletion.reviewed.clear();
                self.refresh();
                if self.folders.editor_from_folder { self.close_editor(cx) }
                self.say(
                    "Archived · Restore disabled from Archive or Storage",
                    false,
                );
                if self.clean_library() {
                    self.preset_notice(self.status.clone(), false, cx);
                }
                self.chime(true);
            }
            Err(e) => {
                self.say(format!("Archive stopped · {e}"), true);
                self.preset_notice(self.status.clone(), true, cx);
            }
        }
        cx.notify();
    }
    fn restore_archive(&mut self, cx: &mut Context<Self>) {
        let st = &self.storage;
        if st.busy || st.confirm || st.selected.len() != 1 {
            return;
        }
        let Some(entry) = st
            .rows
            .iter()
            .find(|r| r.state == "Archived" && st.selected.contains(&r.dir))
        else {
            return;
        };
        let res = self
            .deletion_allowed(std::slice::from_ref(&entry.dir))
            .and_then(|_| move_archive(&root(), &home().join("Archive"), entry));
        match res {
            Ok(()) => {
                self.undo = None;
                self.refresh();
                self.storage.selected.clear();
                if self.storage.archive_agent.is_none() {
                    self.storage.filter = 2;
                }
                self.storage.query.clear();
                self.storage.restored = true;
                self.scan_storage(false, cx);
                self.chime(true);
            }
            Err(e) => {
                self.storage.issue = true;
                self.storage.note = format!("{e}");
                self.storage.selected.clear();
            }
        }
        cx.notify()
    }
    fn deletion_allowed(&self, paths: &[PathBuf]) -> Result<()> {
        ensure!(
            !self.deletion.busy
                && !self.outfit.busy
                && !self.check.busy
                && !self.storage.deleting
                && self.tools.bulk.stop.is_none()
                && !self.imports.busy(),
            "Finish the current mod operation first"
        );
        ensure!(
            !self
                .active
                .iter()
                .chain(self.waiting.iter())
                .any(|j| paths.iter().any(|p| j
                    .replace
                    .as_ref()
                    .is_some_and(|r| r.key == collection::key(p)))),
            "Cancel the mod update first"
        );
        Ok(())
    }
    pub(super) fn prepare_deletion(&mut self, paths: Vec<PathBuf>) -> Result<()> {
        self.deletion_allowed(&paths)?;
        self.deletion = Deletion::default();
        let reviewed = review(&root(), &paths)?;
        self.deletion.start(reviewed.iter());
        self.deletion.reviewed = reviewed;
        let items: std::collections::HashMap<_, _> =
            self.mods.iter().map(|m| (&m.path, m)).collect();
        for entry in &mut self.deletion.reviewed {
            if let Some(item) = items.get(&entry.dir) {
                entry.name = if item.badge.is_empty() {
                    item.name.clone()
                } else {
                    format!("{} · {}", item.badge, item.name)
                };
                entry.cover = item.cover.clone();
            }
        }
        Ok(())
    }
    pub(super) fn review_delete_one(&mut self, i: usize, cx: &mut Context<Self>) {
        self.capture = None;
        self.confirm = false;
        self.deletion.skip = false;
        if let Some(m) = self.mods.get(i) {
            let mut path = m.path.clone();
            let just_disabled = m.enabled;
            if just_disabled {
                if let Err(e) = self.deletion_allowed(std::slice::from_ref(&path)) {
                    self.preset_notice(e.to_string(), true, cx);
                    return;
                }
                let Ok(disabled) = collection::opposite(&path) else { return };
                self.switch(i, cx);
                if !self.mods.get(i).is_some_and(|item| !item.enabled && item.path == disabled) {
                    self.preset_notice("Could not disable this mod. Refresh and retry.".into(), true, cx);
                    return;
                }
                path = disabled;
            }
            match self.prepare_deletion(vec![path]) {
                Ok(()) => {
                    self.confirm = true;
                    // The active card explicitly promises a review, even with quick delete on.
                    if !just_disabled && self.tools.settings.skip_delete_confirmation {
                        self.confirm_mod_delete(cx);
                    }
                }
                Err(e) => {
                    self.say(e.to_string(), true);
                    self.preset_notice(e.to_string(), true, cx);
                }
            }
        }
        cx.notify();
    }
    pub(super) fn delete_from_library(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if !self.deletion.ready() || self.deletion.archive { return; }
        let skip = std::mem::take(&mut self.deletion.skip) && paths.len() == 1 && !self.picks.active;
        if let Err(e) = self.deletion_allowed(&paths) {
            self.say(e.to_string(), true);
            return;
        }
        let reviewed = std::mem::take(&mut self.deletion.reviewed);
        if reviewed.is_empty() || !reviewed.iter().map(|e| &e.dir).eq(paths.iter()) {
            self.say("Selection changed. Review it again.", true);
            self.picks.review = false;
            return;
        }
        self.deletion.busy = true;
        self.storage.deleting = true;
        self.undo = None;
        self.expanded = None;
        self.exit_selection();
        self.say("Deleting selected files…", false);
        cx.notify();
        let mut history = deleted::Batch::new(&self.tools.settings);
        cx.spawn(async move|view,cx|{
            let (result, saved)=cx.background_executor().spawn(async move{
                let result = remove_batch(&root(), &reviewed, &mut history);
                (result, history.save())
            }).await;
            let _=view.update(cx,|s,cx|{
                s.deletion.busy=false;
                s.storage.deleting=false;
                s.refresh();
                if s.folders.editor_from_folder && s.expanded.is_none() {
                    if s.tools.page.is_none() && !s.shop && !s.storage.open && !s.show_queue {
                        s.close_editor(cx);
                    } else {
                        s.folders.editor_from_folder = false;
                    }
                }
                match result{
                    Ok((1,0))=>{
                        s.say("Mod deleted permanently", false);
                        if skip {
                            s.tools.settings.skip_delete_confirmation = true;
                            if s.tools.settings.save().is_err() {
                                s.tools.settings.skip_delete_confirmation = false;
                                s.say("Mod deleted · Could not save confirmation preference", true);
                            }
                        }
                    }
                    Ok((removed,0))=>s.say(format!("Deleted {removed} permanently"),false),
                    Ok((removed,skipped))=>{s.say(format!("Deleted {removed} · {skipped} changed or locked. Refresh and retry."),true);}
                    Err(e)=>s.say(format!("Delete stopped · {e}"),true),
                }
                if saved.is_err() { s.say("Files deleted · Could not save deletion history", true); }
                if s.clean_library() { s.preset_notice(s.status.clone(), s.error, cx); }
                cx.notify()
            });
        }).detach()
    }
}
const FILTERS: [&str; 4] = ["All", "Enabled", "Disabled", "Archived"];
impl Storage {
    fn view(&self) -> Vec<usize> {
        if let Some(v) = &self.duplicates { return v.indices(); }
        let q = self.query.to_lowercase();
        let mut ids: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                (self.filter == 0 || r.state == FILTERS[self.filter])
                    && (q.is_empty()
                        || r.agent.to_lowercase().contains(&q)
                        || r.name.to_lowercase().contains(&q)
                        || collection::clean(&r.dir).to_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect();
        ids.sort_by(|a, b| {
            let a = &self.rows[*a];
            let b = &self.rows[*b];
            match self.sort {
                0 => b.size.cmp(&a.size),
                1 => a.size.cmp(&b.size),
                _ => a.agent.cmp(&b.agent).then(a.name.cmp(&b.name)),
            }
            .then(a.dir.cmp(&b.dir))
        });
        ids
    }
    fn reset_list(&mut self) {
        self.scroll = UniformListScrollHandle::new();
    }
    fn toggle_visible(&mut self) {
        let visible = self.view().into_iter()
            .filter(|&i| self.rows[i].state != "Enabled").collect::<Vec<_>>();
        let all = visible
            .iter()
            .all(|i| self.selected.contains(&self.rows[*i].dir));
        for i in visible {
            let path = &self.rows[i].dir;
            if all {
                self.selected.remove(path);
            } else {
                self.selected.insert(path.clone());
            }
        }
    }
    fn visible(&self) -> Vec<usize> {
        if self.confirm {
            self.rows
                .iter()
                .enumerate()
                .filter_map(|(i, r)| self.selected.contains(&r.dir).then_some(i))
                .collect()
        } else {
            self.view()
        }
    }
    fn toggle(&mut self, i: usize) {
        if self.busy || self.confirm {
            return;
        }
        let Some(r) = self.rows.get(i) else { return };
        if r.state == "Enabled" {
            self.issue = true;
            self.note = "Disable this mod in the library first.".into();
            return;
        }
        if !self.selected.remove(&r.dir) {
            self.selected.insert(r.dir.clone());
        }
    }
    fn total(&self) -> u64 {
        self.rows
            .iter()
            .filter(|r| self.selected.contains(&r.dir))
            .map(|r| r.size)
            .sum()
    }
}
struct StorageTip(String);
impl Render for StorageTip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .p_2()
            .max_w(px(360.))
            .bg(rgb(DARK))
            .rounded(px(8.))
            .text_size(px(13.))
            .text_color(rgb(WHITE))
            .child(self.0.clone())
    }
}
impl Ui {
    pub(super) fn open_storage(&mut self, cx: &mut Context<Self>) {
        self.open_storage_for(None, cx)
    }
    pub(super) fn open_character_archive(&mut self, cx: &mut Context<Self>) {
        self.open_storage_for(Some(self.agent().name.clone()), cx)
    }
    fn open_storage_for(&mut self, archive_agent: Option<String>, cx: &mut Context<Self>) {
        if self.deletion.busy {
            self.say("Deleting selected files…", false);
            cx.notify();
            return;
        }
        self.reset_panels();
        self.capture = None;
        self.field = Field::None;
        self.storage = Storage {
            open: true,
            archive_agent,
            ..Default::default()
        };
        self.scan_storage(false, cx)
    }
    fn review_storage_removal(&mut self, cx: &mut Context<Self>) {
        let st = &mut self.storage;
        if st.busy || st.selected.is_empty() { return; }
        let chosen = st.rows.iter().filter(|e| st.selected.contains(&e.dir));
        if chosen.clone().count() != st.selected.len() || chosen.clone().any(|e| require_inactive(e).is_err()) {
            self.preset_notice(DISABLE_FIRST.to_owned(), true, cx);
            return;
        }
        self.deletion.start(chosen);
        st.confirm = true;
        cx.notify();
    }
    fn scan_storage(&mut self, delete: bool, cx: &mut Context<Self>) {
        if self.storage.busy || (delete && (!self.deletion.ready() || !self.storage.confirm)) {
            return;
        }
        let st = &mut self.storage;
        let reviewed = if delete && st.confirm {
            st.rows
                .iter()
                .filter(|r| st.selected.contains(&r.dir))
                .cloned()
                .collect::<Vec<_>>()
        } else {
            vec![]
        };
        let guards = st.duplicates.as_ref().map(|v| v.choices(&st.rows));
        st.leave_duplicates();
        st.history_changed = false;
        st.busy = true;
        st.deleting = delete;
        st.generation = now();
        let generation = st.generation;
        let archive_agent = st.archive_agent.clone();
        let mut history = deleted::Batch::new(&self.tools.settings);
        st.issue = false;
        st.confirm = false;
        st.note = if delete {
            "Removing selected files…"
        } else {
            "Measuring mod folders…"
        }
        .into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (rows, skip, removed, failed, bytes, saved) = cx
                .background_executor()
                .spawn(async move {
                    let root = root();
                    let archive = home().join("Archive");
                    let (mut removed, mut failed, mut bytes) = (0, 0, 0);
                    // Validate the entire selection before removing any files.
                    let valid = reviewed.iter().all(|e| {
                        recheck(if e.state == "Archived" { &archive } else { &root }, e).is_ok()
                    });
                    if !valid { failed = reviewed.len(); }
                    for r in reviewed.into_iter().filter(|_| valid) {
                        if let Some(guards) = &guards
                            && !guards.get(&r.dir).is_some_and(|guard| duplicates::matches(&root, &r, guard))
                        {
                            failed += 1;
                            continue;
                        }
                        if delete_tracked(
                            if r.state == "Archived" {
                                &archive
                            } else {
                                &root
                            },
                            &r,
                            &mut history,
                        )
                        .is_ok()
                        {
                            removed += 1;
                            bytes += r.size
                        } else {
                            failed += 1
                        }
                    }
                    let saved = history.save().is_ok();
                    let (mut rows, skip) = scan_for(&root, &archive, archive_agent.as_deref());
                    let settings = collection::Settings::load();
                    let mut groups =
                        std::collections::BTreeMap::<(String, String), Vec<usize>>::new();
                    let mut variants = Vec::with_capacity(rows.len());
                    for (i, entry) in rows.iter_mut().enumerate() {
                        let meta = updates::metadata(&entry.dir);
                        let id = meta["source"]["modId"].as_u64().unwrap_or(0);
                        entry.cover = mod_cover(&entry.dir, &entry.name, id);
                        let source = &meta["source"];
                        let stem = source["fileName"]
                            .as_str()
                            .and_then(|v| v.rsplit_once('.'))
                            .map_or("", |v| v.0);
                        variants.push((
                            stem.to_owned(),
                            source["fileId"].as_u64().unwrap_or_default(),
                        ));
                        if let Some(title) =
                            source["modName"].as_str().filter(|s| !s.trim().is_empty())
                        {
                            entry.name = title.to_owned();
                        }
                        if entry.state != "Archived" {
                            if let Some(file) = settings.covers.get(&collection::key(&entry.dir)) {
                                let custom = home().join("Covers").join(file);
                                if custom.is_file() {
                                    entry.cover = Some(custom)
                                }
                            }
                            if let Some(name) = settings.names.get(&collection::key(&entry.dir)) {
                                entry.name = name.clone()
                            }
                        }
                        groups
                            .entry((entry.agent.to_lowercase(), variant_group(&entry.name)))
                            .or_default()
                            .push(i);
                    }
                    for indices in groups.values().filter(|v| v.len() > 1) {
                        let labels = folder_variant_labels(indices.iter().map(|&i| {
                            (rows[i].dir.as_path(), variants[i].0.as_str(), variants[i].1)
                        }));
                        for (&i, badge) in indices.iter().zip(labels) {
                            rows[i].name = format!("{badge} · {}", rows[i].name);
                        }
                    }
                    (rows, skip, removed, failed, bytes, saved)
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                let st = &mut s.storage;
                if !st.open || st.generation != generation {
                    return;
                }
                st.rows = rows;
                st.deleting = false;
                st.issue = failed > 0 || skip > 0 || !saved;
                st.busy = false;
                st.selected.clear();
                st.reset_list();
                st.note = if !saved {
                    format!("Removed {removed} · Could not save deletion history")
                } else if delete {
                    format!(
                        "Removed {removed} · {}   {failed} skipped",
                        disk(bytes)
                    )
                } else if std::mem::take(&mut st.restored) {
                    "Restored to Library · Disabled".to_owned()
                } else if skip > 0 {
                    format!("{skip} folders skipped · Linked, inaccessible or unrecognized")
                } else if st.archive_agent.is_some() {
                    "Select a mod to restore it to the library, disabled".into()
                } else {
                    "Select disabled or archived mods to delete".into()
                };
                if delete {
                    s.undo = None;
                    s.refresh()
                }
                cx.notify()
            });
        })
        .detach();
    }
    pub(super) fn storage_installed(&mut self, job: &Job, cx: &mut Context<Self>) {
        let st = &mut self.storage;
        if !st.open || st.archive_agent.is_some() { return; }
        if let Some(view) = st.deleted.as_mut() {
            st.history_changed = true;
            view.installed.add(job.listing.id, job.file.id, &job.agent);
        } else if st.duplicates.is_some() {
            st.history_changed = true;
        } else if !st.busy && !st.confirm && st.selected.is_empty() {
            self.scan_storage(false, cx);
        }
    }
    fn storage_back(&mut self, cx: &mut Context<Self>) {
        let st = &mut self.storage;
        if st.deleting {
            return;
        }
        if let Some(history) = st.deleted.take() {
            st.query = history.previous_query;
            if std::mem::take(&mut st.history_changed) {
                self.scan_storage(false, cx);
            }
        } else if st.confirm {
            st.confirm = false;
        } else if st.duplicates.is_some() {
            st.leave_duplicates();
            if std::mem::take(&mut st.history_changed) {
                self.scan_storage(false, cx);
            }
        } else {
            st.busy = false;
            st.generation = now();
            st.open = false;
        }
        cx.notify()
    }
    pub(super) fn storage_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) {
        let st = &mut self.storage;
        let key = k.key.as_str();
        if st.duplicates.is_some() {
            if key == "escape" {
                self.storage_back(cx);
            } else if !st.busy && !st.confirm {
                if key == "f5" {
                    st.leave_duplicates();
                    self.scan_storage(false, cx);
                } else if k.modifiers.control && key == "a"
                    && let Some(view) = &st.duplicates
                {
                    view.toggle_extras(&st.rows, &mut st.selected);
                    cx.notify();
                }
            }
            return;
        }
        if st.deleted.is_some() && (key == "f5" || k.modifiers.control && key == "a") {
            if key == "f5" { self.open_deleted(cx); }
            return;
        }
        if key == "escape" {
            if st.confirm || st.busy || st.query.is_empty() {
                self.storage_back(cx)
            } else {
                st.query.clear();
                st.reset_list()
            }
        } else if !st.busy && !st.confirm {
            if key == "f5" {
                self.scan_storage(false, cx)
            } else if k.modifiers.control && key == "a" {
                st.toggle_visible()
            } else {
                if key == "backspace" {
                    st.query.pop();
                } else if !k.modifiers.control && !k.modifiers.alt && st.query.len() < 96 {
                    if key == "space" {
                        st.query.push(' ')
                    } else if let Some(c) = k
                        .key_char
                        .as_ref()
                        .filter(|v| !v.chars().any(char::is_control))
                    {
                        st.query.push_str(c)
                    } else if key.chars().count() == 1 {
                        st.query.push_str(key)
                    }
                }
                st.reset_list();
            }
        }
        cx.notify()
    }
    fn storage_sort(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let kind = ["Largest first", "Smallest first", "Character"][self.storage.sort];
        btn("space-sort")
            .px_2()
            .h(px(30.))
            .text_size(px(13.))
            .child(icon("\u{e8cb}"))
            .child(kind)
            .on_click(cx.listener(|s, _, _, cx| {
                let st = &mut s.storage;
                st.sort = (st.sort + 1) % 3;
                st.reset_list();
                cx.notify()
            }))
    }
    fn storage_filters(&self, cx: &mut Context<Self>) -> Div {
        let st = &self.storage;
        let mut bar = row().h(px(38.)).gap_1().flex_none();
        if st.archive_agent.is_some() {
            bar = bar.child(
                svg()
                    .path("archive")
                    .size(px(19.))
                    .text_color(rgb(0xb49bff)),
            );
        } else if self.layout_width() < 850. {
            bar = bar.child(
                btn("cycle-state")
                    .px_2()
                    .child(FILTERS[st.filter])
                    .child(icon("\u{e70d}"))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.storage.filter = (s.storage.filter + 1) % FILTERS.len();
                        s.storage.reset_list();
                        cx.notify()
                    })),
            );
        } else {
            for (i, label) in FILTERS.iter().enumerate() {
                let count = if i == 0 {
                    st.rows.len()
                } else {
                    st.rows.iter().filter(|r| r.state == *label).count()
                };
                let title = if self.layout_width() > 1068. {
                    format!("{label}  {count}")
                } else {
                    label.to_string()
                };
                bar = bar.child(
                    control(
                        ("space-filter", i),
                        if i == st.filter {
                            Face::Accent
                        } else {
                            Face::Black
                        },
                    )
                    .px_2()
                    .h(px(30.))
                    .text_size(px(13.))
                    .child(title)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.storage.filter = i;
                        s.storage.reset_list();
                        cx.notify()
                    })),
                )
            }
        }
        bar.child(
            row()
                .min_w_0()
                .flex_1()
                .h(px(30.))
                .rounded_full()
                .border_2()
                .border_color(rgb(DARK))
                .bg(rgb(0x111111))
                .px_2()
                .gap_2()
                .text_color(rgb(DIM))
                .child(icon("\u{e721}"))
                .child(
                    self.motion
                        .field(&st.query, "Type to filter…", !st.query.is_empty()),
                )
                .when(!st.query.is_empty(), |d| {
                    d.child(
                        div()
                            .id("reset-space")
                            .cursor_pointer()
                            .child(icon("\u{e711}"))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.storage.query.clear();
                                s.storage.reset_list();
                                cx.notify()
                            })),
                    )
                }),
        )
        .child(self.storage_sort(cx))
    }
    fn storage_card(&self, i: usize, width: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let side = width - 12.;
        let r = &self.storage.rows[i];
        let picked = self.storage.selected.contains(&r.dir);
        let mut frame = row()
            .size(px(side))
            .relative()
            .justify_center()
            .rounded(px(11.))
            .bg(rgb(PANEL))
            .overflow_hidden();
        if let Some(path) = &r.cover {
            frame = frame
                .child(cover_art(path.clone(), side))
                .child(cover_corners(11., 0x202021))
        } else if let Some(agent) = self.agents.iter().find(|a| a.name == r.agent) {
            frame = frame.child(avatar(agent, side * 0.52))
        } else {
            frame = frame.child(text(r.agent.clone(), 16., WHITE).truncate())
        }
        frame = frame.child(
            row()
                .absolute()
                .bottom(px(7.))
                .left(px(7.))
                .px_2()
                .h(px(23.))
                .rounded_full()
                .bg(if picked {
                    rgb(accent()).into()
                } else {
                    rgba(0x080808ea)
                })
                .child(
                    text(disk(r.size), 13., if picked { DARK } else { WHITE })
                        .font_weight(FontWeight::BLACK),
                ),
        );
        if picked {
            frame = frame.child(
                row()
                    .absolute()
                    .top(px(7.))
                    .right(px(7.))
                    .size(px(25.))
                    .rounded_full()
                    .bg(rgb(accent()))
                    .text_color(rgb(DARK))
                    .justify_center()
                    .child(icon("\u{e73e}")),
            )
        }
        if r.state == "Enabled" {
            frame = frame.child(row().absolute().top(px(7.)).right(px(7.)).rounded_full()
                .bg(rgb(DARK)).px_2().h(px(22.)).gap_1().text_color(rgb(accent()))
                .child(icon("\u{e72e}").text_size(px(11.)))
                .child(text("Enabled",11.,accent()).font_weight(FontWeight::BOLD)));
        }
        let title = if r.state == "Archived" && self.storage.archive_agent.is_none() {
            format!("Archive · {}", r.name)
        } else {
            r.name.clone()
        };
        let hint = format!(
            "{} · {} · {}\n{}",
            r.agent,
            r.name,
            if r.state == "Enabled" { "Disable in Library to delete" } else { r.state },
            collection::clean(&r.dir)
        );
        col()
            .id(("space-card", i))
            .w(px(width))
            .flex_none()
            .relative().items_center().pt(px(6.)).pb(px(9.))
            .child(skin::card(17., picked.then(accent)))
            .gap_1()
            .cursor_pointer()
            .child(
                frame.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(11.))
                        .border_2()
                        .border_color(rgb(DARK)),
                ),
            )
            .child(
                text(
                    fitted_label(
                        cx,
                        &polish::card_title(&title),
                        side - 10.,
                        13.,
                        FontWeight::BOLD,
                        false,
                    ),
                    13.,
                    if picked { accent() } else { WHITE },
                )
                .font_weight(FontWeight::BOLD)
                .truncate()
                .w(px(side - 10.)),
            )
            .hover(|d| d.opacity(0.87))
            .active(|d| d.opacity(0.7))
            .tooltip(move |_, cx| cx.new(|_| StorageTip(hint.clone())).into())
            .on_click(cx.listener(move |s, _, _, cx| {
                s.storage.toggle(i);
                cx.notify()
            }))
    }
    fn storage_gallery(&self, ids: Vec<usize>, width: f32, cx: &mut Context<Self>) -> AnyElement {
        if ids.is_empty() {
            return col()
                .flex_1()
                .items_center()
                .justify_center()
                .child(text(
                    if self.storage.archive_agent.is_some() && self.storage.query.is_empty() {
                        "No archived mods for this character"
                    } else {
                        "No matching mods"
                    },
                    16.,
                    DIM,
                ))
                .when(
                    self.storage.archive_agent.is_some() && self.storage.query.is_empty(),
                    |d| {
                        d.child(text(
                            "Open a mod in the library and choose Archive.",
                            13.,
                            DIM,
                        ))
                    },
                )
                .into_any_element();
        }
        let n = ((width + 12.) / 158.).floor().max(1.) as usize;
        let side = ((width + 12.) / n as f32).floor() - 12.;
        uniform_list(
            "storage-gallery",
            ids.len().div_ceil(n),
            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|j| {
                        let mut strip = row().items_start().gap(px(12.)).h(px(side + 35.));
                        for &i in &ids[j * n..((j + 1) * n).min(ids.len())] {
                            strip = strip.child(s.motion.slide_row(
                                format!("space-{}", s.storage.rows[i].dir.display()),
                                j as f32 * (side + 35.),
                                s.storage_card(i, side, cx),
                            ))
                        }
                        strip
                    })
                    .collect()
            }),
        )
        .track_scroll(self.storage.scroll.clone())
        .min_h_0()
        .flex_1()
        .w_full()
        .into_any_element()
    }
    fn storage_footer(&self, cx: &mut Context<Self>) -> Div {
        let st = &self.storage;
        let selected = st.selected.len();
        let count = format!("{selected} selected  ·  {}", disk(st.total()));
        let mut note = st.note.clone();
        let mut color = if st.issue { 0xffb488 } else { DIM };
        if selected > 0 {
            let hidden = selected.saturating_sub(
                st.view()
                    .iter()
                    .filter(|&&i| st.selected.contains(&st.rows[i].dir))
                    .count(),
            );
            note = if hidden > 0 {
                format!("{count} · {hidden} hidden")
            } else {
                count.clone()
            };
            color = accent()
        }
        let bar = row().h(px(54.)).gap_2().flex_none();
        let restore = !st.busy
            && selected == 1
            && st
                .view()
                .iter()
                .any(|&i| st.rows[i].state == "Archived" && st.selected.contains(&st.rows[i].dir));
        bar.child(text(note, 13., color).flex_1().truncate())
            .when(restore, |d| {
                d.child(
                    primary("restore-archive")
                        .child(icon("\u{e7a7}"))
                        .child("Restore")
                        .tooltip(|_, cx| {
                            cx.new(|_| polish::Tip("Move back to Library, disabled"))
                                .into()
                        })
                        .on_click(cx.listener(|s, _, _, cx| s.restore_archive(cx))),
                )
            })
            .when(selected > 0, |d| {
                d.child(
                    btn("clear-storage")
                        .child("Clear")
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.storage.selected.clear();
                            cx.notify()
                        })),
                )
            })
            .child(
                control("review", if selected > 0 { Face::Red } else { Face::Black })
                    .child(icon("\u{e74d}"))
                    .child("Delete")
                    .when(selected == 0, |d| d.opacity(0.42))
                    .when(selected > 0, |d| {
                        d.on_click(cx.listener(|s, _, _, cx| {
                            s.review_storage_removal(cx)
                        }))
                    }),
            )
    }
    pub(super) fn storage_view(&self, _height: f32, cx: &mut Context<Self>) -> AnyElement {
        let st = &self.storage;
        if let Some(view) = &st.deleted {
            return self.deleted_view(view, cx);
        }
        if let Some(view) = &st.duplicates {
            return self.duplicates_view(view, cx);
        }
        let total = st.rows.iter().map(|r| r.size).sum::<u64>();
        let pane = self.width - self.rail();
        let width = (self.layout_width() - 250.).max(1.);
        let header = row()
            .h(px(58.))
            .flex_none()
            .gap_2()
            .when(!st.deleting, |d| {
                d.child(
                    action("back-storage", "back", 0xff6021)
                        .child(if st.busy { "Stop" } else { "Back" })
                        .on_click(cx.listener(|s, _, _, cx| s.storage_back(cx))),
                )
            })
            .child(
                if let Some(agent) = st.archive_agent.as_ref() {
                    let name = fitted_label(
                        cx,
                        agent,
                        (width - 348.).clamp(110., 265.),
                        14.,
                        FontWeight::SEMIBOLD,
                        false,
                    );
                    col()
                        .child(text("Archive", 21., WHITE))
                        .child(text(name, 14., DIM).font_weight(FontWeight::SEMIBOLD))
                } else {
                    col().child(text("Storage", 21., WHITE))
                },
            )
            .when(!st.busy && (st.archive_agent.is_some() || pane > 785.), |d| {
                d.child(
                    text(
                        format!("{} {}  ·  {}", st.rows.len(), if st.rows.len() == 1 { "mod" } else { "mods" }, disk(total)),
                        13.,
                        DIM,
                    )
                    .truncate(),
                )
            })
            .child(div().flex_1())
            .when(!st.busy && st.archive_agent.is_none(), |d| {
                d.child(
                    btn("storage-duplicates")
                        .child(icon("\u{e8c8}").text_color(rgb(0x67ddff)))
                        .when(pane >= 465., |d| d.child("Duplicates"))
                        .tooltip(|_, cx| cx.new(|_| polish::Tip("Compare installed copies")).into())
                        .on_click(cx.listener(|s, _, _, cx| s.open_duplicates(cx)))
                )
                .child(action("storage-deleted", "trash", 0xff7357)
                    .when(pane >= 548., |d| d.child("Recently deleted"))
                    .when(pane < 548., |d| d.w(px(36.)).px_0())
                    .tooltip(|_, cx| cx.new(|_| polish::Tip("Recently deleted")).into())
                    .on_click(cx.listener(|s, _, _, cx| s.open_deleted(cx))))
            })
            .when(!st.busy, |d| {
                d.child(
                    action("scan", "reload", 0x00c5ff)
                        .when(pane >= 670., |d| d.child("Rescan"))
                        .when(pane < 670., |d| d.w(px(36.)).px_0())
                        .tooltip(|_, cx| cx.new(|_| polish::Tip("Rescan")).into())
                        .on_click(cx.listener(|s, _, _, cx| s.scan_storage(false, cx))),
                )
            });
        let body = col().size_full().px_4().child(header);
        if st.busy {
            return body
                .child(
                    col()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .child(text(st.note.clone(), 17., WHITE).max_w_full().truncate())
                        .child(text(
                            if st.deleting {
                                "Checking each folder before removal"
                            } else {
                                "Reading file sizes and folder contents"
                            },
                            13.,
                            DIM,
                        )),
                )
                .into_any_element();
        }
        let ids = st.view();
        body.child(self.storage_filters(cx).mb_2())
            .child(self.storage_gallery(ids, width, cx))
            .child(self.storage_footer(cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Result, Storage, delete_reviewed, fs, scan};
    #[test]
    fn character_archive_is_exact_and_search_cannot_widen_it() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("Mods");
        let archive = temp.path().join("Archive");
        for item in [
            root.join("Anby/Installed"),
            archive.join("101/Anby/DISABLED_One"),
            archive.join("102/anby/Two"),
            archive.join("103/Anby Soldier/Three"),
            archive.join("104/Belle/Anby"),
        ] {
            fs::create_dir_all(&item)?;
            fs::write(item.join("test.ini"), "test")?;
        }
        let (rows, skipped) = super::scan_for(&root, &archive, Some("Anby"));
        assert_eq!((rows.len(), skipped), (2, 0));
        assert!(rows.iter().all(|r| r.state == "Archived"));
        let mut st = Storage {
            rows,
            archive_agent: Some("Anby".into()),
            ..Default::default()
        };
        st.query = "One".into();
        assert_eq!(st.view().len(), 1);
        st.query.clear();
        st.toggle_visible();
        assert_eq!(st.selected.len(), 2);
        let one = st.rows.iter().find(|r| r.name == "One").unwrap();
        super::move_archive(&root, &archive, one)?;
        assert!(root.join("Anby/DISABLED_One/test.ini").is_file());
        assert_eq!(super::scan_for(&root, &archive, Some("Anby")).0.len(), 1);
        assert_eq!(scan(&root, &archive).0.len(), 5);
        Ok(())
    }
    #[test]
    fn archive_roundtrip_disables_and_never_replaces() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path().join("Mods");
        let archive = d.path().join("Archive");
        let original = root.join("Belle/Blue");
        fs::create_dir_all(&original)?;
        fs::write(original.join("mod.ini"), "saved")?;
        let source = super::inspect(&root, &original, false)?;
        assert!(super::move_archive(&root, &archive, &source).is_err());
        assert!(!archive.exists());
        let disabled = root.join("Belle/DISABLED_Blue");
        fs::rename(&original, &disabled)?;
        let source = super::inspect(&root, &disabled, false)?;
        super::move_archive(&root, &archive, &source)?;
        let (rows, skip) = scan(&root, &archive);
        assert_eq!((rows.len(), skip), (1, 0));
        let item = &rows[0];
        assert_eq!(item.state, "Archived");
        assert!(!original.exists());
        fs::create_dir(&original)?;
        assert!(super::move_archive(&root, &archive, item).is_err());
        assert!(item.dir.is_dir());
        fs::remove_dir(&original)?;
        super::move_archive(&root, &archive, item)?;
        assert_eq!(fs::read_to_string(disabled.join("mod.ini"))?, "saved");
        // Repeat the exact cycle after re-enabling, including a stale old row.
        fs::rename(&disabled, &original)?;
        assert!(super::move_archive(&root, &archive, &source).is_err());
        let active = super::inspect(&root, &original, false)?;
        assert!(super::move_archive(&root, &archive, &active).is_err());
        fs::rename(&original, &disabled)?;
        super::move_archive(&root, &archive, &super::inspect(&root, &disabled, false)?)?;
        let (rows, _) = scan(&root, &archive);
        super::move_archive(&root, &archive, &rows[0])?;
        assert_eq!(fs::read_to_string(disabled.join("mod.ini"))?, "saved");
        let previous = super::inspect(&root, &disabled, false)?;
        fs::write(disabled.join("mod.ini"), "changed")?;
        assert!(super::move_archive(&root, &archive, &previous).is_err());
        assert!(disabled.exists());
        Ok(())
    }
    #[test]
    fn library_deletion_is_permanent_and_rejects_stale_batches() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path().join("Mods");
        let paths = [
            root.join("Belle/DISABLED_Blue"),
            root.join("Belle/DISABLED_Orange"),
            root.join("Wise/DISABLED_Keep"),
        ];
        for p in &paths {
            fs::create_dir_all(p)?;
            fs::write(p.join("outfit.ini"), "original")?;
        }
        let selected = super::review(&root, &paths[..2])?;
        fs::write(paths[1].join("outfit.ini"), "replacement")?;
        assert!(super::delete_selection(&root, &selected).is_err());
        assert!(paths.iter().all(|p| p.exists()));
        let selected = super::review(&root, &paths[..2])?;
        assert_eq!(super::delete_selection(&root, &selected)?, (2, 0));
        assert!(!paths[0].exists() && !paths[1].exists() && paths[2].is_dir());
        assert!(!d.path().join("Archive").exists());
        assert!(super::review(&root, &[root.join("Wise")]).is_err());
        assert_eq!(
            super::delete_selection(&root, &super::review(&root, &paths[2..])?)?,
            (1, 0)
        );
        assert!(!paths[2].exists());
        Ok(())
    }
    #[test]
    fn enabled_mod_blocks_archive_direct_delete_and_the_entire_batch() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().join("Mods");
        let archive = t.path().join("Archive");
        let disabled = root.join("Belle/DISABLED_Off");
        let enabled = root.join("Belle/On");
        let paths = [disabled.clone(), enabled.clone()];
        for p in &paths {
            fs::create_dir_all(p)?;
            fs::write(p.join("outfit.ini"), "original")?;
        }
        let inactive = super::inspect(&root, &disabled, false)?;
        let active = super::inspect(&root, &enabled, false)?;
        assert!(super::review(&root, &paths).is_err());
        assert!(super::move_archive(&root, &archive, &active).is_err());
        assert!(delete_reviewed(&root, &active).is_err());
        let mut stale = active.clone();
        stale.state = "Disabled";
        assert!(delete_reviewed(&root, &stale).is_err());
        assert!(super::delete_selection(&root,&[inactive.clone(),stale]).is_err());
        let mut st = Storage{rows:vec![inactive,active],..Default::default()};
        st.toggle(1);
        assert!(st.selected.is_empty());
        st.toggle_visible();
        assert_eq!(st.selected.len(),1);
        assert!(st.selected.contains(&disabled));
        for p in paths { assert_eq!(fs::read_to_string(p.join("outfit.ini"))?, "original"); }
        Ok(())
    }
    #[test]
    fn skipping_confirmation_still_waits_for_a_reload_receipt() {
        let mut d = super::Deletion{skip:true,reload_required:true,..Default::default()};
        assert!(!d.ready());
        d.reload_confirmed = true;
        assert!(d.ready());
        d.start(std::iter::empty());
        assert!(!d.reload_confirmed && !d.skip && !d.reload_required);
    }
    #[test]
    fn filtered_selection_keeps_hidden_mods_in_review() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().join("Mods");
        let archive = t.path().join("Archive");
        for (dir, bytes) in [
            (root.join("Anby/DISABLED_One"), 50),
            (root.join("Belle/DISABLED_Two"), 20),
            (archive.join("123/Anby/Three"), 10),
        ] {
            fs::create_dir_all(&dir)?;
            fs::write(dir.join("mod.ini"), vec![0; bytes])?;
        }
        let (rows, skipped) = scan(&root, &archive);
        assert_eq!(skipped, 0);
        let mut st = Storage {
            rows,
            ..Default::default()
        };
        st.query = "anby".into();
        st.toggle_visible();
        assert_eq!(st.selected.len(), 2);
        assert_eq!(st.total(), 60);
        st.filter = 3;
        assert_eq!(st.visible().len(), 1);
        st.confirm = true;
        assert_eq!(st.visible().len(), 2);
        st.confirm = false;
        st.toggle_visible();
        assert_eq!(st.total(), 50);
        Ok(())
    }
    #[test]
    fn gallery_clicks_are_additive_and_review_is_read_only() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().join("Mods");
        for name in ["A/DISABLED_Big", "B/DISABLED_Small"] {
            let d = root.join(name);
            fs::create_dir_all(&d)?;
            fs::write(d.join("test.ini"), [0; 6])?;
        }
        let (rows, _) = scan(&root, &t.path().join("Archive"));
        let mut st = Storage {
            rows,
            ..Default::default()
        };
        st.toggle(0);
        st.toggle(1);
        assert_eq!(st.total(), 12);
        st.toggle(0);
        assert_eq!(st.total(), 6);
        st.confirm = true;
        st.toggle(1);
        assert_eq!(st.visible(), vec![1]);
        Ok(())
    }
    #[test]
    fn safe_selection() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().join("Mods");
        let archive = t.path().join("Archive");
        for (name, size) in [("A/Big", 60), ("B/DISABLED_Small", 10), ("B/Other", 25)] {
            let dir = root.join(name);
            fs::create_dir_all(&dir)?;
            fs::write(dir.join("mod.ini"), vec![0; size])?
        }
        let (rows, _) = scan(&root, &archive);
        let mut st = Storage {
            rows,
            ..Default::default()
        };
        assert_eq!(st.rows[st.view()[0]].size, 60);
        st.filter = 2;
        assert_eq!(st.view().len(), 1);
        let small = &st.rows[st.view()[0]];
        assert!(delete_reviewed(&archive, small).is_err());
        delete_reviewed(&root, small)?;
        let other = st.rows.iter().find(|r| r.name == "Other").unwrap();
        fs::write(other.dir.join("new.txt"), b"new")?;
        assert!(delete_reviewed(&root, other).is_err());
        assert!(root.join("A/Big").exists());
        Ok(())
    }
}
