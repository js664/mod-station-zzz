//! Older menu controllers share index and UV buffers across several looks.
//! Require parallel selectors and prove all arms before changing a component.
use super::*;

fn compact(line: &str) -> String {
    line.split_ascii_whitespace().collect()
}

impl Model<'_> {
    fn menu_list(&self, name: &str) -> Option<&Section> {
        let s = self.get(name)?;
        (self.callers(name).len() == 1).then_some(s)
    }

    pub(in crate::repair::draws) fn menu_variants(&self, p: &Profile) -> Option<Plan> {
        let old = self.by_hash.contains_key(p.position);
        let hook = self.single(if old { p.position } else { p.blend })?;
        let stem = hook
            .name
            .strip_prefix("textureoverride")?
            .strip_suffix(if old { "position" } else { "blend" })?;
        if old
            && (self.by_hash.contains_key(p.blend)
                || self
                    .by_name
                    .contains_key(format!("textureoverride{stem}blend").as_str()))
        {
            return None;
        }
        let skin = self.menu_list(&format!("commandlist{stem}position"))?;
        let uv = self.single(p.uv)?;
        let tex = self.menu_list(&format!("commandlist{stem}texcoord"))?;
        let limit = self.single(p.output)?;
        for s in [hook, uv, limit] {
            self.plain(s)?;
        }
        if hook.fields.len() != 3
            || hook.value("run") != skin.name
            || hook.value("$active") != "1"
            || uv.fields.len() != 2
            || uv.value("run") != tex.name
            || limit.fields.len() != if old { 1 } else { 3 }
            || limit.name != format!("textureoverride{stem}vertexlimitraise")
        {
            return None;
        }
        let (stride, fmt) = p.layout()?;
        let nl = self.eol;
        let mut edits = vec![];
        let mut notes = vec![];
        let common = self.get(&format!("textureoverride{stem}ib"))?;
        self.plain(common)?;
        if common.value("hash") != p.ib
            || common.value("handling") != "skip"
            || common.fields.len() != if old { 3 } else { 2 }
            || self.by_hash.get(p.ib)?.len() != p.parts.len() + 1
        {
            return None;
        }
        if old {
            if common.value("drawindexed") != "auto" {
                return None;
            }
            self.comment(common, "drawindexed", &mut edits)?;
            self.position_header(hook, p, &mut edits)?;
        }
        let mut parts = vec![];
        for (i, (start, _)) in p.parts.iter().enumerate() {
            let suffix = char::from(b'a'.checked_add(u8::try_from(i).ok()?)?);
            let name = format!("{stem}{suffix}");
            let part = self.get(&format!("textureoverride{name}"))?;
            self.plain(part)?;
            if part.value("hash") != p.ib || self.part_matches(p, part)? != *start {
                return None;
            }
            let command = self.menu_list(&format!("commandlist{name}"))?;
            let mut fields = part
                .fields
                .iter()
                .map(|(k, v, _)| (k.as_str(), v.as_str()))
                .collect::<Vec<_>>();
            let auto = fields.last() == Some(&("drawindexed", "auto"));
            if auto {
                fields.pop();
            }
            if fields.len() == 5 {
                let (k, v) = fields.pop()?;
                match k {
                    "ps-t4" if self.get(v)?.has("filename") => {}
                    "run"
                        if v == format!("commandlist{name}normalmap")
                            && self.get(v)?.fields.iter().all(|(k, _, _)| {
                                k == "ps-t4" || k.starts_with("if ") || k.starts_with("else if ")
                            }) => {}
                    _ => return None,
                }
            }
            if fields
                != [
                    ("hash", p.ib),
                    ("match_first_index", &start.to_string()),
                    ("run", "commandlistskintexture"),
                    ("run", &command.name),
                ]
            {
                return None;
            }
            if !auto {
                if !old {
                    return None;
                }
                let last = part.fields.last()?.2.end;
                let at = last + self.data[last..].iter().position(|&b| b == 10)? + 1;
                edits.push((at..at, format!("drawindexed = auto{nl}")));
            }
            parts.push(
                self.lines(command)?
                    .iter()
                    .map(|l| compact(l))
                    .collect::<Vec<_>>(),
            );
        }
        let u = self
            .lines(tex)?
            .iter()
            .map(|l| compact(l))
            .collect::<Vec<_>>();
        let count = u.len().checked_sub(1)? / 2;
        if !(2..=32).contains(&count)
            || u.len() != 2 * count + 1
            || u.last()? != "endif"
            || parts
                .iter()
                .any(|a| a.len() != u.len() || a.last() != u.last())
        {
            return None;
        }
        let lines = self
            .lines(skin)?
            .iter()
            .map(|l| compact(l))
            .collect::<Vec<_>>();
        let step = if old { 4 } else { 10 };
        if lines.len() != 2 + count * step
            || lines[0] != "handling=skip"
            || lines.last()? != "endif"
        {
            return None;
        }
        let mut positions = HashSet::new();
        let mut largest = 0;
        let mut fixes = 0;
        let mut budget = 128_000_000u64;
        for i in 0..count {
            let guard = &u[2 * i];
            if !(i == 0 && guard == "if$swapvar==0"
                || i > 0 && guard == &format!("elseif$swapvar=={i}")
                || count == 2 && i == 1 && guard == "elseif$swapvar>=1")
            {
                return None;
            }
            let block = lines.get(1 + i * step..1 + (i + 1) * step)?;
            if block[0] != *guard {
                return None;
            }
            let row = if old { 1 } else { 6 };
            let pos = block[row].strip_prefix("vb0=")?;
            let blend = block[row + 1].strip_prefix("vb2=")?;
            let tex = u[2 * i + 1].strip_prefix("vb1=")?;
            let slot = blend.strip_prefix(&format!("resource{stem}blend."))?;
            if !positions.insert(pos)
                || pos != format!("resource{stem}position.{i}")
                || !(slot == i.to_string() || i == 1 && slot == "0")
                || tex != format!("resource{stem}texcoord.{slot}")
            {
                return None;
            }
            let size = self.stream(pos, &[40])?;
            if size != self.stream(blend, &[stride])?
                || size != self.stream(tex, &[migrate::width(fmt)])?
            {
                return None;
            }
            let mut high = 0;
            for part in &parts {
                if part[2 * i] != *guard {
                    return None;
                }
                let ib = part[2 * i + 1].strip_prefix("ib=resource")?;
                if !ib.ends_with(&format!("ib.{slot}")) {
                    return None;
                }
                let index = self.get(&format!("resource{ib}"))?;
                let path = legacy::asset(self.dir, index, ".ib")?;
                budget = budget.checked_sub(fs::metadata(path).ok()?.len())?;
                let auto = Section {
                    fields: vec![("drawindexed".into(), "auto".into(), 0..0)],
                    ..Default::default()
                };
                high = high.max(mesh::max_index(self.dir, index, &auto)?);
            }
            if high.checked_add(1)? != size {
                return None;
            }
            largest = largest.max(size);
            let requested = draw_count(block[row + 2].strip_prefix("draw=")?)?;
            if requested < size || requested > 2 * size {
                return None;
            }
            if old {
                let (_, _, start) = skin.fields.iter().filter(|(k, _, _)| k == "vb0").nth(i)?;
                let (_, _, end) = skin.fields.iter().filter(|(k, _, _)| k == "draw").nth(i)?;
                let start = self.data[..start.start].iter().rposition(|&b| b == 10)? + 1;
                if requested != size {
                    fixes += 1;
                }
                edits.push((start..end.end,format!("\tif DRAW_TYPE == 2 || DRAW_TYPE == 4{nl}\t    vb1 = {tex}{nl}\t    vb2 = {blend}{nl}\t    checktextureoverride = ib{nl}\telif DRAW_TYPE == 1{nl}\t    vb0 = {pos}{nl}\t    vb2 = {blend}{nl}\t    draw = {size}, 0{nl}\tendif")));
            } else if requested != size
                || block[1] != "ifdraw_type==2||draw_type==4"
                || block[2] != format!("vb1={tex}")
                || block[3] != format!("vb2={blend}")
                || block[4] != "checktextureoverride=ib"
                || block[5] != "elifdraw_type==1"
                || block[9] != "endif"
            {
                return None;
            }
        }
        if old {
            let at = self.insertion(limit, "hash")?;
            edits.push((
                at..at,
                format!("override_vertex_count = {largest}{nl}override_byte_stride = 40{nl}"),
            ));
            notes.push(format!("Separated skinning and indexed passes across {count} menu choices, corrected {fixes} draw counts and reserved {largest} vertices"));
        } else if numeric(limit.value("override_vertex_count"))? != largest
            || limit.value("override_byte_stride") != "40"
        {
            return None;
        }
        Some(Plan {
            edits,
            notes,
            allocations: vec![(p.output.to_owned(), largest, 40)],
            rebuild: false,
            high: largest - 1,
            n: largest,
        })
    }
}

#[cfg(test)]
#[test]
fn shared_menu_streams_are_proven_before_editing() -> Result<()> {
    let t = tempfile::tempdir()?;
    let dir = t.path().canonicalize()?;
    let p = PROFILES.iter().find(|p| p.label == "ZhuYuan Body").unwrap();
    let mut ini = String::from(
        r#"[TextureOverrideSamplePosition]
hash=f595d24d
run=CommandListSamplePosition
$active=1
[TextureOverrideSampleTexcoord]
hash=cb885260
run=CommandListSampleTexcoord
[TextureOverrideSampleVertexLimitRaise]
hash=291f7f5a
[TextureOverrideSampleIB]
hash=6619364f
handling=skip
drawindexed=auto
[TextureOverrideSampleA]
hash=6619364f
match_first_index=0
run=CommandListSkinTexture
run=CommandListSampleA
drawindexed=auto
[CommandListSamplePosition]
handling=skip
if $swapvar == 0
vb0=ResourceSamplePosition.0
vb2=ResourceSampleBlend.0
draw=3,0
else if $swapvar == 1
vb0=ResourceSamplePosition.1
vb2=ResourceSampleBlend.0
draw=4,0
endif
[CommandListSampleTexcoord]
if $swapvar == 0
vb1=ResourceSampleTexcoord.0
else if $swapvar == 1
vb1=ResourceSampleTexcoord.0
endif
[CommandListSampleA]
if $swapvar == 0
ib=ResourceSampleAIB.0
else if $swapvar == 1
ib=ResourceSampleAIB.0
endif
[ResourceSampleAIB.0]
format=R16_UINT
filename=index.ib
"#,
    );
    for (k, stride) in [
        ("Position.0", 40),
        ("Position.1", 40),
        ("Blend.0", 32),
        ("Texcoord.0", 24),
    ] {
        ini.push_str(&format!(
            "[ResourceSample{k}]\nstride={stride}\nfilename={k}.buf\n"
        ));
        fs::write(dir.join(format!("{k}.buf")), vec![0u8; stride * 3])?;
    }
    fs::write(dir.join("index.ib"), [0, 0, 1, 0, 2, 0])?;
    let plan = |data: &[u8]| Model::new(&dir, data, &sections(data), &[]).menu_variants(p);
    let mut bytes = ini.as_bytes().to_vec();
    let result = plan(&bytes).unwrap();
    assert!(splice(&mut bytes, result.edits));
    assert!(plan(&bytes).unwrap().edits.is_empty());
    assert_eq!(String::from_utf8(bytes)?.matches("draw = 3, 0").count(), 2);
    assert!(plan(ini.replacen("== 1", "== 2", 1).as_bytes()).is_none());
    fs::write(dir.join("index.ib"), [0, 0, 1, 0, 3, 0])?;
    assert!(plan(ini.as_bytes()).is_none());
    Ok(())
}
