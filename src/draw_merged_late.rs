//! Some exports bind a single IB (or choose it by preset), then use a
//! separate color key before applying the maps. A draw in the common skip
//! runs too soon. Keep the two switches independent and draw exactly once
//! in the outer hook, after SetTextures.
use super::*;

const APPLY: &str = r"commandlist\zzmi\settextures";

fn field(line: &str) -> Option<(&str, &str)> {
    let (k, v) = line.split_once('=')?;
    Some((k.trim(), v.trim()))
}

impl Model<'_> {
    pub(super) fn complete_cycle(&self, key: &str, choices: &HashSet<u32>) -> Option<()> {
        let mut keys = self
            .all
            .iter()
            .filter(|s| s.name.starts_with("key") && s.has(key));
        let binding = keys.next()?;
        if keys.next().is_some() || binding.value("type") != "cycle" {
            return None;
        }
        let mut values = HashSet::new();
        for entry in binding.one(key)?.0.split(',') {
            if !values.insert(entry.trim().parse::<u32>().ok()?) {
                return None;
            }
        }
        (&values == choices).then_some(())
    }

    fn image_role<'a>(&self, line: &'a str) -> Option<&'a str> {
        let (k, v) = field(line)?;
        self.texture_role(k, v)
    }

    pub(super) fn texture_role<'a>(&self, k: &'a str, v: &str) -> Option<&'a str> {
        let slot = k.strip_prefix(r"resource\zzmi\")?;
        if !matches!(
            slot,
            "diffuse" | "normalmap" | "lightmap" | "materialmap" | "wenginefx" | "glowmap"
        ) {
            return None;
        }
        let target = v.strip_prefix("ref ")?.trim();
        if assets::reference(target)? != target {
            return None;
        }
        let image = self.get(target)?;
        self.plain(image)?;
        (image.fields.len() == 1 && assets::image(&legacy::asset(self.dir, image, ".dds")?))
            .then_some(slot)
    }

    // One exhaustive texture switch, with one assignment per choice,
    // followed by at most one fixed assignment per other slot. No nested
    // calls, writes to selectors, additional draws or shader side effects.
    fn color_tail(&self, lines: &[String]) -> Option<String> {
        let end = lines.iter().position(|v| v == "endif")?;
        let (branches, []) = lines[..end].as_chunks::<2>() else {
            return None;
        };
        if !(2..=32).contains(&branches.len()) {
            return None;
        }
        let mut name = String::new();
        let mut choices = HashSet::new();
        let mut role = None;
        for [condition, assignment] in branches {
            let tight = condition.replace([' ', '\t'], "");
            let (first, key, id) = selector(&tight)?;
            let slot = self.image_role(assignment)?;
            if first != choices.is_empty()
                || !choices.insert(id)
                || !name.is_empty() && key != name
                || role.replace(slot).is_some_and(|prior| prior != slot)
            {
                return None;
            }
            name = key.to_owned();
        }
        self.complete_cycle(&name, &choices)?;
        let mut roles = HashSet::from([role?]);
        for line in &lines[end + 1..] {
            if !roles.insert(self.image_role(line)?) {
                return None;
            }
        }
        Some(name)
    }

    pub(super) fn complete_streams(
        &self,
        p: &Profile,
        skin: &Section,
        uv: &Section,
        ib: &str,
        suffix: &str,
        budget: &mut usize,
    ) -> Option<usize> {
        let pos = skin.one("vb0")?.0;
        let stem = pos.strip_suffix(suffix)?.strip_suffix("position")?;
        let blend = one_value(skin, "vb2")?;
        let tex = uv.one("vb1")?.0;
        if skin.value("handling") != "skip"
            || blend != format!("{stem}blend{suffix}")
            || tex != format!("{stem}texcoord{suffix}")
            || ib != format!("{stem}aib{suffix}")
            || self
                .all
                .iter()
                .flat_map(|s| &s.fields)
                .filter(|(k, v, _)| k == "vb0" && v == pos)
                .count()
                != 1
        {
            return None;
        }
        for r in [pos, blend, tex] {
            let res = self.get(r)?;
            self.plain(res)?;
            if res.fields.len() != 3 || res.value("type") != "buffer" {
                return None;
            }
        }
        if numeric(self.get(tex)?.value("stride"))? != migrate::width(p.layout()?.1) {
            return None;
        }
        let n = self.count(p, pos, blend, tex)?;
        self.complete_branch_with_budget(ib, n, budget)?;
        Some(n)
    }

    pub(super) fn late_variants(&self, p: &Profile) -> Option<Plan> {
        // The global draw must cover only this one known high-detail part.
        // Another part, LOD alias, detector or alternate binding invalidates it.
        if p.parts.len() != 1 || p.parts[0].0 != 0 || self.by_hash.contains_key(p.position) {
            return None;
        }
        let [a, b] = self.by_hash.get(p.ib)?.as_slice() else {
            return None;
        };
        let common = self.get(&self.all[*a].name)?;
        let hook = self.get(&self.all[*b].name)?;
        self.plain(common)?;
        self.part_matches(p, hook)?;
        let inherited = common.has("drawindexed");
        if common.value("handling") != "skip"
            || common.fields.len() != 2 + usize::from(inherited)
            || inherited && common.value("drawindexed") != "auto"
            || inherited == hook.has("drawindexed")
        {
            return None;
        }
        let lines = self.lines(hook)?;
        let [hash, first, rest @ ..] = lines.as_slice() else {
            return None;
        };
        if field(hash)? != ("hash", p.ib) || field(first)? != ("match_first_index", "0") {
            return None;
        }
        let rest = if hook.has("match_index_count") {
            if field(rest.first()?)?.0 != "match_index_count" {
                return None;
            }
            &rest[1..]
        } else {
            rest
        };
        let rest = if inherited {
            rest
        } else {
            let (draw, rest) = rest.split_last()?;
            if field(draw)? != ("drawindexed", "auto") {
                return None;
            }
            rest
        };
        let [bind, maps @ .., apply] = rest else {
            return None;
        };
        if field(apply)? != ("run", APPLY) {
            return None;
        }
        let color = self.color_tail(maps)?;
        let hook_skin = self.single(p.blend)?;
        let hook_uv = self.single(p.uv)?;
        let limit = self.single(p.output)?;
        self.plain(limit)?;
        let current = numeric(limit.value("override_vertex_count"))?;
        let stride = numeric(limit.value("override_byte_stride"))?;
        if limit.fields.len() != 3
            || !(40..=128).contains(&stride)
            || [hook_skin, hook_uv].iter().any(|h| {
                h.has("match_first_index")
                    || h.has("match_index_count")
                    || h.has("match_last_index")
            })
        {
            return None;
        }
        let mut edits = vec![];
        let mut notes = vec![];
        let mut n = 0;
        let mut budget = 64_000_000;
        let mut all_stale = true;
        match field(bind)? {
            ("run", command) => {
                let skin = self.switch(hook_skin, "draw")?;
                let uv = self.switch(hook_uv, "vb1")?;
                let part = self.command_switch(command, "ib", true)?;
                let key = &skin.selectors[0].0;
                if skin.selectors != uv.selectors
                    || skin.selectors != part.selectors
                    || key == &color
                    || skin.arms.len() > 32
                    || self.lines(self.get(command)?)?.len() != skin.arms.len() * 2 + 1
                {
                    return None;
                }
                self.complete_cycle(key, &skin.selectors.iter().map(|(_, i)| *i).collect())?;
                for (i, arm) in skin.arms.iter().enumerate() {
                    let id = skin.selectors[i].1;
                    let a = &arm.entry;
                    let u = &uv.arms[i];
                    let index = &part.arms[i];
                    if u.keys != ["vb1"] || index.keys != ["ib"] {
                        return None;
                    }
                    let size = self.complete_streams(
                        p,
                        a,
                        &u.entry,
                        index.entry.value("ib"),
                        &format!(".{id}"),
                        &mut budget,
                    )?;
                    let requested = draw_count(a.value("draw"))?;
                    if size > current || requested != size && requested != current {
                        return None;
                    }
                    n = n.max(size);
                    if inherited {
                        if arm.keys != SKIN_ONLY {
                            return None;
                        }
                        self.migrate_branch(arm, &u.entry, size, &mut edits)?;
                        if requested != size {
                            notes.push(format!("{key} = {id} draw {requested} → {size}"));
                        } else {
                            all_stale = false;
                        }
                    } else if requested != size
                        || arm.keys != INDEXED_AND_SKIN
                        || a.value("vb1") != u.entry.value("vb1")
                        || a.value("checktextureoverride") != "ib"
                    {
                        return None;
                    }
                }
            }
            ("ib", ib) => {
                // After relocation the regular single-stream planner can
                // verify this shape directly, including the indexed bridge.
                if !inherited || hook_uv.fields.len() != 2 || hook_skin.has("run") {
                    return None;
                }
                self.plain(hook_uv)?;
                n = self.complete_streams(p, hook_skin, hook_uv, ib, "", &mut budget)?;
                let requested = draw_count(hook_skin.value("draw"))?;
                if requested != current || requested <= n {
                    return None;
                }
                self.bridge(p, hook_skin, hook_uv, &mut edits)?;
                edits.push((hook_skin.one("draw")?.1, format!("{n}, 0")));
                notes.push(format!("draw {requested} → {n} vertices"));
            }
            _ => return None,
        }
        let mut capacity = current;
        if inherited {
            // Require at least one proven overrun. Preserve deliberately
            // larger reserves unless every draw repeated the same stale size.
            if notes.is_empty() {
                return None;
            }
            if all_stale && n < current {
                edits.push((limit.one("override_vertex_count")?.1, n.to_string()));
                capacity = n;
                notes.push(format!("reserved {n} vertices for the largest draw"));
            }
            self.comment(common, "drawindexed", &mut edits)?;
            let (_, _, last) = hook.fields.last()?;
            let at = last.end + self.data[last.end..].iter().position(|b| *b == 10)? + 1;
            edits.push((at..at, format!("drawindexed = auto{}", self.eol)));
            notes.push(format!("bound skin and UV streams separately and moved one automatic draw after the {color} texture switch"));
        }
        Some(Plan {
            edits,
            notes,
            allocations: vec![(p.output.to_owned(), capacity, stride)],
            rebuild: false,
            high: n.checked_sub(1)?,
            n,
        })
    }
}
