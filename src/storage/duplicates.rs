//! Exact installed copies are compared inside one character only. A matching
//! size is a cheap candidate filter, never sufficient to delete a folder.
use super::*;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::Read,
    os::windows::ffi::OsStrExt,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

type Fingerprint = [u8; 32];

#[derive(Default)]
pub(super) struct View {
    previous_query: String,
    previous_selection: HashSet<PathBuf>,
    _cancel: CancelScan,
    rows: Vec<CopyRow>,
    skipped: usize,
    scroll: UniformListScrollHandle,
}

#[derive(Default)]
struct CancelScan(Arc<AtomicBool>);
impl Drop for CancelScan {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

struct CopyRow {
    index: usize,
    group: usize,
    guard: Option<Guard>,
    label: &'static str,
}

#[derive(Clone)]
pub(super) struct Guard {
    keep: Entry,
    digest: Fingerprint,
}

impl View {
    pub(super) fn choices(&self, rows: &[Entry]) -> HashMap<PathBuf, Guard> {
        self.rows
            .iter()
            .filter_map(|r| Some((rows[r.index].dir.clone(), r.guard.clone()?)))
            .collect()
    }
    pub(super) fn keepers(&self, rows: &[Entry], selected: &HashSet<PathBuf>) -> Vec<PathBuf> {
        self.rows
            .iter()
            .filter(|r| selected.contains(&rows[r.index].dir))
            .filter_map(|r| Some(r.guard.as_ref()?.keep.dir.clone()))
            .collect()
    }
    pub(super) fn indices(&self) -> Vec<usize> {
        self.rows.iter().map(|r| r.index).collect()
    }
    pub(super) fn toggle_extras(&self, rows: &[Entry], selected: &mut HashSet<PathBuf>) {
        let eligible = self
            .rows
            .iter()
            .filter(|r| r.guard.is_some() && rows[r.index].state == "Disabled")
            .map(|r| &rows[r.index].dir);
        if eligible.clone().all(|p| selected.contains(p)) {
            selected.clear();
        } else {
            selected.extend(eligible.cloned());
        }
    }
}

fn protected(settings: &collection::Settings, dir: &Path) -> bool {
    let key = collection::key(dir);
    settings.wardrobe.saved(&key) || settings.disabled_setup.is_some()
        || settings.favorites.contains(&key)
        || settings.names.contains_key(&key)
        || settings.covers.contains_key(&key)
        || settings
            .presets
            .iter()
            .any(|p| p.enabled.contains(&key) || p.looks.contains_key(&key))
        || settings
            .mod_folders
            .iter()
            .any(|f| f.members.contains(&key))
}

// Every relative path, file boundary and byte matters, including edited
// shortcuts, backups, user files, artwork and hidden configuration. Ignore
// only the download timestamp in a recognized installation receipt.
fn fingerprint(base: &Path, e: &Entry, stop: &AtomicBool) -> Result<Fingerprint> {
    let fresh = inspect(base, &e.dir, false)?;
    ensure!(
        fresh.stamp == e.stamp && fresh.size == e.size,
        "Folder changed"
    );
    let mut sha = Sha256::new();
    let mut buf = vec![0u8; 128 * 1024];
    let mut has_ini = false;
    for item in WalkDir::new(&e.dir).follow_links(false).sort_by_file_name() {
        ensure!(!stop.load(Ordering::Relaxed), "Scan stopped");
        let p = item?.into_path();
        let meta = p.symlink_metadata()?;
        ensure!(meta.file_attributes() & 0x400 == 0, "Linked file");
        let rel = p.strip_prefix(&e.dir)?;
        let name: Vec<_> = rel
            .as_os_str()
            .encode_wide()
            .flat_map(u16::to_le_bytes)
            .collect();
        sha.update((name.len() as u64).to_le_bytes());
        sha.update(name);
        sha.update([u8::from(meta.is_dir())]);
        if meta.is_dir() {
            continue;
        }
        ensure!(meta.is_file(), "Unsupported entry");
        has_ini |= meta.len() > 0 && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ini"));
        if rel == Path::new(".modmanager.json") && meta.len() < 1_048_576 {
            let mut receipt: serde_json::Value = serde_json::from_slice(&fs::read(&p)?)?;
            if let Some(source) = receipt.get_mut("source").and_then(|v| v.as_object_mut())
                && source
                    .get("fileId")
                    .and_then(|v| v.as_u64())
                    .is_some_and(|n| n != 0)
            {
                source.remove("installedAt");
            }
            let bytes = serde_json::to_vec(&receipt)?;
            sha.update((bytes.len() as u64).to_le_bytes());
            sha.update(bytes);
            continue;
        }
        let mut file = fs::File::open(p)?;
        sha.update(meta.len().to_le_bytes());
        let mut read = 0u64;
        loop {
            ensure!(!stop.load(Ordering::Relaxed), "Scan stopped");
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            sha.update(&buf[..n]);
            read += n as u64;
        }
        ensure!(read == meta.len(), "File changed");
    }
    ensure!(
        has_ini && inspect(base, &e.dir, false)?.stamp == e.stamp,
        "No stable mod files"
    );
    Ok(sha.finalize().into())
}

fn find(
    base: &Path,
    rows: &[Entry],
    settings: &collection::Settings,
    stop: &AtomicBool,
) -> (Vec<CopyRow>, usize) {
    let mut candidates = HashMap::<_, Vec<usize>>::new();
    for (i, e) in rows.iter().enumerate() {
        if e.state == "Archived" || e.size == 0 {
            continue;
        }
        let receipt = e
            .dir
            .join(".modmanager.json")
            .symlink_metadata()
            .map_or(0, |m| m.len());
        candidates
            .entry((e.dir.parent(), e.size.saturating_sub(receipt)))
            .or_default()
            .push(i);
    }
    let mut groups = vec![];
    let mut skipped = 0;
    for ids in candidates.values().filter(|v| v.len() > 1) {
        let mut exact = HashMap::<_, Vec<usize>>::new();
        for &i in ids {
            if stop.load(Ordering::Relaxed) {
                return (vec![], 0);
            }
            match fingerprint(base, &rows[i], stop) {
                Ok(hash) => exact.entry(hash).or_default().push(i),
                Err(_) => skipped += 1,
            }
        }
        for (hash, mut ids) in exact.into_iter().filter(|(_, v)| v.len() > 1) {
            ids.sort_by_key(|&i| {
                (
                    rows[i].state != "Enabled",
                    !protected(settings, &rows[i].dir),
                    &rows[i].dir,
                )
            });
            groups.push((hash, ids));
        }
    }
    groups.sort_by_key(|(_, ids)| (std::cmp::Reverse(rows[ids[0]].size), &rows[ids[0]].dir));
    let mut entries = vec![];
    for (number, (digest, ids)) in groups.into_iter().enumerate() {
        let keep = &rows[ids[0]];
        for index in ids {
            let entry = &rows[index];
            let label = if entry.dir == keep.dir {
                "Keep"
            } else if entry.state == "Enabled" {
                "Active"
            } else if protected(settings, &entry.dir) {
                "Saved"
            } else {
                ""
            };
            entries.push(CopyRow {
                index,
                group: number + 1,
                label,
                guard: label.is_empty().then(|| Guard {
                    keep: keep.clone(),
                    digest,
                }),
            });
        }
    }
    (entries, skipped)
}

// Re-read both trees at the last possible moment, even when timestamps or
// byte sizes appear unchanged. A missing or edited keeper cancels this pair.
pub(super) fn matches(base: &Path, extra: &Entry, guard: &Guard) -> bool {
    let stop = AtomicBool::new(false);
    guard.keep.dir != extra.dir
        && guard.keep.dir.parent() == extra.dir.parent()
        && fingerprint(base, extra, &stop).ok() == Some(guard.digest)
        && fingerprint(base, &guard.keep, &stop).ok() == Some(guard.digest)
}

impl Storage {
    pub(super) fn leave_duplicates(&mut self) {
        if let Some(mut view) = self.duplicates.take() {
            self.query = std::mem::take(&mut view.previous_query);
            self.selected = std::mem::take(&mut view.previous_selection);
            self.busy = false;
            self.generation = now();
        }
    }
}

impl Ui {
    pub(super) fn open_duplicates(&mut self, cx: &mut Context<Self>) {
        let st = &mut self.storage;
        if st.busy || st.confirm || st.archive_agent.is_some() || st.deleted.is_some() {
            return;
        }
        st.leave_duplicates();
        st.generation = now();
        let generation = st.generation;
        let rows = st.rows.clone();
        let settings = self.tools.settings.clone();
        let stop = Arc::new(AtomicBool::new(false));
        st.duplicates = Some(View {
            previous_query: std::mem::take(&mut st.query),
            previous_selection: std::mem::take(&mut st.selected),
            _cancel: CancelScan(stop.clone()),
            ..Default::default()
        });
        st.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (matches, skipped) = cx
                .background_executor()
                .spawn(async move { find(&root(), &rows, &settings, &stop) })
                .await;
            let _ = this.update(cx, |s, cx| {
                let st = &mut s.storage;
                if !st.open || st.generation != generation {
                    return;
                }
                let Some(view) = st.duplicates.as_mut() else {
                    return;
                };
                view.rows = matches;
                view.skipped = skipped;
                view.toggle_extras(&st.rows, &mut st.selected);
                st.busy = false;
                cx.notify()
            });
        })
        .detach();
    }

    fn copy_row(&self, rec: &CopyRow, cx: &mut Context<Self>) -> Stateful<Div> {
        let index = rec.index;
        let item = &self.storage.rows[index];
        let selected = self.storage.selected.contains(&item.dir);
        let tint = if selected { accent() } else { WHITE };
        let thumb = row()
            .size(px(52.))
            .relative()
            .flex_none()
            .rounded(px(11.))
            .bg(rgb(DARK))
            .overflow_hidden()
            .justify_center()
            .child(svg().path("shirt").size(px(23.)).text_color(rgb(DIM)))
            .when_some(item.cover.clone(), |d, cover| {
                d.child(
                    crate::covers::artwork(cover)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                )
                .child(cover_corners(11., DARK))
            });
        let name = item
            .dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let hint = format!("{} · {}\n{}", item.agent, item.name, item.dir.display());
        let title = format!("{}   ·   {}", item.agent, item.name);
        let removable = rec.guard.is_some();
        let control = if removable {
            row()
                .justify_center()
                .rounded_full()
                .size(px(25.))
                .border_2()
                .border_color(rgb(tint))
                .bg(rgb(if selected { accent() } else { DARK }))
                .when(selected, |d| {
                    d.text_color(rgb(DARK)).child(icon("\u{e73e}"))
                })
        } else {
            row().px_2().h(px(24.)).rounded_full().bg(rgb(DARK)).child(
                text(
                    rec.label,
                    13.,
                    if rec.label == "Keep" { 0x67ddff } else { DIM },
                )
                .font_weight(FontWeight::BOLD),
            )
        };
        row()
            .id(("dupe-row", index))
            .relative()
            .w_full()
            .h(px(72.))
            .gap_2()
            .px_3()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .my(px(2.))
                    .child(skin::card(16., selected.then(accent))),
            )
            .child(
                text(format!("#{}", rec.group), 13., DIM)
                    .font_weight(FontWeight::BOLD)
                    .flex_none(),
            )
            .child(thumb)
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(text(title, 16., tint).truncate())
                    .child(text(name, 12., DIM).truncate()),
            )
            .child(
                col()
                    .flex_none()
                    .items_end()
                    .child(text(disk(item.size), 13., WHITE).font_weight(FontWeight::BOLD))
                    .child(text(
                        item.state,
                        12.,
                        if item.state == "Enabled" {
                            accent()
                        } else {
                            DIM
                        },
                    )),
            )
            .child(row().w(px(65.)).flex_none().justify_center().child(control))
            .tooltip(move |_, cx| cx.new(|_| StorageTip(hint.clone())).into())
            .when(removable, |d| {
                d.cursor_pointer()
                    .hover(|d| d.opacity(0.85))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.storage.toggle(index);
                        cx.notify();
                    }))
            })
    }

    pub(super) fn duplicates_view(&self, v: &View, cx: &mut Context<Self>) -> AnyElement {
        let st = &self.storage;
        let count = v.rows.iter().filter(|r| r.guard.is_some()).count();
        let groups = v.rows.last().map_or(0, |row| row.group);
        let selected = st.selected.len();
        let header = row()
            .h(px(55.))
            .flex_none()
            .gap_2()
            .child(
                action("copies-back", "back", 0xff6021)
                    .child(if st.busy { "Stop" } else { "Back" })
                    .on_click(cx.listener(|s, _, _, cx| s.storage_back(cx))),
            )
            .child(text("Duplicates", 21., WHITE).flex_1().truncate())
            .when(!st.busy, |d| d.child(skin::number(groups)))
            .when(!st.busy && !v.rows.is_empty(), |d| {
                d.child(
                    btn("copies-toggle")
                        .child(if selected > 0 {
                            "Clear"
                        } else {
                            "Select disabled"
                        })
                        .on_click(cx.listener(|s, _, _, cx| {
                            let st = &mut s.storage;
                            if let Some(v) = &st.duplicates {
                                if st.selected.is_empty() {
                                    v.toggle_extras(&st.rows, &mut st.selected);
                                } else {
                                    st.selected.clear();
                                }
                            }
                            cx.notify()
                        })),
                )
            });
        let mut body = col().size_full().px_4().gap_2().child(header);
        if st.busy || v.rows.is_empty() {
            let (message, note) = if st.busy {
                (
                    "Checking matching files…",
                    "Comparing installed folders for each character",
                )
            } else if v.skipped > 0 {
                (
                    "No confirmed duplicates",
                    "Some folders changed or could not be read. Rescan Storage.",
                )
            } else {
                (
                    "No duplicates found",
                    "All checked folders are distinct. Archives are excluded.",
                )
            };
            return body
                .child(
                    col()
                        .flex_1()
                        .justify_center()
                        .items_center()
                        .gap_2()
                        .child(
                            icon("\u{e8c8}")
                                .text_size(px(30.))
                                .text_color(rgb(0x67ddff)),
                        )
                        .child(text(message, 18., WHITE))
                        .child(text(note, 13., DIM).max_w_full().truncate()),
                )
                .into_any_element();
        }
        let note = if self.tools.settings.disabled_setup.is_some() {
            "Restore your disabled library before cleaning up copies."
        } else if v.rows.iter().any(|r| r.label == "Saved") {
            "Saved copies belong to presets, folders, favorites or custom settings."
        } else {
            "Matching files share a number. One copy always stays."
        };
        let list = uniform_list(
            "duplicates",
            v.rows.len(),
            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|i| {
                        s.storage
                            .duplicates
                            .as_ref()?
                            .rows
                            .get(i)
                            .map(|r| s.copy_row(r, cx))
                    })
                    .collect()
            }),
        )
        .min_h_0()
        .w_full()
        .flex_1()
        .track_scroll(v.scroll.clone());
        body = body
            .child(
                row()
                    .gap_2()
                    .flex_none()
                    .child(skin::slashes(0x67ddff))
                    .child(text(note, 13., DIM).flex_1().truncate()),
            )
            .child(list);
        let summary = if selected > 0 {
            format!("{selected} selected   ·   {}", disk(st.total()))
        } else if count == 0 {
            "All matches are protected".to_string()
        } else {
            format!("{count} extra copies")
        };
        let footer = row()
            .flex_none()
            .h(px(48.))
            .gap_2()
            .child(
                text(summary, 14., if selected > 0 { accent() } else { DIM })
                    .flex_1()
                    .truncate(),
            )
            .when(v.skipped > 0, |d| {
                d.child(text(format!("{} skipped", v.skipped), 12., 0xffb488))
            })
            .when(selected > 0, |d| {
                d.child(
                    control("review-copies", Face::Red)
                        .child(icon("\u{e74d}"))
                        .child("Review deletion")
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.review_storage_removal(cx);
                        })),
                )
            });
        body.child(footer).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{AtomicBool, Entry, Result, Storage, View, collection, find, fs, inspect, matches};
    use std::{collections::HashSet, path::Path};

    fn package(root: &Path, path: &str, data: &str, stamp: u64) -> Result<Entry> {
        let dir = root.join(path);
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("mod.ini"), b"[Constants]\n")?;
        fs::write(dir.join("data.buf"), data)?;
        let receipt = serde_json::json!({"source":{"fileId":15,"installedAt":stamp}});
        fs::write(dir.join(".modmanager.json"), serde_json::to_vec(&receipt)?)?;
        inspect(root, &dir, false)
    }

    #[test]
    fn exact_copies_require_same_character_paths_and_bytes() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let mut rows = vec![
            package(root, "Belle/DISABLED_Extra", "aaa", 100)?,
            package(root, "Belle/Active", "aaa", 1)?,
            package(root, "Belle/Other", "aab", 1)?,
            package(root, "Wise/Another", "aaa", 1)?,
            package(root, "Belle/Rename", "aaa", 1)?,
        ];
        let dir = &rows[4].dir;
        fs::rename(dir.join("data.buf"), dir.join("same.buf"))?;
        rows[4] = inspect(root, dir, false)?;
        let mut archive = package(root, "Belle/Backup", "aaa", 1)?;
        archive.state = "Archived";
        rows.push(archive);
        let (found, skipped) = find(root, &rows, &Default::default(), &AtomicBool::new(false));
        assert_eq!(skipped, 0);
        let view = View {
            rows: found,
            ..Default::default()
        };
        assert_eq!(view.indices(), [1, 0]);
        let guards = view.choices(&rows);
        assert_eq!(guards.len(), 1);
        assert!(matches(root, &rows[0], &guards[&rows[0].dir]));
        assert!(
            find(root, &rows, &Default::default(), &AtomicBool::new(true))
                .0
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn protect_saved_folders_and_never_preselect_an_enabled_mod() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let rows = ["Belle/A", "Belle/B", "Belle/DISABLED_C", "Belle/DISABLED_D"]
            .iter()
            .map(|name| package(root, name, "abc", 1))
            .collect::<Result<Vec<_>>>()?;
        let mut prefs = collection::Settings::default();
        prefs.favorites.insert(collection::key(&rows[2].dir));
        let (found, _) = find(root, &rows, &prefs, &AtomicBool::new(false));
        let view = View {
            rows: found,
            ..Default::default()
        };
        let mut selection = HashSet::new();
        view.toggle_extras(&rows, &mut selection);
        assert_eq!(selection, HashSet::from([rows[3].dir.clone()]));
        assert_eq!(view.keepers(&rows, &selection), [rows[0].dir.clone()]);
        assert!(!view.choices(&rows).contains_key(&rows[2].dir));
        assert!(!view.choices(&rows).contains_key(&rows[1].dir));
        let mut st = Storage {
            rows,
            selected: selection,
            duplicates: Some(view),
            ..Default::default()
        };
        st.leave_duplicates();
        assert!(st.selected.is_empty() && st.duplicates.is_none());
        Ok(())
    }

    #[test]
    fn recheck_both_trees_even_with_refreshed_timestamps() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let keep = package(root, "Belle/One", "abc", 1)?;
        let extra = package(root, "Belle/DISABLED_Two", "abc", 1)?;
        let (found, _) = find(
            root,
            &[extra.clone(), keep.clone()],
            &Default::default(),
            &AtomicBool::new(false),
        );
        let mut guard = found[1].guard.clone().unwrap();
        assert!(matches(root, &extra, &guard));
        assert!(!matches(root, &keep, &guard));
        fs::write(extra.dir.join("data.buf"), "abd")?;
        assert!(!matches(root, &inspect(root, &extra.dir, false)?, &guard));
        fs::write(extra.dir.join("data.buf"), "abc")?;
        let original = inspect(root, &extra.dir, false)?;
        fs::write(keep.dir.join("data.buf"), "cba")?;
        guard.keep = inspect(root, &keep.dir, false)?;
        assert!(!matches(root, &original, &guard));
        fs::rename(&keep.dir, root.join("moved"))?;
        assert!(!matches(root, &original, &guard));
        Ok(())
    }
}
