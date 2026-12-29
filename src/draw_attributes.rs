//! Prefer exact twins for damaged skin records. An estimate needs
//! independent surface evidence or a verified, geometry-specific recipe.
//! Healthy buffers get one sequential scan with bounded scratch space.
use super::*;
use std::io::Read;
#[path = "draw_seams.rs"]
mod seams;
#[path = "draw_surface.rs"]
mod surface;

const BLEND: usize = 32;
const POSITION: usize = 40;
const MAX_VERTICES: usize = 2_000_000;
const MAX_DEFECTS: usize = 256;
const MAX_TWINS: usize = 32;

fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().unwrap())
}

fn invalid(row: &[u8]) -> bool {
    row[..16]
        .chunks_exact(4)
        .any(|x| !f32::from_bits(word(x)).is_finite())
}

fn defects(mut reader: impl Read, count: usize) -> Option<Vec<usize>> {
    if count == 0 || count > MAX_VERTICES {
        return None;
    }
    let mut broken = vec![];
    let mut block = [0u8; BLEND * 1024];
    for start in (0..count).step_by(1024) {
        let rows = (count - start).min(1024);
        let chunk = &mut block[..rows * BLEND];
        reader.read_exact(chunk).ok()?;
        for (i, row) in chunk.chunks_exact(BLEND).enumerate() {
            if invalid(row) {
                broken.push(start + i);
                if broken.len() > MAX_DEFECTS {
                    return None;
                }
            }
        }
    }
    (!broken.is_empty() && reader.read(&mut [0]).ok()? == 0).then_some(broken)
}

pub(super) fn valid_twin(row: &[u8]) -> bool {
    let mut sum = 0.0;
    for i in 0..4 {
        let w = f32::from_bits(word(&row[i * 4..]));
        let index = word(&row[16 + i * 4..]);
        if !(0.0..=1.0).contains(&w) || index > 1024 || index == 669 {
            return false;
        }
        sum += w;
    }
    (0.999..=1.001).contains(&sum)
}

pub(super) fn valid_uv(mut uv: &[u8], layout: &str) -> bool {
    for f in layout.bytes() {
        let size = match f {
            b'C' | b'h' => 4,
            b'f' => 8,
            b'F' => 16,
            _ => return false,
        };
        let Some((part, tail)) = uv.split_at_checked(size) else {
            return false;
        };
        if f == b'h'
            && part
                .chunks_exact(2)
                .any(|c| u16::from_le_bytes([c[0], c[1]]) & 0x7c00 == 0x7c00)
        {
            return false;
        }
        if matches!(f, b'f' | b'F')
            && part
                .chunks_exact(4)
                .any(|c| !f32::from_bits(word(c)).is_finite())
        {
            return false;
        }
        uv = tail;
    }
    uv.is_empty()
}

fn row(bytes: &[u8], stride: usize, i: usize) -> &[u8] {
    &bytes[i * stride..(i + 1) * stride]
}

struct Twins {
    target: usize,
    donors: Vec<usize>,
}

// A position stream also includes normals and tangents. Hard edges split
// these values, so compare the first three floats (XYZ) byte for byte and
// require every coincident vertex to have identical texture attributes.
fn twins(bad: &[usize], positions: &[u8], blend: &[u8], uv: &[u8], layout: &str) -> Vec<Twins> {
    let stride = migrate::width(layout);
    let mut groups = HashMap::<&[u8], Twins>::new();
    for &target in bad {
        let xyz = &row(positions, POSITION, target)[..12];
        groups.insert(
            xyz,
            Twins {
                target,
                donors: vec![],
            },
        );
    }
    for (i, pos) in positions.chunks_exact(POSITION).enumerate() {
        if let Some(group) = groups.get_mut(&pos[..12])
            && i != group.target
            && group.donors.len() <= MAX_TWINS
        {
            group.donors.push(i);
        }
    }
    let mut proven = groups
        .into_values()
        .filter(|g| {
            if !(2..=MAX_TWINS).contains(&g.donors.len()) {
                return false;
            }
            let tex = row(uv, stride, g.target);
            let good = row(blend, BLEND, g.donors[0]);
            let old = row(blend, BLEND, g.target);
            if !valid_twin(good) || !valid_uv(tex, layout) || !invalid(old) {
                return false;
            }
            // Retain every intact weight/index pair in partially damaged rows.
            // An entirely non-finite row has no usable association with a joint.
            for i in 0..4 {
                let at = i * 4;
                if f32::from_bits(word(&old[at..])).is_finite()
                    && (old[at..at + 4] != good[at..at + 4]
                        || old[16 + at..20 + at] != good[16 + at..20 + at])
                {
                    return false;
                }
            }
            g.donors
                .iter()
                .all(|&j| row(uv, stride, j) == tex && row(blend, BLEND, j) == good)
        })
        .collect::<Vec<_>>();
    proven.sort_by_key(|g| g.target);
    proven
}

fn has_area(pos: &[u8], ids: [usize; 3]) -> bool {
    let [a, b, c] = ids.map(|i| {
        let p = row(pos, POSITION, i);
        [0, 4, 8].map(|off| f32::from_bits(word(&p[off..])) as f64)
    });
    let side = |v: [f64; 3]| [v[0] - a[0], v[1] - a[1], v[2] - a[2]];
    let [x, y, z] = side(b);
    let [l, m, n] = side(c);
    let sq = (y * n - z * m).powi(2) + (z * l - x * n).powi(2) + (x * m - y * l).powi(2);
    sq.is_finite() && sq > 1e-20
}

struct Repair {
    edit: Option<(Range<usize>, String)>,
    path: PathBuf,
    bytes: Vec<u8>,
    note: String,
}

impl<'a> Model<'a> {
    fn staged_attribute(&self, s: &Section) -> Option<&'a (PathBuf, Vec<u8>)> {
        self.staged.iter().find(|(f, _)| {
            f.parent() == Some(self.dir)
                && f.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case(s.value("filename")))
        })
    }

    fn attribute_input(&self, s: &Section) -> Option<Box<dyn Read + 'a>> {
        if let Some((_, bytes)) = self.staged_attribute(s) {
            return Some(Box::new(bytes.as_slice()));
        }
        Some(Box::new(fs::File::open(local(self.dir, s)?).ok()?))
    }

    fn attribute_bytes(&self, s: &Section, size: usize) -> Option<Vec<u8>> {
        let mut reader = self.attribute_input(s)?;
        let mut bytes = vec![0; size];
        reader.read_exact(&mut bytes).ok()?;
        (reader.read(&mut [0]).ok()? == 0).then_some(bytes)
    }

    // Treat only complete, unconditionally drawn triangle lists as evidence.
    // The target and at least two agreeing twins must occur in this same part.
    fn used_twins(
        &self,
        part: &Part,
        common: Option<&Section>,
        pos: &[u8],
        wanted: &HashSet<usize>,
    ) -> Option<HashSet<usize>> {
        self.plain(part.hook)?;
        self.plain(part.body)?;
        if common.is_none()
            && part.hook.value("handling") != "skip"
            && part.body.value("handling") != "skip"
        {
            return None;
        }
        if part.body.fields.iter().any(|(k, v, _)| {
            k == "run" && v != "commandlistskintexture" && v != r"commandlist\zzmi\settextures"
        }) {
            return None;
        }
        if !part.inherited && part.body.one("drawindexed")?.1.start < part.body.one("ib")?.1.end {
            return None;
        }
        let commands = if part.inherited { common? } else { part.body };
        let ib = self.get(part.body.value("ib"))?;
        self.plain(ib)?;
        let width = mesh::index_width(ib)?;
        let bytes = if let Some((_, b)) = self.staged_attribute(ib) {
            std::borrow::Cow::Borrowed(b.as_slice())
        } else {
            let path = legacy::asset(self.dir, ib, ".ib")?;
            let mut file = fs::File::open(path).ok()?.take(32_000_001);
            let mut b = vec![];
            file.read_to_end(&mut b).ok()?;
            std::borrow::Cow::Owned(b)
        };
        if bytes.is_empty() || bytes.len() > 32_000_000 || bytes.len() % (3 * width) != 0 {
            return None;
        }
        let draw = commands.value("drawindexed").replace([' ', '\t'], "");
        if draw != "auto" && draw != format!("{},0,0", bytes.len() / width) {
            return None;
        }
        let mut used = HashSet::new();
        for tri in bytes.chunks_exact(3 * width) {
            let ids = [0, width, 2 * width].map(|j| {
                if width == 4 {
                    word(&tri[j..]) as usize
                } else {
                    u16::from_le_bytes([tri[j], tri[j + 1]]) as usize
                }
            });
            if ids.iter().any(|&i| i >= pos.len() / POSITION) {
                return None;
            }
            if ids.iter().any(|i| wanted.contains(i)) && has_area(pos, ids) {
                used.extend(ids.into_iter().filter(|i| wanted.contains(i)));
            }
        }
        Some(used)
    }

    fn repair_attributes(&self, p: &Profile, seen: &mut HashSet<usize>) -> Option<Repair> {
        let (skin_stride, layout) = p.layout()?;
        if skin_stride != BLEND {
            return None;
        }
        let hook = self.single(p.blend).or_else(|| self.single(p.position))?;
        let body = self.resolve(hook, "draw")?;
        if body.value("handling") != "skip" && hook.value("handling") != "skip" {
            return None;
        }
        let skin = self.get(one_value(body, "vb2")?)?;
        let name = skin.name.as_str();
        let n = self.stream(name, &[BLEND])?;
        if n > MAX_VERTICES || draw_count(body.value("draw"))? != n || !seen.insert(skin.start) {
            return None;
        }
        let bad = defects(self.attribute_input(skin)?, n)?;
        // A shared command can serve multiple detail levels but a resource
        // also bound by another command could represent a different outfit.
        if self.all.iter().any(|s| {
            s.fields.iter().any(|(k, v, _)| {
                k == name
                    || ((v == name || v.split_ascii_whitespace().any(|t| t == name))
                        && (s.start != body.start || k != "vb2"))
            })
        }) {
            return None;
        }
        self.plain(skin)?;
        if skin.value("type") != "buffer" || skin.fields.len() != 3 {
            return None;
        }
        let position = self.get(body.value("vb0"))?;
        let uv = self.single(p.uv)?;
        self.plain(uv)?;
        let tex = self.get(uv.value("vb1"))?;
        for input in [position, tex] {
            self.plain(input)?;
            if input.value("type") != "buffer" || input.fields.len() != 3 {
                return None;
            }
        }
        let stem = name.strip_suffix("blend")?;
        if position.name.strip_suffix("position")? != stem
            || tex.name.strip_suffix("texcoord")? != stem
        {
            return None;
        }
        let stride = migrate::width(layout);
        if stride == 0
            || stride > 64
            || self.stream(&tex.name, &[stride])? != n
            || self.stream(&position.name, &[POSITION])? != n
        {
            return None;
        }
        if body.has("vb1") && one_value(body, "vb1")? != tex.name {
            return None;
        }
        let mut blend = self.attribute_bytes(skin, n * BLEND)?;
        let pos = self.attribute_bytes(position, n * POSITION)?;
        let uv_bytes = self.attribute_bytes(tex, n * stride)?;
        let groups = twins(&bad, &pos, &blend, &uv_bytes, layout);
        let draws = self.draws(p)?;
        if !draws.complete || draws.high + 1 != n {
            return None;
        }
        let wanted = groups
            .iter()
            .flat_map(|g| std::iter::once(g.target).chain(g.donors.iter().copied()))
            .collect();
        let mut repaired = Vec::new();
        for part in &draws.parts {
            let Some(used) = self.used_twins(part, draws.common, &pos, &wanted) else {
                continue;
            };
            for g in &groups {
                if !used.contains(&g.target) || !invalid(row(&blend, BLEND, g.target)) {
                    continue;
                }
                let mut visible = g.donors.iter().copied().filter(|i| used.contains(i));
                let (Some(a), Some(b)) = (visible.next(), visible.next()) else {
                    continue;
                };
                blend.copy_within(a * BLEND..(a + 1) * BLEND, g.target * BLEND);
                repaired.push((g.target, a, b));
            }
        }
        let note = if let Some(&(target, a, b)) = repaired.first() {
            let count = repaired.len();
            let unit = if count == 1 { "vertex" } else { "vertices" };
            format!(
                "Change   {} · replaced non-finite skin weights for {count} {unit} in a private buffer · vertex {target} matched vertices {a} and {b}",
                p.label
            )
        } else {
            if !groups.is_empty()
                || !bad
                    .iter()
                    .all(|i| valid_uv(row(&uv_bytes, stride, *i), layout))
            {
                return None;
            }
            if let Some(faces) = self.fill_seams(&draws, &pos, &mut blend, &bad) {
                format!(
                    "Change   {} · reconstructed missing skin weights on {} vertices across {faces} triangles · estimates from connected vertices with matching joints nearby · original buffer preserved",
                    p.label,
                    bad.len()
                )
            } else {
                self.restore_surface(p, &draws, &pos, &mut blend, &uv_bytes, &bad)?
            }
        };
        let (path, edit) = if let Some((path, _)) = self.staged_attribute(skin) {
            if self.all.iter().any(|other| {
                other.start != skin.start && other.value("filename") == skin.value("filename")
            }) {
                return None;
            }
            (path.clone(), None)
        } else {
            let file = tempfile::Builder::new()
                .prefix("modstation-blend-")
                .suffix(".buf")
                .tempfile_in(self.dir)
                .ok()?;
            let name = file.path().file_name()?.to_str()?.to_owned();
            let path = file.path().to_owned();
            (path, Some((skin.one("filename")?.1, name)))
        };
        Some(Repair {
            edit,
            path,
            bytes: blend,
            note,
        })
    }
}

pub(crate) fn apply(path: &Path, data: &mut Vec<u8>, job: &mut Backup, report: &mut Report) {
    let Some(dir) = path.parent() else { return };
    let all = sections(data);
    let model = Model::new(dir, data, &all, &job.created);
    let mut seen = HashSet::new();
    let mut patches = vec![];
    let mut edits = vec![];
    for p in PROFILES.iter() {
        if !model.by_hash.contains_key(p.ib)
            || !model.by_hash.contains_key(p.uv)
            || model.single(p.output).is_none()
        {
            continue;
        }
        let Some(mut repair) = model.repair_attributes(p, &mut seen) else {
            continue;
        };
        if let Some(edit) = repair.edit.take() {
            edits.push(edit)
        }
        patches.push(repair);
    }
    if patches.is_empty() || !splice(data, edits) {
        return;
    }
    for r in patches {
        if let Some((_, buf)) = job.created.iter_mut().find(|(p, _)| p == &r.path) {
            *buf = r.bytes;
        } else {
            job.created.push((r.path, r.bytes));
        }
        report.lines.push(r.note);
        report.fixes += 1;
        report.draw_fixes += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const INI: &str = r#"[TextureOverrideHairBlend]
hash = d88fa0aa
handling = skip
vb2 = ResourceHairBlend
if DRAW_TYPE == 1
vb0 = ResourceHairPosition
draw = 5,0
endif
[TextureOverrideHairTexcoord]
hash = 22a08e39
vb1 = ResourceHairTexcoord
[TextureOverrideHairVertexLimitRaise]
hash = bd669b85
override_vertex_count = 5
override_byte_stride = 96
[TextureOverrideHairIB]
hash = 542b8aa9
handling = skip
drawindexed = auto
[TextureOverrideHairA]
hash = 542b8aa9
match_first_index = 0
run = CommandListSkinTexture
ib = ResourceHairAIB
[CommandListSkinTexture]
checktextureoverride = ps-t3
[ResourceHairPosition]
type = Buffer
stride = 40
filename = p.buf
[ResourceHairTexcoord]
type = Buffer
stride = 24
filename = t.buf
[ResourceHairBlend]
type = Buffer
stride = 32
filename = b.buf
[ResourceHairAIB]
type = Buffer
format = DXGI_FORMAT_R32_UINT
filename = a.ib
"#;

    fn fixture() -> Result<(tempfile::TempDir, PathBuf, Vec<u8>, Vec<u8>)> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("mod");
        fs::create_dir(&root)?;
        let root = root.canonicalize()?;
        let mut positions = vec![];
        for [x, y, t] in [
            [1f32, 1., 1.],
            [1., 1., -1.],
            [1., 1., 0.],
            [0., 1., 0.],
            [1., 0., 0.],
        ] {
            positions.extend(
                [x, y, 0., t, 0., 0., 0., 0., 0., 0.]
                    .into_iter()
                    .flat_map(f32::to_le_bytes),
            );
        }
        let mut good = [0.52f32, 0.48, 0., 0.]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        good.extend([0u32, 1, 3, 4].into_iter().flat_map(u32::to_le_bytes));
        let expected = good.repeat(5);
        let mut bad = expected.clone();
        bad[..16].copy_from_slice(&f32::NAN.to_le_bytes().repeat(4));
        for (i, k) in [3u32, 4, 10, 2].into_iter().enumerate() {
            bad[16 + i * 4..20 + i * 4].copy_from_slice(&k.to_le_bytes());
        }
        fs::write(root.join("p.buf"), positions)?;
        fs::write(root.join("b.buf"), &bad)?;
        fs::write(root.join("t.buf"), [0; 24 * 5])?;
        fs::write(
            root.join("a.ib"),
            [0u32, 3, 4, 1, 3, 4, 2, 3, 4]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>(),
        )?;
        fs::write(root.join("mod.ini"), INI)?;
        Ok((temp, root, bad, expected))
    }

    #[test]
    fn exact_twins_restore_weights_and_indices_in_a_private_buffer() -> Result<()> {
        let (temp, root, bad, expected) = fixture()?;
        let history = temp.path().join("history");
        let run = |undo| execute(&root, &history, undo, |_, _| {});
        let first = run(false);
        assert!(first.draw_fixes > 0, "{:?}", first.lines);
        let ini = fs::read(root.join("mod.ini"))?;
        let all = sections(&ini);
        let skin = all.iter().find(|s| s.name == "resourcehairblend").unwrap();
        let name = std::str::from_utf8(&ini[skin.one("filename").unwrap().1])?;
        assert!(name.starts_with("modstation-blend-"));
        assert_eq!(fs::read(root.join(name))?, expected);
        assert_eq!(fs::read(root.join("b.buf"))?, bad);
        let second = run(false);
        assert_eq!(second.fixes, 0, "{:?}", second.lines);
        assert_eq!(fs::read(root.join("mod.ini"))?, ini);
        assert_eq!(run(true).fixes, 1);
        assert_eq!(fs::read_to_string(root.join("mod.ini"))?, INI);
        assert_eq!(fs::read(root.join("b.buf"))?, bad);
        assert!(!root.join(name).exists());
        Ok(())
    }

    #[test]
    fn staged_repair_does_not_create_an_orphan_copy() -> Result<()> {
        let (_temp, root, bad, expected) = fixture()?;
        let dst = root.join("modstation-blend-previous.buf");
        let mut job = Backup {
            edits: vec![],
            created: vec![(dst.clone(), bad)],
        };
        let ini = INI.replace("b.buf", "modstation-blend-previous.buf");
        let mut data = ini.as_bytes().to_vec();
        let mut report = Report::default();
        for _ in 0..2 {
            apply(&root.join("mod.ini"), &mut data, &mut job, &mut report);
        }
        assert_eq!(data, ini.as_bytes());
        assert_eq!(job.created, [(dst, expected)]);
        assert_eq!(report.fixes, 1);
        Ok(())
    }

    #[test]
    fn never_fill_hidden_inconsistent_or_unproven_vertices() -> Result<()> {
        let (_temp, root, bad, expected) = fixture()?;
        let untouched = |ini: &str| {
            let mut job = Backup {
                edits: vec![],
                created: vec![],
            };
            let mut data = ini.as_bytes().to_vec();
            let mut report = Report::default();
            apply(&root.join("mod.ini"), &mut data, &mut job, &mut report);
            assert!(job.created.is_empty());
            assert_eq!(data, ini.as_bytes());
            assert_eq!((report.fixes, report.issues), (0, 0));
        };
        untouched(&INI.replace("drawindexed = auto", "drawindexed = 3, 0, 0"));
        untouched(&INI.replace("22a08e39", "01234567"));
        untouched(&INI.replace("filename = p.buf", "filename = p.buf\noffset = 40"));
        untouched(&INI.replace("drawindexed = auto", "").replace(
            "ib = ResourceHairAIB",
            "drawindexed = auto\nib = ResourceHairAIB",
        ));
        untouched(&INI.replace("ib = ResourceHairAIB", "ib = null"));
        untouched(&format!(
            "{INI}[CommandListOther]\nvb2 = ResourceHairBlend\n"
        ));
        // Unchanged finite records, a mismatched twin joint, conflicting
        // intact components and unsupported indices must all be preserved.
        fs::write(root.join("b.buf"), &expected)?;
        untouched(INI);
        for (off, bits) in [
            (BLEND + 16, 2u32),
            (0, 1.0_f32.to_bits()),
            (BLEND, f32::NAN.to_bits()),
        ] {
            let mut modified = bad.clone();
            modified[off..off + 4].copy_from_slice(&bits.to_le_bytes());
            fs::write(root.join("b.buf"), modified)?;
            untouched(INI);
        }
        let mut invalid = bad.clone();
        for j in [1, 2] {
            invalid[j * BLEND + 16..j * BLEND + 20].copy_from_slice(&669u32.to_le_bytes())
        }
        fs::write(root.join("b.buf"), invalid)?;
        untouched(INI);
        fs::write(root.join("b.buf"), bad)?;
        let mut seam = [0u8; 120];
        seam[24 + 4] = 1;
        fs::write(root.join("t.buf"), seam)?;
        untouched(INI);
        fs::write(root.join("t.buf"), [0; 120])?;
        // The target or one donor is visible only in a degenerate triangle.
        for point in [0, 1] {
            let mut ids = [0u32, 3, 4, 1, 3, 4, 2, 3, 4];
            ids[point * 3 + 1] = 4;
            fs::write(
                root.join("a.ib"),
                ids.into_iter()
                    .flat_map(u32::to_le_bytes)
                    .collect::<Vec<_>>(),
            )?;
            untouched(INI);
        }
        Ok(())
    }

    #[test]
    fn bounded_scan_checks_short_reads_and_last_record() {
        let mut bytes = vec![0u8; 1025 * BLEND];
        bytes[1024 * BLEND + 12..1024 * BLEND + 16].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert_eq!(defects(bytes.as_slice(), 1025), Some(vec![1024]));
        assert!(defects(bytes.as_slice(), 1024).is_none());
        assert!(defects(bytes.as_slice(), 1026).is_none());
        assert!(defects(bytes.as_slice(), MAX_VERTICES + 1).is_none());
    }
}
