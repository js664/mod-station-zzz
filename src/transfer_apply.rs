//! Apply a reviewed setup separately from the transfer queue. Existing
//! installations only receive matched key edits and the selected enable state.
use super::*;
use collection::Settings;
struct Edit {
    path: PathBuf,
    before: Vec<u8>,
    after: Vec<u8>,
}
struct Changes {
    before: Settings,
    next: Settings,
    edits: Vec<Edit>,
    moves: collection::Moves,
    matched: usize,
    checked: Option<usize>,
    edited: usize,
    unmatched: usize,
}
pub(super) struct Applied {
    pub settings: Settings,
    pub message: String,
    pub backup: PathBuf,
    pub changed: bool,
}
fn shortcut_edits(dir: &Path, shortcuts: &[Shortcut], changes: &mut Changes) -> Result<()> {
    let mut groups = BTreeMap::<String, Vec<&Shortcut>>::new();
    for k in shortcuts {
        groups.entry(k.ini.to_lowercase()).or_default().push(k);
    }
    for (_, keys) in groups {
        let Ok(path) = content_path(dir, &keys[0].ini, false) else {
            changes.unmatched += keys.len();
            continue;
        };
        if !path.try_exists()? {
            changes.unmatched += keys.len();
            continue;
        }
        ensure!(
            regular(&path)?.len() <= 32 * 1024 * 1024,
            "Existing INI too large to update safely"
        );
        let before = fs::read(&path)?;
        let mut binds = shortcut_rows(&path, &before)
            .into_iter()
            .map(|(s, b, n, v)| ((s, b, n), v))
            .collect::<BTreeMap<_, _>>();
        let mut replacements = Vec::new();
        for k in keys {
            let Some(b) = binds.remove(&(k.section.clone(), k.back, k.occurrence)) else {
                changes.unmatched += 1;
                continue;
            };
            if b.raw != k.value {
                replacements.push((b.start..b.end, &k.value));
            }
        }
        if !replacements.is_empty() {
            changes.edited += replacements.len();
            let mut after = before.clone();
            replacements.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
            for (range, value) in replacements {
                after.splice(range, value.bytes());
            }
            changes.edits.push(Edit {
                path,
                before,
                after,
            })
        }
    }
    Ok(())
}
fn merge_settings(
    current: &Settings,
    incoming: &Settings,
    links: &BTreeMap<String, String>,
    preferences: bool,
    activate: bool,
) -> Settings {
    let mut next = current.clone();
    if preferences {
        next.manual = incoming.manual;
        next.show_types = incoming.show_types;
        next.fold_characters = incoming.fold_characters;
        next.recent_characters = incoming.recent_characters;
        next.fold_favorites = incoming.fold_favorites;
        next.fold_folders = incoming.fold_folders;
        next.groups = crate::preferences::normalized(&incoming.groups, 3);
        next.navigation = crate::preferences::normalized(&incoming.navigation, 4);
        next.hide = incoming.hide;
        next.sidebar_px = incoming.sidebar_px;
        next.grid_px = incoming.grid_px;
        next.color = incoming.color;
        next.background = incoming.background;
        next.artwork = incoming.artwork.map(|a|a.min(40));
        next.controls = incoming.controls.clone();
        next.reduced_motion = incoming.reduced_motion;
        next.sound = incoming.sound;
        next.volume = incoming.volume.map(|v| v.min(100));
    }
    next.agents.extend(incoming.agents.iter().cloned());
    for (old, new) in links {
        if let Some(name) = incoming.names.get(old) {
            next.names.insert(new.clone(), name.clone());
        }
    }
    // A favorite can be absent while archived, or skipped in this import.
    // Keep its saved identity for when the folder reappears. A resolved
    // rename still maps exclusively to the destination key.
    for key in &incoming.favorites {
        if key
            .split_once('/')
            .is_some_and(|(agent, folder)| allowed_folder(agent) && allowed_folder(folder))
        {
            next.favorites.insert(links.get(key).unwrap_or(key).clone());
        }
    }
    crate::folders::merge(&mut next.mod_folders,&incoming.mod_folders,links);
    for (&id,name) in &incoming.following {
        if id>0 && !name.trim().is_empty() && name.len()<=256 {next.following.entry(id).or_insert_with(||name.clone());}
    }
    let mut bookmarked = next.bookmarks.iter().map(|b| b.id).collect::<BTreeSet<_>>();
    next.bookmarks.extend(
        incoming
            .bookmarks
            .iter()
            .filter(|b| b.id > 0 && bookmarked.insert(b.id))
            .cloned(),
    );
    for initial in &incoming.presets {
        let mut p = initial.clone();
        p.enabled = initial
            .enabled
            .iter()
            .map(|k| links.get(k).unwrap_or(k).clone())
            .collect();
        p.looks = initial
            .looks
            .iter()
            .map(|(k, v)| (links.get(k).unwrap_or(k).clone(), v.clone()))
            .collect();
        let base = p.name.clone();
        // Keep local presets. Identical imports are idempotent, including
        // repeated imports that already needed a disambiguated name.
        for n in 1.. {
            if let Some(existing) = next
                .presets
                .iter()
                .find(|q| q.agent == p.agent && q.name.eq_ignore_ascii_case(&p.name))
            {
                if existing.enabled == p.enabled
                    && existing.looks == p.looks
                    && existing.accent == p.accent
                {
                    p = existing.clone();
                    break;
                }
                let suffix = if n == 1 {
                    " (import)".into()
                } else {
                    format!(" (import {n})")
                };
                p.name = format!(
                    "{}{suffix}",
                    base.chars()
                        .take(48 - suffix.len())
                        .collect::<String>()
                        .trim_end()
                );
            } else {
                next.presets.push(p.clone());
                break;
            }
        }
        if activate && incoming.active_presets.uses(initial) {
            next.active_presets.select(&p);
        }
    }
    next.assign_colors();
    next
}
fn prepare(
    settings: Settings,
    batch: &Batch,
    info: &Package,
    zip: &mut Reader,
    paths: &BTreeMap<String, PathBuf>,
    data_dir: &Path,
    meter: &Meter,
) -> Result<Changes> {
    let sources = installed(paths);
    let reserved = info.manifest.reserved();
    let mut changes = Changes {
        before: settings.clone(),
        next: settings,
        edits: vec![],
        moves: vec![],
        matched: 0,
        checked: batch.shortcuts.then_some(0),
        edited: 0,
        unmatched: 0,
    };
    let mut links = BTreeMap::new();
    let mut used = BTreeSet::new();
    let mut custom = vec![];
    meter.start(info.manifest.members.len() as u64);
    for (i, m) in info.manifest.members.iter().enumerate() {
        meter.check()?;
        meter.add(1);
        if batch.failures.contains_key(&i) {
            continue;
        }
        let p = resolve(m, paths, &sources, &reserved)?
            .with_context(|| format!("{} is missing. Import again to restore it", m.title))?;
        let key = collection::key(p);
        ensure!(
            used.insert(key.clone()),
            "A mod matches twice · No settings applied"
        );
        links.insert(m.key(), key.clone());
        changes.matched += 1;
        if batch.activate && collection::active(p) != m.enabled {
            let to = collection::opposite(p)?;
            ensure!(!to.try_exists()?, "Both active and disabled copies exist");
            changes.moves.push((p.clone(), to));
        }
        if let Some(checked) = &mut changes.checked {
            *checked += m.shortcuts.len();
            shortcut_edits(p, &m.shortcuts, &mut changes)?;
        }
        if let Some(c) = &m.cover {
            let mut bytes = Vec::new();
            copy_data(
                zip,
                &format!("covers/{i}"),
                c,
                &mut bytes,
                &mut vec![0; 65536],
                |_| meter.check(),
            )?;
            let gif = image::guess_format(&bytes)? == image::ImageFormat::Gif;
            ensure!(gif == (c.path == "gif"), "Mismatched GIF cover format");
            if gif {
                crate::covers::validate_tile(&bytes)?;
            }
            let dim = image::ImageReader::new(std::io::Cursor::new(&bytes))
                .with_guessed_format()?
                .into_dimensions()?;
            ensure!(
                dim.0 as u64 * dim.1 as u64 <= 64_000_000,
                "Custom cover is too large"
            );
            custom.push((key, format!("import-{}.{}", c.sha256, c.path), bytes));
        }
    }
    ensure!(changes.matched > 0, "No matching mods to apply");
    changes.next = merge_settings(
        &changes.before,
        &info.manifest.settings,
        &links,
        batch.preferences,
        batch.activate,
    );
    if !custom.is_empty() {
        let dir = data_dir.join("Covers");
        fs::create_dir_all(&dir)?;
        ensure!(collection::real(&dir), "Linked Covers folder");
        for (k, name, bytes) in custom {
            let dest = dir.join(&name);
            if !dest.try_exists()? {
                library::atomic(&dest, &bytes)?;
            }
            changes.next.covers.insert(k, name);
        }
    }
    Ok(changes)
}
fn commit(
    changes: Changes,
    mods: &Path,
    data_dir: &Path,
    save: impl FnOnce(&Settings) -> Result<()>,
) -> Result<Applied> {
    let dir = data_dir.join("Backups").join(format!("Import-{}", now()));
    fs::create_dir_all(&dir)?;
    fs::write(
        dir.join("collection.json"),
        serde_json::to_vec_pretty(&changes.before)?,
    )?;
    fs::write(
        dir.join("moves.json"),
        serde_json::to_vec_pretty(&changes.moves)?,
    )?;
    for edit in &changes.edits {
        let path = dir.join("Mods").join(edit.path.strip_prefix(mods)?);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, &edit.before)?;
    }
    let mut applied = 0;
    let mut undo = vec![];
    let result = (|| -> Result<()> {
        for edit in &changes.edits {
            ensure!(
                fs::read(&edit.path)? == edit.before,
                "A shortcut changed during import"
            );
            library::atomic(&edit.path, &edit.after)?;
            applied += 1;
        }
        undo = collection::commit(&changes.moves)?;
        save(&changes.next)?;
        Ok(())
    })();
    if let Err(e) = result {
        let mut complete = collection::commit(&undo).is_ok();
        for edit in changes.edits[..applied].iter().rev() {
            complete &= fs::read(&edit.path).is_ok_and(|b| b == edit.after)
                && library::atomic(&edit.path, &edit.before).is_ok();
        }
        ensure!(
            complete,
            "Import interrupted. Check backups in {}",
            dir.display()
        );
        return Err(e.context("Settings could not be applied. Changes reverted"));
    }
    let mut keys = match changes.checked {
        None => "Existing shortcuts kept".to_owned(),
        Some(0) => "No shortcuts in these mods".to_owned(),
        Some(total) => {
            let matched = total.saturating_sub(changes.unmatched);
            let name = counted(matched, "shortcut");
            if changes.edited == 0 {
                format!("{name} already matched")
            } else {
                format!("{name} matched · {} updated", changes.edited)
            }
        }
    };
    if changes.unmatched > 0 {
        keys.push_str(&format!(
            " · {} unmatched and left alone",
            changes.unmatched
        ));
    }
    Ok(Applied {
        settings: changes.next,
        backup: dir,
        message: format!(
            "{} · {} switched · {keys}",
            counted(changes.matched, "mod"),
            changes.moves.len()
        ),
        changed: !changes.edits.is_empty() || !changes.moves.is_empty(),
    })
}
pub(super) fn run(settings: Settings, batch: Batch, meter: &Meter) -> Result<Applied> {
    let (info, mut zip) = read_package(&batch.path, Some(&batch.digest))?;
    let paths = collection::unique(collection::folders()?)?;
    let changes = prepare(settings, &batch, &info, &mut zip, &paths, &home(), meter)?;
    meter.check()?;
    commit(changes, &root(), &home(), Settings::save)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    #[test]
    fn importing_preferences_preserves_local_repair_consent() {
        for local in [false, true] {
            let mut current = Settings::default();
            current.repair_alpha = local;
            let mut incoming = Settings::default();
            incoming.repair_alpha = !local;
            let merged = merge_settings(&current, &incoming, &BTreeMap::new(), true, false);
            assert_eq!(merged.repair_alpha, local);
        }
    }

    fn setup(base: &Path, linked: bool) -> Result<(Vec<PathBuf>, Settings, store::Catalog)> {
        let dir = base.join("Wise/Outfit");
        fs::create_dir_all(dir.join("Skin"))?;
        fs::write(
            dir.join("Skin/Main.ini"),
            "[KeyA]\nkey = ctrl A\nback = X\nkey = H\n",
        )?;
        fs::write(dir.join("Skin/Mesh.buf"), vec![2u8; 123456])?;
        fs::write(dir.join("Skin/modstation-fixed.buf"), [1, 2, 3, 4, 5])?;
        fs::write(dir.join("preview.jpg"), [0, 1, 2, 3])?;
        if linked {
            fs::write(dir.join(".modmanager.json"),br#"{"source":{"site":"gamebanana","modId":55,"fileId":66,"fileName":"look.zip","modName":"Test"}}"#)?;
        }
        let other = base.join("Belle/DISABLED_Spring");
        fs::create_dir_all(&other)?;
        fs::write(other.join("main.ini"), "[Key]\nkey = K\n")?;
        let mut settings = Settings::default();
        settings.presets.push(collection::Preset::save(
            "Main".into(),
            None,
            vec![dir.clone(), other.clone()],
        )?);
        settings.assign_colors();
        settings.active_presets.select(&settings.presets[0]);
        settings.favorites.insert("wise/outfit".into());
        settings.favorites.insert("belle/archived".into());
        settings
            .names
            .insert("wise/outfit".into(), "Example".into());
        settings.app_auto = true;
        settings.auto = true;
        settings.groups = vec![2, 1, 0];
        let catalog = BTreeMap::from([(
            55,
            vec![FileChoice {
                id: 66,
                name: "look.zip".into(),
                size: 888,
                added: 0,
                checksum: "f".repeat(32),
            }],
        )]);
        Ok((vec![dir, other], settings, catalog))
    }
    #[test]
    fn literal_bracket_shortcuts_survive_but_multiple_lines_do_not() {
        let mut k = Shortcut {
            ini: "mod.ini".into(),
            section: "[key]".into(),
            back: false,
            occurrence: 0,
            value: "]".into(),
        };
        for good in ["]", "ctrl [", "=", "no_shift VK_OEM_4"] {
            k.value = good.into();
            assert!(valid_key(&k));
        }
        for bad in ["A\nkey = H", ";\r", "a\0b"] {
            k.value = bad.into();
            assert!(!valid_key(&k));
        }
    }
    #[test]
    fn offline_round_trip_stages_disabled_and_restores_state_and_shortcuts() -> Result<()> {
        let d = tempfile::tempdir()?;
        let (paths, s, c) = setup(&d.path().join("from"), true)?;
        let dest = d.path().join("to");
        fs::create_dir(&dest)?;
        let out = d.path().join("sample.mstation");
        let meter = Meter::default();
        let stats = write_package(
            &out,
            Mode::Offline,
            s,
            "hide".into(),
            paths.clone(),
            &c,
            &meter,
        )?;
        assert_eq!((stats.mods, stats.linked, stats.shortcuts), (2, 0, 4));
        ensure!(read_package(&out, Some("BAD")).is_err());
        let (info, mut zip) = read_package(&out, None)?;
        let r = review(&info, &BTreeMap::new(), &BTreeMap::new())?;
        assert_eq!(r.jobs.len(), 2);
        let (tx, _rx) = mpsc::channel();
        let cancel = store::Transfer::default();
        cancel.cancel();
        assert!(restore_member(&dest, &r.batch, &r.jobs[0], &tx, &cancel).is_err());
        for job in &r.jobs {
            restore_member(&dest, &r.batch, job, &tx, &store::Transfer::default())?;
        }
        // A restart can replay the last item if the queue checkpoint lost a
        // race with an open reader. Verified copies must be idempotent.
        for job in &r.jobs {
            restore_member(&dest, &r.batch, job, &tx, &store::Transfer::default())?;
        }
        let wise = dest.join("Wise/DISABLED_Outfit");
        let belle = dest.join("Belle/DISABLED_Spring");
        let installed = collection::unique(vec![wise.clone(), belle.clone()])?;
        assert!(review(&info, &installed, &c)?.jobs.is_empty());
        assert_eq!(fs::read(wise.join("Skin/Mesh.buf"))?, vec![2; 123456]);
        let changed = "[KeyA]\nkey = B\nback = Y\nkey = N\n";
        fs::write(wise.join("Skin/Main.ini"), changed)?;
        let replay = r.jobs.iter().find(|j| j.agent == "Wise").unwrap();
        assert!(restore_member(&dest, &r.batch, replay, &tx, &store::Transfer::default()).is_err());
        assert_eq!(fs::read_to_string(wise.join("Skin/Main.ini"))?, changed);
        let changes = prepare(
            Settings::default(),
            &r.batch,
            &info,
            &mut zip,
            &installed,
            d.path(),
            &meter,
        )?;
        assert_eq!((changes.edited, changes.moves.len()), (3, 1));
        assert!(
            commit(changes, &dest, &d.path().join("failed"), |_| anyhow::bail!(
                "disk full"
            ))
            .is_err()
        );
        assert_eq!(fs::read_to_string(wise.join("Skin/Main.ini"))?, changed);
        let changes = prepare(
            Settings::default(),
            &r.batch,
            &info,
            &mut zip,
            &installed,
            d.path(),
            &meter,
        )?;
        let applied = commit(changes, &dest, d.path(), |_| Ok(()))?;
        assert!(applied.message.contains("4 shortcuts matched · 3 updated"));
        assert_eq!(applied.settings.groups, [2, 1, 0]);
        assert!(
            applied
                .settings
                .active_presets
                .uses(&applied.settings.presets[0])
        );
        assert!(!applied.settings.app_auto && !applied.settings.auto);
        assert!(applied.settings.favorites.contains("wise/outfit"));
        assert!(belle.exists());
        assert_eq!(
            fs::read(dest.join("Wise/Outfit/Skin/Main.ini"))?,
            fs::read(paths[0].join("Skin/Main.ini"))?
        );
        assert!(
            applied
                .backup
                .join("Mods/Wise/DISABLED_Outfit/Skin/Main.ini")
                .is_file()
        );
        Ok(())
    }
    #[test]
    fn transfer_queues_pinned_version_and_includes_local_fallback() -> Result<()> {
        let d = tempfile::tempdir()?;
        let (paths, s, mut c) = setup(d.path(), true)?;
        let path = d.path().join("queue.mstation");
        let stats = write_package(
            &path,
            Mode::Transfer,
            s,
            "all".into(),
            paths,
            &c,
            &Meter::default(),
        )?;
        assert_eq!((stats.linked, stats.remote), (1, 888));
        let (info, _) = read_package(&path, None)?;
        let m = info
            .manifest
            .members
            .iter()
            .find(|m| m.agent == "Wise")
            .unwrap();
        assert!(!m.files.iter().any(|f| f.path.ends_with("Mesh.buf")));
        assert_eq!(m.assets.len(), 1);
        assert_eq!(m.assets[0].path, "Skin/Mesh.buf");
        let stock = d.path().join("unpacked");
        let target = d.path().join("content");
        fs::create_dir_all(stock.join("Extra wrapper"))?;
        fs::create_dir_all(&target)?;
        fs::write(stock.join("Extra wrapper/Main.ini"), "[KeyA]\nkey = OLD")?;
        fs::write(stock.join("Extra wrapper/Mesh.buf"), vec![8u8; 123456])?;
        let token = store::Transfer::default();
        assert!(recover_assets(&stock, &target, m, &token).is_err());
        assert!(!target.join("Skin/Mesh.buf").exists());
        fs::write(stock.join("Extra wrapper/Mesh.buf"), vec![2u8; 123456])?;
        recover_assets(&stock, &target, m, &token)?;
        assert_eq!(fs::read(target.join("Skin/Mesh.buf"))?, vec![2u8; 123456]);
        assert!(!target.join("Extra wrapper").exists());
        assert!(!target.join("Skin/Main.ini").exists());
        assert!(m.files.iter().any(|f| f.path.ends_with("fixed.buf")));
        let r = review(&info, &BTreeMap::new(), &c)?;
        assert_eq!((r.jobs.len(), r.local, r.queued_size), (2, 1, 888));
        c.get_mut(&55).unwrap()[0].id = 67;
        let unavailable = review(&info, &BTreeMap::new(), &c)?;
        assert_eq!(
            (unavailable.jobs.len(), unavailable.batch.failures.len()),
            (1, 1)
        );
        let renamed = d.path().join("Wise/Renamed");
        fs::rename(d.path().join("Wise/Outfit"), &renamed)?;
        let existing = collection::unique(vec![renamed])?;
        let matched = review(&info, &existing, &c)?;
        assert_eq!(matched.existing, 1);
        assert!(matched.batch.failures.is_empty());
        let links = BTreeMap::from([("wise/outfit".into(), "wise/renamed".into())]);
        let mut settings = Settings::default();
        settings
            .presets
            .push(info.manifest.settings.presets[0].clone());
        let merged = merge_settings(&settings, &info.manifest.settings, &links, true, true);
        assert_eq!(merged.presets.len(), 2);
        assert!(merged.presets[1].enabled.contains("wise/renamed"));
        assert_eq!(merged.names["wise/renamed"], "Example");
        assert!(merged.favorites.contains("belle/archived"));
        assert!(merged.favorites.contains("wise/renamed"));
        assert!(!merged.favorites.contains("wise/outfit"));
        assert_eq!(
            merge_settings(&merged, &info.manifest.settings, &links, true, true)
                .presets
                .len(),
            2
        );
        Ok(())
    }
    #[test]
    fn variants_from_one_archive_keep_their_own_folders_on_retry() -> Result<()> {
        let d = tempfile::tempdir()?;
        let (mut paths, s, c) = setup(d.path(), true)?;
        let second = d.path().join("Wise/DISABLED_Alternate");
        fs::create_dir_all(second.join("Skin"))?;
        for name in [".modmanager.json", "Skin/Main.ini", "Skin/Mesh.buf"] {
            fs::copy(paths[0].join(name), second.join(name))?;
        }
        paths.push(second.clone());
        let target = d.path().join("two-copies.mstation");
        let stats = write_package(
            &target,
            Mode::Transfer,
            s,
            "hide".into(),
            paths,
            &c,
            &Meter::default(),
        )?;
        assert_eq!((stats.linked, stats.remote), (2, 888));
        let (info, _) = read_package(&target, None)?;
        let all = review(&info, &BTreeMap::new(), &c)?;
        assert_eq!((all.jobs.len(), all.queued_size), (3, 888));
        assert_eq!(all.entries.len(), 3);
        let mut saved = all.batch.clone();
        saved.activate = false;
        saved.preferences = false;
        saved.shortcuts = false;
        let mut after = Batch::new(&info);
        after.resume_options(&saved)?;
        assert!(!after.activate && !after.preferences && !after.shortcuts);
        saved.digest = "another package".into();
        assert!(after.resume_options(&saved).is_err());
        let existing = collection::unique(vec![second])?;
        let remaining = review(&info, &existing, &c)?;
        assert_eq!((remaining.jobs.len(), remaining.existing), (2, 1));
        assert!(remaining.batch.failures.is_empty());
        assert_eq!(
            remaining
                .jobs
                .iter()
                .find(|j| j.file.id == 66)
                .unwrap()
                .listing
                .name,
            "Example"
        );
        Ok(())
    }
    #[test]
    fn unsupported_paths_cannot_write_and_cancel_does_not_publish() -> Result<()> {
        for bad in [
            "..",
            "..\\x.ini",
            "dir/../x.ini",
            "/x.ini",
            "test:stream.ini",
            "D:/x.ini",
            "CON.ini",
            "run.bat",
            "mod.exe",
            "a/../.modmanager.json",
            "a . /x.ini",
        ] {
            assert!(!valid_file(bad), "{bad}");
        }
        let d = tempfile::tempdir()?;
        let (paths, s, c) = setup(d.path(), false)?;
        let out = d.path().join("cancel.mstation");
        let meter = Meter::default();
        meter.cancel.store(true, Ordering::Release);
        assert!(
            write_package(
                &out,
                Mode::Offline,
                s.clone(),
                "all".into(),
                paths.clone(),
                &c,
                &meter
            )
            .is_err()
        );
        assert!(!out.exists());
        fs::write(&out, b"previous")?;
        assert!(
            write_package(
                &out,
                Mode::Offline,
                s,
                "all".into(),
                paths,
                &c,
                &Meter::default()
            )
            .is_err()
        );
        assert_eq!(fs::read(out)?, b"previous");
        Ok(())
    }
    #[test]
    #[ignore = "Compare a fresh UI restore with MODSTATION_TEST_VERIFY in an isolated MODSTATION_MODS folder"]
    fn verify_restored_library() -> Result<()> {
        ensure!(
            std::env::var_os("MODSTATION_MODS").is_some(),
            "Choose a restored library"
        );
        let p = PathBuf::from(
            std::env::var_os("MODSTATION_TEST_VERIFY").context("Choose the original package")?,
        );
        let (info, _) = read_package(&p, None)?;
        let manifest = info.manifest;
        let s = Settings::load();
        let folders = collection::unique(collection::folders()?)?;
        ensure!(
            folders.len() == manifest.members.len(),
            "Unexpected folder count"
        );
        let mut controls = 0;
        let mut active = 0;
        let mut dirs = BTreeSet::new();
        for m in &manifest.members {
            let path = folders.get(&m.key()).context("Missing mod folder")?;
            ensure!(
                collection::active(path) == m.enabled && source_of(path) == m.source,
                "Mod identity or state changed"
            );
            active += usize::from(m.enabled);
            dirs.insert(m.agent.clone());
            let mut rows = BTreeMap::new();
            for k in &m.shortcuts {
                if !rows.contains_key(&k.ini) {
                    let ini = content_path(path, &k.ini, false)?;
                    let bytes = fs::read(&ini)?;
                    let map = shortcut_rows(&ini, &bytes)
                        .into_iter()
                        .map(|(section, back, n, b)| ((section, back, n), b.raw))
                        .collect::<BTreeMap<_, _>>();
                    rows.insert(k.ini.clone(), map);
                }
                ensure!(
                    rows[&k.ini].get(&(k.section.clone(), k.back, k.occurrence)) == Some(&k.value),
                    "Shortcut mismatch"
                );
                controls += 1;
            }
        }
        let expected = &manifest.settings;
        ensure!(
            expected.presets.len() == s.presets.len(),
            "Unexpected preset count"
        );
        for p in &expected.presets {
            ensure!(
                s.presets.iter().any(|local| local.agent == p.agent
                    && local.name == p.name
                    && local.enabled == p.enabled
                    && local.looks == p.looks
                    && local.accent == p.accent),
                "Preset mismatch"
            );
        }
        ensure!(
            s.favorites == expected.favorites && s.agents == expected.agents,
            "Favorite or pin mismatch"
        );
        ensure!(
            s.bookmarks
                .iter()
                .map(|b| b.id)
                .eq(expected.bookmarks.iter().map(|b| b.id)),
            "Bookmark mismatch"
        );
        let mut covers = 0;
        let mut cards = 0;
        for group in &dirs {
            let mut items = library::items(group);
            s.decorate(&mut items);
            cards += items.len();
            for item in &items {
                if let Some(path) = &item.cover {
                    let dim = image::image_dimensions(path)?;
                    ensure!(dim.0 > 0 && dim.1 > 0, "Invalid preview size");
                    covers += 1;
                }
            }
        }
        println!(
            "{} folders, {active} active, {controls} shortcut values, {} favorites, {} presets, {} bookmarks, {covers} valid covers across {cards} cards",
            folders.len(),
            s.favorites.len(),
            s.presets.len(),
            s.bookmarks.len()
        );
        Ok(())
    }
    #[test]
    #[ignore = "Restore a private MODSTATION_TEST_RESTORE backup to a temporary directory"]
    fn verify_clean_restore() -> Result<()> {
        let path = PathBuf::from(
            std::env::var_os("MODSTATION_TEST_RESTORE").context("Set MODSTATION_TEST_RESTORE")?,
        );
        let start = std::time::Instant::now();
        let (info, mut zip) = read_package(&path, None)?;
        ensure!(
            info.manifest.mode == Mode::Offline,
            "Choose an offline backup"
        );
        let d = tempfile::tempdir()?;
        let dest = d.path().join("Mods");
        let data = d.path().join("data");
        fs::create_dir(&dest)?;
        fs::create_dir(&data)?;
        let r = review(&info, &BTreeMap::new(), &store::Catalog::new())?;
        assert_eq!(r.jobs.len(), info.manifest.members.len());
        let (tx, _rx) = mpsc::channel();
        for job in &r.jobs {
            restore_member(&dest, &r.batch, job, &tx, &store::Transfer::default())?;
        }
        let folders: Vec<_> = info
            .manifest
            .members
            .iter()
            .map(|m| dest.join(&m.agent).join(format!("DISABLED_{}", m.folder)))
            .collect();
        let paths = collection::unique(folders)?;
        assert!(paths.values().all(|p| p.is_dir() && !collection::active(p)));
        let meter = Meter::default();
        let changes = prepare(
            Settings::default(),
            &r.batch,
            &info,
            &mut zip,
            &paths,
            &data,
            &meter,
        )?;
        assert_eq!(changes.matched, info.manifest.members.len());
        assert_eq!(changes.unmatched, 0);
        assert!(changes.edits.is_empty());
        let applied = commit(changes, &dest, &data, |s| {
            library::atomic(&data.join("collection.json"), &serde_json::to_vec(s)?)
        })?;
        let saved: Settings = serde_json::from_slice(&fs::read(data.join("collection.json"))?)?;
        assert_eq!(saved.presets.len(), info.manifest.settings.presets.len());
        let mut files = 0;
        let mut bytes = 0u64;
        let mut active = 0;
        let mut covers = 0;
        for m in &info.manifest.members {
            let path = if m.enabled {
                active += 1;
                dest.join(&m.agent).join(&m.folder)
            } else {
                paths[&m.key()].clone()
            };
            assert!(path.is_dir());
            assert!(!collection::opposite(&path)?.exists());
            for f in &m.files {
                let mut reader =
                    std::io::BufReader::with_capacity(524288, File::open(path.join(&f.path))?);
                let mut hash = Sha256::new();
                let n = std::io::copy(&mut reader, &mut hash)?;
                ensure!(
                    n == f.size && format!("{:x}", hash.finalize()) == f.sha256,
                    "File mismatch"
                );
                files += 1;
                bytes += n;
            }
            if let Some(c) = &m.cover {
                let file = data.join("Covers").join(&saved.covers[&m.key()]);
                assert_eq!(format!("{:x}", Sha256::digest(fs::read(file)?)), c.sha256);
                covers += 1;
            }
        }
        println!(
            "{}; verified {files} files ({bytes} bytes), {active} active, {covers} cached covers, {} presets in {:?}",
            applied.message,
            saved.presets.len(),
            start.elapsed()
        );
        Ok(())
    }

    // Explicit, read-only on the library. Write a new private backup and verify
    // every member outside of Mods. Never enable or update the source folders.
    #[test]
    #[ignore = "Set MODSTATION_TEST_EXPORT to a new .mstation file"]
    fn export_library_and_verify() -> Result<()> {
        let out = PathBuf::from(
            std::env::var_os("MODSTATION_TEST_EXPORT").context("Set MODSTATION_TEST_EXPORT")?,
        );
        ensure!(
            out.extension().is_some_and(|x| x == "mstation") && !out.try_exists()?,
            "Choose a new backup"
        );
        let mode = if std::env::var_os("MODSTATION_TEST_LINKS").is_some() {
            Mode::Transfer
        } else {
            Mode::Offline
        };
        let meter = Meter::default();
        let start = std::time::Instant::now();
        let stats = export(&out, mode, Settings::load(), "all".into(), &meter)?;
        println!(
            "Saved {} mods ({} linked / {} shortcut controls) {} -> {} bytes in {:?}",
            stats.mods,
            stats.linked,
            stats.shortcuts,
            stats.payload,
            stats.length,
            start.elapsed()
        );
        let (info, mut zip) = read_package(&out, None)?;
        let mut buf = vec![0; 512 * 1024];
        let mut n = 0;
        let mut covers = 0;
        for (i, m) in info.manifest.members.iter().enumerate() {
            if let Some(c) = &m.cover {
                let mut bytes = Vec::new();
                copy_data(
                    &mut zip,
                    &format!("covers/{i}"),
                    c,
                    &mut bytes,
                    &mut buf,
                    |_| Ok(()),
                )?;
                image::load_from_memory(&bytes)?;
                covers += 1;
            }
            for (j, f) in m.files.iter().enumerate() {
                copy_data(
                    &mut zip,
                    &archive_name(i, j),
                    f,
                    &mut std::io::sink(),
                    &mut buf,
                    |_| Ok(()),
                )?;
                n += 1;
            }
        }
        let r = review(
            &info,
            &collection::unique(collection::folders()?)?,
            &store::Catalog::new(),
        )?;
        assert!(r.jobs.is_empty() && r.batch.failures.is_empty());
        assert_eq!(r.existing, stats.mods);
        println!(
            "Verified {n} files, {covers} cached covers, {} existing installs, 0 duplicates. Total {:?}",
            r.existing,
            start.elapsed()
        );
        Ok(())
    }
}
