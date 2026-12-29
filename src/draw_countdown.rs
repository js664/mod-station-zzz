//! Some exports share a countdown set by the body. The visible IB already
//! draws inside that gate, and a second part is explicitly null. Preserve
//! both bindings and the local draw while relocating the gated skip.
use super::*;

impl Model<'_> {
    fn countdown_source(&self, p: &Profile) -> Option<()> {
        let constants = self.get("constants")?;
        let present = self.get("present")?;
        self.plain(constants)?;
        self.plain(present)?;
        if constants.value("global $active") != "0"
            || present.value("post $active").replace([' ', '\t'], "") != "$active-1"
        {
            return None;
        }
        let mut writers = self.all.iter().filter(|s| s.has("$active"));
        let source = writers.next()?;
        if writers.next().is_some()
            || self.all.iter().any(|s| {
                (s.start != present.start && s.has("post $active"))
                    || (s.start != constants.start && s.has("global $active"))
                    || s.has("global persist $active")
                    || s.has("pre $active")
                    || s.has("local $active")
            })
            || !matches!(source.value("$active"), "2" | "3" | "4")
            || source.fields.last()?.0 != "$active"
        {
            return None;
        }
        let body_label = format!("{} Body", p.label.split_once(' ')?.0);
        let body = PROFILES.iter().find(|q| q.label == body_label)?;
        if body.ib == p.ib || !self.matched_skin(body, &[]) {
            return None;
        }
        let hash = source.value("hash");
        if hash == body.position {
            self.plain(source)?;
        } else if hash == body.blend {
            // The body may already have been upgraded on a previous pass.
            // Its visibility marker must reset after both draw paths.
            let vb = source.value("vb0");
            let skin = one_value(source, "vb2")?;
            let uv = source.value("vb1");
            let n = draw_count(source.value("draw"))?;
            let active = source.value("$active");
            exact(
                self,
                source,
                &format!(
                    "hash={hash} handling=skip ifdraw_type==2||draw_type==4 \
                vb1={uv} vb2={skin} checktextureoverride=ib elifdraw_type==1 \
                vb0={vb} vb2={skin} draw={n},0 endif $active={active}"
                ),
            )?;
        } else {
            return None;
        }
        if self.single(hash)?.start != source.start || !self.draws(body)?.complete {
            return None;
        }
        let plan = self.plan(body, false)?;
        (plan.n == plan.high.checked_add(1)? && draw_count(source.value("draw"))? == plan.n)
            .then_some(())
    }

    fn countdown_vertices(&self, p: &Profile, stem: &str, audit: &Audit) -> Option<usize> {
        let (skin, layout) = p.layout()?;
        let mut n = None;
        for (suffix, stride) in [
            ("position", 40),
            ("blend", skin),
            ("texcoord", migrate::width(layout)),
        ] {
            let name = format!("{stem}{suffix}");
            let res = self.get(&name)?;
            self.plain(res)?;
            if res.fields.len() != 3
                || res.value("type") != "buffer"
                || audit.resource_refs.get(&name) != Some(&1)
                || audit.bindings.get(&name) != Some(&1)
            {
                return None;
            }
            legacy::asset(self.dir, res, ".buf")?;
            let count = self.stream(&name, &[stride])?;
            if n.replace(count).is_some_and(|prior| prior != count) {
                return None;
            }
        }
        let ib = format!("{stem}head");
        if audit.resource_refs.get(&ib) != Some(&1) || audit.bindings.get(&ib) != Some(&1) {
            return None;
        }
        // Verify every triangle uses this component's streams and every
        // vertex is reachable. A maximum index alone cannot prove coverage.
        let mut budget = 32_000_000;
        self.complete_branch_with_budget(&ib, n?, &mut budget)?;
        n
    }

    fn countdown_draw(&self, p: &Profile, visible: &Section, stem: &str) -> Option<()> {
        let mut shape = format!(
            "hash={} match_first_index=0 run=commandlistskintexture if$active>0",
            p.ib
        );
        let mut binds = format!(" ib={stem}head");
        let mut seen = HashSet::new();
        for (_, slot, _) in visible
            .fields
            .iter()
            .filter(|(k, _, _)| k == "checktextureoverride")
        {
            let index = slot.strip_prefix("ps-t")?.parse::<u8>().ok()?;
            let texture = visible.value(slot);
            if index >= 128 || !seen.insert(index) || !texture.starts_with("resource") {
                return None;
            }
            let res = self.get(texture)?;
            self.plain(res)?;
            if legacy::asset(self.dir, res, ".dds")?.metadata().ok()?.len() == 0 {
                return None;
            }
            shape += &format!(" checktextureoverride={slot}");
            binds += &format!(" {slot}={texture}");
        }
        shape += &binds;
        shape += " drawindexed=auto endif";
        exact(self, visible, &shape)
    }

    pub(super) fn countdown_part(&self, p: &Profile, audit: &Audit) -> Option<(Edits, String)> {
        let &[(0, count), (split, tail)] = p.parts.as_slice() else {
            return None;
        };
        if count == 0 || count != split || tail == 0 || self.by_hash.get(p.ib)?.len() != 3 {
            return None;
        }
        let position = self.single(p.position)?;
        let requested = draw_count(position.value("draw"))?;
        let base = position
            .name
            .strip_prefix("textureoverride")?
            .strip_suffix("position")?;
        if base.is_empty()
            || !base.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || self.by_name.contains_key("commandlistskintexture")
            || !self.matched_skin(p, &[])
        {
            return None;
        }
        let prefix = format!("textureoverride{base}");
        let stem = format!("resource{base}");
        let skin = self.single(p.blend)?;
        let uv = self.single(p.uv)?;
        let limit = self.single(p.output)?;
        if skin.name != format!("{prefix}blend")
            || uv.name != format!("{prefix}texcoord")
            || limit.name != format!("{prefix}_40_{requested}_vertexlimitraise")
        {
            return None;
        }
        exact(
            self,
            position,
            &format!(
                "hash={} if$active>0 vb2={stem}blend vb0={stem}position handling=skip draw={requested},0 endif",
                p.position
            ),
        )?;
        exact(self, skin, &format!("hash={}", p.blend))?;
        exact(self, uv, &format!("hash={} vb1={stem}texcoord", p.uv))?;
        exact(self, limit, &format!("hash={}", p.output))?;
        let common = self.get(&format!("{prefix}ib"))?;
        let visible = self.get(&format!("{prefix}a"))?;
        let hidden = self.get(&format!("{prefix}b"))?;
        exact(
            self,
            common,
            &format!(
                "hash={} if$active>0 handling=skip drawindexed=auto endif",
                p.ib
            ),
        )?;
        exact(
            self,
            hidden,
            &format!(
                "hash={} match_first_index={split} run=commandlistskintexture ib=null",
                p.ib
            ),
        )?;
        self.countdown_draw(p, visible, &stem)?;
        self.countdown_source(p)?;
        let n = self.countdown_vertices(p, &stem, audit)?;
        // This two-part export counts a final triangle despite its null IB.
        if requested != n.checked_add(3)? {
            return None;
        }
        let mut edits = Vec::new();
        let nl = self.eol;
        let pos = self.raw(position, "vb0")?;
        let blend = self.raw(position, "vb2")?;
        let tex = self.raw(uv, "vb1")?;
        let pass = format!(
            "if $active > 0{nl}    handling = skip{nl}    if DRAW_TYPE == 2 || DRAW_TYPE == 4{nl}        vb1 = {tex}{nl}        vb2 = {blend}{nl}        checktextureoverride = ib{nl}    elif DRAW_TYPE == 1{nl}        vb0 = {pos}{nl}        vb2 = {blend}{nl}        draw = {n}, 0{nl}    endif{nl}endif{nl}"
        );
        let at = self.insertion(skin, "hash")?;
        edits.push((at..at, pass));
        let at = self.insertion(limit, "hash")?;
        edits.push((
            at..at,
            format!("override_vertex_count = {n}{nl}override_byte_stride = 40{nl}"),
        ));
        let at = self.insertion(visible, "ib")?;
        edits.push((at..at, format!("    handling = skip{nl}")));
        // The unconditional null and UV binds predate this change. Neither
        // may inherit the new conditional skip or acquire another draw.
        let at = self.insertion(hidden, "run")?;
        edits.push((
            at..at,
            format!("if $active > 0{nl}    handling = skip{nl}endif{nl}"),
        ));
        // Adjacent headers can start at the insertion point of the previous
        // section. Emit the new lines before the old header's comment prefix.
        self.retire(position, &mut edits)?;
        self.retire(common, &mut edits)?;

        let mut trial = self.data.to_vec();
        if !splice(&mut trial, edits.clone()) {
            return None;
        }
        let all = sections(&trial);
        let fixed = Model::new(self.dir, &trial, &all, self.staged);
        let verified = fixed.plan(p, false)?;
        if !verified.edits.is_empty()
            || verified.n != n
            || verified.high + 1 != n
            || verified.allocations != [(p.output.to_owned(), n, 40)]
            || !fixed.draws(p)?.complete
        {
            return None;
        }
        Some((
            edits,
            format!(
                "{} · draw {requested} → {n} vertices · reserved {n} on {} · preserved the visibility countdown and hidden part, removed a duplicate automatic draw",
                p.label, p.output
            ),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(dir: &Path) -> Result<String> {
        let mut text = r"[Constants]
global $active = 0
global persist $color = 0
[Present]
post $active = $active - 1
[KeyColor]
condition = $active > 0
key = VK_UP
type = cycle
$color = 0,1
[TextureOverrideBodyPosition]
hash = 246b93e2
vb2 = ResourceBodyBlend
vb0 = ResourceBodyPosition
handling = skip
draw = 4,0
$active = 3
[TextureOverrideBodyTexcoord]
hash = f60dbb9e
vb1 = ResourceBodyTexcoord
[TextureOverrideBodyBlend]
hash = 66948a0f
[TextureOverrideBody_40_4_VertexLimitRaise]
hash = da79199a
[TextureOverrideBodyIB]
hash = be5f4c7d
handling = skip
[TextureOverrideBodyHead]
hash = be5f4c7d
match_first_index = 0
ib = ResourceBodyHead
drawindexed = auto
[TextureOverrideHairPosition]
hash = 6c733c84
if $active > 0
    vb2 = ResourceHairBlend
    vb0 = ResourceHairPosition
    handling = skip
    draw = 7, 0
endif
[TextureOverrideHairTexcoord]
hash = c8810832
vb1 = ResourceHairTexcoord
[TextureOverrideHairBlend]
hash = a37c7537
[TextureOverrideHair_40_7_VertexLimitRaise]
hash = 5661afc3
[TextureOverrideHairIB]
hash = 69ad9d08
if $active > 0
    handling = skip
    drawindexed = auto
endif
[TextureOverrideHairA]
hash = 69ad9d08
match_first_index = 0
run = CommandListSkinTexture
if $active > 0
    checktextureoverride = ps-t3
    ib = ResourceHairHead
    ps-t3 = ResourceHairColor ; preserve
    drawindexed = auto
endif
[TextureOverrideHairB]
hash = 69ad9d08
match_first_index = 5253
run = CommandListSkinTexture
ib = null
[ResourceHairColor]
filename = hair.dds
"
        .to_owned();
        fs::write(dir.join("hair.dds"), b"DDS ")?;
        let indices = [0u32, 1, 2, 2, 3, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        for (stem, uv) in [("Body", 24), ("Hair", 28)] {
            for (field, stride) in [("Position", 40), ("Blend", 32), ("Texcoord", uv)] {
                let file = format!("{stem}{field}.buf").to_ascii_lowercase();
                fs::write(dir.join(&file), vec![0; 4 * stride])?;
                text += &format!(
                    "[Resource{stem}{field}]\ntype=Buffer\nstride={stride}\nfilename={file}\n"
                );
            }
            let file = format!("{stem}.ib").to_ascii_lowercase();
            fs::write(dir.join(&file), &indices)?;
            text += &format!(
                "[Resource{stem}Head]\ntype=Buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename={file}\n"
            );
        }
        Ok(text)
    }

    fn repair(dir: &Path, text: &str) -> Option<String> {
        let source = dir.join("config.ini");
        let mut audit = Audit::default();
        index_configs(&[(source.clone(), text.as_bytes().to_vec())], &mut audit);
        clean(&source, text.as_bytes(), &mut audit).map(|d| String::from_utf8(d).unwrap())
    }

    #[test]
    fn countdown_keeps_local_bindings_and_one_gated_draw() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        let source = fixture(&dir)?.replace('\n', "\r\n");
        let p = PROFILES.iter().find(|p| p.label == "Lucy Hair").unwrap();
        let fixed = repair(&dir, &source).unwrap();
        assert!(repair(&dir, &fixed).is_none());
        assert!(fixed.contains("ps-t3 = ResourceHairColor ; preserve\r\n"));
        assert!(
            fixed.starts_with(
                source
                    .split_once("[TextureOverrideHairPosition]")
                    .unwrap()
                    .0
            )
        );
        let all = sections(fixed.as_bytes());
        let model = Model::new(&dir, fixed.as_bytes(), &all, &[]);
        assert!(model.get("textureoverridehairposition").is_none());
        assert!(model.get("textureoverridehairib").is_none());
        let plan = model.plan(p, false).unwrap();
        assert_eq!((plan.n, plan.high, plan.edits.len()), (4, 3, 0));
        assert_eq!(plan.allocations, [("5661afc3".to_owned(), 4, 40)]);
        exact(
            &model,
            model.single(p.blend).unwrap(),
            "hash=a37c7537 if$active>0 handling=skip ifdraw_type==2||draw_type==4 \
            vb1=resourcehairtexcoord vb2=resourcehairblend checktextureoverride=ib \
            elifdraw_type==1 vb0=resourcehairposition vb2=resourcehairblend draw=4,0 endif endif",
        )
        .unwrap();
        exact(
            &model,
            model.single(p.uv).unwrap(),
            "hash=c8810832 vb1=resourcehairtexcoord",
        )
        .unwrap();
        exact(
            &model,
            model.get("textureoverridehaira").unwrap(),
            "hash=69ad9d08 match_first_index=0 run=commandlistskintexture if$active>0 \
            checktextureoverride=ps-t3 ib=resourcehairhead handling=skip \
            ps-t3=resourcehaircolor drawindexed=auto endif",
        )
        .unwrap();
        exact(
            &model,
            model.get("textureoverridehairb").unwrap(),
            "hash=69ad9d08 match_first_index=5253 run=commandlistskintexture \
            if$active>0 handling=skip endif ib=null",
        )
        .unwrap();
        Ok(())
    }

    #[test]
    fn countdown_accepts_a_previously_migrated_body_with_its_reset_intact() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        let mut source = fixture(&dir)?.into_bytes();
        let raw = sections(&source);
        let prior = Model::new(&dir, &source, &raw, &[]);
        let body = PROFILES.iter().find(|p| p.label == "Lucy Body").unwrap();
        let changes = prior.plan(body, false).unwrap().edits;
        assert!(splice(&mut source, changes));
        let converted = String::from_utf8(source)?;
        assert!(repair(&dir, &converted).is_some());
        let altered = converted.replace("$active = 3", "if $color == 1\n$active = 3\nendif");
        assert!(repair(&dir, &altered).is_none());
        Ok(())
    }

    #[test]
    fn countdown_never_rewrites_foreign_or_conditional_switches() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        let source = fixture(&dir)?;
        for bad in [
            source.replace("post $active = $active - 1", "post $active = 0"),
            source.replace(
                "global $active = 0",
                "global $active = 0\nglobal persist $active = 1",
            ),
            source.replace("$active = 3", "$active = 1"),
            source.replace("if $active > 0\n    handling", "if $active\n    handling"),
            source.replace("if $active > 0\n    vb2", "if $active >= 0\n    vb2"),
            source.replace("if $active > 0\n    check", "if $color == 1\n    check"),
            source.replace("ib = null", "ib = ResourceBodyHead"),
            source.replace("match_first_index = 5253", "match_first_index = 5256"),
            source.replace("draw = 7, 0", "draw = 3, 0"),
            source.replace(
                "ib = ResourceHairHead",
                "ib = ResourceHairHead\n    run = CommandListOther",
            ),
            source.replace("hash = 246b93e2", "hash = aaaaaaaa"),
            source.replace("hash = c8810832", "hash = 751e21a5"),
            source.replace("stride=28", "stride=24"),
            format!("{source}\n[Other]\n$active = 3\n"),
            format!("{source}\n[Other]\nvb0 = ResourceHairPosition\n"),
        ] {
            assert!(repair(&dir, &bad).is_none());
        }
        Ok(())
    }

    #[test]
    fn countdown_requires_complete_geometry() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        let source = fixture(&dir)?;
        for indices in [[0u32, 1, 4], [0u32, 1, 3], [0u32, 1, 2]] {
            let bytes = indices
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>();
            fs::write(dir.join("hair.ib"), bytes)?;
            assert!(repair(&dir, &source).is_none());
        }
        let source = fixture(&dir)?;
        fs::write(dir.join("hairblend.buf"), vec![0; 3 * 32])?;
        assert!(repair(&dir, &source).is_none());
        Ok(())
    }
}
