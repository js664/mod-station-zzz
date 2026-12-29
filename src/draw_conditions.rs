//! Recover lost block boundaries in exporter-generated INIs.
//! 3DMigoto closes command lists per section. A guard left open in one
//! section cannot be closed in the next. Never strip a working selector.
use super::*;
#[path = "draw_master_variants.rs"]
mod master_variants;

struct Line<'a> {
    at: usize,
    end: usize,
    indent: &'a str,
    code: String,
}

fn commands<'a>(model: &Model<'a>, s: &Section) -> Option<Vec<Line<'a>>> {
    let mut at = s.start;
    let mut lines = vec![];
    for (i, raw) in model.text(s)?.split_inclusive('\n').enumerate() {
        let start = at;
        at += raw.len();
        if i == 0 {
            continue;
        }
        let code = raw.split(';').next()?.trim();
        if !code.is_empty() {
            if code.starts_with('[') {
                return None;
            }
            lines.push(Line {
                at: start,
                end: at,
                indent: &raw[..raw.len() - raw.trim_start().len()],
                code: code.to_ascii_lowercase(),
            });
        }
    }
    Some(lines)
}

fn value<'a>(line: &'a Line, key: &str) -> Option<&'a str> {
    let (a, b) = line.code.split_once('=')?;
    (a.trim() == key).then_some(b.trim())
}

fn slot(line: &Line) -> Option<u32> {
    let (lhs, rhs) = line.code.strip_prefix("if ")?.trim().split_once("==")?;
    if lhs.trim() != "$managed_slot_id" {
        return None;
    }
    let group = rhs
        .trim()
        .strip_prefix(r"$\modmanageragl\group_")?
        .strip_suffix(r"\active_slot")?;
    if !group.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    group.parse().ok()
}

fn declared(all: &[Section], variable: &str) -> bool {
    all.iter()
        .filter(|s| s.name == "constants")
        .flat_map(|s| &s.fields)
        .filter(|(k, v, _)| {
            k.strip_prefix("global ")
                .is_some_and(|k| k.strip_prefix("persist ").unwrap_or(k) == variable)
                && v.parse::<i32>().is_ok()
        })
        .count()
        == 1
}

fn valid_part(model: &Model<'_>, s: &Section) -> bool {
    model.by_hash.contains_key(s.value("hash"))
        && PROFILES
            .iter()
            .any(|p| p.ib == s.value("hash") && model.part_matches(p, s).is_some())
}

fn slot_block(model: &Model<'_>, s: &Section, lines: &[Line]) -> Option<usize> {
    // AGL wraps each override in one identical check. A missing inner
    // terminator must precede the producer's match_priority / activation
    // trailer, or $active would incorrectly depend on the last option.
    let group = slot(lines.first()?)?;
    if !declared(model.all, "$managed_slot_id") || lines.last()?.code != "endif" || lines.len() < 6
    {
        return None;
    }
    let mut end = lines.len() - 2;
    if value(&lines[end], "$active") == Some("1") {
        end -= 1;
    }
    let priority = value(&lines[end], "match_priority")?;
    priority.parse::<i32>().ok()?;
    if value(&lines[1], "hash") != Some(s.value("hash")) || s.value("match_priority") != priority {
        return None;
    }
    let first = lines[2..end]
        .iter()
        .position(|l| l.code.starts_with("if "))?
        + 2;
    if lines[2..first].iter().any(|l| {
        !matches!(
            l.code.split_once('=').map(|p| p.0.trim()),
            Some("match_first_index" | "run" | "ib")
        )
    }) {
        return None;
    }
    let draw = valid_part(model, s) && s.value("ib").starts_with("resource");
    let action = if draw {
        "drawindexed"
    } else if first == 2 && s.has("this") {
        "this"
    } else {
        return None;
    };
    let mut variable = None;
    let mut choices = HashSet::new();
    let mut branches = lines[first..end].chunks_exact(2);
    for (i, branch) in branches.by_ref().enumerate() {
        let test = if i == 0 {
            branch[0].code.strip_prefix("if ")?
        } else {
            branch[0]
                .code
                .strip_prefix("elif ")
                .or_else(|| branch[0].code.strip_prefix("else if "))?
        };
        let (var, opt) = test.split_once("==")?;
        let var = var.trim();
        if var.len() <= 1
            || !var.starts_with('$')
            || !var[1..]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || var == "$managed_slot_id"
            || variable.replace(var).is_some_and(|old| old != var)
            || !choices.insert(opt.trim().parse::<i32>().ok()?)
        {
            return None;
        }
        let assignment = value(&branch[1], action)?;
        if draw {
            let fields = assignment.split(',').map(str::trim).collect::<Vec<_>>();
            let [count, offset, "0"] = fields.as_slice() else {
                return None;
            };
            if count.parse::<u32>().ok()? % 3 != 0 || offset.parse::<u32>().ok()? % 3 != 0 {
                return None;
            }
        } else if !assignment.starts_with("resource") || model.get(assignment).is_none() {
            return None;
        }
    }
    if !branches.remainder().is_empty() || !declared(model.all, variable?) {
        return None;
    }
    if draw {
        // A newly reachable option must not issue an out-of-range draw.
        let high = model.indices(s.value("ib"), s)?;
        let p = PROFILES
            .iter()
            .find(|p| p.ib == s.value("hash") && model.part_matches(p, s).is_some())?;
        let body = model.single(p.blend)?;
        let tex = model.single(p.uv)?;
        let n = model.count(p, body.value("vb0"), body.value("vb2"), tex.value("vb1"))?;
        if draw_count(body.value("draw"))? != n || high >= n {
            return None;
        }
    }
    // Corroborate the trailer in a separate, complete sibling block.
    if !model
        .all
        .iter()
        .filter(|peer| {
            peer.start != s.start
                && peer.name.starts_with("textureoverride")
                && peer.value("match_priority") == priority
        })
        .any(|peer| {
            commands(model, peer).is_some_and(|r| {
                r.len() >= 4
                    && slot(&r[0]) == Some(group)
                    && value(&r[1], "hash") == Some(peer.value("hash"))
                    && r.last().unwrap().code == "endif"
                    && r[2..r.len() - 1]
                        .iter()
                        .all(|l| l.code.contains('=') && !l.code.starts_with("if "))
            })
        })
    {
        return None;
    }
    Some(end)
}

fn merged_close(model: &Model<'_>, s: &Section, lines: &[Line]) -> Option<usize> {
    // Only copy an omitted final endif when a sibling part has the same
    // selector and command sequence, including the nested texture control.
    let name = s.name.strip_prefix("textureoverride")?;
    let stem = name.get(..name.len().checked_sub(1)?)?;
    if stem.is_empty()
        || lines.len() < 8
        || !valid_part(model, s)
        || s.has("ib") && s.value("ib") != format!("resource{name}ib")
        || value(lines.last()?, "run") != Some(r"commandlist\zzmi\settextures")
    {
        return None;
    }
    let gate = lines[2].code.strip_prefix(r"if $\")?;
    let (master, choice) = gate.split_once("==")?;
    if !master.trim().ends_with(r"\master\swapvar") {
        return None;
    }
    choice.trim().parse::<u32>().ok()?;
    let mut depth = 0u32;
    if !s.has(r"resource\zzmi\diffuse") {
        return None;
    }
    for l in &lines[2..] {
        if l.code.starts_with("if ") {
            depth += 1;
        } else if l.code == "endif" {
            depth = depth.checked_sub(1)?;
        } else if !l.code.contains('=') && l.code != "else" {
            return None;
        }
        if depth == 0 {
            return None;
        }
    }
    if depth != 1 {
        return None;
    }
    let hash = s.value("hash");
    for &idx in model.by_hash.get(hash)? {
        let peer = &model.all[idx];
        let Some(other) = peer.name.strip_prefix("textureoverride") else {
            continue;
        };
        if peer.start == s.start
            || !other.starts_with(stem)
            || other.len() != name.len()
            || peer.value("match_first_index") == s.value("match_first_index")
            || !valid_part(model, peer)
        {
            continue;
        }
        let reference = commands(model, peer)?;
        if reference.len() != lines.len() + 1 || reference.last()?.code != "endif" {
            continue;
        }
        if lines.iter().zip(&reference).all(|(a, b)| {
            value(a, "match_first_index").is_some() && value(b, "match_first_index").is_some()
                || a.code
                    == b.code
                        .replace(&format!("resource{other}"), &format!("resource{name}"))
        }) {
            return Some(lines.last()?.end);
        }
    }
    None
}

fn orphan_face(model: &Model<'_>, s: &Section, r: &[Line]) -> Option<()> {
    // One pasted Face block has no local slot variable, no terminator and
    // no manager anywhere else in the file. The section label can still
    // name the donor. Require the current face ID and two local mesh IDs.
    if r.len() != 6
        || slot(&r[0]).is_none()
        || value(&r[1], "hash") != Some(s.value("hash"))
        || value(&r[2], "run") != Some("commandlistskintexture")
        || value(&r[4], "run") != Some(r"commandlist\zzmi\settextures")
        || value(&r[5], "match_priority") != Some("0")
        || model.by_hash.get(s.value("hash"))?.len() != 1
    {
        return None;
    }
    let source = value(&r[3], r"resource\zzmi\diffuse")?.strip_prefix("ref resource")?;
    let res = model.get(&format!("resource{source}"))?;
    if res.fields.len() != 1 || !assets::image(&legacy::asset(model.dir, res, ".dds")?) {
        return None;
    }
    let data = std::str::from_utf8(model.data).ok()?.to_ascii_lowercase();
    if data.matches("$managed_slot_id").count() != 1
        || data.matches(r"\modmanageragl\").count() != 1
        || data
            .trim_start_matches('\u{feff}')
            .lines()
            .any(|l| l.trim_start().starts_with("namespace"))
    {
        return None;
    }
    let mut owners = PROFILES
        .iter()
        .filter(|p| p.ib == s.value("hash") && p.label.ends_with(" Face"));
    let owner = owners.next()?.label.strip_suffix(" Face")?;
    if owners.next().is_some()
        || !["Hair", "Body"].iter().all(|part| {
            PROFILES.iter().any(|p| {
                p.label == format!("{owner} {part}")
                    && model
                        .single(p.blend)
                        .is_some_and(|v| v.has("draw") && v.value("handling") == "skip")
                    && model.by_hash.contains_key(p.ib)
            })
        })
    {
        return None;
    }
    Some(())
}

// A detached endif on a reservation makes the whole draw appear to be
// conditional. Only remove it from an otherwise complete current profile.
// Use the streams and the mod's actual indices, not the stock index count.
fn plain_reservation(model: &Model<'_>, s: &Section) -> Option<()> {
    let id = s.value("hash");
    if !s.name.ends_with("vertexlimitraise") || model.single(id)?.start != s.start {
        return None;
    }
    let count = s.value("override_vertex_count").parse::<usize>().ok()?;
    let stride = s.value("override_byte_stride").parse::<usize>().ok()?;
    if !(40..=128).contains(&stride) {
        return None;
    }
    let p = PROFILES.iter().find(|p| {
        p.output == id
            && model.single(p.blend).is_some()
            && model.single(p.uv).is_some()
            && model.by_hash.contains_key(p.ib)
    })?;
    let skin = model.single(p.blend)?;
    let tex = model.single(p.uv)?;
    if skin.value("handling") != "skip"
        || draw_count(skin.value("draw"))? != count
        || model.count(p, skin.value("vb0"), skin.value("vb2"), tex.value("vb1"))? != count
    {
        return None;
    }
    let draws = model.draws(p)?;
    (draws.complete && draws.high.checked_add(1)? == count).then_some(())
}

// Legacy auto draws sometimes have the final endif of a removed
// selector. Require the complete, unconditional local texture block,
// companion streams and inherited draw before retiring that one token.
fn orphan_texture_close(model: &Model<'_>, s: &Section, lines: &[Line]) -> Option<usize> {
    let [hash, first, run, ib, diffuse, normal, light, material, end] = lines else {
        return None;
    };
    if end.code != "endif"
        || value(run, "run")? != "commandlistskintexture"
        || model.by_name.contains_key("commandlistskintexture")
        || value(first, "match_first_index")? != s.value("match_first_index")
        || value(ib, "ib")? != s.value("ib")
    {
        return None;
    }
    let id = value(hash, "hash")?;
    let mut profiles = PROFILES.iter().filter(|p| {
        p.ib == id
            && model.part_matches(p, s).is_some()
            && model.single(p.blend).is_some()
            && model.single(p.uv).is_some()
            && model.single(p.output).is_some()
    });
    let p = profiles.next()?;
    if profiles.next().is_some() || !model.matched_skin(p, &[]) {
        return None;
    }
    for (line, key) in [
        (diffuse, "ps-t3"),
        (normal, "ps-t4"),
        (light, "ps-t5"),
        (material, "ps-t6"),
    ] {
        let name = value(line, key)?;
        if !name.starts_with("resource") {
            return None;
        }
        let image = model.get(name)?;
        model.plain(image)?;
        if legacy::asset(model.dir, image, ".dds")?
            .metadata()
            .ok()?
            .len()
            < 128
        {
            return None;
        }
    }
    let blend = model.single(p.blend)?;
    let uv = model.single(p.uv)?;
    let (skin, fmt) = p.layout()?;
    let n = model.stream(blend.value("vb0"), &[40])?;
    if n == 0
        || model.stream(blend.value("vb2"), &[skin])? != n
        || model.stream(uv.value("vb1"), &[migrate::width(fmt)])? != n
        || blend.value("handling") != "skip"
        || draw_count(blend.value("draw"))? != n
        || numeric(model.single(p.output)?.value("override_vertex_count"))? != n
    {
        return None;
    }
    let draws = model.draws(p)?;
    let common = draws.common?;
    model.plain(common)?;
    (draws.complete
        && draws.high.checked_add(1)? == n
        && common.value("drawindexed") == "auto"
        && draws
            .parts
            .iter()
            .any(|d| d.inherited && d.hook.start == s.start && d.body.start == s.start))
    .then_some(end.at)
}

fn stray(model: &Model<'_>, s: &Section, r: &[Line]) -> Option<usize> {
    // Only comment a surplus terminator in simple, otherwise complete
    // sections. Do not repair arbitrary control flow by balancing counts.
    match r {
        [hash, count, stride, close]
            if close.code == "endif"
                && value(hash, "hash").is_some()
                && value(count, "override_vertex_count").is_some()
                && value(stride, "override_byte_stride").is_some()
                && plain_reservation(model, s).is_some() =>
        {
            Some(close.at)
        }
        [file, close]
            if s.name.starts_with("resource")
                && close.code == "endif"
                && value(file, "filename")?.ends_with(".dds")
                && model.all.iter().any(|o| {
                    o.is_override()
                        && o.fields
                            .iter()
                            .any(|(_, v, _)| assets::reference(v) == Some(s.name.as_str()))
                }) =>
        {
            Some(close.at)
        }
        [hash, skip, close]
            if value(hash, "hash").is_some()
                && value(skip, "handling") == Some("skip")
                && close.code == "endif" =>
        {
            Some(close.at)
        }
        [_, _, _, test, call, other, first, close, textures]
            if valid_part(model, s)
                && test.code.starts_with("if $")
                && value(call, "run")?.starts_with("commandlist")
                && other.code == "else"
                && first.code == "endif"
                && close.code == "endif"
                && value(textures, "run") == Some(r"commandlist\zzmi\settextures") =>
        {
            Some(close.at)
        }
        _ => orphan_texture_close(model, s, r),
    }
}

pub(crate) fn clean(path: &Path, data: &[u8], audit: &mut Audit) -> Option<Vec<u8>> {
    let all = sections(data);
    let model = Model::new(path.parent()?, data, &all, &[]);
    let mut notes = vec![];
    let mut edits = vec![];
    for s in &all {
        if model.get(&s.name).is_none() {
            continue;
        }
        let resource = s.name.starts_with("resource") && s.has("filename");
        if !resource
            && !(s.name.starts_with("textureoverride")
                && s.value("hash").len() == 8
                && s.value("hash").bytes().all(|c| c.is_ascii_hexdigit()))
        {
            continue;
        }
        let Some(r) = commands(&model, s) else {
            continue;
        };
        let count = r.iter().filter(|l| l.code.starts_with("if ")).count();
        let ends = r.iter().filter(|l| l.code == "endif").count();
        if count == ends {
            continue;
        }
        let (at, insert, message) = if count == ends + 1 && !resource {
            if let Some(i) = slot_block(&model, s, &r) {
                let indent = r.iter().skip(1).find(|l| l.code.starts_with("if "))?.indent;
                (
                    r[i].at,
                    format!("{indent}endif{}", model.eol),
                    "Closed an outfit option inside its manager slot",
                )
            } else if let Some(at) = merged_close(&model, s, &r) {
                let before = if data[..at].ends_with(b"\n") {
                    ""
                } else {
                    model.eol
                };
                let after = if at == data.len() && !before.is_empty() {
                    ""
                } else {
                    model.eol
                };
                (
                    at,
                    format!("{before}endif{after}"),
                    "Closed the merged outfit selector",
                )
            } else if !audit.names.contains("constants") && orphan_face(&model, s, &r).is_some() {
                (
                    r[0].at,
                    "; Mod Station · undeclared slot · ".into(),
                    "Removed an undeclared slot condition from the face texture",
                )
            } else {
                continue;
            }
        } else if count + 1 == ends
            && let Some(at) = stray(&model, s, &r)
        {
            (
                at,
                "; Mod Station · stray · ".into(),
                "Retired an unmatched endif",
            )
        } else {
            continue;
        };
        edits.push((at..at, insert));
        notes.push(format!("Change   [{}] · {message}", s.name));
    }
    if edits.is_empty() {
        return None;
    }
    let mut out = data.to_vec();
    if !splice(&mut out, edits) {
        return None;
    }
    audit.report.fixes += notes.len();
    audit.report.lines.extend(notes);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        for (file, width) in [("p.buf", 40), ("t.buf", 20), ("b.buf", 32)] {
            fs::write(dir.join(file), vec![0; 3 * width]).unwrap();
        }
        fs::write(dir.join("hair.ib"), [0, 0, 1, 0, 2, 0].repeat(14360)).unwrap();
        (temp, dir.join("x.ini"))
    }
    #[test]
    fn remove_only_a_detached_close_in_a_verified_auto_draw() {
        let (_temp, ini) = fixture();
        let dir = ini.parent().unwrap();
        fs::write(dir.join("phone.ib"), [0, 0, 1, 0, 2, 0]).unwrap();
        let mut dds = [0u8; 144];
        dds[..4].copy_from_slice(b"DDS ");
        fs::write(dir.join("map.dds"), dds).unwrap();
        let src = "[TextureOverridePhoneBlend]\nhash=312b6e12\nhandling=skip\nvb2=ResourceB\nif DRAW_TYPE == 1\nvb0=ResourceP\ndraw=3,0\nendif\n[TextureOverridePhoneTexcoord]\nhash=2e6484db\nvb1=ResourceT\n[TextureOverridePhoneVertexLimitRaise]\nhash=38ce65ff\noverride_vertex_count=3\noverride_byte_stride=92\n[TextureOverridePhoneIB]\nhash=cd519abe\nhandling=skip\ndrawindexed=auto\n[TextureOverridePhoneA]\nhash=cd519abe\nmatch_first_index=0\nrun=CommandListSkinTexture\nib=ResourceIndex\nps-t3=ResourceMap\nps-t4=ResourceMap\nps-t5=ResourceMap\nps-t6=ResourceMap\nendif ; abandoned\n[ResourceMap]\nfilename=map.dds\n[ResourceIndex]\nformat=r16_uint\nfilename=phone.ib\n[ResourceB]\nstride=32\nfilename=b.buf\n[ResourceP]\nstride=40\nfilename=p.buf\n[ResourceT]\nstride=20\nfilename=t.buf\n";
        let fixed = clean(&ini, src.as_bytes(), &mut Audit::default()).unwrap();
        assert_eq!(
            fixed,
            src.replace(
                "endif ; abandoned",
                "; Mod Station · stray · endif ; abandoned"
            )
            .as_bytes()
        );
        assert!(clean(&ini, &fixed, &mut Audit::default()).is_none());
        for (old, new) in [
            ("ps-t3=", "if $toggle\nps-t3="),
            ("ps-t4=", "ps-t8="),
            ("phone.ib", "absent.ib"),
            ("map.dds", "absent.dds"),
            ("=auto", "=3,0,0"),
            ("draw=3", "draw=6"),
            ("stride=20", "stride=24"),
            ("cd519abe", "cd519ab0"),
            ("endif ; abandoned", "else\nendif ; abandoned"),
        ] {
            assert!(
                clean(
                    &ini,
                    src.replace(old, new).as_bytes(),
                    &mut Audit::default()
                )
                .is_none(),
                "{old}"
            );
        }
    }
    fn repair_text(source: &str, changes: usize) -> String {
        let (_temp, ini) = fixture();
        let mut audit = Audit::default();
        let data = clean(&ini, source.as_bytes(), &mut audit).unwrap();
        assert_eq!(audit.report.fixes, changes);
        assert!(clean(&ini, &data, &mut audit).is_none());
        String::from_utf8(data).unwrap()
    }
    fn unchanged(source: &str) {
        let (_temp, ini) = fixture();
        assert!(clean(&ini, source.as_bytes(), &mut Audit::default()).is_none());
    }
    const MANAGED: &str = r"[Constants]
global $managed_slot_id = 1
global persist $acc = 0

[KeyToggle]
condition = $active == 1 && $managed_slot_id == $\modmanageragl\group_29\active_slot
key = ctrl up
type = cycle
$acc = 0,1

[TextureOverrideHairIB]
if $managed_slot_id == $\modmanageragl\group_29\active_slot
hash = ac8e9ee3
handling = skip
match_priority = 0
$active = 1
endif

[TextureOverrideHairA]
if $managed_slot_id == $\modmanageragl\group_29\active_slot
hash = ac8e9ee3
match_first_index = 0
ib = ResourceHairAIB
    if $acc == 0
    drawindexed = 21816, 0, 0
    elif $acc == 1
    drawindexed = 21264, 21816, 0 ; final draw
match_priority = 0
$active = 1
endif

[TextureOverrideHairBlend]
hash=d7eb400e
vb0=ResourceP
vb2=ResourceB
draw=3,0
[TextureOverrideHairTexcoord]
hash=d4841137
vb1=ResourceT
[ResourceP]
stride=40
filename=p.buf
[ResourceB]
stride=32
filename=b.buf
[ResourceT]
stride=20
filename=t.buf
[ResourceHairAIB]
format=r16_uint
filename = hair.ib
";
    #[test]
    fn managed_closes_before_activation_and_preserves_every_trigger() {
        let src = format!("\u{feff}{}", MANAGED.replace('\n', "\r\n"));
        let after = repair_text(&src, 1);
        assert_eq!(
            after,
            src.replace("; final draw\r\n", "; final draw\r\n    endif\r\n")
        );
    }
    #[test]
    fn skip_ambiguous_gates_and_preserve_complete_slots() {
        for unsafe_ini in [
            MANAGED.replace("global $managed_slot_id = 1", ""),
            MANAGED.replace("21264, 21816", "21267, 21816"),
            MANAGED.replace("hair.ib", "missing.ib"),
            MANAGED.replace("global persist $acc = 0", ""),
            MANAGED.replace("elif $acc == 1", "elif $other == 1"),
            MANAGED.replace("elif $acc == 1", "elif $acc == 0"),
            MANAGED.replace("elif $acc == 1", "elif $acc == 1 && $guard"),
            MANAGED.replace("; final draw", "; final draw\n    endif"),
            MANAGED.replace("; final draw", "; final draw\n    run = Something"),
            MANAGED.replace("match_first_index = 0", "match_first_index = 300"),
            MANAGED.replacen(
                "group_29\\active_slot\nhash",
                "group_10\\active_slot\nhash",
                1,
            ),
        ] {
            unchanged(&unsafe_ini)
        }
    }
    #[test]
    fn managed_texture_and_single_optional_part() {
        let mut src = MANAGED.replace(
            "[ResourceHairAIB]",
            r"[TextureOverrideHairDiffuse]
if $managed_slot_id == $\modmanageragl\group_29\active_slot
hash = 7e38b38b
if $acc == 0
this=ResourceMap
match_priority = 0
endif
[ResourceMap]
filename = map.dds
[ResourceHairAIB]",
        );
        src = src.replace(
            "    elif $acc == 1\n    drawindexed = 21264, 21816, 0 ; final draw\n",
            "",
        );
        let fixed = repair_text(&src, 2);
        assert!(fixed.contains("this=ResourceMap\nendif\nmatch_priority"));
        assert!(fixed.contains("21816, 0, 0\n    endif\nmatch_priority"));
    }
    #[test]
    fn merged_requires_identical_sibling_and_keeps_final_newline_style() {
        let a = r"[TextureOverrideAriaFaceA]
hash=27966f80
match_priority=1
if $\aria\master\swapvar == 1
match_first_index = 0
ib=ResourceAriaFaceAIB
if $skin == 0
Resource\ZZMI\Diffuse=ref ResourceAriaFaceAWarm
else if $skin == 1
Resource\ZZMI\Diffuse=ref ResourceAriaFaceAVanilla
endif
run=CommandList\ZZMI\SetTextures";
        let b = a
            .replace("FaceA", "FaceB")
            .replace("first_index = 0", "first_index = 6990");
        let text = format!("{a}\nendif\n{b}");
        assert_eq!(repair_text(&text, 1), format!("{text}\nendif"));
        unchanged(&b);
        unchanged(&text.replacen("swapvar == 1", "swapvar == 2", 1));
        unchanged(&text.replacen("FaceAWarm", "Other", 1));
        unchanged(&text.replacen("first_index = 0", "first_index = 1", 1));
    }
    #[test]
    fn detached_reservation_endif_requires_linked_streams_and_indexed_draw() -> Result<()> {
        let (_temp, ini) = fixture();
        fs::write(ini.parent().unwrap().join("t.buf"), [0; 72])?;
        let source = r"[TextureOverrideBodyBlend]
hash = d27d0e6b
handling = skip
vb2 = ResourceB
if DRAW_TYPE == 1
    vb0 = ResourceP
    draw = 3, 0
endif
[TextureOverrideBodyTexcoord]
hash = f589a51f
vb1 = ResourceT
[TextureOverrideBodyVertexLimitRaise]
hash = 0c01e6a5
override_vertex_count = 3
override_byte_stride = 96

endif ; surplus

[TextureOverrideBodyIB]
hash = 26a487ff
handling = skip
drawindexed = auto
[TextureOverrideBodyA]
hash = 26a487ff
match_first_index = 0
run = CommandListSkinTexture
ib = ResourceAIB
[ResourceP]
stride=40
filename=p.buf
[ResourceB]
stride=32
filename=b.buf
[ResourceT]
stride=24
filename=t.buf
[ResourceAIB]
format=r16_uint
filename=hair.ib
"
        .replace('\n', "\r\n");
        let attempt = |s: &str| clean(&ini, s.as_bytes(), &mut Audit::default());
        let after = String::from_utf8(attempt(&source).unwrap())?;
        assert_eq!(
            after,
            source.replace("endif ; surplus", "; Mod Station · stray · endif ; surplus")
        );
        let all = sections(after.as_bytes());
        let model = Model::new(ini.parent().unwrap(), after.as_bytes(), &all, &[]);
        let p = PROFILES.iter().find(|p| p.ib == "26a487ff").unwrap();
        assert_eq!(model.plan(p, false).unwrap().n, 3);
        for keep in [
            after,
            source.replace("hash = 0c01e6a5", "if $enabled\r\nhash = 0c01e6a5"),
            source.replace("hash = 0c01e6a5", "hash = ffffffff"),
            source.replace("count = 3", "count = 1"),
            source.replace("hair.ib", "missing.ib"),
            source.replace("stride=24", "stride=20"),
            source.replace("match_first_index = 0", "match_first_index = 1"),
            source.replace("stride = 96", "stride = 96\r\n$active = 1"),
        ] {
            assert!(attempt(&keep).is_none())
        }
        fs::write(ini.parent().unwrap().join("hair.ib"), [0, 0, 1, 0, 3, 0])?;
        assert!(attempt(&source).is_none());
        Ok(())
    }
    #[test]
    fn stray_terminators_preserve_original_commands() {
        let src = r"[TextureOverride01]
hash = b11ff137
handling = skip
endif

[TextureOverrideAliceFaceC]
hash = b078ff22
match_first_index = 10074
$active = 1
if $anim == 1
run = CommandListAliceFrame
else
  endif
endif
run = CommandList\ZZMI\SetTextures

[TextureOverrideSeedFaceC]
hash = 09d9dca7
Resource\ZZMI\Diffuse = ref ResourceMap
[ResourceMap]
filename = map.dds
endif";
        let after = repair_text(src, 3);
        assert_eq!(after.replace("; Mod Station · stray · ", ""), src);
        unchanged("[TextureOverrideDemo]\nhash=abcdef12\nrun = unsafe\nendif\n");
        unchanged("[ResourceMap]\nfilename=map.dds\nendif");
    }
    #[test]
    fn copied_face_gate_requires_an_undeclared_orphan_and_local_evidence() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let ini = root.join("example.ini");
        let mut texture = [0u8; 144];
        texture[..8].copy_from_slice(b"DDS |\0\0\0");
        texture[12] = 1;
        texture[16] = 1;
        let src = r"[TextureOverrideCissiaBodyBlend]
hash = 3b944072
handling = skip
draw = 3, 0
[TextureOverrideCissiaBodyIB]
hash = ff2ec4d6
[TextureOverrideCissiaHairBlend]
hash = b93219f1
handling = skip
draw = 3, 0
[TextureOverrideCissiaHairIB]
hash = e4785f80
[TextureOverrideDonorFaceAIB]
if $managed_slot_id == $\modmanageragl\group_2\active_slot
hash = d1a31f0b
run = CommandListSkinTexture
Resource\ZZMI\Diffuse = ref ResourceDonorFaceADiffuse
run = CommandList\ZZMI\SetTextures
match_priority = 0
[ResourceDonorFaceADiffuse]
filename = donor.dds";
        let attempt = |s: &str| clean(&ini, s.as_bytes(), &mut Audit::default());
        assert!(attempt(src).is_none());
        fs::write(root.join("donor.dds"), texture)?;
        let out = String::from_utf8(attempt(src).unwrap())?;
        assert_eq!(out.replace("; Mod Station · undeclared slot · ", ""), src);
        for candidate in [
            out,
            format!("[Constants]\nglobal $managed_slot_id = 1\n{src}"),
            src.replace("b93219f1", "ffffffff"),
            src.replace("priority = 0", "priority = 0\nendif"),
            format!("namespace = own\n{src}"),
        ] {
            assert!(attempt(&candidate).is_none());
        }
        Ok(())
    }
}

// An export can itself be an option in a second merger. Pass the original
// draw planner an in-memory view with the identical wrappers lifted from
// all overrides. Restore their exact text before exposing any changed INI.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Selector {
    namespace: String,
    choice: u32,
}
impl Selector {
    fn parse(line: &Line) -> Option<Self> {
        let (name, value) = line.code.strip_prefix(r"if $\")?.split_once("==")?;
        let namespace = name.trim().strip_suffix(r"\swapvar")?;
        let prefix = namespace.strip_suffix(r"\master")?;
        if prefix.is_empty()
            || !prefix
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        {
            return None;
        }
        Some(Self {
            namespace: namespace.into(),
            choice: value.trim().parse().ok()?,
        })
    }
}

struct Master {
    hash: String,
    choices: Vec<u32>,
}
fn master_name(data: &[u8]) -> Option<String> {
    let mut names = std::str::from_utf8(data)
        .ok()?
        .trim_start_matches('\u{feff}')
        .lines()
        .map(|l| l.split(';').next().unwrap().trim())
        .take_while(|l| !l.starts_with('['))
        .filter_map(|l| {
            let (key, value) = l.split_once('=')?;
            key.trim()
                .eq_ignore_ascii_case("namespace")
                .then(|| value.trim().to_ascii_lowercase())
        });
    let name = names.next()?;
    names.next().is_none().then_some(name)
}
fn local_master(data: &[u8]) -> Option<Master> {
    let all = sections(data);
    if !declared(&all, "$swapvar") {
        return None;
    }
    let mut keys = all
        .iter()
        .filter(|s| s.name.starts_with("key") && s.has("$swapvar"));
    let key = keys.next()?;
    if keys.next().is_some()
        || key.value("type") != "cycle"
        || key.value("condition").replace([' ', '\t'], "") != "$active==1"
    {
        return None;
    }
    let choices = key
        .value("$swapvar")
        .split(',')
        .map(|v| v.trim().parse().ok())
        .collect::<Option<Vec<u32>>>()?;
    let mut active = all.iter().filter(|s| {
        s.name.starts_with("textureoverride") && s.fields.len() == 2 && s.value("$active") == "1"
    });
    let hash = active.next()?.value("hash").to_string();
    if active.next().is_some() || hash.len() != 8 || choices.len() < 2 {
        return None;
    }
    Some(Master { hash, choices })
}
type Masters = HashMap<String, Option<Master>>;

struct Envelope {
    open: String,
    close: String,
}
struct Managed {
    p: &'static Profile,
    selectors: [Selector; 2],
    wrappers: HashMap<String, Envelope>,
    plain: Vec<u8>,
}
fn restore_guards(
    path: &Path,
    plain: &[u8],
    wrappers: &HashMap<String, Envelope>,
) -> Option<Vec<u8>> {
    let all = sections(plain);
    let model = Model::new(path.parent()?, plain, &all, &[]);
    let mut edits = vec![];
    for s in all.iter().filter(|s| s.name.starts_with("textureoverride")) {
        let wrapper = wrappers.get(&s.name)?;
        let lines = commands(&model, s)?;
        let hash = lines.first()?;
        if lines.len() < 2 || value(hash, "hash") != Some(s.value("hash")) {
            return None;
        }
        for l in lines
            .iter()
            .filter(|l| value(l, "match_priority").is_some())
        {
            edits.push((l.at..l.end, String::new()));
        }
        let last = lines
            .iter()
            .rev()
            .find(|l| value(l, "match_priority").is_none())?;
        if last.at <= hash.at {
            return None;
        }
        edits.push((hash.end..hash.end, wrapper.open.clone()));
        let mut close = wrapper.close.clone();
        if !plain[..last.end].ends_with(b"\n") {
            close.insert_str(0, model.eol)
        }
        if !close.ends_with('\n') && last.end < plain.len() {
            close += model.eol;
        }
        edits.push((last.end..last.end, close));
    }
    let mut result = plain.to_vec();
    splice(&mut result, edits).then_some(result)
}

impl Managed {
    fn lift(path: &Path, data: &[u8], masters: &Masters) -> Option<Self> {
        let raw = std::str::from_utf8(data).ok()?;
        if raw.lines().any(|line| {
            line.trim_start()
                .to_ascii_lowercase()
                .starts_with("namespace")
        }) {
            return None;
        }
        let all = sections(data);
        if all.iter().any(|s| s.name.starts_with("shaderoverride")) {
            return None;
        }
        let model = Model::new(path.parent()?, data, &all, &[]);
        let mut draws = all
            .iter()
            .filter(|s| s.name.starts_with("textureoverride") && s.has("draw") && s.has("vb2"));
        let draw = draws.next()?;
        if draws.next().is_some() || !draw.name.ends_with("position") {
            return None;
        }
        let p = PROFILES.iter().find(|p| {
            p.position == draw.value("hash")
                && model.by_hash.contains_key(p.ib)
                && model.by_hash.contains_key(p.output)
                && model.by_hash.contains_key(p.uv)
                && model.matched_skin(p, &[])
        })?;
        let mut wrappers = HashMap::new();
        let mut selectors = None;
        let mut edits = vec![];
        for s in all.iter().filter(|s| s.name.starts_with("textureoverride")) {
            let lines = commands(&model, s)?;
            let [hash, priority, outer, inner, body @ .., end1, end2] = lines.as_slice() else {
                return None;
            };
            if value(hash, "hash") != Some(s.value("hash"))
                || value(priority, "match_priority") != Some(s.value("match_priority"))
                || end1.code != "endif"
                || end2.code != "endif"
                || body.iter().any(|line| {
                    !line.code.contains('=')
                        || line.code.starts_with("if ")
                        || line.code.starts_with("elif ")
                        || line.code.starts_with("else ")
                })
            {
                return None;
            }
            let pair = [Selector::parse(outer)?, Selector::parse(inner)?];
            if pair[0].namespace == pair[1].namespace
                || pair[0].choice != s.value("match_priority").parse::<u32>().ok()?
            {
                return None;
            }
            let master = masters.get(&pair[0].namespace)?.as_ref()?;
            if !master.choices.contains(&pair[0].choice) || master.hash != p.position {
                return None;
            }
            if let Some(provider) = masters.get(&pair[1].namespace)
                && !provider.as_ref()?.choices.contains(&pair[1].choice)
            {
                return None;
            }
            if selectors.as_ref().is_some_and(|earlier| *earlier != pair) {
                return None;
            }
            selectors = Some(pair);
            let name = if s.start == draw.start {
                format!("{}blend", s.name.strip_suffix("position")?)
            } else {
                s.name.clone()
            };
            let open = format!(
                "{}{}{}",
                &raw[priority.at..priority.end],
                &raw[outer.at..outer.end],
                &raw[inner.at..inner.end]
            );
            let close = format!("{}{}", &raw[end1.at..end1.end], &raw[end2.at..end2.end]);
            if wrappers.insert(name, Envelope { open, close }).is_some() {
                return None;
            }
            for line in [outer, inner, end1, end2] {
                edits.push((line.at..line.end, String::new()));
            }
            if s.value("hash") == p.uv || s.value("hash") == p.ib && !s.has("match_first_index") {
                edits.push((priority.at..priority.end, String::new()));
            }
        }
        let mut plain = data.to_vec();
        if !splice(&mut plain, edits) {
            return None;
        }
        Some(Managed {
            p,
            selectors: selectors?,
            wrappers,
            plain,
        })
    }

    fn convert(mut self, path: &Path, masters: &Masters, audit: &Audit) -> Option<Conversion> {
        let dir = path.parent()?;
        let all = sections(&self.plain);
        let model = Model::new(dir, &self.plain, &all, &[]);
        let p = self.p;
        if !model.draws(p)?.complete {
            return None;
        }
        let requested = draw_count(model.single(p.position)?.value("draw"))?;
        let plan = model.plan(p, false)?;
        if plan.edits.is_empty()
            || plan.high.checked_add(1)? != plan.n
            || !splice(&mut self.plain, plan.edits)
        {
            return None;
        }
        let defaults = default_maps(dir, &mut self.plain, p, audit)?;
        let maps = slots::managed_slots(path, &mut self.plain, p, &[])?;
        let after = restore_guards(path, &self.plain, &self.wrappers)?;
        let (current, n, selectors) = current_managed(path, &after, masters)?;
        if p.blend != current.blend || n != plan.n || selectors != self.selectors {
            return None;
        }
        Some(Conversion {
            after,
            p,
            selectors: self.selectors,
            n: plan.n,
            requested,
            maps,
            defaults,
        })
    }
}

// A merged option can carry a primary and a low-resolution alias that
// both point at an undeclared texture. Never borrow a sibling option's
// maps: the UVs and the supplied diffuse image can both be different.
fn default_maps(
    dir: &Path,
    data: &mut Vec<u8>,
    p: &Profile,
    audit: &Audit,
) -> Option<Vec<&'static str>> {
    let mut defaults = vec![];
    let (_, part) = p.label.split_once(' ')?;
    if !matches!(part, "Hair" | "Body") {
        return Some(defaults);
    }
    let all = sections(data);
    let model = Model::new(dir, data, &all, &[]);
    let draws = model.draws(p)?;
    let [first] = draws.parts.as_slice() else {
        return Some(defaults);
    };
    let hook = first.hook;
    let suffix = format!("{}a", part.to_ascii_lowercase());
    let Some(stem) = hook.name.strip_prefix("textureoverride") else {
        return Some(defaults);
    };
    let Some(owner) = stem.strip_suffix(&suffix) else {
        return Some(defaults);
    };
    if owner.is_empty()
        || !owner
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || v == b'_')
        || hook.value("match_first_index") != "0"
        || hook.value("run") != "commandlistskintexture"
        || hook.value("ib") != format!("resource{stem}ib")
    {
        return Some(defaults);
    }
    let pair = |role: &str| -> Option<[&Section; 2]> {
        let bare = model.get(&format!("textureoverride{stem}{role}"))?;
        let alias = model.get(&format!("textureoverride{owner}.{suffix}.{role}.1024"))?;
        for s in [bare, alias] {
            model.plain(s)?;
            let id = s.value("hash");
            if s.fields.len() != 3
                || !id.bytes().all(|b| b.is_ascii_hexdigit())
                || model.single(id)?.start != s.start
                || s.value("match_priority") != hook.value("match_priority")
                || s.value("this") != format!("resource{stem}{role}")
            {
                return None;
            }
        }
        Some([bare, alias])
    };
    let Some([diffuse, _]) = pair("diffuse") else {
        return Some(defaults);
    };
    let Some(image) = model
        .get(diffuse.value("this"))
        .and_then(|res| legacy::asset(dir, res, ".dds"))
    else {
        return Some(defaults);
    };
    if !assets::image(&image) {
        return Some(defaults);
    }
    let mut edits = vec![];
    for role in ["NormalMap", "LightMap", "MaterialMap"] {
        let Some([main, alias]) = pair(&role.to_ascii_lowercase()) else {
            continue;
        };
        let name = main.value("this");
        // Account for writes, qualified names, expressions and active
        // controls in every INI before retiring these two readers.
        if model.by_name.contains_key(name)
            || audit.names.contains(name)
            || audit.resource_refs.get(name) != Some(&2)
            || audit.bindings.get(name) != Some(&2)
        {
            continue;
        }
        let filename = name.strip_prefix("resource")?;
        if audit.files.keys().any(|f| {
            Path::new(f)
                .file_stem()
                .and_then(|v| v.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case(filename) || s.eq_ignore_ascii_case(name))
        }) {
            continue;
        }
        model.retire(main, &mut edits)?;
        model.retire(alias, &mut edits)?;
        defaults.push(role);
    }
    if !edits.is_empty() && !splice(data, edits) {
        return None;
    }
    Some(defaults)
}

struct Conversion {
    after: Vec<u8>,
    p: &'static Profile,
    selectors: [Selector; 2],
    n: usize,
    requested: usize,
    maps: usize,
    defaults: Vec<&'static str>,
}

fn verified_skin(check: &Model, p: &Profile, skin: &Section) -> Option<usize> {
    let uv = check.single(p.uv)?;
    let limit = check.single(p.output)?;
    let indices = check.draws(p)?;
    let n = check.count(
        p,
        skin.value("vb0"),
        one_value(skin, "vb2")?,
        uv.value("vb1"),
    )?;
    if !indices.complete
        || indices.high.checked_add(1)? != n
        || indices.common.is_some()
        || skin.value("vb1") != uv.value("vb1")
        || draw_count(skin.value("draw"))? != n
        || limit.value("override_vertex_count").parse::<usize>().ok()? != n
        || limit.value("override_byte_stride") != "40"
    {
        return None;
    }
    Some(n)
}

fn current_managed(
    path: &Path,
    data: &[u8],
    masters: &Masters,
) -> Option<(&'static Profile, usize, [Selector; 2])> {
    let all = sections(data);
    let check = Model::new(path.parent()?, data, &all, &[]);
    let mut draws = all
        .iter()
        .filter(|s| s.name.starts_with("textureoverride") && s.has("draw") && s.has("vb2"));
    let skin = draws.next()?;
    if draws.next().is_some()
        || !skin.name.ends_with("blend")
        || skin.value("handling") != "skip"
        || skin.value("checktextureoverride") != "ib"
    {
        return None;
    }
    let p = PROFILES.iter().find(|p| {
        p.blend == skin.value("hash")
            && check.by_hash.contains_key(p.output)
            && check.by_hash.contains_key(p.uv)
            && check.by_hash.contains_key(p.ib)
    })?;
    let n = verified_skin(&check, p, skin)?;
    let mut selectors = None;
    for s in all.iter().filter(|s| s.name.starts_with("textureoverride")) {
        let rows = commands(&check, s)?;
        let [_, _, outer, inner, .., last, close] = rows.as_slice() else {
            return None;
        };
        let pair = [Selector::parse(outer)?, Selector::parse(inner)?];
        if selectors.as_ref().is_some_and(|earlier| *earlier != pair)
            || last.code != "endif"
            || close.code != "endif"
        {
            return None;
        }
        selectors = Some(pair);
    }
    let selectors = selectors?;
    let master = masters.get(&selectors[0].namespace)?.as_ref()?;
    if !master.choices.contains(&selectors[0].choice) || master.hash != p.position {
        return None;
    }
    Some((p, n, selectors))
}
// Two branches sometimes include the very same extra draw. Suppress the
// second copy only when the flags, all INI bytes and the complete set of
// referenced files agree. Other branches remain independent.
fn same_extra(a: &(PathBuf, Vec<u8>), b: &(PathBuf, Vec<u8>)) -> Option<Vec<u8>> {
    use std::io::Read;
    if a.1 != b.1 {
        return None;
    }
    let all = sections(&b.1);
    let model = Model::new(b.0.parent()?, &b.1, &all, &[]);
    let mut files = HashSet::new();
    let mut edits = vec![];
    for s in &all {
        if s.name.starts_with("key") || s.name.starts_with("shaderoverride") {
            return None;
        }
        if !s.name.starts_with("textureoverride") {
            continue;
        }
        for (k, v, _) in &s.fields {
            match k.as_str() {
                "run" if v == "commandlistskintexture" => {}
                "vb0" | "vb1" | "vb2" | "ib" | "this" if assets::reference(v).is_some() => {}
                "hash" | "match_priority" | "match_first_index" | "handling" | "draw"
                | "drawindexed" | "$active" => {}
                key if key.starts_with(r"if $\") => {}
                _ => return None,
            }
            if let Some(res) = assets::reference(v) {
                files.insert(res);
            }
        }
        model.retire(s, &mut edits)?;
    }
    if files.len() < 4 {
        return None;
    }
    let mut budget = 128_000_000u64;
    let (mut l, mut r) = (vec![0u8; 65536], vec![0u8; 65536]);
    for name in files {
        let res = model.get(name)?;
        let ext = [".dds", ".buf", ".ib"]
            .into_iter()
            .find(|suffix| res.value("filename").ends_with(suffix))?;
        let mut left = fs::File::open(legacy::asset(a.0.parent()?, res, ext)?).ok()?;
        let mut right = fs::File::open(legacy::asset(b.0.parent()?, res, ext)?).ok()?;
        let mut len = left.metadata().ok()?.len();
        if len == 0 || len != right.metadata().ok()?.len() {
            return None;
        }
        budget = budget.checked_sub(len)?;
        while len > 0 {
            let n = (len as usize).min(l.len());
            left.read_exact(&mut l[..n]).ok()?;
            right.read_exact(&mut r[..n]).ok()?;
            if l[..n] != r[..n] {
                return None;
            }
            len -= n as u64;
        }
    }
    let mut out = b.1.clone();
    splice(&mut out, edits).then_some(out)
}
pub(crate) fn link_package(
    configs: &mut [(PathBuf, Vec<u8>)],
    audit: &Audit,
    actions: &mut [Vec<String>],
    report: &mut Report,
) -> bool {
    if configs.len() < 2 {
        return false;
    }
    let mut masters = Masters::new();
    for (_, data) in configs.iter() {
        let Some(name) = master_name(data).filter(|n| n.ends_with(r"\master")) else {
            continue;
        };
        if masters.insert(name.clone(), local_master(data)).is_some() {
            masters.insert(name, None);
        }
    }
    if !masters.values().any(Option::is_some) {
        return false;
    }
    let mut candidates = vec![];
    for (i, (path, data)) in configs.iter().enumerate() {
        if let Some(result) =
            Managed::lift(path, data, &masters).and_then(|m| m.convert(path, &masters, audit))
        {
            candidates.push((i, result));
        }
    }
    let mut skip = HashSet::new();
    let mut duplicates = HashMap::new();
    for (k, (i, c)) in candidates.iter().enumerate() {
        let p = c.p;
        for (j, (path, data)) in configs.iter().enumerate() {
            if j == *i || candidates.iter().any(|(idx, _)| *idx == j) {
                continue;
            }
            // Never convert just one option in a group with an unrecognised sibling.
            if sections(data).iter().any(|s| {
                s.is_override() && [p.position, p.blend].contains(&s.value("hash")) && s.has("draw")
            }) && current_managed(path, data, &masters).is_none()
            {
                skip.insert(p.ib);
            }
        }
        for (j, prior) in &candidates[..k] {
            if prior.p.ib != p.ib {
                continue;
            }
            if prior.selectors[0].namespace != c.selectors[0].namespace {
                skip.insert(p.ib);
                continue;
            }
            if prior.selectors[0].choice != c.selectors[0].choice {
                continue;
            }
            let Some(redundant) =
                same_extra(&configs[*j], &configs[*i]).filter(|_| prior.after == c.after)
            else {
                skip.insert(p.ib);
                continue;
            };
            duplicates.insert(*i, redundant);
            break;
        }
    }
    let mut changed = false;
    for (i, result) in candidates {
        if skip.contains(result.p.ib) {
            continue;
        }
        if let Some(after) = duplicates.remove(&i) {
            actions[i].push(format!("Change   {} · suppressed a duplicate draw with identical selectors, instructions and resource files",result.p.label));
            report.fixes += 1;
            report.draw_fixes += 1;
            configs[i].1 = after;
            changed = true;
            continue;
        }
        let p = result.p;
        let [outer, inner] = &result.selectors;
        let vertices = if result.requested == result.n {
            result.n.to_string()
        } else {
            format!("{} → {}", result.requested, result.n)
        };
        let mut details = vec![
            format!("Position {} → Blend {}", p.position, p.blend),
            format!("draw {vertices} vertices"),
        ];
        if result.maps > 0 {
            details.push(format!("scoped {} texture references", result.maps));
        }
        if !result.defaults.is_empty() {
            details.push(format!(
                "restored game maps for undeclared {} resources",
                result.defaults.join(", ")
            ));
        }
        actions[i].push(format!(
            "Change   {} · {} · preserved {} = {} and {} = {}",
            p.label,
            details.join(" · "),
            outer.namespace,
            outer.choice,
            inner.namespace,
            inner.choice
        ));
        report.fixes += 1;
        report.draw_fixes += 1;

        configs[i].1 = result.after;
        changed = true;
    }
    for (i, (path, data)) in configs.iter().enumerate() {
        if let Some((p, n, pair)) = current_managed(path, data, &masters) {
            report
                .meshes
                .entry(p.output.into())
                .and_modify(|v| *v = (*v).max((n, 40)))
                .or_insert((n, 40));
            let info = format!(
                "Info   {} · {n} vertices verified. This option also depends on the external {} controller.",
                p.label, pair[1].namespace
            );
            if !masters.contains_key(&pair[1].namespace) && !actions[i].contains(&info) {
                actions[i].push(info);
            }
        }
    }
    changed |= master_variants::apply(configs, &masters, actions, report);
    changed
}

#[cfg(test)]
mod nested_tests {
    use super::*;
    const MASTER: &str = r"namespace = Styles\Master
[Constants]
global persist $swapvar = 0
global $active
[KeySwap]
condition=$active==1
key=K
type=cycle
$swapvar=0,1
[TextureOverrideDetector]
hash=beac45e4
$active=1
";
    fn export(variant: u32) -> String {
        let mut ini = String::new();
        for (suffix, hash, commands) in [
            (
                "Position",
                "beac45e4",
                "handling=skip\nvb0=ResourceHairPosition\nvb2=ResourceHairBlend\ndraw=3,0",
            ),
            ("Texcoord", "43fb429d", "vb1=ResourceHairTexcoord"),
            ("VertexLimitRaise", "5432bbb8", ""),
            ("IB", "fe70c7a3", "handling=skip\ndrawindexed=auto"),
            (
                "A",
                "fe70c7a3",
                "match_first_index=0\nrun=CommandListSkinTexture\nib=ResourceHairAIB",
            ),
        ] {
            ini += &format!(
                "[TextureOverrideHair{suffix}]\nhash = {hash}\nmatch_priority = {variant}\nif $\\Styles\\Master\\swapvar=={variant}\n    if $\\Second\\Master\\swapvar==5\n{commands}\n    endif\nendif\n\n"
            );
        }
        ini += r"[ResourceHairPosition]
type=Buffer
stride=40
filename=p.buf
[ResourceHairBlend]
type=Buffer
stride=32
filename=b.buf
[ResourceHairTexcoord]
type=Buffer
stride=20
filename=t.buf
[ResourceHairAIB]
type=Buffer
format=DXGI_FORMAT_R16_UINT
filename=a.ib
";
        ini.replace('\n', "\r\n")
    }
    fn branch(root: &Path, variant: u32) -> Result<(PathBuf, Vec<u8>)> {
        fs::create_dir_all(root)?;
        for (name, width) in [("p.buf", 40), ("t.buf", 20), ("b.buf", 32)] {
            fs::write(root.join(name), vec![0; 3 * width])?;
        }
        fs::write(root.join("a.ib"), [0, 0, 1, 0, 2, 0])?;
        Ok((root.join("option.ini"), export(variant).into_bytes()))
    }
    fn run(configs: &mut [(PathBuf, Vec<u8>)]) -> (bool, Report) {
        let mut report = Report::default();
        let mut actions = vec![vec![]; configs.len()];
        let change = link_package(configs, &Audit::default(), &mut actions, &mut report);
        (change, report)
    }

    fn missing_map_export() -> Vec<u8> {
        let mut ini = export(1)
            .replace("ResourceHair", "ResourceShopHair")
            .replace("TextureOverrideHair", "TextureOverrideShopHair")
            .replace("draw=3,0", "draw=6,0");
        for (role, primary, low) in [
            ("Diffuse", "32ea0d00", "34a3ff5b"),
            ("NormalMap", "8498ee4d", "0003126a"),
            ("LightMap", "04654e94", "7bbb3d02"),
            ("MaterialMap", "d1444c52", "218689cf"),
        ] {
            for (name, hash) in [
                (format!("ShopHairA{role}"), primary),
                (format!("Shop.HairA.{role}.1024"), low),
            ] {
                ini += &format!(
                    "[TextureOverride{name}]\r\nhash = {hash}\r\nmatch_priority = 1\r\nif $\\Styles\\Master\\swapvar==1\r\n    if $\\Second\\Master\\swapvar==5\r\nthis = ResourceShopHairA{role}\r\n    endif\r\nendif\r\n\r\n"
                );
            }
        }
        ini += "[ResourceShopHairADiffuse]\r\nfilename=diffuse.dds\r\n";
        ini.into_bytes()
    }

    fn option_fixture(root: &Path) -> Result<Vec<(PathBuf, Vec<u8>)>> {
        let (file, _) = branch(&root.join("option"), 1)?;
        let mut texture = [0u8; 144];
        texture[..8].copy_from_slice(b"DDS |\0\0\0");
        texture[12] = 1;
        texture[16] = 1;
        fs::write(file.parent().unwrap().join("diffuse.dds"), texture)?;
        Ok(vec![
            (root.join("master.ini"), MASTER.as_bytes().to_vec()),
            (file, missing_map_export()),
        ])
    }

    #[test]
    fn undeclared_resolution_pairs_fall_back_without_changing_the_diffuse_or_controls() -> Result<()>
    {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let mut files = option_fixture(&root)?;
        let mut audit = Audit::default();
        super::super::super::index_configs(&files, &mut audit);
        let mut actions = vec![vec![]; files.len()];
        let mut report = Report::default();
        assert!(link_package(&mut files, &audit, &mut actions, &mut report));
        let out = &files[1].1;
        let sections = sections(out);
        let m = Model::new(files[1].0.parent().unwrap(), out, &sections, &[]);
        assert_eq!(
            draw_count(m.single("f65883f3").unwrap().value("draw")),
            Some(3)
        );
        for h in [
            "8498ee4d", "0003126a", "04654e94", "7bbb3d02", "d1444c52", "218689cf",
        ] {
            assert!(!m.by_hash.contains_key(h));
        }
        for h in ["32ea0d00", "34a3ff5b"] {
            let s = m.single(h).unwrap();
            assert_eq!(s.value("this"), "resourceshophairadiffuse");
            let r = commands(&m, s).unwrap();
            assert_eq!(r[2].code, r"if $\styles\master\swapvar==1");
            assert_eq!(r[3].code, r"if $\second\master\swapvar==5");
        }
        assert!(actions[1][0].contains("6 → 3"));
        assert!(actions[1][0].contains("NormalMap, LightMap, MaterialMap"));
        super::super::super::index_configs(&files, &mut audit);
        assert!(!link_package(&mut files, &audit, &mut actions, &mut report));
        Ok(())
    }

    #[test]
    fn no_fallback_on_shared_or_incomplete_selector_assets() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let base = option_fixture(&root)?;
        for protected in [
            "extra-use",
            "sibling",
            "file",
            "ambiguous-hook",
            "broken-diffuse",
        ] {
            let mut files = base.clone();
            let mut audit = Audit::default();
            match protected {
                "extra-use" => files[1].1.extend_from_slice(
                    b"[KeyExtra]\ncondition = ResourceShopHairANormalMap != 0\n",
                ),
                "sibling" => files.push((
                    root.join("other.ini"),
                    b"[ResourceShopHairANormalMap]\nfilename=other.dds\n".to_vec(),
                )),
                "file" => {
                    audit.files.insert(
                        "shophairanormalmap.dds".into(),
                        vec![root.join("sibling/shopHairANormalMap.dds")],
                    );
                }
                "ambiguous-hook" => {
                    files[1].1 = String::from_utf8(files[1].1.clone())?
                        .replace("Shop.HairA.NormalMap.1024", "CustomNormalAlias")
                        .into_bytes()
                }
                "broken-diffuse" => {
                    files[1].1 = String::from_utf8(files[1].1.clone())?
                        .replace("filename=diffuse.dds", "filename=absent.dds")
                        .into_bytes()
                }
                _ => unreachable!(),
            }
            super::super::super::index_configs(&files, &mut audit);
            let before = files.clone();
            let mut actions = vec![vec![]; files.len()];
            let mut report = Report::default();
            assert!(
                !link_package(&mut files, &audit, &mut actions, &mut report),
                "{protected}"
            );
            assert_eq!(files, before);
        }
        Ok(())
    }
    #[test]
    fn both_master_gates_and_per_option_priorities_survive() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let mut files = vec![
            (root.join("master.ini"), MASTER.as_bytes().to_vec()),
            branch(&root.join("a"), 0)?,
            branch(&root.join("b"), 1)?,
        ];
        let (changed, report) = run(&mut files);
        assert!(changed);
        assert_eq!(report.draw_fixes, 2);
        assert_eq!(report.meshes["5432bbb8"], (3, 40));
        assert_eq!(files[0].1, MASTER.as_bytes());
        for (i, (path, data)) in files.iter().skip(1).enumerate() {
            let all = sections(data);
            let m = Model::new(path.parent().unwrap(), data, &all, &[]);
            assert!(m.single("beac45e4").is_none());
            assert!(m.single("f65883f3").is_some());
            let mut observed = 0;
            for s in all.iter().filter(|s| s.name.starts_with("textureoverride")) {
                let r = commands(&m, s).unwrap();
                assert_eq!(s.value("match_priority"), i.to_string());
                assert_eq!(r[2].code, format!("if $\\styles\\master\\swapvar=={i}"));
                assert_eq!(r[3].code, r"if $\second\master\swapvar==5");
                assert_eq!(r[r.len() - 2].code, "endif");
                assert_eq!(r[r.len() - 1].code, "endif");
                if s.has("drawindexed") {
                    assert_eq!(s.value("handling"), "skip");
                    assert!(s.one("ib").unwrap().1.end < s.one("drawindexed").unwrap().1.start);
                }
                observed += 1;
            }
            assert_eq!(observed, 4);
        }
        let (again, after) = run(&mut files);
        assert!(!again);
        assert_eq!(after.meshes, report.meshes);
        Ok(())
    }

    #[test]
    fn exact_duplicate_requires_equal_asset_bytes() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let mut files = vec![
            (root.join("master.ini"), MASTER.as_bytes().to_vec()),
            branch(&root.join("a"), 1)?,
            branch(&root.join("b"), 1)?,
        ];
        fs::write(root.join("b/b.buf"), [1; 96])?;
        let original = files.clone();
        assert!(!run(&mut files).0);
        assert_eq!(files, original);
        fs::write(root.join("b/b.buf"), [0; 96])?;
        assert!(run(&mut files).0);
        assert!(sections(&files[1].1).iter().any(|s| s.has("draw")));
        assert!(sections(&files[2].1).iter().all(|s| !s.is_override()));
        assert!(!run(&mut files).0);
        Ok(())
    }

    #[test]
    fn inconsistent_local_controller_or_partial_branch_stays_untouched() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let master = root.join("master.ini");
        let (variant, _) = branch(&root.join("variant"), 1)?;
        let (_, branch2) = branch(&root.join("second"), 0)?;
        for (control, bad) in [
            (MASTER.replace("beac45e4", "00000000"), export(1)),
            (MASTER.replace("=0,1", "=0,2"), export(1)),
            (MASTER.replace("Styles", "Unrelated"), export(1)),
            (
                MASTER.into(),
                export(1).replacen("swapvar==5", "swapvar==6", 1),
            ),
            (MASTER.into(), export(1).replacen("endif", "else", 1)),
            (
                MASTER.into(),
                export(1).replacen("filename=a.ib", "filename=lost.ib", 1),
            ),
        ] {
            let mut files = vec![
                (master.clone(), control.into_bytes()),
                (variant.clone(), bad.into_bytes()),
                (root.join("second/option.ini"), branch2.clone()),
            ];
            let originals = files.clone();
            assert!(!run(&mut files).0);
            assert_eq!(files, originals);
        }
        Ok(())
    }
}
