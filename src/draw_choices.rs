//! Some exports removed alternate models from the final index buffer but
//! kept the old selector and combined vertex total. Only reuse a surviving
//! choice when the authored ranges and every remaining vertex agree.
use super::*;

struct Call {
    field: Range<usize>,
    start: usize,
    count: usize,
}
impl Call {
    fn end(&self) -> Option<usize> {
        self.start.checked_add(self.count)
    }

    fn set(&self, count: usize, start: usize, edits: &mut Edits) {
        if (count, start) != (self.count, self.start) {
            edits.push((self.field.clone(), format!("{count}, {start}, 0")));
        }
    }
}

fn selector<'a>(line: &'a str, prefix: &str) -> Option<(&'a str, usize)> {
    let (var, key) = line.strip_prefix(prefix)?.split_once("==")?;
    if var.is_empty()
        || !var.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || !matches!(key, "0" | "1" | "2" | "3")
    {
        return None;
    }
    Some((var, key.parse().ok()?))
}

struct IndexedChoices {
    base: Call,
    groups: Vec<Vec<Call>>,
    total: usize,
}

impl Model<'_> {
    pub(super) fn choices_candidate(&self, p: &Profile) -> bool {
        matches!(p.parts.len(), 1 | 2)
            && self
                .single(p.blend)
                .is_some_and(|s| s.has("draw") && !s.has("checktextureoverride"))
            && self.by_hash.get(p.ib).is_some_and(|ids| {
                ids.len() == 1 + p.parts.len()
                    && ids.iter().any(|&i| {
                        self.all[i]
                            .fields
                            .iter()
                            .filter(|(k, _, _)| k == "drawindexed")
                            .nth(3)
                            .is_some()
                    })
            })
    }

    // Only the stock texture loader and a closed texture choice can
    // precede the geometry. Never move a draw across a material change.
    fn choice_prefix(&self, lines: &[String]) -> Option<()> {
        let mut branch = None;
        let mut bound = false;
        for l in lines {
            if let Some((var, 0)) = selector(l, "if$") {
                if !bound || branch.replace((var, 0)).is_some() {
                    return None;
                }
            } else if let Some((var, 1)) = selector(l, "elseif$") {
                if branch.replace((var, 1)) != Some((var, 0)) {
                    return None;
                }
            } else if l == "endif" {
                if branch.take()?.1 != 1 {
                    return None;
                }
            } else {
                let (key, value) = l.split_once('=')?;
                match key {
                    "hash" | "match_first_index" if branch.is_none() => {}
                    "$active" if branch.is_none() && value == "1" => {}
                    "ib" if branch.is_none() && !bound => bound = true,
                    "run" if value == "commandlistskintexture" => {}
                    "ps-t3" | "ps-t4" | "ps-t5" | "ps-t6"
                        if bound && value.starts_with("resource") && self.get(value).is_some() => {}
                    _ => return None,
                }
            }
        }
        (bound && branch.is_none()).then_some(())
    }

    fn choice_groups(&self, s: &Section) -> Option<IndexedChoices> {
        let lines = compact(self.lines(s)?);
        let first = lines.iter().position(|l| l.starts_with("drawindexed="))?;
        self.choice_prefix(&lines[..first])?;
        let mut calls = s.fields.iter().filter(|(key, _, _)| key == "drawindexed");
        let mut next = |line: &str| -> Option<Call> {
            let (_, value, r) = calls.next()?;
            if line.strip_prefix("drawindexed=")? != value.replace([' ', '\t'], "") {
                return None;
            }
            let mut args = value.split(',').map(str::trim);
            let count = args.next()?.parse::<usize>().ok()?;
            let start = args.next()?.parse::<usize>().ok()?;
            if args.next()? != "0"
                || args.next().is_some()
                || !count.is_multiple_of(3)
                || !start.is_multiple_of(3)
                || count.checked_add(start)? > 8_000_000
            {
                return None;
            }
            Some(Call {
                count,
                start,
                field: r.clone(),
            })
        };
        let constant = self.get("constants")?;
        let mut it = lines[first..].iter();
        let base = next(it.next()?)?;
        if base.start != 0 {
            return None;
        }
        let mut names = HashSet::new();
        let mut groups = Vec::new();
        while let Some(line) = it.next() {
            let (name, mut key) = selector(line, "if$")?;
            if !names.insert(name) || constant.value(&format!("global persist ${name}")) != "0" {
                return None;
            }
            let mut choices = vec![];
            loop {
                choices.push((key, next(it.next()?)?));
                let next = it.next()?;
                if next == "endif" {
                    break;
                }
                let (other, idx) = selector(next, "elseif$")?;
                if other != name || choices.len() >= 4 {
                    return None;
                }
                key = idx;
            }
            choices.sort_by_key(|(k, _)| *k);
            if !choices.iter().enumerate().all(|(i, (key, _))| i == *key) {
                return None;
            }
            groups.push(
                choices
                    .into_iter()
                    .map(|(_, call)| call)
                    .collect::<Vec<_>>(),
            );
        }
        if calls.next().is_some() {
            return None;
        }
        let mut ordered = groups.iter().flatten().collect::<Vec<_>>();
        ordered.sort_by_key(|call| call.start);
        let mut total = base.count;
        for call in ordered {
            if call.start != total {
                return None;
            }
            total = call.end()?;
        }
        Some(IndexedChoices {
            base,
            groups,
            total,
        })
    }

    fn sole_buffer(&self, name: &str) -> Option<()> {
        let res = self.get(name)?;
        self.plain(res)?;
        (res.fields.len() == 3
            && res.value("type") == "buffer"
            && self
                .all
                .iter()
                .flat_map(|s| &s.fields)
                .filter(|(k, v, _)| {
                    k == name || v.split_ascii_whitespace().any(|token| token == name)
                })
                .count()
                == 1)
            .then_some(())
    }

    pub(super) fn choice_draws(&self, p: &Profile) -> Option<(Vec<u8>, String)> {
        if !self.choices_candidate(p)
            || self.by_hash.contains_key(p.position)
            || self.by_name.contains_key("commandlistskintexture")
        {
            return None;
        }
        let blend = self.single(p.blend)?;
        let stem = blend.name.strip_suffix("blend")?;
        let component = stem.strip_prefix("textureoverride")?;
        let uv = self.single(p.uv)?;
        let out = self.single(p.output)?;
        let common = self.get(&format!("{stem}ib"))?;
        for s in [uv, out, common] {
            self.plain(s)?
        }
        let (skin, fmt) = p.layout()?;
        let tex = migrate::width(fmt);
        let requested = draw_count(blend.value("draw"))?;
        if common.value("hash") != p.ib
            || common.value("handling") != "skip"
            || common.fields.len() != 2
            || out.name != format!("{stem}vertexlimitraise")
            || out.fields.len() != 3
            || numeric(out.value("override_vertex_count"))? != requested
            || numeric(out.value("override_byte_stride"))? != 40 + skin + tex
            || uv.name != format!("{stem}texcoord")
            || uv.fields.len() != 2
            || uv.value("vb1") != format!("resource{component}texcoord")
            || blend.value("vb0") != format!("resource{component}position")
            || blend.value("vb2") != format!("resource{component}blend")
        {
            return None;
        }
        let shape = format!(
            "hash={}\nhandling=skip\nvb2={}\nif DRAW_TYPE == 1\nvb0={}\ndraw={requested},0\nendif",
            p.blend,
            blend.value("vb2"),
            blend.value("vb0")
        );
        if compact(self.lines(blend)?) != compact(shape.lines()) {
            return None;
        }
        let n = self.stream(blend.value("vb0"), &[40])?;
        if requested <= n
            || requested > n.checked_mul(3)?
            || self.stream(blend.value("vb2"), &[skin])? != n
            || self.stream(uv.value("vb1"), &[tex])? != n
        {
            return None;
        }
        for name in [blend.value("vb0"), blend.value("vb2"), uv.value("vb1")] {
            self.sole_buffer(name)?
        }

        let mut edits = vec![];
        let mut combined = Vec::new();
        let mut next_row = 0;
        let mut note = None;
        for (i, &(first, _)) in p.parts.iter().enumerate() {
            let tag = if i == 0 { 'a' } else { 'b' };
            let part = self.get(&format!("{stem}{tag}"))?;
            let ib = part.value("ib");
            if part.value("hash") != p.ib
                || self.part_matches(p, part)? != first
                || ib != format!("resource{component}{tag}ib")
                || mesh::index_width(self.get(ib)?)? != 4
            {
                return None;
            }
            self.sole_buffer(ib)?;
            let (file, len) = self.full_index_file(ib)?;
            let bytes = fs::read(file).ok()?;
            if bytes.len() != len.checked_mul(4)? {
                return None;
            }
            let indices = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|v| u32::from_le_bytes(*v) as usize);
            if indices.clone().min()? != next_row {
                return None;
            }
            next_row = indices.max()?.checked_add(1)?;
            combined.extend_from_slice(&bytes);
            let choices = self.choice_groups(part)?;
            if i + 1 < p.parts.len() {
                // The independent first part must already cover its whole IB.
                if choices.total != len
                    || choices.base.count == 0
                    || choices
                        .groups
                        .iter()
                        .any(|g| g.len() != 1 || g[0].count == 0)
                {
                    return None;
                }
            } else {
                if choices.total.checked_sub(len)? < requested - n {
                    return None;
                }
                note = Some(choices.repair(bytes.as_chunks::<4>().0, p.parts.len(), &mut edits)?);
            }
        }
        if edits.is_empty() || next_row != n {
            return None;
        }
        ranges::full_coverage(&combined, 4, n)?;
        let mut trial = self.data.to_vec();
        if !splice(&mut trial, edits) {
            return None;
        }
        let all = sections(&trial);
        let m = Model::new(self.dir, &trial, &all, self.staged);
        let plan = m.plan(p, false)?;
        if plan.n != n
            || plan.high + 1 != n
            || plan.edits.is_empty()
            || !splice(&mut trial, plan.edits)
        {
            return None;
        }
        let all = sections(&trial);
        let m = Model::new(self.dir, &trial, &all, self.staged);
        let check = m.plan(p, false)?;
        if !check.edits.is_empty()
            || check.n != n
            || check.high + 1 != n
            || draw_count(m.single(p.blend)?.value("draw"))? != n
            || m.single(p.blend)?.value("checktextureoverride") != "ib"
            || numeric(m.single(p.output)?.value("override_vertex_count"))? != n
        {
            return None;
        }
        Some((
            trial,
            format!("{} · {} · {}", p.label, note?, plan.notes.join(" · ")),
        ))
    }
}

impl IndexedChoices {
    fn repair(&self, indices: &[[u8; 4]], parts: usize, edits: &mut Edits) -> Option<String> {
        let [left, right] = self.groups.as_slice() else {
            return None;
        };
        if self.base.count != 0 || self.total <= indices.len() {
            return None;
        }
        let total = indices.len();
        match (parts, left.as_slice(), right.as_slice()) {
            // A valid default prefix and selected mesh end exactly at EOF.
            // Other positive choices point entirely beyond it. Keep the
            // original explicit zero-count choice hidden.
            (1, [prefix], [keep, others @ .., hide]) if !others.is_empty() => {
                if prefix.start != 0
                    || prefix.count == 0
                    || keep.count == 0
                    || keep.start != prefix.end()?
                    || keep.end()? != total
                    || hide.count != 0
                    || hide.start != self.total
                {
                    return None;
                }
                let mut next = total;
                for alt in others {
                    if alt.count == 0 || alt.start != next {
                        return None;
                    }
                    alt.set(keep.count, keep.start, edits);
                    next = alt.end()?;
                }
                hide.set(0, total, edits);
                Some(format!(
                    "{} missing choices now use the surviving {} indices · kept the hidden choice",
                    others.len(),
                    keep.count
                ))
            }
            // Two former alternatives and a short independent attachment.
            // Preserve the attachment's exact length only when its new start
            // is a complete boundary between disjoint vertex ranges.
            (2, [main, alt], [tail]) => {
                let split = total.checked_sub(tail.count)?;
                if tail.count == 0
                    || tail.count >= split
                    || main.start != 0
                    || main.count <= total
                    || alt.start != main.end()?
                    || alt.count <= total
                    || tail.start != alt.end()?
                    || main.count > 2 * split
                    || alt.count > 2 * split
                {
                    return None;
                }
                let (before, after) = indices.split_at(split);
                let read = |b: &[u8; 4]| u32::from_le_bytes(*b);
                if before.iter().map(read).max()?.checked_add(1)? != after.iter().map(read).min()? {
                    return None;
                }
                main.set(split, 0, edits);
                alt.set(split, 0, edits);
                tail.set(tail.count, split, edits);
                Some(format!(
                    "both choices use the remaining {split} indices · kept the separate {}-index attachment",
                    tail.count
                ))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn indices(root: &Path, tag: &str, values: &[u32]) -> Result<String> {
        let file = format!("sample{tag}.ib");
        let bytes = values
            .iter()
            .flat_map(|i| i.to_le_bytes())
            .collect::<Vec<_>>();
        fs::write(root.join(&file), bytes)?;
        Ok(format!(
            "[ResourceSample{tag}IB]\ntype=Buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename={file}\n"
        ))
    }

    fn mesh(root: &Path, body: bool) -> Result<String> {
        let (blend, uv, out, ib, skin, tex, n, old) = if body {
            (
                "9381fa0b", "5204f58d", "2be39a26", "bd385763", 32, 32, 15, 23,
            )
        } else {
            ("0db288cb", "0e117b28", "992028e7", "5b30f4da", 8, 24, 6, 11)
        };
        let mut t = format!(
            r"[Constants]
global persist $choice = 0
global persist $trim = 0
global persist $detail = 0
global persist $skin = 0
global $active = 0
[KeyPart]
condition = $active == 1
key = x
type = cycle
$trim = 0,1
[TextureOverrideSampleBlend]
hash={blend}
handling=skip
vb2=ResourceSampleBlend
if DRAW_TYPE == 1
    vb0=ResourceSamplePosition
    draw={old},0
endif
[TextureOverrideSampleTexcoord]
hash={uv}
vb1=ResourceSampleTexcoord
[TextureOverrideSampleVertexLimitRaise]
hash={out}
override_vertex_count={old}
override_byte_stride={}
[TextureOverrideSampleIB]
hash={ib}
handling=skip
[TextureOverrideSampleA]
$active=1
hash={ib}
match_first_index=0
run=CommandListSkinTexture
ib=ResourceSampleAIB
",
            40 + skin + tex
        );
        if body {
            t += r"drawindexed = 6, 0, 0
if $detail == 0
    drawindexed = 6, 6, 0
endif
[TextureOverrideSampleB]
hash=bd385763
match_first_index=39972
run=CommandListSkinTexture
ib=ResourceSampleBIB
if $skin == 0
    run=CommandListSkinTexture
    ps-t3=ResourceMaterial
else if $skin == 1
    run=CommandListSkinTexture
    ; optional texture removed
endif
drawindexed = 0, 0, 0
if $choice == 1
    drawindexed = 21, 18, 0 ; absent model
else if $choice == 0
    drawindexed = 18, 0, 0
endif
if $trim == 0
    drawindexed = 3, 39, 0
endif
[ResourceMaterial]
filename=sample.dds
";
            t += &indices(root, "A", &[0, 1, 2, 3, 4, 5, 0, 2, 3, 1, 2, 5])?;
            t += &indices(
                root,
                "B",
                &[6, 7, 8, 9, 10, 11, 6, 7, 11, 8, 9, 10, 12, 13, 14],
            )?;
        } else {
            t += r"drawindexed = 0, 0, 0
if $trim == 0
    drawindexed = 3, 0, 0
endif
if $choice == 0
    drawindexed = 3, 3, 0
else if $choice == 1
    drawindexed = 3, 6, 0
else if $choice == 2
    drawindexed = 3, 9, 0
else if $choice == 3
    drawindexed = 0, 12, 0 ; hide
endif
";
            t += &indices(root, "A", &[0, 1, 2, 3, 4, 5])?;
        }
        for (role, stride) in [("position", 40), ("blend", skin), ("texcoord", tex)] {
            let file = format!("sample{role}.buf");
            fs::write(root.join(&file), vec![0; n * stride])?;
            t +=
                &format!("[ResourceSample{role}]\ntype=Buffer\nstride={stride}\nfilename={file}\n");
        }
        Ok(t)
    }

    fn run(root: &Path, src: &str) -> (String, Report) {
        let mut data = src.as_bytes().to_vec();
        let mut r = Report::default();
        let path = root.join("sample.ini");
        super::super::apply(&path, &mut data, &mut r, &[]);
        super::super::super::apply(&path, &mut data, &mut r, &[], false);
        (String::from_utf8(data).unwrap(), r)
    }
    fn unchanged(root: &Path, src: &str) {
        let (out, r) = run(root, src);
        assert_eq!(r.fixes, 0, "{:?}", r.lines);
        assert_eq!(out, src);
    }

    #[test]
    fn surviving_variant_keeps_the_explicit_hide_and_all_keys() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().canonicalize()?;
        let src = mesh(&root, false)?.replace('\n', "\r\n");
        let (out, r) = run(&root, &src);
        assert_eq!(r.draw_fixes, 1, "{:?}", r.lines);
        assert_eq!(r.meshes.get("992028e7"), Some(&(6, 72)));
        assert_eq!(out.matches("drawindexed = 3, 3, 0").count(), 3);
        assert!(out.contains("else if $choice == 3\r\n    drawindexed = 0, 6, 0 ; hide"));
        assert!(out.contains("if $trim == 0\r\n    drawindexed = 3, 0, 0"));
        assert!(out.starts_with(src.split_once("[TextureOverrideSampleBlend]").unwrap().0));
        unchanged(&root, &out);
        for change in [
            src.replace("drawindexed = 0, 12, 0", "drawindexed = 3, 12, 0"),
            src.replace("drawindexed = 3, 6, 0", "drawindexed = 0, 6, 0"),
            src.replace("drawindexed = 3, 9, 0", "drawindexed = 3, 6, 0"),
            src.replace("else if $choice == 1", "else if $trim == 1"),
            src.replace("else if $choice == 2", "else if $choice == 1"),
            src.replace("if $trim == 0", "if $trim == 1"),
            src.replace("global persist $choice = 0", "global persist $choice = 2"),
            src.replace("draw=11,0", "draw=10,0"),
            src.replace("override_vertex_count=11", "override_vertex_count=6"),
        ] {
            unchanged(&root, &change)
        }
        Ok(())
    }

    #[test]
    fn separate_attachment_needs_a_disjoint_boundary_and_full_coverage() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().canonicalize()?;
        let src = mesh(&root, true)?;
        let (out, r) = run(&root, &src);
        assert_eq!(r.draw_fixes, 1, "{:?}", r.lines);
        assert_eq!(r.meshes.get("2be39a26"), Some(&(15, 104)));
        assert_eq!(out.matches("drawindexed = 12, 0, 0").count(), 2);
        assert!(out.contains("drawindexed = 12, 0, 0 ; absent model"));
        assert!(out.contains("if $trim == 0\n    drawindexed = 3, 12, 0"));
        assert!(out.contains("if $detail == 0\n    drawindexed = 6, 6, 0"));
        assert!(
            out.contains(
                "if $skin == 0\n    run=CommandListSkinTexture\n    ps-t3=ResourceMaterial"
            )
        );
        unchanged(&root, &out);
        for change in [
            src.replace("3, 39, 0", "3, 36, 0"),
            src.replace("21, 18, 0", "21, 15, 0"),
            src.replace("if $choice == 1", "if $choice == 2"),
            src.replace("3, 39, 0", "6, 39, 0"),
            src.replace("match_first_index=39972", "match_first_index=39975"),
            src.replace("drawindexed = 6, 6, 0", "drawindexed = 3, 6, 0"),
            src.replace("if $trim == 0", "run=CommandListSkinTexture\nif $trim == 0"),
            src.replace("if $trim == 0", "if $trim == 0\nps-t4=ResourceMaterial"),
            src.replace("stride=32", "stride=24"),
            src.replace("if DRAW_TYPE == 1", "if $show == 1"),
            src.clone() + "[CommandListOther]\nib=ResourceSampleBIB\n",
        ] {
            unchanged(&root, &change)
        }
        for rows in [
            [6, 7, 8, 9, 10, 12, 6, 7, 11, 8, 9, 10, 11, 13, 14], // seam
            [6, 7, 8, 9, 10, 6, 6, 7, 10, 8, 9, 10, 12, 13, 14],  // missing row
            [6, 7, 8, 9, 10, 11, 6, 7, 11, 8, 9, 10, 12, 13, 15], // overrun
            [6, 7, 8, 9, 10, 11, 6, 7, 11, 8, 9, 10, 12, 12, 14], // repeated index
        ] {
            indices(&root, "B", &rows)?;
            unchanged(&root, &src);
        }
        Ok(())
    }
}
