//! Some exports reset an outfit's shortcut latch on every Present but set it
//! only during skinning. A cached pose can be drawn without another skin pass.
//! Keep the detection local to an already verified draw of the same outfit.
use super::*;

fn compact(line: &str) -> String {
    line.replace([' ', '\t'], "")
}

// Other characters can use very similar key templates. Require an exact
// registered body and matching components for a supported skin.
fn supported(p: &Profile) -> bool {
    matches!(
        p.label.split_once(' '),
        Some(("BelleSummer" | "WiseSummer", _))
    )
}

// Keep the original, rebuilt, and non-legacy indexed bridge forms intact.
fn skin_writer(model: &Model<'_>, s: &Section) -> Option<&'static Profile> {
    let mut candidates = PROFILES.iter().filter(|p| {
        supported(p)
            && p.blend == s.value("hash")
            && model.by_hash.contains_key(p.uv)
            && model.by_hash.contains_key(p.ib)
            && model.by_hash.contains_key(p.output)
    });
    let p = candidates.next()?;
    if candidates.next().is_some() || !model.matched_skin(p, &[]) {
        return None;
    }
    let stream = one_value(s, "vb2")?;
    let begin = format!("hash={}\nhandling=skip\n", p.blend);
    let tail = format!(
        "vb0={}\ndraw={}\n$active=1\nendif",
        s.one("vb0")?.0,
        compact(s.one("draw")?.0)
    );
    let actual = compact(&model.lines(s)?.join("\n"));
    let uv = model.single(p.uv)?.one("vb1")?.0;
    let original = format!("{begin}vb2={stream}\nifdraw_type==1\n{tail}");
    let rebuilt = format!(
        "{begin}ifdraw_type==2||draw_type==4\nvb1={uv}\nvb2={stream}\nchecktextureoverride=ib\nelifdraw_type==1\nvb2={stream}\n{tail}"
    );
    let guarded = format!(
        "{begin}vb2={stream}\nif$\\zzmiv1\\is_legacy==0&&(draw_type==2||draw_type==4)\nvb1={uv}\nchecktextureoverride=ib\nendif\nifdraw_type==1\n{tail}"
    );
    if actual != original && actual != rebuilt && actual != guarded {
        return None;
    }
    let plan = model.plan(p, false)?;
    if !plan.edits.is_empty() || plan.high + 1 != plan.n {
        return None;
    }
    Some(p)
}

fn shortcut_site(model: &Model<'_>) -> Option<(usize, &'static str)> {
    let constants = model.get("constants")?;
    if constants.value("global $active") != "0"
        || !PROFILES.iter().any(|p| {
            supported(p) && p.label.ends_with(" Body") && model.by_hash.contains_key(p.blend)
        })
    {
        return None;
    }
    let mut selectors = HashSet::new();
    let mut families = HashSet::new();
    let mut components = HashSet::new();
    let mut body = None;
    let mut resets = 0;
    for (i, s) in model.all.iter().enumerate() {
        // Wise's export repeats the same unconditional Present reset. Check
        // both by location since a name lookup cannot resolve duplicates.
        if s.name == "present" {
            let end = model
                .all
                .get(i + 1)
                .map_or(model.data.len(), |next| next.start);
            let lines = std::str::from_utf8(&model.data[s.start..end])
                .ok()?
                .lines()
                .skip(1)
                .map(|line| compact(line.split(';').next().unwrap().trim()).to_ascii_lowercase())
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>();
            if lines != ["post$active=0"] && lines != ["post$active=0", "run=commandlistcreditinfo"]
            {
                return None;
            }
            resets += 1;
            continue;
        }
        // Restrict the activation latch to shortcut/credit detection. Leave
        // arbitrary show/hide logic and multi-outfit controllers untouched.
        for line in model.lines(s)? {
            if !line.contains("$active") {
                continue;
            }
            match compact(&line).as_str() {
                "global$active=0" if s.name == "constants" => (),
                "if$creditinfo==0&&$active>0" if s.name == "commandlistcreditinfo" => (),
                "condition=$active==1" if s.name.starts_with("key") => {
                    if s.value("type") != "cycle"
                        || s.value("key").is_empty()
                        || compact(s.value("condition")) != "$active==1"
                    {
                        return None;
                    }
                    for (key, v, _) in &s.fields {
                        if key.starts_with('$')
                            && v.contains(',')
                            && v.split(',').all(|n| n.trim().parse::<i32>().is_ok())
                            && constants.has(&format!("global persist {key}"))
                        {
                            selectors.insert(key.as_str());
                        }
                    }
                }
                "$active=1" if s.name.starts_with("textureoverride") => {
                    let p = skin_writer(model, s)?;
                    let (owner, part) = p.label.split_once(' ')?;
                    if !components.insert(part) {
                        return None;
                    }
                    families.insert(owner);
                    if part == "Body" {
                        body = Some(p);
                    } else if !model.draws(p)?.complete {
                        return None;
                    }
                }
                _ => return None,
            }
        }
    }
    if !(1..=2).contains(&resets)
        || families.len() != 1
        || components.len() < 2
        || selectors.is_empty()
    {
        return None;
    }
    let profile = body?;
    let draws = model.draws(profile)?;
    if !draws.complete || draws.common.is_some_and(|s| model.plain(s).is_none()) {
        return None;
    }
    let first = draws
        .parts
        .iter()
        .find(|p| p.hook.value("match_first_index") == "0")?;
    let part = first.hook;
    if first.inherited
        || first.body.start != part.start
        || !part.has("drawindexed")
        || !part.one("ib")?.0.starts_with("resource")
    {
        return None;
    }
    // Require a direct, unconditional binding and an actual outfit selector
    // consumed by this exact first part. Never inject above a custom guard.
    let mut bound = false;
    let mut linked = false;
    for line in model.lines(part)? {
        let line = compact(&line);
        if !bound {
            let (field, _) = line.split_once('=')?;
            match field {
                "hash" | "handling" | "match_first_index" | "match_index_count"
                | "match_priority" => (),
                "ib" => bound = true,
                _ => return None,
            }
        } else if let Some((key, _)) = line.strip_prefix("if").and_then(|v| v.split_once("=="))
            && selectors.contains(key)
        {
            linked = true;
        }
    }
    (bound && linked).then_some((model.insertion(part, "ib")?, profile.label.as_str()))
}

pub(crate) fn relevant(hash: &str) -> bool {
    static HOOKS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
        PROFILES
            .iter()
            .filter(|p| supported(p) && p.label.ends_with(" Body"))
            .map(|p| p.ib)
            .collect()
    });
    HOOKS.contains(hash)
}

pub(crate) fn upgrade(
    path: &Path,
    data: &[u8],
    backup: &mut Backup,
    report: &mut Report,
) -> Option<Vec<u8>> {
    let all = sections(data);
    let model = Model::new(path.parent()?, data, &all, &backup.created);
    let (at, label) = shortcut_site(&model)?;
    let mut after = data.to_vec();
    let line = format!(
        "$active = 1 ; Mod Station keeps shortcuts active on indexed redraws{}",
        model.eol
    );
    after.splice(at..at, line.bytes());
    report.lines.push(format!(
        "Change   {label} · kept outfit shortcuts active when the game reuses a pose"
    ));
    report.fixes += 1;
    Some(after)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;

    // Minimal files with the same four body parts, independent selector,
    // activation reset and optional indexed bridge as a Summer Skies export.
    fn example(dir: &Path, rebuilt: bool, owner: &str) -> Result<String> {
        let mut ini = "[Constants]\nglobal $active = 0\nglobal persist $look = 0\n\
            [KeyChange]\ncondition = $active == 1\nkey = VK_P\ntype = cycle\n$look = 0,1\n\
            [Present]\npost $active = 0\n"
            .to_owned();
        for part in ["Body", "Hair"] {
            let p = PROFILES
                .iter()
                .find(|p| p.label == format!("{owner} {part}"))
                .unwrap();
            let skin = format!("Resource{part}Blend");
            let uv = format!("Resource{part}Texcoord");
            let pos = format!("Resource{part}Position");
            writeln!(
                ini,
                "[TextureOverride{part}Blend]\nhash = {}\nhandling = skip",
                p.blend
            )?;
            if rebuilt {
                writeln!(
                    ini,
                    "if DRAW_TYPE == 2 || DRAW_TYPE == 4\nvb1 = {uv}\nvb2 = {skin}\nchecktextureoverride = ib\nelif DRAW_TYPE == 1\nvb2 = {skin}"
                )?;
            } else {
                writeln!(ini, "vb2 = {skin}\nif DRAW_TYPE == 1")?;
            }
            writeln!(ini, "vb0 = {pos}\ndraw = 3, 0\n$active = 1\nendif")?;
            writeln!(
                ini,
                "[TextureOverride{part}Texcoord]\nhash = {}\nvb1 = {uv}",
                p.uv
            )?;
            writeln!(
                ini,
                "[TextureOverride{part}VertexLimitRaise]\nhash = {}\noverride_vertex_count = 3\noverride_byte_stride = 40",
                p.output
            )?;
            for &(start, _) in &p.parts {
                let ib = format!("Resource{part}IB{start}");
                writeln!(
                    ini,
                    "[TextureOverride{part}Part{start}]\nhash = {}\nmatch_first_index = {start}\nhandling = skip\nib = {ib}",
                    p.ib
                )?;
                if part == "Body" && start == 0 {
                    writeln!(
                        ini,
                        "if $look == 0\ndrawindexed = auto\nelse\ndrawindexed = 3, 0, 0\nendif"
                    )?;
                } else {
                    writeln!(ini, "drawindexed = auto")?;
                }
                writeln!(
                    ini,
                    "[{ib}]\ntype = Buffer\nformat = DXGI_FORMAT_R16_UINT\nfilename = {ib}.ib"
                )?;
                fs::write(dir.join(format!("{ib}.ib")), [0u8, 0, 1, 0, 2, 0])?;
            }
            for (name, stride) in [
                (pos, 40),
                (skin, 32),
                (uv, migrate::width(p.layout().unwrap().1)),
            ] {
                writeln!(
                    ini,
                    "[{name}]\ntype = Buffer\nstride = {stride}\nfilename = {name}.buf"
                )?;
                fs::write(dir.join(format!("{name}.buf")), vec![0u8; stride * 3])?;
            }
        }
        Ok(ini)
    }

    fn patch(dir: &Path, ini: &str) -> Option<String> {
        let mut backup = Backup {
            edits: vec![],
            created: vec![],
        };
        let after = upgrade(
            &dir.join("skin.ini"),
            ini.as_bytes(),
            &mut backup,
            &mut Report::default(),
        )?;
        assert!(backup.created.is_empty());
        String::from_utf8(after).ok()
    }

    #[test]
    fn cached_pose_keeps_existing_shortcuts_on_the_verified_outfit_only() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        for rebuilt in [true, false] {
            let ini = example(&dir, rebuilt, "BelleSummer")?.replace('\n', "\r\n");
            let after = patch(&dir, &ini).expect("supported outfit");
            let latch = "$active = 1 ; Mod Station keeps shortcuts active on indexed redraws\r\n";
            assert_eq!(
                after,
                ini.replace(
                    "ib = ResourceBodyIB0\r\n",
                    &format!("ib = ResourceBodyIB0\r\n{latch}")
                )
            );
            assert!(patch(&dir, &after).is_none());
        }
        Ok(())
    }

    #[test]
    fn wise_guarded_bridge_accepts_only_matching_unconditional_resets() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        let mut ini = example(&dir, false, "WiseSummer")?
            .replace("[Present]", "[Present]\npost $active = 0\n[Present]");
        for part in ["Body", "Hair"] {
            let original = format!("vb2 = Resource{part}Blend\n");
            let bridge = format!(
                "{original}if $\\ZZMIv1\\is_legacy == 0 && (DRAW_TYPE == 2 || DRAW_TYPE == 4)\n    vb1 = Resource{part}Texcoord\n    checktextureoverride = ib\nendif\n"
            );
            ini = ini.replace(&original, &bridge);
        }
        let after = patch(&dir, &ini).expect("Wise summer bridge");
        assert!(after.contains("ib = ResourceBodyIB0\n$active = 1"));
        assert_eq!(after.matches("post $active = 0").count(), 2);
        for bad in [
            ini.replacen("post $active = 0", "if $look\npost $active = 0\nendif", 1),
            ini.replacen("post $active = 0", "post $active = 1", 1),
            ini.replace("is_legacy == 0", "is_legacy == 1"),
            ini.replace("[TextureOverrideHairPart0]", "[UnusedHairPart0]"),
        ] {
            assert!(patch(&dir, &bad).is_none());
        }
        let unrelated = example(&dir, false, "Belle")?;
        assert!(patch(&dir, &unrelated).is_none());
        Ok(())
    }

    #[test]
    fn ambiguous_gates_incomplete_meshes_and_different_skin_keep_original_keys() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        let ini = example(&dir, true, "BelleSummer")?;
        for bad in [
            ini.replace("post $active = 0", "post $active = $active-1"),
            ini.replace("type = cycle", "type = hold"),
            ini.replace("if $look == 0", "if $another == 0"),
            ini.replace("if $look == 0", "if $active == 1"),
            ini.replace(
                "ib = ResourceBodyIB0",
                "if $look == 1\nib = ResourceBodyIB0\nendif",
            ),
            ini.replace("hash = 4bb8fccc", "hash = 76a50b18"),
            ini.replace("match_first_index = 45060", "match_first_index = 1234"),
            ini.replace("draw = 3, 0", "draw = 2, 0"),
            ini.replace("elif DRAW_TYPE == 1", "elif DRAW_TYPE == 4"),
            format!("{ini}[CommandListExtra]\n$active = 1\n"),
        ] {
            assert_ne!(bad, ini);
            assert!(patch(&dir, &bad).is_none());
        }
        fs::write(dir.join("ResourceBodyIB0.ib"), [0u8, 0, 1, 0, 3, 0])?;
        assert!(patch(&dir, &ini).is_none());
        Ok(())
    }
}
