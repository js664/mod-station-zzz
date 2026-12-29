//! Transitional exports can put the modern DRAW_TYPE guard inside the
//! older Position hook. Require all streams and indices before changing
//! that route. Never turn a component-local replacement into a global skip.
use super::*;

impl Model<'_> {
    pub(super) fn position_header(
        &self,
        hook: &Section,
        target: &Profile,
        edits: &mut Edits,
    ) -> Option<()> {
        let end = hook.start + self.text(hook)?.lines().next()?.find(']')?;
        let start = end.checked_sub("position".len())?;
        if start < hook.start || !self.data[start..end].eq_ignore_ascii_case(b"position") {
            return None;
        }
        edits.push((start..end, "Blend".into()));
        edits.push((hook.one("hash")?.1, target.blend.to_owned()));
        Some(())
    }

    fn fixed_maps(&self, fields: &[(String, String, Range<usize>)], suffix: &str) -> Option<()> {
        if fields.is_empty() {
            return Some(());
        }
        let ((run, call, _), maps) = fields.split_last()?;
        if run != "run" || call != r"commandlist\zzmi\settextures" || maps.is_empty() {
            return None;
        }
        let mut roles = HashSet::new();
        for (k, v, _) in maps {
            if !v.ends_with(suffix) || !roles.insert(self.texture_role(k, v)?) {
                return None;
            }
        }
        Some(())
    }

    // One static skip and a single, exhaustive switch per channel. A
    // missing preset would otherwise inherit the previous preset's IB.
    pub(super) fn guarded_presets(
        &self,
        target: &Profile,
        skin: &Switch,
        uv: &Switch,
        parts: &[Switch],
    ) -> Option<()> {
        let [part] = parts else {
            return None;
        };
        if target.parts.len() != 1
            || target.parts[0].0 != 0
            || part.tail_auto
            || self.by_hash.contains_key(target.blend)
            || skin.arms.len() > 32
        {
            return None;
        }
        self.complete_cycle(
            &skin.selectors[0].0,
            &skin.selectors.iter().map(|(_, i)| *i).collect(),
        )?;
        let mut budget = 64_000_000;
        for (i, arm) in skin.arms.iter().enumerate() {
            let slot = format!(".{}", skin.selectors[i].1);
            let u = &uv.arms[i];
            let index = &part.arms[i];
            if arm.keys != SKIN_ONLY
                || u.keys != ["vb1"]
                || index.keys.len() != index.entry.fields.len()
                || index.keys.first()? != "ib"
            {
                return None;
            }
            self.fixed_maps(index.entry.fields.get(1..)?, &slot)?;
            let n = self.complete_streams(
                target,
                &arm.entry,
                &u.entry,
                index.entry.value("ib"),
                &slot,
                &mut budget,
            )?;
            let requested = draw_count(arm.entry.value("draw"))?;
            if requested < n || requested > 2 * n {
                return None;
            }
        }
        Some(())
    }

    // After an "extra" history entry localizes the old full-mesh draw,
    // a new game-only detail must still fall through. Bridge the guarded
    // Position pass only when the old range is now the sole localized hook.
    pub(super) fn guarded_position(&self, p: &Profile) -> Option<Plan> {
        let pos = self.single(p.position)?;
        let stem = pos.name.strip_suffix("position")?;
        if !pos.has("draw")
            || self.by_hash.contains_key(p.blend)
            || self.by_name.contains_key(format!("{stem}blend").as_str())
            || p.parts.len() != 2
            || p.parts[0].0 != 0
            || p.parts[1].1 == 0
            || !migrate::HISTORY.iter().any(|r| {
                r.now.label == p.label
                    && r.split == "extra"
                    && r.joints.is_empty()
                    && r.then.parts == p.parts[..1]
            })
        {
            return None;
        }
        let uv = self.single(p.uv)?;
        let limit = self.single(p.output)?;
        let index = self.single(p.ib)?;
        if uv.name != format!("{stem}texcoord")
            || limit.name != format!("{stem}vertexlimitraise")
            || index.name != format!("{stem}a")
            || uv.fields.len() != 2
            || limit.fields.len() != 1
            || self.part_matches(p, index)? != 0
        {
            return None;
        }
        for s in [uv, limit, index] {
            self.plain(s)?;
        }
        let lines = inline::normalized(self, pos)?;
        let [hash, skip, blend, guard, vb, draw, end] = lines.as_slice() else {
            return None;
        };
        if hash != &format!("hash={}", p.position)
            || skip != "handling=skip"
            || !blend.starts_with("vb2=resource")
            || guard != "ifdraw_type==1"
            || !vb.starts_with("vb0=resource")
            || !draw.starts_with("draw=")
            || end != "endif"
        {
            return None;
        }
        let [hash, handling, first, ib, maps @ .., draw] = index.fields.as_slice() else {
            return None;
        };
        if hash.0 != "hash"
            || handling.0 != "handling"
            || handling.1 != "skip"
            || first.0 != "match_first_index"
            || ib.0 != "ib"
            || draw.0 != "drawindexed"
            || draw.1 != "auto"
        {
            return None;
        }
        self.fixed_maps(maps, "")?;
        let n = self.complete_streams(p, pos, uv, &ib.1, "", &mut 32_000_000)?;
        if draw_count(pos.value("draw"))? != n {
            return None;
        }
        let mut edits = vec![];
        self.position_header(pos, p, &mut edits)?;
        self.bridge(p, pos, uv, &mut edits)?;
        let at = self.insertion(limit, "hash")?;
        let nl = self.eol;
        edits.push((
            at..at,
            format!("override_vertex_count = {n}{nl}override_byte_stride = 40{nl}"),
        ));
        Some(Plan {
            edits,
            notes: vec![format!(
                "guarded Position {} → Blend {} · reserved {n} vertices and preserved the game-only detail",
                p.position, p.blend
            )],
            allocations: vec![(p.output.to_owned(), n, 40)],
            rebuild: false,
            high: n.checked_sub(1)?,
            n,
        })
    }
}
