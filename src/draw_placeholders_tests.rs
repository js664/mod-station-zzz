//! Small, asset-free versions of zero-stream and orphan resource exports.
use super::*;

fn streams(dir: &Path, stem: &str) -> Result<String> {
    let mut out = String::new();
    for (suffix, stride) in [("position", 40), ("blend", 32), ("texcoord", 24)] {
        let file = format!("{stem}{suffix}.buf");
        fs::write(dir.join(&file), [])?;
        out +=
            &format!("[Resource{stem}{suffix}]\ntype=Buffer\nstride={stride}\nfilename={file}\n");
    }
    Ok(out)
}

fn indexed(stem: &str, hash: &str, offsets: &[usize]) -> String {
    let mut text =
        format!("[TextureOverride{stem}IB]\nhash={hash}\nhandling=skip\ndrawindexed=auto\n");
    for (i, start) in offsets.iter().enumerate() {
        let letter = (b'A' + i as u8) as char;
        text += &format!(
            "[TextureOverride{stem}{letter}]\nhash={hash}\nmatch_first_index={start}\nib=null\n"
        );
    }
    text
}

fn apply(dir: &Path, text: &str, other: &str) -> Option<String> {
    let path = dir.join("mod.ini");
    let mut audit = Audit::default();
    for entry in fs::read_dir(dir).ok()? {
        let file = entry.ok()?;
        audit
            .files
            .entry(file.file_name().to_str()?.to_ascii_lowercase())
            .or_default()
            .push(file.path());
    }
    index_configs(
        &[
            (path.clone(), text.as_bytes().to_vec()),
            (dir.join("other.ini"), other.as_bytes().to_vec()),
        ],
        &mut audit,
    );
    clean(&path, text.as_bytes(), &mut audit).map(|s| String::from_utf8(s).unwrap())
}

fn detector(dir: &Path) -> Result<String> {
    let hook = "[TextureOverrideEvelynJacketBlend]
hash=022d390f
handling=skip
vb2=ResourceEvelynJacketBlend
if DRAW_TYPE == 1
 vb0=ResourceEvelynJacketPosition
 draw=0,0
endif
 $active = 1 ; keep my keys
[TextureOverrideEvelynJacketTexcoord]
hash=8b3ed55f
vb1=ResourceEvelynJacketTexcoord
[TextureOverrideEvelynJacketVertexLimitRaise]
hash=1fb9dfe2
override_vertex_count=0
override_byte_stride=96
";
    Ok(hook.to_owned()
        + &indexed("evelynjacket", "bb6d1023", &[0])
        + &streams(dir, "evelynjacket")?)
}

#[test]
fn keep_active_marker_on_the_original_override() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let text = detector(&dir)?.replace('\n', "\r\n");
    let fixed = apply(&dir, &text, "").unwrap();
    let all = sections(fixed.as_bytes());
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].name, "textureoverrideevelynjacketblend");
    assert_eq!(all[0].value("hash"), "022d390f");
    assert_eq!(all[0].fields.len(), 2);
    assert_eq!(all[0].value("$active"), "1");
    assert!(fixed.contains(" $active = 1 ; keep my keys\r\n"));
    assert_eq!(all[1].value("handling"), "skip");
    assert_eq!(all[1].value("ib"), "null");
    assert_eq!(all[1].value("match_first_index"), "0");
    assert!(!all[1].has("drawindexed"));
    assert!(apply(&dir, &fixed, "").is_none());
    Ok(())
}

#[test]
fn leave_conditional_live_or_truncated_geometry_alone() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let text = detector(&dir)?;
    for s in [
        text.replace("endif\n $active = 1", " $active = 1\nendif"),
        text.replace("$active = 1", "$active = $mode"),
        text.replace("draw=0,0", "draw=1,0"),
        text.replace("ib=null", "ib=ResourceEvelynJacketAIB"),
        text.replace("ib=null", "if $outfit\nib=null\nendif"),
        text.replace("match_first_index=0", "match_first_index=3"),
        text.replace("ib=null", "ib=null\ndrawindexed=3,0,0"),
        text.replace("override_vertex_count=0", "override_vertex_count=1"),
    ] {
        assert!(apply(&dir, &s, "").is_none());
    }
    assert!(
        apply(
            &dir,
            &text,
            "[CommandListOther]\nvb0=ResourceEvelynJacketPosition"
        )
        .is_none()
    );
    fs::write(dir.join("evelynjacketblend.buf"), [1; 32])?;
    assert!(apply(&dir, &text, "").is_none());
    fs::remove_file(dir.join("evelynjacketblend.buf"))?;
    assert!(apply(&dir, &text, "").is_none());
    Ok(())
}

#[test]
fn clean_only_a_complete_unbound_trio_with_explicit_nulls() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let text = "[TextureOverrideLucySnoutVertexLimitRaise]\nhash=9328313b\n".to_owned()
        + &indexed("lucysnout", "272dd7f6", &[0])
        + &streams(&dir, "lucysnout")?;
    let fixed = apply(&dir, &text, "").unwrap();
    let all = sections(fixed.as_bytes());
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].value("handling"), "skip");
    assert_eq!(all[0].value("ib"), "null");
    assert!(apply(&dir, &fixed, "").is_none());
    assert!(
        apply(
            &dir,
            &text,
            "[CommandListHidden]\nvb1 = ResourceLucySnoutTexcoord"
        )
        .is_none()
    );
    assert!(apply(&dir, &text, "[TextureOverrideVariant]\nhash=5fb8059e").is_none());
    assert!(
        apply(
            &dir,
            &text.replace("ib=null", "ib=ResourceLucySnoutAIB"),
            ""
        )
        .is_none()
    );
    fs::write(dir.join("lucysnouttexcoord.buf"), [1; 24])?;
    assert!(apply(&dir, &text, "").is_none());
    Ok(())
}

fn older(stem: &str, pos: &str, uv: &str, out: &str) -> String {
    format!(
        "[TextureOverride{stem}Position]
hash={pos}
handling=skip
vb0=Resource{stem}Position
vb2=Resource{stem}Blend
draw=0,0
[TextureOverride{stem}Texcoord]
hash={uv}
vb1=Resource{stem}Texcoord
[TextureOverride{stem}VertexLimitRaise]
hash={out}
"
    )
}

#[test]
fn recognize_a_legacy_hidden_face_only_with_all_current_parts() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let text = older("manatoface", "d5156714", "0fd41a37", "ef07f453")
        + &indexed("manatoface", "f987f156", &[0, 1674, 8850])
        + &streams(&dir, "manatoface")?;
    let fixed = apply(&dir, &text, "").unwrap();
    let all = sections(fixed.as_bytes());
    assert_eq!(all.len(), 3);
    assert!(
        all.iter()
            .all(|s| s.value("handling") == "skip" && s.value("ib") == "null")
    );
    assert!(apply(&dir, &text.replace("8850", "8851"), "").is_none());
    assert!(apply(&dir, &text.replace("0fd41a37", "eeeeeeef"), "").is_none());
    assert!(apply(&dir, &text.replace("d5156714", "4e68e014"), "").is_none());
    Ok(())
}

#[test]
fn unlisted_companion_preserves_blanket_skip_and_requires_an_avatar() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let text = older("grassgrass", "caf85a10", "819b5e61", "5982e9b5")
        + &indexed("grassgrass", "e37cc451", &[0])
        + &streams(&dir, "grassgrass")?
        + "[ResourceGrassGrassAIB]\ntype=Buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename=grassgrassa.ib\n";
    fs::write(dir.join("grassgrassa.ib"), [])?;
    let owner = "[TextureOverrideMain]\nhash=f987f156\n[TextureOverrideOutput]\nhash=ef07f453\n";
    let fixed = apply(&dir, &text, owner).unwrap();
    let all = sections(fixed.as_bytes());
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].value("handling"), "skip");
    assert!(!all[0].has("match_first_index"));
    assert!(!all[0].has("drawindexed"));
    assert_eq!(all[1].value("ib"), "null");
    assert!(apply(&dir, &fixed, owner).is_none());
    let standalone = apply(&dir, &text, "").unwrap_or_else(|| text.clone());
    assert!(
        sections(standalone.as_bytes())
            .iter()
            .any(|s| s.has("draw"))
    );
    fs::write(dir.join("grassgrassa.ib"), [0; 12])?;
    assert!(apply(&dir, &text, owner).is_none());
    Ok(())
}

#[test]
fn merged_orphan_requires_a_bound_sibling_and_no_expression_references() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    fs::create_dir(dir.join("0"))?;
    let text = "[ResourceBelleBodyAIB.0]
type=Buffer
format=DXGI_FORMAT_R32_UINT
filename=./0/BelleBodyA.ib
[CommandListBelleHairA]
ib=ResourceBelleHairAIB.0
[ResourceBelleHairAIB.0]
type=Buffer
format=DXGI_FORMAT_R32_UINT
filename=./0/BelleHairA.ib
";
    assert!(apply(&dir, text, "").is_none());
    fs::write(dir.join("0/bellehaira.ib"), [1; 12])?;
    let fixed = apply(&dir, text, "").unwrap();
    assert_eq!(sections(fixed.as_bytes()).len(), 2);
    assert!(
        apply(
            &dir,
            text,
            "[CommandListOther]\nif ResourceBelleBodyAIB.0 == null\nendif"
        )
        .is_none()
    );
    assert!(
        apply(
            &dir,
            &text.replace("ResourceBelleBodyAIB.0", "ResourceBelleBodyAIB.1"),
            ""
        )
        .is_none()
    );
    assert!(
        apply(
            &dir,
            &text.replace("ib=ResourceBelleHairAIB.0", "ib=null"),
            ""
        )
        .is_none()
    );
    let paired = "[TextureOverrideOrphie&MagusLegsA]
hash=80017921
; ib=ResourceOrphie&MagusLegsAIB
[ResourceOrphie&MagusLegsAIB]
type=Buffer
format=DXGI_FORMAT_R32_UINT
filename=orphie&maguslegsa.ib
";
    assert!(apply(&dir, paired, "").is_some());
    assert!(
        apply(
            &dir,
            paired,
            "[CommandListOther]\nif ResourceOrphie&MagusLegsAIB == null\nendif"
        )
        .is_none()
    );
    Ok(())
}

#[test]
fn relink_only_a_whole_renamed_component_and_verify_the_corrected_draw() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let mut text = older("vonlycaonextra", "ffbc21b0", "911a4bae", "a11680ef")
        .replace("draw=0,0", "draw=508,0\n$active=1")
        + &indexed("vonlycaonextra", "5e710f36", &[0]).replace(
            "ib=null",
            "run=CommandListSkinTexture\nib=ResourceVonLycaonExtraAIB",
        );
    for (suffix, stride) in [("position", 40), ("blend", 32), ("texcoord", 28)] {
        fs::write(
            dir.join(format!("lycaonmask{suffix}.buf")),
            vec![0; 495 * stride],
        )?;
        text += &format!(
            "[ResourceVonLycaonExtra{suffix}]\ntype=Buffer\nstride={stride}\nfilename=VonLycaonExtra{suffix}.buf\n"
        );
    }
    text += "[ResourceVonLycaonExtraAIB]\ntype=Buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename=VonLycaonExtraA.ib\n";
    assert!(apply(&dir, &text, "").is_none());
    text += "[ResourceLycaonMaskAIB]\ntype=Buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename=LycaonMaskA.ib\n";
    let ib = dir.join("lycaonmaska.ib");
    let mut bytes = vec![0; 1296 * 4];
    bytes[..4].copy_from_slice(&494u32.to_le_bytes());
    fs::write(&ib, &bytes)?;
    let fixed = apply(&dir, &text, "").unwrap();
    let mut result = fixed.clone().into_bytes();
    let mut report = Report::default();
    super::super::apply(&dir.join("mod.ini"), &mut result, &mut report, &[], false);
    let all = sections(&result);
    let model = Model::new(&dir, &result, &all, &[]);
    let blend = model.single("8a7db58c").unwrap();
    assert_eq!(draw_count(blend.value("draw")), Some(495));
    assert_eq!(blend.value("$active"), "1");
    assert_eq!(report.meshes.get("a11680ef").map(|v| v.0), Some(495));
    assert_eq!(
        all.iter()
            .filter(|s| s.value("filename").starts_with("lycaonmask"))
            .count(),
        5
    );
    assert!(apply(&dir, &text, "[CommandListOther]\nib=ResourceLycaonMaskAIB").is_none());
    assert!(
        apply(
            &dir,
            &text.replace(
                "filename=LycaonMaskA.ib",
                "filename=LycaonMaskA.ib\nstride=32"
            ),
            ""
        )
        .is_none()
    );
    assert!(apply(&dir, &fixed, "").is_none());
    assert!(
        apply(
            &dir,
            &text,
            "[CommandListOther]\nvb0=ResourceVonLycaonExtraPosition"
        )
        .is_none()
    );
    for variant in [
        text.replace("ffbc21b0", "00000001"),
        text.replace("draw=508,0", "draw=0,0"),
        text.replace("draw=508,0", "if $outfit\ndraw=508,0\nendif"),
        text.replace("stride=28", "stride=24"),
        text.replace("match_first_index=0", "match_first_index=3"),
    ] {
        assert!(apply(&dir, &variant, "").is_none());
    }
    // A null override may retire its unused IB declaration independently.
    // It may never adopt or activate the substitute geometry.
    let hidden = text.replace("ib=ResourceVonLycaonExtraAIB", "ib=null");
    let still_hidden = apply(&dir, &hidden, "").unwrap_or(hidden);
    let unchanged = sections(still_hidden.as_bytes());
    assert_eq!(
        unchanged
            .iter()
            .filter(|s| s.value("filename").starts_with("lycaonmask"))
            .count(),
        1
    );
    assert!(
        unchanged
            .iter()
            .any(|s| s.value("filename") == "vonlycaonextraposition.buf")
    );
    assert!(
        sections(still_hidden.as_bytes())
            .iter()
            .any(|s| s.value("ib") == "null")
    );
    for high in [493u32, 495] {
        bytes[..4].copy_from_slice(&high.to_le_bytes());
        fs::write(&ib, &bytes)?;
        assert!(apply(&dir, &text, "").is_none());
    }
    bytes[..4].copy_from_slice(&494u32.to_le_bytes());
    fs::write(&ib, &bytes[..1293 * 4])?;
    assert!(apply(&dir, &text, "").is_none());
    fs::write(&ib, &bytes)?;
    fs::write(dir.join("vonlycaonextrablend.buf"), [1; 32])?;
    assert!(apply(&dir, &text, "").is_none());
    Ok(())
}

#[test]
fn unbound_numbered_ib_requires_the_right_profile_slot_and_null_part() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let text = "[TextureOverride_IB_8a7ae9c2_头发_Component2]
hash=8a7ae9c2
match_first_index=8292
ib=null
[Resource_8a7ae9c2_Component2]
type=Buffer
format=DXGI_FORMAT_R32_UINT
filename=buffer/8a7ae9c2-component2.buf
";
    let fixed = apply(&dir, text, "").unwrap();
    let all = sections(fixed.as_bytes());
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].value("ib"), "null");
    for variant in [
        text.replace("8292", "0"),
        text.replace("ib=null", "ib=ResourceOther"),
        text.replace("ib=null", "if $outfit\nib=null\nendif"),
        text.replace("component2.buf", "component1.buf"),
        text.replace("8a7ae9c2", "00000001"),
    ] {
        assert!(apply(&dir, &variant, "").is_none());
    }
    assert!(
        apply(
            &dir,
            text,
            "[CommandListOther]\nib = Resource_8a7ae9c2_Component2"
        )
        .is_none()
    );
    Ok(())
}

#[test]
fn retire_only_unbound_missing_reflection_textures() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let text = "[ResourceManatoBodyAReflectionMap]\nfilename=ManatoBodyAReflection.dds\n";
    let result = apply(&dir, text, "").expect("declaration is unused");
    assert!(result.contains("; Mod Station retired"));
    assert!(result.contains("filename=ManatoBodyAReflection.dds"));
    let consumer = "[CommandListOther]\nps-t6=ResourceManatoBodyAReflectionMap";
    assert!(apply(&dir, text, consumer).is_none());
    fs::write(dir.join("manatobodyareflection.dds"), [1; 132])?;
    assert!(apply(&dir, text, "").is_none());
    Ok(())
}

#[test]
fn retire_unbound_recolor_aliases_only_with_matching_character_evidence() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let text = "[TextureOverrideHugoVladIB]
hash=b4765894
run=CommandListSkinTexture
[ResourceHugoVladMedalsAIB]
type=Buffer
format=DXGI_FORMAT_R32_UINT
filename=HugoVladMedalsA.ib
";
    assert!(apply(&dir, text, "").is_some());
    assert!(apply(&dir, &text.replace("b4765894", "8a7ae9c2"), "").is_none());
    assert!(
        apply(
            &dir,
            text,
            "[CommandListOther]\nib=ResourceHugoVladMedalsAIB"
        )
        .is_none()
    );
    let legacy = "[TextureOverrideBody]
hash=ced49ff8
ib=ResourceNoTailIB
[ResourceNoTailIB]
type=Buffer
format=DXGI_FORMAT_R32_UINT
filename=body.ib
[ResourceNoTailVB]
type=Buffer
format=DXGI_FORMAT_R32_UINT
filename=ced49ff8nt.vb0
";
    assert!(apply(&dir, legacy, "").is_none());
    fs::write(dir.join("body.ib"), [1; 12])?;
    assert!(apply(&dir, legacy, "").is_some());
    assert!(apply(&dir, legacy, "[CommandListOther]\nvb0=ResourceNoTailVB").is_none());
    Ok(())
}

#[test]
fn keep_a_deliberate_hide_with_nonempty_hair_and_textures_intact() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let mut text = older("billyhair", "5783253e", "5d6b7415", "3e4c0174")
        .replace("draw=0,0", "draw=1768,0\n$active=1")
        + &indexed("billyhair", "21e98aeb", &[0]);
    for (suffix, stride) in [("position", 40), ("blend", 32), ("texcoord", 20)] {
        fs::write(
            dir.join(format!("billyhair{suffix}.buf")),
            vec![0; 1768 * stride],
        )?;
        text += &format!(
            "[ResourceBillyHair{suffix}]\ntype=Buffer\nstride={stride}\nfilename=BillyHair{suffix}.buf\n"
        );
    }
    text += "[ResourceBillyHairAIB]\ntype=Buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename=BillyHairA.ib\n[TextureOverrideBillyHairADiffuse]\nhash=0475db07\nthis=ResourceBillyHairADiffuse\n[ResourceBillyHairADiffuse]\nfilename=BillyHairADiffuse.dds\n";
    let mut indices = vec![0; 6759 * 4];
    indices[..4].copy_from_slice(&1767u32.to_le_bytes());
    fs::write(dir.join("billyhaira.ib"), indices)?;
    fs::write(dir.join("billyhairadiffuse.dds"), [1; 132])?;
    assert!(apply(&dir, &text, "").is_none());
    Ok(())
}

fn modern_empty(dir: &Path, stem: &str, hashes: [&str; 4], parts: &[usize]) -> Result<String> {
    let [blend, tex, out, ib] = hashes;
    let mut text = format!(
        "[TextureOverride{stem}Blend]
hash={blend}
handling=skip
vb2=Resource{stem}Blend
if DRAW_TYPE == 1
 vb0=Resource{stem}Position
 draw=0,0
endif
$active=1
[TextureOverride{stem}Texcoord]
hash={tex}
vb1=Resource{stem}Texcoord
[TextureOverride{stem}VertexLimitRaise]
hash={out}
override_vertex_count=0
override_byte_stride=96
"
    );
    text += &indexed(stem, ib, parts);
    text += &streams(dir, stem)?;
    Ok(text)
}

#[test]
fn keep_the_exact_null_face_when_an_old_hair_stream_was_retired() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let empty = modern_empty(
        &dir,
        "benhair",
        ["18d26bd2", "893553e3", "7e77201a", "9c4f1a9a"],
        &[0],
    )?
    .replace("$active=1", "")
    .replace("ib=null", "run=CommandListSkinTexture\nib=null");
    assert!(apply(&dir, &empty, "").is_none());
    let text = "[TextureOverrideBenBodyIB]\nhash=94288cca\n".to_owned() + &empty;
    let fixed = apply(&dir, &text, "").unwrap();
    let all = sections(fixed.as_bytes());
    assert_eq!(all.len(), 2);
    assert_eq!(all[1].value("hash"), "9c4f1a9a");
    assert_eq!(all[1].value("handling"), "skip");
    assert_eq!(all[1].value("ib"), "null");
    assert_eq!(all[1].value("run"), "commandlistskintexture");
    assert!(apply(&dir, &text.replace("18d26bd2", "18d26bd3"), "").is_none());
    assert!(apply(&dir, &text.replace("ib=null", "ib=ResourceBenHairAIB"), "").is_none());
    assert!(apply(&dir, &fixed, "").is_none());
    Ok(())
}

#[test]
fn independent_sibling_variants_keep_both_hidden_parts_and_migrate_their_ids() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let mut audit = Audit {
        root: dir.clone(),
        ..Default::default()
    };
    let mut configs = vec![];
    for folder in ["cape", "no_cape"] {
        let variant = dir.join(folder);
        fs::create_dir(&variant)?;
        let text = modern_empty(
            &variant,
            "yixuanback",
            ["55638d51", "f05da93a", "d000beae", "0219df6e"],
            &[0, 66],
        )?;
        let path = variant.join("variant.ini");
        fs::write(&path, &text)?;
        for entry in fs::read_dir(&variant)? {
            let file = entry?;
            audit
                .files
                .entry(file.file_name().to_str().unwrap().to_ascii_lowercase())
                .or_default()
                .push(file.path());
        }
        configs.push((path, text.into_bytes()));
    }
    index_configs(&configs, &mut audit);
    for (path, data) in &configs {
        let fixed = clean(path, data, &mut audit).unwrap();
        let all = sections(&fixed);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].value("hash"), "d89da8eb");
        assert_eq!(all[0].value("$active"), "1");
        for (hook, offset) in all[1..].iter().zip(["0", "66"]) {
            assert_eq!(hook.value("hash"), "1630f2d0");
            assert_eq!(hook.value("match_first_index"), offset);
            assert_eq!(hook.value("handling"), "skip");
            assert_eq!(hook.value("ib"), "null");
        }
        assert!(clean(path, &fixed, &mut audit).is_none());
    }
    let (a, b) = (&configs[0], &configs[1]);
    let other = std::str::from_utf8(&b.1)?.replace("draw=0,0", "draw=1,0");
    fs::write(&b.0, other)?;
    assert!(clean(&a.0, &a.1, &mut audit).is_none());
    fs::write(&b.0, &b.1)?;
    fs::write(dir.join("no_cape/yixuanbackposition.buf"), [1; 40])?;
    assert!(clean(&a.0, &a.1, &mut audit).is_none());
    Ok(())
}

#[test]
fn empty_single_stream_keeps_the_ink_detector_and_refuses_a_live_ib() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let text = "[TextureOverrideYixuanJewel]\nhash=24481cb5\nvb0=ResourceYixuanJewel\n$active=1\n"
        .to_string()
        + &indexed("yixuanjewel", "0fdae851", &[0])
        + "[ResourceYixuanJewel]\ntype=Buffer\nstride=32\nfilename=yixuanjewel.buf\n[ResourceYixuanJewelAIB]\ntype=Buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename=yixuanjewela.ib\n";
    fs::write(dir.join("yixuanjewel.buf"), [])?;
    fs::write(dir.join("yixuanjewela.ib"), [])?;
    let fixed = apply(&dir, &text, "").unwrap();
    let all = sections(fixed.as_bytes());
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].value("$active"), "1");
    assert!(!all[0].has("vb0"));
    assert_eq!(all[1].value("ib"), "null");
    assert_eq!(all[1].value("handling"), "skip");
    assert!(apply(&dir, &fixed, "").is_none());
    fs::write(dir.join("yixuanjewela.ib"), [1; 12])?;
    assert!(apply(&dir, &text, "").is_none());
    Ok(())
}

#[test]
fn merged_visible_and_hidden_arms_remain_independent() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let mut text = "[KeySwap]
key=k
condition=$active==1
type=cycle
$swapvar=0,1
[TextureOverrideAntonCoatPosition]
hash=9f0a8d2e
run=CommandListCoatPosition
$active=1
[TextureOverrideAntonCoatTexcoord]
hash=1727e9e4
run=CommandListCoatTexcoord
[TextureOverrideAntonCoatVertexLimitRaise]
hash=112ccbbd
[TextureOverrideAntonCoatIB]
hash=a21fcee4
run=CommandListCoatIB
[TextureOverrideAntonCoatA]
hash=a21fcee4
match_first_index=0
run=CommandListSkinTexture
run=CommandListCoatA
[CommandListCoatPosition]
if $swapvar == 0
handling=skip
vb0=ResourceAntonCoatPosition.0
vb2=ResourceAntonCoatBlend.0
draw=3,0
else if $swapvar == 1
handling=skip
vb0=ResourceAntonCoatPosition.1
vb2=ResourceAntonCoatBlend.1
draw=0,0
endif
[CommandListCoatTexcoord]
if $swapvar == 0
vb1=ResourceAntonCoatTexcoord.0
else if $swapvar == 1
vb1=ResourceAntonCoatTexcoord.1
endif
[CommandListCoatIB]
if $swapvar == 0
handling=skip
drawindexed=auto
else if $swapvar == 1
handling=skip
drawindexed=auto
endif
[CommandListCoatA]
if $swapvar == 0
run=CommandListSkinTexture
ib=ResourceAntonCoatAIB.0
else if $swapvar == 1
ib=null
endif
"
    .to_owned();
    for (slot, count) in [(0, 3), (1, 0)] {
        let folder = dir.join(slot.to_string());
        fs::create_dir(&folder)?;
        for (suffix, stride) in [("position", 40), ("blend", 32), ("texcoord", 24)] {
            fs::write(
                folder.join(format!("coat{suffix}.buf")),
                vec![0; count * stride],
            )?;
            text += &format!(
                "[ResourceAntonCoat{suffix}.{slot}]\ntype=Buffer\nstride={stride}\nfilename=./{slot}/coat{suffix}.buf\n"
            );
        }
        fs::write(folder.join("coat.ib"), &[0, 0, 1, 0, 2, 0][..count * 2])?;
        text += &format!(
            "[ResourceAntonCoatAIB.{slot}]\ntype=Buffer\nformat=DXGI_FORMAT_R16_UINT\nfilename=./{slot}/coat.ib\n"
        );
    }
    let fixed = apply(&dir, &text, "").unwrap();
    let all = sections(fixed.as_bytes());
    let model = Model::new(&dir, fixed.as_bytes(), &all, &[]);
    let p = PROFILES.iter().find(|p| p.label == "Anton Jacket").unwrap();
    let visible = model.variants(p).unwrap();
    assert_eq!((visible.n, visible.high, visible.edits.len()), (3, 2, 0));
    let hook = model.single(p.blend).unwrap();
    assert_eq!(hook.value("$active"), "1");
    let skin = model.switch(hook, "draw").unwrap();
    assert!(skin.arms[1].entry.fields.is_empty());
    let ib = model
        .switch(model.get("textureoverrideantoncoata").unwrap(), "ib")
        .unwrap();
    assert_eq!(ib.arms[0].entry.value("drawindexed"), "auto");
    assert_eq!(ib.arms[1].entry.value("ib"), "null");
    assert!(!ib.arms[1].entry.has("drawindexed"));
    assert_eq!(model.get("keyswap").unwrap().value("$swapvar"), "0,1");
    assert!(apply(&dir, &fixed, "").is_none());
    for variant in [
        text.replace("draw=0,0", "draw=1,0"),
        text.replace("ib=null", "ib=ResourceAntonCoatAIB.1"),
        text.replacen("else if $swapvar == 1", "else if $swapvar == 2", 1),
        text.replace("draw=3,0", "draw=2,0"),
        text.replace("ResourceAntonCoatBlend.1", "ResourceAntonCoatBlend.2"),
    ] {
        assert!(apply(&dir, &variant, "").is_none());
    }
    assert!(
        apply(
            &dir,
            &text,
            "[CommandListShared]\nvb0=ResourceAntonCoatPosition.1"
        )
        .is_none()
    );
    fs::write(dir.join("1/coat.ib"), [1; 6])?;
    assert!(apply(&dir, &text, "").is_none());
    Ok(())
}

#[test]
fn unused_negative_index_requires_the_original_active_counterpart() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let src = "[TextureOverrideLucyHelmetA]\nhash=a0ed04de\nmatch_first_index=0\nrun=CommandListNoHelmet\n\
        [CommandListNoHelmet]\nif $swapvar == 0\nib=ResourceLucyHelmetAIB\nelse if $swapvar == 1\nib=null\nendif\n\
        [ResourceLucyHelmetAIB]\ntype=Buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename=LucyHelmetA.ib\n\
        [ResourceLucyNoHelmetAIB]\ntype=Buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename=LucyNoHelmetA.ib\n";
    assert!(apply(&dir, src, "").is_none());
    fs::write(dir.join("lucyhelmeta.ib"), [0u8; 12])?;
    let first = apply(&dir, src, "").expect("unreferenced empty selector");
    let cfg = sections(first.as_bytes());
    assert!(cfg.iter().any(|s| s.name == "resourcelucyhelmetaib"));
    assert!(!cfg.iter().any(|s| s.name == "resourcelucynohelmetaib"));
    assert!(apply(&dir, &first, "").is_none());
    assert!(
        apply(
            &dir,
            src,
            "[CommandListOther]\nib=ResourceLucyNoHelmetAIB\n"
        )
        .is_none()
    );
    assert!(
        apply(
            &dir,
            &src.replace("ib=null", "ib=ResourceLucyNoHelmetAIB"),
            ""
        )
        .is_none()
    );
    Ok(())
}
