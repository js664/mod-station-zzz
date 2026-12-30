//! Scoped repairs run after simple ID and first-index migrations, before backup commit.
use super::*;
use std::io::Read;
type Rule = [&'static str; 4]; // target, role, current IB, first index or companion streams
static TABLE: LazyLock<HashMap<&str, Vec<Rule>>> = LazyLock::new(|| {
    let mut m = HashMap::<_, Vec<_>>::new();
    for row in include_str!("context_data.txt").lines() {
        let [old, target, role, ib, key]: [&str; 5] = row
            .split_whitespace()
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        m.entry(old).or_default().push([target, role, ib, key]);
    }
    m
});
pub(super) fn known(h: &str) -> bool {
    TABLE.contains_key(h)
}
fn unique<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let x = items.next()?;
    items.next().is_none().then_some(x)
}
struct File<'a> {
    dir: &'a Path,
    all: &'a [Section],
    bytes: &'a [u8],
}
impl File<'_> {
    fn get(&self, name: &str) -> Option<&Section> {
        unique(self.all.iter().filter(|s| s.name == name))
    }
    fn range(&self, s: &Section) -> Range<usize> {
        s.start
            ..self
                .all
                .iter()
                .find(|t| t.start > s.start)
                .map_or(self.bytes.len(), |t| t.start)
    }
    fn lines(&self, s: &Section) -> Option<Vec<String>> {
        let text = std::str::from_utf8(&self.bytes[self.range(s)]).ok()?;
        Some(
            text.lines()
                .skip(1)
                .map(|l| l.split(';').next().unwrap().trim().to_ascii_lowercase())
                .filter(|l| !l.is_empty())
                .collect(),
        )
    }
    fn dds(&self, name: &str) -> Option<()> {
        let res = self.get(name)?;
        if let Some(ext) = [".png", ".jpg", ".jpeg"]
            .into_iter()
            .find(|e| res.value("filename").ends_with(e))
        {
            let p = legacy::asset(self.dir, res, ext)?;
            return draws::assets::image(&p).then_some(());
        }
        let mut f = fs::File::open(legacy::asset(self.dir, res, ".dds")?).ok()?;
        let mut header = [0; 128];
        f.read_exact(&mut header).ok()?;
        (&header[..8] == b"DDS |\0\0\0" && f.metadata().ok()?.len() > 128).then_some(())
    }
    fn stream(&self, s: &Section, rule: Rule) -> Option<Range<usize>> {
        let [target, kind, ib, peers] = rule;
        let suffix = match kind {
            "draw_vb" => "vertexlimitraise",
            "texcoord_vb" => "texcoord",
            "blend_vb" => "blend",
            "position_vb" => "position",
            _ => return None,
        };
        let prefix = s.name.strip_suffix(suffix)?;
        if self.get(&format!("{prefix}ib"))?.value("hash") != ib
            || self.all.iter().any(|a| a.value("hash") == target)
        {
            return None;
        }
        let mut matches = 0;
        let roles = ["blend", "position", "texcoord", "vertexlimitraise"];
        for (other, peer) in roles
            .into_iter()
            .filter(|v| *v != suffix)
            .zip(peers.split(','))
        {
            if let Some(companion) = self.get(&format!("{prefix}{other}")) {
                let h = companion.value("hash");
                if h == peer
                    || TABLE
                        .get(h)
                        .is_some_and(|rules| rules.iter().any(|r| r[0] == peer && r[2] == ib))
                {
                    matches += 1;
                } else {
                    return None;
                }
            }
        }
        if matches < 2 || self.get(&s.name).is_none() {
            return None;
        }
        Some(s.one("hash")?.1)
    }
    // Return the exact insertion points and local resource for each preset.
    fn binding(&self, s: &Section, rule: Rule) -> Option<(Vec<(usize, String)>, String)> {
        let [_, role, ib, index] = rule;
        let src = self.lines(s)?;
        let guarded = src
            .first()
            .is_some_and(|l| l.starts_with("if $") && l.contains("=="));
        if guarded {
            if src.last()? != "endif"
                || src.len() != 4 + usize::from(s.has("match_priority"))
                || !s.has("this")
                || src[1..src.len() - 1].iter().any(|l| {
                    !matches!(
                        l.split_once('=').map(|p| p.0.trim()),
                        Some("hash" | "this" | "match_priority")
                    )
                })
            {
                return None;
            }
        } else if s.fields.len() != 2 || src.len() != 2 {
            return None;
        }
        self.get(&s.name)?;
        let merged = s.has("run");
        let value = s.value(if merged { "run" } else { "this" });
        let resource = value.strip_prefix(if merged { "commandlist" } else { "resource" })?;
        let part = resource.strip_suffix(&role.to_ascii_lowercase())?;
        if part.is_empty() {
            return None;
        }
        let head = part.ends_with("facehead") && role == "Diffuse" && index == "0";
        let drawname = format!("textureoverride{part}{}", if head { "ib" } else { "" });
        let draw = self.get(&drawname)?;
        if draw.value("hash") != ib
            || (!head && draw.value("match_first_index") != index)
            || draw.has("match_index_count")
            || draw.has("match_last_index")
            || self.all.iter().any(|x| {
                x.start != draw.start
                    && x.value("hash") == ib
                    && (head || x.value("match_first_index") == index)
            })
        {
            return None;
        }
        let mut lines = self.lines(draw)?;
        if guarded {
            if head
                || lines.first() != src.first()
                || lines.last()? != "endif"
                || s.value("match_priority") != draw.value("match_priority")
                || lines.len() < 4
            {
                return None;
            }
            lines.remove(0);
            lines.pop();
        }
        if draw.has("handling") && draw.value("handling") != "skip" {
            return None;
        }
        let skin = lines
            .iter()
            .position(|l| l.replace([' ', '\t'], "") == "run=commandlistskintexture")
            .or_else(|| merged.then(|| lines.len().checked_sub(1)).flatten())?;
        let outer_skin = lines[skin].replace([' ', '\t'], "") == "run=commandlistskintexture";
        if lines[..skin].iter().any(|l| {
            !matches!(
                l.split('=').next().unwrap().trim(),
                "hash" | "match_first_index" | "handling" | "match_priority"
            )
        }) {
            return None;
        }
        if lines
            .iter()
            .any(|l| l.contains("\\zzmi\\") || l.starts_with("post "))
        {
            return None;
        }
        if !merged {
            self.dds(value)?;
            if head {
                if draw.fields.len() != 2 || lines.len() != 2 {
                    return None;
                }
                return Some((
                    vec![(draw.start, value.into())],
                    format!("{}a", draw.name.strip_suffix("ib")?),
                ));
            }
            if !draw.has("ib")
                && !draw.has("handling")
                && !draw.has("drawindexed")
                && draw.value("run") == "commandlistskintexture"
                && lines.len() == skin + 1
            {
                return Some((vec![(draw.one("run")?.1.end, value.into())], String::new()));
            }
            if draw.value("ib") != format!("resource{part}ib")
                || draw.value("run") != "commandlistskintexture"
            {
                return None;
            }
            let bind = draw.one("ib")?.1;
            if !lines.get(skin + 1)?.starts_with("ib")
                || draw
                    .fields
                    .iter()
                    .any(|(k, _, r)| k == "drawindexed" && r.start < bind.end)
            {
                return None;
            }
            let mut end = bind.end;
            if draw.has("ps-t4") && role == "NormalMap" {
                if draw.value("ps-t4") != value || !lines.get(skin + 2)?.starts_with("ps-t4") {
                    return None;
                }
                end = draw.one("ps-t4")?.1.end;
            }
            return Some((vec![(end, value.into())], String::new()));
        }
        let cmd = format!("commandlist{part}");
        if lines.len() != skin + 1 + usize::from(outer_skin)
            || lines.last()?.replace([' ', '\t'], "") != format!("run={cmd}")
            || self
                .all
                .iter()
                .flat_map(|x| &x.fields)
                .filter(|(_, v, _)| v == &cmd)
                .count()
                != 1
        {
            return None;
        }
        let mesh = self.get(&cmd)?;
        let tex = self.get(value)?;
        let mut assignments = vec![];
        let mut branches = vec![];
        let mut expected = vec![];
        for line in self.lines(tex)? {
            if let Some((key, v)) = line.split_once('=')
                && key.trim() == "this"
            {
                self.dds(v.trim())?;
                assignments.push(v.trim().to_owned());
                expected.push("bind".into());
            } else if line.starts_with("if $")
                || line.starts_with("else if $")
                || line == "else"
                || line == "endif"
            {
                expected.push(line);
            } else {
                return None;
            }
        }
        let mut inner_skin = false;
        let mut mesh_lines = self.lines(mesh)?.into_iter().peekable();
        while let Some(line) = mesh_lines.next() {
            if line.replace([' ', '\t'], "") == "run=commandlistskintexture" {
                inner_skin = true;
                continue;
            }
            if line.split('=').next()?.trim() == "ib" {
                if !outer_skin && !inner_skin {
                    return None;
                }
                inner_skin = false;
                // Merged mesh migration puts each automatic draw directly after
                // its IB. Compare the selectors without that draw, and still
                // insert SetTextures at the end of the IB line, before drawing.
                if mesh_lines.peek().is_some_and(|next| {
                    next.replace([' ', '\t'], "") == "drawindexed=auto"
                }) {
                    mesh_lines.next();
                }
                branches.push("bind".into())
            } else {
                branches.push(line)
            }
        }
        if expected != branches || assignments.is_empty() {
            return None;
        }
        let mut slots = vec![];
        for ((_, v, r), tex) in mesh
            .fields
            .iter()
            .filter(|(k, _, _)| k == "ib")
            .zip(assignments)
        {
            let suffix = v.strip_prefix(&format!("resource{part}ib"))?;
            if !suffix.starts_with('.') || tex != format!("resource{resource}{suffix}") {
                return None;
            }
            slots.push((r.end, tex))
        }
        (!slots.is_empty()).then_some((slots, String::new()))
    }
}

// Current shared hashes can still leak one outfit's map to unrelated agents.
// Retire a global override only when the exact same DDS is bound directly
// on a known draw before every indexed call.
pub(super) fn redundant_map(dir: &Path, data: &[u8], all: &[Section], s: &Section) -> Option<()> {
    let val = s.value("this");
    let part = val.strip_prefix("resource")?.strip_suffix("normalmap")?;
    let f = File {
        dir,
        all,
        bytes: data,
    };
    let draw = f.get(&format!("textureoverride{part}"))?;
    let ib = draw.value("hash");
    let index = draw.value("match_first_index");
    if draw.one("ps-t4")?.0 != val
        || draw.one("run")?.0 != "commandlistskintexture"
        || !draw.has("drawindexed")
        || draw.fields.iter().any(|(k, _, _)| {
            !matches!(
                k.as_str(),
                "hash" | "match_first_index" | "run" | "ib" | "ps-t4" | "drawindexed"
            )
        })
        || f.lines(draw)?.len() != draw.fields.len()
        || all
            .iter()
            .filter(|x| x.value("hash") == s.value("hash"))
            .count()
            != 1
        || all
            .iter()
            .filter(|x| x.value("hash") == ib && x.has("ib") && x.value("ib") != "null")
            .count()
            != 1
        || all
            .iter()
            .flat_map(|x| &x.fields)
            .filter(|(_, v, _)| v == val)
            .count()
            != 2
    {
        return None;
    }
    let bind = draw.one("ps-t4")?.1;
    if draw
        .fields
        .iter()
        .any(|(k, _, r)| k == "drawindexed" && r.start < bind.end)
    {
        return None;
    }
    let rule = TABLE
        .values()
        .flatten()
        .find(|r| r[0] == s.value("hash") && r[1] == "NormalMap" && r[2] == ib && r[3] == index)?;
    f.binding(s, *rule)?;
    let file = legacy::asset(dir, f.get(draw.one("ib")?.0)?, ".ib")?;
    (fs::metadata(file).ok()?.len() > 0).then_some(())
}

pub(super) fn apply(path: &Path, data: &mut Vec<u8>, report: &mut Report) {
    let all = sections(data);
    let Some(dir) = path.parent() else { return };
    let f = File {
        dir,
        all: &all,
        bytes: data,
    };
    let eol = if data.windows(2).any(|w| w == b"\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut edits = vec![];
    let mut inserts = std::collections::BTreeMap::<usize, Vec<String>>::new();
    let mut candidates = vec![];
    let mut pending = HashSet::new();
    for s in all.iter().filter(|s| s.is_override()) {
        let old = s.value("hash");
        let Some(rules) = TABLE.get(old) else {
            continue;
        };
        pending.insert(s.start);
        if !s.name.starts_with("textureoverride") {
            continue;
        }
        if let Some((r, target)) = unique(
            rules
                .iter()
                .filter_map(|&rule| Some((f.stream(s, rule)?, rule[0]))),
        ) {
            if !all.iter().any(|other| {
                other.start != s.start
                    && TABLE.get(other.value("hash")).is_some_and(|rows| {
                        rows.iter()
                            .any(|r| r[0] == target && f.stream(other, *r).is_some())
                    })
            }) {
                edits.push((r, target.to_owned()));
                report.lines.push(format!(
                    "Change   [{}] · {old} → {target} · matched related mesh IDs",
                    s.name
                ));
                pending.remove(&s.start);
                report.fixes += 1;
            }
        } else if let Some((rule, slots, head)) = unique(
            rules
                .iter()
                .filter(|r| !r[1].ends_with("_vb"))
                .filter_map(|&rule| {
                    let (slots, head) = f.binding(s, rule)?;
                    Some((rule, slots, head))
                }),
        ) {
            candidates.push((s, rule, slots, head));
        }
    }
    for (s, [target, role, ib, index], slots, head) in &candidates {
        if candidates.iter().any(|(_, r, other, _)| {
            r[1] == *role && r[2] == *ib && r[3] == *index && other != slots
        }) {
            continue;
        }
        if !head.is_empty() && f.all.iter().any(|a| &a.name == head) {
            continue;
        }
        for (pos, value) in slots {
            let line = format!("Resource\\ZZMI\\{role} = ref {value}");
            if head.is_empty() {
                let group = inserts.entry(*pos).or_default();
                if !group.contains(&line) {
                    group.push(line)
                }
            } else {
                let group = inserts.entry(*pos).or_default();
                if group.is_empty() {
                    group.push(format!(
                        "[{head}]{eol}hash = {ib}{eol}match_first_index = {index}{eol}{line}"
                    ))
                }
            }
        }
        // Keep comments and blank lines, including any section dividers.
        let range = f.range(s);
        let mut offset = range.start;
        for raw in data[range].split_inclusive(|&b| b == 10) {
            let text = std::str::from_utf8(raw)
                .unwrap_or("")
                .trim_start_matches('\u{feff}')
                .trim();
            if !text.is_empty() && !text.starts_with(';') {
                let p = offset
                    + if raw.starts_with(&[239, 187, 191]) {
                        3
                    } else {
                        0
                    };
                edits.push((p..p, "; scoped by Mod Station · ".into()))
            }
            offset += raw.len();
        }
        report.lines.push(format!(
            "Change   [{}] · {} → {target} · bound {role} locally on {ib} at {index}",
            s.name,
            s.value("hash")
        ));
        pending.remove(&s.start);
        report.fixes += 1;
    }
    for (at, lines) in inserts {
        let head = lines[0].starts_with('[');
        let pos = if head {
            if at == 0 && data.starts_with(&[239, 187, 191]) {
                3
            } else {
                at
            }
        } else {
            data[at..]
                .iter()
                .position(|&b| b == 10)
                .map_or(data.len(), |i| at + i + 1)
        };
        let before = if pos > 0 && data[pos - 1] != 10 {
            eol
        } else {
            ""
        };
        edits.push((
            pos..pos,
            format!(
                "{before}{}{eol}run = CommandList\\ZZMI\\SetTextures{eol}",
                lines.join(eol)
            ),
        ));
    }
    for s in &all {
        if pending.contains(&s.start) {
            report.issue(format!(
                "{} · [{}] · could not verify a unique local binding",
                s.value("hash"),
                s.name
            ))
        }
    }
    edits.sort_by_key(|e| (e.0.start, e.1.starts_with("; scoped")));
    for (r, value) in edits.into_iter().rev() {
        data.splice(r, value.bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Result<(tempfile::TempDir, PathBuf)> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let mut dds = vec![0; 144];
        dds[..8].copy_from_slice(b"DDS |\0\0\0");
        fs::write(root.join("a.dds"), dds)?;
        Ok((dir, root.join("test.ini")))
    }
    #[test]
    fn merged_normal_maps_follow_each_automatic_draw_selector() -> Result<()> {
        let (_dir, path) = fixture()?;
        let input = "[TextureOverrideJaneBodyA]
hash=ba4255a5
match_first_index=0
run=CommandListSkinTexture
run=CommandListJaneBodyA
[TextureOverrideJaneBodyANormalMap]
hash=0165f71c
run=CommandListJaneBodyANormalMap
[CommandListJaneBodyA]
if $swapvar == 0
run=CommandListSkinTexture
ib=ResourceJaneBodyAIB.0
drawindexed = auto
else if $swapvar == 1
run=CommandListSkinTexture
ib=ResourceJaneBodyAIB.1
drawindexed = auto
endif
[CommandListJaneBodyANormalMap]
if $swapvar == 0
this=ResourceJaneBodyANormalMap.0
else if $swapvar == 1
this=ResourceJaneBodyANormalMap.1
endif
[ResourceJaneBodyANormalMap.0]
filename=a.dds
[ResourceJaneBodyANormalMap.1]
filename=a.dds
";
        for bad in [
            input.replace("drawindexed = auto", "drawindexed = 3, 0, 0"),
            input.replace("this=ResourceJaneBodyANormalMap.1", "this=ResourceJaneBodyANormalMap.0"),
            input.replacen("if $swapvar == 0", "if $swapvar == 2", 1),
        ] {
            let mut data = bad.as_bytes().to_vec();
            apply(&path, &mut data, &mut Report::default());
            assert_eq!(data, bad.as_bytes());
        }
        let mut data = input.as_bytes().to_vec();
        apply(&path, &mut data, &mut Report::default());
        let fixed = std::str::from_utf8(&data)?;
        for i in [0, 1] {
            assert!(fixed.contains(&format!(
                "ib=ResourceJaneBodyAIB.{i}\nResource\\ZZMI\\NormalMap = ref resourcejanebodyanormalmap.{i}\nrun = CommandList\\ZZMI\\SetTextures\ndrawindexed = auto"
            )));
        }
        let before = data.clone();
        apply(&path, &mut data, &mut Report::default());
        assert_eq!(before, data);
        Ok(())
    }

    #[test]
    fn all_context_rules_apply_once() -> Result<()> {
        let (_dir, path) = fixture()?;
        for (&old, rules) in TABLE.iter() {
            assert_eq!(RULES[old].0, "!");
            for &[target, role, ib, index] in rules {
                let stream = role.ends_with("_vb");
                let input = if stream {
                    let suffix = match role {
                        "position_vb" => "Position",
                        "blend_vb" => "Blend",
                        "draw_vb" => "VertexLimitRaise",
                        "texcoord_vb" => "Texcoord",
                        _ => unreachable!(),
                    };
                    let mut text = format!(
                        "[TextureOverrideTestIB]\nhash={ib}\n[TextureOverrideTest{suffix}]\nhash={old}\n"
                    );
                    for (i, id) in ["Blend", "Position", "Texcoord", "VertexLimitRaise"]
                        .into_iter()
                        .filter(|v| *v != suffix)
                        .zip(index.split(','))
                    {
                        text += &format!("[TextureOverrideTest{i}]\nhash={id}\n")
                    }
                    text
                } else {
                    format!(
                        "[TextureOverrideTestA]\r\nhash={ib}\r\nmatch_first_index={index}\r\nrun=CommandListSkinTexture\r\nib=ResourceTestAIB\r\n[TextureOverrideTestA{role}]\r\nhash={old}\r\nthis=ResourceTestA{role}\r\n[ResourceTestA{role}]\r\nfilename=a.dds\r\n"
                    )
                };
                let mut bytes = input.into_bytes();
                let mut report = Report::default();
                apply(&path, &mut bytes, &mut report);
                assert_eq!(
                    (report.fixes, report.issues),
                    (1, 0),
                    "{old} {ib} {role} {:?}",
                    report.lines
                );
                let result = sections(&bytes);
                assert!(!result.iter().any(|s| s.value("hash") == old));
                if stream {
                    assert!(result.iter().any(|s| s.value("hash") == target));
                    // This fixture supplies related override IDs but no physical mesh.
                    assert!(
                        report
                            .lines
                            .iter()
                            .any(|line| line.ends_with("matched related mesh IDs"))
                    );
                } else {
                    assert_eq!(
                        result[0].value(&format!("resource\\zzmi\\{}", role.to_ascii_lowercase())),
                        format!("ref resourcetesta{}", role.to_ascii_lowercase())
                    );
                    assert!(
                        result[0]
                            .fields
                            .iter()
                            .any(|(_, v, _)| v == r"commandlist\zzmi\settextures")
                    );
                }
                let once = bytes.clone();
                apply(&path, &mut bytes, &mut report);
                assert_eq!(bytes, once);
            }
        }
        Ok(())
    }
    #[test]
    fn do_not_cross_parts_or_override_conditions() -> Result<()> {
        let (_dir, path) = fixture()?;
        let src = "[TextureOverrideAnbyHairA]\nhash=5c0240db\nmatch_first_index=0\nrun=CommandListSkinTexture\nib=ResourceAnbyHairAIB\n[TextureOverrideAnbyHairANormalMap]\nhash=20890a00\nthis=ResourceAnbyHairANormalMap\n[ResourceAnbyHairANormalMap]\nfilename=a.dds\n";
        for input in [
            src.replace("20890a00", "19226ead"),
            src.replace("index=0", "index=901"),
            src.replace("this=", "if $swap\nthis="),
            src.replace("a.dds", "missing.dds"),
            src.replace("5c0240db", "4816de84"),
        ] {
            let mut data = input.clone().into_bytes();
            apply(&path, &mut data, &mut Report::default());
            assert_eq!(data, input.as_bytes());
        }
        Ok(())
    }
}
