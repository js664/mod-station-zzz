use super::*;

// Use opaque section names for the real summer profile. For an unknown
// LOD, the three streams must be linked by their companion names.
fn mesh(dir: &Path, n: usize, stride: usize, uav: Option<usize>, lod: bool) -> Result<()> {
    fs::create_dir_all(dir)?;
    let (a, b, c, d, output) = if lod {
        (
            "XBlend_Lod1",
            "XTexcoord_Lod1",
            "XA_Lod1",
            "XVertexLimitRaise_Lod1",
            "12456789",
        )
    } else {
        ("Bones", "UV", "FaceA", "Cap", "051d5424")
    };
    let mut ini = format!(
        "[TextureOverride{a}]\nhash = b36f6834\nrun = CommandListSkin\n\
        [CommandListSkin]\nvb0 = ResourceP\nvb2 = ResourceB\ndraw = {n}, 0\n\
        [TextureOverride{b}]\nhash = 91cdde70\nvb1 = ResourceT\n\
        [TextureOverride{c}]\nhash = 619c5c94\nib = ResourceIDX\n\
        [TextureOverride{d}]\nhash = {output}\noverride_vertex_count = {n}\noverride_byte_stride = {stride}\n"
    );
    if let Some(width) = uav {
        ini.push_str(&format!("uav_byte_stride = {width}\n"));
    }
    ini.push_str("run = CommandListNeverCopyThis\n");
    for (name, width) in [("P", 40), ("T", 20), ("B", 32)] {
        let file = format!("{name}.buf");
        fs::write(dir.join(&file), vec![0u8; width * n])?;
        ini.push_str(&format!(
            "[Resource{name}]\nstride = {width}\nfilename = {file}\n"
        ));
    }
    fs::write(dir.join("mod.ini"), ini)?;
    Ok(())
}

#[test]
fn enabled_and_disabled_meshes_keep_independent_maxima_across_swaps() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let a = root.join("Belle/Blue");
    let b = root.join("Belle/DISABLED_Orange");
    mesh(&a, 90, 80, Some(80), false)?;
    mesh(&b, 120, 40, Some(20), false)?;
    mesh(&b.join("LOD"), 33, 40, None, true)?;
    let result = sync(root, true)?;
    assert_eq!((result.checked, result.skipped, result.meshes), (3, 0, 2));
    assert_eq!(
        result.outfits,
        BTreeSet::from(["belle/blue".into(), "belle/orange".into()])
    );
    assert!(result.changed);
    let path = root.join(FILE);
    let generated = fs::read_to_string(&path)?;
    assert!(owned(&generated));
    let hooks = sections(generated.as_bytes());
    assert_eq!(hooks.len(), 3);
    for h in &hooks {
        assert!(h.fields.iter().all(|(field, _, _)| matches!(
            field.as_str(),
            "hash"
                | "match_priority"
                | "override_vertex_count"
                | "override_byte_stride"
                | "uav_byte_stride"
        )));
    }
    assert_eq!(hooks[0].value("hash"), "051d5424");
    assert_eq!(hooks[0].value("override_vertex_count"), "90");
    assert_eq!(hooks[0].value("override_byte_stride"), "80");
    assert_eq!(hooks[0].value("match_priority"), "-200");
    assert_eq!(hooks[1].value("override_vertex_count"), "120");
    assert_eq!(hooks[1].value("uav_byte_stride"), "20");
    assert_eq!(hooks[1].value("match_priority"), "-201");
    assert_eq!(hooks[2].value("hash"), "12456789");
    assert!(!generated.contains("CommandList"));
    fs::rename(&a, root.join("Belle/DISABLED_Blue"))?;
    let current = root.join("Belle/Orange");
    fs::rename(&b, &current)?;
    assert!(!sync(root, true)?.changed);
    assert_eq!(fs::read_to_string(&path)?, generated);
    fs::rename(current, tmp.path().join(".staging"))?;
    let result = sync(root, true)?;
    assert!(result.changed);
    assert_eq!((result.checked, result.meshes), (1, 1));
    assert_eq!(sections(&fs::read(&path)?).len(), 1);
    assert!(sync(root, false)?.changed);
    assert!(!path.exists());
    assert!(!sync(root, false)?.changed);
    Ok(())
}

#[test]
fn skip_unproven_outputs_hidden_staging_and_nested_disabled_variants() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    for skip in [
        "Belle/.incoming",
        "DISABLED_Belle/B",
        "Belle/A/DISABLED_B",
        "Belle/A/.stage",
    ] {
        mesh(&root.join(skip), 100, 40, None, false)?;
    }
    let missing = root.join("Belle/Missing");
    mesh(&missing, 100, 40, None, false)?;
    fs::write(missing.join("B.buf"), [0; 31])?;
    mesh(&root.join("Belle/Invalid"), 100, 40, Some(0), false)?;
    let wrong = root.join("Belle/Wrong");
    mesh(&wrong, 100, 40, None, true)?;
    let custom = wrong.join("mod.ini");
    let content = fs::read_to_string(&custom)?.replace(
        "override_vertex_count = 100",
        "override_vertex_count = 999999",
    );
    fs::write(custom, content)?;
    let info = sync(root, true)?;
    assert_eq!((info.checked, info.skipped, info.meshes), (3, 3, 0));
    assert!(!root.join(FILE).exists());
    Ok(())
}

#[test]
fn never_replace_or_remove_an_unowned_or_edited_swap_file() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    mesh(&root.join("Belle/Outfit"), 80, 40, None, false)?;
    sync(root, true)?;
    let target = root.join(FILE);
    let edited = fs::read_to_string(&target)?.replace("= 80", "= 100");
    for custom in [edited, "; personal settings".into()] {
        fs::write(&target, &custom)?;
        assert!(sync(root, true).is_err());
        assert!(sync(root, false).is_err());
        assert_eq!(fs::read_to_string(&target)?, custom);
    }
    Ok(())
}

#[test]
fn old_direct_exports_are_protected_before_repair_only_with_complete_proof() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let dir = root.join("Zhu Yuan/DISABLED_Straitjacket");
    fs::create_dir_all(&dir)?;
    let ini = r#"[TextureOverridePosition]
hash=f3569f8d
vb2=ResourceB
vb0=ResourceP
handling=skip
draw=3,0
[TextureOverrideUV]
hash=160872c0
vb1=ResourceT
[TextureOverrideBlend]
hash=5e942526
[TextureOverrideLimit]
hash=291f7f5a
[TextureOverrideIB]
hash=a4aeb1d5
handling=skip
[TextureOverrideBody]
hash=a4aeb1d5
match_first_index=0
ib=ResourceIndex
drawindexed=auto
[ResourceIndex]
format=R16_UINT
filename=index.ib
[ResourceP]
stride=40
filename=p.buf
[ResourceB]
stride=32
filename=b.buf
[ResourceT]
stride=24
filename=t.buf
"#;
    let file = dir.join("old.ini");
    fs::write(&file, ini)?;
    for (name, stride) in [("p", 40), ("b", 32), ("t", 24)] {
        fs::write(dir.join(format!("{name}.buf")), vec![0u8; 3 * stride])?;
    }
    fs::write(dir.join("index.ib"), [0, 0, 1, 0, 2, 0])?;
    let result = sync(root, true)?;
    assert_eq!(result.meshes, 1);
    let output = fs::read_to_string(root.join(FILE))?;
    assert!(output.contains("hash = 291f7f5a"));
    assert!(output.contains("override_vertex_count = 3"));
    assert!(!output.contains("Resource"));
    assert_eq!(fs::read_to_string(&file)?, ini);
    assert!(!sync(root, true)?.changed);
    for broken in [
        ini.replace("f3569f8d", "01234567"),
        ini.replace("draw=3,0", "draw=4,0"),
        ini.replace("hash=291f7f5a", "hash=291f7f5a\nrun=CommandListOther"),
        ini.replace("match_first_index=0", "match_first_index=2"),
        ini.replace("filename=p.buf", "filename=../p.buf"),
    ] {
        fs::write(&file, broken)?;
        assert_eq!(sync(root, true)?.meshes, 0);
    }
    fs::write(&file, ini)?;
    fs::write(dir.join("index.ib"), [0, 0, 1, 0, 3, 0])?;
    assert_eq!(sync(root, true)?.meshes, 0);
    fs::write(dir.join("index.ib"), [0, 0, 1, 0, 2, 0])?;
    fs::write(dir.join("t.buf"), [0; 71])?;
    assert_eq!(sync(root, true)?.meshes, 0);
    Ok(())
}

#[test]
fn only_increased_verified_limits_prompt_a_reload() {
    let mut report = Report::default();
    report.meshes.insert("291f7f5a".into(), (44450, 40));
    let before = b"[TextureOverrideBody]\nhash=291f7f5a\noverride_vertex_count=27900\n";
    let after = b"[TextureOverrideBody]\nhash=291f7f5a\noverride_vertex_count=44450\n";
    report.check_capacity(after, after);
    report.check_capacity(after, before);
    report.check_capacity(
        before,
        b"[TextureOverrideBody]\nhash=ffffffff\noverride_vertex_count=44450\n",
    );
    assert!(report.reload_hint().is_none());
    report.check_capacity(before, after);
    assert!(report.reload_hint().unwrap().contains("44450"));
}
