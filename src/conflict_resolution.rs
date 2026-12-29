//! Single Repair can prefer the selected active outfit over an older export.
//! Unlike an overlap warning, a switch needs a verified direct mesh draw and
//! complete coverage of the competing package, including every other INI.
use super::*;
use crate::collection::{self, Moves};
use std::time::SystemTime;

const SHARED: &str = "Note   Shared overrides · ";

#[derive(Default)]
pub(crate) struct ConflictPlan {
    pub(crate) moves: Moves,
    pub(crate) notes: Vec<String>,
    stamps: Vec<(PathBuf, u64, SystemTime)>,
}

impl ConflictPlan {
    // All parsing happens on the repair worker. Recheck the directories as
    // well, so adding a new independent INI invalidates a proposed switch.
    pub(crate) fn current(&self) -> bool {
        self.stamps.iter().all(|(p, len, when)| {
            fs::symlink_metadata(p).is_ok_and(|m| {
                m.len() == *len
                    && m.modified().ok() == Some(*when)
                    && (m.is_file() || collection::real(p))
            })
        })
    }
}

#[derive(Default)]
struct Export {
    bindings: HashSet<(String, Option<usize>, String)>,
    draws: HashSet<(String, usize)>,
    stamps: Vec<(PathBuf, u64, SystemTime)>,
}
impl Export {
    fn read(path: &Path) -> Option<Self> {
        let mut out = Self::default();
        for entry in WalkDir::new(path)
            .follow_root_links(false)
            .into_iter()
            .filter_entry(|e| !disabled(e.file_name()))
        {
            let e = entry.ok()?;
            let p = e.path();
            let m = e.metadata().ok()?;
            if m.is_dir() {
                if !collection::real(p) {
                    return None;
                }
            } else if !m.is_file() {
                return None;
            } else if !p
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("ini"))
            {
                continue;
            } else {
                if m.len() > 16 * 1024 * 1024 {
                    return None;
                }
                let data = fs::read(p).ok()?;
                if !choices::paused(&data) {
                    out.add(&data)?;
                }
            }
            out.stamps.push((p.to_owned(), m.len(), m.modified().ok()?));
        }
        (!out.draws.is_empty()).then_some(out)
    }

    fn add(&mut self, data: &[u8]) -> Option<()> {
        let (all, _) = choices::static_export(data)?;
        for s in &all {
            if s.name.starts_with("resource") {
                continue;
            }
            let hash = s.value("hash");
            if hash.len() != 8 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            let first = if s.has("match_first_index") {
                Some(s.value("match_first_index").parse::<usize>().ok()?)
            } else {
                None
            };
            if s.has("ib") || s.has("drawindexed") {
                if !s.value("ib").starts_with("resource")
                    || s.one("drawindexed").is_none()
                    || !self.draws.insert((hash.to_owned(), first?))
                {
                    return None;
                }
            }
            for (key, value, _) in &s.fields {
                match key.as_str() {
                    "hash" | "match_first_index" | "if draw_type" | "elif draw_type" => continue,
                    "handling" if value == "skip" => {}
                    "run"
                    | "vb0"
                    | "vb1"
                    | "vb2"
                    | "ib"
                    | "draw"
                    | "drawindexed"
                    | "this"
                    | "override_vertex_count"
                    | "override_byte_stride"
                    | "checktextureoverride"
                    | r"resource\zzmi\normalmap"
                    | r"resource\zzmi\diffuse"
                    | r"resource\zzmi\lightmap"
                    | r"resource\zzmi\materialmap" => {}
                    _ => return None,
                }
                let op = if matches!(key.as_str(), "run" | "checktextureoverride") {
                    format!("{key}={value}")
                } else {
                    key.clone()
                };
                self.bindings.insert((hash.to_owned(), first, op));
            }
        }
        Some(())
    }

    fn verified(&self, report: &Report) -> bool {
        // Anchor each direct draw in a game layout whose output buffer was
        // validated. An unrelated successful mesh check cannot stand in for it.
        self.draws.iter().all(|(id, first)| {
            draws::PROFILES.iter().any(|p| {
                p.ib == id
                    && report.meshes.contains_key(p.output)
                    && p.parts.iter().any(|(start, _)| start == first)
            })
        })
    }
}

pub(crate) fn resolve_active_conflicts(target: &Path, report: &Report) -> Result<ConflictPlan> {
    plan(&crate::library::root(), target, report)
}

fn plan(base: &Path, target: &Path, report: &Report) -> Result<ConflictPlan> {
    let mut result = ConflictPlan::default();
    let Ok(relative) = target.strip_prefix(base) else {
        return Ok(result);
    };
    if relative.components().count() != 2
        || relative.iter().any(disabled)
        || !relative
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        || report.title != "Done"
        || report.checked == 0
        || report.verified_draws == 0
        || report.verified_draws != report.meshes.len()
        || !report.missing.is_empty()
        || report.rebuildable > 0
        || report.optional_draws > 0
        || report.requirement.is_some()
        || !report.lines.iter().any(|l| l.starts_with(SHARED))
        || report.lines.iter().any(|l| {
            l.contains("custom layout")
                || l.contains("Custom layout")
                || l.contains("missing skin weights on ")
                || l.contains("depends on the external")
        })
        || report.issues
            != report
                .lines
                .iter()
                .filter(|l| l.starts_with("Note   Shared "))
                .count()
    {
        return Ok(result);
    }
    let agent = target.parent().context("Missing character folder")?;
    if !collection::real(agent) || !collection::real(target) {
        return Ok(result);
    }
    let Some(wanted) = Export::read(target).filter(|e| e.verified(report)) else {
        return Ok(result);
    };
    result.stamps = wanted.stamps;
    for entry in fs::read_dir(agent)? {
        let path = entry?.path();
        if path == target
            || !collection::active(&path)
            || !collection::real(&path)
            || path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .starts_with('.')
        {
            continue;
        }
        // Require an actual conflict finding for this folder. Never construct
        // a rename path from the display text in an audit log.
        let prefix = format!(
            "{}{}{}",
            SHARED,
            path.strip_prefix(base)?.display(),
            std::path::MAIN_SEPARATOR
        );
        let matching = report
            .lines
            .iter()
            .filter(|l| l.starts_with(&prefix))
            .collect::<Vec<_>>();
        if matching.is_empty() {
            continue;
        }
        let Some(other) = Export::read(&path) else {
            continue;
        };
        if !other.draws.is_subset(&wanted.draws) || !other.bindings.is_subset(&wanted.bindings) {
            continue;
        }
        let to = collection::opposite(&path)?;
        if to.try_exists()? {
            continue;
        }
        result.stamps.extend(other.stamps);
        result.notes.extend(matching.into_iter().cloned());
        result.moves.push((path, to));
    }
    result.moves.sort();
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    const BODY: &str = "[TextureOverrideBody]\nhash=e30fae03\nmatch_first_index=0\nib=ResourceBody\ndrawindexed=3, 0, 0\n[ResourceBody]\nfilename=body.ib\n";
    const HAIR: &str = "[TextureOverrideHair]\nhash=d44a8015\nmatch_first_index=0\nib=ResourceHair\ndrawindexed=6, 0, 0\n[ResourceHair]\nfilename=hair.ib\n";
    fn add(base: &Path, name: &str, data: &str) -> Result<PathBuf> {
        let dir = base.join(name);
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("outfit.ini"), data)?;
        Ok(dir)
    }
    fn checked(base: &Path, target: &Path) -> Result<Report> {
        let mut r = Report {
            title: "Done".to_owned(),
            checked: 1,
            verified_draws: 1,
            ..Default::default()
        };
        r.meshes.insert("cdce1fc2".into(), (7097, 40));
        let p = target.join("outfit.ini");
        scan(
            base,
            &target.canonicalize()?,
            &[(p.clone(), fs::read(p)?)],
            &mut r,
        );
        Ok(r)
    }

    #[test]
    fn only_a_fully_covered_active_sibling_is_switched_and_undo_restores_it() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path();
        let wanted = add(root, "Ellen Joe/Keep", BODY)?;
        let rival = add(root, "Ellen Joe/Rival", BODY)?;
        let mixed = add(root, "Ellen Joe/Mixed", &format!("{BODY}{HAIR}"))?;
        let second = add(root, "Ellen Joe/Independent", BODY)?;
        fs::write(second.join("also.ini"), HAIR)?;
        let conditional = add(
            root,
            "Ellen Joe/WithMenu",
            &format!("{BODY}[KeyLook]\nkey=T\n$look=1\n"),
        )?;
        let active = add(root, "Belle/Rival", BODY)?;
        add(root, "Ellen Joe/DISABLED_Another", BODY)?;
        let r = checked(root, &wanted)?;
        let resolved = plan(root, &wanted, &r)?;
        assert!(resolved.current());
        assert_eq!(resolved.notes.len(), 1, "{:?}", r.lines);
        assert!(resolved.notes[0].contains("Rival"));
        assert_eq!(
            resolved.moves,
            [(rival.clone(), collection::opposite(&rival)?)]
        );
        let undo = collection::commit(&resolved.moves)?;
        assert!(!rival.exists());
        for unchanged in [&wanted, &second, &conditional, &mixed, &active] {
            assert!(unchanged.is_dir());
        }
        assert!(
            plan(root, &wanted, &checked(root, &wanted)?)?
                .moves
                .is_empty()
        );
        collection::commit(&undo)?;
        assert_eq!(fs::read_to_string(rival.join("outfit.ini"))?, BODY);
        Ok(())
    }

    #[test]
    fn skip_unsafe_runs_and_detect_edits_while_waiting_for_the_ui() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path();
        let wanted = add(root, "Ellen Joe/Keep", BODY)?;
        let rival = add(root, "Ellen Joe/Rival", BODY)?;
        let off = add(root, "Ellen Joe/DISABLED_Off", BODY)?;
        let mut r = checked(root, &wanted)?;
        let p = plan(root, &wanted, &r)?;
        assert_eq!(p.moves.len(), 1);
        assert!(plan(root, &off, &r)?.moves.is_empty());
        r.missing.push("a.ib".into());
        assert!(plan(root, &wanted, &r)?.moves.is_empty());
        r.missing.clear();
        r.issue("missing section");
        assert!(plan(root, &wanted, &r)?.moves.is_empty());
        let mut r = checked(root, &wanted)?;
        r.meshes.clear();
        r.meshes.insert("77ac5f85".into(), (6969, 40));
        assert!(plan(root, &wanted, &r)?.moves.is_empty());
        fs::write(rival.join("outfit.ini"), format!("{BODY}{HAIR}"))?;
        assert!(!p.current());
        Ok(())
    }

    #[test]
    fn texture_sharing_conditional_draws_and_other_bindings_never_disable_a_peer() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path();
        let wanted = add(root, "Ellen Joe/Keep", BODY)?;
        add(
            root,
            "Ellen Joe/Texture",
            &format!(
                "{BODY}[TextureOverrideEyes]\nhash=abcdef12\nthis=ResourceTex\n[ResourceTex]\nfilename=face.dds\n"
            ),
        )?;
        add(
            root,
            "Ellen Joe/Guard",
            &BODY.replace("ib=ResourceBody", "if ps == 1\nib=ResourceBody\nendif"),
        )?;
        add(
            root,
            "Ellen Joe/OtherStart",
            &BODY.replace("first_index=0", "first_index=60"),
        )?;
        add(
            root,
            "Ellen Joe/NoAnchor",
            &BODY.replace("match_first_index=0", ""),
        )?;
        add(
            root,
            "Ellen Joe/SharedKeys",
            &format!("{BODY}[KeyTest]\nkey=A\n"),
        )?;
        let r = checked(root, &wanted)?;
        assert!(r.issues > 0);
        assert!(plan(root, &wanted, &r)?.moves.is_empty());
        Ok(())
    }
}
