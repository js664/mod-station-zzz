//! Some old index buffers span several modern skeletons. Treat the entire
//! export (including all selector choices) as one conversion. A successful
//! hash update by an earlier release is not proof of compatible skinning.
use super::migrate::{ChangeSet, Revision};
use super::*;
use std::collections::BTreeMap;
#[path = "draw_component_mesh.rs"]
mod geometry;
use geometry::Rule;

struct Choice {
    selector: Option<(String, u32)>,
    streams: [String; 4],
    drawn: usize,
}

struct Export<'a> {
    retire: Vec<&'a Section>,
    choices: Vec<Choice>,
    textures: BTreeMap<&'static str, String>,
    active: Vec<String>,
    skin_texture: bool,
    effects: Vec<String>,
}

fn allowed(s: &Section, names: &[&str]) -> bool {
    s.fields.iter().all(|(k, _, _)| names.contains(&k.as_str()))
}

fn active_flag(k: &str) -> bool {
    k.strip_prefix("$active")
        .is_some_and(|tail| tail.bytes().all(|b| b.is_ascii_digit()))
}

fn binding(
    s: &Section,
    u: &Section,
    a: &Section,
    selector: Option<(String, u32)>,
) -> Option<Choice> {
    if s.value("handling") != "skip"
        || s.has("vb1") && s.value("vb1") != u.value("vb1")
        || s.has("checktextureoverride") && s.value("checktextureoverride") != "ib"
    {
        return None;
    }
    let streams = [
        s.value("vb0"),
        one_value(s, "vb2")?,
        u.value("vb1"),
        bound_index(a)?,
    ];
    if streams.iter().any(|r| {
        !r.starts_with("resource")
            || !r
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_'))
    }) {
        return None;
    }
    Some(Choice {
        selector,
        streams: streams.map(str::to_string),
        drawn: draw_count(s.value("draw"))?,
    })
}

fn slot(name: &str) -> Option<&'static str> {
    let name = name.strip_suffix('a').unwrap_or(name);
    ["Diffuse", "NormalMap", "LightMap", "MaterialMap"]
        .into_iter()
        .find(|&v| name == v.to_ascii_lowercase())
}

fn insert_texture(export: &mut Export, key: &'static str, value: String) -> Option<()> {
    if let Some(old) = export.textures.get(key) {
        return (*old == value).then_some(());
    }
    export.textures.insert(key, value);
    Some(())
}

impl<'a> Model<'a> {
    fn component_dds(&self, name: &str) -> Option<()> {
        let s = self.get(name)?;
        if !name.starts_with("resource") || s.fields.len() != 1 {
            return None;
        }
        let p = legacy::asset(self.dir, s, ".dds")?;
        use std::io::Read;
        let mut header = [0; 4];
        fs::File::open(p).ok()?.read_exact(&mut header).ok()?;
        (header == *b"DDS ").then_some(())
    }

    fn component_textures(
        &self,
        stem: &str,
        export: &mut Export<'a>,
        edits: &mut Edits,
    ) -> Option<()> {
        let prefix = format!("{stem}a");
        // Legacy resolution aliases use dotted names, but share the same
        // texture. Retire only plain aliases with the exact same binding.
        let mut aliases = Vec::new();
        for hook in self.all.iter().filter(|s| {
            s.name.starts_with("textureoverride")
                && s.name.contains('.')
                && s.name.ends_with(".1024")
        }) {
            let flat = hook.name.strip_suffix(".1024")?.replace('.', "");
            if !flat.starts_with(&prefix) {
                continue;
            }
            let full = self.get(&flat)?;
            self.plain(hook)?;
            if hook.fields.len() != 2
                || hook.one("this")?.0 != full.one("this")?.0
                || hook.value("hash").len() != 8
            {
                return None;
            }
            aliases.push(hook);
        }
        export.retire.extend(aliases);
        let mut commands = HashMap::new();
        for hook in self
            .all
            .iter()
            .filter(|s| s.name.starts_with(&prefix) && s.name != prefix)
        {
            let key = slot(hook.name.strip_prefix(&prefix)?)?;
            self.plain(hook)?;
            if hook.fields.len() != 2 || hook.value("hash").len() != 8 {
                return None;
            }
            if let Some((res, _)) = hook.one("this") {
                self.component_dds(res)?;
                insert_texture(export, key, format!("Resource\\ZZMI\\{key} = ref {res}"))?;
            } else {
                let name = hook.one("run")?.0;
                let cmd = self.get(name)?;
                if !name.starts_with("commandlist") || name.contains('\\') {
                    return None;
                }
                if let Some(prev) = commands.insert(name, key) {
                    if prev != key {
                        return None;
                    }
                } else {
                    // Keep the author's independent colour selector, replacing
                    // only 'this' assignments with per-draw texture bindings.
                    let mut first = true;
                    let mut closed = false;
                    let mut count = 0;
                    let mut waiting = false;
                    let mut var = None;
                    let mut options = HashSet::new();
                    for line in self.lines(cmd)? {
                        if closed {
                            return None;
                        }
                        let tight = line.replace([' ', '\t'], "");
                        if let Some((is_first, v, value)) = variants::selector(&tight) {
                            if first != is_first
                                || waiting
                                || !options.insert(value)
                                || var.replace(v.to_owned()).is_some_and(|old| old != v)
                            {
                                return None;
                            }
                            first = false;
                            waiting = true;
                        } else if tight == "endif" && !waiting && !first {
                            closed = true;
                        } else if let Some(resource) = tight.strip_prefix("this=") {
                            if !waiting {
                                return None;
                            }
                            self.component_dds(resource)?;
                            count += 1;
                            waiting = false;
                        } else {
                            return None;
                        }
                    }
                    if !closed || count < 2 {
                        return None;
                    }
                    for (field, _, r) in &cmd.fields {
                        if field != "this" {
                            continue;
                        }
                        let start = self.data[..r.start].iter().rposition(|b| *b == 10)? + 1;
                        edits.push((start..r.start, format!("    Resource\\ZZMI\\{key} = ref ")));
                    }
                }
                insert_texture(export, key, format!("run = {name}"))?;
            }
            export.retire.push(hook);
        }
        for cmd in commands.keys() {
            if self
                .callers(cmd)
                .iter()
                .any(|s| !export.retire.iter().any(|e| e.start == s.start))
            {
                return None;
            }
        }
        Some(())
    }

    fn component_index(&self, a: &Section, export: &mut Export, first: bool) -> Option<()> {
        let mut skin_texture = false;
        for (k, v, _) in &a.fields {
            match k.as_str() {
                "ib" | "hash" | "match_first_index" | "match_index_count" => (),
                "handling" if v == "skip" => (),
                "run" if v == "commandlistskintexture" => skin_texture = true,
                "run" if v == "commandlist\\zzmi\\settextures" => (),
                "drawindexed" if v == "auto" => (),
                key => {
                    let key = slot(key.strip_prefix("resource\\zzmi\\")?)?;
                    let res = v.strip_prefix("ref ")?;
                    self.component_dds(res)?;
                    let value = format!("Resource\\ZZMI\\{key} = ref {res}");
                    if !first && export.textures.get(key) != Some(&value) {
                        return None;
                    }
                    insert_texture(export, key, value)?;
                }
            }
        }
        if !first && skin_texture != export.skin_texture {
            return None;
        }
        export.skin_texture = skin_texture;
        Some(())
    }

    // Older exporters put the actual draw (and optionally a saved IB) on
    // the part, with a dormant Blend hook. Identify roles by source IDs.
    fn direct_export(&self, rev: &Revision) -> Option<Export<'a>> {
        let old = &rev.then;
        let skin = self.single(old.position)?;
        let uv = self.single(old.uv)?;
        let idle = self.single(old.blend)?;
        let limit = self.single(old.output)?;
        let ids = self.by_hash.get(old.ib)?;
        if ids.len() != 2 {
            return None;
        }
        let (mut common, mut part) = (&self.all[ids[0]], &self.all[ids[1]]);
        if common.has("match_first_index") {
            std::mem::swap(&mut common, &mut part);
        }
        let mut export = Export {
            retire: vec![skin, uv, idle, limit, common, part],
            choices: vec![],
            textures: BTreeMap::new(),
            active: vec![],
            skin_texture: false,
            effects: vec![],
        };
        for s in &export.retire {
            self.plain(s)?;
            if s.fields.iter().any(|(k, _, _)| {
                !matches!(k.as_str(), "ib" | "run" | "checktextureoverride") && s.one(k).is_none()
            }) {
                return None;
            }
        }
        if idle.fields.len() != 1
            || !allowed(skin, &["hash", "handling", "vb0", "vb2", "draw"])
            || !allowed(uv, &["hash", "vb1", "ps-t3", "ps-t4", "ps-t5", "ps-t6"])
            || !allowed(
                limit,
                &["hash", "override_vertex_count", "override_byte_stride"],
            )
            || common.value("handling") != "skip"
            || common.fields.len() != 2
            || part.value("match_first_index") != "0"
        {
            return None;
        }
        let choice = binding(skin, uv, part, None)?;
        let (draw, draw_at) = part.one("drawindexed")?;
        if draw != "auto" {
            let resource = self.get(&choice.streams[3])?;
            let width = mesh::index_width(resource)?;
            let path = legacy::asset(self.dir, resource, ".ib")
                .or_else(|| legacy::asset(self.dir, resource, ".buf"))?;
            let bytes = fs::metadata(path).ok()?.len();
            if draw.replace([' ', '\t'], "") != format!("{},0,0", bytes / width as u64) {
                return None;
            }
        }
        let mut ib = part.fields.iter().filter(|(k, _, _)| k == "ib");
        if ib.next()?.2.start >= draw_at.start {
            return None;
        }
        let alias = ib.next().map(|(_, v, _)| v.as_str());
        let slots = [
            ("ps-t3", "Diffuse"),
            ("ps-t4", "NormalMap"),
            ("ps-t5", "LightMap"),
            ("ps-t6", "MaterialMap"),
        ];
        for (k, v, r) in &part.fields {
            if r.start > draw_at.start && k != "ib" {
                return None;
            }
            match k.as_str() {
                "ib" | "hash" | "match_first_index" => (),
                key if alias == Some(key) && v == "ref ib" => (),
                "drawindexed" => (),
                "run"
                    if v == "commandlistskintexture"
                        && !export.skin_texture
                        && export.effects.is_empty() =>
                {
                    export.skin_texture = true
                }
                "checktextureoverride"
                    if slots.iter().any(|(name, _)| v == name && part.has(name)) =>
                {
                    ()
                }
                key if slots.iter().any(|(name, _)| key == *name) && export.effects.is_empty() => {
                    ()
                }
                "$\\rabbitfx\\brightness"
                    if export.effects.is_empty() && v.parse::<f32>().ok()?.is_finite() =>
                {
                    export.effects.push(format!("{k} = {v}"))
                }
                "ps-t17" if export.effects.len() == 1 => {
                    self.component_dds(v)?;
                    export.effects.push(format!("{k} = {v}"))
                }
                "run" if v == "commandlist\\rabbitfx\\run" && export.effects.len() == 2 => {
                    export.effects.push(format!("{k} = {v}"))
                }
                _ => return None,
            }
        }
        if !matches!(export.effects.len(), 0 | 3) {
            return None;
        }
        for (field, key) in slots {
            for s in [uv, part] {
                if !s.has(field) {
                    continue;
                }
                let res = s.value(field);
                if self.component_dds(res).is_none() {
                    use std::io::Read;
                    let image = self.get(res)?;
                    if !res.starts_with("resource") || image.fields.len() != 1 {
                        return None;
                    }
                    let mut sig = [0; 8];
                    fs::File::open(legacy::asset(self.dir, image, ".png")?)
                        .ok()?
                        .read_exact(&mut sig)
                        .ok()?;
                    if sig != *b"\x89PNG\r\n\x1a\n" {
                        return None;
                    }
                }
                insert_texture(
                    &mut export,
                    key,
                    format!("Resource\\ZZMI\\{key} = ref {res}"),
                )?;
            }
        }
        export.choices.push(choice);
        Some(export)
    }

    fn component_export(&self, rev: &Revision, edits: &mut Edits) -> Option<Export<'a>> {
        let (old, now) = (&rev.then, rev.now);
        let one = |ids: &[&str]| {
            let mut found = ids.iter().copied().filter(|h| self.by_hash.contains_key(h));
            let h = found.next()?;
            if found.any(|other| other != h) {
                return None;
            }
            self.single(h)
        };
        let skin = one(&[old.position, old.blend, now.position, now.blend])?;
        let uv = one(&[old.uv, now.uv])?;
        let limit = one(&[old.output, now.output])?;
        let stem = skin
            .name
            .strip_suffix("position")
            .or_else(|| skin.name.strip_suffix("blend"))?;
        let common = self.get(&format!("{stem}ib"))?;
        let part = self.get(&format!("{stem}a"))?;
        let ib = part.value("hash");
        if ![old.ib, now.ib].contains(&ib)
            || common.value("hash") != ib
            || self.by_hash.get(ib)?.len() != 2
            || part.value("match_first_index") != "0"
            || uv.name != format!("{stem}texcoord")
            || limit.name != format!("{stem}vertexlimitraise")
            || !allowed(
                limit,
                &["hash", "override_vertex_count", "override_byte_stride"],
            )
        {
            return None;
        }
        let mut export = Export {
            retire: vec![skin, uv, limit, common, part],
            choices: vec![],
            textures: BTreeMap::new(),
            active: vec![],
            skin_texture: false,
            effects: vec![],
        };
        for s in &export.retire {
            if s.start == skin.start && self.plain(s).is_none() {
                let lines = self
                    .lines(s)?
                    .into_iter()
                    .map(|l| l.replace([' ', '\t'], ""))
                    .collect::<Vec<_>>();
                if lines
                    != [
                        format!("hash={}", s.value("hash")),
                        "handling=skip".into(),
                        format!("vb2={}", s.one("vb2")?.0),
                        "ifdraw_type==1".into(),
                        format!("vb0={}", s.one("vb0")?.0),
                        format!("draw={}", s.one("draw")?.0.replace([' ', '\t'], "")),
                        "endif".into(),
                    ]
                {
                    return None;
                }
            } else {
                self.plain(s)?;
            }
        }
        for (key, value, _) in &skin.fields {
            if active_flag(key) {
                if value != "1" {
                    return None;
                }
                export.active.push(key.clone());
            }
        }
        self.component_textures(stem, &mut export, edits)?;
        if skin.has("run") {
            for s in [skin, uv, common, part] {
                if s.fields.iter().any(|(k, _, _)| {
                    !matches!(
                        k.as_str(),
                        "hash" | "run" | "match_first_index" | "match_index_count"
                    ) && (!active_flag(k) || s.start != skin.start)
                }) {
                    return None;
                }
                let cmd = self.get(s.one("run")?.0)?;
                export.retire.push(cmd);
            }
            let main = self.switch(skin, "draw")?;
            let tex = self.switch(uv, "vb1")?;
            let skip = self.switch(common, "handling")?;
            let parts = self.switch(part, "ib")?;
            if [&tex, &skip, &parts]
                .iter()
                .any(|s| s.selectors != main.selectors || s.tail_auto)
            {
                return None;
            }
            for (i, key) in main.selectors.into_iter().enumerate() {
                let a = &parts.arms.get(i)?;
                let s = &main.arms.get(i)?;
                let u = &tex.arms.get(i)?;
                let c = &skip.arms.get(i)?;
                if !(s.keys == ["handling", "vb0", "vb2", "draw"]
                    || s.keys == ["handling", "vb2", "vb0", "draw"]
                    || s.keys == variants::INDEXED_AND_SKIN
                    || s.keys == variants::SKIN_ONLY)
                    || u.keys != ["vb1"]
                    || c.entry.value("handling") != "skip"
                    || !(c.keys == ["handling", "drawindexed"] || c.keys == ["handling"])
                    || c.entry.has("drawindexed") && c.entry.value("drawindexed") != "auto"
                    || a.keys
                        .iter()
                        .any(|k| matches!(k.as_str(), "indexed" | "skin" | "end"))
                {
                    return None;
                }
                self.component_index(&a.entry, &mut export, i == 0)?;
                export
                    .choices
                    .push(binding(&s.entry, &u.entry, &a.entry, Some(key))?);
            }
        } else {
            if skin.fields.iter().any(|(k, _, _)| {
                !matches!(
                    k.as_str(),
                    "hash" | "handling" | "vb0" | "vb2" | "draw" | "if draw_type"
                ) && !active_flag(k)
            }) || !allowed(uv, &["hash", "vb1"])
                || !allowed(common, &["hash", "handling", "drawindexed"])
                || common.value("handling") != "skip"
                || common.value("drawindexed") != "auto"
            {
                return None;
            }
            self.component_index(part, &mut export, true)?;
            export.choices.push(binding(skin, uv, part, None)?);
        }
        Some(export)
    }
}

fn render(p: &Profile, export: &Export, counts: &[usize], stride: usize) -> Option<String> {
    use std::fmt::Write as _;
    let tag = format!("TextureOverrideModStation{}", p.label.replace(' ', ""));
    let max = counts.iter().max()?;
    let &(0, part_count) = p.parts.first()? else {
        return None;
    };
    let mut out = format!(
        "\n; Mod Station · verified component migration for {}\n[{tag}Blend]\nhash = {}\n",
        p.label, p.blend
    );
    for flag in &export.active {
        writeln!(out, "{flag} = 1").ok()?;
    }
    let mut tex = format!("\n[{tag}Texcoord]\nhash = {}\n", p.uv);
    let mut draw = format!(
        "\n[{tag}A]\nhash = {}\nmatch_first_index = 0\nmatch_index_count = {part_count}\n",
        p.ib
    );
    for (i, (choice, count)) in export.choices.iter().zip(counts).enumerate() {
        let [pos, skin, uv, ib] = &choice.streams;
        if let Some((var, val)) = &choice.selector {
            let prefix = if i == 0 { "if" } else { "else if" };
            for part in [&mut out, &mut tex, &mut draw] {
                writeln!(part, "{prefix} {var} == {val}").ok()?;
            }
        }
        writeln!(out,"    handling = skip\n    if DRAW_TYPE == 2 || DRAW_TYPE == 4\n        vb1 = {uv}\n        vb2 = {skin}\n        checktextureoverride = ib\n    elif DRAW_TYPE == 1\n        vb0 = {pos}\n        vb2 = {skin}\n        draw = {count}, 0\n    endif").ok()?;
        writeln!(tex, "    vb1 = {uv}").ok()?;
        draw.push_str("    handling = skip\n");
        if export.skin_texture {
            draw.push_str("    run = CommandListSkinTexture\n");
        }
        writeln!(draw, "    ib = {ib}").ok()?;
        for entry in export.textures.values() {
            writeln!(draw, "    {entry}").ok()?;
        }
        if !export.textures.is_empty() {
            draw.push_str("    run = CommandList\\ZZMI\\SetTextures\n");
        }
        for effect in &export.effects {
            writeln!(draw, "    {effect}").ok()?;
        }
        draw.push_str("    drawindexed = auto\n");
    }
    if export.choices.len() > 1 {
        for part in [&mut out, &mut tex, &mut draw] {
            part.push_str("endif\n");
        }
    }
    out += &tex;
    writeln!(out,"\n[{tag}VertexLimitRaise]\nhash = {}\noverride_vertex_count = {max}\noverride_byte_stride = {}",p.output,72+stride).ok()?;
    out += &draw;
    // The historical outfit doesn't supply the last 14 vertices in the new
    // body. Never draw the game's small second IB against that shorter stream.
    for &(start, count) in p.parts.iter().skip(1) {
        writeln!(out,"\n[{tag}Detail{start}]\nhash = {}\nmatch_first_index = {start}\nmatch_index_count = {count}\nhandling = skip\nib = null",p.ib).ok()?;
    }
    Some(out)
}

impl Model<'_> {
    fn component_plan(&self, rev: &Revision, rule: &Rule, target: &Profile) -> Option<ChangeSet> {
        if rev.then.parts.as_slice() != [(0, rule.indices)]
            || target.uv != rule.target_uv
            || target.skin_stride() != 32
            || self.by_name.keys().any(|name| {
                name.starts_with(&format!(
                    "textureoverridemodstation{}",
                    target.label.replace(' ', "").to_ascii_lowercase()
                ))
            })
        {
            return None;
        }
        if target.ib != rev.now.ib
            && [
                target.position,
                target.blend,
                target.uv,
                target.output,
                target.ib,
            ]
            .iter()
            .any(|h| self.by_hash.contains_key(h))
        {
            return None;
        }
        let stride = migrate::width(target.layout()?.1);
        let mut job = ChangeSet::default();
        let export = self.component_export(rev, &mut job.lines).or_else(|| {
            job.lines.clear();
            self.direct_export(rev)
        })?;
        let mut counts = vec![];
        let mut changes = 0;
        let mut budget = 128_000_000usize;
        let mut generated = HashMap::<&str, usize>::new();
        let mut native = false;
        for choice in &export.choices {
            let mut input: [Vec<u8>; 4] = Default::default();
            let mut width = 0;
            let mut n = 0;
            for (i, key) in choice.streams.iter().enumerate() {
                let s = self.get(key)?;
                self.plain(s)?;
                if s.fields.len() != 3
                    || s.value("type") != "buffer"
                    || self.all.iter().any(|x| {
                        !export.retire.iter().any(|e| e.start == x.start)
                            && x.fields
                                .iter()
                                .any(|(_, v, _)| v == key || v.strip_prefix("ref ") == Some(key))
                    })
                {
                    return None;
                }
                let ext = if i == 3 { ".ib" } else { ".buf" };
                let file = legacy::asset(self.dir, s, ext)
                    .or_else(|| legacy::asset(self.dir, s, ".buf"))?;
                let size = usize::try_from(fs::metadata(&file).ok()?.len()).ok()?;
                if size == 0 || size > 32_000_000 {
                    return None;
                }
                budget = budget.checked_sub(size)?;
                if i == 3 {
                    width = mesh::index_width(s)?;
                } else {
                    let step = [40, 32, 20][i];
                    if s.value("stride").parse::<usize>().ok()? != step || size % step != 0 {
                        return None;
                    }
                    if i == 0 {
                        n = size / step;
                    } else if size / step != n {
                        return None;
                    }
                }
                input[i] = fs::read(&file).ok()?;
                if input[i].len() != size {
                    return None;
                }
            }
            if choice.drawn != n {
                return None;
            }
            let signatures = std::cell::OnceCell::new();
            let pin = recipes::PACK.components.iter().find(|c| {
                c.source == rule.source
                    && &c.streams
                        == signatures.get_or_init(|| input.each_ref().map(|b| recipes::digest(b)))
            });
            let secondary = pin
                .and_then(|c| {
                    Some(geometry::Secondary {
                        label: c.secondary.as_deref()?,
                        first: c.first,
                        indices: &c.indices,
                    })
                })
                .or_else(|| {
                    if pin.is_some() || !self.by_hash.contains_key(rev.then.ib) {
                        return None;
                    }
                    geometry::detect_split(rule, &input[1])
                });
            let dst = if let Some(split) = secondary {
                let label = split.label;
                if export.choices.len() != 1 || stride != 20 || choice.selector.is_some() {
                    return None;
                }
                let head = PROFILES.iter().find(|p| p.label == label)?;
                if [head.blend, head.ib, head.uv, head.output, head.position]
                    .iter()
                    .any(|id| self.by_hash.contains_key(id))
                    || self.by_name.keys().any(|k| {
                        k.starts_with(&format!(
                            "textureoverridemodstation{}",
                            head.label.replace(' ', "").to_ascii_lowercase()
                        ))
                    })
                {
                    return None;
                }
                let (base, extra) = geometry::split(rule, &split, &input, width, n)?;
                let keys = ["Position", "Blend", "Texcoord", "Index"]
                    .map(|s| format!("ResourceModStationSplit{s}"));
                let mut appended = String::new();
                for (i, buf) in extra.data.into_iter().enumerate() {
                    if self.by_name.contains_key(keys[i].to_lowercase().as_str()) {
                        return None;
                    }
                    let f = tempfile::Builder::new()
                        .prefix(
                            [
                                "modstation-position-",
                                "modstation-blend-",
                                "modstation-uv-",
                                "modstation-index-",
                            ][i],
                        )
                        .suffix(if i == 3 { ".ib" } else { ".buf" })
                        .tempfile_in(self.dir)
                        .ok()?;
                    let field = if i == 3 {
                        format!("format = DXGI_FORMAT_R{}_UINT", width * 8)
                    } else {
                        format!("stride = {}", [40, 32, 20][i])
                    };
                    appended += &format!(
                        "\n[{}]\ntype = Buffer\n{field}\nfilename = {}\n",
                        keys[i],
                        f.path().file_name()?.to_str()?
                    );
                    job.files.push((f.path().to_owned(), buf));
                }
                let secondary = Export {
                    retire: vec![],
                    choices: vec![Choice {
                        selector: None,
                        streams: keys,
                        drawn: extra.count,
                    }],
                    textures: export.textures.clone(),
                    active: vec![],
                    skin_texture: export.skin_texture,
                    effects: export.effects.clone(),
                };
                appended += &render(head, &secondary, &[extra.count], 20)?;
                let end = self.data.len();
                job.lines.push((end..end, appended.replace('\n', self.eol)));
                job.notes.push(format!("Preserved {} custom hair vertices in a separate draw with normalized joint weights",extra.count));
                let mut base = base;
                base.changes += extra.changes;
                base
            } else {
                geometry::convert(rule, &input, width, n, stride, pin.is_some())?
            };
            if dst.native != 0 && dst.native + target.parts.first()?.1 != rule.indices {
                return None;
            }
            native |= dst.native > 0;
            counts.push(dst.count);
            changes += dst.changes;
            for (i, buf) in dst.data.into_iter().enumerate() {
                let key = &choice.streams[i];
                if let Some(&j) = generated.get(key.as_str()) {
                    if job.files[j].1 != buf {
                        return None;
                    }
                    continue;
                }
                if buf == input[i] && !(i == 2 && stride != 20) {
                    continue;
                }
                let s = self.get(key)?;
                let tag = ["position", "blend", "uv", "index"][i];
                let file = tempfile::Builder::new()
                    .prefix(&format!("modstation-{tag}-"))
                    .suffix(if i == 3 { ".ib" } else { ".buf" })
                    .tempfile_in(self.dir)
                    .ok()?;
                let path = file.path().to_owned();
                drop(file);
                let name = path.file_name()?.to_str()?.to_owned();
                job.lines.push((s.one("filename")?.1, name));
                if i == 2 && stride != 20 {
                    job.lines.push((s.one("stride")?.1, stride.to_string()));
                }
                generated.insert(key, job.files.len());
                job.files.push((path, buf));
            }
        }
        for section in &export.retire {
            self.retire(section, &mut job.lines)?;
        }
        let text = render(target, &export, &counts, stride)?.replace('\n', self.eol);
        let end = self.data.len();
        job.lines.push((end..end, text));
        if target.ib != rev.now.ib {
            job.notes.push(format!(
                "Separated the old {} draw into {}{}",
                rev.then.label,
                target.label,
                if native {
                    " and native head details"
                } else {
                    ""
                }
            ));
        }
        let variants = if counts.len() == 1 {
            String::new()
        } else {
            format!(" across {} variants", counts.len())
        };
        job.notes.push(format!(
            "{} · remapped {changes} joint references{variants} · {stride}-byte UVs · {} → {}",
            target.label, rev.then.ib, target.ib
        ));
        if !export.textures.is_empty() {
            job.notes.push(format!(
                "Scoped {} textures to the outfit draw",
                export.textures.len()
            ));
        }
        Some(job)
    }
}

fn candidates(model: &Model<'_>, rev: &Revision) -> (bool, bool) {
    let source = &rev.then;
    let now = rev.now;
    let present = |id: &str| model.by_hash.contains_key(id);
    let old = present(source.ib)
        && (present(source.position)
            || present(now.position)
            || present(source.blend)
            || present(now.blend));
    // Older builds already rewrote *all* hair hashes. Re-check the actual
    // bindings, even for files that look up to date in a hash-only scan.
    let partial = rev.split == "components"
        && present(now.ib)
        && !present(source.ib)
        && present(now.uv)
        && present(now.output)
        && (present(now.blend) || present(now.position));
    (old, partial)
}

pub(crate) fn relevant(hash: &str) -> bool {
    static HOOKS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
        migrate::HISTORY
            .iter()
            .filter(|rev| geometry::RULES.iter().any(|r| r.source == rev.then.uv))
            .flat_map(|r| [r.then.ib, r.now.ib])
            .collect()
    });
    HOOKS.contains(hash)
}

pub(crate) fn upgrade(
    path: &Path,
    data: &[u8],
    backup: &mut Backup,
    report: &mut Report,
) -> Option<Vec<u8>> {
    let all = sections(data);
    let model = Model::new(path.parent()?, data, &all, &backup.created);
    let mut plans = vec![];
    let mut rejected = Vec::new();
    for rule in geometry::RULES.iter() {
        let rev = migrate::HISTORY.iter().find(|r| r.then.uv == rule.source)?;
        let (old, partial) = candidates(&model, rev);
        if !old && !partial {
            continue;
        }
        let target = PROFILES.iter().find(|p| p.label == rule.target)?;
        if let Some(job) = model.component_plan(rev, rule, target) {
            plans.push((rev.then.ib, job));
        } else if old
            && (rev.split == "components"
                || [
                    rev.then.position,
                    rev.now.position,
                    rev.then.blend,
                    rev.now.blend,
                ]
                .iter()
                .any(|h| model.single(h).is_some_and(|s| s.has("run"))))
        {
            rejected.push(rev);
        }
    }
    if plans.is_empty() && rejected.is_empty() {
        return None;
    }
    let mut protected = HashSet::new();
    for rev in rejected {
        if plans.iter().any(|(id, _)| *id == rev.then.ib) || !protected.insert(rev.then.ib) {
            continue;
        }
        protected.insert(rev.now.ib);
        report.issue(format!(
            "{} · Cannot verify every skin and index branch. Kept historical draw IDs together.",
            rev.then.label
        ));
    }
    if plans.is_empty() {
        // A rejected part cannot fall back to another revision. Independently
        // validated draws elsewhere in the INI can still migrate.
        let mut independent = data.to_vec();
        migrate::upgrade_except(path, &mut independent, backup, report, &protected);
        return Some(independent);
    }
    let mut ids = HashSet::new();
    let mut edits = vec![];
    for (ib, job) in &mut plans {
        if !ids.insert(ib.to_owned()) {
            report.issue("Overlapping historical skeletons. Kept the original draws.");
            return Some(data.to_vec());
        }
        edits.append(&mut job.lines);
    }
    let mut after = data.to_vec();
    if !splice(&mut after, edits) {
        report.issue("Overlapping component overrides. Kept the original draws.");
        return Some(data.to_vec());
    }
    for (_, mut job) in plans {
        backup.created.append(&mut job.files);
        report
            .lines
            .push(format!("Change   {}", job.notes.join(" · ")));
        report.fixes += 1;
        report.draw_fixes += 1;
    }
    Some(after)
}

impl Model<'_> {
    /// Direct exports and old two-way toggles can have a separate layout
    /// from a merged outfit. This runs only after the parent has validated
    /// the draw and all its streams. Never touch another outfit's reader.
    pub(super) fn body_bindings(
        &self,
        skin: &Section,
        tex: &Section,
        n: usize,
        job: &mut ChangeSet,
    ) -> Option<()> {
        if !(12..=250_000).contains(&n) {
            return None;
        }
        let blend = self.get(one_value(skin, "vb2")?)?;
        let uv = self.get(one_value(tex, "vb1")?)?;
        let width = uv.value("stride").parse::<usize>().ok()?;
        if !matches!(width, 20 | 24) || blend.value("stride") != "32" {
            return None;
        }
        let read = |s: &Section, field: &str, stride: usize| {
            self.plain(s)?;
            if !s.name.starts_with("resource")
                || s.value("type") != "buffer"
                || s.fields.len() != 3
                || self.all.iter().any(|reader| {
                    reader.fields.iter().any(|(key, value, _)| {
                        (value == &s.name || value.strip_prefix("ref ") == Some(&s.name))
                            && (key != field
                                || reader.start != skin.start
                                    && (field != "vb1" || reader.start != tex.start))
                    })
                })
            {
                return None;
            }
            let path = legacy::asset(self.dir, s, ".buf")?;
            if fs::metadata(&path).ok()?.len() != (n * stride) as u64 {
                return None;
            }
            fs::read(path).ok()
        };
        let b = read(blend, "vb2", 32)?;
        let t = read(uv, "vb1", width)?;
        let (new_b, new_t, changes) = geometry::body_streams(&b, &t, n, width)?;
        for (res, tag, buffer, stride) in [(blend, "blend", new_b, 32), (uv, "uv", new_t, 24)] {
            if tag == "uv" && buffer == t {
                continue;
            }
            let file = tempfile::Builder::new()
                .prefix(&format!("modstation-{tag}-"))
                .suffix(".buf")
                .tempfile_in(self.dir)
                .ok()?;
            let path = file.path().to_owned();
            drop(file);
            job.lines
                .push((res.one("filename")?.1, path.file_name()?.to_str()?.into()));
            if res.value("stride") != stride.to_string() {
                job.lines.push((res.one("stride")?.1, stride.to_string()));
            }
            job.files.push((path, buffer));
        }
        job.notes.push(format!(
            "verified and remapped {changes} joint references · restored the 24-byte UV layout"
        ));
        Some(())
    }

    pub(super) fn previous_body(&self, p: &Profile) -> Option<ChangeSet> {
        if p.label != "Belle Body" || !self.by_hash.contains_key(p.output) {
            return None;
        }
        let hook = self.single(p.blend).or_else(|| self.single(p.position))?;
        let skin = self.resolve(hook, "draw")?;
        let tex = self.texture_source(p.uv)?;
        let res = self.get(tex.value("vb1"))?;
        // A current game profile is not on its own a reason to remap the
        // skin. Require the previous conversion's own private UV buffer.
        if !res.value("filename").starts_with("modstation-uv-") || res.value("stride") != "24" {
            return None;
        }
        let plan = self.plan(p, false)?;
        if !plan.edits.is_empty() || plan.high + 1 != plan.n {
            return None;
        }
        let mut job = ChangeSet::default();
        self.body_bindings(skin, tex, plan.n, &mut job)?;
        Some(job)
    }
}

#[cfg(test)]
#[path = "draw_component_tests.rs"]
mod tests;
