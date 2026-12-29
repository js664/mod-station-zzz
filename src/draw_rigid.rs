//! Rigid avatar attachments have one unsigned joint and sometimes a unit
//! weight. The descriptor generator verifies semantic, type and offset for
//! each 4-byte and 8-byte layout in the reference data.
use super::*;

fn convert(bytes: &[u8], to: usize, last: u32) -> Option<Vec<u8>> {
    let source = match to {
        4 => 8,
        8 => 4,
        _ => return None,
    };
    if bytes.is_empty() || bytes.len() % source != 0 {
        return None;
    }
    let mut result = Vec::with_capacity(bytes.len() / source * to);
    for row in bytes.chunks_exact(source) {
        let index = u32::from_le_bytes(row[..4].try_into().ok()?);
        if index > last || (source == 8 && row[4..] != 1u32.to_le_bytes()) {
            return None;
        }
        result.extend_from_slice(&row[..4]);
        if to == 8 {
            result.extend(1u32.to_le_bytes())
        }
    }
    Some(result)
}

impl<'a> Model<'a> {
    // Manager overlays wrap *every* hook in the same selector. Accept the
    // standard envelope and the one draw-type test inside the blend hook.
    // No command, threshold or index selection is moved between branches.
    fn rigid_envelope(&self, s: &Section, blend: bool) -> Option<String> {
        let lines = self.lines(s)?;
        if lines.len() < 5
            || !lines[0].starts_with("hash")
            || !lines[1].starts_with("match_priority")
            || s.value("match_priority") != "0"
            || lines.last()? != "endif"
        {
            return None;
        }
        let gate = lines[2].strip_prefix("if $")?;
        let (var, v) = gate.split_once("==")?;
        if var.trim().is_empty()
            || !var
                .trim()
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'\\'))
            || v.trim().parse::<u16>().is_err()
        {
            return None;
        }
        let inner = &lines[3..lines.len() - 1];
        if blend {
            let [skip, vb2, cond, vb0, draw, end] = inner else {
                return None;
            };
            if skip.replace([' ', '\t'], "") != "handling=skip"
                || !vb2.starts_with("vb2")
                || cond.replace([' ', '\t'], "") != "ifdraw_type==1"
                || !vb0.starts_with("vb0")
                || !draw.starts_with("draw")
                || end != "endif"
            {
                return None;
            }
        } else if inner.iter().any(|l| {
            !l.contains('=')
                || l.starts_with("if ")
                || l.starts_with("elif ")
                || l.starts_with("else")
        }) {
            return None;
        }
        Some(gate.to_string())
    }

    fn selected_face(
        &self,
        p: &Profile,
        hook: &Section,
        n: usize,
        job: &mut ChangeSet,
    ) -> Option<()> {
        if !p.label.ends_with(" Face") || p.layout()? != (4, "Fffff") {
            return None;
        }
        let gate = self.rigid_envelope(hook, true)?;
        let limit = self.single(p.output)?;
        if self.rigid_envelope(limit, false)? != gate
            || limit.value("override_vertex_count") != n.to_string()
            || limit.fields.len() != 5
            || limit.value("override_byte_stride") != "84"
        {
            return None;
        }
        let mut sources = FACES.iter().filter(|r| {
            r[1..] == [p.uv, p.blend, p.ib, p.output] && self.by_hash.contains_key(r[0])
        });
        let h = sources.next()?[0];
        if sources.next().is_some() || h == p.uv {
            return None;
        }
        let uv = self.single(h)?;
        if self.rigid_envelope(uv, false)? != gate || uv.fields.len() != 4 {
            return None;
        }
        let stem = hook.value("vb0").strip_suffix("position")?;
        if hook.value("vb2").strip_suffix("blend")? != stem
            || uv.value("vb1").strip_suffix("texcoord")? != stem
        {
            return None;
        }
        let mut seen = HashSet::new();
        let mut common = false;
        let mut high = 0;
        for &idx in self.by_hash.get(p.ib)? {
            let item = self.get(&self.all[idx].name)?;
            if self.rigid_envelope(item, false)? != gate {
                return None;
            }
            if !item.has("match_first_index") {
                if common || item.value("handling") != "skip" || item.fields.len() != 4 {
                    return None;
                }
                common = true;
                continue;
            }
            if !seen.insert(self.part_matches(p, item)?)
                || item.value("run") != "commandlistskintexture"
                || item.fields.len() != 7
                || item.one("ib")?.1.end > item.one("drawindexed")?.1.start
            {
                return None;
            }
            high = high.max(self.indices(item.value("ib"), item)?);
        }
        if !common || seen.len() != p.parts.len() || high + 1 != n {
            return None;
        }
        let tex = self.get(uv.value("vb1"))?;
        if tex.value("stride") != "36" {
            return None;
        }
        self.update_uv(uv, "Cffff", "Fffff", n, job)?;
        job.lines.push((uv.one("hash")?.1, p.uv.into()));
        job.notes.push(format!(
            "face UV {h} → {} under the original selector",
            p.uv
        ));
        Some(())
    }

    pub(super) fn rigid_skin(&self, p: &Profile) -> Option<ChangeSet> {
        let (target, layout) = p.layout()?;
        let source = match target {
            4 => 8,
            8 => 4,
            _ => return None,
        };
        let hook = self
            .single(p.position)
            .filter(|s| s.has("draw"))
            .or_else(|| self.face_position(p))
            .or_else(|| self.single(p.blend))?;
        let skin = hook.one("vb2")?.0;
        let res = self.get(skin)?;
        if res.value("stride") != source.to_string() {
            return None;
        }
        let n = self.stream(hook.one("vb0")?.0, &[40])?;
        if n > 2_000_000
            || self.stream(skin, &[source])? != n
            || self.single(p.output).is_none()
            || hook.value("handling") != "skip"
            || draw_count(hook.value("draw"))? != n
        {
            return None;
        }
        // No skeleton inference. All previously unrecognized rigid pieces
        // must use the root joint only. CapeExtra has a known eight-joint set.
        let last = if p.label == "Lucia CapeExtra" && target == 4 {
            7
        } else {
            0
        };
        let mut job = ChangeSet::default();
        if let Some(uv) = self.single(p.uv) {
            if self.stream(uv.value("vb1"), &[width(layout)])? != n {
                return None;
            }
            let parts = self.draws(p)?;
            if !parts.complete || parts.high + 1 != n {
                return None;
            }
        } else {
            self.selected_face(p, hook, n, &mut job)?;
        }
        let bytes = fs::read(local(self.dir, res)?).ok()?;
        if bytes.len() != n * source {
            return None;
        }
        let packed = convert(&bytes, target, last)?;
        self.revised_stream(res, hook, "vb2", target, packed, &mut job)?;
        job.notes.push(format!(
            "converted {n} rigid joints from {source} to {target} bytes, preserving every index"
        ));
        Some(job)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_proven_unit_weight_can_be_removed() {
        let src = [0u32, 1, 7, 1]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        let reduced = convert(&src, 4, 7).unwrap();
        assert_eq!(convert(&reduced, 8, 7).unwrap(), src);
        assert!(convert(&src, 4, 0).is_none());
        assert!(convert(&reduced, 8, 0).is_none());
        for v in [0u32, 2, 1.0f32.to_bits()] {
            let mut corrupted = src.clone();
            corrupted[4..8].copy_from_slice(&v.to_le_bytes());
            assert!(convert(&corrupted, 4, 7).is_none());
        }
        assert!(convert(&src[..7], 4, 7).is_none());
        assert!(convert(&[], 8, 7).is_none());
    }
    #[test]
    fn tiny_unchanged_seams_cannot_be_used_to_guess_bones() {
        let mut row = [0u8; 32];
        row[..4].copy_from_slice(&0.014f32.to_le_bytes());
        row[16..20].copy_from_slice(&1u32.to_le_bytes());
        let initial = row;
        assert_eq!(remap(&mut row, &[(3, 6)]), Some(0));
        assert_eq!(row, initial);
        assert_eq!(remap(&mut row, &[(1, 6)]), None);
    }
}
