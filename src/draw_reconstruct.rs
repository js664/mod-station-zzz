//! Recover a damaged conventional export using the surviving independent
//! hooks and the actual buffers. Reparse and prove the candidate before
//! allowing the normal migration pipeline to see a single changed byte.
use super::*;

fn safe_id(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.'))
}

impl Model<'_> {
    // A surviving UV hook, exact output allocation and complete indexed
    // draws can identify an orphaned position/skin pair without a mod ID.
    fn missing_blend(&self, p: &Profile, audit: &Audit) -> Option<(Edits, String)> {
        let (32, fmt) = p.layout()? else { return None };
        if p.position == "-"
            || self.by_hash.contains_key(p.position)
            || audit.override_ids.contains(p.position)
            || audit.override_ids.contains(p.blend)
            || self.by_hash.contains_key(p.blend)
            || PROFILES.iter().any(|q| {
                q.uv == p.uv
                    && q.ib == p.ib
                    && q.output == p.output
                    && (q.blend != p.blend
                        || q.position != p.position
                        || q.parts != p.parts
                        || q.layout() != p.layout())
            })
        {
            return None;
        }
        let uv = self.single(p.uv)?;
        let stem = uv.name.strip_suffix("texcoord")?;
        let tag = stem.strip_prefix("textureoverride")?;
        if !safe_id(tag)
            || audit.names.contains(&format!("{stem}blend"))
            || audit.names.contains(&format!("{stem}position"))
            || self.by_name.contains_key(format!("{stem}blend").as_str())
        {
            return None;
        }
        let pos = format!("resource{tag}position");
        let skin = format!("resource{tag}blend");
        let tex = format!("resource{tag}texcoord");
        let out = self.single(p.output)?;
        self.plain(uv)?;
        self.plain(out)?;
        if out.name != format!("{stem}vertexlimitraise")
            || out.fields.len() != 3
            || out.one("override_byte_stride")?.0 != "40"
            || uv.fields.len() != 2
            || uv.one("vb1")?.0 != tex
            || audit.resource_refs.contains_key(&pos)
            || audit.resource_refs.contains_key(&skin)
            || audit.resource_refs.get(&tex) != Some(&1)
            || self
                .by_hash
                .get(p.ib)?
                .iter()
                .any(|&i| !self.all[i].name.starts_with(stem))
        {
            return None;
        }
        for name in [&pos, &skin, &tex] {
            let resource = self.get(name)?;
            self.plain(resource)?;
            if resource.fields.len() != 3 || resource.value("type") != "buffer" {
                return None;
            }
        }
        let n = self.stream(&pos, &[40])?;
        if n != numeric(out.one("override_vertex_count")?.0)?
            || n != self.stream(&tex, &[migrate::width(fmt)])?
            || n != self.stream(&skin, &[32])?
        {
            return None;
        }
        let text=format!("\n[{stem}blend]\nhash = {}\nhandling = skip\nvb2 = {skin}\nif DRAW_TYPE == 1\n    vb0 = {pos}\n    draw = {n}, 0\nendif\n",p.blend).replace('\n',self.eol);
        let mut candidate = self.data.to_vec();
        candidate.extend_from_slice(text.as_bytes());
        let all = sections(&candidate);
        let m = Model::new(self.dir, &candidate, &all, self.staged);
        let draws = m.draws(p)?;
        if !draws.complete || draws.high.checked_add(1)? != n || m.plan(p, false)?.n != n {
            return None;
        }
        let end = self.data.len();
        Some((
            vec![(end..end, text)],
            format!(
                "{} · reconstructed missing blend hook · {n} vertices",
                p.label
            ),
        ))
    }

    fn rebuild_export(&self, p: &Profile, audit: &Audit) -> Option<(Edits, String)> {
        let hook = self.single(p.blend)?;
        let stem = hook.name.strip_suffix("blend")?;
        if !safe_id(stem)
            || !self.matched_skin(p, &[])
            || p.position == "-"
            || self.by_hash.contains_key(p.position)
        {
            return None;
        }
        let resource = stem.strip_prefix("textureoverride")?;
        let root = format!("resource{resource}");
        let vb0 = format!("{root}position");
        let vb2 = format!("{root}blend");
        let tex = format!("{root}texcoord");
        let uv_name = format!("{stem}texcoord");
        let output = self.get(&format!("{stem}vertexlimitraise"))?;
        let (skin, fmt) = p.layout()?;
        // Compact streams can use the same historical ID rules when the
        // skin pass is intact. Do not synthesize missing compact bindings.
        if (skin != 32
            && (!matches!(skin, 4 | 16)
                || !hook.has("vb0")
                || !hook.has("vb2")
                || !hook.has("draw")
                || self.get(&uv_name)?.value("vb1") != tex))
            || hook.value("handling") != "skip"
            || hook.has("vb0") && hook.value("vb0") != vb0
            || hook.has("vb2") && hook.value("vb2") != vb2
            || hook.has("run")
            || hook.has("vb1") && hook.value("vb1") != tex
            || self.plain(output).is_none()
            || output.value("override_byte_stride") != "40"
        {
            return None;
        }
        let n = self.stream(&vb0, &[40])?;
        if n > 2_000_000
            || self.stream(&vb2, &[skin])? != n
            || self.stream(&tex, &[migrate::width(fmt)])? != n
            || numeric(output.value("override_vertex_count"))? != n
        {
            return None;
        }
        let mut edits = vec![];
        let mut fixes = vec![];
        let nl = self.eol;
        let check_hash =
            |s: &Section, role: &str, target: &str, changes: &mut Edits| -> Option<bool> {
                let (old, at) = s.one("hash")?;
                if old == target {
                    return Some(false);
                }
                if audit.override_ids.contains(target)
                    || self.by_hash.contains_key(target)
                    || !recipes::PACK
                        .aliases
                        .iter()
                        .any(|a| a.profile == p.label && a.role == role && a.old == old)
                {
                    return None;
                }
                changes.push((at, target.into()));
                Some(true)
            };
        if check_hash(output, "output", p.output, &mut edits)? {
            fixes.push("output ID")
        }
        if let Some(uv) = self.get(&uv_name) {
            self.plain(uv)?;
            if check_hash(uv, "uv", p.uv, &mut edits)? {
                fixes.push("UV ID")
            }
            if uv.has("vb1") {
                if uv.value("vb1") != tex {
                    return None;
                }
            } else if uv.fields.len() == 1 {
                let at = self.span(uv)?.end;
                edits.push((at..at, format!("{nl}vb1 = {tex}{nl}")));
                fixes.push("UV binding")
            } else {
                return None;
            }
        } else {
            if audit.names.contains(&uv_name)
                || audit.override_ids.contains(p.uv)
                || self.by_hash.contains_key(p.uv)
                || audit.resource_refs.contains_key(&tex)
                || self.by_name.contains_key(uv_name.as_str())
            {
                return None;
            }
            let at = self.data.len();
            edits.push((
                at..at,
                format!("{nl}[{uv_name}]{nl}hash = {}{nl}vb1 = {tex}{nl}", p.uv),
            ));
            fixes.push("UV hook")
        }
        // Only reconstruct missing commands inside an exact, single skin pass.
        if !hook.has("vb2") || !hook.has("draw") || !hook.has("vb0") {
            let cmd: Vec<_> = self
                .lines(hook)?
                .iter()
                .map(|s| s.replace([' ', '\t'], ""))
                .collect();
            let mut expected = vec![format!("hash={}", p.blend), "handling=skip".into()];
            if hook.has("vb2") {
                expected.push(format!("vb2={vb2}"))
            }
            expected.push("ifdraw_type==1".into());
            if hook.has("vb0") {
                expected.push(format!("vb0={vb0}"))
            } else if !hook.has("vb2")
                || !hook.has("draw")
                || audit.resource_refs.contains_key(&vb0)
            {
                return None;
            }
            if hook.has("draw") {
                expected.push(format!("draw={n},0"))
            }
            expected.push("endif".into());
            if cmd != expected {
                return None;
            }
            if !hook.has("vb2") {
                let at = self.insertion(hook, "handling")?;
                edits.push((at..at, format!("vb2 = {vb2}{nl}")));
                fixes.push("skin binding")
            }
            if !hook.has("vb0") {
                let draw = hook.one("draw")?.1;
                let start = self.data[..draw.start].iter().rposition(|b| *b == 10)? + 1;
                edits.push((start..start, format!("    vb0 = {vb0}{nl}")));
                fixes.push("position binding")
            }
            if !hook.has("draw") {
                let at = self.insertion(hook, "vb0")?;
                edits.push((at..at, format!("    draw = {n}, 0{nl}")));
                fixes.push("skin draw")
            }
        } else if draw_count(hook.value("draw"))? != n {
            return None;
        }
        let mut source_ib = p.ib;
        if !self.by_hash.contains_key(p.ib) {
            let mut found = None;
            for a in recipes::PACK
                .aliases
                .iter()
                .filter(|a| a.profile == p.label && a.role == "ib")
            {
                let Some(ids) = self.by_hash.get(a.old.as_str()) else {
                    continue;
                };
                if found.replace(a.old.as_str()).is_some() {
                    return None;
                }
                for &i in ids {
                    let s = &self.all[i];
                    if !s.name.starts_with(stem) || !check_hash(s, "ib", p.ib, &mut edits)? {
                        return None;
                    }
                }
            }
            source_ib = found?;
            fixes.push("index ID");
        }
        // A partially converted outfit may have both a stale IB and its old
        // draw filters. Stage them together so validation sees one coherent
        // revision. For current IDs, require the full historical pair.
        if let Some(ids) = self.by_hash.get(source_ib) {
            for &i in ids {
                let part = &self.all[i];
                if !part.name.starts_with(stem)
                    || !part.has("match_first_index")
                    || (source_ib == p.ib && !part.has("match_index_count"))
                    || self.part_matches(p, part).is_some()
                {
                    continue;
                }
                let (first, a) = part.one("match_first_index")?;
                let start = numeric(first)?;
                let count = if part.has("match_index_count") {
                    let (value, range) = part.one("match_index_count")?;
                    Some((numeric(value)?, range))
                } else {
                    None
                };
                if part.has("match_last_index") {
                    return None;
                }
                let mut targets = HashSet::new();
                for rev in migrate::HISTORY.iter().filter(|r| {
                    r.now.label == p.label
                        && r.split == "same"
                        && r.then.parts.len() == p.parts.len()
                        && r.joints.is_empty()
                        && (if source_ib == p.ib {
                            r.from == r.to
                        } else {
                            r.then.ib == source_ib
                        })
                }) {
                    for (j, &(old, len)) in rev.then.parts.iter().enumerate() {
                        if old == start && count.as_ref().is_none_or(|(n, _)| *n == len) {
                            targets.insert(p.parts[j]);
                        }
                    }
                }
                if targets.len() != 1 {
                    return None;
                }
                let &(new_start, length) = targets.iter().next()?;
                if new_start != start {
                    edits.push((a, new_start.to_string()))
                }
                if let Some((n, range)) = count
                    && length != n
                {
                    edits.push((range, length.to_string()))
                }
                if !fixes.contains(&"index filters") {
                    fixes.push("index filters")
                }
            }
        }
        if fixes.is_empty() {
            return None;
        }
        let mut candidate = self.data.to_vec();
        if !splice(&mut candidate, edits.clone()) {
            return None;
        }
        let all = sections(&candidate);
        let m = Model::new(self.dir, &candidate, &all, self.staged);
        let d = m.draws(p)?;
        if !d.complete || d.high.checked_add(1)? != n || m.plan(p, false)?.n != n {
            return None;
        }
        Some((
            edits,
            format!(
                "{} · reconstructed {} · {n} vertices",
                p.label,
                fixes.join(", ")
            ),
        ))
    }
}

pub(crate) fn apply(
    path: &Path,
    data: &mut Vec<u8>,
    staged: &[(PathBuf, Vec<u8>)],
    audit: &mut Audit,
) {
    let Some(dir) = path.parent() else { return };
    let all = sections(data);
    let model = Model::new(dir, data, &all, staged);
    let mut edits = vec![];
    let mut labels = vec![];
    let mut seen = HashSet::new();
    let mut accepted = HashSet::new();
    for p in PROFILES.iter() {
        let has_ib = model.by_hash.contains_key(p.ib);
        let has_output = model.by_hash.contains_key(p.output);
        let plan = if model.by_hash.contains_key(p.blend)
            && (has_output || has_ib || model.by_hash.contains_key(p.uv))
        {
            model.rebuild_export(p, audit)
        } else if has_ib && has_output && model.by_hash.contains_key(p.uv) {
            model.missing_blend(p, audit)
        } else {
            None
        };
        if let Some((mut changes, description)) = plan {
            // Some skins literally share a component. An identical four-ID
            // tuple implies the same positions, part filters and layout.
            if !accepted.insert([p.blend, p.uv, p.ib, p.output]) {
                continue;
            }
            if !seen.insert(p.blend) || !seen.insert(p.uv) {
                return;
            }
            edits.append(&mut changes);
            labels.push(description)
        }
    }
    if edits.is_empty() || !splice(data, edits) {
        return;
    }
    for note in labels {
        audit.report.lines.push(format!("Change   {note}"));
        audit.report.fixes += 1;
        audit.report.draw_fixes += 1;
    }
}
