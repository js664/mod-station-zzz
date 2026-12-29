//! Resolve early exports that rely on inherited draws, paired detail levels,
//! one-use binding lists, or geometry forwarded to another shader. Verify the
//! source buffers and command order before rewriting any active draw.
use super::*;
#[path = "draw_choices.rs"]
mod choices;
#[path = "draw_exhausted.rs"]
mod exhausted;
#[path = "draw_gated.rs"]
mod gated;
#[path = "draw_ranges.rs"]
mod ranges;
#[path = "draw_toggle.rs"]
mod toggle;

fn decimal_triplet(value: &str) -> Option<usize> {
    let mut fields = value.split(',').map(str::trim);
    let count = fields.next()?.parse().ok()?;
    (fields.next()? == "0" && fields.next()? == "0" && fields.next().is_none()).then_some(count)
}

impl<'a> Model<'a> {
    // Paired exports repeat the same local meshes at two detail levels.
    // Only the high-detail IDs are known. Check that the other sections
    // really are their counterparts and leave all of LOD1 as authored.
    pub(super) fn paired_lod0(
        &self,
        p: &Profile,
        pos: &Section,
        uv: &Section,
        limit: &Section,
        n: usize,
    ) -> Option<()> {
        let stem = pos.name.strip_suffix("position.lod0")?;
        let name = stem.strip_prefix("textureoverride")?;
        if !matches!(p.label.split_once(' ')?.1, "Hair" | "Body" | "Amillion")
            || name.is_empty()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || self.by_hash.contains_key(p.blend)
            || pos.value("vb0") != format!("resource{name}position")
            || uv.name != format!("{stem}texcoord.lod0")
            || limit.name != format!("{stem}vertexlimitraise.lod0")
            || pos.fields.len() != 5 + usize::from(pos.value("$active") == "1")
            || uv.fields.len() != 2
            || limit.fields.len() != 1
            || self.exported_streams(p, pos, uv)? != n
        {
            return None;
        }
        let pair = |high: &Section| -> Option<&'a Section> {
            let key = high.name.strip_suffix(".lod0")?;
            let low = self.get(&format!("{key}.lod1"))?;
            self.plain(high)?;
            self.plain(low)?;
            let id = low.value("hash");
            if id.len() != 8
                || !id.bytes().all(|b| b.is_ascii_hexdigit())
                || id == high.value("hash")
                || low.fields.len() != high.fields.len()
                || high
                    .fields
                    .iter()
                    .zip(&low.fields)
                    .any(|((k, v, _), (l, w, _))| {
                        k != l || v != w && !matches!(k.as_str(), "hash" | "match_first_index")
                    })
            {
                return None;
            }
            Some(low)
        };
        for high in [pos, uv, limit] {
            let low = pair(high)?;
            if self.single(low.value("hash"))?.start != low.start {
                return None;
            }
        }
        let common = self.get(&format!("{stem}ib.lod0"))?;
        let low_id = pair(common)?.value("hash");
        if common.value("hash") != p.ib
            || common.fields.len() != 3
            || common.value("handling") != "skip"
            || common.value("drawindexed") != "auto"
            || self.by_hash.get(p.ib)?.len() != p.parts.len() + 1
            || self.by_hash.get(low_id)?.len() != p.parts.len() + 1
            || p.parts.is_empty()
            || p.parts.len() > 26
        {
            return None;
        }
        let mut previous = None;
        for (&(offset, _), tag) in p.parts.iter().zip('a'..='z') {
            let high = self.get(&format!("{stem}{tag}.lod0"))?;
            let low = pair(high)?;
            let start = low.value("match_first_index").parse::<usize>().ok()?;
            self.ordinary_slots(high, None)?;
            if high.value("hash") != p.ib
                || low.value("hash") != low_id
                || self.part_matches(p, high)? != offset
                || high.value("ib") != format!("resource{name}{tag}ib")
                || high.has("match_index_count")
                || start % 3 != 0
                || previous.map_or(start != 0, |v| v >= start)
            {
                return None;
            }
            self.full_index_file(high.value("ib"))?;
            previous = Some(start);
        }
        Some(())
    }

    fn exported_streams(&self, p: &Profile, pos: &Section, uv: &Section) -> Option<usize> {
        let (skin, fmt) = p.layout()?;
        let n = draw_count(pos.value("draw"))?;
        if n == 0 || n > 2_000_000 || pos.value("handling") != "skip" {
            return None;
        }
        let stem = pos.value("vb0").strip_suffix("position")?;
        if !stem.starts_with("resource")
            || pos.value("vb2") != format!("{stem}blend")
            || uv.value("vb1") != format!("{stem}texcoord")
        {
            return None;
        }
        for (binding, stride) in [
            (pos.value("vb0"), 40),
            (pos.value("vb2"), skin),
            (uv.value("vb1"), migrate::width(fmt)),
        ] {
            let r = self.get(binding)?;
            self.plain(r)?;
            if r.fields.len() != 3
                || r.value("type") != "buffer"
                || self.stream(binding, &[stride])? != n
            {
                return None;
            }
        }
        Some(n)
    }

    fn full_index_file(&self, name: &str) -> Option<(PathBuf, usize)> {
        if !name.starts_with("resource") {
            return None;
        }
        let res = self.get(name)?;
        self.plain(res)?;
        if res.fields.len() != 3 || res.value("type") != "buffer" {
            return None;
        }
        let path =
            legacy::asset(self.dir, res, ".ib").or_else(|| legacy::asset(self.dir, res, ".buf"))?;
        let size = usize::try_from(path.metadata().ok()?.len()).ok()?;
        let width = mesh::index_width(res)?;
        if size == 0 || size > 32_000_000 || size % (3 * width) != 0 {
            return None;
        }
        Some((path, size / width))
    }

    // Only the two stock texture commands can precede a local draw.
    fn ordinary_slots(&self, part: &Section, local: Option<&str>) -> Option<()> {
        self.ordinary_prefix(part, local, part.fields.len())
    }

    fn ordinary_prefix(&self, part: &Section, local: Option<&str>, end: usize) -> Option<()> {
        self.plain(part)?;
        if self.by_name.contains_key("commandlistskintexture") {
            return None;
        }
        for (key, value, _) in part.fields.get(..end)? {
            match key.as_str() {
                "hash" | "match_first_index" | "match_index_count" | "ib" => {}
                "handling" if local.is_some() && value == "skip" => {}
                "run"
                    if matches!(
                        value.as_str(),
                        "commandlistskintexture" | r"commandlist\zzmi\settextures"
                    ) || Some(value.as_str()) == local => {}
                k if k
                    .strip_prefix("ps-t")
                    .is_some_and(|x| x.parse::<u8>().is_ok_and(|v| v < 128))
                    && value.starts_with("resource")
                    && self.get(value).is_some() => {}
                k if k.starts_with(r"resource\zzmi\")
                    && value
                        .strip_prefix("ref ")
                        .is_some_and(|s| s.starts_with("resource") && self.get(s).is_some()) => {}
                _ => return None,
            }
        }
        Some(())
    }

    fn add_reservation(&self, p: &Profile, stem: &str, n: usize, edits: &mut Edits) -> Option<()> {
        let name = format!("{stem}vertexlimitraise");
        if self.by_name.contains_key(name.as_str()) || self.by_hash.contains_key(p.output) {
            return None;
        }
        let at = self.data.len();
        let nl = self.eol;
        edits.push((at..at,format!("{nl}[{name}]{nl}hash = {}{nl}override_vertex_count = {n}{nl}override_byte_stride = 40{nl}",p.output)));
        Some(())
    }

    fn native_parts(&self, p: &Profile, pos: &Section, edits: &mut Edits) -> Option<usize> {
        let uv = self.single(p.uv)?;
        let stem = pos.name.strip_suffix("position")?;
        if uv.name != format!("{stem}texcoord") || self.by_hash.contains_key(p.blend) {
            return None;
        }
        self.plain(pos)?;
        self.plain(uv)?;
        if pos.fields.len() != 5 || uv.fields.len() != 2 {
            return None;
        }
        let n = self.exported_streams(p, pos, uv)?;
        self.add_reservation(p, stem, n, edits)?;
        let nl = self.eol;
        let mut files = HashSet::new();
        let mut covered = HashSet::new();
        for &idx in self.by_hash.get(p.ib)? {
            let part = self.get(&self.all[idx].name)?;
            self.ordinary_slots(part, None)?;
            let first = self.part_matches(p, part)?;
            let (_, expected) = p.parts.iter().find(|(at, _)| *at == first)?;
            let (path, count) = self.full_index_file(part.value("ib"))?;
            if !part.name.starts_with(stem)
                || !covered.insert(first)
                || !files.insert(path)
                || count != *expected
            {
                return None;
            }
            let at = self.insertion(part, "hash")?;
            edits.push((at..at, format!("handling = skip{nl}")));
            let end = self.span(part)?.end;
            edits.push((end..end, format!("{nl}drawindexed = auto{nl}")));
        }
        (covered.len() == p.parts.len()).then_some(n)
    }

    // Identical historical formats can be routed to a new UV or Blend ID
    // without re-encoding. Never cross an index split or skeleton remap.
    fn forwarded_ids(&self, p: &'static Profile) -> Option<(&'static str, &'static str)> {
        let mut pair = None;
        let mut register = |q: &'static Profile| -> Option<()> {
            if self.by_hash.contains_key(q.blend) && self.by_hash.contains_key(q.uv) {
                let next = (q.blend, q.uv);
                if pair.is_some_and(|value| value != next) {
                    return None;
                }
                pair = Some(next);
            }
            Some(())
        };
        register(p)?;
        for rev in migrate::HISTORY.iter().filter(|r| r.now.label == p.label) {
            let q = &rev.then;
            if rev.from == rev.to
                && rev.joints.is_empty()
                && rev.split == "same"
                && q.position == p.position
                && q.ib == p.ib
                && q.output == p.output
                && q.parts == p.parts
            {
                register(q)?;
            }
        }
        let (b, t) = pair?;
        if (b != p.blend && self.by_hash.contains_key(p.blend))
            || (t != p.uv && self.by_hash.contains_key(p.uv))
        {
            return None;
        }
        Some((b, t))
    }

    /// Inline a plain one-use command and retain its original declaration.
    /// No other call site, variable, shader or draw may be hidden in it.
    fn inline_command(
        &self,
        hook: &Section,
        keys: &[&str],
        edits: &mut Edits,
    ) -> Option<&'a Section> {
        self.plain(hook)?;
        let suffix = hook.name.strip_prefix("textureoverride_")?;
        let name = format!("commandlist_{suffix}");
        let command = self.get(&name)?;
        self.plain(command)?;
        if self.callers(&name).len() != 1
            || !command
                .fields
                .iter()
                .map(|(key, _, _)| key.as_str())
                .eq(keys.iter().copied())
        {
            return None;
        }
        let (_, _, value) = hook
            .fields
            .iter()
            .find(|(k, v, _)| k == "run" && v == &name)?;
        let start = self.data[..value.start].iter().rposition(|b| *b == 10)? + 1;
        let mut lines = vec![];
        for k in keys {
            lines.push(format!("{k} = {}", self.raw(command, k)?));
        }
        let text = if lines.is_empty() {
            format!("; Mod Station retired empty call · {name}")
        } else {
            lines.join(self.eol)
        };
        edits.push((start..value.end, text));
        Some(command)
    }

    fn forwarded_parts(
        &self,
        p: &'static Profile,
        pos: &Section,
        edits: &mut Edits,
    ) -> Option<usize> {
        let (blend, tex) = self.forwarded_ids(p)?;
        let uv = self.single(tex)?;
        let passive = self.single(blend)?;
        let limit = self.single(p.output)?;
        self.plain(limit)?;
        if [pos, uv, passive].iter().any(|s| s.fields.len() != 2)
            || limit.fields.len() != 3
            || limit.value("override_byte_stride") != "40"
        {
            return None;
        }
        if tex != p.uv {
            edits.push((uv.one("hash")?.1, p.uv.into()));
        }
        if blend != p.blend {
            edits.push((passive.one("hash")?.1, p.blend.into()));
        }
        let vertex = self.inline_command(pos, &["vb0", "vb2", "handling", "draw"], edits)?;
        let uv_cmd = self.inline_command(uv, &["vb1"], edits)?;
        self.inline_command(passive, &[], edits)?;
        let n = self.exported_streams(p, vertex, uv_cmd)?;
        if numeric(limit.value("override_vertex_count"))? != n {
            return None;
        }
        let mut files = HashSet::new();
        let mut covered = HashSet::new();
        for &idx in self.by_hash.get(p.ib)? {
            let part = self.get(&self.all[idx].name)?;
            let first = self.part_matches(p, part)?;
            if part.value("handling") != "skip" || !covered.insert(first) {
                return None;
            }
            let draw = self.inline_command(part, &["drawindexed"], edits)?;
            self.ordinary_slots(part, Some(&draw.name))?;
            // The final call must draw from exactly this local index buffer.
            if part.fields.last()?.1 != draw.name {
                return None;
            }
            let (path, count) = self.full_index_file(part.value("ib"))?;
            if !files.insert(path) || decimal_triplet(draw.value("drawindexed"))? != count {
                return None;
            }
        }
        (covered.len() == p.parts.len()).then_some(n)
    }

    fn restore_export(&self, p: &'static Profile) -> Option<(Vec<u8>, String)> {
        let pos = self.single(p.position)?;
        let mut edits = vec![];
        let mut ids = String::new();
        let (n, description) = if pos.has("run") {
            let (old_blend, old_uv) = self.forwarded_ids(p)?;
            if old_uv != p.uv {
                ids += &format!(" · UV {old_uv} → {}", p.uv);
            }
            if old_blend != p.blend {
                ids += &format!(" · Blend {old_blend} → {}", p.blend);
            }
            (
                self.forwarded_parts(p, pos, &mut edits)?,
                "restored separate skinning and indexed passes from local command lists",
            )
        } else {
            (
                self.native_parts(p, pos, &mut edits)?,
                "restored the missing output reservation and local indexed draws",
            )
        };
        let mut trial = self.data.to_vec();
        if !splice(&mut trial, edits) {
            return None;
        }
        let all = sections(&trial);
        let normalized = Model::new(self.dir, &trial, &all, self.staged);
        let plan = normalized.plan(p, false)?;
        if plan.n != n
            || plan.high + 1 != n
            || plan.edits.is_empty()
            || !splice(&mut trial, plan.edits)
        {
            return None;
        }
        let all = sections(&trial);
        let final_model = Model::new(self.dir, &trial, &all, self.staged);
        let result = final_model.plan(p, false)?;
        if !result.edits.is_empty()
            || result.high + 1 != n
            || result.n != n
            || final_model.single(p.blend)?.value("checktextureoverride") != "ib"
        {
            return None;
        }
        Some((
            trial,
            format!(
                "{} · {description} · {} vertices · {} → {}{ids}",
                p.label, n, p.position, p.blend
            ),
        ))
    }
}

// Some character toggles bind a shortened index buffer in just one branch.
// Native drawindexed still asks for the original size. Leave the vanilla
// branch native. Only the proven subset gets a replacement indexed draw.
fn compact(lines: impl IntoIterator<Item = impl AsRef<str>>) -> Vec<String> {
    lines
        .into_iter()
        .map(|s| s.as_ref().replace([' ', '\t'], "").to_ascii_lowercase())
        .collect()
}
fn binary_gate(line: &str) -> Option<&str> {
    let name = line.strip_prefix("if$")?.strip_suffix("==0")?;
    (!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        .then_some(name)
}
struct Subset {
    custom: usize,
    original: usize,
    indices: usize,
    edits: Edits,
}

impl Model<'_> {
    fn template(&self, s: &Section, header: &str, body: &str, edits: &mut Edits) -> Option<()> {
        let text = self.text(s)?;
        let nl = self.eol;
        let bom = if text.starts_with('\u{feff}') {
            "\u{feff}"
        } else {
            ""
        };
        let mut out = format!("{bom}[{header}]{nl}{body}{nl}");
        for c in text
            .lines()
            .filter_map(|line| line.split_once(';').map(|x| x.1))
        {
            out += &format!(";{c}{nl}");
        }
        out += nl;
        edits.push((self.span(s)?, out));
        Some(())
    }

    fn switched_subset(&self, p: &Profile, fixed: bool) -> Option<Subset> {
        let &[(0, expected)] = p.parts.as_slice() else {
            return None;
        };
        if expected == 0
            || self
                .by_hash
                .contains_key(if fixed { p.position } else { p.blend })
        {
            return None;
        }
        let hook = self.single(if fixed { p.blend } else { p.position })?;
        let uv = self.single(p.uv)?;
        let part = self.single(p.ib)?;
        let stem = uv.name.strip_suffix("texcoord")?;
        if hook.name != format!("{stem}{}", if fixed { "blend" } else { "position" })
            || part.name != format!("textureoverride{}head", p.ib)
        {
            return None;
        }
        let mut lines = compact(self.lines(part)?);
        if lines.len() < 8
            || lines[0] != format!("hash={}", p.ib)
            || lines[1] != "match_first_index=0"
            || lines[2] != "run=commandlistskintexture"
            || lines[5] != "else"
            || lines[7] != "endif"
            || self.by_name.contains_key("commandlistskintexture")
        {
            return None;
        }
        let name = binary_gate(&lines[3])?.to_owned();
        let cond = format!("if ${name} == 0");
        let cycle = format!("${name}");
        let mut keys = self
            .all
            .iter()
            .filter(|s| s.name.starts_with("key") && s.has(&cycle));
        let key = keys.next()?;
        if keys.next().is_some()
            || key.value("type") != "cycle"
            || key.value(&cycle).replace([' ', '\t'], "") != "0,1"
        {
            return None;
        }
        let nl = self.eol;
        let draw = format!("{cond}{nl}    handling = skip{nl}    drawindexed = auto{nl}endif");
        if fixed {
            if !lines.ends_with(&compact(draw.lines())) {
                return None;
            }
            lines.truncate(lines.len() - 4);
        }
        // An optional, independent two-way texture toggle follows the IB.
        match &lines[8..] {
            [] => {}
            [test, a, otherwise, b, end]
                if binary_gate(test)? != name && otherwise == "else" && end == "endif" =>
            {
                let (slot, left) = a.split_once('=')?;
                let (right_slot, right) = b.split_once('=')?;
                if slot != right_slot || slot.strip_prefix("ps-t")?.parse::<u8>().ok()? >= 128 {
                    return None;
                }
                for r in [left, right] {
                    if !r.starts_with("resource") || !self.get(r)?.has("filename") {
                        return None;
                    }
                }
            }
            _ => return None,
        }
        let custom = self.exported_streams(p, hook, uv)?;
        let source = format!("resource{}", p.ib);
        let original = self.stream(&format!("{source}position"), &[40])?;
        if original <= custom
            || self.stream(&format!("{source}blend"), &[p.skin_stride()])? != original
            || self.stream(
                &format!("{source}texcoord"),
                &[migrate::width(p.layout()?.1)],
            )? != original
        {
            return None;
        }
        let subset = lines[4].strip_prefix("ib=")?;
        let complete = lines[6].strip_prefix("ib=")?;
        let (small, indices) = self.full_index_file(subset)?;
        let (base, total) = self.full_index_file(complete)?;
        let (original_ib, count) = self.full_index_file(&format!("{source}head"))?;
        if total != expected
            || count != expected
            || indices >= total
            || small == base
            || base == original_ib
            || fs::read(&base).ok()? != fs::read(&original_ib).ok()?
        {
            return None;
        }
        let auto = sections(b"[Draw]\ndrawindexed = auto\n");
        if self.indices(subset, &auto[0])? + 1 != custom
            || self.indices(complete, &auto[0])? + 1 != original
        {
            return None;
        }
        let pos = self.raw(hook, "vb0")?;
        let skin = self.raw(hook, "vb2")?;
        let tex = self.raw(uv, "vb1")?;
        let tex_body = format!("hash = {}{nl}{cond}{nl}    vb1 = {tex}{nl}endif", p.uv);
        let blend_body = format!(
            "hash = {}{nl}{cond}{nl}    vb2 = {skin}{nl}    if DRAW_TYPE == 2 || DRAW_TYPE == 4{nl}        vb1 = {tex}{nl}    elif DRAW_TYPE == 1{nl}        handling = skip{nl}        vb0 = {pos}{nl}        draw = {custom}, 0{nl}    endif{nl}endif{nl}if DRAW_TYPE == 2 || DRAW_TYPE == 4{nl}    if $\\ZZMIv1\\is_legacy == 0{nl}        checktextureoverride = ib{nl}    endif{nl}endif",
            p.blend
        );
        let mut edits = vec![];
        if fixed {
            let limit = self.single(p.output)?;
            if compact(self.lines(hook)?) != compact(blend_body.lines())
                || compact(self.lines(uv)?) != compact(tex_body.lines())
                || numeric(limit.value("override_vertex_count"))? != original
                || limit.value("override_byte_stride") != "40"
            {
                return None;
            }
        } else {
            let old_pos = format!(
                "{cond}{nl}hash = {}{nl}handling = skip{nl}vb0 = {pos}{nl}vb2 = {skin}{nl}draw = {custom},0{nl}endif",
                p.position
            );
            let old_tex = format!("{cond}{nl}hash = {}{nl}vb1 = {tex}{nl}endif", p.uv);
            if compact(self.lines(hook)?) != compact(old_pos.lines())
                || compact(self.lines(uv)?) != compact(old_tex.lines())
                || self.by_name.contains_key(format!("{stem}blend").as_str())
            {
                return None;
            }
            self.template(hook, &format!("{stem}blend"), &blend_body, &mut edits)?;
            self.template(uv, &uv.name, &tex_body, &mut edits)?;
            let at = self.span(part)?.end;
            edits.push((at..at, format!("{nl}{draw}{nl}{nl}")));
            self.add_reservation(p, stem, original, &mut edits)?;
        }
        Some(Subset {
            custom,
            original,
            indices,
            edits,
        })
    }
}

// Some exporters deliberately draw a captured hair stream under the body
// shader. Its UV layout is the body layout. A second direct draw, or padding
// it as if it were consumed by a hair shader, would change the outfit.
struct Forwarded {
    outputs: [(&'static Profile, usize, usize); 2],
    edits: Edits,
}

impl Model<'_> {
    fn forwarded_candidate(&self, p: &Profile) -> bool {
        p.label.ends_with(" Body")
            && matches!(p.parts.as_slice(), [(0, _)])
            && self
                .by_hash
                .get(p.ib)
                .is_some_and(|ids| ids.len() == 2 && ids.iter().any(|&i| self.all[i].has("vb3")))
    }

    fn redirected(&self, p: &'static Profile, fixed: bool) -> Option<Forwarded> {
        if !self.forwarded_candidate(p) {
            return None;
        }
        let owner = p.label.strip_suffix(" Body")?;
        let source = PROFILES
            .iter()
            .find(|q| q.label == format!("{owner} Hair"))?;
        if !matches!(source.parts.as_slice(), [(0, _)])
            || p.layout()? != (32, "Chfh")
            || source.layout()? != (32, "Chfhh")
            || !self.matched_skin(source, &[])
        {
            return None;
        }
        let nl = self.eol;
        let mut edits = vec![];
        let mut outputs = [(p, 0, 0), (source, 0, 0)];
        let mut index_files = HashSet::new();
        let host = self.single(p.blend)?.name.strip_suffix("blend")?;
        let active = self.get(&format!("{host}a"))?;
        let capture = active.value("vb0");
        let buffer = self.get(capture)?;
        self.plain(buffer)?;
        if !capture.starts_with("resource")
            || buffer.fields.len() != 2
            || buffer.value("type") != "buffer"
            || buffer.value("stride") != "40"
            || active.value("vb3") != capture
            || self
                .all
                .iter()
                .flat_map(|s| &s.fields)
                .filter(|(k, _, _)| k == capture)
                .count()
                != 1
        {
            return None;
        }
        for (profile, vertices, stride) in &mut outputs {
            let donor = profile.ib == source.ib;
            let skin = self.single(profile.blend)?;
            let stem = skin.name.strip_suffix("blend")?;
            let uv = self.single(profile.uv)?;
            let limit = self.single(profile.output)?;
            let common = self.get(&format!("{stem}ib"))?;
            let part = self.get(&format!("{stem}a"))?;
            for s in [uv, limit, common, part] {
                self.plain(s)?;
            }
            if self.by_hash.get(profile.ib)?.len() != 2
                || self.by_hash.contains_key(profile.position)
                || part.value("hash") != profile.ib
                || self.part_matches(profile, part)? != 0
                || common.value("hash") != profile.ib
                || common.value("handling") != "skip"
                || uv.fields.len() != 2
                || limit.fields.len() != 3
                || common.fields.len() != if fixed { 2 } else { 3 }
            {
                return None;
            }
            // Both the primary and captured draw actually run under p.
            *vertices = self.exported_streams(p, skin, uv)?;
            *stride = numeric(limit.value("override_byte_stride"))?;
            if !(40..=128).contains(stride)
                || numeric(limit.value("override_vertex_count"))? != *vertices
            {
                return None;
            }
            let check = format!(
                "if DRAW_TYPE == 2 || DRAW_TYPE == 4{nl}    vb1 = {}{nl}    if $\\ZZMIv1\\is_legacy == 0{nl}        checktextureoverride = ib{nl}    endif{nl}endif{nl}",
                self.raw(uv, "vb1")?
            );
            let mut expected = format!(
                "hash={}{nl}handling=skip{nl}vb2={}{nl}",
                profile.blend,
                skin.value("vb2")
            );
            if fixed && !donor {
                expected += &check
            }
            expected += &format!(
                "if draw_type == 1{nl}vb0={}{nl}draw={},0{nl}",
                skin.value("vb0"),
                vertices
            );
            if donor {
                expected += &format!("{capture}=ref so0{nl}");
            }
            expected += "endif";
            if compact(self.lines(skin)?) != compact(expected.lines()) {
                return None;
            }
            if !fixed {
                let old = if donor { "" } else { "auto" };
                if common.one("drawindexed")?.0 != old {
                    return None;
                }
                self.comment(common, "drawindexed", &mut edits)?;
            } else if common.has("drawindexed") {
                return None;
            }

            let ib = part.fields.get(3)?.1.as_str();
            if part.fields.iter().take(4).map(|x| x.0.as_str()).ne([
                "hash",
                "match_first_index",
                "run",
                "ib",
            ]) || part.fields[2].1 != "commandlistskintexture"
            {
                return None;
            }
            let (path, total) = self.full_index_file(ib)?;
            let width = mesh::index_width(self.get(ib)?)?;
            let bytes = fs::read(&path).ok()?;
            if !index_files.insert(path) || bytes.len() != total.checked_mul(width)? {
                return None;
            }
            ranges::full_coverage(&bytes, width, *vertices)?;
            if donor {
                self.ordinary_slots(part, None)?;
                // Never activate the standalone listener. The second IB is
                // the one actually consuming this capture and its UVs.
                let second = active.fields.iter().filter(|x| x.0 == "ib").nth(1)?;
                if second.1 != ib
                    || active.value("vb1") != uv.value("vb1")
                    || active.value("vb2") != skin.value("vb2")
                    || skin.value(capture) != "ref so0"
                {
                    return None;
                }
                for name in [capture, ib, uv.value("vb1"), skin.value("vb2")] {
                    if self
                        .all
                        .iter()
                        .flat_map(|s| &s.fields)
                        .filter(|(_, v, _)| v == name)
                        .count()
                        != 2
                    {
                        return None;
                    }
                }
            } else {
                let cut = active.fields.iter().position(|f| f.0 == "drawindexed")?;
                self.ordinary_prefix(active, None, cut)?;
                let rest = &active.fields[cut..];
                if rest.len() != 6 + usize::from(fixed)
                    || rest[0].1 != "auto"
                    || rest[..6].iter().map(|x| x.0.as_str()).ne([
                        "drawindexed",
                        "ib",
                        "vb0",
                        "vb1",
                        "vb2",
                        "vb3",
                    ])
                    || fixed && (rest[6].0 != "drawindexed" || rest[6].1 != "auto")
                {
                    return None;
                }
                if !fixed {
                    let at = self.insertion(skin, "vb2")?;
                    edits.push((at..at, check));
                    let end = self.insertion(active, "vb3")?;
                    edits.push((end..end, format!("drawindexed = auto{nl}")));
                }
            }
        }
        Some(Forwarded { outputs, edits })
    }
}

pub(crate) fn apply(
    path: &Path,
    data: &mut Vec<u8>,
    report: &mut Report,
    staged: &[(PathBuf, Vec<u8>)],
) {
    let Some(dir) = path.parent() else { return };
    let all = sections(data);
    let model = Model::new(dir, data, &all, staged);
    let candidates: Vec<_> = PROFILES
        .iter()
        .filter(|p| {
            p.position != "-"
                && model.by_hash.contains_key(p.ib)
                && (model.by_hash.contains_key(p.position) || model.by_hash.contains_key(p.blend))
                && p.label.split_once(' ').is_some_and(|(_, part)| {
                    matches!(
                        part,
                        "Hair"
                            | "Body"
                            | "Torso"
                            | "Legs"
                            | "Jacket"
                            | "Hat"
                            | "Accessories"
                            | "Tail"
                            | "Wings"
                            | "Mask"
                    )
                })
                && (model.consecutive_candidate(p)
                    || model.gated_candidate(p)
                    || model.duplicate_candidate(p)
                    || model.merged_index_candidate(p)
                    || model.choices_candidate(p)
                    || model.forwarded_candidate(p)
                    || model.single(p.position).is_some_and(|s| {
                        s.has("run") && s.name.starts_with("textureoverride_vb_")
                            || s.has("draw") && !model.by_hash.contains_key(p.output)
                    })
                    || model.single(p.ib).is_some_and(|s| {
                        s.name == format!("textureoverride{}head", p.ib)
                            && s.has("drawindexed")
                            && s.fields.iter().filter(|x| x.0 == "ib").count() == 2
                    }))
        })
        .collect();
    for p in candidates {
        let all = sections(data);
        let model = Model::new(dir, data, &all, staged);
        // A shared position, UV and IB may select several incompatible skins.
        if !model.matched_skin(p, &[])
            || PROFILES.iter().any(|q| {
                q.position == p.position
                    && ((q.uv == p.uv
                        && q.ib == p.ib
                        && (q.output != p.output || q.parts != p.parts))
                        || ((q.uv != p.uv || q.ib != p.ib)
                            && model.by_hash.contains_key(q.uv)
                            && model.by_hash.contains_key(q.ib)))
            })
        {
            continue;
        }
        let explicit = model
            .single(p.blend)
            .is_some_and(|s| s.has("checktextureoverride"));
        if let Some(pair) = model.redirected(p, explicit) {
            if explicit {
                for (q, n, stride) in pair.outputs {
                    report.meshes.insert(q.output.to_owned(), (n, stride));
                    report.lines.push(format!(
                        "Mesh   {} · {n} vertices · verified indexed draw through {}",
                        q.label, p.label
                    ));
                }
                continue;
            }
            let mut trial = data.clone();
            if !splice(&mut trial, pair.edits) {
                continue;
            }
            let cfg = sections(&trial);
            if Model::new(dir, &trial, &cfg, staged)
                .redirected(p, true)
                .is_none()
            {
                continue;
            }
            *data = trial;
            report.fixes += 1;
            report.draw_fixes += 1;
            report.lines.push(format!("Change   {} · moved the captured hair draw after its bindings · preserved the hidden direct pass and 20-byte body UVs",p.label));
            continue;
        }
        let fixed = model.by_hash.contains_key(p.blend);
        if let Some(sw) = model.switched_subset(p, fixed) {
            if fixed {
                report.meshes.insert(p.output.into(), (sw.original, 40));
                report.lines.push(format!("Mesh   {} · {} subset vertices · {} original vertices · verified both index buffers",p.label,sw.custom,sw.original));
                continue;
            }
            let mut trial = data.clone();
            if !splice(&mut trial, sw.edits) {
                continue;
            }
            let check = sections(&trial);
            if Model::new(dir, &trial, &check, staged)
                .switched_subset(p, true)
                .is_none()
            {
                continue;
            }
            *data = trial;
            report.lines.push(format!("Change   {} · matched the shorter toggle to {} indices instead of {} · preserved the original branch",p.label,sw.indices,p.parts[0].1));
            report.draw_fixes += 1;
            report.fixes += 1;
        } else if let Some((after, message)) = model
            .merged_single_draw(p)
            .or_else(|| model.choice_draws(p))
            .or_else(|| model.gated_skin_draw(p))
            .or_else(|| model.consecutive_draws(p))
            .or_else(|| model.trailing_duplicate(p))
            .or_else(|| model.restore_export(p))
        {
            *data = after;
            report.lines.push(format!("Change   {message}"));
            report.draw_fixes += 1;
            report.fixes += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn streams(root: &Path, stem: &str, n: usize, uv: usize) -> Result<String> {
        let mut text = String::new();
        for (role, stride) in [("position", 40), ("blend", 32), ("texcoord", uv)] {
            let file = format!("{stem}{role}.buf");
            fs::write(root.join(&file), vec![0; n * stride])?;
            text +=
                &format!("[resource{stem}{role}]\ntype=buffer\nstride={stride}\nfilename={file}\n");
        }
        Ok(text)
    }
    fn ib(root: &Path, id: &str, count: usize, vertices: u32) -> Result<String> {
        let file = format!("{id}.ib");
        let bytes = (0..count)
            .flat_map(|i| ((i as u32) % vertices).to_le_bytes())
            .collect::<Vec<_>>();
        fs::write(root.join(&file), bytes)?;
        Ok(format!(
            "[resource{id}]\ntype=buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename={file}\n"
        ))
    }
    fn run(root: &Path, text: &str) -> (String, Report) {
        let mut data = text.as_bytes().to_vec();
        let mut report = Report::default();
        apply(&root.join("mod.ini"), &mut data, &mut report, &[]);
        assert_eq!(report.fixes, report.draw_fixes);
        (String::from_utf8(data).unwrap(), report)
    }
    fn unchanged(root: &Path, text: &str) {
        let (after, report) = run(root, text);
        assert_eq!(after, text);
        assert_eq!(report.fixes, 0);
    }
    fn seth(root: &Path) -> Result<String> {
        let config = r"[TextureOverrideSethBodyPosition]
hash=c5e25439
handling=skip
vb0=ResourceSethBodyPosition
vb2=ResourceSethBodyBlend
draw=3,0
[TextureOverrideSethBodyTexcoord]
hash=d4837e60
vb1=ResourceSethBodyTexcoord
[TextureOverrideSethBodyA]
hash=00172ec3
match_first_index=0
run=CommandListSkinTexture
ib=ResourceSethBodyAIB
resource\zzmi\normalmap = ref ResourceNormal
run = CommandList\ZZMI\SetTextures ; keep this comment
[ResourceNormal]
filename=normal.dds
";
        Ok(format!(
            "{config}{}{}",
            streams(root, "sethbody", 3, 20)?,
            ib(root, "sethbodyaib", 39456, 3)?
        )
        .replace('\n', "\r\n"))
    }

    #[test]
    fn native_full_draw_after_texture_bindings() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().canonicalize()?;
        let before = seth(&root)?;
        let (after, report) = run(&root, &before);
        assert_eq!(report.fixes, 1);
        assert!(after.contains("hash = b758d72f\r\n"));
        assert!(
            after.contains(
                "hash = 2e990d11\r\noverride_vertex_count = 3\r\noverride_byte_stride = 40"
            )
        );
        assert!(after.contains("SetTextures ; keep this comment\r\n\r\ndrawindexed = auto"));
        assert_eq!(after.matches("drawindexed = auto").count(), 1);
        unchanged(&root, &after);
        Ok(())
    }

    #[test]
    fn native_refuses_shared_conditional_and_partial_parts() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().canonicalize()?;
        let s = seth(&root)?;
        for bad in [
            s.replace("match_first_index=0", "match_first_index=3"),
            s.replace(
                "ib=ResourceSethBodyAIB",
                "if $enabled\nib=ResourceSethBodyAIB\nendif",
            ),
            s.replace("stride=20", "stride=24"),
            s.replace("draw=3,0", "draw=2,0"),
            s.replace("run=CommandListSkinTexture", "run=CommandListCustom"),
            format!("{s}[TextureOverrideUnknown]\nhash=00172ec3\n"),
            format!("{s}[TextureOverrideOther]\nhash=2e990d11\n"),
        ] {
            unchanged(&root, &bad)
        }
        for (length, count) in [(39453, 3), (39459, 3), (39456, 4), (39456, 2)] {
            ib(&root, "sethbodyaib", length, count)?;
            unchanged(&root, &s);
        }
        Ok(())
    }

    #[test]
    fn forward_only_plain_independent_lists_and_layout_identical_uv() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().canonicalize()?;
        let mut s = String::from(
            "[TextureOverride_X_VertexLimitRaise]\nhash=d3c951b9\noverride_byte_stride=40\noverride_vertex_count=4\n",
        );
        for (name, hash, lines) in [
            (
                "Position",
                "ee3c305a",
                "vb0=ResourceXPosition\nvb2=ResourceXBlend\nhandling=skip\ndraw=4,0",
            ),
            ("Texcoord", "f8b92870", "vb1=ResourceXTexcoord"),
            ("Blend", "c3c08f85", ""),
        ] {
            s += &format!(
                "[TextureOverride_VB_X_{name}]\nhash={hash}\nrun=CommandList_VB_X_{name}\n[CommandList_VB_X_{name}]\n{lines}\n"
            );
        }
        for (name, first, count, n) in [("a", 0, 3, 3), ("b", 4368, 6, 4)] {
            s += &format!(
                "[TextureOverride_IB_X_{name}]\nhash=53cdac6c\nmatch_first_index={first}\nhandling=skip\nrun=CommandListSkinTexture\nib=Resource{name}\nrun=CommandList_IB_X_{name}\n[CommandList_IB_X_{name}]\ndrawindexed={count},0,0\n"
            );
            s += &ib(&root, name, count, n)?;
        }
        s += &streams(&root, "x", 4, 24)?;
        let (after, report) = run(&root, &s);
        assert_eq!(report.fixes, 1);
        assert!(after.contains("hash=8ba0b335"));
        assert!(after.contains("hash = c3c08f85"));
        assert!(after.contains("ib=Resourceb\ndrawindexed = 6,0,0"));
        unchanged(&root, &after);
        for bad in [
            s.replace("drawindexed=6,0,0", "drawindexed=3,0,0"),
            s.replace("handling=skip\ndraw=4,0", "draw=4,0\nhandling=skip"),
            s.replace("drawindexed=3,0,0", "if $show\ndrawindexed=3,0,0\nendif"),
            s.replace("stride=24", "stride=20"),
            s.replace("f8b92870", "ffffffff"),
            s.replace("match_first_index=4368", "match_first_index=0"),
            format!("{s}[CommandListMore]\nrun=CommandList_VB_X_Position\n"),
        ] {
            unchanged(&root, &bad)
        }
        Ok(())
    }

    #[test]
    fn shortened_toggle_retains_native_branch_and_color_switch() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().canonicalize()?;
        let selector = "if $tail == 0";
        let color = "if $jacket == 0\nps-t3=ResourceBase\nelse\nps-t3=ResourceOther\nendif";
        let keys = "[KeyTail]\nkey=t\ntype=cycle\n$tail=0,1\n[KeyJacket]\nkey=j\ntype=cycle\n$jacket=0,1\n";
        let mut s = format!(
            "{keys}[TextureOverrideLocalPosition]\n{selector}\nhash=a426e353\nhandling=skip\nvb0=ResourceLocalPosition\nvb2=ResourceLocalBlend\ndraw=3,0\nendif\n[TextureOverrideLocalTexcoord]\n{selector}\nhash=176fb4d5\nvb1=ResourceLocalTexcoord\nendif\n[TextureOverrideced49ff8Head]\nhash=ced49ff8\nmatch_first_index=0\nrun=CommandListSkinTexture\n{selector}\nib=ResourceSubset\nelse\nib=ResourceComplete\nendif\n{color}\n[ResourceBase]\nfilename=a.dds\n[ResourceOther]\nfilename=b.dds\n"
        );
        s += &streams(&root, "local", 3, 20)?;
        s += &streams(&root, "ced49ff8", 4, 20)?;
        s += &ib(&root, "subset", 3, 3)?;
        s += &ib(&root, "complete", 35838, 4)?;
        s += &ib(&root, "ced49ff8head", 35838, 4)?;
        let (after, report) = run(&root, &s);
        assert_eq!(report.fixes, 1);
        assert!(after.starts_with(keys));
        assert!(after.contains("else\nib=ResourceComplete\nendif"));
        assert!(after.contains(&format!(
            "{color}\n\n{selector}\n    handling = skip\n    drawindexed = auto\nendif"
        )));
        assert!(after.contains("hash = dbbbafef"));
        let (again, repeat) = run(&root, &after);
        assert_eq!(again, after);
        assert_eq!(repeat.meshes.get("ff00994d"), Some(&(4, 40)));
        unchanged(&root, &s.replacen(selector, "if $jacket == 0", 1));
        unchanged(&root, &s.replace("$tail=0,1", "$tail=0,1,2"));
        unchanged(
            &root,
            &s.replace("ib=ResourceSubset", "ib=ResourceComplete"),
        );
        ib(&root, "complete", 35838, 3)?;
        unchanged(&root, &s);
        Ok(())
    }
}
