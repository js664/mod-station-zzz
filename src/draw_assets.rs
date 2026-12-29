//! Repair package-local image references and stale mesh declarations.
//! If a replacement was never shipped, preserve the game binding.
use super::*;
use std::io::{Read, Seek, SeekFrom};
#[path = "draw_material_pair.rs"]
mod material_pair;
#[cfg(test)]
#[path = "draw_asset_tests.rs"]
mod texture_asset_tests;
fn word(v: &str) -> bool {
    v.starts_with("resource")
        && v.len() > 8
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'&'))
        && v.split('&').all(|segment| !segment.is_empty())
}
pub(crate) fn reference(s: &str) -> Option<&str> {
    let s = s
        .strip_prefix("ref ")
        .or_else(|| s.strip_prefix("copy "))
        .unwrap_or(s);
    word(s).then_some(s)
}
pub(crate) fn image(p: &Path) -> bool {
    let Some(ext) = p.extension().and_then(|v| v.to_str()) else {
        return false;
    };
    let mut b = [0; 32];
    let Ok(mut f) = fs::File::open(p) else {
        return false;
    };
    if f.read_exact(&mut b).is_err() {
        return false;
    }
    match ext.to_ascii_lowercase().as_str() {
        "dds" => {
            &b[..8] == b"DDS |\0\0\0"
                && b[12..16] != [0; 4]
                && b[16..20] != [0; 4]
                && f.metadata().is_ok_and(|m| m.len() > 128)
        }
        "png" => {
            &b[..8] == b"\x89PNG\r\n\x1a\n"
                && &b[12..16] == b"IHDR"
                && b[16..20] != [0; 4]
                && b[20..24] != [0; 4]
                && f.metadata().is_ok_and(|m| m.len() > 57)
        }
        "jpg" | "jpeg" => {
            let mut end = [0; 2];
            b[..3] == [255, 216, 255]
                && f.seek(SeekFrom::End(-2)).is_ok_and(|n| n > 100)
                && f.read_exact(&mut end).is_ok()
                && end == [255, 217]
        }
        _ => false,
    }
}
const ROLES: &[&str] = &[
    "diffuse",
    "normalmap",
    "materialmap",
    "lightmap",
    "diffusemap",
    "maskmap",
    "noisemap",
    "highlightmap",
    "pointmap",
    "environmentmap",
    "glowmap",
    "emissivemap",
];
fn role(s: &str) -> Option<&'static str> {
    // HighlightMap and LightMap overlap as suffixes, but use different slots.
    ROLES
        .iter()
        .copied()
        .filter(|r| s.ends_with(r))
        .max_by_key(|r| r.len())
}
fn texture(path: &Path) -> bool {
    path.extension().is_some_and(|ext| {
        ["dds", "jpg", "jpeg", "png"]
            .iter()
            .any(|e| ext.eq_ignore_ascii_case(e))
    })
}
fn repeated(s: &str, short: &str) -> bool {
    s.len() == short.len() + 1
        && s.as_bytes()
            .windows(2)
            .enumerate()
            .any(|(i, w)| w[0] == w[1] && s[..i] == short[..i] && s[i + 1..] == short[i..])
}
fn unsigned_hash(s: &Section) -> bool {
    s.value("hash").len() == 8
        && s.value("hash").bytes().all(|b| b.is_ascii_hexdigit())
        && s.name.starts_with("textureoverride")
}
fn texture_slot(key: &str) -> Option<&str> {
    let slot = key.strip_prefix(r"resource\zzmi\")?;
    matches!(
        slot,
        "diffuse" | "normalmap" | "lightmap" | "materialmap" | "glowmap"
    )
    .then_some(slot)
}
fn uses_slot(s: &Section, range: &Range<usize>) -> bool {
    s.fields
        .iter()
        .any(|(k, v, r)| k == "run" && v == r"commandlist\zzmi\settextures" && r.start > range.end)
}
fn pixel_slot(key: &str) -> bool {
    key.strip_prefix("ps-t")
        .is_some_and(|v| v.parse::<u32>().is_ok_and(|n| n <= 15))
}
fn passive_name(s: &Section, name: &str, kind: &str) -> bool {
    let Some(part) = s.name.strip_prefix("textureoverride") else {
        return false;
    };
    if part.is_empty() {
        return false;
    }
    if name == format!("resource{part}{kind}") {
        return true;
    }
    // Faces often share FaceA's diffuse on the expression submeshes.
    let Some(prefix) = part.strip_suffix(['b', 'c']) else {
        return false;
    };
    prefix.ends_with("face")
        && name == format!("resource{prefix}a{kind}")
        && PROFILES
            .iter()
            .any(|p| p.ib == s.value("hash") && p.label.ends_with(" Face"))
}
type Binding<'a> = (&'a Section, &'a str, &'a Range<usize>);

// Split exporters sometimes repeat the whole resource table in each INI.
// One file owns the custom mesh, the other only has stale declarations. Do
// not add paths to the parent directory or copy large buffers. Check both
// sets of hooks independently and retire only unused, identical declarations.
fn ordinary_member(root: &Path, path: &Path) -> bool {
    path.canonicalize().is_ok_and(|p| p == path) && regular_path(root, path)
}

fn regular_path(root: &Path, path: &Path) -> bool {
    if path == root || !path.starts_with(root) {
        return false;
    }
    for level in path.ancestors().take_while(|p| *p != root) {
        let Ok(meta) = level.symlink_metadata() else {
            return false;
        };
        if meta.file_type().is_symlink() {
            return false;
        }
        #[cfg(windows)]
        if std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0 {
            return false;
        }
    }
    true
}

impl Model<'_> {
    fn shadow_mesh(&self, owner: &Model, p: &Profile, audit: &Audit) -> Option<Edits> {
        if [p.blend, p.uv, p.ib, p.output]
            .iter()
            .any(|id| self.by_hash.contains_key(id))
        {
            return None;
        }
        let skin = owner.single(p.blend)?;
        let uv = owner.single(p.uv)?;
        let vb0 = skin.value("vb0");
        let stem = vb0.strip_suffix("position")?;
        if !word(stem)
            || skin.value("vb2") != format!("{stem}blend")
            || uv.value("vb1") != format!("{stem}texcoord")
        {
            return None;
        }
        let mut names = vec![vb0, skin.value("vb2"), uv.value("vb1")];
        for &idx in owner.by_hash.get(p.ib)? {
            let part = &owner.all[idx];
            if !part.has("match_first_index") {
                continue;
            }
            let ib = part.value("ib");
            let suffix = ib.strip_prefix(stem)?.strip_suffix("ib")?;
            if suffix.len() != 1 || !suffix.as_bytes()[0].is_ascii_alphabetic() {
                return None;
            }
            names.push(ib);
        }
        if names.len() != 3 + p.parts.len() {
            return None;
        }
        let mut edits = vec![];
        for name in names {
            // Exactly one use in the entire package, and it is in owner's
            // verified draw above. Expressions or aliases also veto cleanup.
            if audit.bindings.get(name) != Some(&1)
                || audit.resource_refs.get(name) != Some(&1)
                || self.all.iter().any(|s| {
                    s.fields
                        .iter()
                        .any(|(k, v, _)| k == name || reference(v) == Some(name))
                })
            {
                return None;
            }
            let stale = self.get(name)?;
            let active = owner.get(name)?;
            self.plain(stale)?;
            owner.plain(active)?;
            if active.fields.len() != 3
                || active.value("type") != "buffer"
                || !active
                    .fields
                    .iter()
                    .map(|(k, v, _)| (k, v))
                    .eq(stale.fields.iter().map(|(k, v, _)| (k, v)))
            {
                return None;
            }
            let file = active.value("filename");
            let id = name.strip_prefix("resource")?;
            let expected = if let Some(part) = id.strip_suffix("ib") {
                format!("{part}.ib")
            } else {
                format!("{id}.buf")
            };
            if file != expected
                || !self
                    .dir
                    .join(file)
                    .symlink_metadata()
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                return None;
            }
            let [actual] = audit.files.get(file)?.as_slice() else {
                return None;
            };
            if actual.parent() != Some(owner.dir)
                || !ordinary_member(&audit.root, actual)
                || owner.dir.join(file).canonicalize().ok()?.as_path() != actual
            {
                return None;
            }
            self.retire(stale, &mut edits)?;
        }
        let plan = owner.plan(p, false)?;
        if plan.high.checked_add(1)? != plan.n || !plan.edits.is_empty() {
            return None;
        }
        Some(edits)
    }

    fn split_export(
        &self,
        owner: &Model,
        partner: &Path,
        audit: &Audit,
    ) -> Option<(Vec<u8>, Vec<String>)> {
        // Both models come from the same in-memory pass, including the
        // caller's staged repairs. Never reopen an INI from a mod command.
        if !self.all.iter().any(|s| {
            s.name.starts_with("resource")
                && s.name.ends_with("position")
                && audit.files.get(s.value("filename")).is_some_and(
                    |files| matches!(files.as_slice(),[f] if f.parent()==Some(owner.dir)),
                )
        }) {
            return None;
        }
        let agents = PROFILES
            .iter()
            .filter(|p| self.by_hash.contains_key(p.ib) && self.plan(p, false).is_some())
            .filter_map(|p| p.label.split_once(' ').map(|(a, _)| a))
            .collect::<HashSet<_>>();
        let mut seen = HashSet::new();
        let mut changes = vec![];
        let mut notes = vec![];
        for p in PROFILES.iter() {
            if !owner.by_hash.contains_key(p.ib)
                || !agents.contains(p.label.split_once(' ')?.0)
                || seen.contains(p.ib)
            {
                continue;
            }
            if let Some(edits) = self.shadow_mesh(owner, p, audit) {
                seen.insert(p.ib);
                changes.extend(edits);
                notes.push(format!("Change   {} · retired {} unused duplicate buffer declarations · verified original draw in {}",p.label,p.parts.len()+3,partner.strip_prefix(&audit.root).ok()?.display()));
            }
        }
        if changes.is_empty() {
            return None;
        }
        let mut out = self.data.to_vec();
        splice(&mut out, changes).then_some((out, notes))
    }
}

impl<'a> Model<'a> {
    // The calling slot migration retires the two incorrect shared listeners
    // and installs separate Diffuse assignments in the same edit. Never use
    // the hair image directly for the original shared light-map hash.
    pub(super) fn restore_astra_hair(&self, audit: &Audit) -> Option<(String, Edits)> {
        let name = "resourceastrahairadiffuse";
        if self.by_name.contains_key(name)
            || audit.names.contains(name)
            || audit.bindings.contains_key(name)
        {
            return None;
        }
        let hair = self.get("textureoverrideastrahairadiffuse")?;
        let tag = match hair.value("this") {
            "resourceastralegsadiffuse" => "",
            "resourceastrarlegsadiffuse" if !audit.names.contains(hair.value("this")) => "r",
            _ => return None,
        };
        let legs = self.get("resourceastralegsadiffuse")?;
        if legs.value("filename") != format!("astrayao{tag}legsadiffuse.png") {
            return None;
        }
        let stem = format!("astrayao{tag}hairadiffuse");
        let path = self.unique_texture(&stem, audit)?;
        if !path.eq_ignore_ascii_case(&format!("{stem}.png"))
            || self.all.iter().any(|s| {
                s.value("filename")
                    .trim_matches('"')
                    .eq_ignore_ascii_case(&path)
            })
        {
            return None;
        }
        Some((name.into(), self.texture_declaration(name, &path)))
    }

    // A matching basename is insufficient if alternate formats, colour
    // variants in subfolders or two packages supply the same resource.
    fn unique_texture(&self, stem: &str, audit: &Audit) -> Option<String> {
        let mut found = audit.files.iter().filter(|(k, _)| {
            let p = Path::new(k);
            texture(p) && p.file_stem().is_some_and(|v| v.eq_ignore_ascii_case(stem))
        });
        let [file] = found.next()?.1.as_slice() else {
            return None;
        };
        if found.next().is_some() || !file.starts_with(self.dir) || !image(file) {
            return None;
        }
        let path = file.strip_prefix(self.dir).ok()?.to_str()?;
        (!path.contains([';', ':', '\n', '\r', '"']) && path.trim() == path)
            .then(|| path.to_owned())
    }
    fn texture_declaration(&self, name: &str, path: &str) -> Edits {
        let at = self.data.len();
        let nl = self.eol;
        vec![(at..at, format!("{nl}[{name}]{nl}filename = {path}{nl}"))]
    }
    fn line_note(&self, range: &Range<usize>, edits: &mut Edits) -> Option<()> {
        let at = self.data[..range.start].iter().rposition(|b| *b == 10)? + 1;
        edits.push((at..at, "; Mod Station · use original texture · ".into()));
        Some(())
    }
    // Glow patches may only replace the auxiliary FX map. Keep that command,
    // its image and brightness intact if the base diffuse was never shipped.
    fn passive_face_fx(&self, s: &Section, k: &str) -> bool {
        if k != "ps-t3"
            || !s.value(k).ends_with("diffuse")
            || !PROFILES
                .iter()
                .any(|p| p.ib == s.value("hash") && p.label.ends_with(" Face"))
        {
            return false;
        }
        let runs = s
            .fields
            .iter()
            .filter(|(k, _, _)| k == "run")
            .map(|(_, v, _)| v.as_str());
        if !runs.eq(["commandlistskintexture", r"commandlist\rabbitfx\run"])
            || !s.fields.iter().all(|(k, _, _)| {
                matches!(
                    k.as_str(),
                    "hash"
                        | "run"
                        | "ps-t3"
                        | "ps-t17"
                        | r"$\rabbitfx\brightness"
                        | r"$\rabbitfx\interpolate"
                )
            })
        {
            return false;
        }
        self.get(s.value("ps-t17"))
            .and_then(|res| legacy::asset(self.dir, res, ".dds"))
            .is_some_and(|p| image(&p))
    }

    // A small facial recolour may retain the optional light effect slot
    // despite shipping only the diffuse. Never alter an actual FX command,
    // a configured brightness or an effect resource from a companion INI.
    fn absent_face_light(
        &self,
        s: &Section,
        range: &Range<usize>,
        audit: &Audit,
    ) -> Option<(Edits, String)> {
        let label = s.name.strip_prefix("textureoverride")?;
        if self.all.len() != 3
            || !plain_package(self.data)
            || s.fields.len() != 3
            || s.value("run") != "commandlistskintexture"
            || s.value("ps-t17") != "resourcefacelightfx"
            || self.single(s.value("hash"))?.start != s.start
            || !PROFILES
                .iter()
                .any(|p| p.ib == s.value("hash") && p.label.ends_with(" Face"))
            || audit.files.keys().any(|n| n.contains("facelightfx"))
        {
            return None;
        }
        let id = format!("resource{label}");
        let map = self.get(&id)?;
        let hook = self.all.iter().find(|q| q.value("this") == id)?;
        for section in [s, hook, map] {
            self.plain(section)?;
        }
        if !unsigned_hash(hook)
            || hook.fields.len() != 2
            || map.fields.len() != 1
            || map.value("filename") != format!("{label}.dds")
            || !image(&legacy::asset(self.dir, map, ".dds")?)
        {
            return None;
        }
        let mut edits = Vec::new();
        self.line_note(range, &mut edits)?;
        Some((
            edits,
            format!(
                "[{}] · restored the original face lighting and kept the supplied diffuse",
                s.name
            ),
        ))
    }

    fn optional_pixel_slot(
        &self,
        s: &Section,
        key: &str,
        name: &str,
        range: &Range<usize>,
    ) -> Option<()> {
        if !pixel_slot(key) || s.value(key) != name {
            return None;
        }
        // Cinema art can swap several layers under one outfit condition.
        // Keep all selectors verbatim and require another live image layer.
        if s.name.contains("cinema")
            && name.contains("cinema")
            && !s.has("run")
            && !s.has("handling")
            && !s.has("draw")
            && !s.has("drawindexed")
            && s.fields.iter().any(|(slot, resource, _)| {
                pixel_slot(slot)
                    && slot != key
                    && s.value(slot) == resource
                    && resource.contains("cinema")
                    && self
                        .get(resource)
                        .and_then(|res| legacy::asset(self.dir, res, ".dds"))
                        .is_some_and(|p| image(&p))
            })
        {
            return Some(());
        }
        self.plain(s)?;
        role(name)?;
        let passive = s.value("run") == "commandlistskintexture"
            && s.fields.iter().all(|(k, _, _)| {
                matches!(
                    k.as_str(),
                    "hash" | "run" | "match_priority" | "match_first_index" | "ib"
                ) || pixel_slot(k)
            });
        if passive || self.passive_face_fx(s, key) {
            return Some(());
        }
        (s.value("ib").starts_with("resource")
            && s.has("drawindexed")
            && !s
                .fields
                .iter()
                .any(|(k, _, r)| k == "drawindexed" && r.start < range.end))
        .then_some(())
    }
    // A letter can slip between an otherwise exact component and slot
    // (CoatBkLightMap). Require agreement from the declaration, a bound
    // ZZMI slot, and a working sibling on the same component. Never infer
    // which of two numbered variants is intended.
    fn extra_letter(&self, res: &Section, stem: &str, kind: &str) -> Option<()> {
        let expected = res.name.strip_prefix("resource")?.strip_suffix(kind)?;
        let extra = stem.strip_prefix(expected)?.strip_suffix(kind)?;
        if expected.len() < 4 || extra.len() != 1 || !extra.as_bytes()[0].is_ascii_alphabetic() {
            return None;
        }
        let slot = format!(r"resource\zzmi\{kind}");
        self.all.iter().find_map(|s| {
            let (value, range) = s.one(&slot)?;
            if value.strip_prefix("ref ") != Some(&res.name)
                || !uses_slot(s, &range)
                || !unsigned_hash(s)
            {
                return None;
            }
            self.plain(s)?;
            s.fields.iter().find_map(|(k, v, r)| {
                let peer = texture_slot(k)?;
                let id = v.strip_prefix("ref ")?;
                if peer == kind || id != format!("resource{expected}{peer}") || !uses_slot(s, r) {
                    return None;
                }
                let sibling = self.get(id)?;
                let path = legacy::asset(self.dir, sibling, ".dds")?;
                (path.file_stem()?.eq_ignore_ascii_case(&id[8..]) && image(&path)).then_some(())
            })
        })
    }

    fn typo(&self, res: &Section, audit: &Audit) -> Option<(Edits, String)> {
        let (old, range) = res.one("filename")?;
        let rel = Path::new(old.trim_matches('"'));
        let stem = rel.file_stem()?.to_str()?;
        let kind = role(stem)?;
        let ddss = rel
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ddss"))
            && res.name.strip_prefix("resource") == Some(stem);
        if role(&res.name) != Some(kind) || !self.missing(res, audit) || !(texture(rel) || ddss) {
            return None;
        }
        self.plain(res)?;
        let folder = self.dir.join(rel.parent()?).canonicalize().ok()?;
        if !folder.starts_with(self.dir) {
            return None;
        }
        let mut candidates = audit.files.iter().filter_map(|(name, files)| {
            let path = Path::new(name);
            let base = path.file_stem()?.to_str()?;
            if !texture(path)
                || ddss
                    && !(base == stem
                        && path
                            .extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("dds")))
            {
                return None;
            }
            // A different extension or a stray trailing letter after the
            // entire semantic name. Numeric variants and prefixes are distinct.
            if !(base == stem
                || (res.name.strip_prefix("resource") == Some(base)
                    && path.extension() == rel.extension()
                    && self.extra_letter(res, stem, kind).is_some())
                || base.strip_prefix(stem).is_some_and(|t| {
                    t.len() == 1
                        && t.as_bytes()[0].is_ascii_alphabetic()
                        && path.extension() == rel.extension()
                        && res.name.strip_prefix("resource") == Some(stem)
                        && self.all.iter().any(|s| {
                            s.fields.iter().any(|(slot, v, r)| {
                                texture_slot(slot) == Some(kind)
                                    && reference(v) == Some(res.name.as_str())
                                    && uses_slot(s, r)
                            })
                        })
                }))
            {
                return None;
            }
            let [file] = files.as_slice() else {
                return None;
            };
            if file.parent() != Some(&folder) || !ordinary_member(self.dir, file) || !image(file) {
                return None;
            }
            let new = file.strip_prefix(self.dir).ok()?.to_str()?;
            if new.contains([';', '\n', '\r', '"'])
                || self.all.iter().any(|s| {
                    s.value("filename")
                        .trim_matches('"')
                        .eq_ignore_ascii_case(new)
                })
            {
                return None;
            }
            Some(new.to_owned())
        });
        let name = candidates.next()?;
        if candidates.next().is_some() {
            return None;
        }
        Some((
            vec![(range, name.clone())],
            format!("Linked texture {old} → {name}"),
        ))
    }
    fn alias(&self, name: &str, bindings: &[Binding<'_>]) -> Option<(Edits, String)> {
        let kind = role(name)?;
        let mut matches = self.all.iter().filter(|s| {
            if !word(&s.name)
                || !s.name.ends_with(kind)
                || s.fields.len() != 1
                || !s.has("filename")
            {
                return false;
            }
            if self.get(&s.name).is_none() || self.plain(s).is_none() {
                return false;
            }
            if !bindings.iter().all(|(bind, k, r)| {
                let Some(stem) = bind.name.strip_prefix("textureoverride") else {
                    return false;
                };
                if texture_slot(k) != Some(kind)
                    || !uses_slot(bind, r)
                    || s.name != format!("resource{stem}{kind}")
                {
                    return false;
                }
                if repeated(name, &s.name) || repeated(&s.name, name) {
                    return true;
                }
                // Some exporters omit "Head" on only one Accessories map.
                // The resource, filename, local part and two other maps must
                // agree before repairing the typo, even inside a colour switch.
                if !stem.contains("headaccessories")
                    || s.name.replacen("headaccessories", "accessories", 1) != name
                    || s.value("filename") != format!("{}.dds", &s.name[8..])
                {
                    return false;
                }
                bind.fields
                    .iter()
                    .filter_map(|(key, value, _)| {
                        let slot = texture_slot(key)?;
                        if slot == kind || value != &format!("ref resource{stem}{slot}") {
                            return None;
                        }
                        let peer = self.get(reference(value)?)?;
                        image(&legacy::asset(self.dir, peer, ".dds")?).then_some(slot)
                    })
                    .collect::<HashSet<_>>()
                    .len()
                    >= 2
            }) {
                return false;
            }
            let Some(file) = legacy::asset(self.dir, s, ".dds") else {
                return false;
            };
            image(&file)
        });
        let target = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        let mut edits = vec![];
        for (s, k, r) in bindings {
            if !s.one(k)?.0.starts_with("ref ") {
                return None;
            }
            edits.push(((*r).clone(), format!("ref {}", target.name)));
        }
        Some((
            edits,
            format!(
                "Reconnected [{}] → [{}] using the part name and texture slot",
                name, target.name
            ),
        ))
    }
    // A recolour can contain the default exporter scaffolding for a mesh it
    // never shipped. The missing IB must be on the sole indexed listener for
    // this component. Refuse partial meshes, other namespaces and selectors.
    fn recolour_fallback(
        &self,
        name: &str,
        s: &Section,
        range: &Range<usize>,
        audit: &Audit,
    ) -> Option<(Edits, String)> {
        let part = s.name.strip_prefix("textureoverride")?;
        let label = part.strip_suffix('a')?;
        if name != format!("resource{part}ib")
            || s.fields.len() != 4
            || s.value("match_first_index") != "0"
            || s.value("run") != "commandlistskintexture"
            || s.value("ib") != name
            || self.single(s.value("hash"))?.start != s.start
        {
            return None;
        }
        self.plain(s)?;
        let p = PROFILES.iter().find(|p| {
            p.ib == s.value("hash")
                && p.parts.len() == 1
                && p.parts[0].0 == 0
                && p.label.replace(' ', "").eq_ignore_ascii_case(label)
        })?;
        if [p.blend, p.uv, p.output]
            .iter()
            .any(|v| audit.override_ids.contains(*v))
            || audit
                .files
                .iter()
                .filter(|(k, _)| k.ends_with(".ini"))
                .flat_map(|(_, v)| v)
                .take(2)
                .count()
                > 1
            || audit
                .files
                .keys()
                .any(|n| n.ends_with(".ib") || n.ends_with(".buf") || n.ends_with(".vb"))
        {
            return None;
        }
        let colour = self.get(&format!("textureoverride{part}diffuse"))?;
        self.plain(colour)?;
        let source = colour.value("this");
        let map = self.get(source)?;
        self.plain(map)?;
        if !unsigned_hash(colour)
            || colour.fields.len() != 2
            || source != format!("resource{part}diffuse")
            || map.fields.len() != 1
            || !image(&legacy::asset(self.dir, map, ".dds")?)
        {
            return None;
        }
        let mut edits = vec![];
        let comment = |r: &Range<usize>| {
            let at = self.data[..r.start].iter().rposition(|b| *b == 10)? + 1;
            Some((at..at, "; Mod Station · use original mesh · ".into()))
        };
        if audit.override_ids.contains(p.position) {
            let pos = self.single(p.position)?;
            self.plain(pos)?;
            if pos.name != format!("textureoverride{label}position")
                || pos.value("handling") != "skip"
                || pos.fields.len() != 5 + usize::from(pos.value("$active") == "1")
                || draw_count(pos.value("draw"))? == 0
            {
                return None;
            }
            for (key, suffix) in [("vb0", "position"), ("vb2", "blend")] {
                let id = pos.value(key);
                if id != format!("resource{label}{suffix}")
                    || audit.names.contains(id)
                    || audit.bindings.get(id) != Some(&1)
                    || audit.resource_refs.get(id) != Some(&1)
                {
                    return None;
                }
            }
            if pos.has("$active") {
                for key in ["handling", "vb0", "vb2", "draw"] {
                    edits.push(comment(&pos.one(key)?.1)?);
                }
            } else {
                self.retire(pos, &mut edits)?;
            }
        }
        edits.push(comment(range)?);
        Some((
            edits,
            format!(
                "{} · removed unbound mesh commands and kept the supplied recolour on the original mesh",
                p.label
            ),
        ))
    }

    // A whole-surface recolour sometimes has an IB assignment left over
    // from exporting the original body. There is no matching custom draw.
    // Require the complete quartet of local textures and an untouched mesh.
    fn whole_recolour(&self, s: &Section, stem: &str, audit: &Audit) -> Option<()> {
        let p = PROFILES.iter().find(|p| {
            p.ib == s.value("hash")
                && matches!(p.parts.as_slice(), [(0, count)] if *count > 0)
                && p.label
                    .strip_suffix(" Body")
                    .is_some_and(|agent| stem.starts_with(&agent.to_ascii_lowercase()))
        })?;
        if !stem.ends_with('a')
            || self.single(p.ib)?.start != s.start
            || [p.position, p.blend, p.uv, p.output]
                .iter()
                .any(|id| audit.override_ids.contains(*id))
            || s.fields.len() != 8
            || !s
                .fields
                .iter()
                .any(|(k, v, _)| k == "run" && v == "commandlistskintexture")
        {
            return None;
        }
        for map in ["diffuse", "normalmap", "lightmap", "materialmap"] {
            let (v, r) = s.one(&format!(r"resource\zzmi\{map}"))?;
            let id = v.strip_prefix("ref ")?;
            if id != format!("resource{stem}{map}")
                || !uses_slot(s, &r)
                || !image(&legacy::asset(self.dir, self.get(id)?, ".dds")?)
            {
                return None;
            }
        }
        Some(())
    }

    // Some faces have a passive compatibility listener plus a diffuse-only
    // replacement. Keep both hooks and the matched index, removing only the
    // assignment to a resource that is absent throughout the package.
    fn face_recolour(&self, s: &Section, stem: &str, audit: &Audit) -> Option<()> {
        let agent = stem.strip_suffix("faceib")?;
        let listener = self.get(&format!("textureoverride{agent}.face.ib"))?;
        let diffuse = self.get(&format!("textureoverride{agent}facediffuse"))?;
        let map = self.get(diffuse.value("this"))?;
        for hook in [s, listener, diffuse] {
            self.plain(hook)?;
            if !unsigned_hash(hook) || self.single(hook.value("hash"))?.start != hook.start {
                return None;
            }
        }
        if s.fields.len() != 4
            || s.value("match_first_index") != "0"
            || s.value("run") != "commandlistskintexture"
            || listener.fields.len() != 3
            || listener.value("match_priority") != "0"
            || listener.value("run") != "commandlistskintexture"
            || diffuse.fields.len() != 2
            || map.name != format!("resource{agent}facediffuse")
            || map.fields.len() != 1
            || !image(&legacy::asset(self.dir, map, ".dds")?)
            || !PROFILES.iter().any(|p| {
                p.label
                    .split_once(' ')
                    .is_some_and(|(who, _)| who.eq_ignore_ascii_case(agent))
                    && self.by_hash.contains_key(p.ib)
            })
            || audit.files.keys().any(|f| {
                f.contains("face")
                    && (f.ends_with(".ib") || f.ends_with(".buf") || f.ends_with(".vb"))
            })
            || audit
                .names
                .iter()
                .any(|name| name.starts_with(&format!("resource{agent}face")) && name != &map.name)
        {
            return None;
        }
        Some(())
    }

    // A diffuse-only recolour sometimes reissues an entire draw despite
    // including no custom mesh. The game's own draw already follows this
    // hook. Keep its texture assignment and retire the redundant manual
    // draw only when the index count is exactly the current single part.
    fn diffuse_draw(&self, name: &str, s: &Section, audit: &Audit) -> Option<(Edits, String)> {
        let stem = s.name.strip_prefix("textureoverride")?;
        if !stem.ends_with("bodya")
            || !plain_package(self.data)
            || s.fields.len() != 6
            || self.single(s.value("hash"))?.start != s.start
            || s.value("match_first_index") != "0"
            || s.value("run") != r"commandlist\zzmi\settextures"
            || name != format!("resource{stem}ib")
            || s.value("ib") != name
            || audit
                .files
                .keys()
                .any(|k| k.ends_with(".ib") || k.ends_with(".buf") || k.ends_with(".vb"))
            || self.all.iter().any(|q| {
                q.has("handling")
                    || q.has("draw")
                    || q.start != s.start && (q.has("drawindexed") || q.has("ib"))
            })
        {
            return None;
        }
        self.plain(s)?;
        let p = PROFILES
            .iter()
            .find(|p| p.ib == s.value("hash") && p.label.ends_with(" Body"))?;
        let [(0, count)] = p.parts.as_slice() else {
            return None;
        };
        let (diffuse, slot) = s.one(r"resource\zzmi\diffuse")?;
        let id = diffuse.strip_prefix("ref ")?;
        let res = self.get(id)?;
        self.plain(res)?;
        if *count == 0
            || s.value("drawindexed").replace([' ', '\t'], "") != format!("{count},0,0")
            || s.one("drawindexed")?.1.start <= s.one("run")?.1.end
            || [p.position, p.blend, p.uv, p.output]
                .iter()
                .any(|id| audit.override_ids.contains(*id))
            || !uses_slot(s, &slot)
            || id != format!("resource{stem}diffuse")
            || res.fields.len() != 1
            || res.value("filename") != format!("{stem}diffuse.dds")
            || !image(&legacy::asset(self.dir, res, ".dds")?)
        {
            return None;
        }
        let mut edits = vec![];
        self.comment(s, "ib", &mut edits)?;
        self.comment(s, "drawindexed", &mut edits)?;
        Some((
            edits,
            format!(
                "{} · kept the recolour on the original mesh and removed a redundant {count}-index draw with no buffer",
                p.label
            ),
        ))
    }

    // A stand-alone RabbitFX pass needs the game's original body indices.
    // These paired effects share one live DDS. One exporter name is current,
    // the other is a legacy test alias. Never remap the unknown hook or
    // modify the effect controls, and refuse any partial custom geometry.
    fn body_effects(&self, audit: &Audit) -> Option<(Edits, String)> {
        if self.all.len() != 4
            || !plain_package(self.data)
            || audit.resource_refs.get("resourcebodyfx") != Some(&2)
            || audit.files.keys().any(|n| {
                n.contains("body")
                    && (n.ends_with(".ib") || n.ends_with(".buf") || n.ends_with(".vb"))
            })
        {
            return None;
        }
        let fx = self.get("resourcebodyfx")?;
        self.plain(fx)?;
        if fx.fields.len() != 1
            || fx.value("filename") != "bodyfx.dds"
            || !image(&legacy::asset(self.dir, fx, ".dds")?)
        {
            return None;
        }
        let users = self
            .all
            .iter()
            .filter(|s| s.value("ps-t17") == fx.name)
            .collect::<Vec<_>>();
        let [a, b] = users.as_slice() else {
            return None;
        };
        let mut edits = Vec::new();
        let mut canonical = false;
        let mut alias = false;
        for hook in [a, b] {
            self.plain(hook)?;
            let stem = hook.name.strip_prefix("textureoverride")?;
            let ib = hook.value("ib");
            if !stem.ends_with("bodya")
                || !unsigned_hash(hook)
                || self.single(hook.value("hash"))?.start != hook.start
                || hook.value("match_first_index") != "0"
                || ib != format!("resource{stem}ib")
                || audit.resource_refs.get(ib) != Some(&1)
                || audit.bindings.get(ib) != Some(&1)
                || !hook
                    .fields
                    .iter()
                    .filter(|(k, _, _)| k == "run")
                    .map(|(_, v, _)| v.as_str())
                    .eq(["commandlistskintexture", r"commandlist\rabbitfx\run"])
                || !hook.has(r"$\rabbitfx\brightness")
                || hook
                    .fields
                    .iter()
                    .any(|(key, value, _)| match key.as_str() {
                        "hash" | "match_first_index" | "run" | "ib" | "ps-t17" => false,
                        r"$\rabbitfx\brightness"
                        | r"$\rabbitfx\interpolate"
                        | r"$\rabbitfx\h"
                        | r"$\rabbitfx\s"
                        | r"$\rabbitfx\v" => !value.parse::<f32>().is_ok_and(f32::is_finite),
                        _ => true,
                    })
            {
                return None;
            }
            if let Some(res) = self.get(ib) {
                let profile = PROFILES.iter().find(|p| {
                    p.ib == hook.value("hash")
                        && p.label.ends_with(" Body")
                        && stem == format!("{}a", p.label.replace(' ', "").to_ascii_lowercase())
                })?;
                self.plain(res)?;
                if canonical
                    || self.part_matches(profile, hook)? != 0
                    || [profile.position, profile.blend, profile.uv, profile.output]
                        .iter()
                        .any(|id| audit.override_ids.contains(*id))
                    || res.fields.len() != 3
                    || res.value("type") != "buffer"
                    || !matches!(
                        res.value("format").trim_start_matches("dxgi_format_"),
                        "r32_uint" | "r16_uint"
                    )
                    || res.value("filename") != format!("{stem}.ib")
                    || !self.missing(res, audit)
                {
                    return None;
                }
                canonical = true;
                self.retire(res, &mut edits)?;
            } else {
                if alias || !stem.ends_with("testbodya") || audit.names.contains(ib) {
                    return None;
                }
                alias = true;
            }
            self.comment(hook, "ib", &mut edits)?;
        }
        (canonical && alias).then_some((edits,"Body lighting · restored original indices on both effect passes and kept the supplied light map and controls".into()))
    }

    fn unbound_index(
        &self,
        name: &str,
        s: &Section,
        range: &Range<usize>,
        audit: &Audit,
    ) -> Option<(Edits, String)> {
        let stem = s.name.strip_prefix("textureoverride")?;
        let face = stem.ends_with("faceib") && name == format!("resource{stem}");
        if !unsigned_hash(s)
            || !(face || name == format!("resource{stem}ib"))
            || s.has("drawindexed")
            || s.has("draw")
            || s.has("handling")
            || s.fields.iter().any(|(k, v, _)| {
                k == "run"
                    && !matches!(
                        v.as_str(),
                        "commandlistskintexture" | r"commandlist\zzmi\settextures"
                    )
            })
            || s.one("ib")?.0 != name
            || !(face || uses_slot(s, range))
        {
            return None;
        }
        if self.all.iter().any(|q| {
            q.value("hash") == s.value("hash") && (q.has("handling") || q.has("drawindexed"))
        }) {
            return None;
        }
        if face {
            self.face_recolour(s, stem, audit)?;
        } else if !PROFILES
            .iter()
            .any(|p| p.ib == s.value("hash") && self.part_matches(p, s).is_some())
        {
            // A texture-only pass over the whole face can have a stray IB
            // assignment but no matched submesh. Keep the original face IB
            // only if there are no other custom geometry hooks for this face.
            self.plain(s)?;
            if s.fields.len() == 8 {
                self.whole_recolour(s, stem, audit)?;
            } else {
                let p = PROFILES.iter().find(|p| {
                    p.ib == s.value("hash")
                        && p.label.ends_with(" Face")
                        && stem == format!("{}a", p.label.replace(' ', "").to_ascii_lowercase())
                })?;
                if self.single(p.ib)?.start != s.start
                    || [p.position, p.blend, p.uv, p.output]
                        .iter()
                        .any(|v| self.by_hash.contains_key(v))
                    || s.fields.len() != 4
                    || s.value("run") != r"commandlist\zzmi\settextures"
                {
                    return None;
                }
                let diffuse = s.value(r"resource\zzmi\diffuse").strip_prefix("ref ")?;
                if diffuse != format!("resource{stem}diffuse")
                    || !image(&legacy::asset(self.dir, self.get(diffuse)?, ".dds")?)
                {
                    return None;
                }
            }
        }
        let mut edits = vec![];
        let at = self.data[..range.start].iter().rposition(|b| *b == 10)? + 1;
        edits.push((
            at..at,
            "; Mod Station · use original index buffer · ".into(),
        ));
        Some((
            edits,
            format!(
                "[{}] · restored the game index buffer for a texture-only override",
                s.name
            ),
        ))
    }

    // A selector with a single absent colour must preserve the working arm
    // and keybind. Only a proven sibling using the same texture ID qualifies.
    fn colour_pair(&self, s: &Section, name: &str, filename: &str) -> Option<()> {
        let stem = s.name.strip_prefix("textureoverride")?;
        let prefix = format!("resource{stem}");
        let tag = name.strip_prefix(&prefix)?;
        let (hash, suffix) = filename.strip_suffix(".png")?.split_once('_')?;
        if hash.len() != 8
            || !hash.bytes().all(|c| c.is_ascii_hexdigit())
            || tag != suffix
            || tag.is_empty()
            || !tag.bytes().all(|c| c.is_ascii_alphabetic())
            || s.has("ib")
            || s.has("handling")
            || s.has("drawindexed")
            || s.value("run") != r"commandlist\zzmi\settextures"
            || !PROFILES
                .iter()
                .any(|p| p.ib == s.value("hash") && self.part_matches(p, s).is_some())
        {
            return None;
        }
        let mut values = s
            .fields
            .iter()
            .filter(|(k, _, _)| k == r"resource\zzmi\diffuse");
        let first = values.next()?.1.strip_prefix("ref ")?;
        let second = values.next()?.1.strip_prefix("ref ")?;
        if values.next().is_some() || first == second {
            return None;
        }
        let other = if first == name {
            second
        } else if second == name {
            first
        } else {
            return None;
        };
        let variant = other.strip_prefix(&prefix)?;
        let res = self.get(other)?;
        if res.value("filename") != format!("{hash}_{variant}.png")
            || !image(&legacy::asset(self.dir, res, ".png")?)
        {
            return None;
        }
        Some(())
    }

    // Some exporters omit the neutral normal entirely. Restrict this to
    // a passive, fully named four-map setup on the same actor. The only
    // missing slot must be the normal and all three peers must be readable.
    fn passive_normal(&self, s: &Section, audit: &Audit) -> Option<()> {
        self.plain(s)?;
        let part = s.name.strip_prefix("textureoverride")?;
        if s.fields.len() != 6
            || self.single(s.value("hash"))?.start != s.start
            || !plain_package(self.data)
            || !PROFILES.iter().any(|p| {
                p.ib == s.value("hash")
                    && p.label.split_once(' ').is_some_and(|(who, kind)| {
                        matches!(kind, "Body" | "Legs")
                            && ["bodya", "legsa"]
                                .iter()
                                .any(|suffix| part.eq_ignore_ascii_case(&format!("{who}{suffix}")))
                    })
            })
            || audit.files.keys().any(|n| n.contains("normalmap"))
        {
            return None;
        }
        for kind in ["diffuse", "lightmap", "materialmap"] {
            let (value, range) = s.one(&format!(r"resource\zzmi\{kind}"))?;
            let name = value.strip_prefix("ref ")?;
            let res = self.get(name)?;
            self.plain(res)?;
            if name != format!("resource{part}{kind}")
                || !uses_slot(s, &range)
                || res.fields.len() != 1
                || res.value("filename") != format!("{part}{kind}.dds")
                || !image(&legacy::asset(self.dir, res, ".dds")?)
            {
                return None;
            }
        }
        Some(())
    }

    fn resolution_alias(&self, label: &str, expected: &str) -> Option<()> {
        let [agent, part, kind, size] = label.split('.').collect::<Vec<_>>().try_into().ok()?;
        if !matches!(size, "1024" | "2048")
            || !matches!(part, "haira" | "bodya")
            || role(expected) != Some(kind)
            || expected != format!("{agent}{part}{kind}")
        {
            return None;
        }
        let hook = self.get(&format!("textureoverride{agent}{part}"))?;
        let component = format!("{agent}{}", part.strip_suffix('a')?);
        let profile = PROFILES.iter().find(|p| {
            p.ib == hook.value("hash") && p.label.replace(' ', "").eq_ignore_ascii_case(&component)
        })?;
        if self.part_matches(profile, hook)? != 0
            || hook.value("run") != "commandlistskintexture"
            || hook.value("ib") != format!("resource{agent}{part}ib")
        {
            return None;
        }
        Some(())
    }

    fn fallback(
        &self,
        name: &str,
        audit: &Audit,
        bindings: &[Binding<'_>],
    ) -> Option<(Edits, String)> {
        if bindings.is_empty()
            || audit.bindings.get(name).copied() != Some(bindings.len())
            || audit
                .resource_refs
                .get(name)
                .is_some_and(|count| *count > bindings.len())
            || bindings
                .iter()
                .any(|(s, _, _)| !unsigned_hash(s) || self.get(&s.name).is_none())
        {
            return None;
        }
        let is_written = || {
            self.all
                .iter()
                .any(|a| a.fields.iter().any(|(k, _, _)| k == name))
        };
        let mut edits = vec![];
        let file = if let Some(res) = self.get(name) {
            if res.fields.len() != 1
                || !texture(Path::new(res.value("filename").trim_matches('"')))
                || !self.missing(res, audit)
                || is_written()
            {
                return None;
            }
            self.plain(res)?;
            // Never disable an unresolved spelling when a close filename
            // might instead identify the supplied texture.
            let filename = res.value("filename").trim_matches('"');
            let stem = Path::new(filename).file_stem()?.to_str()?;
            if audit.files.keys().any(|n| {
                let p = Path::new(n);
                texture(p)
                    && p.file_stem().and_then(|v| v.to_str()).is_some_and(|s| {
                        s == stem
                            || name.strip_prefix("resource") == Some(s)
                            || s.strip_prefix(stem).is_some_and(|t| {
                                t.len() == 1 && t.as_bytes()[0].is_ascii_alphabetic()
                            })
                    })
            }) {
                return None;
            }
            self.retire(res, &mut edits)?;
            filename
        } else {
            if audit.names.contains(name) || is_written() {
                return None;
            }
            if let [(s, "ib", r)] = bindings {
                return self
                    .diffuse_draw(name, s, audit)
                    .or_else(|| self.recolour_fallback(name, s, r, audit))
                    .or_else(|| self.unbound_index(name, s, r, audit));
            }
            if name == "resourcefacelightfx"
                && let [(s, "ps-t17", r)] = bindings
            {
                return self.absent_face_light(s, r, audit);
            }
            let stem = name.strip_prefix("resource")?;
            if audit.files.keys().any(|k| {
                let p = Path::new(k);
                texture(p) && p.file_stem().is_some_and(|v| v.eq_ignore_ascii_case(stem))
            }) {
                // Allow named colour variants such as DiffuseSteel only if
                // both their part and slot are explicit. Never infer a slot
                // from the filename or replace a missing IB with an image.
                for (s, key, range) in bindings {
                    if let Some(kind) = texture_slot(key) {
                        let label = s.name.strip_prefix("textureoverride")?;
                        if !uses_slot(s, range)
                            || !(role(name) == Some(kind)
                                || stem.starts_with(&format!("{label}{kind}")))
                        {
                            return None;
                        }
                    } else if role(name).is_none() || (*key != "this" && !pixel_slot(key)) {
                        return None;
                    }
                }
                let path = self.unique_texture(stem, audit)?;
                return Some((
                    self.texture_declaration(name, &path),
                    format!("Restored missing resource [{name}] → {path}"),
                ));
            }
            if let Some(alias) = self.alias(name, bindings) {
                return Some(alias);
            }
            role(name)?;
            name
        };
        for (s, key, range) in bindings {
            match *key {
                "this" if file != name && s.fields.len() == 4 && s.value("this") == name => {
                    self.conditional_face(s, name, file)?;
                    self.retire(s, &mut edits)?;
                }
                "this"
                    if s.fields.len() == 2 && s.value("this") == name && role(name).is_some() =>
                {
                    if self.plain(s).is_none() {
                        // Some exports use bare dashed dividers. Accept those
                        // as decorations only, never a conditional replacement.
                        let lines = self.lines(s)?;
                        if lines
                            .iter()
                            .filter(|line| !(line.len() >= 5 && line.bytes().all(|c| c == b'-')))
                            .count()
                            != 2
                        {
                            return None;
                        }
                    }
                    let label = s.name.strip_prefix("textureoverride")?;
                    let expected = name.strip_prefix("resource")?;
                    // Some exporters register a second resolution hook
                    // pointing to the same absent file as the primary hook.
                    if label != expected
                        && !((label.strip_suffix("1024") == Some(expected)
                            || file == name && self.resolution_alias(label, expected).is_some())
                            && bindings.iter().any(|(q, k, _)| {
                                *k == "this"
                                    && q.name.strip_prefix("textureoverride") == Some(expected)
                            }))
                    {
                        return None;
                    }
                    self.retire(s, &mut edits)?;
                }
                k if k.starts_with(r"resource\zzmi\") => {
                    let kind = texture_slot(k)?;
                    if !uses_slot(s, range)
                        || !s.fields.iter().any(|(key, v, r)| {
                            key == k && r == *range && v.strip_prefix("ref ") == Some(name)
                        })
                    {
                        return None;
                    }
                    if kind == "diffuse" && role(name).is_none() {
                        self.colour_pair(s, name, file)?;
                    } else {
                        if role(name) != Some(kind)
                            || s.one(k).is_none()
                            || file == name && !passive_name(s, name, kind)
                        {
                            return None;
                        }
                        if s.has("ib") {
                            if s.fields.iter().any(|(key, v, _)| key == "ib" && !word(v)) {
                                return None;
                            }
                        } else {
                            // Passive handlers need a declared local texture
                            // or a verified, otherwise complete normal slot.
                            if file == name
                                && (kind != "normalmap" || self.passive_normal(s, audit).is_none())
                                || s.has("handling")
                                || s.has("drawindexed")
                                || s.has("draw")
                                || s.value("run") != r"commandlist\zzmi\settextures"
                                || !passive_name(s, name, kind)
                            {
                                return None;
                            }
                        }
                    }
                    // SlotFix uses "unless_null" and retains the original slot.
                    edits.push(((*range).clone(), "null".into()));
                }
                k if k.starts_with("ps-t") => {
                    self.optional_pixel_slot(s, k, name, range)?;
                    self.line_note(range, &mut edits)?;
                }
                _ => return None,
            }
        }
        Some((
            edits,
            format!("Kept the original game texture · missing {file}"),
        ))
    }
}

impl Model<'_> {
    // A replacement may be bundled as <original IB>.ini alongside a full
    // outfit export still claiming that component. Unlike split_export both
    // INIs are drawing. Require the companion's final, complete draw including
    // the local texture set before disabling a single obsolete handler.
    fn stale_export(
        &self,
        owner: &Model,
        old: &Profile,
        now: &Profile,
        audit: &Audit,
    ) -> Option<Edits> {
        if old.parts.len() != 1
            || now.parts.len() != 1
            || old.parts[0].0 != 0
            || now.parts[0].0 != 0
        {
            return None;
        }
        let label = old.label.replace(' ', "").to_ascii_lowercase();
        let hook = format!("textureoverride{label}");
        let res = format!("resource{label}");
        let id = format!("resource{}", old.ib);
        let skin = owner.single(now.blend)?;
        let uv = owner.single(now.uv)?;
        let vb0 = format!("{id}position");
        let vb2 = format!("{id}blend");
        let vb1 = format!("{id}texcoord");
        if skin.value("vb0") != vb0
            || one_value(skin, "vb2")? != vb2
            || uv.value("vb1") != vb1
            || skin.value("handling") != "skip"
            || !skin.has("draw")
        {
            return None;
        }
        let active = owner.single(now.ib)?;
        if bound_index(active)? != format!("{id}head")
            || active.value("handling") != "skip"
            || active.value("drawindexed") != "auto"
        {
            return None;
        }
        for key in ["ps-t3", "ps-t4", "ps-t5", "ps-t6"] {
            let map = active.value(key);
            if !map.starts_with(&format!("resource_{}-", old.ib))
                || !matches!(
                    (key, role(map)?),
                    ("ps-t3", "diffusemap")
                        | ("ps-t4", "normalmap")
                        | ("ps-t5", "lightmap")
                        | ("ps-t6", "highlightmap" | "maskmap" | "materialmap")
                )
                || !image(&legacy::asset(owner.dir, owner.get(map)?, ".dds")?)
            {
                return None;
            }
        }
        let plan = owner.plan(now, false)?;
        if plan.high.checked_add(1)? != plan.n || !plan.edits.is_empty() {
            return None;
        }

        let pos = self.single(old.position)?;
        let tex = self.single(old.uv)?;
        let limit = self.single(old.output)?;
        let ib = self.get(&format!("{hook}ib"))?;
        let part = self.get(&format!("{hook}a"))?;
        if self.by_hash.contains_key(old.blend)
            || self.by_hash.get(old.ib)?.len() != 2
            || pos.name != format!("{hook}position")
            || pos.fields.len() != 5
            || pos.value("handling") != "skip"
            || draw_count(pos.value("draw"))? == 0
            || tex.name != format!("{hook}texcoord")
            || tex.fields.len() != 2
            || limit.name != format!("{hook}vertexlimitraise")
            || limit.fields.len() != 1
            || ib.value("hash") != old.ib
            || ib.value("handling") != "skip"
            || ib.value("drawindexed") != "auto"
            || ib.fields.len() != 3
            || part.value("hash") != old.ib
            || part.value("match_first_index") != "0"
            || part.value("run") != "commandlistskintexture"
            || part.value("ib") != format!("{res}aib")
            || part.fields.len() != 4
        {
            return None;
        }
        // The stale export can reference its own absent streams or the
        // companion's complete set. Never mix sets or overwrite partial data.
        let shared = pos.value("vb0") == vb0 && pos.value("vb2") == vb2 && tex.value("vb1") == vb1;
        if !shared
            && (pos.value("vb0") != format!("{res}position")
                || pos.value("vb2") != format!("{res}blend")
                || tex.value("vb1") != format!("{res}texcoord"))
        {
            return None;
        }
        let mut edits = vec![];
        for section in [pos, tex, limit, ib, part] {
            self.plain(section)?;
            self.retire(section, &mut edits)?;
        }
        for suffix in ["position", "blend", "texcoord", "aib"] {
            let name = format!("{res}{suffix}");
            let resource = self.get(&name)?;
            let expected = if suffix == "aib" {
                format!("{label}a.ib")
            } else {
                format!("{label}{suffix}.buf")
            };
            let count = usize::from(!shared || suffix == "aib");
            if resource.value("filename") != expected
                || resource.value("type") != "buffer"
                || resource.fields.len() != 3
                || !self.missing(resource, audit)
                || audit.bindings.get(&name).copied().unwrap_or(0) != count
                || audit.resource_refs.get(&name).copied().unwrap_or(0) != count
            {
                return None;
            }
            self.plain(resource)?;
            self.retire(resource, &mut edits)?;
        }
        Some(edits)
    }
}

fn plain_package(data: &[u8]) -> bool {
    std::str::from_utf8(data).is_ok_and(|src| {
        src.lines().all(|line| {
            let code = line
                .trim_start_matches('\u{feff}')
                .trim_start()
                .to_ascii_lowercase();
            !code.starts_with("namespace") && !code.starts_with("[include")
        })
    })
}

// Two parallel outfit variants sometimes both substitute an absent normal
// map for the same shared game texture. Require a matching pair of passive
// declarations and reconcile both in the same transaction, or neither.
fn paired_normal(
    a: &mut (PathBuf, Vec<u8>),
    b: &mut (PathBuf, Vec<u8>),
    audit: &Audit,
) -> Option<String> {
    let left = a.0.parent()?;
    let right = b.0.parent()?;
    if left.parent() != right.parent()
        || a.0.file_name() != b.0.file_name()
        || !audit.override_ids.contains("ebac056e")
    {
        return None;
    }
    let cfg_a = sections(&a.1);
    let cfg_b = sections(&b.1);
    let mut after_a = a.1.clone();
    let mut after_b = b.1.clone();
    let mut id = None;
    for (model, out) in [
        (Model::new(left, &a.1, &cfg_a, &[]), &mut after_a),
        (Model::new(right, &b.1, &cfg_b, &[]), &mut after_b),
    ] {
        let hook = model.single("ebac056e")?;
        let name = hook.value("this");
        let stem = name.strip_prefix("resource")?;
        if !word(name)
            || role(name) != Some("normalmap")
            || hook.fields.len() != 2
            || hook.name.strip_prefix("textureoverride")? != stem
            || audit.bindings.get(name) != Some(&2)
            || audit.resource_refs.get(name) != Some(&2)
        {
            return None;
        }
        let map = model.get(name)?;
        let file = map.value("filename");
        if map.fields.len() != 1
            || !texture(Path::new(file))
            || Path::new(file).file_stem()?.to_str()? != stem
            || !model.missing(map, audit)
            || audit
                .files
                .keys()
                .any(|key| texture(Path::new(key)) && key.starts_with(stem))
            || id
                .replace(file.to_owned())
                .is_some_and(|other| other != file)
        {
            return None;
        }
        let mut edits = vec![];
        for s in [hook, map] {
            model.plain(s)?;
            model.retire(s, &mut edits)?;
        }
        if !splice(out, edits) {
            return None;
        }
    }
    a.1 = after_a;
    b.1 = after_b;
    id
}

pub(crate) fn link_package(
    configs: &mut [(PathBuf, Vec<u8>)],
    audit: &Audit,
    actions: &mut [Vec<String>],
    report: &mut Report,
    staged: &[(PathBuf, Vec<u8>)],
) -> bool {
    if material_pair::package(configs, audit, actions, report, staged) {
        return true;
    }
    let [a, b] = configs else { return false };
    if !ordinary_member(&audit.root, &a.0)
        || !ordinary_member(&audit.root, &b.0)
        || !plain_package(&a.1)
        || !plain_package(&b.1)
    {
        return false;
    }
    let (Some(left), Some(right)) = (a.0.parent(), b.0.parent()) else {
        return false;
    };
    if left.parent() == Some(right) || right.parent() == Some(left) {
        let entries_a = sections(&a.1);
        let entries_b = sections(&b.1);
        let first = Model::new(left, &a.1, &entries_a, staged);
        let second = Model::new(right, &b.1, &entries_b, staged);
        let updates = [
            first.split_export(&second, &b.0, audit),
            second.split_export(&first, &a.0, audit),
        ];
        let mut changed = false;
        for (i, (file, patch)) in [a, b].into_iter().zip(updates).enumerate() {
            if let Some((bytes, notes)) = patch {
                file.1 = bytes;
                report.fixes += notes.len();
                actions[i].extend(notes);
                changed = true;
            }
        }
        return changed;
    }
    if left != right {
        if let Some((idx, data, note)) = cycles::split_palette((&a.0, &a.1), (&b.0, &b.1), audit) {
            if idx == 0 {
                a.1 = data;
            } else {
                b.1 = data;
            }
            actions[idx].push(note);
            report.fixes += 1;
            return true;
        }
        let Some(file) = paired_normal(a, b, audit) else {
            return false;
        };
        for changes in actions {
            changes.push(format!(
                "Change   Kept the original game texture · missing {file} in both outfit variants"
            ));
            report.fixes += 1;
        }
        return true;
    }
    let hash = |path: &Path| {
        path.file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| s.len() == 8 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            .map(str::to_ascii_lowercase)
    };
    let (main, peer, idx, ib) = match (hash(&a.0), hash(&b.0)) {
        (Some(h), None) => (b, a, 1, h),
        (None, Some(h)) => (a, b, 0, h),
        _ => return false,
    };
    let Some(dir) = main.0.parent() else {
        return false;
    };
    let master = sections(&main.1);
    let other = sections(&peer.1);
    let partial = Model::new(dir, &main.1, &master, staged);
    let owner = Model::new(dir, &peer.1, &other, staged);
    if !partial.by_hash.contains_key(ib.as_str()) {
        return false;
    }
    let candidates = PROFILES
        .iter()
        .map(|p| (p, p))
        .chain(migrate::HISTORY.iter().map(|r| (&r.then, r.now)));
    let Some((edits, label)) = candidates
        .filter(|(p, _)| p.ib == ib)
        .find_map(|(old, now)| {
            partial
                .stale_export(&owner, old, now, audit)
                .map(|edits| (edits, &old.label))
        })
    else {
        return false;
    };
    if !splice(&mut main.1, edits) {
        return false;
    }
    report.fixes += 1;
    report.draw_fixes += 1;
    actions[idx].push(format!("Change   {label} · removed competing draw with missing buffers · verified mesh and four texture bindings in {ib}.ini"));
    true
}

#[path = "draw_asset_cycles.rs"]
mod cycles;

// Hair-only packages can include a second, complete body override table
// with *none* of its buffers or materials. Leaving handling=skip active can
// hide the whole body. Require a verified hair draw, the exact body profile
// and every expected placeholder. A partial body or a switch vetoes this.
impl Model<'_> {
    fn absent_body(&self, skin: &Section, audit: &Audit) -> Option<(Edits, String)> {
        let stem = skin
            .name
            .strip_prefix("textureoverride")?
            .strip_suffix("blend")?;
        let owner = stem.strip_suffix("body")?;
        let prefix = format!("resource{stem}");
        let hook = format!("textureoverride{stem}");
        let p = PROFILES.iter().find(|p| {
            p.blend == skin.value("hash")
                && p.label.eq_ignore_ascii_case(&format!("{owner} Body"))
                && matches!(p.parts.as_slice(),[(0,n)] if *n>0)
        })?;
        let (stride, fmt) = p.layout()?;
        let width = migrate::width(fmt);
        if !plain_package(self.data)
            || self.by_hash.contains_key(p.position)
            || self.by_hash.get(p.ib)?.len() != 2
            || self.single(p.blend)?.start != skin.start
            || !self.missing(self.get(&format!("{prefix}position"))?, audit)
            || self.by_name.contains_key("commandlistskintexture")
            || audit.files.keys().any(|name| name.starts_with(stem))
        {
            return None;
        }
        let uv = self.single(p.uv)?;
        let limit = self.single(p.output)?;
        let global = self.get(&format!("{hook}ib"))?;
        let part = self.get(&format!("{hook}a"))?;
        let draw = draw_count(skin.value("draw"))?;
        if draw == 0
            || !self
                .lines(skin)?
                .iter()
                .map(|s| s.replace([' ', '\t'], ""))
                .eq([
                    format!("hash={}", p.blend),
                    "handling=skip".to_owned(),
                    format!("vb2={prefix}blend"),
                    "ifdraw_type==1".to_owned(),
                    format!("vb0={prefix}position"),
                    format!("draw={draw},0"),
                    "endif".to_owned(),
                ])
            || uv.name != format!("{hook}texcoord")
            || uv.fields.len() != 2
            || uv.value("vb1") != format!("{prefix}texcoord")
            || limit.name != format!("{hook}vertexlimitraise")
            || limit.fields.len() != 3
            || numeric(limit.value("override_vertex_count"))? != draw
            || numeric(limit.value("override_byte_stride"))? != 40 + stride + width
            || global.value("hash") != p.ib
            || global.fields.len() != 3
            || global.value("handling") != "skip"
            || global.value("drawindexed") != "auto"
            || part.value("hash") != p.ib
            || part.fields.len() != 5
            || part.value("match_first_index") != "0"
            || part.value("run") != "commandlistskintexture"
            || part.value("ib") != format!("{prefix}aib")
            || part.value("ps-t4") != format!("{prefix}anormalmap")
        {
            return None;
        }
        let mut edits = Vec::new();
        for section in [uv, limit, global, part] {
            self.plain(section)?;
        }
        for section in [skin, uv, limit, global] {
            self.retire(section, &mut edits)?;
        }
        // Keep the passive texture listener. Only the absent IB and normal
        // map are removed, with their original values preserved as comments.
        for key in ["ib", "ps-t4"] {
            self.comment(part, key, &mut edits)?;
        }

        for (role, bytes) in [
            ("position", 40),
            ("blend", stride),
            ("texcoord", width),
            ("aib", 0),
        ] {
            let name = format!("{prefix}{role}");
            let res = self.get(&name)?;
            self.plain(res)?;
            if res.fields.len() != 3
                || res.value("type") != "buffer"
                || !self.missing(res, audit)
                || audit.resource_refs.get(&name) != Some(&1)
            {
                return None;
            }
            if bytes == 0 {
                if res.value("filename") != format!("{stem}a.ib")
                    || !matches!(
                        res.value("format").trim_start_matches("dxgi_format_"),
                        "r16_uint" | "r32_uint"
                    )
                {
                    return None;
                }
            } else if res.value("filename") != format!("{stem}{role}.buf")
                || numeric(res.value("stride"))? != bytes
            {
                return None;
            }
            self.retire(res, &mut edits)?;
        }
        for kind in ["diffuse", "normalmap", "lightmap", "materialmap"] {
            let name = format!("{prefix}a{kind}");
            let res = self.get(&name)?;
            self.plain(res)?;
            let uses = if kind == "normalmap" { 3 } else { 2 };
            if res.fields.len() != 1
                || res.value("filename") != format!("{stem}a{kind}.dds")
                || !self.missing(res, audit)
                || audit.resource_refs.get(&name) != Some(&uses)
            {
                return None;
            }
            self.retire(res, &mut edits)?;
            for label in [
                format!("{hook}a{kind}"),
                format!("textureoverride{owner}.bodya.{kind}.1024"),
            ] {
                let s = self.get(&label)?;
                self.plain(s)?;
                if s.fields.len() != 2
                    || !unsigned_hash(s)
                    || s.value("this") != name
                    || self.single(s.value("hash"))?.start != s.start
                {
                    return None;
                }
                self.retire(s, &mut edits)?;
            }
        }
        let hair = PROFILES
            .iter()
            .find(|p| p.label.eq_ignore_ascii_case(&format!("{owner} Hair")))?;
        let plan = self.plan(hair, false)?;
        if plan.high.checked_add(1)? != plan.n {
            return None;
        }
        Some((
            edits,
            format!(
                "{} · kept the verified custom hair and restored the game's body because the body mesh and all four materials are absent",
                p.label
            ),
        ))
    }
}

pub(crate) fn apply(path: &Path, data: &[u8], audit: &mut Audit) -> Option<Vec<u8>> {
    let all = sections(data);
    let model = Model::new(path.parent()?, data, &all, &[]);
    let mut changes = vec![];
    let mut binds = std::collections::BTreeMap::<_, Vec<_>>::new();
    let mut verified = HashSet::new();
    let mut standalone = None;
    let mut skipped_body = Vec::new();
    if let Some(fix) = material_pair::hair(&model, audit, material_pair::HAIR_MATERIAL) {
        changes.push(fix);
    }
    if let Some(fix) = model.fixed_makeup(audit) {
        changes.push(fix);
    }
    let mut handled_images = HashSet::new();
    if let Some((edits, note, names)) = model.partial_skin(audit) {
        handled_images = names;
        changes.push((edits, note));
    }
    if let Some(fix) = model.body_effects(audit) {
        changes.push(fix);
    }
    for s in &all {
        if s.name.ends_with("bodyblend")
            && s.has("draw")
            && let Some(fix) = model.absent_body(s, audit)
        {
            skipped_body.extend(s.value("vb0").strip_suffix("position"));
            changes.push(fix);
        }
        if s.name.starts_with("commandlist")
            && s.has("this")
            && *standalone.get_or_insert_with(|| {
                plain_package(data)
                    && audit
                        .files
                        .iter()
                        .filter(|(k, _)| k.ends_with(".ini"))
                        .flat_map(|(_, v)| v)
                        .take(2)
                        .count()
                        <= 1
            })
            && let Some(fix) = model.map_cycle(s, audit, &mut verified)
        {
            changes.push(fix);
        }
        if s.name.starts_with("resource")
            && s.fields.len() == 1
            && s.has("filename")
            && model.get(&s.name).is_some()
        {
            if let Some(fix) = model.typo(s, audit) {
                changes.push(fix)
            }
        }
        for (k, v, r) in &s.fields {
            if let Some(name) = reference(v) {
                binds.entry(name).or_default().push((s, k.as_str(), r));
            }
        }
    }
    for (name, bindings) in binds {
        if handled_images.contains(name) || skipped_body.iter().any(|stem| name.starts_with(*stem))
        {
            continue;
        }
        if let Some(fix) = model.fallback(name, audit, &bindings) {
            changes.push(fix);
        }
    }
    if changes.is_empty() {
        return None;
    }
    let mut out = data.to_vec();
    let mut edits = vec![];
    for (fix, _) in &mut changes {
        edits.append(fix);
    }
    if !splice(&mut out, edits) {
        return None;
    }
    // A texture-only recolour may require removal of an invalid mesh draw.
    // Count that separately from pure image or passive-listener changes.
    let mesh_draws = |sections: &[Section]| {
        sections
            .iter()
            .filter(|s| {
                s.has("vb0") && s.has("draw") && s.value("handling") == "skip"
                    || s.has("ib")
                        && s.has("drawindexed")
                        && s.value("run") == r"commandlist\zzmi\settextures"
            })
            .count()
    };
    let before = mesh_draws(&all);
    if before > 0 {
        audit.report.draw_fixes += before.saturating_sub(mesh_draws(&sections(&out)));
    }
    for (_, note) in changes {
        audit.report.lines.push(format!("Change   {note}"));
        audit.report.fixes += 1;
    }
    Some(out)
}
