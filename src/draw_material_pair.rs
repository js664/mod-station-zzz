//! Two exporter mistakes that can leave a valid model without its materials.
//! Follow the indexed hook and the local slots, never guess from a suffix alone.
use super::*;
use sha2::{Digest, Sha256};

// Verified 2048-square material texture shipped as LightM.jpg in Robin
// Sporty Casual 1951407. Other packages can use LightM for an actual light map.
pub(super) const HAIR_MATERIAL: &str =
    "e3ce70905eaedf0c917ac96f325ee578d4a59855a56796429df1d185d1f68c8f";

fn local_image<'a>(model: &Model, audit: &'a Audit, name: &str) -> Option<&'a Path> {
    let [path] = audit.files.get(name)?.as_slice() else {
        return None;
    };
    (path.parent() == Some(model.dir) && ordinary_member(model.dir, path) && image(path))
        .then_some(path.as_path())
}

pub(super) fn hair(model: &Model, audit: &Audit, fingerprint: &str) -> Option<(Edits, String)> {
    let map = model.get("resourcematerialh")?;
    let (missing, range) = map.one("filename")?;
    if missing != "materialh.jpg"
        || map.fields.len() != 1
        || !model.missing(map, audit)
        || audit.resource_refs.get(&map.name) != Some(&2)
        || audit.bindings.get(&map.name) != Some(&2)
        || !plain_package(model.data)
        || model.all.iter().any(|s| {
            s.value("filename")
                .trim_matches('"')
                .eq_ignore_ascii_case("lightm.jpg")
        })
        || audit
            .files
            .keys()
            .any(|k| k.starts_with("materialh.") || (k.starts_with("lightm.") && k != "lightm.jpg"))
        || audit
            .files
            .iter()
            .filter(|(k, _)| k.ends_with(".ini"))
            .flat_map(|(_, p)| p)
            .count()
            != 1
    {
        return None;
    }
    model.plain(map)?;
    let candidate = local_image(model, audit, "lightm.jpg")?;
    if candidate.metadata().ok()?.len() > 2_000_000
        || format!("{:x}", Sha256::digest(fs::read(candidate).ok()?)) != fingerprint
    {
        return None;
    }
    for (name, file) in [
        ("resourcehair", "hair.dds"),
        ("resourcelighth", "lighth.jpg"),
    ] {
        let s = model.get(name)?;
        model.plain(s)?;
        if s.fields.len() != 1 || s.value("filename") != file {
            return None;
        }
        local_image(model, audit, file)?;
    }
    for (part, first, count) in [("a", "0", "4329"), ("b", "4329", "24033")] {
        let s = model.get(&format!("textureoverriderobinhair{part}"))?;
        model.plain(s)?;
        if s.value("hash") != "130fe8a9"
            || s.value("match_first_index") != first
            || s.value("match_index_count") != count
            || s.value("handling") != "skip"
            || s.value("ib") != format!("resourcerobinhair{part}ib")
            || s.value("run") != r"commandlist\zzmi\settextures"
            || s.one("drawindexed")?.1.start < s.one("run")?.1.end
        {
            return None;
        }
        for (slot, source) in [
            ("diffuse", "hair"),
            ("lightmap", "lighth"),
            ("materialmap", "materialh"),
        ] {
            let (v, r) = s.one(&format!(r"resource\zzmi\{slot}"))?;
            if v != format!("ref resource{source}") || !uses_slot(s, &r) {
                return None;
            }
        }
    }
    let file = candidate.file_name()?.to_str()?.to_owned();
    Some((
        vec![(range, file)],
        "Robin Hair · linked both hair materials to the verified LightM.jpg".into(),
    ))
}

// A sibling material export may repeat handling=skip and ib=... while
// supplying no draw and no local index declaration. Bind its four textures
// immediately before the verified owner's draws. Keep every conditional draw
// intact and preserve any unrelated face or accessory overrides in the sibling.
fn consolidate(source: &Model, owner: &Model, audit: &Audit) -> Option<(Vec<u8>, Vec<u8>, String)> {
    let mut candidates = source.all.iter().filter(|s| {
        s.name.starts_with("textureoverride")
            && s.name.ends_with("bodya")
            && s.has("ib")
            && !s.has("drawindexed")
            && s.value("run") == r"commandlist\zzmi\settextures"
    });
    let orphan = candidates.next()?;
    if candidates.next().is_some() {
        return None;
    }
    source.plain(orphan)?;
    let part = owner.get(&orphan.name)?;
    let profile = PROFILES
        .iter()
        .find(|p| p.ib == part.value("hash") && p.label.ends_with(" Body"))?;
    let stem = orphan
        .name
        .strip_prefix("textureoverride")?
        .strip_suffix('a')?;
    let ib = part.value("ib");
    // The IB must bind unconditionally before the first draw. Later ranges
    // can still be controlled by the player's outfit keys.
    let lines = owner.lines(part)?;
    let prefix = lines
        .iter()
        .take(6)
        .filter_map(|line| line.split_once('=').map(|(key, _)| key.trim()));
    if stem != profile.label.replace(' ', "").to_ascii_lowercase()
        || orphan.fields.len() != 10
        || orphan.value("handling") != "skip"
        || orphan.value("match_first_index") != "0"
        || !orphan.has("match_index_count")
        || source.part_matches(profile, orphan)? != 0
        || ib != format!("resource{stem}aib")
        || source.by_name.contains_key(ib)
        || audit.resource_refs.get(ib) != Some(&2)
        || ![
            "hash",
            "handling",
            "match_first_index",
            "match_index_count",
            "ib",
        ]
        .iter()
        .all(|k| orphan.value(k) == part.value(k))
        || !part.fields.iter().all(|(k, _, _)| {
            matches!(
                k.as_str(),
                "hash"
                    | "handling"
                    | "match_first_index"
                    | "match_index_count"
                    | "ib"
                    | "drawindexed"
            ) || k.starts_with("if ")
        })
        || !prefix.eq([
            "hash",
            "match_first_index",
            "match_index_count",
            "handling",
            "ib",
            "drawindexed",
        ])
    {
        return None;
    }
    let skin = owner.single(profile.blend)?;
    let uv = owner.single(profile.uv)?;
    let pos = format!("resource{stem}position");
    let blend = format!("resource{stem}blend");
    let tex = format!("resource{stem}texcoord");
    if skin.value("vb0") != pos || one_value(skin, "vb2")? != blend || uv.value("vb1") != tex {
        return None;
    }
    let vertices = owner.count(profile, &pos, &blend, &tex)?;
    if vertices != draw_count(skin.value("draw"))?
        || vertices != numeric(owner.single(profile.output)?.value("override_vertex_count"))?
        || vertices != owner.indices(ib, part)?.checked_add(1)?
    {
        return None;
    }
    let mut from = vec![];
    source.retire(orphan, &mut from)?;
    // First pass removes confirmed unused variant declarations while their
    // parent resources are still present. A referenced one blocks the merge.
    for id in ["resourcelighth", "resourcematerialh"] {
        if source.get(id).is_some_and(|s| source.missing(s, audit)) {
            return None;
        }
    }
    let at = owner.insertion(part, "ib")?;
    let nl = owner.eol;
    let mut slots = String::new();
    let mut resources = String::new();
    for (slot, id, ext) in [
        ("Diffuse", "Diffuse", "dds"),
        ("NormalMap", "Normal", "jpg"),
        ("LightMap", "Light", "jpg"),
        ("MaterialMap", "Material", "jpg"),
    ] {
        let name = format!("Resource{id}").to_ascii_lowercase();
        let file = format!("{id}.{ext}").to_ascii_lowercase();
        let (value, range) = orphan.one(&format!(r"resource\zzmi\{slot}").to_ascii_lowercase())?;
        let res = source.get(&name)?;
        source.plain(res)?;
        if value != format!("ref {name}")
            || !uses_slot(orphan, &range)
            || res.fields.len() != 1
            || res.value("filename") != file
            || audit.resource_refs.get(&name) != Some(&1)
            || owner.by_name.contains_key(name.as_str())
        {
            return None;
        }
        let path = local_image(source, audit, &file)?;
        source.retire(res, &mut from)?;
        slots += &format!("Resource\\ZZMI\\{slot} = ref Resource{id}{nl}");
        resources += &format!(
            "{nl}[Resource{id}]{nl}filename = {}{nl}",
            path.file_name()?.to_str()?
        );
    }
    slots += &format!("run = CommandList\\ZZMI\\SetTextures{nl}");
    let mut a = source.data.to_vec();
    let mut b = owner.data.to_vec();
    if !splice(&mut a, from) || !splice(&mut b, vec![(at..at, slots)]) {
        return None;
    }
    b.extend_from_slice(resources.as_bytes());
    Some((a, b, profile.label.to_owned()))
}

pub(super) fn package(
    configs: &mut [(PathBuf, Vec<u8>)],
    audit: &Audit,
    actions: &mut [Vec<String>],
    report: &mut Report,
    staged: &[(PathBuf, Vec<u8>)],
) -> bool {
    if configs.len() < 2 || !audit.names.contains("resourcematerial") {
        return false;
    }
    for (i, (path, data)) in configs.iter().enumerate() {
        let Some(dir) = path.parent() else { continue };
        let all = sections(data);
        if !all.iter().any(|s| s.name == "resourcematerial") {
            continue;
        }
        let mut siblings = configs
            .iter()
            .enumerate()
            .filter(|(j, (p, _))| *j != i && p.parent() == Some(dir));
        let Some((j, (other, bytes))) = siblings.next() else {
            continue;
        };
        if siblings.next().is_some()
            || !plain_package(data)
            || !plain_package(bytes)
            || !ordinary_member(&audit.root, path)
            || !ordinary_member(&audit.root, other)
        {
            continue;
        }
        let entries = sections(bytes);
        let source = Model::new(dir, data, &all, staged);
        let owner = Model::new(dir, bytes, &entries, staged);
        if let Some((a, b, label)) = consolidate(&source, &owner, audit) {
            configs[i].1 = a;
            configs[j].1 = b;
            report.fixes += 1;
            report.draw_fixes += 1;
            actions[j].push(format!("Change   {label} · moved four texture bindings to the verified body draw and removed the competing empty draw"));
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fake_texture(dir: &Path, file: &str) -> Result<()> {
        let mut bytes = vec![0u8; 132];
        if file.ends_with(".jpg") {
            bytes[..3].copy_from_slice(&[255, 216, 255]);
            bytes[130..].copy_from_slice(&[255, 217]);
        } else {
            bytes[..8].copy_from_slice(b"DDS |\0\0\0");
            bytes[12] = 1;
            bytes[16] = 1;
        }
        fs::write(dir.join(file), bytes)?;
        Ok(())
    }
    fn audit_for(root: &Path, configs: &[(PathBuf, Vec<u8>)]) -> Result<Audit> {
        let mut audit = Audit::default();
        audit.root = root.to_owned();
        for entry in fs::read_dir(root)? {
            let path = entry?.path();
            audit
                .files
                .entry(path.file_name().unwrap().to_string_lossy().to_lowercase())
                .or_default()
                .push(path);
        }
        index_configs(configs, &mut audit);
        Ok(audit)
    }
    #[test]
    fn robin_only_links_the_known_material_to_the_matching_pair() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let path = root.join("r.ini");
        fs::write(&path, [])?;
        for name in ["lighth.jpg", "lightm.jpg", "hair.dds"] {
            fake_texture(&root, name)?;
        }
        let sha = format!("{:x}", Sha256::digest(fs::read(root.join("lightm.jpg"))?));
        let mut text = String::from(
            "[ResourceLightH]\nfilename=LightH.jpg\n[ResourceHair]\nfilename=Hair.dds\n[ResourceMaterialH]\nfilename=MaterialH.jpg\n",
        );
        for (part, first, count) in [("A", 0, 4329), ("B", 4329, 24033)] {
            text += &format!(
                r"[TextureOverrideRobinHair{part}]
hash=130fe8a9
match_first_index={first}
match_index_count={count}
handling=skip
ib=ResourceRobinHair{part}IB
Resource\ZZMI\Diffuse=ref ResourceHair
Resource\ZZMI\LightMap=ref ResourceLightH
Resource\ZZMI\MaterialMap=ref ResourceMaterialH
run=CommandList\ZZMI\SetTextures
drawindexed={count},0,0
"
            );
        }
        let link = |text: &str, expected: &str| {
            let mut data = text.as_bytes().to_vec();
            let audit = audit_for(&root, &[(path.clone(), data.clone())]).unwrap();
            let all = sections(&data);
            let model = Model::new(&root, &data, &all, &[]);
            let (edits, _) = hair(&model, &audit, expected)?;
            assert!(splice(&mut data, edits));
            String::from_utf8(data).ok()
        };
        let fixed = link(&text, &sha).unwrap();
        assert_eq!(fixed, text.replace("MaterialH.jpg", "lightm.jpg"));
        assert!(link(&fixed, &sha).is_none());
        assert!(link(&text, HAIR_MATERIAL).is_none());
        assert!(link(&text.replace("24033", "24030"), &sha).is_none());
        assert!(
            link(
                &(text.clone() + "[ResourceOther]\nfilename=LightM.jpg\n"),
                &sha
            )
            .is_none()
        );
        fake_texture(&root, "materialh.jpg")?;
        assert!(link(&text, &sha).is_none());
        Ok(())
    }

    #[test]
    fn move_slots_only_to_a_verified_sibling_draw() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let mut textures = String::from(
            r"[TextureOverrideNormaBodyA]
hash=773f390c
match_first_index=0
match_index_count=55002
handling=skip
ib=ResourceNormaBodyAIB
Resource\ZZMI\Diffuse=ref ResourceDiffuse
Resource\ZZMI\NormalMap=ref ResourceNormal
Resource\ZZMI\LightMap=ref ResourceLight
Resource\ZZMI\MaterialMap=ref ResourceMaterial
run=CommandList\ZZMI\SetTextures
[TextureOverrideFace]
hash=4fafb136
this=ResourceFace
",
        );
        for (name, ext) in [
            ("diffuse", "dds"),
            ("light", "jpg"),
            ("normal", "jpg"),
            ("material", "jpg"),
        ] {
            let file = format!("{name}.{ext}");
            fake_texture(&root, &file)?;
            textures += &format!("[Resource{name}]\nfilename={file}\n");
        }
        let mut mesh = String::from(
            "[TextureOverrideNormaBodyBlend]
hash=b10a84f3
handling=skip
vb0=ResourceNormaBodyPosition
vb2=ResourceNormaBodyBlend
draw=3,0
[TextureOverrideNormaBodyTexcoord]
hash=52235615
vb1=ResourceNormaBodyTexcoord
[TextureOverrideNormaBodyVertexLimitRaise]
hash=ab21b245
override_vertex_count=3
[TextureOverrideNormaBodyA]
hash=773f390c
match_first_index=0
match_index_count=55002
handling=skip
ib=ResourceNormaBodyAIB
drawindexed=3,0,0
if $of == 0
 drawindexed=3,0,0
endif
[ResourceNormaBodyAIB]
type=Buffer
format=DXGI_FORMAT_R32_UINT
filename=a.ib
",
        );
        for (name, stride) in [("position", 40), ("blend", 32), ("texcoord", 24)] {
            fs::write(root.join(format!("{name}.buf")), vec![0; stride * 3])?;
            mesh += &format!(
                "[ResourceNormaBody{name}]\ntype=Buffer\nstride={stride}\nfilename={name}.buf\n"
            );
        }
        fs::write(
            root.join("a.ib"),
            [0u32, 1, 2].map(u32::to_le_bytes).concat(),
        )?;
        let test = |a: &str, b: &str| {
            let mut files = vec![
                (root.join("01.ini"), a.as_bytes().to_vec()),
                (root.join("norma.ini"), b.as_bytes().to_vec()),
            ];
            for (p, s) in &files {
                fs::write(p, s).unwrap();
            }
            let audit = audit_for(&root, &files).unwrap();
            let mut actions = vec![vec![], vec![]];
            package(
                &mut files,
                &audit,
                &mut actions,
                &mut Report::default(),
                &[],
            )
            .then(|| {
                files
                    .into_iter()
                    .map(|(_, data)| String::from_utf8(data).unwrap())
                    .collect::<Vec<_>>()
            })
        };
        let fixed = test(&textures, &mesh).unwrap();
        assert!(fixed[0].contains("\n[TextureOverrideFace]"));
        assert!(!sections(fixed[0].as_bytes()).iter().any(|s| s.has("ib")));
        assert!(fixed[1].contains("SetTextures\ndrawindexed=3,0,0\nif $of == 0"));
        assert!(test(&fixed[0], &fixed[1]).is_none());
        assert!(test(&textures, &mesh.replace("55002", "55005")).is_none());
        assert!(
            test(
                &textures,
                &mesh.replace("ib=Resource", "if $enabled == 1\nib=Resource")
            )
            .is_none()
        );
        assert!(test(&textures, &mesh.replace("drawindexed=3", "drawindexed=6")).is_none());
        assert!(
            test(
                &textures,
                &(mesh.clone() + "[ResourceLight]\nfilename=other.jpg\n")
            )
            .is_none()
        );
        Ok(())
    }
    #[test]
    fn only_trim_missing_and_unused_alternates_with_live_base() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let path = root.join("x.ini");
        fake_texture(&root, "light.jpg")?;
        let text = "[TextureOverrideBase]\nhash=12345678\nthis=ResourceLight\n[ResourceLight]\nfilename=Light.jpg\n[ResourceLightH]\nfilename=LH.jpg\n";
        let run = |other: &str| {
            let mut audit = audit_for(
                &root,
                &[
                    (path.clone(), text.as_bytes().to_vec()),
                    (root.join("other.ini"), other.as_bytes().to_vec()),
                ],
            )
            .unwrap();
            placeholders::clean(&path, text.as_bytes(), &mut audit)
        };
        assert!(run("").is_some());
        assert!(run("[Test]\nthis=ResourceLightH").is_none());
        fake_texture(&root, "lh.jpg")?;
        assert!(run("").is_none());
        Ok(())
    }
}
