//! Exports that reuse the same skinned stream for two independently indexed
//! regions. Some outfits copy an entire part's vb0 into a named resource,
//! bind it as vb0/vb3, then draw that region after the primary outfit.
//! Verify every toggle range against its own IB in command order.
use super::*;

fn spans(commands: &Section, first: usize, end: usize, count: usize) -> Option<()> {
    let mut ranges = vec![];
    for (key, value, range) in &commands.fields {
        if key != "drawindexed" || range.start < first || range.end > end {
            continue;
        }
        let mut v = value.split(',').map(str::trim);
        let len = v.next()?.parse::<usize>().ok()?;
        let start = v.next()?.parse::<usize>().ok()?;
        if len == 0 || len % 3 != 0 || start % 3 != 0 || v.next()? != "0" || v.next().is_some() {
            return None;
        }
        ranges.push((start, start.checked_add(len)?));
    }
    ranges.sort_unstable();
    let mut cursor = 0;
    for (start, stop) in ranges {
        if start > cursor || stop > count {
            return None;
        }
        cursor = cursor.max(stop);
    }
    (cursor == count && count > 0).then_some(())
}

impl Model<'_> {
    fn region(
        &self,
        commands: &Section,
        resource: &str,
        start: usize,
        end: usize,
        base: usize,
    ) -> Option<usize> {
        let ib = self.get(resource)?;
        if mesh::index_width(ib)? != 4
            || self
                .all
                .iter()
                .flat_map(|s| &s.fields)
                .filter(|(_, r, _)| r == resource)
                .count()
                != 1
        {
            return None;
        }
        let file = legacy::asset(self.dir, ib, ".ib")?;
        let len = fs::metadata(&file).ok()?.len();
        if len == 0 || len > 32_000_000 || len % 12 != 0 {
            return None;
        }
        spans(commands, start, end, len as usize / 4)?;
        let bytes = fs::read(file).ok()?;
        if bytes.len() != len as usize {
            return None;
        }
        let mut min = usize::MAX;
        let mut max = 0usize;
        for chunk in bytes.chunks_exact(4) {
            let i = u32::from_le_bytes(chunk.try_into().ok()?) as usize;
            min = min.min(i);
            max = max.max(i);
        }
        (min == base).then_some(max + 1)
    }
    /// One part may draw a jacket from the body after drawing its own geometry.
    /// The second IB must exclusively repeat proven ranges of that body, with
    /// the complete set of skin bindings swapped to its captured output first.
    /// Only the first stream is being padded. The borrowed geometry stays intact.
    pub(super) fn borrowed_region(&self, p: &Profile, n: usize) -> Option<()> {
        if p.parts.len() != 1
            || n == 0
            || self.single(p.output)?.value("override_vertex_count") != n.to_string()
        {
            return None;
        }
        let draw = self.single(p.ib)?;
        if self.part_matches(p, draw)? != 0 || draw.value("handling") != "skip" {
            return None;
        }
        let buffers = draw
            .fields
            .iter()
            .filter(|(k, _, _)| k == "ib")
            .collect::<Vec<_>>();
        let [a, b] = buffers.as_slice() else {
            return None;
        };
        if a.1 == b.1 || self.region(draw, &a.1, a.2.end, b.2.start, 0)? != n {
            return None;
        }
        let cache = draw.value("vb0");
        if !cache.starts_with("resource")
            || draw.value("vb3") != cache
            || self.get(cache)?.value("stride") != "40"
        {
            return None;
        }
        let last = ["vb0", "vb1", "vb2", "vb3"].map(|k| draw.one(k).map(|(_, r)| r));
        if last
            .iter()
            .any(|r| r.as_ref().is_none_or(|r| r.start < b.2.end))
        {
            return None;
        }
        let at = last.iter().flatten().map(|r| r.end).max()?;
        let mut depth = 0usize;
        let mut depth_b = None;
        let mut ended = false;
        let mut second = false;
        for line in self.lines(draw)? {
            if line.starts_with("if ") {
                depth += 1;
                continue;
            }
            if line == "endif" {
                if depth_b == Some(depth) {
                    ended = true;
                }
                depth = depth.checked_sub(1)?;
                continue;
            }
            if line == "else" || line.starts_with("elif ") || line.starts_with("else if ") {
                if depth_b == Some(depth) {
                    return None;
                }
                continue;
            }
            let (key, value) = line.split_once('=')?;
            let value = value.trim();
            match key.trim() {
                "ib" if value == a.1 && depth != 0 => return None,
                "ib" if value == b.1 => depth_b = Some(depth),
                "vb0" | "vb1" | "vb2" | "vb3" if ended || depth_b != Some(depth) => return None,
                "drawindexed" if ended || depth_b.is_some_and(|level| depth < level) => {
                    return None;
                }
                "run"
                    if !matches!(
                        value,
                        r"commandlist\zzmi\settextures" | "commandlistskintexture"
                    ) =>
                {
                    return None;
                }
                _ => {}
            }
        }
        if depth != 0 || depth_b.is_none() {
            return None;
        }
        let mut links = self
            .all
            .iter()
            .filter(|s| s.is_override() && s.value("ib") == b.1);
        let owner = links.next()?;
        if links.next().is_some() {
            return None;
        }
        let mut profiles = PROFILES.iter().filter(|other| {
            other.ib == owner.value("hash")
                && other.ib != p.ib
                && other.label.split_whitespace().next() == p.label.split_whitespace().next()
                && self.by_hash.contains_key(other.uv)
                && self.by_hash.contains_key(other.blend)
        });
        let q = profiles.next()?;
        if profiles.next().is_some() {
            return None;
        }
        self.part_matches(q, owner)?;
        let skin = self.single(q.blend)?;
        let tex = self.single(q.uv)?.value("vb1");
        let body = one_value(skin, "vb2")?;
        if skin.value(cache) != "ref so0"
            || draw.value("vb1") != tex
            || draw.value("vb2") != body
            || self
                .all
                .iter()
                .flat_map(|s| &s.fields)
                .filter(|(k, _, _)| k == cache)
                .count()
                != 1
        {
            return None;
        }
        let count = self.count(q, skin.value("vb0"), body, tex)?;
        if draw_count(skin.value("draw"))? != count
            || self.single(q.output)?.value("override_vertex_count") != count.to_string()
            || self.indices(&b.1, owner)? >= count
        {
            return None;
        }
        for (k, v, r) in &draw.fields {
            if k != "drawindexed" {
                continue;
            }
            if r.start < a.2.end {
                return None;
            }
            if r.start < b.2.start {
                continue;
            }
            if r.start < at
                || !owner
                    .fields
                    .iter()
                    .any(|(key, value, _)| key == "drawindexed" && value == v)
            {
                return None;
            }
            second = true;
        }
        second.then_some(())
    }
    pub(super) fn split_bound(&self, p: &Profile) -> Option<Plan> {
        let blend = self.single(p.blend)?;
        let limit = self.single(p.output)?;
        let uv = self.single(p.uv)?;
        let tex = uv.value("vb1");
        let skin = one_value(blend, "vb2")?;
        let vertex = blend.value("vb0");
        let n = self.count(p, vertex, skin, tex)?;
        let expected = draw_count(blend.value("draw"))?;
        self.plain(limit)?;
        if limit.value("override_byte_stride") != "40"
            || limit.value("override_vertex_count") != expected.to_string()
            || limit.fields.len() != 3
            || blend.value("handling") != "skip"
            || one_value(blend, "vb1")? != tex
            || blend.value("checktextureoverride") != "ib"
            || expected == 0
            || expected > 2_000_000
        {
            return None;
        }
        let lines = self.lines(blend)?;
        if !lines
            .iter()
            .any(|v| v.replace([' ', '\t'], "") == "elifdraw_type==1")
            || self.all.iter().any(|s| {
                s.start != blend.start && s.fields.iter().any(|(k, v, _)| k == "vb0" && v == vertex)
            })
        {
            return None;
        }
        let mut primary = None;
        let mut capture = None;
        let mut seen = HashSet::new();
        for &idx in self.by_hash.get(p.ib)? {
            let item = self.get(&self.all[idx].name)?;
            let index = self.part_matches(p, item)?;
            if !seen.insert(index) {
                return None;
            }
            if item.has("ib") {
                if index != 0 || item.value("handling") != "skip" || primary.replace(item).is_some()
                {
                    return None;
                }
            } else if let Some((key, _, _)) = item
                .fields
                .iter()
                .find(|f| f.1 == "copy vb0" && f.0.starts_with("resource"))
            {
                self.plain(item)?;
                if item.value("handling") != "skip"
                    || item.fields.len() != 4 + usize::from(item.has("match_index_count"))
                    || capture.replace(key.as_str()).is_some()
                {
                    return None;
                }
            } else if item.fields.iter().any(|(k, _, _)| {
                !matches!(
                    k.as_str(),
                    "hash" | "match_first_index" | "match_index_count"
                )
            }) {
                return None;
            }
        }
        if seen.len() != p.parts.len() {
            return None;
        }
        let draw = primary?;
        let cache = capture?;
        if !self.get(cache)?.fields.is_empty()
            || draw.value("vb0") != cache
            || draw.value("vb3") != cache
            || draw.value("vb1") != tex
            || draw.value("vb2") != skin
            || self
                .all
                .iter()
                .flat_map(|s| &s.fields)
                .filter(|(k, _, _)| k == cache)
                .count()
                != 1
        {
            return None;
        }
        let mut depth = 0usize;
        for line in self.lines(draw)? {
            if line.starts_with("if ") {
                depth += 1;
            }
            if line == "endif" {
                depth = depth.checked_sub(1)?;
            }
            let key = line.split_once('=').map_or("", |s| s.0.trim());
            if depth > 0 && matches!(key, "ib" | "vb0" | "vb1" | "vb2" | "vb3") {
                return None;
            }
            if key == "run"
                && !matches!(
                    line.split_once('=')?.1.trim(),
                    "commandlistskintexture" | r"commandlist\zzmi\settextures"
                )
            {
                return None;
            }
        }
        if depth != 0 {
            return None;
        }
        let buffers = draw
            .fields
            .iter()
            .filter(|(k, _, _)| k == "ib")
            .collect::<Vec<_>>();
        let [a, b] = buffers.as_slice() else {
            return None;
        };
        if draw.fields.iter().any(|(k, _, r)| {
            k == "drawindexed" && r.start < a.2.end
                || matches!(k.as_str(), "vb0" | "vb1" | "vb2" | "vb3") && r.start < b.2.end
        }) {
            return None;
        }
        let last_bind = draw
            .fields
            .iter()
            .filter(|(k, _, _)| matches!(k.as_str(), "vb0" | "vb1" | "vb2" | "vb3"))
            .map(|x| x.2.end)
            .max()?;
        if draw
            .fields
            .iter()
            .any(|(k, _, r)| k == "drawindexed" && r.start > b.2.end && r.start < last_bind)
        {
            return None;
        }
        let boundary = self.region(draw, &a.1, a.2.end, b.2.start, 0)?;
        if boundary >= n || self.region(draw, &b.1, b.2.end, usize::MAX, boundary)? != n {
            return None;
        }
        let mut edits = vec![];
        let mut notes = vec![];
        if n != expected {
            edits.push((blend.one("draw")?.1, format!("{n}, 0")));
            edits.push((limit.one("override_vertex_count")?.1, n.to_string()));
            notes.push(format!("draw and reservation {expected} → {n} vertices · verified both index buffers, split at {boundary}"));
        }
        Some(Plan {
            edits,
            notes,
            allocations: vec![(p.output.to_owned(), n, 40)],
            rebuild: false,
            high: n - 1,
            n,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn draw_ranges_must_cover_their_own_region() {
        let src =
            b"[CommandList]\nib=A\ndrawindexed=3,3,0\ndrawindexed=3,0,0\nib=B\ndrawindexed=3,0,0\n";
        let ini = sections(src);
        let s = &ini[0];
        let split = s.fields[3].2.start;
        assert!(spans(s, 0, split, 6).is_some());
        assert!(spans(s, split, src.len(), 3).is_some());
        for len in [0, 3, 9] {
            assert!(spans(s, 0, split, len).is_none());
        }
        assert!(spans(s, split, src.len(), 6).is_none());
    }
}
