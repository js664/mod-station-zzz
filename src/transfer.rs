//! Library transfer format. Manifest paths are relative to one mod. Zip member
//! names are numeric and never used as filesystem paths on import.
use super::{
    FileChoice, Job, Listing, Msg, Outcome, Ui, collection, download, home, library, now, queue,
    root, store, updates,
};
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{BufReader, BufWriter, Read, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::Sender,
    },
};
use walkdir::WalkDir;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};
#[path = "transfer_apply.rs"]
mod apply;
#[path = "transfer_ui.rs"]
mod ui;
pub(super) use ui::Panel;

fn counted(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

const VERSION: u32 = 1;
const MAX_MANIFEST: u64 = 32 * 1024 * 1024;
const MAX_TOTAL: u64 = 512 * 1024 * 1024 * 1024;
const MAX_FILE: u64 = 8 * 1024 * 1024 * 1024;
const MAX_ITEMS: usize = 8192;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub(super) enum Mode {
    #[default]
    Transfer,
    Offline,
}
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
struct Source {
    listing: u64,
    file: u64,
}
#[derive(Serialize, Deserialize)]
struct Data {
    path: String,
    size: u64,
    sha256: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Shortcut {
    pub(crate) ini: String,
    pub(crate) section: String,
    pub(crate) back: bool,
    pub(crate) occurrence: usize,
    pub(crate) value: String,
}
#[derive(Serialize, Deserialize)]
struct Member {
    agent: String,
    folder: String,
    title: String,
    enabled: bool,
    source: Option<Source>,
    download: Option<FileChoice>,
    bytes: u64,
    files: Vec<Data>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    assets: Vec<Data>,
    cover: Option<Data>,
    shortcuts: Vec<Shortcut>,
}
impl Manifest {
    fn reserved(&self) -> BTreeSet<String> {
        self.members.iter().map(Member::key).collect()
    }
}
impl Data {
    fn valid_digest(&self) -> bool {
        self.sha256.len() == 64 && self.sha256.bytes().all(|b| b.is_ascii_hexdigit())
    }
}
fn archive_key(file: &FileChoice) -> (u64, u64, String) {
    (file.id, file.size, file.checksum.to_ascii_lowercase())
}

impl Member {
    fn key(&self) -> String {
        format!("{}/{}", self.agent, self.folder).to_lowercase()
    }
}
#[derive(Serialize, Deserialize)]
struct Manifest {
    version: u32,
    app: String,
    mode: Mode,
    created: u64,
    members: Vec<Member>,
    settings: collection::Settings,
    rating: String,
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Batch {
    pub path: PathBuf,
    pub digest: String,
    pub total: usize,
    pub failures: BTreeMap<usize, String>,
    pub activate: bool,
    pub preferences: bool,
    pub shortcuts: bool,
}
impl Batch {
    fn resume_options(&mut self, previous: &Batch) -> Result<()> {
        ensure!(
            self.digest == previous.digest && self.total == previous.total,
            "This is a different transfer. Choose the original file or stop the existing import."
        );
        self.activate = previous.activate;
        self.shortcuts = previous.shortcuts;
        self.preferences = previous.preferences;
        Ok(())
    }
    fn new(info: &Package) -> Self {
        Self {
            path: info.path.clone(),
            digest: info.digest.clone(),
            total: info.manifest.members.len(),
            failures: BTreeMap::new(),
            activate: true,
            preferences: true,
            shortcuts: true,
        }
    }
}
#[derive(Clone, Default)]
struct Meter {
    count: Arc<AtomicU64>,
    total: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
}
impl Meter {
    fn check(&self) -> Result<()> {
        ensure!(!self.cancel.load(Ordering::Acquire), "Transfer cancelled");
        Ok(())
    }
    fn start(&self, n: u64) {
        self.total.store(n, Ordering::Relaxed);
        self.count.store(0, Ordering::Relaxed);
    }
    fn add(&self, n: u64) {
        self.count.fetch_add(n, Ordering::Relaxed);
    }
    fn progress(&self) -> f32 {
        (self.count.load(Ordering::Relaxed) as f32
            / self.total.load(Ordering::Relaxed).max(1) as f32)
            .min(1.)
    }
}

type Reader = ZipArchive<BufReader<File>>;
struct Package {
    manifest: Manifest,
    path: PathBuf,
    digest: String,
}
fn read_package(path: &Path, expected: Option<&str>) -> Result<(Package, Reader)> {
    let file = File::open(path).context("Keep the original transfer file in its saved location")?;
    let mut zip =
        ZipArchive::new(BufReader::new(file)).context("Not a Mod Station transfer file")?;
    ensure!(zip.len() <= 250_000, "Too many entries in this backup");
    let bytes = {
        let mut f = zip
            .by_name("manifest.json")
            .context("Missing Mod Station manifest")?;
        ensure!(f.size() <= MAX_MANIFEST, "Manifest is too large");
        let mut b = Vec::new();
        (&mut f).take(MAX_MANIFEST + 1).read_to_end(&mut b)?;
        ensure!(b.len() as u64 == f.size(), "Incomplete manifest");
        b
    };
    let digest = format!("{:x}", Sha256::digest(&bytes));
    ensure!(
        expected.is_none_or(|d| d == digest),
        "Transfer file changed. Import it again"
    );
    let manifest: Manifest =
        serde_json::from_slice(&bytes).context("Cannot read this library configuration")?;
    validate(&manifest, zip.len())?;
    Ok((
        Package {
            manifest,
            path: path.to_owned(),
            digest,
        },
        zip,
    ))
}
fn stock_asset(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, ext)| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "dds" | "buf" | "ib" | "vb"
        )
    })
}
fn valid_file(path: &str) -> bool {
    if path.len() > 1536 || path.split('/').count() > 48 || path.contains('\\') {
        return false;
    }
    if path == ".modmanager.json" || path == ".imm-cache.json" {
        return true;
    }
    if let Some((parent, ".imm-cache.json")) = path.rsplit_once('/') {
        return parent.split('/').all(queue::safe_component);
    }
    if path.split('/').any(|p| !queue::safe_component(p)) {
        return false;
    }
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "ini"
            | "ib"
            | "vb"
            | "buf"
            | "dds"
            | "hlsl"
            | "bin"
            | "json"
            | "txt"
            | "jpg"
            | "jpeg"
            | "png"
            | "webp"
            | "gif"
            | "bmp"
            | "tga"
            | "tiff"
            | "psd"
            | "psb"
            | "mmbak"
            | "bak"
            | "old"
            | "disabled"
            | "md"
            | "yaml"
            | "yml"
            | "toml"
            | "xml"
            | "csv"
            | "dat"
            | "fmt"
            | "obj"
            | "mtl"
            | "fbx"
            | "blend"
            | "blend1"
            | "wav"
            | "ogg"
            | "mp3"
            | "mp4"
            | "webm"
            | "bkp"
            | "log"
    )
}
fn allowed_folder(s: &str) -> bool {
    queue::safe_component(s) && !s.to_ascii_lowercase().starts_with("disabled")
}
// ZZMI accepts literal keys including [ ] and =. A binding is already
// confined to the value portion of one line, never a new INI directive.
pub(crate) fn valid_key(k: &Shortcut) -> bool {
    valid_file(&k.ini)
        && k.ini.to_ascii_lowercase().ends_with(".ini")
        && k.section.len() <= 2048
        && !k.section.contains(['\n', '\r'])
        && k.value.len() <= 512
        && !k.value.is_empty()
        && !k.value.contains(';')
        && k.value.chars().all(|c| !c.is_control() || c == '\t')
}
fn validate(m: &Manifest, zip_len: usize) -> Result<()> {
    ensure!(
        m.version == VERSION && m.app == "Mod Station for ZZZ",
        "Unsupported transfer version"
    );
    ensure!(
        m.members.len() <= MAX_ITEMS && !m.members.is_empty(),
        "Unexpected number of mods"
    );
    let mut keys = BTreeSet::new();
    let mut n = 1;
    let mut total = 0u64;
    for member in &m.members {
        ensure!(
            allowed_folder(&member.folder)
                && allowed_folder(&member.agent)
                && keys.insert(member.key()),
            "Invalid or duplicate mod folder"
        );
        ensure!(
            member.title.len() < 4096 && member.bytes <= MAX_TOTAL,
            "Invalid mod details"
        );
        ensure!(
            member.download.is_some() == !member.assets.is_empty()
                && member.assets.iter().all(|asset| stock_asset(&asset.path)),
            "Missing asset layout. Export a fresh transfer"
        );
        if let Some(remote) = &member.download {
            ensure!(
                m.mode == Mode::Transfer
                    && member
                        .source
                        .as_ref()
                        .is_some_and(|s| s.listing > 0 && s.file == remote.id && remote.id > 0)
                    && remote.size > 0
                    && remote.size <= 2_000_000_000
                    && remote.checksum.len() == 32
                    && remote.checksum.bytes().all(|b| b.is_ascii_hexdigit()),
                "Invalid GameBanana reference"
            );
        }
        let mut files = BTreeSet::new();
        let mut local = 0u64;
        n += member.files.len();
        for data in member.files.iter().chain(&member.assets) {
            ensure!(
                valid_file(&data.path) && files.insert(data.path.to_lowercase()),
                "Unsafe, unsupported or duplicate mod file in {}",
                member.title
            );
            ensure!(
                data.valid_digest() && data.size <= MAX_FILE,
                "Invalid size or digest"
            );
            local = local
                .checked_add(data.size)
                .context("Package size overflow")?;
        }
        ensure!(local > 0 && member.bytes == local, "Missing mod data");
        total = total.checked_add(local).context("Package size overflow")?;
        if let Some(cover) = &member.cover {
            ensure!(
                matches!(cover.path.as_str(), "jpg" | "png" | "webp" | "gif")
                    && cover.valid_digest()
                    && (1..=32 * 1024 * 1024).contains(&cover.size),
                "Unsupported custom cover"
            );
            n += 1;
        }
        for k in &member.shortcuts {
            ensure!(valid_key(k), "Invalid shortcut in {}", member.title);
        }
    }
    ensure!(
        n == zip_len && total <= MAX_TOTAL,
        "Incomplete or oversized backup"
    );
    ensure!(
        m.settings.presets.len() <= MAX_ITEMS && m.settings.bookmarks.len() <= 50_000,
        "Too many presets or bookmarks"
    );
    // All cover filenames referenced by the destination are generated here.
    ensure!(m.settings.mod_folders.len()<=MAX_ITEMS && m.settings.mod_folders.iter().all(|f|
        !f.name.trim().is_empty() && f.name.chars().count()<=48 && !f.name.chars().any(|c|c.is_control()) &&
        f.characters.len()<=MAX_ITEMS && f.characters.iter().all(|n|allowed_folder(n)) &&
        f.members.len()<=MAX_ITEMS && f.members.iter().all(|key|key.split_once('/').is_some_and(|(agent,folder)|allowed_folder(agent)&&allowed_folder(folder)))),"Invalid mod folder");
    ensure!(m.settings.covers.is_empty(), "Unexpected custom cover path");
    for p in &m.settings.presets {
        ensure!(
            !p.name.trim().is_empty()
                && !p.name.chars().any(|c| c.is_control())
                && p.name.len() <= 512
                && p.agent.as_deref().is_none_or(allowed_folder)
                && p.looks
                    .values()
                    .all(|look| look.shortcuts.iter().all(valid_key))
                && p.enabled.iter().chain(p.looks.keys()).all(|key| key
                    .split_once('/')
                    .is_some_and(|(a, b)| allowed_folder(a) && allowed_folder(b))),
            "Invalid preset"
        );
    }
    Ok(())
}
pub(crate) fn shortcut_rows(
    file: &Path,
    bytes: &[u8],
) -> Vec<(String, bool, usize, library::Binding)> {
    let mut counters = BTreeMap::new();
    let mut rows = vec![];
    for b in library::bindings(file, bytes) {
        let Some(section) = bytes[..b.start]
            .rsplit(|c| *c == b'\n')
            .filter_map(|line| std::str::from_utf8(line).ok())
            .map(|s| s.trim_start_matches('\u{feff}').trim())
            .find(|s| s.starts_with('['))
            .map(|s| s.split(';').next().unwrap().trim().to_lowercase())
        else {
            continue;
        };
        let back = String::from_utf8_lossy(&b.before)
            .trim()
            .to_lowercase()
            .starts_with("back");
        let n = counters.entry((section.clone(), back)).or_insert(0);
        rows.push((section, back, *n, b));
        *n += 1;
    }
    rows
}
fn regular(path: &Path) -> Result<fs::Metadata> {
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.file_attributes() & 0x400 == 0,
        "Linked or invalid file"
    );
    Ok(meta)
}
fn relative(base: &Path, path: &Path) -> Result<String> {
    let s = path
        .strip_prefix(base)?
        .to_str()
        .context("Unsupported name")?
        .replace('\\', "/");
    ensure!(
        valid_file(&s),
        "Cannot include {s}. This file type or path is unsupported"
    );
    Ok(s)
}
fn archive_name(i: usize, j: usize) -> String {
    format!("data/{i}/{j}")
}
type Writer = ZipWriter<BufWriter<File>>;
fn append(
    zip: &mut Writer,
    name: String,
    path: &Path,
    relative: String,
    meter: &Meter,
    buf: &mut [u8],
) -> Result<Data> {
    let meta = regular(path)?;
    ensure!(meta.len() <= MAX_FILE, "File too large for this format");
    let mut file = File::open(path)?;
    let compress = meta.len() > 512
        && !matches!(
            relative.rsplit('.').next(),
            Some("jpg" | "webp" | "png" | "mp4" | "mp3")
        );
    let options = if compress {
        SimpleFileOptions::default()
            .compression_method(if meta.len() >= 65536 {
                zip::CompressionMethod::Zstd
            } else {
                zip::CompressionMethod::Deflated
            })
            .compression_level(Some(1))
    } else {
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)
    };
    zip.start_file(name, options.large_file(meta.len() >= 0xf0000000))?;
    let mut hash = Sha256::new();
    let mut size = 0;
    loop {
        meter.check()?;
        let n = file.read(buf)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        ensure!(size <= meta.len(), "File changed during export");
        zip.write_all(&buf[..n])?;
        hash.update(&buf[..n]);
        meter.add(n as u64);
    }
    ensure!(
        size == meta.len() && regular(path)?.modified()? == meta.modified()?,
        "A mod changed during export"
    );
    Ok(Data {
        path: relative,
        size,
        sha256: format!("{:x}", hash.finalize()),
    })
}
struct Stats {
    payload: u64,
    remote: u64,
    linked: usize,
    mods: usize,
    shortcuts: usize,
    length: u64,
}
fn source_of(path: &Path) -> Option<Source> {
    updates::source(path).map(|s| Source {
        listing: s.listing.id,
        file: s.file,
    })
}
fn exact<'a>(files: &'a store::Catalog, s: &Source) -> Option<&'a FileChoice> {
    files.get(&s.listing)?.iter().find(|f| {
        f.id == s.file
            && f.checksum.len() == 32
            && f.checksum.bytes().all(|b| b.is_ascii_hexdigit())
    })
}
fn export(
    path: &Path,
    mode: Mode,
    settings: collection::Settings,
    rating: String,
    meter: &Meter,
) -> Result<Stats> {
    ensure!(root().is_dir(), "ZZMI Mods folder unavailable");
    let dirs = collection::folders()?;
    ensure!(!dirs.is_empty(), "The library is empty");
    let base = path
        .parent()
        .context("Pick a save location")?
        .canonicalize()?;
    ensure!(
        !base.starts_with(root().canonicalize()?),
        "Save the configuration outside your Mods folder"
    );
    let mut remote = store::Catalog::new();
    if mode == Mode::Transfer {
        let ids = dirs
            .iter()
            .filter_map(|p| source_of(p).map(|s| s.listing))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        for group in ids.chunks(10) {
            meter.check()?;
            remote.extend(store::file_index(group));
        }
    }
    write_package(path, mode, settings, rating, dirs, &remote, meter)
}
fn write_package(
    path: &Path,
    mode: Mode,
    mut settings: collection::Settings,
    rating: String,
    paths: Vec<PathBuf>,
    catalog: &store::Catalog,
    meter: &Meter,
) -> Result<Stats> {
    ensure!(
        !path.try_exists()?,
        "Choose a new file name. Existing backups are kept"
    );
    let mut data = vec![];
    let mut total = 0u64;
    settings.wardrobe=Default::default(); // A local pause may never travel with a shared library.
    settings.disabled_setup = None; // Local undo belongs to this library only.
    let mut hash_bytes = 0u64;
    let mut count = 1;
    for (key, dir) in collection::unique(paths)? {
        meter.check()?;
        let agent = dir
            .parent()
            .and_then(Path::file_name)
            .and_then(|a| a.to_str())
            .context("Invalid group")?
            .to_owned();
        let folder = collection::clean(&dir);
        ensure!(
            allowed_folder(&folder) && allowed_folder(&agent),
            "Unsupported folder name · {folder}"
        );
        let source = source_of(&dir);
        let meta = updates::metadata(&dir);
        // A texture add-on's upstream ZIP omits the parent mesh and INI.
        let download = if mode == Mode::Transfer && meta["textureBase"].is_null() {
            source.as_ref().and_then(|s| exact(catalog, s)).cloned()
        } else {
            None
        };
        let title = settings
            .names
            .get(&key)
            .cloned()
            .or_else(|| meta["source"]["modName"].as_str().map(str::to_string))
            .unwrap_or_else(|| folder.clone());
        let installed_at = meta["source"]["installedAt"].as_u64().unwrap_or_default();
        let mut member = Member {
            agent,
            folder,
            title,
            enabled: collection::active(&dir),
            source,
            download,
            files: Vec::new(),
            assets: Vec::new(),
            cover: None,
            bytes: 0,
            shortcuts: Vec::new(),
        };
        let mut files = vec![];
        let mut assets = vec![];
        for item in WalkDir::new(&dir).follow_links(false).sort_by_file_name() {
            meter.check()?;
            let entry = item?;
            let meta = entry.path().symlink_metadata()?;
            ensure!(
                meta.file_attributes() & 0x400 == 0,
                "Links cannot be exported · {}",
                member.title
            );
            if meta.is_dir() {
                continue;
            }
            let rel = relative(&dir, entry.path())?;
            // The one-shot command is specific to the source PC. Presets
            // include portable settings and regenerate it on application.
            if rel.eq_ignore_ascii_case(crate::skin_settings::HELPER) {
                continue;
            }
            let ini = rel.to_ascii_lowercase().ends_with(".ini");
            member.bytes += meta.len();
            if ini {
                ensure!(meta.len() <= 32 * 1024 * 1024, "INI too large");
                let bytes = fs::read(entry.path())?;
                for (section, back, occurrence, b) in shortcut_rows(entry.path(), &bytes) {
                    let shortcut = Shortcut {
                        ini: rel.clone(),
                        section,
                        back,
                        occurrence,
                        value: b.raw,
                    };
                    ensure!(valid_key(&shortcut), "Invalid shortcut in {}", member.title);
                    member.shortcuts.push(shortcut);
                }
            }
            // Previous installers sometimes removed or renamed a wrapper
            // folder. Keep the actual layout and never let a stock INI
            // overwrite a saved one. Files changed since install travel
            // locally so hand-edited buffers and textures stay intact.
            let modified = installed_at > 0
                && meta
                    .modified()?
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs()
                    > installed_at.saturating_add(2);
            let stock = member.download.is_some()
                && stock_asset(&rel)
                && !modified
                && !entry
                    .file_name()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .starts_with("modstation-");
            if stock {
                hash_bytes += meta.len();
                assets.push((rel, entry.into_path()));
            } else {
                total += meta.len();
                count += 1;
                files.push((rel, entry.into_path()));
            }
        }
        let custom = settings
            .covers
            .get(&key)
            .filter(|s| queue::safe_component(s))
            .map(|s| home().join("Covers").join(s))
            .filter(|p| p.is_file())
            .or_else(|| {
                library::mod_cover(
                    &dir,
                    &member.folder,
                    member.source.as_ref().map_or(0, |s| s.listing),
                )
                .filter(|p| !p.starts_with(&dir))
            });
        if let Some(p) = &custom {
            count += 1;
            total += regular(p)?.len();
        }
        if assets.is_empty() {
            member.download = None;
        }
        data.push((member, files, assets, custom));
    }
    meter.start(total + hash_bytes);
    settings.covers.clear();
    settings.app_auto = false;
    settings.auto = false;
    let temp = tempfile::NamedTempFile::new_in(path.parent().context("Missing folder")?)?;
    let mut zip = ZipWriter::new(BufWriter::with_capacity(1024 * 1024, temp.reopen()?));
    let mut buf = vec![0u8; 512 * 1024];
    let mut members = vec![];
    for (i, (mut m, entries, assets, custom)) in data.into_iter().enumerate() {
        for (path, file) in assets {
            let initial = regular(&file)?;
            let digest = file_hash(&file, &mut buf, |n| {
                meter.check()?;
                meter.add(n);
                Ok(())
            })?;
            let final_meta = regular(&file)?;
            ensure!(
                initial.len() == final_meta.len()
                    && initial.modified()? == final_meta.modified()?,
                "Asset changed during export"
            );
            m.assets.push(Data {
                path,
                size: initial.len(),
                sha256: digest,
            });
        }
        for (j, (rel, file)) in entries.into_iter().enumerate() {
            m.files.push(append(
                &mut zip,
                archive_name(i, j),
                &file,
                rel,
                meter,
                &mut buf,
            )?);
        }
        if let Some(file) = custom {
            let ext = file
                .extension()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            m.cover = Some(append(
                &mut zip,
                format!("covers/{i}"),
                &file,
                ext,
                meter,
                &mut buf,
            )?);
        }
        members.push(m)
    }
    let manifest = Manifest {
        version: VERSION,
        app: "Mod Station for ZZZ".into(),
        mode,
        created: (now() / 1000) as u64,
        members,
        settings,
        rating,
    };
    validate(&manifest, count)?;
    let bytes = serde_json::to_vec(&manifest)?;
    ensure!(
        bytes.len() as u64 <= MAX_MANIFEST,
        "Library configuration too large"
    );
    zip.start_file("manifest.json", SimpleFileOptions::default())?;
    zip.write_all(&bytes)?;
    let mut writer = zip.finish()?;
    writer.flush()?;
    writer.get_ref().sync_all()?;
    drop(writer);
    meter.check()?;
    read_package(temp.path(), None).context("Could not verify exported file")?;
    let output = temp.persist_noclobber(path)?;
    let mut archives = BTreeSet::new();
    Ok(Stats {
        payload: total,
        mods: manifest.members.len(),
        linked: manifest
            .members
            .iter()
            .filter(|m| m.download.is_some())
            .count(),
        remote: manifest
            .members
            .iter()
            .filter_map(|m| m.download.as_ref())
            .filter(|f| archives.insert(archive_key(f)))
            .map(|f| f.size)
            .sum(),
        shortcuts: manifest.members.iter().map(|m| m.shortcuts.len()).sum(),
        length: output.metadata()?.len(),
    })
}

fn resolve<'a>(
    member: &Member,
    paths: &'a BTreeMap<String, PathBuf>,
    sources: &BTreeMap<String, Option<Source>>,
    reserved: &BTreeSet<String>,
) -> Result<Option<&'a PathBuf>> {
    let key = member.key();
    if let Some(path) = paths.get(&key) {
        ensure!(
            sources.get(&key) == Some(&member.source),
            "A different mod uses this name"
        );
        return Ok(Some(path));
    }
    if member.source.is_none() {
        return Ok(None);
    }
    // Another variant can share this exact GameBanana archive. Its original
    // folder is not a renamed copy of the missing variant.
    let mut found = paths.iter().filter(|(k, _)| {
        !reserved.contains(*k)
            && sources.get(*k) == Some(&member.source)
            && k.split_once('/')
                .is_some_and(|(agent, _)| agent == member.agent.to_lowercase())
    });
    let first = found.next().map(|(_, p)| p);
    ensure!(found.next().is_none(), "Multiple installed copies match");
    Ok(first)
}
fn installed(paths: &BTreeMap<String, PathBuf>) -> BTreeMap<String, Option<Source>> {
    paths
        .iter()
        .map(|(k, p)| (k.clone(), source_of(p)))
        .collect()
}
struct ReviewEntry {
    title: String,
    agent: String,
    bytes: u64,
    enabled: bool,
    kind: &'static str,
    keys: usize,
}
struct Review {
    entries: Vec<ReviewEntry>,
    batch: Batch,
    jobs: Vec<Job>,
    existing: usize,
    presets: usize,
    controls: usize,
    enabled: usize,
    queued_size: u64,
    disk: u64,
    local: usize,
    bookmarks: usize,
}
fn inspect(path: &Path, meter: &Meter) -> Result<Review> {
    let (info, _) = read_package(path, None)?;
    let paths = if !root().try_exists()? && root().parent().is_some_and(|p| p.is_dir()) {
        BTreeMap::new()
    } else {
        collection::unique(collection::folders()?)?
    };
    let sources = installed(&paths);
    let reserved = info.manifest.reserved();
    let ids = info
        .manifest
        .members
        .iter()
        .filter(|m| {
            m.download.is_some() && matches!(resolve(m, &paths, &sources, &reserved), Ok(None))
        })
        .filter_map(|m| m.source.as_ref().map(|s| s.listing))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let mut catalog = store::Catalog::new();
    meter.start(ids.len() as u64);
    for chunk in ids.chunks(10) {
        meter.check()?;
        catalog.extend(store::file_index(chunk));
        meter.add(chunk.len() as u64);
    }
    review(&info, &paths, &catalog)
}
fn review(
    info: &Package,
    paths: &BTreeMap<String, PathBuf>,
    catalog: &store::Catalog,
) -> Result<Review> {
    let m = &info.manifest;
    let sources = installed(paths);
    let reserved = m.reserved();
    let mut archives = BTreeSet::new();
    let mut result = Review {
        entries: Vec::with_capacity(m.members.len()),
        batch: Batch::new(info),
        jobs: vec![],
        existing: 0,
        controls: 0,
        enabled: 0,
        presets: m.settings.presets.len(),
        bookmarks: m.settings.bookmarks.len(),
        queued_size: 0,
        disk: 0,
        local: 0,
    };
    let mut used = BTreeSet::new();
    for (i, member) in m.members.iter().enumerate() {
        let mut entry = ReviewEntry {
            title: crate::polish::card_title(&member.title),
            agent: member.agent.clone(),
            bytes: member.bytes,
            enabled: member.enabled,
            keys: member.shortcuts.len(),
            kind: "Skipped",
        };
        match resolve(member, paths, &sources, &reserved) {
            Err(e) => {
                result
                    .batch
                    .failures
                    .insert(i, format!("{} · {e}", member.title));
                result.entries.push(entry);
                continue;
            }
            Ok(Some(p)) => {
                if !used.insert(collection::key(p)) {
                    result
                        .batch
                        .failures
                        .insert(i, format!("{} · Duplicate match", member.title));
                    result.entries.push(entry);
                    continue;
                }
                entry.kind = "Installed";
                result.existing += 1;
            }
            Ok(None) => {
                let file = if let Some(reference) = &member.download {
                    let Some(remote) = member
                        .source
                        .as_ref()
                        .and_then(|s| exact(catalog, s))
                        .filter(|f| {
                            f.id == reference.id
                                && f.checksum.eq_ignore_ascii_case(&reference.checksum)
                                && f.size == reference.size
                        })
                    else {
                        result.batch.failures.insert(
                            i,
                            format!("{} · Exact file unavailable on GameBanana", member.title),
                        );
                        result.entries.push(entry);
                        continue;
                    };
                    entry.kind = "GameBanana";
                    if archives.insert(archive_key(remote)) {
                        result.queued_size += remote.size;
                    }
                    remote.clone()
                } else {
                    entry.kind = "Included";
                    result.local += 1;
                    FileChoice {
                        id: 0,
                        name: "From backup".to_owned(),
                        size: member.bytes,
                        added: 0,
                        checksum: String::new(),
                    }
                };
                result.disk += member.bytes;
                result.jobs.push(Job {
                    restore: Some(i),
                    retried: false,
                    skipped: String::new(),
                    texture_base: None,
                    agent: member.agent.clone(),
                    file,
                    replace: None,
                    listing: Listing {
                        older: false,
                        id: member.source.as_ref().map_or(0, |s| s.listing),
                        name: member.title.clone(),
                        by: String::new(),
                        likes: 0,
                        updated: 0,
                        image: String::new(),
                        preview: String::new(),
                        download_size: None,
                        archives: vec![],
                        sensitive: None,
                    },
                });
            }
        }
        result.entries.push(entry);
        result.controls += member.shortcuts.len();
        result.enabled += usize::from(member.enabled);
    }
    Ok(result)
}

fn copy_data(
    zip: &mut Reader,
    key: &str,
    data: &Data,
    out: &mut impl Write,
    buf: &mut [u8],
    mut on: impl FnMut(u64) -> Result<()>,
) -> Result<()> {
    let mut entry = zip.by_name(key)?;
    ensure!(
        entry.size() == data.size && !entry.is_symlink() && entry.is_file(),
        "Invalid entry · {}",
        data.path
    );
    let mut digest = Sha256::new();
    let mut count = 0u64;
    loop {
        let n = entry.read(buf)?;
        if n == 0 {
            break;
        }
        count += n as u64;
        ensure!(count <= data.size, "Unexpected backup size");
        digest.update(&buf[..n]);
        out.write_all(&buf[..n])?;
        on(n as u64)?;
    }
    ensure!(
        count == data.size && format!("{:x}", digest.finalize()) == data.sha256,
        "Damaged backup · {}",
        data.path
    );
    Ok(())
}
fn content_path(base: &Path, rel: &str, create: bool) -> Result<PathBuf> {
    ensure!(
        valid_file(rel) && collection::real(base),
        "Invalid mod location"
    );
    let mut out = base.to_owned();
    let mut components = rel.split('/').peekable();
    while let Some(name) = components.next() {
        out.push(name);
        if components.peek().is_some() {
            if create && !out.try_exists()? {
                fs::create_dir(&out)?;
            }
            ensure!(collection::real(&out), "Linked or missing folder");
        }
    }
    if out.try_exists()? {
        regular(&out)?;
    }
    Ok(out)
}

fn file_hash(
    path: &Path,
    buf: &mut [u8],
    mut progress: impl FnMut(u64) -> Result<()>,
) -> Result<String> {
    let mut f = File::open(path)?;
    let mut hash = Sha256::new();
    loop {
        let n = f.read(buf)?;
        if n == 0 {
            break;
        }
        progress(n as u64)?;
        hash.update(&buf[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

// Extract to a private, separate directory. Match stock assets by content,
// regardless of archive wrappers, old folder names or duplicate basenames.
// Only the files present in the exported library are staged for installation.
fn recover_assets(
    stock: &Path,
    payload: &Path,
    member: &Member,
    token: &store::Transfer,
) -> Result<()> {
    let sizes = member
        .assets
        .iter()
        .map(|a| a.size)
        .collect::<BTreeSet<_>>();
    let mut needed = BTreeMap::<(u64, String), Vec<&str>>::new();
    for a in &member.assets {
        needed
            .entry((a.size, a.sha256.clone()))
            .or_default()
            .push(a.path.as_str());
    }
    let mut buf = vec![0; 524288];
    for entry in WalkDir::new(stock).follow_links(false) {
        token.check()?;
        let e = entry?;
        if !e.file_type().is_file() {
            continue;
        }
        let size = regular(e.path())?.len();
        if !sizes.contains(&size) {
            continue;
        }
        let digest = file_hash(e.path(), &mut buf, |_| token.check())?;
        let Some(mut targets) = needed.remove(&(size, digest)) else {
            continue;
        };
        while let Some(rel) = targets.pop() {
            token.check()?;
            let dest = content_path(payload, rel, true)?;
            ensure!(!dest.try_exists()?, "Conflicting asset path");
            if targets.is_empty() {
                fs::rename(e.path(), dest)?;
            } else {
                fs::copy(e.path(), dest)?;
            }
        }
        if needed.is_empty() {
            break;
        }
    }
    if let Some(rel) = needed.values().flatten().next() {
        anyhow::bail!("Original archive differs at {rel}. Use an offline backup for this copy");
    }
    Ok(())
}

// A crash after the directory rename but before the next queue snapshot
// must not reinstall or mark this item failed. Only acknowledge the exact
// disabled folder and check every bundled file before accepting it.
fn completed_copy(dir: &Path, member: &Member, token: &store::Transfer) -> Result<()> {
    ensure!(
        collection::real(dir) && source_of(dir) == member.source,
        "An unrelated folder already exists"
    );
    let mut buf = vec![0; 524288];
    for expected in member.files.iter().chain(&member.assets) {
        token.check()?;
        let path = content_path(dir, &expected.path, false)?;
        ensure!(
            regular(&path)?.len() == expected.size
                && file_hash(&path, &mut buf, |_| token.check())? == expected.sha256,
            "Installed copy changed"
        );
    }
    Ok(())
}
pub(super) fn restore_member(
    base: &Path,
    batch: &Batch,
    job: &Job,
    tx: &Sender<Msg>,
    token: &store::Transfer,
) -> Result<u64> {
    token.check()?;
    let (info, mut zip) = read_package(&batch.path, Some(&batch.digest))?;
    let ix = job.restore.context("Invalid restore job")?;
    let member = info.manifest.members.get(ix).context("Unknown mod")?;
    ensure!(
        job.agent == member.agent && job.replace.is_none(),
        "Invalid restore location"
    );
    ensure!(collection::real(base), "ZZMI Mods folder unavailable");
    let agent = base.join(&member.agent);
    if !agent.try_exists()? {
        fs::create_dir(&agent)?;
    }
    ensure!(collection::real(&agent), "Invalid mod group");
    let disabled = agent.join(format!("DISABLED_{}", member.folder));
    ensure!(
        !agent.join(&member.folder).try_exists()?,
        "Active copy found · Review imported settings"
    );
    if disabled.try_exists()? {
        tx.send(Msg::Status("Checking a previously installed copy…".into()))?;
        completed_copy(&disabled, member, token)
            .context("Existing folder differs from the backup")?;
        token.commit()?;
        return Ok(job.file.id);
    }
    let temp = tempfile::Builder::new()
        .prefix("modstation-import-")
        .tempdir_in(base.parent().context("Mods parent missing")?)?;
    let payload = temp.path().join("content");
    fs::create_dir(&payload)?;
    if let Some(remote) = &member.download {
        ensure!(
            job.file.id == remote.id
                && remote.size == job.file.size
                && remote.checksum.eq_ignore_ascii_case(&job.file.checksum)
                && member
                    .source
                    .as_ref()
                    .is_some_and(|s| s.listing == job.listing.id),
            "GameBanana file changed"
        );
        let archive = download::cached(&temp.path().join("archive"), &job.file, tx, token)?;
        tx.send(Msg::Status("Unpacking downloaded mod…".into()))?;
        let stock = temp.path().join("original");
        fs::create_dir(&stock)?;
        store::extract(
            &archive,
            &stock,
            job.file.name.to_lowercase().ends_with(".zip"),
            token,
        )?;
        tx.send(Msg::Status("Restoring saved folder layout…".into()))?;
        recover_assets(&stock, &payload, member, token)?;
    }
    let mut buf = vec![0u8; 512 * 1024];
    let mut total = 0u64;
    let mut last = std::time::Instant::now();
    let start = last;
    for (j, data) in member.files.iter().enumerate() {
        token.check()?;
        let path = content_path(&payload, &data.path, true)?;
        let mut file = File::create_new(&path)?;
        copy_data(
            &mut zip,
            &archive_name(ix, j),
            data,
            &mut file,
            &mut buf,
            |n| {
                token.check()?;
                total += n;
                if last.elapsed().as_millis() > 160 && member.download.is_none() {
                    last = std::time::Instant::now();
                    tx.send(Msg::Progress(
                        total,
                        member.bytes,
                        total as f64 / start.elapsed().as_secs_f64().max(0.01),
                    ))?;
                }
                Ok(())
            },
        )?;
    }
    ensure!(
        source_of(&payload) == member.source,
        "Mod metadata does not match the saved configuration"
    );
    ensure!(
        collection::real(&agent)
            && !disabled.try_exists()?
            && !agent.join(&member.folder).try_exists()?,
        "Target changed · Skipping"
    );
    token.commit()?;
    fs::rename(&payload, &disabled).context("Could not install this copy")?;
    Ok(job.file.id)
}
