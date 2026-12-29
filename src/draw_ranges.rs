//! Verify exports with stale consecutive draw totals or two hooks sharing
//! one full index buffer. Preserve every intentional partial draw and hide.
use super::*;

struct Tail {
    count: Range<usize>,
    old: usize,
    new: usize,
    first: usize,
}

fn trailing_overrun(part: &Section, from: usize, total: usize) -> Option<Tail> {
    let calls = part.fields.get(from..)?;
    if calls.len() < 2 {
        return None;
    }
    let mut next = 0usize;
    for (i, (key, value, range)) in calls.iter().enumerate() {
        if key != "drawindexed" {
            return None;
        }
        let mut args = value.split(',').map(str::trim);
        let raw = args.next()?;
        let count = raw.parse::<usize>().ok()?;
        let first = args.next()?.parse::<usize>().ok()?;
        if count == 0
            || count % 3 != 0
            || first != next
            || args.next()? != "0"
            || args.next().is_some()
        {
            return None;
        }
        next = next.checked_add(count)?;
        if next >= total {
            let available = total.checked_sub(first)?;
            if i + 1 != calls.len()
                || next == total
                || available == 0
                || count > available.checked_mul(2)?
            {
                return None;
            }
            // Keep the offset, formatting, comments and every earlier call.
            return Some(Tail {
                count: range.start..range.start + raw.len(),
                old: count,
                new: available,
                first,
            });
        }
    }
    None
}

// Require complete coverage of the original streams, not just a plausible
// final index. Reject padding, repeated indices and any out-of-bounds row.
pub(super) fn full_coverage(bytes: &[u8], width: usize, vertices: usize) -> Option<()> {
    if !matches!(width, 2 | 4)
        || !bytes.len().is_multiple_of(3 * width)
        || vertices == 0
        || vertices > 2_000_000
    {
        return None;
    }
    let mut used = vec![false; vertices];
    for triangle in bytes.chunks_exact(3 * width) {
        let mut indices = [0usize; 3];
        for (index, raw) in indices.iter_mut().zip(triangle.chunks_exact(width)) {
            *index = if width == 2 {
                u16::from_le_bytes(raw.try_into().ok()?) as usize
            } else {
                u32::from_le_bytes(raw.try_into().ok()?) as usize
            };
            *used.get_mut(*index)? = true;
        }
        let [a, b, c] = indices;
        if a == b || b == c || a == c {
            return None;
        }
    }
    used.into_iter().all(|v| v).then_some(())
}

impl Model<'_> {
    pub(super) fn consecutive_candidate(&self, p: &Profile) -> bool {
        matches!(p.parts.as_slice(), [(0, _)])
            && self
                .single(p.blend)
                .is_some_and(|s| s.has("draw") && !s.has("checktextureoverride"))
            && self.by_hash.get(p.ib).is_some_and(|hooks| {
                hooks.len() == 2
                    && hooks.iter().any(|&i| {
                        self.all[i]
                            .fields
                            .iter()
                            .filter(|(k, _, _)| k == "drawindexed")
                            .nth(1)
                            .is_some()
                    })
            })
    }

    pub(super) fn consecutive_draws(&self, p: &Profile) -> Option<(Vec<u8>, String)> {
        if !self.consecutive_candidate(p) || self.by_hash.contains_key(p.position) {
            return None;
        }
        let blend = self.single(p.blend)?;
        let stem = blend.name.strip_suffix("blend")?;
        let limit = self.single(p.output)?;
        let uv = self.single(p.uv)?;
        let common = self.get(&format!("{stem}ib"))?;
        let part = self.get(&format!("{stem}a"))?;
        self.plain(common)?;
        self.plain(uv)?;
        self.plain(limit)?;
        if common.value("hash") != p.ib
            || common.value("handling") != "skip"
            || common.fields.len() != 2
            || part.value("hash") != p.ib
            || self.part_matches(p, part)? != 0
            || uv.fields.len() != 2
            || uv.name != format!("{stem}texcoord")
            || limit.name != format!("{stem}vertexlimitraise")
            || blend.value("handling") != "skip"
            || blend.has("vb1")
        {
            return None;
        }
        let start = part
            .fields
            .iter()
            .position(|(k, _, _)| k == "drawindexed")?;
        self.ordinary_prefix(part, None, start)?;
        if part.one("ib")?.1.start >= part.fields[start].2.start {
            return None;
        }
        let binding = part.value("ib");
        let (file, total) = self.full_index_file(binding)?;
        let tail = trailing_overrun(part, start, total)?;

        let (skin, fmt) = p.layout()?;
        let position = blend.value("vb0");
        let resource = position.strip_suffix("position")?;
        if blend.value("vb2") != format!("{resource}blend")
            || uv.value("vb1") != format!("{resource}texcoord")
        {
            return None;
        }
        let n = self.stream(position, &[40])?;
        let requested = draw_count(blend.value("draw"))?;
        if n >= requested
            || requested > n.checked_mul(2)?
            || numeric(limit.value("override_vertex_count"))? != requested
            || self.stream(blend.value("vb2"), &[skin])? != n
            || self.stream(uv.value("vb1"), &[migrate::width(fmt)])? != n
        {
            return None;
        }
        for name in [binding, position, blend.value("vb2"), uv.value("vb1")] {
            let r = self.get(name)?;
            self.plain(r)?;
            if r.fields.len() != 3
                || r.value("type") != "buffer"
                || self
                    .all
                    .iter()
                    .flat_map(|s| &s.fields)
                    .filter(|(k, v, _)| {
                        k == name || v.split_ascii_whitespace().any(|token| token == name)
                    })
                    .count()
                    != 1
            {
                return None;
            }
        }
        let bytes = fs::read(file).ok()?;
        let width = mesh::index_width(self.get(binding)?)?;
        if bytes.len() != total.checked_mul(width)? {
            return None;
        }
        full_coverage(&bytes, width, n)?;

        // Make the two corrections inseparable. The regular planner checks the
        // skinning pass, IB substitution and capacity on the proposed range.
        let mut trial = self.data.to_vec();
        if !splice(&mut trial, vec![(tail.count, tail.new.to_string())]) {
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
        let final_model = Model::new(self.dir, &trial, &all, self.staged);
        let check = final_model.plan(p, false)?;
        let final_blend = final_model.single(p.blend)?;
        if !check.edits.is_empty()
            || check.high + 1 != n
            || check.n != n
            || draw_count(final_blend.value("draw"))? != n
            || final_blend.value("checktextureoverride") != "ib"
            || numeric(final_model.single(p.output)?.value("override_vertex_count"))? != n
        {
            return None;
        }
        Some((
            trial,
            format!(
                "{} · final indexed draw {} → {} at {} · {}",
                p.label,
                tail.old,
                tail.new,
                tail.first,
                plan.notes.join(" · ")
            ),
        ))
    }
}

// GeneratedMod can merge both game parts into a single full local draw.
// The second hook only binds the very same index buffer under a blanket skip.
// Do not turn that empty hook into another draw of the whole outfit.
impl Model<'_> {
    pub(super) fn merged_index_candidate(&self, p: &Profile) -> bool {
        p.parts.len() == 2
            && self.by_hash.contains_key(p.position)
            && self.by_hash.contains_key(p.blend)
            && self.by_hash.get(p.ib).is_some_and(|v| v.len() == 3)
            && self
                .by_name
                .contains_key(format!("textureoverride{}body", p.ib).as_str())
    }

    fn whole_first_part(&self, first: &Section) -> Option<usize> {
        let lines = compact(self.lines(first)?);
        if !lines.last()?.starts_with("drawindexed=") {
            return None;
        }
        let mut branch = None;
        let mut bound = false;
        for line in &lines[..lines.len() - 1] {
            if let Some(name) = binary_gate(line) {
                if !bound || branch.replace(name).is_some() {
                    return None;
                }
                continue;
            }
            if line == "endif" {
                branch.take()?;
                continue;
            }
            if let Some(test) = line.strip_prefix("elseif$") {
                if Some(test.strip_suffix("==1")?) != branch {
                    return None;
                }
                continue;
            }
            let (key, value) = line.split_once('=')?;
            match key {
                "hash" | "match_first_index" | "match_index_count" if branch.is_none() => {}
                "checktextureoverride" if value.starts_with("ps-t") && branch.is_none() => {}
                "ib" if branch.is_none() && !bound => bound = true,
                key if key
                    .strip_prefix("ps-t")
                    .is_some_and(|s| s.parse::<u8>().is_ok_and(|v| v < 128))
                    && value.starts_with("resource")
                    && self.get(value).is_some() => {}
                key if key.starts_with(r"$\rabbitfx\")
                    && value.parse::<f32>().is_ok_and(f32::is_finite) => {}
                "run"
                    if value == r"commandlist\rabbitfx\run"
                        || value == "commandlistskintexture" => {}
                _ => return None,
            }
        }
        if !bound || branch.is_some() {
            return None;
        }
        decimal_triplet(first.value("drawindexed"))
    }

    pub(super) fn merged_single_draw(&self, p: &Profile) -> Option<(Vec<u8>, String)> {
        if !self.merged_index_candidate(p) {
            return None;
        }
        let stem = format!("textureoverride{}", p.ib);
        let common = self.get(&format!("{stem}ib"))?;
        let first = self.get(&format!("{stem}head"))?;
        let second = self.get(&format!("{stem}body"))?;
        let pos = self.single(p.position)?;
        let uv = self.single(p.uv)?;
        let blend = self.single(p.blend)?;
        let limit = self.single(p.output)?;
        for s in [common, second, pos, uv, blend, limit] {
            self.plain(s)?;
        }
        if [common, first, second]
            .iter()
            .any(|s| s.value("hash") != p.ib)
            || common.fields.len() != 2
            || common.value("handling") != "skip"
            || second.fields.len() != 3
            || self.part_matches(p, first)? != 0
            || self.part_matches(p, second)? != p.parts[1].0
            || pos.name != format!("{stem}position")
            || uv.name != format!("{stem}texcoord")
            || blend.name != format!("{stem}blend")
            || blend.fields.len() != 1
            || limit.fields.len() != 1
            || limit.name != format!("{stem}_vertexlimitraise")
        {
            return None;
        }
        let ib = first.value("ib");
        if !ib.starts_with("resource")
            || second.value("ib") != ib
            || self
                .all
                .iter()
                .flat_map(|s| &s.fields)
                .filter(|(_, v, _)| v == ib)
                .count()
                != 2
        {
            return None;
        }
        let (file, total) = self.full_index_file(ib)?;
        if self.whole_first_part(first)? != total {
            return None;
        }
        let n = self.exported_streams(p, pos, uv)?;
        let bytes = fs::read(file).ok()?;
        let width = mesh::index_width(self.get(ib)?)?;
        if total.checked_mul(width)? != bytes.len() {
            return None;
        }
        full_coverage(&bytes, width, n)?;

        let mut trial = self.data.to_vec();
        let hidden = second.one("ib")?.1;
        if !splice(&mut trial, vec![(hidden, "null".into())]) {
            return None;
        }
        let parsed = sections(&trial);
        let model = Model::new(self.dir, &trial, &parsed, self.staged);
        let plan = model.plan(p, false)?;
        if plan.n != n
            || plan.high + 1 != n
            || plan.edits.is_empty()
            || !splice(&mut trial, plan.edits)
        {
            return None;
        }
        let parsed = sections(&trial);
        let model = Model::new(self.dir, &trial, &parsed, self.staged);
        let checked = model.plan(p, false)?;
        let hidden = model.get(&second.name)?;
        if !checked.edits.is_empty()
            || checked.n != n
            || checked.high + 1 != n
            || !skip_null(hidden)
            || hidden.value("handling") != "skip"
            || decimal_triplet(model.get(&first.name)?.value("drawindexed"))? != total
        {
            return None;
        }
        Some((
            trial,
            format!(
                "{} · kept the second part hidden behind the full {total}-index draw · {}",
                p.label,
                plan.notes.join(" · ")
            ),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(root: &Path, vertices: usize, indices: usize) -> Result<String> {
        let mut cfg = String::from(
            r"[TextureOverrideSampleBlend]
hash = aa71e514
handling = skip
vb2 = ResourceSampleBlend
if DRAW_TYPE == 1
 vb0 = ResourceSamplePosition
 draw = 9578,0
endif
[TextureOverrideSampleTexcoord]
hash = 4c6b7bda
vb1 = ResourceSampleTexcoord
[TextureOverrideSampleVertexLimitRaise]
hash = 2eb162ef
override_vertex_count = 9578
override_byte_stride = 92
[TextureOverrideSampleIB]
hash = e74620b5
handling = skip
[TextureOverrideSampleA]
hash = e74620b5
match_first_index = 0
run = CommandListSkinTexture
ib = ResourceSampleAIB
drawindexed = 22368, 0, 0
; keep this layer
 drawindexed = 10290, 22368, 0 ; final layer
[ResourceSampleAIB]
type = Buffer
format = DXGI_FORMAT_R32_UINT
filename = sample.ib
",
        );
        for (role, stride) in [("position", 40), ("blend", 32), ("texcoord", 20)] {
            let file = format!("{role}.buf");
            fs::write(root.join(&file), vec![0; vertices * stride])?;
            cfg +=
                &format!("[resourcesample{role}]\ntype=buffer\nstride={stride}\nfilename={file}\n");
        }
        let bytes = (0..indices)
            .flat_map(|i| ((i % vertices) as u32).to_le_bytes())
            .collect::<Vec<_>>();
        fs::write(root.join("sample.ib"), bytes)?;
        Ok(cfg.replace('\n', "\r\n"))
    }
    fn unchanged(root: &Path, text: &str) {
        let mut data = text.as_bytes().to_vec();
        let mut report = Report::default();
        apply(&root.join("sample.ini"), &mut data, &mut report, &[]);
        assert_eq!(report.fixes, 0, "{:?}", report.lines);
        assert!(data == text.as_bytes());
    }

    #[test]
    fn repair_coupled_totals_in_one_snapshot() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("DISABLED_outfit");
        fs::create_dir(&root)?;
        let root = root.canonicalize()?;
        let history = temp.path().join("history");
        let text = fixture(&root, 8787, 31224)?;
        let ini = root.join("sample.ini");
        fs::write(&ini, &text)?;
        let original = fs::read(root.join("sample.ib"))?;
        let run = |undo| execute_with_counts(&root, &history, undo, false, |_, _| {});
        let first = run(false);
        assert_eq!(first.draw_fixes, 1, "{:?}", first.lines);
        assert_eq!(first.issues, 0, "{:?}", first.lines);
        assert_eq!(first.meshes.get("2eb162ef"), Some(&(8787, 92)));
        let after = fs::read_to_string(&ini)?;
        assert!(after.contains("drawindexed = 22368, 0, 0\r\n; keep this layer\r\n drawindexed = 8856, 22368, 0 ; final layer"));
        assert!(after.contains("draw = 8787, 0"));
        assert!(after.contains("override_vertex_count = 8787"));
        assert!(after.contains("checktextureoverride = ib"));
        assert_eq!(run(false).fixes, 0);
        assert_eq!(run(true).fixes, 1);
        assert_eq!(fs::read_to_string(&ini)?, text);
        assert!(fs::read(root.join("sample.ib"))? == original);
        Ok(())
    }

    #[test]
    fn preserve_partial_layer_toggle_or_state_change() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let s = fixture(&root, 8787, 31224)?;
        for change in [
            s.replace("22368, 0, 0", "22365, 0, 0"),
            s.replace("10290, 22368, 0", "10290, 22365, 0"),
            s.replace("10290, 22368, 0", "10290, 22368, 1"),
            s.replace("10290, 22368, 0", "10291, 22368, 0"),
            s.replace("10290, 22368, 0", "8853, 22368, 0"),
            s.replace(
                "drawindexed = 22368, 0, 0",
                "if $show\ndrawindexed = 22368, 0, 0\nendif",
            ),
            s.replace("; keep this layer", "run = CommandListSkinTexture"),
            s.replace("; keep this layer", "ib = ResourceSampleAIB"),
            s.replace("DRAW_TYPE == 1", "$override == 1"),
            s.replace("vertex_count = 9578", "vertex_count = 9600"),
            s.replace("draw = 9578,0", "draw = 8787,0"),
            s.replace("stride=20", "stride=24"),
            format!("{s}[CommandListMore]\nib = ResourceSampleAIB\n"),
        ] {
            unchanged(&root, &change)
        }
        Ok(())
    }

    #[test]
    fn demand_complete_index_coverage_and_intact_triangles() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let s = fixture(&root, 8787, 31224)?;
        let original = fs::read(root.join("sample.ib"))?;
        for (offset, index) in [(0, 9000u32), (4, 0u32)] {
            let mut edited = original.clone();
            edited[offset..offset + 4].copy_from_slice(&index.to_le_bytes());
            fs::write(root.join("sample.ib"), edited)?;
            unchanged(&root, &s);
        }
        fs::write(root.join("sample.ib"), &original[..original.len() - 4])?;
        unchanged(&root, &s);
        let mut missing = original;
        for value in missing.as_chunks_mut::<4>().0 {
            if *value == 33u32.to_le_bytes() {
                *value = 0u32.to_le_bytes()
            }
        }
        fs::write(root.join("sample.ib"), missing)?;
        unchanged(&root, &s);
        Ok(())
    }
}

#[cfg(test)]
mod exported_tests {
    use super::*;
    fn streams(root: &Path, stem: &str, n: usize, uv: usize, count: usize) -> Result<String> {
        let mut text = String::new();
        for (role, stride) in [("position", 40), ("blend", 32), ("texcoord", uv)] {
            let file = format!("{stem}{role}.buf");
            fs::write(root.join(&file), vec![0; n * stride])?;
            text +=
                &format!("[resource{stem}{role}]\ntype=buffer\nstride={stride}\nfilename={file}\n");
        }
        let bytes = (0..count)
            .flat_map(|i| ((i % n) as u32).to_le_bytes())
            .collect::<Vec<_>>();
        fs::write(root.join(format!("{stem}.buf")), bytes)?;
        text += &format!(
            "[resource{stem}index]\ntype=buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename={stem}.buf\n"
        );
        Ok(text)
    }

    fn run(root: &Path, src: &str) -> (String, Report) {
        let mut data = src.as_bytes().to_vec();
        let mut report = Report::default();
        let path = root.join("outfit.ini");
        super::super::apply(&path, &mut data, &mut report, &[]);
        super::super::super::apply(&path, &mut data, &mut report, &[], false);
        (String::from_utf8(data).unwrap(), report)
    }

    fn stable(root: &Path, src: &str) {
        let (data, report) = run(root, src);
        assert_eq!(report.fixes, 0, "{:?}", report.lines);
        assert_eq!(data, src);
    }

    fn numbered(ib: &str, pos: &str, blend: &str, uv: &str, out: &str, draw: usize) -> String {
        format!(
            "[TextureOverride{ib}Position]\nhash={pos}\nvb2=Resource{ib}Blend\nvb0=Resource{ib}Position\nhandling=skip\ndraw={draw},0\n$active0 = 1\n[TextureOverride{ib}Texcoord]\nhash={uv}\nvb1=Resource{ib}Texcoord\n[TextureOverride{ib}Blend]\nhash={blend}\n[TextureOverride{ib}_VertexLimitRaise]\nhash={out}\n"
        )
    }

    #[test]
    fn numbered_preset_keeps_both_visible_and_empty_choices() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().canonicalize()?;
        let keys = "[Constants]\nglobal $active0\nglobal persist $swapkey0=0\n[Present]\npost $active0 = 0\n[KeySwap0]\ncondition = $active0 == 1\nkey = 9\ntype = cycle\n$swapkey0 = 0,1\n";
        let choices = "if $swapkey0 == 1\nelse if $swapkey0 == 0\ndrawindexed = 6048,0,0\nendif\n";
        let mut text = format!(
            "{keys}[TextureOverridebb6d1023IB]\nhash=bb6d1023\nhandling=skip\n[TextureOverridebb6d1023Head]\nhash=bb6d1023\nmatch_first_index=0\nib=Resourcebb6d1023Index\n{choices}"
        );
        text += &numbered(
            "bb6d1023", "4edb27d5", "022d390f", "8b3ed55f", "1fb9dfe2", 1248,
        );
        text += &streams(&root, "bb6d1023", 1244, 24, 6048)?;
        let (after, r) = run(&root, &text);
        assert_eq!(r.meshes.get("1fb9dfe2"), Some(&(1244, 40)), "{:?}", r.lines);
        assert!(after.contains(keys) && after.contains(choices));
        assert!(after.contains("draw = 1244, 0\nendif\n$active0 = 1"));
        assert!(!after.contains("$active = 1"));
        stable(&root, &after);
        for marker in ["$activeX = 1", "$active0 = 2", "$active1 = 1\n$active2 = 1"] {
            stable(&root, &text.replace("$active0 = 1", marker));
        }
        Ok(())
    }

    #[test]
    fn combined_full_draw_keeps_empty_shared_index_hook_hidden() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().canonicalize()?;
        let mut text = String::from(
            "[TextureOverride10a5bde2IB]\nhash=10a5bde2\nhandling=skip\n[TextureOverride10a5bde2Head]\nhash=10a5bde2\nmatch_first_index=0\nib=Resource10a5bde2Index\ndrawindexed=3738,0,0\n[TextureOverride10a5bde2Body]\nhash=10a5bde2\nmatch_first_index=10446\nib=Resource10a5bde2Index\n",
        );
        text += &numbered(
            "10a5bde2", "c2fe4e27", "b43809d2", "066f6115", "798bc78b", 1003,
        )
        .replace("$active0 = 1\n", "");
        text += &streams(&root, "10a5bde2", 1003, 20, 3738)?;
        let (after, r) = run(&root, &text);
        assert_eq!(r.meshes.get("798bc78b"), Some(&(1003, 40)), "{:?}", r.lines);
        assert_eq!(after.matches("drawindexed=").count(), 1);
        let all = sections(after.as_bytes());
        let part = all
            .iter()
            .find(|s| s.name == "textureoverride10a5bde2body")
            .unwrap();
        assert!(skip_null(part));
        assert_eq!(part.value("handling"), "skip");
        stable(&root, &after);
        for change in [
            text.replace("3738,0,0", "3735,0,0"),
            text.replace("10446", "10445"),
            text.replace(
                "ib=Resource10a5bde2Index\ndrawindexed",
                "if $choice\nib=Resource10a5bde2Index\nendif\ndrawindexed",
            ),
            text.replace(
                "match_first_index=10446",
                "match_first_index=10446\nrun=CommandListExtra",
            ),
            text.replace(
                "handling=skip\n[TextureOverride10a5bde2Head]",
                "[TextureOverride10a5bde2Head]",
            ),
        ] {
            stable(&root, &change)
        }
        Ok(())
    }

    #[test]
    fn captured_geometry_draws_once_with_the_host_layout() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().canonicalize()?;
        let mut s = String::from("[ResourceCapture]\ntype=Buffer\nstride=40\n");
        for (name, blend, uv, out, n, capture) in [
            ("body", "da216bb6", "e1ae7f38", "84ed822e", 4, ""),
            (
                "hair",
                "d88fa0aa",
                "22a08e39",
                "bd669b85",
                3,
                "ResourceCapture = ref so0\n",
            ),
        ] {
            s += &format!(
                "[TextureOverride{name}Blend]\nhash={blend}\nhandling=skip\nvb2=Resource{name}Blend\nif DRAW_TYPE == 1\n vb0=Resource{name}Position\n draw={n},0\n{capture}endif\n[TextureOverride{name}Texcoord]\nhash={uv}\nvb1=Resource{name}Texcoord\n[TextureOverride{name}VertexLimitRaise]\nhash={out}\noverride_vertex_count={n}\noverride_byte_stride=92\n"
            );
            s += &streams(&root, name, n, 20, 12)?;
        }
        let capture = "ib=ResourcehairIndex\nvb0=ResourceCapture\nvb1=ResourcehairTexcoord\nvb2=ResourcehairBlend\nvb3=ResourceCapture\n";
        s += &format!(
            "[TextureOverridehairIB]\nhash=542b8aa9\nhandling=skip\ndrawindexed = \n[TextureOverridehairA]\nhash=542b8aa9\nmatch_first_index=0\nrun=CommandListSkinTexture\nib=ResourcehairIndex\n[TextureOverridebodyIB]\nhash=8899e0fd\nhandling=skip\ndrawindexed = auto\n[TextureOverridebodyA]\nhash=8899e0fd\nmatch_first_index=0\nrun=CommandListSkinTexture\nib=ResourcebodyIndex\ndrawindexed = auto\n{capture}"
        );
        let (after, r) = run(&root, &s);
        assert_eq!(r.draw_fixes, 1, "{:?}", r.lines);
        let all = sections(after.as_bytes());
        let draws = |name: &str| {
            all.iter()
                .find(|s| s.name == name)
                .unwrap()
                .fields
                .iter()
                .filter(|(k, _, _)| k == "drawindexed")
                .count()
        };
        assert_eq!(draws("textureoverridehairib"), 0);
        assert_eq!(draws("textureoverridehaira"), 0);
        assert_eq!(draws("textureoverridebodyib"), 0);
        assert_eq!(draws("textureoverridebodya"), 2);
        assert!(after.contains(&format!("{capture}drawindexed = auto")));
        assert!(after.contains("ResourceCapture = ref so0"));
        let (same, checked) = run(&root, &after);
        assert_eq!(checked.meshes.get("bd669b85"), Some(&(3, 92)));
        assert_eq!(checked.meshes.get("84ed822e"), Some(&(4, 92)));
        assert_eq!(after, same);
        for change in [
            s.replace("vb3=ResourceCapture", "vb3=ResourcebodyPosition"),
            s.replace("ResourceCapture = ref so0", "ResourceCapture = copy vb0"),
            s.replace("drawindexed = \n", "drawindexed = 0,0,0\n"),
            s.replace(
                "vb1=ResourcehairTexcoord\nvb2=",
                "vb1=ResourcebodyTexcoord\nvb2=",
            ),
            s.replace(
                "vb0=ResourceCapture",
                "if $show\nvb0=ResourceCapture\nendif",
            ),
            s.replace("stride=20", "stride=24"),
        ] {
            stable(&root, &change)
        }
        Ok(())
    }

    #[test]
    fn paired_lods_migrate_only_the_verified_high_detail_geometry() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().canonicalize()?;
        let streams = streams(&root, "sample", 6, 20, 12)?
            .replace("resourcesampleindex", "resourcesampleaib");
        fs::copy(root.join("sample.buf"), root.join("partB.buf"))?;
        let low = "[TextureOverrideSamplePosition.LOD1]\nhash=4a0ec8e0\nhandling=skip\nvb0=ResourceSamplePosition\nvb2=ResourceSampleBlend\ndraw=6,0\n[TextureOverrideSampleTexcoord.LOD1]\nhash=ed7482ee\nvb1=ResourceSampleTexcoord\n[TextureOverrideSampleVertexLimitRaise.LOD1]\nhash=71025af3\n[TextureOverrideSampleIB.LOD1]\nhash=eb1a84a5\nhandling=skip\ndrawindexed=auto\n[TextureOverrideSampleA.LOD1]\nhash=eb1a84a5\nmatch_first_index=0\nrun=CommandListSkinTexture\nib=ResourceSampleAIB\n[TextureOverrideSampleB.LOD1]\nhash=eb1a84a5\nmatch_first_index=26670\nrun=CommandListSkinTexture\nib=ResourceSampleBIB\n";
        let high = low
            .replace(".LOD1", ".LOD0")
            .replace("4a0ec8e0", "4af0a4cd")
            .replace("ed7482ee", "ed4c47a9")
            .replace("71025af3", "b19da99e")
            .replace("eb1a84a5", "e53364dd")
            .replace("26670", "46683");
        let text = format!(
            "{high}{low}{streams}[ResourceSampleBIB]\ntype=Buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename=partB.buf\n"
        );
        let (after, r) = run(&root, &text);
        assert_eq!(r.meshes.get("b19da99e"), Some(&(6, 40)), "{:?}", r.lines);
        assert!(after.contains(low));
        assert!(after.contains("[TextureOverrideSampleBlend.LOD0]\nhash = b793c804"));
        let all = sections(after.as_bytes());
        for tag in ['a', 'b'] {
            let part = all
                .iter()
                .find(|s| s.name == format!("textureoverridesample{tag}.lod0"))
                .unwrap();
            assert_eq!(part.value("handling"), "skip");
            assert!(part.one("ib").unwrap().1.end < part.one("drawindexed").unwrap().1.start);
            assert_eq!(part.value("drawindexed"), "auto");
        }
        stable(&root, &after);
        for change in [
            text.replace(low, ""),
            text.replace("4a0ec8e0", "4af0a4cd"),
            text.replace("26670", "0"),
            text.replace("26670", "26671"),
            text.replace(
                "ed7482ee\nvb1=ResourceSampleTexcoord",
                "ed7482ee\nvb1=ResourceOtherTexcoord",
            ),
            text.replace(
                "26670\nrun=CommandListSkinTexture\nib=ResourceSampleBIB",
                "26670\nrun=CommandListSkinTexture\nib=ResourceSampleAIB",
            ),
            text.replace("hash=71025af3", "hash=71025af3\noverride_vertex_count=4"),
            text.replace("hash=4a0ec8e0", "hash=4a0ec8e0\nif $enabled"),
            text.replace("hash=4a0ec8e0", "hash=4a0ec8e0\nmatch_priority=1"),
            text.replace("hash=4af0a4cd", "hash=4af0a4cd\nif $only_high"),
            text.clone() + "[TextureOverrideSampleBlend.LOD0]\nhash=aa112233\n",
        ] {
            stable(&root, &change)
        }
        Ok(())
    }
}
