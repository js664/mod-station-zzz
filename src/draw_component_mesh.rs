//! Convert historical components from the mod's own streams. The database
//! contains permutations and reference checks only, never replacement meshes.
use super::*;
use sha2::{Digest, Sha256};

#[derive(serde::Deserialize)]
pub(super) struct Rule {
    pub source: String,
    pub target: String,
    pub target_uv: String,
    pub indices: usize,
    joint_map: Vec<u32>,
    color: [u8; 2],
    anchors: HashMap<String, u32>,
    native_count: usize,
    native_digest: Option<String>,
}

pub(super) static RULES: LazyLock<Vec<Rule>> =
    LazyLock::new(|| serde_json::from_str(include_str!("component_profiles.json")).unwrap());

pub(super) struct Streams {
    pub data: [Vec<u8>; 4],
    pub count: usize,
    pub changes: usize,
    pub native: usize,
}

#[derive(Default)]
struct Evidence {
    matches: HashSet<String>,
    misses: HashSet<String>,
    joints: HashSet<u32>,
}

impl Evidence {
    // Match unordered weights so Blender reordering a vertex's influences
    // doesn't matter. Distinct samples, not duplicate seam vertices, vote.
    fn sample(&mut self, rule: &Rule, weights: [f32; 4], ids: &[u32; 4]) {
        let mut order = [0usize, 1, 2, 3];
        order.sort_unstable_by(|&a, &b| weights[b].total_cmp(&weights[a]));
        if weights[order[1]] == 0.0 || weights[order[0]] - weights[order[1]] < 0.01 {
            return;
        }
        let mut key = [0u8; 8];
        for (pair, i) in key.chunks_exact_mut(2).zip(order) {
            pair.copy_from_slice(&((weights[i] as f64 * 10000.0).round() as u16).to_le_bytes());
        }
        let hash = Sha256::digest(key);
        let tag = format!("{:016x}", u64::from_be_bytes(hash[..8].try_into().unwrap()));
        if let Some(&j) = rule.anchors.get(&tag) {
            if ids[order[0]] == j {
                self.matches.insert(tag);
                self.joints.insert(j);
            } else {
                self.misses.insert(tag);
            }
        }
    }

    fn confirms(&self) -> bool {
        self.matches.len() >= 12
            && self.joints.len() >= 2
            && self.misses.len() * 5 <= self.matches.len()
    }
}

fn read_u32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().unwrap())
}

fn row(bytes: &[u8]) -> Option<([f32; 4], [u32; 4])> {
    weighted_row(bytes, 0.95)
}

fn weighted_row(bytes: &[u8], minimum: f32) -> Option<([f32; 4], [u32; 4])> {
    let weights = std::array::from_fn(|i| f32::from_bits(read_u32(&bytes[i * 4..i * 4 + 4])));
    let ids = std::array::from_fn(|i| read_u32(&bytes[16 + i * 4..20 + i * 4]));
    if weights.iter().any(|w| !(0.0..=1.0).contains(w))
        || !(minimum..=1.05).contains(&weights.iter().sum::<f32>())
    {
        return None;
    }
    Some((weights, ids))
}

fn skin_row(
    rule: &Rule,
    skin: &[u8],
    w: [f32; 4],
    ids: [u32; 4],
    out: &mut Vec<u8>,
) -> Option<usize> {
    let mut changes = 0;
    out.extend_from_slice(&skin[..16]);
    for i in 0..4 {
        // Zero-weight slots sometimes reference the discarded palette.
        let new = if w[i] == 0.0 {
            0
        } else {
            *rule.joint_map.get(ids[i] as usize)?
        };
        changes += usize::from(w[i] != 0.0 && new != ids[i]);
        out.extend_from_slice(&new.to_le_bytes());
    }
    Some(changes)
}

fn tex_row(rule: &Rule, tex: &[u8], to_stride: usize, out: &mut Vec<u8>) {
    let mut uv = [0; 24];
    uv[..tex.len()].copy_from_slice(tex);
    if uv[2] == rule.color[0] {
        uv[2] = rule.color[1];
    }
    out.extend_from_slice(&uv[..to_stride]);
}

// Standalone body and jacket exports may already have current IDs and
// expanded UVs. Identify the source by the weighted joints in the actual
// buffer. A previously applied 1.0 -> 1.1 migration is a 1.1 source here.
pub(super) fn body_streams(
    blend: &[u8],
    tex: &[u8],
    n: usize,
    stride: usize,
) -> Option<(Vec<u8>, Vec<u8>, usize)> {
    if !(12..=250_000).contains(&n)
        || !matches!(stride, 20 | 24)
        || blend.len() != 32 * n
        || tex.len() != stride * n
    {
        return None;
    }
    let mut checks: Vec<_> = RULES
        .iter()
        .filter(|r| r.target == "Belle Body")
        .map(|r| (r, Evidence::default()))
        .collect();
    for b in blend.chunks_exact(32) {
        let (w, ids) = row(b)?;
        for (r, proof) in &mut checks {
            proof.sample(r, w, &ids);
        }
    }
    let mut matched = checks.into_iter().filter(|(_, p)| p.confirms());
    let (rule, _) = matched.next()?;
    if matched.next().is_some() {
        return None;
    }
    let mut dst = Vec::with_capacity(n * 32);
    let mut uv = Vec::with_capacity(n * 24);
    let mut changes = 0;
    for (b, t) in blend.chunks_exact(32).zip(tex.chunks_exact(stride)) {
        let (w, ids) = row(b)?;
        changes += skin_row(rule, b, w, ids, &mut dst)?;
        tex_row(rule, t, 24, &mut uv);
    }
    (changes > 0).then_some((dst, uv, changes))
}

// Partition by the complete set of active influences, never by distance,
// height, filename or position in the file. A crossing triangle invalidates
// the entire option. Only omit a proven stock region drawn natively today.
pub(super) fn convert(
    rule: &Rule,
    input: &[Vec<u8>; 4],
    width: usize,
    n: usize,
    to_stride: usize,
    pinned: bool,
) -> Option<Streams> {
    let [positions, blends, uvs, indices] = input;
    if !(3..=250_000).contains(&n)
        || positions.len() != 40 * n
        || blends.len() != 32 * n
        || uvs.len() != 20 * n
        || !matches!(to_stride, 20 | 24)
        || !matches!(width, 2 | 4)
        || indices.is_empty()
        || indices.len() % (3 * width) != 0
    {
        return None;
    }
    let mut dst = Streams {
        data: Default::default(),
        count: 0,
        changes: 0,
        native: 0,
    };
    let mut mapping = Vec::with_capacity(n);
    let mut stock = Vec::<[u8; 12]>::new();
    let mut evidence = Evidence::default();
    let mut normalized = 0;
    let mut exact = HashSet::new();
    let mut joints = HashSet::new();
    let split = SPLITS.iter().find(|p| p.source == rule.source);
    let profile = split
        .map(|p| &p.evidence[0])
        .or_else(|| BINDINGS.get(&rule.source));
    for ((pos, skin), tex) in positions
        .chunks_exact(40)
        .zip(blends.chunks_exact(32))
        .zip(uvs.chunks_exact(20))
    {
        if pos
            .chunks_exact(4)
            .any(|b| !f32::from_bits(read_u32(b)).is_finite())
        {
            return None;
        }
        let (w, ids) = weighted_row(skin, 0.70)?;
        let mut active = (0..4).filter(|&i| w[i] > 0.0).map(|i| ids[i] as usize);
        let native = active.next()? >= rule.joint_map.len();
        if active.any(|id| (id >= rule.joint_map.len()) != native) {
            return None;
        }
        if native {
            rule.native_digest.as_ref()?;
            stock.push(pos[..12].try_into().ok()?);
            mapping.push(None);
            continue;
        }
        if let Some(proof) = profile
            && let Some(sig) = signature(&w, &ids)
        {
            if proof.converted.binary_search(&sig).is_ok() {
                return None;
            }
            if proof.source.binary_search(&sig).is_ok() {
                exact.insert(sig);
                joints.extend((0..4).filter(|&i| w[i] > 0.).map(|i| ids[i]));
            }
        }
        evidence.sample(rule, w, &ids);
        mapping.push(Some(dst.count as u32));
        dst.count += 1;
        dst.data[0].extend_from_slice(pos);
        dst.changes += skin_row(rule, skin, w, ids, &mut dst.data[1])?;
        // Old exporters sometimes truncated the smallest weights. Only
        // normalize bounded losses on a minority of otherwise proven rows.
        let sum = w.iter().sum::<f32>();
        if sum < 0.95 {
            normalized += 1;
            let at = dst.data[1].len() - 32;
            for (slot, value) in w.into_iter().enumerate() {
                dst.data[1][at + 4 * slot..at + 4 * slot + 4]
                    .copy_from_slice(&(value / sum).to_le_bytes());
            }
        }
        tex_row(rule, tex, to_stride, &mut dst.data[2]);
    }
    let complete = exact.len() >= 32
        && if rule.native_digest.is_some() {
            joints.len() >= 4 && !stock.is_empty()
        } else {
            joints.len() >= 8
        };
    let confirmed = evidence.confirms() || complete;
    if dst.count < 3 || dst.changes == 0 || normalized * 20 > dst.count || (!pinned && !confirmed) {
        return None;
    }
    if !stock.is_empty() {
        stock.sort_unstable();
        stock.dedup();
        let sig = format!("{:x}", Sha256::digest(stock.as_flattened()));
        if stock.len() != rule.native_count || rule.native_digest.as_ref()? != &sig {
            return None;
        }
    }
    let mut native_faces = Vec::<[[u8; 12]; 3]>::new();
    let mut used = vec![false; n];
    for triangle in indices.chunks_exact(width * 3) {
        let mut face = [[0u8; 12]; 3];
        let mut omitted = 0;
        for chunk in triangle.chunks_exact(width) {
            let i = if width == 2 {
                u16::from_le_bytes(chunk.try_into().ok()?) as usize
            } else {
                read_u32(chunk) as usize
            };
            *used.get_mut(i)? = true;
            if let Some(value) = mapping[i] {
                dst.data[3].extend_from_slice(&value.to_le_bytes()[..width]);
            } else {
                face[omitted].copy_from_slice(&positions[40 * i..40 * i + 12]);
                omitted += 1;
            }
        }
        match omitted {
            0 => (),
            3 => {
                dst.native += 3;
                if dst.native > rule.indices {
                    return None;
                }
                face.sort_unstable();
                native_faces.push(face);
            }
            _ => return None,
        }
    }
    if !native_faces.is_empty()
        && let Some(s) = split
    {
        native_faces.sort_unstable();
        let sig = format!(
            "{:x}",
            Sha256::digest(native_faces.as_flattened().as_flattened())
        );
        if s.topology != sig {
            return None;
        }
    }
    if !used.iter().all(|&b| b) || dst.data[3].is_empty() {
        return None;
    }
    Some(dst)
}

// A mixed draw can survive a new texture, vertex order, or geometry edit.
// Match BOTH palettes from distinct weighted rows. Converted rows are negative
// evidence: the same historical hook can remain in a partially updated mod.
#[derive(serde::Deserialize)]
struct PaletteEvidence {
    source: Vec<u64>,
    converted: Vec<u64>,
}

#[derive(serde::Deserialize)]
struct SplitProfile {
    topology: String,
    source: String,
    target: String,
    first: usize,
    indices: Vec<Option<u32>>,
    evidence: [PaletteEvidence; 2],
}

static BINDINGS: LazyLock<HashMap<String, PaletteEvidence>> =
    LazyLock::new(|| serde_json::from_str(include_str!("binding_profiles.json")).unwrap());

static SPLITS: LazyLock<Vec<SplitProfile>> =
    LazyLock::new(|| serde_json::from_str(include_str!("split_profiles.json")).unwrap());

pub(super) struct Secondary<'a> {
    pub label: &'a str,
    pub first: usize,
    pub indices: &'a [Option<u32>],
}

fn signature(w: &[f32; 4], ids: &[u32; 4]) -> Option<u64> {
    let mut pairs = [(0u16, 0u32); 4];
    let mut len = 0;
    for i in 0..4 {
        if w[i] > 0. {
            pairs[len] = ((w[i] as f64 * 10000.).round() as u16, ids[i]);
            len += 1;
        }
    }
    if len < 2 {
        return None;
    }
    pairs[..len].sort_unstable();
    let mut digest = Sha256::new();
    for (weight, joint) in pairs[..len].iter().rev() {
        digest.update(weight.to_le_bytes());
        digest.update(joint.to_le_bytes());
    }
    Some(u64::from_be_bytes(digest.finalize()[..8].try_into().ok()?))
}

impl SplitProfile {
    fn supports(&self, primary: usize, blend: &[u8]) -> bool {
        if self.first < primary || blend.len() % 32 != 0 || blend.len() > 250_000 * 32 {
            return false;
        }
        let mut hits = [HashSet::new(), HashSet::new()];
        let mut joints = [HashSet::new(), HashSet::new()];
        for bytes in blend.chunks_exact(32) {
            let w = std::array::from_fn(|i| f32::from_bits(read_u32(&bytes[i * 4..i * 4 + 4])));
            let ids = std::array::from_fn(|i| read_u32(&bytes[16 + i * 4..20 + i * 4]));
            if w.iter().any(|v| !(0.0..=1.0).contains(v))
                || !(0.9..=1.05).contains(&w.iter().sum::<f32>())
            {
                return false;
            }
            let mut side = None;
            for k in 0..4 {
                if w[k] == 0. {
                    continue;
                }
                let j = ids[k] as usize;
                let g = usize::from(j >= primary);
                if g == 1 {
                    let Some(v) = j.checked_sub(self.first).and_then(|i| self.indices.get(i))
                    else {
                        return false;
                    };
                    if v.is_none() && w[k] > 0.002 {
                        return false;
                    }
                }
                if side.replace(g).is_some_and(|s| s != g) {
                    return false;
                }
            }
            let Some(sig) = signature(&w, &ids) else {
                continue;
            };
            let Some(g) = side else { return false };
            let lookup = &self.evidence[g];
            if lookup.converted.binary_search(&sig).is_ok() {
                return false;
            }
            if lookup.source.binary_search(&sig).is_ok() {
                hits[g].insert(sig);
                joints[g].extend((0..4).filter(|&i| w[i] > 0.).map(|i| ids[i]));
            }
        }
        hits[0].len() >= 8 && hits[1].len() >= 32 && joints.iter().all(|j| j.len() >= 4)
    }
}

pub(super) fn detect_split(rule: &Rule, skin: &[u8]) -> Option<Secondary<'static>> {
    let mut candidates = SPLITS
        .iter()
        .filter(|s| s.source == rule.source && s.supports(rule.joint_map.len(), skin));
    let s = candidates.next()?;
    if candidates.next().is_some() {
        return None;
    }
    Some(Secondary {
        label: &s.target,
        first: s.first,
        indices: &s.indices,
    })
}

// Repartition a known mixed export. Neither side may borrow vertices or
// triangles from the other. The extra stream is emitted as a separate draw.
pub(super) fn split(
    rule: &Rule,
    pin: &Secondary<'_>,
    input: &[Vec<u8>; 4],
    width: usize,
    n: usize,
) -> Option<(Streams, Streams)> {
    if !(3..=250000).contains(&n)
        || !matches!(width, 2 | 4)
        || input[0].len() != n * 40
        || input[1].len() != n * 32
        || input[2].len() != n * 20
        || input[3].len() % (3 * width) != 0
    {
        return None;
    }
    let mut groups: [Streams; 2] = std::array::from_fn(|_| Streams {
        data: Default::default(),
        count: 0,
        changes: 0,
        native: 0,
    });
    let mut remap = Vec::with_capacity(n);
    for i in 0..n {
        if input[0][40 * i..40 * i + 40]
            .chunks_exact(4)
            .any(|p| !f32::from_bits(read_u32(p)).is_finite())
        {
            return None;
        }
        let skin = &input[1][32 * i..32 * i + 32];
        let mut weights = [0.0f32; 4];
        let mut ids = [0u32; 4];
        let mut side = None;
        for k in 0..4 {
            let w = f32::from_bits(read_u32(&skin[k * 4..k * 4 + 4]));
            if !(0.0..=1.0).contains(&w) {
                return None;
            }
            if w == 0.0 {
                continue;
            }
            let j = read_u32(&skin[16 + k * 4..20 + k * 4]) as usize;
            let (g, id) = if let Some(&v) = rule.joint_map.get(j) {
                (0, v)
            } else {
                match pin.indices.get(j.checked_sub(pin.first)?)? {
                    Some(v) => (1, *v),
                    None if w <= 0.002 => continue, // removed by the current skeleton
                    None => return None,
                }
            };
            if side.replace(g).is_some_and(|s| s != g) {
                return None;
            }
            ids[k] = id;
            weights[k] = w;
        }
        let sum: f32 = weights.iter().sum();
        if !(0.75..=1.05).contains(&sum) {
            return None;
        }
        let g = side?;
        let dst = &mut groups[g];
        remap.push((g, u32::try_from(dst.count).ok()?));
        dst.count += 1;
        dst.changes += ids
            .iter()
            .enumerate()
            .filter(|&(slot, id)| {
                weights[slot] > 0. && read_u32(&skin[16 + slot * 4..20 + slot * 4]) != *id
            })
            .count();
        dst.data[0].extend_from_slice(&input[0][40 * i..40 * i + 40]);
        for w in weights {
            dst.data[1].extend_from_slice(&(w / sum).to_le_bytes())
        }
        for id in ids {
            dst.data[1].extend_from_slice(&id.to_le_bytes())
        }
        let tex = &input[2][20 * i..20 * i + 20];
        if g == 0 {
            tex_row(rule, tex, 20, &mut dst.data[2])
        } else {
            dst.data[2].extend_from_slice(tex)
        }
    }
    let mut used = vec![false; n];
    for tri in input[3].chunks_exact(width * 3) {
        let mut group = None;
        for item in tri.chunks_exact(width) {
            let i = if width == 2 {
                u16::from_le_bytes(item.try_into().ok()?) as usize
            } else {
                read_u32(item) as usize
            };
            let &(g, id) = remap.get(i)?;
            if group.replace(g).is_some_and(|s| s != g) {
                return None;
            }
            used[i] = true;
            groups[g].data[3].extend_from_slice(&id.to_le_bytes()[..width]);
        }
    }
    if used.contains(&false) || groups.iter().any(|g| g.count < 3 || g.data[3].is_empty()) {
        return None;
    }
    let [base, extra] = groups;
    Some((base, extra))
}

#[test]
fn split_needs_two_distinct_original_palettes() {
    let mut profile = SplitProfile {
        topology: String::new(),
        source: String::new(),
        target: String::new(),
        first: 4,
        indices: vec![Some(0), Some(1), Some(2), Some(3), None],
        evidence: std::array::from_fn(|_| PaletteEvidence {
            source: vec![],
            converted: vec![],
        }),
    };
    let mut rows = vec![];
    for i in 0..48u32 {
        let side = u32::from(i >= 12);
        let a = 0.6 + i as f32 * 0.001;
        let w = [a, 1. - a, 0., 0.];
        let ids = [side * 4 + i % 4, side * 4 + (i + 1) % 4, 0, 0];
        let sig = signature(&w, &ids).unwrap();
        profile.evidence[side as usize].source.push(sig);
        let mut row = w.map(f32::to_le_bytes).concat();
        row.extend(ids.map(u32::to_le_bytes).concat());
        rows.push(row);
    }
    for proof in &mut profile.evidence {
        proof.source.sort_unstable()
    }
    assert!(!profile.supports(4, &rows[12..].concat()));
    rows.reverse();
    let good = rows.concat();
    assert!(profile.supports(4, &good));
    for id in [0u32, 8, 90] {
        let mut wrong = good.clone();
        wrong[16..20].copy_from_slice(&id.to_le_bytes());
        assert!(!profile.supports(4, &wrong));
    }
    assert!(!profile.supports(4, &[rows[0].repeat(36), rows[36..].concat()].concat()));
    profile.evidence[1]
        .converted
        .push(profile.evidence[1].source[0]);
    assert!(!profile.supports(4, &good));
}
