//! Some exports end a list of selectively drawn parts with a copy of the
//! first command at the byte after the final triangle. Only retire that call
//! if every real index is already accounted for, including all alternatives.
use super::*;

struct Call {
    first: usize,
    count: usize,
    depth: usize,
    at: usize,
}
fn partition(model: &Model<'_>, part: &Section, total: usize) -> Option<Call> {
    let mut draws = Vec::new();
    let mut bound = false;
    let mut depth = 0usize;
    let mut start = part.start;
    for raw in model.text(part)?.split_inclusive('\n') {
        let at = start + raw.len() - raw.trim_start().len();
        start += raw.len();
        let line = raw.split(';').next()?.trim().to_ascii_lowercase();
        if line.is_empty() || line.starts_with('[') {
            continue;
        }
        if line.starts_with("if ") {
            depth = depth.checked_add(1)?;
            continue;
        }
        if line == "endif" {
            depth = depth.checked_sub(1)?;
            continue;
        }
        if line == "else" || line.starts_with("else if ") {
            if depth == 0 {
                return None;
            }
            continue;
        }
        let (key, value) = line.split_once('=')?;
        match (key.trim(), value.trim()) {
            ("ib", _) if !bound && draws.is_empty() && depth == 0 => bound = true,
            ("drawindexed", value) if bound => {
                let mut args = value.split(',').map(str::trim);
                let count = args.next()?.parse::<usize>().ok()?;
                let first = args.next()?.parse::<usize>().ok()?;
                if count == 0
                    || !count.is_multiple_of(3)
                    || args.next()? != "0"
                    || args.next().is_some()
                {
                    return None;
                }
                draws.push(Call {
                    count,
                    first,
                    depth,
                    at,
                });
            }
            ("hash" | "match_first_index" | "match_index_count", _) if draws.is_empty() => {}
            ("run", r"commandlist\zzmi\settextures" | r"commandlist\rabbitfx\run")
                if draws.is_empty() => {}
            (k, _)
                if draws.is_empty()
                    && (k.starts_with(r"resource\zzmi\")
                        || k.starts_with(r"$\rabbitfx\")
                        || k == "ps-t17") => {}
            _ => return None,
        }
    }
    let tail = draws.pop()?;
    let first = draws.first()?;
    if depth != 0
        || tail.depth != 0
        || first.depth != 0
        || draws.len() < 2
        || first.first != 0
        || tail.count != first.count
        || tail.first != total
    {
        return None;
    }
    draws.sort_unstable_by_key(|d| d.first);
    let mut end = 0;
    for draw in draws {
        if draw.first != end {
            return None;
        }
        end = end.checked_add(draw.count)?;
    }
    (end == total).then_some(tail)
}

impl Model<'_> {
    pub(super) fn duplicate_candidate(&self, p: &Profile) -> bool {
        p.parts.len() > 1
            && self.by_hash.get(p.ib).is_some_and(|hooks| {
                hooks.len() == p.parts.len() + 1
                    && hooks.iter().any(|&i| {
                        let s = &self.all[i];
                        s.has("ib")
                            && s.fields
                                .iter()
                                .filter(|(k, _, _)| k == "drawindexed")
                                .nth(2)
                                .is_some()
                    })
            })
    }

    pub(super) fn trailing_duplicate(&self, p: &Profile) -> Option<(Vec<u8>, String)> {
        if !self.duplicate_candidate(p) || self.by_hash.contains_key(p.position) {
            return None;
        }
        let blend = self.single(p.blend)?;
        let uv = self.single(p.uv)?;
        let (skin, fmt) = p.layout()?;
        let n = self.stream(blend.value("vb0"), &[40])?;
        if self.stream(blend.value("vb2"), &[skin])? != n
            || self.stream(uv.value("vb1"), &[migrate::width(fmt)])? != n
            || draw_count(blend.value("draw"))? != n
            || numeric(self.single(p.output)?.value("override_vertex_count"))? != n
        {
            return None;
        }
        for &idx in self.by_hash.get(p.ib)? {
            let part = &self.all[idx];
            if self.part_matches(p, part) != Some(0) || part.one("ib").is_none() {
                continue;
            }
            let binding = part.value("ib");
            let (path, total) = self.full_index_file(binding)?;
            let tail = partition(self, part, total)?;
            let mut trial = self.data.to_vec();
            if !splice(
                &mut trial,
                vec![(tail.at..tail.at, "; Mod Station retired · ".to_owned())],
            ) {
                return None;
            }
            let all = sections(&trial);
            let model = Model::new(self.dir, &trial, &all, self.staged);
            let draws = model.draws(p)?;
            let common = draws.common?;
            if !draws.complete
                || !common.value("drawindexed").is_empty()
                || common.fields.len() != 2
            {
                return None;
            }
            let plan = model.plan(p, false)?;
            if plan.n != n || plan.high + 1 != n || !plan.edits.is_empty() {
                return None;
            }
            // Reject gaps in the exported vertices, invalid triangles, or
            // a second IB that might also refer to the purported tail.
            let mut combined = Vec::new();
            let mut seen = HashSet::new();
            for entry in &draws.parts {
                let name = entry.body.one("ib")?.0;
                let (file, count) = model.full_index_file(name)?;
                if !seen.insert(file.clone()) || (file == path && count != total) {
                    return None;
                }
                let width = mesh::index_width(model.get(name)?)?;
                let bytes = fs::read(file).ok()?;
                if bytes.len() != count.checked_mul(width)?
                    || combined.len().checked_add(count.checked_mul(4)?)? > 32_000_000
                {
                    return None;
                }
                match width {
                    2 => {
                        for raw in bytes.chunks_exact(2) {
                            let index = u16::from_le_bytes(raw.try_into().ok()?) as u32;
                            combined.extend_from_slice(&index.to_le_bytes());
                        }
                    }
                    4 => combined.extend_from_slice(&bytes),
                    _ => return None,
                }
            }
            ranges::full_coverage(&combined, 4, n)?;
            return Some((
                trial,
                format!(
                    "{} · retired a duplicate draw of {} indices starting at the end of the {total}-index buffer · kept every toggle and valid draw",
                    p.label, tail.count
                ),
            ));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(root: &Path) -> Result<String> {
        let mut data = String::from(
            "[TextureOverrideBodyBlend]\nhash=2cb26d03\nhandling=skip\nvb2=ResourceBlend\nif DRAW_TYPE == 1\nvb0=ResourcePosition\ndraw=12,0\nendif\n[TextureOverrideBodyTexcoord]\nhash=29cd94d6\nvb1=ResourceTexcoord\n[TextureOverrideBodyVertexLimitRaise]\nhash=59b61855\noverride_vertex_count=12\noverride_byte_stride=40\n[TextureOverrideBodyIB]\nhash=e3ee72d9\nhandling=skip\n",
        );
        for (role, stride) in [("Position", 40), ("Texcoord", 20), ("Blend", 32)] {
            fs::write(root.join(format!("{role}.buf")), vec![0; 12 * stride])?;
            data +=
                &format!("[Resource{role}]\ntype=Buffer\nstride={stride}\nfilename={role}.buf\n")
        }
        for (part, offset, indices, calls) in [
            (
                "A",
                0,
                0u32..6,
                "drawindexed = 3, 0, 0\nif $goggles == 1\n drawindexed = 3, 3, 0\nendif\n  drawindexed = 3, 6, 0 ; extra",
            ),
            ("B", 46062, 6..9, "drawindexed=3,0,0"),
            ("C", 55185, 9..12, "drawindexed=3,0,0"),
        ] {
            fs::write(
                root.join(format!("{part}.ib")),
                indices.flat_map(u32::to_le_bytes).collect::<Vec<_>>(),
            )?;
            data += &format!(
                "[TextureOverrideBody{part}]\nhash=e3ee72d9\nmatch_first_index={offset}\nib=Resource{part}\n{calls}\n[Resource{part}]\ntype=Buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename={part}.ib\n"
            );
        }
        Ok(data)
    }
    fn run(root: &Path, data: &str) -> String {
        let mut trial = data.as_bytes().to_vec();
        let mut report = Report::default();
        super::super::apply(&root.join("test.ini"), &mut trial, &mut report, &[]);
        String::from_utf8(trial).unwrap()
    }
    #[test]
    fn only_a_proven_duplicate_beyond_all_alternatives_is_retired() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = &dir.path().canonicalize()?;
        let input = fixture(root)?.replace('\n', "\r\n");
        let out = run(root, &input);
        assert_eq!(
            out,
            input.replace(
                "  drawindexed = 3, 6, 0",
                "  ; Mod Station retired · drawindexed = 3, 6, 0"
            )
        );
        assert_eq!(out, run(root, &out));
        Ok(())
    }
    #[test]
    fn never_guess_after_a_gap_custom_command_partial_or_guarded_draw() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = &dir.path().canonicalize()?;
        let input = fixture(root)?;
        for (old, new) in [
            ("3, 3, 0", "3, 0, 0"),
            ("3, 6, 0", "3, 9, 0"),
            ("3, 6, 0", "6, 6, 0"),
            ("3, 6, 0", "3, 6, 1"),
            ("endif\n  drawindexed", "  drawindexed"),
            (
                "endif\n  drawindexed",
                "endif\nrun=CommandListCustom\n  drawindexed",
            ),
            ("3, 6, 0", "3, 6, 0\nib=ResourceB"),
            ("  drawindexed", "if $option == 1\n  drawindexed"),
            ("46062", "46061"),
            ("stride=20", "stride=24"),
            ("override_vertex_count=12", "override_vertex_count=13"),
        ] {
            let changed = input.replace(old, new);
            assert_eq!(run(root, &changed), changed, "{old} -> {new}");
        }
        fs::write(root.join("B.ib"), [0u8; 12])?;
        assert_eq!(run(root, &input), input);
        Ok(())
    }
}
