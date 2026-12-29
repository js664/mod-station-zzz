use super::*;

fn write_map(dir: &Path, name: &str) -> Result<()> {
    let mut image = [0u8; 144];
    if name.ends_with(".png") {
        image[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        image[12..16].copy_from_slice(b"IHDR");
        image[19] = 1;
        image[23] = 1;
    } else {
        image[..8].copy_from_slice(b"DDS |\0\0\0");
        image[12] = 1;
        image[16] = 1;
    }
    fs::write(dir.join(name), image)?;
    Ok(())
}

fn audit(root: &Path, configs: &[(PathBuf, Vec<u8>)]) -> Result<Audit> {
    let mut audit = Audit {
        root: root.to_owned(),
        ..Default::default()
    };
    for entry in WalkDir::new(root) {
        let e = entry?;
        if e.file_type().is_file() {
            audit
                .files
                .entry(e.file_name().to_str().unwrap().to_ascii_lowercase())
                .or_default()
                .push(e.path().canonicalize()?);
        }
    }
    index_configs(configs, &mut audit);
    Ok(audit)
}

fn route(root: &Path, initial: &str) -> Result<(String, usize)> {
    let path = root.join("outfit.ini");
    let mut data = initial.as_bytes().to_vec();
    let mut a = audit(root, &[(path.clone(), data.clone())])?;
    apply(&path, &mut data, &mut a, &[]);
    let count = a.report.fixes;
    let before = data.clone();
    index_configs(&[(path.clone(), data.clone())], &mut a);
    apply(&path, &mut data, &mut a, &[]);
    assert_eq!(before, data, "a second attempt changed the first repair");
    assert_eq!(count, a.report.fixes);
    Ok((String::from_utf8(data)?, count))
}

const LISTENERS: &str = "[TextureOverride-HairIB]
hash = 53cdac6c
run = CommandListSkinTexture
[TextureOverride-LegsIB]
hash = 92f33156
run = CommandListSkinTexture
";
const SHARED: &str = "[TextureOverrideHairDiffuse]
hash = da673df0
this = ResourceHairDiffuse
[ResourceHairDiffuse]
filename = hair.dds
";

#[test]
fn respects_existing_passive_listeners_and_ignores_other_offsets() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    write_map(&root, "hair.dds")?;
    let input = format!("{LISTENERS}{SHARED}").replace('\n', "\r\n");
    let (text, n) = route(&root, &input)?;
    assert_eq!(n, 1);
    assert_eq!(text.matches("run = CommandListSkinTexture").count(), 2);
    assert_eq!(
        text.matches("run = CommandList\\ZZMI\\SetTextures").count(),
        2
    );
    assert_eq!(text.matches("match_first_index = 0\r\n").count(), 2);
    assert_eq!(
        text.matches("Resource\\ZZMI\\Diffuse = ref resourcehairdiffuse\r\n")
            .count(),
        2
    );
    assert!(!text.contains("match_first_index = 4368"));
    for bad in [
        input.replace("92f33156", "00000000"),
        input.replacen("run = CommandListSkinTexture", "handling = skip", 1),
    ] {
        assert_eq!(route(&root, &bad)?, (bad, 0));
    }
    Ok(())
}

#[test]
fn astra_colour_pair_never_uses_a_colour_image_as_lighting() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    for tag in ["", "R"] {
        let dir = root.join(format!("pack{tag}"));
        fs::create_dir(&dir)?;
        let input = format!(
            "{LISTENERS}[TextureOverrideAstraLegsADiffuse]
hash=da673df0
this=ResourceAstraLegsADiffuse
[TextureOverrideAstraHairADiffuse]
hash=34aad3b4
this=ResourceAstra{tag}LegsADiffuse
[ResourceAstraLegsADiffuse]
filename=AstraYao{tag}LegsADiffuse.png
"
        );
        write_map(&dir, &format!("AstraYao{tag}LegsADiffuse.png"))?;
        assert_eq!(route(&dir, &input)?, (input.clone(), 0));
        write_map(&dir, &format!("AstraYao{tag}HairADiffuse.png"))?;
        let (text, n) = route(&dir, &input)?;
        assert_eq!(n, 1);
        let all = sections(text.as_bytes());
        assert!(
            !all.iter()
                .any(|s| matches!(s.value("hash"), "34aad3b4" | "da673df0")
                    || s.has(r"resource\zzmi\lightmap"))
        );
        for (hash, part) in [("53cdac6c", "hair"), ("92f33156", "legs")] {
            let part_section = all
                .iter()
                .find(|s| s.value("hash") == hash && s.value("match_first_index") == "0")
                .unwrap();
            assert_eq!(
                part_section.value(r"resource\zzmi\diffuse"),
                format!("ref resourceastra{part}adiffuse")
            );
        }
    }
    Ok(())
}

const MESH: &str = r"[TextureOverrideHairIB]
hash=53cdac6c
handling=skip
[TextureOverrideHairA]
hash=53cdac6c
match_first_index=0
run=CommandListSkinTexture
ib=ResourceIndex
Resource\ZZMI\MaterialMap=ref ResourceMaterial
run=CommandList\ZZMI\SetTextures
drawindexed=3,0,0
[TextureOverrideLegsA]
hash=92f33156
match_first_index=0
handling=skip
run=CommandListSkinTexture
ib=ResourceIndex
drawindexed=auto
[ResourceIndex]
format=r16_uint
filename=triangle.ib
[ResourceMaterial]
filename=mat.dds
";

#[test]
fn merges_aliases_before_existing_set_and_draw_only_once() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    for name in ["hair.dds", "mat.dds", "lighting.dds"] {
        write_map(&root, name)?;
    }
    fs::write(root.join("triangle.ib"), [0, 0, 1, 0, 2, 0])?;
    let input = format!(
        "{MESH}{SHARED}[TextureOverrideHairOther]
hash=7a507e4a
this=ResourceHairDiffuse
[TextureOverrideLightMap]
hash=34aad3b4
this=ResourceLight
[ResourceLight]
filename=lighting.dds
[TextureOverrideMaterial]
hash=0be99d44
this=ResourceMaterial
"
    );
    let (text, n) = route(&root, &input)?;
    assert_eq!(n, 3);
    let all = sections(text.as_bytes());
    assert_eq!(all.iter().filter(|s| s.has("drawindexed")).count(), 2);
    assert!(!all.iter().any(|s| s.has("this")));
    for part in all.iter().filter(|s| s.has("drawindexed")) {
        let runs: Vec<_> = part.fields.iter().filter(|(k, _, _)| k == "run").collect();
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[1].1, SET);
        assert!(runs[1].2.end < part.one("drawindexed").unwrap().1.start);
        for key in ["diffuse", "materialmap", "lightmap"] {
            let at = part.one(&format!("resource\\zzmi\\{key}")).unwrap().1;
            assert!(part.one("ib").unwrap().1.end < at.start && at.end < runs[1].2.start);
        }
    }
    let base = format!("{MESH}{SHARED}");
    for bad in [
        base.replace(r"Resource\ZZMI\MaterialMap", r"Resource\ZZMI\Diffuse"),
        base.replace("drawindexed=auto", "if $optional\ndrawindexed=auto\nendif"),
        format!("{base}[TextureOverrideLow]\nhash=7a507e4a\nthis=ResourceMaterial\n"),
        base.replace("3,0,0", "6,0,0"),
    ] {
        assert_eq!(route(&root, &bad)?, (bad, 0));
    }
    Ok(())
}

#[test]
fn conditional_switch_keeps_keys_and_branch_scope() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    write_map(&root, "outfit_a.dds")?;
    write_map(&root, "outfit_b.dds")?;
    let input = "[KeyBody]
key = 9
type = cycle
$body = 0,1
[TextureOverrideBodyIB]
hash = 4586e530
run = CommandListSkinTexture
$active = 1
[TextureOverrideBodyDiffuse]
hash = fe06152c
if $body == 0
    this = ResourceBodyA ; keep this comment
endif
if $body == 1
    this = ResourceBodyB
endif
[ResourceBodyA]
filename = outfit_a.dds
[ResourceBodyB]
filename = outfit_b.dds
";
    let (text, n) = route(&root, input)?;
    assert_eq!(n, 1);
    assert!(text.contains("key = 9\ntype = cycle\n$body = 0,1"));
    assert!(text.contains("hash = 4586e530\nmatch_first_index = 0"));
    assert!(text.contains("; keep this comment"));
    for (i, key) in [(0, 'A'), (1, 'B')] {
        assert!(text.contains(&format!(
            "if $body == {i}\n    Resource\\ZZMI\\Diffuse = ref ResourceBody{key}"
        )));
    }
    assert_eq!(
        text.matches("run = CommandList\\ZZMI\\SetTextures").count(),
        2
    );
    for bad in [
        input.replace("body == 1", "body == 0"),
        input.replace("body == 1", "other == 1"),
        input.replace("outfit_b.dds", "missing.dds"),
    ] {
        assert_eq!(route(&root, &bad)?, (bad, 0));
    }
    Ok(())
}

#[test]
fn no_lighter_bindings_on_an_unrelated_anby_outfit() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t
        .path()
        .canonicalize()?
        .join("Others")
        .join("DISABLED_AnbyEula");
    fs::create_dir_all(&root)?;
    write_map(&root, "anby.dds")?;
    let input = "[TextureOverrideAnbyBodyANormalmap]\nhash=d9a12c0a\nthis=ResourceAnbyBodyANormalMap\n[ResourceAnbyBodyANormalMap]\nfilename=anby.dds\n";
    assert_eq!(route(&root, input)?, (input.into(), 0));
    Ok(())
}

fn split_config(root: &Path) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    let tex = root.join("Textures");
    let mesh = root.join("Body");
    fs::create_dir_all(&tex)?;
    fs::create_dir_all(&mesh)?;
    let mut maps = String::new();
    for hash in ["06cb1413", "1e794b69"] {
        let name = format!("0f82a13e_{hash}_normalmap.dds");
        write_map(&tex, &name)?;
        maps += &format!(
            "[TextureOverride_{hash}]\nhash={hash}\nthis=Resource_Texture_{hash}\n[Resource_Texture_{hash}]\nfilename={name}\n"
        );
    }
    let mut body = "[TextureOverride0f82a13eBlend]
hash=3b80154c
handling=skip
vb0=ResourceP
vb2=ResourceB
draw=3,0
[TextureOverride0f82a13eTexcoord]
hash=4bb45448
vb1=ResourceT
[TextureOverride0f82a13eVertexLimitRaise]
hash=f1cba806
override_vertex_count=3
override_byte_stride=40
"
    .to_owned();
    for (name, stride) in [("p", 40), ("t", 24), ("b", 32)] {
        fs::write(mesh.join(format!("{name}.buf")), vec![1; 3 * stride])?;
        body += &format!("[Resource{name}]\ntype=buffer\nstride={stride}\nfilename={name}.buf\n");
    }
    for (part, offset) in [("head", 0), ("body", 42927)] {
        fs::write(mesh.join(format!("{part}.ib")), [0, 0, 1, 0, 2, 0])?;
        body += &format!(
            "[TextureOverride0f82a13e{part}]
hash=8b240678
handling=skip
match_first_index={offset}
checktextureoverride=ps-t3
checktextureoverride=ps-t4
checktextureoverride=ps-t5
ib=Resource{part}
drawindexed=auto
[Resource{part}]
format=r16_uint
filename={part}.ib
"
        );
    }
    Ok(vec![
        (tex.join("Texture.ini"), maps.into_bytes()),
        (mesh.join("0f82a13e.ini"), body.into_bytes()),
    ])
}

#[test]
fn shared_default_normal_maps_stay_distinct_between_parts_and_files() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    let mut configs = split_config(&root)?;
    let a = audit(&root, &configs)?;
    let mut actions = vec![vec![]; 2];
    let mut report = Report::default();
    assert!(link_package(
        &mut configs,
        &a,
        &mut actions,
        &mut report,
        &[]
    ));
    assert_eq!(report.fixes, 2);
    assert!(!sections(&configs[0].1).iter().any(|s| s.has("this")));
    let all = sections(&configs[1].1);
    for (i, id) in [("0", "1e794b69"), ("42927", "06cb1413")] {
        let s = all
            .iter()
            .find(|s| s.value("match_first_index") == i)
            .unwrap();
        let name = format!("resourcemodstationmap{id}");
        assert_eq!(s.value(r"resource\zzmi\normalmap"), format!("ref {name}"));
        assert_eq!(s.value("run"), SET);
        assert!(s.one("run").unwrap().1.end < s.one("drawindexed").unwrap().1.start);
        let resource = all.iter().find(|s| s.name == name).unwrap();
        assert_eq!(
            root.join("Body")
                .join(resource.value("filename"))
                .canonicalize()?,
            root.join("Textures")
                .join(format!("0f82a13e_{id}_normalmap.dds"))
        );
    }
    let refreshed = audit(&root, &configs)?;
    assert!(!link_package(
        &mut configs,
        &refreshed,
        &mut actions,
        &mut report,
        &[]
    ));
    Ok(())
}

#[test]
fn ambiguous_or_out_of_range_split_draws_leave_all_inis_unchanged() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    let original = split_config(&root)?;
    let mut configs = original.clone();
    configs.push((root.join("duplicate.ini"), configs[1].1.clone()));
    let mut actions = vec![vec![]; 3];
    let mut report = Report::default();
    let first = configs.clone();
    let a = audit(&root, &configs)?;
    assert!(!link_package(
        &mut configs,
        &a,
        &mut actions,
        &mut report,
        &[]
    ));
    assert_eq!(configs, first);
    let mut configs = original.clone();
    fs::write(root.join("Body/body.ib"), [0, 0, 1, 0, 3, 0])?;
    let a = audit(&root, &configs)?;
    assert!(!link_package(
        &mut configs,
        &a,
        &mut actions,
        &mut report,
        &[]
    ));
    assert_eq!(configs, original);
    assert!(actions.iter().all(Vec::is_empty));
    assert_eq!(report.fixes, 0);
    Ok(())
}
#[test]
fn old_sibling_mesh_waits_for_migration_and_accepts_staged_buffers() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    let mut configs = split_config(&root)?;
    let target = configs[1].1.clone();
    configs[1].1 = String::from_utf8(target.clone())?
        .replace("8b240678", "0f82a13e")
        .into_bytes();
    // Another verified sibling proves the owner before the body is migrated.
    configs.push((
        root.join("hair.ini"),
        b"[TextureOverrideHair]\nhash=89299f56\n".to_vec(),
    ));
    let mut a = audit(&root, &configs)?;
    let mut maps = configs[0].1.clone();
    apply(&configs[0].0, &mut maps, &mut a, &[]);
    assert_eq!(
        maps, configs[0].1,
        "old IB pending in a sibling must not create duplicate handlers"
    );
    configs[1].1 = String::from_utf8(target)?
        .replace("filename=t.buf", "filename=modstation-uv-stage.buf")
        .into_bytes();
    let a = audit(&root, &configs)?;
    let staged = [(root.join("Body/modstation-uv-stage.buf"), vec![1; 3 * 24])];
    let mut actions = vec![vec![]; 3];
    let mut report = Report::default();
    assert!(!link_package(
        &mut configs,
        &a,
        &mut actions,
        &mut report,
        &[]
    ));
    assert!(link_package(
        &mut configs,
        &a,
        &mut actions,
        &mut report,
        &staged
    ));
    assert_eq!(report.fixes, 2);
    assert!(
        !sections(&configs[0].1)
            .iter()
            .any(|s| s.has("this") || s.has("match_first_index"))
    );
    assert_eq!(
        sections(&configs[1].1)
            .iter()
            .filter(|s| s.has(r"resource\zzmi\normalmap"))
            .count(),
        2
    );
    Ok(())
}

#[test]
fn low_resolution_alias_requires_the_same_local_image() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    write_map(&root, "face.dds")?;
    write_map(&root, "alternate.dds")?;
    let input = "[TextureOverrideFaceIB]
hash=51831437
run=CommandListSkinTexture
[TextureOverrideFace]
hash=c41341b2
this=ResourceFace
[TextureOverrideFaceLow]
hash=77670042
this=ResourceFace
[ResourceFace]
filename=face.dds
[ResourceOther]
filename=alternate.dds
";
    let (text, n) = route(&root, input)?;
    assert_eq!(n, 1);
    assert_eq!(
        text.matches("Resource\\ZZMI\\Diffuse = ref resourceface")
            .count(),
        1
    );
    let conflicting = input.replacen("this=ResourceFace", "this=ResourceOther", 1);
    assert_eq!(route(&root, &conflicting)?, (conflicting, 0));
    Ok(())
}
#[test]
fn legacy_emission_commands_remain_in_order_and_are_not_duplicated() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    write_map(&root, "emission.dds")?;
    write_map(&root, "normal.dds")?;
    fs::write(root.join("triangle.ib"), [0, 0, 1, 0, 2, 0])?;
    let fx = r"$\rabbitfx\brightness = 3
ps-t17 = ResourceGlow
run = CommandList\RabbitFX\Run";
    let input = format!(
        "[TextureOverrideBodyA]
hash=3371580a
handling=skip
match_first_index=0
run=CommandListSkinTexture
ib=ResourceIndex
{fx}
drawindexed=auto
[TextureOverrideBodyB]
hash=3371580a
handling=skip
match_first_index=55206
run=CommandListSkinTexture
ib=ResourceIndex
drawindexed=auto
[TextureOverrideBodyANormalMap]
hash=56b5953e
this=ResourceNormal
[ResourceIndex]
format=r16_uint
filename=triangle.ib
[ResourceGlow]
filename=emission.dds
[ResourceNormal]
filename=normal.dds
"
    );
    let (text, n) = route(&root, &input)?;
    assert_eq!(n, 1);
    assert_eq!(text.matches(fx).count(), 1);
    assert!(text.contains(&format!(
        "run = CommandList\\ZZMI\\SetTextures\n{fx}\ndrawindexed=auto"
    )));
    assert_eq!(text.matches("Resource\\ZZMI\\NormalMap").count(), 2);
    let unknown = input.replace("RabbitFX", "CustomEffect");
    assert_eq!(route(&root, &unknown)?, (unknown, 0));
    Ok(())
}

#[test]
fn recolour_does_not_add_passive_listeners_for_omitted_parts() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    write_map(&root, "289f4c58-bc7_unorm.dds")?;
    let input = "[TextureOverrideBodyIB]
hash=e74620b5
run=CommandListSkinTexture
[TextureOverrideExtra1Diffuse]
hash=289f4c58
this=ResourceExtra1Diffuse
[ResourceExtra1Diffuse]
filename=289f4c58-bc7_unorm.dds
";
    let (text, n) = route(&root, input)?;
    assert_eq!(n, 1);
    assert_eq!(text.matches("Resource\\ZZMI\\NormalMap").count(), 1);
    assert!(!text.contains("5f803336"));
    assert!(text.contains("hash = e74620b5\nmatch_first_index = 0"));
    Ok(())
}

#[test]
fn shared_reference_with_identical_consumers_across_skins_can_update_directly() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    write_map(&root, "hair.dds")?;
    let input = "[TextureOverrideHairIB]
hash=d5ca0411
run=CommandListSkinTexture
[TextureOverrideHairDiffuse]
hash=28005a5b
this=ResourceHairDiffuse
[ResourceHairDiffuse]
filename=hair.dds
";
    let (text, n) = route(&root, input)?;
    assert_eq!(n, 1);
    assert_eq!(text, input.replace("28005a5b", "e366dd6a"));
    Ok(())
}
#[test]
fn shared_merged_map_requires_the_same_file_and_valid_geometry_in_every_branch() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    write_map(&root, "normal.dds")?;
    write_map(&root, "alternate.dds")?;
    let mut input = String::from(
        "[TextureOverrideBodyBlend]
hash=ad8e1d95
run=CommandListBlend
[TextureOverrideBodyTexcoord]
hash=38b31082
run=CommandListUV
[TextureOverrideBodyVertexLimitRaise]
hash=2c856fbc
override_vertex_count=3
override_byte_stride=40
[TextureOverrideBodyIB]
hash=3afb3865
handling=skip
[TextureOverrideBodyA]
hash=3afb3865
match_first_index=0
run=CommandListBodyA
[TextureOverrideBodyANormalMap]
hash=e71d134f
run=CommandListBodyANormalMap
[CommandListBodyANormalMap]
this=ResourceBodyANormalMap.0
",
    );
    let mut skin = String::from("[CommandListBlend]\n");
    let mut uv = String::from("[CommandListUV]\n");
    let mut part = String::from("[CommandListBodyA]\n");
    for i in [0, 1] {
        let selector = if i == 0 {
            "if $swapvar == 0\n"
        } else {
            "else if $swapvar == 1\n"
        };
        skin += &format!(
            "{selector}handling=skip
if DRAW_TYPE == 2 || DRAW_TYPE == 4
vb1=ResourceBodyTexcoord.{i}
vb2=ResourceBodyBlend.{i}
checktextureoverride=ib
elif DRAW_TYPE == 1
vb0=ResourceBodyPosition.{i}
vb2=ResourceBodyBlend.{i}
draw=3,0
endif
"
        );
        uv += &format!("{selector}vb1=ResourceBodyTexcoord.{i}\n");
        part += &format!(
            "{selector}run=CommandListSkinTexture\nib=ResourceBodyAIB.{i}\ndrawindexed=auto\n"
        );
        fs::write(root.join(format!("{i}.ib")), [0, 0, 1, 0, 2, 0])?;
        input += &format!(
            "[ResourceBodyAIB.{i}]\nformat=r16_uint\nfilename={i}.ib\n[ResourceBodyANormalMap.{i}]\nfilename=normal.dds\n"
        );
        for (role, width) in [("position", 40), ("blend", 32), ("texcoord", 28)] {
            fs::write(root.join(format!("{role}{i}.buf")), vec![1; 3 * width])?;
            input += &format!("[ResourceBody{role}.{i}]\nstride={width}\nfilename={role}{i}.buf\n");
        }
    }
    for list in [&skin, &uv, &part] {
        input += list;
        input += "endif\n";
    }
    let (text, n) = route(&root, &input)?;
    assert_eq!(n, 1);
    assert_eq!(
        text.matches("Resource\\ZZMI\\NormalMap = ref resourcebodyanormalmap.0")
            .count(),
        2
    );
    assert_eq!(
        text.matches("run = CommandList\\ZZMI\\SetTextures\ndrawindexed=auto")
            .count(),
        2
    );
    let differing = input.replacen("filename=normal.dds", "filename=alternate.dds", 1);
    assert_eq!(route(&root, &differing)?, (differing, 0));
    fs::write(root.join("1.ib"), [0, 0, 1, 0, 3, 0])?;
    assert_eq!(route(&root, &input)?, (input, 0));
    Ok(())
}
#[test]
fn competing_texture_resolutions_do_not_pick_a_winner() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    write_map(&root, "hair.dds")?;
    write_map(&root, "hair-other.dds")?;
    let input = format!(
        "{LISTENERS}{SHARED}[TextureOverrideLow]\nhash=2daa2443\nthis=ResourceOther\n[ResourceOther]\nfilename=hair-other.dds\n"
    );
    assert_eq!(route(&root, &input)?, (input, 0));
    let quoted = format!("{LISTENERS}{SHARED}").replace("hair.dds", "\"hair.dds\"");
    assert_eq!(route(&root, &quoted)?.1, 1);
    Ok(())
}

fn current_normal_config(dir: &Path, part: &str) -> Result<(PathBuf, Vec<u8>)> {
    let p = PROFILES
        .iter()
        .find(|p| p.label == format!("Lighter {part}"))
        .unwrap();
    let component = format!("lighter{part}").to_lowercase();
    let mut input = format!(
        "[TextureOverride{component}Blend]
hash={}
handling=skip
vb0=ResourceP
vb2=ResourceB
draw=3,0
[TextureOverride{component}Texcoord]
hash={}
vb1=ResourceT
[TextureOverride{component}VertexLimitRaise]
hash={}
override_vertex_count=3
override_byte_stride=40
[TextureOverride{component}A]
hash={}
match_first_index=0
handling=skip
run=CommandListSkinTexture
ib=ResourceIndex
drawindexed=auto
[TextureOverride{component}ANormalMap]
hash=ebac056e
this=Resource{component}ANormalMap
[Resource{component}ANormalMap]
filename={component}.dds
[ResourceIndex]
format=r16_uint
filename=triangle.ib
",
        p.blend, p.uv, p.output, p.ib
    );
    for (name, stride) in [
        ("p", 40),
        ("t", migrate::width(p.layout().unwrap().1)),
        ("b", 32),
    ] {
        let file = format!("{component}-{name}.buf");
        fs::write(dir.join(&file), vec![1; 3 * stride])?;
        input += &format!("[Resource{name}]\ntype=buffer\nstride={stride}\nfilename={file}\n");
    }
    write_map(dir, &format!("{component}.dds"))?;
    fs::write(dir.join("triangle.ib"), [0, 0, 1, 0, 2, 0])?;
    Ok((dir.join(format!("{part}.ini")), input.into_bytes()))
}

#[test]
fn distinct_defaults_must_all_be_localizable_before_any_global_is_removed() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    let mut configs = vec![
        current_normal_config(&root, "Body")?,
        current_normal_config(&root, "Hair")?,
    ];
    let mut report = Report::default();
    let mut actions = vec![vec![]; 2];
    let original = configs.clone();
    let a = audit(&root, &configs)?;
    assert!(link_package(
        &mut configs,
        &a,
        &mut actions,
        &mut report,
        &[]
    ));
    assert_eq!(report.fixes, 2);
    for (i, component) in ["lighterbody", "lighterhair"].into_iter().enumerate() {
        let all = sections(&configs[i].1);
        assert!(all.iter().all(|s| s.value("hash") != "ebac056e"));
        let part = all.iter().find(|s| s.has("drawindexed")).unwrap();
        assert_eq!(
            part.value(r"resource\zzmi\normalmap"),
            format!("ref resource{component}anormalmap")
        );
    }
    let refreshed = audit(&root, &configs)?;
    assert!(!link_package(
        &mut configs,
        &refreshed,
        &mut actions,
        &mut report,
        &[]
    ));
    for case in ["filename=lighterbody.dds", "filename=missing.dds"] {
        let mut copy = original.clone();
        copy[1].1 = String::from_utf8(copy[1].1.clone())?
            .replace("filename=lighterhair.dds", case)
            .into_bytes();
        let initial = copy.clone();
        let a = audit(&root, &copy)?;
        assert!(!link_package(&mut copy, &a, &mut actions, &mut report, &[]));
        assert_eq!(copy, initial);
    }
    let mut copy = original;
    copy[1].1 = String::from_utf8(copy[1].1.clone())?
        .replace("drawindexed=auto", "if $show\ndrawindexed=auto\nendif")
        .into_bytes();
    let initial = copy.clone();
    let a = audit(&root, &copy)?;
    assert!(!link_package(&mut copy, &a, &mut actions, &mut report, &[]));
    assert_eq!(copy, initial);
    Ok(())
}
#[test]
fn historical_passive_listener_rejects_an_unknown_offset_or_duplicate_target() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    let input = "[TextureOverrideLighter.Head.IB]\nhash = 039f30cf\nrun = CommandListSkinTexture\nmatch_priority = 0\n";
    assert_eq!(
        route(&root, input)?,
        (input.replace("039f30cf", "dcc7bb78"), 1)
    );
    for extra in [
        "match_first_index = 0\n",
        "[TextureOverrideOther]\nhash = dcc7bb78\nrun = CommandListSkinTexture\n",
    ] {
        let bad = format!("{input}{extra}");
        assert_eq!(route(&root, &bad)?, (bad, 0));
    }
    Ok(())
}

#[test]
fn obsolete_alias_with_existing_binding_retires_only_the_old_hook() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    write_map(&root, "map.dds")?;
    fs::write(root.join("triangle.ib"), [0, 0, 1, 0, 2, 0])?;
    let input = r"[TextureOverrideCaesarBodyA]
hash=92061e5e
match_first_index=0
run=CommandListSkinTexture
ib=ResourceIndex
Resource\ZZMI\NormalMap=ref ResourceMap
run=CommandList\ZZMI\SetTextures
drawindexed=3,0,0
[ResourceIndex]
format=r16_uint
filename=triangle.ib
[ResourceMap]
filename=map.dds
[TextureOverrideCaesar.BodyA.NormalMap.1024]
hash=8cdf95d0
this=ResourceMap
";
    let (text, n) = route(&root, input)?;
    assert_eq!(n, 1);
    assert!(
        text.starts_with(
            input
                .split("[TextureOverrideCaesar.BodyA.NormalMap.1024]")
                .next()
                .unwrap()
        )
    );
    assert_eq!(text.matches("SetTextures").count(), 1);
    assert!(
        sections(text.as_bytes())
            .iter()
            .all(|s| s.value("hash") != "8cdf95d0")
    );
    Ok(())
}
fn single_geometry(root: &Path, component: &str, ib: &str) -> Result<String> {
    let p = PROFILES.iter().find(|p| p.ib == ib).unwrap();
    let mut input = format!(
        "[TextureOverride{component}Blend]
hash={}
handling=skip
vb0=Resource{component}P
vb2=Resource{component}B
draw=3,0
[TextureOverride{component}Texcoord]
hash={}
vb1=Resource{component}T
[TextureOverride{component}VertexLimitRaise]
hash={}
override_vertex_count=3
override_byte_stride=40
[TextureOverride{component}IB]
hash={ib}
handling=skip
[Resource{component}AIB]
format=r16_uint
filename=triangle.ib
",
        p.blend, p.uv, p.output
    );
    for (name, stride) in [
        ("p", 40),
        ("t", migrate::width(p.layout().unwrap().1)),
        ("b", p.skin_stride()),
    ] {
        let filename = format!("{component}{name}.buf").to_ascii_lowercase();
        fs::write(root.join(&filename), vec![1; 3 * stride])?;
        input += &format!(
            "[Resource{component}{name}]\ntype=buffer\nstride={stride}\nfilename={filename}\n"
        );
    }
    fs::write(root.join("triangle.ib"), [0, 0, 1, 0, 2, 0])?;
    Ok(input)
}

#[test]
fn nested_clothing_switches_keep_every_draw_and_skip() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    write_map(&root, "map.dds")?;
    let geometry = single_geometry(&root, "RinaBody", "2825da1e")?;
    let branches = "if $skirt == 0
    drawindexed = 3,0,0
    if $lace == 0
       drawindexed = 3,0,0
    else if $lace == 1
       handling = skip
    endif
else if $skirt == 1
    drawindexed = 3,0,0
endif
";
    let input = format!(
        "{geometry}[TextureOverrideRinaBodyA]
hash=2825da1e
match_first_index=0
run=CommandListSkinTexture
ib=ResourceRinaBodyAIB
{branches}[TextureOverrideRinaBodyANormalMap]
hash=97637a8f
this=ResourceRinaBodyANormalMap
[ResourceRinaBodyANormalMap]
filename=map.dds
"
    );
    let (text, n) = route(&root, &input)?;
    assert_eq!(n, 1);
    assert!(text.contains(&format!("Resource\\ZZMI\\NormalMap = ref resourcerinabodyanormalmap\nrun = CommandList\\ZZMI\\SetTextures\n{branches}")));
    for bad in [
        input.replace("$lace == 1", "$unknown == 1"),
        input.replacen("drawindexed = 3,0,0", "drawindexed = 6,0,0", 1),
        input.replace("if $lace == 0", "if $lace == 0\nps-t4=ResourceOther"),
        input.replace("else if $skirt == 1", "else if $skirt == 0"),
    ] {
        assert_eq!(route(&root, &bad)?, (bad, 0));
    }
    Ok(())
}

#[test]
fn named_default_requires_the_same_component_file_draw_and_mesh() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    write_map(&root, "astrabodyanormalmap.dds")?;
    write_map(&root, "generic.dds")?;
    let geometry = single_geometry(&root, "AstraBody", "7a110804")?;
    let input = format!(
        "{geometry}[TextureOverrideAstraBodyA]
hash=7a110804
match_first_index=0
run=CommandListSkinTexture
ib=ResourceAstraBodyAIB
drawindexed=auto
[TextureOverrideAstraBodyANormalMap]
hash=d9a12c0a
this=ResourceAstraBodyANormalMap
[ResourceAstraBodyANormalMap]
filename=astrabodyanormalmap.dds
"
    );
    let (text, n) = route(&root, &input)?;
    assert_eq!(n, 1);
    assert!(text.contains("Resource\\ZZMI\\NormalMap = ref resourceastrabodyanormalmap"));
    assert!(!text.contains("8899e0fd"));
    for bad in [
        input.replace("filename=astrabodyanormalmap.dds", "filename=generic.dds"),
        input.replace("7a110804", "8899e0fd"),
        input.replace(
            "TextureOverrideAstraBodyANormalMap",
            "TextureOverride_d9a12c0a",
        ),
        input.replace("draw=3,0", "draw=2,0"),
    ] {
        assert_eq!(route(&root, &bad)?, (bad, 0));
    }
    Ok(())
}

#[test]
fn an_explicitly_disabled_listener_remains_disabled() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    write_map(&root, "map.dds")?;
    fs::write(root.join("triangle.ib"), [0, 0, 1, 0, 2, 0])?;
    let hair = "[TextureOverrideHairIB]
hash=53cdac6c
handling=skip
drawindexed=auto
[TextureOverrideHairA]
hash=53cdac6c
match_first_index=0
if 0 == 1
 run=CommandListSkinTexture
endif
ib=ResourceIndex
[TextureOverrideHairB]
hash=53cdac6c
match_first_index=4368
if 0 == 1
 run=CommandListSkinTexture
endif
ib=ResourceIndex
";
    let input = format!(
        r"{hair}[TextureOverrideLegsA]
hash=92f33156
handling=skip
match_first_index=0
run=CommandListSkinTexture
ib=ResourceIndex
Resource\ZZMI\LightMap=ref ResourceMap
run=CommandList\ZZMI\SetTextures
drawindexed=auto
[TextureOverrideHairA.LightMap.1024]
hash=c47a524a
this=ResourceMap
[ResourceMap]
filename=map.dds
[ResourceIndex]
format=r16_uint
filename=triangle.ib
"
    );
    let (text, n) = route(&root, &input)?;
    assert_eq!(n, 1);
    assert!(text.starts_with(hair));
    assert_eq!(text.matches("SetTextures").count(), 1);
    let variable = input.replacen("if 0 == 1", "if $visible == 1", 1);
    assert_eq!(route(&root, &variable)?, (variable, 0));
    Ok(())
}

#[test]
fn a_hidden_bag_does_not_block_the_visible_hair_map() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    write_map(&root, "map.dds")?;
    fs::write(root.join("triangle.ib"), [0, 0, 1, 0, 2, 0])?;
    let hidden = "[TextureOverrideWiseBagA]
hash=b1df5d22
handling=skip
match_first_index=0
run=CommandListSkinTexture
ib=null
";
    let input = format!(
        "{hidden}[TextureOverrideWiseHairA]
hash=d5ca0411
handling=skip
match_first_index=0
run=CommandListSkinTexture
ib=ResourceIndex
drawindexed=auto
[TextureOverrideWise.HairA.LightMap.2048]
hash=1f21c633
this=ResourceMap
[ResourceMap]
filename=map.dds
[ResourceIndex]
format=r16_uint
filename=triangle.ib
"
    );
    let (text, n) = route(&root, &input)?;
    assert_eq!(n, 1);
    assert!(text.starts_with(hidden));
    assert_eq!(text.matches("Resource\\ZZMI\\LightMap").count(), 1);
    let uncertain = input.replace("ib=null", "ib=ResourceOther");
    assert_eq!(route(&root, &uncertain)?, (uncertain, 0));
    Ok(())
}
#[test]
fn shared_maps_preserve_active_skip_mixed_draws_and_trailing_activation() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    let mut input = String::new();
    for (part, ib) in [
        ("Hair", "69ad9d08"),
        ("Snout", "272dd7f6"),
        ("Belt", "9b6370f6"),
    ] {
        let name = format!("Lucy{part}");
        let mut geometry = single_geometry(&root, &name, ib)?;
        if part != "Belt" {
            geometry = geometry.replace(
                &format!("[TextureOverride{name}IB]\nhash={ib}\nhandling=skip\n"),
                "",
            );
        }
        input += &geometry;
    }
    let hair = "if $active\nhandling=skip\nendif\n";
    let tail = "drawindexed=0,0,0\ndrawindexed=3,0,0\nif $hairr == 1\ndrawindexed=3,0,0\nendif\n";
    let belt = "drawindexed=0,0,0\nif $chain == 1\ndrawindexed=3,0,0\nendif\ndrawindexed=3,0,0\n$active=1\n";
    input += &format!(
        "[TextureOverrideLucyHairA]
hash=69ad9d08
{hair}match_first_index=0
run=CommandListSkinTexture
ib=ResourceLucyHairAIB
{tail}[TextureOverrideLucyHairB]
hash=69ad9d08
match_first_index=5253
match_index_count=4680
if $active
handling=skip
ib=null
endif
[TextureOverrideLucySnoutA]
hash=272dd7f6
handling=skip
match_first_index=0
run=CommandListSkinTexture
ib=ResourceLucySnoutAIB
drawindexed=0,0,0
drawindexed=3,0,0
[TextureOverrideLucyBeltA]
hash=9b6370f6
match_first_index=0
run=CommandListSkinTexture
ib=ResourceLucyBeltAIB
{belt}"
    );
    for (role, hash) in [
        ("diffuse", "aa513afa"),
        ("materialmap", "919b608c"),
        ("normalmap", "edcb9661"),
    ] {
        write_map(&root, &format!("{role}.dds"))?;
        input += &format!(
            "[TextureOverrideLucyHairA{role}]\nhash={hash}\nthis=ResourceLucyHairA{role}\n[ResourceLucyHairA{role}]\nfilename={role}.dds\n"
        );
    }
    let (text, n) = route(&root, &input)?;
    assert_eq!(n, 3);
    assert_eq!(
        text.matches("run = CommandList\\ZZMI\\SetTextures").count(),
        3
    );
    assert!(text.contains(&format!("{hair}match_first_index=0")));
    for snippet in [tail, belt] {
        assert!(text.contains(&format!("run = CommandList\\ZZMI\\SetTextures\n{snippet}")));
    }
    let all = sections(text.as_bytes());
    for name in ["haira", "snouta", "belta"] {
        let part = all
            .iter()
            .find(|s| s.name == format!("textureoverridelucy{name}"))
            .unwrap();
        for role in ["diffuse", "materialmap", "normalmap"] {
            assert_eq!(
                part.value(&format!("resource\\zzmi\\{role}")),
                format!("ref resourcelucyhaira{role}")
            );
        }
    }
    for bad in [
        input.replacen("if $active", "if $other", 1),
        input.replace("$active=1", "$active=0"),
        input.replace("if $chain == 1", "if $chain == 1\nps-t4=ResourceOther"),
        input.replacen("drawindexed=3,0,0", "drawindexed=6,0,0", 1),
        input.replace(
            "ib=ResourceLucySnoutAIB",
            "if $active\nib=ResourceLucySnoutAIB\nendif",
        ),
    ] {
        assert_eq!(route(&root, &bad)?, (bad, 0));
    }
    Ok(())
}

fn selector_config(root: &Path, body: bool, independent: bool) -> Result<String> {
    let (name, position, uv, limit, ib, hi, lo) = if body {
        (
            "anbybody", "1c9533eb", "a33e8b5e", "45b2509c", "4816de84", "19226ead", "6346d69d",
        )
    } else {
        (
            "anbyhair", "9af848eb", "496a781d", "91ffb01c", "5c0240db", "20890a00", "3101f0da",
        )
    };
    let part = format!("{name}a");
    let mut text = format!(
        "[TextureOverride{name}Position]
hash={position}
run=CommandListPosition
$active=1
[TextureOverride{name}Texcoord]
hash={uv}
run=CommandListUV
[TextureOverride{name}VertexLimitRaise]
hash={limit}
[TextureOverride{name}IB]
hash={ib}
run=CommandListIndex
[TextureOverride{part}]
hash={ib}
match_first_index=0
run=CommandListSkinTexture
run=CommandList{part}
"
    );
    let mut maps = String::new();
    if !independent {
        for role in ["diffuse", "normalmap", "lightmap"] {
            if body && role == "normalmap" {
                continue;
            }
            maps += &format!(
                "if $swapvar == 0\nResource\\ZZMI\\{role} = ref resource{part}{role}.0\nelse if $swapvar == 1\nResource\\ZZMI\\{role} = ref resource{part}{role}.1\nendif\n"
            );
        }
        maps += "run = CommandList\\ZZMI\\SetTextures\n";
        text += &maps;
    }
    if body {
        text += &format!(
            "[TextureOverride{name}b]
hash={ib}
match_first_index=56634
run=CommandListSkinTexture
run=CommandList{name}b
{maps}[CommandList{name}b]
if $swapvar == 0
run=CommandListSkinTexture
ib=null
else if $swapvar == 1
run=CommandListSkinTexture
ib=null
endif
"
        );
    }
    let selector = if independent { "$colour" } else { "$swapvar" };
    for (hash, res) in [(hi, "primary"), (lo, "alias")] {
        text += &format!(
            "[TextureOverride{part}NormalMap{res}]
hash={hash}
run=CommandList{res}
[CommandList{res}]
if {selector} == 0
this=resource{part}normalmap.0
else if {selector} == 1
this=resource{part}normalmap.1
endif
"
        );
    }
    let mut skin = String::from("[CommandListPosition]\n");
    let mut coords = String::from("[CommandListUV]\n");
    let mut common = String::from("[CommandListIndex]\n");
    let mut draw = format!("[CommandList{part}]\n");
    for i in [0, 1] {
        let cond = if i == 0 {
            "if $swapvar == 0\n"
        } else {
            "else if $swapvar == 1\n"
        };
        skin += &format!(
            "{cond}handling=skip\nvb0=resource{name}position.{i}\nvb2=resource{name}blend.{i}\ndraw=3,0\n$active=1\n"
        );
        coords += &format!("{cond}vb1=resource{name}texcoord.{i}\n");
        common += &format!("{cond}handling=skip\ndrawindexed=auto\n");
        draw += &format!("{cond}run=CommandListSkinTexture\nib=resource{part}ib.{i}\n");
        if body {
            draw += &format!("Resource\\ZZMI\\NormalMap=ref resource{part}normalmap.{i}\n");
        }
        fs::write(root.join(format!("{i}.ib")), [0, 0, 1, 0, 2, 0])?;
        text += &format!("[resource{part}ib.{i}]\nformat=r16_uint\nfilename={i}.ib\n");
        for (role, width) in [("position", 40), ("blend", 32), ("texcoord", 20)] {
            fs::write(root.join(format!("{role}{i}.buf")), vec![1; width * 3])?;
            text +=
                &format!("[resource{name}{role}.{i}]\nstride={width}\nfilename={role}{i}.buf\n");
        }
        for role in ["diffuse", "normalmap", "lightmap"] {
            write_map(root, &format!("{role}{i}.dds"))?;
            text += &format!("[resource{part}{role}.{i}]\nfilename={role}{i}.dds\n");
        }
    }
    for cmd in [skin, coords, common, draw] {
        text += &cmd;
        text += "endif\n";
    }
    Ok(text)
}

#[test]
fn merged_outfit_maps_move_before_the_verified_draw_and_leave_null_parts_hidden() -> Result<()> {
    for body in [false, true] {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let input = selector_config(&root, body, false)?.replace('\n', "\r\n");
        let (output, n) = route(&root, &input)?;
        assert_eq!(n, 1);
        let mut bytes = output.into_bytes();
        super::super::apply(
            &root.join("outfit.ini"),
            &mut bytes,
            &mut Report::default(),
            &[],
            false,
        );
        let name = if body { "anbybodya" } else { "anbyhaira" };
        let all = sections(&bytes);
        let model = Model::new(&root, &bytes, &all, &[]);
        assert!(!all.iter().any(|s| matches!(
            s.value("hash"),
            "19226ead" | "6346d69d" | "20890a00" | "3101f0da"
        )));
        let hook = model.get(&format!("textureoverride{name}")).unwrap();
        assert_eq!(model.lines(hook).unwrap().len(), 4);
        let switch = model.switch(hook, "ib").unwrap();
        for (id, arm) in switch.arms.iter().enumerate() {
            let entry = &arm.entry;
            for role in ["diffuse", "normalmap", "lightmap"] {
                assert_eq!(
                    entry.value(&format!("resource\\zzmi\\{role}")),
                    format!("ref resource{name}{role}.{id}")
                );
            }
            assert_eq!(
                entry
                    .fields
                    .iter()
                    .filter(|(k, v, _)| k == "run" && v == SET)
                    .count(),
                1
            );
            assert_eq!(entry.fields[entry.fields.len() - 2].1, SET);
            assert_eq!(entry.fields.last().unwrap().0, "drawindexed");
        }
        if body {
            let hidden = model.get("textureoverrideanbybodyb").unwrap();
            assert!(
                model
                    .switch(hidden, "ib")
                    .unwrap()
                    .arms
                    .iter()
                    .all(|b| b.keys == ["run", "ib"] && b.entry.value("ib") == "null")
            );
        }
    }
    Ok(())
}

#[test]
fn selector_repair_requires_matching_aliases_slots_files_and_both_meshes() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let input = selector_config(&root, false, false)?;
    for invalid in [
        input.replacen(
            "this=resourceanbyhairanormalmap.0",
            "this=resourceanbyhairanormalmap.1",
            1,
        ),
        input.replacen(
            "Resource\\ZZMI\\normalmap = ref resourceanbyhairanormalmap.0",
            "Resource\\ZZMI\\normalmap = ref resourceanbyhairanormalmap.1",
            1,
        ),
        input.replacen("else if $swapvar == 1", "else if $swapvar == 2", 1),
        input.replacen(
            "run = CommandList\\ZZMI\\SetTextures",
            "run = CommandListCustom",
            1,
        ),
        input.replacen("filename=lightmap1.dds", "filename=unavailable.dds", 1),
    ] {
        assert_eq!(route(&root, &invalid)?, (invalid, 0));
    }
    fs::write(root.join("1.ib"), [0, 0, 1, 0, 3, 0])?;
    assert_eq!(route(&root, &input)?, (input, 0));
    Ok(())
}

#[test]
fn independent_colour_key_is_evaluated_for_every_preset() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let input = selector_config(&root, false, true)?;
    let (output, n) = route(&root, &input)?;
    assert_eq!(n, 1);
    let name = "commandlistmodstationnormal_5c0240db_0";
    let all = sections(output.as_bytes());
    let model = Model::new(&root, output.as_bytes(), &all, &[]);
    assert!(model.scoped_normal_call(name));
    let calls = model.get("commandlistanbyhaira").unwrap();
    assert_eq!(
        calls
            .fields
            .iter()
            .filter(|(k, v, _)| k == "run" && v == name)
            .count(),
        2
    );
    let local = model.lines(model.get(name).unwrap()).unwrap();
    assert_eq!(local[0], "if $colour == 0");
    assert_eq!(local[3], "else if $colour == 1");
    assert!(!output.contains("hash=ebac056e"));
    let bad = output.replace(
        "run = CommandList\\ZZMI\\SetTextures",
        "run = CommandListCustom",
    );
    let check = sections(bad.as_bytes());
    assert!(!Model::new(&root, bad.as_bytes(), &check, &[]).scoped_normal_call(name));
    Ok(())
}

#[test]
fn passive_face_diffuse_retires_only_the_already_bound_resolution() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    write_map(&root, "face.dds")?;
    write_map(&root, "other.dds")?;
    let input = r"[TextureOverrideAnbyFaceIB]
hash=19df8e84
run=CommandListSkinTexture
Resource\ZZMI\Diffuse=ref ResourceFace
run=CommandList\ZZMI\SetTextures
[TextureOverrideAnbyFaceADiffuse]
hash=2a23f612
this=ResourceFace
[TextureOverrideSoldier0.FaceA.Diffuse.2048]
hash=05d7b504
this=ResourceFace
[ResourceFace]
filename=face.dds
[ResourceOther]
filename=other.dds
";
    let (output, n) = route(&root, input)?;
    assert_eq!(n, 1);
    let all = sections(output.as_bytes());
    assert!(all.iter().any(|s| s.value("hash") == "05d7b504"));
    assert!(!all.iter().any(|s| s.value("hash") == "2a23f612"));
    let other = input.replace("ref ResourceFace", "ref ResourceOther");
    assert_eq!(route(&root, &other)?, (other, 0));
    Ok(())
}

fn scoped_component(root: &Path, stem: &str, hash: &str, old: bool) -> Result<String> {
    let p = PROFILES.iter().find(|p| p.ib == hash).unwrap();
    let mut text = if old {
        format!(
            "[TextureOverride{stem}Position]\nhash={}\nhandling=skip\nvb0=Resource{stem}Position\nvb2=Resource{stem}Blend\ndraw=3,0\n$active=1\n",
            p.position
        )
    } else {
        format!(
            "[TextureOverride{stem}Blend]\nhash={}\nhandling=skip\nvb2=Resource{stem}Blend\nif DRAW_TYPE == 1\nvb0=Resource{stem}Position\ndraw=3,0\nendif\n",
            p.blend
        )
    };
    text += &format!(
        "[TextureOverride{stem}Texcoord]\nhash={}\nvb1=Resource{stem}Texcoord\n[TextureOverride{stem}VertexLimitRaise]\nhash={}\n",
        p.uv, p.output
    );
    for (role, width) in [
        ("Position", 40),
        ("Blend", p.skin_stride()),
        ("Texcoord", migrate::width(p.layout().unwrap().1)),
    ] {
        let file = format!("{stem}{role}.buf");
        fs::write(root.join(&file), vec![1; width * 3])?;
        text += &format!("[Resource{stem}{role}]\ntype=buffer\nstride={width}\nfilename={file}\n");
    }
    fs::write(root.join(format!("{stem}.ib")), [0, 0, 1, 0, 2, 0])?;
    text += &format!("[Resource{stem}AIB]\nformat=r16_uint\nfilename={stem}.ib\n");
    Ok(text)
}

fn lucy_switches(root: &Path) -> Result<String> {
    write_map(root, "hair.dds")?;
    write_map(root, "helmet.dds")?;
    let mut text = String::from(
        "[Constants]\nglobal $active=0\nglobal persist $swapvar=0\nglobal persist $viewvar=0\n[KeyHelmet]\nkey=u\ntype=cycle\n$swapvar=0,1\n[KeyMask]\nkey=i\ntype=cycle\n$viewvar=0,1\n",
    );
    for (stem, ib, key) in [
        ("LucyHelmet", "a0ed04de", "swapvar"),
        ("LucySnout", "272dd7f6", "viewvar"),
    ] {
        text += &scoped_component(root, stem, ib, true)?;
        text += &format!(
            "[TextureOverride{stem}IB]
hash={ib}
handling=skip
drawindexed=auto
[TextureOverride{stem}A]
hash={ib}
match_first_index=0
run=CommandListSkinTexture
run=CommandListNo{stem}
[CommandListNo{stem}]
if "
        );
        text += &format!("{}{key} == 0\nib=Resource{stem}AIB\nelse if ", '$');
        text += &format!("{}{key} == 1\nib=null\nendif\n", '$');
    }
    text += &scoped_component(root, "LucyBelt", "9b6370f6", false)?;
    text += "[TextureOverrideLucyBeltA]\nhash=9b6370f6\nhandling=skip\nmatch_first_index=0\nrun=CommandListSkinTexture\nib=ResourceLucyBeltAIB\ndrawindexed=auto\n";
    text += &scoped_component(root, "LucyHair", "69ad9d08", false)?;
    text += "[TextureOverrideLucyHairIB]
hash=69ad9d08
if $active > 0
handling=skip
drawindexed=auto
endif
[TextureOverrideLucyHairA]
hash=69ad9d08
match_first_index=0
if $active > 0
run=CommandListSkinTexture
ib=ResourceLucyHairAIB
endif
[TextureOverrideLucyHairB]
hash=69ad9d08
match_first_index=5253
run=CommandListSkinTexture
ib=null
[TextureOverrideLucyHairANormalMap]
hash=edcb9661
this=ResourceLucyHairANormalMap
[TextureOverrideLucy.HairA.NormalMap.1024]
hash=9114c7c7
this=ResourceLucyHairANormalMap
[TextureOverrideLucyHelmetANormalMap]
hash=ca5fd23a
this=ResourceLucyHelmetANormalMap
[TextureOverrideLucy.HelmetA.NormalMap.1024]
hash=f4d44970
this=ResourceLucyHelmetANormalMap
[ResourceLucyHairANormalMap]
filename=hair.dds
[ResourceLucyHelmetANormalMap]
filename=helmet.dds
";
    Ok(text)
}

#[test]
fn guarded_hair_and_two_independent_visibility_switches_keep_their_own_draws() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    let input = lucy_switches(&root)?;
    let (fixed, n) = route(&root, &input)?;
    assert_eq!(n, 5);
    assert!(
        fixed.starts_with(
            input
                .split("[TextureOverrideLucyHelmetPosition]")
                .next()
                .unwrap()
        )
    );
    let all = sections(fixed.as_bytes());
    let model = Model::new(&root, fixed.as_bytes(), &all, &[]);
    for (name, condition, resource) in [
        ("helmet", "if $swapvar == 0", "helmet"),
        ("snout", "if $viewvar == 0", "hair"),
        ("hair", "if $active > 0", "hair"),
    ] {
        let part = model.get(&format!("textureoverridelucy{name}a")).unwrap();
        let lines = model.lines(part).unwrap();
        let guard = lines.iter().position(|v| v == condition).unwrap();
        let end = lines.iter().position(|v| v == "endif").unwrap();
        assert_eq!(
            part.value(r"resource\zzmi\normalmap"),
            format!("ref resourcelucy{resource}anormalmap")
        );
        assert!(
            lines[guard + 1..end]
                .iter()
                .any(|line| line.starts_with("ib"))
        );
        assert!(lines[end - 2].ends_with(SET));
        assert_eq!(lines[end - 1].replace(' ', ""), "drawindexed=auto");
        let p = PROFILES
            .iter()
            .find(|p| p.ib == part.value("hash"))
            .unwrap();
        assert!(model.plan(p, false).unwrap().edits.is_empty());
    }
    let hidden = model.get("textureoverridelucyhairb").unwrap();
    assert_eq!(hidden.value("ib"), "null");
    assert!(!hidden.has("drawindexed"));
    assert!(!hidden.has(r"resource\zzmi\normalmap"));
    assert_eq!(
        model
            .get("textureoverridelucybelta")
            .unwrap()
            .value(r"resource\zzmi\normalmap"),
        "ref resourcelucyhairanormalmap"
    );
    Ok(())
}

#[test]
fn conflicting_guards_and_unverified_arms_never_acquire_visible_draws() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    let input = lucy_switches(&root)?
        .replacen("if $active > 0", "if $active > 1", 1)
        .replace("ib=null\nendif", "ib=ResourceOther\nendif");
    assert_eq!(route(&root, &input)?, (input, 0));
    Ok(())
}

#[test]
fn current_texture_listener_only_rejoins_a_proven_legacy_index() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    let input = scoped_component(&root, "WiseBody", "8d6acf4e", false)?
        + "[TextureOverrideWiseBodyIB]
hash=054ea752
handling=skip
drawindexed=auto
[TextureOverrideWiseBodyA]
hash=054ea752
match_first_index=0
run=CommandListSkinTexture
ib=ResourceWiseBodyAIB
[TextureOverrideWise.Body.IB]
hash=8d6acf4e
run=CommandListSkinTexture
ps-t4=ResourceWiseBodyANormalMap
[TextureOverrideWiseBodyANormalMap]
hash=f43c8025
this=ResourceWiseBodyANormalMap
[ResourceWiseBodyANormalMap]
filename=wise.dds
[ResourceOther]
filename=other.dds
";
    write_map(&root, "wise.dds")?;
    write_map(&root, "other.dds")?;
    let (fixed, n) = route(&root, &input)?;
    assert_eq!(n, 2);
    let all = sections(fixed.as_bytes());
    let model = Model::new(&root, fixed.as_bytes(), &all, &[]);
    let part = model.single("8d6acf4e").unwrap();
    assert_eq!(part.value("ps-t4"), "resourcewisebodyanormalmap");
    assert_eq!(
        part.value(r"resource\zzmi\normalmap"),
        "ref resourcewisebodyanormalmap"
    );
    assert_eq!(part.value("drawindexed"), "auto");
    for bad in [
        input.replace("ps-t4=ResourceWiseBodyANormalMap", "ps-t4=ResourceOther"),
        input.replace("match_first_index=0", "match_first_index=3"),
        input.replace("stride=20", "stride=24"),
    ] {
        assert_eq!(route(&root, &bad)?, (bad, 0));
    }
    Ok(())
}

#[test]
fn resolution_alias_preserves_existing_face_priority_and_avoids_global_substitution() -> Result<()>
{
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    write_map(&root, "face.dds")?;
    let input = "[TextureOverrideJaneHead]\nhash=ef86fc9f\nrun=CommandListSkinTexture\n[TextureOverrideJaneFaceDiffuse]\nhash=3b75aa2c\nthis=ResourceJaneFaceDiffuse\nmatch_priority=1\n[TextureOverrideJane.HeadA.Diffuse.1024]\nhash=689639a5\nthis=ResourceJaneFaceDiffuse\n[ResourceJaneFaceDiffuse]\nfilename=face.dds\n";
    let (fixed, n) = route(&root, input)?;
    assert_eq!(n, 1);
    let all = sections(fixed.as_bytes());
    assert_eq!(
        all.iter()
            .find(|s| s.value("hash") == "3b75aa2c")
            .unwrap()
            .value("match_priority"),
        "1"
    );
    assert!(all.iter().any(|s| s.value("hash") == "ef86fc9f"
        && s.value("match_first_index") == "0"
        && s.value(r"resource\zzmi\diffuse") == "ref resourcejanefacediffuse"));
    Ok(())
}

#[test]
fn legacy_ps_t4_before_ib_keeps_null_siblings_hidden() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    write_map(&root, "normal.dds")?;
    write_map(&root, "other.dds")?;
    fs::write(root.join("triangle.ib"), [0, 0, 1, 0, 2, 0])?;
    let input = "[TextureOverrideSoldier11BodyA]
hash=e3ee72d9
handling=skip
match_first_index=0
run=CommandListSkinTexture
ps-t4=ResourceNormal
ib=ResourceTriangle
drawindexed=auto
[TextureOverrideSoldier11BodyB]
hash=e3ee72d9
handling=skip
match_first_index=46062
run=CommandListSkinTexture
ib=ResourceTriangle
drawindexed=auto
[TextureOverrideSoldier11BodyC]
hash=e3ee72d9
handling=skip
match_first_index=55185
ib=null
[TextureOverrideSoldier11BodyANormalMap]
hash=c94bb3d6
this=ResourceNormal
[ResourceNormal]
filename=normal.dds
[ResourceOther]
filename=other.dds
[ResourceTriangle]
filename=triangle.ib
format=r16_uint
";
    let (fixed, n) = route(&root, input)?;
    assert_eq!(n, 1);
    assert_eq!(
        fixed
            .matches("run = CommandList\\ZZMI\\SetTextures")
            .count(),
        2
    );
    let all = sections(fixed.as_bytes());
    let hidden = all
        .iter()
        .find(|s| s.value("match_first_index") == "55185")
        .unwrap();
    assert_eq!(hidden.value("ib"), "null");
    assert!(!hidden.has("run"));
    assert!(!hidden.has(r"resource\zzmi\normalmap"));
    let other = input.replace("ps-t4=ResourceNormal", "ps-t4=ResourceOther");
    assert_eq!(route(&root, &other)?, (other, 0));
    Ok(())
}

fn static_part(root: &Path, stem: &str, hash: &str) -> Result<String> {
    let input = single_geometry(root, stem, hash)?;
    Ok(input.replace(
        &format!("[TextureOverride{stem}IB]\nhash={hash}\nhandling=skip\n"),
        "",
    ) + &format!(
        "[TextureOverride{stem}A]
hash={hash}
handling=skip
match_first_index=0
run=CommandListSkinTexture
ib=Resource{stem}AIB
drawindexed=auto
"
    ))
}

#[test]
fn two_way_normal_selector_preserves_else_and_other_detail_levels() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    write_map(&root, "map.dds")?;
    write_map(&root, "variant.dds")?;
    let low = "[TextureOverrideNicoleDollANormalMap.LOD1]\nhash=580df52d\nthis=ResourceNicoleDollANormalMap\n";
    let input = static_part(&root, "NicoleDoll", "40e64ae2")?
        + &static_part(&root, "NicoleBody", "e53364dd")?
        + "[TextureOverrideNicoleBodyB.LOD0]
hash=e53364dd
handling=skip
match_first_index=46683
run=CommandListSkinTexture
ib=ResourceNicoleBodyBIB
drawindexed=auto
[ResourceNicoleBodyBIB]
format=r16_uint
filename=triangle.ib
[TextureOverrideNicoleDollANormalMap.LOD0]
hash=8cf23419
if $top == 1
this=ResourceNicoleDollANormalMap.variant
else
this=ResourceNicoleDollANormalMap
endif
[ResourceNicoleDollANormalMap.variant]
filename=variant.dds
[ResourceNicoleDollANormalMap]
filename=map.dds
" + low;
    let (fixed, n) = route(&root, &input)?;
    assert_eq!(n, 1);
    assert!(fixed.ends_with(low));
    assert_eq!(
        fixed
            .matches("run = CommandList\\ZZMI\\SetTextures")
            .count(),
        3
    );
    assert!(fixed.contains("if $top == 1\n    Resource\\ZZMI\\NormalMap = ref resourcenicoledollanormalmap.variant\nelse\n    Resource\\ZZMI\\NormalMap = ref resourcenicoledollanormalmap\nendif\nrun = CommandList\\ZZMI\\SetTextures\ndrawindexed=auto"));
    for bad in [
        input.replace("\nelse\n", "\nelse if $top == 2\n"),
        input.replace("filename=variant.dds", "filename=missing.dds"),
        input.replace("match_first_index=46683", "match_first_index=123"),
    ] {
        assert_eq!(route(&root, &bad)?, (bad, 0));
    }
    Ok(())
}

#[test]
fn manager_view_keeps_local_priority_and_never_introduces_a_mask_listener() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    write_map(&root, "normal.dds")?;
    write_map(&root, "light.dds")?;
    let input = static_part(&root, "SoukakuHair", "fe70c7a3")?.replace(
        "match_first_index=0",
        "match_priority=1\nmatch_first_index=0",
    ) + "[TextureOverrideSoukakuHairANormalMap]
hash=8498ee4d
match_priority=1
this=ResourceSoukakuHairANormalMap
[TextureOverrideSoukakuHairALightMap]
hash=04654e94
match_priority=1
this=ResourceSoukakuHairALightMap
[ResourceSoukakuHairANormalMap]
filename=normal.dds
[ResourceSoukakuHairALightMap]
filename=light.dds
";
    let p = PROFILES.iter().find(|p| p.ib == "fe70c7a3").unwrap();
    let path = root.join("part.ini");
    let mut data = input.as_bytes().to_owned();
    assert_eq!(managed_slots(&path, &mut data, p, &[]), Some(2));
    let once = data.clone();
    assert_eq!(managed_slots(&path, &mut data, p, &[]), Some(0));
    assert_eq!(data, once);
    let output = String::from_utf8(data)?;
    assert_eq!(output.matches("SetTextures").count(), 1);
    assert!(!output.contains("1315178e"));
    assert!(output.contains("Resource\\ZZMI\\NormalMap = ref resourcesoukakuhairanormalmap"));
    assert!(output.contains("Resource\\ZZMI\\LightMap = ref resourcesoukakuhairalightmap"));
    let bad = input
        .replacen("match_priority=1", "match_priority=2", 1)
        .into_bytes();
    let mut copy = bad.clone();
    assert_eq!(managed_slots(&path, &mut copy, p, &[]), None);
    assert_eq!(copy, bad);
    Ok(())
}

fn caesar_pair(root: &Path, hash: &str, old: &str) -> Result<String> {
    let p = PROFILES.iter().find(|p| p.ib == hash).unwrap();
    let stem = p.label.replace(' ', "").to_ascii_lowercase();
    let mut text = format!(
        "[TextureOverride{stem}Blend]
hash={}
run=CommandList{stem}Blend
[TextureOverride{stem}Texcoord]
hash={}
run=CommandList{stem}UV
[TextureOverride{stem}VertexLimitRaise]
hash={}
override_vertex_count=3
override_byte_stride=40
[TextureOverride{stem}IB]
hash={hash}
handling=skip
[TextureOverride{stem}A]
hash={hash}
match_first_index=0
run=CommandList{stem}A
[TextureOverride{stem}ANormalMap]
hash={old}
this=Resource{stem}ANormalMap
[Resource{stem}ANormalMap]
filename={stem}anormalmap.dds
",
        p.blend, p.uv, p.output
    );
    write_map(root, &format!("{stem}anormalmap.dds"))?;
    let mut skin = format!("[CommandList{stem}Blend]\n");
    let mut tex = format!("[CommandList{stem}UV]\n");
    let mut part = format!("[CommandList{stem}A]\n");
    for i in [0, 1] {
        let gate = if i == 0 {
            "if $preset == 0"
        } else {
            "else if $preset == 1"
        };
        skin += &format!(
            "{gate}
handling=skip
if DRAW_TYPE == 2 || DRAW_TYPE == 4
vb1=Resource{stem}Texcoord.{i}
vb2=Resource{stem}Blend.{i}
checktextureoverride=ib
elif DRAW_TYPE == 1
vb0=Resource{stem}Position.{i}
vb2=Resource{stem}Blend.{i}
draw=3,0
endif
"
        );
        tex += &format!("{gate}\nvb1=Resource{stem}Texcoord.{i}\n");
        part += &format!(
            "{gate}\nrun=CommandListSkinTexture\nib=Resource{stem}AIB.{i}\ndrawindexed=auto\n"
        );
        for (role, width) in [
            ("position", 40),
            ("blend", 32),
            ("texcoord", migrate::width(p.layout().unwrap().1)),
        ] {
            let file = format!("{stem}{role}{i}.buf");
            fs::write(root.join(&file), vec![1; width * 3])?;
            text += &format!("[Resource{stem}{role}.{i}]\nstride={width}\nfilename={file}\n");
        }
        let file = format!("{stem}{i}.ib");
        fs::write(root.join(&file), [0, 0, 1, 0, 2, 0])?;
        text += &format!("[Resource{stem}AIB.{i}]\nformat=r16_uint\nfilename={file}\n");
    }
    for cmd in [skin, tex, part] {
        text += &cmd;
        text += "endif\n";
    }
    Ok(text)
}

#[test]
fn historical_pair_requires_named_siblings_and_all_valid_branches() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    let input =
        caesar_pair(&root, "7a8fa826", "20955a67")? + &caesar_pair(&root, "92061e5e", "c1f1e12f")?;
    let (fixed, n) = route(&root, &input)?;
    assert_eq!(n, 2);
    for stem in ["hair", "body"] {
        assert_eq!(fixed.matches(&format!("Resource\\ZZMI\\NormalMap = ref resourcecaesar{stem}anormalmap\nrun = CommandList\\ZZMI\\SetTextures\ndrawindexed=auto")).count(),2);
    }
    write_map(&root, "other.dds")?;
    let bad = input.replace("filename=caesarbodyanormalmap.dds", "filename=other.dds");
    assert_eq!(route(&root, &bad)?, (bad, 0));
    fs::write(root.join("caesarhair1.ib"), [0, 0, 1, 0, 3, 0])?;
    assert_eq!(route(&root, &input)?, (input, 0));
    Ok(())
}

fn guarded_dress(root: &Path) -> Result<String> {
    let gate = r"if $managed_slot_id == $\modmanageragl\group_29\active_slot";
    let mut input = String::from(
        r"[Constants]
global $managed_slot_id = 1
global persist $dress = 0
global $active
[KeyDress]
condition = $active == 1 && $managed_slot_id == $\modmanageragl\group_29\active_slot
type = cycle
key = VK_RIGHT
back = VK_LEFT
$dress = 0,1
",
    );
    for (role, width) in [("position", 40), ("blend", 32), ("texcoord", 24)] {
        fs::write(root.join(format!("{role}.buf")), vec![1; width * 3])?;
        input +=
            &format!("[ResourceBody{role}]\ntype=buffer\nstride={width}\nfilename={role}.buf\n");
    }
    for role in ["diffusewhite", "diffuseblack", "materialmap"] {
        write_map(root, &format!("{role}.dds"))?;
        input += &format!("[ResourceYixuanSkinBodyB{role}]\nfilename={role}.dds\n");
    }
    for (name, hash, commands) in [
        (
            "Blend",
            "b5c70816",
            "handling=skip\nvb2=ResourceBodyBlend\nif DRAW_TYPE == 1\nvb0=ResourceBodyPosition\ndraw=3,0\nendif",
        ),
        ("Texcoord", "6c57cdb1", "vb1=ResourceBodyTexcoord"),
        (
            "Limit",
            "4e321bef",
            "override_vertex_count=3\noverride_byte_stride=96",
        ),
        (
            "Diffuse",
            "487db3e0",
            "if $dress == 0\nthis=ResourceYixuanSkinBodyBDiffuseWhite\nelif $dress == 1\nthis=ResourceYixuanSkinBodyBDiffuseBlack\nendif",
        ),
        (
            "Material",
            "16a1fb10",
            "this=ResourceYixuanSkinBodyBMaterialMap",
        ),
    ] {
        input += &format!(
            "[TextureOverride{name}]\n{gate}\nhash={hash}\n{commands}\nmatch_priority=0\nendif\n"
        );
    }
    input += &format!(
        "[TextureOverrideBodyIB]\n{gate}\nhash=95de0d39\nhandling=skip\nmatch_priority=0\n$active=1\nendif\n"
    );
    for (id, first, n) in [("A", 0, 3), ("B", 48399, 15021), ("C", 63420, 3)] {
        fs::write(
            root.join(format!("{id}.ib")),
            [0, 0, 1, 0, 2, 0].repeat(n / 3),
        )?;
        input += &format!(
            "[ResourceBody{id}IB]\nformat=r16_uint\nfilename={id}.ib\n[TextureOverrideBody{id}]\n{gate}\nhash=95de0d39\nmatch_first_index={first}\nrun=CommandListSkinTexture\nib=ResourceBody{id}IB\ndrawindexed={n},0,0\nmatch_priority=0\nendif\n"
        );
    }
    Ok(input)
}

#[test]
fn managed_dress_maps_keep_the_outer_slot_and_both_colour_variants() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    let input = guarded_dress(&root)?;
    let (fixed, n) = route(&root, &input)?;
    assert_eq!(n, 1);
    let all = sections(fixed.as_bytes());
    let model = Model::new(&root, fixed.as_bytes(), &all, &[]);
    let commands = model
        .lines(model.get("textureoverridebodyb").unwrap())
        .unwrap();
    assert_eq!(
        commands[0],
        r"if $managed_slot_id == $\modmanageragl\group_29\active_slot"
    );
    assert_eq!(commands[5], "if $dress == 0");
    assert!(commands[6].ends_with("diffusewhite"));
    assert_eq!(commands[7], "elif $dress == 1");
    assert!(commands[8].ends_with("diffuseblack"));
    assert_eq!(commands[9], "endif");
    assert!(commands[10].ends_with("materialmap"));
    assert!(commands[11].ends_with(SET));
    assert_eq!(commands[12], "drawindexed=15021,0,0");
    assert_eq!(commands.last().unwrap(), "endif");
    assert_eq!(fixed.matches("SetTextures").count(), 1);
    for bad in [
        input.replacen("group_29", "group_11", 1),
        input.replace("filename=diffuseblack.dds", "filename=missing.dds"),
        input.replace("elif $dress == 1", "elif $dress == 2"),
        input.replace("match_first_index=48399", "match_first_index=48398"),
        input.replace("drawindexed=15021,0,0", "drawindexed=15018,0,0"),
    ] {
        assert_eq!(route(&root, &bad)?, (bad, 0));
    }
    Ok(())
}

#[test]
fn explicit_normal_preserves_sibling_texture_slots_and_rejects_mixed_headers() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    write_map(&root, "map.dds")?;
    write_map(&root, "light.dds")?;
    let input=static_part(&root,"KoledaBody","3afb3865")?
        .replace("ib=ResourceKoledaBodyAIB\ndrawindexed=auto","ps-t4=ResourceNormal\nps-t5=ResourceLight\nib=ResourceKoledaBodyAIB\nps-t4=ResourceNormal\ndrawindexed=3,0,0\nif $jacket == 0\ndrawindexed=3,0,0\nendif")
        +"[TextureOverrideKoledaBodyANormalMap]\nhash=e71d134f\nthis=ResourceNormal\n[ResourceNormal]\nfilename=map.dds\n[ResourceLight]\nfilename=light.dds\n";
    let (fixed, n) = route(&root, &input)?;
    assert_eq!(n, 1);
    assert_eq!(fixed.matches("ps-t4=ResourceNormal").count(), 2);
    assert!(fixed.contains("ps-t5=ResourceLight"));
    assert!(fixed.contains("run = CommandList\\ZZMI\\SetTextures\ndrawindexed=3,0,0\nif $jacket"));
    for bad in [
        input.replacen("ps-t4=ResourceNormal", "ps-t4=ResourceLight", 1),
        input.replace("if $jacket == 0", "if $jacket == 0\nps-t4=ResourceLight"),
        input.replace("drawindexed=3,0,0", "drawindexed=6,0,0"),
    ] {
        assert_eq!(route(&root, &bad)?, (bad, 0));
    }
    Ok(())
}

#[test]
fn separated_merged_geometry_and_textures_move_as_one_pair() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().canonicalize()?;
    let mut configs = vec![];
    let mut textures = String::new();
    for (name, ib, old) in [
        ("hair", "7a8fa826", "20955a67"),
        ("body", "92061e5e", "c1f1e12f"),
    ] {
        let text = caesar_pair(&root, ib, old)?;
        let start = text
            .find(&format!("[TextureOverridecaesar{name}ANormalMap]"))
            .unwrap();
        let end = text
            .find(&format!("[Resourcecaesar{name}position.0]"))
            .unwrap();
        textures += &text[start..end];
        configs.push((
            root.join(format!("{name}.ini")),
            (text[..start].to_owned() + &text[end..]).into_bytes(),
        ));
    }
    configs.push((root.join("textures.ini"), textures.into_bytes()));
    let mut actions = vec![vec![]; 3];
    let mut report = Report::default();
    let mut a = audit(&root, &configs)?;
    assert!(link_package(
        &mut configs,
        &a,
        &mut actions,
        &mut report,
        &[]
    ));
    assert_eq!(report.fixes, 2);
    for (_, data) in &configs[..2] {
        assert_eq!(std::str::from_utf8(data)?.matches("SetTextures").count(), 2);
    }
    index_configs(&configs, &mut a);
    assert!(!link_package(
        &mut configs,
        &a,
        &mut actions,
        &mut report,
        &[]
    ));
    Ok(())
}
