//! Some mergers reorder the conditions in different command lists and
//! number files by the source folder. The key value selects the arm, while
//! the suffix identifies its buffers. Neither is the arm's line number.
use super::*;

const SKIN_TEXTURE: &str = "commandlistskintexture";

fn selected<'a>(switch: &'a Switch, choice: &(String, u32)) -> Option<&'a Branch> {
    let i = switch.selectors.iter().position(|v| v == choice)?;
    switch.arms.get(i)
}

fn local_ib(arm: &Branch, inherited: bool) -> Option<&str> {
    let mut keys = arm.keys.as_slice();
    if let [first, rest @ ..] = keys
        && first == "run"
    {
        if arm.entry.value("run") != SKIN_TEXTURE {
            return None;
        }
        keys = rest;
    }
    if arm.keys.len() != arm.entry.fields.len()
        || inherited && keys != ["ib"]
        || !inherited && (keys != ["ib", "drawindexed"] || arm.entry.value("drawindexed") != "auto")
    {
        return None;
    }
    Some(arm.entry.one("ib")?.0)
}

impl Model<'_> {
    fn split_switch(&self, hook: &Section, field: &str) -> Option<Switch> {
        if hook.fields.iter().any(|(k, _, _)| match k.as_str() {
            "hash" | "run" => false,
            "match_first_index" | "match_index_count" => field != "ib",
            "$active" => field != "draw",
            _ => true,
        }) {
            return None;
        }
        let calls = hook
            .fields
            .iter()
            .filter(|f| f.0 == "run")
            .map(|f| f.1.as_str())
            .collect::<Vec<_>>();
        let command = match calls.as_slice() {
            [local] => *local,
            [SKIN_TEXTURE, local] if field == "ib" => *local,
            _ => return None,
        };
        let switch = self.switch(hook, field)?;
        // The general merge parser allows independent texture commands
        // outside the IB switch. Here every IB command must belong to a
        // specific arm, with no second draw or callback before the switch.
        if switch.tail_auto
            || field == "ib"
                && self.lines(self.get(command)?)?.len()
                    != 1 + switch.arms.iter().map(|a| 1 + a.keys.len()).sum::<usize>()
        {
            return None;
        }
        Some(switch)
    }

    pub(super) fn split_selectors(&self, p: &Profile) -> Option<Plan> {
        // Only the first part can draw. Every other original part must
        // explicitly bind null in every selector, without another draw.
        if p.parts.first()?.0 != 0
            || self.by_hash.contains_key(p.position)
            || self.by_name.contains_key(SKIN_TEXTURE)
        {
            return None;
        }
        let skin = self.split_switch(self.single(p.blend)?, "draw")?;
        if skin.arms.len() > 32 {
            return None;
        }
        let uv = self.split_switch(self.single(p.uv)?, "vb1")?;
        let limit = self.single(p.output)?;
        self.plain(limit)?;
        if limit.fields.iter().any(|(k, _, _)| {
            !matches!(
                k.as_str(),
                "hash" | "override_vertex_count" | "override_byte_stride"
            )
        }) {
            return None;
        }
        let [base, parts @ ..] = self.by_hash.get(p.ib)?.as_slice() else {
            return None;
        };
        if parts.len() != p.parts.len() {
            return None;
        }
        let common = self.split_switch(self.get(&self.all[*base].name)?, "handling")?;
        let mut active = None;
        let mut seen = HashSet::new();
        let mut irregular = uv.selectors != skin.selectors || common.selectors != skin.selectors;
        for &idx in parts {
            let hook = self.get(&self.all[idx].name)?;
            let first = self.part_matches(p, hook)?;
            let part = self.split_switch(hook, "ib")?;
            if !seen.insert(first) || part.arms.len() != skin.arms.len() {
                return None;
            }
            irregular |= part.selectors != skin.selectors;
            if first == 0 {
                active = Some(part);
            } else {
                for choice in &skin.selectors {
                    let hidden = selected(&part, choice)?;
                    if hidden.keys != ["ib"] || hidden.entry.value("ib") != "null" {
                        return None;
                    }
                }
            }
        }
        let active = active?;
        if [uv.arms.len(), common.arms.len()]
            .iter()
            .any(|&n| n != skin.arms.len())
        {
            return None;
        }
        let key = &skin.selectors.first()?.0;
        let values = skin
            .selectors
            .iter()
            .map(|(_, i)| *i)
            .collect::<HashSet<_>>();
        self.alternate_cycle(key, &values)?;
        if self.all.iter().flat_map(|s| &s.fields).any(|(k, _, _)| {
            k.strip_prefix("pre ")
                .or_else(|| k.strip_prefix("post "))
                .is_some_and(|v| v.trim() == key)
        }) {
            return None;
        }

        let inherited = skin.arms.first()?.keys == SKIN_ONLY;
        let mut edits = vec![];
        let mut notes = vec![];
        let mut used_slots = HashSet::new();
        let mut files = HashSet::new();
        let mut budget = 64_000_000;
        let mut n = 0;
        for (choice, arm) in skin.selectors.iter().zip(&skin.arms) {
            let guard = selected(&common, choice)?;
            let part = selected(&active, choice)?;
            let tex = selected(&uv, choice)?;
            let a = &arm.entry;
            if tex.keys != ["vb1"]
                || guard.entry.value("handling") != "skip"
                || guard.keys.len() != guard.entry.fields.len()
                || a.fields.len() != if inherited { 4 } else { 7 }
            {
                return None;
            }
            if inherited {
                if arm.keys != SKIN_ONLY
                    || guard.keys != ["handling", "drawindexed"]
                    || guard.entry.value("drawindexed") != "auto"
                {
                    return None;
                }
            } else if arm.keys != INDEXED_AND_SKIN
                || guard.keys != ["handling"]
                || a.value("vb1") != tex.entry.value("vb1")
                || a.value("checktextureoverride") != "ib"
            {
                return None;
            }

            let ib = local_ib(part, inherited)?;
            let position = a.value("vb0");
            let slot = numbered_slot(position)?;
            if !used_slots.insert(slot) {
                return None;
            }
            irregular |= !values.contains(&slot);
            // All four resources must agree on one private set of files.
            // Reject a copied declaration pointing into a different preset
            // even if its byte length happens to be identical.
            let folder = legacy::asset(self.dir, self.get(ib)?, ".ib")?;
            for (resource, ext) in [
                (position, ".buf"),
                (one_value(a, "vb2")?, ".buf"),
                (tex.entry.value("vb1"), ".buf"),
                (ib, ".ib"),
            ] {
                let file = legacy::asset(self.dir, self.get(resource)?, ext)?;
                if file.parent() != folder.parent() || !files.insert(file) {
                    return None;
                }
            }
            let size =
                self.complete_streams(p, a, &tex.entry, ib, &format!(".{slot}"), &mut budget)?;
            let requested = draw_count(a.value("draw"))?;
            if requested < size || requested > 2 * size || !inherited && requested != size {
                return None;
            }
            n = n.max(size);
            if inherited {
                if requested != size {
                    notes.push(format!("{key} = {} draw {requested} → {size}", choice.1));
                }
                self.comment(&guard.entry, "drawindexed", &mut edits)?;
                self.migrate_branch(arm, &tex.entry, size, &mut edits)?;
                if self
                    .variant_part(part, true, false, &mut edits)??
                    .checked_add(1)?
                    != size
                {
                    return None;
                }
            }
        }
        // This path is not a fallback for other failures of the ordinary
        // parallel planner. Require a changed order or sparse numbering and
        // a real overrun before rewriting any command.
        if !irregular || inherited && notes.is_empty() {
            return None;
        }
        let current = if limit.has("override_vertex_count") {
            numeric(limit.value("override_vertex_count"))?
        } else {
            0
        };
        let stride = if limit.has("override_byte_stride") {
            numeric(limit.value("override_byte_stride"))?
        } else {
            40
        };
        if !(40..=128).contains(&stride) {
            return None;
        }
        let mut add = String::new();
        if current < n {
            if !inherited {
                return None;
            }
            if limit.has("override_vertex_count") {
                edits.push((limit.one("override_vertex_count")?.1, n.to_string()));
            } else {
                add += &format!("override_vertex_count = {n}{}", self.eol);
            }
        }
        if !limit.has("override_byte_stride") {
            if !inherited {
                return None;
            }
            add += &format!("override_byte_stride = 40{}", self.eol);
        }
        if !add.is_empty() {
            let at = self.insertion(limit, "hash")?;
            edits.push((at..at, add));
        }
        if inherited {
            notes.push(format!(
                "matched {} presets by {key}, moved each draw after its index binding and reserved {} vertices",
                skin.arms.len(), current.max(n)
            ));
        }
        Some(Plan {
            edits,
            notes,
            allocations: vec![(p.output.to_owned(), current.max(n), stride)],
            rebuild: false,
            high: n.checked_sub(1)?,
            n,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXTRA: &str =
        "[CommandListTrim]\nif $style == 0 && $trim == 1\n this = ResourceContrast\nendif\n";
    const HIDDEN: &str = "[CommandListHidden]\nif $style == 0\n ib = null ; keep this hidden\nelse if $style == 1\n ib = null\nendif\n";

    fn profile() -> &'static Profile {
        PROFILES
            .iter()
            .find(|p| {
                p.position != "-"
                    && p.parts.len() == 2
                    && p.parts[0].0 == 0
                    && p.parts[1].0 > 0
                    && p.layout() == Some((32, "Chfh"))
            })
            .unwrap()
    }

    fn fixture(dir: &Path) -> Result<String> {
        let p = profile();
        let mut cfg = format!(
            "[Constants]\nglobal persist $style = 0\nglobal persist $trim = 0\nglobal $active\n\
             [KeyStyle]\nkey = K\ntype = cycle\ncondition = $active == 1\n$style = 0,1\n\
             [KeyTrim]\nkey = L\ntype = cycle\n$trim = 0,1\n\
             [TextureOverrideOutfitBlend]\nhash = {}\nrun = CommandListSkin\n$active = 1\n\
             [TextureOverrideOutfitTexcoord]\nhash = {}\nrun = CommandListUV\n\
             [TextureOverrideOutfitVertexLimitRaise]\nhash = {}\n\
             [TextureOverrideOutfitIB]\nhash = {}\nrun = CommandListGuard\n\
             [TextureOverrideOutfitA]\nhash = {}\nmatch_first_index = 0\nrun = CommandListSkinTexture\nrun = CommandListA\n\
             [TextureOverrideOutfitB]\nhash = {}\nmatch_first_index = {}\nrun = CommandListHidden\n",
            p.blend, p.uv, p.output, p.ib, p.ib, p.ib, p.parts[1].0
        );
        let mut skin = String::from("[CommandListSkin]\n");
        let mut uv = String::from("[CommandListUV]\n");
        let mut guard = String::from("[CommandListGuard]\n");
        let mut part = String::from("[CommandListA]\n");
        for (choice, slot, n) in [(0, 3, 3usize), (1, 8, 4)] {
            let folder = dir.join(format!("style{choice}"));
            fs::create_dir(&folder)?;
            let test = if choice == 0 { "if" } else { "else if" };
            uv += &format!("{test} $style == {choice}\n vb1 = ResourceOutfitTexcoord.{slot}\n");
            guard += &format!("{test} $style == {choice}\n handling = skip\n drawindexed = auto\n");
            for (role, width) in [("Position", 40), ("Blend", 32), ("Texcoord", 20)] {
                let file = format!("{}.buf", role.to_lowercase());
                fs::write(folder.join(&file), vec![0; n * width])?;
                cfg += &format!(
                    "[ResourceOutfit{role}.{slot}]\ntype = Buffer\nstride = {width}\nfilename = style{choice}/{file}\n"
                );
            }
            let indices = (0..n.next_multiple_of(3))
                .flat_map(|i| ((i % n) as u32).to_le_bytes())
                .collect::<Vec<_>>();
            fs::write(folder.join("part.ib"), indices)?;
            cfg += &format!(
                "[ResourceOutfitAIB.{slot}]\ntype = Buffer\nformat = DXGI_FORMAT_R32_UINT\nfilename = style{choice}/part.ib\n"
            );
        }
        for (choice, slot, requested) in [(1, 8, 6), (0, 3, 5)] {
            let test = if choice == 1 { "if" } else { "else if" };
            skin += &format!(
                "{test} $style == {choice}\n handling = skip\n vb2 = ResourceOutfitBlend.{slot}\n if DRAW_TYPE == 1\n  vb0 = ResourceOutfitPosition.{slot}\n  draw = {requested},0 ; preserve comment\n endif\n"
            );
            part += &format!(
                "{test} $style == {choice}\n run = CommandListSkinTexture\n ib = ResourceOutfitAIB.{slot}\n"
            );
        }
        cfg += &format!("{skin}endif\n{uv}endif\n{guard}endif\n{part}endif\n{HIDDEN}{EXTRA}");
        Ok(cfg)
    }

    fn plan(dir: &Path, cfg: &str) -> Option<Plan> {
        let all = sections(cfg.as_bytes());
        Model::new(dir, cfg.as_bytes(), &all, &[]).variants(profile())
    }

    #[test]
    fn resolves_each_arm_by_value_and_keeps_unrelated_selectors_and_hides() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().canonicalize()?;
        let cfg = fixture(&dir)?;
        let mut bytes = cfg.as_bytes().to_vec();
        let mut report = Report::default();
        apply(&dir.join("merged.ini"), &mut bytes, &mut report, &[], false);
        assert_eq!(report.draw_fixes, 1);
        assert_eq!(report.meshes.get(profile().output), Some(&(4, 40)));
        let text = std::str::from_utf8(&bytes)?;
        assert!(text.starts_with(cfg.split_once("[TextureOverride").unwrap().0));
        assert!(text.ends_with(&format!("{HIDDEN}{EXTRA}")));
        assert_eq!(text.matches("preserve comment").count(), 2);
        assert_eq!(
            text.lines()
                .filter(|l| l.trim() == "drawindexed = auto")
                .count(),
            2
        );
        let all = sections(&bytes);
        let model = Model::new(&dir, &bytes, &all, &[]);
        let skin = model
            .switch(model.single(profile().blend).unwrap(), "draw")
            .unwrap();
        for (choice, slot, count) in [(0, 3, 3), (1, 8, 4)] {
            let a = &selected(&skin, &("$style".into(), choice)).unwrap().entry;
            assert_eq!(draw_count(a.value("draw")), Some(count));
            assert_eq!(a.value("vb1"), format!("resourceoutfittexcoord.{slot}"));
            assert!(text.contains(&format!(
                "ib = ResourceOutfitAIB.{slot}\n drawindexed = auto"
            )));
        }
        let verified = plan(&dir, text).unwrap();
        assert_eq!((verified.n, verified.high), (4, 3));
        assert!(verified.edits.is_empty());
        let once = bytes.clone();
        apply(&dir.join("merged.ini"), &mut bytes, &mut report, &[], false);
        assert_eq!(once, bytes);
        assert_eq!(report.draw_fixes, 1);
        Ok(())
    }

    #[test]
    fn supports_partial_staleness_without_shrinking_a_larger_reserve() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().canonicalize()?;
        let cfg = fixture(&dir)?.replace("draw = 5,0", "draw = 3,0").replace(
            "[TextureOverrideOutfitIB]",
            "override_vertex_count = 21\noverride_byte_stride = 92\n[TextureOverrideOutfitIB]",
        );
        let job = plan(&dir, &cfg).unwrap();
        assert_eq!(job.allocations, vec![(profile().output.into(), 21, 92)]);
        let mut bytes = cfg.as_bytes().to_vec();
        assert!(splice(&mut bytes, job.edits));
        let txt = std::str::from_utf8(&bytes)?;
        assert!(txt.contains("override_vertex_count = 21\noverride_byte_stride = 92"));
        assert!(plan(&dir, txt).unwrap().edits.is_empty());
        assert!(plan(&dir, &cfg.replace("draw = 6,0", "draw = 4,0")).is_none());
        Ok(())
    }

    #[test]
    fn skips_the_entire_set_for_ambiguous_controls_or_buffers() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().canonicalize()?;
        let cfg = fixture(&dir)?;
        for bad in [
            cfg.replace("global persist $style = 0", "global persist $style = 2"),
            cfg.replace("$style = 0,1", "$style = 0,1,2"),
            cfg.replace("$style = 0,1", "$style = 0,0"),
            cfg.replace("else if $style == 1\n vb1", "else if $style == 0\n vb1"),
            cfg.replace("else if $style == 1\n vb1", "else if $trim == 1\n vb1"),
            cfg.replace(
                "else if $style == 1\n handling",
                "else if $style == 2\n handling",
            ),
            cfg.replace("draw = 6,0", "draw = 6,1"),
            cfg.replace("draw = 6,0", "draw = 3,0"),
            cfg.replace("draw = 6,0", "draw = 1000000,0"),
            cfg.replace("drawindexed = auto", "drawindexed = 3,0,0"),
            cfg.replace("ib = null ;", "ib = ResourceOutfitAIB.3 ;"),
            cfg.replace("ib = null ;", "ib = null\n drawindexed = auto ;"),
            cfg.replace(
                "run = CommandListSkinTexture\n ib",
                "run = CommandListCustom\n ib",
            ),
            cfg.replace(
                "vb1 = ResourceOutfitTexcoord.8",
                "vb1 = ResourceOutfitTexcoord.3",
            ),
            cfg.replace("ib = ResourceOutfitAIB.3", "ib = ResourceOutfitAIB.8"),
            cfg.replace(
                "ib = ResourceOutfitAIB.8",
                "ib = ResourceOutfitAIB.8\n drawindexed = auto",
            ),
            cfg.replace("style1/blend.buf", "style0/blend.buf"),
            cfg.replace("style1/position.buf", "style1/missing.buf"),
            cfg.replace("stride = 20", "stride = 16"),
            cfg.replace("if DRAW_TYPE == 1", "if DRAW_TYPE == 1\n $trim = 0"),
            cfg.replace(
                "[CommandListHidden]",
                "[CommandListHidden]\nchecktextureoverride = ps-t0",
            ),
            cfg.replace(
                "run = CommandListUV",
                "run = CommandListSkinTexture\nrun = CommandListUV",
            ),
            format!("{cfg}[Present]\npost $style = 2\n"),
            format!("{cfg}[CommandListSkinTexture]\ndrawindexed = auto\n"),
            format!("{cfg}[CommandListMore]\nrun = CommandListUV\n"),
            format!("{cfg}[CommandListOther]\nib = ResourceOutfitAIB.3\n"),
            format!("{cfg}[TextureOverridePeer]\nhash = {}\n", profile().ib),
        ] {
            assert_ne!(bad, cfg);
            assert!(plan(&dir, &bad).is_none());
        }
        for indices in [[0u32, 1, 3], [0, 1, 4], [0, 1, 2]] {
            fs::write(
                dir.join("style1/part.ib"),
                indices
                    .into_iter()
                    .flat_map(u32::to_le_bytes)
                    .collect::<Vec<_>>(),
            )?;
            assert!(plan(&dir, &cfg).is_none());
        }
        Ok(())
    }
}
