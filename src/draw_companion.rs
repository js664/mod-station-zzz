//! Restore the game's own independent draws only for proven exporter omissions.
//! Preserve the supplied outfit, texture listeners and user controls.
use super::*;

// A recorded source can provide real, missing assets. Only the exact release
// checked against its archive may bypass that recovery path. Manual installs
// have no archive lookup and must still satisfy all the structural checks.
fn allow_fallback(audit: &Audit, expected: (u64, u64)) -> Option<()> {
    let Some(paths) = audit.files.get(".modmanager.json") else {
        return Some(());
    };
    let mut at_root = paths.iter().filter(|p| p.parent() == Some(&audit.root));
    let Some(path) = at_root.next() else {
        return Some(());
    };
    if at_root.next().is_some() || path.metadata().ok()?.len() > 1024 * 1024 {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let record: serde_json::Value =
        serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).ok()?;
    let source = &record["source"];
    if source.is_null() {
        return Some(());
    }
    (source["site"].as_str()?.eq_ignore_ascii_case("gamebanana")
        && source["modId"].as_u64()? == expected.0
        && source["fileId"].as_u64()? == expected.1)
        .then_some(())
}

fn complete_outfit(m: &Model, agent: &str) -> bool {
    ["Body", "Hair"].iter().all(|role| {
        let name = format!("{agent} {role}");
        let old = migrate::HISTORY
            .iter()
            .filter(|r| r.then.label == name)
            .map(|r| &r.then);
        PROFILES
            .iter()
            .filter(|p| p.label == name)
            .chain(old)
            .filter_map(|p| m.plan(p, false))
            .any(|plan| plan.high + 1 == plan.n && !plan.allocations.is_empty())
    })
}

pub(super) fn restore(m: &Model, audit: &Audit) -> Option<(Vec<u8>, String)> {
    if m.get("textureoverridelucysnoutposition").is_some()
        && let Some(repair) = lucy(m, audit, LUCY_GEOMETRY)
    {
        return Some(repair);
    }
    // Do not infer independence from a missing file or an override label.
    // The verified companion profiles have their own output and one draw.
    let mut matches = m
        .all
        .iter()
        .filter(|s| s.name.starts_with("textureoverride") && s.name.ends_with("amillionposition"));
    let pos = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let stem = pos
        .name
        .strip_prefix("textureoverride")?
        .strip_suffix("position")?;
    let profile = PROFILES.iter().find(|p| {
        p.label.strip_suffix(" Amillion").is_some_and(|agent| {
            stem.strip_suffix("amillion")
                .is_some_and(|s| s.eq_ignore_ascii_case(agent))
        }) && p.position == pos.value("hash")
    })?;
    let (agent, _) = profile.label.split_once(' ')?;
    allow_fallback(audit, (540496, 1344601))?;
    if !complete_outfit(m, agent) {
        return None;
    }
    let mut edits = vec![];
    release(m, audit, profile, None, &mut edits)?;
    let after = apply_fallback(m, edits, &[profile], |result| {
        complete_outfit(result, agent)
    })?;
    Some((
        after,
        format!(
            "{} · restored the game companion by removing the skip and four missing buffer links. Kept the custom hair, body and texture listener.",
            profile.label
        ),
    ))
}

// The original Lucy High Waisted 1346036 and its disabled backup both ask
// for full indexed draws for these parts but ship none of the eight files.
// Verify the ordered bytes of the twelve supplied geometry files, including
// their individual lengths, even on a manual install. Unrelated Lucy releases
// and player-edited meshes remain eligible for ordinary source recovery.
const LUCY_GEOMETRY: &str = "c873fe41e09190c528308b103233693aa7d3b00aea45568f18c2ddacbfe66695";
const LUCY_OUTFIT: [(&str, usize, usize, usize, usize); 3] = [
    // Part, vertices, skin stride, UV stride, index count.
    ("Body", 4082, 32, 24, 18096),
    ("Belt", 3014, 32, 20, 9006),
    ("Helmet", 1653, 8, 20, 5142),
];

fn lucy_outfit(m: &Model) -> bool {
    LUCY_OUTFIT.iter().all(|(role, n, _, _, _)| {
        let name = format!("Lucy {role}");
        PROFILES
            .iter()
            .find(|p| p.label == name)
            .and_then(|profile| m.plan(profile, false))
            .is_some_and(|plan| plan.n == *n && plan.high + 1 == *n && !plan.allocations.is_empty())
    })
}

fn lucy_geometry(m: &Model, audit: &Audit) -> Option<String> {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    for (part, n, skin, uv, indices) in LUCY_OUTFIT {
        let stem = format!("lucy{}", part.to_ascii_lowercase());
        for (resource, file, len) in [
            ("position", "position.buf", 40 * n),
            ("blend", "blend.buf", skin * n),
            ("texcoord", "texcoord.buf", uv * n),
            ("aib", "a.ib", indices * 4),
        ] {
            let name = format!("{stem}{file}");
            if m.get(&format!("resource{stem}{resource}"))?
                .value("filename")
                != name
            {
                return None;
            }
            let [path] = audit.files.get(&name)?.as_slice() else {
                return None;
            };
            let metadata = fs::symlink_metadata(path).ok()?;
            if path.parent() != Some(m.dir) || !metadata.is_file() || metadata.len() != len as u64 {
                return None;
            }
            digest.update(fs::read(path).ok()?);
        }
    }
    Some(format!("{:x}", digest.finalize()))
}

fn lucy(m: &Model, audit: &Audit, signature: &str) -> Option<(Vec<u8>, String)> {
    m.get("textureoverridelucyredclothposition")?;
    allow_fallback(audit, (563509, 1346036))?;
    if audit
        .files
        .iter()
        .filter(|(key, _)| key.ends_with(".ini") && !key.starts_with("disabled"))
        .map(|(_, paths)| paths.len())
        .sum::<usize>()
        != 1
        || !lucy_outfit(m)
        || lucy_geometry(m, audit)? != signature
    {
        return None;
    }
    let mut edits = vec![];
    let mut parts = vec![];
    for (label, count) in [("Lucy Snout", 694), ("Lucy RedCloth", 614)] {
        let profile = PROFILES.iter().find(|p| p.label == label)?;
        release(m, audit, profile, Some(count), &mut edits)?;
        parts.push(profile);
    }
    // Both independent draws must qualify. Never leave a partial fallback.
    let after = apply_fallback(m, edits, &parts, lucy_outfit)?;
    let message = concat!(
        "Lucy High Waisted · stock fallback for Snout and RedCloth. ",
        "The archive omits all eight mesh files. Restored both game draws ",
        "and kept their texture checks and the custom body, belt and helmet."
    );
    Some((after, message.to_owned()))
}

// Confirm the full legacy template before releasing the skip. Explicit hides,
// nonstandard draw commands, custom controls and partial assets are left alone.
fn release(
    m: &Model,
    audit: &Audit,
    profile: &Profile,
    draw: Option<usize>,
    edits: &mut Edits,
) -> Option<()> {
    let (_, part) = profile.label.split_once(' ')?;
    let part = part.to_ascii_lowercase();
    let name = profile.label.replace(' ', "").to_ascii_lowercase();
    let stem = name.as_str();
    let pos = m.get(&format!("textureoverride{stem}position"))?;
    let [(0, expected)] = profile.parts.as_slice() else {
        return None;
    };
    let count = draw_count(pos.value("draw"))?;
    if draw.is_some_and(|n| n != count)
        || count == 0
        || count > *expected
        || m.single(profile.position)?.start != pos.start
        || m.by_hash.contains_key(profile.blend)
        || m.by_hash.get(profile.ib)?.len() != 2
        || audit.files.keys().any(|name| name.contains(&part))
    {
        return None;
    }

    let ov = |suffix: &str| m.get(&format!("textureoverride{stem}{suffix}"));
    let uv = ov("texcoord")?;
    let out = ov("vertexlimitraise")?;
    let common = ov("ib")?;
    let a = ov("a")?;
    let tex = uv.value("hash");
    // Run before or after a previous version's UV migration.
    let known = tex == profile.uv
        || migrate::HISTORY.iter().any(|r| {
            r.now.label == profile.label
                && r.then.uv == tex
                && r.then.position == profile.position
                && r.then.output == profile.output
                && r.then.ib == profile.ib
        });
    if !known
        || m.single(tex)?.start != uv.start
        || m.single(profile.output)?.start != out.start
        || pos.fields.len() != 5
        || pos.value("handling") != "skip"
        || uv.fields.len() != 2
        || out.fields.len() != 1
        || common.fields.len() != 3
        || common.value("hash") != profile.ib
        || common.value("handling") != "skip"
        || common.value("drawindexed") != "auto"
        || a.fields.len() != 4
        || a.value("hash") != profile.ib
        || a.value("match_first_index") != "0"
        || a.value("run") != "commandlistskintexture"
    {
        return None;
    }
    // Another INI can depend on this draw without referring to its four
    // resources directly.
    if qualified_reads(audit)?.iter().any(|id| id.contains(stem))
        || audit
            .names
            .iter()
            .any(|name| name.contains(stem) && m.get(name).is_none())
    {
        return None;
    }
    let mut retire = vec![pos, uv, out, common];
    for (consumer, key, role, file_role, stride) in [
        (pos, "vb0", "position", "position.buf", 40),
        (pos, "vb2", "blend", "blend.buf", profile.skin_stride()),
        (
            uv,
            "vb1",
            "texcoord",
            "texcoord.buf",
            migrate::width(profile.layout()?.1),
        ),
        (a, "ib", "aib", "a.ib", 0),
    ] {
        let name = format!("resource{stem}{role}");
        let res = m.get(&name)?;
        if consumer.value(key) != name
            || res.value("type") != "buffer"
            || res.fields.len() != 3
            || res.value("filename") != format!("{stem}{file_role}")
            || !m.missing(res, audit)
            || !fs::symlink_metadata(m.dir.join(res.value("filename")))
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            || audit.resource_refs.get(&name) != Some(&1)
            || audit.bindings.get(&name) != Some(&1)
        {
            return None;
        }
        if stride == 0 {
            if mesh::index_width(res)? != 4 {
                return None;
            }
        } else if res.value("stride").parse::<usize>().ok()? != stride {
            return None;
        }
        retire.push(res);
    }
    for s in retire.iter().copied().chain([a]) {
        m.plain(s)?;
        if !m.callers(&s.name).is_empty() {
            return None;
        }
    }
    if m.all.iter().any(|s| {
        s.name.contains(stem) && s.start != a.start && retire.iter().all(|old| old.start != s.start)
    }) {
        return None;
    }
    for s in retire {
        m.retire(s, edits)?;
    }
    // Preserve the passive, part-scoped texture listener and any author notes.
    let value = a.one("ib")?.1;
    let at = m.data[..value.start].iter().rposition(|b| *b == b'\n')? + 1;
    edits.push((at..at, "; Mod Station stock fallback · ".into()));
    Some(())
}

fn apply_fallback(
    m: &Model,
    edits: Edits,
    parts: &[&Profile],
    valid_outfit: impl Fn(&Model) -> bool,
) -> Option<Vec<u8>> {
    let mut after = m.data.to_vec();
    if !splice(&mut after, edits) {
        return None;
    }
    let all = sections(&after);
    let result = Model::new(m.dir, &after, &all, &[]);
    for profile in parts {
        let passive = result.single(profile.ib)?;
        if passive.fields.len() != 3
            || passive.value("match_first_index") != "0"
            || passive.value("run") != "commandlistskintexture"
        {
            return None;
        }
    }
    valid_outfit(&result).then_some(after)
}

#[cfg(test)]
mod tests {
    use super::*;
    const COMPANION: &str = r#"[TextureOverrideNicoleAmillionPosition]
hash = 176bf3d7
handling = skip
vb0 = ResourceNicoleAmillionPosition
vb2 = ResourceNicoleAmillionBlend
draw = 632,0
[TextureOverrideNicoleAmillionTexcoord]
hash = 077c3500
vb1 = ResourceNicoleAmillionTexcoord
[TextureOverrideNicoleAmillionVertexLimitRaise]
hash = bb7fffe9
[TextureOverrideNicoleAmillionIB]
hash = 40e64ae2
handling = skip
drawindexed = auto
[TextureOverrideNicoleAmillionA]
hash = 40e64ae2
match_first_index = 0
run = CommandListSkinTexture
ib = ResourceNicoleAmillionAIB
; retain the author's comment
[ResourceNicoleAmillionPosition]
type = Buffer
stride = 40
filename = NicoleAmillionPosition.buf
[ResourceNicoleAmillionBlend]
type = Buffer
stride = 32
filename = NicoleAmillionBlend.buf
[ResourceNicoleAmillionTexcoord]
type = Buffer
stride = 20
filename = NicoleAmillionTexcoord.buf
[ResourceNicoleAmillionAIB]
type = Buffer
format = DXGI_FORMAT_R32_UINT
filename = NicoleAmillionA.ib
"#;

    fn outfit(root: &Path) -> Result<String> {
        let mut text = String::from("[KeyOutfit]\nkey=X\n$clothes=0,1\n");
        for role in ["Body", "Hair"] {
            let name = format!("Nicole {role}");
            let component = PROFILES.iter().find(|p| p.label == name).unwrap();
            let stem = format!("nicole{}", role.to_ascii_lowercase());
            text += &format!(
                "[TextureOverride{stem}Blend]\nhash={}\nhandling=skip\nvb2=Resource{stem}Blend\nif DRAW_TYPE == 1\nvb0=Resource{stem}Position\ndraw=3,0\nendif\n",
                component.blend
            );
            text += &format!(
                "[TextureOverride{stem}Texcoord]\nhash={}\nvb1=Resource{stem}Texcoord\n[TextureOverride{stem}VertexLimitRaise]\nhash={}\noverride_vertex_count=3\noverride_byte_stride=40\n",
                component.uv, component.output
            );
            for (file, stride) in [("position", 40), ("blend", 32), ("texcoord", 20)] {
                fs::write(root.join(format!("{stem}{file}.buf")), vec![0; stride * 3])?;
                text += &format!(
                    "[Resource{stem}{file}]\ntype=Buffer\nstride={stride}\nfilename={stem}{file}.buf\n"
                );
            }
            for (part, (first, _)) in ('a'..='z').zip(&component.parts) {
                fs::write(root.join(format!("{stem}{part}.ib")), [0, 0, 1, 0, 2, 0])?;
                text += &format!(
                    "[TextureOverride{stem}{part}]\nhash={}\nmatch_first_index={first}\nhandling=skip\nib=Resource{stem}{part}IB\ndrawindexed=auto\n[Resource{stem}{part}IB]\ntype=Buffer\nformat=DXGI_FORMAT_R16_UINT\nfilename={stem}{part}.ib\n",
                    component.ib
                );
            }
        }
        Ok(text)
    }
    fn audit_folder(root: &Path) -> Result<Audit> {
        let mut audit = Audit {
            root: root.to_owned(),
            ..Audit::default()
        };
        let mut configs = vec![];
        for file in WalkDir::new(root) {
            let f = file?;
            if !f.file_type().is_file() {
                continue;
            }
            let name = f.file_name().to_string_lossy().to_ascii_lowercase();
            if name.ends_with(".ini") {
                configs.push((f.path().to_owned(), fs::read(f.path())?));
            }
            audit
                .files
                .entry(name)
                .or_default()
                .push(f.path().to_owned());
        }
        index_configs(&configs, &mut audit);
        Ok(audit)
    }
    fn attempt(root: &Path, text: &str) -> Result<Option<Vec<u8>>> {
        let path = root.join("Nicole.ini");
        fs::write(&path, text)?;
        let mut audit = audit_folder(root)?;
        let Some(after) = clean(&path, text.as_bytes(), &mut audit) else {
            return Ok(None);
        };
        assert_eq!(audit.report.draw_fixes, 1);
        assert!(clean(&path, &after, &mut audit).is_none());
        Ok(Some(after))
    }

    #[test]
    fn restores_game_companion_only_and_preserves_every_outfit_control() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let base = outfit(&root)?;
        for uv in ["077c3500", "f9f810ed"] {
            let text = format!("{base}{}", COMPANION.replace("077c3500", uv));
            let out = attempt(&root, &text)?.unwrap();
            assert!(out.starts_with(base.as_bytes()));
            assert!(String::from_utf8_lossy(&out).contains("; retain the author's comment"));
            let active = sections(&out);
            let mut remaining = active.iter().filter(|s| s.name.contains("amillion"));
            let listener = remaining.next().unwrap();
            assert!(remaining.next().is_none());
            assert_eq!(listener.value("hash"), "40e64ae2");
            assert_eq!(listener.value("run"), "commandlistskintexture");
            assert!(!listener.has("handling") && !listener.has("ib"));
        }
        Ok(())
    }
    #[test]
    fn any_asset_custom_operation_or_external_consumer_blocks_the_fallback() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let base = outfit(&root)?;
        let complete = format!("{base}{COMPANION}");
        for bad in [
            COMPANION.to_owned(),
            complete.replace("632,0", "0,0"),
            complete.replace("077c3500", "12345678"),
            complete.replace("draw = 632,0", "draw = 632,0\n$active=1"),
            complete.replace("run = CommandListSkinTexture", "run = CommandListCustom"),
            complete.replace("handling = skip", "if $active\nhandling = skip\nendif"),
            complete.replace("ib = ResourceNicoleAmillionAIB", "ib = null"),
            format!(
                "{complete}[TextureOverrideNicoleAmillionADiffuse]\nhash=f86ffe2c\nthis=ResourceOther\n"
            ),
        ] {
            assert!(attempt(&root, &bad)?.is_none())
        }
        let alt = root.join("other");
        fs::create_dir(&alt)?;
        for file in [
            "NicoleAmillionPosition.buf",
            "AmillionA.ib",
            "NicoleAmillionTexcoordV2.buf",
        ] {
            fs::write(alt.join(file), [0; 32])?;
            assert!(attempt(&root, &complete)?.is_none());
            fs::remove_file(alt.join(file))?;
        }
        for other in [
            "[CommandListProxy]\nvb0=ResourceNicoleAmillionPosition",
            "[CommandListProxy]\nvb0=Resource\\Avatar\\NicoleAmillionPosition",
            "[CommandListProxy]\nrun=TextureOverride\\Avatar\\NicoleAmillionA",
            "[TextureOverrideNicoleAmillionADiffuse]\nhash=f86ffe2c\nthis=ResourceOther",
        ] {
            fs::write(alt.join("access.ini"), other)?;
            assert!(attempt(&root, &complete)?.is_none());
        }
        Ok(())
    }
    #[test]
    fn defer_other_recorded_archives_to_original_file_recovery() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let text = format!("{}{COMPANION}", outfit(&root)?);
        for id in [1344600, 1344601] {
            fs::write(
                root.join(".modmanager.json"),
                serde_json::to_vec(
                    &serde_json::json!({"source":{"site":"GameBanana","modId":540496,"fileId":id}}),
                )?,
            )?;
            assert_eq!(attempt(&root, &text)?.is_some(), id == 1344601);
        }
        fs::remove_file(root.join("nicolebodyblend.buf"))?;
        assert!(attempt(&root, &text)?.is_none());
        Ok(())
    }

    #[test]
    fn rollback_restores_the_original_companion_and_outfit_verbatim() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let ini = root.join("Nicole.ini");
        let source = format!("{}{COMPANION}", outfit(&root)?);
        let after = attempt(&root, &source)?.expect("matched omitted companion");
        let job = Backup {
            edits: vec![Change {
                path: ini.clone(),
                before: source.as_bytes().to_vec(),
                after: after.clone(),
            }],
            created: vec![],
        };
        let base = root.join("history");
        let revision = base.join("001");
        audit::snapshot(&job, &root, &revision)?;
        job.publish(&revision, 0)?;
        assert_eq!(fs::read(&ini)?, after);
        audit::rollback(&root, &base, &mut Report::default())?;
        assert_eq!(fs::read(ini)?, source.as_bytes());
        Ok(())
    }

    fn lucy_fixture(root: &Path) -> Result<(String, String)> {
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        let mut text = String::from("[KeyOutfit]\nkey=X\n$clothes=0,1\n");
        for (role, n, skin, uv, indices) in LUCY_OUTFIT {
            let name = format!("Lucy {role}");
            let p = PROFILES.iter().find(|p| p.label == name).unwrap();
            let stem = format!("lucy{}", role.to_ascii_lowercase());
            text += &format!(
                "[TextureOverride{stem}Blend]\nhash={}\nhandling=skip\nvb2=Resource{stem}Blend\nif DRAW_TYPE == 1\nvb0=Resource{stem}Position\ndraw={n},0\nendif\n",
                p.blend
            );
            text += &format!(
                "[TextureOverride{stem}Texcoord]\nhash={}\nvb1=Resource{stem}Texcoord\n[TextureOverride{stem}VertexLimitRaise]\nhash={}\noverride_vertex_count={n}\noverride_byte_stride=40\n",
                p.uv, p.output
            );
            for (file, stride) in [("position", 40), ("blend", skin), ("texcoord", uv)] {
                let stream = vec![0; stride * n];
                fs::write(root.join(format!("{stem}{file}.buf")), &stream)?;
                digest.update(stream);
                text += &format!(
                    "[Resource{stem}{file}]\ntype=Buffer\nstride={stride}\nfilename={stem}{file}.buf\n"
                );
            }
            let ib = (0..indices)
                .flat_map(|i| ((i % n) as u32).to_le_bytes())
                .collect::<Vec<_>>();
            fs::write(root.join(format!("{stem}a.ib")), &ib)?;
            digest.update(ib);
            text += &format!(
                "[TextureOverride{stem}A]\nhash={}\nmatch_first_index=0\nhandling=skip\nib=Resource{stem}AIB\ndrawindexed=auto\n[Resource{stem}AIB]\ntype=Buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename={stem}a.ib\n",
                p.ib
            );
        }
        for (part, count) in [("Snout", 694), ("RedCloth", 614)] {
            let label = format!("Lucy {part}");
            let p = PROFILES.iter().find(|p| p.label == label).unwrap();
            text += &COMPANION
                .replace("NicoleAmillion", &format!("Lucy{part}"))
                .replace("632,0", &format!("{count},0"))
                .replace("176bf3d7", p.position)
                .replace("077c3500", p.uv)
                .replace("bb7fffe9", p.output)
                .replace("40e64ae2", p.ib)
                .replace("stride = 32", &format!("stride = {}", p.skin_stride()));
        }
        Ok((text, format!("{:x}", digest.finalize())))
    }

    fn attempt_lucy(root: &Path, text: &str, signature: &str) -> Result<Option<(Vec<u8>, String)>> {
        fs::write(root.join("Lucy.ini"), text)?;
        let audit = audit_folder(root)?;
        let all = sections(text.as_bytes());
        let model = Model::new(root, text.as_bytes(), &all, &[]);
        // The shipping matcher must never accept this synthetic set of meshes.
        assert!(restore(&model, &audit).is_none());
        Ok(lucy(&model, &audit, signature))
    }

    #[test]
    fn lucy_keeps_both_texture_checks_and_every_supplied_mesh() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let (text, signature) = lucy_fixture(&root)?;
        let (after, line) =
            attempt_lucy(&root, &text, &signature)?.expect("complete matching outfit");
        assert!(line.contains("stock fallback") && line.contains("Snout and RedCloth"));
        let prefix = text
            .split_once("[TextureOverrideLucySnoutPosition]")
            .unwrap()
            .0;
        assert!(after.starts_with(prefix.as_bytes()));
        let all = sections(&after);
        let model = Model::new(&root, &after, &all, &[]);
        for ib in ["272dd7f6", "1fe6e084"] {
            let passive = model.single(ib).unwrap();
            assert_eq!(passive.fields.len(), 3);
            assert_eq!(passive.value("run"), "commandlistskintexture");
            assert!(!passive.has("handling") && !passive.has("ib"));
        }
        assert!(attempt_lucy(&root, std::str::from_utf8(&after)?, &signature)?.is_none());
        Ok(())
    }

    #[test]
    fn lucy_never_releases_an_explicit_hide_partial_pair_or_different_release() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let (text, signature) = lucy_fixture(&root)?;
        for bad in [
            text.replace("614,0", "0,0"),
            text.replace("694,0", "691,0"),
            text.replace("ib = ResourceLucyRedClothAIB", "ib = null"),
            text.replace("draw = 694,0", "draw = 694,0\n$active=1"),
            text.replace("run = CommandListSkinTexture", "run = CommandListCustom"),
            text.replace("filename = LucySnoutBlend.buf", "filename = Another.buf"),
            text.split_once("[TextureOverrideLucyRedClothPosition]")
                .unwrap()
                .0
                .to_owned(),
        ] {
            assert!(attempt_lucy(&root, &bad, &signature)?.is_none())
        }
        fs::write(root.join("LucyRedClothA.ib"), [0; 12])?;
        assert!(attempt_lucy(&root, &text, &signature)?.is_none());
        fs::remove_file(root.join("LucyRedClothA.ib"))?;
        for id in [1346035, 1346036] {
            fs::write(
                root.join(".modmanager.json"),
                serde_json::to_vec(
                    &serde_json::json!({"source":{"site":"GameBanana","modId":563509,"fileId":id}}),
                )?,
            )?;
            assert_eq!(
                attempt_lucy(&root, &text, &signature)?.is_some(),
                id == 1346036
            );
        }
        fs::write(root.join("lucybeltposition.buf"), vec![1; 3014 * 40])?;
        assert!(attempt_lucy(&root, &text, &signature)?.is_none());
        Ok(())
    }
}
