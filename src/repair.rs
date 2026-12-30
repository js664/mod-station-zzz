#[path = "repair_audit.rs"]
mod audit;
#[path = "repair_choices.rs"]
mod choices;
#[path = "repair_compat.rs"]
mod compat;
#[path = "conflicts.rs"]
mod conflicts;
#[path = "draws.rs"]
mod draws;
#[path = "repair_memory.rs"]
mod memory;
pub(crate) use draws::targets;
#[path = "outfit_requirements.rs"]
pub(crate) mod outfit_requirements;
#[path = "repair_recipes.rs"]
mod recipes;
#[path = "repair_recovery.rs"]
mod recovery;
pub(crate) fn recipe_revision() -> u32 {
    recipes::PACK.revision
}
pub(crate) fn stage_recipes(bytes: &[u8]) -> Result<u32> {
    ensure!(bytes.len() <= 1024 * 1024, "Repair database too large");
    let revision = recipes::validated_revision(bytes).context("Incompatible repair database")?;
    let path = home().join("repair-recipes.json");
    let cached = fs::symlink_metadata(&path)
        .ok()
        .filter(|m| m.is_file() && m.len() <= 1024 * 1024)
        .and_then(|_| fs::read(&path).ok())
        .and_then(|b| recipes::validated_revision(&b))
        .unwrap_or(0);
    if revision > recipe_revision().max(cached) {
        atomic(&path, bytes)?
    }
    Ok(revision.max(cached).max(recipe_revision()))
}
#[path = "swap_reserve.rs"]
pub(crate) mod reserve;
#[path = "repair_uv.rs"]
mod uv;
pub(crate) use conflicts::{ConflictPlan, resolve_active_conflicts, with_conflict_index};
pub use conflicts::{active_overlaps, conflicting};
#[path = "context.rs"]
mod context;
#[path = "legacy.rs"]
mod legacy;
#[path = "mesh.rs"]
mod mesh;
#[path = "position.rs"]
mod position;
use crate::library::{atomic, home};
use anyhow::{Context, Result, ensure};
use audit::Audit;
pub use audit::{Report, execute, execute_with_counts, history, latest, recover};
pub use mesh::{protect, protected, unprotect};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Write,
    ops::Range,
    path::{Component, Path, PathBuf},
    sync::LazyLock,
};
use walkdir::WalkDir;

// Old resource ID, verified destination (or review marker), first-index pairs.
static RULES: LazyLock<HashMap<&str, (&str, &str)>> = LazyLock::new(|| {
    include_str!("repair_data.txt")
        .lines()
        .map(|l| {
            let mut w = l.split_whitespace();
            (w.next().unwrap(), (w.next().unwrap(), w.next().unwrap()))
        })
        .collect()
});

pub fn older(timestamp: u64) -> bool {
    // September 16, 2026: 3.2 face layout reference.
    timestamp > 0 && timestamp < 1789516800
}

#[derive(Default)]
struct Section {
    start: usize,
    name: String,
    fields: Vec<(String, String, Range<usize>)>,
}
impl Section {
    fn one(&self, key: &str) -> Option<(&str, Range<usize>)> {
        let mut matching = self.fields.iter().filter(|(k, _, _)| k == key);
        let (_, v, r) = matching.next()?;
        matching.next().is_none().then(|| (v.as_str(), r.clone()))
    }
    fn has(&self, k: &str) -> bool {
        self.fields.iter().any(|f| f.0 == k)
    }
    fn value(&self, k: &str) -> &str {
        self.one(k).map_or("", |x| x.0)
    }
    fn is_override(&self) -> bool {
        self.name.starts_with("textureoverride") || self.name.starts_with("shaderoverride")
    }
    fn face(&self) -> bool {
        self.name.starts_with("resource")
            && (self.name.ends_with("facetexcoord") || self.name.ends_with("headtexcoord"))
            && self.value("stride") == "36"
    }
}
fn sections(data: &[u8]) -> Vec<Section> {
    let mut result: Vec<Section> = vec![];
    let mut end = 0;
    for raw in data.split_inclusive(|c| *c == b'\n') {
        let start = end;
        end += raw.len();
        let raw = raw.split(|c| *c == b';').next().unwrap();
        let Ok(s) = std::str::from_utf8(raw) else {
            continue;
        };
        let line = s.trim_start_matches('\u{feff}').trim();
        if let Some(name) = line.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
            result.push(Section {
                start,
                name: name.trim().to_ascii_lowercase(),
                ..Default::default()
            });
        } else if let Some((key, value)) = line.split_once('=') {
            if let Some(section) = result.last_mut() {
                let v = value.trim();
                let pos = start + (v.as_ptr() as usize - s.as_ptr() as usize);
                section.fields.push((
                    key.trim().to_ascii_lowercase(),
                    v.to_ascii_lowercase(),
                    pos..pos + v.len(),
                ));
            }
        }
    }
    result
}
#[cfg(test)]
pub fn flagged(data: &[u8]) -> bool {
    outfit_requirements::Detector::default().inspect(data)
}

// Raw file identity for exact archive restores. Duplicate declarations are
// intentionally not candidates, even when both point at the same filename.
pub(crate) fn asset_declarations(bytes: &[u8]) -> Vec<(String, String, String, String)> {
    let all = sections(bytes);
    let mut counts = HashMap::<&str, usize>::new();
    for s in &all {
        *counts.entry(&s.name).or_default() += 1;
    }
    all.iter()
        .filter(|s| {
            s.name.starts_with("resource")
                && counts.get(s.name.as_str()) == Some(&1)
                && s.one("filename").is_some()
                && (!s.has("stride") || s.one("stride").is_some())
                && (!s.has("format") || s.one("format").is_some())
        })
        .map(|s| {
            (
                s.name.clone(),
                s.value("filename").trim_matches('"').into(),
                s.value("stride").into(),
                s.value("format").into(),
            )
        })
        .collect()
}

struct Change {
    path: PathBuf,
    before: Vec<u8>,
    after: Vec<u8>,
}
pub struct Backup {
    edits: Vec<Change>,
    created: Vec<(PathBuf, Vec<u8>)>,
}
fn publish_new(path: &Path, bytes: &[u8]) -> Result<()> {
    // Don't expose a partial buffer to ZZMI on a failed or out-of-space write.
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("Missing repair folder")?)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)?;
    Ok(())
}
impl Backup {
    fn write(&self, forward: bool) -> Result<()> {
        for c in &self.edits {
            let expected = if forward { &c.before } else { &c.after };
            ensure!(
                fs::read(&c.path)? == *expected,
                "File changed · refresh before retrying"
            );
        }
        for (i, c) in self.edits.iter().enumerate() {
            let (from, to) = if forward {
                (&c.before, &c.after)
            } else {
                (&c.after, &c.before)
            };
            let write_one = || -> Result<()> {
                ensure!(fs::read(&c.path)? == *from, "File changed during repair");
                atomic(&c.path, to)?;
                Ok(())
            };
            if let Err(e) = write_one() {
                let mut complete = true;
                for prev in self.edits[..i].iter().rev() {
                    let (old, new) = if forward {
                        (&prev.before, &prev.after)
                    } else {
                        (&prev.after, &prev.before)
                    };
                    let ok = fs::read(&prev.path).is_ok_and(|bytes| {
                        bytes == *old || bytes == *new && atomic(&prev.path, old).is_ok()
                    });
                    complete &= ok;
                }
                if !complete {
                    return Err(e).context("Some files could not be restored. Keep the generated buffers and restore the affected INIs from the Repairs folder.");
                }
                return Err(e);
            }
        }
        Ok(())
    }
    fn publish(&self, backup: &Path, recovered: usize) -> Result<()> {
        for (i, (path, data)) in self.created.iter().enumerate() {
            if let Err(e) = publish_new(path, data) {
                // Delete only our own successfully published files.
                for (p, bytes) in &self.created[..i] {
                    if fs::read(p).is_ok_and(|v| v == *bytes) {
                        let _ = fs::remove_file(p);
                    }
                }
                return Err(e);
            }
        }
        if let Err(e) = self.write(true) {
            if self
                .edits
                .iter()
                .all(|c| fs::read(&c.path).is_ok_and(|bytes| bytes == c.before))
            {
                self.clean();
            }
            return Err(e);
        }
        let marker = if recovered > 0 {
            format!("{}+{recovered}", self.edits.len())
        } else {
            self.edits.len().to_string()
        };
        if let Err(e) = publish_new(&backup.join("applied"), marker.as_bytes()) {
            self.restore().context("Unable to publish rollback history or restore every original. See the Repairs folder.")?;
            return Err(e);
        }
        Ok(())
    }
    fn clean(&self) {
        for (p, b) in &self.created {
            if fs::read(p).is_ok_and(|v| v == *b) {
                let _ = fs::remove_file(p);
            }
        }
    }
    pub fn restore(&self) -> Result<()> {
        self.write(false)?;
        self.clean();
        Ok(())
    }
}
// Some exporters use a flat hash directory for buffers, with the same
// 32-digit content label in the resource declaration and the filename.
fn named_buffer(s: &Section, file: &str) -> bool {
    let Some(name) = file
        .strip_prefix("hash/")
        .or_else(|| file.strip_prefix("hash\\"))
    else {
        return false;
    };
    name.len() == 32
        && name.bytes().all(|v| v.is_ascii_hexdigit())
        && s.value("type") == "buffer"
        && s.name.strip_prefix("resource") == Some(name)
}
fn local(dir: &Path, s: &Section) -> Option<PathBuf> {
    let name = s.value("filename").trim_matches('"');
    if !(name.ends_with(".buf") || named_buffer(s, name))
        || name.contains(':')
        || !Path::new(name)
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let path = dir.join(name).canonicalize().ok()?;
    path.starts_with(dir).then_some(path)
}
fn convert(dir: &Path, all: &[Section], s: &Section) -> Option<(PathBuf, Vec<u8>)> {
    let unique = |name: &str| {
        let mut iter = all.iter().filter(|a| a.name == name);
        let a = iter.next()?;
        iter.next().is_none().then_some(a)
    };
    unique(&s.name)?;
    let prefix = s.name.strip_suffix("texcoord")?;
    let mut linked = false;
    for a in all {
        for (key, val, _) in &a.fields {
            if val != &s.name {
                continue;
            }
            let id = a.value("hash");
            let dest = RULES.get(id)?.0;
            if key != "vb1" || !a.is_override() || !(dest == "face" || RULES.get(dest)?.0 == "face")
            {
                return None;
            }
            linked = true;
        }
    }
    if !linked {
        return None;
    }
    let source = local(dir, s)?;
    let len = fs::metadata(&source).ok()?.len();
    if len == 0 || len % 36 != 0 || len > 16 * 1024 * 1024 {
        return None;
    }
    for (kind, stride) in [("position", 40), ("blend", 32)] {
        let other = unique(&format!("{prefix}{kind}"))?;
        if other.value("stride") != stride.to_string()
            || fs::metadata(local(dir, other)?).ok()?.len() != len / 36 * stride
        {
            return None;
        }
    }
    let data = fs::read(source).ok()?;
    if data.len() as u64 != len {
        return None;
    }
    let mut output = Vec::with_capacity(data.len() / 36 * 48);
    for row in data.chunks_exact(36) {
        for c in &row[..4] {
            output.extend((*c as f32 / 255.).to_le_bytes())
        }
        output.extend(&row[4..]);
    }
    let file = tempfile::Builder::new()
        .prefix("switchboard-face-")
        .suffix(".buf")
        .tempfile_in(dir)
        .ok()?;
    let path = file.path().to_owned();
    drop(file);
    Some((path, output))
}
fn write_edits(
    source: &[u8],
    all: &[Section],
    mut edits: Vec<(Range<usize>, String)>,
    report: &mut Report,
) -> Vec<u8> {
    edits.sort_by_key(|x| (x.0.start, x.0.end));
    if edits.windows(2).any(|p| p[0].0.end > p[1].0.start) {
        report.issue("Overlapping file corrections were left unchanged.");
        return source.to_vec();
    }
    let mut after = source.to_vec();
    for (r, value) in edits.into_iter().rev() {
        let line = source[..r.start].iter().filter(|&&b| b == 10).count() + 1;
        let field = all
            .iter()
            .find_map(|s| {
                s.fields
                    .iter()
                    .find(|f| f.2 == r)
                    .map(|f| format!("[{}] {}", s.name, f.0))
            })
            .unwrap_or_default();
        report.lines.push(format!(
            "Change   line {line} · {field} · {} → {value}",
            String::from_utf8_lossy(&source[r.clone()])
        ));
        report.fixes += 1;
        if field.ends_with("] drawindexed") || field.ends_with("] draw") {
            report.draw_fixes += 1;
        }
        after.splice(r, value.bytes());
    }
    after
}
fn plan(path: &Path, data: &[u8], job: &mut Backup, audit: &mut Audit) -> Vec<u8> {
    let conditions = draws::conditions::clean(path, data, audit);
    let dedup =
        draws::duplicates::clean(path, conditions.as_deref().unwrap_or(data), audit).or(conditions);
    let assets = draws::assets::apply(path, dedup.as_deref().unwrap_or(data), audit).or(dedup);
    let placeholders =
        draws::placeholders::clean(path, assets.as_deref().unwrap_or(&data), audit).or(assets);
    let cleaned =
        compat::clean(path, placeholders.as_deref().unwrap_or(&data), audit).or(placeholders);
    let migrated =
        legacy::upgrade(path, cleaned.as_deref().unwrap_or(&data), &mut audit.report).or(cleaned);
    let source = migrated.as_deref().unwrap_or(&data);
    let split = draws::jane_split::upgrade(path, source, job, &mut audit.report);
    let source = split.as_deref().unwrap_or(source);
    let reconstructed = draws::reconstruction::apply(path, source, job, audit);
    let source = reconstructed.as_deref().unwrap_or(source);
    let all = sections(source);
    let mut edits = Vec::<(Range<usize>, String)>::new();
    audit.inspect(path, source, &all, &mut edits, &job.created);
    let mut prepared = write_edits(source, &all, edits, &mut audit.report);
    // Use the parsed hooks to filter out unrelated INIs before building
    // extra models. Any IDs changed during this pass are seen on the next.
    let hooks = || {
        all.iter()
            .filter(|s| s.name.starts_with("textureoverride"))
            .map(|s| s.value("hash"))
    };
    if hooks().any(draws::components::relevant)
        && let Some(after) = draws::components::upgrade(path, &prepared, job, &mut audit.report)
    {
        return after;
    }
    if hooks().any(draws::wise::relevant)
        && let Some(after) = draws::wise::upgrade(path, &prepared, job, &mut audit.report)
    {
        return after;
    }
    let summer = hooks().any(draws::swimsuit::relevant);
    let migrated_blends = draws::migrate::upgrade(path, &mut prepared, job, &mut audit.report);
    draws::reconstruct::apply(path, &mut prepared, &job.created, audit);
    let source = prepared.as_slice();
    let all = sections(source);
    let mut edits = Vec::new();

    let mut blocked = HashSet::new();
    for s in all
        .iter()
        .filter(|s| s.face() && audit.resource_refs.contains_key(&s.name))
    {
        if let Some((file, bytes)) = convert(path.parent().unwrap(), &all, s) {
            edits.push((s.one("stride").unwrap().1, "48".into()));
            edits.push((
                s.one("filename").unwrap().1,
                file.file_name().unwrap().to_string_lossy().into_owned(),
            ));
            job.created.push((file, bytes));
        } else {
            blocked.insert(&s.name);
            audit.report.issue(format!(
                "{} · cannot verify face stream and matching buffers",
                s.name
            ));
        }
    }
    let locked = draws::migrate::locked(&all, &mut audit.report);
    uv::plan(
        &locked,
        path.parent().unwrap(),
        &all,
        job,
        &mut edits,
        &mut audit.report,
    );
    let hashes: HashSet<_> = all
        .iter()
        .filter(|s| s.is_override())
        .map(|s| s.value("hash"))
        .collect();
    let mut groups: HashMap<&str, Vec<&Section>> = HashMap::new();
    for s in all.iter().filter(|s| s.is_override()) {
        groups.entry(s.value("hash")).or_default().push(s);
    }
    for (h, group) in groups {
        if locked.contains(h) {
            continue;
        }
        let Some(&(target, offsets)) = RULES.get(h) else {
            continue;
        };
        if target == "face" || (target == "!" && (context::known(h) || uv::known(h))) {
            continue;
        }
        if target == "!"
            || hashes.contains(target)
            || hashes
                .iter()
                .any(|&v| v != h && RULES.get(v).is_some_and(|r| r.0 == target))
        {
            audit.report.issue(format!(
                "{h} · {}",
                if target == "!" {
                    "skipped shared ID or incompatible mesh layout"
                } else {
                    "replacement would collide with another override"
                }
            ));
            continue;
        }
        let mut pending = vec![];
        let ok = group.iter().all(|s| {
            if s.fields.iter().any(|(_, v, _)| blocked.contains(v)) {
                return false;
            }
            if offsets != "-" {
                if s.has("match_index_count") || s.has("match_last_index") {
                    return false;
                }
                if s.has("match_first_index") {
                    let Some((index, range)) = s.one("match_first_index") else {
                        return false;
                    };
                    let Some((_, new)) = offsets
                        .split(',')
                        .filter_map(|x| x.split_once(':'))
                        .find(|x| x.0 == index)
                    else {
                        return false;
                    };
                    if new != index {
                        pending.push((range, new.to_owned()))
                    }
                }
            }
            pending.push((s.one("hash").unwrap().1, target.to_owned()));
            true
        });
        if ok {
            edits.extend(pending)
        } else {
            audit.report.issue(format!(
                "{h} · unmatched index constraint or unverified buffer"
            ));
        }
    }

    let mut after = write_edits(source, &all, edits, &mut audit.report);
    context::apply(path, &mut after, &mut audit.report);
    draws::slots::apply(path, &mut after, audit, &job.created);
    draws::implicit::apply(path, &mut after, &mut audit.report, &job.created);
    draws::apply_known(
        path,
        &mut after,
        &mut audit.report,
        &job.created,
        audit.normalize,
        &migrated_blends,
    );
    if summer && let Some(patched) = draws::swimsuit::upgrade(path, &after, job, &mut audit.report)
    {
        after = patched;
    }
    position::apply(path, &mut after, &mut audit.report, &job.created);
    let current = sections(&after);
    let mut counts = vec![];
    mesh::inspect(
        path,
        &current,
        &mut counts,
        &mut audit.report,
        audit.normalize,
    );
    for (range, value) in &counts {
        audit.report.lines.push(format!(
            "Change   vertex count · {} → {value}",
            String::from_utf8_lossy(&after[range.clone()])
        ));
    }
    let count = counts.len();
    if draws::splice(&mut after, counts) {
        audit.report.fixes += count;
        audit.report.draw_fixes += count
    } else {
        audit.report.issue("Overlapping count edits skipped.")
    }

    // Validate damaged skin rows against the final draw ranges. A prior
    // vertex overrun would prevent this check until a second repair.
    draws::attributes::apply(path, &mut after, job, &mut audit.report);
    after
}

fn index_configs(configs: &[(PathBuf, Vec<u8>)], audit: &mut Audit) {
    audit.resource_refs.clear();
    audit.names.clear();
    audit.override_ids.clear();
    audit.bindings.clear();
    for (_, bytes) in configs {
        for line in bytes.split(|&v| v == b'\n') {
            let raw = line.split(|&b| b == b';').next().unwrap();
            if raw.iter().copied().find(|b| !b.is_ascii_whitespace()) == Some(b'[') {
                continue;
            }
            let punctuation = |b: &u8| matches!(b, b'.' | b'-' | b'&');
            let basic = raw.split(|b| !b.is_ascii_alphanumeric() && *b != b'_');
            let extended = raw
                .split(|b| !b.is_ascii_alphanumeric() && *b != b'_' && !punctuation(b))
                .filter(|s| s.iter().any(punctuation));
            for word in basic.chain(extended) {
                if word.len() >= 8 && word[..8].eq_ignore_ascii_case(b"resource") {
                    *audit
                        .resource_refs
                        .entry(String::from_utf8_lossy(word).to_ascii_lowercase())
                        .or_default() += 1;
                }
            }
        }
        for section in sections(bytes) {
            for (_, v, _) in &section.fields {
                if let Some(name) = draws::assets::reference(v) {
                    *audit.bindings.entry(name.to_string()).or_default() += 1;
                }
            }
            if section.is_override() {
                audit.override_ids.insert(section.value("hash").to_owned());
            }
            audit.names.insert(section.name);
        }
    }
}

// One user action, one durable snapshot. A fixed path can expose a usable
// mesh and a new mesh ID can resolve a texture. Recheck all INIs in memory
// before writing anything. Only diagnostics from the final state survive.
fn resolve_package(
    configs: &mut [(PathBuf, Vec<u8>)],
    job: &mut Backup,
    audit: &mut Audit,
    progress: &impl Fn(u32, String),
) -> Result<()> {
    if configs.is_empty() {
        return Ok(());
    }
    configs.sort_by(|a, b| a.0.cmp(&b.0));
    if configs.iter().any(|(_, data)| targets::managed(data)) {
        audit.report.lines.push("Info   Custom outfit target active. Switch back to Original before repairing the source files.".into());
        return Ok(());
    }
    for (path, data) in configs.iter() {
        if let Some(name) = mesh::nonstandard(path, &sections(data)) {
            audit.report.issue(format!("{name} · Index data is incompatible with standard ZZMI. Check the author's loader requirements or obtain a standard export. This package was left unchanged."));
            return Ok(());
        }
    }
    let total = configs.len();
    let before = configs
        .iter()
        .map(|(_, data)| data.clone())
        .collect::<Vec<_>>();
    let mut report = std::mem::take(&mut audit.report);
    let mut actions = vec![Vec::<String>::new(); total];
    for pass in 0..5 {
        index_configs(configs, audit);
        let mut changed =
            draws::conditions::link_package(configs, audit, &mut actions, &mut report);
        if changed {
            index_configs(configs, audit);
        }
        changed |=
            draws::slots::link_package(configs, audit, &mut actions, &mut report, &job.created);
        changed |=
            draws::assets::link_package(configs, audit, &mut actions, &mut report, &job.created);
        if changed {
            index_configs(configs, audit);
        }
        let mut diagnostics = Vec::with_capacity(total);
        if pass == 1 {
            progress(65, "Verifying repaired draws and references".into())
        }
        for (i, (path, data)) in configs.iter_mut().enumerate() {
            if pass == 0 && (i == 0 || i * 5 / total != (i - 1) * 5 / total) {
                progress(
                    20 + (i * 44 / total) as u32,
                    format!(
                        "Checking {} of {total} · {}",
                        i + 1,
                        path.file_name().unwrap().to_string_lossy()
                    ),
                );
            }
            let after = plan(path, data, job, audit);
            let mut item = std::mem::take(&mut audit.report);
            if *data != after {
                changed = true;
                *data = after;
                report.fixes += item.fixes;
                report.draw_fixes += item.draw_fixes;
                for line in item.lines.drain(..) {
                    if line.starts_with("Change   ") || line.starts_with("Info   ") {
                        actions[i].push(line)
                    }
                }
            }
            diagnostics.push(item);
        }
        if changed {
            continue;
        }
        choices::resolve(configs, &mut diagnostics, audit, &mut report);
        for (i, item) in diagnostics.into_iter().enumerate() {
            report.checked += item.checked;
            report.verified_draws += item.verified_draws;
            report.missing.extend(item.missing);
            report.issues += item.issues;
            report.optional_draws += item.optional_draws;
            report.rebuildable += item.rebuildable;
            for (key, value) in item.meshes {
                report
                    .meshes
                    .entry(key)
                    .and_modify(|v| *v = (*v).max(value))
                    .or_insert(value);
            }
            // An unused resource can be seen on every pass of this INI.
            // Prefer its final diagnosis and retain one-off conversion details.
            let mut info: HashSet<_> = item
                .lines
                .iter()
                .filter(|s| s.starts_with("Info   "))
                .cloned()
                .collect();
            actions[i].retain(|s| !s.starts_with("Info   ") || info.insert(s.clone()));
            for line in item.lines {
                let file = line.starts_with("File   ");
                report.lines.push(line);
                if file {
                    report.lines.append(&mut actions[i]);
                }
            }
        }
        for (original, (path, after)) in before.into_iter().zip(configs.iter()) {
            if original != *after {
                job.edits.push(Change {
                    path: path.clone(),
                    before: original,
                    after: after.clone(),
                });
            }
        }
        audit.report = report;
        return Ok(());
    }
    audit.report = report;
    anyhow::bail!("Repair rules did not stabilize. No changes were written.")
}
#[cfg(test)]
fn repair(root: &Path, backup: &Path) -> Result<(Option<Backup>, usize)> {
    let mut a = Audit::default();
    let op = run_scan(root, backup, &mut a, &|_, _| {})?;
    Ok((op, a.report.issues))
}
fn run_scan(
    root: &Path,
    backup: &Path,
    audit: &mut Audit,
    progress: &impl Fn(u32, String),
) -> Result<Option<Backup>> {
    let mut job = Backup {
        edits: vec![],
        created: vec![],
    };
    let mut configs = vec![];
    let root = root.canonicalize()?;
    audit.root = root.clone();
    for entry in WalkDir::new(&root).into_iter().filter_entry(|e| {
        e.depth() == 0
            || !e
                .file_name()
                .to_string_lossy()
                .to_ascii_lowercase()
                .starts_with("disabled")
    }) {
        let entry = entry?;
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path().canonicalize()?;
        ensure!(path.starts_with(&root), "External mod file");
        audit
            .files
            .entry(entry.file_name().to_string_lossy().to_ascii_lowercase())
            .or_default()
            .push(path.clone());
        if path
            .extension()
            .is_some_and(|v| v.eq_ignore_ascii_case("ini"))
        {
            if entry
                .file_name()
                .eq_ignore_ascii_case(crate::skin_settings::HELPER)
            {
                continue;
            }
            let bytes = fs::read(&path)?;
            if choices::paused(&bytes) {
                audit.report.lines.push(format!(
                    "Info   Kept alternate outfit paused · {}",
                    path.strip_prefix(&root)?.display()
                ));
                continue;
            }
            configs.push((path, bytes));
        }
    }
    let total = configs.len();
    audit.report.lines.push(format!(
        "Scan   {total} INIs · {} files",
        audit.files.values().map(Vec::len).sum::<usize>()
    ));
    if total == 0 {
        audit
            .report
            .issue("No active INI found. Check the archive or disabled subfolders.")
    }
    progress(15, "Checking avatar and texture bindings".into());
    let remembered = memory::prepare(backup, &mut configs, audit);
    resolve_package(&mut configs, &mut job, audit, progress)?;
    remembered.merge(&configs, &mut job, audit)?;
    audit.report.requirement = outfit_requirements::for_configs(&configs);
    if let Some(req) = audit.report.requirement {
        audit
            .report
            .lines
            .push(format!("Outfit   {}", req.guidance()));
    }
    progress(73, "Checking other enabled mods".into());
    conflicts::scan(&crate::library::root(), &root, &configs, &mut audit.report);
    if job.edits.is_empty() && audit.report.recovered == 0 {
        return Ok(None);
    }
    progress(78, "Backing up originals".into());
    audit::snapshot(&job, &root, backup)?;
    progress(90, "Applying verified changes".into());
    job.publish(backup, audit.report.recovered)?;
    for c in &job.edits {
        if c.path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ini"))
        {
            audit.report.check_capacity(&c.before, &c.after);
        }
        audit
            .report
            .lines
            .push(format!("Saved   {}", c.path.strip_prefix(&root)?.display()));
    }
    Ok(Some(job))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_indices_and_comments_round_trip() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("DISABLED_outfit");
        fs::create_dir(&dir)?;
        let file = dir.join("m.ini");
        let initial=b"\xef\xbb\xbf[TextureOverrideFace]\r\nHASH = 6CFB2498 ; 6cfb2498\r\nmatch_first_index=7182\r\n[KeyHair]\r\nkey = H\r\n";
        fs::write(&file, initial)?;
        fs::write(dir.join("DISABLED_copy.ini"), initial)?;
        assert!(flagged(initial));
        let backup = tmp.path().join("backup");
        let (op, skipped) = repair(&dir, &backup)?;
        assert_eq!(skipped, 0);
        assert_eq!(fs::read(backup.join("before/m.ini"))?, initial);
        assert_eq!(fs::read(dir.join("DISABLED_copy.ini"))?, initial);
        let edited = fs::read(&file)?;
        assert_eq!(edited,b"\xef\xbb\xbf[TextureOverrideFace]\r\nHASH = 2414f4b9 ; 6cfb2498\r\nmatch_first_index=7398\r\n[KeyHair]\r\nkey = H\r\n");
        assert!(!flagged(&edited));
        assert!(repair(&dir, &backup)?.0.is_none());
        let op = op.unwrap();
        fs::write(&file, "external edit")?;
        assert!(op.restore().is_err());
        fs::write(&file, edited)?;
        op.restore()?;
        assert_eq!(fs::read(&file)?, initial);
        Ok(())
    }
    #[test]
    fn repeat_pass_reports_unused_asset_once() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("outfit");
        fs::create_dir(&root)?;
        fs::write(root.join("outfit.ini"), b"[TextureOverrideFace]\nhash=6cfb2498\nmatch_first_index=7182\n[ResourceMenuJacket]\nfilename=jacket.dds\n")?;
        let result = execute(&root, &tmp.path().join("history"), false, |_, _| {});
        assert!(result.fixes > 0, "{:?}", result.lines);
        assert_eq!(
            result
                .lines
                .iter()
                .filter(|s| s.contains("jacket.dds"))
                .count(),
            1,
            "{:?}",
            result.lines
        );
        Ok(())
    }
    #[test]
    fn skip_collisions_splits_and_unknown_offsets() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let data=b"[TextureOverrideHair]\nhash=9268a5af\n[TextureOverrideA]\nhash=1dfd9e16\n[TextureOverrideB]\nhash=8c9c25d5\n[TextureOverrideBody]\nhash=5a4c1ef3\nmatch_first_index=999\n";
        fs::write(tmp.path().join("test.ini"), data)?;
        let (op, n) = repair(tmp.path(), &tmp.path().join("backup"))?;
        assert!(op.is_none());
        assert_eq!(n, 3);
        Ok(())
    }
    #[test]
    fn face_needs_matching_streams_and_preserves_uvs() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let data=b"[TextureOverrideFaceTexcoord]\nhash=04cc2dfd\nvb1=ResourceFaceTexcoord\n[ResourceFaceTexcoord]\nstride=36\nfilename=t.buf\n[ResourceFacePosition]\nstride=40\nfilename=p.buf\n[ResourceFaceBlend]\nstride=32\nfilename=b.buf\n[ResourceBodyTexcoord]\nstride=36\nfilename=t.buf\n";
        let ini = dir.join("mod.ini");
        fs::write(&ini, data)?;
        let mut buf = [7; 36];
        buf[0] = 255;
        fs::write(dir.join("t.buf"), buf)?;
        fs::write(dir.join("p.buf"), [0; 40])?;
        let backup = dir.join("Backup");
        assert!(repair(dir, &backup)?.0.is_none());
        fs::write(dir.join("b.buf"), [0; 32])?;
        let (op, n) = repair(dir, &backup)?;
        assert_eq!(n, 0);
        let edited = fs::read(&ini)?;
        assert!(!flagged(&edited));
        let all = sections(&edited);
        assert_eq!(all[1].value("stride"), "48");
        assert_eq!(all[4].value("stride"), "36");
        let new = dir.join(all[1].value("filename"));
        let bytes = fs::read(&new)?;
        assert_eq!(bytes.len(), 48);
        assert_eq!(&bytes[..4], &1f32.to_le_bytes());
        assert_eq!(&bytes[16..], &buf[4..]);
        assert_eq!(fs::read(dir.join("t.buf"))?, buf);
        op.unwrap().restore()?;
        assert!(!new.exists());
        assert_eq!(fs::read(ini)?, data);
        Ok(())
    }
    #[test]
    fn no_cascading_rules() {
        for &(target, _) in RULES.values() {
            if let Some(next) = RULES.get(target) {
                assert_eq!(next.0, "face")
            }
        }
    }
}

#[cfg(test)]
mod audit_checks {
    use super::*;
    #[test]
    fn reconnect_and_restore_from_disk() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().join("mod");
        let base = t.path().join("history");
        fs::create_dir_all(root.join("mesh"))?;
        fs::write(root.join("mesh/top.buf"), [1; 80])?;
        let ini = root.join("body.ini");
        let data=b"[ResourceTop]\nfilename=old/top.buf\nstride=40\n[TextureOverrideHair]\nhash=1dfd9e16\n";
        fs::write(&ini, data)?;
        let r = execute(&root, &base, false, |_, _| {});
        assert_eq!(r.fixes, 2, "{:?}", r.lines);
        assert!(fs::read_to_string(r.path)?.contains("8c9c25d5"));
        let edited = fs::read(&ini)?;
        assert!(String::from_utf8_lossy(&edited).contains("mesh\\top.buf"));
        assert_eq!(execute(&root, &base, false, |_, _| {}).fixes, 0);
        fs::write(&ini, b"new key")?;
        assert_eq!(execute(&root, &base, true, |_, _| {}).issues, 1);
        assert_eq!(fs::read(&ini)?, b"new key");
        fs::write(&ini, edited)?;
        assert_eq!(execute(&root, &base, true, |_, _| {}).fixes, 1);
        assert_eq!(fs::read(&ini)?, data);
        assert!(latest(&base).is_none());
        Ok(())
    }
    #[test]
    fn diagnose_bad_assets() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().join("mod");
        fs::create_dir(&root)?;
        fs::write(root.join("bad.buf"), [0; 7])?;
        fs::write(root.join("bad.dds"), [0; 130])?;
        fs::write(root.join("mod.ini"),b"[ResourceA]\nfilename=bad.buf\nstride=40\n[ResourceB]\nfilename=bad.dds\n[ResourceC]\nfilename=gone.dds\n[TextureOverrideHair]\nthis=ResourceMissing\n")?;
        let r = execute(&root, &t.path().join("history"), false, |_, _| {});
        assert_eq!(r.issues, 4, "{:?}", r.lines);
        assert_eq!(r.fixes, 0);
        Ok(())
    }
}

#[cfg(test)]
#[test]
#[ignore = "Reads a local outfit library and runs repairs on temporary copies only"]
fn outfit_copy_check() -> Result<()> {
    let source = PathBuf::from(std::env::var("SWITCHBOARD_TEST_OUTFIT")?);
    for outfit in fs::read_to_string(source)?.lines() {
        let src = Path::new(outfit);
        let tmp = tempfile::tempdir()?;
        // Preserve the folder title for packages that choose a variant by name.
        let copy = tmp
            .path()
            .join("library")
            .join(src.file_name().context("Missing outfit title")?);
        let mut files = HashSet::new();
        let history = tmp.path().join("history");
        let mut originals = Vec::new();
        for entry in WalkDir::new(src) {
            let entry = entry?;
            let dst = copy.join(entry.path().strip_prefix(src)?);
            if entry.file_type().is_dir() {
                fs::create_dir_all(dst)?;
            } else if entry.file_type().is_file() {
                fs::copy(entry.path(), &dst)?;
                files.insert(dst.clone());
                if dst
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("ini"))
                {
                    originals.push((dst.clone(), fs::read(&dst)?));
                }
            }
        }
        assert!(!originals.is_empty());
        let phases = std::cell::RefCell::new(Vec::new());
        let report = execute(&copy, &history, false, |phase, _| {
            phases.borrow_mut().push(phase);
        });
        assert!(phases.borrow().len() >= 2);
        assert_eq!(report.title, "Done", "{:?}", report.lines);
        assert!(fs::read_to_string(&report.path)?.starts_with("Done\n"));
        let rerun = execute(&copy, &history, false, |_, _| {});
        assert_eq!(rerun.title, "Done");
        assert_eq!(rerun.fixes, 0, "{:?}", rerun.lines);
        if report.fixes > 0 {
            let undo = execute(&copy, &history, true, |_, _| {});
            assert!(undo.title.starts_with("Rolled back"), "{:?}", undo.lines);
        }
        for (path, data) in originals {
            assert_eq!(fs::read(path)?, data);
        }
        for entry in WalkDir::new(&copy) {
            let item = entry?;
            if !item.file_type().is_file() {
                continue;
            }
            ensure!(
                files.remove(item.path()),
                "Rollback left a new file in {}",
                src.display()
            );
            if report.fixes > 0 {
                let source = src.join(item.path().strip_prefix(&copy)?);
                ensure!(
                    fs::read(&source)? == fs::read(item.path())?,
                    "File changed after rollback · {}",
                    source.display()
                );
            }
        }
        ensure!(
            files.is_empty(),
            "Missing file after rollback in {}",
            src.display()
        );
        for entry in &report.lines {
            if entry.starts_with("Note") || entry.contains(" locally on ") {
                println!("{entry}");
            }
        }
        println!(
            "{} | Done | {} references, {} edits, {} notes | {} draws, {} meshes",
            src.file_name().unwrap().to_string_lossy(),
            report.checked,
            report.fixes,
            report.issues,
            report.verified_draws,
            report.meshes.len()
        );
    }
    Ok(())
}
