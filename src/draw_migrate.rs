//! Historical skin, UV and index layouts. The unit of repair here is a
//! complete component: a lone hash never authorizes a skeleton conversion.
//! Source buffers are immutable, including when several LODs share a file.
use super::*;
#[path = "draw_retired.rs"]
mod retired;
#[path = "draw_rigid.rs"]
mod rigid;

pub(super) struct Revision {
    pub(super) now: &'static Profile,
    pub(super) then: Profile,
    pub(super) from: &'static str,
    pub(super) to: &'static str,
    pub(super) split: &'static str,
    pub(super) joints: Vec<(u32, u32)>,
}
pub(super) static HISTORY: LazyLock<Vec<Revision>> = LazyLock::new(|| {
    include_str!("outfit_history.txt")
        .lines()
        .map(|line| {
            let [
                name,
                part,
                position,
                blend,
                uv,
                ib,
                output,
                from,
                to,
                offsets,
                split,
                indices,
            ]: [&str; 12] = line
                .split_ascii_whitespace()
                .collect::<Vec<_>>()
                .try_into()
                .unwrap();
            let label = format!("{name} {part}");
            let now = PROFILES.iter().find(|p| p.label == label).unwrap();
            let parts = offsets
                .split(',')
                .map(|v| {
                    let (l, r) = v.split_once(':').unwrap();
                    (l.parse().unwrap(), r.parse().unwrap())
                })
                .collect();
            let joints = indices
                .split(',')
                .filter_map(|v| v.split_once(':'))
                .map(|(l, r)| (l.parse().unwrap(), r.parse().unwrap()))
                .collect();
            Revision {
                now,
                then: Profile {
                    label,
                    position,
                    blend,
                    uv,
                    ib,
                    output,
                    parts,
                },
                from,
                to,
                split,
                joints,
            }
        })
        .collect()
});

pub(super) fn width(fmt: &str) -> usize {
    fmt.bytes()
        .map(|b| match b {
            b'F' => 16,
            b'f' => 8,
            b'C' | b'h' => 4,
            b'-' => 0,
            _ => unreachable!(),
        })
        .sum()
}

// C = normalized RGBA8, F = RGBA32F. h/f are half/float UV pairs.
// The original layouts are from the same commit as their mesh IDs.
fn transcode(bytes: &[u8], from: &str, to: &str) -> Option<Vec<u8>> {
    let step = width(from);
    if step == 0 || bytes.is_empty() || bytes.len() % step != 0 || from.len() > to.len() {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / step * width(to));
    for row in bytes.chunks_exact(step) {
        let mut i = 0;
        for (j, b) in to.bytes().enumerate() {
            let a = from.as_bytes().get(j).copied().unwrap_or(b'-');
            let size = match a {
                b'C' | b'h' => 4,
                b'F' => 16,
                b'f' => 8,
                b'-' => 0,
                _ => return None,
            };
            let src = row.get(i..i + size)?;
            i += size;
            match (a, b) {
                (b'C', b'F') => {
                    for v in src {
                        out.extend((*v as f32 / 255.0).to_le_bytes());
                    }
                }
                (b'F', b'C') => {
                    for c in src.chunks_exact(4) {
                        let f = f32::from_le_bytes(c.try_into().ok()?);
                        if !(0.0..=1.0).contains(&f) {
                            return None;
                        }
                        out.push((f * 255.0).round() as u8);
                    }
                }
                (b'h', b'f') => {
                    for h in src.chunks_exact(2) {
                        out.extend(uv::widen(h)?);
                    }
                }
                (b'-', b'f') => out.extend([0; 8]),
                (b'-', b'h') => out.extend([0; 4]),
                _ if a == b => out.extend_from_slice(src),
                _ => return None,
            }
        }
        if i != step {
            return None;
        }
    }
    (out.len() == bytes.len() / step * width(to)).then_some(out)
}

pub(super) fn remap(bytes: &mut [u8], joints: &[(u32, u32)]) -> Option<usize> {
    if bytes.is_empty() || bytes.len() % 32 != 0 {
        return None;
    }
    let mut edits = 0;
    for row in bytes.chunks_exact_mut(32) {
        let start = edits;
        let mut sum = 0.0;
        for i in 0..4 {
            let weight = f32::from_le_bytes(row[i * 4..i * 4 + 4].try_into().ok()?);
            if !(0.0..=1.0).contains(&weight) {
                return None;
            }
            sum += weight;
            let index = &mut row[16 + i * 4..20 + i * 4];
            let old = u32::from_le_bytes((&*index).try_into().ok()?);
            if weight == 0.0 {
                continue;
            }
            if old > 1024 {
                return None;
            }
            let Some(&(_, new)) = joints.iter().find(|(k, _)| *k == old) else {
                continue;
            };
            // A removed joint has no valid destination; never emit the
            // community table's sentinel as an actual skeleton index.
            if new == 669 {
                return None;
            }
            index.copy_from_slice(&new.to_le_bytes());
            edits += 1;
        }
        // Four-influence exports sometimes retain only part of the original
        // weight sum. Permute the joint IDs without normalizing or losing any
        // of the author's weights.
        // Some additive exports store an independent secondary influence.
        // This is an ID permutation only. Preserve those values exactly.
        // A rigid attachment may also have an almost unweighted seam. It
        // does not block the rest of the skin if the row is bit-identical.
        if sum > 2.001 || (sum < 0.5 && edits != start) {
            return None;
        }
    }
    Some(edits)
}
#[derive(Default)]
pub(super) struct ChangeSet {
    pub(super) lines: Edits,
    pub(super) files: Vec<(PathBuf, Vec<u8>)>,
    pub(super) notes: Vec<String>,
}

impl Model<'_> {
    pub(super) fn revised_stream(
        &self,
        res: &Section,
        binding: &Section,
        key: &str,
        stride: usize,
        buf: Vec<u8>,
        job: &mut ChangeSet,
    ) -> Option<()> {
        if !res.name.starts_with("resource")
            || binding.value(key) != res.name
            || !res.has("filename")
        {
            return None;
        }
        let mut tag = if key == "vb2" { "blend" } else { "uv" };
        if stride == 48 {
            tag = "face";
        }
        let file = tempfile::Builder::new()
            .prefix(&format!("modstation-{tag}-"))
            .suffix(".buf")
            .tempfile_in(self.dir)
            .ok()?;
        let path = file.path().to_owned();
        drop(file);
        let name = path.file_name()?.to_str()?;
        let refs = self
            .all
            .iter()
            .flat_map(|x| &x.fields)
            .filter(|(_, v, _)| v == &res.name)
            .count();
        let same_readers = key == "vb1" && self.uv_consumers(binding, &res.name, stride);
        if refs > 1 && !same_readers {
            // Shared LOD overrides may still consume the old representation.
            // Isolate only the verified binding and leave all other readers alone.
            self.plain(res)?;
            if res.fields.len() != 3 || res.value("type") != "buffer" {
                return None;
            }
            let label = format!("{}.modstation.{tag}", res.name);
            if self.by_name.contains_key(label.as_str()) {
                return None;
            }
            let nl = self.eol;
            let at = self.data.len();
            job.lines.push((
                at..at,
                format!(
                    "{nl}[{label}]{nl}type = Buffer{nl}stride = {stride}{nl}filename = {name}{nl}"
                ),
            ));
            job.lines.push((binding.one(key)?.1, label));
        } else {
            job.lines.push((res.one("filename")?.1, name.into()));
            if res.value("stride") != stride.to_string() {
                job.lines.push((res.one("stride")?.1, stride.to_string()));
            }
        }
        job.files.push((path, buf));
        Some(())
    }
    // If a second binding on the same component directly supplies the old
    // stream during indexed draws, changing the UV listener alone is wrong.
    // Share the private replacement only between verified same-format readers.
    fn uv_consumers(&self, binding: &Section, name: &str, stride: usize) -> bool {
        let Some(profile) = PROFILES.iter().find(|p| {
            p.uv == binding.value("hash")
                && self.by_hash.contains_key(p.ib)
                && p.layout().is_some_and(|l| width(l.1) == stride)
        }) else {
            return false;
        };
        let owner = profile.label.split_whitespace().next().unwrap();
        for other in self.all.iter().filter(|s| s.start != binding.start) {
            for (key, value, _) in &other.fields {
                if value != name {
                    continue;
                }
                if key != "vb1" {
                    return false;
                }
                if other.value("hash") == profile.blend && other.has("draw") {
                    continue;
                }
                if !PROFILES.iter().any(|q| {
                    q.ib == other.value("hash")
                        && q.label.split_whitespace().next() == Some(owner)
                        && q.layout().is_some_and(|l| width(l.1) == stride)
                        && self.part_matches(q, other).is_some()
                }) {
                    return false;
                }
            }
        }
        true
    }
    fn ellen_compact(&self, uv: &Section, n: usize) -> bool {
        if uv.value("hash") != "5c33833e" || n == 0 || n > 2_000_000 {
            return false;
        }
        let Some(res) = self.get(uv.value("vb1")) else {
            return false;
        };
        if self.stream(&res.name, &[24]) != Some(n) {
            return false;
        }
        let Some(path) = local(self.dir, res) else {
            return false;
        };
        let Ok(raw) = fs::read(path) else {
            return false;
        };
        // An early exporter wrote white float4 + half2 + 4 zero bytes.
        // Never reinterpret current, packed Chfhh data merely by length.
        raw.len() == 24 * n
            && raw.chunks_exact(24).all(|row| {
                row[..16] == [0, 0, 128, 63].repeat(4)
                    && row[20..] == [0; 4]
                    && row[16..20].chunks_exact(2).all(|h| uv::widen(h).is_some())
            })
    }

    pub(super) fn update_uv(
        &self,
        uv: &Section,
        from: &str,
        to: &str,
        n: usize,
        job: &mut ChangeSet,
    ) -> Option<()> {
        let res = self.get(uv.value("vb1"))?;
        let stride = res.value("stride").parse::<usize>().ok()?;
        if self.stream(&res.name, &[stride])? != n || n > 2_000_000 || stride > 64 {
            return None;
        }
        // The July 2024 compact exporter omitted the middle float2.
        // Preserve the two half UV pairs, default only absent channels.
        let format = match (from, stride) {
            ("Chfh", 12) => "Ch-h",
            ("Chfh", 16) => "Chf",
            ("Chfh", 24) if to == "Cfff" => "Chfhh",
            ("Fhfh", 24) => "Fh-h",
            ("Fhfhh", 24) if self.ellen_compact(uv, n) => "Fh-h",
            ("Cffff", 20) => "Cf-f",
            ("Cffff", 28) => "Cfff",
            _ if width(from) == stride => from,
            _ if width(to) == stride && width(from) != width(to) => to,
            _ => return None,
        };
        if format == to {
            return Some(());
        }
        let bytes = fs::read(local(self.dir, res)?).ok()?;
        if bytes.len() != stride * n {
            return None;
        }
        let converted = if format == "Chfhh" && to == "Cfff" {
            // The old exporter sometimes appended an unused half2 (0,1).
            // Do not discard any channel containing actual varying data.
            if !bytes.chunks_exact(24).all(|row| row[20..] == [0, 0, 0, 60]) {
                return None;
            }
            let trimmed: Vec<u8> = bytes
                .chunks_exact(24)
                .flat_map(|row| row[..20].iter().copied())
                .collect();
            transcode(&trimmed, "Chfh", to)?
        } else {
            transcode(&bytes, format, to)?
        };
        self.revised_stream(res, uv, "vb1", width(to), converted, job)?;
        job.notes.push(format!(
            "UV stride {stride} → {} for {n} vertices{}",
            width(to),
            if format.len() < to.len() || format.contains('-') {
                " (absent UV channels zero-filled)"
            } else {
                ""
            }
        ));
        Some(())
    }
}

impl<'a> Model<'a> {
    fn choose(&self, old: &'static str, new: &'static str) -> Option<&'static str> {
        match (
            self.by_hash.contains_key(old),
            self.by_hash.contains_key(new),
        ) {
            (true, true) if old != new => None,
            (true, _) => Some(old),
            _ => Some(new),
        }
    }

    pub(super) fn texture_source(&self, h: &str) -> Option<&'a Section> {
        if let Some(s) = self.single(h) {
            return Some(s);
        }
        let mut source = None;
        for &idx in self.by_hash.get(h)? {
            let s = self.get(&self.all[idx].name)?;
            if s.has("vb1") {
                if source.replace(s).is_some() {
                    return None;
                }
            } else {
                self.plain(s)?;
                if s.value("run") != r"commandlist\rabbitfx\run"
                    || s.value("match_first_index") != "0"
                    || s.fields.iter().any(|(k, _, _)| {
                        !matches!(k.as_str(), "run" | "hash" | "match_first_index" | "ps-t17")
                            && !k.starts_with(r"$\rabbitfx\")
                    })
                {
                    return None;
                }
            }
        }
        source
    }
    fn migrate(&self, rev: &Revision) -> Option<ChangeSet> {
        let old = &rev.then;
        let now = rev.now;
        let pos = self.choose(old.position, now.position)?;
        let mut blend = self.choose(old.blend, now.blend)?;
        // Some earlier fixers updated Position and UV but left the dormant
        // Blend section two versions behind. Treat it as one revision only
        // when both revisions share the identical joint permutation.
        let mut stale_peer = false;
        if !rev.joints.is_empty() && !self.by_hash.contains_key(blend) {
            let mut candidates = HISTORY
                .iter()
                .filter(|r| {
                    r.then.label == old.label
                        && r.joints == rev.joints
                        && r.then.blend != now.blend
                        && self.by_hash.contains_key(r.then.blend)
                })
                .map(|r| r.then.blend)
                .collect::<HashSet<_>>();
            if candidates.len() > 1 {
                return None;
            }
            if let Some(h) = candidates.drain().next() {
                let passive = self.single(h)?;
                if passive.fields.len() != 1 || !passive.name.ends_with("blend") {
                    return None;
                }
                blend = h;
                stale_peer = true;
            }
        }
        let uv = self.choose(old.uv, now.uv)?;
        let ib = self.choose(old.ib, now.ib)?;
        let out = self.choose(old.output, now.output)?;
        let hooks = [
            (pos, now.position),
            (blend, now.blend),
            (uv, now.uv),
            (ib, now.ib),
            (out, now.output),
        ];
        if !hooks.iter().any(|(a, b)| a != b) {
            return None;
        }
        let hook = self
            .single(pos)
            .filter(|s| s.has("draw"))
            .or_else(|| self.single(blend))?;
        let body = self.resolve(hook, "draw")?;
        let tex = self.texture_source(uv)?;
        if hook.start != body.start
            || hook.value("handling") != "skip"
            || hook.has("match_first_index")
            || tex.has("match_first_index")
            || tex.has("match_index_count")
            || !tex.has("vb1")
        {
            return None;
        }
        let vb = body.value("vb0");
        let skin = body.value("vb2");
        if vb.strip_suffix("position")? != skin.strip_suffix("blend")? {
            return None;
        }
        let n = self.stream(vb, &[40])?;
        let requested = draw_count(body.value("draw"))?;
        if self.stream(skin, &[now.skin_stride()])? != n || requested == 0 || requested > 2_000_000
        {
            return None;
        }
        for h in [pos, blend] {
            if !self.by_hash.contains_key(h) {
                continue;
            }
            let s = self.single(h)?;
            if s.start != hook.start {
                self.plain(s)?;
                if s.fields.len() != 1
                    || !s
                        .name
                        .ends_with(if h == pos { "position" } else { "blend" })
                {
                    return None;
                }
            }
        }
        let limit = self.single(out);
        if let Some(s) = limit {
            self.plain(s)?;
            if s.fields.iter().any(|(k, _, _)| {
                !matches!(
                    k.as_str(),
                    "hash" | "override_vertex_count" | "override_byte_stride" | "match_priority"
                )
            }) {
                return None;
            }
        } else if self.by_hash.contains_key(out)
            || !self.by_hash.contains_key(pos)
            || !self.by_hash.contains_key(blend)
        {
            return None;
        }

        let source = Profile {
            label: String::new(),
            position: pos,
            blend,
            uv,
            ib,
            output: out,
            parts: old.parts.clone(),
        };
        let draws = self.draws(&source)?;
        if !draws.complete || draws.high >= n {
            return None;
        }
        let mut job = ChangeSet::default();
        if requested != n {
            if draws.high.checked_add(1)? != n
                || !hook.name.ends_with("position")
                || limit.is_some_and(|s| {
                    s.has("override_vertex_count")
                        && s.value("override_vertex_count") != n.to_string()
                        && s.value("override_vertex_count") != requested.to_string()
                })
            {
                return None;
            }
            let gate = self.export_gate(hook)?;
            if !gate.is_empty() && self.export_gate(draws.common?)? != gate {
                return None;
            }
            job.lines.push((body.one("draw")?.1, format!("{n}, 0")));
            job.notes.push(format!("draw {requested} → {n} vertices"));
        }
        if old.label == "Belle Body" {
            self.body_bindings(body, tex, n, &mut job)?;
        } else {
            self.update_uv(tex, rev.from, rev.to, n, &mut job)?;
        }
        if old.label != "Belle Body" && !rev.joints.is_empty() {
            // The old sentinel must still be present. Updating unrelated IDs
            // should not remap an already converted joint table a second time.
            if !match old.label.as_str() {
                "Grace Body" => pos == old.position,
                "Ellen Hair" => {
                    blend == old.blend
                        || stale_peer && uv == old.uv && ib == old.ib && out == old.output
                        || (!self.by_hash.contains_key(blend)
                            && hook.value("hash") == old.position
                            && uv == old.uv
                            && ib == old.ib
                            && out == old.output
                            && (old.position != now.position
                                || old.uv != now.uv
                                    && rev.from != rev.to
                                    && (self.get(tex.value("vb1"))?.value("stride")
                                        == width(rev.from).to_string()
                                        || self.ellen_compact(tex, n))))
                }
                "Lycaon Body" => pos == old.position || blend == old.blend,
                _ => false,
            } {
                return None;
            }
            let res = self.get(skin)?;
            if res.value("filename").starts_with("modstation-blend-") {
                return None;
            }
            let mut data = fs::read(local(self.dir, res)?).ok()?;
            if data.len() != n * 32 {
                return None;
            }
            match remap(&mut data, &rev.joints) {
                Some(0) => {}
                Some(changed) => {
                    self.revised_stream(res, body, "vb2", 32, data, &mut job)?;
                    job.notes.push(format!(
                        "remapped {changed} weighted joint references in a private blend buffer"
                    ));
                }
                None => self.remove_retired(rev, body, tex, &draws, &mut job)?,
            }
        }

        for (src, dst) in hooks {
            if src == dst {
                continue;
            }
            let Some(ids) = self.by_hash.get(src) else {
                continue;
            };
            for &idx in ids {
                job.lines
                    .push((self.all[idx].one("hash")?.1, dst.to_owned()));
            }
            job.notes.push(format!("{src} → {dst}"));
        }
        for part in &draws.parts {
            if part.moved_match {
                return None;
            }
            let original = self.part_matches(&source, part.hook)?;
            let id = old.parts.iter().position(|q| q.0 == original)?;
            let (new, count) = *now.parts.get(id)?;
            if new != original {
                job.lines
                    .push((part.hook.one("match_first_index")?.1, new.to_string()));
                job.notes.push(format!("first index {original} → {new}"));
            }
            if part.hook.has("match_index_count") && count != old.parts[id].1 {
                if count == 0 {
                    return None;
                }
                job.lines
                    .push((part.hook.one("match_index_count")?.1, count.to_string()));
                job.notes
                    .push(format!("match count {} → {count}", old.parts[id].1));
            }
        }
        let at = self.data.len();
        let nl = self.eol;
        if rev.split != "same" {
            if draws.common.is_none() {
                return None;
            }
            self.localize(&draws, &mut job.lines)?;
            let gate = self.export_gate(draws.common?)?;
            let hide = if gate.is_empty() {
                format!("handling = skip{nl}ib = null{nl}")
            } else {
                if self.export_gate(hook)? != gate {
                    return None;
                }
                format!("{gate}{nl}    handling = skip{nl}    ib = null{nl}endif{nl}")
            };
            if rev.split == "split" {
                // The old full hair draw already included the piece now
                // drawn separately. Scope its inherited skip to that piece.
                for &(first, count) in &now.parts[old.parts.len()..] {
                    let label = format!("textureoverridemodstation{}part{first}", now.ib);
                    if self.by_name.contains_key(label.as_str()) || count == 0 {
                        return None;
                    }
                    job.lines.push((at..at,format!("{nl}[{label}]{nl}hash = {}{nl}match_first_index = {first}{nl}match_index_count = {count}{nl}{hide}",now.ib)));
                }
                job.notes
                    .push("prevented a second draw of the newly split detail".into());
            } else {
                job.notes
                    .push("kept the new game-only detail available".into());
            }
        }
        if limit.is_none() {
            let name = format!("{}vertexlimitraise", hook.name.strip_suffix("position")?);
            if self.by_name.contains_key(name.as_str()) {
                return None;
            }
            job.lines.push((at..at,format!("{nl}[{name}]{nl}hash = {}{nl}override_vertex_count = {n}{nl}override_byte_stride = 40{nl}",now.output)));
            job.notes
                .push(format!("restored output {} for {n} vertices", now.output));
        }
        if job.lines.is_empty() {
            return None;
        }
        Some(job)
    }
}

pub(crate) fn upgrade(
    path: &Path,
    data: &mut Vec<u8>,
    backup: &mut Backup,
    report: &mut Report,
) -> Vec<&'static str> {
    upgrade_except(path, data, backup, report, &HashSet::new())
}

pub(super) fn upgrade_except(
    path: &Path,
    data: &mut Vec<u8>,
    backup: &mut Backup,
    report: &mut Report,
    protected: &HashSet<&str>,
) -> Vec<&'static str> {
    let Some(dir) = path.parent() else {
        return vec![];
    };
    let all = sections(data);
    let model = Model::new(dir, data, &all, &backup.created);
    let mut plans = vec![];
    let mut seen = HashSet::new();
    let mut edits = vec![];
    for rev in HISTORY.iter() {
        let old = &rev.then;
        if rev.split == "components"
            || protected.contains(old.ib)
            || protected.contains(rev.now.ib)
            || seen.contains(rev.now.ib)
            || !model.by_hash.contains_key(old.ib) && !model.by_hash.contains_key(rev.now.ib)
        {
            continue;
        }
        let Some(mut job) = model
            .migrate(rev)
            .or_else(|| model.migrate_variants(rev))
            .or_else(|| model.migrate_binary_toggle(rev))
        else {
            continue;
        };
        seen.insert(rev.now.ib);
        edits.append(&mut job.lines);
        plans.push((rev.now, job));
    }
    let resolved: Vec<_> = plans.iter().map(|(p, _)| p.blend).collect();
    for p in PROFILES.iter() {
        if protected.contains(p.ib) || seen.contains(p.ib) || !model.by_hash.contains_key(p.ib) {
            continue;
        }
        let Some(mut job) = model
            .previous_body(p)
            .or_else(|| model.face_uv(p))
            .or_else(|| model.compact(p))
            .or_else(|| model.rigid_skin(p))
        else {
            continue;
        };
        seen.insert(p.ib);
        edits.append(&mut job.lines);
        plans.push((p, job));
    }
    if edits.is_empty() {
        return vec![];
    }
    if !splice(data, edits) {
        report.issue(
            "Overlapping historical outfits use the same commands. Kept the original layout.",
        );
        return vec![];
    }
    for (p, mut job) in plans {
        backup.created.append(&mut job.files);
        report
            .lines
            .push(format!("Change   {} · {}", p.label, job.notes.join(" · ")));
        report.fixes += 1;
        report.draw_fixes += 1;
    }
    resolved
}

static FACES: LazyLock<Vec<[&str; 5]>> = LazyLock::new(|| {
    include_str!("face_profiles.txt")
        .lines()
        .map(|line| {
            line.split_ascii_whitespace()
                .collect::<Vec<_>>()
                .try_into()
                .unwrap()
        })
        .collect()
});
impl<'a> Model<'a> {
    // Faces had no position ID in the importer. A unique exported pair,
    // a known output, matching UV and the complete part table identify it.
    pub(super) fn face_position(&self, p: &Profile) -> Option<&'a Section> {
        if p.position != "-" || !p.label.ends_with(" Face") {
            return None;
        }
        if p.label == "Billy Face" && p.layout()? == (4, "Cfff") {
            return self
                .single("ed6468f9")
                .filter(|s| s.has("draw") && s.has("vb2") && s.name.ends_with("position"));
        }
        if p.layout()?.1 != "Fffff" {
            return None;
        }
        let uv = self.single(p.uv)?;
        let stem = uv.value("vb1").strip_suffix("texcoord")?;
        self.single(p.output)?;
        let mut hooks = self.all.iter().filter(|s| {
            s.name.starts_with("textureoverride")
                && s.name.ends_with("position")
                && s.has("draw")
                && s.value("vb0").strip_suffix("position") == Some(stem)
                && s.value("vb2").strip_suffix("blend") == Some(stem)
        });
        let hook = hooks.next()?;
        let hash = hook.value("hash");
        if hooks.next().is_some()
            || hash.len() != 8
            || self.single(hash)?.start != hook.start
            || PROFILES
                .iter()
                .any(|q| [q.position, q.blend, q.uv, q.output, q.ib].contains(&hash))
        {
            return None;
        }
        Some(hook)
    }

    fn face_uv(&self, p: &Profile) -> Option<ChangeSet> {
        if !p.label.ends_with(" Face") || p.layout()?.1 != "Fffff" {
            return None;
        }
        let output = self.single(p.output)?;
        self.plain(output)?;
        let parts = self.draws(p)?;
        if !parts.complete {
            return None;
        }
        let mut hooks = self.all.iter().filter(|s| {
            s.name.starts_with("textureoverride")
                && s.has("vb1")
                && (FACES
                    .iter()
                    .any(|r| *r == [s.value("hash"), p.uv, p.blend, p.ib, p.output])
                    || self.single(p.blend).is_some_and(|b| {
                        b.fields.len() == 1
                            && s.value("hash").len() == 8
                            && b.name
                                .strip_suffix("blend")
                                .is_some_and(|stem| s.name == format!("{stem}texcoord"))
                            && !PROFILES.iter().any(|q| {
                                [q.position, q.blend, q.uv, q.output, q.ib]
                                    .contains(&s.value("hash"))
                            })
                    }))
        });
        let uv = hooks.next()?;
        let h = uv.value("hash");
        if hooks.next().is_some()
            || self.single(h)?.start != uv.start
            || h != p.uv && self.by_hash.contains_key(p.uv)
        {
            return None;
        }
        self.plain(uv)?;
        if uv.fields.len() != 2 {
            return None;
        }
        let tex = uv.value("vb1");
        let stem = tex.strip_suffix("texcoord")?;
        if !stem.starts_with("resource") {
            return None;
        }
        let n = self.stream(&format!("{stem}position"), &[40])?;
        if parts.high.checked_add(1)? != n {
            return None;
        }
        let blend = format!("{stem}blend");
        if self
            .all
            .iter()
            .any(|s| s.fields.iter().any(|(_, v, _)| *v == blend))
            && self.stream(&blend, &[p.skin_stride()])? != n
        {
            return None;
        }
        let mut edits = ChangeSet::default();
        self.update_uv(uv, "Cffff", "Fffff", n, &mut edits)?;
        if h != p.uv {
            edits.lines.push((uv.one("hash")?.1, p.uv.into()));
            edits.notes.push(format!("face UV {h} → {}", p.uv));
        }
        (!edits.lines.is_empty()).then_some(edits)
    }
    fn compact(&self, p: &Profile) -> Option<ChangeSet> {
        let target = p.layout()?.1;
        if !matches!(target, "Chfh" | "Chfhh") {
            return None;
        }
        let hook = self
            .single(p.position)
            .filter(|s| s.has("draw"))
            .or_else(|| self.single(p.blend))?;
        let body = self.resolve(hook, "draw")?;
        if hook.value("hash") == p.position {
            self.plain(hook)?;
        }
        let uv = self.single(p.uv)?;
        self.plain(uv)?;
        let tex = uv.value("vb1");
        let res = self.get(tex)?;
        if !(matches!(res.value("stride"), "12" | "16")
            || target == "Chfhh" && res.value("stride") == "20")
            || hook.value("handling") != "skip" && body.value("handling") != "skip"
            || self.single(p.output).is_none()
        {
            return None;
        }
        if body.has("vb1") && one_value(body, "vb1")? != tex {
            return None;
        }
        let n = self.stream(body.value("vb0"), &[40])?;
        if self.stream(one_value(body, "vb2")?, &[p.skin_stride()])? != n
            || draw_count(body.value("draw"))? != n
        {
            return None;
        }
        let borrowed = match self.draws(p) {
            Some(parts) if parts.complete && parts.high.checked_add(1)? == n => false,
            None if res.value("stride") == "20" && target == "Chfhh" => {
                self.borrowed_region(p, n)?;
                true
            }
            _ => return None,
        };
        if self
            .all
            .iter()
            .flat_map(|x| &x.fields)
            .filter(|(_, v, _)| v == &res.name)
            .count()
            > 1
            && !self.uv_consumers(uv, &res.name, width(target))
        {
            return None;
        }
        let mut job = ChangeSet::default();
        self.update_uv(uv, "Chfh", target, n, &mut job)?;
        if borrowed {
            job.notes
                .push("verified secondary draws against their own captured mesh".into());
        }
        Some(job)
    }
}

// Protect the entire outdated component when its skeleton has no validated
// conversion. An ID-only rewrite can make a skin visible but badly distorted.
pub(crate) fn locked(all: &[Section], report: &mut Report) -> HashSet<&'static str> {
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    let hashes: HashSet<_> = all
        .iter()
        .filter(|s| s.is_override())
        .map(|s| s.value("hash"))
        .collect();
    for rev in HISTORY.iter().filter(|rev| {
        !rev.joints.is_empty() || rev.split == "components" || rev.then.label == "Belle Body"
    }) {
        let old = &rev.then;
        let new = rev.now;
        let pairs = [
            (old.position, new.position),
            (old.blend, new.blend),
            (old.uv, new.uv),
            (old.ib, new.ib),
            (old.output, new.output),
        ];
        let sentinel = match old.label.as_str() {
            "Ellen Hair" => {
                (old.position != new.position && hashes.contains(old.position))
                    || hashes.contains(old.blend)
                    || old.uv != new.uv && hashes.contains(old.uv)
            }
            "Belle Body" => hashes.contains(old.uv) || hashes.contains(old.blend),
            _ => hashes.contains(old.position) || hashes.contains(old.blend),
        };
        if !sentinel
            || !all.iter().any(|s| {
                [old.position, new.position, old.blend, new.blend].contains(&s.value("hash"))
                    && (s.has("draw") || s.has("run") || s.has("vb2"))
            })
        {
            continue;
        }
        for (src, dst) in pairs {
            if src != dst {
                ids.insert(src);
            }
        }
        if names.insert(&old.label) {
            report.issue(format!(
                "{} · Could not verify the joint conversion. Kept the original mesh IDs together.",
                old.label
            ));
        }
    }
    ids
}
