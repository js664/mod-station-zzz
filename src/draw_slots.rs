//! Match historical texture IDs to their original indexed parts. A global
//! replacement is only safe if the current ID has no additional consumers.
//! Shared maps are bound before the exact draw that uses them. Package-wide
//! links are planned against in-memory INIs and staged buffers in the same
//! rollback transaction as the geometry repair.
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
struct Target {
    hash: &'static str,
    role: &'static str,
    ib: &'static str,
    first: &'static str,
    direct: bool,
}
#[derive(Default)]
struct Table {
    ib: HashMap<&'static str, (&'static str, &'static str)>,
    tex: HashMap<&'static str, Vec<Target>>,
    named: HashMap<(&'static str, &'static str), Target>,
}
static TABLE: LazyLock<Table> = LazyLock::new(|| {
    let mut table = Table::default();
    for row in include_str!("texture_slots.txt").lines() {
        let mut fields = row.split_ascii_whitespace();
        let kind = fields.next().unwrap();
        let old = fields.next().unwrap();
        let hash = fields.next().unwrap();
        if kind == "I" {
            table.ib.insert(old, (hash, fields.next().unwrap()));
        } else {
            let [role, ib, first, direct]: [&str; 4] =
                fields.collect::<Vec<_>>().try_into().unwrap();
            let target = Target {
                hash,
                role,
                ib,
                first,
                direct: direct == "1",
            };
            if kind == "N" {
                table.named.insert((old, direct), target);
            } else {
                table.tex.entry(old).or_default().push(target);
            }
        }
    }
    table
});
impl<'a> Model<'a> {
    fn recolour_index(
        &self,
        old: &str,
        target: &str,
        offsets: &str,
        audit: &Audit,
    ) -> Option<Edits> {
        if self.by_hash.contains_key(target) || audit.override_ids.contains(target) {
            return None;
        }
        let mut changes = vec![];
        for &idx in self.by_hash.get(old)? {
            let s = self.get(&self.all[idx].name)?;
            self.plain(s)?;
            if s.fields.iter().any(|(k, v, _)| match k.as_str() {
                "hash" | "match_first_index" | "match_priority" => false,
                "run" => v != "commandlistskintexture",
                "ib" => !v.starts_with("resource") || audit.names.contains(v) || !s.has("run"),
                _ => !k.starts_with("ps-t") || !self.valid_texture(v),
            }) || !s.has("run") && !s.fields.iter().any(|(k, _, _)| k.starts_with("ps-t"))
            {
                return None;
            }
            if s.has("match_first_index") {
                let (v, range) = s.one("match_first_index")?;
                let (_, new) = offsets
                    .split(',')
                    .filter_map(|s| s.split_once(':'))
                    .find(|p| p.0 == v)?;
                if new != v {
                    changes.push((range, new.into()));
                }
            }
            if s.has("ib") {
                self.comment(s, "ib", &mut changes)?;
            }
            changes.push((s.one("hash")?.1, target.to_owned()));
        }
        Some(changes)
    }
    fn valid_texture(&self, v: &str) -> bool {
        let Some(res) = self.get(v) else { return false };
        if res.fields.len() != 1 || assets::reference(v) != Some(v) || self.plain(res).is_none() {
            return false;
        }
        let raw = res.value("filename");
        let file = raw
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(raw);
        if file.contains([':', '"'])
            || !Path::new(file)
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return false;
        }
        self.dir
            .join(file)
            .canonicalize()
            .is_ok_and(|p| p.starts_with(self.dir) && p.is_file() && assets::image(&p))
    }
    fn same_source(&self, a: &Section, b: &Section) -> bool {
        let left = a.value("this");
        let right = b.value("this");
        if left == right {
            return true;
        }
        self.get(left)
            .zip(self.get(right))
            .is_some_and(|(x, y)| x.has("filename") && x.value("filename") == y.value("filename"))
    }
}
fn owner_matches(s: &Section, targets: &[Target], audit: &Audit) -> bool {
    let Some(p) = PROFILES.iter().find(|p| p.ib == targets[0].ib) else {
        return false;
    };
    let (agent, part) = p.label.split_once(' ').unwrap();
    let prefix = format!("{agent} ");
    if PROFILES
        .iter()
        .any(|q| q.label.starts_with(&prefix) && audit.override_ids.contains(q.ib))
    {
        return true;
    }
    let id = agent.to_ascii_lowercase();
    let key = part.to_ascii_lowercase();
    let folder = audit
        .root
        .parent()
        .and_then(Path::file_name)
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let named = [s.value("this"), &s.name]
        .iter()
        .any(|name| name.contains(&id) && name.contains(&key));
    if targets[0].role == "NormalMap" {
        return named && folder.starts_with(&id) && s.value("this").ends_with("normalmap");
    }
    named || folder.starts_with(&id) && targets.len() == 1
}
fn direct_allowed(targets: &[Target], audit: &Audit) -> bool {
    targets.iter().all(|t| t.direct)
        && targets.iter().any(|t| {
            audit.override_ids.contains(t.ib)
                || PROFILES
                    .iter()
                    .any(|p| p.ib == t.ib && p.label.ends_with(" Face"))
        })
}
// An existing texture listener and an actual mesh draw need different
// insertion points. In particular, SetTextures consumes and clears its slots,
// so all maps on an indexed draw have to go before the SAME call.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Site {
    New {
        ib: &'static str,
        first: &'static str,
        skin: bool,
    },
    Insert {
        at: usize,
        call: bool,
    },
    Bound,
    Inactive,
}
type Routes<'a> = BTreeMap<Site, BTreeMap<&'static str, &'a str>>;
const SKIN: &str = "commandlistskintexture";
const SET: &str = r"commandlist\zzmi\settextures";

// An export can use one selector for geometry and another for colours.
// Read one complete, flat ladder without widening the set of valid cases.
// The same parser proves the old alias, any existing slot assignments
// and the optional per-colour command emitted below.
#[derive(PartialEq, Eq)]
enum SelectorKind {
    Alias,
    Slot,
    Local,
}
#[derive(PartialEq, Eq)]
struct Choice {
    variable: String,
    role: String,
    values: BTreeMap<u32, String>,
}
impl Choice {
    fn read(lines: &mut &[String], kind: SelectorKind) -> Option<Self> {
        let mut values = BTreeMap::new();
        let mut variable = None;
        let mut role = None;
        loop {
            let (line, rest) = lines.split_first()?;
            if !values.is_empty() && line == "endif" {
                *lines = rest;
                break;
            }
            if values.len() >= 128 {
                return None;
            }
            let test = if values.is_empty() {
                line.strip_prefix("if $")?
            } else {
                line.strip_prefix("else if $")
                    .or_else(|| line.strip_prefix("elif $"))?
            };
            let (name, index) = test.split_once("==")?;
            let name = name.trim();
            if name.is_empty()
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || variable.replace(name).is_some_and(|v| v != name)
            {
                return None;
            }
            let (assign, rest) = rest.split_first()?;
            let (key, value) = assign.split_once('=')?;
            let (key, value) = if kind == SelectorKind::Alias {
                if key.trim() != "this" {
                    return None;
                }
                ("normalmap", value.trim())
            } else {
                let key = key.trim().strip_prefix(r"resource\zzmi\")?;
                if !matches!(key, "normalmap" | "diffuse" | "lightmap" | "materialmap") {
                    return None;
                }
                (key, value.trim().strip_prefix("ref ")?.trim())
            };
            if role.replace(key).is_some_and(|v| v != key)
                || values
                    .insert(index.trim().parse::<u32>().ok()?, value.to_owned())
                    .is_some()
            {
                return None;
            }
            *lines = if kind == SelectorKind::Local {
                let (call, rest) = rest.split_first()?;
                let (key, value) = call.split_once('=')?;
                if key.trim() != "run" || value.trim() != SET {
                    return None;
                }
                rest
            } else {
                rest
            };
        }
        if values.len() < 2 {
            return None;
        }
        Some(Self {
            variable: "$".to_owned() + variable?,
            role: role?.to_owned(),
            values,
        })
    }
}
const NORMAL_CALL: &str = "commandlistmodstationnormal_";
impl Model<'_> {
    // Geometry validation can recognise one private colour command while
    // continuing to reject arbitrary calls from inside an indexed branch.
    pub(super) fn scoped_normal_call(&self, name: &str) -> bool {
        let inspect = || -> Option<()> {
            let (ib, first) = name.strip_prefix(NORMAL_CALL)?.split_once('_')?;
            let p = PROFILES.iter().find(|p| p.ib == ib)?;
            if !self.by_hash.contains_key(ib)
                || !p.parts.iter().any(|(i, _)| i.to_string() == first)
            {
                return None;
            }
            let lines = self.lines(self.get(name)?)?;
            let mut rows = lines.as_slice();
            let choice = Choice::read(&mut rows, SelectorKind::Local)?;
            if !rows.is_empty() || choice.role != "normalmap" {
                return None;
            }
            for (id, v) in choice.values {
                if !v.ends_with(&format!("normalmap.{id}")) || !self.valid_texture(&v) {
                    return None;
                }
            }
            Some(())
        };
        inspect().is_some()
    }
}

// Several early mergers emitted a separate selector for each map AFTER
// calling the indexed part. Moving the old inherited draw into its branch
// would then draw too early. Collect these complete ladders, move the maps
// before that draw and validate the resulting mesh as a single transaction.
impl Model<'_> {
    fn outer_slots(&self, s: &Section, edits: &mut Edits) -> Option<BTreeMap<String, Choice>> {
        let lines = self.lines(s)?;
        let [hash, first, skin, run, tail @ ..] = lines.as_slice() else {
            return None;
        };
        if hash.split_once('=')?.0.trim() != "hash"
            || first.split_once('=')?.0.trim() != "match_first_index"
            || skin.replace([' ', '\t'], "") != format!("run={SKIN}")
            || run.replace([' ', '\t'], "")
                != format!("run=commandlist{}", s.name.strip_prefix("textureoverride")?)
        {
            return None;
        }
        let mut slots = BTreeMap::new();
        if tail.is_empty() {
            return Some(slots);
        }
        let (set, mut rest) = tail.split_last()?;
        if set.replace([' ', '\t'], "") != format!("run={SET}") || rest.is_empty() {
            return None;
        }
        while !rest.is_empty() {
            let slot = Choice::read(&mut rest, SelectorKind::Slot)?;
            if slots.insert(slot.role.clone(), slot).is_some() {
                return None;
            }
        }
        let mut at = s.start;
        let mut active = 0;
        for line in self.text(s)?.split_inclusive('\n') {
            if !line.split(';').next()?.trim().is_empty() {
                if active >= 5 {
                    edits.push((at..at, "; Mod Station moved · ".to_owned()));
                }
                active += 1;
            }
            at += line.len();
        }
        Some(slots)
    }

    fn local_selector(&self, name: &str, choice: &Choice, edits: &mut Edits) -> Option<()> {
        if self.by_name.contains_key(name) || !self.callers(name).is_empty() {
            return None;
        }
        let nl = self.eol;
        let mut block = format!("{nl}[{name}]{nl}");
        for (i, (id, value)) in choice.values.iter().enumerate() {
            let prefix = if i == 0 { "" } else { "else " };
            block += &format!(
                "{prefix}if {} == {id}{nl}    Resource\\ZZMI\\NormalMap = ref {value}{nl}    run = CommandList\\ZZMI\\SetTextures{nl}",
                choice.variable
            );
        }
        block += &format!("endif{nl}");
        edits.push((self.data.len()..self.data.len(), block));
        Some(())
    }

    fn insert_choice(
        &self,
        hook: &Section,
        alias: &Choice,
        slots: &BTreeMap<String, Choice>,
        edits: &mut Edits,
    ) -> Option<bool> {
        let switch = self.switch(hook, "ib")?;
        if switch.tail_auto {
            return None;
        }
        let part = hook.name.strip_prefix("textureoverride")?;
        let (variable, _) = switch.selectors.first()?;
        let independent = variable != &alias.variable;
        let local = format!(
            "{NORMAL_CALL}{}_{}",
            hook.value("hash"),
            hook.value("match_first_index")
        );
        if independent {
            if !slots.is_empty() {
                return None;
            }
            self.local_selector(&local, alias, edits)?;
        } else if alias.values.len() != switch.selectors.len()
            || switch
                .selectors
                .iter()
                .any(|(_, id)| !alias.values.contains_key(id))
        {
            return None;
        }
        if slots.iter().any(|(role, c)| {
            &c.variable != variable
                || !c.values.keys().eq(alias.values.keys())
                || role == "normalmap" && c != alias
        }) {
            return None;
        }
        let mut active = false;
        for ((_, id), branch) in switch.selectors.iter().zip(&switch.arms) {
            let cmd = &branch.entry;
            if cmd.value("ib") == "null" {
                if branch.keys != ["ib"]
                    && !(branch.keys == ["run", "ib"] && cmd.value("run") == SKIN)
                {
                    return None;
                }
                continue;
            }
            if !active {
                for (id, value) in &alias.values {
                    if value != &format!("resource{part}normalmap.{id}")
                        || !self.valid_texture(value)
                    {
                        return None;
                    }
                }
            }
            active = true;
            let [run, ib, fields @ ..] = cmd.fields.as_slice() else {
                return None;
            };
            if run.0 != "run"
                || run.1 != SKIN
                || ib.0 != "ib"
                || ib
                    .1
                    .strip_prefix(&format!("resource{part}ib."))?
                    .parse::<u32>()
                    .is_err()
                || branch.keys.len() != cmd.fields.len()
            {
                return None;
            }
            let (fields, at) = match fields {
                [rest @ .., draw] if draw.0 == "drawindexed" && draw.1 == "auto" => (
                    rest,
                    self.data[..draw.2.start].iter().rposition(|b| *b == 10)? + 1,
                ),
                rest => (rest, branch.at.end),
            };
            let nl = self.eol;
            let mut add = String::new();
            if independent {
                if !fields.is_empty() {
                    return None;
                }
                add += &format!("    run = {local}{nl}");
            } else {
                let normal = alias.values.get(id)?;
                let normal_bound = match fields {
                    [] => false,
                    [field]
                        if field.0 == r"resource\zzmi\normalmap"
                            && field.1 == format!("ref {normal}") =>
                    {
                        true
                    }
                    _ => return None,
                };
                if !normal_bound {
                    add += &format!("    Resource\\ZZMI\\NormalMap = ref {normal}{nl}");
                }
                for (role, slot) in slots {
                    if role == "normalmap" {
                        continue;
                    }
                    let name = slot.values.get(id)?;
                    if name != &format!("resource{part}{role}.{id}") || !self.valid_texture(name) {
                        return None;
                    }
                    let role = match role.as_str() {
                        "diffuse" => "Diffuse",
                        "lightmap" => "LightMap",
                        "materialmap" => "MaterialMap",
                        _ => return None,
                    };
                    add += &format!("    Resource\\ZZMI\\{role} = ref {name}{nl}");
                }
                add += &format!("    run = CommandList\\ZZMI\\SetTextures{nl}");
            }
            edits.push((at..at, add));
        }
        Some(active)
    }

    fn selector_maps(&self, p: &Profile, audit: &Audit) -> Option<(Vec<u8>, String)> {
        let mut edits = vec![];
        let mut targets = BTreeMap::new();
        let mut aliases = vec![];
        for s in self
            .all
            .iter()
            .filter(|s| s.name.starts_with("textureoverride"))
        {
            let h = s.value("hash");
            let Some(rows) = TABLE.tex.get(h) else {
                continue;
            };
            if !rows.iter().any(|r| r.role == "NormalMap" && r.ib == p.ib) {
                continue;
            }
            if !owner_matches(s, rows, audit)
                || s.fields.len() != 2
                || self.single(h)?.start != s.start
                || rows.iter().any(|r| {
                    r.role != "NormalMap" || r.ib != p.ib || audit.override_ids.contains(r.hash)
                })
            {
                return None;
            }
            self.plain(s)?;
            let command = s.value("run");
            if !command.starts_with("commandlist") || command.contains('\\') {
                return None;
            }
            let lines = self.lines(self.get(command)?)?;
            let mut rest = lines.as_slice();
            let choice = Choice::read(&mut rest, SelectorKind::Alias)?;
            if !rest.is_empty() {
                return None;
            }
            let idx = aliases.len();
            for r in rows {
                if let Some(old) = targets.insert(r.first, idx) {
                    let (_, _, existing) = aliases.get(old)?;
                    if existing != &choice {
                        return None;
                    }
                }
            }
            aliases.push((h, rows, choice));
            self.retire(s, &mut edits)?;
        }
        let mut slots = vec![];
        for (&first, &alias) in &targets {
            let mut matches = self
                .by_hash
                .get(p.ib)?
                .iter()
                .map(|&i| &self.all[i])
                .filter(|s| s.value("match_first_index") == first);
            let hook = matches.next()?;
            if matches.next().is_some() {
                return None;
            }
            let outer = self.outer_slots(hook, &mut edits)?;
            if audit
                .names
                .contains(&format!("{NORMAL_CALL}{}_{first}", p.ib))
            {
                return None;
            }
            slots.push((first, &hook.name, &aliases[alias].2, outer));
        }
        if slots.is_empty() {
            return None;
        }
        let mut draft = self.data.to_owned();
        if !splice(&mut draft, edits) {
            return None;
        }
        let next = sections(&draft);
        let model = Model::new(self.dir, &draft, &next, self.staged);
        let mut edits = vec![];
        let mut active = HashSet::new();
        for (first, name, alias, outer) in slots {
            if model.insert_choice(model.get(name)?, alias, &outer, &mut edits)? {
                active.insert(first);
            }
        }
        if aliases
            .iter()
            .any(|(_, rows, _)| !rows.iter().any(|r| active.contains(r.first)))
            || !splice(&mut draft, edits)
        {
            return None;
        }
        let after = sections(&draft);
        let final_model = Model::new(self.dir, &draft, &after, self.staged);
        let proof = final_model.variants(p)?;
        if proof.n == 0 || proof.high.checked_add(1)? != proof.n {
            return None;
        }
        let hashes = aliases.iter().map(|a| a.0).collect::<Vec<_>>().join(", ");
        Some((draft, hashes))
    }
}

fn single_owner(targets: &[Target], direct: bool) -> bool {
    let Some(owners) = targets
        .iter()
        .map(|t| {
            PROFILES
                .iter()
                .find(|p| p.ib == t.ib)?
                .label
                .split_once(' ')
                .map(|p| p.0)
        })
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let Some(base) = owners.iter().min_by_key(|s| s.len()) else {
        return false;
    };
    // A verified, coverage-preserving direct update can span an agent's
    // named skins (e.g. Wise and WiseSummer). Never manufacture extra hooks.
    owners.iter().all(|agent| {
        agent == base
            || direct
                && agent
                    .strip_prefix(*base)
                    .and_then(|s| s.as_bytes().first())
                    .is_some_and(u8::is_ascii_uppercase)
    })
}
fn listener(s: &Section) -> bool {
    s.value("run") == SKIN
        && s.fields.iter().all(|(k, v, _)| match k.as_str() {
            "hash" | "run" => true,
            "$active" => v == "1",
            "match_priority" => v == "0",
            _ => false,
        })
}
impl Model<'_> {
    // Require one uncomplicated, correctly ordered pre-draw sequence. Never
    // attach a new unconditional binding to a conditional or custom draw.
    fn binding(&self, s: &Section, role: &str, value: &str, split: bool) -> Option<Site> {
        self.plain(s)?;
        let slot = format!("resource\\zzmi\\{}", role.to_ascii_lowercase());
        let mut saved = None;
        let mut ready = false;
        let mut bound = false;
        let mut set = None;
        let mut drawn = false;
        let mut declared = HashSet::new();
        let mut at = None;
        // A legacy emissive pass follows the base texture bindings. Keep the
        // brightness, emission texture and effect call in their original order.
        let effect = if let Some(end) = s
            .fields
            .iter()
            .position(|(k, v, _)| k == "run" && v == r"commandlist\rabbitfx\run")
        {
            let start = end.checked_sub(2)?;
            let [(key, amount, _), (kind, fx, _), _] = s.fields.get(start..=end)? else {
                return None;
            };
            if split
                || key != r"$\rabbitfx\brightness"
                || !amount.parse::<f32>().ok()?.is_finite()
                || kind != "ps-t17"
                || !self.valid_texture(fx)
                || s.fields.get(end + 1)?.0 != "drawindexed"
            {
                return None;
            }
            Some(start..=end)
        } else {
            None
        };
        for (i, (k, v, r)) in s.fields.iter().enumerate() {
            let line = self.data[..r.start].iter().rposition(|b| *b == 10)? + 1;
            if effect.as_ref().is_some_and(|span| span.contains(&i)) {
                if !bound || drawn {
                    return None;
                }
                at.get_or_insert(line);
                continue;
            }
            match k.as_str() {
                "hash" | "match_first_index" | "match_index_count" | "match_priority" => {}
                "handling" if v == "skip" => {}
                "run" if v == SKIN && !ready && !bound && !split => ready = true,
                "checktextureoverride"
                    if split
                        && !bound
                        && matches!(v.as_str(), "ps-t3" | "ps-t4" | "ps-t5" | "ps-t6") =>
                {
                    if v == "ps-t4" {
                        ready = true
                    }
                }
                "ib" if ready && !bound && !drawn && v.starts_with("resource") => {
                    self.indices(v, s)?;
                    bound = true;
                }
                "run"
                    if v == SET && ready && set.is_none() && !drawn && (bound || !s.has("ib")) =>
                {
                    set = Some(line)
                }
                "ps-t4"
                    if !split
                        && ready
                        && s.has("ib")
                        && !drawn
                        && set.is_none()
                        && self.valid_texture(v) =>
                {
                    // Legacy exports can select the material on either side
                    // of IB assignment. Both must precede an indexed draw.
                    s.one("ps-t4")?;
                    if role == "NormalMap" && v != value {
                        return None;
                    }
                }
                "drawindexed" if bound && !drawn => {
                    drawn = true;
                    at.get_or_insert(line);
                }
                key if !split
                    && ready
                    && (bound || !s.has("ib"))
                    && set.is_none()
                    && !drawn
                    && key.starts_with(r"resource\zzmi\") =>
                {
                    let res = v.strip_prefix("ref ")?;
                    if !self.valid_texture(res) || !declared.insert(key) {
                        return None;
                    }
                    if k == &slot {
                        saved = Some(res)
                    }
                }
                _ => return None,
            }
        }
        if !ready || bound != drawn || !declared.is_empty() && set.is_none() {
            return None;
        }
        if let Some(res) = saved {
            return (res == value).then_some(Site::Bound);
        }
        if let Some(at) = set {
            return Some(Site::Insert { at, call: false });
        }
        let at = if let Some(at) = at {
            at
        } else {
            self.insertion(s, "run")?
        };
        Some(Site::Insert { at, call: true })
    }

    // A generic fallback hash alone says nothing about the intended agent.
    // A named exception needs four independent matches: the source override,
    // a same-name resource and image, the local draw and its full geometry.
    fn targets<'s>(&self, s: &'s Section, audit: &Audit) -> Option<&'s [Target]> {
        let old = s.value("hash");
        if old == "20955a67"
            && let Some(chosen) = self.paired_hair(s, audit)
        {
            return Some(chosen);
        }
        if let Some(part) = s
            .name
            .strip_prefix("textureoverride")?
            .strip_suffix("normalmap")
            && let Some(t) = TABLE.named.get(&(old, part))
        {
            let source = s.value("this");
            let name = format!("{part}normalmap");
            let file = self.get(source)?.value("filename").trim_matches('"');
            let hook = self.get(&format!("textureoverride{part}"))?;
            if self.single(old)?.start != s.start
                || source != format!("resource{name}")
                || Path::new(file).file_stem()?.to_str()? != name
                || hook.value("hash") != t.ib
                || hook.value("match_first_index") != t.first
                || hook.value("ib") != format!("resource{part}ib")
                || !audit.override_ids.contains(t.ib)
            {
                return None;
            }
            let profile = PROFILES.iter().find(|p| p.ib == t.ib)?;
            let plan = self.plan(profile, false)?;
            if !plan.edits.is_empty() || plan.high + 1 != plan.n || !self.draws(profile)?.complete {
                return None;
            }
            return Some(std::slice::from_ref(t));
        }
        TABLE.tex.get(old).map(Vec::as_slice)
    }

    // The part is deliberately omitted (null IB) or its entire original
    // texture hook is a literal false block. Never revive that listener.
    // Other parts using the same atlas can still be active.
    fn inactive_listener(&self, p: &Profile, s: &Section, inherited: bool) -> Option<()> {
        if s.value("ib") == "null" && s.value("handling") == "skip" {
            self.plain(s)?;
            return s
                .fields
                .iter()
                .all(|(k, v, _)| match k.as_str() {
                    "hash" | "match_first_index" | "match_index_count" | "handling" | "ib" => true,
                    "run" => v == SKIN,
                    _ => false,
                })
                .then_some(());
        }
        if !inherited {
            return None;
        }
        let draws = self.draws(p)?;
        if !draws.complete {
            return None;
        }
        for part in draws.parts {
            let hook = part.hook;
            if hook.start != part.body.start || hook.value("run") != SKIN {
                return None;
            }
            let lines = self.lines(hook)?;
            if lines.len() != 6
                || lines[0].split_once('=')?.0.trim() != "hash"
                || lines[1].split_once('=')?.0.trim() != "match_first_index"
                || lines[2].replace([' ', '\t'], "") != "if0==1"
                || lines[3].split_once('=')?.0.trim() != "run"
                || lines[4] != "endif"
                || lines[5].split_once('=')?.0.trim() != "ib"
            {
                return None;
            }
        }
        Some(())
    }

    // Some costume switches select subranges of the same index buffer.
    // Bind once before the selection only if the branches contain
    // validated draws and skips with no changes to any texture slot.
    fn gated_draw(&self, p: &Profile, s: &Section, blanket_skip: bool) -> Option<Site> {
        if s.value("run") != SKIN || !s.value("ib").starts_with("resource") {
            return None;
        }
        let lines = self.lines(s)?;
        let (header, rest) = lines.split_first()?;
        if header.split_once('=')?.0.trim() != "hash" {
            return None;
        }
        // Some exports wrap only "handling = skip" in if $active. The
        // texture check and index binding must remain outside that guard.
        let skip = |l: &str| l.replace([' ', '\t'], "") == "handling=skip";
        let rest = match rest {
            [guard, action, end, rest @ ..]
                if guard.split_ascii_whitespace().eq(["if", "$active"])
                    && skip(action)
                    && end == "endif" =>
            {
                rest
            }
            [action, rest @ ..] if skip(action) => rest,
            rest if blanket_skip => rest,
            _ => return None,
        };
        let [first, run, index, body @ ..] = rest else {
            return None;
        };
        if first.split_once('=')?.0.trim() != "match_first_index"
            || run.split_once('=')?.0.trim() != "run"
            || index.split_once('=')?.0.trim() != "ib"
        {
            return None;
        }
        let body = match body {
            [tail @ .., last] if last.replace([' ', '\t'], "") == "$active=1" => tail,
            _ => body,
        };
        self.checked_ranges(p, body, false)?;
        Some(Site::Insert {
            at: self.insertion(s, "ib")?,
            call: true,
        })
    }

    // Some exporters wrote ps-t4 before the IB, after it, or in both
    // places. Preserve every explicit slot. The old alias can be scoped
    // only when the entire preamble selects one and the same valid map.
    fn explicit_normal(
        &self,
        p: &Profile,
        s: &Section,
        blanket: bool,
        value: &str,
    ) -> Option<Site> {
        if !s.has("ps-t4")
            || !s.value("ib").starts_with("resource")
            || s.has("run") && s.value("run") != SKIN
            || !blanket && s.value("handling") != "skip"
        {
            return None;
        }
        let lines = self.lines(s)?;
        let n = lines
            .iter()
            .position(|row| row.starts_with("drawindexed") || row.starts_with("if "))?;
        let (prefix, body) = lines.split_at(n);
        let mut matched = false;
        for row in prefix {
            let (k, v) = row.split_once('=')?;
            let v = v.trim();
            match k.trim() {
                "hash" | "match_first_index" | "ib" => {}
                "$active" if v == "1" => {}
                "handling" if v == "skip" => {}
                "run" if v == SKIN => {}
                "ps-t3" | "ps-t5" | "ps-t6" if self.valid_texture(v) => {}
                "ps-t4" if v == value && self.valid_texture(v) => matched = true,
                _ => return None,
            }
        }
        if !matched {
            return None;
        }
        self.checked_ranges(p, body, true)?;
        if !s.has("run") {
            // This branch deliberately bypasses the skin command. Its
            // direct ps-t4 is already final, so only retire the old alias.
            return Some(Site::Bound);
        }
        let end = s.fields.get(n.checked_sub(1)?)?.2.end;
        let at = end + self.data[end..].iter().position(|b| *b == 10)? + 1;
        Some(Site::Insert { at, call: true })
    }

    fn checked_ranges(&self, p: &Profile, body: &[String], allow_auto: bool) -> Option<()> {
        let mut stack = Vec::<(&str, HashSet<u32>)>::new();
        let mut draws = 0;
        for line in body {
            if line == "endif" {
                stack.pop()?;
                continue;
            }
            if let Some(condition) = line
                .strip_prefix("if $")
                .or_else(|| line.strip_prefix("else if $"))
                .or_else(|| line.strip_prefix("elif $"))
            {
                let (name, index) = condition.split_once("==")?;
                let name = name.trim();
                if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                {
                    return None;
                }
                if line.starts_with("if ") {
                    if stack.len() >= 8 {
                        return None;
                    }
                    stack.push((name, HashSet::new()));
                }
                let (key, choices) = stack.last_mut()?;
                if *key != name || !choices.insert(index.trim().parse::<u32>().ok()?) {
                    return None;
                }
                continue;
            }
            let (key, val) = line.split_once('=')?;
            match key.trim() {
                // Model::plan below validates all ranges, including any
                // unconditional prefix/suffix draws, against the same IB.
                "drawindexed" if val.trim() != "auto" || allow_auto && body.len() == 1 => {
                    draws += 1
                }
                "handling" if !stack.is_empty() && val.trim() == "skip" => {}
                _ => return None,
            }
        }
        if !stack.is_empty() || draws < if allow_auto { 1 } else { 2 } {
            return None;
        }
        let plan = self.plan(p, false)?;
        if !plan.edits.is_empty() || plan.high + 1 != plan.n || !self.draws(p)?.complete {
            return None;
        }
        Some(())
    }

    fn destination(&self, t: Target, value: &str, audit: &Audit, split: bool) -> Option<Site> {
        let ib = t.ib;
        let first = t.first;
        let p = PROFILES.iter().find(|p| p.ib == ib)?;
        let start = first.parse::<usize>().ok()?;
        let (_, count) = p.parts.iter().find(|(i, _)| *i == start)?;
        let mut passive = false;
        let mut skip = false;
        let mut inherited = false;
        let mut part = None;
        if let Some(ids) = self.by_hash.get(ib) {
            for &i in ids {
                let s = self.get(&self.all[i].name)?;
                if s.has("match_last_index") {
                    return None;
                }
                if !s.has("match_first_index") {
                    self.plain(s)?;
                    if !split
                        && ids.len() == 1
                        && start == 0
                        && p.label.ends_with(" Face")
                        && t.role == "Diffuse"
                        && s.fields.iter().all(|(k, _, _)| {
                            matches!(k.as_str(), "hash" | "run") || k.starts_with(r"resource\zzmi\")
                        })
                        && self.binding(s, t.role, value, false) == Some(Site::Bound)
                    {
                        // A passive face listener already sets the exact
                        // image. Leave it intact and retire only the alias.
                        return Some(Site::Bound);
                    }
                    if !passive && !skip && listener(s) {
                        passive = true
                    } else if !passive
                        && !skip
                        && s.fields.len() == 2 + usize::from(s.value("drawindexed") == "auto")
                        && s.value("handling") == "skip"
                    {
                        inherited = s.value("drawindexed") == "auto";
                        skip = true
                    } else {
                        return None;
                    }
                } else if s.one("match_first_index")?.0.parse::<usize>().ok()? == start {
                    if part.replace(s).is_some() {
                        return None;
                    }
                    if s.has("match_index_count")
                        && (*count == 0
                            || s.one("match_index_count")?.0.parse::<usize>().ok()? != *count)
                    {
                        return None;
                    }
                }
            }
            if let Some(s) = part {
                if passive || skip && !s.has("ib") {
                    return None;
                }
                if !split && self.inactive_listener(p, s, inherited).is_some() {
                    return Some(Site::Inactive);
                }
                if inherited {
                    return None;
                }
                return self.binding(s, t.role, value, split).or_else(|| {
                    if !split {
                        self.guarded_auto(p, s)
                            .or_else(|| self.gated_draw(p, s, skip))
                            .or_else(|| {
                                if t.role == "NormalMap" {
                                    self.explicit_normal(p, s, skip, value)
                                } else {
                                    None
                                }
                            })
                    } else {
                        None
                    }
                });
            }
            if !passive || ids.len() != 1 {
                return None;
            }
        } else if audit.override_ids.contains(ib)
            || audit.override_ids.iter().any(|h| {
                TABLE
                    .ib
                    .get(h.as_str())
                    .is_some_and(|(current, _)| *current == ib)
                    || RULES
                        .get(h.as_str())
                        .is_some_and(|(current, _)| *current == ib)
            })
        {
            // A sibling file may still carry an old mesh ID in this pass.
            // Never install a second handler over a draw that will migrate.
            return None;
        }
        if split
            || audit
                .names
                .contains(&format!("textureoverridemodstation{ib}at{first}"))
        {
            return None;
        }
        Some(Site::New {
            ib,
            first,
            skin: !passive,
        })
    }

    fn emit(&self, routes: Routes<'_>, edits: &mut Edits) {
        let nl = self.eol;
        for (site, links) in routes {
            let (at, call, mut block) = match site {
                Site::Bound | Site::Inactive => continue,
                Site::Insert { at, call } => (at, call, String::new()),
                Site::New { ib, first, skin } => {
                    let mut block = format!(
                        "{nl}[TextureOverrideModStation{ib}At{first}]{nl}hash = {ib}{nl}match_first_index = {first}{nl}"
                    );
                    if skin {
                        block += &format!("run = CommandListSkinTexture{nl}")
                    }
                    (self.data.len(), true, block)
                }
            };
            for (role, value) in links {
                block += &format!("Resource\\ZZMI\\{role} = ref {value}{nl}");
            }
            if call {
                block += &format!("run = CommandList\\ZZMI\\SetTextures{nl}")
            }
            // With adjacent sections, the next header's retirement can
            // share this offset. The slot must precede its comment prefix.
            let index = edits
                .iter()
                .position(|(r, line)| r.start == at && r.is_empty() && line.starts_with("; "))
                .unwrap_or(edits.len());
            edits.insert(index, (at..at, block));
        }
    }

    // Some early Astra recolours named both overrides Diffuse but used the
    // old LightMap ID for Hair and the Legs image for both. The package has
    // separate, identifiable Hair and Legs images. Only repair the exact pair
    // with BOTH passive listeners. Never pass a colour atlas as lighting.
    fn astra_pair(&self, audit: &Audit) -> Option<Edits> {
        let hair = self.single("34aad3b4")?;
        let legs = self.single("da673df0")?;
        if hair.name != "textureoverrideastrahairadiffuse"
            || legs.name != "textureoverrideastralegsadiffuse"
            || !matches!(
                hair.value("this"),
                "resourceastralegsadiffuse" | "resourceastrarlegsadiffuse"
            )
            || legs.value("this") != "resourceastralegsadiffuse"
            || !self.valid_texture(legs.value("this"))
        {
            return None;
        }
        for s in [hair, legs] {
            self.plain(s)?;
            if s.fields.len() != 2 {
                return None;
            }
        }
        let targets = TABLE.tex.get("da673df0")?;
        if targets.len() != 2
            || self.all.iter().any(|s| {
                let h = s.value("hash");
                h == "e634238a"
                    || !matches!(h, "34aad3b4" | "da673df0")
                        && TABLE.tex.get(h).is_some_and(|list| {
                            list.iter().any(|row| {
                                targets
                                    .iter()
                                    .any(|t| t.ib == row.ib && t.first == row.first)
                            })
                        })
            })
        {
            return None;
        }
        let (source, mut edits) = self.restore_astra_hair(audit)?;
        let mut routes = Routes::new();
        for &t in targets {
            if t.role != "Diffuse" || t.first != "0" {
                return None;
            }
            let value = match t.ib {
                "53cdac6c" => source.as_str(),
                "92f33156" => legs.value("this"),
                _ => return None,
            };
            let site = self.destination(t, value, audit, false)?;
            if !matches!(site, Site::New { skin: false, .. }) {
                return None;
            }
            routes.entry(site).or_default().insert(t.role, value);
        }
        self.retire(hair, &mut edits)?;
        self.retire(legs, &mut edits)?;
        self.emit(routes, &mut edits);
        Some(edits)
    }

    // A merger can collapse an identical normal map to one command while
    // retaining separate, numbered IB and texture resources for every preset.
    // Wait for the geometry migration to settle, and prove that the declared
    // image for *each* branch really is the same before moving the old hook.
    fn shared_variant_map(&self, s: &Section, t: Target, audit: &Audit) -> Option<(Edits, usize)> {
        if t.role != "NormalMap"
            || audit.override_ids.contains(t.hash)
            || s.fields.len() != 2
            || self.single(s.value("hash"))?.start != s.start
        {
            return None;
        }
        self.plain(s)?;
        let name = s.name.strip_prefix("textureoverride")?;
        let part = name.strip_suffix("normalmap")?;
        let command = self.get(s.value("run"))?;
        self.plain(command)?;
        if command.name != format!("commandlist{name}") || command.fields.len() != 1 {
            return None;
        }
        let image = command.value("this");
        if image != format!("resource{name}.0") || !self.valid_texture(image) {
            return None;
        }
        let file = self.get(image)?.value("filename");
        let hook = self.get(&format!("textureoverride{part}"))?;
        if hook.value("hash") != t.ib || hook.value("match_first_index") != t.first {
            return None;
        }
        let profile = PROFILES.iter().find(|p| p.ib == t.ib)?;
        if !self.variants(profile)?.edits.is_empty() {
            return None;
        }
        let switch = self.switch(hook, "ib")?;
        if switch.tail_auto {
            return None;
        }
        let mut routes = Routes::new();
        for ((_, id), branch) in switch.selectors.iter().zip(&switch.arms) {
            let cmd = &branch.entry;
            let source = format!("resource{name}.{id}");
            if !self.valid_texture(&source)
                || self.get(&source)?.value("filename") != file
                || cmd.fields.len() != 3
                || cmd.value("run") != SKIN
                || cmd.value("ib") != format!("resource{part}ib.{id}")
                || cmd.value("drawindexed") != "auto"
                || cmd.fields[0].0 != "run"
                || cmd.fields[1].0 != "ib"
            {
                return None;
            }
            let at = self.data[..cmd.one("drawindexed")?.1.start]
                .iter()
                .rposition(|b| *b == 10)?
                + 1;
            routes
                .entry(Site::Insert { at, call: true })
                .or_default()
                .insert(t.role, image);
        }
        let mut edits = vec![];
        self.retire(s, &mut edits)?;
        self.emit(routes, &mut edits);
        Some((edits, switch.arms.len()))
    }

    // One selector, distinct integer alternatives and an existing passive
    // listener. Reuse the author's exact conditions and leave all keys alone.
    fn conditional(&self, s: &Section, t: Target, audit: &Audit) -> Option<Edits> {
        if self.single(s.value("hash"))?.start != s.start
            || !owner_matches(s, &[t], audit)
            || !matches!(
                self.destination(t, "", audit, false)?,
                Site::New { skin: false, .. }
            )
            || audit.override_ids.contains(t.hash)
            || t.role != "Diffuse"
            || self.all.iter().any(|other| {
                other.start != s.start
                    && TABLE
                        .tex
                        .get(other.value("hash"))
                        .is_some_and(|list| list.iter().any(|r| r.ib == t.ib && r.first == t.first))
            })
        {
            return None;
        }
        let lines = self.lines(s)?;
        let (header, tail) = lines.split_first()?;
        let (groups, extra) = tail.as_chunks::<3>();
        if header.split_once('=')?.0.trim() != "hash" || groups.len() < 2 || !extra.is_empty() {
            return None;
        }
        let mut alternatives = HashSet::new();
        let mut variable = None;
        for group in groups {
            let (key, case) = group[0].strip_prefix("if $")?.split_once("==")?;
            let key = key.trim();
            if key.is_empty()
                || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || variable.replace(key).is_some_and(|k| k != key)
                || !alternatives.insert(case.trim().parse::<u32>().ok()?)
                || group[1].split_once('=')?.0.trim() != "this"
                || group[2] != "endif"
            {
                return None;
            }
        }
        let values: Vec<_> = s.fields.iter().filter(|(k, _, _)| k == "this").collect();
        if values.len() != alternatives.len() {
            return None;
        }
        let nl = self.eol;
        let mut edits = vec![(
            s.one("hash")?.1,
            format!("{}{nl}match_first_index = {}", t.ib, t.first),
        )];
        for (_, v, r) in values {
            if !self.valid_texture(v) {
                return None;
            }
            let at = self.data[..r.start].iter().rposition(|b| *b == 10)? + 1;
            let name = std::str::from_utf8(&self.data[r.clone()]).ok()?;
            edits.push((at..r.end,format!("    Resource\\ZZMI\\{} = ref {name}{nl}    run = CommandList\\ZZMI\\SetTextures",t.role)));
        }
        Some(edits)
    }
}

// Called only on a verified, temporarily unwrapped manager branch. Keep
// its exact scope: never create hooks for other branches or absent parts.
pub(super) fn managed_slots(
    path: &Path,
    data: &mut Vec<u8>,
    p: &Profile,
    staged: &[(PathBuf, Vec<u8>)],
) -> Option<usize> {
    let all = sections(data);
    let model = Model::new(path.parent()?, data, &all, staged);
    let plan = model.plan(p, false)?;
    if !plan.edits.is_empty() || plan.high.checked_add(1)? != plan.n || !model.draws(p)?.complete {
        return None;
    }
    let mut edits = vec![];
    let mut routes = Routes::new();
    let mut count = 0;
    for s in &all {
        if !s.name.starts_with("textureoverride") {
            continue;
        }
        let h = s.value("hash");
        let Some(rows) = TABLE.tex.get(h) else {
            continue;
        };
        if !rows.iter().any(|r| r.ib == p.ib) {
            continue;
        }
        if !single_owner(rows, false)
            || model.single(h)?.start != s.start
            || s.fields.len() != 2 + usize::from(s.has("match_priority"))
            || model.by_hash.contains_key(rows[0].hash)
        {
            return None;
        }
        model.plain(s)?;
        let value = s.value("this");
        if !model.valid_texture(value) {
            return None;
        }
        for t in rows {
            if t.ib != p.ib {
                if model.by_hash.contains_key(t.ib) {
                    return None;
                }
                continue;
            }
            let mut matching = model
                .by_hash
                .get(p.ib)?
                .iter()
                .map(|&i| &all[i])
                .filter(|s| s.value("match_first_index") == t.first);
            let hook = matching.next()?;
            if matching.next().is_some()
                || hook.value("handling") != "skip"
                || hook.value("match_priority") != s.value("match_priority")
                || hook.value("ib").strip_suffix("ib")?
                    != value.strip_suffix(&t.role.to_ascii_lowercase())?
            {
                return None;
            }
            match model.binding(hook, t.role, value, false)? {
                Site::Bound => {}
                site @ Site::Insert { .. } => {
                    if routes
                        .entry(site)
                        .or_default()
                        .insert(t.role, value)
                        .is_some_and(|prior| prior != value)
                    {
                        return None;
                    }
                }
                _ => return None,
            }
        }
        model.retire(s, &mut edits)?;
        count += 1;
    }
    model.emit(routes, &mut edits);
    if !splice(data, edits) {
        return None;
    }
    Some(count)
}

// An existing texture override can block repair of an old indexed hook,
// or inherit a draw outside a visibility guard. Never move that draw on
// its own. Prove the whole stream tuple, all ranges, and the final routing
// against the current profile before accepting this in-memory draft.
impl Model<'_> {
    fn verified_draft(&self, p: &Profile, edits: Edits) -> Option<Vec<u8>> {
        let mut bytes = self.data.to_owned();
        if !splice(&mut bytes, edits) {
            return None;
        }
        let all = sections(&bytes);
        let model = Model::new(self.dir, &bytes, &all, self.staged);
        if !model.matched_skin(p, &[]) || !model.draws(p)?.complete {
            return None;
        }
        let uv = model.texture_source(p.uv)?.value("vb1");
        model.stream(uv, &[migrate::width(p.layout()?.1)])?;
        let plan = model.plan(p, true)?;
        if plan.high.checked_add(1)? != plan.n || !splice(&mut bytes, plan.edits) {
            return None;
        }
        let all = sections(&bytes);
        let model = Model::new(self.dir, &bytes, &all, self.staged);
        let checked = model.plan(p, false)?;
        if !checked.edits.is_empty()
            || checked.n != plan.n
            || checked.high != plan.high
            || !model.draws(p)?.complete
        {
            return None;
        }
        Some(bytes)
    }

    fn visibility_hook(&self, p: &Profile) -> Option<Vec<u8>> {
        let ids = self.by_hash.get(p.ib)?;
        if ids.len() != p.parts.len() + 1 {
            return None;
        }
        let mut hooks = ids
            .iter()
            .map(|&i| self.get(&self.all[i].name))
            .collect::<Option<Vec<_>>>()?;
        let common = hooks.remove(hooks.iter().position(|s| !s.has("match_first_index"))?);
        if common.value("handling") != "skip" || common.value("drawindexed") != "auto" {
            return None;
        }
        let mut edits = vec![];
        self.retire(common, &mut edits)?;
        let nl = self.eol;
        let clean = |s| {
            self.lines(s).map(|v| {
                v.into_iter()
                    .map(|l| l.replace([' ', '\t'], ""))
                    .collect::<Vec<_>>()
            })
        };
        let header = clean(common)?;
        if let [h, gate, skip, draw, end] = header.as_slice() {
            // The common guard and the visible IB use exactly the same
            // activation countdown. A null sibling has no draw to move.
            if h != &format!("hash={}", p.ib)
                || gate != "if$active>0"
                || skip != "handling=skip"
                || draw != "drawindexed=auto"
                || end != "endif"
            {
                return None;
            }
            self.single(p.blend)?;
            for hook in hooks {
                self.part_matches(p, hook)?;
                let lines = clean(hook)?;
                if hook.value("run") != SKIN {
                    return None;
                }
                if skip_null(hook) {
                    let [hash, first, run, ib] = lines.as_slice() else {
                        return None;
                    };
                    if !hash.starts_with("hash=")
                        || !first.starts_with("match_first_index=")
                        || !run.starts_with("run=")
                        || ib != "ib=null"
                    {
                        return None;
                    }
                    let at = self.insertion(hook, "hash")?;
                    edits.push((
                        at..at,
                        format!("if $active > 0{nl}    handling = skip{nl}endif{nl}"),
                    ));
                } else {
                    let [hash, first, guard, run, ib, end] = lines.as_slice() else {
                        return None;
                    };
                    if !hash.starts_with("hash=")
                        || !first.starts_with("match_first_index=")
                        || guard != gate
                        || !run.starts_with("run=")
                        || !ib.starts_with("ib=resource")
                        || end != "endif"
                    {
                        return None;
                    }
                    let at = self.data[..hook.one("run")?.1.start]
                        .iter()
                        .rposition(|b| *b == 10)?
                        + 1;
                    edits.push((at..at, format!("    handling = skip{nl}")));
                    let at = self.insertion(hook, "ib")?;
                    edits.push((at..at, format!("    drawindexed = auto{nl}")));
                }
            }
        } else {
            // A plain on/off command binds one real IB or null. Retain the
            // original command for rollback, and draw only in its visible
            // condition. The local skip covers the hidden choice as before.
            let [hook] = hooks.as_slice() else {
                return None;
            };
            if header.len() != 3 || common.fields.len() != 3 || self.part_matches(p, hook)? != 0 {
                return None;
            }
            let [hash, first, skin, run] = hook.fields.as_slice() else {
                return None;
            };
            if hash.0 != "hash"
                || first.0 != "match_first_index"
                || skin.0 != "run"
                || skin.1 != SKIN
                || run.0 != "run"
            {
                return None;
            }
            let switch = self.switch(hook, "ib")?;
            if switch.tail_auto
                || switch.arms.len() != 2
                || self.lines(self.get(&run.1)?)?.len() != 5
                || switch.arms.iter().any(|a| a.keys != ["ib"])
                || !switch.arms.iter().any(|a| a.entry.value("ib") == "null")
            {
                return None;
            }
            let ((key, case), arm) = switch
                .selectors
                .iter()
                .zip(&switch.arms)
                .find(|(_, a)| a.entry.value("ib").starts_with("resource"))?;
            let resource = self.raw(&arm.entry, "ib")?;
            if !resource.eq_ignore_ascii_case(&format!(
                "resource{}ib",
                hook.name.strip_prefix("textureoverride")?
            )) {
                return None;
            }
            let at = self.insertion(hook, "hash")?;
            edits.push((at..at, format!("handling = skip{nl}")));
            let start = self.data[..run.2.start].iter().rposition(|b| *b == 10)? + 1;
            edits.push((start..start,format!("if {key} == {case}{nl}    ib = {resource}{nl}    drawindexed = auto{nl}endif{nl}; Mod Station moved · ")));
        }
        self.verified_draft(p, edits)
    }

    fn guarded_auto(&self, p: &Profile, s: &Section) -> Option<Site> {
        let lines = self
            .lines(s)?
            .into_iter()
            .map(|l| l.replace([' ', '\t'], ""))
            .collect::<Vec<_>>();
        let [hash, a, b, c, d, ib, draw, end] = lines.as_slice() else {
            return None;
        };
        if hash != &format!("hash={}", p.ib)
            || !ib.starts_with("ib=resource")
            || draw != "drawindexed=auto"
            || end != "endif"
            || s.value("run") != SKIN
            || s.value("handling") != "skip"
        {
            return None;
        }
        if !(a.starts_with("match_first_index=")
            && b == "if$active>0"
            && c == "handling=skip"
            && d.starts_with("run="))
        {
            if a != "handling=skip"
                || !b.starts_with("match_first_index=")
                || !c.starts_with("run=")
            {
                return None;
            }
            let (key, case) = d.strip_prefix("if$")?.split_once("==")?;
            if key.is_empty()
                || !key.bytes().all(|v| v.is_ascii_alphanumeric() || v == b'_')
                || case.parse::<u32>().is_err()
            {
                return None;
            }
        }
        let plan = self.plan(p, false)?;
        if !plan.edits.is_empty() || plan.high + 1 != plan.n || !self.draws(p)?.complete {
            return None;
        }
        Some(Site::Insert {
            at: self.insertion(s, "ib")?,
            call: true,
        })
    }

    // Some historical exports have current skin streams but left the real
    // mesh on its obsolete ID, with one newer listener setting just ps-t4.
    // Reunite them only when both listeners and the image identify exactly
    // the same part and the historical layout requires no conversion.
    fn indexed_listener(&self, p: &Profile, aliases: &[&Section]) -> Option<Vec<u8>> {
        let active = self.single(p.ib)?;
        self.plain(active)?;
        let [hash, skin, slot] = active.fields.as_slice() else {
            return None;
        };
        if hash.0 != "hash"
            || skin.0 != "run"
            || skin.1 != SKIN
            || slot.0 != "ps-t4"
            || !self.valid_texture(&slot.1)
            || p.parts.len() != 1
            || p.parts[0].0 != 0
        {
            return None;
        }
        if !aliases.iter().any(|s| {
            s.value("this") == slot.1
                && TABLE.tex.get(s.value("hash")).is_some_and(|targets| {
                    targets.len() == 1 && targets[0].role == "NormalMap" && targets[0].ib == p.ib
                })
        }) {
            return None;
        }
        let mut revs = migrate::HISTORY.iter().filter(|r| {
            r.now.label == p.label && r.then.ib != p.ib && self.by_hash.contains_key(r.then.ib)
        });
        let rev = revs.next()?;
        if revs.next().is_some()
            || rev.split != "same"
            || !rev.joints.is_empty()
            || rev.from != rev.to
            || rev.then.parts.len() != 1
            || rev.then.parts[0].0 != 0
            || RULES.get(rev.then.ib)?.0 != p.ib
        {
            return None;
        }
        let old = self.draws(&rev.then)?;
        let common = old.common?;
        let [part] = old.parts.as_slice() else {
            return None;
        };
        let hook = part.hook;
        self.plain(common)?;
        self.plain(hook)?;
        let [h, first, run, ib] = hook.fields.as_slice() else {
            return None;
        };
        if !part.inherited
            || part.body.start != hook.start
            || h.0 != "hash"
            || first.0 != "match_first_index"
            || run.0 != "run"
            || run.1 != SKIN
            || ib.0 != "ib"
            || slot.1.strip_suffix("normalmap")? != ib.1.strip_suffix("ib")?
            || self.by_hash.get(rev.then.ib)?.len() != 2
        {
            return None;
        }
        self.single(p.blend)?;
        self.single(p.output)?;
        let mut edits = vec![
            (common.one("hash")?.1, p.ib.into()),
            (hook.one("hash")?.1, p.ib.into()),
        ];
        let at = self.insertion(hook, "ib")?;
        edits.push((at..at, format!("ps-t4 = {}{}", slot.1, self.eol)));
        self.retire(active, &mut edits)?;
        self.verified_draft(p, edits)
    }
}

impl Model<'_> {
    // Current indexed draw with an independent, complete two-way recolour.
    // No geometry or key changes and no unconditional default if the
    // original author did not provide an else branch.
    fn local_toggle(&self, s: &Section, targets: &[Target], audit: &Audit) -> Option<Edits> {
        if self.single(s.value("hash"))?.start != s.start
            || targets
                .iter()
                .any(|t| t.role != "NormalMap" || audit.override_ids.contains(t.hash))
            || !owner_matches(s, targets, audit)
        {
            return None;
        }
        let stem = s.name.strip_prefix("textureoverride")?;
        let ib = format!(
            "resource{}",
            stem.strip_suffix(".lod0")
                .unwrap_or(stem)
                .strip_suffix("normalmap")?
        );
        let lines = self.lines(s)?;
        let [hash, guard, yes, otherwise, no, end] = lines.as_slice() else {
            return None;
        };
        if hash.split_once('=')?.0.trim() != "hash" || otherwise != "else" || end != "endif" {
            return None;
        }
        let (key, test) = guard.strip_prefix("if $")?.split_once("==")?;
        let key = key.trim();
        if key.is_empty()
            || !key.bytes().all(|v| v.is_ascii_alphanumeric() || v == b'_')
            || test.trim().parse::<u32>().is_err()
        {
            return None;
        }
        let image = |line: &String| -> Option<String> {
            let (field, v) = line.split_once('=')?;
            let v = v.trim();
            let suffix = v.strip_prefix(&format!("{ib}normalmap"))?;
            if field.trim() != "this"
                || !self.valid_texture(v)
                || !suffix
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'.')
            {
                return None;
            }
            Some(v.into())
        };
        let (a, b) = (image(yes)?, image(no)?);
        if a == b
            || self.all.iter().any(|other| {
                other.start != s.start
                    && TABLE.tex.get(other.value("hash")).is_some_and(|r| {
                        r.iter()
                            .any(|v| targets.iter().any(|t| v.ib == t.ib && v.first == t.first))
                    })
            })
        {
            return None;
        }
        let nl = self.eol;
        let block = format!(
            "{guard}{nl}    Resource\\ZZMI\\NormalMap = ref {a}{nl}else{nl}    Resource\\ZZMI\\NormalMap = ref {b}{nl}endif{nl}run = CommandList\\ZZMI\\SetTextures{nl}"
        );
        let mut edits = vec![];
        let mut matched = false;
        let mut checked = HashSet::new();
        for &t in targets {
            let p = PROFILES.iter().find(|p| p.ib == t.ib)?;
            if checked.insert(t.ib) {
                let plan = self.plan(p, false)?;
                if !plan.edits.is_empty() || plan.high + 1 != plan.n || !self.draws(p)?.complete {
                    return None;
                }
            }
            let mut candidates = self
                .by_hash
                .get(t.ib)?
                .iter()
                .map(|&i| &self.all[i])
                .filter(|s| s.value("match_first_index") == t.first);
            let part = candidates.next()?;
            if candidates.next().is_some()
                || part.value("handling") != "skip"
                || part.value("drawindexed") != "auto"
            {
                return None;
            }
            matched |= part.value("ib") == format!("{ib}ib");
            let Site::Insert { at, call: true } = self.destination(t, "", audit, false)? else {
                return None;
            };
            edits.push((at..at, block.clone()));
        }
        if !matched {
            return None;
        }
        self.retire(s, &mut edits)?;
        Some(edits)
    }

    // One static local normal map, multiple verified geometry branches.
    // Only the IB changes. Place the same texture before each visible draw.
    fn repeated_sites(&self, t: Target, value: &str) -> Option<Vec<Site>> {
        if !self.valid_texture(value) {
            return None;
        }
        self.verified_repeated(t, value)
    }
    fn verified_repeated(&self, t: Target, value: &str) -> Option<Vec<Site>> {
        if t.role != "NormalMap" || t.first != "0" {
            return None;
        }
        let p = PROFILES.iter().find(|p| p.ib == t.ib)?;
        if p.parts.len() != 1 {
            return None;
        }
        let mut hooks = self
            .by_hash
            .get(t.ib)?
            .iter()
            .map(|&i| &self.all[i])
            .filter(|s| s.value("match_first_index") == t.first);
        let s = hooks.next()?;
        if hooks.next().is_some() {
            return None;
        }
        let part = s.name.strip_prefix("textureoverride")?;
        if value != format!("resource{part}normalmap") {
            return None;
        }
        let mut positions = vec![];
        if s.has("ib") {
            if s.value("run") != SKIN
                || s.fields.iter().filter(|(k, _, _)| k == "ib").count() < 2
                || !self.alternative_part(p)?.edits.is_empty()
            {
                return None;
            }
            positions.extend(
                s.fields
                    .iter()
                    .filter(|(k, v, _)| k == "drawindexed" && v == "auto")
                    .map(|(_, _, r)| r.start),
            );
        } else {
            let switch = self.switch(s, "ib")?;
            if switch.tail_auto || !self.variants(p)?.edits.is_empty() {
                return None;
            }
            for arm in switch.arms {
                let b = &arm.entry;
                if arm.keys != ["run", "ib", "drawindexed"]
                    || b.value("run") != SKIN
                    || b.value("drawindexed") != "auto"
                    || b.value("ib")
                        .strip_prefix(&format!("resource{part}ib."))?
                        .parse::<u32>()
                        .is_err()
                {
                    return None;
                }
                positions.push(b.one("drawindexed")?.1.start);
            }
        }
        if positions.len() < 2 {
            return None;
        }
        positions
            .into_iter()
            .map(|off| {
                let at = self.data[..off].iter().rposition(|b| *b == 10)? + 1;
                Some(Site::Insert { at, call: true })
            })
            .collect()
    }

    // The historical Caesar_d1e7ada6a export uses 20955a67 for Hair A and
    // c1f1e12f for Body A. Other records also mention 20955a67 on Body.
    // Disambiguate only the complete pair with both sets of verified draws.
    fn paired_hair(&self, s: &Section, audit: &Audit) -> Option<&'static [Target]> {
        let body = self.single("c1f1e12f")?;
        let mut chosen = None;
        for (hook, part, ib) in [
            (s, "caesarhaira", "7a8fa826"),
            (body, "caesarbodya", "92061e5e"),
        ] {
            self.plain(hook)?;
            let h = hook.value("hash");
            let v = hook.value("this");
            let list = TABLE.tex.get(h)?;
            if self.single(h)?.start != hook.start
                || hook.fields.len() != 2
                || !owner_matches(hook, list, audit)
                || hook.name != format!("textureoverride{part}normalmap")
                || v != format!("resource{part}normalmap")
                || self.get(v)?.value("filename") != format!("{part}normalmap.dds")
            {
                return None;
            }
            let t = list.iter().find(|t| t.ib == ib)?;
            self.repeated_sites(*t, v)?;
            if hook.start == s.start {
                chosen = Some(std::slice::from_ref(t));
            }
        }
        chosen
    }
}

impl Model<'_> {
    // Check an AGL wrapper without changing it. In particular its final
    // priority and activation lines must stay outside the inner selector.
    fn manager_rows(&self, s: &Section, gate: &str) -> Option<Vec<String>> {
        let lines = self.lines(s)?;
        let [first, hash, inner @ .., end] = lines.as_slice() else {
            return None;
        };
        if first != gate
            || hash.replace([' ', '\t'], "") != format!("hash={}", s.value("hash"))
            || end != "endif"
            || s.value("match_priority") != "0"
        {
            return None;
        }
        let inner = match inner {
            [rows @ .., last] if last.replace([' ', '\t'], "") == "$active=1" => rows,
            rows => rows,
        };
        let (priority, rows) = inner.split_last()?;
        if priority.replace([' ', '\t'], "") != "match_priority=0" {
            return None;
        }
        let mut depth = 0usize;
        for row in rows {
            if row.starts_with("if ") {
                depth += 1
            } else if row == "endif" {
                depth = depth.checked_sub(1)?
            } else if depth == 0 && (row.starts_with("else") || row.starts_with("elif ")) {
                return None;
            }
        }
        (depth == 0).then(|| rows.to_owned())
    }

    // Trails of Ink Body B now shares its diffuse and material IDs with
    // another mesh. Preserve its white/black switch and leave that mesh
    // alone. Asset recovery can supply the streams in a later pass.
    fn dress_maps(&self, audit: &Audit) -> Option<Edits> {
        let diffuse = self.single("487db3e0")?;
        let material = self.single("16a1fb10")?;
        let p = PROFILES.iter().find(|p| p.ib == "95de0d39")?;
        let gate = self.lines(diffuse)?.into_iter().next()?;
        let group = gate
            .strip_prefix(r"if $managed_slot_id == $\modmanageragl\group_")?
            .strip_suffix(r"\active_slot")?;
        group.parse::<u32>().ok()?;
        let declared = |name: &str| {
            self.all
                .iter()
                .filter(|s| s.name == "constants")
                .flat_map(|s| &s.fields)
                .filter(|(k, _, _)| k == name)
                .map(|(_, v, _)| v)
                .collect::<Vec<_>>()
        };
        let slots = declared("global $managed_slot_id");
        let [slot] = slots.as_slice() else {
            return None;
        };
        slot.parse::<u32>().ok()?;
        let choices = declared("global persist $dress");
        let [start] = choices.as_slice() else {
            return None;
        };
        if !matches!(start.as_str(), "0" | "1")
            || self
                .all
                .iter()
                .filter(|s| {
                    s.name.starts_with("key")
                        && s.value("type") == "cycle"
                        && s.value("$dress").replace([' ', '\t'], "") == "0,1"
                        && s.value("condition")
                            == format!("$active == 1 && {}", gate.strip_prefix("if ").unwrap_or(""))
                })
                .count()
                != 1
        {
            return None;
        }
        for (hook, role) in [(diffuse, "Diffuse"), (material, "MaterialMap")] {
            let [target] = TABLE.tex.get(hook.value("hash"))?.as_slice() else {
                return None;
            };
            if target.ib != p.ib
                || target.first != "48399"
                || target.role != role
                || !owner_matches(hook, &[*target], audit)
                || audit.override_ids.contains(target.hash)
                || self.by_hash.contains_key(target.hash)
            {
                return None;
            }
        }
        let rows = self.manager_rows(diffuse, &gate)?;
        let mut tail = rows.as_slice();
        let choice = Choice::read(&mut tail, SelectorKind::Alias)?;
        let white = choice.values.get(&0)?;
        let black = choice.values.get(&1)?;
        if !tail.is_empty()
            || choice.variable != "$dress"
            || choice.values.len() != 2
            || white != "resourceyixuanskinbodybdiffusewhite"
            || black != "resourceyixuanskinbodybdiffuseblack"
        {
            return None;
        }
        let mat = material.value("this");
        if self.manager_rows(material, &gate)?.len() != 1
            || mat != "resourceyixuanskinbodybmaterialmap"
            || ![white.as_str(), black.as_str(), mat]
                .into_iter()
                .all(|v| self.valid_texture(v))
        {
            return None;
        }
        let skin = self.single(p.blend)?;
        let uv = self.single(p.uv)?;
        let output = self.single(p.output)?;
        for hook in [skin, uv, output] {
            self.manager_rows(hook, &gate)?;
        }
        let n = self.count(p, skin.value("vb0"), skin.value("vb2"), uv.value("vb1"))?;
        if skin.value("handling") != "skip"
            || draw_count(skin.value("draw"))? != n
            || self.stream(uv.value("vb1"), &[migrate::width(p.layout()?.1)])? != n
            || numeric(output.value("override_vertex_count"))? != n
            || !(40..=128).contains(&numeric(output.value("override_byte_stride"))?)
        {
            return None;
        }
        let ids = self.by_hash.get(p.ib)?;
        if ids.len() != p.parts.len() + 1 {
            return None;
        }
        let mut seen = HashSet::new();
        let mut high = 0;
        let mut at = None;
        let mut common = false;
        for &idx in ids {
            let part = self.get(&self.all[idx].name)?;
            let commands = self.manager_rows(part, &gate)?;
            if !part.has("match_first_index") {
                if common
                    || commands.len() != 1
                    || part.value("handling") != "skip"
                    || part.value("$active") != "1"
                {
                    return None;
                }
                common = true;
                continue;
            }
            let start = self.part_matches(p, part)?;
            if !seen.insert(start) || part.value("run") != SKIN {
                return None;
            }
            high = high.max(self.indices(part.value("ib"), part)?);
            if start == 48399 {
                let [first, run, ib, draw] = commands.as_slice() else {
                    return None;
                };
                if !first.starts_with("match_first_index")
                    || !run.starts_with("run")
                    || !ib.starts_with("ib")
                    || !draw.starts_with("drawindexed")
                    || part.value("drawindexed").replace([' ', '\t'], "") != "15021,0,0"
                {
                    return None;
                }
                at = Some(
                    self.data[..part.one("drawindexed")?.1.start]
                        .iter()
                        .rposition(|b| *b == 10)?
                        + 1,
                );
            }
        }
        if !common || seen.len() != p.parts.len() || high.checked_add(1)? != n {
            return None;
        }
        let at = at?;
        let nl = self.eol;
        let block = format!(
            "    if $dress == 0{nl}        Resource\\ZZMI\\Diffuse = ref {white}{nl}    elif $dress == 1{nl}        Resource\\ZZMI\\Diffuse = ref {black}{nl}    endif{nl}    Resource\\ZZMI\\MaterialMap = ref {mat}{nl}    run = CommandList\\ZZMI\\SetTextures{nl}"
        );
        let mut edits = vec![(at..at, block)];
        self.retire(diffuse, &mut edits)?;
        self.retire(material, &mut edits)?;
        Some(edits)
    }
}

pub(crate) fn apply(
    path: &Path,
    data: &mut Vec<u8>,
    audit: &mut Audit,
    staged: &[(PathBuf, Vec<u8>)],
) {
    let Some(dir) = path.parent() else { return };
    let mut all = sections(data);
    if all.iter().any(|s| s.value("hash") == "487db3e0")
        && let Some(fix) = Model::new(dir, data, &all, staged).dress_maps(audit)
        && splice(data, fix)
    {
        audit.report.lines.push("Change   Yixuan Trails of Ink · restored the dress selector and material before the Body B draw inside its manager slot".into());
        audit.report.fixes += 1;
        all = sections(data);
    }
    let candidates = all
        .iter()
        .filter(|s| s.name.starts_with("textureoverride") && (s.has("run") || s.has("this")))
        .filter_map(|s| TABLE.tex.get(s.value("hash")))
        .flatten()
        .filter(|t| t.role == "NormalMap")
        .map(|t| t.ib)
        .collect::<std::collections::BTreeSet<_>>();
    for ib in candidates {
        let Some(p) = PROFILES.iter().find(|p| p.ib == ib) else {
            continue;
        };
        let model = Model::new(dir, data, &all, staged);
        if !model.by_hash.contains_key(p.ib) {
            continue;
        }
        let mut merged = false;
        let mut aliases = vec![];
        for s in &all {
            if !s.name.starts_with("textureoverride") {
                continue;
            }
            let Some(rows) = TABLE.tex.get(s.value("hash")) else {
                continue;
            };
            if !rows.iter().any(|r| r.ib == ib && r.role == "NormalMap") {
                continue;
            }
            merged |= s.has("run");
            if model.plain(s).is_some()
                && s.fields.len() == 2
                && model.valid_texture(s.value("this"))
                && owner_matches(s, rows, audit)
            {
                aliases.push(s)
            }
        }
        let fix = if merged {
            model.selector_maps(p,audit).map(|(data,aliases)|(data,format!("matched normal maps {aliases} to the active draws and preserved the texture selectors")))
        } else if !aliases.is_empty() {
            model.visibility_hook(p).map(|data|(data,"moved the automatic draw inside the visible option and preserved its hidden choice".to_owned()))
                .or_else(||model.indexed_listener(p,&aliases).map(|data|(data,"reconnected the old indexed mesh to its current texture listener".to_owned())))
        } else {
            None
        };
        if let Some((bytes, detail)) = fix {
            *data = bytes;
            all = sections(data);
            audit
                .report
                .lines
                .push(format!("Change   {} · {detail}", p.label));
            if !merged {
                audit.report.draw_fixes += 1;
            }
            audit.report.fixes += 1;
        }
    }
    let model = Model::new(dir, data, &all, staged);
    let mut edits = vec![];
    let mut notes = vec![];
    let mut maps = BTreeMap::<_, Vec<_>>::new();
    let mut claimed = HashMap::new();
    let mut ambiguous = HashSet::new();
    let mut seen = HashSet::new();
    let astra = model.single("34aad3b4").is_some_and(|s| {
        s.name == "textureoverrideastrahairadiffuse" && s.value("this").ends_with("diffuse")
    });
    if astra && let Some(fix) = model.astra_pair(audit) {
        notes.push("Astra · routed separate Hair and Legs diffuse images to the matching draws, restored original lighting".to_owned());
        edits.extend(fix);
    }
    for s in &all {
        if !s.name.starts_with("textureoverride") {
            continue;
        }
        let h = s.value("hash");
        if let Some(&(to, offsets)) = TABLE.ib.get(h) {
            if seen.insert(h)
                && let Some(fix) = model.recolour_index(h, to, offsets, audit)
            {
                notes.push(format!("Reconnected texture-only index {h} → {to}"));
                edits.extend(fix);
            }
            continue;
        }
        let Some(slots) = model.targets(s, audit) else {
            continue;
        };
        if astra && matches!(h, "34aad3b4" | "da673df0") {
            continue;
        }
        // Two resolutions can have partially overlapping part lists. Do not
        // let iteration order pick which image wins a shared draw.
        for t in slots {
            let key = (t.ib, t.first, t.role);
            if let Some(other) = claimed.insert(key, s)
                && (s.value("this").is_empty() || !model.same_source(other, s))
            {
                ambiguous.insert(key);
            }
        }
        // Same destination hash does not mean same scope. Many unrelated
        // normal maps now share one generic texture, even on a single avatar.
        let parts = slots.iter().map(|t| (t.ib, t.first)).collect::<Vec<_>>();
        maps.entry((slots[0].hash, slots[0].role, parts))
            .or_default()
            .push((s, slots));
    }
    let mut pending = Routes::new();
    for ((hash, role, _), values) in maps {
        let (first, targets) = values[0];
        if targets
            .iter()
            .any(|t| ambiguous.contains(&(t.ib, t.first, t.role)))
        {
            continue;
        }
        let value = first.value("this");
        let direct = direct_allowed(targets, audit)
            && !audit.override_ids.contains(hash)
            && !model.by_hash.contains_key(hash)
            && values.iter().all(|(_, rows)| rows.iter().all(|t| t.direct));
        if !single_owner(targets, direct)
            || !(owner_matches(first, targets, audit)
                || direct && targets.iter().any(|t| audit.override_ids.contains(t.ib)))
        {
            continue;
        }
        if first.has("run")
            && values.len() == 1
            && targets.len() == 1
            && let Some((fix, n)) = model.shared_variant_map(first, targets[0], audit)
        {
            notes.push(format!(
                "{} · bound one verified normal map on all {n} presets",
                first.name
            ));
            edits.extend(fix);
            continue;
        }
        if value.is_empty()
            && values.len() == 1
            && let Some(fix) = model.local_toggle(first, targets, audit).or_else(|| {
                if targets.len() == 1 {
                    model.conditional(first, targets[0], audit)
                } else {
                    None
                }
            })
        {
            notes.push(format!(
                "{} · preserved texture cycles on {} matching indexed part(s)",
                first.name,
                targets.len()
            ));
            edits.extend(fix);
            continue;
        }
        if !values.iter().all(|(s, _)| {
            model.get(&s.name).is_some()
                && model.plain(s).is_some()
                && s.fields.len() == 2
                && model.valid_texture(s.value("this"))
                && model.same_source(first, s)
        }) {
            continue;
        }
        if direct {
            let mut fix = vec![(first.one("hash").unwrap().1, hash.into())];
            if values
                .iter()
                .skip(1)
                .any(|(s, _)| model.retire(s, &mut fix).is_none())
            {
                continue;
            }
            notes.push(format!(
                "{} · {} → {hash} · {role} has the same recipients",
                first.name,
                first.value("hash")
            ));
            edits.extend(fix);
            continue;
        }
        if audit.override_ids.contains(hash) || model.by_hash.contains_key(hash) {
            // A low-resolution alias can coexist with the current high-res
            // mapping. Scope it only if both point to the identical image.
            if !model.single(hash).is_some_and(|active| {
                (active.fields.len() == 2
                    || role == "Diffuse"
                        && active.fields.len() == 3
                        && active.value("match_priority") == "1"
                        && targets.iter().all(|t| {
                            !t.direct
                                && t.first == "0"
                                && PROFILES
                                    .iter()
                                    .any(|p| p.ib == t.ib && p.label.ends_with(" Face"))
                        }))
                    && model.plain(active).is_some()
                    && model.valid_texture(active.value("this"))
                    && model.same_source(first, active)
            }) {
                continue;
            }
        }
        let Some(mut sites) = targets.iter().try_fold(Vec::new(), |mut acc, &t| {
            if let Some(site) = model.destination(t, value, audit, false) {
                acc.push(site)
            } else {
                acc.extend(model.repeated_sites(t, value)?);
            }
            Some(acc)
        }) else {
            continue;
        };
        sites.retain(|site| *site != Site::Inactive);
        if sites.is_empty() {
            continue;
        }
        if sites
            .iter()
            .any(|site| !matches!(site, Site::New { skin: true, .. }))
            && sites
                .iter()
                .any(|site| matches!(site, Site::New { skin: true, .. }))
        {
            // The early recolour exporter used hashed filenames and only
            // listened to selected parts of a shared atlas. Keep that scope.
            if role != "NormalMap"
                || !sites.iter().all(|s| matches!(s, Site::New { .. }))
                || !model.get(value).is_some_and(|s| {
                    s.value("filename")
                        .starts_with(&format!("{}-", first.value("hash")))
                })
                || all.iter().any(|s| {
                    s.has("ib") || s.has("draw") || s.has("drawindexed") || s.has("handling")
                })
            {
                continue;
            }
            sites.retain(|site| matches!(site, Site::New { skin: false, .. }));
        }
        if sites.iter().any(|site| {
            pending
                .get(site)
                .and_then(|v| v.get(role))
                .is_some_and(|v| *v != value)
        }) {
            continue;
        }
        let mut fix = vec![];
        if values
            .iter()
            .any(|(s, _)| model.retire(s, &mut fix).is_none())
        {
            continue;
        }
        edits.extend(fix);
        let part_count = sites.len();
        let bound = sites.iter().all(|s| *s == Site::Bound);
        for site in sites {
            if site != Site::Bound {
                pending.entry(site).or_default().insert(role, value);
            }
        }
        let sources = values
            .iter()
            .map(|(s, _)| s.value("hash"))
            .collect::<Vec<_>>()
            .join(", ");
        notes.push(if bound {
            format!("Retired obsolete {role} alias {sources} · already bound to {part_count} active indexed part(s)")
        }else{
            format!("Scoped {role} {sources} to {part_count} matching indexed part(s)")
        });
    }
    model.emit(pending, &mut edits);
    if edits.is_empty() {
        return;
    }
    if !splice(data, edits) {
        audit
            .report
            .issue("Overlapping texture slots left unchanged.");
        return;
    }
    for msg in notes {
        audit.report.lines.push(format!("Change   {msg}"));
        audit.report.fixes += 1;
    }
}

// Some exports put every old map into Textures/Texture.ini and a separate
// INI per mesh. Resource names are local to each INI. A global replacement
// would override the same default normal map used by many other agents.
struct SplitMap {
    source: usize,
    dest: usize,
    old: String,
    ib: &'static str,
    offsets: Vec<&'static str>,
    remove: Edits,
    insert: Edits,
}

fn relative_image(root: &Path, dir: &Path, image: &Path) -> Option<PathBuf> {
    if !dir.starts_with(root) || !image.starts_with(root) {
        return None;
    }
    let common = dir
        .ancestors()
        .find(|ancestor| image.starts_with(ancestor))?;
    let mut path = PathBuf::new();
    for _ in dir.strip_prefix(common).ok()?.components() {
        path.push("..")
    }
    path.push(image.strip_prefix(common).ok()?);
    if path.to_str()?.contains([';', ':', '\n', '\r', '"'])
        || dir.join(&path).canonicalize().ok() != Some(image.to_owned())
    {
        return None;
    }
    Some(path)
}

// The same historical pair can be exported into Textures, Body and Hair
// INIs. All branches and both images must resolve before moving either.
fn split_pair(models: &[Model<'_>], source: usize, audit: &Audit) -> Option<Vec<SplitMap>> {
    let src = &models[source];
    if audit.override_ids.contains(DEFAULT_NORMAL) {
        return None;
    }
    let mut plans = vec![];
    for (old, ib, part) in [
        ("20955a67", "7a8fa826", "caesarhaira"),
        ("c1f1e12f", "92061e5e", "caesarbodya"),
    ] {
        let hook = src.single(old)?;
        src.plain(hook)?;
        let value = hook.value("this");
        let target = *TABLE.tex.get(old)?.iter().find(|t| t.ib == ib)?;
        if src.by_hash.contains_key(ib)
            || hook.fields.len() != 2
            || hook.name != format!("textureoverride{part}normalmap")
            || value != format!("resource{part}normalmap")
            || !src.valid_texture(value)
            || !owner_matches(hook, &[target], audit)
            || audit.bindings.get(value) != Some(&1)
            || audit.resource_refs.get(value) != Some(&1)
            || models
                .iter()
                .enumerate()
                .any(|(i, m)| i != source && m.by_hash.contains_key(old))
        {
            return None;
        }
        let res = src.get(value)?;
        let name = res.value("filename");
        if name != format!("{part}normalmap.dds") {
            return None;
        }
        let image = legacy::asset(src.dir, res, ".dds")?;
        if audit.files.get(name)?.as_slice() != std::slice::from_ref(&image) {
            return None;
        }
        let mut recipients = models
            .iter()
            .enumerate()
            .filter(|(_, m)| m.by_hash.contains_key(ib));
        let (dest, mesh) = recipients.next()?;
        if recipients.next().is_some() {
            return None;
        }
        let alias = format!("resourcemodstationmap{old}");
        if audit.names.contains(&alias) || audit.bindings.contains_key(&alias) {
            return None;
        }
        let mut routes = Routes::new();
        for site in mesh.verified_repeated(target, value)? {
            routes.entry(site).or_default().insert(target.role, &alias);
        }
        let mut remove = vec![];
        src.retire(hook, &mut remove)?;
        let file = relative_image(&audit.root, mesh.dir, &image)?;
        let mut insert = vec![];
        mesh.emit(routes, &mut insert);
        let at = mesh.data.len();
        let nl = mesh.eol;
        insert.push((
            at..at,
            format!("{nl}[{alias}]{nl}filename = {}{nl}", file.to_str()?),
        ));
        plans.push(SplitMap {
            source,
            dest,
            old: old.into(),
            ib,
            offsets: vec![target.first],
            remove,
            insert,
        });
    }
    Some(plans)
}

fn split_map(models: &[Model<'_>], source: usize, s: &Section, audit: &Audit) -> Option<SplitMap> {
    let src = &models[source];
    let old = s.value("hash");
    let targets = TABLE.tex.get(old)?;
    let ib = targets.first()?.ib;
    if targets
        .iter()
        .any(|t| t.role != "NormalMap" || t.ib != ib || audit.override_ids.contains(t.hash))
        || src.by_hash.contains_key(ib)
        || !owner_matches(s, targets, audit)
        || s.name != format!("textureoverride_{old}")
        || s.value("this") != format!("resource_texture_{old}")
        || s.fields.len() != 2
        || src.single(old)?.start != s.start
        || audit.bindings.get(s.value("this")) != Some(&1)
        || audit.resource_refs.get(s.value("this")) != Some(&1)
    {
        return None;
    }
    src.plain(s)?;
    let res = src.get(s.value("this"))?;
    src.plain(res)?;
    let name = res.value("filename");
    let prefix = name.strip_suffix(&format!("_{old}_normalmap.dds"))?;
    if res.fields.len() != 1 || prefix.len() != 8 || prefix != ib && TABLE.ib.get(prefix)?.0 != ib {
        return None;
    }
    let image = legacy::asset(src.dir, res, ".dds")?;
    if !assets::image(&image) || audit.files.get(name)?.as_slice() != std::slice::from_ref(&image) {
        return None;
    }
    let mut candidates = models
        .iter()
        .enumerate()
        .filter(|(_, m)| m.by_hash.contains_key(ib));
    let (dest, mesh) = candidates.next()?;
    if candidates.next().is_some()
        || models
            .iter()
            .enumerate()
            .any(|(i, m)| i != source && m.by_hash.contains_key(old))
    {
        return None;
    }
    let profile = PROFILES.iter().find(|p| {
        p.ib == ib
            && mesh.single(p.blend).is_some()
            && mesh.single(p.uv).is_some()
            && mesh.single(p.output).is_some()
    })?;
    let skin = mesh.single(profile.blend)?;
    let n = mesh.count(
        profile,
        skin.value("vb0"),
        one_value(skin, "vb2")?,
        mesh.single(profile.uv)?.value("vb1"),
    )?;
    let draws = mesh.draws(profile)?;
    if !draws.complete
        || draws.high >= n
        || draw_count(skin.value("draw"))? != n
        || draws.parts.iter().any(|p| {
            !p.hook.name.starts_with(&format!("textureoverride{prefix}"))
                || p.hook.start != p.body.start
        })
    {
        return None;
    }
    let file = relative_image(&audit.root, mesh.dir, &image)?;
    let alias = format!("resourcemodstationmap{old}");
    if audit.names.contains(&alias) || audit.bindings.contains_key(&alias) {
        return None;
    }
    let mut routes = Routes::new();
    let mut offsets = vec![];
    for &t in targets {
        let site = mesh.destination(t, &alias, audit, true)?;
        if !matches!(site, Site::Insert { call: true, .. }) {
            return None;
        }
        routes.entry(site).or_default().insert(t.role, &alias);
        offsets.push(t.first);
    }
    let mut remove = vec![];
    src.retire(s, &mut remove)?;
    // If the file contains only moved maps, keep its image declarations.
    // Leaving an empty INI would itself trigger a damaged-file diagnostic.
    if src.all.iter().any(|other| {
        other.is_override()
            && TABLE
                .tex
                .get(other.value("hash"))
                .is_none_or(|rows| rows[0].role != "NormalMap")
    }) {
        src.retire(res, &mut remove)?;
    }
    let mut insert = vec![];
    mesh.emit(routes, &mut insert);
    let at = mesh.data.len();
    let nl = mesh.eol;
    insert.push((
        at..at,
        format!("{nl}[{alias}]{nl}filename = {}{nl}", file.to_str()?),
    ));
    Some(SplitMap {
        source,
        dest,
        old: old.into(),
        ib,
        offsets,
        remove,
        insert,
    })
}

// ebac056e is a shared game default. Exporters can register a different
// image for that exact ID on several components of one outfit. The last
// global assignment then wins for all of them. Only move a complete set
// of simple, component-named maps with fully verified draws.
const DEFAULT_NORMAL: &str = "ebac056e";

#[derive(Default)]
struct NormalRoutes {
    edits: BTreeMap<usize, Edits>,
    notes: Vec<(usize, String)>,
}

fn conflicting_normals(models: &[Model<'_>], audit: &Audit) -> Option<NormalRoutes> {
    let mut result = NormalRoutes::default();
    let mut recipient = HashSet::new();
    let mut images = HashSet::new();
    let mut owner = None;
    for (i, model) in models.iter().enumerate() {
        let Some(ids) = model.by_hash.get(DEFAULT_NORMAL) else {
            continue;
        };
        let edits = result.edits.entry(i).or_default();
        let mut routes = Routes::new();
        for &idx in ids {
            let s = model.get(&model.all[idx].name)?;
            let value = s.value("this");
            model.plain(s)?;
            if s.fields.len() != 2 || !value.ends_with("anormalmap") || !model.valid_texture(value)
            {
                return None;
            }
            let component = s
                .name
                .strip_prefix("textureoverride")?
                .strip_suffix("anormalmap")?;
            let profile = PROFILES.iter().find(|p| {
                model.by_hash.contains_key(p.ib)
                    && p.label.replace(' ', "").eq_ignore_ascii_case(component)
            })?;
            let agent = profile.label.split_once(' ')?.0;
            if owner.replace(agent).is_some_and(|a| a != agent)
                || !recipient.insert(profile.ib)
                || models
                    .iter()
                    .filter(|m| m.by_hash.contains_key(profile.ib))
                    .count()
                    != 1
            {
                return None;
            }
            // A component may intentionally reuse its sibling's exact local
            // map. Require an explicit matching declaration for that sibling.
            let author = model.get(&format!(
                "textureoverride{}",
                value.strip_prefix("resource")?
            ))?;
            if author.value("hash") != DEFAULT_NORMAL || author.value("this") != value {
                return None;
            }
            let plan = model.plan(profile, false)?;
            if !plan.edits.is_empty() || plan.high + 1 != plan.n || !model.draws(profile)?.complete
            {
                return None;
            }
            let mut offsets = HashSet::new();
            for &t in
                TABLE.tex.values().flatten().filter(|t| {
                    t.hash == DEFAULT_NORMAL && t.ib == profile.ib && t.role == "NormalMap"
                })
            {
                if !offsets.insert(t.first) {
                    continue;
                }
                let site = model.destination(t, value, audit, false)?;
                match site {
                    Site::New { .. } | Site::Inactive => return None,
                    Site::Bound => {}
                    Site::Insert { .. } => {
                        routes.entry(site).or_default().insert(t.role, value);
                    }
                }
            }
            if offsets.len() != profile.parts.len() {
                return None;
            }
            images.insert(
                model
                    .dir
                    .join(model.get(value)?.value("filename").trim_matches('"'))
                    .canonicalize()
                    .ok()?,
            );
            model.retire(s, edits)?;
            let label = &profile.label;
            let count = offsets.len();
            result.notes.push((i,format!(
                "Change   {label} · bound {value} to {count} indexed part(s) to prevent a shared {DEFAULT_NORMAL} override"
            )));
        }
        model.emit(routes, edits);
    }
    (images.len() > 1).then_some(result)
}

pub(crate) fn link_package(
    configs: &mut [(PathBuf, Vec<u8>)],
    audit: &Audit,
    actions: &mut [Vec<String>],
    report: &mut Report,
    staged: &[(PathBuf, Vec<u8>)],
) -> bool {
    let duplicates = audit.override_ids.contains(DEFAULT_NORMAL)
        && audit
            .names
            .iter()
            .filter(|n| n.starts_with("textureoverride") && n.ends_with("anormalmap"))
            .take(2)
            .count()
            == 2;
    let split = configs.len() >= 2
        && audit.override_ids.iter().any(|h| {
            TABLE.tex.get(h.as_str()).is_some_and(|targets| {
                targets[0].role == "NormalMap"
                    && audit.names.contains(&format!("textureoverride_{h}"))
            })
        });
    let pair = configs.len() >= 2
        && audit.override_ids.contains("20955a67")
        && audit.override_ids.contains("c1f1e12f");
    if !split && !duplicates && !pair {
        return false;
    }
    let all = configs
        .iter()
        .map(|(_, data)| sections(data))
        .collect::<Vec<_>>();
    let models = configs
        .iter()
        .zip(&all)
        .map(|((path, data), items)| Model::new(path.parent().unwrap(), data, items, staged))
        .collect::<Vec<_>>();
    let mut plans = vec![];
    let mut owners = HashSet::new();
    for (i, model) in models.iter().enumerate() {
        if pair && let Some(matches) = split_pair(&models, i, audit) {
            for plan in matches {
                if !owners.insert((plan.ib, "0")) {
                    return false;
                }
                plans.push(plan);
            }
        }
        for s in model
            .all
            .iter()
            .filter(|s| s.name.starts_with("textureoverride_"))
        {
            if let Some(plan) = split_map(&models, i, s, audit) {
                if plan
                    .offsets
                    .iter()
                    .any(|&first| !owners.insert((plan.ib, first)))
                {
                    return false;
                }
                plans.push(plan);
            }
        }
    }
    let shared = if duplicates {
        conflicting_normals(&models, audit).unwrap_or_default()
    } else {
        NormalRoutes::default()
    };
    if plans.is_empty() && shared.notes.is_empty() {
        return false;
    }
    let mut edits = shared.edits;
    for plan in &mut plans {
        edits
            .entry(plan.source)
            .or_insert_with(Vec::new)
            .append(&mut plan.remove);
        edits
            .entry(plan.dest)
            .or_insert_with(Vec::new)
            .append(&mut plan.insert);
    }
    let mut changed = vec![];
    for (i, fix) in edits {
        let mut copy = configs[i].1.clone();
        if !splice(&mut copy, fix) {
            return false;
        }
        changed.push((i, copy));
    }
    for (i, copy) in changed {
        configs[i].1 = copy
    }
    for (i, note) in shared.notes {
        actions[i].push(note);
        report.fixes += 1;
    }
    for plan in plans {
        actions[plan.source].push(format!(
            "Change   Moved normal map {} to {} matching indexed part(s) in {}",
            plan.old,
            plan.offsets.len(),
            configs[plan.dest].0.file_name().unwrap().to_string_lossy()
        ));
        actions[plan.dest].push(format!(
            "Info   Bound normal map {} on {} at {} from the same package",
            plan.old,
            plan.ib,
            plan.offsets.join(", ")
        ));
        report.fixes += 1;
    }
    true
}

#[cfg(test)]
#[path = "draw_slots_tests.rs"]
mod tests;
