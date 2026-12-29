//! Configuration repairs for merged texture switches and split exports.
use super::*;

// An outfit tweak may ship only the second body diffuse. Original game
// bindings are a fallback for absent art, never a replacement for a file
// that is actually present. Keep the two skin branches and all their calls.
impl Model<'_> {
    pub(super) fn partial_skin(&self, audit: &Audit) -> Option<(Edits, String, HashSet<String>)> {
        if self.get("constants")?.value("global persist $skin") != "0" || !plain_package(self.data)
        {
            return None;
        }
        let mut files = audit.files.iter().filter(|(k, _)| texture(Path::new(k)));
        let (file, paths) = files.next()?;
        let [source] = paths.as_slice() else {
            return None;
        };
        let owner = file.strip_suffix("bodybdiffuse.dds")?;
        if files.next().is_some()
            || !ordinary_member(self.dir, source)
            || source.parent() != Some(self.dir)
            || !image(source)
            || audit
                .files
                .iter()
                .filter(|(k, _)| k.ends_with(".ini"))
                .flat_map(|(_, v)| v)
                .take(2)
                .count()
                > 1
        {
            return None;
        }
        let profile = |part: &str| {
            PROFILES
                .iter()
                .find(|p| p.label.eq_ignore_ascii_case(&format!("{owner} {part}")))
        };
        let body = profile("Body")?;
        let mask = profile("Mask")?;
        let face = profile("Face")?;
        if body.parts.len() != 2
            || mask.parts.len() != 1
            || self.single(face.ib)?.value("run") != "commandlistskintexture"
        {
            return None;
        }
        let mut edits = Vec::new();
        let mut removed = HashSet::new();
        let mut supplied = false;
        for (suffix, component, part, number) in [
            ("maska", mask, "maska", 0usize),
            ("bodya", body, "bodya", 0),
            ("bodyb", body, "bodyb", 1),
            ("faceadiffuse", face, "facea", 0),
            (".facea.diffuse.1024", face, "facea", 0),
        ] {
            let hook = self.get(&format!("textureoverride{owner}{suffix}"))?;
            let base = format!("resource{owner}{part}");
            if !unsigned_hash(hook) {
                return None;
            }
            let is_face = part == "facea";
            let is_mask = part == "maska";
            if is_face {
                if self.single(hook.value("hash"))?.start != hook.start {
                    return None;
                }
            } else {
                if hook.value("hash") != component.ib
                    || self.part_matches(component, hook)? != component.parts[number].0
                    || hook.value("ib") != format!("{base}ib")
                    || !hook.has("drawindexed")
                    || !hook
                        .fields
                        .iter()
                        .any(|(k, v, _)| k == "run" && v == "commandlistskintexture")
                {
                    return None;
                }
                let index = legacy::asset(self.dir, self.get(hook.value("ib"))?, ".ib")?;
                if !ordinary_member(self.dir, &index) {
                    return None;
                }
            }
            if !is_mask {
                let cycle = [
                    "if$skin==0".to_owned(),
                    "run=commandlistskintexture".to_owned(),
                    format!("ps-t3={base}diffuse"),
                    "elseif$skin==1".to_owned(),
                    "run=commandlistskintexture".to_owned(),
                    format!("ps-t3={base}diffuser"),
                    "endif".to_owned(),
                ];
                let rows = self
                    .lines(hook)?
                    .iter()
                    .map(|l| l.replace([' ', '\t'], ""))
                    .collect::<Vec<_>>();
                if !rows.windows(cycle.len()).any(|window| window == cycle) {
                    return None;
                }
            }
            let slots: &[(&str, &str)] = if is_mask {
                &[
                    ("ps-t3", "diffuse"),
                    ("ps-t4", "normalmap"),
                    ("ps-t4", "lightmap"),
                    ("ps-t6", "materialmap"),
                ]
            } else if is_face {
                &[("ps-t3", "diffuse"), ("ps-t3", "diffuser")]
            } else {
                &[
                    ("ps-t4", "normalmap"),
                    ("ps-t5", "lightmap"),
                    ("ps-t6", "materialmap"),
                    ("ps-t3", "diffuse"),
                    ("ps-t3", "diffuser"),
                ]
            };
            let bound = hook
                .fields
                .iter()
                .filter(|(key, _, _)| key.starts_with("ps-t"))
                .collect::<Vec<_>>();
            if bound.len() != slots.len() {
                return None;
            }
            for ((key, name, range), (slot, kind)) in bound.into_iter().zip(slots) {
                if key != slot
                    || *name != format!("{base}{kind}")
                    || audit.resource_refs.get(name) != Some(&(if is_face { 2 } else { 1 }))
                {
                    return None;
                }
                let res = self.get(name)?;
                if res.fields.len() != 1
                    || res.value("filename") != format!("{}.dds", &name[8..])
                    || self.lines(res)?.iter().any(|l| {
                        !l.starts_with("filename")
                            && !(l.starts_with("#####") && !l.contains(['=', '[', ']']))
                    })
                {
                    return None;
                }
                if res.value("filename") == file {
                    if part != "bodyb"
                        || *kind != "diffuse"
                        || legacy::asset(self.dir, res, ".dds")? != *source
                    {
                        return None;
                    }
                    supplied = true;
                } else {
                    if !self.missing(res, audit) {
                        return None;
                    }
                    self.line_note(range, &mut edits)?;
                    if removed.insert(name.clone()) {
                        self.retire(res, &mut edits)?;
                    }
                }
            }
        }
        if !supplied || removed.len() != 15 {
            return None;
        }
        let note = format!(
            "{owner} · kept the supplied Body B diffuse and all skin controls · restored game textures for {} absent maps",
            removed.len()
        );
        Some((edits, note, removed))
    }
}

impl Model<'_> {
    // Master-switched outfits sometimes omit a face map in one branch.
    // Only retire that missing map's own conditional override. The face
    // draw and shared switch must stay exactly as supplied by the author.
    pub(super) fn conditional_face(&self, s: &Section, name: &str, file: &str) -> Option<()> {
        let label = name.strip_prefix("resource")?;
        let kind = role(label)?;
        let part = label.strip_suffix(kind)?;
        let owner = part.strip_suffix("facea")?;
        let face = self.get(&format!("textureoverride{part}"))?;
        let index = s.value("match_priority");
        let cond = format!(r"if$\{owner}\master\swapvar=={index}");
        if !matches!(kind, "diffuse" | "materialmap")
            || !matches!(index, "0" | "1")
            || s.name != format!("textureoverride{label}")
            || file != format!("{label}.dds")
            || self.single(s.value("hash"))?.start != s.start
            || !self
                .lines(s)?
                .iter()
                .map(|line| line.replace([' ', '\t'], ""))
                .eq([
                    format!("hash={}", s.value("hash")),
                    format!("match_priority={index}"),
                    cond.clone(),
                    format!("this={name}"),
                    "endif".to_owned(),
                ])
            || !PROFILES.iter().any(|p| {
                p.ib == face.value("hash") && p.label.eq_ignore_ascii_case(&format!("{owner} Face"))
            })
            || face.value("match_priority") != index
            || face.value("match_first_index") != "0"
            || face.value("run") != "commandlistskintexture"
            || !self
                .lines(face)?
                .iter()
                .any(|l| l.replace([' ', '\t'], "") == cond)
        {
            return None;
        }
        Some(())
    }

    fn owned_cycle(&self, stem: &str) -> Option<(&Section, &Section)> {
        let hook = self.get(&format!("textureoverride{stem}"))?;
        let command = self.get(&format!("commandlist{stem}"))?;
        self.plain(hook)?;
        if !unsigned_hash(hook)
            || self.single(hook.value("hash"))?.start != hook.start
            || hook.fields.len() != 2
            || hook.value("run") != command.name
            || self.callers(&command.name).len() != 1
        {
            return None;
        }
        Some((hook, command))
    }

    fn complete_colours(&self, stem: &str, count: usize) -> Option<()> {
        let (_, cmd) = self.owned_cycle(stem)?;
        let (variable, arms) = self.map_arms(cmd, stem)?;
        if variable != "$swapvar" || arms.len() != count {
            return None;
        }
        for (i, arm) in arms.iter().enumerate() {
            let path = arm.file.as_deref()?;
            if arm.resource.name != format!("resource{stem}.{i}")
                || !path.file_stem()?.eq_ignore_ascii_case(stem)
                || !ordinary_member(self.dir, path)
                || !image(path)
            {
                return None;
            }
        }
        Some(())
    }

    // Two independent controllers can carry a copy of one colour switch.
    // The body controller owns its local maps, while the hair controller
    // references those names without a single local declaration.
    // Keep both keys independent and retire only the competing selector.
    fn copied_body_cycle(&self, body: &Model, audit: &Audit) -> Option<(Vec<u8>, String)> {
        if self.dir.parent() != body.dir.parent()
            || !self.dir.file_name()?.eq_ignore_ascii_case("hair")
            || !body.dir.file_name()?.eq_ignore_ascii_case("body")
        {
            return None;
        }
        let profile = PROFILES
            .iter()
            .find(|p| p.label.ends_with(" Body") && body.by_hash.contains_key(p.ib))?;
        let owner = profile.label.strip_suffix(" Body")?.to_ascii_lowercase();
        let hair = PROFILES
            .iter()
            .find(|p| p.label.eq_ignore_ascii_case(&format!("{owner} Hair")))?;
        if self.by_hash.contains_key(profile.ib)
            || !self.by_hash.contains_key(hair.ib)
            || body.by_hash.contains_key(hair.ib)
        {
            return None;
        }
        let stem = format!("{owner}bodyadiffuse");
        let (over, cmd) = self.owned_cycle(&stem)?;
        let (source, _) = body.owned_cycle(&stem)?;
        let own_count = self.cycle_width("$swapvar")?;
        let body_count = body.cycle_width("$swapvar")?;
        if own_count <= body_count || own_count > 128 || over.value("hash") != source.value("hash")
        {
            return None;
        }
        self.complete_colours(&format!("{owner}hairadiffuse"), own_count)?;
        body.complete_colours(&stem, body_count)?;
        let mut rows = Vec::new();
        for i in 0..own_count {
            let id = format!("resource{stem}.{i}");
            if self.by_name.contains_key(id.as_str())
                || audit.resource_refs.get(&id) != Some(&(1 + usize::from(i < body_count)))
            {
                return None;
            }
            let keyword = if i == 0 { "if" } else { "elseif" };
            rows.extend([format!("{keyword}$swapvar=={i}"), format!("this={id}")]);
        }
        rows.push("endif".into());
        if !self
            .lines(cmd)?
            .iter()
            .map(|l| l.replace([' ', '\t'], ""))
            .eq(rows)
            || audit.files.iter().any(|(name, files)| {
                name.starts_with(&stem) && files.iter().any(|p| p.starts_with(self.dir))
            })
        {
            return None;
        }
        let mut edits = Vec::new();
        self.retire(over, &mut edits)?;
        self.retire(cmd, &mut edits)?;
        let mut out = self.data.to_vec();
        let note = format!(
            "Change   {stem} · removed a conflicting body selector from the hair INI · kept {body_count} body and {own_count} hair choices on separate keys"
        );
        splice(&mut out, edits).then_some((out, note))
    }
}

pub(super) fn split_palette(
    first: (&Path, &[u8]),
    second: (&Path, &[u8]),
    audit: &Audit,
) -> Option<(usize, Vec<u8>, String)> {
    if first.0.file_name() != second.0.file_name() {
        return None;
    }
    let x = sections(first.1);
    let y = sections(second.1);
    let a = Model::new(first.0.parent()?, first.1, &x, &[]);
    let b = Model::new(second.0.parent()?, second.1, &y, &[]);
    a.copied_body_cycle(&b, audit)
        .map(|(data, note)| (0, data, note))
        .or_else(|| {
            b.copied_body_cycle(&a, audit)
                .map(|(data, note)| (1, data, note))
        })
}

// A remaining single-item cycle can still advertise unavailable old face
// options. Verify the default value, sole key and both resolution handlers.
// Leave the live option and the author's key, conditions and comments intact.
impl Model<'_> {
    pub(super) fn fixed_makeup(&self, audit: &Audit) -> Option<(Edits, String)> {
        if self.all.len() != 9 || !plain_package(self.data) {
            return None;
        }
        let constants = self.get("constants")?;
        let key = self.get("keymakeup")?;
        let present = self.get("present")?;
        let face = self.get("textureoverridefaceib")?;
        for s in [constants, key, present, face] {
            self.plain(s)?;
        }
        if constants.fields.len() != 2
            || constants.value("global persist $makeup") != "1"
            || constants.value("global $active") != "1"
            || key.fields.len() != 4
            || !key.has("key")
            || !key.has("condition")
            || key.value("type") != "cycle"
            || key.value("$makeup") != "1"
            || present.fields.len() != 1
            || present.value("post $active") != "0"
            || face.fields.len() != 3
            || !unsigned_hash(face)
            || face.value("run") != "commandlistskintexture"
            || face.value("$active") != "1"
        {
            return None;
        }
        let default = self
            .all
            .iter()
            .find(|s| s.name.ends_with("defaultheadadiffuse"))?;
        let owner = default
            .name
            .strip_prefix("resource")?
            .strip_suffix("defaultheadadiffuse")?;
        if !PROFILES.iter().any(|p| {
            p.label
                .split_once(' ')
                .is_some_and(|(agent, _)| agent.eq_ignore_ascii_case(owner))
        }) {
            return None;
        }
        let plain = self.get(&format!("resource{owner}headadiffuse"))?;
        let dark = self.get(&format!("resource{owner}headadiffuseblack"))?;
        let mut edits = Vec::new();
        for res in [default, plain, dark] {
            self.plain(res)?;
            if res.fields.len() != 1
                || res.value("filename") != format!("{}.dds", &res.name[8..])
                || audit.resource_refs.get(&res.name) != Some(&2)
            {
                return None;
            }
            if res.start == default.start {
                if !image(&legacy::asset(self.dir, res, ".dds")?) {
                    return None;
                }
            } else {
                if !self.missing(res, audit)
                    || audit
                        .files
                        .keys()
                        .any(|name| name.starts_with(&res.name[8..]))
                {
                    return None;
                }
                self.retire(res, &mut edits)?;
            }
        }
        for hook in [
            self.get("textureoverridemakeupdiffuse")?,
            self.get(&format!("textureoverride{owner}.facea.diffuse.1024"))?,
        ] {
            if !unsigned_hash(hook) || self.single(hook.value("hash"))?.start != hook.start {
                return None;
            }
            let mut rows = vec![format!("hash={}", hook.value("hash"))];
            for (i, res) in [(1, default), (0, plain), (2, dark)] {
                rows.extend([
                    format!("if$makeup=={i}"),
                    format!("this={}", res.name),
                    "endif".to_owned(),
                ]);
            }
            if !self
                .lines(hook)?
                .iter()
                .map(|line| line.replace([' ', '\t'], ""))
                .eq(rows)
            {
                return None;
            }
            let mut at = hook.start;
            let mut row = 0;
            for (i, line) in self.text(hook)?.split_inclusive('\n').enumerate() {
                if i > 0 && !line.split(';').next()?.trim().is_empty() {
                    if row >= 4 {
                        edits.push((at..at, "; Mod Station · unused face option · ".into()));
                    }
                    row += 1;
                }
                at += line.len();
            }
        }
        Some((edits,"Preserved the selected makeup and its key · retired two unavailable options outside the configured cycle".into()))
    }
}

// A merged export has a separate command list for each map. In particular,
// a colour key and the geometry switch can have unrelated selector counts.
// Work from the actual key, never the number of outfit directories.
struct MapArm<'a> {
    resource: &'a Section,
    condition: &'a Range<usize>,
    assignment: &'a Range<usize>,
    file: Option<PathBuf>,
}

fn equal_maps(a: &Path, b: &Path) -> Option<()> {
    let mut a = fs::File::open(a).ok()?;
    let mut b = fs::File::open(b).ok()?;
    let mut left = a.metadata().ok()?.len();
    if left != b.metadata().ok()?.len() || left > 128 * 1024 * 1024 {
        return None;
    }
    let (mut x, mut y) = ([0; 16384], [0; 16384]);
    while left != 0 {
        let n = left.min(x.len() as u64) as usize;
        a.read_exact(&mut x[..n]).ok()?;
        b.read_exact(&mut y[..n]).ok()?;
        if x[..n] != y[..n] {
            return None;
        }
        left -= n as u64;
    }
    Some(())
}

impl<'a> Model<'a> {
    // Limit this analysis to one canonical global, a contiguous key cycle
    // and flat comparisons. An independent assignment invalidates the proof.
    fn cycle_width(&self, variable: &str) -> Option<usize> {
        if variable.len() < 2
            || !variable.starts_with('$')
            || !variable[1..]
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return None;
        }
        let init = format!("global persist {variable}");
        if self.get("constants")?.value(&init) != "0" {
            return None;
        }
        let mut count = None;
        for s in self.all {
            for (key, value, _) in &s.fields {
                if !key.ends_with(variable) || key == &init && s.name == "constants" {
                    continue;
                }
                if value.starts_with('=')
                    && ["if ", "else if ", "elif "]
                        .iter()
                        .any(|p| key.starts_with(p))
                {
                    continue;
                }
                if key != variable
                    || count.is_some()
                    || !s.name.starts_with("key")
                    || s.value("type") != "cycle"
                    || !s.has("key")
                {
                    return None;
                }
                self.plain(s)?;
                let choices: Vec<_> = value.split(',').map(str::trim).collect();
                if choices.len() < 2
                    || choices
                        .iter()
                        .enumerate()
                        .any(|(i, v)| v.parse::<usize>() != Ok(i))
                {
                    return None;
                }
                count = Some(choices.len());
            }
        }
        count
    }

    fn map_arms(&self, command: &'a Section, stem: &str) -> Option<(String, Vec<MapArm<'a>>)> {
        let lines = self.lines(command)?;
        if !(5..=257).contains(&lines.len())
            || lines.len() != command.fields.len() + 1
            || lines.last()? != "endif"
            || command.fields.len() % 2 != 0
        {
            return None;
        }
        let variable = command.fields[0].0.strip_prefix("if ")?.trim().to_owned();
        let mut arms = Vec::new();
        for (i, pair) in command.fields.chunks_exact(2).enumerate() {
            let keyword = if i == 0 { "if" } else { "elseif" };
            let (key, resource, assignment) = &pair[1];
            let slot = resource
                .strip_prefix(&format!("resource{stem}."))?
                .parse::<usize>()
                .ok()?;
            if lines[i * 2].replace([' ', '\t'], "") != format!("{keyword}{variable}=={i}")
                || key != "this"
                || slot > i
                || !word(resource)
            {
                return None;
            }
            let res = self.get(resource)?;
            self.plain(res)?;
            let filename = res.value("filename");
            let rel = Path::new(filename);
            if res.fields.len() != 1
                || !(filename.ends_with(".dds") || filename.ends_with(".png"))
                || filename.contains(':')
                || !rel
                    .components()
                    .all(|v| matches!(v, Component::Normal(_) | Component::CurDir))
                || !rel.file_stem()?.to_str()?.starts_with(stem)
            {
                return None;
            }
            let path = self.dir.join(rel);
            let file = match path.symlink_metadata() {
                Ok(meta) if meta.is_file() && regular_path(self.dir, &path) => {
                    let ext = if filename.ends_with(".png") {
                        ".png"
                    } else {
                        ".dds"
                    };
                    Some(legacy::asset(self.dir, res, ext)?)
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::NotFound
                        && (path.parent()? == self.dir
                            || regular_path(self.dir, path.parent()?)) =>
                {
                    None
                }
                _ => return None,
            };
            arms.push(MapArm {
                resource: res,
                condition: &pair[0].2,
                assignment,
                file,
            });
        }
        Some((variable, arms))
    }

    // Only borrow a face image if every other numbered declaration points
    // at a distinct file and the complete files are identical, byte for byte.
    fn shared_face(&self, arms: &[MapArm], stem: &str, audit: &Audit) -> Option<(Edits, String)> {
        if !stem.ends_with("faceadiffuse") || arms.len() < 3 || arms.len() > 16 {
            return None;
        }
        let key = format!("{stem}.dds");
        let files = audit.files.get(&key)?;
        if files.len() + 1 != arms.len() {
            return None;
        }
        let mut seen = HashSet::new();
        let mut first: Option<(&Path, &Section)> = None;
        let mut missing = None;
        for (id, arm) in arms.iter().enumerate() {
            let name = &arm.resource.name;
            let path = Path::new(arm.resource.value("filename"));
            if *name != format!("resource{stem}.{id}")
                || path.file_name()?.to_str()? != key
                || audit.resource_refs.get(name) != Some(&1)
                || !self.dir.join(path.parent()?).is_dir()
            {
                return None;
            }
            if let Some(p) = arm.file.as_deref() {
                if !files.iter().any(|q| q == p) || !seen.insert(p) {
                    return None;
                }
                if let Some((peer, _)) = first {
                    if peer.parent() == p.parent() {
                        return None;
                    }
                    equal_maps(peer, p)?;
                } else {
                    first = Some((p, arm.resource));
                }
            } else if missing.replace(arm.resource).is_some() {
                return None;
            }
        }
        let res = missing?;
        let source = self.raw(first?.1, "filename")?;
        Some((
            vec![(res.one("filename")?.1, source.to_string())],
            format!(
                "[{}] · restored missing face texture from {} byte-identical preset files · {source}",
                res.name,
                seen.len()
            ),
        ))
    }

    fn unreachable_maps(
        &self,
        arms: &[MapArm],
        used: usize,
        stem: &str,
        audit: &Audit,
    ) -> Option<(Edits, String)> {
        if used >= arms.len() || arms[..used].iter().any(|a| a.file.is_none()) {
            return None;
        }
        let mut counts = HashMap::new();
        let mut edits = Vec::new();
        for arm in &arms[used..] {
            let res = arm.resource;
            if arm.file.is_some() || !self.missing(res, audit) {
                return None;
            }
            let slot = res.name.rsplit_once('.')?.1.parse::<usize>().ok()?;
            if slot < used
                || Path::new(res.value("filename")).file_stem()?.to_str()?
                    != format!("{stem}{slot}")
            {
                return None;
            }
            let count = counts.entry(&res.name).or_insert(0);
            *count += 1;
            if *count == 1 {
                self.retire(res, &mut edits)?;
            }
            for range in [arm.condition, arm.assignment] {
                let at = self.data[..range.start].iter().rposition(|b| *b == 10)? + 1;
                edits.push((at..at, "; Mod Station · unused colour · ".into()));
            }
        }
        if counts
            .iter()
            .any(|(name, n)| audit.resource_refs.get(*name) != Some(n))
        {
            return None;
        }
        Some((
            edits,
            format!(
                "{stem} · preserved all {used} selectable colours and retired {} unreachable missing maps",
                counts.len()
            ),
        ))
    }

    // Missing hair normal maps also occur as ps-t4 on complete leg draws.
    // Validate the entire matching indexed selector before removing a line.
    fn normal_uses(
        &self,
        variable: &str,
        arms: &[MapArm],
        owner: &str,
        edits: &mut Edits,
    ) -> Option<usize> {
        let mut uses = 0;
        for cmd in self.all.iter().filter(|s| {
            s.fields
                .iter()
                .any(|(k, v, _)| k == "ps-t4" && arms.iter().any(|arm| arm.resource.name == *v))
        }) {
            let stem = cmd.name.strip_prefix("commandlist")?;
            let calls = self.callers(&cmd.name);
            let [hook] = calls.as_slice() else {
                return None;
            };
            if hook.name != format!("textureoverride{stem}") {
                return None;
            }
            let p = PROFILES.iter().find(|p| {
                p.ib == hook.value("hash")
                    && p.label.split_once(' ').is_some_and(|(agent, part)| {
                        agent.eq_ignore_ascii_case(owner)
                            && matches!(part, "Hair" | "Legs" | "Body")
                    })
            })?;
            self.part_matches(p, hook)?;
            let plan = self.switch(hook, "ib")?;
            if plan.tail_auto || plan.arms.len() != arms.len() {
                return None;
            }
            for (i, arm) in plan.arms.iter().enumerate() {
                let (name, id) = &plan.selectors[i];
                let (map, range) = arm.entry.one("ps-t4")?;
                if name != variable
                    || *id as usize != i
                    || arm.keys != ["run", "ib", "ps-t4", "drawindexed"]
                    || map != arms[i].resource.name
                    || arm.entry.value("ib") != format!("resource{stem}ib.{i}")
                    || arm.entry.value("run") != "commandlistskintexture"
                    || arm.entry.value("drawindexed") != "auto"
                {
                    return None;
                }
                self.line_note(&range, edits)?;
            }
            uses += 1;
        }
        Some(uses)
    }

    fn absent_hair(
        &self,
        command: &Section,
        stem: &str,
        variable: &str,
        arms: &[MapArm],
        audit: &Audit,
        verified: &mut HashSet<&'static str>,
    ) -> Option<(Edits, String)> {
        let kind = role(stem)?;
        let part = stem.strip_suffix(kind)?;
        let owner = part.strip_suffix("haira")?;
        if !matches!(kind, "diffuse" | "normalmap" | "lightmap" | "materialmap") {
            return None;
        }
        let p = PROFILES
            .iter()
            .find(|p| p.label.eq_ignore_ascii_case(&format!("{owner} Hair")))?;
        // Use the same evidence as the companion mesh fallback, including
        // intact body presets, complete absence of every hair buffer and a
        // matching key cycle. Ignore unrelated optional textures.
        if !verified.contains(p.ib) {
            self.missing_merged(p, audit)?;
            verified.insert(p.ib);
        }
        let plan = self.switch(self.get(&format!("textureoverride{part}"))?, "ib")?;
        if plan.selectors.len() != arms.len() {
            return None;
        }
        let mut edits = Vec::new();
        let normal = if kind == "normalmap" {
            self.normal_uses(variable, arms, owner, &mut edits)?
        } else {
            0
        };
        let key = format!("{stem}.dds");
        if let Some(alternatives) = audit.files.get(&key) {
            if alternatives.len() < 2
                || alternatives.iter().any(|p| {
                    !p.strip_prefix(self.dir).is_ok_and(|r| {
                        r.components()
                            .next()
                            .is_some_and(|c| c.as_os_str().eq_ignore_ascii_case("textures"))
                    })
                })
            {
                return None;
            }
        }
        for (i, arm) in arms.iter().enumerate() {
            let resource = arm.resource;
            let file = Path::new(resource.value("filename"));
            let ib = self.get(plan.arms[i].entry.value("ib"))?;
            let (name, id) = &plan.selectors[i];
            if name != variable
                || *id as usize != i
                || arm.file.is_some()
                || file.file_name()?.to_str()? != key
                || file.parent()? != Path::new(ib.value("filename")).parent()?
                || resource.name != format!("resource{stem}.{i}")
                || audit.resource_refs.get(&resource.name) != Some(&(1 + normal))
            {
                return None;
            }
            self.retire(resource, &mut edits)?;
        }
        self.retire(command, &mut edits)?;
        for hook in self.callers(&command.name) {
            self.retire(hook, &mut edits)?;
        }
        Some((
            edits,
            format!(
                "{stem} · restored the game's texture in {} presets with missing hair assets",
                arms.len()
            ),
        ))
    }

    pub(super) fn map_cycle(
        &self,
        command: &'a Section,
        audit: &Audit,
        verified: &mut HashSet<&'static str>,
    ) -> Option<(Edits, String)> {
        let stem = command.name.strip_prefix("commandlist")?;
        role(stem)?;
        let (variable, arms) = self.map_arms(command, stem)?;
        if arms.iter().all(|arm| arm.file.is_some()) {
            return None;
        }
        let used = self.cycle_width(&variable)?;
        let primary = format!("textureoverride{stem}");
        let callers = self.callers(&command.name);
        if callers.len() > 2 || !callers.iter().any(|s| s.name == primary) {
            return None;
        }
        for s in callers {
            self.plain(s)?;
            if !unsigned_hash(s)
                || s.fields.len() != 2
                || s.value("run") != command.name
                || self.single(s.value("hash"))?.start != s.start
                || s.name != primary && s.name.replace('.', "") != format!("{primary}1024")
            {
                return None;
            }
        }
        for path in arms.iter().filter_map(|arm| arm.file.as_deref()) {
            if !ordinary_member(self.dir, path) || !image(path) {
                return None;
            }
        }
        if arms.len() > used {
            self.unreachable_maps(&arms, used, stem, audit)
        } else if arms.len() != used {
            None
        } else if arms.iter().all(|a| a.file.is_none()) {
            self.absent_hair(command, stem, &variable, &arms, audit, verified)
        } else {
            self.shared_face(&arms, stem, audit)
        }
    }
}
