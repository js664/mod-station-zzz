//! Some merged add-ons package the body but omit every hair buffer from
//! the base outfit. Recover the game's own hair only if a verified sibling
//! proves the exact selector and branch folders. Never mix donor meshes.
use super::*;

fn companion(model: &Model<'_>, owner: &str, skin: &Switch) -> Option<Vec<PathBuf>> {
    PROFILES
        .iter()
        .filter(|q| {
            q.label.split_once(' ').is_some_and(|(agent, part)| {
                agent == owner && matches!(part, "Body" | "Legs" | "Torso")
            })
        })
        .find_map(|q| {
            let hook = model.single(q.position).or_else(|| model.single(q.blend))?;
            let sibling = model.switch(hook, "draw")?;
            if sibling.selectors != skin.selectors || model.variants(q)?.n == 0 {
                return None;
            }
            let mut dirs = vec![];
            for arm in sibling.arms {
                let res = model.get(arm.entry.value("vb0"))?;
                let dir = legacy::asset(model.dir, res, ".buf")?.parent()?.to_owned();
                if dir == model.dir || dirs.contains(&dir) {
                    return None;
                }
                dirs.push(dir);
            }
            Some(dirs)
        })
}

struct Absent<'a, 'b> {
    model: &'a Model<'b>,
    audit: &'a Audit,
    edits: Edits,
}

impl Absent<'_, '_> {
    fn stream(&mut self, resource: &str, stem: &str, dir: &Path, stride: usize) -> Option<()> {
        let res = self.model.get(resource)?;
        self.model.plain(res)?;
        if res.fields.len() != 3
            || res.value("type") != "buffer"
            || !self.model.missing(res, self.audit)
            || self.audit.resource_refs.get(resource) != Some(&1)
            || self.audit.bindings.get(resource) != Some(&1)
        {
            return None;
        }
        let file = Path::new(res.value("filename").trim_matches('"'));
        if self.model.dir.join(file.parent()?).canonicalize().ok()? != dir {
            return None;
        }
        let expected = if stride == 0 {
            if !matches!(
                res.value("format").trim_start_matches("dxgi_format_"),
                "r16_uint" | "r32_uint"
            ) {
                return None;
            }
            format!("{stem}.ib")
        } else {
            if numeric(res.value("stride"))? != stride {
                return None;
            }
            format!("{stem}.buf")
        };
        if file.file_name()?.to_str()? != expected {
            return None;
        }
        self.model.retire(res, &mut self.edits)
    }

    fn remove_geometry(&mut self, hook: &Section) -> Option<()> {
        let mut runs = hook
            .fields
            .iter()
            .filter(|(k, v, _)| k == "run" && v != "commandlistskintexture");
        let run = runs.next()?;
        if runs.next().is_some() || self.model.callers(&run.1).len() != 1 {
            return None;
        }
        let command = self.model.get(&run.1)?;
        self.model.retire(command, &mut self.edits)?;
        // Keep the author's key activation marker or texture listener.
        // Only the run line that reached the absent mesh is disabled.
        if hook.has("$active")
            || hook
                .fields
                .iter()
                .any(|(k, v, _)| k == "run" && v == "commandlistskintexture")
        {
            let local = Section {
                fields: vec![run.clone()],
                ..Default::default()
            };
            self.model.comment(&local, "run", &mut self.edits)
        } else {
            self.model.retire(hook, &mut self.edits)
        }
    }
}

pub(super) fn repair(model: &Model<'_>, p: &Profile, audit: &Audit) -> Option<(Edits, String)> {
    let (owner, "Hair") = p.label.split_once(' ')? else {
        return None;
    };
    if model.by_hash.contains_key(p.blend)
        || model.by_name.contains_key("commandlistskintexture")
        || model.by_hash.get(p.ib)?.len() != p.parts.len() + 1
        || p.parts.is_empty()
        || p.parts.len() > 26
    {
        return None;
    }
    let stem = format!("{}hair", owner.to_ascii_lowercase());
    let prefix = format!("textureoverride{stem}");
    let hook = model.single(p.position)?;
    let uv = model.single(p.uv)?;
    let limit = model.single(p.output)?;
    let common = model.get(&format!("{prefix}ib"))?;
    model.plain(limit)?;
    if hook.name != format!("{prefix}position")
        || hook.fields.len() != 2 + usize::from(hook.value("$active") == "1")
        || uv.name != format!("{prefix}texcoord")
        || uv.fields.len() != 2
        || limit.name != format!("{prefix}vertexlimitraise")
        || limit.fields.len() != 1
        || common.value("hash") != p.ib
        || common.fields.len() != 2
    {
        return None;
    }
    let skin = model.switch(hook, "draw")?;
    let coords = model.switch(uv, "vb1")?;
    let skip = model.switch(common, "handling")?;
    if skin.selectors != coords.selectors
        || skin.selectors != skip.selectors
        || !model.missing(model.get(skin.arms.first()?.entry.value("vb0"))?, audit)
    {
        return None;
    }
    let dirs = companion(model, owner, &skin)?;
    let (stride, fmt) = p.layout()?;
    let mut plan = Absent {
        model,
        audit,
        edits: vec![],
    };
    for (i, (selector, id)) in skin.selectors.iter().enumerate() {
        let arm = &skin.arms[i];
        let tex = &coords.arms[i];
        let guard = &skip.arms[i];
        if arm.keys != ["handling", "vb0", "vb2", "draw"]
            || arm.entry.value("handling") != "skip"
            || !(1..=2_000_000).contains(&draw_count(arm.entry.value("draw"))?)
            || tex.keys != ["vb1"]
            || guard.keys != ["handling", "drawindexed"]
            || guard.entry.value("handling") != "skip"
            || guard.entry.value("drawindexed") != "auto"
            || !model.all.iter().any(|s| {
                s.name.starts_with("key")
                    && s.value("type") == "cycle"
                    && s.value(selector)
                        .split(',')
                        .any(|v| v.trim().parse::<u32>() == Ok(*id))
            })
        {
            return None;
        }
        for (res, role, width) in [
            (arm.entry.value("vb0"), "position", 40),
            (arm.entry.value("vb2"), "blend", stride),
            (tex.entry.value("vb1"), "texcoord", migrate::width(fmt)),
        ] {
            if res != format!("resource{stem}{role}.{id}") {
                return None;
            }
            plan.stream(res, &format!("{stem}{role}"), &dirs[i], width)?;
        }
    }
    for (part_index, &(first, _)) in p.parts.iter().enumerate() {
        let letter = (b'a' + part_index as u8) as char;
        let hook = model.get(&format!("{prefix}{letter}"))?;
        if hook.value("hash") != p.ib
            || model.part_matches(p, hook)? != first
            || hook.fields.iter().any(|(key, _, _)| key.starts_with('$'))
        {
            return None;
        }
        let part = model.switch(hook, "ib")?;
        if part.selectors != skin.selectors || part.tail_auto {
            return None;
        }
        for (i, arm) in part.arms.iter().enumerate() {
            let id = skin.selectors[i].1;
            let name = arm.entry.value("ib");
            if name != format!("resource{stem}{letter}ib.{id}")
                || arm.entry.value("run") != "commandlistskintexture"
                || arm.entry.value("drawindexed") != "auto"
            {
                return None;
            }
            if arm.keys == ["run", "ib", "ps-t4", "drawindexed"] {
                let map = arm.entry.value("ps-t4");
                if map != format!("resource{stem}anormalmap.{id}")
                    || !model.missing(model.get(map)?, audit)
                {
                    return None;
                }
            } else if arm.keys != ["run", "ib", "drawindexed"] {
                return None;
            }
            plan.stream(name, &format!("{stem}{letter}"), &dirs[i], 0)?;
        }
        plan.remove_geometry(hook)?;
    }
    for s in [hook, uv, common] {
        plan.remove_geometry(s)?;
    }
    model.retire(limit, &mut plan.edits)?;
    Some((
        plan.edits,
        format!(
            "{owner} · restored the game's original hair for {} presets because all custom hair buffers are missing",
            skin.arms.len()
        ),
    ))
}
