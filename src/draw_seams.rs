//! Some exporters divide by zero at a seam, emitting four NaNs with all
//! joint numbers erased. Interpolate only a small, isolated hole in one
//! indexed surface. Every adjacent vertex and an independent near surface
//! must agree on every significant joint and on the strongest influence.
//! This is an estimate. Never overwrite the source or propagate an estimate.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

type Weights = BTreeMap<u32, f64>;

fn point(pos: &[u8], i: usize) -> [f64; 3] {
    let s = row(pos, POSITION, i);
    [0, 4, 8].map(|off| f32::from_bits(word(&s[off..])) as f64)
}
fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    a.into_iter()
        .zip(b)
        .map(|(x, y)| (x - y).powi(2))
        .sum::<f64>()
        .sqrt()
}
fn influences(bytes: &[u8]) -> Option<Weights> {
    if !valid_twin(bytes) {
        return None;
    }
    let mut m = Weights::new();
    for j in 0..4 {
        let w = f32::from_bits(word(&bytes[j * 4..])) as f64;
        if w < 0.0001 {
            continue;
        }
        let bone = word(&bytes[16 + j * 4..]);
        if m.insert(bone, w).is_some() {
            return None;
        }
    }
    let sum = m.values().sum::<f64>();
    if !(0.999..=1.001).contains(&sum) {
        return None;
    }
    for w in m.values_mut() {
        *w /= sum
    }
    Some(m)
}
fn compatible(estimate: &Weights, actual: &Weights, max_distance: f64) -> bool {
    let dominant = |m: &Weights| m.iter().max_by(|a, b| a.1.total_cmp(b.1)).map(|(k, _)| *k);
    estimate.keys().eq(actual.keys())
        && dominant(estimate) == dominant(actual)
        && estimate
            .values()
            .zip(actual.values())
            .map(|(x, y)| (x - y).abs())
            .sum::<f64>()
            <= max_distance
}
fn interpolate(
    pos: &[u8],
    blend: &[u8],
    at: [f64; 3],
    diagonal: f64,
    donors: &BTreeSet<usize>,
    witnesses: &[usize],
) -> Option<[u8; 32]> {
    if !(2..=24).contains(&donors.len()) || witnesses.is_empty() || witnesses.len() > 16 {
        return None;
    }
    let mut mean = Weights::new();
    let mut anchors = vec![];
    let mut total = 0.0;
    for &j in donors {
        let d = distance(at, point(pos, j));
        if d <= diagonal * 1e-6 || d > diagonal * 0.02 {
            return None;
        }
        let weights = influences(row(blend, BLEND, j))?;
        for (&idx, w) in &weights {
            *mean.entry(idx).or_default() += w / d;
        }
        anchors.push(weights);
        total += 1.0 / d;
    }
    if mean.is_empty() || mean.len() > 4 || !total.is_finite() {
        return None;
    }
    for w in mean.values_mut() {
        *w /= total
    }
    if anchors.iter().any(|a| !compatible(&mean, a, 0.24)) {
        return None;
    }
    for &i in witnesses {
        let actual = influences(row(blend, BLEND, i))?;
        if !compatible(&mean, &actual, 0.33) {
            return None;
        }
    }
    let mut ordered: Vec<_> = mean.into_iter().collect();
    ordered.sort_by(|x, y| y.1.total_cmp(&x.1));
    let mut out = [0u8; BLEND];
    for (j, (index, w)) in ordered.into_iter().enumerate() {
        out[4 * j..4 * j + 4].copy_from_slice(&(w as f32).to_le_bytes());
        out[16 + 4 * j..20 + 4 * j].copy_from_slice(&index.to_le_bytes());
    }
    valid_twin(&out).then_some(out)
}

fn recover(pos: &[u8], blend: &mut [u8], indices: &[u8], bad: &[usize]) -> Option<usize> {
    let n = blend.len() / BLEND;
    if !(1..=64).contains(&bad.len())
        || bad.len() * 500 > n
        || n > 400_000
        || pos.len() != n * POSITION
        || indices.is_empty()
        || indices.len() % 12 != 0
        || indices.len() > 32_000_000
    {
        return None;
    }
    let mut damage = vec![false; n];
    for &i in bad {
        let invalid = row(blend, BLEND, i);
        if !invalid[..16]
            .chunks_exact(4)
            .all(|c| f32::from_bits(word(c)).is_nan())
            || invalid[16..] != [0; 16]
        {
            return None;
        }
        damage[i] = true;
    }
    // Connected components prevent a second ring of the same surface
    // from masquerading as independent evidence at the same location.
    fn representative(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut parent = (0..n).collect::<Vec<_>>();
    let mut used = vec![false; n];
    let mut touches = vec![];
    for t in indices.chunks_exact(12) {
        let xyz = [0, 4, 8].map(|j| word(&t[j..]) as usize);
        for &idx in &xyz {
            *used.get_mut(idx)? = true
        }
        let first = representative(&mut parent, xyz[0]);
        for &idx in &xyz[1..] {
            let other = representative(&mut parent, idx);
            parent[other] = first;
        }
        if xyz.iter().any(|&i| damage[i]) {
            if touches.len() >= 1024 || xyz.iter().all(|&i| damage[i]) || !has_area(pos, xyz) {
                return None;
            }
            touches.push(xyz);
        }
    }
    if bad.iter().any(|&i| !used[i]) {
        return None;
    }
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for (i, &included) in used.iter().enumerate() {
        if !included {
            continue;
        }
        let p = point(pos, i);
        for j in 0..3 {
            if !p[j].is_finite() {
                return None;
            }
            min[j] = min[j].min(p[j]);
            max[j] = max[j].max(p[j]);
        }
    }
    let diagonal = distance(max, min);
    if !(0.05..=10.0).contains(&diagonal) {
        return None;
    }
    let mut pending = vec![];
    for &i in bad {
        let at = point(pos, i);
        // Keep split UV seams together. Never mix donor weights from different
        // sides unless they agree, even when the damaged rows are coincident.
        let mut adj = BTreeSet::new();
        for tri in &touches {
            if tri.iter().any(|&k| damage[k] && point(pos, k) == at) {
                adj.extend(tri.iter().copied())
            }
        }
        let mut donors: BTreeSet<_> = adj.iter().copied().filter(|&k| !damage[k]).collect();
        if donors.len() == 1 {
            for tri in &touches {
                if tri.iter().any(|k| damage[*k] && adj.contains(k)) {
                    donors.extend(tri.iter().copied().filter(|&k| !damage[k]));
                }
            }
        }
        let donor_components = donors
            .iter()
            .map(|&k| representative(&mut parent, k))
            .collect::<BTreeSet<_>>();
        let mut witnesses = vec![];
        for (k, &included) in used.iter().enumerate() {
            if !included || damage[k] || donors.contains(&k) {
                continue;
            }
            let gap = distance(at, point(pos, k));
            if gap < diagonal * 1e-6 {
                return None;
            } // exact seams belong to twin repair
            if gap <= diagonal * 0.002 {
                if !donor_components.contains(&representative(&mut parent, k)) {
                    witnesses.push(k);
                }
            }
        }
        pending.push((
            i,
            interpolate(pos, blend, at, diagonal, &donors, &witnesses)?,
        ));
    }
    for (i, buf) in pending {
        blend[i * BLEND..(i + 1) * BLEND].copy_from_slice(&buf);
    }
    Some(touches.len())
}

impl Model<'_> {
    pub(super) fn fill_seams(
        &self,
        draws: &Draws,
        pos: &[u8],
        blend: &mut [u8],
        bad: &[usize],
    ) -> Option<usize> {
        let [part] = draws.parts.as_slice() else {
            return None;
        };
        if part.hook.start != part.body.start || part.inherited {
            return None;
        }
        let s = part.body;
        if s.value("handling") != "skip" && draws.common.is_none() {
            return None;
        }
        if s.fields.iter().any(|(k, v, _)| {
            k == "run"
                && !matches!(
                    v.as_str(),
                    r"commandlist\zzmi\settextures" | "commandlistskintexture"
                )
                || matches!(k.as_str(), "vb0" | "vb2" | "vb3")
        }) {
            return None;
        }
        let (name, bind) = s.one("ib")?;
        let ib = self.get(name)?;
        self.plain(ib)?;
        if mesh::index_width(ib)? != 4 || ib.has("stride") || ib.has("offset") {
            return None;
        }
        let path = legacy::asset(self.dir, ib, ".ib")?;
        let size = fs::metadata(&path).ok()?.len();
        if size == 0 || size > 32_000_000 || size % 12 != 0 {
            return None;
        }
        let len = size as usize / 4;
        let mut spans = vec![];
        for (k, v, r) in &s.fields {
            if k != "drawindexed" {
                continue;
            }
            if r.start < bind.end {
                return None;
            }
            if v == "auto" {
                spans.push((0, len));
                continue;
            }
            let mut fields = v.split(',').map(str::trim);
            let count = fields.next()?.parse::<usize>().ok()?;
            let off = fields.next()?.parse::<usize>().ok()?;
            if count % 3 != 0 || count == 0 || fields.next()? != "0" || fields.next().is_some() {
                return None;
            }
            spans.push((off, off.checked_add(count)?));
        }
        spans.sort_unstable();
        let indices = fs::read(path).ok()?;
        if indices.len() != size as usize {
            return None;
        }
        let mut cursor = 0;
        let mut active = Vec::with_capacity(indices.len());
        // A disabled toggle can leave unused gaps. Neither the damaged
        // vertex nor its corroborating neighbors may come from such a gap.
        for (from, to) in spans {
            if from < cursor || from % 3 != 0 || to > len {
                return None;
            }
            active.extend_from_slice(&indices[from * 4..to * 4]);
            cursor = to;
        }
        recover(pos, blend, &active, bad)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn influence(index: u32) -> [u8; 32] {
        let mut row = [0; 32];
        row[..4].copy_from_slice(&0.75f32.to_le_bytes());
        row[4..8].copy_from_slice(&0.25f32.to_le_bytes());
        row[16..20].copy_from_slice(&index.to_le_bytes());
        row[20..24].copy_from_slice(&(index + 1).to_le_bytes());
        row
    }
    fn sample() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let mut pos = vec![0; 500 * 40];
        for (i, p) in [
            [0f32, 0., 0.],
            [0.01, 0., 0.],
            [0., 0.011, 0.],
            [0., 0., 0.001],
            [1., 0., 0.],
            [0., 1., 0.],
        ]
        .iter()
        .enumerate()
        {
            for (j, val) in p.iter().enumerate() {
                pos[i * 40 + j * 4..i * 40 + j * 4 + 4].copy_from_slice(&val.to_le_bytes());
            }
        }
        let mut blend = influence(19).repeat(500);
        blend[..16].copy_from_slice(&f32::NAN.to_le_bytes().repeat(4));
        blend[16..32].fill(0);
        let idx = [0u32, 1, 2, 3, 4, 5]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        (pos, blend, idx)
    }
    #[test]
    fn only_a_corrupt_triangle_with_independent_evidence_changes() {
        let (p, mut b, i) = sample();
        let initial = b.clone();
        assert_eq!(recover(&p, &mut b, &i, &[0]), Some(1));
        assert_eq!(&b[..32], &influence(19));
        assert_eq!(&b[32..], &initial[32..]);
        assert_eq!(recover(&p, &mut b, &i, &[0]), None);
    }
    #[test]
    fn disagreements_and_missing_witnesses_refuse_the_whole_hole() {
        for n in 0..9 {
            let (mut p, mut b, mut i) = sample();
            match n {
                0 => b[32..64].copy_from_slice(&influence(23)),
                1 => b[3 * 32..4 * 32].copy_from_slice(&influence(23)),
                2 => i.truncate(12),
                3 => p[3 * 40..3 * 40 + 12].fill(0),
                4 => b[16] = 1,
                5 => b[..4].copy_from_slice(&0.0f32.to_le_bytes()),
                6 => i[..4].copy_from_slice(&999u32.to_le_bytes()),
                7 => i.extend([1u32, 2, 3].into_iter().flat_map(u32::to_le_bytes)),
                _ => p[40..52].fill(0),
            }
            let initial = b.clone();
            assert_eq!(recover(&p, &mut b, &i, &[0]), None, "counterexample {n}");
            assert_eq!(b, initial);
        }
    }
}
