//! Package-level legacy exporter mistakes that can be resolved without guesses.
use super::*;

fn simple(data: &[u8], all: &[Section], i: usize) -> Option<Range<usize>> {
    let section = &all[i];
    let span = section.start..all.get(i + 1).map_or(data.len(), |s| s.start);
    let lines = std::str::from_utf8(&data[span.clone()])
        .ok()?
        .lines()
        .skip(1)
        .map(|l| l.split(';').next().unwrap().trim())
        .filter(|l| !l.is_empty());
    (lines.count() == section.fields.len()).then_some(span)
}

// An old export sometimes remains next to the replacement under another
// name. Only retire its three broken declarations when the new draw is
// complete, same profile, and none of the legacy streams is declared.
fn superseded(
    dir: &Path,
    data: &[u8],
    all: &[Section],
    audit: &Audit,
    i: usize,
) -> Option<[usize; 3]> {
    let pos = &all[i];
    let find = |name: &str| {
        let mut it = all.iter().enumerate().filter(|(_, s)| s.name == name);
        let x = it.next()?;
        it.next().is_none().then_some(x)
    };
    let stem = pos.name.strip_suffix("position")?;
    let (u, uv) = find(&format!("{stem}texcoord"))?;
    let (l, lim) = find(&format!("{stem}vertexlimitraise"))?;
    if !position::candidate(pos)
        || pos.fields.len() != 5
        || lim.fields.len() != 1
        || uv.fields.len() != 2
        || find(&format!("{stem}ib")).is_some()
    {
        return None;
    }
    for idx in [i, u, l] {
        simple(data, all, idx)?;
    }
    let prefix = pos.value("vb0").strip_suffix("position")?;
    if !prefix.starts_with("resource")
        || pos.value("vb2") != format!("{prefix}blend")
        || uv.value("vb1") != format!("{prefix}texcoord")
        || [pos.value("vb0"), pos.value("vb2"), uv.value("vb1")]
            .iter()
            .any(|k| audit.names.contains(*k))
    {
        return None;
    }
    let mut profiles = position::PROFILES.iter().filter(|p| {
        p[0] == pos.value("hash") && p[2] == uv.value("hash") && p[4] == lim.value("hash")
    });
    let p = profiles.next()?;
    if profiles.next().is_some() {
        return None;
    }
    let mut modern = all.iter().filter(|s| {
        s.name.starts_with("textureoverride")
            && s.name.ends_with("blend")
            && s.value("hash") == p[1]
    });
    let blend = modern.next()?;
    if modern.next().is_some()
        || blend.value("handling") != "skip"
        || blend.value("draw") != pos.value("draw")
    {
        return None;
    }
    let base = blend.name.strip_suffix("blend")?;
    let uv2 = find(&format!("{base}texcoord"))?.1;
    let limit = find(&format!("{base}vertexlimitraise"))?.1;
    let ib = find(&format!("{base}ib"))?.1;
    if uv2.value("hash") != p[2]
        || limit.value("hash") != p[4]
        || ib.value("hash") != p[3]
        || ib.value("handling") != "skip"
    {
        return None;
    }
    let n = mesh::stream(dir, find(blend.value("vb0"))?.1, 40)?;
    let tex = find(uv2.value("vb1"))?.1;
    let stride = tex.value("stride").parse::<u64>().ok()?;
    if !matches!(stride, 20 | 24 | 28 | 32 | 48)
        || mesh::stream(dir, tex, stride)? != n
        || mesh::stream(dir, find(blend.value("vb2"))?.1, 32)? != n
        || limit.value("override_vertex_count") != n.to_string()
        || pos.value("draw").replace([' ', '\t'], "") != format!("{n},0")
    {
        return None;
    }
    let mut high = None;
    for part in all
        .iter()
        .filter(|s| s.value("hash") == p[3] && s.has("ib"))
    {
        if !part.name.starts_with(base)
            || !p[5]
                .split(',')
                .any(|v| v == part.value("match_first_index"))
        {
            return None;
        }
        let max = mesh::max_index(dir, find(part.value("ib"))?.1, part)?;
        high = Some(high.unwrap_or(0).max(max));
    }
    (high?.checked_add(1)? == n).then_some([i, u, l])
}

pub(super) fn clean(path: &Path, data: &[u8], audit: &mut Audit) -> Option<Vec<u8>> {
    let all = sections(data);
    let mut edits = Vec::<(Range<usize>, String)>::new();
    let mut textures = HashMap::new();
    let mut names = HashMap::new();
    let mut verified = HashSet::new();
    let mut aliases = HashMap::new();
    let mut pending = std::collections::BTreeSet::new();
    let mut disabled = HashSet::new();
    let mut notes = Vec::new();
    for (i, s) in all.iter().enumerate() {
        // A dropped opening bracket can turn a repeated resource into
        // two filename lines under the same section. Require identical copies.
        if s.name.starts_with("resource")
            && s.fields.len() == 2
            && s.fields[0].0 == "filename"
            && s.fields[1].0 == "filename"
            && s.fields[0].1 == s.fields[1].1
            && s.fields[0].1.ends_with(".dds")
        {
            let end = all.get(i + 1).map_or(data.len(), |x| x.start);
            if let Ok(text) = std::str::from_utf8(&data[s.start..end]) {
                let lines = text
                    .lines()
                    .skip(1)
                    .map(|l| l.split(';').next().unwrap().trim())
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>();
                if lines.len() == 3 && lines[1].eq_ignore_ascii_case(&format!("{}]", s.name)) {
                    for line in &lines[1..] {
                        let p = line.as_ptr() as usize - data.as_ptr() as usize;
                        edits.push((p..p, "; Mod Station repeated declaration · ".into()));
                    }
                    notes.push(format!(
                        "Removed malformed duplicate DDS declaration [{}]",
                        s.name
                    ));
                }
            }
        }
        if s.name.starts_with("resource")
            && s.fields.len() == 1
            && s.value("filename").ends_with(".dds")
            && simple(data, &all, i).is_some()
        {
            if textures.insert((&s.name, s.value("filename")), i).is_some() {
                disabled.insert(i);
            }
        }
        if !s.name.starts_with("textureoverride") {
            continue;
        }
        for (k, v, _) in &s.fields {
            if k.starts_with("resource")
                && k.ends_with("vb")
                && k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                && v == "copy vb0"
                && !audit.names.contains(k)
                && all.iter().any(|a| {
                    a.value("hash") == s.value("hash")
                        && !s.value("hash").is_empty()
                        && a.fields
                            .iter()
                            .any(|(key, val, _)| matches!(key.as_str(), "vb0" | "vb3") && val == k)
                })
                && all
                    .iter()
                    .flat_map(|x| &x.fields)
                    .filter(|(key, _, _)| key == k)
                    .count()
                    == 1
            {
                if pending.insert(k.clone()) {
                    if let Some(relinks) = split_draw(path.parent()?, &all, s, k, &audit.names) {
                        edits.extend(relinks);
                    }
                }
            }
        }
        // A low-detail draw can already use the replacement ID. Collapse
        // only identical, unconditional calls at the verified destination.
        if let Some(&(target, offsets)) = RULES.get(s.value("hash"))
            && let Some((_, new_index)) = offsets
                .split(',')
                .filter_map(|x| x.split_once(':'))
                .find(|(old, _)| *old == s.value("match_first_index"))
            && s.fields.len() == 3
            && s.value("run").starts_with("commandlist")
            && simple(data, &all, i).is_some()
            && all.iter().filter(|x| x.name == s.value("run")).count() == 1
            && all.iter().enumerate().any(|(j, other)| {
                other.name.starts_with("textureoverride")
                    && other.value("hash") == target
                    && other.value("match_first_index") == new_index
                    && other.value("run") == s.value("run")
                    && other.fields.len() == 3
                    && simple(data, &all, j).is_some()
            })
        {
            disabled.insert(i);
            continue;
        }
        let h = s.value("hash");
        let value = s.value("this");
        if s.fields.len() != 2
            || !value.starts_with("resource")
            || h.len() != 8
            || !h.bytes().all(|c| c.is_ascii_hexdigit())
            || simple(data, &all, i).is_none()
        {
            continue;
        }
        let mut files = all.iter().filter(|x| x.name == value);
        let Some(res) = files.next() else { continue };
        if files.any(|other| {
            other.fields.len() != 1
                || res.fields.len() != 1
                || other.value("filename") != res.value("filename")
        }) || legacy::asset(path.parent()?, res, ".dds").is_none()
        {
            continue;
        }
        verified.insert(i);
        let target = match RULES.get(h) {
            Some(&("!" | "face", _)) => h,
            Some(&(target, "-")) => target,
            Some(_) => continue,
            None => h,
        };
        aliases
            .entry((target, value))
            .or_insert_with(Vec::new)
            .push(i);
    }
    for ((target, _), ids) in aliases {
        if ids.len() < 2 {
            continue;
        }
        let keep = ids
            .iter()
            .copied()
            .find(|&i| all[i].value("hash") == target)
            .unwrap_or(ids[0]);
        for i in ids {
            let hash = all[i].value("hash");
            if i != keep
                && (all[i].name == all[keep].name
                    || (hash != target && RULES.get(hash).is_some_and(|r| r.0 == target)))
            {
                disabled.insert(i);
            }
        }
    }
    let relinks = edits.iter().filter(|(r, _)| !r.is_empty()).count();
    if relinks > 0 {
        notes.push(format!(
            "Reconnected {} missing split-draw bindings to the verified shared mesh",
            relinks
        ));
    }
    let dir = path.parent()?;
    for (i, s) in all.iter().enumerate() {
        // A null draw intentionally omits this part. Never synthesize geometry
        // or touch the asset itself, even when it is a zero-length placeholder.
        if let Some(part) = s
            .name
            .strip_prefix("resource")
            .and_then(|v| v.strip_suffix("ib"))
            && !part.is_empty()
            && part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            && s.fields.len() == 3
            && s.value("type") == "buffer"
            && matches!(
                s.value("format"),
                "dxgi_format_r32_uint" | "dxgi_format_r16_uint"
            )
            && simple(data, &all, i).is_some()
            && !audit.resource_refs.contains_key(&s.name)
            && all.iter().filter(|x| x.name == s.name).count() == 1
            && let Some(file) = legacy::asset(dir, s, ".ib")
            && file.metadata().is_ok_and(|m| m.len() == 0)
            && let Some((j, draw)) = all
                .iter()
                .enumerate()
                .find(|(_, d)| d.name == format!("textureoverride{part}"))
            && draw.one("ib").is_some_and(|(v, _)| v == "null")
            && (!draw.has("drawindexed")
                || draw.value("drawindexed").replace([' ', '\t'], "") == "0,0,0")
            && draw.has("match_first_index")
            && simple(data, &all, j).is_some()
            && all.iter().any(|x| {
                x.has("hash")
                    && x.value("hash") == draw.value("hash")
                    && (x.has("drawindexed")
                        || all.iter().any(|s| {
                            s.value("hash") == draw.value("hash")
                                && s.value("drawindexed") == "auto"
                                && s.value("handling") == "skip"
                                && !s.has("match_first_index")
                        }))
                    && x.value("ib").starts_with("resource")
            })
        {
            disabled.insert(i);
            audit.report.lines.push(format!(
                "Info   {} is an unused placeholder. The draw explicitly uses ib = null.",
                s.value("filename")
            ));
        }
        if s.name.starts_with("textureoverride")
            && s.value("this").ends_with("normalmap")
            && audit.resource_refs.get(s.value("this")) == Some(&2)
            && context::redundant_map(dir, data, &all, s).is_some()
        {
            disabled.insert(i);
            audit.report.lines.push(format!("Info   Kept the local ps-t4 binding and removed the global {} normal map override.",s.value("hash")));
        }
        if position::candidate(s)
            && let Some(old) = superseded(dir, data, &all, audit, i)
        {
            disabled.extend(old);
            notes.push(format!(
                "Retired obsolete stream overrides [{}] after checking replacement geometry",
                s.name
            ));
        }
        // Some exporters reuse one label for unrelated passive skin passes.
        let h = s.value("hash");
        if s.name.starts_with("textureoverride")
            && s.fields.len() == 2
            && h.len() == 8
            && h.bytes().all(|c| c.is_ascii_hexdigit())
            && s.value("run") == "commandlistskintexture"
            && simple(data, &all, i).is_some()
            && all[..i]
                .iter()
                .any(|other| other.name == s.name && other.value("hash") != h)
            && all
                .iter()
                .filter(|x| x.value("hash") == h && x.name == s.name)
                .count()
                == 1
            && !all.iter().any(|x| x.name == format!("{}.sb.{h}", s.name))
        {
            let end = s.start + data[s.start..].iter().position(|&b| b == b']')?;
            edits.push((end..end, format!(".sb.{h}")));
            notes.push(format!(
                "Separated same-name skin pass [{}] for {h}",
                s.name
            ));
        }
        // SlotFix binds NormalMap with unless_null, so a null input keeps
        // the game's own map. Do not touch direct shader-slot assignments.
        let name = s.value("filename");
        if s.name.starts_with("resource")
            && s.name.ends_with("normalmap")
            && s.fields.len() == 1
            && name.ends_with(".dds")
            && simple(data, &all, i).is_some()
            && Path::new(name)
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
            && matches!(dir.join(name).try_exists(), Ok(false))
            && !audit
                .files
                .contains_key(Path::new(name).file_name()?.to_str()?)
            && audit.resource_refs.get(&s.name) == Some(&1)
            && all.iter().filter(|a| a.name == s.name).count() == 1
        {
            for draw in &all {
                if draw.name.starts_with("textureoverride")
                    && draw.has("ib")
                    && draw.has("drawindexed")
                    && let Some((val, r)) = draw.one(r"resource\zzmi\normalmap")
                    && val == format!("ref {}", s.name)
                    && draw.fields.iter().any(|(k, v, where_)| {
                        k == "run" && v == r"commandlist\zzmi\settextures" && where_.start > r.end
                    })
                {
                    edits.push((r, "null".into()));
                    disabled.insert(i);
                    notes.push(format!(
                        "Use the game normal map for [{}] · {name} absent",
                        draw.name
                    ));
                }
            }
        }
    }
    for (i, s) in all.iter().enumerate() {
        if disabled.contains(&i) {
            let span = simple(data, &all, i)?;
            let mut start = span.start;
            for line in data[span].split_inclusive(|&b| b == 10) {
                let text = std::str::from_utf8(line)
                    .ok()?
                    .trim_start_matches('\u{feff}')
                    .trim();
                if !text.is_empty() && !text.starts_with(';') {
                    let off = start
                        + if line.starts_with(&[239, 187, 191]) {
                            3
                        } else {
                            0
                        };
                    edits.push((off..off, "; Mod Station retired · ".into()))
                }
                start += line.len();
            }
            notes.push(format!(
                "Retired redundant override or resource [{}]",
                s.name
            ));
        } else if verified.contains(&i) {
            // The same section name can be accidentally reused for two resolutions.
            let h = s.value("hash");
            if let Some((other, value)) = names.insert(&s.name, (h, s.value("this")))
                && other != h
                && value == s.value("this")
                && h.len() == 8
                && h.bytes().all(|c| c.is_ascii_hexdigit())
            {
                let distinct = format!("{}.sb.{h}", s.name);
                if !all.iter().any(|x| x.name == distinct) {
                    let end = s.start + data[s.start..].iter().position(|&b| b == b']')?;
                    edits.push((end..end, format!(".sb.{h}")));
                    notes.push(format!(
                        "Separated texture variants in [{}] for {h}",
                        s.name
                    ));
                }
            }
        }
    }
    let eol = if data.windows(2).any(|s| s == b"\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    for name in pending {
        edits.push((data.len()..data.len(), format!("{eol}[{name}]{eol}")));
        audit.names.insert(name.clone());
        notes.push(format!(
            "Declared local vertex buffer used by copy vb0 · [{name}]"
        ))
    }
    if edits.is_empty() {
        return None;
    }
    let mut out = data.to_vec();
    edits.sort_by_key(|e| e.0.start);
    for (r, value) in edits.into_iter().rev() {
        out.splice(r, value.bytes());
    }
    for note in notes {
        audit.report.fixes += 1;
        audit.report.lines.push(format!("Change   {note}"))
    }
    Some(out)
}

// A single whole-file draw can be shortened if the exported triangle list is
// complete, the linked streams agree, and every index is valid. Never trim
// multiple draws, offsets, relative draws or a shared index resource.
pub(super) fn full_draw(
    dir: &Path,
    data: &[u8],
    all: &[Section],
    s: &Section,
    size: u64,
) -> Option<(Range<usize>, String)> {
    if size == 0 || size % 3 != 0 || !s.is_override() || s.has("match_last_index") {
        return None;
    }
    let (expr, range) = s.one("drawindexed")?;
    let fields = expr.split(',').map(str::trim).collect::<Vec<_>>();
    let [count, "0", "0"] = fields.as_slice() else {
        return None;
    };
    let count = count.parse::<u64>().ok()?;
    if count <= size || count % 3 != 0 || count > size.saturating_mul(2) {
        return None;
    }
    let find = |name: &str| {
        let mut it = all.iter().filter(|x| x.name == name);
        let x = it.next()?;
        it.next().is_none().then_some(x)
    };
    let res = s.value("ib");
    if all
        .iter()
        .flat_map(|x| &x.fields)
        .filter(|(_, v, _)| v == res)
        .count()
        != 1
    {
        return None;
    }
    let index = find(res)?;
    let ib = all.iter().find(|a| {
        a.name.ends_with("ib")
            && a.value("handling") == "skip"
            && a.value("hash") == s.value("hash")
    })?;
    let stem = ib.name.strip_suffix("ib")?;
    if !s.name.starts_with(stem) || ib.has("drawindexed") {
        return None;
    }
    let blend = find(&format!("{stem}blend"))?;
    let uv = find(&format!("{stem}texcoord"))?;
    let limit = find(&format!("{stem}vertexlimitraise"))?;
    if !position::PROFILES.iter().any(|p| {
        p[1] == blend.value("hash")
            && p[2] == uv.value("hash")
            && p[3] == s.value("hash")
            && p[4] == limit.value("hash")
            && p[5].split(',').any(|i| i == s.value("match_first_index"))
    }) {
        return None;
    }
    let n = mesh::stream(dir, find(blend.value("vb0"))?, 40)?;
    let tex = find(uv.value("vb1"))?;
    let stride = tex.value("stride").parse::<u64>().ok()?;
    if !matches!(stride, 20 | 24 | 28 | 32 | 36 | 48)
        || mesh::stream(dir, tex, stride) != Some(n)
        || mesh::stream(dir, find(blend.value("vb2"))?, 32) != Some(n)
        || limit.value("override_vertex_count").parse::<usize>().ok()? < n
    {
        return None;
    }
    let full = sections(b"[Draw]\ndrawindexed = auto\n");
    if mesh::max_index(dir, index, &full[0])? >= n {
        return None;
    }
    let replacement = format!("{size}, 0, 0");
    if blend.value("draw").replace(' ', "") != format!("{n},0") {
        // Both totals can be stale. Prove the paired vertex correction on a
        // temporary INI after sizing the IB, including every sibling draw.
        let mut trial = data.to_vec();
        trial.splice(range.clone(), replacement.bytes());
        draws::coupled_overrun(dir, &trial, s, n, count)?;
    }
    Some((range, replacement))
}

// Some exporters split one continuous vertex stream into two disjoint IB
// files, then emit references to part-specific UV/blend sections that do
// not exist. Reuse the shared pair only when both IB ranges prove the split.
fn split_draw(
    dir: &Path,
    all: &[Section],
    capture: &Section,
    cache: &str,
    names: &HashSet<String>,
) -> Option<Vec<(Range<usize>, String)>> {
    let part = cache.strip_suffix("vb")?;
    let suffix = part.chars().last()?;
    if !suffix.is_ascii_lowercase() {
        return None;
    }
    let base = part.strip_suffix(suffix)?;
    let stem = base.strip_prefix("resource")?;
    let prefix = format!("textureoverride{stem}");
    let find = |name: &str| {
        let mut it = all.iter().filter(|x| x.name == name);
        let x = it.next()?;
        it.next().is_none().then_some(x)
    };
    if capture.name != format!("{prefix}{suffix}") || capture.value("handling") != "skip" {
        return None;
    }
    let draw = find(&format!("{prefix}a"))?;
    let blend = find(&format!("{prefix}blend"))?;
    let uv = find(&format!("{prefix}texcoord"))?;
    let limit = find(&format!("{prefix}vertexlimitraise"))?;
    if draw.value("hash") != capture.value("hash")
        || draw.value("match_first_index") != "0"
        || draw.value("vb0") != cache
        || draw.value("vb3") != cache
        || !position::PROFILES.iter().any(|p| {
            p[1] == blend.value("hash")
                && p[2] == uv.value("hash")
                && p[3] == draw.value("hash")
                && p[4] == limit.value("hash")
                && p[5]
                    .split(',')
                    .any(|i| i == capture.value("match_first_index"))
        })
    {
        return None;
    }
    let mut edits = vec![];
    let mut sizes = Vec::new();
    for (key, kind, stride) in [
        ("vb0", "position", 40),
        ("vb1", "texcoord", 0),
        ("vb2", "blend", 32),
    ] {
        let res = format!("{base}{kind}");
        let stream = find(&res)?;
        let step = stream.value("stride").parse::<u64>().ok()?;
        if (stride != 0 && step != stride)
            || (stride == 0 && !matches!(step, 20 | 24 | 28 | 32 | 36 | 48))
        {
            return None;
        }
        let len = fs::metadata(local(dir, stream)?).ok()?.len();
        if len == 0 || len % step != 0 || len / step > 1_000_000 {
            return None;
        }
        sizes.push(len / step);
        if !blend.fields.iter().any(|(k, v, _)| k == key && v == &res) {
            return None;
        }
        if key != "vb0" {
            let (missing, r) = draw.one(key)?;
            if missing != format!("{part}{kind}") || names.contains(missing) {
                return None;
            }
            edits.push((r, res));
        }
    }
    let n = sizes[0];
    if sizes.iter().any(|&v| v != n)
        || limit.value("override_vertex_count").parse::<u64>().ok()? < n
    {
        return None;
    }
    let mut next = 0u64;
    let ibs = draw
        .fields
        .iter()
        .filter(|(k, _, _)| k == "ib")
        .collect::<Vec<_>>();
    if ibs.len() != 2
        || ibs[0].1 != format!("{base}aib")
        || ibs[1].1 != format!("{part}ib")
        || edits.iter().any(|(span, _)| span.start < ibs[1].2.end)
    {
        return None;
    }
    for (_, v, _) in ibs {
        let index = find(v)?;
        if !matches!(index.value("format"), "dxgi_format_r32_uint" | "r32_uint") {
            return None;
        }
        let path = legacy::asset(dir, index, ".ib")?;
        let size = fs::metadata(&path).ok()?.len();
        if size == 0 || size > 32_000_000 || size % 12 != 0 {
            return None;
        }
        let bytes = fs::read(path).ok()?;
        let mut min = u64::MAX;
        let mut max = 0;
        for chunk in bytes.chunks_exact(4) {
            let i = u32::from_le_bytes(chunk.try_into().ok()?) as u64;
            min = min.min(i);
            max = max.max(i);
        }
        if min != next {
            return None;
        }
        next = max + 1;
    }
    (next == n).then_some(edits)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn null_part_and_shared_map_are_repaired_only_with_local_proof() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path().join("mod");
        fs::create_dir(&root)?;
        let ini = root.join("test.ini");
        let text = "[TextureOverrideAnbyA]\nhash=4816de84\nmatch_first_index=0\nrun=CommandListSkinTexture\nib=ResourceAnbyAIB\nps-t4=ResourceAnbyANormalMap\ndrawindexed=3,0,0\n[TextureOverrideAnbyB]\nhash=4816de84\nmatch_first_index=56634\nib=null\n[TextureOverrideAnbyANormalMap]\nhash=ebac056e\nthis=ResourceAnbyANormalMap\n[ResourceAnbyANormalMap]\nfilename=normal.dds\n[ResourceAnbyAIB]\nformat=DXGI_FORMAT_R32_UINT\nfilename=a.ib\n[ResourceAnbyBIB]\ntype=Buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename=b.ib\n";
        let mut dds = vec![0; 144];
        dds[..8].copy_from_slice(b"DDS |\0\0\0");
        dds[12] = 1;
        dds[16] = 1;
        fs::write(root.join("normal.dds"), dds)?;
        fs::write(root.join("a.ib"), [0; 12])?;
        fs::write(root.join("b.ib"), [])?;
        let run = |undo| execute(&root, &d.path().join("history"), undo, |_, _| {});
        fs::write(&ini, text)?;
        let r = run(false);
        assert_eq!(r.fixes, 2, "{:?}", r.lines);
        let all = sections(&fs::read(&ini)?);
        assert!(
            !all.iter()
                .any(|a| a.name == "resourceanbybib" || a.value("hash") == "ebac056e")
        );
        assert_eq!(all[0].value("ps-t4"), "resourceanbyanormalmap");
        assert_eq!(run(false).fixes, 0);
        run(true);
        assert_eq!(fs::read_to_string(&ini)?, text);
        for risky in [
            text.replace("ib=null", "ib=ResourceAnbyBIB"),
            text.replace("ps-t4=", "ps-t5=")
                .replace("ib=null", "ib=ResourceAnbyBIB"),
        ] {
            fs::write(&ini, &risky)?;
            let result = run(false);
            assert!(result.issues > 0);
            assert_eq!(fs::read_to_string(&ini)?, risky);
        }
        Ok(())
    }

    #[test]
    fn fallback_requires_a_single_missing_slotfix_map() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path().join("mod");
        fs::create_dir(&root)?;
        let path = root.join("mod.ini");
        let text = r"[TextureOverrideHair]
hash=12345678
ib=ResourceHair
Resource\ZZMI\NormalMap=ref ResourceHairNormalMap
run=CommandList\ZZMI\SetTextures
drawindexed=auto
[ResourceHairNormalMap]
filename=missing.dds
";
        fs::write(&path, text)?;
        let extra = root.join("extra.ini");
        fs::write(&extra, "[CommandListExtra]\nps-t4=ResourceHairNormalMap\n")?;
        let run = |undo| execute(&root, &d.path().join("history"), undo, |_, _| {});
        run(false);
        assert_eq!(fs::read_to_string(&path)?, text);
        fs::remove_file(extra)?;
        let r = run(false);
        assert!(
            fs::read_to_string(&path)?.contains(r"NormalMap=null"),
            "{:?}",
            r.lines
        );
        assert_eq!(run(false).fixes, 0);
        run(true);
        assert_eq!(fs::read_to_string(&path)?, text);
        fs::write(root.join("missing.dds"), [1; 128])?;
        run(false);
        assert_eq!(fs::read_to_string(&path)?, text);
        Ok(())
    }

    #[test]
    fn exact_aliases_only() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path().join("mod");
        fs::create_dir_all(root.join("shared"))?;
        fs::create_dir_all(root.join("mesh"))?;
        let path = root.join("mesh/mod.ini");
        let text = "[ResourceBody]\nfilename=body.dds\nResourceBody]\nfilename=body.dds\n[TextureOverrideOld]\nhash=36e794ea\nmatch_first_index=0\nrun=CommandListBody\n[TextureOverrideLOD]\nhash=b386901d\nmatch_first_index=0\nrun=CommandListBody\n[CommandListBody]\n$active = 1\n";
        let mut dds = vec![0; 144];
        dds[..8].copy_from_slice(b"DDS |\0\0\0");
        dds[12] = 1;
        dds[16] = 1;
        fs::write(root.join("shared/body.dds"), dds)?;
        fs::write(&path, text)?;
        let run = |undo| execute(&root, &d.path().join("history"), undo, |_, _| {});
        let r = run(false);
        assert_eq!((r.fixes, r.issues), (3, 0), "{:?}", r.lines);
        let all = sections(&fs::read(&path)?);
        assert_eq!(all.iter().filter(|s| s.is_override()).count(), 1);
        assert_eq!(all[0].value("filename"), r"..\shared\body.dds");
        assert_eq!(run(false).fixes, 0);
        assert!(run(true).title.starts_with("Rolled back"));
        assert_eq!(fs::read_to_string(&path)?, text);
        let different = text.replacen("run=CommandListBody", "run=CommandListOther", 1);
        fs::write(&path, different)?;
        assert!(run(false).issues > 0);
        assert_eq!(
            sections(&fs::read(&path)?)
                .iter()
                .filter(|s| s.is_override())
                .count(),
            2
        );
        Ok(())
    }

    #[test]
    fn shorten_only_single_whole_triangle_draw() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().canonicalize()?;
        for (f, n) in [("p", 40), ("t", 28), ("b", 32)] {
            fs::write(dir.join(format!("{f}.buf")), vec![0; 3 * n])?
        }
        fs::write(dir.join("a.ib"), [0, 0, 1, 0, 2, 0])?;
        let text = "[TextureOverrideDemoIB]\nhash=3afb3865\nhandling=skip\n[TextureOverrideDemoBlend]\nhash=ad8e1d95\nvb0=ResourceP\nvb2=ResourceB\ndraw=3,0\n[TextureOverrideDemoTexcoord]\nhash=38b31082\nvb1=ResourceT\n[TextureOverrideDemoVertexLimitRaise]\nhash=2c856fbc\noverride_vertex_count=3\n[TextureOverrideDemoA]\nhash=3afb3865\nmatch_first_index=0\nib=ResourceA\ndrawindexed=6,0,0\n[ResourceA]\nformat=r16_uint\nfilename=a.ib\n[ResourceP]\nstride=40\nfilename=p.buf\n[ResourceB]\nstride=32\nfilename=b.buf\n[ResourceT]\nstride=28\nfilename=t.buf\n";
        let check = |t: &str| {
            let all = sections(t.as_bytes());
            full_draw(&dir, t.as_bytes(), &all, &all[4], 3)
        };
        assert_eq!(check(text).unwrap().1, "3, 0, 0");
        for bad in ["6,3,0", "6,0,1", "6,0,0\ndrawindexed=6,0,0", "5,0,0"] {
            assert!(check(&text.replace("6,0,0", bad)).is_none());
        }
        fs::write(dir.join("a.ib"), [0, 0, 1, 0, 3, 0])?;
        assert!(check(text).is_none());
        Ok(())
    }
}
