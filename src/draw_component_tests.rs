use super::*;
use sha2::{Digest, Sha256};

// Interleave a known three-point stock region and twelve custom vertices.
// All coordinates, indices, influences and test mappings are synthetic.
fn fixture(width: usize) -> (Rule, [Vec<u8>; 4]) {
    let mut anchors = BTreeMap::new();
    let mut native = Vec::<[u8; 12]>::new();
    let mut data: [Vec<u8>; 4] = Default::default();
    let mut idx = 0u32;
    let mut custom = Vec::new();
    for i in 0..15u32 {
        let mut pos = [0u8; 40];
        pos[..4].copy_from_slice(&(i as f32).to_le_bytes());
        data[0].extend_from_slice(&pos);
        let mut tex = [i as u8; 20];
        tex[2] = 12;
        data[2].extend_from_slice(&tex);
        let (w, j) = if [1, 6, 13].contains(&i) {
            native.push(pos[..12].try_into().unwrap());
            ([1.0, 0., 0., 0.], [99u32, 0, 0, 0])
        } else {
            custom.push(i);
            let a = 6000 + idx as u16 * 100;
            let key = [a, 10000 - a, 0, 0].map(u16::to_le_bytes).concat();
            let tag = format!("{:x}", Sha256::digest(key));
            anchors.insert(tag[..16].to_owned(), idx % 2);
            let mut ids = [idx % 2, 2, 99, 0];
            let mut weights = [a as f32 / 10000., (10000 - a) as f32 / 10000., 0., 0.];
            if idx % 3 == 0 {
                weights.swap(0, 1);
                ids.swap(0, 1);
            }
            idx += 1;
            (weights, ids)
        };
        data[1].extend(w.map(f32::to_le_bytes).concat());
        data[1].extend(j.map(u32::to_le_bytes).concat());
    }
    native.sort_unstable();
    for i in custom
        .into_iter()
        .chain([1, 6, 13].into_iter().cycle().take(14313))
    {
        data[3].extend_from_slice(&i.to_le_bytes()[..width]);
    }
    let rule = serde_json::from_value(serde_json::json!({
        "source":"synthetic","target":"Belle Legs","target_uv":"e317bb99",
        "indices":34923,"joint_map":[1,0,2],"color":[12,0],"anchors":anchors,
        "native_count":3,"native_digest":format!("{:x}",Sha256::digest(native.as_flattened()))
    }))
    .unwrap();
    (rule, data)
}

#[test]
fn separates_interleaved_stock_and_reindexes_both_index_formats() {
    for width in [2, 4] {
        let (rule, data) = fixture(width);
        let fixed = geometry::convert(&rule, &data, width, 15, 20, false).unwrap();
        assert_eq!((fixed.count, fixed.native, fixed.changes), (12, 14313, 12));
        let [pos, blend, uv, ib] = fixed.data;
        for (i, j) in (0..15).filter(|x| ![1, 6, 13].contains(x)).enumerate() {
            assert_eq!(pos[i * 40..i * 40 + 40], data[0][j * 40..j * 40 + 40]);
            let old = &data[1][j * 32..j * 32 + 32];
            let new = &blend[i * 32..i * 32 + 32];
            assert_eq!(new[..16], old[..16]);
            let mut ids = [1 - (i % 2) as u32, 2, 0, 0];
            if i % 3 == 0 {
                ids.swap(0, 1);
            }
            assert_eq!(new[16..], ids.map(u32::to_le_bytes).concat());
            assert_eq!(uv[i * 20], j as u8);
            assert_eq!(uv[i * 20 + 2], 0);
            assert_eq!(
                ib[i * width..(i + 1) * width],
                (i as u32).to_le_bytes()[..width]
            );
        }
        assert_eq!(ib.len(), 12 * width);
        let current = [pos, blend, uv, ib];
        assert!(geometry::convert(&rule, &current, width, 12, 20, false).is_none());
    }
}

#[test]
fn does_not_guess_the_split_or_discard_custom_head_geometry() {
    let (rule, seed) = fixture(4);
    for failure in 0..8 {
        let mut wrong = seed.clone();
        match failure {
            0 => wrong[0][40] ^= 1,
            1 => wrong[1][16..20].copy_from_slice(&5u32.to_le_bytes()),
            2 => wrong[3][..4].copy_from_slice(&1u32.to_le_bytes()),
            3 => wrong[3][..4].copy_from_slice(&9999u32.to_le_bytes()),
            4 => wrong[3][..4].copy_from_slice(&2u32.to_le_bytes()),
            5 => wrong[1][0..4].copy_from_slice(&f32::NAN.to_le_bytes()),
            6 => wrong[1][20..24].copy_from_slice(&1u32.to_le_bytes()),
            _ => {
                wrong[2].pop();
            }
        }
        assert!(
            geometry::convert(&rule, &wrong, 4, 15, 20, false).is_none(),
            "case {failure}"
        );
    }
}

const SOURCE: &str = "[TextureOverrideDemoPosition]
hash=a9673001
handling=skip
vb0=ResourceP
vb2=ResourceB
draw=15,0
[TextureOverrideDemoTexcoord]
hash=11e38ebb
vb1=ResourceT
[TextureOverrideDemoVertexLimitRaise]
hash=142ddbbc
override_vertex_count=15
override_byte_stride=92
[TextureOverrideDemoIB]
hash=bea4a483
handling=skip
drawindexed=auto
[TextureOverrideDemoA]
hash=bea4a483
match_first_index=0
ib=ResourceA
[ResourceP]
type=Buffer
stride=40
filename=p.buf
[ResourceB]
type=Buffer
stride=32
filename=b.buf
[ResourceT]
type=Buffer
stride=20
filename=t.buf
[ResourceA]
type=Buffer
format=DXGI_FORMAT_R32_UINT
filename=a.ib
";

#[test]
fn only_redirects_verified_legacy_or_previously_relabelled_skins() -> Result<()> {
    let (rule, data) = fixture(4);
    let temp = tempfile::tempdir()?;
    let dir = temp.path().canonicalize()?;
    let names = ["p.buf", "b.buf", "t.buf", "a.ib"];
    for (name, bytes) in names.iter().zip(&data) {
        fs::write(dir.join(name), bytes)?;
    }
    let rev = migrate::HISTORY
        .iter()
        .find(|r| r.then.uv == "11e38ebb")
        .unwrap();
    let target = PROFILES.iter().find(|p| p.label == rule.target).unwrap();
    let saved=SOURCE.replace("drawindexed=auto\n","")
        .replace("DemoA]","DemoHead]")
        .replace("ib=ResourceA\n","Resource_Bak_IB0=ref ib\nib=ResourceA\nps-t3=ResourceMap\ndrawindexed=auto\nib=Resource_Bak_IB0\n[Resource_Bak_IB0]\n[ResourceMap]\nfilename=image.dds\n[TextureOverrideDemoBlend]\nhash=cc32660c\n");
    fs::write(dir.join("image.dds"), b"DDS ")?;
    for invalid in [
        saved.replace("drawindexed=auto", "drawindexed=3,0,0"),
        saved.replace("ref ib", "ref vb0"),
        saved.replace("ps-t3", "ps-t22"),
        saved.replace("hash=cc32660c", "hash=cc32660c\nvb2=ResourceB"),
    ] {
        let all = sections(invalid.as_bytes());
        assert!(
            Model::new(&dir, invalid.as_bytes(), &all, &[])
                .component_plan(rev, &rule, target)
                .is_none()
        );
    }
    let renamed = SOURCE
        .replace(rev.then.ib, rev.now.ib)
        .replace(rev.then.uv, rev.now.uv)
        .replace(rev.then.position, rev.now.position)
        .replace(rev.then.output, rev.now.output);
    for (input, expected) in [
        (SOURCE, (true, false)),
        (&renamed, (false, true)),
        (&saved, (true, false)),
    ] {
        let all = sections(input.as_bytes());
        let m = Model::new(&dir, input.as_bytes(), &all, &[]);
        assert_eq!(candidates(&m, rev), expected);
        let job = m
            .component_plan(rev, &rule, target)
            .expect("a proven split");
        let mut ini = input.as_bytes().to_vec();
        assert!(splice(&mut ini, job.lines));
        if input == saved {
            assert!(
                String::from_utf8_lossy(&ini).contains("Resource\\ZZMI\\Diffuse = ref resourcemap")
            );
        }
        let new = sections(&ini);
        let after = Model::new(&dir, &ini, &new, &job.files);
        assert_eq!(candidates(&after, rev), (false, false));
        assert_eq!(after.single(target.blend).unwrap().value("draw"), "12, 0");
        assert_eq!(
            after.single(target.ib).unwrap().value("match_index_count"),
            "20610"
        );
        assert_eq!(
            after
                .single(target.output)
                .unwrap()
                .value("override_vertex_count"),
            "12"
        );
        assert_eq!(job.files.len(), 4);
        for (name, bytes) in names.iter().zip(&data) {
            assert_eq!(fs::read(dir.join(name))?, *bytes);
        }
        assert!(job.files.iter().all(|(p, _)| !p.exists()));
    }
    for other in [
        "[TextureOverrideExisting]\nhash=e6afd8d1\n",
        "[CommandListOther]\nvb2=ResourceB\n",
    ] {
        let text = format!("{SOURCE}{other}");
        let all = sections(text.as_bytes());
        let m = Model::new(&dir, text.as_bytes(), &all, &[]);
        assert!(m.component_plan(rev, &rule, target).is_none());
    }
    Ok(())
}
