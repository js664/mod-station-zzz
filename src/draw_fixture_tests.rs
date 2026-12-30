//! Synthetic exports for the draw paths seen in the repair corpus. Assets stay
//! in a temporary directory, including the rollback history.
use super::*;
use sha2::{Digest, Sha256};

struct Outfit {
    _temp: tempfile::TempDir,
    root: PathBuf,
    history: PathBuf,
    ini: PathBuf,
}
impl Outfit {
    fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("DISABLED_outfit");
        fs::create_dir(&root)?;
        let root = root.canonicalize()?;
        Ok(Self {
            history: temp.path().join("history"),
            ini: root.join("outfit.ini"),
            root,
            _temp: temp,
        })
    }

    /// Keep the real stream sizes even for the 310,571 vertex case. Only the
    /// small index list needs nonzero contents for these structural checks.
    fn resources(
        &self,
        stem: &str,
        suffix: &str,
        size: usize,
        uv: usize,
        indices: &[u32],
    ) -> Result<String> {
        let mut ini = String::new();
        for (role, stride) in [("Position", 40), ("Blend", 32), ("Texcoord", uv)] {
            let resource = format!("{stem}{role}{suffix}");
            let file = format!("{}.buf", resource.to_ascii_lowercase());
            fs::File::create_new(self.root.join(&file))?.set_len((size * stride) as u64)?;
            ini += &format!(
                "[Resource{resource}]\ntype = Buffer\nstride = {stride}\nfilename = {file}\n"
            );
        }
        let name = format!("{}a{suffix}.ib", stem.to_ascii_lowercase());
        fs::write(
            self.root.join(&name),
            indices
                .iter()
                .flat_map(|x| x.to_le_bytes())
                .collect::<Vec<_>>(),
        )?;
        ini += &format!(
            "[Resource{stem}AIB{suffix}]\ntype = Buffer\nformat = DXGI_FORMAT_R32_UINT\nfilename = {name}\n"
        );
        Ok(ini)
    }

    fn assets(&self) -> Result<HashMap<PathBuf, Vec<u8>>> {
        let mut out = HashMap::new();
        for entry in fs::read_dir(&self.root)? {
            let file = entry?.path();
            if file != self.ini {
                out.insert(file.clone(), Sha256::digest(fs::read(file)?).to_vec());
            }
        }
        Ok(out)
    }

    fn run(&self, undo: bool, force: bool) -> Report {
        execute_with_counts(&self.root, &self.history, undo, force, |_, _| {})
    }

    fn round_trip(&self, src: &str) -> Result<(Report, String)> {
        self.repair_and_undo(src, false)
    }
    fn repair_and_undo(&self, src: &str, force: bool) -> Result<(Report, String)> {
        fs::write(&self.ini, src)?;
        let files = self.assets()?;
        let first = self.run(false, force);
        assert!(first.fixes > 0, "{:?}", first.lines);
        let after = fs::read_to_string(&self.ini)?;
        assert_ne!(after, src);
        assert_eq!(files, self.assets()?);
        let snapshot = latest(&self.history).expect("one repair snapshot");
        assert_eq!(src, fs::read_to_string(snapshot.join("before/outfit.ini"))?);
        assert_eq!(
            after,
            fs::read_to_string(snapshot.join("after/outfit.ini"))?
        );
        let second = self.run(false, force);
        assert_eq!(second.fixes, 0, "{:?}", second.lines);
        assert_eq!(second.meshes, first.meshes);
        assert_eq!(after, fs::read_to_string(&self.ini)?);
        assert_eq!(latest(&self.history), Some(snapshot));
        let undo = self.run(true, false);
        assert_eq!(undo.fixes, 1, "{:?}", undo.lines);
        assert!(latest(&self.history).is_none());
        assert_eq!(src, fs::read_to_string(&self.ini)?);
        assert_eq!(files, self.assets()?);
        Ok((first, after))
    }

    fn unchanged(&self, src: &str) -> Result<()> {
        fs::write(&self.ini, src)?;
        for force in [false, true] {
            let result = self.run(false, force);
            assert!(result.checked > 0, "{:?}", result.lines);
            assert_eq!(result.fixes, 0, "{:?}", result.lines);
            assert_eq!(fs::read_to_string(&self.ini)?, src);
            assert!(latest(&self.history).is_none());
        }
        Ok(())
    }
}

fn section<'a>(all: &'a [Section], name: &str) -> &'a Section {
    let mut matching = all.iter().filter(|s| s.name.eq_ignore_ascii_case(name));
    let found = matching
        .next()
        .unwrap_or_else(|| panic!("missing [{name}]"));
    assert!(matching.next().is_none(), "duplicate [{name}]");
    found
}

fn assert_bridge(s: &Section, stem: &str, n: usize) {
    // The order matters. Never issue the skin draw or bind the wrong buffer
    // during the indexed pass.
    let mut route = s
        .fields
        .iter()
        .filter(|(k, _, _)| {
            matches!(
                k.as_str(),
                "if draw_type"
                    | "elif draw_type"
                    | "vb0"
                    | "vb1"
                    | "vb2"
                    | "draw"
                    | "checktextureoverride"
            )
        })
        .map(|(k, v, _)| format!("{k}={}", v.replace(' ', "")))
        .collect::<Vec<_>>();
    let stem = stem.to_ascii_lowercase();
    assert_eq!(route.len(), 8);
    // Either order is valid for the two inputs to the skinning draw.
    route[1..3].sort();
    route[5..7].sort();
    let expected = [
        "if draw_type==2||draw_type==4".to_owned(),
        format!("vb1=resource{stem}texcoord"),
        format!("vb2=resource{stem}blend"),
        "checktextureoverride=ib".to_string(),
        "elif draw_type==1".to_owned(),
        format!("vb0=resource{stem}position"),
        format!("vb2=resource{stem}blend"),
        format!("draw={n},0"),
    ];
    assert_eq!(route, expected);
}

#[test]
fn jk_anby_checks_transparency_draw_and_keeps_intentional_null() -> Result<()> {
    let outfit = Outfit::new()?;
    let mut src = String::from(
        r#"[KeyCoat]
key = H
type = cycle
$coat = 0,1
[TextureOverrideAnbyBodyPosition]
hash = 1c9533eb
handling = skip
vb0 = ResourceAnbyBodyPosition
vb2 = ResourceAnbyBodyBlend
draw = 310571,0
$active = 1
[TextureOverrideAnbyBodyTexcoord]
hash = a33e8b5e
vb1 = ResourceAnbyBodyTexcoord
[TextureOverrideAnbyBodyVertexLimitRaise]
hash = 45b2509c
override_vertex_count = 310571
override_byte_stride = 92
[TextureOverrideAnbyBodyIB]
hash = 4816de84
handling = skip
[TextureOverrideAnbyBodyA]
hash = 4816de84
match_first_index = 0
ib = ResourceAnbyBodyAIB
if $coat == 1
    drawindexed = 3, 0, 0
endif
run = CustomShaderTransparency
[TextureOverrideAnbyBodyB]
hash = 4816de84
match_first_index = 56634
ib = null
drawindexed = 0, 0, 0
[CustomShaderTransparency]
handling = skip
drawindexed = 3, 3, 0
"#,
    );
    src += &outfit.resources("AnbyBody", "", 310571, 20, &[0, 1, 2, 2, 3, 310570])?;
    let src = src.replace('\n', "\r\n");
    // Without the second pass the last vertex can't be proven.
    outfit.unchanged(&src.replace("3, 3, 0", "3, 6, 0"))?;
    let (report, text) = outfit.round_trip(&src)?;
    assert_eq!(report.meshes["45b2509c"], (310571, 40));
    let all = sections(text.as_bytes());
    assert!(
        !all.iter()
            .any(|s| s.value("hash") == "1c9533eb" || s.name == "textureoverrideanbybodyib")
    );
    let blend = section(&all, "TextureOverrideAnbyBodyBlend");
    assert_eq!(blend.value("hash"), "137cbdbe");
    assert_eq!(blend.value("$active"), "1");
    assert_bridge(blend, "AnbyBody", 310571);
    let primary = section(&all, "TextureOverrideAnbyBodyA");
    assert_eq!(primary.value("handling"), "skip");
    assert_eq!(primary.value("run"), "customshadertransparency");
    assert_eq!(
        section(&all, "CustomShaderTransparency").value("drawindexed"),
        "3, 3, 0"
    );
    let hidden = section(&all, "TextureOverrideAnbyBodyB");
    assert_eq!(
        (hidden.value("handling"), hidden.value("ib")),
        ("skip", "null")
    );
    assert_eq!(hidden.value("match_first_index"), "56634");
    assert!(skip_null(hidden));
    assert_eq!(section(&all, "KeyCoat").value("$coat"), "0,1");
    assert!(text.contains("if $coat == 1\r\n    drawindexed = 3, 0, 0\r\nendif"));
    assert!(!text.replace("\r\n", "").contains('\n'));
    Ok(())
}

// One shared skin command and one shared indexed command, reached through
// distinct UV and skinned-output hooks for each level of detail.
type Level = [&'static str; 5];
const JANE: &[Level] = &[
    [
        "JaneDoeBody",
        "e27f398e",
        "949549de",
        "0e1c6740",
        "ba4255a5",
    ],
    [
        "JaneLoDBody",
        "58e88ad0",
        "cbbcd6f7",
        "9f5767d8",
        "341b1f7b",
    ],
];
const YE: &[Level] = &[
    [
        "YeShunguangTransparent",
        "ae7d7235",
        "441f1cf2",
        "67a50546",
        "3b1b73fe",
    ],
    [
        "YSGLoDTransparent",
        "305c55c1",
        "9ab493ba",
        "eb511a5a",
        "e7da2906",
    ],
    [
        "YSGLoD2Transparent",
        "aa690b36",
        "e6ad2d68",
        "296b2cf9",
        "5c31f11c",
    ],
];

fn shared(levels: &[Level], requested: usize) -> String {
    let stem = levels[0][0];
    let mut src = String::new();
    for [name, blend, uv, output, ib] in levels {
        src += &format!(
            r#"[TextureOverride{name}Blend]
hash = {blend}
handling = skip
run = CommandList{stem}Blend
[TextureOverride{name}Texcoord]
hash = {uv}
vb1 = Resource{stem}Texcoord
[TextureOverride{name}VertexLimitRaise]
hash = {output}
override_vertex_count = {requested}
override_byte_stride = 40
[TextureOverride{name}IB]
hash = {ib}
handling = skip
[TextureOverride{name}A]
hash = {ib}
match_first_index = 0
run = CommandList{stem}A
"#
        );
    }
    src += &format!(
        r#"[CommandList{stem}Blend]
vb2 = Resource{stem}Blend
if DRAW_TYPE == 1
    vb0 = Resource{stem}Position
    draw = {requested}, 0
    $active = 1
endif
[CommandList{stem}A]
ib = Resource{stem}AIB
drawindexed = 3, 0, 0
"#
    );
    src
}

fn assert_levels(report: &Report, text: &str, levels: &[Level], n: usize) {
    let stem = levels[0][0];
    let all = sections(text.as_bytes());
    let body = section(&all, &format!("CommandList{stem}Blend"));
    assert_bridge(body, stem, n);
    assert_eq!(body.value("$active"), "1");
    assert_eq!(
        section(&all, &format!("CommandList{stem}A")).value("drawindexed"),
        "3, 0, 0"
    );
    for [name, _, _, output, ib] in levels {
        assert_eq!(report.meshes[*output], (n, 40));
        let limit = section(&all, &format!("TextureOverride{name}VertexLimitRaise"));
        assert_eq!(limit.value("override_vertex_count"), n.to_string());
        assert_eq!(limit.value("hash"), *output);
        let mut hooks = all.iter().filter(|s| s.value("hash") == *ib);
        let part = hooks.next().unwrap();
        assert_eq!(part.value("handling"), "skip");
        assert_eq!(part.value("match_first_index"), "0");
        assert_eq!(
            part.value("run"),
            format!("commandlist{}a", stem.to_ascii_lowercase())
        );
        assert!(hooks.next().is_none(), "unexpected blanket skip on {ib}");
    }
}

#[test]
fn jane_overrun_repairs_the_shared_draw_and_both_limits() -> Result<()> {
    let outfit = Outfit::new()?;
    let src = shared(JANE, 87694) + &outfit.resources(JANE[0][0], "", 87586, 32, &[0, 1, 87585])?;
    let (report, text) = outfit.round_trip(&src)?;
    assert_levels(&report, &text, JANE, 87586);
    Ok(())
}

#[test]
fn jane_does_not_change_a_shared_draw_with_divergent_lod_bindings() -> Result<()> {
    let outfit = Outfit::new()?;
    let src = shared(JANE, 9) + &outfit.resources(JANE[0][0], "", 8, 32, &[0, 1, 7])?;
    for (a, b) in [
        (
            "hash = cbbcd6f7\nvb1 = ResourceJaneDoeBodyTexcoord",
            "hash = cbbcd6f7\nvb1 = ResourceOtherTexcoord",
        ),
        (
            "hash = 9f5767d8\noverride_vertex_count = 9",
            "hash = 9f5767d8\noverride_vertex_count = 8",
        ),
        (
            "[TextureOverrideJaneLoDBodyVertexLimitRaise]",
            "[TextureOverrideOtherVertexLimitRaise]",
        ),
        ("hash = 9f5767d8", "hash = 0e1c6740"),
    ] {
        let changed = src.replace(a, b);
        assert_ne!(changed, src);
        outfit.unchanged(&changed)?;
    }
    Ok(())
}

#[test]
fn ye_short_draw_must_reach_the_last_index_on_all_three_levels() -> Result<()> {
    let outfit = Outfit::new()?;
    let src = shared(YE, 3061) + &outfit.resources(YE[0][0], "", 3062, 36, &[0, 1, 3061])?;
    let (report, text) = outfit.round_trip(&src)?;
    assert_levels(&report, &text, YE, 3062);
    Ok(())
}

#[test]
fn intentional_partial_draw_ignores_indices_in_an_unused_range() -> Result<()> {
    let outfit = Outfit::new()?;
    // The second triangle is in the index file but outside the draw.
    let src =
        shared(YE, 3061) + &outfit.resources(YE[0][0], "", 3062, 36, &[0, 1, 3060, 2, 3, 3061])?;
    outfit.unchanged(&src)?;
    // Referencing the second range makes the short draw provably wrong.
    let used = src.replace(
        "drawindexed = 3, 0, 0",
        "drawindexed = 3, 0, 0\ndrawindexed = 3, 3, 0",
    );
    let (report, text) = outfit.round_trip(&used)?;
    assert_eq!(report.meshes["67a50546"], (3062, 40));
    let all = sections(text.as_bytes());
    assert_eq!(
        section(&all, "CommandListYeShunguangTransparentA")
            .fields
            .iter()
            .filter(|f| f.0 == "drawindexed")
            .map(|f| f.1.as_str())
            .collect::<Vec<_>>(),
        ["3, 0, 0", "3, 3, 0"]
    );
    Ok(())
}

fn merged(outfit: &Outfit) -> Result<String> {
    let mut src = String::from(
        r#"[KeyOutfit]
key = VK_UP
back = VK_DOWN
type = cycle
$swapvar = 0,1
[TextureOverrideZhuYuanBodyPosition]
hash = f595d24d
run = CommandListZhuYuanBodyPosition
$active = 1
[TextureOverrideZhuYuanBodyTexcoord]
hash = cb885260
run = CommandListZhuYuanBodyTexcoord
[TextureOverrideZhuYuanBodyVertexLimitRaise]
hash = 291f7f5a
[TextureOverrideZhuYuanBodyIB]
hash = 6619364f
run = CommandListZhuYuanBodyIB
[TextureOverrideZhuYuanBodyA]
hash = 6619364f
match_first_index = 0
run = CommandListSkinTexture
run = CommandListZhuYuanBodyA
[CommandListZhuYuanBodyPosition]
if $swapvar == 0
    handling = skip
    vb0 = ResourceZhuYuanBodyPosition.0
    vb2 = ResourceZhuYuanBodyBlend.0
    draw = 27900,0 ; keep this comment
else if $swapvar == 1
    handling = skip
    vb0 = ResourceZhuYuanBodyPosition.1
    vb2 = ResourceZhuYuanBodyBlend.1
    draw = 6,0
endif
[CommandListZhuYuanBodyTexcoord]
if $swapvar == 0
    vb1 = ResourceZhuYuanBodyTexcoord.0
else if $swapvar == 1
    vb1 = ResourceZhuYuanBodyTexcoord.1
endif
[CommandListZhuYuanBodyIB]
if $swapvar == 0
    handling = skip
    drawindexed = auto
else if $swapvar == 1
    handling = skip
    drawindexed = auto
endif
[CommandListZhuYuanBodyA]
if $swapvar == 0
    ib = ResourceZhuYuanBodyAIB.0
else if $swapvar == 1
    ib = ResourceZhuYuanBodyAIB.1
endif
"#,
    );
    src += &outfit.resources("ZhuYuanBody", ".0", 22190, 24, &[0, 1, 22189])?;
    src += &outfit.resources("ZhuYuanBody", ".1", 7, 24, &[0, 1, 6])?;
    Ok(src)
}

#[test]
fn zhu_yuan_reserves_largest_preset_but_draws_each_own_count() -> Result<()> {
    let outfit = Outfit::new()?;
    let src = merged(&outfit)?;
    let (report, text) = outfit.round_trip(&src)?;
    assert_eq!(report.meshes["291f7f5a"], (22190, 40));
    let all = sections(text.as_bytes());
    assert_eq!(
        section(&all, "TextureOverrideZhuYuanBodyBlend").value("hash"),
        "01e0c8d9"
    );
    let limit = section(&all, "TextureOverrideZhuYuanBodyVertexLimitRaise");
    assert_eq!(limit.value("override_vertex_count"), "22190");
    assert_eq!(limit.value("override_byte_stride"), "40");
    let skin = section(&all, "CommandListZhuYuanBodyPosition");
    let fields = |k: &str| {
        skin.fields
            .iter()
            .filter(|x| x.0 == k)
            .map(|x| x.1.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(fields("draw"), ["22190, 0", "7, 0"]);
    assert_eq!(
        fields("vb1"),
        [
            "resourcezhuyuanbodytexcoord.0",
            "resourcezhuyuanbodytexcoord.1"
        ]
    );
    assert_eq!(fields("checktextureoverride"), ["ib", "ib"]);
    let skip = section(&all, "CommandListZhuYuanBodyIB");
    assert!(!skip.has("drawindexed"));
    let part = section(&all, "CommandListZhuYuanBodyA");
    let binds = part
        .fields
        .iter()
        .filter(|f| matches!(f.0.as_str(), "ib" | "drawindexed"))
        .map(|f| (&*f.0, &*f.1))
        .collect::<Vec<_>>();
    assert_eq!(
        binds,
        [
            ("ib", "resourcezhuyuanbodyaib.0"),
            ("drawindexed", "auto"),
            ("ib", "resourcezhuyuanbodyaib.1"),
            ("drawindexed", "auto"),
        ]
    );
    assert!(text.starts_with(src.split("[TextureOverride").next().unwrap()));
    assert!(text.contains("; keep this comment"));
    // A partially updated merged file can have one stale draw even though
    // both branches have already migrated to the current blend hook.
    let one_bad = text.replacen("draw = 7, 0", "draw = 8, 0", 1);
    assert_ne!(one_bad, text);
    let (_, corrected) = outfit.round_trip(&one_bad)?;
    assert_eq!(corrected, text);
    Ok(())
}

#[test]
fn zhu_yuan_never_repairs_one_branch_using_another_presets_streams() -> Result<()> {
    let outfit = Outfit::new()?;
    let src = merged(&outfit)?;
    for (from, to) in [
        (
            "else if $swapvar == 1\n    vb1",
            "else if $swapvar == 2\n    vb1",
        ),
        (
            "else if $swapvar == 1\n    ib",
            "else if $other == 1\n    ib",
        ),
        ("else if $swapvar == 1", "else if $swapvar == 0"),
        (
            "vb1 = ResourceZhuYuanBodyTexcoord.1",
            "vb1 = ResourceZhuYuanBodyTexcoord.0",
        ),
        (
            "ib = ResourceZhuYuanBodyAIB.1",
            "ib = ResourceZhuYuanBodyAIB.0",
        ),
        (
            "vb2 = ResourceZhuYuanBodyBlend.1",
            "vb2 = ResourceZhuYuanBodyBlend.0",
        ),
        ("draw = 6,0", "draw = 6,1"),
        ("draw = 6,0", "if $extra == 1\n    draw = 6,0\n    endif"),
        (
            "[KeyOutfit]",
            "[CommandListOther]\nrun = CommandListZhuYuanBodyPosition\n[KeyOutfit]",
        ),
    ] {
        let changed = src.replace(from, to);
        assert_ne!(changed, src);
        outfit.unchanged(&changed)?;
    }
    Ok(())
}

#[test]
fn explicit_rebuild_only_bridges_complete_and_consistent_draws() -> Result<()> {
    let outfit = Outfit::new()?;
    let src = shared(JANE, 8) + &outfit.resources(JANE[0][0], "", 8, 32, &[0, 1, 7])?;
    fs::write(&outfit.ini, &src)?;
    let normal = outfit.run(false, false);
    assert_eq!(normal.fixes, 0);
    assert_eq!(normal.rebuildable, 1);
    assert_eq!(fs::read_to_string(&outfit.ini)?, src);
    let (forced, text) = outfit.repair_and_undo(&src, true)?;
    assert_eq!(forced.rebuildable, 0);
    assert_levels(&forced, &text, JANE, 8);
    // Manually customized draw commands and unsupported extra conditions
    // must not be discarded by the optional rebuild action.
    outfit.unchanged(&src.replace("if DRAW_TYPE == 1", "if DRAW_TYPE == 1 && $option == 0"))?;
    outfit.unchanged(&src.replace("draw = 8, 0", "run = CommandListCustom\ndraw = 8, 0"))?;
    Ok(())
}

/// A repeated ID may be intentional. The complete binding tuple must still
/// resolve to the same position stream and non-overlapping triangle groups.
#[test]
fn shared_avatar_ids_agree_on_the_full_component_signature() {
    let mut resolved = HashMap::new();
    for p in PROFILES.iter() {
        let key = [p.blend, p.uv, p.ib, p.output];
        for id in key {
            assert!(
                id.len() == 8 && id.bytes().all(|v| v.is_ascii_hexdigit()),
                "{} {id}",
                p.label
            );
        }
        let signature = (p.position, &p.parts);
        if let Some(first) = resolved.insert(key, signature) {
            assert_eq!(first, signature, "conflicting component {}", p.label);
        }
        assert!(!p.parts.is_empty(), "{}", p.label);
        for &(start, count) in &p.parts {
            assert!(start % 3 == 0 && count % 3 == 0, "{}", p.label);
        }
        for pair in p.parts.windows(2) {
            let [(a, count), (b, _)] = pair else {
                unreachable!()
            };
            // A zero length here means the reference has only a start offset.
            assert!(a < b && a + count <= *b, "{}", p.label);
        }
    }
    for (key, (_, format)) in LAYOUTS.iter() {
        assert!(resolved.contains_key(key), "orphaned layout {key:?}");
        assert!((1..=64).contains(&migrate::width(format)), "{key:?}");
    }
}

#[test]
fn paired_vertex_and_index_overruns_require_all_parts() -> Result<()> {
    let f = Outfit::new()?;
    let src = format!(
        "{}{}",
        "[TextureOverrideMeshBlend]\nhash=f43a1dba\nhandling=skip\nvb2=ResourceMeshBlend\nif DRAW_TYPE == 1\nvb0=ResourceMeshPosition\ndraw=6,0\nendif\n\
         [TextureOverrideMeshTexcoord]\nhash=5ebf2446\nvb1=ResourceMeshTexcoord\n\
         [TextureOverrideMeshVertexLimitRaise]\nhash=5b0185fc\noverride_vertex_count=6\noverride_byte_stride=40\n\
         [TextureOverrideMeshIB]\nhash=4586e530\nhandling=skip\n\
         [TextureOverrideMeshA]\nhash=4586e530\nmatch_first_index=0\nib=ResourceMeshAIB\ndrawindexed=55836,0,0\n\
         [TextureOverrideMeshB]\nhash=4586e530\nmatch_first_index=55836\nib=ResourceMeshBIB\ndrawindexed=3,0,0\n\
         [ResourceMeshBIB]\ntype=Buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename=b.ib\n",
        f.resources("Mesh", "", 5, 24, &[0, 1, 2].repeat(10000))?
    );
    let b = f.root.join("b.ib");
    fs::write(
        &b,
        [2u32, 3, 4]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>(),
    )?;
    let (result, out) = f.round_trip(&src)?;
    assert!(result.draw_fixes >= 2);
    assert!(out.contains("drawindexed=30000, 0, 0"));
    assert!(out.contains("draw=5, 0"));
    assert!(out.contains("override_vertex_count=5"));
    assert!(out.contains("match_first_index=55836"));
    f.unchanged(&src.replace("55836,0,0", "55833,0,0"))?;
    fs::write(
        &b,
        [2u32, 3, 5]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>(),
    )?;
    f.unchanged(&src)?;
    Ok(())
}

#[test]
fn historical_skeleton_remaps_only_weighted_joints_once_and_preserves_input() -> Result<()> {
    let f = Outfit::new()?;
    let src = format!(
        "{}{}",
        "[TextureOverrideHairPosition]\nhash=a5448398\nhandling=skip\nvb0=ResourceHairPosition\nvb2=ResourceHairBlend\ndraw=3,0\n\
         [TextureOverrideHairTexcoord]\nhash=9cddb082\nvb1=ResourceHairTexcoord\n\
         [TextureOverrideHairVertexLimitRaise]\nhash=d59a5fec\n\
         [TextureOverrideHairIB]\nhash=7f89a2b3\nhandling=skip\ndrawindexed=auto\n\
         [TextureOverrideHairA]\nhash=7f89a2b3\nmatch_first_index=0\nib=ResourceHairAIB\n",
        f.resources("Hair", "", 3, 24, &[0, 1, 2])?
    );
    let mut row = [0u8; 32];
    row[..4].copy_from_slice(&0.865f32.to_le_bytes());
    row[16..20].copy_from_slice(&34u32.to_le_bytes());
    row[20..24].copy_from_slice(&38u32.to_le_bytes());
    let path = f.root.join("hairblend.buf");
    let original = row.repeat(3);
    fs::write(&path, &original)?;
    fs::write(&f.ini, &src)?;
    let result = f.run(false, false);
    assert!(result.fixes > 0, "{:?}", result.lines);
    let after = fs::read(&f.ini)?;
    let cfg = sections(&after);
    let blend = cfg.iter().find(|s| s.name == "resourcehairblend").unwrap();
    let new = f.root.join(blend.value("filename"));
    assert_ne!(new, path);
    row[16..20].copy_from_slice(&39u32.to_le_bytes());
    assert_eq!(fs::read(&new)?, row.repeat(3));
    assert_eq!(fs::read(&path)?, original);
    assert_eq!(f.run(false, false).fixes, 0);
    assert_eq!(fs::read(&new)?, row.repeat(3));
    fs::write(&new, b"manual")?;
    assert_eq!(f.run(true, false).title, "Operation stopped");
    assert_eq!(fs::read(&f.ini)?, after);
    fs::write(&new, row.repeat(3))?;
    assert_eq!(f.run(true, false).fixes, 1);
    assert!(!new.exists());
    assert_eq!(fs::read(&path)?, original);
    // A corrupt weight invalidates the entire skeleton transition. It must
    // not silently fall through to a generic, ID-only migration.
    row[..4].copy_from_slice(&f32::NAN.to_le_bytes());
    fs::write(&path, row.repeat(3))?;
    f.unchanged(&src)?;
    Ok(())
}

#[test]
fn mixed_revisions_do_not_convert_an_already_migrated_skeleton_twice() -> Result<()> {
    let f = Outfit::new()?;
    // Legacy files may have a second, passive blend ID from another revision.
    // Updating that ID on a later pass used to translate the same bones again.
    let src = format!(
        "{}{}",
        "[TextureOverrideHairPosition]\nhash=ba0fe600\nhandling=skip\nvb0=ResourceHairPosition\nvb2=ResourceHairBlend\ndraw=3,0\n\
         [TextureOverrideHairBlend]\nhash=2f9df031\n\
         [TextureOverrideHairTexcoord]\nhash=5c33833e\nvb1=ResourceHairTexcoord\n\
         [TextureOverrideHairVertexLimitRaise]\nhash=77ac5f85\n\
         [TextureOverrideHairIB]\nhash=d44a8015\nhandling=skip\ndrawindexed=auto\n\
         [TextureOverrideHairA]\nhash=d44a8015\nmatch_first_index=0\nib=ResourceHairAIB\n",
        f.resources("Hair", "", 3, 36, &[0, 1, 2])?
    );
    let mut row = [0u8; 32];
    row[..4].copy_from_slice(&1f32.to_le_bytes());
    row[16..20].copy_from_slice(&34u32.to_le_bytes());
    fs::write(f.root.join("hairblend.buf"), row.repeat(3))?;
    fs::write(&f.ini, &src)?;
    let before = f.assets()?;
    let first = f.run(false, false);
    assert!(first.draw_fixes > 0, "{:?}", first.lines);
    let repaired = fs::read(&f.ini)?;
    let cfg = sections(&repaired);
    let buffer = f
        .root
        .join(section(&cfg, "resourcehairblend").value("filename"));
    assert_ne!(buffer, f.root.join("hairblend.buf"));
    row[16..20].copy_from_slice(&39u32.to_le_bytes());
    assert_eq!(fs::read(&buffer)?, row.repeat(3));
    let after = f.assets()?;
    assert_eq!(
        after
            .keys()
            .filter(|p| p
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("modstation-blend-"))
            .count(),
        1
    );
    let again = f.run(false, false);
    assert_eq!(again.fixes, 0, "{:?}", again.lines);
    assert_eq!(fs::read(&f.ini)?, repaired);
    assert_eq!(f.assets()?, after);
    assert_eq!(f.run(true, false).fixes, 1);
    assert_eq!(fs::read_to_string(&f.ini)?, src);
    assert_eq!(f.assets()?, before);
    Ok(())
}

#[test]
fn shared_skin_tuple_needs_evidence_for_one_target_blend() -> Result<()> {
    let f = Outfit::new()?;
    let src = format!(
        "{}{}",
        "[TextureOverrideHairPosition]\nhash=71d2bf80\nhandling=skip\nvb0=ResourceHairPosition\nvb2=ResourceHairBlend\ndraw=3,0\n\
        [TextureOverrideHairTexcoord]\nhash=a5e62ece\nvb1=ResourceHairTexcoord\n\
        [TextureOverrideHairVertexLimitRaise]\nhash=992d149f\n\
        [TextureOverrideHairIB]\nhash=aa9ffb85\nhandling=skip\ndrawindexed=auto\n\
        [TextureOverrideHairA]\nhash=aa9ffb85\nmatch_first_index=0\nib=ResourceHairAIB\n",
        f.resources("Hair", "", 3, 20, &[0, 1, 2])?
    );
    f.unchanged(&src)?;
    let (_, out) = f.round_trip(&format!("{src}[TextureOverrideHairBlend]\nhash=8f7ae834\n"))?;
    let current = sections(out.as_bytes());
    assert!(
        current
            .iter()
            .any(|s| s.value("hash") == "8f7ae834" && s.has("draw"))
    );
    assert!(!current.iter().any(|s| s.value("hash") == "76a50b18"));
    Ok(())
}

#[test]
fn padded_uv_of_primary_part_is_separate_from_borrowed_geometry() -> Result<()> {
    let f = Outfit::new()?;
    let src = format!(
        "{}{}{}",
        "[ResourceBodySO0]\nstride=40\n\
        [TextureOverrideBodyBlend]\nhash=b36f6834\nhandling=skip\nvb0=ResourceBodyPosition\nvb2=ResourceBodyBlend\ndraw=4,0\nResourceBodySO0=ref so0\n\
        [TextureOverrideBodyTexcoord]\nhash=91cdde70\nvb1=ResourceBodyTexcoord\n\
        [TextureOverrideBodyLimit]\nhash=051d5424\noverride_vertex_count=4\noverride_byte_stride=40\n\
        [TextureOverrideBodyA]\nhash=619c5c94\nmatch_first_index=0\nib=ResourceBodyAIB\ndrawindexed=3,0,0\n\
        [TextureOverrideShirtBlend]\nhash=0a00d846\nhandling=skip\nvb0=ResourceShirtPosition\nvb2=ResourceShirtBlend\ndraw=3,0\n\
        [TextureOverrideShirtTexcoord]\nhash=325b4a1c\nvb1=ResourceShirtTexcoord\n\
        [TextureOverrideShirtLimit]\nhash=a1de68c0\noverride_vertex_count=3\noverride_byte_stride=40\n\
        [TextureOverrideShirtA]\nhash=69148073\nmatch_first_index=0\nmatch_index_count=5838\nhandling=skip\nib=ResourceShirtAIB\ndrawindexed=3,0,0\n\
        if $toggle == 1\nib=ResourceBodyAIB\nvb0=ResourceBodySO0\nvb3=ResourceBodySO0\nvb1=ResourceBodyTexcoord\nvb2=ResourceBodyBlend\ndrawindexed=3,0,0\nendif\n",
        f.resources("Body", "", 4, 24, &[0, 1, 3])?,
        f.resources("Shirt", "", 3, 20, &[0, 1, 2])?
    );
    let p = PROFILES.iter().find(|p| p.ib == "69148073").unwrap();
    let proven = |text: &str| {
        let parts = sections(text.as_bytes());
        Model::new(&f.root, text.as_bytes(), &parts, &[])
            .borrowed_region(p, 3)
            .is_some()
    };
    assert!(proven(&src));
    for (old, new) in [
        ("vb3=ResourceBodySO0", "vb3=ResourceBodyPosition"),
        (
            "vb1=ResourceBodyTexcoord\nvb2",
            "vb1=ResourceShirtTexcoord\nvb2",
        ),
        ("drawindexed=3,0,0\nendif", "drawindexed=3,3,0\nendif"),
        ("match_index_count=5838", "match_index_count=3"),
        ("ResourceBodySO0=ref so0", "ResourceBodySO0=copy vb0"),
        (
            "drawindexed=3,0,0\nendif",
            "endif\nif $other == 1\ndrawindexed=3,0,0\nendif",
        ),
    ] {
        let text = src.replace(old, new);
        assert_ne!(text, src);
        assert!(!proven(&text), "{new}");
    }
    fs::write(&f.ini, &src)?;
    let before = f.assets()?;
    let first = f.run(false, false);
    assert!(
        first
            .lines
            .iter()
            .any(|l| l.contains("verified secondary draws")),
        "{:?}",
        first.lines
    );
    let after = fs::read(&f.ini)?;
    let cfg = sections(&after);
    assert_eq!(section(&cfg, "resourceshirttexcoord").value("stride"), "24");
    assert_eq!(
        fs::read(
            f.root
                .join(section(&cfg, "resourceshirttexcoord").value("filename"))
        )?
        .len(),
        3 * 24
    );
    assert_eq!(
        section(&cfg, "resourcebodytexcoord").value("filename"),
        "bodytexcoord.buf"
    );
    assert_eq!(f.run(false, false).fixes, 0);
    assert_eq!(f.run(true, false).fixes, 1);
    assert_eq!(f.assets()?, before);
    Ok(())
}

#[test]
fn visibility_countdown_survives_conversion_and_cannot_be_inferred() -> Result<()> {
    let f = Outfit::new()?;
    let src = format!(
        "{}{}",
        "[Constants]\nglobal $active=0\n[Present]\npost $active = $active - 1\nrun=CommandListCreditInfo\n\
         [TextureOverrideBodyPosition]\nhash=246b93e2\nhandling=skip\nvb0=ResourceBodyPosition\nvb2=ResourceBodyBlend\ndraw=3,0\n$active=3\n\
         [TextureOverrideBodyTexcoord]\nhash=f60dbb9e\nvb1=ResourceBodyTexcoord\n\
         [TextureOverrideBodyVertexLimitRaise]\nhash=da79199a\n\
         [TextureOverrideBodyIB]\nhash=be5f4c7d\nhandling=skip\ndrawindexed=auto\n\
         [TextureOverrideBodyA]\nhash=be5f4c7d\nmatch_first_index=0\nib=ResourceBodyAIB\n",
        f.resources("Body", "", 3, 24, &[0, 1, 2])?
    );
    let (_, out) = f.round_trip(&src)?;
    assert!(out.contains("$active = 3"));
    assert!(out.contains("post $active = $active - 1"));
    assert!(out.contains("66948a0f"));
    f.unchanged(&src.replace("$active - 1", "$active + 1"))?;
    f.unchanged(&src.replace("$active=3", "$active=130"))?;
    Ok(())
}

fn conventional(stem: &str, hashes: [&str; 4], count: usize) -> String {
    let [blend, uv, output, ib] = hashes;
    format!(
        "[TextureOverride{stem}Blend]
hash = {blend}
handling = skip
vb2 = Resource{stem}Blend
if DRAW_TYPE == 1
    vb0 = Resource{stem}Position
    draw = 8, 0
endif
[TextureOverride{stem}VertexLimitRaise]
hash = {output}
override_vertex_count = 8
override_byte_stride = 40
[TextureOverride{stem}Texcoord]
hash = {uv}
vb1 = Resource{stem}Texcoord
[TextureOverride{stem}A]
hash = {ib}
match_first_index = 0
match_index_count = {count}
handling = skip
ib = Resource{stem}AIB
drawindexed = auto
[KeyCustom]
key = h
type = cycle
$style = 0,1,2
"
    )
}

#[test]
fn recover_missing_hooks_without_rewriting_toggles() -> Result<()> {
    let outfit = Outfit::new()?;
    let base = conventional(
        "AnbyHair",
        ["313933a0", "496a781d", "91ffb01c", "5c0240db"],
        12897,
    ) + &outfit.resources("AnbyHair", "", 8, 20, &[0, 1, 7])?;
    for gap in [
        "vb1 = ResourceAnbyHairTexcoord\n",
        "[TextureOverrideAnbyHairTexcoord]\nhash = 496a781d\nvb1 = ResourceAnbyHairTexcoord\n",
        "vb2 = ResourceAnbyHairBlend\n",
        "    vb0 = ResourceAnbyHairPosition\n",
        "    draw = 8, 0\n",
    ] {
        let (r, text) = outfit.round_trip(&base.replace(gap, ""))?;
        assert!(r.verified_draws > 0 && text.contains("$style = 0,1,2"));
        assert!(
            text.to_lowercase()
                .contains(gap.trim().to_lowercase().as_str()),
            "{text}"
        );
    }
    let orphan = &base[base
        .find("[TextureOverrideAnbyHairVertexLimitRaise]")
        .unwrap()..];
    let (result, text) = outfit.round_trip(orphan)?;
    assert!(text.contains("vb0 = resourceanbyhairposition") && result.verified_draws > 0);
    for other in [
        "[CommandListExternal]\nvb0 = ResourceAnbyHairPosition\n",
        "[TextureOverrideConflicting]\nhash = 313933a0\n",
        "[TextureOverrideAnbyHairPosition]\nhash = 12345678\n",
    ] {
        let mut data = format!("{orphan}{other}").into_bytes();
        let initial = data.clone();
        let mut audit = Audit::default();
        index_configs(&[(outfit.ini.clone(), initial.clone())], &mut audit);
        reconstruct::apply(&outfit.ini, &mut data, &[], &mut audit);
        assert_eq!(data, initial);
    }
    let lost = base.replace("vb1 = ResourceAnbyHairTexcoord\n", "");
    for src in [
        lost.replace("hash = 496a781d", "hash = beeeffff"),
        lost.replace("override_vertex_count = 8", "override_vertex_count = 9"),
        lost.replace("match_index_count = 12897", "match_index_count = 2"),
    ] {
        fs::write(&outfit.ini, &src)?;
        let result = outfit.run(false, false);
        assert!(!result.lines.iter().any(|l| l.contains("reconstructed")));
    }
    Ok(())
}
// Model a half-updated export with current streams and any one surviving
// old binding. Exercise every profile without relying on titles or filenames.
#[test]
fn historical_recipe_coverage_and_partial_exports() -> Result<()> {
    let mut fixtures = HashMap::new();
    let mut tested = HashSet::new();
    for rev in migrate::HISTORY.iter().filter(|r| {
        r.split == "same"
            && r.now.position != "-"
            && r.joints.is_empty()
            && r.then.parts.len() == r.now.parts.len()
    }) {
        let p = rev.now;
        let old = &rev.then;
        let (skin, fmt) = p.layout().unwrap();
        let width = migrate::width(fmt);
        if !fixtures.contains_key(&(skin, width)) {
            let o = Outfit::new()?;
            let mut src = o.resources("Example", "", 8, width, &[0, 1, 7])?;
            if skin != 32 {
                fs::OpenOptions::new().write(true).open(o.root.join("exampleblend.buf"))?
                    .set_len((8 * skin) as u64)?;
                src = src.replacen("stride = 32", &format!("stride = {skin}"), 1);
            }
            fixtures.insert((skin, width), (o, src));
        }
        let (o, resources) = &fixtures[&(skin, width)];
        let export = |uv, output, ib, parts: &[(usize, usize)]| {
            let mut s = conventional("Example", [p.blend, uv, output, ib], parts[0].1);
            for (i, &(start, count)) in parts.iter().enumerate().skip(1) {
                s += &format!("[TextureOverrideExamplePart{i}]\nhash = {ib}\nmatch_first_index = {start}\nmatch_index_count = {count}\nhandling = skip\nib = ResourceExampleAIB\ndrawindexed = auto\n");
            }
            s + resources
        };
        let expected = export(p.uv, p.output, p.ib, &p.parts);
        for (role, from, to) in [
            ("uv", old.uv, p.uv),
            ("output", old.output, p.output),
            ("ib", old.ib, p.ib),
        ] {
            if from == to || from == "-" || !tested.insert((&p.label, role, from)) {
                continue;
            }
            assert!(recipes::PACK.aliases.iter().any(|a| {
                a.profile == p.label && a.role == role && a.old == from
            }), "Missing recipe for {} {role} {from}", p.label);
            let mut data = if role == "ib" {
                export(p.uv, p.output, old.ib, &old.parts)
            } else {
                expected.replace(to, from)
            }.into_bytes();
            let mut audit = Audit::default();
            index_configs(&[(o.ini.clone(), data.clone())], &mut audit);
            reconstruct::apply(&o.ini, &mut data, &[], &mut audit);
            assert_eq!(String::from_utf8_lossy(&data), expected, "{} {role} {from}", p.label);
            reconstruct::apply(&o.ini, &mut data, &[], &mut audit);
            assert_eq!(audit.report.draw_fixes, 1, "{}", p.label);
        }
    }
    assert!(tested.len() >= 111, "tested {} aliases", tested.len());
    Ok(())
}

#[test]
fn jane_partial_repair_requires_exact_draws_and_current_buffers() -> Result<()> {
    let o = Outfit::new()?;
    let src = conventional("Example", ["e42171df", "fa617c9a", "5721e4e7", "7b16a708"], 33780)
        + "[TextureOverrideExampleB]\nhash = 7b16a708\nmatch_first_index = 33780\nhandling = skip\nib = ResourceExampleAIB\ndrawindexed = auto\n"
        + &o.resources("Example", "", 8, 24, &[0, 1, 7])?;
    let reconstruct = |src: &str| {
        let mut bytes = src.as_bytes().to_vec();
        let mut audit = Audit::default();
        index_configs(&[(o.ini.clone(), bytes.clone())], &mut audit);
        reconstruct::apply(&o.ini, &mut bytes, &[], &mut audit);
        String::from_utf8(bytes).unwrap()
    };
    for bad in [
        src.replace("match_first_index = 33780", "match_first_index = 33781"),
        src.replace("match_index_count = 33780", "match_index_count = 33781"),
        src.replace("stride = 24", "stride = 20"),
        src.replace("7b16a708", "e2c0144e"),
        src.replace("5721e4e7", "ffffffff"),
    ] {
        assert_eq!(reconstruct(&bad), bad);
    }
    let expected = src.replace("7b16a708", "3275b812")
        .replace("5721e4e7", "74bc0b7f")
        .replace("33780", "16986");
    assert_eq!(reconstruct(&src), expected);
    let (_, after) = o.round_trip(&src)?;
    assert!(after.contains("match_first_index = 16986"));
    assert!(after.contains("$style = 0,1,2"));
    Ok(())
}

#[test]
fn historical_filter_repair_is_exact_and_reversible() -> Result<()> {
    let o = Outfit::new()?;
    let src = conventional(
        "EllenBody",
        ["ed9cb852", "5ac6d5ee", "cdce1fc2", "e30fae03"],
        41112,
    ) + &o.resources("EllenBody", "", 8, 24, &[0, 1, 7])?;
    let (_, text) = o.round_trip(&src)?;
    assert!(text.contains("match_index_count = 41160"));
    o.unchanged(&src.replace("41112", "41113"))?;
    Ok(())
}

#[test]
fn missing_uv_reconstruction_across_importer_profiles() -> Result<()> {
    let mut fixtures = HashMap::new();
    let mut tested = 0;
    let mut owners = HashSet::new();
    let mut ambiguous = 0;
    let mut hooks = 0;
    for p in PROFILES.iter() {
        let Some((32, fmt)) = p.layout() else {
            continue;
        };
        if p.position == "-" || p.parts.iter().any(|pair| pair.1 == 0) {
            continue;
        }
        let width = migrate::width(fmt);
        if !fixtures.contains_key(&width) {
            let o = Outfit::new()?;
            let src = o.resources("ExampleBody", "", 8, width, &[0, 1, 7])?;
            fixtures.insert(width, (o, src));
        }
        let (o, resources) = &fixtures[&width];
        let mut src = conventional("ExampleBody", [p.blend, p.uv, p.output, p.ib], p.parts[0].1)
            .replace("vb1 = ResourceExampleBodyTexcoord\n", "");
        for (i, &(first, count)) in p.parts.iter().enumerate().skip(1) {
            src += &format!(
                "[TextureOverrideExampleBodyPart{i}]\nhash = {}\nmatch_first_index = {first}\nmatch_index_count = {count}\nhandling = skip\nib = ResourceExampleBodyAIB\ndrawindexed = auto\n",
                p.ib
            );
        }
        src += resources;
        let mut data = src.as_bytes().to_vec();
        let mut audit = Audit::default();
        index_configs(&[(o.ini.clone(), data.clone())], &mut audit);
        reconstruct::apply(&o.ini, &mut data, &[], &mut audit);
        if PROFILES
            .iter()
            .filter(|q| q.blend == p.blend && q.output == p.output && q.uv == p.uv && q.ib == p.ib)
            .count()
            > 1
        {
            ambiguous += 1;
        }
        assert_eq!(audit.report.draw_fixes, 1, "{}", p.label);
        assert!(String::from_utf8_lossy(&data).contains("vb1 = resourceexamplebodytexcoord"));
        reconstruct::apply(&o.ini, &mut data, &[], &mut audit);
        assert_eq!(audit.report.draw_fixes, 1);
        let full = src.replace(
            "[TextureOverrideExampleBodyA]",
            "vb1 = ResourceExampleBodyTexcoord\n[TextureOverrideExampleBodyA]",
        );
        let no_blend = &full[full
            .find("[TextureOverrideExampleBodyVertexLimitRaise]")
            .unwrap()..];
        for (i, damaged) in [
            full.replace("    vb0 = ResourceExampleBodyPosition\n", ""),
            no_blend.to_owned(),
        ]
        .into_iter()
        .enumerate()
        {
            let mut data = damaged.into_bytes();
            let mut audit = Audit::default();
            index_configs(&[(o.ini.clone(), data.clone())], &mut audit);
            reconstruct::apply(&o.ini, &mut data, &[], &mut audit);
            if i == 1
                && PROFILES.iter().any(|q| {
                    q.uv == p.uv
                        && q.ib == p.ib
                        && q.output == p.output
                        && (q.blend != p.blend
                            || q.position != p.position
                            || q.parts != p.parts
                            || q.layout() != p.layout())
                })
            {
                assert_eq!(audit.report.draw_fixes, 0, "{}", p.label);
                continue;
            }
            if i == 1 {
                hooks += 1;
            }
            assert_eq!(audit.report.draw_fixes, 1, "{} gap {i}", p.label);
            assert!(String::from_utf8_lossy(&data).contains("vb0 = resourceexamplebodyposition"));
            let after = data.clone();
            reconstruct::apply(&o.ini, &mut data, &[], &mut audit);
            assert_eq!(data, after);
        }
        owners.insert(p.label.split_once(' ').unwrap().0);
        tested += 1;
    }
    eprintln!(
        "{tested} component profiles, {} character/skin variants, {ambiguous} shared, {hooks} unambiguous blend hooks",
        owners.len()
    );
    assert!(tested >= 339 && owners.len() >= 106);
    Ok(())
}
