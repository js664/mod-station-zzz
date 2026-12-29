//! Two-part summer outfits with a detached second clothing draw.
//!
//! ZZMI's CommandListSetTextures clears the inputs after each call. If both
//! parts use one known atlas, an empty second call cannot inherit the colour
//! selector from the first draw. Never redirect a summer rig to a base rig.
use super::*;
use std::io::Read;

// WiseSummer/hash.json at ZZ-Model-Importer-Assets d61069f. A and B have
// identical diffuse, normal, light and material maps. Hair A and B do not.
const SHARED_ATLAS: &[(&str, usize, usize)] = &[("19a3f02e", 51270, 1578)];
const SET: &str = r"commandlist\zzmi\settextures";
const DIFFUSE: &str = r"resource\zzmi\diffuse";

fn tight(s: &str) -> String {
    s.replace([' ', '\t'], "")
}

impl Model<'_> {
    fn panel_dds(&self, value: &str) -> Option<(u32, u32, u32)> {
        let name = value.strip_prefix("ref ")?;
        if !name.starts_with("resource") || name.contains('\\') {
            return None;
        }
        let res = self.get(name)?;
        self.plain(res)?;
        if res.fields.len() != 1 {
            return None;
        }
        let mut file = fs::File::open(legacy::asset(self.dir, res, ".dds")?).ok()?;
        let mut buf = [0; 148];
        file.read_exact(&mut buf).ok()?;
        if &buf[..4] != b"DDS " || &buf[84..88] != b"DX10" {
            return None;
        }
        let read = |i: usize| u32::from_le_bytes(buf[i..i + 4].try_into().unwrap());
        let (w, h, fmt) = (read(16), read(12), read(128));
        if read(4) != 124
            || !matches!(fmt, 98 | 99)
            || !(4..=8192).contains(&w)
            || !(4..=8192).contains(&h)
            || file.metadata().ok()?.len() < 148 + 16 * u64::from(w.div_ceil(4) * h.div_ceil(4))
        {
            return None;
        }
        Some((w, h, fmt))
    }

    fn panel_choice(&self, part: &Section, gate: &str) -> Option<String> {
        // Copy only the pure diffuse selector. Neither expressions nor draw
        // commands may be hoisted out of the author's visibility conditions.
        let lines = self.lines(part)?;
        let ib = lines
            .iter()
            .position(|v| tight(v) == format!("ib={}", part.value("ib")))?;
        if lines[..ib].iter().any(|v| {
            !v.split_once('=').is_some_and(|(k, _)| {
                matches!(
                    k.trim(),
                    "hash" | "match_first_index" | "match_index_count" | "handling"
                )
            })
        }) {
            return None;
        }
        let mut i = ib + 1;
        // An earlier repair may already have stabilized activation on
        // indexed redraws. Its latch remains local to part A.
        if tight(lines.get(i)?) == "$active=1" {
            i += 1;
        }
        let mut variable = None;
        let mut format = None;
        let mut options = HashSet::new();
        let mut selector = String::new();
        let nl = self.eol;
        while lines.get(i)? != "endif" {
            let item = tight(&lines[i]);
            let (first, var, n) = variants::selector(&item)?;
            if first != options.is_empty()
                || n as usize != options.len()
                || n >= 32
                || variable.replace(var.to_owned()).is_some_and(|k| k != var)
            {
                return None;
            }
            let (role, value) = lines.get(i + 1)?.split_once('=')?;
            let value = value.trim();
            if role.trim() != DIFFUSE || !options.insert(value) {
                return None;
            }
            let texture = self.panel_dds(value)?;
            if format.replace(texture).is_some_and(|x| x != texture) {
                return None;
            }
            let keyword = if first { "if" } else { "else if" };
            selector.push_str(&format!(
                "{keyword} {var} == {n}{nl}    Resource\\ZZMI\\Diffuse = {value}{nl}"
            ));
            i += 2;
        }
        let var = variable?;
        let mut controls = self
            .all
            .iter()
            .filter(|s| s.name.starts_with("key") && s.has(&var));
        let key = controls.next()?;
        let cycle = (0..options.len())
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(",");
        if options.len() < 2
            || controls.next().is_some()
            || key.value("type") != "cycle"
            || tight(key.value(&var)) != cycle
        {
            return None;
        }
        selector.push_str("endif");
        selector.push_str(nl);

        let mut roles = HashSet::new();
        for row in lines.get(i + 1..i + 4)? {
            let (role, value) = row.split_once('=')?;
            let kind = role.trim().strip_prefix("resource\\zzmi\\")?;
            if !matches!(kind, "normalmap" | "lightmap" | "materialmap") || !roles.insert(kind) {
                return None;
            }
            let res = self.get(value.trim().strip_prefix("ref ")?)?;
            legacy::asset(self.dir, res, ".dds")?;
        }
        if part.value("run") != SET || tight(lines.get(i + 4)?) != format!("run={SET}") {
            return None;
        }
        let shared = lines[i + 5..]
            .windows(3)
            .filter(|rows| {
                tight(&rows[0]) == gate
                    && tight(&rows[1]).starts_with("drawindexed=")
                    && rows[2] == "endif"
            })
            .count();
        (shared == 1).then_some(selector)
    }

    fn panel_patch(&self, p: &Profile, cut: usize, len: usize) -> Option<Edits> {
        if p.parts.as_slice() != [(0, cut), (cut, len)] || !self.matched_skin(p, &[]) {
            return None;
        }
        let plan = self.plan(p, false)?;
        if !plan.edits.is_empty() || plan.high + 1 != plan.n {
            return None;
        }
        let draws = self.draws(p)?;
        if !draws.complete
            || draws.parts.len() != 2
            || draws
                .parts
                .iter()
                .any(|d| d.hook.start != d.body.start || d.inherited || d.moved_match)
        {
            return None;
        }
        let find = |n| {
            draws
                .parts
                .iter()
                .find(|d| self.part_matches(p, d.hook) == Some(n))
                .map(|d| d.body)
        };
        let a = find(0)?;
        let b = find(cut)?;
        if b.value("run") != SET || b.has(DIFFUSE) || b.value("ib") == a.value("ib") {
            return None;
        }
        let list = self.lines(b)?;
        let i = list
            .iter()
            .position(|line| tight(line) == format!("ib={}", b.value("ib")))?;
        if list[..i].iter().any(|v| {
            !v.split_once('=').is_some_and(|(k, _)| {
                matches!(
                    k.trim(),
                    "hash" | "match_first_index" | "match_index_count" | "handling"
                )
            })
        }) {
            return None;
        }
        let [call, gate, draw, end] = &list[i + 1..] else {
            return None;
        };
        let gate = tight(gate);
        let (first, _, value) = variants::selector(&gate)?;
        if !first
            || value != 1
            || tight(call) != format!("run={SET}")
            || tight(draw) != format!("drawindexed={len},0,0")
            || end != "endif"
        {
            return None;
        }
        let indices = self.get(b.value("ib"))?;
        let bytes = fs::metadata(legacy::asset(self.dir, indices, ".ib")?)
            .ok()?
            .len();
        if bytes != (mesh::index_width(indices)? * len) as u64 {
            return None;
        }
        let patch = self.panel_choice(a, &gate)?;
        let at = self.insertion(b, "ib")?;
        let mut edits = vec![(at..at, patch)];
        // Legacy mode already dispatches UV + IB. A current-mode renderer
        // only calls vb2 on its indexed pass. Keep the two paths exclusive.
        for q in PROFILES
            .iter()
            .filter(|q| q.label.starts_with("WiseSummer "))
        {
            if !self.matched_skin(q, &[])
                || !self.plan(q, false).is_some_and(|candidate| {
                    candidate.rebuild
                        && candidate.edits.is_empty()
                        && candidate.high + 1 == candidate.n
                })
            {
                continue;
            }
            let Some(hook) = self
                .single(q.blend)
                .filter(|s| s.has("vb2") && s.has("draw"))
            else {
                continue;
            };
            let uv = self.raw(self.single(q.uv)?, "vb1")?;
            let insert = self.insertion(hook, "vb2")?;
            let nl = self.eol;
            edits.push((insert..insert,format!("if $\\ZZMIv1\\is_legacy == 0 && (DRAW_TYPE == 2 || DRAW_TYPE == 4){nl}    vb1 = {uv}{nl}    checktextureoverride = ib{nl}endif{nl}")));
        }
        Some(edits)
    }
}

pub(crate) fn relevant(hash: &str) -> bool {
    SHARED_ATLAS.iter().any(|(ib, _, _)| hash == *ib)
}

pub(crate) fn upgrade(
    path: &Path,
    data: &[u8],
    backup: &mut Backup,
    report: &mut Report,
) -> Option<Vec<u8>> {
    let all = sections(data);
    let model = Model::new(path.parent()?, data, &all, &backup.created);
    for &(ib, cut, len) in SHARED_ATLAS {
        if !model.by_hash.contains_key(ib) {
            continue;
        }
        let profile = PROFILES.iter().find(|p| p.ib == ib)?;
        let edits = model.panel_patch(profile, cut, len)?;
        let indexed = edits.len() > 1;
        let mut after = data.to_vec();
        if !splice(&mut after, edits) {
            return None;
        }
        let new = sections(&after);
        let checked = Model::new(path.parent()?, &after, &new, &backup.created);
        let result = checked.plan(profile, false)?;
        if !result.edits.is_empty() || result.high + 1 != result.n {
            return None;
        }
        report.lines.push(format!(
            "Change   {} · restored the colour selector on the second shirt panel{}",
            profile.label,
            if indexed {
                " and enabled indexed draws in current ZZMI mode"
            } else {
                ""
            }
        ));
        report.fixes += 1;
        report.draw_fixes += 1;
        return Some(after);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(dir: &Path) -> Result<String> {
        let mut ini = String::from(
            r#"[Constants]
global $active = 0
global persist $choice = 1
global persist $coat = 1
[KeySelect]
key = VK_F5
type = cycle
$choice = 0,1
[TextureOverrideAvatarBlend]
hash = 9ab40475
handling = skip
vb2 = ResourceAvatarBlend
if DRAW_TYPE == 1
    vb0 = ResourceAvatarPosition
    draw = 6, 0
    $active = 1
endif
[TextureOverrideAvatarTexcoord]
hash = 31d424fc
vb1 = ResourceAvatarTexcoord
[TextureOverrideAvatarVertexLimitRaise]
hash = 44accf08
override_vertex_count = 6
override_byte_stride = 40
[TextureOverrideAvatarIB]
hash = 19a3f02e
handling = skip
[TextureOverrideAvatarA]
hash = 19a3f02e
match_first_index = 0
ib = ResourceAvatarAIB
if $choice == 0
    Resource\ZZMI\Diffuse = ref ResourceWhite
else if $choice == 1
    Resource\ZZMI\Diffuse = ref ResourceBlack
endif
Resource\ZZMI\NormalMap = ref ResourceNormal
Resource\ZZMI\MaterialMap = ref ResourceMaterial
Resource\ZZMI\LightMap = ref ResourceLight
run = CommandList\ZZMI\SetTextures
drawindexed = 3, 0, 0
if $coat == 1
    drawindexed = 3, 3, 0
endif
[TextureOverrideAvatarB]
hash = 19a3f02e
match_first_index = 51270
ib = ResourceAvatarBIB
run = CommandList\ZZMI\SetTextures
if $coat == 1
    drawindexed = 1578, 0, 0
endif
"#,
        );
        for (role, stride) in [("Position", 40), ("Blend", 32), ("Texcoord", 20)] {
            let name = format!("{role}.buf");
            fs::write(dir.join(&name), vec![0u8; stride * 6])?;
            ini += &format!(
                "[ResourceAvatar{role}]\ntype = Buffer\nstride = {stride}\nfilename = {name}\n"
            );
        }
        let mut header = vec![0u8; 164];
        header[..4].copy_from_slice(b"DDS ");
        header[4] = 124;
        header[12] = 4;
        header[16] = 4;
        header[84..88].copy_from_slice(b"DX10");
        header[128] = 99;
        for (i, key) in ["White", "Black", "Normal", "Material", "Light"]
            .iter()
            .enumerate()
        {
            let name = format!("{key}.dds");
            header[148] = i as u8;
            fs::write(dir.join(&name), &header)?;
            ini += &format!("[Resource{key}]\nfilename = {name}\n");
        }
        for (part, triangle, times) in [("A", [0u16, 1, 2], 2), ("B", [3, 4, 5], 526)] {
            let data = triangle
                .repeat(times)
                .into_iter()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>();
            fs::write(dir.join(format!("{part}.ib")), data)?;
            ini += &format!(
                "[ResourceAvatar{part}IB]\ntype = Buffer\nformat = R16_UINT\nfilename = {part}.ib\n"
            );
        }
        Ok(ini)
    }

    fn patch(path: &Path, text: &str) -> Option<String> {
        let mut job = Backup {
            edits: vec![],
            created: vec![],
        };
        let mut report = Report::default();
        let result = upgrade(path, text.as_bytes(), &mut job, &mut report)?;
        assert_eq!(report.fixes, 1);
        assert!(job.created.is_empty());
        String::from_utf8(result).ok()
    }

    #[test]
    fn only_repeat_selector_before_the_empty_call_and_keep_the_original_gate() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let path = root.join("avatar.ini");
        let text = fixture(&root)?;
        let result = patch(&path, &text).expect("paired clothing output");
        let second = result.split_once("[TextureOverrideAvatarB]").unwrap().1;
        assert!(second.contains("if $choice == 0"));
        let start = second.find("ib = ResourceAvatarBIB").unwrap();
        let slot = second.find("ref resourceblack").unwrap();
        let call = second.find(r"run = CommandList\ZZMI\SetTextures").unwrap();
        let gate = second.find("if $coat == 1").unwrap();
        assert!(start < slot && slot < call && call < gate);
        assert!(result.contains("key = VK_F5"));
        assert!(
            result.contains(r"if $\ZZMIv1\is_legacy == 0 && (DRAW_TYPE == 2 || DRAW_TYPE == 4)")
        );
        assert_eq!(result.matches("checktextureoverride = ib").count(), 1);
        assert!(patch(&path, &result).is_none());
        let latched = text.replace(
            "ib = ResourceAvatarAIB",
            "ib = ResourceAvatarAIB\n$active = 1",
        );
        let rerouted = patch(&path, &latched).expect("already stabilized activation");
        assert_eq!(rerouted.matches("$active = 1").count(), 2);
        Ok(())
    }

    #[test]
    fn refuse_separate_texture_lifetimes_and_incomplete_skins() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let path = root.join("avatar.ini");
        let text = fixture(&root)?;
        for other in [
            text.replace("19a3f02e", "8d6acf4e"),
            text.replace("51270", "51271"),
            text.replace("9ab40475", "03dadd2a"),
            text.replace("draw = 6, 0", "draw = 7, 0"),
            text.replace("drawindexed = 1578", "drawindexed = 1302"),
            text.replace("= 0,1\n", "= 0,1,2\n"),
            text.replace("else if $choice == 1", "else if $choice == 2"),
            text.replacen("if $coat == 1", "if $other == 1", 1),
            text.replace(
                "ib = ResourceAvatarBIB",
                "ib = ResourceAvatarBIB\nResource\\ZZMI\\Diffuse = ref ResourceBlack",
            ),
            text.replace(
                "ref ResourceWhite",
                "ref ResourceWhite\nrun = CommandListInjected",
            ),
        ] {
            assert_ne!(other, text);
            assert!(patch(&path, &other).is_none());
        }
        fs::write(root.join("Black.dds"), b"DDS ")?;
        assert!(patch(&path, &text).is_none());
        Ok(())
    }
}
