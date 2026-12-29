//! Restore only shortcut values, never an old mesh or a whole historical INI.
use super::*;
use anyhow::{Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

struct Change {
    path: PathBuf,
    before: Vec<u8>,
    after: Vec<u8>,
}

pub(crate) struct Reset(Vec<Change>);

impl Reset {
    pub(crate) fn restore(&self) -> Result<()> {
        self.write(true)
    }

    fn write(&self, undo: bool) -> Result<()> {
        let versions = |i: usize| {
            let change = &self.0[i];
            if undo {
                (&change.after, &change.before)
            } else {
                (&change.before, &change.after)
            }
        };
        for (i, change) in self.0.iter().enumerate() {
            let (expected, output) = versions(i);
            let result = (|| -> Result<()> {
                ensure!(
                    fs::read(&change.path)? == *expected,
                    "Shortcut file changed · Refresh first"
                );
                atomic(&change.path, output)
            })();
            if let Err(e) = result {
                let mut complete = true;
                for j in (0..i).rev() {
                    let path = &self.0[j].path;
                    let (old, new) = versions(j);
                    complete &=
                        fs::read(path).is_ok_and(|v| v == *new) && atomic(path, old).is_ok();
                }
                ensure!(complete, "Partial reset · Check the shortcut backups");
                return Err(e);
            }
        }
        Ok(())
    }
}

fn history(base: &Path, folder: &Path) -> Result<Vec<PathBuf>> {
    let mut matches = Vec::new();
    if !base.try_exists()? {
        return Ok(vec![]);
    }
    let agent = folder
        .parent()
        .and_then(Path::file_name)
        .ok_or_else(|| anyhow::anyhow!("Missing character"))?;
    let key = collection::key(folder);
    for entry in fs::read_dir(base)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let import = name.strip_prefix("Import-");
        let Ok(time) = import.unwrap_or(&name).parse::<u128>() else {
            continue;
        };
        let mut path = entry.path();
        if import.is_some() {
            path.push("Mods");
        }
        path.push(agent);
        if !path.try_exists()? {
            continue;
        }
        for candidate in fs::read_dir(path)? {
            let candidate = candidate?;
            if candidate.file_type()?.is_dir() && collection::key(&candidate.path()) == key {
                matches.push((time, candidate.path()));
            }
        }
    }
    matches.sort();
    Ok(matches.into_iter().map(|(_, p)| p).collect())
}

fn reset(folder: &Path, keys: &[Binding], backups: &Path) -> Result<(Reset, usize)> {
    let sources = history(backups, folder)?;
    let mut changes = vec![];
    let mut count = 0;
    for file in keys.iter().map(|b| &b.file).collect::<BTreeSet<_>>() {
        let rel = file.strip_prefix(folder)?;
        let before = fs::read(file)?;
        let current = transfer::shortcut_rows(file, &before);
        let mut defaults = BTreeMap::new();
        // An older manager may have left an original INI alongside the mod.
        let mut sidecar = file.as_os_str().to_owned();
        sidecar.push(".mmbak");
        for candidate in
            std::iter::once(PathBuf::from(sidecar)).chain(sources.iter().map(|p| p.join(rel)))
        {
            if !candidate.try_exists()? {
                continue;
            }
            for (section, back, n, b) in transfer::shortcut_rows(file, &fs::read(candidate)?) {
                defaults.entry((section, back, n)).or_insert(b.raw);
            }
            if current
                .iter()
                .all(|(s, b, n, _)| defaults.contains_key(&(s.clone(), *b, *n)))
            {
                break;
            }
        }
        let mut after = before.clone();
        for (section, back, n, b) in current.into_iter().rev() {
            let Some(value) = defaults.get(&(section, back, n)) else {
                continue;
            };
            if *value == b.raw {
                continue;
            }
            ensure!(
                keys.iter()
                    .any(|k| k.file == *file && k.start == b.start && k.before == b.before),
                "Shortcuts changed · Refresh first"
            );
            after.splice(b.start..b.end, value.bytes());
            count += 1;
        }
        if after != before {
            changes.push(Change {
                path: file.clone(),
                before,
                after,
            });
        }
    }
    if count > 0 {
        let dest = backups.join(format!("Reset-{}", now()));
        for change in &changes {
            let backup = dest.join(change.path.strip_prefix(folder)?);
            fs::create_dir_all(backup.parent().unwrap())?;
            fs::write(backup, &change.before)?;
        }
    }
    let op = Reset(changes);
    op.write(false)?;
    Ok((op, count))
}

impl Ui {
    pub(super) fn reset_shortcuts(&self, i: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        skin::command("reset-keybinds", "reset", accent())
            .child("Reset shortcuts")
            .tooltip(|_, cx| {
                cx.new(|_| {
                    polish::Tip(
                        "Restore this mod’s original shortcuts from backups · Ctrl+Z to undo",
                    )
                })
                .into()
            })
            .on_click(cx.listener(move |s, _, _, cx| {
                s.library_flyout = None;
                s.capture = None;
                let m = &s.mods[i];
                if s.active
                    .as_ref()
                    .and_then(|j| j.replace.as_ref())
                    .is_some_and(|job| collection::key(&m.path) == job.key)
                {
                    s.say("Wait for this update before editing shortcuts", true);
                } else {
                    match reset(&m.path, &m.keys, &home().join("Backups")) {
                        Ok((_, 0)) => {
                            s.say("No changes · No different defaults found in backups", false)
                        }
                        Ok((op, n)) => {
                            s.undo = Some(Undo::KeyReset(op));
                            s.leave_edited_preset();
                            s.refresh();
                            s.say(
                                format!(
                                    "Reset {n} shortcut{} · Press F10 in ZZZ",
                                    if n == 1 { "" } else { "s" }
                                ),
                                false,
                            );
                        }
                        Err(e) => s.say(e.to_string(), true),
                    }
                }
                cx.notify()
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::{Result, bindings, fs, reset};
    #[test]
    fn reset_keeps_repairs_and_undo_across_files() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path().join("Mods/Agent/Suit");
        let backups = d.path().join("Backups");
        let mut keys = vec![];
        for name in ["a.ini", "sub/b.ini"] {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap())?;
            let bytes=b"[KeyA]\r\nkey = Ctrl K ; keep\r\nback = R\r\nkey = Z\r\n[TextureOverride]\nhash = abcdef12";
            fs::write(&path, bytes)?;
            keys.extend(bindings(&path, bytes));
            for (bucket, key) in [("10", "Q"), ("2", "A")] {
                let p = backups.join(bucket).join("Agent/DISABLED_Suit").join(name);
                fs::create_dir_all(p.parent().unwrap())?;
                fs::write(p, format!("[KeyA]\nback = B\nkey = {key}\nkey = X\n"))?;
            }
        }
        let (op, n) = reset(&root, &keys, &backups)?;
        assert_eq!(n, 6);
        for c in &op.0 {
            assert_eq!(
                fs::read_to_string(&c.path)?,
                "[KeyA]\r\nkey = A ; keep\r\nback = B\r\nkey = X\r\n[TextureOverride]\nhash = abcdef12"
            );
        }
        op.restore()?;
        for c in op.0 {
            assert_eq!(fs::read(c.path)?, c.before);
        }
        Ok(())
    }
    #[test]
    fn never_guess_unknown_shortcuts() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path().join("Mods/Agent/Suit");
        fs::create_dir_all(&root)?;
        let p = root.join("a.ini");
        let bytes = b"[KeyA]\nkey = K\n";
        fs::write(&p, bytes)?;
        let keys = bindings(&p, bytes);
        let back = d.path().join("Backups");
        assert_eq!(reset(&root, &keys, &back)?.1, 0);
        fs::write(root.join("a.ini.mmbak"), "[KeyB]\nkey = Q\n")?;
        assert_eq!(reset(&root, &keys, &back)?.1, 0);
        fs::write(root.join("a.ini.mmbak"), "[KeyA]\nkey = Q\n")?;
        fs::write(&p, "[KeyA]\nkey = L\n")?;
        assert!(reset(&root, &keys, &back).is_err());
        assert_eq!(fs::read_to_string(p)?, "[KeyA]\nkey = L\n");
        Ok(())
    }
}
