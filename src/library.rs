use anyhow::{Result, ensure};
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::SystemTime,
};
use walkdir::WalkDir;

static CONFIRMED: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

// Pin the chosen root for the lifetime of every watcher and worker.
pub(super) fn confirm_root(path: PathBuf) {
    CONFIRMED.set(path).expect("library already initialized");
}
pub(super) fn override_path() -> Option<PathBuf> {
    std::env::var_os("MODSTATION_MODS")
        .or_else(|| std::env::var_os("SWITCHBOARD_MODS"))
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}
pub fn root() -> PathBuf {
    CONFIRMED.get().cloned().or_else(override_path).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("APPDATA").unwrap()).join(r"XXMI Launcher\ZZMI\Mods")
    })
}
pub fn home() -> PathBuf {
    // Stable for this process. In particular a library redraw must not query
    // the filesystem for the legacy directory once for every thumbnail.
    static HOME: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    HOME.get_or_init(|| {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
        // Existing installs keep all rollback paths, archives, preferences and thumbnails.
        let legacy = local.join("Switchboard");
        if legacy.is_dir() {
            legacy
        } else {
            local.join("ModStation")
        }
    })
    .clone()
}
pub fn now() -> u128 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}
pub fn portraits(id: u64) -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap())
        .join(format!(r"com.modmanager.app\characters\ZZMI\{id}.webp"))
}
#[derive(Clone, Debug)]
pub struct Agent {
    pub name: String,
    pub id: u64,
    pub count: usize,
}
pub fn agents() -> Vec<Agent> {
    let rows: Vec<Value> = serde_json::from_str(include_str!("agents.json")).unwrap();
    let mut out: Vec<_> = rows
        .iter()
        .map(|r| Agent {
            name: r["_sName"].as_str().unwrap().into(),
            id: r["_idRow"].as_u64().unwrap(),
            count: 0,
        })
        .collect();
    let mut other_count = 0;
    for dir in folders(&root()) {
        let name = filename(&dir);
        if disabled(&name) || legacy_group(&name) {
            continue;
        }
        let count = folders(&dir).len();
        if let Some(a) = out.iter_mut().find(|a| a.name.eq_ignore_ascii_case(&name)) {
            a.name = name;
            a.count = count;
        } else {
            other_count += count;
        }
    }
    for (_, name) in crate::categories::legacy_dirs() {
        if let Some(a) = out.iter_mut().find(|a| a.name.eq_ignore_ascii_case(name)) {
            a.count += 1;
        } else {
            other_count += 1;
        }
    }
    out.push(Agent {
        name: crate::other::NAME.to_owned(),
        id: crate::other::ID,
        count: other_count,
    });
    // The sidebar applies the configured section and character order together.
    out
}
fn legacy_group(name: &str) -> bool {
    name.eq_ignore_ascii_case("Other") || name.eq_ignore_ascii_case("Others")
}
fn filename(p: &Path) -> String {
    p.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string()
}
fn disabled(s: &str) -> bool {
    s.to_ascii_lowercase().starts_with("disabled")
}
fn folders(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            e.file_type().is_ok_and(|t| t.is_dir()) && !filename(&e.path()).starts_with('.')
        })
        .map(|e| e.path())
        .collect()
}
#[derive(Clone, Debug)]
pub struct Binding {
    pub file: PathBuf,
    pub start: usize,
    pub end: usize,
    pub raw: String,
    pub label: String,
    pub before: Vec<u8>,
}
#[derive(Clone, Debug)]
pub struct Item {
    // The library sorts before applying user aliases. Incoming cards must
    // compare against that same name to land in their final positions.
    pub sort_name: String,
    pub kind: Option<crate::other::Kind>,
    pub walk_proxy: Option<&'static str>,
    pub bytes: u64,
    pub updated: u64,
    pub has_repair: bool,
    pub target: Option<crate::repair::targets::Choice>,
    pub requirement: Option<crate::repair::outfit_requirements::Requirement>,
    pub outdated: bool,
    pub older: bool,
    pub path: PathBuf,
    pub variant: String,
    pub badge: String,
    pub ini_label: String,
    pub cover: Option<PathBuf>,
    pub name: String,
    pub enabled: bool,
    pub keys: Vec<Binding>,
    pub file_id: u64,
    pub author: String,
    pub submission: Option<u64>,
}
// File names on GameBanana often contain no word boundaries. For cards with
// the same title, prefer a more readable INI stem. No folder is renamed.
pub fn variant_label(stem: &str) -> String {
    let mut stem = stem.trim();
    if let Some((head, suffix)) = stem.rsplit_once('_')
        && suffix.len() == 5
        && suffix.chars().all(|c| c.is_ascii_hexdigit())
    {
        stem = head;
    }
    while stem.len() > 3
        && stem
            .get(stem.len() - 3..)
            .is_some_and(|s| s.eq_ignore_ascii_case("mod"))
    {
        stem = &stem[..stem.len() - 3];
    }
    let mut out = String::new();
    let mut chars = stem.chars().peekable();
    let mut prev = ' ';
    while let Some(c) = chars.next() {
        if c == '_' || c == '-' || c.is_whitespace() {
            prev = ' ';
            continue;
        }
        let boundary = c.is_uppercase()
            && (prev.is_lowercase()
                || (prev.is_uppercase() && chars.peek().is_some_and(|c| c.is_lowercase())));
        if !out.is_empty() && (prev == ' ' || boundary) {
            out.push(' ');
        }
        if prev == ' ' && c.is_lowercase() {
            out.extend(c.to_uppercase())
        } else {
            out.push(c)
        }
        prev = c;
    }
    out
}
// Compare display titles only. A manually copied variant may have a
// sanitized folder title and an appended GameBanana file ID instead of
// the original title. Folder keys and download identities stay exact.
pub(super) fn variant_group(name: &str) -> String {
    let title = name.trim();
    let base = title
        .rsplit_once(" - ")
        .filter(|(_, suffix)| {
            (6..=10).contains(&suffix.len()) && suffix.bytes().all(|c| c.is_ascii_digit())
        })
        .map_or(title, |(stem, _)| stem);
    let normalized = base
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect::<String>();
    if normalized.is_empty() {
        title.to_lowercase()
    } else {
        normalized
    }
}
fn first_ini(dir: &Path) -> String {
    walkdir::WalkDir::new(dir)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0
                || !e
                    .file_name()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .starts_with("disabled")
        })
        .filter_map(|e| e.ok())
        .find(|e| {
            e.file_type().is_file()
                && !e
                    .file_name()
                    .eq_ignore_ascii_case(crate::skin_settings::HELPER)
                && e.path()
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("ini"))
        })
        .and_then(|e| {
            e.path()
                .file_stem()
                .map(|n| n.to_string_lossy().into_owned())
        })
        .unwrap_or_default()
}
// Only open INI directories for colliding display names.
pub(super) fn folder_variant_labels<'a>(
    rows: impl Iterator<Item = (&'a Path, &'a str, u64)>,
) -> Vec<String> {
    let labels = rows
        .map(|(p, stem, id)| (stem, first_ini(p), id))
        .collect::<Vec<_>>();
    variant_labels(
        &labels
            .iter()
            .map(|(stem, ini, id)| (*stem, ini.as_str(), *id))
            .collect::<Vec<_>>(),
    )
}

pub fn distinguish(mods: &mut [Item]) {
    use std::collections::BTreeMap;
    let mut groups = BTreeMap::<String, Vec<usize>>::new();
    for (i, item) in mods.iter_mut().enumerate() {
        item.badge.clear();
        groups.entry(variant_group(&item.name)).or_default().push(i);
    }
    for indices in groups.values().filter(|v| v.len() > 1) {
        let options = indices
            .iter()
            .map(|&i| (&*mods[i].variant, &*mods[i].ini_label, mods[i].file_id))
            .collect::<Vec<_>>();
        let labels = variant_labels(&options);
        for (&i, label) in indices.iter().zip(labels) {
            mods[i].badge = label;
        }
    }
}

fn variant_labels(items: &[(&str, &str, u64)]) -> Vec<String> {
    let readable = |names: &[String]| {
        names
            .iter()
            .filter(|n| !n.is_empty())
            .map(|n| n.to_lowercase())
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            == names.len()
    };
    let words = |names: &[String]| {
        names
            .iter()
            .map(|s| s.split_whitespace().count())
            .sum::<usize>()
    };
    let files = items.iter().map(|v| variant_label(v.0)).collect::<Vec<_>>();
    let ini = items.iter().map(|v| variant_label(v.1)).collect::<Vec<_>>();
    if readable(&ini) && (!readable(&files) || words(&ini) > words(&files)) {
        return ini;
    }
    if readable(&files) {
        return files;
    }
    items
        .iter()
        .enumerate()
        .map(|(i, (_, _, id))| {
            if *id > 0 && items.iter().filter(|v| v.2 == *id).count() == 1 {
                format!("File {id}")
            } else {
                format!("Copy {}", i + 1)
            }
        })
        .collect()
}

fn label(s: &str) -> String {
    let s = s.trim_start_matches('$').trim().replace('_', " ");
    let long = match s.to_lowercase().as_str() {
        "van" => "Body variant",
        "jack" => "Jacket",
        "th" => "Stockings",
        "glov" | "glove" => "Gloves",
        "heel" => "Heels",
        "short" => "Shorts",
        "acc" | "accs" => "Accessories",
        "t" => "Texture",
        "low" => "Lower outfit",
        "main" => "Outfit",
        "top" => "Upper outfit",
        _ => &s,
    };
    let mut chars = long.chars();
    chars
        .next()
        .map(|ch| ch.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default()
}
pub fn bindings(file: &Path, bytes: &[u8]) -> Vec<Binding> {
    let mut keys: Vec<Binding> = vec![];
    let mut section = None;
    let mut pos = 0;
    for b in bytes.split_inclusive(|c| *c == b'\n') {
        let offset = pos;
        pos += b.len();
        let b = b.split(|c| *c == b';').next().unwrap();
        let Ok(l) = std::str::from_utf8(b) else {
            continue;
        };
        let l = l.trim_start_matches('\u{feff}').trim();
        if l.starts_with('[') {
            section = l
                .strip_suffix(']')
                .filter(|s| s.to_ascii_lowercase().starts_with("[key"))
                .map(|s| (s[4..].trim().to_string(), keys.len(), false));
            continue;
        }
        let Some((name, first, named)) = &mut section else {
            continue;
        };
        let Some((k, v)) = l.split_once('=') else {
            continue;
        };
        let k = k.trim();
        let v = v.trim();
        if (k.eq_ignore_ascii_case("key") || k.eq_ignore_ascii_case("back")) && !v.is_empty() {
            let end = offset + std::str::from_utf8(b).unwrap().trim_end().len();
            let start = end - v.len();
            let caption = if k.eq_ignore_ascii_case("back") {
                format!("{} · previous", label(name))
            } else {
                label(name)
            };
            keys.push(Binding {
                file: file.into(),
                start,
                end,
                raw: v.into(),
                label: caption,
                before: b.to_vec(),
            })
        } else if k.starts_with('$') && !*named && *first < keys.len() {
            for x in &mut keys[*first..] {
                let prev = x.label.ends_with("· previous");
                x.label = label(k.rsplit('\\').next().unwrap_or(k));
                if prev {
                    x.label.push_str(" · previous")
                }
            }
            *named = true
        }
    }
    keys
}
pub fn mod_cover(dir: &Path, clean: &str, id: u64) -> Option<PathBuf> {
    [
        dir.join("preview.jpg"),
        dir.join("preview.png"),
        dir.join("preview.webp"),
        dir.join("cover.jpg"),
        dir.join("cover.png"),
        home().join(format!("Pictures/local-{clean}.jpg")),
        home().join(format!("Pictures/{id}-wide.jpg")),
        crate::store::thumb(id),
    ]
    .into_iter()
    .find(|p| p.is_file())
}
pub fn items(agent: &str) -> Vec<Item> {
    let mut out = vec![];
    let aggregate = agent == crate::other::NAME;
    let mut dirs = vec![];
    if aggregate {
        for parent in folders(&root()) {
            let group = filename(&parent);
            if disabled(&group) || legacy_group(&group) || crate::other::character(&group) {
                continue;
            }
            let kind = crate::other::Kind::classify(&group);
            dirs.extend(folders(&parent).into_iter().map(|p| (p, Some(kind))));
        }
    } else {
        dirs.extend(folders(&root().join(agent)).into_iter().map(|p| (p, None)));
    }
    for (p, group) in crate::categories::legacy_dirs() {
        if aggregate && !crate::other::character(group) {
            dirs.push((p, Some(crate::other::Kind::classify(group))));
        } else if !aggregate && group.eq_ignore_ascii_case(agent) {
            dirs.push((p, None));
        }
    }
    for (dir, kind) in dirs {
        let name = filename(&dir);
        let enabled = !disabled(&name);
        let clean = if enabled {
            &name
        } else {
            name[8..].trim_start_matches(['_', ' ', '-'])
        };
        let meta: Value =
            serde_json::from_slice(&fs::read(dir.join(".modmanager.json")).unwrap_or_default())
                .unwrap_or_default();
        let mut keys = vec![];
        let mut outdated = false;
        let mut bytes = 0u64;
        let mut modified = 0u64;
        let mut ini_label = String::new();
        let mut detector = crate::repair::outfit_requirements::Detector::default();
        for e in WalkDir::new(&dir).sort_by_file_name().into_iter().flatten() {
            if !e.file_type().is_file() {
                continue;
            }
            let name = filename(e.path()).to_ascii_lowercase();
            if let Ok(info) = e.metadata() {
                bytes = bytes.saturating_add(info.len());
                if !name.starts_with('.')
                    && !name.starts_with("preview.")
                    && !name.starts_with("cover.")
                {
                    if let Ok(time) = info.modified() {
                        modified = modified.max(
                            time.duration_since(SystemTime::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs(),
                        );
                    }
                }
            }
            if name == "modstation-skin.ini"
                || !name.ends_with(".ini")
                || e.path()
                    .strip_prefix(&dir)
                    .unwrap()
                    .iter()
                    .any(|c| disabled(&c.to_string_lossy()))
            {
                continue;
            }
            if ini_label.is_empty() {
                ini_label = e
                    .path()
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
            }
            if let Ok(b) = fs::read(e.path()) {
                outdated |= detector.inspect(&b);
                keys.extend(bindings(e.path(), &b))
            }
        }
        let id = meta["source"]["modId"].as_u64().unwrap_or(0);
        let cover = mod_cover(&dir, clean, id);
        out.push(Item {
            sort_name: String::new(),
            kind,
            walk_proxy: kind.and_then(|_| crate::other::walk_proxy(&dir)),
            bytes,
            updated: meta["source"]["fileAdded"]
                .as_u64()
                .filter(|&t| t > 0)
                .unwrap_or(modified),
            has_repair: crate::repair::latest(&crate::repair::history(&dir)).is_some(),
            requirement: detector.required(),
            target: detector.targets.finish(),
            outdated,
            older: crate::repair::older(meta["source"]["fileAdded"].as_u64().unwrap_or(0)),
            cover,
            badge: String::new(),
            ini_label,
            variant: meta["source"]["fileName"]
                .as_str()
                .unwrap_or("")
                .rsplit_once('.')
                .map(|x| x.0.to_owned())
                .unwrap_or_default(),
            path: dir,
            name: meta["source"]["modName"]
                .as_str()
                .filter(|x| !x.is_empty())
                .unwrap_or(clean)
                .to_owned(),
            enabled,
            keys,
            file_id: meta["source"]["fileId"].as_u64().unwrap_or(0),
            submission: (id > 0 && meta["source"]["site"].as_str()
                .is_none_or(|site| site.eq_ignore_ascii_case("gamebanana"))).then_some(id),
            author: meta["source"]["author"].as_str().unwrap_or("").into(),
        })
    }
    sort_items(&mut out);
    out
}
fn sort_items(items: &mut [Item]) {
    for m in items.iter_mut() {
        m.sort_name = m.name.to_lowercase();
    }
    // Folder names provide a stable tie breaker for variants with the same title.
    items.sort_by_cached_key(|m| {
        let folder = filename(&m.path);
        let id = if disabled(&folder) {
            folder[8..].trim_start_matches(['_', ' ', '-'])
        } else {
            &folder
        };
        (m.sort_name.clone(), m.file_id, id.to_lowercase())
    });
}
impl Item {
    pub fn moved(&mut self, to: PathBuf) {
        let relocate = |file: &mut PathBuf| {
            if let Ok(rel) = file.strip_prefix(&self.path) {
                *file = to.join(rel)
            }
        };
        if let Some(cover) = &mut self.cover {
            relocate(cover)
        }
        for key in &mut self.keys {
            relocate(&mut key.file)
        }
        self.enabled = !disabled(&filename(&to));
        self.path = to;
    }
}
#[cfg(test)]
fn toggle(m: &Item) -> Result<PathBuf> {
    let dest = crate::collection::opposite(&m.path)?;
    crate::collection::commit(&[(m.path.clone(), dest.clone())])?;
    Ok(dest)
}
pub fn atomic(path: &Path, data: &[u8]) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    tmp.write_all(data)?;
    tmp.as_file().sync_all()?;
    // A thumbnail scanner or another reader may briefly hold the old file
    // without FILE_SHARE_DELETE. Retry the *same* synced temp file, never
    // truncate the only good copy or repeat the transfer for a sharing race.
    let mut delays = [8, 18, 38, 72].into_iter();
    loop {
        match tmp.persist(path) {
            Ok(_) => return Ok(()),
            Err(error) => {
                if matches!(error.error.raw_os_error(), Some(5 | 32 | 33))
                    && let Some(ms) = delays.next()
                {
                    tmp = error.file;
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                    continue;
                }
                return Err(error.into());
            }
        }
    }
}

#[cfg(test)]
#[test]
fn persisted_state_tolerates_brief_windows_sharing_locks() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("queue.json");
    atomic(&file, b"before")?;
    let reader = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&file)?;
    let handle = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(32));
        drop(reader);
    });
    atomic(&file, b"after")?;
    handle.join().unwrap();
    assert_eq!(fs::read(&file)?, b"after");
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}
pub enum Undo {
    KeyReset(crate::key_defaults::Reset),
    Batch(crate::collection::Moves),
    Preset(
        crate::collection::Moves,
        crate::presets::Active,
        crate::skin_settings::Changes,
    ),
    Edit(Edit),
}
impl Undo {
    pub fn restore(&self) -> Result<()> {
        match self {
            Self::Edit(edit) => edit.restore(),
            Self::KeyReset(reset) => reset.restore(),
            Self::Preset(moves, _, settings) => settings.restore(moves),
            Self::Batch(moves) => crate::collection::commit(moves).map(|_| ()),
        }
    }
}
pub struct Edit {
    pub file: PathBuf,
    old: Vec<u8>,
    new: Vec<u8>,
}
impl Edit {
    pub fn restore(&self) -> Result<()> {
        ensure!(
            fs::read(&self.file)? == self.new,
            "File changed elsewhere. Undo skipped"
        );
        atomic(&self.file, &self.old)
    }
}
pub fn change(b: &Binding, combo: &str) -> Result<Undo> {
    let old = fs::read(&b.file)?;
    let entry = bindings(&b.file, &old)
        .into_iter()
        .find(|x| x.start == b.start && x.before == b.before);
    ensure!(entry.is_some(), "Binding changed elsewhere. Refresh first");
    let backup = home().join("Backups").join(now().to_string()).join(
        b.file
            .strip_prefix(root())
            .unwrap_or(b.file.file_name().unwrap().as_ref()),
    );
    fs::create_dir_all(backup.parent().unwrap())?;
    fs::write(&backup, &old)?;
    let mut new = old.clone();
    new.splice(b.start..b.end, combo.bytes());
    atomic(&b.file, &new)?;
    Ok(Undo::Edit(Edit {
        file: b.file.clone(),
        old,
        new,
    }))
}
pub fn human(raw: &str) -> String {
    raw.to_ascii_uppercase()
        .split_whitespace()
        .filter(|k| !k.starts_with("NO_"))
        .map(|k| match k.trim_start_matches("VK_") {
            "CTRL" | "CONTROL" => "Ctrl",
            "ALT" => "Alt",
            "SHIFT" => "Shift",
            "UP" => "↑",
            "LEFT" => "←",
            "RIGHT" => "→",
            "DOWN" => "↓",
            "RETURN" => "Enter",
            "SPACE" => "Space",
            "BACK" => "Backspace",
            "OEM_MINUS" => "-",
            "OEM_PLUS" => "=",
            "OEM_PERIOD" => ".",
            "OEM_COMMA" => ",",
            "OEM_1" => ";",
            "OEM_2" => "/",
            "OEM_4" => "[",
            "OEM_6" => "]",
            "OEM_7" => "'",
            "PRIOR" => "Page Up",
            "NEXT" => "Page Down",
            x => x,
        })
        .collect::<Vec<_>>()
        .join(" + ")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn switches() -> Result<()> {
        let t = tempfile::tempdir()?;
        let dir = t.path().join("my mod");
        fs::create_dir(&dir)?;
        let mut m = Item {
            sort_name: String::new(),
            kind: None,
            walk_proxy: None,
            bytes: 0,
            updated: 0,
            has_repair: false,
            requirement: None,
            target: None,
            older: false,
            outdated: false,
            path: dir.clone(),
            variant: String::new(),
            badge: String::new(),
            ini_label: String::new(),
            cover: None,
            name: "my mod".into(),
            enabled: true,
            keys: vec![],
            file_id: 0,
            author: String::new(),
            submission: None,
        };
        let ini = dir.join("sub.ini");
        fs::write(&ini, b"[KeyHat]\nkey = H\n")?;
        m.keys = bindings(&ini, &fs::read(&ini)?);
        m.cover = Some(dir.join("cover.png"));
        let mut other = m.clone();
        other.path = dir.with_file_name("z variant");
        let mut list = vec![other, m];
        sort_items(&mut list);
        assert_eq!(list[0].path, dir);
        let next = toggle(&list[0])?;
        list[0].moved(next);
        sort_items(&mut list);
        assert!(!list[0].enabled);
        assert!(list[0].path.ends_with("DISABLED_my mod"));
        assert!(list[0].keys[0].file.is_file());
        assert_eq!(list[0].cover, Some(list[0].path.join("cover.png")));
        let external = t.path().join("cached.jpg");
        list[0].cover = Some(external.clone());
        let next = toggle(&list[0])?;
        list[0].moved(next);
        assert_eq!(list[0].keys[0].file, ini);
        assert_eq!(list[0].cover, Some(external));
        assert_eq!(list[0].path, dir);
        Ok(())
    }
    #[test]
    fn edit() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("test.ini");
        let bytes=b"\xef\xbb\xbf[KeySwap]\r\n Key = ctrl no_shift VK_UP  ; label\r\nback = A\n$jack = 0,1\n[Present]\nkey = X\n;\xff";
        fs::write(&f, bytes).unwrap();
        let k = bindings(&f, bytes);
        assert_eq!(k.len(), 2);
        assert_eq!(k[0].label, "Jacket");
        assert_eq!(human(&k[0].raw), "Ctrl + ↑");
        let undo = change(&k[0], "G").unwrap();
        assert!(change(&k[0], "J").is_err());
        assert!(
            fs::read(&f)
                .unwrap()
                .windows(10)
                .any(|x| x == b"G  ; label")
        );
        undo.restore().unwrap();
        assert_eq!(fs::read(&f).unwrap(), bytes);
    }
}
