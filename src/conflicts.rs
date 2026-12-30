#[path = "conflict_resolution.rs"]
mod resolution;
pub(crate) use resolution::{ConflictPlan, resolve_active_conflicts};
use super::*;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

#[derive(Default)]
struct Hooks {
    // ID + affected binding + optional index constraints.
    targets: HashMap<(String, String), Vec<(Option<u64>, Option<u64>)>>,
    keys: BTreeSet<String>,
}
impl Hooks {
    fn add(&mut self, data: &[u8]) {
        let all = sections(data);
        let commands = all
            .iter()
            .filter(|x| x.name.starts_with("commandlist"))
            .map(|x| (x.name.as_str(), x))
            .collect::<HashMap<_, _>>();
        for s in &all {
            if s.name.starts_with("key") {
                for (k, v, _) in &s.fields {
                    if k != "key" && k != "back" {
                        continue;
                    }
                    let mut parts = v.split_ascii_whitespace().collect::<Vec<_>>();
                    if parts.is_empty() || v.contains("button") {
                        continue;
                    }
                    parts.sort_unstable();
                    self.keys.insert(parts.join(" "));
                }
            }
            if !s.is_override() {
                continue;
            }
            let id = s.value("hash");
            if !matches!(id.len(), 8 | 16) || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            let scope = (
                s.value("match_first_index").parse().ok(),
                s.value("match_index_count").parse().ok(),
            );
            // An invalid or duplicate constraint is not a wildcard.
            if (s.has("match_first_index") && scope.0.is_none())
                || (s.has("match_index_count") && scope.1.is_none())
            {
                continue;
            }
            let linked = s
                .fields
                .iter()
                .filter(|(k, _, _)| k == "run")
                .filter_map(|(_, v, _)| commands.get(v.as_str()))
                .flat_map(|cmd| cmd.fields.iter());
            for (k, v, _) in s.fields.iter().chain(linked) {
                let kind = match k.as_str() {
                    "ib" | "drawindexed" => "indexed mesh",
                    "vb0" => "positions",
                    "vb1" => "UVs",
                    "vb2" => "skinning",
                    "this" => "texture",
                    "handling" if v == "skip" => "skip",
                    _ => continue,
                };
                self.targets
                    .entry((id.to_owned(), kind.to_owned()))
                    .or_default()
                    .push(scope);
            }
        }
    }
    // Smart switching compares the intended outfit even before Repair runs.
    // Keep diagnostics and automatic conflict resolution on actual live IDs.
    fn for_switch(mut self) -> Self {
        let mut aliases = Vec::new();
        for ((id, kind), scopes) in &self.targets {
            if kind != "indexed mesh" {
                continue;
            }
            let Some((old, current)) = draws::switch_alias(id) else {
                continue;
            };
            for (&(start, count), &(new_start, new_count)) in
                old.parts.iter().zip(&current.parts)
            {
                if scopes.iter().any(|&(first, n)| {
                    first.is_none_or(|i| i == start as u64)
                        && n.is_none_or(|v| v == count as u64)
                }) {
                    aliases.push((current.ib, (Some(new_start as u64), Some(new_count as u64))));
                }
            }
        }
        for (id, scope) in aliases {
            self.targets
                .entry((id.to_owned(), "indexed mesh".to_owned()))
                .or_default()
                .push(scope);
        }
        self
    }
    fn overlaps(&self, other: &Self) -> BTreeSet<String> {
        self.targets
            .iter()
            .filter_map(|(k, a)| {
                let b = other.targets.get(k)?;
                let intersects = a.iter().any(|(i, n)| {
                    b.iter().any(|(j, m)| {
                        (i.is_none() || j.is_none() || i == j)
                            && (n.is_none() || m.is_none() || n == m)
                    })
                });
                intersects.then(|| format!("{} {}", k.0, k.1))
            })
            .collect()
    }
}
// Bulk repair runs synchronously on one dedicated worker. This scope holds
// parsed signatures only while that worker runs. Individual repairs, smart
// switching and the active-conflicts panel always use their own fresh views.
thread_local! {
    static BATCH: RefCell<Option<Index>> = const { RefCell::new(None) };
}

pub(crate) fn with_conflict_index<T>(run: impl FnOnce() -> T) -> T {
    struct Reset(Option<Index>);
    impl Drop for Reset {
        fn drop(&mut self) {
            BATCH.replace(self.0.take());
        }
    }
    let _reset = Reset(BATCH.replace(Some(Index::default())));
    run()
}

fn disabled(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy()
        .to_ascii_lowercase()
        .starts_with("disabled")
}

#[derive(Default)]
struct Index {
    base: PathBuf,
    loaded: Option<Instant>,
    previous: Option<PathBuf>,
    files: BTreeMap<PathBuf, Hooks>,
    missed: Vec<PathBuf>,
    #[cfg(test)]
    reads: usize,
}

impl Index {
    // Limit how long an edit from another program can be missed. Repair
    // writes happen *after* scan(), so re-read the previous enabled folder
    // immediately. Never publish planned changes that might have failed.
    fn prepare(&mut self, base: &Path, root: &Path, enabled: bool) {
        if self.base != base
            || self
                .loaded
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(2))
        {
            self.base = base.to_owned();
            self.files.clear();
            self.missed.clear();
            self.read(base, root);
            self.loaded = Some(Instant::now());
        } else if let Some(prev) = self.previous.take() {
            self.files.retain(|p, _| !p.starts_with(&prev));
            self.missed.retain(|p| !p.starts_with(&prev));
            if prev != root && prev.is_dir() {
                self.read(&prev, root);
            }
        }
        self.previous = enabled.then(|| root.to_owned());
    }

    fn read(&mut self, dir: &Path, root: &Path) {
        for e in WalkDir::new(dir)
            .follow_root_links(false)
            .into_iter()
            .filter_entry(|e| e.depth() == 0 || (e.path() != root && !disabled(e.file_name())))
        {
            let entry = match e {
                Ok(e) => e,
                Err(err) => {
                    self.missed.push(err.path().unwrap_or(dir).to_owned());
                    continue;
                }
            };
            if !entry.file_type().is_file()
                || !entry
                    .path()
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("ini"))
            {
                continue;
            }
            let Ok(path) = entry.path().canonicalize() else {
                self.missed.push(entry.into_path());
                continue;
            };
            if !path.starts_with(&self.base) || path.starts_with(root) {
                continue;
            }
            if !entry.metadata().is_ok_and(|m| m.len() <= 16 * 1024 * 1024) {
                self.missed.push(path);
                continue;
            }
            let Ok(data) = fs::read(&path) else {
                self.missed.push(path);
                continue;
            };
            #[cfg(test)]
            {
                self.reads += 1;
            }
            let mut hooks = Hooks::default();
            hooks.add(&data);
            self.files.insert(path, hooks);
        }
    }
}

pub(super) fn scan(base: &Path, root: &Path, configs: &[(PathBuf, Vec<u8>)], report: &mut Report) {
    let Ok(base) = base.canonicalize() else {
        return;
    };
    let Ok(rel) = root.strip_prefix(&base) else {
        return;
    };
    if rel.components().count() != 2 {
        return;
    }
    let mut own = Hooks::default();
    for (_, data) in configs {
        own.add(data)
    }
    let enabled = !rel.iter().any(disabled);
    let mut inspected = 0;
    let mut findings = vec![];
    let (missed, batched) = BATCH.with_borrow_mut(|batch| {
        let batched = batch.is_some();
        let mut single = Index::default();
        let index = batch.as_mut().unwrap_or(&mut single);
        index.prepare(&base, root, enabled);
        let missed = index.missed.iter().filter(|p| !p.starts_with(root)).count();
        for (path, other) in &index.files {
            if path.starts_with(root) {
                continue;
            }
            inspected += 1;
            let target = path.strip_prefix(&base).unwrap();
            let hits = own.overlaps(other);
            if !hits.is_empty() {
                findings.push(format!(
                    "Shared overrides · {} · {}",
                    target.display(),
                    hits.into_iter().collect::<Vec<_>>().join(", ")
                ));
            }
            if target.components().next() == rel.components().next() {
                let keys = own
                    .keys
                    .intersection(&other.keys)
                    .map(|k| k.to_ascii_uppercase())
                    .collect::<Vec<_>>();
                if !keys.is_empty() {
                    findings.push(format!(
                        "Shared shortcuts · {} · {}",
                        target.display(),
                        keys.join(", ")
                    ));
                }
            }
        }
        (missed, batched)
    });
    let mode = if batched {
        " · Batch snapshot. Recheck after external edits."
    } else {
        ""
    };
    report
        .lines
        .push(format!("Compared with {inspected} other active INIs{mode}"));
    if missed > 0 {
        report.issue(format!("Could not compare {missed} files or folders."))
    }
    if !findings.is_empty() && !enabled {
        report
            .lines
            .push("Outfit off · These overlaps only apply if both mods are enabled.".into());
        for finding in findings {
            report.lines.push(format!("On activation   {finding}"));
        }
    } else if !findings.is_empty() {
        report.lines.push("Possible conflicts · Conditions can keep shared overrides separate. Test one outfit at a time with F10 and switch away and back.".into());
        for finding in findings {
            report.issue(finding);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(base: &Path, rel: &str, hash: &str) -> Result<PathBuf> {
        let dir = base.join(rel);
        fs::create_dir_all(&dir)?;
        let p = dir.join("sample.ini");
        fs::write(
            &p,
            format!("[TextureOverrideA]\nhash={hash}\nib=ResourceA\n[KeyHair]\nkey=ctrl H\n"),
        )?;
        Ok(p.canonicalize()?)
    }

    fn report(base: &Path, ini: &Path, config: &[u8]) -> Report {
        let mut r = Report::default();
        scan(
            base,
            ini.parent().unwrap(),
            &[(ini.to_path_buf(), config.to_vec())],
            &mut r,
        );
        r
    }

    #[test]
    fn batch_matches_fresh_scan_with_linear_file_reads() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let base = dir.path();
        let mut active = vec![];
        for i in 0..24 {
            active.push(file(
                base,
                &format!("Agent{}/Outfit{i}", i % 4),
                &format!("{:08x}", i % 8),
            )?);
        }
        let mut all = active.clone();
        all.push(file(base, "Agent1/DISABLED_Spare", "00000001")?);
        all.push(file(base, "DISABLED_Agent1/Spare", "00000001")?);
        file(base, "Agent1/Outfit1/disabled_pack", "00000001")?;
        let expected = all
            .iter()
            .map(|p| -> Result<_> {
                let ini = fs::read(p)?;
                let r = report(base, p, &ini);
                Ok((ini, r))
            })
            .collect::<Result<Vec<_>>>()?;
        with_conflict_index(|| {
            for (p, (bytes, fresh)) in all.iter().zip(&expected) {
                // Keep this test independent of scheduler stalls. Expiration
                // has its own test below.
                BATCH.with_borrow_mut(|batch| {
                    let index = batch.as_mut().unwrap();
                    if index.loaded.is_some() {
                        index.loaded = Some(Instant::now());
                    }
                });
                let r = report(base, p, bytes);
                assert_eq!(r.issues, fresh.issues);
                assert_eq!(r.lines[0].split(" · ").next().unwrap(), fresh.lines[0]);
                assert_eq!(r.lines[1..], fresh.lines[1..]);
                if p.to_string_lossy().contains("DISABLED_") {
                    assert_eq!(r.issues, 0);
                    assert!(r.lines.iter().any(|l| l.starts_with("On activation")));
                }
            }
            // First scan omitted one active outfit. Every active root
            // was then revisited exactly once after its repair.
            BATCH.with_borrow(|batch| {
                assert_eq!(batch.as_ref().unwrap().reads, 2 * active.len() - 1)
            });
        });
        assert!(BATCH.with_borrow(Option::is_none));
        Ok(())
    }

    #[test]
    fn subsequent_repairs_observe_only_published_edits() -> Result<()> {
        let d = tempfile::tempdir()?;
        let base = d.path();
        let a = file(base, "A/First", "aaaaaaaa")?;
        let b = file(base, "B/Second", "bbbbbbbb")?;
        let before = fs::read(&a)?;
        let after = fs::read(&b)?;
        with_conflict_index(|| -> Result<()> {
            // The first pass plans an edit but its write fails.
            assert_eq!(report(base, &a, &after).issues, 1);
            assert_eq!(report(base, &b, &after).issues, 0);
            // The next pass successfully commits that same edit.
            assert_eq!(report(base, &a, &after).issues, 1);
            fs::write(&a, &after)?;
            assert_eq!(report(base, &b, &after).issues, 1);
            // Refresh expired external edits without sleeping in the test.
            fs::write(&a, &before)?;
            BATCH.with_borrow_mut(|batch| {
                batch.as_mut().unwrap().loaded = Some(Instant::now() - Duration::from_secs(3))
            });
            assert_eq!(report(base, &b, &after).issues, 0);
            Ok(())
        })?;
        // A single repair must never reuse the completed batch's view.
        fs::write(&a, &after)?;
        let result = report(base, &b, &after);
        assert_eq!(result.issues, 1);
        assert!(!result.lines[0].contains("snapshot"));
        Ok(())
    }

    #[test]
    fn cache_does_not_cross_libraries_threads_or_cancelled_batches() -> Result<()> {
        let d = tempfile::tempdir()?;
        let first = d.path().join("first");
        let second = d.path().join("second");
        let a = file(&first, "A/One", "aaaaaaaa")?;
        file(&first, "B/Another", "aaaaaaaa")?;
        let b = file(&second, "A/One", "aaaaaaaa")?;
        let ini = fs::read(&a)?;
        with_conflict_index(|| {
            assert_eq!(report(&first, &a, &ini).issues, 1);
            assert_eq!(report(&second, &b, &ini).issues, 0);
            assert!(
                std::thread::spawn(|| BATCH.with_borrow(Option::is_none))
                    .join()
                    .unwrap()
            );
        });
        let result = with_conflict_index(|| -> Result<()> {
            let _ = report(&first, &a, &ini);
            anyhow::bail!("cancelled")
        });
        assert!(result.is_err());
        assert!(BATCH.with_borrow(Option::is_none));
        Ok(())
    }

    #[test]
    fn distinguishes_index_ranges_and_disabled_mods() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path().join("Jane/One");
        fs::create_dir_all(&root)?;
        let ini=b"[TextureOverrideA]\nhash=abcdef12\nmatch_first_index=0\nib=ResourceA\n[KeyHair]\nkey=ctrl shift VK_UP";
        for (name, start) in [
            ("Jane/Two", 0),
            ("Jane/DISABLED_Three", 0),
            ("Other/Four", 100),
        ] {
            let p = d.path().join(name);
            fs::create_dir_all(&p)?;
            fs::write(
                p.join("test.ini"),
                format!(
                    "[TextureOverrideA]\nhash=ABCDEF12\nmatch_first_index={start}\nib=ResourceB\n[KeyHat]\nkey=shift ctrl VK_UP"
                ),
            )?;
        }
        let mut r = Report::default();
        scan(
            d.path(),
            &root.canonicalize()?,
            &[(root.join("main.ini"), ini.to_vec())],
            &mut r,
        );
        assert_eq!(r.issues, 2, "{:?}", r.lines);
        assert!(
            r.lines
                .iter()
                .filter(|l| l.starts_with("Note"))
                .all(|l| l.contains("Two"))
        );
        Ok(())
    }
}

// Smart switching uses mesh and texture bindings, never shared hotkeys alone.
fn hooks(dir: &Path) -> Result<Hooks> {
    let mut h = Hooks::default();
    for entry in WalkDir::new(dir).into_iter().filter_entry(|e| {
        e.depth() == 0
            || !e
                .file_name()
                .to_string_lossy()
                .to_ascii_lowercase()
                .starts_with("disabled")
    }) {
        let entry = entry?;
        if entry.file_type().is_file()
            && entry
                .path()
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("ini"))
        {
            ensure!(
                entry.metadata()?.len() <= 16 * 1024 * 1024,
                "INI exceeds the 16 MB conflict check limit"
            );
            h.add(&fs::read(entry.path())?);
        }
    }
    Ok(h)
}
// An unreadable mod must not suppress valid results from the rest of the library.
// Keep smart switching strict, since that operation changes enabled folders.
pub fn active_overlaps(paths: &[PathBuf]) -> (Vec<(usize, usize, String)>, usize) {
    let signatures = paths
        .iter()
        .enumerate()
        .filter_map(|(i, dir)| hooks(dir).ok().map(|h| (i, h)))
        .collect::<Vec<_>>();
    let mut out = vec![];
    for (pos, (i, a)) in signatures.iter().enumerate() {
        for (j, b) in &signatures[pos + 1..] {
            let overlaps = a.overlaps(b);
            if let Some(first) = overlaps.first() {
                out.push((
                    *i,
                    *j,
                    if overlaps.len() == 1 {
                        first.clone()
                    } else {
                        format!("{first} and {} more", overlaps.len() - 1)
                    },
                ));
            }
        }
    }
    (out, paths.len() - signatures.len())
}
pub(super) fn preview_conflicts(after:&[u8], others:&[(String,PathBuf)])->Result<Vec<String>>{
    let mut candidate=Hooks::default();
    candidate.add(after);
    let mut conflicts=vec![];
    for (name,path) in others {
        if !candidate.overlaps(&hooks(path)?).is_empty(){conflicts.push(name.clone())}
    }
    Ok(conflicts)
}
pub fn conflicting(target: &Path, others: Vec<(usize, PathBuf)>) -> Result<Vec<usize>> {
    if others.is_empty() {
        return Ok(vec![]);
    }
    let wanted = hooks(target)?.for_switch();
    let mut ids = vec![];
    for (i, p) in others {
        let other = hooks(&p)?.for_switch();
        if !wanted.overlaps(&other).is_empty() {
            ids.push(i)
        }
    }
    Ok(ids)
}

#[cfg(test)]
mod smart_cases {
    use super::Hooks;
    #[test]
    fn smart_switch_matches_recipe_parts_across_characters() {
        let binding = |id: &str, (start, count): (usize, usize)| {
            let mut h = Hooks::default();
            h.add(format!(
                "[TextureOverrideExample]\nhash={id}\nmatch_first_index={start}\nmatch_index_count={count}\nib=ResourcePart"
            ).as_bytes());
            h.for_switch()
        };
        let mut tested = 0;
        for alias in super::recipes::PACK.aliases.iter().filter(|a| a.role == "ib") {
            let (old, now) = super::draws::switch_alias(&alias.old).expect(&alias.profile);
            assert_eq!(now.label, alias.profile);
            for (i, &from) in old.parts.iter().enumerate() {
                let older = binding(old.ib, from);
                for (j, &to) in now.parts.iter().enumerate() {
                    let newer = binding(now.ib, to);
                    assert_eq!(!older.overlaps(&newer).is_empty(), i == j, "{}", now.label);
                }
            }
            tested += 1;
        }
        assert!(tested >= 32);
    }

    #[test]
    fn smart_switch_tracks_jane_across_game_versions_in_both_directions() -> anyhow::Result<()> {
        let d = tempfile::tempdir()?;
        let old = d.path().join("DISABLED_Alice");
        let merged = d.path().join("Jacketless");
        let current = d.path().join("John");
        for dir in [&old, &merged, &current] {
            std::fs::create_dir(dir)?;
        }
        std::fs::write(old.join("a.ini"), b"[TextureOverrideBodyA]\nhash=e2c0144e\nmatch_first_index=0\nib=ResourceA")?;
        std::fs::write(merged.join("b.ini"), b"[TextureOverrideBodyA]\nhash=e2c0144e\nrun=CommandListBody\n[CommandListBody]\nib=ResourceB")?;
        std::fs::write(current.join("c.ini"), b"[TextureOverrideBodyA]\nhash=ba4255a5\nmatch_first_index=0\nmatch_index_count=40842\ndrawindexed=auto")?;
        assert_eq!(
            super::conflicting(&current, vec![(1, old.clone()), (2, merged)])?,
            vec![1, 2]
        );
        assert_eq!(super::conflicting(&old, vec![(3, current.clone())])?, vec![3]);
        assert!(super::active_overlaps(&[old, current]).0.is_empty());
        Ok(())
    }

    #[test]
    fn smart_switch_preserves_draw_boundaries_and_ignores_non_mesh_hooks() {
        let signature = |s: &str| {
            let mut h = Hooks::default();
            h.add(format!("[TextureOverridePart]\n{s}").as_bytes());
            h.for_switch()
        };
        let modern = signature("hash=3275b812\nmatch_first_index=16986\nmatch_index_count=1572\nib=New");
        let old = signature("hash=7b16a708\nmatch_first_index=33780\nmatch_index_count=1626\nib=Old");
        assert!(!old.overlaps(&modern).is_empty());
        for other in [
            "hash=7b16a708\nmatch_first_index=0\nib=A",
            "hash=7b16a708\nmatch_first_index=33780\nmatch_index_count=42\nib=B",
            "hash=7b16a708\nmatch_first_index=33780\nthis=Texture",
            "hash=e2c0144e\nmatch_first_index=0\nib=Body",
            "hash=7b16a708\nmatch_first_index=invalid\nib=Part",
        ] {
            assert!(signature(other).overlaps(&modern).is_empty());
        }
    }

    #[test]
    fn merged_draw_conflicts_but_hotkey_or_other_part_does_not() {
        let mut a = Hooks::default();
        a.add(b"[KeyA]\nkey = 1\n[TextureOverrideBodyA]\nhash=aaaaaaaa\nmatch_first_index=0\nrun=CommandListDress\n[CommandListDress]\nib=ResourceA");
        let mut b = Hooks::default();
        b.add(b"[KeyB]\nkey=1\n[TextureOverrideAccessory]\nhash=aaaaaaaa\nmatch_first_index=200\nib=ResourceB");
        assert!(a.overlaps(&b).is_empty());
        b.add(b"[TextureOverrideBody]\nhash=aaaaaaaa\nmatch_first_index=0\ndrawindexed=auto");
        assert!(!a.overlaps(&b).is_empty());
    }

    #[test]
    fn active_overlap_only_counts_enabled_matching_parts() -> anyhow::Result<()> {
        let d = tempfile::tempdir()?;
        let dirs = ["a", "b", "c"].map(|n| d.path().join(n));
        let ini = b"[TextureOverrideBody]\nhash=abcdef12\nmatch_first_index=0\nib=ResourceA";
        for dir in &dirs {
            std::fs::create_dir(dir)?;
        }
        std::fs::write(dirs[0].join("a.ini"), ini)?;
        std::fs::write(dirs[1].join("b.ini"), ini)?;
        std::fs::write(dirs[2].join("DISABLED_a.ini"), ini)?;
        std::fs::write(
            dirs[2].join("c.ini"),
            b"[TextureOverrideBody]\nhash=abcdef12\nmatch_first_index=231\nib=ResourceC",
        )?;
        let (pairs, skipped) = super::active_overlaps(&dirs);
        assert_eq!(skipped, 0);
        assert_eq!(pairs.len(), 1);
        assert_eq!((pairs[0].0, pairs[0].1), (0, 1));
        let [a, b, c] = dirs;
        let (pairs, skipped) = super::active_overlaps(&[a, d.path().join("gone"), b, c]);
        assert_eq!(skipped, 1);
        assert_eq!((pairs[0].0, pairs[0].1), (0, 2));
        Ok(())
    }
}
