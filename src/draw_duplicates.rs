//! Resolve collisions before looking up vertex streams by section name.
//! ZZMI's ParseIniSectionLine accepts only the first namespaced declaration.
//! Never activate a shadowed skip, command or texture just to give it a name.
//! Duplicate global sections (e.g. Constants) can be intentional.
use super::*;
use std::collections::BTreeMap;
#[path = "draw_companion.rs"]
mod companion;
#[path = "draw_sibling_streams.rs"]
mod sibling_streams;

// Model::get cannot distinguish two occurrences with the same name.
struct Block<'a> {
    section: &'a Section,
    text: &'a str,
}
impl<'a> Block<'a> {
    fn at(data: &'a [u8], all: &'a [Section], i: usize) -> Option<Self> {
        let section = &all[i];
        let end = all.get(i + 1).map_or(data.len(), |s| s.start);
        let text = std::str::from_utf8(&data[section.start..end]).ok()?;
        // Never comment out another section that the lenient loader might
        // recognise but our stricter parser could not read.
        if text.contains('\0')
            || text.lines().skip(1).any(|s| {
                s.trim_start_matches('\u{feff}')
                    .trim_start()
                    .starts_with('[')
            })
        {
            return None;
        }
        Some(Self { section, text })
    }
    fn body(&self) -> impl Iterator<Item = &str> {
        self.text
            .lines()
            .skip(1)
            .map(|s| s.split(';').next().unwrap().trim())
            .filter(|s| !s.is_empty())
    }
    fn plain(&self) -> bool {
        self.body().count() == self.section.fields.len() && self.body().all(|l| l.contains('='))
    }
    fn retire(&self, edits: &mut Edits) {
        let mut start = self.section.start;
        for line in self.text.split_inclusive('\n') {
            let trimmed = line.trim_start_matches('\u{feff}').trim_start();
            if !trimmed.is_empty() && !trimmed.starts_with(';') {
                let pos = start + line.len() - trimmed.len();
                edits.push((pos..pos, "; Mod Station duplicate · ".into()));
            }
            start += line.len();
        }
    }
}

fn hash(s: &Section) -> Option<&str> {
    let id = s.value("hash");
    (id.len() == 8 && id.bytes().all(|b| b.is_ascii_hexdigit())).then_some(id)
}
fn image(dir: &Path, s: &Section) -> Option<PathBuf> {
    let filename = s.value("filename");
    let ext = Path::new(filename).extension()?.to_str()?;
    let path = legacy::asset(dir, s, &format!(".{ext}"))?;
    (s.fields.len() == 1 && assets::image(&path)).then_some(path)
}

// Repeated declarations make unique lookup fail for an otherwise valid mesh.
// Require the same file, type and stride/format, even if the labels match.
fn same_stream(dir: &Path, blocks: &[Block]) -> Option<()> {
    let first = blocks[0].section;
    if first.value("type") != "buffer"
        || blocks.iter().any(|b| {
            let s = b.section;
            !b.plain()
                || s.fields.len() != 3
                || first
                    .fields
                    .iter()
                    .any(|(k, v, _)| s.value(k) != v || v.is_empty())
        })
    {
        return None;
    }
    let (ext, width) = if first.has("stride") {
        let stride = first.value("stride").parse::<u64>().ok()?;
        if stride == 0 || stride > 128 {
            return None;
        }
        (".buf", stride)
    } else {
        (
            if first.value("filename").ends_with(".ib") {
                ".ib"
            } else {
                ".buf"
            },
            3 * mesh::index_width(first)? as u64,
        )
    };
    let n = fs::metadata(legacy::asset(dir, first, ext)?).ok()?.len();
    (n > 0 && n % width == 0).then_some(())
}

impl Model<'_> {
    // Prefer a supplied image only if its alternate is genuinely missing.
    // If both exist, keep the loader's first image solely in the known case
    // of an explicit local flat-normal assignment. Do not select by format.
    fn alternate_image(&self, blocks: &[Block], audit: &Audit) -> Option<(usize, &'static str)> {
        let [a, b] = blocks else { return None };
        let name = &a.section.name;
        let key = name.strip_prefix("resource")?;
        if !["diffuse", "normalmap", "materialmap", "lightmap"]
            .iter()
            .any(|kind| key.ends_with(kind))
        {
            return None;
        }
        let mut stems = vec![];
        for block in blocks {
            let s = block.section;
            if !block.plain() || s.fields.len() != 1 {
                return None;
            }
            let path = Path::new(s.value("filename"));
            if path.file_stem()?.to_str()? != key
                || !matches!(path.extension()?.to_str()?, "dds" | "jpg" | "jpeg" | "png")
            {
                return None;
            }
            stems.push(path);
        }
        if stems[0].parent() != stems[1].parent() || stems[0] == stems[1] {
            return None;
        }
        match (image(self.dir, a.section), image(self.dir, b.section)) {
            (None, Some(_)) if self.missing(a.section, audit) => Some((
                1,
                "recovered the matching image from the alternate declaration",
            )),
            (Some(_), None) if self.missing(b.section, audit) => {
                Some((0, "kept the available image"))
            }
            (Some(_), Some(_)) => {
                let draw = self.get(&format!(
                    "textureoverride{}",
                    key.strip_suffix("normalmap")?
                ))?;
                self.plain(draw)?;
                if draw.value(r"resource\zzmi\normalmap") != r"ref resource\zzmi\flatnormalmap"
                    || draw.one("run")?.0 != r"commandlist\zzmi\settextures"
                    || !PROFILES
                        .iter()
                        .any(|p| p.ib == draw.value("hash") && self.part_matches(p, draw).is_some())
                {
                    return None;
                }
                Some((
                    0,
                    "kept the active image and the existing per-part normal map",
                ))
            }
            _ => None,
        }
    }

    // Some merge tools emit the same conditional texture selector twice.
    // Compare the entire block including control lines, not just assignments.
    fn same_selector(&self, blocks: &[Block]) -> Option<()> {
        let first = &blocks[0];
        let mut images = 0;
        for line in first.body() {
            let l = line.to_ascii_lowercase();
            if l.starts_with("if $") || l.starts_with("else if $") || l == "endif" {
                continue;
            }
            let (key, value) = l.split_once('=')?;
            let resource = value.trim();
            if key.trim() != "this" || !resource.starts_with("resource") {
                return None;
            }
            let res = self.get(resource)?;
            self.plain(res)?;
            image(self.dir, res)?;
            images += 1;
        }
        (images > 0
            && blocks
                .iter()
                .skip(1)
                .all(|other| first.body().eq(other.body())))
        .then_some(())
    }

    // Both resolutions of a texture can now use a single hash. If two
    // listeners call the *same* local selector, the generic hash pass
    // would otherwise reject both. Keep a single route, including every
    // selector branch, and let the normal migration checks update its ID.
    fn shared_selectors(&self, audit: &Audit, edits: &mut Edits, messages: &mut Vec<String>) {
        let mut routes = BTreeMap::<&str, Vec<usize>>::new();
        for (i, s) in self.all.iter().enumerate().filter(|(_, s)| s.is_override()) {
            let Some(h) = hash(s) else { continue };
            let target = match RULES.get(h) {
                Some(&(dst, "-")) if dst.len() == 8 => dst,
                Some(_) => continue,
                None => h,
            };
            routes.entry(target).or_default().push(i);
        }
        for (target, indices) in routes {
            let [a, b] = indices.as_slice() else { continue };
            let pair = [&self.all[*a], &self.all[*b]];
            if pair[0].value("hash") == pair[1].value("hash") {
                continue;
            }
            let command = pair[0].value("run");
            let Some(stem) = command.strip_prefix("commandlist") else {
                continue;
            };
            if !["lightmap", "materialmap", "diffuse"]
                .iter()
                .any(|key| stem.ends_with(key))
                || !stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || pair.iter().any(|s| {
                    s.fields.len() != 2
                        || s.value("run") != command
                        || self
                            .single(s.value("hash"))
                            .is_none_or(|found| found.start != s.start)
                        || self.plain(s).is_none()
                        || !self.callers(&s.name).is_empty()
                })
            {
                continue;
            }
            let Some(canonical) = pair
                .iter()
                .position(|s| s.name.strip_prefix("textureoverride") == Some(stem))
            else {
                continue;
            };
            let current = pair.iter().position(|s| s.value("hash") == target);
            if current.is_none() && audit.override_ids.contains(target) {
                continue;
            }
            let Some(&Some(i)) = self.by_name.get(command) else {
                continue;
            };
            let Some(selector) = Block::at(self.data, self.all, i) else {
                continue;
            };
            let resource = format!("resource{stem}.");
            if selector
                .section
                .fields
                .iter()
                .filter(|f| f.0 == "this")
                .any(|f| {
                    f.1.strip_prefix(&resource).is_none_or(|suffix| {
                        suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit())
                    })
                })
                || self.same_selector(&[selector]).is_none()
            {
                continue;
            }
            let keep = current.unwrap_or(canonical);
            let Some(shadow) = Block::at(self.data, self.all, indices[1 - keep]) else {
                continue;
            };
            shadow.retire(edits);
            messages.push(format!("Change   [{command}] · merged texture IDs {} and {} targeting {target} with the same outfit selector",pair[0].value("hash"),pair[1].value("hash")));
        }
    }

    // Exported portrait packs sometimes repeat the previous icon's section
    // names for a fourth, absent PNG. Keep the active pair as-is. Reusing the
    // small icon for another hash would silently change an unrelated portrait.
    fn shadowed_portrait(
        &self,
        name: &str,
        ids: &[usize],
        groups: &BTreeMap<&str, Vec<usize>>,
        audit: &Audit,
    ) -> Option<Edits> {
        let label = name.strip_prefix("textureoverride")?;
        let agent = label.strip_suffix("small")?;
        if agent.is_empty() || !agent.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return None;
        }
        let res = format!("resource{label}");
        let [a, b] = ids else { return None };
        let [x, y] = groups.get(res.as_str())?.as_slice() else {
            return None;
        };
        if a + 1 != *x
            || x >= b
            || b + 1 != *y
            || audit.bindings.get(&res) != Some(&2)
            || audit.resource_refs.get(&res) != Some(&2)
        {
            return None;
        }
        let block = |i| Block::at(self.data, self.all, i);
        let (first, extra, saved, missing) = (block(*a)?, block(*b)?, block(*x)?, block(*y)?);
        if [&first, &extra].iter().any(|d| {
            !d.plain()
                || d.section.fields.len() != 2
                || d.section.value("this") != res
                || hash(d.section)
                    .is_none_or(|h| self.by_hash.get(h).is_none_or(|group| group.len() != 1))
        }) || !saved.plain()
            || !missing.plain()
            || missing.section.fields.len() != 1
            || saved.section.value("filename") != format!("{agent}_s.png")
            || missing.section.value("filename") != format!("{agent}_t.png")
            || !self.missing(missing.section, audit)
        {
            return None;
        }
        image(self.dir, saved.section)?;
        let mut edits = vec![];
        extra.retire(&mut edits);
        missing.retire(&mut edits);
        Some(edits)
    }

    // A face-only child INI can include a copy of every mesh declaration
    // from a parent merge. Both sibling outfits contain files of those names.
    // A component is safe to retire only if all three streams are missing
    // here and no command anywhere uses its bare (non-variant) name.
    fn unused_siblings(&self, audit: &Audit, edits: &mut Edits, messages: &mut Vec<String>) {
        if self.dir == audit.root
            || !self.dir.starts_with(&audit.root)
            || self.all.iter().any(|s| {
                ["ib", "vb0", "vb1", "vb2", "draw", "drawindexed"]
                    .iter()
                    .any(|k| s.has(k))
            })
        {
            return;
        }
        let Some(face) = self.all.iter().find(|s| {
            s.name.starts_with("textureoverride")
                && s.name.ends_with("faceib")
                && s.fields
                    .iter()
                    .any(|(k, v, _)| k == "run" && v == r"commandlist\zzmi\settextures")
        }) else {
            return;
        };
        let Some(agent) = face
            .name
            .trim_start_matches("textureoverride")
            .strip_suffix("faceib")
        else {
            return;
        };
        if agent.is_empty()
            || !PROFILES.iter().any(|p| {
                p.ib == face.value("hash")
                    && p.label
                        .strip_suffix(" Face")
                        .is_some_and(|id| id.eq_ignore_ascii_case(agent))
            })
        {
            return;
        }
        let diffuse = format!("resource{agent}faceadiffuse");
        if face.value(r"resource\zzmi\diffuse") != format!("ref {diffuse}")
            || self
                .get(&diffuse)
                .and_then(|s| image(self.dir, s))
                .is_none()
        {
            return;
        }
        let Some(parent) = self.dir.parent() else {
            return;
        };
        let Some(package) = parent.parent() else {
            return;
        };
        let Some(external) = qualified_reads(audit) else {
            return;
        };
        for part in ["hair", "body"] {
            let prefix = format!("resource{agent}{part}");
            let mut candidates = vec![];
            for (i, s) in self.all.iter().enumerate() {
                let Some(tail) = s.name.strip_prefix(&prefix) else {
                    continue;
                };
                let file = s.value("filename");
                let (Some((base, ext)), Some(paths)) =
                    (file.rsplit_once('.'), audit.files.get(file))
                else {
                    continue;
                };
                // Exporters name the index file PartA.ib but its resource
                // ResourcePartAIB. Other resources use the filename stem.
                let expected = if ext == "ib" {
                    s.name.strip_suffix("ib")
                } else {
                    Some(s.name.as_str())
                };
                if expected.and_then(|id| id.strip_prefix("resource")) != Some(base)
                    || !base.bytes().all(|b| b.is_ascii_alphanumeric())
                    || self.plain(s).is_none()
                    || external.contains(&s.name)
                    || audit.bindings.contains_key(&s.name)
                    || !matches!(self.dir.join(file).try_exists(), Ok(false))
                {
                    continue;
                }
                let stream = s.fields.len() == 3 && s.value("type") == "buffer";
                match ext {
                    "buf"
                        if stream
                            && s.has("stride")
                            && matches!(tail, "position" | "blend" | "texcoord") => {}
                    "ib" if stream && tail.ends_with("ib") && mesh::index_width(s).is_some() => {}
                    "dds"
                        if s.fields.len() == 1
                            && ["diffuse", "normalmap", "materialmap", "lightmap"]
                                .iter()
                                .any(|suffix| tail.ends_with(suffix)) => {}
                    _ => continue,
                }
                if !(2..=32).contains(&paths.len())
                    || !paths.iter().any(|p| p.parent() == Some(parent))
                    || !paths
                        .iter()
                        .all(|p| p.parent().and_then(Path::parent) == Some(package))
                {
                    continue;
                }
                // index_configs counts each ResourceName.N as both the base
                // token and the full name. Every base occurrence must be
                // accounted for by a real, declared variant binding.
                let mut references = 0;
                let siblings = (0..paths.len()).all(|n| {
                    let variant = format!("{}.{n}", s.name);
                    references += audit.bindings.get(&variant).copied().unwrap_or_default();
                    audit.names.contains(&variant)
                        && audit.bindings.get(&variant) == audit.resource_refs.get(&variant)
                });
                if !siblings
                    || references
                        != audit
                            .resource_refs
                            .get(&s.name)
                            .copied()
                            .unwrap_or_default()
                {
                    continue;
                }
                if let Some(block) = Block::at(self.data, self.all, i) {
                    candidates.push(block)
                }
            }
            if !["position", "blend", "texcoord"].iter().all(|kind| {
                candidates
                    .iter()
                    .any(|b| b.section.name == format!("{prefix}{kind}"))
            }) {
                continue;
            }
            for block in &candidates {
                block.retire(edits)
            }
            messages.push(format!("Change   [{prefix}] · removed {} unused copies from the face INI and retained the individually bound outfit variants",candidates.len()));
        }
    }

    // A duplicated map with no resource and ambiguous files cannot be safely
    // reconstructed. Restore that slot to the game without touching any draw.
    fn missing_pair(&self, blocks: &[Block], audit: &Audit) -> Option<()> {
        let [a, b] = blocks else { return None };
        let name = a.section.value("this");
        let key = name.strip_prefix("resource")?;
        if !key.ends_with("materialmap")
            || a.section.name.strip_prefix("textureoverride")? != key
            || audit.names.contains(name)
            || self.by_name.contains_key(name)
            || audit.resource_refs.get(name) != Some(&2)
            || audit.bindings.get(name) != Some(&2)
            || !blocks
                .iter()
                .all(|d| d.section.fields.len() == 2 && d.section.value("this") == name)
            || hash(a.section)? == hash(b.section)?
        {
            return None;
        }
        for ext in ["jpg", "dds"] {
            let [path] = audit.files.get(&format!("{key}.{ext}"))?.as_slice() else {
                return None;
            };
            if path.parent()? != self.dir || !assets::image(path) {
                return None;
            }
        }
        Some(())
    }

    fn override_copies(&self, blocks: &[Block], selectors: &HashSet<&str>) -> Option<&'static str> {
        let first = blocks[0].section;
        let h = hash(first)?;
        // A duplicate skip is safe to retire only when another uniquely
        // named declaration already covers this exact ID unconditionally.
        if (first.has("ib") || first.has("this"))
            && blocks[1..].iter().all(|b| {
                let s = b.section;
                hash(s).is_some_and(|id| {
                    id != h
                        && s.fields.len() == 2
                        && s.value("handling") == "skip"
                        && self.by_hash.get(id).is_some_and(|ids| {
                            ids.iter().any(|&i| {
                                let other = &self.all[i];
                                other.fields.len() == 2
                                    && other.value("handling") == "skip"
                                    && self.plain(other).is_some()
                            })
                        })
                })
            })
        {
            return Some("kept the active binding and its separately declared skip");
        }
        let [_, last] = blocks else { return None };
        let second = last.section;
        let cmd = first.value("run");
        if cmd != second.value("run") {
            return None;
        }
        if cmd == "commandlistskintexture"
            && hash(second)? == h
            && first.fields.len() == 3
            && second.fields.len() == 2
            && PROFILES
                .iter()
                .any(|p| p.ib == h && p.parts.len() == 1 && self.part_matches(p, first).is_some())
        {
            return Some("kept the matched skin pass for the single indexed part");
        }
        if first.fields.len() == 2
            && second.fields.len() == 2
            && selectors.contains(cmd)
            && cmd.strip_prefix("commandlist")? == first.name.strip_prefix("textureoverride")?
        {
            // The alternate ID can belong to a completely different map.
            // Do not widen a Diffuse override to a LightMap by renaming it.
            return Some(
                "preserved the first active texture selector and left the shadowed alias inactive",
            );
        }
        None
    }
}

// A qualified reference such as Resource\Other\SomePosition is not a
// ResourceSomePosition token. Check these references before dropping any
// unused child declaration, even if the package defines a custom namespace.
fn qualified_reads(audit: &Audit) -> Option<HashSet<String>> {
    let mut names = HashSet::new();
    let mut budget = 8u64 * 1024 * 1024;
    for (name, paths) in &audit.files {
        if !name.ends_with(".ini") {
            continue;
        }
        for path in paths {
            if !path.starts_with(&audit.root) {
                return None;
            }
            budget = budget.checked_sub(fs::metadata(path).ok()?.len())?;
            let bytes = fs::read(path).ok()?;
            for line in std::str::from_utf8(&bytes).ok()?.lines() {
                if line
                    .split_once('=')
                    .is_some_and(|(key, _)| key.trim().eq_ignore_ascii_case("filename"))
                {
                    continue;
                }
                for token in line
                    .split(';')
                    .next()?
                    .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '\\'))
                {
                    if let Some((_, suffix)) = token.rsplit_once('\\') {
                        names.insert(format!("resource{}", suffix.to_ascii_lowercase()));
                    }
                }
            }
        }
    }
    Some(names)
}

pub(crate) fn clean(path: &Path, data: &[u8], audit: &mut Audit) -> Option<Vec<u8>> {
    let all = sections(data);
    let mut groups = BTreeMap::<&str, Vec<usize>>::new();
    for (i, s) in all.iter().enumerate() {
        if ["resource", "textureoverride", "commandlist"]
            .iter()
            .any(|p| s.name.starts_with(p))
            && s.name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        {
            groups.entry(&s.name).or_default().push(i);
        }
    }
    groups.retain(|_, g| g.len() > 1);
    let dir = path.parent()?;
    let model = Model::new(dir, data, &all, &[]);
    if groups.is_empty()
        && let Some((after, message)) =
            sibling_streams::restore(&model, audit).or_else(|| companion::restore(&model, audit))
    {
        audit.report.lines.push(format!("Change   {message}"));
        audit.report.fixes += 1;
        audit.report.draw_fixes += 1;
        return Some(after);
    }
    let mut edits = vec![];
    let mut messages = vec![];
    model.shared_selectors(audit, &mut edits, &mut messages);
    model.unused_siblings(audit, &mut edits, &mut messages);
    let mut selectors = HashSet::new();
    // BTreeMap visits CommandList before TextureOverride.
    for (&name, ids) in &groups {
        if let Some(changes) = model.shadowed_portrait(name, ids, &groups, audit) {
            edits.extend(changes);
            messages.push(format!("Change   [{name}] · preserved the supplied portrait and retired a shadowed pair for a missing PNG"));
            continue;
        }
        let Some(blocks) = ids
            .iter()
            .map(|&i| Block::at(data, &all, i))
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        let (keep, reason) = if name.starts_with("resource") {
            if same_stream(dir, &blocks).is_some() {
                (Some(0), "merged identical mesh buffer declarations")
            } else if let Some((i, reason)) = model.alternate_image(&blocks, audit) {
                (Some(i), reason)
            } else {
                continue;
            }
        } else if name.starts_with("commandlist") {
            if model.same_selector(&blocks).is_none() {
                continue;
            }
            selectors.insert(name);
            (
                Some(0),
                "merged identical texture selectors with the same controls",
            )
        } else {
            if !blocks
                .iter()
                .all(|b| b.plain() && hash(b.section).is_some())
            {
                continue;
            }
            if model.missing_pair(&blocks, audit).is_some() {
                (
                    None,
                    "restored the game material slot, no resource declared and two ambiguous files",
                )
            } else if let Some(reason) = model.override_copies(&blocks, &selectors) {
                (Some(0), reason)
            } else {
                continue;
            }
        };
        for (i, block) in blocks.iter().enumerate() {
            if Some(i) != keep {
                block.retire(&mut edits)
            }
        }
        messages.push(format!("Change   [{name}] · {reason}"));
    }
    if edits.is_empty() {
        return None;
    }
    let mut after = data.to_vec();
    if !splice(&mut after, edits) {
        return None;
    }
    audit.report.fixes += messages.len();
    audit.report.lines.extend(messages);
    Some(after)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolution_aliases_need_identical_local_command_and_valid_images() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        image_pair(&dir, "first")?;
        image_pair(&dir, "second")?;
        let ids = "[TextureOverrideAntonBodyALightMap]\nhash=17cf1b74\nrun=CommandListAntonBodyALightMap\n[TextureOverrideAnton.BodyA.LightMap.1024]\nhash=8e5ba7d0\nrun=CommandListAntonBodyALightMap\n";
        let selector = "[CommandListAntonBodyALightMap]\nif $swapvar == 0\nthis=ResourceAntonBodyALightMap.0\nelse if $swapvar == 1\nthis=ResourceAntonBodyALightMap.1\nendif\n[ResourceAntonBodyALightMap.0]\nfilename=first.dds\n[ResourceAntonBodyALightMap.1]\nfilename=second.dds\n";
        let text = format!("{ids}{selector}");
        let after = attempt(&dir, &text).unwrap();
        assert_eq!(
            sections(&after).iter().filter(|s| s.is_override()).count(),
            1
        );
        assert!(after.ends_with(selector.as_bytes()));
        // The generic pass receives a single verified old ID.
        assert_eq!(
            RULES.get(sections(&after)[0].value("hash")).unwrap().0,
            "ed6f4199"
        );
        for bad in [
            text.replacen(
                "run=CommandListAntonBodyALightMap",
                "run=CommandListOther",
                1,
            ),
            text.replace("8e5ba7d0", "b7ce5f0b"),
            text.replace("second.dds", "absent.dds"),
            text.replace("hash=8e5ba7d0", "hash=8e5ba7d0\nmatch_priority=1"),
            text.replace("else if $swapvar", "run=CommandListExtra\nelse if $swapvar"),
            format!("{text}[TextureOverrideOther]\nhash=ed6f4199\nthis=ResourceOther\n"),
        ] {
            assert!(attempt(&dir, &bad).is_none(), "{bad}");
        }
        Ok(())
    }
    #[test]
    fn preserve_primary_portrait_with_broken_shadow_and_require_missing_png() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        let mut png = [0; 64];
        png[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        png[12..16].copy_from_slice(b"IHDR");
        png[19] = 2;
        png[23] = 2;
        fs::write(dir.join("vivian_s.png"), png)?;
        let pair = "[TextureOverrideVivianSmall]\nhash=c4c45127\nthis=ResourceVivianSmall\n[ResourceVivianSmall]\nfilename=vivian_s.png\n";
        let second = pair
            .replace("c4c45127", "07071ce1")
            .replace("_s.png", "_T.png");
        let text = format!("{pair}{second}");
        let after = attempt(&dir, &text).unwrap();
        assert!(after.starts_with(pair.as_bytes()));
        assert_eq!(sections(&after).len(), 2);
        assert!(
            attempt(
                &dir,
                &format!("{text}[CommandListMore]\nps-t4=ResourceVivianSmall\n")
            )
            .is_none()
        );
        fs::write(dir.join("vivian_t.png"), png)?;
        assert!(attempt(&dir, &text).is_none());
        Ok(())
    }
    #[test]
    fn face_subfolder_never_selects_between_other_outfits_meshes() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let dir = root.join("one/face");
        fs::create_dir_all(&dir)?;
        fs::create_dir(root.join("two"))?;
        image_pair(&dir, "anbyfaceadiffuse")?;
        let face = "[TextureOverrideAnbyFaceIB]\nhash=19df8e84\nResource\\ZZMI\\Diffuse=ref ResourceAnbyFaceADiffuse\nrun=CommandList\\ZZMI\\SetTextures\n[ResourceAnbyFaceADiffuse]\nfilename=anbyfaceadiffuse.dds\n";
        let mut child = String::from(face);
        let mut merged = String::from("[CommandListMesh]\n");
        let mut declarations = String::new();
        let mut audit = Audit {
            root: root.clone(),
            ..Audit::default()
        };
        for (role, key, stride) in [
            ("position", "vb0", 40),
            ("blend", "vb2", 32),
            ("texcoord", "vb1", 20),
            ("aib", "ib", 4),
        ] {
            let label = format!("resourceanbyhair{role}");
            let (file, format) = if key == "ib" {
                (
                    "anbyhaira.ib".to_string(),
                    "format=DXGI_FORMAT_R32_UINT".to_string(),
                )
            } else {
                (format!("anbyhair{role}.buf"), format!("stride={stride}"))
            };
            child += &format!("[{label}]\ntype=Buffer\n{format}\nfilename={file}\n");
            for (n, folder) in ["one", "two"].iter().enumerate() {
                let path = root.join(folder).join(&file);
                fs::write(&path, vec![0; stride * 3])?;
                audit.files.entry(file.clone()).or_default().push(path);
                merged += &format!("{key}={label}.{n}\n");
                declarations +=
                    &format!("[{label}.{n}]\ntype=Buffer\n{format}\nfilename={folder}\\{file}\n");
            }
        }
        let main = root.join("merged.ini");
        let ini = dir.join("face.ini");
        fs::write(&ini, &child)?;
        audit
            .files
            .insert("merged.ini".to_owned(), vec![main.clone()]);
        audit.files.insert("face.ini".to_owned(), vec![ini.clone()]);
        for extra in [
            "",
            "vb0=ResourceAnbyHairPosition\n",
            r"vb0=Resource\Face\AnbyHairPosition",
        ] {
            let text = format!("{merged}{extra}\n{declarations}");
            fs::write(&main, &text)?;
            index_configs(
                &[
                    (ini.clone(), child.as_bytes().to_vec()),
                    (main.clone(), text.into_bytes()),
                ],
                &mut audit,
            );
            let result = clean(&ini, child.as_bytes(), &mut audit);
            if extra.is_empty() {
                let edited = result.unwrap();
                assert!(edited.starts_with(face.as_bytes()));
                assert_eq!(sections(&edited).len(), 2);
                assert!(clean(&ini, &edited, &mut audit).is_none());
            } else {
                assert!(result.is_none());
            }
        }
        Ok(())
    }
    fn attempt(dir: &Path, text: &str) -> Option<Vec<u8>> {
        let mut audit = Audit::default();
        let path = dir.join("avatar.ini");
        index_configs(&[(path.clone(), text.as_bytes().to_vec())], &mut audit);
        for entry in fs::read_dir(dir).unwrap().flatten() {
            audit
                .files
                .entry(entry.file_name().to_string_lossy().to_ascii_lowercase())
                .or_default()
                .push(entry.path());
        }
        let edited = clean(&path, text.as_bytes(), &mut audit)?;
        assert!(audit.report.fixes > 0);
        assert!(clean(&path, &edited, &mut audit).is_none());
        Some(edited)
    }
    fn image_pair(dir: &Path, key: &str) -> Result<()> {
        let mut dds = [0u8; 144];
        dds[..8].copy_from_slice(b"DDS |\0\0\0");
        dds[12] = 2;
        dds[16] = 2;
        fs::write(dir.join(format!("{key}.dds")), dds)?;
        let mut jpg = [0u8; 128];
        jpg[..4].copy_from_slice(&[255, 216, 255, 224]);
        jpg[126..].copy_from_slice(&[255, 217]);
        fs::write(dir.join(format!("{key}.jpg")), jpg)?;
        Ok(())
    }
    #[test]
    fn same_buffers_unblock_draw_lookup_without_losing_comments_or_keys() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        fs::write(dir.join("a.buf"), [0; 80])?;
        fs::write(dir.join("a.ib"), [0; 12])?;
        let a = "[ResourcePos]\r\ntype=Buffer\r\nstride=40\r\nfilename=a.buf\r\n";
        let b =
            "[ResourceBodyIB]\r\ntype=Buffer\r\nformat=DXGI_FORMAT_R32_UINT\r\nfilename=a.ib\r\n";
        let control = "[KeySwap]\r\nkey = H\r\n$swapvar = 0,1\r\n";
        let after = attempt(
            &dir,
            &format!("\u{feff}{a}{b}{control}{a}; artist note\r\n{b}"),
        )
        .unwrap();
        assert_eq!(sections(&after).len(), 3);
        assert!(after.starts_with(format!("\u{feff}{a}{b}{control}").as_bytes()));
        assert!(String::from_utf8_lossy(&after).contains("; artist note\r\n"));
        for bad in [
            a.replace("40", "20"),
            a.replace("a.buf", "other.buf"),
            format!("{}if $mode\nendif\n", a),
            format!("{a}[broken\n"),
        ] {
            assert!(attempt(&dir, &format!("{a}{bad}")).is_none());
        }
        fs::write(dir.join("a.ib"), [0; 8])?;
        assert!(attempt(&dir, &format!("{b}{b}")).is_none());
        Ok(())
    }

    #[test]
    fn resolves_old_compact_skin_draw_after_stream_deduplication() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let mut refs = String::new();
        for (role, stride) in [("position", 40), ("blend", 8), ("texcoord", 20)] {
            fs::write(root.join(format!("{role}.buf")), vec![0; 4 * stride])?;
            refs += &format!(
                "[ResourceGlasses{role}]\ntype=Buffer\nstride={stride}\nfilename={role}.buf\n"
            );
        }
        let mut config = String::from(
            "[TextureOverrideGlassesPosition]\nhash=fc862707\nhandling=skip\nvb0=ResourceGlassesPosition\nvb2=ResourceGlassesBlend\ndraw=4,0\n\
             [TextureOverrideGlassesTexcoord]\nhash=527dad23\nvb1=ResourceGlassesTexcoord\n\
             [TextureOverrideGlassesVertexLimitRaise]\nhash=62623b11\n\
             [TextureOverrideGlassesIB]\nhash=b20b7cd5\nhandling=skip\ndrawindexed=auto\n",
        );
        for (part, first, last) in [("a", 0, 2u8), ("b", 1875, 3u8)] {
            fs::write(root.join(format!("{part}.ib")), [0, 0, 1, 0, last, 0])?;
            refs += &format!(
                "[ResourceGlasses{part}IB]\ntype=Buffer\nformat=DXGI_FORMAT_R16_UINT\nfilename={part}.ib\n"
            );
            config += &format!(
                "[TextureOverrideGlasses{part}]\nhash=b20b7cd5\nmatch_first_index={first}\nrun=CommandListSkinTexture\nib=ResourceGlasses{part}IB\n"
            );
        }
        config += &refs.repeat(2);
        let path = root.join("main.ini");
        let mut out = attempt(&root, &config).unwrap();
        let mut report = Report::default();
        apply(&path, &mut out, &mut report, &[], false);
        assert!(report.meshes.contains_key("62623b11"), "{:?}", report.lines);
        let current = sections(&out);
        assert!(
            current
                .iter()
                .any(|s| s.value("hash") == "3395524c" && s.value("draw") == "4, 0")
        );
        assert_eq!(
            current
                .iter()
                .filter(|s| s.value("drawindexed") == "auto" && s.has("ib"))
                .count(),
            2
        );
        Ok(())
    }
    #[test]
    fn texture_selectors_keep_the_active_map_and_compare_conditions() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        image_pair(&dir, "body")?;
        let heads = "[TextureOverrideBodyADiffuse]\nhash=a59b14c0\nrun=CommandListBodyADiffuse\n[TextureOverrideBodyADiffuse]\nhash=d022d32c\nrun=CommandListBodyADiffuse\n";
        let cmd = "[CommandListBodyADiffuse]\nif $swapvar == 0\nthis=ResourceTex.0\nelse if $swapvar == 1\nthis=ResourceTex.1\nendif\n";
        let images = "[ResourceTex.0]\nfilename=body.dds\n[ResourceTex.1]\nfilename=body.jpg\n";
        let after = attempt(&dir, &format!("{heads}{cmd}{cmd}{images}")).unwrap();
        let remaining = sections(&after);
        assert_eq!(remaining.len(), 4);
        assert_eq!(remaining[0].value("hash"), "a59b14c0");
        assert_eq!(
            remaining[1].fields.iter().filter(|f| f.0 == "this").count(),
            2
        );
        let different = cmd.replace("== 1", "== 2");
        assert!(attempt(&dir, &format!("{heads}{cmd}{different}{images}")).is_none());
        Ok(())
    }
    #[test]
    fn keep_a_single_matched_pass_and_only_an_independently_covered_skip() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        let pass = "[TextureOverrideLegs]\nhash=d8003df3\nmatch_first_index=0\nrun=CommandListSkinTexture\n[TextureOverrideLegs]\nhash=d8003df3\nrun=CommandListSkinTexture\n";
        let after = attempt(&dir, pass).unwrap();
        assert_eq!(sections(&after)[0].value("match_first_index"), "0");
        assert_eq!(sections(&after).len(), 1);
        assert!(attempt(&dir, &pass.replace("d8003df3", "4816de84")).is_none());
        let skip = "[TextureOverrideFace]\nhash=ed361b8f\nthis=ResourceFace\n[TextureOverrideFace]\nhash=ebb6a59b\nhandling=skip\n";
        assert!(attempt(&dir, skip).is_none());
        let separate = "[TextureOverrideExtra]\nhash=ebb6a59b\nhandling=skip\n";
        let after = attempt(&dir, &format!("{skip}{separate}")).unwrap();
        assert_eq!(sections(&after).len(), 2);
        assert!(after.ends_with(separate.as_bytes()));
        assert!(attempt(&dir, &format!("{skip}{separate}match_first_index=0\n")).is_none());
        Ok(())
    }
    #[test]
    fn choose_an_alternate_only_when_the_first_is_missing() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        image_pair(&dir, "torsoanormalmap")?;
        let pair = "[ResourceTorsoANormalMap]\nfilename=torsoanormalmap.jpg\n[ResourceTorsoANormalMap]\nfilename=torsoanormalmap.dds\n";
        assert!(attempt(&dir, pair).is_none());
        let flat = "[TextureOverrideTorsoA]\nhash=f4c1c6d9\nmatch_first_index=0\nResource\\ZZMI\\NormalMap=ref Resource\\ZZMI\\FlatNormalMap\nrun=CommandList\\ZZMI\\SetTextures\n";
        let after = attempt(&dir, &format!("{pair}{flat}")).unwrap();
        assert_eq!(sections(&after)[0].value("filename"), "torsoanormalmap.jpg");
        fs::remove_file(dir.join("torsoanormalmap.jpg"))?;
        let after = attempt(&dir, pair).unwrap();
        assert_eq!(sections(&after)[0].value("filename"), "torsoanormalmap.dds");
        assert_eq!(sections(&after).len(), 1);
        Ok(())
    }
    #[test]
    fn unresolved_dual_format_map_uses_game_only_if_really_unbound() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        image_pair(&dir, "wristamaterialmap")?;
        let pair = "[TextureOverrideWristAMaterialMap]\nhash=798adba3\nthis=ResourceWristAMaterialMap\n[TextureOverrideWristAMaterialMap]\nhash=ad13088b\nthis=ResourceWristAMaterialMap\n";
        let controls = "[KeyWrist]\nkey=5\n$wrist=0,1\n[TextureOverrideWristA]\nhash=96cb7dc9\nmatch_first_index=0\nif $wrist == 0\ndrawindexed=3,0,0\nendif\n";
        let after = attempt(&dir, &format!("{pair}{controls}")).unwrap();
        assert!(after.ends_with(controls.as_bytes()));
        assert_eq!(sections(&after).len(), 2);
        let path = dir.join("only.ini");
        let mut audit = Audit::default();
        index_configs(
            &[
                (path.clone(), pair.as_bytes().to_vec()),
                (
                    dir.join("other.ini"),
                    b"[ResourceWristAMaterialMap]\nfilename=wristamaterialmap.dds\n".to_vec(),
                ),
            ],
            &mut audit,
        );
        for ext in ["jpg", "dds"] {
            let name = format!("wristamaterialmap.{ext}");
            audit.files.insert(name.clone(), vec![dir.join(name)]);
        }
        assert!(clean(&path, pair.as_bytes(), &mut audit).is_none());
        assert!(
            attempt(
                &dir,
                &format!("{pair}[CommandListMore]\nps-t2=ResourceWristAMaterialMap\n")
            )
            .is_none()
        );
        Ok(())
    }
}
