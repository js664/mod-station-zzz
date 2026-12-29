//! Some archives ship multiple complete exports with an explicit "choose one"
//! instruction. A successful draw check on each file does not make them stackable.
use super::*;

const PAUSED: &[u8] =
    b"; Mod Station: inactive choose-one alternative. Roll back repair to restore.\r\n";

pub(super) fn paused(bytes: &[u8]) -> bool {
    bytes.strip_prefix(PAUSED).is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .split_inclusive(|&b| b == b'\n')
                .all(|line| line.starts_with(b"; "))
    })
}

fn pause(bytes: &[u8]) -> Vec<u8> {
    let mut out = PAUSED.to_vec();
    for line in bytes.split_inclusive(|&b| b == b'\n') {
        out.extend_from_slice(b"; ");
        out.extend_from_slice(line);
    }
    out
}

fn words(name: &str) -> HashSet<String> {
    crate::library::variant_label(name)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.len() > 2 && s.chars().any(|c| c.is_alphabetic()))
        .map(str::to_lowercase)
        .filter(|s| {
            !matches!(
                s.as_str(),
                "disabled" | "with" | "and" | "the" | "mod" | "version"
            )
        })
        .collect()
}

// Require one, and only one, folder with a distinguishing word in the title.
// Ignore shared agent names, common suffixes and numeric download IDs.
fn preferred(root: &Path, names: &[&str]) -> Option<usize> {
    let mut title = words(root.file_name()?.to_str()?);
    if let Some(paths) = fs::symlink_metadata(root.join(".modmanager.json")).ok()
        && paths.is_file()
        && paths.len() <= 65536
        && let Ok(raw) = fs::read(root.join(".modmanager.json"))
        && let Ok(meta) = serde_json::from_slice::<serde_json::Value>(&raw)
        && let Some(name) = meta["source"]["modName"].as_str()
    {
        title.extend(words(name));
    }
    let tokens = names.iter().map(|name| words(name)).collect::<Vec<_>>();
    let mut matches = tokens.iter().enumerate().filter(|(i, parts)| {
        parts.intersection(&title).any(|word| {
            tokens
                .iter()
                .enumerate()
                .all(|(j, other)| j == *i || !other.contains(word))
        })
    });
    let (i, _) = matches.next()?;
    matches.next().is_none().then_some(i)
}

fn instruction(path: &Path) -> bool {
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("txt"))
    {
        return false;
    }
    let name = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let declares = |s: &str| {
        let s = s
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        [
            "choose one ",
            "pick one ",
            "use only one ",
            "install only one ",
        ]
        .iter()
        .any(|start| s.starts_with(start))
            && s.split_ascii_whitespace().take(9).any(|t| {
                matches!(
                    t,
                    "folder" | "folders" | "version" | "versions" | "variant" | "variants"
                )
            })
    };
    declares(&name)
        || (fs::metadata(path).is_ok_and(|m| m.len() <= 32768)
            && fs::read_to_string(path)
                .is_ok_and(|s| s.lines().any(|line| declares(&line.to_ascii_lowercase()))))
}

type Hooks = Vec<(String, String, String)>;
// Limit automatic changes to independent static exports. A matching name,
// a shared texture, a shared output or a user-controlled selector is insufficient.
fn hooks(data: &[u8], check: &Report) -> Option<Hooks> {
    if check.verified_draws == 0
        || check.verified_draws != check.meshes.len()
        || check.issues > 0
        || !check.missing.is_empty()
    {
        return None;
    }
    let (all, draws) = static_export(data)?;
    let mut result = Vec::new();
    for s in &all {
        if s.name.starts_with("resource") {
            continue;
        }
        let hash = s.one("hash")?.0;
        result.push((
            s.name.clone(),
            hash.to_owned(),
            s.value("match_first_index").to_owned(),
        ));
    }
    result.sort_unstable();
    (draws >= check.verified_draws).then_some(result)
}

// Shared with Smart switching. A static export owns its resources, has no
// alternate selectors and draws its replacement mesh directly.
pub(super) fn static_export(data: &[u8]) -> Option<(Vec<Section>, usize)> {
    for raw in std::str::from_utf8(data).ok()?.lines() {
        let code = raw.split(';').next()?.trim().to_ascii_lowercase();
        if code.contains('$')
            || code.starts_with("namespace")
            || code.starts_with("include")
            || code.starts_with("else")
            || (code.starts_with("if") || code.starts_with("elif"))
                && !matches!(
                    code.split_whitespace().collect::<String>().as_str(),
                    "ifdraw_type==2||draw_type==4" | "elifdraw_type==1"
                )
        {
            return None;
        }
    }
    let all = sections(data);
    let mut draws = 0;
    for s in &all {
        if s.name.starts_with("resource") {
            let file = s.one("filename")?.0.trim_matches('"');
            if file.contains(':')
                || !Path::new(file)
                    .components()
                    .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
            {
                return None;
            }
            continue;
        }
        if !s.name.starts_with("textureoverride") {
            return None;
        }
        for (k, v, _) in &s.fields {
            if k == "run"
                && !matches!(
                    v.as_str(),
                    "commandlistskintexture" | r"commandlist\zzmi\settextures"
                )
            {
                return None;
            }
            if matches!(
                k.as_str(),
                "condition" | "filter_index" | "allow_duplicate_hash"
            ) || (k.starts_with("match_") && k != "match_first_index")
            {
                return None;
            }
            let resource = v.strip_prefix("ref ").unwrap_or(v);
            if resource.starts_with("resource") && !all.iter().any(|other| other.name == resource) {
                return None;
            }
        }
        s.one("hash")?;
        if s.has("ib") && s.has("drawindexed") && s.value("ib").starts_with("resource") {
            draws += 1;
        }
    }
    (draws > 0).then_some((all, draws))
}

// Called only after the migration passes converge. The inactive file is
// commented through the same byte-checked transaction and rollback as the
// other INI edits, so no folder, texture or binary ever needs to be removed.
pub(super) fn resolve(
    configs: &mut [(PathBuf, Vec<u8>)],
    diagnostics: &mut [Report],
    audit: &Audit,
    report: &mut Report,
) {
    if configs.len() < 2 {
        return;
    }
    let Some(parent) = configs[0].0.parent().and_then(Path::parent) else {
        return;
    };
    if !parent.starts_with(&audit.root)
        || !audit
            .files
            .values()
            .flatten()
            .any(|p| p.parent() == Some(parent) && instruction(p))
    {
        return;
    }
    let mut names = vec![];
    for (path, _) in configs.iter() {
        let Some(dir) = path.parent().filter(|p| p.parent() == Some(parent)) else {
            return;
        };
        let Some(name) = dir.file_name().and_then(|v| v.to_str()) else {
            return;
        };
        if names.contains(&name) {
            return;
        }
        names.push(name);
    }
    let Some(first) = hooks(&configs[0].1, &diagnostics[0]) else {
        return;
    };
    if configs
        .iter()
        .zip(diagnostics.iter())
        .skip(1)
        .any(|((_, data), r)| hooks(data, r).as_ref() != Some(&first))
    {
        return;
    }
    let Some(keep) = preferred(&audit.root, &names) else {
        report.issue(format!("Choose one outfit folder · {} replace the same parts. No unique title match. Keep one and prefix the other folders with DISABLED_.",names.join(", ")));
        return;
    };
    let choice = names[keep].to_owned();
    let others = names
        .iter()
        .enumerate()
        .filter_map(|(i, &s)| (i != keep).then_some(s))
        .collect::<Vec<_>>()
        .join(", ");
    for (i, ((_, data), result)) in configs.iter_mut().zip(diagnostics).enumerate() {
        if i == keep {
            continue;
        }
        *data = pause(data);
        result.meshes.clear();
        result.verified_draws = 0;
        result.rebuildable = 0;
        result.optional_draws = 0;
        result.lines.retain(|line| !line.starts_with("Mesh   "));
        report.fixes += 1;
    }
    report.lines.push(format!(
        "Change   Kept {choice} · Paused {others} to stop both versions drawing together."
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    fn outfit(dir: &Path, count: usize) -> Result<PathBuf> {
        fs::create_dir_all(dir)?;
        let ini = dir.join("Ellen.ini");
        let mut data = format!(
            "[TextureOverrideEllenHairPosition]\nhash=ba0fe600\nhandling=skip\nvb0=ResourceEllenHairPosition\nvb2=ResourceEllenHairBlend\ndraw={count},0\n[TextureOverrideEllenHairTexcoord]\nhash=a27a8e1a\nvb1=ResourceEllenHairTexcoord\n[TextureOverrideEllenHairVertexLimitRaise]\nhash=77ac5f85\n[TextureOverrideEllenHairIB]\nhash=d44a8015\nhandling=skip\ndrawindexed=auto\n[TextureOverrideEllenHairA]\nhash=d44a8015\nmatch_first_index=0\nib=ResourceEllenHairAIB\n[ResourceEllenHairAIB]\ntype=Buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename=hair.ib\n"
        );
        fs::write(
            dir.join("hair.ib"),
            [0u32, 1, (count - 1) as u32].map(u32::to_le_bytes).concat(),
        )?;
        for (role, stride) in [("Position", 40), ("Blend", 32), ("Texcoord", 24)] {
            let file = format!("{role}.buf");
            fs::write(dir.join(&file), vec![0; stride * count])?;
            data += &format!(
                "[ResourceEllenHair{role}]\ntype=Buffer\nstride={stride}\nfilename={file}\n"
            );
        }
        fs::write(&ini, data)?;
        Ok(ini)
    }
    #[test]
    fn exclusive_exports_are_resolved_once_and_rollback_restores_both() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("DISABLED_Ellen Thicc Simple - 1344590");
        let base = tmp.path().join("history");
        let slim = outfit(&root.join("EllenSlim+Accessories"), 6969)?;
        let main = outfit(&root.join("EllenThicc+Accessories"), 6953)?;
        let old = [fs::read(&slim)?, fs::read(&main)?];
        fs::write(
            root.join("choose ONE of these two folders.txt"),
            "pick one of these folders",
        )?;
        let run = |undo| execute(&root, &base, undo, |_, _| {});
        let r = run(false);
        assert!(paused(&fs::read(&slim)?), "{:?}", r.lines);
        assert_eq!(r.verified_draws, 1);
        assert_eq!(r.meshes["77ac5f85"].0, 6953);
        assert_eq!(r.issues, 0);
        let saved = fs::read(&main)?;
        let again = run(false);
        assert_eq!((again.issues, again.fixes), (0, 0), "{:?}", again.lines);
        assert_eq!(fs::read(&main)?, saved);
        assert!(run(true).title.starts_with("Rolled back"));
        assert_eq!([fs::read(&slim)?, fs::read(&main)?], old);
        Ok(())
    }
    #[test]
    fn already_repaired_pair_requires_author_and_title_evidence() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("Ellen - 1234567");
        let base = tmp.path().join("history");
        let slim = outfit(&root.join("EllenSlim+Accessories"), 6969)?;
        let main = outfit(&root.join("EllenThicc+Accessories"), 6953)?;
        let run = || execute(&root, &base, false, |_, _| {});
        let first = run();
        assert_eq!(first.verified_draws, 2, "{:?}", first.lines);
        let a = fs::read(&slim)?;
        let b = fs::read(&main)?;
        fs::write(root.join("readme.txt"), "Pick one of these two folders")?;
        let ambiguous = run();
        assert_eq!(ambiguous.fixes, 0);
        assert!(ambiguous.issues > 0);
        fs::write(
            root.join(".modmanager.json"),
            br#"{"source":{"modName":"Ellen Thicc & Simple"}}"#,
        )?;
        let marker = root.join("readme.txt");
        fs::write(&marker, "Different folders work together")?;
        assert_eq!(run().fixes, 0);
        fs::write(&marker, "Choose one version")?;
        fs::write(
            &slim,
            [a.as_slice(), b"\n[KeySwitch]\nkey=X\n$look=0,1\n"].concat(),
        )?;
        assert_eq!(run().fixes, 0);
        // The title is unambiguous but a condition can make a pair intentional.
        fs::write(
            &slim,
            [a.as_slice(), b"\nif(draw_type == 3)\nendif\n"].concat(),
        )?;
        assert_eq!(run().fixes, 0);
        fs::write(&slim, &a)?;
        let r = run();
        assert_eq!(r.fixes, 1, "{:?}", r.lines);
        assert!(paused(&fs::read(&slim)?));
        assert_eq!(fs::read(&main)?, b);
        assert!(
            execute(&root, &base, true, |_, _| {})
                .title
                .starts_with("Rolled back")
        );
        assert_eq!(fs::read(&slim)?, a);
        Ok(())
    }
    #[test]
    fn selector_and_marker_guards() {
        let names = ["OutfitBlue+Extras", "OutfitRed+Extras"];
        assert_eq!(preferred(Path::new("Outfit Red"), &names), Some(1));
        assert_eq!(preferred(Path::new("Outfit Blue or Red"), &names), None);
        let mut bytes = pause(b"first\r\nsecond\nthird");
        assert!(paused(&bytes));
        bytes.extend_from_slice(b"\n[TextureOverrideTest]");
        assert!(!paused(&bytes));
    }
}
