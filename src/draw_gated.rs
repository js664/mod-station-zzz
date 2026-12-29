//! Some exports skip the game's indexed pass, but keep the original
//! non-indexed hook. Correct only the gated, explicit skin draw. Shrinking
//! its allocation would also affect the original pass that still runs.
use super::*;

impl Model<'_> {
    pub(super) fn gated_candidate(&self, p: &Profile) -> bool {
        self.single(p.blend)
            .is_some_and(|s| s.has("draw") && s.has("vb2") && !s.has("handling") && !s.has("run"))
            && self
                .by_hash
                .get(p.ib)
                .is_some_and(|v| v.len() == p.parts.len() + 1)
    }

    pub(super) fn gated_skin_draw(&self, p: &Profile) -> Option<(Vec<u8>, String)> {
        if !self.gated_candidate(p)
            || self.by_hash.contains_key(p.position)
            || self.by_name.contains_key("commandlistskintexture")
        {
            return None;
        }
        let skin = self.single(p.blend)?;
        let uv = self.single(p.uv)?;
        let limit = self.single(p.output)?;
        let stem = skin.value("vb0").strip_suffix("position")?;
        let (stride, fmt) = p.layout()?;
        let tex = migrate::width(fmt);
        let (draw, span) = skin.one("draw")?;
        let requested = draw_count(draw)?;
        if !stem.starts_with("resource")
            || skin.value("vb2") != format!("{stem}blend")
            || uv.value("vb1") != format!("{stem}texcoord")
            || requested > 2_000_000
            || compact(self.lines(skin)?)
                != [
                    format!("hash={}", p.blend),
                    format!("vb2={stem}blend"),
                    "ifdraw_type==1".to_owned(),
                    format!("vb0={stem}position"),
                    format!("draw={requested},0"),
                    "endif".to_owned(),
                    "$active=1".to_owned(),
                ]
        {
            return None;
        }
        self.plain(uv)?;
        self.plain(limit)?;
        if uv.fields.len() != 2
            || limit.fields.len() != 3
            || numeric(limit.value("override_vertex_count"))? != requested
            || numeric(limit.value("override_byte_stride"))? != 40 + stride + tex
        {
            return None;
        }
        let n = self.stream(skin.value("vb0"), &[40])?;
        if n >= requested || n < 3 {
            return None;
        }
        let mut files = HashSet::new();
        for (resource, size) in [
            (skin.value("vb0"), 40),
            (skin.value("vb2"), stride),
            (uv.value("vb1"), tex),
        ] {
            let item = self.get(resource)?;
            self.plain(item)?;
            if item.fields.len() != 3
                || item.value("type") != "buffer"
                || self.stream(resource, &[size])? != n
                || !files.insert(legacy::asset(self.dir, item, ".buf")?)
                || self
                    .all
                    .iter()
                    .flat_map(|s| &s.fields)
                    .filter(|(_, name, _)| name == resource)
                    .count()
                    != 1
            {
                return None;
            }
        }
        // Every expected match must have a single binding, including explicit
        // null hides. No passive detection hook or custom routing is enough.
        let mut matches = HashSet::new();
        let mut common = false;
        let mut indices = Vec::new();
        let mut width = None;
        for &idx in self.by_hash.get(p.ib)? {
            let part = self.get(&self.all[idx].name)?;
            self.plain(part)?;
            if !part.has("match_first_index") {
                if common
                    || compact(self.lines(part)?)
                        != [
                            format!("hash={}", p.ib),
                            "handling=skip".to_owned(),
                            "run=commandlistskintexture".to_owned(),
                        ]
                {
                    return None;
                }
                common = true;
                continue;
            }
            if !matches.insert(self.part_matches(p, part)?) {
                return None;
            }
            let (ib, binding) = part.one("ib")?;
            if ib == "null" && part.fields.len() == 3 {
                continue;
            }
            let (args, call) = part.one("drawindexed")?;
            if part.fields.len() != 4
                || binding.start > call.start
                || self
                    .all
                    .iter()
                    .flat_map(|s| &s.fields)
                    .filter(|(_, v, _)| v == ib)
                    .count()
                    != 1
            {
                return None;
            }
            let (file, len) = self.full_index_file(ib)?;
            let w = mesh::index_width(self.get(ib)?)?;
            let bytes = len.checked_mul(w)?;
            if decimal_triplet(args)? != len
                || *width.get_or_insert(w) != w
                || indices.len().checked_add(bytes)? > 32_000_000
                || !files.insert(file.clone())
            {
                return None;
            }
            let data = fs::read(file).ok()?;
            if data.len() != bytes {
                return None;
            }
            indices.extend_from_slice(&data);
        }
        if !common || matches.len() != p.parts.len() {
            return None;
        }
        ranges::full_coverage(&indices, width?, n)?;
        let first = draw.split_once(',')?.0.trim();
        if first != requested.to_string() {
            return None;
        }
        let mut next = self.data.to_vec();
        if !splice(
            &mut next,
            vec![(span.start..span.start + first.len(), n.to_string())],
        ) {
            return None;
        }
        Some((
            next,
            format!(
                "{} · draw {requested} → {n} vertices · verified all indexed parts, kept original output capacity",
                p.label
            ),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(root: &Path) -> Result<String> {
        let mut s = String::from(
            "[TextureOverrideA]\nhash=68027115\nvb2=ResourceSBlend\nif DRAW_TYPE == 1\n    vb0=ResourceSPosition\n    draw = 8, 0 ; skin\nendif\n$active=1\n\
[TextureOverrideUV]\nhash=c882e6eb\nvb1=ResourceSTexcoord\n\
[TextureOverrideCapacity]\nhash=c22b4efe\noverride_vertex_count=8\noverride_byte_stride=96\n\
[TextureOverrideIB]\nhash=f779fb81\nhandling=skip\nrun=CommandListSkinTexture\n\
[TextureOverrideHidden]\nhash=f779fb81\nib=null\nmatch_first_index=0\n\
[TextureOverrideLeft]\nhash=f779fb81\nib=ResourceA\nmatch_first_index=60\ndrawindexed=3,0,0\n\
[TextureOverrideRight]\nhash=f779fb81\nib=ResourceB\nmatch_first_index=5127\ndrawindexed=3,0,0\n",
        );
        for (role, bytes) in [("position", 40), ("blend", 32), ("texcoord", 24)] {
            fs::write(root.join(format!("{role}.buf")), vec![0; bytes * 6])?;
            s += &format!("[ResourceS{role}]\ntype=buffer\nstride={bytes}\nfilename={role}.buf\n");
        }
        for (name, lo) in [("a", 0u32), ("b", 3)] {
            fs::write(
                root.join(format!("{name}.ib")),
                (lo..lo + 3).flat_map(u32::to_le_bytes).collect::<Vec<_>>(),
            )?;
            s += &format!(
                "[Resource{name}]\ntype=buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename={name}.ib\n"
            );
        }
        Ok(s)
    }
    fn run(root: &Path, s: &str) -> (String, Report) {
        let mut r = Report::default();
        let mut data = s.as_bytes().to_vec();
        super::super::apply(&root.join("mod.ini"), &mut data, &mut r, &[]);
        (String::from_utf8(data).unwrap(), r)
    }
    #[test]
    fn corrects_only_the_explicit_draw_preserving_original_pass_capacity() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path().canonicalize()?;
        let ini = fixture(&root)?.replace('\n', "\r\n");
        let (after, r) = run(&root, &ini);
        assert_eq!(r.draw_fixes, 1, "{:?}", r.lines);
        assert_eq!(after, ini.replace("8, 0", "6, 0"));
        let (again, next) = run(&root, &after);
        assert_eq!(again, after);
        assert_eq!(next.fixes, 0);
        Ok(())
    }
    #[test]
    fn refuses_ambiguous_routes_and_incomplete_index_evidence() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path().canonicalize()?;
        let ini = fixture(&root)?;
        for (old, new) in [
            ("if DRAW_TYPE == 1", "if $active"),
            ("draw = 8, 0", "draw = 5, 0"),
            ("draw = 8, 0", "draw = 8, 1"),
            ("count=8", "count=12"),
            ("stride=96", "stride=40"),
            ("stride=24", "stride=20"),
            ("handling=skip", "handling=replace"),
            ("run=CommandListSkinTexture", "run=CommandListCustom"),
            ("ib=null", "ib=ResourceA"),
            ("drawindexed=3,0,0", "drawindexed=6,0,0"),
            ("drawindexed=3,0,0", "drawindexed=3,0,1"),
            ("match_first_index=60", "match_first_index=99"),
            ("ResourceB\nmatch", "ResourceA\nmatch"),
            ("texcoord.buf", "position.buf"),
            ("$active=1", "$active=1\nrun=CommandListOtherwise"),
        ] {
            let input = ini.replace(old, new);
            assert_ne!(input, ini);
            assert_eq!(run(&root, &input).0, input, "{old} -> {new}");
        }
        for extra in [
            "[CommandListSkinTexture]\nib=null\n",
            "[CommandListOther]\nvb0=ResourceSPosition\n",
            "[TextureOverrideDuplicate]\nhash=f779fb81\nhandling=skip\n",
        ] {
            let input = ini.clone() + extra;
            assert_eq!(run(&root, &input).0, input);
        }
        for ix in [[3, 4, 6u32], [3, 4, 3], [3, 4, 2]] {
            fs::write(
                root.join("b.ib"),
                ix.into_iter()
                    .flat_map(u32::to_le_bytes)
                    .collect::<Vec<_>>(),
            )?;
            assert_eq!(run(&root, &ini).0, ini);
        }
        Ok(())
    }
}
