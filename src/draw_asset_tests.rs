use super::*;

// Small in-memory packages reproduce the broken bindings without shipping
// game textures. The image data is only used for container header checks.
fn dds() -> Vec<u8> {
    let mut b = vec![0; 132];
    b[..8].copy_from_slice(b"DDS |\0\0\0");
    for i in [12, 16] {
        b[i] = 1
    }
    b
}
fn png() -> &'static [u8] {
    b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x04\0\0\0\xb5\x1c\x0c\x02\0\0\0\x0bIDATx\xdac\xfc\xff\x1f\0\x03\x03\x02\0\xef\xa2\xa7[\0\0\0\0IEND\xaeB\x60\x82"
}
struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
}
impl Fixture {
    fn new(files: &[&str]) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for file in files {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            if file.ends_with(".png") {
                fs::write(path, png()).unwrap()
            } else {
                fs::write(path, dds()).unwrap()
            }
        }
        Self { _temp: temp, root }
    }
    fn audit(&self, ini: &str) -> Audit {
        let mut audit = Audit {
            root: self.root.clone(),
            ..Default::default()
        };
        for f in WalkDir::new(&self.root)
            .into_iter()
            .map(|f| f.unwrap())
            .filter(|f| f.file_type().is_file())
        {
            audit
                .files
                .entry(f.file_name().to_string_lossy().to_ascii_lowercase())
                .or_default()
                .push(f.path().canonicalize().unwrap());
        }
        index_configs(
            &[(self.root.join("outfit.ini"), ini.as_bytes().to_owned())],
            &mut audit,
        );
        audit
    }
    fn run(&self, ini: &str) -> Option<String> {
        let mut audit = self.audit(ini);
        let bytes = apply(&self.root.join("outfit.ini"), ini.as_bytes(), &mut audit)?;
        assert!(audit.report.fixes > 0);
        Some(String::from_utf8(bytes).unwrap())
    }
    fn fixed(&self, ini: &str) -> String {
        let result = self.run(ini).expect("fixture should have a proven repair");
        assert_eq!(
            self.run(&result),
            None,
            "texture repair should be idempotent"
        );
        result
    }
}

#[test]
fn reconnect_named_texture_inside_selector_by_exact_file() {
    let ini = r"[TextureOverrideLuciaFaceA]
hash=84eaa4c6
if $haircol==0
Resource\ZZMI\Diffuse=ref ResourceLuciaFaceADiffuseSteel
elif $haircol==1
Resource\ZZMI\Diffuse=ref ResourceLuciaFaceADiffusePlat
endif
run=CommandList\ZZMI\SetTextures
[ResourceLuciaFaceADiffusePlat]
filename=luciafaceadiffuseplat.dds
";
    let name = "luciafaceadiffusesteel.dds";
    let fix = Fixture::new(&[name, "luciafaceadiffuseplat.dds"]);
    let after = fix.fixed(ini);
    assert!(after.starts_with(ini));
    assert!(
        after.contains("[resourceluciafaceadiffusesteel]\nfilename = luciafaceadiffusesteel.dds")
    );
    assert!(
        fix.run(&ini.replace(r"\Diffuse=", r"\NormalMap="))
            .is_none()
    );
    fs::write(fix.root.join(name), b"broken").unwrap();
    assert!(fix.run(ini).is_none());
    let ambiguous = Fixture::new(&[
        name,
        "other/luciafaceadiffusesteel.dds",
        "luciafaceadiffuseplat.dds",
    ]);
    assert!(ambiguous.run(ini).is_none());
}

#[test]
fn never_guess_between_texture_variants_or_patch_non_texture_slots() {
    let ini = "[TextureOverrideWristAMaterialMap]\nhash=ad13088b\nthis=ResourceWristAMaterialMap\n";
    let fix = Fixture::new(&["wristamaterialmap.dds", "wristamaterialmap.png"]);
    assert!(fix.run(ini).is_none());
    let fix = Fixture::new(&["wristamaterialmap.dds"]);
    assert!(fix.run(&ini.replace("this=", "ib=")).is_none());
    assert!(fix.run(&ini.replace("this=", "ps-t38=")).is_none());
    assert!(fix.run(&ini.repeat(2)).is_none());
}
#[test]
fn repairs_only_valid_local_images_with_a_matching_slot() {
    let ini = r"[TextureOverrideDialynHandA]
hash=831d7c49
Resource\ZZMI\NormalMap=ref ResourceDialynHandNormalMap
run=CommandList\ZZMI\SetTextures
[ResourceDialynHandNormalMap]
filename=dialynhandnormalmap.dds
";
    let trailing = Fixture::new(&["dialynhandnormalmapy.dds"]);
    assert!(
        trailing
            .fixed(ini)
            .ends_with("filename=dialynhandnormalmapy.dds\n")
    );
    assert!(
        trailing
            .run(&ini.replace(r"\NormalMap=", r"\LightMap="))
            .is_none()
    );
    let alternatives = Fixture::new(&["dialynhandnormalmapa.dds", "dialynhandnormalmapb.dds"]);
    assert!(alternatives.run(ini).is_none());
    let jpg = Fixture::new(&[]);
    let mut image = vec![0; 164];
    image[..3].copy_from_slice(&[255, 216, 255]);
    let path = jpg.root.join("dialynhandnormalmap.jpg");
    fs::write(&path, &image).unwrap();
    assert!(jpg.run(ini).is_none());
    image.extend([255, 217]);
    fs::write(&path, &image).unwrap();
    assert!(
        jpg.fixed(ini)
            .ends_with("filename=dialynhandnormalmap.jpg\n")
    );
    assert_eq!(role("resourcefaceahighlightmap"), Some("highlightmap"));
}

#[test]
fn preserve_working_colour_and_only_clear_missing_slot() {
    let ini = r"[TextureOverrideAliceFaceC]
hash=b078ff22
match_first_index=10074
$active=1
if $color==1
Resource\ZZMI\Diffuse=ref ResourceAliceFaceCRed
elif $color==0
Resource\ZZMI\Diffuse=ref ResourceAliceFaceCYellow
endif
run=CommandList\ZZMI\SetTextures
[ResourceAliceFaceCRed]
filename=9f3e582c_red.png
[ResourceAliceFaceCYellow]
filename=9f3e582c_yellow.png
";
    let fix = Fixture::new(&["9f3e582c_yellow.png"]);
    let after = fix.fixed(ini);
    assert!(after.contains("if $color==1\nResource\\ZZMI\\Diffuse=null\nelif $color==0\nResource\\ZZMI\\Diffuse=ref ResourceAliceFaceCYellow\nendif"));
    assert!(
        !sections(after.as_bytes())
            .iter()
            .any(|s| s.name == "resourcealicefacecred")
    );
    assert!(fix.run(&ini.replace("10074", "17")).is_none());
    assert!(
        fix.run(&ini.replace("9f3e582c_red", "ffffaaaa_red"))
            .is_none()
    );
    fs::write(fix.root.join("9f3e582c_red.png"), png()).unwrap();
    assert!(fix.run(ini).is_none());
}

#[test]
fn use_declared_accessory_map_with_witnesses_on_same_part() {
    let ini = r"[TextureOverrideYuzuhaSkinHeadAccessoriesA]
hash=a8de520e
match_first_index=0
ib=ResourceYuzuhaSkinHeadAccessoriesAIB
Resource\ZZMI\Diffuse=ref ResourceYuzuhaSkinHeadAccessoriesADiffuse
Resource\ZZMI\LightMap=ref ResourceYuzuhaSkinHeadAccessoriesALightMap
Resource\ZZMI\NormalMap=ref ResourceYuzuhaSkinAccessoriesANormalMap
run=CommandList\ZZMI\SetTextures
drawindexed=2856,0,0
[ResourceYuzuhaSkinHeadAccessoriesANormalMap]
filename=yuzuhaskinheadaccessoriesanormalmap.dds
[ResourceYuzuhaSkinHeadAccessoriesADiffuse]
filename=yuzuhaskinheadaccessoriesadiffuse.dds
[ResourceYuzuhaSkinHeadAccessoriesALightMap]
filename=yuzuhaskinheadaccessoriesalightmap.dds
";
    let fix = Fixture::new(&[
        "yuzuhaskinheadaccessoriesanormalmap.dds",
        "yuzuhaskinheadaccessoriesadiffuse.dds",
        "yuzuhaskinheadaccessoriesalightmap.dds",
    ]);
    let out = fix.fixed(ini);
    assert_eq!(
        out,
        ini.replace(
            "ref ResourceYuzuhaSkinAccessoriesANormalMap",
            "ref resourceyuzuhaskinheadaccessoriesanormalmap"
        )
    );
    fs::write(fix.root.join("yuzuhaskinaccessoriesanormalmap.dds"), dds()).unwrap();
    let exact = fix.fixed(ini);
    assert!(exact.starts_with(ini));
    assert!(exact.contains("[resourceyuzuhaskinaccessoriesanormalmap]"));
}

#[test]
fn strip_unbound_whole_face_index_only_from_pure_texture_pass() {
    let ini = r"[TextureOverrideDialynFaceA]
hash=facb2461
ib=ResourceDialynFaceAIB
Resource\ZZMI\Diffuse=ref ResourceDialynFaceADiffuse
run=CommandList\ZZMI\SetTextures
[ResourceDialynFaceADiffuse]
filename=dialynfaceadiffuse.dds
";
    let fix = Fixture::new(&["dialynfaceadiffuse.dds"]);
    let output = fix.fixed(ini);
    assert!(!sections(output.as_bytes())[0].has("ib"));
    for case in [
        ini.replace("ib=", "handling=skip\nib="),
        ini.replace("ib=", "drawindexed=auto\nib="),
        ini.replace("facb2461", "12345678"),
        format!("{ini}[TextureOverrideDialynFaceBlend]\nhash=08923d3e\n"),
    ] {
        assert!(fix.run(&case).is_none());
    }
}

#[test]
fn keep_glow_fx_when_base_diffuse_was_not_shipped() {
    let ini = r"[TextureOverrideJaneHead]
hash=ef86fc9f
run=CommandListSkinTexture
ps-t3=ResourceJaneFaceDiffuse
$\RabbitFX\brightness=33
ps-t17=ResourceJaneFX
run=CommandList\RabbitFX\Run
[TextureOverrideJaneFaceDiffuse]
hash=8974fb74
this=ResourceJaneFaceDiffuse
-----------------
[ResourceJaneFaceDiffuse]
filename=janefacediffuse.dds
[ResourceJaneFX]
filename=janefacefx.dds
";
    let fix = Fixture::new(&["janefacefx.dds"]);
    let result = fix.fixed(ini);
    let current = sections(result.as_bytes());
    assert_eq!(current.len(), 2);
    assert!(!current[0].has("ps-t3"));
    assert_eq!(current[0].value("ps-t17"), "resourcejanefx");
    assert!(result.contains(r"$\RabbitFX\brightness=33"));
    assert!(
        fix.run(&ini.replace("-----------------", "endif"))
            .is_none()
    );
    assert!(fix.run(&ini.replace("ps-t17=", "ps-t15=")).is_none());
}

#[test]
fn remove_missing_glow_without_touching_other_slots_or_controls() {
    let ini = r"[TextureOverrideSeedHairA]
hash=6cb35165
match_first_index=0
if $show
ib=ResourceSeedHairAIB
Resource\ZZMI\Diffuse=ref ResourceSeedHairADiffuse
Resource\ZZMI\GlowMap=ref ResourceSeedHairAGlowMap
run=CommandList\ZZMI\SetTextures
drawindexed=6,0,0
endif
[ResourceSeedHairADiffuse]
filename=seedhairadiffuse.dds
[ResourceSeedHairAGlowMap]
filename=seedhairaglowmap.dds
";
    let fix = Fixture::new(&["seedhairadiffuse.dds"]);
    let result = fix.fixed(ini);
    assert!(result.contains("Resource\\ZZMI\\GlowMap=null"));
    assert!(result.contains("if $show\nib=ResourceSeedHairAIB"));
    assert!(result.contains("drawindexed=6,0,0\nendif"));
    assert!(
        fix.run(&ini.replace(r"\GlowMap=ref", r"\LightMap=ref"))
            .is_none()
    );
    assert!(
        fix.run(&ini.replace(
            "ref ResourceSeedHairAGlowMap",
            "copy ResourceSeedHairAGlowMap"
        ))
        .is_none()
    );
    assert!(
        fix.run(&ini.replace(r"CommandList\ZZMI\SetTextures", "CommandListCustom"))
            .is_none()
    );
    assert!(
        fix.run(&format!(
            "{ini}[Present]\nif @ResourceSeedHairAGlowMap\nendif\n"
        ))
        .is_none()
    );
}

#[test]
fn keep_non_texture_conditions_and_cross_ini_consumers() {
    let ini = "[TextureOverrideOrphie&MagusLegsAMaterialMap]\nhash=867ceb5b\nthis=ResourceOrphie&MagusLegsAMaterialMap\n[ResourceOrphie&MagusLegsAMaterialMap]\nfilename=orphie&maguslegsamaterialmap.dds\n";
    let fix = Fixture::new(&[]);
    assert!(sections(fix.fixed(ini).as_bytes()).is_empty());
    assert!(
        fix.run(&ini.replace("this=", "if $toggle\nthis="))
            .is_none()
    );
    let mut audit = fix.audit(ini);
    index_configs(
        &[
            (fix.root.join("outfit.ini"), ini.as_bytes().to_owned()),
            (
                fix.root.join("alt.ini"),
                b"[Present]\nif @ResourceOrphie&MagusLegsAMaterialMap\nendif\n".to_vec(),
            ),
        ],
        &mut audit,
    );
    assert!(apply(&fix.root.join("outfit.ini"), ini.as_bytes(), &mut audit).is_none());
    assert!(reference("resourcea&&b").is_none());
}

#[test]
fn split_export_cleans_only_duplicates_owned_by_a_verified_sibling() {
    let fix = Fixture::new(&[]);
    let root = &fix.root;
    let legs = root.join("legs");
    fs::create_dir(&legs).unwrap();
    let mut table = String::new();
    let mut draw = |dir: &Path, tag: &str, blend: &str, uv: &str, out: &str, ib: &str| {
        for (role, stride) in [("position", 40), ("blend", 32), ("texcoord", 20)] {
            let file = format!("{tag}{role}.buf");
            fs::write(dir.join(&file), vec![0; stride * 3]).unwrap();
            table +=
                &format!("[Resource{tag}{role}]\ntype=Buffer\nstride={stride}\nfilename={file}\n");
        }
        fs::write(
            dir.join(format!("{tag}a.ib")),
            [0, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0],
        )
        .unwrap();
        table += &format!(
            "[Resource{tag}AIB]\ntype=Buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename={tag}a.ib\n"
        );
        format!(
            "[TextureOverride{tag}Blend]
hash={blend}
handling=skip
vb2=Resource{tag}Blend
if DRAW_TYPE == 1
vb0=Resource{tag}Position
draw=3,0
endif
[TextureOverride{tag}Texcoord]
hash={uv}
vb1=Resource{tag}Texcoord
[TextureOverride{tag}VertexLimitRaise]
hash={out}
override_vertex_count=3
override_byte_stride=40
[TextureOverride{tag}IB]
hash={ib}
handling=skip
[TextureOverride{tag}A]
hash={ib}
match_first_index=0
ib=Resource{tag}AIB
drawindexed=3,0,0
"
        )
    };
    let body = draw(root, "body", "79c7949c", "dbb027eb", "f201bd10", "c209c22b");
    let leg = draw(
        &legs, "legs", "fb37e9f8", "5d7f073e", "25033e92", "4a178546",
    );
    let owner = body.clone() + &table;
    let child = leg.clone() + &table;
    let a = root.join("main.ini");
    let b = legs.join("legs.ini");
    let attempt = |left: &str, right: &str, current: &Path, scope: &Path| {
        fs::write(&a, left).unwrap();
        fs::write(&b, right).unwrap();
        let mut audit = fix.audit(left);
        audit.root = scope.to_owned();
        let mut configs = [
            (a.clone(), left.as_bytes().to_owned()),
            (b.clone(), right.as_bytes().to_owned()),
        ];
        index_configs(&configs, &mut audit);
        let mut report = Report::default();
        link_package(
            &mut configs,
            &audit,
            &mut [vec![], vec![]],
            &mut report,
            &[],
        );
        assert_eq!(report.draw_fixes, 0);
        let (index, src) = if current == a { (0, left) } else { (1, right) };
        (configs[index].1 != src.as_bytes())
            .then(|| String::from_utf8(configs[index].1.clone()).unwrap())
    };
    let after = attempt(&owner, &child, &b, root).expect("a proven body owner");
    let left = attempt(&owner, &child, &a, root).expect("a proven leg owner");
    for (result, hook, own, other) in [
        (&after, &leg, "resourcelegs", "resourcebody"),
        (&left, &body, "resourcebody", "resourcelegs"),
    ] {
        assert!(result.starts_with(hook));
        let all = sections(result.as_bytes());
        assert_eq!(all.iter().filter(|s| s.name.starts_with(own)).count(), 4);
        assert!(!all.iter().any(|s| s.name.starts_with(other)));
        assert!(!result.contains(".."));
    }
    assert!(attempt(&left, &after, &b, root).is_none());
    assert!(attempt(&owner, &child, &b, &legs).is_none());
    for broken in [
        child.replacen("stride=40", "stride=28", 1),
        format!("{child}[Present]\nif @ResourceBodyBlend\nendif\n"),
        format!("namespace = Custom\n{child}"),
        child.replace("filename=bodya.ib", "filename=..\\bodya.ib"),
    ] {
        assert!(attempt(&owner, &broken, &b, root).is_none());
    }
    fs::write(root.join("bodya.ib"), [0, 0, 0, 0, 1, 0, 0, 0, 3, 0, 0, 0]).unwrap();
    assert!(attempt(&owner, &child, &b, root).is_none());
}

#[test]
fn cinema_retains_existing_art_and_condition_and_declines_unknown_layers() {
    let ini = r"[TextureOverrideShinaCinemaBase]
hash=b27eb6a8
if $honse == 1 && $heel == 0
ps-t1=ResourceSigridHRShinaCinema2
ps-t2=ResourceSigridHRShinaCinema3
endif
[ResourceSigridHRShinaCinema2]
filename=textures/cine2.dds
[ResourceSigridHRShinaCinema3]
filename=textures/cine3.dds
";
    let fix = Fixture::new(&["textures/cine2.dds"]);
    let after = fix.fixed(ini);
    let all = sections(after.as_bytes());
    assert_eq!(all.len(), 2);
    assert!(after.contains("if $honse == 1 && $heel == 0\nps-t1=ResourceSigridHRShinaCinema2"));
    assert!(!all[0].has("ps-t2"));
    assert!(
        fix.run(&ini.replace("endif", "run=CommandListCustom\nendif"))
            .is_none()
    );
    assert!(
        fix.run(&ini.replace("ps-t1=", "ps-t1=ResourceOther\nps-t1="))
            .is_none()
    );
    assert!(Fixture::new(&[]).run(ini).is_none());
}

#[test]
fn keep_real_recolour_when_exported_geometry_is_completely_absent() {
    let ini = "[TextureOverrideSethHairA]
hash=35cf83ad
match_first_index=0
run=CommandListSkinTexture
ib=ResourceSethHairAIB
[TextureOverrideSethHairPosition]
hash=9b358a6b
handling=skip
vb0=ResourceSethHairPosition
vb2=ResourceSethHairBlend
draw=8341,0
$active=1
[TextureOverrideSethHairADiffuse]
hash=dc8e244d
this=ResourceSethHairADiffuse
[ResourceSethHairADiffuse]
filename=sethhairadiffuse.dds
";
    let fix = Fixture::new(&["sethhairadiffuse.dds"]);
    let after = fix.fixed(ini);
    let parsed = sections(after.as_bytes());
    assert_eq!(parsed[0].value("run"), "commandlistskintexture");
    assert!(!parsed[0].has("ib"));
    assert_eq!(parsed[1].value("$active"), "1");
    assert!(!parsed[1].has("handling") && !parsed[1].has("draw"));
    assert_eq!(parsed[2].value("this"), "resourcesethhairadiffuse");
    for broken in [
        ini.replace("35cf83ad", "aaaaaaaa"),
        ini.replace("handling=skip", "if $foo\nhandling=skip\nendif"),
        ini.replace("ResourceSethHairBlend", "ResourceOther"),
        ini.replace("match_first_index=0", "match_first_index=8"),
        format!("{ini}[ResourceSethHairBlend]\n"),
    ] {
        assert!(fix.run(&broken).is_none());
    }
    fs::write(fix.root.join("sethhairposition.buf"), [0; 40]).unwrap();
    assert!(fix.run(ini).is_none());
}

#[test]
fn relink_ddss_only_to_an_exact_complete_dds() {
    let ini = "[ResourceAliceHairANormalMap]\nfilename=alicehairanormalmap.ddss\n";
    let fix = Fixture::new(&["alicehairanormalmap.dds", "alicehairbnormalmap.dds"]);
    assert_eq!(fix.fixed(ini), ini.replace(".ddss", ".dds"));
    assert!(fix.run(&ini.replace("HairA", "HairB")).is_none());
    assert!(
        Fixture::new(&["alicehairanormalmap.png"])
            .run(ini)
            .is_none()
    );
}

#[test]
fn retain_both_resolution_hooks_if_a_consumer_is_conditional() {
    let ini = "[TextureOverrideHairADiffuse]\nhash=b41b671a\nthis=ResourceHairADiffuse\n[TextureOverrideHairADiffuse1024]\nhash=15f933dc\nthis=ResourceHairADiffuse\n[ResourceHairADiffuse]\nfilename=hairadiffuse.dds\n";
    let fix = Fixture::new(&[]);
    assert!(sections(fix.fixed(ini).as_bytes()).is_empty());
    assert!(fix.run(&ini.replace("1024]", "1024]\nif $style")).is_none());
    assert!(fix.run(&ini.replace("1024]", "Alt]")).is_none());
}

fn try_pair(fix: &Fixture, a: (&str, &str), b: (&str, &str)) -> Option<(String, String, usize)> {
    let mut configs = [a, b].map(|(name, data)| {
        let path = fix.root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, data).unwrap();
        (path.canonicalize().unwrap(), data.as_bytes().to_owned())
    });
    let mut audit = fix.audit("");
    index_configs(&configs, &mut audit);
    let mut changes = [vec![], vec![]];
    let mut report = Report::default();
    if !link_package(&mut configs, &audit, &mut changes, &mut report, &[]) {
        return None;
    }
    index_configs(&configs, &mut audit);
    assert!(!link_package(
        &mut configs,
        &audit,
        &mut changes,
        &mut report,
        &[]
    ));
    assert_eq!(report.fixes, changes.iter().map(Vec::len).sum::<usize>());
    let [a, b] = configs;
    Some((
        String::from_utf8(a.1).unwrap(),
        String::from_utf8(b.1).unwrap(),
        report.draw_fixes,
    ))
}

#[test]
fn only_retire_identical_missing_normal_in_both_outfit_directories() {
    let ini = "[TextureOverrideYixuanFullJacketANormalMap]\nhash=ebac056e\nthis=ResourceYixuanFullJacketANormalMap\n[ResourceYixuanFullJacketANormalMap]\nfilename=yixuanfulljacketanormalmap.jpg\n";
    let fix = Fixture::new(&[]);
    let attempt =
        |other: &str| try_pair(&fix, ("cape/outfit.ini", ini), ("hood/outfit.ini", other));
    let (a, b, draws) = attempt(ini).unwrap();
    assert_eq!(draws, 0);
    assert!(sections(a.as_bytes()).is_empty() && sections(b.as_bytes()).is_empty());
    assert!(attempt(&ini.replace("ebac056e", "12341234")).is_none());
    assert!(attempt(&format!("namespace = other\n{ini}")).is_none());
    fs::write(fix.root.join("hood/yixuanfulljacketanormalmap.dds"), dds()).unwrap();
    assert!(attempt(ini).is_none());
}

#[test]
fn verified_companion_has_priority_over_an_entirely_absent_stale_export() {
    let fix = Fixture::new(&[]);
    let mut owner = String::from(
        "[TextureOverride2fa74e2fBlend]
hash=67fe929d
handling=skip
vb2=Resource2fa74e2fBlend
if DRAW_TYPE == 1
vb0=Resource2fa74e2fPosition
draw=3,0
endif
[TextureOverride2fa74e2fTexcoord]
hash=a1305cc6
vb1=Resource2fa74e2fTexcoord
[TextureOverride2fa74e2fVertexLimitRaise]
hash=ba0c408b
override_vertex_count=3
override_byte_stride=40
[TextureOverride2fa74e2fHead]
hash=2fa74e2f
handling=skip
match_first_index=0
ib=Resource2fa74e2fHead
",
    );
    let mut maps = String::new();
    for (slot, role) in [
        (3, "diffusemap"),
        (4, "normalmap"),
        (5, "lightmap"),
        (6, "maskmap"),
    ] {
        let tag = format!("2fa74e2f-12345678-1-{role}");
        fs::write(fix.root.join(format!("{tag}.dds")), dds()).unwrap();
        owner += &format!("ps-t{slot}=Resource_{tag}\n");
        maps += &format!("[Resource_{tag}]\nfilename={tag}.dds\n");
    }
    owner += "drawindexed=auto\n";
    owner += &maps;
    owner += "[Resource2fa74e2fHead]\ntype=buffer\nformat=r32_uint\nfilename=2fa74e2fhead.ib\n";
    fs::write(
        fix.root.join("2fa74e2fhead.ib"),
        [0, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0],
    )
    .unwrap();
    let mut main = String::from(
        "[TextureOverrideSoldier11HairPosition]
hash=cf814b3c
handling=skip
vb0=ResourceSoldier11HairPosition
vb2=ResourceSoldier11HairBlend
draw=2835,0
[TextureOverrideSoldier11HairTexcoord]
hash=a1305cc6
vb1=ResourceSoldier11HairTexcoord
[TextureOverrideSoldier11HairVertexLimitRaise]
hash=ba0c408b
[TextureOverrideSoldier11HairIB]
hash=2fa74e2f
handling=skip
drawindexed=auto
[TextureOverrideSoldier11HairA]
hash=2fa74e2f
match_first_index=0
run=CommandListSkinTexture
ib=ResourceSoldier11HairAIB
[ResourceSoldier11HairAIB]
type=buffer
format=r32_uint
filename=soldier11haira.ib
",
    );
    for (name, stride) in [("position", 40), ("blend", 32), ("texcoord", 20)] {
        let file = format!("2fa74e2f{name}.buf");
        fs::write(fix.root.join(&file), vec![0; stride * 3]).unwrap();
        owner +=
            &format!("[Resource2fa74e2f{name}]\ntype=buffer\nstride={stride}\nfilename={file}\n");
        main += &format!(
            "[ResourceSoldier11Hair{name}]\ntype=buffer\nstride={stride}\nfilename=soldier11hair{name}.buf\n"
        );
    }
    main += "[KeyStyle]\nkey=K\n$style=0,1\n";
    let run = |peer: &str, current: &str| {
        try_pair(&fix, ("2fa74e2f.ini", peer), ("Soldier11.ini", current))
    };
    let (a, b, draws) = run(&owner, &main).unwrap();
    assert_eq!(a, owner);
    assert_eq!(draws, 1);
    let remain = sections(b.as_bytes());
    assert_eq!(remain.len(), 1);
    assert_eq!(remain[0].name, "keystyle");
    assert!(run(&owner.replace("draw=3,0", "draw=4,0"), &main).is_none());
    assert!(run(&owner.replace("ps-t5", "ps-t8"), &main).is_none());
    assert!(
        run(
            &owner,
            &main.replace("handling=skip", "if $style\nhandling=skip\nendif")
        )
        .is_none()
    );
    fs::write(fix.root.join("soldier11haira.ib"), [0; 12]).unwrap();
    assert!(run(&owner, &main).is_none());
}

#[test]
fn stray_letter_in_a_verified_slot_does_not_discard_the_material() {
    let fix = Fixture::new(&["hugovladcoatblightmap.dds", "hugovladcoatbdiffuse.dds"]);
    let ini = r"[TextureOverrideHugoVladCoatIB]
hash = ed26c53d
run = CommandListSkinTexture
Resource\ZZMI\Diffuse = ref ResourceHugoVladCoatBDiffuse
Resource\ZZMI\LightMap = ref ResourceHugoVladCoatBLightMap
run = CommandList\ZZMI\SetTextures
[ResourceHugoVladCoatBDiffuse]
filename = hugovladcoatbdiffuse.dds
[ResourceHugoVladCoatBLightMap]
filename = hugovladcoatbklightmap.dds
";
    assert_eq!(fix.fixed(ini), ini.replace("bklightmap", "blightmap"));
    assert!(fix.run(&ini.replace("bklightmap", "b2lightmap")).is_none());
    assert!(
        fix.run(&ini.replace(r"ZZMI\Diffuse", r"ZZMI\Shadow"))
            .is_none()
    );
    fs::write(fix.root.join("hugovladcoatbklightmap.png"), png()).unwrap();
    assert!(fix.run(ini).is_none());
}

#[test]
fn keep_whole_body_recolour_on_the_original_index_buffer() {
    let fix = Fixture::new(&[
        "hugovladadiffuse.dds",
        "hugovladalightmap.dds",
        "hugovladamaterialmap.dds",
        "hugovladanormalmap.dds",
        "hugovlada.ib",
    ]);
    let mut ini = "[TextureOverrideHugoVladA]\nhash = b4765894\nrun = CommandListSkinTexture\nib = ResourceHugoVladAIB\n".to_owned();
    let mut decl = String::new();
    for slot in ["diffuse", "normalmap", "lightmap", "materialmap"] {
        ini += &format!("Resource\\ZZMI\\{slot} = ref ResourceHugoVladA{slot}\n");
        decl += &format!("[ResourceHugoVladA{slot}]\nfilename = hugovlada{slot}.dds\n");
    }
    ini += "run = CommandList\\ZZMI\\SetTextures\n";
    ini += &decl;
    assert_eq!(
        fix.fixed(&ini),
        ini.replace("ib = ", "; Mod Station · use original index buffer · ib = ")
    );
    assert!(fix.run(&ini.replace("b4765894", "0a0a0a0a")).is_none());
    assert!(
        fix.run(&ini.replace("ib = ", "drawindexed = auto\nib = "))
            .is_none()
    );
    assert!(
        fix.run(&(ini.clone() + "[TextureOverrideOther]\nhash=757285ba\n"))
            .is_none()
    );
    assert!(
        fix.run(&(ini + "[ResourceHugoVladAIB]\nfilename=hugovlada.ib\n"))
            .is_none()
    );
}

#[test]
fn restore_face_index_only_from_a_passive_face_with_supplied_diffuse() {
    let fix = Fixture::new(&["yixuanfacediffuse.dds"]);
    let ini = "[TextureOverrideYixuanBodyA]
hash=029c1f5a
[TextureOverrideYixuanFaceIB]
hash=bf4a9f4d
match_first_index=0
run=CommandListSkinTexture
ib=ResourceYixuanFaceIB
[TextureOverrideYixuanFaceDiffuse]
hash=7d9ee001
this=ResourceYixuanFaceDiffuse
[TextureOverrideYixuan.Face.IB]
hash=8b067f99
run=CommandListSkinTexture
match_priority=0
[ResourceYixuanFaceDiffuse]
filename=yixuanfacediffuse.dds
";
    assert_eq!(
        fix.fixed(ini),
        ini.replace("ib=", "; Mod Station · use original index buffer · ib=")
    );
    assert!(fix.run(&ini.replace("029c1f5a", "aaaaaaaa")).is_none());
    assert!(fix.run(&ini.replace("ib=", "if $enabled\nib=")).is_none());
    assert!(
        fix.run(&ini.replace("match_priority=0", "handling=skip"))
            .is_none()
    );
    fs::write(fix.root.join("yixuanface.ib"), [1; 12]).unwrap();
    assert!(fix.run(ini).is_none());
}

fn map_cycle_fixture(stem: &str, choices: &str, slots: &[usize], alias: bool) -> String {
    let mut ini = format!(
        "[Constants]\nglobal persist $swapvar = 0\n[KeyColour]\nkey = VK_UP\ntype = cycle\n$swapvar = {choices}\n[TextureOverride{stem}]\nhash = 92ab1234\nrun = CommandList{stem}\n"
    );
    if alias {
        ini += &format!("[TextureOverride{stem}.1024]\nhash = 12ab1234\nrun = CommandList{stem}\n");
    }
    ini += &format!("[CommandList{stem}]\n");
    for (i, slot) in slots.iter().enumerate() {
        let condition = if i == 0 { "if" } else { "else if" };
        ini += &format!("  {condition} $swapvar == {i}\n    this = Resource{stem}.{slot}\n");
    }
    ini += "endif\n";
    for i in 0..slots.len() {
        if slots.contains(&i) {
            let file = if stem.starts_with("Ellen") {
                format!("textures/{}{}.dds", stem.to_ascii_lowercase(), i)
            } else {
                format!("style{i}/{}.dds", stem.to_ascii_lowercase())
            };
            ini += &format!("[Resource{stem}.{i}]\nfilename = {file}\n");
        }
    }
    ini
}

#[test]
fn prune_unreachable_colour_suffix_only_if_all_key_states_work() {
    let fix = Fixture::new(&[
        "textures/ellenhairanormalmap0.dds",
        "textures/ellenhairanormalmap1.dds",
    ]);
    let ini = map_cycle_fixture("EllenHairANormalMap", "0,1", &[0, 1, 2, 2, 4, 4], true)
        .replace('\n', "\r\n");
    let result = fix.fixed(&ini);
    let all = sections(result.as_bytes());
    assert_eq!(
        all.iter()
            .filter(|s| s.name.starts_with("resource"))
            .count(),
        2
    );
    assert_eq!(all.iter().filter(|s| s.is_override()).count(), 2);
    assert!(result.starts_with(ini.split("  else if $swapvar == 2").next().unwrap()));
    assert_eq!(result.matches("; Mod Station · unused colour").count(), 8);
    assert!(result.contains("ResourceEllenHairANormalMap.4"));
    assert!(fix.run(&ini.replace("0,1", "0,1,2")).is_none());
    assert!(
        fix.run(&ini.replace("else if $swapvar == 3", "else if $swapvar == 3 && $custom"))
            .is_none()
    );
    assert!(
        fix.run(&(ini.clone() + "[Present]\npost $swapvar = 4\n"))
            .is_none()
    );
    assert!(
        fix.run(&(ini.clone() + "[CommandListOther]\nps-t4 = ResourceEllenHairANormalMap.2\n"))
            .is_none()
    );
    fs::write(fix.root.join("textures/ellenhairanormalmap4.dds"), dds()).unwrap();
    assert!(fix.run(&ini).is_none());
}

#[test]
fn shared_face_requires_identical_verified_siblings_and_no_other_candidates() {
    let fix = Fixture::new(&[
        "style0/other.dds",
        "style1/miyabifaceadiffuse.dds",
        "style2/miyabifaceadiffuse.dds",
        "style3/miyabifaceadiffuse.dds",
    ]);
    let ini = map_cycle_fixture("MiyabiFaceADiffuse", "0,1,2,3", &[0, 1, 2, 3], false);
    assert_eq!(fix.fixed(&ini), ini.replace("style0/", "style1/"));
    let mut different = dds();
    different[130] = 7;
    let other = fix.root.join("style3/miyabifaceadiffuse.dds");
    fs::write(&other, different).unwrap();
    assert!(fix.run(&ini).is_none());
    fs::write(other, dds()).unwrap();
    fs::write(fix.root.join("miyabifaceadiffuse.dds"), dds()).unwrap();
    assert!(fix.run(&ini).is_none());
}

#[test]
fn absent_merged_hair_keeps_the_companion_draw_and_only_removes_missing_texture_slots() {
    let fix = Fixture::new(&[]);
    let mut ini = variants::tests::absent_export(&fix.root).unwrap();
    ini = ini.replace("0,1,2", "0,1");
    for id in 0..=1 {
        for part in ["Hair", "Body"] {
            let binding = format!("ib = ResourceRina{part}AIB.{id}");
            ini = ini.replace(
                &binding,
                &format!("{binding}\n ps-t4 = ResourceRinaHairANormalMap.{id}"),
            );
        }
    }
    let cycle = map_cycle_fixture("RinaHairANormalMap", "0,1", &[0, 1], true);
    ini = format!(
        "[Constants]\nglobal persist $swapvar = 0\n{ini}{}",
        &cycle[cycle.find("[TextureOverride").unwrap()..]
    );
    let result = fix.fixed(&ini);
    assert_eq!(
        result
            .matches("; Mod Station · use original texture")
            .count(),
        4
    );
    let all = sections(result.as_bytes());
    assert!(
        !all.iter()
            .any(|s| s.name.contains("normalmap") || s.has("ps-t4"))
    );
    let model = Model::new(&fix.root, result.as_bytes(), &all, &[]);
    let hair = PROFILES.iter().find(|p| p.label == "Rina Hair").unwrap();
    let body = PROFILES.iter().find(|p| p.label == "Rina Body").unwrap();
    assert!(model.missing_merged(hair, &fix.audit(&result)).is_some());
    assert!(model.variants(body).is_some());
    assert!(fix.run(&ini.replacen("ps-t4", "ps-t3", 1)).is_none());
    assert!(
        fix.run(&(ini.clone() + "[CommandListOther]\nps-t4 = ResourceRinaHairANormalMap.1\n"))
            .is_none()
    );
    fs::write(fix.root.join("style0/rinahairanormalmap.dds"), dds()).unwrap();
    assert!(fix.run(&ini).is_none());
}

#[test]
fn keep_supplied_recolour_when_a_standalone_face_has_no_light_fx() {
    let fix = Fixture::new(&["wanderer.dds"]);
    let ini = "[TextureOverrideWanderer]
hash=39944f20
run=CommandListSkinTexture
ps-t17=ResourceFaceLightFX
[TextureOverrideWanderrer]
hash=7b262ab6
this=ResourceWanderer
[ResourceWanderer]
filename=wanderer.dds
";
    assert_eq!(
        fix.fixed(ini),
        ini.replace("ps-t17=", "; Mod Station · use original texture · ps-t17=")
    );
    assert!(fix.run(&ini.replace("39944f20", "cd609d98")).is_none());
    assert!(
        fix.run(&ini.replace("ps-t17=", "run=CommandListCustomFX\nps-t17="))
            .is_none()
    );
    assert!(
        fix.run(&(ini.to_owned() + "[ResourceFaceLightFX]\nfilename=wanderer.dds\n"))
            .is_none()
    );
    fs::write(fix.root.join("facelightfx.dds"), dds()).unwrap();
    assert!(fix.run(ini).is_none());
}

#[test]
fn keep_complete_hair_when_the_body_table_has_no_assets() {
    let fix = Fixture::new(&[]);
    let mut ini = String::new();
    for (part, blend, tex, limit, ib, stride) in [
        ("hair", "6e7650bc", "53a2b66e", "7b43d317", "3cacba0a", 24),
        ("body", "88a6f633", "4cbe7fbe", "7be61bce", "195857d8", 20),
    ] {
        let stem = format!("qingyi{part}");
        ini += &format!(
            "[TextureOverride{stem}Blend]
hash={blend}
handling=skip
vb2=Resource{stem}Blend
if DRAW_TYPE == 1
vb0=Resource{stem}Position
draw=3,0
endif
[TextureOverride{stem}Texcoord]
hash={tex}
vb1=Resource{stem}Texcoord
[TextureOverride{stem}VertexLimitRaise]
hash={limit}
override_vertex_count=3
override_byte_stride={}
[TextureOverride{stem}IB]
hash={ib}
handling=skip
drawindexed=auto
",
            72 + stride
        );
        for (role, bytes) in [("position", 40), ("blend", 32), ("texcoord", stride)] {
            let file = format!("{stem}{role}.buf");
            ini +=
                &format!("[Resource{stem}{role}]\ntype=Buffer\nstride={bytes}\nfilename={file}\n");
            if part == "hair" {
                fs::write(fix.root.join(file), vec![0; bytes * 3]).unwrap();
            }
        }
        for (letter, index) in [("a", 0), ("b", 24648)] {
            if part == "body" && letter == "b" {
                continue;
            }
            let file = format!("{stem}{letter}.ib");
            ini += &format!(
                "[TextureOverride{stem}{letter}]\nhash={ib}\nmatch_first_index={index}\nrun=CommandListSkinTexture\nib=Resource{stem}{letter}IB\n"
            );
            if part == "body" {
                ini += "ps-t4=ResourceQingyiBodyANormalMap\n";
            }
            ini += &format!(
                "[Resource{stem}{letter}IB]\ntype=Buffer\nformat=DXGI_FORMAT_R16_UINT\nfilename={file}\n"
            );
            if part == "hair" {
                fs::write(fix.root.join(file), [0, 0, 1, 0, 2, 0]).unwrap();
            }
        }
    }
    for (i, map) in ["diffuse", "normalmap", "lightmap", "materialmap"]
        .iter()
        .enumerate()
    {
        let name = format!("qingyibodya{map}");
        ini += &format!(
            "[TextureOverride{name}]\nhash=ba11000{i}\nthis=Resource{name}\n[TextureOverrideQingyi.BodyA.{map}.1024]\nhash=be11000{i}\nthis=Resource{name}\n[Resource{name}]\nfilename={name}.dds\n"
        );
    }
    let result = fix.fixed(&ini);
    let all = sections(result.as_bytes());
    assert!(
        result.starts_with(
            ini.split("[TextureOverrideqingyibodyBlend]")
                .next()
                .unwrap()
        )
    );
    let model = Model::new(&fix.root, result.as_bytes(), &all, &[]);
    let listener = model.single("195857d8").unwrap();
    assert_eq!(listener.value("run"), "commandlistskintexture");
    assert!(!listener.has("ib") && !listener.has("ps-t4"));
    assert!(!all.iter().any(|s| s.name.starts_with("resourceqingyibody")));
    assert!(fix.run(&ini.replace("6e7650bc", "00000001")).is_none());
    assert!(
        fix.run(&ini.replace("ps-t4=", "if $active\nps-t4="))
            .is_none()
    );
    assert!(
        fix.run(&(ini.clone() + "[CommandListOther]\nib=ResourceQingyiBodyAIB\n"))
            .is_none()
    );
    fs::write(fix.root.join("qingyibodyblend.buf"), [1; 32]).unwrap();
    assert!(fix.run(&ini).is_none());
}

#[test]
fn remove_unbound_resolution_pair_only_on_a_matched_mesh() {
    let fix = Fixture::new(&[]);
    let ini = "[TextureOverrideYanagiHairA]
hash=9e12899f
match_first_index=0
run=CommandListSkinTexture
ib=ResourceYanagiHairAIB
[ResourceYanagiHairAIB]
type=buffer
format=R32_UINT
filename=yanagihaira.ib
[TextureOverrideYanagiHairADiffuse]
hash=ac5f6d76
this=ResourceYanagiHairADiffuse
[TextureOverrideYanagi.HairA.Diffuse.2048]
hash=4edb5c79
this=ResourceYanagiHairADiffuse
";
    let result = fix.fixed(ini);
    assert_eq!(sections(result.as_bytes()).len(), 2);
    assert!(
        result.starts_with(
            ini.split("[TextureOverrideYanagiHairADiffuse]")
                .next()
                .unwrap()
        )
    );
    assert!(fix.run(&ini.replace("9e12899f", "04b53ecd")).is_none());
    assert!(
        fix.run(&ini.replace("HairA.Diffuse", "HairB.Diffuse"))
            .is_none()
    );
    assert!(
        fix.run(&ini.replace("2048]", "2048]\nif $enabled"))
            .is_none()
    );
    fs::write(fix.root.join("yanagihairadiffuse.dds"), dds()).unwrap();
    let linked = fix.fixed(ini);
    assert!(linked.starts_with(ini) && linked.contains("filename = yanagihairadiffuse.dds"));
}

#[test]
fn replace_an_undeclared_passive_normal_only_with_three_verified_peers() {
    let fix = Fixture::new(&[
        "orphiebodyadiffuse.dds",
        "orphiebodyamaterialmap.dds",
        "orphiebodyalightmap.dds",
    ]);
    let ini = r"[TextureOverrideOrphieBodyA]
hash=80017921
Resource\ZZMI\Diffuse=ref ResourceOrphieBodyADiffuse
Resource\ZZMI\NormalMap=ref ResourceOrphieBodyANormalMap
Resource\ZZMI\MaterialMap=ref ResourceOrphieBodyAMaterialMap
Resource\ZZMI\LightMap=ref ResourceOrphieBodyALightMap
run=CommandList\ZZMI\SetTextures
[ResourceOrphieBodyADiffuse]
filename=orphiebodyadiffuse.dds
[ResourceOrphieBodyAMaterialMap]
filename=orphiebodyamaterialmap.dds
[ResourceOrphieBodyALightMap]
filename=orphiebodyalightmap.dds
";
    assert_eq!(
        fix.fixed(ini),
        ini.replace("ref ResourceOrphieBodyANormalMap", "null")
    );
    assert!(fix.run(&ini.replace("80017921", "04b53ecd")).is_none());
    assert!(
        fix.run(&ini.replace("NormalMap=ref", "NormalMap=ref ResourceOther\n;"))
            .is_none()
    );
    fs::write(fix.root.join("alternate-normalmap.dds"), dds()).unwrap();
    assert!(fix.run(ini).is_none());
}

#[test]
fn remove_only_the_empty_competing_selector_in_a_split_palette() {
    let fix = Fixture::new(&[
        "body/style0/evelynbodyadiffuse.png",
        "body/style1/evelynbodyadiffuse.png",
        "hair/style0/evelynhairadiffuse.png",
        "hair/style1/evelynhairadiffuse.png",
        "hair/style2/evelynhairadiffuse.png",
    ]);
    let body = map_cycle_fixture("EvelynBodyADiffuse", "0,1", &[0, 1], false)
        .replace(".dds", ".png")
        + "[TextureOverride-BodyIB]\nhash=04b53ecd\nrun=CommandListSkinTexture\n";
    let good = map_cycle_fixture("EvelynHairADiffuse", "0,1,2", &[0, 1, 2], false)
        .replace(".dds", ".png")
        .replace("92ab1234", "0e5c3c97")
        .replace("VK_UP", "VK_DOWN")
        + "[TextureOverride-HairIB]\nhash=10a5bde2\nrun=CommandListSkinTexture\n";
    let stale = map_cycle_fixture("EvelynBodyADiffuse", "0,1,2", &[0, 1, 2], false);
    let hair = good.clone()
        + &stale[stale.find("[TextureOverride").unwrap()..stale.find("[Resource").unwrap()];
    let attempt = |a: &str, b: &str| try_pair(&fix, ("hair/merged.ini", a), ("body/merged.ini", b));
    let (fixed, owner, draws) = attempt(&hair, &body).unwrap();
    assert_eq!(owner, body);
    assert_eq!(draws, 0);
    assert!(fixed.starts_with(&good));
    assert_eq!(
        sections(fixed.as_bytes()).len(),
        sections(good.as_bytes()).len()
    );
    assert!(attempt(&hair.replace("92ab1234", "0e5c3c98"), &body).is_none());
    assert!(attempt(&hair, &body.replace("04b53ecd", "0e5c3c98")).is_none());
    assert!(
        attempt(
            &(hair + "[ResourceEvelynBodyADiffuse.2]\nfilename=local.png\n"),
            &body
        )
        .is_none()
    );
}

#[test]
fn a_master_switch_keeps_its_face_listener_when_a_texture_is_absent() {
    let fix = Fixture::new(&[]);
    let ini = r"[TextureOverridePulchraFaceA]
hash=62de5837
match_priority=0
if $\Pulchra\Master\swapvar==0
match_first_index=0
run=CommandListSkinTexture
endif
[TextureOverridePulchraFaceADiffuse]
hash=1626aafe
match_priority=0
if $\Pulchra\Master\swapvar==0
this=ResourcePulchraFaceADiffuse
endif
[ResourcePulchraFaceADiffuse]
filename=pulchrafaceadiffuse.dds
";
    let result = fix.fixed(ini);
    assert_eq!(sections(result.as_bytes()).len(), 1);
    assert!(
        result.starts_with(
            ini.split("[TextureOverridePulchraFaceADiffuse]")
                .next()
                .unwrap()
        )
    );
    assert!(
        fix.run(&ini.replacen("swapvar==0", "swapvar==1", 1))
            .is_none()
    );
    assert!(fix.run(&ini.replace("62de5837", "deadbeef")).is_none());
    assert!(
        fix.run(&ini.replace("this=", "$enabled = 1\nthis="))
            .is_none()
    );
    fs::write(fix.root.join("pulchrafaceadiffuse.dds"), dds()).unwrap();
    assert!(fix.run(ini).is_none());
}

#[test]
fn preserve_the_configured_makeup_and_every_live_switch() {
    let fix = Fixture::new(&["yixuandefaultheadadiffuse.dds"]);
    let mut ini = String::from(
        "[Constants]
global persist $makeup=1
global $active=1
[KeyMakeup]
condition=$active==1
key=p
type=cycle
$makeup=1
[Present]
post $active=0
[TextureOverrideFaceIB]
hash=8b067f99
run=CommandListSkinTexture
$active=1
",
    );
    for (name, hash) in [
        ("MakeupDiffuse", "7d9ee001"),
        ("Yixuan.FaceA.Diffuse.1024", "9efd1605"),
    ] {
        ini += &format!("[TextureOverride{name}]\nhash={hash}\n");
        for (i, option) in [
            (1, "DefaultHeadADiffuse"),
            (0, "HeadADiffuse"),
            (2, "HeadADiffuseBlack"),
        ] {
            ini += &format!("if $makeup == {i}\n  this=ResourceYixuan{option}\nendif\n");
        }
    }
    for role in ["defaultheadadiffuse", "headadiffuse", "headadiffuseblack"] {
        ini += &format!("[ResourceYixuan{role}]\nfilename=yixuan{role}.dds\n");
    }
    let result = fix.fixed(&ini);
    let all = sections(result.as_bytes());
    assert_eq!(
        all.iter()
            .filter(|s| s.value("this") == "resourceyixuandefaultheadadiffuse")
            .count(),
        2
    );
    assert_eq!(
        result.matches("; Mod Station · unused face option").count(),
        12
    );
    assert!(
        fix.run(&ini.replace("cycle\n$makeup=1", "cycle\n$makeup=0,1,2"))
            .is_none()
    );
    assert!(
        fix.run(&ini.replace("persist $makeup=1", "persist $makeup=0"))
            .is_none()
    );
    fs::write(fix.root.join("yixuanheadadiffuse.dds"), dds()).unwrap();
    assert!(fix.run(&ini).is_none());
}

#[test]
fn diffuse_only_body_keeps_existing_recolour_and_removes_only_a_proven_duplicate_draw() {
    let fix = Fixture::new(&["sunnaafternoonteabodyadiffuse.dds"]);
    let ini = r"[TextureOverrideSunnaAfternoonTeaBodyA]
hash=ee17c9a2
match_first_index=0
ib=ResourceSunnaAfternoonTeaBodyAIB
Resource\ZZMI\Diffuse=ref ResourceSunnaAfternoonTeaBodyADiffuse
run=CommandList\ZZMI\SetTextures
drawindexed=69462, 0, 0
[ResourceSunnaAfternoonTeaBodyADiffuse]
filename=sunnaafternoonteabodyadiffuse.dds
";
    let result = fix.fixed(ini);
    let all = sections(result.as_bytes());
    assert_eq!(all[0].fields.len(), 4);
    assert!(!all[0].has("ib") && !all[0].has("drawindexed"));
    assert_eq!(
        all[0].value(r"resource\zzmi\diffuse"),
        "ref resourcesunnaafternoonteabodyadiffuse"
    );
    for variant in [
        ini.replace("69462", "69459"),
        ini.replace("ee17c9a2", "195857d8"),
        ini.replace("ib=", "handling=skip\nib="),
        ini.replace("drawindexed=", "if $active\ndrawindexed="),
    ] {
        assert!(fix.run(&variant).is_none());
    }
    fs::write(fix.root.join("sunnaafternoonteabodya.ib"), [1; 12]).unwrap();
    assert!(fix.run(ini).is_none());
}

#[test]
fn paired_body_light_effect_keeps_brightness_colour_and_both_handlers() {
    let fix = Fixture::new(&["bodyfx.dds"]);
    let ini = r"[TextureOverrideAnbyBodyA]
hash=4816de84
match_first_index=0
run=CommandListSkinTexture
ib=ResourceAnbyBodyAIB
$\RabbitFX\Brightness=5
ps-t17=ResourceBodyFX
run=CommandList\RabbitFX\Run
[TextureOverrideAnbiTestBodyA]
hash=5bb510c6
match_first_index=0
run=CommandListSkinTexture
ib=ResourceAnbiTestBodyAIB
$\RabbitFX\H=0
$\RabbitFX\S=0
$\RabbitFX\V=0
$\RabbitFX\Brightness=20
$\RabbitFX\Interpolate=1
ps-t17=ResourceBodyFX
run=CommandList\RabbitFX\Run
[ResourceBodyFX]
filename=bodyfx.dds
[ResourceAnbyBodyAIB]
type=Buffer
format=DXGI_FORMAT_R32_UINT
filename=anbybodya.ib
";
    let result = fix.fixed(ini);
    let all = sections(result.as_bytes());
    assert_eq!(all.len(), 3);
    assert!(!all.iter().any(|s| s.has("ib")));
    assert_eq!(all[0].value(r"$\rabbitfx\brightness"), "5");
    assert_eq!(all[1].value(r"$\rabbitfx\brightness"), "20");
    assert_eq!(all[1].value(r"$\rabbitfx\interpolate"), "1");
    assert_eq!(result.matches(r"run=CommandList\RabbitFX\Run").count(), 2);
    assert!(fix.run(&ini.replace("4816de84", "11111111")).is_none());
    assert!(
        fix.run(&ini.replace("Brightness=5", "Brightness=$level"))
            .is_none()
    );
    assert!(
        fix.run(&ini.replacen("ib=", "handling=skip\nib=", 1))
            .is_none()
    );
    fs::write(fix.root.join("anbybodya.ib"), [1; 12]).unwrap();
    assert!(fix.run(ini).is_none());
}

#[test]
fn one_supplied_body_diffuse_survives_the_missing_material_fallback() {
    let fix = Fixture::new(&["pulchrabodybdiffuse.dds"]);
    let mut ini = String::from(
        "[Constants]\nglobal persist $skin=0\n[TextureOverridePulchraFaceAIB]\nhash=62de5837\nrun=CommandListSkinTexture\n",
    );
    let mut declarations = String::new();
    for (part, hash, index) in [
        ("maska", "5b30f4da", 0),
        ("bodya", "bd385763", 0),
        ("bodyb", "bd385763", 39972),
    ] {
        let file = format!("pulchra{part}.ib");
        fs::write(fix.root.join(&file), [0, 0, 1, 0, 2, 0]).unwrap();
        declarations +=
            &format!("[ResourcePulchra{part}IB]\ntype=buffer\nformat=r16_uint\nfilename={file}\n");
        ini += &format!(
            "[TextureOverridePulchra{part}]\nhash={hash}\nmatch_first_index={index}\nrun=CommandListSkinTexture\nib=ResourcePulchra{part}IB\n"
        );
        if part == "maska" {
            ini += "ps-t3=ResourcePulchraMaskADiffuse\n";
        }
        let light = if part == "maska" { 4 } else { 5 };
        ini += &format!(
            "ps-t4=ResourcePulchra{part}normalmap\nps-t{light}=ResourcePulchra{part}lightmap\nps-t6=ResourcePulchra{part}materialmap\n"
        );
        if part != "maska" {
            ini += &format!(
                "if $skin == 0\nrun=CommandListSkinTexture\nps-t3=ResourcePulchra{part}diffuse\nelse if $skin == 1\nrun=CommandListSkinTexture\nps-t3=ResourcePulchra{part}diffuser\nendif\n"
            );
        }
        if part == "maska" {
            ini += "if $mask == 0\ndrawindexed=3,0,0\nendif\n";
        } else {
            ini += "drawindexed=3,0,0\n";
        }
    }
    for (label, h) in [
        ("PulchraFaceADiffuse", "1626aafe"),
        ("Pulchra.FaceA.Diffuse.1024", "32f923f1"),
    ] {
        ini += &format!(
            "[TextureOverride{label}]\nhash={h}\nif $skin == 0\nrun=CommandListSkinTexture\nps-t3=ResourcePulchraFaceADiffuse\nelse if $skin == 1\nrun=CommandListSkinTexture\nps-t3=ResourcePulchraFaceADiffuseR\nendif\n"
        );
    }
    for part in ["maska", "bodya", "bodyb", "facea"] {
        for kind in [
            "diffuse",
            "diffuser",
            "normalmap",
            "lightmap",
            "materialmap",
        ] {
            if part == "maska" && kind == "diffuser"
                || part == "facea" && !kind.starts_with("diffuse")
            {
                continue;
            }
            let name = format!("pulchra{part}{kind}");
            declarations += &format!("[Resource{name}]\nfilename={name}.dds\n");
            if name == "pulchrabodybnormalmap" {
                declarations += "#################end\n";
            }
        }
    }
    ini += &declarations;
    let result = fix.fixed(&ini);
    let all = sections(result.as_bytes());
    assert_eq!(
        all.iter()
            .filter(|s| s.value("filename").ends_with(".dds"))
            .count(),
        1
    );
    let active = all
        .iter()
        .find(|s| s.name == "textureoverridepulchrabodyb")
        .unwrap();
    assert_eq!(active.value("ps-t3"), "resourcepulchrabodybdiffuse");
    // Both the conditional and simple mask variants must process each
    // assignment exactly once, even when a generic fallback could match.
    assert_eq!(result.matches("· use original texture ·").count(), 17);
    let simple = ini.replace(
        "if $mask == 0\ndrawindexed=3,0,0\nendif",
        "drawindexed=3,0,0",
    );
    assert_eq!(
        fix.fixed(&simple)
            .matches("· use original texture ·")
            .count(),
        17
    );
    for preserved in [
        "if $skin",
        "run=CommandListSkinTexture",
        "drawindexed=3,0,0",
        "ib=ResourcePulchra",
    ] {
        assert_eq!(
            result.matches(preserved).count(),
            ini.matches(preserved).count()
        );
    }
    assert!(
        fix.run(&ini.replacen("if $skin == 0", "if $skin == 2", 1))
            .is_none()
    );
    assert!(
        fix.run(&(ini.clone() + "[CommandListOther]\nps-t3=ResourcePulchraFaceADiffuse\n"))
            .is_none()
    );
    fs::write(fix.root.join("pulchramaskadiffuse.dds"), dds()).unwrap();
    assert!(fix.run(&ini).is_none());
}

#[test]
fn astra_recovery_returns_declaration_only_for_exact_sibling() {
    for tag in ["", "r"] {
        let ini = format!(
            "[TextureOverrideAstraHairADiffuse]\nhash=34aad3b4\nthis=resourceastra{tag}legsadiffuse\n[ResourceAstraLegsADiffuse]\nfilename=astrayao{tag}legsadiffuse.png\n"
        );
        let image = format!("astrayao{tag}hairadiffuse.png");
        let parsed = sections(ini.as_bytes());
        let fix = Fixture::new(&[&image]);
        let model = Model::new(&fix.root, ini.as_bytes(), &parsed, &[]);
        let (name, edits) = model.restore_astra_hair(&fix.audit(&ini)).unwrap();
        assert_eq!(name, "resourceastrahairadiffuse");
        let mut bytes = ini.as_bytes().to_owned();
        assert!(splice(&mut bytes, edits));
        assert!(bytes.starts_with(ini.as_bytes()));
        assert_eq!(sections(&bytes).last().unwrap().value("filename"), image);
        fs::write(fix.root.join(image.replace(".png", ".dds")), dds()).unwrap();
        assert!(model.restore_astra_hair(&fix.audit(&ini)).is_none());
    }
}
