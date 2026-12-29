//! The companion export in GB 608163 has no current importer profile.
//! Never infer its break from byte length alone. Require a consistent
//! three-state schedule on both other detail levels, two disjoint visible
//! meshes, and a final marker made from three exclusive coincident points.
use super::*;

// Blend, UV, output and IB. These identify the observed companion, not
// the avatar itself. Its alternate skin has a different set of hooks.
const FAMILY: [[&str; 4]; 3] = [
    ["085ab253", "a5097f50", "1a6468e1", "e72984d1"],
    ["ba80c02b", "f95d8b57", "39b6000b", "81bca595"],
    ["4f4b736c", "c28c79f9", "cb351492", "afb0a890"],
];

struct Level {
    requested: usize,
    requested_second: usize,
    vertices: [usize; 2],
    indices: [usize; 2],
    ranges: [Range<usize>; 4],
}

impl Level {
    fn count(&self) -> usize {
        self.vertices[0] + self.vertices[1] + 3
    }
    fn marker(&self) -> usize {
        self.indices[0] + self.indices[1]
    }
    fn correct(&self) -> bool {
        self.count() == self.requested && self.indices[1] == self.requested_second
    }
    fn finer_than(&self, next: &Level) -> bool {
        (0..2).all(|i| self.vertices[i] > next.vertices[i] && self.indices[i] > next.indices[i])
    }
}

fn float(row: &[u8], i: usize) -> Option<f32> {
    let f = f32::from_le_bytes(row.get(i * 4..i * 4 + 4)?.try_into().ok()?);
    f.is_finite().then_some(f)
}

fn index(row: &[u8], i: usize) -> Option<usize> {
    Some(u32::from_le_bytes(row.get(i * 4..i * 4 + 4)?.try_into().ok()?) as usize)
}

fn nondegenerate([a, b, c]: [[f64; 3]; 3]) -> bool {
    (0..3).any(|i| {
        let j = (i + 1) % 3;
        (b[i] - a[i]) * (c[j] - a[j]) != (b[j] - a[j]) * (c[i] - a[i])
    })
}

// Return the exclusive upper bound only when the triangles cover every
// vertex in [start,end), with no holes and no reference to the marker.
fn visible(points: &[[f64; 3]], triangles: &[u8], start: usize) -> Option<usize> {
    if triangles.is_empty() || triangles.len() % 12 != 0 {
        return None;
    }
    let mut used = vec![false; points.len()];
    let mut end = start;
    for row in triangles.chunks_exact(12) {
        let mut tri = [[0.0; 3]; 3];
        for (i, p) in tri.iter_mut().enumerate() {
            let id = index(row, i)?;
            if id < start {
                return None;
            }
            *p = *points.get(id)?;
            used[id] = true;
            end = end.max(id + 1);
        }
        if !nondegenerate(tri) {
            return None;
        }
    }
    used.get(start..end)?.iter().all(|v| *v).then_some(end)
}

fn geometry(positions: &[u8], blend: &[u8], indices: &[u8], split: usize) -> Option<[usize; 2]> {
    let mut points = Vec::with_capacity(positions.len() / 40);
    for row in positions.chunks_exact(40) {
        points.push([
            float(row, 0)? as f64,
            float(row, 1)? as f64,
            float(row, 2)? as f64,
        ]);
    }
    for row in blend.chunks_exact(32) {
        let mut sum = 0.0;
        for i in 0..4 {
            let w = float(row, i)?;
            if !(0.0..=1.0).contains(&w) || w > 0.0 && index(row, i + 4)? > 1024 {
                return None;
            }
            sum += w;
        }
        if !(0.99..=1.01).contains(&sum) {
            return None;
        }
    }
    let marker = points.len().checked_sub(3)?;
    let (main, last) = points.split_at(marker);
    let at = indices.len().checked_sub(12)?;
    let tail = &indices[at..];
    if main.contains(&last[0])
        || !(0..3).all(|i| index(tail, i) == Some(marker + i) && last[i] == last[0])
    {
        return None;
    }
    let boundary = split.checked_mul(4)?;
    let first = visible(main, indices.get(..boundary)?, 0)?;
    let end = visible(main, indices.get(boundary..at)?, first)?;
    (end == marker).then_some([first, end - first])
}

impl Model<'_> {
    fn lod_asset(&self, audit: &Audit, stem: &str, suffix: &str, stride: usize) -> Option<PathBuf> {
        let name = format!("resource{stem}{suffix}");
        let s = self.get(&name)?;
        self.plain(s)?;
        if s.fields.len() != 3
            || s.value("type") != "buffer"
            || audit.bindings.get(&name) != Some(&1)
            || audit.resource_refs.get(&name) != Some(&1)
        {
            return None;
        }
        let (file, ext) = if stride == 0 {
            if mesh::index_width(s)? != 4 {
                return None;
            }
            (format!("{stem}a.ib"), ".ib")
        } else {
            if numeric(s.value("stride"))? != stride {
                return None;
            }
            (format!("{stem}{suffix}.buf"), ".buf")
        };
        if s.value("filename") != file
            || self
                .all
                .iter()
                .filter(|x| x.value("filename") == file)
                .count()
                != 1
        {
            return None;
        }
        legacy::asset(self.dir, s, ext)
    }

    fn detail_level(&self, level: usize, audit: &Audit) -> Option<Level> {
        let [skin_hash, tex_hash, output_hash, ib_hash] = *FAMILY.get(level)?;
        let stem = format!("defaultlod{level}base");
        let name = format!("textureoverride{stem}");
        let skin = self.single(skin_hash)?;
        let uv = self.single(tex_hash)?;
        let limit = self.single(output_hash)?;
        let blanket = self.get(&format!("{name}ib"))?;
        let body = self.get(&format!("{name}a"))?;
        if skin.name != format!("{name}blend")
            || uv.name != format!("{name}texcoord")
            || limit.name != format!("{name}vertexlimitraise")
            || self.by_hash.get(ib_hash)?.len() != 2
            || body.value("hash") != ib_hash
            || blanket.value("hash") != ib_hash
        {
            return None;
        }
        let requested = draw_count(skin.value("draw"))?;
        if !(9..=250_000).contains(&requested) {
            return None;
        }
        exact(
            self,
            skin,
            &format!(
                "hash={skin_hash} handling=skip vb2=resource{stem}blend ifdraw_type==1 vb0=resource{stem}position draw={requested},0 endif"
            ),
        )?;
        exact(
            self,
            uv,
            &format!("hash={tex_hash} $active=1 vb1=resource{stem}texcoord"),
        )?;
        exact(
            self,
            limit,
            &format!(
                "hash={output_hash} override_vertex_count={requested} override_byte_stride=40"
            ),
        )?;
        exact(self, blanket, &format!("hash={ib_hash} handling=skip"))?;
        let mut calls = body.fields.iter().filter(|x| x.0 == "drawindexed");
        let first = calls.next()?;
        let second = calls.next()?;
        let third = calls.next()?;
        if calls.next().is_some() {
            return None;
        }
        let count =
            |s: &str| numeric(s.split_once(',')?.0.trim()).filter(|n| *n >= 3 && n % 3 == 0);
        let split = count(&first.1)?;
        let requested_second = count(&second.1)?;
        let old_marker = split.checked_add(requested_second)?;
        exact(
            self,
            body,
            &format!(
                r"hash={ib_hash} match_first_index=0 ib=resource{stem}aib
            resource\zzmi\diffuse=refresourcedefaultbaseadiffuse
            resource\zzmi\normalmap=refresourcedefaultbaseanormalmap run=commandlist\zzmi\settextures
            if$state==0 drawindexed={split},0,0 endif
            if$state==1 drawindexed={requested_second},{split},0 endif
            if$state==2 drawindexed=3,{old_marker},0 endif"
            ),
        )?;

        let pos = self.lod_asset(audit, &stem, "position", 40)?;
        let blend = self.lod_asset(audit, &stem, "blend", 32)?;
        let tex = self.lod_asset(audit, &stem, "texcoord", 20)?;
        let ib = self.lod_asset(audit, &stem, "aib", 0)?;
        let bytes = pos.metadata().ok()?.len();
        let size = ib.metadata().ok()?.len();
        let n = bytes / 40;
        if bytes % 40 != 0
            || !(9..=250_000).contains(&n)
            || blend.metadata().ok()?.len() != n * 32
            || tex.metadata().ok()?.len() != n * 20
            || size % 12 != 0
            || size > 8_000_000
        {
            return None;
        }
        let actual_second = (size as usize / 4).checked_sub(split + 3)?;
        let pos = fs::read(pos).ok()?;
        let blend = fs::read(blend).ok()?;
        let ib = fs::read(ib).ok()?;
        if pos.len() != bytes as usize
            || blend.len() != n as usize * 32
            || ib.len() != size as usize
        {
            return None;
        }
        let vertices = geometry(&pos, &blend, &ib, split)?;
        Some(Level {
            requested,
            requested_second,
            vertices,
            indices: [split, actual_second],
            ranges: [
                skin.one("draw")?.1,
                limit.one("override_vertex_count")?.1,
                second.2.clone(),
                third.2.clone(),
            ],
        })
    }

    pub(super) fn companion_lod(&self, audit: &Audit) -> Option<(Edits, String)> {
        if !self.by_hash.contains_key(FAMILY[2][3]) {
            return None;
        }
        let key = self.get("keystate")?;
        self.plain(key)?;
        if key.value("type") != "cycle"
            || key.value("$state").replace([' ', '\t'], "") != "0,1,2"
            || self.all.iter().filter(|s| s.has("$state")).count() != 1
        {
            return None;
        }
        let low = self.detail_level(2, audit)?;
        if low.requested <= low.count() || low.requested_second <= low.indices[1] {
            return None;
        }
        let high = self.detail_level(0, audit)?;
        let middle = self.detail_level(1, audit)?;
        // Both wrong counts are explained by the same copied state-1 draw.
        // Leave any differently partitioned or partly truncated export alone.
        if !high.correct()
            || !middle.correct()
            || !high.finer_than(&middle)
            || !middle.finer_than(&low)
            || low.requested_second != middle.indices[1]
            || low.requested != low.vertices[0] + middle.vertices[1] + 3
        {
            return None;
        }
        let n = low.count();
        let at = low.marker();
        let [first, second] = low.indices;
        let old_offset = first + low.requested_second;
        let edits = low
            .ranges
            .into_iter()
            .zip([
                format!("{n}, 0"),
                n.to_string(),
                format!("{second}, {first}, 0"),
                format!("3, {at}, 0"),
            ])
            .collect::<Edits>();
        let mut trial = self.data.to_vec();
        if !splice(&mut trial, edits.clone()) {
            return None;
        }
        let all = sections(&trial);
        let fixed = Model::new(self.dir, &trial, &all, &[]).detail_level(2, audit)?;
        if !fixed.correct() || fixed.indices != low.indices || fixed.vertices != low.vertices {
            return None;
        }
        Some((
            edits,
            format!(
                "Yuzuha companion LOD2 · draw and limit {} → {n} vertices · state 1 indices {} → {second} from {first} · state 2 marker offset {old_offset} → {at} · verified against LOD0 and LOD1",
                low.requested, low.requested_second
            ),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(dir: &Path) -> Result<String> {
        let mut text="[Constants]\nglobal persist $state = 1\n[KeyState]\nkey = z\ncondition = $active == 1\ntype = cycle\n$state = 0,1,2\n".to_owned();
        for (level, [blend, uv, out, ib]) in FAMILY.iter().copied().enumerate() {
            let stem = format!("defaultlod{level}base");
            let vertices = 6 - level;
            let n = vertices * 2 + 3;
            let count = (vertices - 2) * 3;
            let mut v = vec![0; n * 40];
            let mut b = vec![0; n * 32];
            for i in 0..n {
                let x = if i < n - 3 { i as f32 } else { -1.0 };
                v[i * 40..i * 40 + 4].copy_from_slice(&x.to_le_bytes());
                v[i * 40 + 4..i * 40 + 8].copy_from_slice(&(x * x).to_le_bytes());
                b[i * 32..i * 32 + 4].copy_from_slice(&1f32.to_le_bytes());
            }
            let mut indices = vec![];
            for base in [0, vertices] {
                for i in 1..vertices - 1 {
                    indices.extend([base, base + i, base + i + 1]);
                }
            }
            indices.extend([n - 3, n - 2, n - 1]);
            let idx = indices
                .into_iter()
                .flat_map(|i| (i as u32).to_le_bytes())
                .collect::<Vec<_>>();
            fs::write(dir.join(format!("{stem}a.ib")), idx)?;
            let requested = if level == 2 { n + 1 } else { n };
            let later = if level == 2 { count + 3 } else { count };
            let marker = count + later;
            text += &format!(
                r"[TextureOverride{stem}Blend]
hash={blend}
handling=skip
vb2=Resource{stem}Blend
if DRAW_TYPE == 1
 vb0=Resource{stem}Position
 draw={requested},0 ; skin
endif
[TextureOverride{stem}Texcoord]
hash={uv}
$active=1
vb1=Resource{stem}Texcoord
[TextureOverride{stem}VertexLimitRaise]
hash={out}
override_vertex_count={requested}
override_byte_stride=40
[TextureOverride{stem}IB]
hash={ib}
handling=skip
[TextureOverride{stem}A]
hash={ib}
match_first_index=0
ib=Resource{stem}AIB
Resource\ZZMI\Diffuse=ref ResourceDefaultBaseADiffuse
Resource\ZZMI\NormalMap=ref ResourceDefaultBaseANormalMap
run=CommandList\ZZMI\SetTextures
if $state==0
 drawindexed={count},0,0
endif
if $state==1
 drawindexed={later},{count},0 ; visible
endif
if $state==2
 drawindexed=3,{marker},0 ; hidden
endif
[Resource{stem}AIB]
type=Buffer
format=DXGI_FORMAT_R32_UINT
filename={stem}A.ib
"
            );
            for (suffix, stride, data) in [
                ("position", 40, v),
                ("blend", 32, b),
                ("texcoord", 20, vec![0; n * 20]),
            ] {
                fs::write(dir.join(format!("{stem}{suffix}.buf")), data)?;
                text += &format!(
                    "[Resource{stem}{suffix}]\ntype=Buffer\nstride={stride}\nfilename={stem}{suffix}.buf\n"
                );
            }
        }
        Ok(text)
    }

    fn apply(dir: &Path, text: &str) -> Option<String> {
        let path = dir.join("Tanuki.ini");
        let mut audit = Audit::default();
        index_configs(&[(path.clone(), text.as_bytes().to_vec())], &mut audit);
        clean(&path, text.as_bytes(), &mut audit).map(|data| String::from_utf8(data).unwrap())
    }

    #[test]
    fn correct_only_the_four_copied_values_and_preserve_the_toggle() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let original = fixture(&root)?.replace('\n', "\r\n");
        let fixed = apply(&root, &original).unwrap();
        let expected = original
            .replace("draw=12,0", "draw=11, 0")
            .replace("override_vertex_count=12", "override_vertex_count=11")
            .replace("drawindexed=9,6,0", "drawindexed=6, 6, 0")
            .replace("drawindexed=3,15,0", "drawindexed=3, 12, 0");
        assert_eq!(fixed, expected);
        assert!(apply(&root, &fixed).is_none());
        Ok(())
    }

    #[test]
    fn decline_unrelated_hooks_offsets_shared_resources_and_missing_evidence() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let text = fixture(&root)?;
        for changed in [
            text.replace("afb0a890", "01234567"),
            text.replace("085ab253", "abcdef01"),
            text.replace("override_vertex_count=12", "override_vertex_count=11"),
            text.replace("draw=13,0", "draw=12,0"),
            text.replace("drawindexed=9,6,0", "drawindexed=9,3,0"),
            text.replace("drawindexed=3,15,0", "drawindexed=3,12,0"),
            text.replace("drawindexed=9,6,0", "drawindexed=12,6,0")
                .replace("drawindexed=3,15,0", "drawindexed=3,18,0"),
            text.replace("if $state==1", "if $state==3"),
            text.replace("cycle", "hold"),
            text.replace("draw=12,0", "draw=11,0")
                .replace("override_vertex_count=12", "override_vertex_count=11"),
            format!("{text}\n[CommandListOther]\nib = ResourceDefaultLOD2BaseAIB"),
        ] {
            assert!(apply(&root, &changed).is_none());
        }
        fs::remove_file(root.join("defaultlod0basea.ib"))?;
        assert!(apply(&root, &text).is_none());
        Ok(())
    }

    #[test]
    fn reject_overlap_holes_nonfinite_data_or_a_visible_terminal_triangle() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let text = fixture(&root)?;
        for (asset, offset, bytes) in [
            ("defaultlod2basea.ib", 6 * 4, 3u32.to_le_bytes()),
            ("defaultlod2basea.ib", 0, 8u32.to_le_bytes()),
            ("defaultlod2basea.ib", 13 * 4, 8u32.to_le_bytes()),
            ("defaultlod2basea.ib", 14 * 4, 11u32.to_le_bytes()),
            ("defaultlod2baseposition.buf", 10 * 40, 1.0f32.to_le_bytes()),
            ("defaultlod0baseposition.buf", 12 * 40, 1.0f32.to_le_bytes()),
            (
                "defaultlod1baseposition.buf",
                2 * 40,
                f32::NAN.to_le_bytes(),
            ),
            ("defaultlod2baseblend.buf", 0, f32::INFINITY.to_le_bytes()),
            ("defaultlod2baseposition.buf", 2 * 40, 0f32.to_le_bytes()),
        ] {
            let path = root.join(asset);
            let before = fs::read(&path)?;
            let mut changed = before.clone();
            changed[offset..offset + 4].copy_from_slice(&bytes);
            if asset == "defaultlod2baseposition.buf" && offset == 2 * 40 {
                changed[offset + 4..offset + 8].copy_from_slice(&bytes);
            }
            fs::write(&path, changed)?;
            assert!(apply(&root, &text).is_none(), "{asset} byte {offset}");
            fs::write(path, before)?;
        }
        let path = root.join("defaultlod2basea.ib");
        let mut indices = fs::read(&path)?;
        // Both uses of vertex 2 are gone but each affected triangle is still
        // nondegenerate. A min/max-only check would accept this gap.
        indices[2 * 4..3 * 4].copy_from_slice(&3u32.to_le_bytes());
        indices[4 * 4..5 * 4].copy_from_slice(&1u32.to_le_bytes());
        fs::write(path, indices)?;
        assert!(apply(&root, &text).is_none());
        Ok(())
    }
}
