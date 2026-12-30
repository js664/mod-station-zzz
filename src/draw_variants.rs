//! Merged exports use a parallel switch for skin, UVs and each indexed part.
//! Keep the switch, its keys, texture commands and comments. Never borrow a
//! count from a different branch, even if the preset names look identical.
use super::migrate::{ChangeSet, Revision};
use super::*;

#[path = "draw_alternate.rs"]
mod alternate;
#[path = "draw_merged_guarded.rs"]
mod guarded;
#[path = "draw_merged.rs"]
mod inline;
#[path = "draw_merged_late.rs"]
mod late;
#[path = "draw_menu.rs"]
mod menu;
#[path = "draw_merged_missing.rs"]
mod missing;
#[path = "draw_split_selectors.rs"]
mod split_selectors;

#[cfg(test)]
#[path = "draw_merged_tests.rs"]
pub(super) mod tests;

pub(super) struct Branch {
    pub(super) at: Range<usize>,
    pub(super) keys: Vec<String>,
    pub(super) entry: Section,
}
pub(super) struct Switch {
    pub(super) selectors: Vec<(String, u32)>,
    pub(super) arms: Vec<Branch>,
    pub(super) tail_auto: bool,
}

pub(super) const SKIN_ONLY: [&str; 6] = ["handling", "vb2", "skin", "vb0", "draw", "end"];
pub(super) const INDEXED_AND_SKIN: [&str; 10] = [
    "handling",
    "indexed",
    "vb1",
    "vb2",
    "checktextureoverride",
    "skin",
    "vb0",
    "vb2",
    "draw",
    "end",
];

pub(super) fn selector(tight: &str) -> Option<(bool, &str, u32)> {
    let first = tight.starts_with("if$");
    if !first && !tight.starts_with("elseif$") && !tight.starts_with("elif$") {
        return None;
    }
    let (name, val) = tight[tight.find('$')?..].split_once("==")?;
    if !name[1..]
        .bytes()
        .all(|v| v.is_ascii_alphanumeric() || v == b'_')
        || name.len() < 2
    {
        return None;
    }
    Some((first, name, val.parse::<u32>().ok()?))
}

fn texture_slot(value: &str) -> bool {
    value
        .strip_prefix("ps-t")
        .is_some_and(|s| s.parse::<u8>().is_ok_and(|n| n < 128))
}

fn numbered_slot(resource: &str) -> Option<u32> {
    resource.rsplit_once('.')?.1.parse().ok()
}

impl Model<'_> {
    // Some mergers place independent color switches between the IB switch
    // and a shared automatic draw. Leave all those lines intact and only
    // accept a flat, balanced sequence of texture assignments.
    fn after_binding(&self, lines: &[String], primary: &str) -> Option<bool> {
        let mut group = None;
        for (i, line) in lines.iter().enumerate() {
            let tight = line.replace([' ', '\t'], "");
            if tight == "drawindexed=auto" {
                return (group.is_none() && i + 1 == lines.len()).then_some(true);
            }
            if tight == "endif" {
                group.take()?;
                continue;
            }
            if let Some((first, name, _)) = selector(&tight) {
                if name == primary
                    || first != group.is_none()
                    || group.as_deref().is_some_and(|key| key != name)
                {
                    return None;
                }
                group = Some(name.to_owned());
                continue;
            }
            let (key, value) = line.split_once('=')?;
            if key.trim() == "checktextureoverride" && texture_slot(value.trim()) {
                continue;
            }
            if !texture_slot(key.trim()) || !value.trim().starts_with("resource") {
                return None;
            }
            self.get(value.trim())?;
        }
        group.is_none().then_some(false)
    }

    pub(super) fn switch(&self, hook: &Section, field: &str) -> Option<Switch> {
        self.plain(hook)?;
        if hook.fields.iter().any(|(k, v, _)| match k.as_str() {
            "hash" | "run" | "match_priority" | "match_first_index" | "match_index_count" => false,
            "drawindexed" => field != "ib" || v != "auto",
            key if key
                .strip_prefix("$active")
                .is_some_and(|n| n.bytes().all(|c| c.is_ascii_digit())) =>
            {
                v != "1"
            }
            _ => true,
        }) {
            return None;
        }
        let mut calls = hook
            .fields
            .iter()
            .filter(|(k, v, _)| {
                k == "run"
                    && v != "commandlistskintexture"
                    && !(field == "ib" && super::jane_split::maps(self, hook, v))
            });
        let (_, command, call) = calls.next()?;
        let tail_auto = hook.has("drawindexed");
        if calls.next().is_some() || tail_auto && hook.one("drawindexed")?.1.start <= call.end {
            return None;
        }
        self.command_switch(command, field, tail_auto)
    }

    fn command_switch(&self, command: &str, field: &str, caller_auto: bool) -> Option<Switch> {
        if !command.starts_with("commandlist")
            || command.contains('\\')
            || self.callers(command).len() != 1
        {
            return None;
        }
        let s = self.get(command)?;
        if !field.is_empty() && !s.has(field) {
            return None;
        }
        let mut start = s.start;
        let mut arms = Vec::<Branch>::new();
        let mut selectors = Vec::new();
        let mut nested = false;
        let mut closed = false;
        let mut tail = vec![];
        for (i, line) in self.text(s)?.split_inclusive('\n').enumerate() {
            let at = start;
            start += line.len();
            let clean = line.split(';').next()?.trim().to_ascii_lowercase();
            if i == 0 || clean.is_empty() {
                continue;
            }
            if closed {
                if field != "ib" {
                    return None;
                }
                tail.push(clean);
                continue;
            }
            if field == "ib"
                && arms.is_empty()
                && clean.split_once('=').is_some_and(|(k, v)| {
                    k.trim() == "checktextureoverride" && texture_slot(v.trim())
                })
            {
                continue;
            }
            let tight = clean.replace([' ', '\t'], "");
            if tight == "endif" && !nested {
                arms.last_mut()?.at.end = at;
                closed = true;
                continue;
            }
            if let Some((first, name, index)) = selector(&tight) {
                if nested || arms.is_empty() != first || arms.len() >= 128 {
                    return None;
                }
                if selectors.iter().any(|(key, n)| key != name || *n == index) {
                    return None;
                }
                selectors.push((name.to_owned(), index));
                if let Some(last) = arms.last_mut() {
                    last.at.end = at;
                }
                arms.push(Branch {
                    at: start..start,
                    keys: vec![],
                    entry: Section {
                        start,
                        ..Default::default()
                    },
                });
                continue;
            }
            let arm = arms.last_mut()?;
            if !nested && tight == "ifdraw_type==2||draw_type==4" {
                nested = true;
                arm.keys.push("indexed".into());
            } else if !nested && tight == "ifdraw_type==1" {
                nested = true;
                arm.keys.push("skin".into());
            } else if nested && tight == "elifdraw_type==1" {
                arm.keys.push("skin".into());
            } else if nested && tight == "endif" {
                nested = false;
                arm.keys.push("end".into());
            } else {
                let (key, _) = clean.split_once('=')?;
                arm.keys.push(key.trim().to_owned());
            }
        }
        if nested || !closed || !(2..=128).contains(&arms.len()) {
            return None;
        }
        let mut tail_auto = self.after_binding(&tail, &selectors[0].0)?;
        if caller_auto {
            if tail_auto {
                return None;
            }
            tail_auto = true;
        }
        if !tail_auto && !tail.is_empty() {
            return None;
        }
        for arm in &mut arms {
            arm.entry.fields.extend(
                s.fields
                    .iter()
                    .filter(|(k, _, r)| {
                        arm.at.contains(&r.start)
                            && !k.starts_with("if ")
                            && !k.starts_with("elif ")
                    })
                    .cloned(),
            );
            if field.is_empty() {
                if !arm.keys.is_empty() || !arm.entry.fields.is_empty() {
                    return None;
                }
            } else if (arm.at.is_empty() || arm.entry.fields.is_empty())
                && !(matches!(field, "draw" | "vb1")
                    && arm.keys.is_empty()
                    && arm.entry.fields.is_empty())
            {
                return None;
            }
        }
        Some(Switch {
            selectors,
            arms,
            tail_auto,
        })
    }

    pub(super) fn migrate_branch(
        &self,
        arm: &Branch,
        uv: &Section,
        n: usize,
        edits: &mut Edits,
    ) -> Option<()> {
        let text = std::str::from_utf8(&self.data[arm.at.clone()]).ok()?;
        let pre = text
            .lines()
            .find(|l| !l.trim().is_empty() && !l.trim_start().starts_with(';'))?;
        let pad = &pre[..pre.len() - pre.trim_start().len()];
        let nl = self.eol;
        let mut buf = String::new();
        for comment in text.lines().filter_map(|s| s.split_once(';').map(|x| x.1)) {
            buf += &format!("{pad};{comment}{nl}");
        }
        let pos = self.raw(&arm.entry, "vb0")?;
        let skin = self.raw(&arm.entry, "vb2")?;
        let tex = self.raw(uv, "vb1")?;
        buf += &format!(
            "{pad}handling = skip{nl}{pad}if DRAW_TYPE == 2 || DRAW_TYPE == 4{nl}{pad}    vb1 = {tex}{nl}{pad}    vb2 = {skin}{nl}{pad}    checktextureoverride = ib{nl}{pad}elif DRAW_TYPE == 1{nl}{pad}    vb0 = {pos}{nl}{pad}    vb2 = {skin}{nl}{pad}    draw = {n}, 0{nl}{pad}endif{nl}"
        );
        if arm.entry.has("$active") {
            buf += &format!("{pad}$active = 1{nl}");
        }
        edits.push((arm.at.clone(), buf));
        Some(())
    }
    fn variant_part(
        &self,
        arm: &Branch,
        auto: bool,
        tail_auto: bool,
        edits: &mut Edits,
    ) -> Option<Option<usize>> {
        let part = &arm.entry;
        if arm.keys.len() != part.fields.len()
            || part.fields.iter().any(|(k, v, _)| match k.as_str() {
                "ib" | "drawindexed" => false,
                "run" => {
                    v != "commandlistskintexture"
                        && v != r"commandlist\zzmi\settextures"
                        && !self.scoped_normal_call(v)
                }
                _ => !k.starts_with(r"resource\zzmi\") && !k.starts_with("ps-t"),
            })
        {
            return None;
        }
        if tail_auto && (auto || part.has("drawindexed") || skip_null(part)) {
            return None;
        }
        if skip_null(part) {
            return Some(None);
        }
        let resource = part.value("ib");
        if !resource.starts_with("resource") {
            return None;
        }
        let ib = self.get(resource)?;
        if auto || tail_auto {
            if part.has("drawindexed") {
                return None;
            }
            let mut draw = Section::default();
            draw.fields
                .push(("drawindexed".into(), "auto".into(), 0..0));
            let high = mesh::max_index(self.dir, ib, &draw)?;
            if tail_auto {
                return Some(Some(high));
            }
            let off = part.one("ib")?.1.start;
            let start = self.data[..off].iter().rposition(|b| *b == 10)? + 1;
            let line = std::str::from_utf8(&self.data[start..off]).ok()?;
            let pad = &line[..line.len() - line.trim_start().len()];
            let at = arm.at.end;
            edits.push((at..at, format!("{pad}drawindexed = auto{}", self.eol)));
            Some(Some(high))
        } else {
            let off = part.one("ib")?.1.start;
            if part
                .fields
                .iter()
                .any(|(k, _, r)| k == "drawindexed" && r.start < off)
            {
                return None;
            }
            Some(Some(mesh::max_index(self.dir, ib, part)?))
        }
    }

    pub(super) fn variants(&self, p: &Profile) -> Option<Plan> {
        self.variant_plan(p, None, &mut ChangeSet::default())
            .or_else(|| self.inline_variants(p))
            .or_else(|| self.parallel_variants(p))
            .or_else(|| self.late_variants(p))
            .or_else(|| self.alternative_part(p))
            .or_else(|| self.guarded_position(p))
            .or_else(|| self.split_selectors(p))
    }

    pub(super) fn missing_merged(&self, p: &Profile, audit: &Audit) -> Option<(Edits, String)> {
        missing::repair(self, p, audit)
    }

    // A legacy merger has one set of hook IDs but several independent
    // streams. Build all byte conversions and hook edits in one transaction.
    // A failed branch must not leave the others pointing at the new layout.
    pub(super) fn migrate_variants(&self, rev: &Revision) -> Option<ChangeSet> {
        let old = &rev.then;
        let new = rev.now;
        if rev.split != "same" || old.parts.len() != new.parts.len() {
            return None;
        }
        // Early mergers emitted Position without a Blend hook. Only the
        // exact historical UV ID *and* its old physical layout independently
        // identify this skeleton. Both disappear on commit.
        if !rev.joints.is_empty()
            && (old.uv == new.uv
                || old.blend == new.blend
                || rev.from == rev.to
                || migrate::width(rev.from) == migrate::width(rev.to)
                || !self.by_hash.contains_key(old.uv)
                || !self.by_hash.contains_key(old.position)
                || new.skin_stride() != 32
                || old.parts.len() != 1)
        {
            return None;
        }
        let mut job = ChangeSet::default();
        let mut changed = false;
        for (src, dst) in [
            (old.uv, new.uv),
            (old.position, new.position),
            (old.blend, new.blend),
            (old.ib, new.ib),
            (old.output, new.output),
        ] {
            if src == dst {
                continue;
            }
            if self.by_hash.contains_key(dst) {
                return None;
            }
            if self.by_hash.contains_key(src) {
                changed = true
            }
        }
        if !changed {
            return None;
        }
        let plan = self
            .variant_plan(old, Some(rev), &mut job)
            .or_else(|| self.alternative_plan(old, Some(rev)))?;
        job.lines.extend(plan.edits);
        job.notes.extend(plan.notes);
        (!job.lines.is_empty()).then_some(job)
    }

    fn convert_merged_skin(
        &self,
        rev: &Revision,
        arm: &Section,
        tex: &str,
        n: usize,
        job: &mut ChangeSet,
    ) -> Option<()> {
        let blend = arm.value("vb2");
        let skin = self.get(blend)?;
        let uv = self.get(tex)?;
        if numeric(uv.value("stride"))? != migrate::width(rev.from) {
            return None;
        }
        for res in [skin, uv] {
            self.plain(res)?;
            if res.fields.len() != 3 || res.value("type") != "buffer" {
                return None;
            }
            let path = local(self.dir, res)?;
            let file = path.file_name()?.to_str()?.to_ascii_lowercase();
            if file.starts_with("modstation-")
                || file.starts_with("switchboard-")
                || self
                    .all
                    .iter()
                    .flat_map(|x| &x.fields)
                    .filter(|(_, v, _)| *v == res.name)
                    .count()
                    != 1
            {
                return None;
            }
        }
        let mut bytes = fs::read(local(self.dir, skin)?).ok()?;
        if bytes.len() != n * 32 {
            return None;
        }
        let changed = migrate::remap(&mut bytes, &rev.joints)?;
        if changed > 0 {
            self.revised_stream(skin, arm, "vb2", 32, bytes, job)?;
            job.notes.push(format!(
                "remapped {changed} weighted joint references in a private blend buffer"
            ));
        }
        Some(())
    }

    fn variant_plan(
        &self,
        p: &Profile,
        rev: Option<&Revision>,
        job: &mut ChangeSet,
    ) -> Option<Plan> {
        let target = rev.map_or(p, |r| r.now);
        let orig = self.single(p.position).filter(|s| s.has("run"));
        let old = orig.is_some();
        let hook = orig.or_else(|| self.single(p.blend))?;
        if !old && self.by_hash.contains_key(p.position) {
            return None;
        }
        let skin = self.switch(hook, "draw")?;
        if hook.has("match_first_index") || hook.has("match_index_count") {
            return None;
        }
        let uv_hook = self.single(p.uv)?;
        if uv_hook.has("match_first_index") || uv_hook.has("match_index_count") {
            return None;
        }
        let uv = self.switch(uv_hook, "vb1")?;
        if uv.selectors != skin.selectors {
            return None;
        }
        let limit = self.single(p.output)?;
        self.plain(limit)?;
        if limit.fields.iter().any(|f| {
            !matches!(
                f.0.as_str(),
                "hash" | "override_vertex_count" | "override_byte_stride" | "match_priority"
            )
        }) {
            return None;
        }
        let mut common = None;
        let mut static_skip = false;
        let mut static_auto = None;
        let mut parts = vec![];
        let mut seen = HashSet::new();
        let mut edits = vec![];
        let mut notes = vec![];
        if let Some(rev) = rev {
            let mut ids = vec![(uv_hook, rev.now.uv), (limit, rev.now.output)];
            if !old {
                ids.push((hook, rev.now.blend));
            }
            for (s, id) in ids {
                if s.value("hash") != id {
                    edits.push((s.one("hash")?.1, id.to_owned()));
                    notes.push(format!("{} → {id}", s.value("hash")));
                }
            }
            if p.ib != target.ib {
                notes.push(format!("{} → {}", p.ib, target.ib));
            }
        }
        for &idx in self.by_hash.get(p.ib)? {
            let s = self.get(&self.all[idx].name)?;
            if p.ib != target.ib {
                edits.push((s.one("hash")?.1, target.ib.to_owned()));
            }
            if s.has("match_first_index") {
                let first = self.part_matches(p, s)?;
                if !seen.insert(first) {
                    return None;
                }
                let i = p.parts.iter().position(|(start, _)| *start == first)?;
                let (next, count) = *target.parts.get(i)?;
                if next != first {
                    edits.push((s.one("match_first_index")?.1, next.to_string()));
                    notes.push(format!("first index {first} → {next}"));
                }
                if s.has("match_index_count") && count != p.parts[i].1 {
                    if count == 0 {
                        return None;
                    }
                    edits.push((s.one("match_index_count")?.1, count.to_string()));
                    notes.push(format!("index count {} → {count}", p.parts[i].1));
                }
                let part = self.switch(s, "ib")?;
                if part.selectors != skin.selectors {
                    return None;
                }
                parts.push(part);
            } else {
                if static_skip || common.is_some() || s.has("match_index_count") {
                    return None;
                }
                if s.fields.len() == 2 && s.value("handling") == "skip" {
                    self.plain(s)?;
                    static_skip = true;
                } else if old
                    && s.fields.len() == 3
                    && s.value("handling") == "skip"
                    && s.value("drawindexed") == "auto"
                {
                    if !parts.is_empty()
                        || self.by_hash.contains_key(p.blend)
                        || rev.is_some_and(|r| r.from != r.to || !r.joints.is_empty())
                    {
                        return None;
                    }
                    self.plain(s)?;
                    static_skip = true;
                    static_auto = Some(s);
                } else {
                    common = Some(self.switch(s, "handling")?);
                }
            }
        }
        if seen.len() != p.parts.len()
            || !static_skip && common.as_ref()?.selectors != skin.selectors
        {
            return None;
        }
        if let Some(draw) = static_auto {
            self.guarded_presets(target, &skin, &uv, &parts)?;
            self.comment(draw, "drawindexed", &mut edits)?;
        }
        let mut n = 0;
        let mut high = 0;
        let mut relocated = 0;
        let mut duplicate = 0;
        let mut bridged = 0;
        let mut conversion_budget = 512_000_000usize;
        let mut bound_slots = HashSet::new();
        let mut hidden = false;
        for (i, arm) in skin.arms.iter().enumerate() {
            let (selector, index) = &skin.selectors[i];
            // Some merger scripts permute the resource numbers. Match every
            // stream to the same slot, and require a one-to-one permutation.
            let slot = numbered_slot(arm.entry.value("vb0"));
            if let Some(slot) = slot
                && (!bound_slots.insert(slot) || !skin.selectors.iter().any(|(_, id)| *id == slot))
            {
                return None;
            }
            let auto = if static_auto.is_some() {
                relocated += 1;
                true
            } else if let Some(base) = &common {
                let guard = &base.arms[i];
                let auto = guard.entry.value("drawindexed") == "auto";
                if guard.entry.value("handling") != "skip"
                    || guard.keys.len() != 1 + usize::from(auto)
                {
                    return None;
                }
                if auto {
                    self.comment(&guard.entry, "drawindexed", &mut edits)?;
                    let mut local = parts
                        .iter()
                        .map(|part| &part.arms[i])
                        .filter(|arm| !skip_null(&arm.entry));
                    if local.clone().any(|arm| arm.entry.has("drawindexed")) {
                        // Some patched exports added an auto draw after each
                        // local bind but left the old one in the common skip.
                        // Do not infer this from mixed or partial draws.
                        if !local.all(|arm| {
                            arm.entry.value("drawindexed") == "auto"
                                && arm.keys.last().is_some_and(|k| k == "drawindexed")
                        }) {
                            return None;
                        }
                        duplicate += 1;
                        false
                    } else {
                        relocated += 1;
                        true
                    }
                } else {
                    false
                }
            } else {
                false
            };
            let mut max = None;
            for part in &parts {
                let part_entry = &part.arms[i].entry;
                if !skip_null(part_entry) && numbered_slot(part_entry.value("ib")) != slot {
                    return None;
                }
                max =
                    max.max(self.variant_part(&part.arms[i], auto, part.tail_auto, &mut edits)?);
            }
            let a = &arm.entry;
            let u = &uv.arms[i];
            // A migrated hide option has no stream bindings. It is valid
            // only when the matching skip still suppresses the base mesh
            // and every indexed part explicitly binds null. Recognition
            // here is read-only and can never authorize a conversion.
            let Some(max) = max else {
                if old
                    || rev.is_some()
                    || auto
                    || common.is_none()
                    || !arm.keys.is_empty()
                    || !u.keys.is_empty()
                    || parts.iter().any(|part| !skip_null(&part.arms[i].entry))
                {
                    return None;
                }
                hidden = true;
                continue;
            };
            if a.value("handling") != "skip" || u.keys != ["vb1"] {
                return None;
            }
            let vb = a.value("vb0");
            let blend = one_value(a, "vb2")?;
            let tex = u.entry.value("vb1");
            // Do not mix the numbered buffers of two different presets.
            let (prefix, suffix) = vb.rsplit_once("position")?;
            if !prefix.starts_with("resource")
                || blend != format!("{prefix}blend{suffix}")
                || tex != format!("{prefix}texcoord{suffix}")
            {
                return None;
            }
            let size = if let Some(rev) = rev {
                let size = self.stream(vb, &[40])?;
                if self.stream(blend, &[target.skin_stride()])? != size {
                    return None;
                }
                // A shared stream could be consumed in an unrelated layout.
                // Only convert the unique local resource for this branch.
                if self
                    .all
                    .iter()
                    .flat_map(|s| &s.fields)
                    .filter(|(_, v, _)| v == tex)
                    .count()
                    != 1
                {
                    return None;
                }
                conversion_budget =
                    conversion_budget.checked_sub(size.checked_mul(migrate::width(rev.to))?)?;
                let before = job.notes.len();
                if !rev.joints.is_empty() {
                    if !old || slot.is_none() || !auto || parts.len() != 1 {
                        return None;
                    }
                    let ib = parts[0].arms[i].entry.value("ib");
                    self.complete_branch(ib, size)?;
                    conversion_budget = conversion_budget.checked_sub(size.checked_mul(32)?)?;
                    self.convert_merged_skin(rev, a, tex, size, job)?;
                }
                self.update_uv(&u.entry, rev.from, rev.to, size, job)?;
                for note in &mut job.notes[before..] {
                    *note = format!("{selector} = {index} · {note}");
                }
                size
            } else {
                if let Some((_, fmt)) = p.layout()
                    && numeric(self.get(tex)?.value("stride"))? != migrate::width(fmt)
                {
                    return None;
                }
                self.count(p, vb, blend, tex)?
            };
            let requested = draw_count(a.value("draw"))?;
            if max.checked_add(1)? != size || requested == 0 || requested > 2_000_000 {
                return None;
            }
            n = n.max(size);
            high = high.max(max);
            if requested != size {
                notes.push(format!("{selector} = {index} draw {requested} → {size}"));
            }
            let keys = if arm.keys.last().is_some_and(|s| s == "$active") {
                if a.value("$active") != "1" {
                    return None;
                }
                &arm.keys[..arm.keys.len() - 1]
            } else {
                arm.keys.as_slice()
            };
            if old {
                if static_auto.is_none()
                    && keys != ["handling", "vb0", "vb2", "draw"]
                    && keys != ["vb2", "vb0", "handling", "draw"]
                {
                    return None;
                }
                self.migrate_branch(arm, &u.entry, size, &mut edits)?;
            } else if keys == SKIN_ONLY {
                self.migrate_branch(arm, &u.entry, size, &mut edits)?;
                bridged += 1;
            } else {
                if keys != INDEXED_AND_SKIN
                    || a.value("vb1") != tex
                    || a.value("checktextureoverride") != "ib"
                {
                    return None;
                }
                if requested != size {
                    edits.push((a.one("draw")?.1, format!("{size}, 0")))
                }
            }
        }
        if old {
            let stem = hook.name.strip_suffix("position")?;
            let label = format!("{stem}blend");
            if self.by_hash.contains_key(p.blend) {
                // Some exporters left a second, empty Blend override. It can
                // be retired only after proving that every arm is a no-op.
                let passive = self.single(p.blend)?;
                self.plain(passive)?;
                if passive.name != label {
                    return None;
                }
                if passive.fields.len() != 1
                    && (passive.fields.len() != 2
                        || !passive.has("run")
                        || self.switch(passive, "")?.selectors != skin.selectors)
                {
                    return None;
                }
                self.retire(passive, &mut edits)?;
            } else if self.by_name.contains_key(label.as_str()) {
                return None;
            }
            self.position_header(hook, target, &mut edits)?;
            notes.push(format!(
                "Position {} → Blend {} across {} presets",
                p.position,
                target.blend,
                skin.arms.len()
            ));
        }
        if bridged > 0 {
            notes.push(format!(
                "bound UVs and index checks separately from skinning in {bridged} presets"
            ))
        }
        if relocated > 0 {
            notes.push(format!(
                "moved automatic draws after local index binding in {relocated} presets"
            ))
        }
        if duplicate > 0 {
            notes.push(format!(
                "removed a duplicate automatic draw before index binding in {duplicate} presets"
            ));
        }
        let current = if limit.has("override_vertex_count") {
            numeric(limit.value("override_vertex_count"))?
        } else {
            0
        };
        let stride = if limit.has("override_byte_stride") {
            numeric(limit.value("override_byte_stride"))?
        } else {
            0
        };
        if stride != 0 && !(40..=128).contains(&stride) {
            return None;
        }
        let mut add = String::new();
        for (k, from, to) in [
            ("override_vertex_count", current, n),
            ("override_byte_stride", stride, 40),
        ] {
            if from >= to {
                continue;
            }
            if limit.has(k) {
                edits.push((limit.one(k)?.1, to.to_string()))
            } else {
                add += &format!("{k} = {to}{}", self.eol)
            }
        }
        if !add.is_empty() {
            let at = self.insertion(limit, "hash")?;
            edits.push((at..at, add));
        }
        if current < n || stride < 40 {
            notes.push(format!("reserved {n} vertices for the largest preset"))
        }
        if n == 0 || hidden && !edits.is_empty() {
            return None;
        }
        Some(Plan {
            edits,
            notes,
            allocations: vec![(target.output.to_owned(), current.max(n), stride.max(40))],
            rebuild: false,
            high,
            n,
        })
    }
}
