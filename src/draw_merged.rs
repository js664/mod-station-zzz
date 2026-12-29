//! Inline selectors used by multi-skin outfits. Each skin sets a number
//! when binding its own blend stream. A shared, guarded indexed hook uses
//! that number to choose an IB. Never apply one IB length to the whole hook.
use super::*;

struct Selection<'a> {
    guard: String,
    key: String,
    arms: Vec<(u32, &'a str, &'a str, Range<usize>)>,
}

pub(super) fn normalized(model: &Model<'_>, s: &Section) -> Option<Vec<String>> {
    Some(
        model
            .lines(s)?
            .into_iter()
            .map(|l| l.replace([' ', '\t'], ""))
            .collect(),
    )
}

fn texture_setup(line: &str) -> bool {
    line == r"run=commandlist\zzmi\settextures"
        || line.split_once('=').is_some_and(|(key, value)| {
            key.starts_with(r"resource\zzmi\")
                && (value.starts_with("refresource") || value == "null")
        })
}

// Exclude general INI control flow. Every branch must be exactly
//   if $index == N
//       ib = ...
//       drawindexed = ...
// under the same enclosing condition as the skinning commands.
fn select<'a>(model: &Model<'_>, s: &'a Section) -> Option<Selection<'a>> {
    let lines = normalized(model, s)?;
    let [hash, first, count, guard, skip, rest @ ..] = lines.as_slice() else {
        return None;
    };
    if !hash.starts_with("hash=")
        || !first.starts_with("match_first_index=")
        || !count.starts_with("match_index_count=")
        || skip != "handling=skip"
    {
        return None;
    }
    let (true, outer, _) = selector(guard)? else {
        return None;
    };
    let mut body = rest;
    while let [line, tail @ ..] = body {
        if line.starts_with("if$") {
            break;
        }
        if !texture_setup(line) {
            return None;
        }
        body = tail;
    }
    let [branches @ .., end, outer_end] = body else {
        return None;
    };
    let (branches, []) = branches.as_chunks::<3>() else {
        return None;
    };
    if end != "endif" || outer_end != "endif" || !(2..=32).contains(&branches.len()) {
        return None;
    }
    let mut bindings = s
        .fields
        .iter()
        .filter(|(k, _, _)| k == "ib" || k == "drawindexed");
    let mut key = String::new();
    let mut arms = vec![];
    for [test, binding, draw] in branches {
        let (first, name, id) = selector(test)?;
        if first != arms.is_empty()
            || name == outer
            || !key.is_empty() && key != name
            || arms.iter().any(|(i, _, _, _)| *i == id)
        {
            return None;
        }
        if !binding.starts_with("ib=resource") || !draw.starts_with("drawindexed=") {
            return None;
        }
        let (bind, ib, _) = bindings.next()?;
        let (op, expr, range) = bindings.next()?;
        if bind != "ib" || op != "drawindexed" {
            return None;
        }
        key = name.to_string();
        arms.push((id, ib.as_str(), expr.as_str(), range.clone()));
    }
    bindings.next().is_none().then_some(Selection {
        guard: guard.clone(),
        key,
        arms,
    })
}

struct Validated<'a> {
    known: bool,
    position: &'a str,
    uv: &'a str,
    vertices: usize,
    indices: IndexProof,
}

struct IndexProof {
    requested: usize,
    count: usize,
    end: usize,
    bytes: Vec<u8>,
}

// Keep offsets, spacing, comments and line endings byte-for-byte identical.
fn count_edit(expr: &str, range: &Range<usize>, value: usize) -> Option<(Range<usize>, String)> {
    let digits = expr.split(',').next()?.trim_end();
    if digits.is_empty()
        || !digits.bytes().all(|c| c.is_ascii_digit())
        || digits.len() > range.len()
    {
        return None;
    }
    Some((range.start..range.start + digits.len(), value.to_string()))
}

impl<'a> Model<'a> {
    // A skeleton conversion needs every vertex accounted for, even on
    // automatic draws where the INI does not contain a numeric index count.
    pub(super) fn complete_branch(&self, ib: &str, n: usize) -> Option<()> {
        self.complete_branch_with_budget(ib, n, &mut 32_000_000)
    }

    pub(in super::super) fn complete_branch_with_budget(
        &self,
        ib: &str,
        n: usize,
        budget: &mut usize,
    ) -> Option<()> {
        let proof = self.full_indices(ib, "auto", 0, n, budget)?;
        (proof.end == n).then_some(())
    }

    // A selector can safely shorten a complete zero-offset draw if the
    // triangles use exactly the next contiguous span of the bound streams.
    // Refuse shared resources, partial ranges and even a single missing vertex.
    fn full_indices(
        &self,
        ib: &str,
        expr: &str,
        start: usize,
        n: usize,
        budget: &mut usize,
    ) -> Option<IndexProof> {
        if self
            .all
            .iter()
            .flat_map(|x| &x.fields)
            .filter(|(_, v, _)| v == ib)
            .count()
            != 1
        {
            return None;
        }
        let res = self.get(ib)?;
        self.plain(res)?;
        if res.fields.len() != 3 || res.value("type") != "buffer" {
            return None;
        }
        let width = match res.value("format").trim_start_matches("dxgi_format_") {
            "r16_uint" => 2,
            "r32_uint" => 4,
            _ => return None,
        };
        let file = legacy::asset(self.dir, res, ".ib")?;
        let length = usize::try_from(file.metadata().ok()?.len()).ok()?;
        *budget = budget.checked_sub(length)?;
        if length == 0
            || length > 32_000_000
            || length % (3 * width) != 0
            || start >= n
            || n > 2_000_000
        {
            return None;
        }
        let count = length / width;
        let fields = expr.split(',').map(str::trim).collect::<Vec<_>>();
        let requested = match fields.as_slice() {
            ["auto"] => count,
            [number, "0", "0"] => number.parse::<usize>().ok()?,
            _ => return None,
        };
        if requested < count || requested % 3 != 0 || requested > count * 2 {
            return None;
        }
        let bytes = fs::read(file).ok()?;
        if bytes.len() != length {
            return None;
        }
        let mut used = vec![false; n - start];
        let mut end = start;
        for b in bytes.chunks_exact(width) {
            let index = if width == 4 {
                u32::from_le_bytes(b.try_into().ok()?) as usize
            } else {
                u16::from_le_bytes(b.try_into().ok()?) as usize
            };
            *used.get_mut(index.checked_sub(start)?)? = true;
            end = end.max(index + 1);
        }
        if used[..end - start].contains(&false) {
            return None;
        }
        Some(IndexProof {
            requested,
            count,
            end,
            bytes,
        })
    }

    fn selector_skin(
        &self,
        p: &Profile,
        selection: &Selection<'_>,
        id: u32,
    ) -> Option<(&'a Section, bool, usize)> {
        let value = id.to_string();
        let mut matches = self.all.iter().filter(|s| s.value(&selection.key) == value);
        let s = matches.next()?;
        let hash = s.value("hash");
        if matches.next().is_some()
            || hash.len() != 8
            || !hash.bytes().all(|c| c.is_ascii_hexdigit())
            || self.single(hash)?.start != s.start
        {
            return None;
        }
        let position = s.value("vb0");
        let skin = one_value(s, "vb2")?;
        let uv = s.value("vb1");
        let n = draw_count(s.value("draw"))?;
        if normalized(self, s)?
            != [
                format!("hash={hash}"),
                format!("{}={id}", selection.key),
                selection.guard.clone(),
                "handling=skip".into(),
                "ifdraw_type==2||draw_type==4".into(),
                format!("vb1={uv}"),
                format!("vb2={skin}"),
                "checktextureoverride=ib".into(),
                "elifdraw_type==1".into(),
                format!("vb0={position}"),
                format!("vb2={skin}"),
                format!("draw={n},0"),
                "endif".into(),
                "endif".into(),
            ]
        {
            return None;
        }
        let (stride, fmt) = p.layout()?;
        if self.stream(position, &[40])? != n
            || self.stream(skin, &[stride])? != n
            || self.stream(uv, &[migrate::width(fmt)])? != n
        {
            return None;
        }
        if !self.by_hash.get(p.output)?.iter().any(|&i| {
            let limit = &self.all[i];
            limit.value("override_byte_stride") == "40"
                && numeric(limit.value("override_vertex_count")).is_some_and(|v| v >= n)
        }) {
            return None;
        }
        let known = PROFILES.iter().any(|q| {
            q.blend == hash
                && q.ib == p.ib
                && q.output == p.output
                && q.parts == p.parts
                && q.layout() == p.layout()
                && self
                    .single(q.uv)
                    .is_some_and(|tex| tex.fields.iter().any(|(k, v, _)| k == "vb1" && v == uv))
        });
        if !known
            && PROFILES
                .iter()
                .any(|q| [q.position, q.blend, q.uv, q.output, q.ib].contains(&hash))
        {
            return None;
        }
        Some((s, known, n))
    }

    pub(super) fn inline_variants(&self, p: &Profile) -> Option<Plan> {
        if p.parts.len() != 1 || self.single(p.blend).is_none() {
            return None;
        }
        let hook = self.single(p.ib)?;
        if !hook.has("drawindexed") || !hook.has("match_index_count") {
            return None;
        }
        self.part_matches(p, hook)?;
        let selection = select(self, hook)?;
        let mut budget = 64_000_000;
        let mut n = 0;
        let mut edits = vec![];
        let mut notes = vec![];
        let mut checked = vec![];
        let mut used_profile = false;
        for (id, ib, expr, range) in &selection.arms {
            let (s, known, vertices) = self.selector_skin(p, &selection, *id)?;
            used_profile |= s.value("hash") == p.blend;
            let indices = self.full_indices(ib, expr, 0, vertices, &mut budget)?;
            if indices.end != vertices {
                return None;
            }
            let IndexProof {
                requested, count, ..
            } = indices;
            checked.push(Validated {
                known,
                position: s.value("vb0"),
                uv: s.value("vb1"),
                vertices,
                indices,
            });
            n = n.max(vertices);
            if requested > count {
                edits.push(count_edit(expr, range, count)?);
                notes.push(format!(
                    "{} = {id} · {ib} drawindexed {requested} → {count}",
                    selection.key
                ));
            }
        }
        if !used_profile {
            return None;
        }
        for alias in checked.iter().filter(|a| !a.known) {
            // An alternate blend ID is not a reason to remap the skeleton.
            // Accept a count correction only with the very same position and
            // UV resources plus an identical IB under a verified sibling.
            if !checked.iter().any(|peer| {
                peer.known
                    && alias.position == peer.position
                    && alias.uv == peer.uv
                    && alias.vertices == peer.vertices
                    && alias.indices.count == peer.indices.count
                    && alias.indices.bytes == peer.indices.bytes
            }) {
                return None;
            }
        }
        Some(Plan {
            edits,
            notes,
            allocations: vec![(p.output.to_owned(), n, 40)],
            rebuild: false,
            high: n.checked_sub(1)?,
            n,
        })
    }
}

// Other exporters inline a parallel switch into each hook. One explicitly
// excluded option uses the game's original mesh and may still set textures.
// Only recognize matching selectors in the same order, including draw order.
struct Parallel {
    guard: String,
    key: String,
    values: Vec<u32>,
}

impl Parallel {
    fn skin(lines: &[String]) -> Option<Self> {
        let [hash, guard, skip, close, arms @ .., end] = lines else {
            return None;
        };
        let (arms, []) = arms.as_chunks::<6>() else {
            return None;
        };
        if !hash.starts_with("hash=")
            || skip != "handling=skip"
            || close != "endif"
            || end != "endif"
            || !guard.contains("!=")
            || !(2..=32).contains(&arms.len())
        {
            return None;
        }
        let test = guard.replacen("!=", "==", 1);
        let (true, name, vanilla) = selector(&test)? else {
            return None;
        };
        let mut values = vec![];
        for [test, blend, skin, position, draw, end] in arms {
            let (first, key, id) = selector(test)?;
            if first != values.is_empty()
                || key != name
                || id == vanilla
                || values.contains(&id)
                || !blend.starts_with("vb2=resource")
                || skin != "ifdraw_type==1"
                || !position.starts_with("vb0=resource")
                || !draw.starts_with("draw=")
                || end != "endif"
            {
                return None;
            }
            values.push(id);
        }
        Some(Self {
            guard: guard.clone(),
            key: name.to_owned(),
            values,
        })
    }

    fn assignments<'a>(&self, lines: &'a [String], key: &str) -> Option<&'a [String]> {
        let mut rest = lines;
        for (i, &id) in self.values.iter().enumerate() {
            let [test, op, tail @ ..] = rest else {
                return None;
            };
            if selector(test)? != (i == 0, self.key.as_str(), id) || op.split_once('=')?.0 != key {
                return None;
            }
            rest = tail;
        }
        let [end, tail @ ..] = rest else { return None };
        (end == "endif").then_some(tail)
    }

    fn streams(&self, uv: &[String], limit: &[String]) -> Option<()> {
        let [hash, guard, rest @ ..] = uv else {
            return None;
        };
        if !hash.starts_with("hash=")
            || guard != &self.guard
            || self.assignments(rest, "vb1")? != ["endif"]
        {
            return None;
        }
        let [hash, rest @ ..] = limit else {
            return None;
        };
        if !hash.starts_with("hash=")
            || self.assignments(rest, "override_vertex_count")? != ["override_byte_stride=40"]
        {
            return None;
        }
        Some(())
    }

    fn part(&self, lines: &[String]) -> Option<()> {
        let [hash, first, guard, body @ .., end] = lines else {
            return None;
        };
        if !hash.starts_with("hash=")
            || !first.starts_with("match_first_index=")
            || guard != &self.guard
            || end != "endif"
        {
            return None;
        }
        let tail = self.assignments(body, "ib")?;
        let draw = tail.iter().take_while(|line| texture_setup(line)).count();
        let rest = self.assignments(&tail[draw..], "drawindexed")?;
        match rest {
            [] => Some(()),
            [otherwise, tail @ ..]
                if otherwise == "else" && tail.iter().all(|l| texture_setup(l)) =>
            {
                Some(())
            }
            _ => None,
        }
    }
}

pub(super) fn nth<'a>(s: &'a Section, key: &str, i: usize) -> Option<(&'a str, &'a Range<usize>)> {
    let (_, value, r) = s.fields.iter().filter(|(k, _, _)| k == key).nth(i)?;
    Some((value, r))
}

impl Model<'_> {
    pub(super) fn parallel_variants(&self, p: &Profile) -> Option<Plan> {
        let skin = self.single(p.blend)?;
        if !skin.has("draw") || skin.one("draw").is_some() {
            return None;
        }
        let parallel = Parallel::skin(&normalized(self, skin)?)?;
        let uv = self.single(p.uv)?;
        let limit = self.single(p.output)?;
        parallel.streams(&normalized(self, uv)?, &normalized(self, limit)?)?;
        let mut common = false;
        let mut parts = vec![];
        for &idx in self.by_hash.get(p.ib)? {
            let hook = self.get(&self.all[idx].name)?;
            let lines = normalized(self, hook)?;
            if hook.has("match_first_index") {
                parallel.part(&lines)?;
                parts.push((self.part_matches(p, hook)?, hook));
            } else {
                if common
                    || lines
                        != [
                            format!("hash={}", p.ib),
                            parallel.guard.clone(),
                            "handling=skip".into(),
                            "endif".into(),
                        ]
                {
                    return None;
                }
                common = true;
            }
        }
        parts.sort_by_key(|(i, _)| *i);
        if !common
            || parts
                .iter()
                .map(|part| part.0)
                .ne(p.parts.iter().map(|part| part.0))
        {
            return None;
        }
        let (stride, fmt) = p.layout()?;
        let mut n = 0;
        let mut edits = vec![];
        let mut notes = vec![];
        let mut budget = 64_000_000;
        let mut suffixes = HashSet::new();
        for (i, id) in parallel.values.iter().enumerate() {
            let label = format!("{} = {id}", parallel.key);
            let vb = nth(skin, "vb0", i)?.0;
            let blend = nth(skin, "vb2", i)?.0;
            let tex = nth(uv, "vb1", i)?.0;
            let (prefix, suffix) = vb.rsplit_once("position")?;
            if !suffix.starts_with('.')
                || !suffixes.insert(suffix)
                || blend != format!("{prefix}blend{suffix}")
                || tex != format!("{prefix}texcoord{suffix}")
            {
                return None;
            }
            let vertices = self.stream(vb, &[40])?;
            if self.stream(blend, &[stride])? != vertices
                || self.stream(tex, &[migrate::width(fmt)])? != vertices
            {
                return None;
            }
            let (draw, r) = nth(skin, "draw", i)?;
            let requested = draw_count(draw)?;
            let (value, at) = nth(limit, "override_vertex_count", i)?;
            let reserved = numeric(value)?;
            if requested < vertices
                || requested > vertices * 2
                || reserved != requested && reserved != vertices
            {
                return None;
            }
            let mut cursor = 0;
            for (_, part) in &parts {
                let ib = nth(part, "ib", i)?.0;
                let name = part.name.strip_prefix("textureoverride")?;
                if ib != format!("resource{name}ib{suffix}") {
                    return None;
                }
                let (expr, range) = nth(part, "drawindexed", i)?;
                let proof = self.full_indices(ib, expr, cursor, vertices, &mut budget)?;
                cursor = proof.end;
                if proof.count < proof.requested {
                    edits.push(count_edit(expr, range, proof.count)?);
                    notes.push(format!(
                        "{label} · {ib} drawindexed {} → {}",
                        proof.requested, proof.count
                    ));
                }
            }
            if cursor != vertices {
                return None;
            }
            if requested > vertices {
                edits.push(count_edit(draw, r, vertices)?);
                notes.push(format!("{label} draw {requested} → {vertices}"));
                if reserved != vertices {
                    edits.push((at.clone(), vertices.to_string()));
                    notes.push(format!("{label} output {reserved} → {vertices}"));
                }
            }
            n = n.max(vertices);
        }
        Some(Plan {
            edits,
            notes,
            allocations: vec![(p.output.to_string(), n, 40)],
            rebuild: false,
            high: n.checked_sub(1)?,
            n,
        })
    }
}
