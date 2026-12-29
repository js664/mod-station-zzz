//! Estimates for holes with no intact duplicate. Enable a recipe only for
//! an independently checked set of source streams and complete index lists.
//! No names, INI sections or timestamps alone authorize a weight estimate.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

enum Method {
    Uniform,
    Ring,
}

struct Recipe {
    label: &'static str,
    count: usize,
    invalid: &'static [usize],
    files: &'static str,
    method: Method,
}

// Hash position, original blend, UV and the complete index lists in part
// order. Prefix each file with its u64 little-endian length. This permits
// renamed folders and new shortcuts, while excluding edited source meshes.
const RECIPES: &[Recipe] = &[
    Recipe {
        label: "Corin Bear",
        count: 6202,
        invalid: &[0, 1, 2, 3619, 3620, 3621],
        files: "dc52ba22c1618f071ed349a9aeb5a2682a647fab0ba99a48320b9fb3b83e40dc",
        method: Method::Uniform,
    },
    Recipe {
        label: "Nicole Body",
        count: 38775,
        invalid: &[368, 628, 689, 30825, 30852, 31498, 31500],
        files: "6359aebd1c1859dedf1070a97c3c2e82a5c07e75e9abb7b858d183c972132850",
        method: Method::Ring,
    },
];

fn fingerprint(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}

impl Model<'_> {
    pub(super) fn restore_surface(
        &self,
        p: &Profile,
        draws: &Draws,
        pos: &[u8],
        blend: &mut [u8],
        uv: &[u8],
        bad: &[usize],
    ) -> Option<String> {
        let rule = RECIPES
            .iter()
            .find(|r| r.label == p.label && r.invalid == bad && r.count * BLEND == blend.len())?;
        if draws.common.is_some()
            || !draws.complete
            || draws.parts.len() != p.parts.len()
            || self.by_name.contains_key("commandlistskintexture")
            || pos.len() != rule.count * POSITION
        {
            return None;
        }
        let mut h = Sha256::new();
        for bytes in [pos, blend as &[u8], uv] {
            fingerprint(&mut h, bytes);
        }
        let mut main = Vec::new();
        for &(start, _) in &p.parts {
            let item = draws
                .parts
                .iter()
                .find(|q| self.part_matches(p, q.hook) == Some(start))?;
            let s = item.hook;
            self.plain(s)?;
            if item.inherited
                || s.start != item.body.start
                || s.value("handling") != "skip"
                || s.value("drawindexed") != "auto"
                || s.one("ib")?.1.end > s.one("drawindexed")?.1.start
                || s.fields.iter().any(|(k, v, _)| {
                    (k == "run" && v != "commandlistskintexture") || k.starts_with("vb")
                })
            {
                return None;
            }
            let ib = self.get(s.value("ib"))?;
            self.plain(ib)?;
            if ib.fields.len() != 3 || ib.value("type") != "buffer" || mesh::index_width(ib)? != 4 {
                return None;
            }
            let path = legacy::asset(self.dir, ib, ".ib")?;
            let len = usize::try_from(path.metadata().ok()?.len()).ok()?;
            if len == 0 || len > 4_000_000 || len % 12 != 0 {
                return None;
            }
            // The general attribute reader accepts vertex buffers only.
            // Read the verified local index file and reject any size change.
            if self.staged_attribute(ib).is_some() {
                return None;
            }
            let mut reader = fs::File::open(path).ok()?.take(len as u64 + 1);
            let mut bytes = Vec::with_capacity(len);
            reader.read_to_end(&mut bytes).ok()?;
            if bytes.len() != len {
                return None;
            }
            fingerprint(&mut h, &bytes);
            if start == 0 {
                main = bytes;
            }
        }
        if format!("{:x}", h.finalize()) != rule.files {
            return None;
        }
        let triangles: Vec<_> = main
            .chunks_exact(12)
            .map(|t| [0, 4, 8].map(|off| word(&t[off..]) as usize))
            .collect();
        if triangles.iter().flatten().any(|&i| i >= rule.count) {
            return None;
        }
        let mut pending = Vec::new();
        for &idx in bad {
            let damaged = row(blend, BLEND, idx);
            if !damaged[..16]
                .chunks_exact(4)
                .all(|c| f32::from_bits(word(c)).is_nan())
                || damaged[16..] != [0; 16]
            {
                return None;
            }
            let value = match rule.method {
                Method::Uniform => uniform(pos, blend, idx, bad, &triangles)?,
                Method::Ring => ring(pos, blend, idx, bad, &triangles)?,
            };
            pending.push((idx, value));
        }
        // Never feed an estimate into a subsequent estimate.
        for (i, w) in pending {
            blend[i * BLEND..(i + 1) * BLEND].copy_from_slice(&w);
        }
        let source = match rule.method {
            Method::Uniform => "uniform weights from nearby vertices and connected edges",
            Method::Ring => "interpolation across closed rings of adjacent triangles",
        };
        Some(format!(
            "Change   {} · estimated missing skin weights on {} vertices using {source} · private blend buffer, original preserved",
            p.label,
            bad.len()
        ))
    }
}

type Point = [f64; 3];
fn vector(pos: &[u8], i: usize, base: usize) -> Point {
    let b = row(pos, POSITION, i);
    [0, 4, 8].map(|k| f32::from_bits(word(&b[base + k..])) as f64)
}
fn delta(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: Point, b: Point) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}
fn len(v: Point) -> f64 {
    dot(v, v).sqrt()
}

// A single disconnected triangle can lose all three rows. Accept a copy
// only if every nearby intact record and every intact neighbor is identical.
fn uniform(
    pos: &[u8],
    blend: &[u8],
    target: usize,
    bad: &[usize],
    faces: &[[usize; 3]],
) -> Option<[u8; BLEND]> {
    let center = vector(pos, target, 0);
    let mut ids = BTreeSet::new();
    let mut broken_face = false;
    let mut nearest = f64::INFINITY;
    for &tri in faces {
        let includes = tri.contains(&target);
        if includes {
            if !has_area(pos, tri) {
                return None;
            }
            broken_face |= tri.iter().all(|i| bad.contains(i));
        }
        for i in tri {
            if bad.contains(&i) {
                continue;
            }
            let d = len(delta(vector(pos, i, 0), center));
            if !d.is_finite() || d < 1e-6 {
                return None;
            }
            nearest = nearest.min(d);
            if includes {
                ids.insert(i);
            }
        }
    }
    if !broken_face || nearest > 0.012 {
        return None;
    }
    let radius = (nearest * 1.35).max(0.0065);
    let mut points = BTreeSet::new();
    for &i in faces.iter().flatten() {
        if !bad.contains(&i) && len(delta(vector(pos, i, 0), center)) <= radius {
            ids.insert(i);
            points.insert(&row(pos, POSITION, i)[..12]);
        }
    }
    if points.len() < 8 {
        return None;
    }
    let candidate = row(blend, BLEND, *ids.first()?);
    if !valid_twin(candidate) || ids.iter().any(|&i| row(blend, BLEND, i) != candidate) {
        return None;
    }
    candidate.try_into().ok()
}

// Mean value coordinates on the local triangle fan. A UV seam can duplicate
// a point across triangles. Join it only when the two sides agree on weights,
// normals, and edge order, then compare with a second inverse-distance fit.
type Weights = BTreeMap<u32, f64>;
fn keep_four(mut weights: Weights) -> Option<Weights> {
    let total: f64 = weights.values().sum();
    if total <= 0. || !total.is_finite() {
        return None;
    }
    while weights.len() > 4 {
        let smallest = *weights.iter().min_by(|a, b| a.1.total_cmp(b.1))?.0;
        weights.remove(&smallest);
    }
    let mass: f64 = weights.values().sum();
    if mass < 0.985 * total {
        return None;
    }
    for v in weights.values_mut() {
        *v /= mass;
    }
    Some(weights)
}
fn difference(a: &Weights, b: &Weights) -> f64 {
    a.iter()
        .map(|(k, w)| (w - b.get(k).copied().unwrap_or(0.)).abs())
        .sum::<f64>()
        + b.iter()
            .filter(|(k, _)| !a.contains_key(k))
            .map(|(_, w)| *w)
            .sum::<f64>()
}
fn distribution(bytes: &[u8]) -> Option<Weights> {
    if !valid_twin(bytes) {
        return None;
    }
    let mut m = Weights::new();
    for off in [0, 4, 8, 12] {
        let w = f32::from_bits(word(&bytes[off..])) as f64;
        if w > 0. {
            *m.entry(word(&bytes[16 + off..])).or_default() += w;
        }
    }
    Some(m)
}
fn ring(
    pos: &[u8],
    blend: &[u8],
    target: usize,
    bad: &[usize],
    faces: &[[usize; 3]],
) -> Option<[u8; BLEND]> {
    let center = vector(pos, target, 0);
    let normal = vector(pos, target, 12);
    let match_center = |i: usize| vector(pos, i, 0) == center;
    let key = |i: usize| [0, 4, 8].map(|off| word(&row(pos, POSITION, i)[off..]));
    let mut edges = BTreeMap::new();
    let mut records = BTreeMap::new();
    let mut estimate = Weights::new();
    let mut reference = Weights::new();
    let mut theta_sum = 0.;
    let mut donors = BTreeSet::new();
    for &tri in faces {
        let Some(t) = tri.iter().position(|&i| match_center(i)) else {
            continue;
        };
        let a = tri[(t + 1) % 3];
        let b = tri[(t + 2) % 3];
        if !bad.contains(&tri[t])
            || bad.contains(&a)
            || bad.contains(&b)
            || dot(normal, vector(pos, tri[t], 12)) < 0.99
            || edges.insert(key(a), key(b)).is_some()
        {
            return None;
        }
        let v = delta(vector(pos, a, 0), center);
        let w = delta(vector(pos, b, 0), center);
        let theta = (dot(v, w) / (len(v) * len(w))).acos();
        if !(0.02..3.1).contains(&theta) {
            return None;
        }
        theta_sum += theta;
        for i in [a, b] {
            let d = len(delta(vector(pos, i, 0), center));
            if !(1e-5..0.03).contains(&d) || dot(normal, vector(pos, i, 12)) < 0.98 {
                return None;
            }
            let r = row(blend, BLEND, i);
            if records.insert(key(i), r).is_some_and(|prev| prev != r) {
                return None;
            }
            let new = donors.insert(i);
            for (bone, amount) in distribution(r)? {
                *estimate.entry(bone).or_default() += amount * (theta / 2.).tan() / d;
                if new {
                    *reference.entry(bone).or_default() += amount / d;
                }
            }
        }
    }
    if !(3..=12).contains(&edges.len()) || (theta_sum - std::f64::consts::TAU).abs() > 0.02 {
        return None;
    }
    let first = *edges.first_key_value()?.0;
    let mut cursor = first;
    while let Some(next) = edges.remove(&cursor) {
        cursor = next;
    }
    if !edges.is_empty() || cursor != first {
        return None;
    }
    let fit = keep_four(estimate)?;
    if difference(&fit, &keep_four(reference)?) > 0.05 {
        return None;
    }
    for &r in records.values() {
        if difference(&fit, &distribution(r)?) > 0.26 {
            return None;
        }
    }
    let mut sorted: Vec<_> = fit.into_iter().collect();
    sorted.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut value = [0; BLEND];
    for (i, (joint, w)) in sorted.into_iter().enumerate() {
        value[4 * i..4 * i + 4].copy_from_slice(&(w as f32).to_le_bytes());
        value[16 + 4 * i..20 + 4 * i].copy_from_slice(&joint.to_le_bytes());
    }
    valid_twin(&value).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn vertex(x: f32, y: f32) -> [u8; POSITION] {
        let mut v = [0; POSITION];
        v[..4].copy_from_slice(&x.to_le_bytes());
        v[4..8].copy_from_slice(&y.to_le_bytes());
        v[20..24].copy_from_slice(&1f32.to_le_bytes());
        v
    }
    fn influence(x: f32) -> [u8; BLEND] {
        let mut b = [0u8; BLEND];
        b[..4].copy_from_slice(&x.to_le_bytes());
        b[4..8].copy_from_slice(&(1.0 - x).to_le_bytes());
        b[16..20].copy_from_slice(&4u32.to_le_bytes());
        b[20..24].copy_from_slice(&7u32.to_le_bytes());
        b
    }
    fn invalid_row() -> [u8; BLEND] {
        let mut b = [0; BLEND];
        b[..16].copy_from_slice(&f32::NAN.to_le_bytes().repeat(4));
        b
    }
    #[test]
    fn uniform_requires_a_fully_damaged_face_and_eight_distinct_matching_points() {
        let mut v = vec![vertex(0., 0.), vertex(0.001, 0.), vertex(0., 0.001)];
        for j in 0..8 {
            let a = j as f32 * std::f32::consts::FRAC_PI_4;
            v.push(vertex(0.004 * a.cos(), 0.004 * a.sin()));
        }
        let mut b = invalid_row().repeat(3);
        b.extend(influence(0.5).repeat(8));
        let faces = [[0, 1, 2], [3, 4, 5], [6, 7, 8], [9, 10, 3]];
        let bad = [0, 1, 2];
        for i in bad {
            assert_eq!(
                uniform(&v.concat(), &b, i, &bad, &faces),
                Some(influence(0.5))
            );
        }
        assert!(uniform(&v.concat(), &b, 0, &bad, &faces[1..]).is_none());
        assert!(uniform(&v.concat(), &b, 0, &bad, &faces[..3]).is_none());
        v[9] = v[10];
        assert!(uniform(&v.concat(), &b, 0, &bad, &faces).is_none());
        v[9] = vertex(-0.002, 0.);
        b[3 * BLEND..4 * BLEND].copy_from_slice(&influence(0.8));
        assert!(uniform(&v.concat(), &b, 0, &bad, &faces).is_none());
    }
    #[test]
    fn ring_requires_one_closed_surface_and_consistent_seams() {
        let v = [
            vertex(0., 0.),
            vertex(0.01, 0.),
            vertex(0., 0.01),
            vertex(-0.01, 0.),
            vertex(0., -0.01),
            vertex(0., 0.),
            vertex(0.01, 0.),
        ];
        let b = [
            invalid_row(),
            influence(0.8),
            influence(0.7),
            influence(0.8),
            influence(0.7),
            invalid_row(),
            influence(0.8),
        ];
        let f = [[0, 1, 2], [0, 2, 3], [5, 3, 4], [5, 4, 6]];
        let bad = [0, 5];
        for t in bad {
            assert_eq!(
                ring(&v.concat(), &b.concat(), t, &bad, &f),
                Some(influence(0.75))
            );
        }
        for n in 0..9 {
            let (mut p, mut x, mut faces) = (v, b, f);
            match n {
                0 => faces[3] = [5, 3, 4],
                1 => faces[2] = [5, 4, 3],
                2 => x[6] = influence(0.795),
                3 => x[3] = influence(0.1),
                4 => p[4] = vertex(0., -0.1),
                5 => p[2] = p[0],
                6 => p[4][20..24].copy_from_slice(&(-1f32).to_le_bytes()),
                7 => x[2] = invalid_row(),
                _ => p[6] = vertex(0.009, 0.),
            }
            assert!(
                ring(&p.concat(), &x.concat(), 0, &bad, &faces).is_none(),
                "case {n}"
            );
        }
    }
    #[test]
    fn too_many_influences_or_different_file_boundaries_cannot_pass() {
        assert!(
            keep_four(Weights::from([
                (0, 0.45),
                (1, 0.3),
                (2, 0.15),
                (3, 0.08),
                (4, 0.02)
            ]))
            .is_none()
        );
        let hash = |a: &[u8], b: &[u8]| {
            let mut h = Sha256::new();
            fingerprint(&mut h, a);
            fingerprint(&mut h, b);
            h.finalize()
        };
        assert_ne!(hash(b"one", b"two"), hash(b"onet", b"wo"));
    }
}
