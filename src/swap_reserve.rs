//! Persistent F10 protection. XXMI 1.4.6 takes the maximum byte width
//! and the maximum UAV element count per output hash at resource creation.
//! It cannot enlarge a live buffer when a different outfit is enabled.
//! Mirror only numeric capacity, never commands from disabled mods.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::os::windows::fs::MetadataExt;

const FILE: &str = "ModStation-F10.ini";
const HEADER: &str = "; Mod Station F10 swap protection v1 ";
const MAX_INI: u64 = 8 * 1024 * 1024;
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Size {
    count: usize,
    stride: usize,
    uav: Option<usize>,
}
impl Size {
    fn bytes(self) -> usize {
        self.count * self.stride
    }
    fn elements(self) -> usize {
        self.bytes() / self.uav.unwrap_or(self.stride)
    }
}

#[derive(Default)]
struct Plan {
    entries: BTreeMap<String, BTreeSet<Size>>,
    outfits: BTreeSet<String>,
    checked: usize,
    skipped: usize,
}

#[derive(Default)]
pub(crate) struct Summary {
    pub meshes: usize,
    pub checked: usize,
    pub skipped: usize,
    pub changed: bool,
    pub outfits: BTreeSet<String>,
}

fn valid(hash: &str) -> bool {
    hash.len() == 8 && hash != "00000000" && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

fn active_name(p: &Path) -> bool {
    let n = p.file_name().unwrap_or_default().to_string_lossy();
    !n.starts_with('.') && !n.to_ascii_lowercase().starts_with("disabled")
}

struct FileIndex<'a> {
    dir: &'a Path,
    named: HashMap<&'a str, Option<&'a Section>>,
    hooks: HashMap<&'a str, Vec<&'a Section>>,
}
impl<'a> FileIndex<'a> {
    fn new(dir: &'a Path, all: &'a [Section]) -> Self {
        let mut index = Self {
            dir,
            named: HashMap::new(),
            hooks: HashMap::new(),
        };
        for s in all {
            index
                .named
                .entry(&s.name)
                .and_modify(|v| *v = None)
                .or_insert(Some(s));
            if s.name.starts_with("textureoverride") && valid(s.value("hash")) {
                index.hooks.entry(s.value("hash")).or_default().push(s);
            }
        }
        index
    }
    fn section(&self, n: &str) -> Option<&'a Section> {
        self.named.get(n).copied().flatten()
    }
    fn stream(&self, name: &str, slot: usize) -> Option<usize> {
        if !name.starts_with("resource") {
            return None;
        }
        let s = self.section(name)?;
        let stride = s.value("stride").parse::<u64>().ok()?;
        if !match slot {
            0 => stride == 40,
            1 => (4..=64).contains(&stride) && stride % 4 == 0,
            2 => matches!(stride, 4 | 8 | 16 | 24 | 32),
            _ => false,
        } {
            return None;
        }
        let file = legacy::asset(self.dir, s, ".buf")?;
        let meta = fs::metadata(file).ok()?;
        (meta.is_file() && meta.len() % stride == 0).then_some((meta.len() / stride) as usize)
    }

    fn sources(&self, limit: &Section) -> Option<Vec<&'a Section>> {
        let hash = limit.value("hash");
        // Named aliases and command lists may be shared by multiple outfits.
        // On current game profiles follow the actual hooks rather than names.
        let mut pending = Vec::new();
        for p in draws::PROFILES.iter().filter(|p| p.output == hash) {
            if self.hooks.contains_key(p.ib)
                && self.hooks.contains_key(p.uv)
                && (self.hooks.contains_key(p.blend) || self.hooks.contains_key(p.position))
            {
                for key in [p.blend, p.position, p.uv] {
                    if let Some(matches) = self.hooks.get(key) {
                        pending.extend_from_slice(matches);
                    }
                }
            }
        }
        if pending.is_empty() {
            // Some LODs are absent from importer metadata. Require the exact
            // companion hooks and the same three actual streams for those.
            let (stem, suffix) = limit.name.split_once("vertexlimitraise")?;
            let sibling = |k: &str| {
                self.section(&format!("{stem}{k}{suffix}"))
                    .filter(|s| valid(s.value("hash")))
            };
            let skin = sibling("blend").or_else(|| sibling("position"))?;
            let uv = sibling("texcoord")?;
            let part = sibling("a").or_else(|| sibling("ib"))?;
            let distinct = HashSet::from([
                hash,
                skin.value("hash"),
                uv.value("hash"),
                part.value("hash"),
            ]);
            if distinct.len() != 4 {
                return None;
            }
            pending.extend([skin, uv]);
        }
        Some(pending)
    }
    fn capacity(&self, s: &Section) -> Option<Size> {
        if !valid(s.value("hash")) || !s.name.starts_with("textureoverride") {
            return None;
        }
        let requested = s.value("override_vertex_count").parse::<usize>().ok()?;
        let stride = s.value("override_byte_stride").parse::<usize>().ok()?;
        let uav = if s.has("uav_byte_stride") {
            Some(s.value("uav_byte_stride").parse::<usize>().ok()?)
        } else {
            None
        };
        if !(3..=2_000_000).contains(&requested)
            || !(40..=128).contains(&stride)
            || stride % 4 != 0
            || uav.is_some_and(|u| !(4..=128).contains(&u) || u % 4 != 0)
        {
            return None;
        }
        let mut pending = self.sources(s)?;
        let mut seen = HashSet::new();
        let mut draws = BTreeSet::new();
        let mut refs: [HashSet<&str>; 3] = Default::default();
        while let Some(node) = pending.pop() {
            if !seen.insert(node.start) {
                continue;
            }
            if seen.len() > 128 {
                return None;
            }
            for (field, val, _) in &node.fields {
                match field.as_str() {
                    "run" if val.starts_with("commandlist") => {
                        if let Some(other) = self.section(val) {
                            pending.push(other);
                        }
                    }
                    "vb0" | "vb1" | "vb2" => {
                        refs[(field.as_bytes()[2] - b'0') as usize]
                            .insert(val.strip_prefix("ref ").unwrap_or(val));
                    }
                    "draw" => {
                        if let Some(n) = draws::draw_count(val) {
                            draws.insert(n);
                        }
                    }
                    _ => (),
                }
            }
        }
        if draws.is_empty() || refs.iter().any(|r| r.is_empty() || r.len() > 512) {
            return None;
        }
        let mut available = Vec::new();
        for (i, names) in refs.iter().enumerate() {
            available.push(
                names
                    .iter()
                    .filter_map(|res| self.stream(res, i))
                    .collect::<HashSet<_>>(),
            );
        }
        // Some exporters round a draw up or pad the limit. A small margin
        // is only allowed with three mutually consistent local buffers.
        let proven = available[0]
            .iter()
            .copied()
            .filter(|n| {
                available[1].contains(n)
                    && available[2].contains(n)
                    && *n >= 3
                    && n.abs_diff(requested) <= (*n / 100).max(16)
                    && (draws.contains(n) || draws.contains(&requested))
            })
            .max()?;
        let count = if draws.contains(&proven) {
            proven.max(requested)
        } else {
            requested
        };
        let size = Size { count, stride, uav };
        (size.bytes() <= 128 * 1024 * 1024 && size.elements() >= 3).then_some(size)
    }
}

impl Plan {
    fn add(&mut self, ini: &Path, mod_dir: &Path) -> Result<()> {
        let meta = fs::symlink_metadata(ini)?;
        if meta.len() > MAX_INI || meta.file_attributes() & 0x400 != 0 || !meta.is_file() {
            self.skipped += 1;
            return Ok(());
        }
        let bytes = fs::read(ini)?;
        // Switching back to Original should not shrink a loaded summer buffer.
        if let Some(original) = targets::original(&bytes) {
            self.add_config(ini, mod_dir, &original);
        }
        self.add_config(ini, mod_dir, &bytes);
        Ok(())
    }
    fn add_config(&mut self, ini: &Path, mod_dir: &Path, bytes: &[u8]) {
        let all = sections(bytes);
        for (hash, count) in draws::preflight::capacities(ini.parent().unwrap(), bytes, &all) {
            self.entries
                .entry(hash.to_owned())
                .or_default()
                .insert(Size {
                    count,
                    stride: 40,
                    uav: None,
                });
            self.checked += 1;
            self.outfits.insert(crate::collection::key(mod_dir));
        }
        let mut index = None;
        for s in all
            .iter()
            .filter(|s| s.is_override() && s.has("override_vertex_count"))
        {
            self.checked += 1;
            let file = index.get_or_insert_with(|| FileIndex::new(ini.parent().unwrap(), &all));
            if let Some(size) = file.capacity(s) {
                self.entries
                    .entry(s.value("hash").to_owned())
                    .or_default()
                    .insert(size);
                self.outfits.insert(crate::collection::key(mod_dir));
            } else {
                self.skipped += 1;
            }
        }
    }
    fn scan(root: &Path) -> Result<Self> {
        let mut plan = Plan::default();
        for entry in WalkDir::new(root).into_iter().filter_entry(|e| {
            if e.depth() == 0 {
                return true;
            }
            // Include disabled outfit folders, exclude deactivated inner
            // exports, hidden folders, disabled characters and junctions.
            if e.file_name().to_string_lossy().starts_with('.')
                || e.depth() != 2 && !active_name(e.path())
            {
                return false;
            }
            if e.file_type().is_dir() {
                crate::collection::real(e.path())
            } else {
                e.depth() > 2 && e.file_type().is_file()
            }
        }) {
            let e = entry?;
            if !e.file_type().is_file()
                || !e
                    .path()
                    .extension()
                    .is_some_and(|v| v.eq_ignore_ascii_case("ini"))
            {
                continue;
            }
            let path = e.path();
            let dir = path.ancestors().nth(e.depth() - 2).unwrap();
            plan.add(path, dir)?;
        }
        Ok(plan)
    }
    fn render(&self) -> String {
        use std::fmt::Write as _;
        let mut body = String::from(
            "; Generated from installed mesh sizes. Change F10 swap protection in Mod Station settings.\r\n",
        );
        for (hash, sizes) in &self.entries {
            // A smaller count with a larger stride can require more bytes.
            // Retain both extrema when no single declaration supplies both.
            let bytes = sizes
                .iter()
                .max_by_key(|s| (s.bytes(), s.elements()))
                .unwrap();
            let elements = sizes
                .iter()
                .max_by_key(|s| (s.elements(), s.bytes()))
                .unwrap();
            for (i, s) in [bytes, elements].into_iter().enumerate() {
                if i == 1 && bytes.elements() == s.elements() {
                    continue;
                }
                write!(
                    body,
                    "\r\n[TextureOverrideModStationSwap{hash}_{i}]\r\nhash = {hash}\r\n\
                     match_priority = {}\r\noverride_vertex_count = {}\r\noverride_byte_stride = {}\r\n",
                    -200 - i as i32, s.count, s.stride
                ).unwrap();
                if let Some(u) = s.uav {
                    write!(body, "uav_byte_stride = {u}\r\n").unwrap();
                }
            }
        }
        format!("{HEADER}{:x}\r\n{body}", Sha256::digest(body.as_bytes()))
    }
}

fn owned(data: &str) -> bool {
    data.strip_prefix(HEADER)
        .and_then(|v| v.split_once("\r\n"))
        .is_some_and(|(sig, body)| sig == format!("{:x}", Sha256::digest(body.as_bytes())))
}

pub(crate) fn sync(root: &Path, enabled: bool) -> Result<Summary> {
    let root = root.canonicalize()?;
    ensure!(crate::collection::real(&root), "Mods folder unavailable");
    let file = root.join(FILE);
    let old = match fs::symlink_metadata(&file) {
        Ok(meta) => {
            ensure!(
                meta.is_file() && meta.file_attributes() & 0x400 == 0 && meta.len() <= MAX_INI,
                "Check {FILE} in Mods"
            );
            let data = fs::read_to_string(&file)?;
            ensure!(
                owned(&data),
                "Custom {FILE} found. Move it aside to use swap protection."
            );
            Some(data)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let plan = if enabled {
        // A switch can rename an outfit between directory enumeration and
        // opening an INI. Do not publish a partial snapshot of the library.
        match Plan::scan(&root) {
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
                    || e.downcast_ref::<walkdir::Error>()
                        .and_then(|e| e.io_error())
                        .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound) =>
            {
                Plan::scan(&root)?
            }
            result => result?,
        }
    } else {
        Plan::default()
    };
    let generated = (!plan.entries.is_empty()).then(|| plan.render());
    let changed = generated != old;
    if changed {
        ensure!(
            generated
                .as_ref()
                .is_none_or(|d| d.len() <= MAX_INI as usize),
            "Swap protection file too large"
        );
        // Scanning can take a moment. Respect edits made in another program
        // while we were checking the buffers.
        if let Some(data) = &old {
            ensure!(
                fs::read(&file)? == data.as_bytes(),
                "{FILE} changed during scan. Try again."
            );
        }
        match generated {
            Some(data) if old.is_none() => publish_new(&file, data.as_bytes())?,
            Some(data) => atomic(&file, data.as_bytes())?,
            None => fs::remove_file(&file)?,
        }
    }
    Ok(Summary {
        meshes: plan.entries.len(),
        checked: plan.checked,
        skipped: plan.skipped,
        changed,
        outfits: plan.outfits,
    })
}

#[cfg(test)]
#[path = "swap_reserve_tests.rs"]
mod tests;
