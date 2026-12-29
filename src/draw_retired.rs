//! Some revisions removed a disconnected accessory and every joint it used.
//! Only compact the island if the removed and surviving index counts exactly
//! match the recorded game versions. Never substitute a guessed skeleton ID.
use super::*;

struct Island {
    kept: Vec<usize>,
    indices: Vec<u8>,
}
fn partition(
    skin: &[u8],
    ib: &[u8],
    joints: &[(u32, u32)],
    old: usize,
    new: usize,
) -> Option<Island> {
    if new == 0
        || new >= old
        || !new.is_multiple_of(3)
        || !old.is_multiple_of(3)
        || ib.len() != old.checked_mul(4)?
        || skin.is_empty()
        || skin.len() % 32 != 0
    {
        return None;
    }
    let mut kept = Vec::new();
    let mut mapped = Vec::new();
    let mut deleted = HashSet::new();
    for (i, row) in skin.chunks_exact(32).enumerate() {
        let mut removed = 0f32;
        let mut live = 0f32;
        for j in 0..4 {
            let weight = f32::from_le_bytes(row[4 * j..4 * j + 4].try_into().ok()?);
            if !(0.0..=1.0).contains(&weight) {
                return None;
            }
            if weight == 0.0 {
                continue;
            }
            let id = u32::from_le_bytes(row[16 + 4 * j..20 + 4 * j].try_into().ok()?);
            if joints.contains(&(id, 669)) {
                removed += weight;
            } else {
                live += weight;
            }
        }
        if removed > 0.0 {
            if live != 0.0 || !(0.999..=1.001).contains(&removed) {
                return None;
            }
            deleted.insert(i);
            mapped.push(None);
        } else {
            if !(0.5..=1.10).contains(&live) {
                return None;
            }
            mapped.push(Some(u32::try_from(kept.len()).ok()?));
            kept.push(i);
        }
    }
    if kept.is_empty() || deleted.is_empty() {
        return None;
    }
    let mut seen = vec![false; mapped.len()];
    let mut indices = Vec::with_capacity(new * 4);
    for tri in ib.chunks_exact(12) {
        let mut count = 0;
        for bytes in tri.chunks_exact(4) {
            let i = u32::from_le_bytes(bytes.try_into().ok()?) as usize;
            if let Some(next) = mapped.get(i)? {
                indices.extend_from_slice(&next.to_le_bytes());
                count += 1;
            }
            seen[i] = true;
        }
        if count != 3 && count != 0 {
            return None;
        }
    }
    if indices.len() != new * 4 || seen.contains(&false) {
        return None;
    }
    Some(Island { kept, indices })
}

fn stream(bytes: &[u8], width: usize, kept: &[usize]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(width.checked_mul(kept.len())?);
    for i in kept {
        let at = i.checked_mul(width)?;
        out.extend_from_slice(bytes.get(at..at + width)?);
    }
    Some(out)
}

impl Model<'_> {
    pub(super) fn remove_retired(
        &self,
        rev: &Revision,
        body: &Section,
        uv: &Section,
        draws: &Draws<'_>,
        job: &mut ChangeSet,
    ) -> Option<()> {
        // Only this signature has independently verified counts for a removed island.
        let old = &rev.then;
        if old.label != "Lycaon Body"
            || rev.split != "same"
            || rev.from != "Chfh"
            || rev.to != rev.from
            || body.value("hash") != old.position
            || uv.value("hash") != old.uv
            || !job.lines.is_empty()
            || !job.files.is_empty()
        {
            return None;
        }
        let [(0, old_size)] = old.parts.as_slice() else {
            return None;
        };
        let [(0, new_size)] = rev.now.parts.as_slice() else {
            return None;
        };
        self.plain(body)?;
        self.plain(uv)?;
        let [part] = draws.parts.as_slice() else {
            return None;
        };
        let draw = part.body;
        self.plain(draw)?;
        if draw.start != part.hook.start
            || draw.value("hash") != old.ib
            || draw.has("vb0")
            || draw.has("vb1")
            || draw.has("vb2")
            || draw
                .fields
                .iter()
                .any(|(k, v, _)| k == "run" && v != "commandlistskintexture")
        {
            return None;
        }
        let call = if part.inherited { draws.common? } else { draw };
        if call.one("drawindexed")?.0 != "auto" || self.single(old.output)?.fields.len() != 1 {
            return None;
        }
        let pos = self.get(body.one("vb0")?.0)?;
        let blend = self.get(body.one("vb2")?.0)?;
        let tex = self.get(uv.one("vb1")?.0)?;
        let idx = self.get(draw.one("ib")?.0)?;
        for s in [pos, blend, tex, idx] {
            self.plain(s)?;
            if s.fields.len() != 3
                || s.value("type") != "buffer"
                || self
                    .all
                    .iter()
                    .flat_map(|x| &x.fields)
                    .filter(|(k, v, _)| k == &s.name || v == &s.name)
                    .count()
                    != 1
            {
                return None;
            }
        }
        if mesh::index_width(idx) != Some(4) {
            return None;
        }
        let n = draw_count(body.value("draw"))?;
        if n != 8980 || draws.high + 1 != n || self.stream(&tex.name, &[20])? != n {
            return None;
        }
        let src = fs::read(local(self.dir, blend)?).ok()?;
        let ib = fs::read(legacy::asset(self.dir, idx, ".ib")?).ok()?;
        if src.len() != n * 32 {
            return None;
        }
        let Island { kept, indices } = partition(&src, &ib, &rev.joints, *old_size, *new_size)?;
        let total = kept.len();
        if total != 8379 {
            return None;
        }
        let mut skin = stream(&src, 32, &kept)?;
        let changed = remap(&mut skin, &rev.joints)?;
        let pos_bytes = stream(&fs::read(local(self.dir, pos)?).ok()?, 40, &kept)?;
        let uv_bytes = stream(&fs::read(local(self.dir, tex)?).ok()?, 20, &kept)?;
        for (res, name, ext, bytes) in [
            (pos, "position", "buf", pos_bytes),
            (blend, "blend", "buf", skin),
            (tex, "uv", "buf", uv_bytes),
            (idx, "index", "ib", indices),
        ] {
            let file = tempfile::Builder::new()
                .prefix(&format!("modstation-{name}-"))
                .suffix(&format!(".{ext}"))
                .tempfile_in(self.dir)
                .ok()?;
            let path = file.path().to_owned();
            job.lines
                .push((res.one("filename")?.1, path.file_name()?.to_str()?.into()));
            job.files.push((path, bytes));
        }
        job.lines.push((body.one("draw")?.1, format!("{total}, 0")));
        job.notes.push(format!("isolated {} obsolete triangles using only removed joints · {old_size} → {new_size} indices · {n} → {total} vertices · remapped {changed} weighted joints in private buffers",(*old_size-*new_size)/3));
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rows(ids: &[u32]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for id in ids {
            let mut r = [0u8; 32];
            r[..4].copy_from_slice(&1f32.to_le_bytes());
            r[16..20].copy_from_slice(&id.to_le_bytes());
            bytes.extend_from_slice(&r);
        }
        bytes
    }
    #[test]
    fn only_a_disconnected_removed_group_can_be_compacted() {
        let r = rows(&[1, 99, 1, 99, 1, 99]);
        let idx = |a: [u32; 6]| a.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>();
        let table = [(99, 669)];
        let data = idx([1, 3, 5, 0, 2, 4]);
        let kept = partition(&r, &data, &table, 6, 3).unwrap();
        assert_eq!(kept.kept, [0, 2, 4]);
        assert_eq!(
            kept.indices,
            [0u32, 1, 2]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
        );
        for v in [
            idx([1, 3, 4, 0, 2, 5]),
            idx([1, 3, 5, 0, 2, 6]),
            idx([1, 3, 5, 0, 2, 2]),
        ] {
            assert!(partition(&r, &v, &table, 6, 3).is_none());
        }
        assert!(partition(&r, &data, &table, 9, 3).is_none());
        let mut mixed = r;
        mixed[36..40].copy_from_slice(&0.01f32.to_le_bytes());
        assert!(partition(&mixed, &data, &table, 6, 3).is_none());
    }
}
