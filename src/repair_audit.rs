use super::*;
use std::io::Read;

#[derive(Default)]
pub struct Report {
    pub lines: Vec<String>,
    pub fixes: usize,
    pub requirement: Option<outfit_requirements::Requirement>,
    pub missing: Vec<PathBuf>,
    pub recovered: usize,
    pub draw_fixes: usize,
    pub issues: usize,
    pub checked: usize,
    pub verified_draws: usize,
    pub optional_draws: usize,
    pub rebuildable: usize,
    pub reload_capacity: usize,
    pub meshes: std::collections::BTreeMap<String, (usize, usize)>,
    pub path: PathBuf,
    pub title: String,
}
impl Report {
    pub(crate) fn reload_hint(&self) -> Option<String> {
        (self.reload_capacity > 0).then(|| format!(
            "Press F10, then switch to another character and back once. This mesh now requests {} vertices. F10 alone cannot resize a loaded model.",
            self.reload_capacity
        ))
    }
    pub(super) fn check_capacity(&mut self, before: &[u8], after: &[u8]) {
        if self.meshes.is_empty() {
            return;
        }
        let old = sections(before);
        let count = |s: &Section| {
            s.value("override_vertex_count")
                .parse::<usize>()
                .unwrap_or(0)
        };
        for s in sections(after).iter().filter(|s| s.is_override()) {
            let hash = s.value("hash");
            let n = count(s);
            if n > self.reload_capacity
                && self
                    .meshes
                    .get(hash)
                    .is_some_and(|&(verified, _)| verified == n)
                && !old
                    .iter()
                    .any(|o| o.is_override() && o.value("hash") == hash && count(o) >= n)
            {
                self.reload_capacity = n;
            }
        }
    }

    pub(super) fn issue(&mut self, s: impl AsRef<str>) {
        self.issues += 1;
        self.lines.push(format!("Note   {}", s.as_ref()));
    }
    pub(crate) fn log(&self) -> String {
        format!(
            "{}\n{} references checked, {} changes, {} notes\n{}\n",
            self.title,
            self.checked,
            self.fixes,
            self.issues,
            self.lines.join("\n")
        )
    }
}
pub fn history(root: &Path) -> PathBuf {
    let raw = root.file_name().unwrap().to_string_lossy();
    let name = if raw.to_ascii_lowercase().starts_with("disabled") {
        raw[8..].trim_start_matches(['_', ' ', '-'])
    } else {
        &raw
    };
    home()
        .join("Repairs")
        .join(root.parent().unwrap().file_name().unwrap())
        .join(format!("mod-{name}"))
}
pub fn latest(base: &Path) -> Option<PathBuf> {
    fs::read_dir(base)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join("applied").is_file())
        .max()
}
pub(super) fn snapshot(job: &Backup, root: &Path, dir: &Path) -> Result<()> {
    for (kind, items) in [
        (
            "before",
            job.edits
                .iter()
                .map(|c| (&c.path, &c.before))
                .collect::<Vec<_>>(),
        ),
        (
            "after",
            job.edits.iter().map(|c| (&c.path, &c.after)).collect(),
        ),
        ("created", job.created.iter().map(|(p, b)| (p, b)).collect()),
    ] {
        for (path, data) in items {
            let dst = dir.join(kind).join(path.strip_prefix(root)?);
            fs::create_dir_all(dst.parent().unwrap())?;
            let mut f = fs::File::create_new(dst)?;
            f.write_all(data)?;
            f.sync_all()?;
        }
    }
    Ok(())
}

pub fn rollback(root: &Path, base: &Path, report: &mut Report) -> Result<()> {
    let dir = latest(base).context("No saved changes for this mod")?;
    let root = root.canonicalize()?;
    let mut job = Backup {
        edits: vec![],
        created: vec![],
    };
    for kind in ["after", "created"] {
        let folder = dir.join(kind);
        // Pure asset restores have no INI snapshots. The manifest below
        // requires the full expected INI and recovered file counts.
        if !folder.try_exists()? {
            continue;
        }
        for file in WalkDir::new(&folder) {
            let file = file?;
            if !file.file_type().is_file() {
                continue;
            }
            let rel = file.path().strip_prefix(&folder)?;
            let p = root.join(rel);
            let is_ini = kind == "after";
            ensure!(
                p.parent().unwrap().canonicalize()?.starts_with(&root),
                "Folder changed"
            );
            if !is_ini && !p.exists() {
                continue;
            }
            ensure!(p.canonicalize()?.starts_with(&root), "External path");
            let bytes = fs::read(file.path())?;
            if is_ini {
                ensure!(
                    p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ini")),
                    "Invalid backup"
                );
                ensure!(
                    fs::read(&p)? == bytes,
                    "{} changed since repair. Rollback stopped to protect your edits.",
                    rel.display()
                );
                job.edits.push(Change {
                    path: p,
                    before: fs::read(dir.join("before").join(rel))?,
                    after: bytes,
                });
            } else {
                ensure!(
                    p.file_name().unwrap().to_str().is_some_and(|name| name
                        .starts_with("switchboard-face-")
                        || name.starts_with("switchboard-uv-")
                        || name.starts_with("modstation-face-")
                        || name.starts_with("modstation-uv-")
                        || name.starts_with("modstation-blend-")
                        || name.starts_with("modstation-position-"))
                        && p.extension().is_some_and(|v| v == "buf")
                        || p.file_name()
                            .and_then(|v| v.to_str())
                            .is_some_and(|name| name.starts_with("modstation-index-")
                                && name.ends_with(".ib")),
                    "Unexpected generated file"
                );
                ensure!(
                    fs::read(&p)? == bytes,
                    "Generated buffer changed since repair"
                );
                job.created.push((p, bytes));
            }
        }
    }
    let restored = recovery::rollback_files(&root, &dir, &mut job)?;
    job.restore()?;
    fs::rename(dir.join("applied"), dir.join("restored"))?;
    report.fixes = job.edits.len() + restored;
    if restored > 0 {
        let noun = if restored == 1 { "file" } else { "files" };
        report.lines.push(format!(
            "Removed   {restored} {noun} added by the last repair"
        ));
    }
    for c in job.edits {
        report.lines.push(format!(
            "Restored   {}",
            c.path.strip_prefix(&root)?.display()
        ));
    }
    report.title = "Rolled back · Press F10 in ZZZ".into();
    Ok(())
}
#[derive(Default)]
pub(super) struct Audit {
    pub root: PathBuf,
    pub files: HashMap<String, Vec<PathBuf>>,
    pub names: HashSet<String>,
    pub override_ids: HashSet<String>,
    pub normalize: bool,
    pub memory: memory::Replay,
    pub previous_output: Option<[u8; 32]>,
    pub resource_refs: HashMap<String, usize>,
    pub bindings: HashMap<String, usize>,
    pub report: Report,
}
impl Audit {
    pub fn inspect(
        &mut self,
        path: &Path,
        data: &[u8],
        all: &[Section],
        edits: &mut Vec<(Range<usize>, String)>,
        staged: &[(PathBuf, Vec<u8>)],
    ) {
        let dir = path.parent().unwrap();
        let r = &mut self.report;
        r.lines.push(format!(
            "File   {}",
            path.strip_prefix(&self.root).unwrap_or(path).display()
        ));
        if all.is_empty() {
            r.issue("No readable INI sections. Check encoding or reinstall the mod.")
        }
        let mut seen = HashSet::new();
        let mut counts = HashMap::<String, u64>::new();
        let mut lengths = HashMap::new();
        for s in all {
            if !seen.insert(&s.name) && !matches!(s.name.as_str(), "present" | "constants") {
                r.issue(format!("Duplicate section [{}]", s.name))
            }
            if s.name.starts_with("textureoverride")
                && s.has("hash")
                && (s.value("hash").len() != 8
                    || !s.value("hash").bytes().all(|c| c.is_ascii_hexdigit()))
            {
                r.issue(format!("Invalid or repeated hash in [{}]", s.name))
            }
            for (k, v, _) in &s.fields {
                if s.name.starts_with("customshader")
                    && matches!(k.as_str(), "cs" | "vs" | "ps" | "gs" | "hs" | "ds")
                    && v.ends_with(".hlsl")
                    && !v.contains(':')
                    && !Path::new(v).has_root()
                {
                    let shader = dir.join(v);
                    if !shader
                        .canonicalize()
                        .is_ok_and(|f| f.starts_with(&self.root) && f.is_file())
                    {
                        r.issue(format!(
                            "[{}] missing or external shader {v}. Check the original package.",
                            s.name
                        ));
                    }
                }
                let val = v
                    .strip_prefix("ref ")
                    .or_else(|| v.strip_prefix("copy "))
                    .unwrap_or(v);
                if (k == "this"
                    || k == "ib"
                    || k.starts_with("vb")
                    || k.starts_with("ps-t")
                    || k.starts_with("resource"))
                    && val.starts_with("resource")
                    && !val.contains(['\\', ' ', '$'])
                    && !self.names.contains(val)
                {
                    r.issue(format!("[{}] missing section [{}]", s.name, val));
                }
            }
            if !s.name.starts_with("resource") || !s.has("filename") {
                continue;
            }
            let Some((raw, range)) = s.one("filename") else {
                r.issue(format!("Multiple filenames in [{}]", s.name));
                continue;
            };
            r.checked += 1;
            let name = raw.trim_matches('"');
            if name.contains(':') || Path::new(name).has_root() {
                r.issue(format!("External file skipped · {name}"));
                continue;
            }
            if (name.ends_with(".buf") || name.ends_with(".ib"))
                && let Some((_, bytes)) = staged.iter().find(|(file, _)| {
                    file.parent() == Some(dir)
                        && file
                            .file_name()
                            .is_some_and(|n| n.eq_ignore_ascii_case(name))
                })
            {
                let size = if name.ends_with(".ib") {
                    mesh::index_width(s).unwrap_or(0)
                } else {
                    s.value("stride").parse::<usize>().unwrap_or(0)
                };
                if size == 0 || bytes.is_empty() || bytes.len() % size != 0 {
                    r.issue(format!("Invalid generated buffer · {name}"));
                }
                continue;
            }
            let desired = dir.join(name);
            let mut replacement = None;
            let file = if let Ok(p) = desired.canonicalize() {
                if !p.starts_with(&self.root) {
                    r.issue(format!("Outside mod folder · {name}"));
                    continue;
                }
                p
            } else {
                let key = Path::new(name)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                let candidates = self
                    .files
                    .get(key.as_ref())
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let [only] = candidates else {
                    if candidates.is_empty()
                        && s.name.starts_with("resource")
                        && s.name
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
                        && (s.name.starts_with("resourcemenu")
                            || Path::new(name)
                                .file_stem()
                                .and_then(|v| v.to_str())
                                .is_some_and(|stem| s.name.strip_prefix("resource") == Some(stem)))
                        && !self.resource_refs.contains_key(&s.name)
                        && !s.name.starts_with("resourceresource")
                        && !all.iter().any(|other| {
                            other
                                .fields
                                .iter()
                                .any(|(k, v, _)| k == &s.name || v.contains(&s.name))
                        })
                    {
                        r.lines.push(format!("Info   {name} · Missing asset in unused declaration. No active INI in this mod references it."));
                        continue;
                    }
                    if candidates.is_empty()
                        && recovery::candidate(Path::new(name))
                        && self.resource_refs.contains_key(&s.name)
                        && desired.strip_prefix(&self.root).is_ok_and(|rel| {
                            crate::original_files::location(&self.root, rel).is_ok()
                        })
                        && fs::symlink_metadata(&desired)
                            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                    {
                        r.missing.push(desired.clone());
                    }
                    r.issue(format!(
                        "{} · {name} · {}",
                        s.name,
                        if candidates.is_empty() {
                            "missing file, restore from the original archive"
                        } else {
                            "multiple matches, choose manually"
                        }
                    ));
                    continue;
                };
                // Some split packages keep a shared texture under a sibling
                // mesh directory. Only use a unique, canonical in-package DDS.
                let rel = if let Ok(rel) = only.strip_prefix(dir) {
                    rel.to_owned()
                } else if name.ends_with(".dds") && only.starts_with(&self.root) {
                    let Some(common) = dir.ancestors().find(|ancestor| only.starts_with(ancestor))
                    else {
                        continue;
                    };
                    let mut rel = PathBuf::new();
                    for _ in dir.strip_prefix(common).unwrap().components() {
                        rel.push("..")
                    }
                    rel.push(only.strip_prefix(common).unwrap());
                    if dir.join(&rel).canonicalize().ok().as_ref() != Some(only) {
                        r.issue(format!("Check path · {name}"));
                        continue;
                    }
                    rel
                } else {
                    r.issue(format!("Check path · {name}"));
                    continue;
                };
                if !["dds", "buf", "ib", "vb", "png"]
                    .iter()
                    .any(|e| only.extension().is_some_and(|x| x.eq_ignore_ascii_case(e)))
                    || rel.to_string_lossy().contains(';')
                    || s.face()
                {
                    r.issue(format!("Check path · {name}"));
                    continue;
                }
                replacement = Some(rel.to_string_lossy().into_owned());
                only.clone()
            };
            let Ok(meta) = fs::metadata(&file) else {
                r.issue(format!("Unreadable · {name}"));
                continue;
            };
            if !meta.is_file() || meta.len() == 0 {
                r.issue(format!("Empty or invalid file · {name}"));
                continue;
            }
            if name.ends_with(".dds") {
                let mut header = [0u8; 128];
                if fs::File::open(&file)
                    .and_then(|mut f| f.read_exact(&mut header))
                    .is_err()
                    || &header[..8] != b"DDS |\0\0\0"
                    || header[12..16] == [0; 4]
                    || header[16..20] == [0; 4]
                    || meta.len() <= 128
                {
                    r.issue(format!("Damaged DDS header or missing pixels · {name}"));
                    continue;
                }
            }
            let stride = match s.value("format") {
                "dxgi_format_r32_uint" | "r32_uint" => Some(4),
                "dxgi_format_r16_uint" | "r16_uint" => Some(2),
                _ => s.value("stride").parse::<u64>().ok(),
            };
            if let Some(size) = stride {
                if size == 0 || meta.len() % size != 0 {
                    r.issue(format!(
                        "{name} · {} bytes incompatible with stride {size}",
                        meta.len()
                    ));
                    continue;
                }
                if (name.ends_with(".ib")
                    || (name.ends_with(".buf") || named_buffer(s, name))
                        && !s.has("stride")
                        && mesh::index_width(s).is_some())
                    && matches!(size, 2 | 4)
                {
                    lengths.insert(s.name.as_str(), meta.len() / size);
                }
                for suffix in ["position", "blend", "texcoord"] {
                    if let Some(stem) = s.name.strip_suffix(suffix) {
                        let vertices = meta.len() / size;
                        if let Some(expected) = counts.get(stem) {
                            if *expected != vertices {
                                r.issue(format!(
                                    "{name} · {vertices} vertices, expected {expected} for {stem}"
                                ));
                                continue;
                            }
                        } else {
                            counts.insert(stem.into(), vertices);
                        }
                    }
                }
            }
            if let Some(new) = replacement {
                edits.push((range, new))
            }
        }
        // Only a unique local IB with static numeric offsets is safe to check.
        for s in all.iter().filter(|s| s.is_override()) {
            let Some(&size) = lengths.get(s.value("ib")) else {
                continue;
            };
            for (_, v, _) in s.fields.iter().filter(|f| f.0 == "drawindexed") {
                let args = v.split(',').map(str::trim).collect::<Vec<_>>();
                let [count, first, _] = args.as_slice() else {
                    continue;
                };
                let (Ok(count), Ok(first)) = (count.parse::<u64>(), first.parse::<u64>()) else {
                    continue;
                };
                if count > 0 && first.checked_add(count).is_none_or(|end| end > size) {
                    if let Some(edit) = compat::full_draw(dir, data, all, s, size) {
                        edits.push(edit);
                        continue;
                    }
                    r.issue(format!("[{}] drawindexed requests {count} indices from {first}, but {} has {size}. Restore a matching INI and index buffer.",s.name,s.value("ib")));
                }
            }
        }
    }
}

pub fn execute(root: &Path, base: &Path, undo: bool, progress: impl Fn(u32, String)) -> Report {
    execute_with_counts(root, base, undo, false, progress)
}
pub fn execute_with_counts(
    root: &Path,
    base: &Path,
    undo: bool,
    normalize: bool,
    progress: impl Fn(u32, String),
) -> Report {
    execute_inner(root, base, undo, normalize, vec![], progress)
}
pub fn recover(
    root: &Path,
    base: &Path,
    files: Vec<(PathBuf, Vec<u8>)>,
    progress: impl Fn(u32, String),
) -> Report {
    execute_inner(root, base, false, false, files, progress)
}
fn execute_inner(
    root: &Path,
    base: &Path,
    undo: bool,
    normalize: bool,
    files: Vec<(PathBuf, Vec<u8>)>,
    progress: impl Fn(u32, String),
) -> Report {
    let mut a = Audit {
        normalize,
        ..Default::default()
    };
    let dir = base.join(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
            .to_string(),
    );
    a.report.path = dir.join("report.txt");
    let result = (|| -> Result<()> {
        fs::create_dir_all(base)?;
        fs::create_dir(&dir)?;
        a.report.lines.push(format!("Mod   {}", root.display()));
        if undo {
            progress(30, "Verifying saved files".into());
            rollback(root, base, &mut a.report)?;
        } else {
            progress(8, "Indexing files".into());
            a.report.lines.push(format!(
                "Database   {} · recipe pack {}",
                recipes::PACK.profiles,
                recipes::PACK.revision
            ));
            // Explicit archive recovery and explicit draw changes take priority
            // over previously approved choices. Cache errors are non-fatal.
            let files = if files.is_empty() && !normalize {
                memory::lookup(root, base, &mut a).unwrap_or_default()
            } else {
                files
            };
            let files = if files.is_empty() && !a.memory.reused_assets() {
                if let Some(local) = recipes::local_base(root) {
                    a.report.lines.push(format!("Info   Verified {} files against the original base release in your library",local.len()));
                    local
                } else {
                    files
                }
            } else {
                files
            };
            let mut inserted = recovery::Recovery::stage(root, &dir, files)?;
            let first_restore = a.report.lines.len();
            inserted.record(&root.canonicalize()?, &mut a.report)?;
            if a.memory.reused_assets() {
                for line in &mut a.report.lines[first_restore..] {
                    if let Some(asset) = line.strip_suffix(" from the original GameBanana file") {
                        *line = format!("{asset} from approved local repair history");
                    }
                }
            }
            let job = run_scan(root, &dir, &mut a, &progress)?;
            inserted.commit();
            if memory::record(&dir, &a, job.as_ref()).is_err() {
                a.report.lines.push("Info   Repair memory unavailable for this scan. Local rollback history was kept.".into());
            }
            a.report.missing.sort();
            a.report.missing.dedup();
            if let Some(hint) = a.report.reload_hint() {
                a.report.lines.insert(0, hint);
            } else if !a.report.meshes.is_empty() {
                a.report.lines.insert(0,"Press F10 in ZZZ. After installing a larger outfit, reload the area once so the game can allocate space. F10 swap protection in Settings keeps space available while outfits are off.".into());
            }
            a.report.title = "Done".into();
        }
        Ok(())
    })();
    if let Err(e) = result {
        a.report.title = "Operation stopped".into();
        a.report.issue(format!("{e:#}"));
        a.report.fixes = 0;
        a.report.draw_fixes = 0;
        a.report.recovered = 0;
        a.report.verified_draws = 0;
        for line in &mut a.report.lines {
            if line.starts_with("Change   ") {
                *line = line.replacen("Change   ", "Planned   ", 1);
            }
        }
    }
    if let Err(e) = fs::write(&a.report.path, a.report.log()) {
        a.report.issue(format!("Could not save report · {e}"))
    }
    a.report
}
