//! Some exports use one selector in five places: skin weights, the
//! position/draw pair, UVs, output reservation and IB. Match each branch
//! to all of its own assets before converting any part of the component.
use super::inline::{normalized, nth};
use super::*;

fn next<'a>(lines: &mut &'a [String]) -> Option<&'a str> {
    let (line, rest) = lines.split_first()?;
    *lines = rest;
    Some(line)
}
fn take(lines: &mut &[String], expected: &str) -> Option<()> {
    (next(lines)? == expected).then_some(())
}

struct Choice {
    id: u32,
    suffix: String,
    size: usize,
    requested: usize,
}

fn select(lines: &mut &[String], key: &str, i: usize, id: u32) -> Option<()> {
    (selector(next(lines)?)? == (i == 0, key, id)).then_some(())
}

impl Model<'_> {
    pub(super) fn alternate_cycle(&self, key: &str, ids: &HashSet<u32>) -> Option<()> {
        // A skip with no matching arm hides the component on first load.
        // The default and every value the hotkey can select must be covered.
        let constants = self.get("constants")?;
        let plain = format!("global {key}");
        let persisted = format!("global persist {key}");
        let declaration = match (constants.has(&plain), constants.has(&persisted)) {
            (true, false) => plain,
            (false, true) => persisted,
            _ => return None,
        };
        if !ids.contains(&constants.one(&declaration)?.0.parse::<u32>().ok()?) {
            return None;
        }
        let mut keys = self.all.iter().filter(|s| s.has(key));
        let binding = keys.next()?;
        if keys.next().is_some()
            || !binding.name.starts_with("key")
            || !binding.has("key")
            || binding.value("type") != "cycle"
        {
            return None;
        }
        let mut values = HashSet::new();
        for v in binding.one(key)?.0.split(',') {
            if !values.insert(v.trim().parse::<u32>().ok()?) {
                return None;
            }
        }
        (&values == ids).then_some(())
    }

    fn indexed_uvs(
        &self,
        skin: &Section,
        uv: &Section,
        key: &str,
        choices: &[Choice],
        edits: &mut Edits,
    ) -> Option<()> {
        let line = self.text(skin)?.split_inclusive('\n').find(|l| {
            l.split(';')
                .next()
                .unwrap()
                .trim()
                .replace([' ', '\t'], "")
                .eq_ignore_ascii_case("ifdraw_type==1")
        })?;
        let pre = &line[..line.len() - line.trim_start().len()];
        let at = line.trim_start().as_ptr() as usize - self.data.as_ptr() as usize;
        if !self.data.get(at..at + 2)?.eq_ignore_ascii_case(b"if") {
            return None;
        }
        let nl = self.eol;
        let mut out = format!("if DRAW_TYPE == 2 || DRAW_TYPE == 4{nl}");
        for (i, c) in choices.iter().enumerate() {
            let (_, r) = nth(uv, "vb1", i)?;
            let raw = std::str::from_utf8(self.data.get(r.clone())?).ok()?;
            let test = if i == 0 { "if" } else { "else if" };
            out += &format!(
                "{pre}    {test} {key} == {}{nl}{pre}        vb1 = {raw}{nl}",
                c.id
            );
        }
        out += &format!("{pre}    endif{nl}{pre}    checktextureoverride = ib{nl}{pre}elif");
        edits.push((at..at + 2, out));
        Some(())
    }

    fn largest_reservation(&self, limit: &Section, n: usize, edits: &mut Edits) -> Option<()> {
        // Reservation applies when the buffer is created. A conditional
        // per-outfit count can leave a later switch without sufficient room.
        let start = self.insertion(limit, "hash")?;
        let stride = limit.one("override_byte_stride")?.1.start;
        let end = self.data[..stride].iter().rposition(|b| *b == 10)? + 1;
        let text = std::str::from_utf8(self.data.get(start..end)?).ok()?;
        let mut replacement = format!("override_vertex_count = {n}{}", self.eol);
        for line in text.split_inclusive('\n') {
            if !line.trim().is_empty() && !line.trim_start().starts_with(';') {
                replacement += "; Mod Station reserved maximum · ";
            }
            replacement += line;
        }
        edits.push((start..end, replacement));
        Some(())
    }

    fn alternate_draw(&self, part: &Section, i: usize, edits: &mut Edits) -> Option<()> {
        let (_, r) = nth(part, "ib", i)?;
        let line = self.data[..r.start].iter().rposition(|b| *b == 10)? + 1;
        let binding = std::str::from_utf8(&self.data[line..r.start]).ok()?;
        let indent = &binding[..binding.len() - binding.trim_start().len()];
        let insert = r.end + self.data[r.end..].iter().position(|b| *b == 10)? + 1;
        edits.push((
            insert..insert,
            format!("{indent}drawindexed = auto{}", self.eol),
        ));
        Some(())
    }

    pub(in super::super) fn alternative_part(&self, p: &Profile) -> Option<Plan> {
        self.alternative_plan(p, None)
    }

    pub(super) fn alternative_plan(&self, p: &Profile, rev: Option<&Revision>) -> Option<Plan> {
        let plan = self.parse_alternatives(p, rev)?;
        if !plan.edits.is_empty() {
            let mut trial = self.data.to_vec();
            if !splice(&mut trial, plan.edits.clone()) {
                return None;
            }
            let all = sections(&trial);
            let target = rev.map_or(p, |r| r.now);
            let verified =
                Model::new(self.dir, &trial, &all, self.staged).parse_alternatives(target, None)?;
            if !verified.edits.is_empty() || verified.n != plan.n {
                return None;
            }
        }
        Some(plan)
    }

    fn parse_alternatives(&self, p: &Profile, rev: Option<&Revision>) -> Option<Plan> {
        if p.parts.len() != 1 || p.parts[0].0 != 0 || self.by_hash.contains_key(p.position) {
            return None;
        }
        let skin = self.single(p.blend)?;
        let branches = skin.fields.iter().filter(|(k, _, _)| k == "draw").count();
        if !(2..=32).contains(&branches) {
            return None;
        }
        let target = rev.map_or(p, |r| r.now);
        let (stride, fmt) = target.layout()?;
        // Never reinterpret a skeleton or vertex format as a hash-only move.
        if let Some(r) = rev {
            if r.split != "same"
                || !r.joints.is_empty()
                || r.from != r.to
                || r.to != fmt
                || p.parts != target.parts
                || p.output != target.output
                || p.ib != target.ib
                || p.position != target.position
                || p.blend == target.blend && p.uv == target.uv
                || p.blend != target.blend && self.by_hash.contains_key(target.blend)
                || p.uv != target.uv && self.by_hash.contains_key(target.uv)
            {
                return None;
            }
        }
        let base = skin
            .name
            .strip_prefix("textureoverride")?
            .strip_suffix("blend")?;
        if base.is_empty() || !base.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return None;
        }
        let prefix = format!("textureoverride{base}");
        let stem = format!("resource{base}");
        let tex = self.single(p.uv)?;
        let limit = self.single(p.output)?;
        let part = self.get(&format!("{prefix}a"))?;
        if tex.name != format!("{prefix}texcoord")
            || limit.name != format!("{prefix}vertexlimitraise")
            || part.value("hash") != p.ib
            || self.part_matches(p, part)? != 0
        {
            return None;
        }
        let common = self.get(&format!("{prefix}ib"));
        let inherited = common.is_some();
        if self.by_hash.get(p.ib)?.len() != 1 + usize::from(inherited) {
            return None;
        }
        if let Some(s) = common {
            if s.value("hash") != p.ib
                || normalized(self, s)?
                    != [
                        format!("hash={}", p.ib),
                        "handling=skip".into(),
                        "drawindexed=auto".into(),
                    ]
            {
                return None;
            }
        }
        let mut edits = vec![];
        let mut notes = vec![];
        let mut max = 0;
        let mut ids = HashSet::new();
        let mut suffixes = HashSet::new();
        let mut choices = Vec::with_capacity(branches);
        let mut budget = 64_000_000;
        let skin_lines = normalized(self, skin)?;
        let mut s = skin_lines.as_slice();
        take(&mut s, &format!("hash={}", p.blend))?;
        take(&mut s, "handling=skip")?;
        let (_, key, _) = selector(s.first()?)?;
        for i in 0..branches {
            let (first, name, id) = selector(next(&mut s)?)?;
            if first != (i == 0) || name != key || !ids.insert(id) {
                return None;
            }
            let blend = next(&mut s)?.strip_prefix("vb2=")?;
            let suffix = blend.strip_prefix(&format!("{stem}blend"))?;
            if !(suffix.is_empty()
                || suffix.strip_prefix('_').is_some_and(|v| {
                    !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                })
                || suffix
                    .strip_prefix('.')
                    .is_some_and(|v| v.parse::<u32>() == Ok(id)))
                || !suffixes.insert(suffix)
            {
                return None;
            }
            let vb = format!("{stem}position{suffix}");
            let uv = format!("{stem}texcoord{suffix}");
            let ib = format!("{stem}aib{suffix}");
            for name in [vb.as_str(), blend, uv.as_str()] {
                let resource = self.get(name)?;
                self.plain(resource)?;
                if resource.fields.len() != 3 || resource.value("type") != "buffer" {
                    return None;
                }
            }
            let n = self.stream(&vb, &[40])?;
            if self.stream(blend, &[stride])? != n || self.stream(&uv, &[migrate::width(fmt)])? != n
            {
                return None;
            }
            self.complete_branch_with_budget(&ib, n, &mut budget)?;
            let (value, at) = nth(skin, "draw", i)?;
            let requested = draw_count(value)?;
            if requested < n || requested > n.checked_mul(2)? {
                return None;
            }
            if requested > n {
                edits.push((at.clone(), format!("{n}, 0")));
                notes.push(format!("{key} = {id} · draw {requested} → {n}"));
            }
            max = max.max(n);
            choices.push(Choice {
                id,
                suffix: suffix.to_owned(),
                size: n,
                requested,
            });
        }
        self.alternate_cycle(key, &ids)?;
        take(&mut s, "endif")?;
        if inherited {
            take(&mut s, "ifdraw_type==1")?;
            self.indexed_uvs(skin, tex, key, &choices, &mut edits)?;
        } else {
            take(&mut s, "ifdraw_type==2||draw_type==4")?;
            for (i, c) in choices.iter().enumerate() {
                select(&mut s, key, i, c.id)?;
                take(&mut s, &format!("vb1={stem}texcoord{}", c.suffix))?;
            }
            take(&mut s, "endif")?;
            take(&mut s, "checktextureoverride=ib")?;
            take(&mut s, "elifdraw_type==1")?;
        }
        for (i, c) in choices.iter().enumerate() {
            select(&mut s, key, i, c.id)?;
            take(&mut s, &format!("vb0={stem}position{}", c.suffix))?;
            take(&mut s, &format!("draw={},0", c.requested))?;
        }
        if s != ["endif", "endif"] && s != ["endif", "endif", "$active=1"] {
            return None;
        }
        let uv_lines = normalized(self, tex)?;
        let mut uv = uv_lines.as_slice();
        take(&mut uv, &format!("hash={}", p.uv))?;
        for (i, c) in choices.iter().enumerate() {
            select(&mut uv, key, i, c.id)?;
            take(&mut uv, &format!("vb1={stem}texcoord{}", c.suffix))?;
        }
        if uv != ["endif"] {
            return None;
        }
        let limit_lines = normalized(self, limit)?;
        let mut out = limit_lines.as_slice();
        take(&mut out, &format!("hash={}", p.output))?;
        let capacity = if inherited {
            for (i, c) in choices.iter().enumerate() {
                select(&mut out, key, i, c.id)?;
                let k = numeric(next(&mut out)?.strip_prefix("override_vertex_count=")?)?;
                if k != c.size && k != c.requested {
                    return None;
                }
            }
            take(&mut out, "endif")?;
            self.largest_reservation(limit, max, &mut edits)?;
            max
        } else {
            let k = numeric(next(&mut out)?.strip_prefix("override_vertex_count=")?)?;
            if k < max {
                return None;
            }
            k
        };
        let output_stride = numeric(next(&mut out)?.strip_prefix("override_byte_stride=")?)?;
        if !out.is_empty() || !(40..=128).contains(&output_stride) {
            return None;
        }
        let draw_lines = normalized(self, part)?;
        let mut draw = draw_lines.as_slice();
        take(&mut draw, &format!("hash={}", p.ib))?;
        take(&mut draw, "match_first_index=0")?;
        if let Some(common) = common {
            self.retire(common, &mut edits)?;
            let at = self.insertion(part, "match_first_index")?;
            edits.push((at..at, format!("handling = skip{}", self.eol)));
        } else {
            take(&mut draw, "handling=skip")?;
        }
        if draw
            .first()
            .is_some_and(|s| s == "run=commandlistskintexture")
        {
            next(&mut draw)?;
        }
        for (i, c) in choices.iter().enumerate() {
            select(&mut draw, key, i, c.id)?;
            take(&mut draw, &format!("ib={stem}aib{}", c.suffix))?;
            if inherited {
                self.alternate_draw(part, i, &mut edits)?;
            } else {
                if let Some(resource) = draw.first()?.strip_prefix(r"resource\zzmi\normalmap=ref") {
                    if !resource.starts_with("resource") || !self.get(resource)?.has("filename") {
                        return None;
                    }
                    next(&mut draw)?;
                    take(&mut draw, r"run=commandlist\zzmi\settextures")?;
                }
                take(&mut draw, "drawindexed=auto")?;
            }
        }
        if draw != ["endif"] {
            return None;
        }

        for (hook, old, new) in [(skin, p.blend, target.blend), (tex, p.uv, target.uv)] {
            if old != new {
                edits.push((hook.one("hash")?.1, new.to_owned()));
                notes.push(format!("{old} → {new}"));
            }
        }
        if inherited {
            notes.push(format!("verified {branches} {key} variants · reserved {max} vertices · moved each draw after its own index binding"));
        }
        Some(Plan {
            edits,
            notes,
            allocations: vec![(target.output.to_owned(), capacity, output_stride)],
            rebuild: false,
            high: max.checked_sub(1)?,
            n: max,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(dir: &Path) -> Result<String> {
        let mut text = r"[Constants]
global $active = 0
global persist $Hair = 0
[KeySwapHair]
condition = $active == 1
key = VK_UP
type = cycle
$Hair = 0,1
[TextureOverrideCorinHairBlend]
hash = 8d999156
handling = skip
if $Hair == 0
    vb2 = ResourceCorinHairBlend
else if $Hair == 1
    vb2 = ResourceCorinHairBlend_Side
endif
if DRAW_TYPE == 1 ; keep this comment
    if $Hair == 0
        vb0 = ResourceCorinHairPosition
        draw = 4,0
    else if $Hair == 1
        vb0 = ResourceCorinHairPosition_Side
        draw = 3,0
    endif
endif
$active = 1
[TextureOverrideCorinHairTexcoord]
hash = 2cf242f4
if $Hair == 0
    vb1 = ResourceCorinHairTexcoord
else if $Hair == 1
    vb1 = ResourceCorinHairTexcoord_Side
endif
[TextureOverrideCorinHairVertexLimitRaise]
hash = d345e472
if $Hair == 0
    override_vertex_count = 4
else if $Hair == 1
    override_vertex_count = 3
endif
override_byte_stride = 92
[TextureOverrideCorinHairIB]
hash = 5a839fb2
handling = skip
drawindexed = auto
[TextureOverrideCorinHairA]
hash = 5a839fb2
match_first_index = 0
run = CommandListSkinTexture
if $Hair == 0
    ib = ResourceCorinHairAIB
else if $Hair == 1
    ib = ResourceCorinHairAIB_Side
endif
"
        .to_owned();
        for (suffix, n) in [("", 4), ("_side", 3)] {
            for (field, stride) in [("position", 40), ("blend", 32), ("texcoord", 20)] {
                let file = format!("{field}{suffix}.buf");
                fs::write(dir.join(&file), vec![0; n * stride])?;
                text += &format!(
                    "[ResourceCorinHair{field}{suffix}]\ntype=Buffer\nstride={stride}\nfilename={file}\n"
                );
            }
            let file = format!("hair{suffix}.ib");
            let indices = [0u32, 1, 2, 0, 2, 3]
                .into_iter()
                .take((n - 2) * 3)
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>();
            fs::write(dir.join(&file), indices)?;
            text += &format!(
                "[ResourceCorinHairAIB{suffix}]\ntype=Buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename={file}\n"
            );
        }
        Ok(text)
    }
    fn hair() -> &'static Revision {
        migrate::HISTORY
            .iter()
            .find(|r| r.then.blend == "8d999156" && r.then.uv == "2cf242f4")
            .unwrap()
    }
    fn migrate_hair(dir: &Path, text: &str) -> Option<Vec<u8>> {
        let mut bytes = text.as_bytes().to_vec();
        let all = sections(&bytes);
        let change = Model::new(dir, &bytes, &all, &[]).migrate_variants(hair())?;
        splice(&mut bytes, change.lines).then_some(bytes)
    }
    #[test]
    fn migrate_every_switch_once_and_allow_verified_local_texture_routing() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().canonicalize()?;
        let source = fixture(&dir)?.replace('\n', "\r\n");
        let bytes = migrate_hair(&dir, &source).unwrap();
        let fixed = std::str::from_utf8(&bytes)?;
        assert!(fixed.contains("elif DRAW_TYPE == 1 ; keep this comment\r\n"));
        let all = sections(&bytes);
        let m = Model::new(&dir, &bytes, &all, &[]);
        let p = hair().now;
        assert!(m.migrate_variants(hair()).is_none());
        let plan = m.variants(p).unwrap();
        assert_eq!((plan.n, plan.high, plan.edits.len()), (4, 3, 0));
        assert_eq!(
            m.single(p.output).unwrap().value("override_vertex_count"),
            "4"
        );
        assert_eq!(m.single(p.blend).unwrap().value("$active"), "1");
        assert_eq!(
            m.single(p.blend).unwrap().value("checktextureoverride"),
            "ib"
        );
        assert_eq!(m.get("keyswaphair").unwrap().value("key"), "vk_up");
        assert_eq!(m.get("keyswaphair").unwrap().value("$hair"), "0,1");
        let body = m.single(p.ib).unwrap();
        assert_eq!(body.value("handling"), "skip");
        let lines = normalized(&m, body).unwrap();
        let draws = lines
            .windows(2)
            .filter(|pair| pair[0].starts_with("ib=") && pair[1] == "drawindexed=auto")
            .count();
        assert_eq!(draws, 2);
        let mut scoped=fixed.replace("    drawindexed = auto", "    Resource\\ZZMI\\NormalMap = ref ResourceNormal\r\n    run = CommandList\\ZZMI\\SetTextures\r\n    drawindexed = auto");
        scoped += "[ResourceNormal]\r\nfilename=map.dds\r\n";
        let all = sections(scoped.as_bytes());
        assert!(
            Model::new(&dir, scoped.as_bytes(), &all, &[])
                .alternative_part(p)
                .unwrap()
                .edits
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn modern_selectors_can_correct_a_full_overrun_but_not_partial_draws() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().canonicalize()?;
        let p = hair().now;
        let text = fixture(&dir)?
            .replace("8d999156", p.blend)
            .replace("2cf242f4", p.uv)
            .replace("draw = 4,0", "draw = 5,0")
            .replace("override_vertex_count = 4", "override_vertex_count = 5");
        let all = sections(text.as_bytes());
        let plan = Model::new(&dir, text.as_bytes(), &all, &[])
            .alternative_part(p)
            .unwrap();
        assert!(plan.notes.iter().any(|s| s.contains("5 → 4")));
        let mut data = text.as_bytes().to_vec();
        assert!(splice(&mut data, plan.edits));
        let all = sections(&data);
        assert!(
            Model::new(&dir, &data, &all, &[])
                .alternative_part(p)
                .unwrap()
                .edits
                .is_empty()
        );
        let partial = text.replace("draw = 5,0", "draw = 3,0");
        let all = sections(partial.as_bytes());
        assert!(
            Model::new(&dir, partial.as_bytes(), &all, &[])
                .alternative_part(p)
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn refuse_incomplete_crossed_or_unsafe_outfit_branches() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().canonicalize()?;
        let source = fixture(&dir)?;
        for bad in [
            source.replace("8d999156", "12345678"),
            source.replace("global persist $Hair = 0", "global persist $Hair = 3"),
            source.replace("key = VK_UP", "; unbound"),
            source.replace("$Hair = 0,1", "$Hair = 0,1,2"),
            source.replacen("else if $Hair == 1", "else if $Hair == 2", 1),
            source.replace(
                "ib = ResourceCorinHairAIB_Side",
                "ib = ResourceCorinHairAIB",
            ),
            source.replace(
                "vb1 = ResourceCorinHairTexcoord_Side",
                "vb1 = ResourceCorinHairTexcoord",
            ),
            source.replace("drawindexed = auto", "drawindexed = 3,0,0"),
            source.replace("draw = 3,0", "draw = 3,0\n        run = CommandListOther"),
            source.replace("override_vertex_count = 3", "override_vertex_count = 7"),
            source.replace("stride=20", "stride=24"),
            source.replacen("type=Buffer", "type=Texture2D", 1),
            format!("{source}\n[Other]\nib = ResourceCorinHairAIB_Side"),
        ] {
            assert!(migrate_hair(&dir, &bad).is_none());
        }
        for indices in [[0u32, 1, 3], [0u32, 2, 2]] {
            fs::write(
                dir.join("hair_side.ib"),
                indices
                    .into_iter()
                    .flat_map(u32::to_le_bytes)
                    .collect::<Vec<_>>(),
            )?;
            assert!(migrate_hair(&dir, &source).is_none());
        }
        Ok(())
    }
}
