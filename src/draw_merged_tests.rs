//! Small, synthetic merged exports. No downloads or game files needed.
use super::*;

const KEYS: &str = "[KeySwap]\nkey = VK_RIGHT\nback = VK_LEFT\ntype = cycle\n$swapvar = 0,1,2\n";
const COLORS: &str = "if $color == 0\n ps-t3 = ResourceStyle.0\nelse if $color == 1\n ps-t3 = ResourceStyle.1\nendif\n";
#[derive(Clone, Copy, PartialEq)]
enum Form {
    Position,
    Guarded,
    Rigged,
    TextureTail,
    AutoHook,
}

fn fixture(dir: &Path, p: &Profile, form: Form) -> Result<String> {
    use Form::*;
    let (label, id) = if form == Guarded {
        ("Blend", p.blend)
    } else {
        ("Position", p.position)
    };
    let static_skip = form == AutoHook;
    let tail = matches!(form, TextureTail | AutoHook);
    let mut cfg = format!(
        "{KEYS}[TextureOverrideHair{label}]\nhash = {id}\nrun = CommandListSkin\n$active = 1\n"
    );
    if tail {
        cfg += &format!(
            "$active2 = 1\n[TextureOverrideHairBlend]\nhash = {}\n",
            p.blend
        );
        if !static_skip {
            cfg += "run = CommandListPassive\n";
        }
    }
    cfg += &format!(
        "[TextureOverrideHairTexcoord]\nhash = {}\nrun = CommandListTexcoord\n[TextureOverrideHairVertexLimitRaise]\nhash = {}\n[TextureOverrideHairIB]\nhash = {}\n",
        p.uv, p.output, p.ib
    );
    cfg += if static_skip {
        "handling = skip\n"
    } else {
        "run = CommandListGuard\n"
    };
    cfg += &format!(
        "[TextureOverrideHairA]\nhash = {}\nmatch_first_index = 0\nmatch_index_count = {}\nrun = CommandListPart\n",
        p.ib, p.parts[0].1
    );
    if static_skip {
        cfg += "drawindexed = auto\n"
    }
    let mut skin = String::from("[CommandListSkin]\n");
    let mut uv = String::from("[CommandListTexcoord]\n");
    let mut guard = String::from("[CommandListGuard]\n");
    let mut part = String::from("[CommandListPart]\n");
    let mut passive = String::from("[CommandListPassive]\n");
    if tail {
        part += "checktextureoverride = ps-t3\n"
    }
    let order: &[usize] = if form == Rigged {
        &[0, 2, 1, 3]
    } else {
        &[0, 1]
    };
    for (index, &i) in order.iter().enumerate() {
        let n = i + 3;
        let cond = if index == 0 { "if" } else { "else if" };
        let test = format!("{cond} $swapvar == {index}\n");
        for command in [&mut skin, &mut uv, &mut guard, &mut part, &mut passive] {
            command.push_str(&test);
        }
        let pos = format!(" vb0 = ResourceHairPosition.{i}\n");
        let blend = format!(" vb2 = ResourceHairBlend.{i}\n");
        let skip = " handling = skip\n";
        let draw = format!(
            " draw = {}, 0 ; keep comment {i}\n",
            if index == 1 { n + 3 } else { n }
        );
        skin += &match form {
            Guarded => format!("{skip}{blend} if DRAW_TYPE == 1\n{pos}{draw} endif\n"),
            Position => format!("{skip}{pos}{blend}{draw}"),
            Rigged => format!("{skip}{pos}{blend}{draw} $active = 1\n"),
            TextureTail | AutoHook => format!("{blend}{pos}{skip}{draw}"),
        };
        uv += &format!(" vb1 = ResourceHairTexcoord.{i}\n");
        guard += skip;
        if !tail {
            guard += " drawindexed = auto\n";
        }
        part += &format!(" ib = ResourceHairAIB.{i}\n");
        let tex_width = if form == Rigged { 36 } else { 20 };
        for (role, width) in [("Position", 40), ("Blend", 32), ("Texcoord", tex_width)] {
            let file = format!("{}{i}.buf", role.to_lowercase());
            let mut row = vec![0; width];
            if form == Rigged && role == "Texcoord" {
                row[..16].copy_from_slice(
                    &[0., 1., 0.5, 1.]
                        .into_iter()
                        .flat_map(f32::to_le_bytes)
                        .collect::<Vec<_>>(),
                );
                row[16] = i as u8;
            } else if form == Rigged && role == "Blend" {
                row[..4].copy_from_slice(&1f32.to_le_bytes());
                row[16..20].copy_from_slice(&34u32.to_le_bytes());
                row[20..24].copy_from_slice(&41u32.to_le_bytes());
            } else if role == "Texcoord" {
                row[..4].copy_from_slice(&[i as u8, 17, 28, 39]);
                row[4..6].copy_from_slice(&0x3c00u16.to_le_bytes()); // half 1.0
                row[8..12].copy_from_slice(&0.5f32.to_le_bytes());
            }
            fs::write(dir.join(&file), row.repeat(n))?;
            cfg += &format!(
                "[ResourceHair{role}.{i}]\ntype = Buffer\nstride = {width}\nfilename = {file}\n"
            );
        }
        let indices = (0..n.next_multiple_of(3))
            .flat_map(|j| ((j % n) as u16).to_le_bytes())
            .collect::<Vec<_>>();
        fs::write(dir.join(format!("index{i}.ib")), indices)?;
        cfg += &format!(
            "[ResourceHairAIB.{i}]\ntype = Buffer\nformat = DXGI_FORMAT_R16_UINT\nfilename = index{i}.ib\n[ResourceStyle.{i}]\n"
        );
    }
    for command in [&skin, &uv, &part] {
        cfg += command;
        cfg += "endif\n";
    }
    if tail {
        cfg += COLORS;
        if !static_skip {
            cfg += "drawindexed = auto\n";
            cfg += &passive;
            cfg += "endif\n";
        }
    }
    if !static_skip {
        cfg += &guard;
        cfg += "endif\n";
    }
    Ok(cfg)
}

fn migrate(dir: &Path, cfg: &str, rev: &Revision) -> Option<ChangeSet> {
    let all = sections(cfg.as_bytes());
    Model::new(dir, cfg.as_bytes(), &all, &[]).migrate_variants(rev)
}

fn plan(dir: &Path, cfg: &str, p: &Profile) -> Option<Plan> {
    let all = sections(cfg.as_bytes());
    Model::new(dir, cfg.as_bytes(), &all, &[]).variants(p)
}

fn assert_valid(
    dir: &Path,
    cfg: &str,
    p: &Profile,
    edits: Edits,
    staged: &[(PathBuf, Vec<u8>)],
) -> String {
    let mut data = cfg.as_bytes().to_vec();
    assert!(splice(&mut data, edits));
    let all = sections(&data);
    let model = Model::new(dir, &data, &all, staged);
    let second = model
        .variants(p)
        .expect("must resolve the migrated preset switches");
    assert_eq!((second.high, second.n), (3, 4));
    assert!(second.edits.is_empty());
    assert_eq!(
        model
            .single(p.output)
            .unwrap()
            .value("override_vertex_count"),
        "4"
    );
    let repaired = String::from_utf8(data).unwrap();
    assert!(repaired.starts_with(cfg.split_once("[TextureOverride").unwrap().0));
    assert!(repaired.contains("draw = 3, 0"));
    assert!(repaired.contains("draw = 4, 0"));
    assert_eq!(repaired.matches("keep comment").count(), 2);
    assert_eq!(repaired.matches("checktextureoverride = ib").count(), 2);
    repaired
}

#[test]
fn permuted_skeleton_uses_private_buffers_once_per_physical_slot() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let rev = migrate::HISTORY
        .iter()
        .find(|r| r.then.uv == "5c33833e")
        .unwrap();
    let cfg = fixture(&dir, &rev.then, Form::Rigged)?;
    let job = migrate(&dir, &cfg, rev).unwrap();
    let unique = job.files.iter().map(|(f, _)| f).collect::<HashSet<_>>();
    assert_eq!(unique.len(), 8);
    let mut bytes = cfg.as_bytes().to_vec();
    assert!(splice(&mut bytes, job.lines));
    let text = std::str::from_utf8(&bytes)?;
    assert!(text.starts_with(KEYS));
    assert_eq!(text.matches("$active = 1").count(), 5);
    let all = sections(&bytes);
    let model = Model::new(&dir, &bytes, &all, &job.files);
    assert!(model.variants(rev.now).unwrap().edits.is_empty());
    assert!(model.migrate_variants(rev).is_none());
    let hook = model.single(rev.now.blend).unwrap();
    let skin = model.switch(hook, "draw").unwrap();
    for (arm, slot) in skin.arms.iter().zip([0usize, 2, 1, 3]) {
        let n = 3 + slot;
        assert_eq!(draw_count(arm.entry.value("draw")), Some(n));
        let staged = |role: &str| {
            let name = format!("resourcehair{role}.{slot}");
            let file = model.get(&name).unwrap().value("filename");
            let (path, buf) = job
                .files
                .iter()
                .find(|(f, _)| {
                    f.file_name()
                        .unwrap()
                        .to_str()
                        .unwrap()
                        .eq_ignore_ascii_case(file)
                })
                .unwrap();
            assert!(!path.exists());
            buf
        };
        let blend = staged("blend");
        let uv = staged("texcoord");
        assert_eq!((blend.len(), uv.len()), (32 * n, 24 * n));
        for row in blend.as_chunks::<32>().0 {
            assert_eq!(row[16..20], 39u32.to_le_bytes());
            assert_eq!(row[20..24], 41u32.to_le_bytes()); // Zero weight.
        }
        for row in uv.as_chunks::<24>().0 {
            assert_eq!(row[..5], [0, 255, 128, 255, slot as u8]);
        }
        assert_eq!(
            fs::read(dir.join(format!("blend{slot}.buf")))?[16..20],
            34u32.to_le_bytes()
        );
    }
    for bad in [
        cfg.replace("ib = ResourceHairAIB.2", "ib = ResourceHairAIB.1"),
        cfg.replace(" $active = 1", " $active = 0"),
        cfg.replace("5c33833e", rev.now.uv),
        cfg.replacen("stride = 36", "stride = 24", 1),
        format!("{cfg}[CommandListMore]\nvb2 = ResourceHairBlend.1\n"),
    ] {
        assert!(migrate(&dir, &bad, rev).is_none());
    }
    // Same maximum index, missing a lower vertex.
    fs::write(dir.join("index3.ib"), [0, 0, 1, 0, 5, 0])?;
    assert!(migrate(&dir, &cfg, rev).is_none());
    Ok(())
}

#[test]
fn koleda_converts_each_presets_uv_and_keeps_source_buffers() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let rev = migrate::HISTORY
        .iter()
        .find(|r| r.then.label == "Koleda Hair")
        .unwrap();
    let cfg = fixture(&dir, &rev.then, Form::Position)?.replace('\n', "\r\n");
    let job = migrate(&dir, &cfg, rev).unwrap();
    assert_eq!(job.files.len(), 2);
    for (i, (path, bytes)) in job.files.iter().enumerate() {
        assert!(!path.exists());
        assert_eq!(bytes.len(), (3 + i) * 28);
        for row in bytes.as_chunks::<28>().0 {
            assert_eq!(row[..4], [i as u8, 17, 28, 39]);
            assert_eq!(row[4..8], 1.0f32.to_le_bytes());
            assert_eq!(row[12..16], 0.5f32.to_le_bytes());
        }
        assert_eq!(
            fs::metadata(dir.join(format!("texcoord{i}.buf")))?.len(),
            ((3 + i) * 20) as u64
        );
    }
    let repaired = assert_valid(&dir, &cfg, rev.now, job.lines, &job.files);
    assert!(!repaired.replace("\r\n", "").contains('\n'));
    Ok(())
}

#[test]
fn intact_historical_component_preserves_the_third_vanilla_selection() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let rev = migrate::HISTORY
        .iter()
        .find(|r| r.then.label == "Harumasa Body")
        .unwrap();
    let cfg = fixture(&dir, &rev.then, Form::Position)?;
    let job = migrate(&dir, &cfg, rev).unwrap();
    assert!(job.files.is_empty());
    let repaired = assert_valid(&dir, &cfg, rev.now, job.lines, &[]);
    assert!(repaired.contains("match_index_count = 34791"));
    assert!(migrate(&dir, &repaired, rev).is_none());
    Ok(())
}

#[test]
fn independent_texture_switches_and_their_single_late_draw_survive() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    for (label, form) in [
        ("Rina Hair", Form::TextureTail),
        ("Qingyi Body", Form::AutoHook),
    ] {
        let p = PROFILES.iter().find(|p| p.label == label).unwrap();
        let cfg = fixture(&dir, p, form)?;
        let job = plan(&dir, &cfg, p).unwrap();
        let repaired = assert_valid(&dir, &cfg, p, job.edits, &[]);
        assert!(repaired.contains(COLORS));
        assert_eq!(repaired.matches("drawindexed = auto").count(), 1);
        assert!(repaired.contains("$active2 = 1"));
        for bad in [
            cfg.replace(COLORS, "ib = ResourceHairAIB.0\n"),
            cfg.replace(COLORS, "run = CommandListExtra\n"),
            cfg.replace(COLORS, &COLORS.replace("endif", "")),
            cfg.replace(COLORS, &format!("{COLORS}drawindexed = auto\n")),
        ] {
            assert!(plan(&dir, &bad, p).is_none());
        }
    }
    Ok(())
}

#[test]
fn converted_hidden_option_is_verifiable_but_authorizes_no_edits() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let p = PROFILES.iter().find(|p| p.label == "Rina Hair").unwrap();
    let cfg = fixture(&dir, p, Form::Position)?;
    let mut bytes = cfg.as_bytes().to_vec();
    assert!(splice(&mut bytes, plan(&dir, &cfg, p).unwrap().edits));
    let all = sections(&bytes);
    let model = Model::new(&dir, &bytes, &all, &[]);
    let mut edits = vec![];
    for (name, field, replacement) in [
        ("textureoverridehairblend", "draw", ""),
        ("textureoverridehairtexcoord", "vb1", ""),
        ("textureoverridehaira", "ib", " ib = null\n"),
    ] {
        let arms = model.switch(model.get(name).unwrap(), field).unwrap().arms;
        edits.push((arms[1].at.clone(), replacement.to_string()));
    }
    assert!(splice(&mut bytes, edits));
    let cfg = String::from_utf8(bytes)?;
    let checked = plan(&dir, &cfg, p).unwrap();
    assert!(checked.edits.is_empty());
    assert_eq!(checked.n, 3);
    for bad in [
        cfg.replace("ib = null", "ib = ResourceHairAIB.1"),
        cfg.replace("ib = null", "ib = null\n drawindexed = auto"),
        cfg.replace("draw = 3, 0", "draw = 4, 0"),
        cfg.replace("override_vertex_count = 4", "override_vertex_count = 1"),
    ] {
        assert_ne!(bad, cfg);
        assert!(plan(&dir, &bad, p).is_none());
    }
    Ok(())
}

#[test]
fn merge_with_legacy_skin_guard_gets_indexed_and_skinning_passes() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let p = PROFILES.iter().find(|p| p.label == "Rina Hair").unwrap();
    let cfg = fixture(&dir, p, Form::Guarded)?;
    let job = plan(&dir, &cfg, p).unwrap();
    let repaired = assert_valid(&dir, &cfg, p, job.edits, &[]);
    assert_eq!(
        repaired
            .matches("if DRAW_TYPE == 2 || DRAW_TYPE == 4")
            .count(),
        2
    );
    Ok(())
}

#[test]
fn partial_or_ambiguous_migration_cannot_edit_the_other_preset() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let rev = migrate::HISTORY
        .iter()
        .find(|r| r.then.label == "Koleda Hair")
        .unwrap();
    let cfg = fixture(&dir, &rev.then, Form::Position)?;
    for bad in [
        cfg.replacen("else if $swapvar == 1", "else if $swapvar == 2", 1),
        cfg.replacen("else if $swapvar == 1", "else if $swapvar == 0", 1),
        cfg.replace(
            "vb1 = ResourceHairTexcoord.1",
            "vb1 = ResourceHairTexcoord.0",
        ),
        cfg.replace("vb2 = ResourceHairBlend.1", "vb2 = ResourceHairBlend.0"),
        format!("{cfg}[TextureOverrideOther]\nhash = {}\n", rev.now.uv),
        format!("{cfg}[CommandListExtra]\nvb1 = ResourceHairTexcoord.1\n"),
    ] {
        assert!(migrate(&dir, &bad, rev).is_none());
    }
    fs::write(dir.join("index1.ib"), [0, 0, 1, 0, 4, 0])?;
    assert!(migrate(&dir, &cfg, rev).is_none());
    Ok(())
}

#[test]
fn shared_index_hook_clamps_only_verified_inline_arms() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let p = PROFILES.iter().find(|p| p.label == "Belle Hair").unwrap();
    let mut cfg = String::new();
    let mut arms = String::new();
    for (i, hash) in ["76a50b18", "9c867f32", "2cf18f34", "8f7ae834"]
        .into_iter()
        .enumerate()
    {
        let id = i + 1;
        cfg += &format!(
            "[TextureOverrideSkin{id}]\nhash = {hash}\n$style = {id}\nif $pony == 0\n handling = skip\n if DRAW_TYPE == 2 || DRAW_TYPE == 4\n  vb1 = ResourceUV\n  vb2 = ResourceBlend{id}\n  checktextureoverride = ib\n elif DRAW_TYPE == 1\n  vb0 = ResourcePosition\n  vb2 = ResourceBlend{id}\n  draw = 4,0\n endif\nendif\n"
        );
        fs::write(dir.join(format!("style{id}.buf")), [0; 4 * 32])?;
        fs::write(
            dir.join(format!("style{id}.ib")),
            [0, 0, 1, 0, 2, 0, 1, 0, 2, 0, 3, 0],
        )?;
        cfg += &format!(
            "[ResourceBlend{id}]\ntype=Buffer\nstride=32\nfilename=style{id}.buf\n[ResourcePart{id}]\ntype=Buffer\nformat=DXGI_FORMAT_R16_UINT\nfilename=style{id}.ib\n"
        );
        let cond = if i == 0 { "if" } else { "elif" };
        let count = if id == 2 || id == 3 { 9 } else { 6 };
        arms += &format!(
            " {cond} $style == {id}\n  ib = ResourcePart{id}\n  drawindexed = {count} , 0, 0 ; {id}\n"
        );
    }
    fs::write(dir.join("uv.buf"), [0; 4 * 20])?;
    fs::write(dir.join("position.buf"), [0; 4 * 40])?;
    cfg += "[ResourceUV]\nstride=20\nfilename=uv.buf\n[ResourcePosition]\nstride=40\nfilename=position.buf\n[TextureOverrideUV]\nhash=a5e62ece\nvb1=ResourceUV\n[TextureOverrideUV2]\nhash=0f1d7b96\nvb1=ResourceUV\n[TextureOverrideLimit]\nhash=992d149f\noverride_byte_stride=40\noverride_vertex_count=4\n[TextureOverrideParts]\nhash=aa9ffb85\nmatch_first_index=0\nmatch_index_count=13377\nif $pony == 0\n handling=skip\n";
    cfg += &arms;
    cfg += " endif\nendif\n";
    let job = plan(&dir, &cfg, p).unwrap();
    assert_eq!(job.edits.len(), 2);
    let mut output = cfg.as_bytes().to_vec();
    assert!(splice(&mut output, job.edits));
    let repaired = String::from_utf8(output)?;
    assert_eq!(repaired, cfg.replace("drawindexed = 9", "drawindexed = 6"));
    assert!(plan(&dir, &repaired, p).unwrap().edits.is_empty());
    for bad in [
        cfg.replace("$style = 2", "$style = 1"),
        cfg.replacen("if $pony == 0", "if $pony == 1", 1),
        cfg.replace("elif $style == 2", "elif $other == 2"),
        cfg.replace("drawindexed = 9 , 0", "drawindexed = 9 , 1"),
        cfg.replace("drawindexed = 9", "drawindexed = 8"),
        cfg.replace("ib = ResourcePart2", "ib = ResourcePart3"),
        cfg.replace(
            "ib = ResourcePart2",
            "ib = ResourcePart2\nrun = CommandListOther",
        ),
        cfg.replace("9c867f32", "d4ff3f35"),
        cfg.replace("match_index_count=13377", "match_index_count=13376"),
    ] {
        assert!(plan(&dir, &bad, p).is_none());
    }
    // Unknown skin and a known sibling can have equal lengths and extrema
    // but different triangles. That is not evidence that they are aliases.
    fs::write(dir.join("style2.ib"), [1, 0, 0, 0, 2, 0, 1, 0, 2, 0, 3, 0])?;
    assert!(plan(&dir, &cfg, p).is_none());
    Ok(())
}

#[test]
fn parallel_skin_and_part_selectors_fix_only_the_oversized_style() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let p = PROFILES.iter().find(|p| p.label == "Sunna Hair").unwrap();
    let mut cfg = String::from(
        r#"[KeyHair]
key = 8
type = cycle
$style = 0,1,2
[TextureOverrideHairBlend]
hash = 0c183c3f
if $style != 2
 handling = skip
endif
if $style == 1
 vb2 = ResourceHairBlend.Z
 if DRAW_TYPE == 1
  vb0 = ResourceHairPosition.Z
  draw = 8, 0
 endif
else if $style == 0
 vb2 = ResourceHairBlend.Def
 if DRAW_TYPE == 1
  vb0 = ResourceHairPosition.Def
  draw = 6, 0
 endif
endif
[TextureOverrideHairTexcoord]
hash = 06bea24e
if $style != 2
 if $style == 1
  vb1 = ResourceHairTexcoord.Z
 elif $style == 0
  vb1 = ResourceHairTexcoord.Def
 endif
endif
[TextureOverrideHairVertexLimitRaise]
hash = cc070c66
if $style == 1
 override_vertex_count = 8
elif $style == 0
 override_vertex_count = 6
endif
override_byte_stride = 40
[TextureOverrideHairIB]
hash = 904ecd0f
if $style != 2
 handling = skip
endif
"#,
    );
    for (name, start, requested) in [("A", 0, 6), ("B", 26520, 9)] {
        cfg += &format!(
            r#"[TextureOverrideHair{name}]
hash = 904ecd0f
match_first_index = {start}
if $style != 2
 if $style == 1
  ib = ResourceHair{name}IB.Z
 elif $style == 0
  ib = ResourceHair{name}IB.Def
 endif
 Resource\ZZMI\LightMap = null
 run = CommandList\ZZMI\SetTextures
 if $style == 1
  drawindexed = {requested}, 0, 0
 elif $style == 0
  drawindexed = 3, 0, 0
 endif
else
 Resource\ZZMI\Diffuse = ref ResourceOriginal
 run = CommandList\ZZMI\SetTextures
endif
"#
        );
    }
    for (style, n) in [("Z", 7), ("Def", 6)] {
        for (role, width) in [("Position", 40), ("Blend", 32), ("Texcoord", 20)] {
            let file = format!("{}{}.buf", style.to_lowercase(), role.to_lowercase());
            fs::write(dir.join(&file), vec![0; n * width])?;
            cfg += &format!(
                "[ResourceHair{role}.{style}]\ntype=Buffer\nstride={width}\nfilename={file}\n"
            );
        }
        for (name, indices) in [
            ("A", vec![0u32, 1, 2]),
            (
                "B",
                if n == 7 {
                    vec![3, 4, 5, 4, 5, 6]
                } else {
                    vec![3, 4, 5]
                },
            ),
        ] {
            let file = format!("{}{}.ib", style.to_lowercase(), name.to_lowercase());
            fs::write(
                dir.join(&file),
                indices
                    .into_iter()
                    .flat_map(u32::to_le_bytes)
                    .collect::<Vec<_>>(),
            )?;
            cfg += &format!(
                "[ResourceHair{name}IB.{style}]\ntype=Buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename={file}\n"
            );
        }
    }
    let job = plan(&dir, &cfg, p).unwrap();
    assert_eq!((job.n, job.edits.len()), (7, 4));
    let mut out = cfg.as_bytes().to_vec();
    assert!(splice(&mut out, job.edits));
    let repaired = String::from_utf8(out)?;
    assert_eq!(
        repaired,
        cfg.replace("draw = 8,", "draw = 7,")
            .replace("count = 8", "count = 7")
            .replace("drawindexed = 6,", "drawindexed = 3,")
            .replace("drawindexed = 9,", "drawindexed = 6,")
    );
    assert!(plan(&dir, &repaired, p).unwrap().edits.is_empty());
    for bad in [
        cfg.replacen("if $style != 2", "if $style != 0", 1),
        cfg.replacen("elif $style == 0", "elif $style == 1", 1),
        cfg.replacen("if $style == 1", "if $style == 2", 1),
        cfg.replace("count = 8", "count = 9"),
        cfg.replace("ib = ResourceHairBIB.Z", "ib = ResourceHairBIB.Def"),
        cfg.replace("drawindexed = 9,", "drawindexed = 3,"),
        cfg.replace("drawindexed = 9, 0", "drawindexed = 9, 1"),
        cfg.replace("else\n Resource", "else\n drawindexed = auto\n Resource"),
    ] {
        assert!(plan(&dir, &bad, p).is_none());
    }
    fs::write(dir.join("za.ib"), [0u8; 12])?;
    assert!(plan(&dir, &cfg, p).is_none());
    Ok(())
}

pub(in super::super) fn absent_export(dir: &Path) -> Result<String> {
    let mut cfg = String::from(KEYS);
    for id in 0..=1 {
        fs::create_dir(dir.join(format!("style{id}")))?;
    }
    for part in ["Hair", "Body"] {
        let p = PROFILES
            .iter()
            .find(|p| p.label == format!("Rina {part}"))
            .unwrap();
        let name = format!("Rina{part}");
        for (role, hash, extra) in [
            ("Position", p.position, "$active = 1\n"),
            ("Texcoord", p.uv, ""),
            ("IB", p.ib, ""),
            (
                "A",
                p.ib,
                "match_first_index = 0\nrun = CommandListSkinTexture\n",
            ),
        ] {
            cfg += &format!(
                "[TextureOverride{name}{role}]\nhash = {hash}\n{extra}run = CommandList{name}{role}\n[CommandList{name}{role}]\n"
            );
            for (i, key) in ["if", "else if"].iter().enumerate() {
                cfg += &format!("{key} $swapvar == {i}\n");
                let r = format!("Resource{name}");
                cfg += &match role {
                    "Position" => format!(
                        " handling = skip\n vb0 = {r}Position.{i}\n vb2 = {r}Blend.{i}\n draw = 3, 0\n"
                    ),
                    "Texcoord" => format!(" vb1 = {r}Texcoord.{i}\n"),
                    "IB" => String::from(" handling = skip\n drawindexed = auto\n"),
                    _ => format!(
                        " run = CommandListSkinTexture\n ib = {r}AIB.{i}\n drawindexed = auto\n"
                    ),
                };
            }
            cfg += "endif\n";
        }
        cfg += &format!(
            "[TextureOverride{name}VertexLimitRaise]\nhash = {}\n",
            p.output
        );
        for id in 0..=1 {
            for (role, stride) in [
                ("Position", 40),
                ("Blend", 32),
                ("Texcoord", migrate::width(p.layout().unwrap().1)),
                ("AIB", 0),
            ] {
                let base = format!("style{id}/{name}").to_lowercase();
                let (file, spec, data) = if stride == 0 {
                    (
                        format!("{base}a.ib"),
                        "format=DXGI_FORMAT_R16_UINT".to_string(),
                        vec![0, 0, 1, 0, 2, 0],
                    )
                } else {
                    (
                        format!("{base}{}.buf", role.to_lowercase()),
                        format!("stride={stride}"),
                        vec![0; stride * 3],
                    )
                };
                if part == "Body" {
                    fs::write(dir.join(&file), data)?;
                }
                cfg +=
                    &format!("[Resource{name}{role}.{id}]\ntype=Buffer\n{spec}\nfilename={file}\n");
            }
        }
    }
    Ok(cfg)
}

#[test]
fn restored_base_hair_requires_all_presets_absent_and_a_verified_companion() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let cfg = absent_export(&dir)?;
    let hair = PROFILES.iter().find(|p| p.label == "Rina Hair").unwrap();
    let body = PROFILES.iter().find(|p| p.label == "Rina Body").unwrap();
    let repair = |input: &str| {
        let mut audit = Audit::default();
        index_configs(
            &[(dir.join("merged.ini"), input.as_bytes().to_vec())],
            &mut audit,
        );
        let all = sections(input.as_bytes());
        let model = Model::new(&dir, input.as_bytes(), &all, &[]);
        model.missing_merged(hair, &audit)
    };
    let (edits, note) = repair(&cfg).unwrap();
    assert!(note.contains("game's original hair"));
    let mut bytes = cfg.as_bytes().to_vec();
    assert!(splice(&mut bytes, edits));
    let out = String::from_utf8(bytes)?;
    assert!(out.starts_with(KEYS));
    assert!(repair(&out).is_none());
    let all = sections(out.as_bytes());
    let model = Model::new(&dir, out.as_bytes(), &all, &[]);
    let active = model.single(hair.position).unwrap();
    assert_eq!(active.value("$active"), "1");
    assert!(!active.has("run"));
    assert_eq!(
        model.single(hair.ib).unwrap().value("run"),
        "commandlistskintexture"
    );
    assert!(!all.iter().any(|s| s.name.starts_with("resourcerinahair")));
    let sibling = model.variants(body).unwrap();
    assert_eq!(sibling.n, 3);
    let mut bytes = out.as_bytes().to_vec();
    assert!(splice(&mut bytes, sibling.edits));
    let final_text = String::from_utf8(bytes)?;
    assert!(plan(&dir, &final_text, body).unwrap().edits.is_empty());
    let all = sections(final_text.as_bytes());
    let model = Model::new(&dir, final_text.as_bytes(), &all, &[]);
    let common = model.get("commandlistrinabodyib").unwrap();
    let local = model.get("commandlistrinabodya").unwrap();
    assert!(!common.has("drawindexed"));
    assert_eq!(
        local
            .fields
            .iter()
            .filter(|(k, _, _)| k == "drawindexed")
            .count(),
        2
    );
    for bad in [
        cfg.replace("rinabodyposition.buf", "missing.buf"),
        cfg.replace("style1/rinahairblend.buf", "style0/rinahairblend.buf"),
        cfg.replace("$swapvar = 0,1,2", "$swapvar = 0,2"),
        cfg.replace("ib = ResourceRinaHairAIB.1", "ib = null"),
        cfg.replace(
            "ib = ResourceRinaBodyAIB.1\n drawindexed = auto",
            "ib = ResourceRinaBodyAIB.1\n drawindexed = 3,0,0",
        ),
        format!("{cfg}[CommandListMore]\nvb2 = ResourceRinaHairBlend.0\n"),
    ] {
        assert_ne!(bad, cfg);
        assert!(repair(&bad).is_none());
    }
    fs::write(dir.join("style1/rinahairblend.buf"), [0; 96])?;
    assert!(repair(&cfg).is_none());
    Ok(())
}

const PALETTE: &str = r"if $color == 0
 Resource\ZZMI\Diffuse = ref ResourceStyle.0
else if $color == 1
 Resource\ZZMI\Diffuse = ref ResourceStyle.1
endif
Resource\ZZMI\NormalMap = ref ResourceNormal
run = CommandList\ZZMI\SetTextures
";

fn sample_images(dir: &Path) -> Result<()> {
    let mut image = [0u8; 132];
    image[..8].copy_from_slice(b"DDS |\0\0\0");
    image[12] = 1;
    image[16] = 1;
    for name in ["style0.dds", "style1.dds", "normal.dds"] {
        fs::write(dir.join(name), image)?;
    }
    Ok(())
}

fn color_export(dir: &Path, p: &Profile, merged: bool) -> Result<String> {
    sample_images(dir)?;
    let base = fixture(dir, p, Form::Guarded)?;
    let (main, _) = base.split_once("[CommandListGuard]").unwrap();
    let mut cfg = main
        .replace(
            "0,1,2",
            "0,1\n[KeyColor]\nkey = VK_UP\ntype = cycle\n$color = 0,1",
        )
        .replace(
            "[TextureOverrideHairIB]",
            "override_vertex_count = 7\noverride_byte_stride = 92\n[TextureOverrideHairIB]",
        )
        .replace(
            "run = CommandListGuard",
            "handling = skip\ndrawindexed = auto",
        )
        .replace(
            "run = CommandListPart\n",
            &format!("run = CommandListPart\n{PALETTE}"),
        )
        .replace(
            "[ResourceStyle.0]",
            "[ResourceStyle.0]\nfilename = style0.dds",
        )
        .replace(
            "[ResourceStyle.1]",
            "[ResourceStyle.1]\nfilename = style1.dds",
        )
        .replace("draw = 3, 0", "draw = 7, 0");
    if !merged {
        let (header, _) = cfg.split_once("[CommandListSkin]").unwrap();
        let direct = "handling = skip\nvb2 = ResourceHairBlend\nif DRAW_TYPE == 1\n\
                      vb0 = ResourceHairPosition\n draw = 7, 0\nendif";
        cfg = header
            .replace("run = CommandListSkin", direct)
            .replace("run = CommandListTexcoord", "vb1 = ResourceHairTexcoord")
            .replace("run = CommandListPart", "ib = ResourceHairAIB")
            .replace("[ResourceHairPosition.0]", "[ResourceHairPosition]")
            .replace("[ResourceHairBlend.0]", "[ResourceHairBlend]")
            .replace("[ResourceHairTexcoord.0]", "[ResourceHairTexcoord]")
            .replace("[ResourceHairAIB.0]", "[ResourceHairAIB]");
    }
    cfg += "[ResourceNormal]\nfilename = normal.dds\n";
    Ok(cfg)
}

#[test]
fn shared_auto_waits_for_color_after_direct_or_preset_binding() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let p = PROFILES.iter().find(|p| p.label == "Rina Hair").unwrap();
    for merged in [true, false] {
        let cfg = color_export(&dir, p, merged)?;
        let mut data = cfg.as_bytes().to_vec();
        let mut report = Report::default();
        apply(&dir.join("export.ini"), &mut data, &mut report, &[], false);
        assert_eq!(report.draw_fixes, 1);
        let text = std::str::from_utf8(&data)?;
        assert!(text.starts_with(cfg.split_once("[TextureOverride").unwrap().0));
        assert!(text.contains(&format!("{PALETTE}drawindexed = auto\n")));
        assert!(text.contains("draw = 3, 0"));
        assert!(text.contains("override_byte_stride = 92"));
        assert_eq!(
            text.lines()
                .filter(|l| l.trim() == "drawindexed = auto")
                .count(),
            1
        );
        let n = if merged { 4 } else { 3 };
        let all = sections(&data);
        let model = Model::new(&dir, &data, &all, &[]);
        assert_eq!(
            model
                .single(p.output)
                .unwrap()
                .value("override_vertex_count"),
            n.to_string()
        );
        let next = model.plan(p, false).or_else(|| model.variants(p)).unwrap();
        assert_eq!((next.n, next.high), (n, n - 1));
        assert!(next.edits.is_empty());
        let repaired = data.clone();
        apply(&dir.join("export.ini"), &mut data, &mut report, &[], false);
        assert_eq!(repaired, data);
        assert_eq!(report.draw_fixes, 1);
    }
    Ok(())
}

#[test]
fn unknown_texture_flow_or_incomplete_presets_keep_the_original_draw() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let p = PROFILES.iter().find(|p| p.label == "Rina Hair").unwrap();
    for merged in [true, false] {
        let cfg = color_export(&dir, p, merged)?;
        for bad in [
            cfg.replace("$color = 0,1", "$color = 0,1,2"),
            cfg.replace("else if $color == 1", "else if $color == 0"),
            cfg.replace("ResourceStyle.1\n", "ResourceMissing\n"),
            cfg.replace("normal.dds", "style0.dds.bak"),
            cfg.replace("override_vertex_count = 7", "override_vertex_count = 5"),
            cfg.replace(PALETTE, &format!("{PALETTE}ib = null\n")),
            cfg.replace(PALETTE, &format!("{PALETTE}drawindexed = auto\n")),
            cfg.replace("else if $color", "drawindexed = 3, 0, 0\nelse if $color"),
            cfg.replace("else if $color", "run = CommandListExtra\nelse if $color"),
            cfg.replace("else if $color", "$active = 0\nelse if $color"),
            cfg.replace("draw = 7, 0", "draw = 7, 1"),
        ] {
            assert_ne!(bad, cfg);
            assert!(plan(&dir, &bad, p).is_none());
        }
        if merged {
            for bad in [
                cfg.replace("$swapvar = 0,1", "$swapvar = 0,1,2"),
                cfg.replace("ib = ResourceHairAIB.1", "ib = ResourceHairAIB.0"),
                cfg.replace(PALETTE, &PALETTE.replace("$color", "$swapvar")),
                cfg.replace(
                    "draw = 7, 0 ; keep comment 1",
                    "draw = 5, 0 ; keep comment 1",
                ),
            ] {
                assert_ne!(bad, cfg);
                assert!(plan(&dir, &bad, p).is_none());
            }
            // Last index exists, but an unused interior vertex invalidates
            // the complete-coverage proof for the entire preset group.
            fs::write(dir.join("index1.ib"), [0, 0, 1, 0, 3, 0])?;
            assert!(plan(&dir, &cfg, p).is_none());
        }
    }
    Ok(())
}

fn guarded_merge(dir: &Path, rev: &Revision) -> Result<String> {
    let p = &rev.then;
    let original = fixture(dir, p, Form::Guarded)?;
    let (main, _) = original.split_once("[CommandListGuard]").unwrap();
    let mut cfg = main
        .replace("0,1,2", "0,1")
        .replace(
            "[TextureOverrideHairBlend]",
            "[TextureOverrideHairPosition]",
        )
        .replace(p.blend, p.position)
        .replace(
            "run = CommandListGuard",
            "handling = skip\ndrawindexed = auto",
        );
    sample_images(dir)?;
    for slot in 0..2 {
        let ib = format!("ib = ResourceHairAIB.{slot}");
        let style = format!("ResourceStyle.{slot}");
        cfg=cfg.replace(&ib,&format!("{ib}\n Resource\\ZZMI\\Diffuse = ref {style}\n run = CommandList\\ZZMI\\SetTextures"))
            .replace(&format!("[{style}]"),&format!("[{style}]\nfilename = style{slot}.dds"));
    }
    Ok(cfg)
}

#[test]
fn guarded_position_merge_moves_one_shared_auto_into_each_complete_arm() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let rev = migrate::HISTORY
        .iter()
        .find(|r| r.then.label == "Harumasa Body")
        .unwrap();
    let cfg = guarded_merge(&dir, rev)?;
    let job = migrate(&dir, &cfg, rev).unwrap();
    assert!(job.files.is_empty());
    let after = assert_valid(&dir, &cfg, rev.now, job.lines, &[]);
    assert_eq!(after.matches("SetTextures\n drawindexed = auto").count(), 2);
    assert_eq!(after.matches("$active = 1").count(), 1);
    assert_eq!(
        after
            .lines()
            .filter(|l| l.trim() == "drawindexed = auto")
            .count(),
        2
    );
    assert!(migrate(&dir, &after, rev).is_none());
    for bad in [
        cfg.replace("0,1", "0,1,2"),
        cfg.replace("if DRAW_TYPE == 1", "if DRAW_TYPE == 4"),
        cfg.replace("ResourceHairAIB.1\n", "ResourceHairAIB.0\n"),
        cfg.replace("ref ResourceStyle.0", "ref ResourceStyle.1"),
        cfg.replace("style1.dds", "missing.dds"),
        cfg.replace(
            "run = CommandList\\ZZMI\\SetTextures",
            "run = CommandListOther",
        ),
        cfg.replace("drawindexed = auto", "drawindexed = 3, 0, 0"),
        cfg.replace("draw = 7, 0", "draw = 2, 0"),
        cfg.replace(
            "ib = ResourceHairAIB.0",
            "ib = ResourceHairAIB.0\n drawindexed = auto",
        ),
        format!("{cfg}[TextureOverridePassive]\nhash = {}\n", rev.now.blend),
    ] {
        assert_ne!(bad, cfg);
        assert!(migrate(&dir, &bad, rev).is_none());
    }
    fs::write(dir.join("index1.ib"), [0, 0, 1, 0, 3, 0])?;
    assert!(migrate(&dir, &cfg, rev).is_none());
    Ok(())
}

#[test]
fn guarded_extra_detail_keeps_the_games_second_part_and_uses_staged_uv() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let p = PROFILES.iter().find(|p| p.label == "Belle Body").unwrap();
    let mut cfg = format!(
        "[TextureOverrideBodyPosition]\nhash = {}\nhandling = skip\nvb2 = ResourceBodyBlend\nif DRAW_TYPE == 1\n vb0 = ResourceBodyPosition\n draw = 3, 0\nendif\n\
         [TextureOverrideBodyTexcoord]\nhash = {}\nvb1 = ResourceBodyTexcoord\n\
         [TextureOverrideBodyVertexLimitRaise]\nhash = {}\n\
         [TextureOverrideBodyA]\nhash = {}\nhandling = skip\nmatch_first_index = 0\nib = ResourceBodyAIB\n\
         Resource\\ZZMI\\NormalMap = ref ResourceNormal\nrun = CommandList\\ZZMI\\SetTextures\ndrawindexed = auto\n\
         [ResourceNormal]\nfilename = normal.dds\n\
         [ResourceBodyAIB]\ntype = Buffer\nformat = R16_UINT\nfilename = local.ib\n",
        p.position, p.uv, p.output, p.ib
    );
    sample_images(&dir)?;
    fs::write(dir.join("local.ib"), [0, 0, 1, 0, 2, 0])?;
    for (role, width) in [("Position", 40), ("Blend", 32), ("Texcoord", 24)] {
        let file = format!("{}.buf", role.to_lowercase());
        cfg +=
            &format!("[ResourceBody{role}]\ntype = Buffer\nstride = {width}\nfilename = {file}\n");
        if role != "Texcoord" {
            fs::write(dir.join(file), vec![0; 3 * width])?;
        }
    }
    let pending = [(dir.join("texcoord.buf"), vec![0; 3 * 24])];
    let check = |src: &str| {
        let all = sections(src.as_bytes());
        Model::new(&dir, src.as_bytes(), &all, &pending).guarded_position(p)
    };
    assert!(plan(&dir, &cfg, p).is_none());
    let mut data = cfg.as_bytes().to_vec();
    let mut report = Report::default();
    apply(
        &dir.join("case.ini"),
        &mut data,
        &mut report,
        &pending,
        false,
    );
    assert_eq!(report.draw_fixes, 1);
    let text = std::str::from_utf8(&data)?;
    assert!(text.contains("checktextureoverride = ib"));
    assert!(text.contains("override_vertex_count = 3"));
    assert!(text.ends_with(cfg.split_once("[TextureOverrideBodyA]").unwrap().1));
    let all = sections(&data);
    let model = Model::new(&dir, &data, &all, &pending);
    assert!(model.plan(p, false).unwrap().edits.is_empty());
    assert!(model.single(p.ib).is_some());
    assert!(!model.draws(p).unwrap().complete);
    for bad in [
        cfg.replace("if DRAW_TYPE == 1", "if DRAW_TYPE == 2"),
        cfg.replace("draw = 3, 0", "draw = 4, 0"),
        cfg.replace("drawindexed = auto", "drawindexed = 3, 0, 0"),
        cfg.replace("match_first_index = 0", "match_first_index = 31275"),
        cfg.replace("normal.dds", "missing.dds"),
        format!(
            "{cfg}[TextureOverrideBodyB]\nhash = {}\nmatch_first_index = 31275\n",
            p.ib
        ),
        format!("{cfg}[TextureOverrideDuplicate]\nhash = {}\n", p.blend),
    ] {
        assert_ne!(bad, cfg);
        assert!(check(&bad).is_none());
    }
    Ok(())
}
