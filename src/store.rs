use crate::library::*;
use anyhow::{Context, Result, bail, ensure};
use reqwest::{blocking::Client, redirect::Policy};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{OnceLock, mpsc::Sender},
    time::Duration,
};
use walkdir::WalkDir;
const API: &str = "https://gamebanana.com/apiv11/Mod";
const LIMIT: u64 = 2_000_000_000;
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};
#[derive(Clone, Default)]
pub struct Transfer(Arc<AtomicU8>, Arc<std::sync::Mutex<Skipped>>);

#[derive(Default)]
struct Skipped {
    total: usize,
    examples: Vec<String>,
}
impl Transfer {
    fn skip(&self, path: &str) {
        let mut s = self.1.lock().unwrap();
        s.total += 1;
        if s.examples.len() < 3 {
            let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
            s.examples.push(name.chars().take(96).collect());
        }
    }
    pub(crate) fn warning(&self) -> String {
        let s = self.1.lock().unwrap();
        match s.total {
            0 => String::new(),
            1 => format!("Skipped 1 file · {}", s.examples[0]),
            n => format!("Skipped {n} files · {}", s.examples.join(", ")),
        }
    }
}
impl Transfer {
    pub fn cancel(&self) -> bool {
        self.0
            .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }
    pub fn pause(&self) -> bool {
        self.0
            .compare_exchange(0, 3, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }
    pub fn paused(&self) -> bool {
        self.0.load(Ordering::Acquire) == 3
    }
    pub fn cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire) == 1
    }
    pub(crate) fn check(&self) -> Result<()> {
        ensure!(!self.cancelled(), "Download cancelled");
        ensure!(!self.paused(), "Download paused");
        Ok(())
    }
    pub(crate) fn commit(&self) -> Result<()> {
        ensure!(
            self.0
                .compare_exchange(0, 2, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok(),
            "Download cancelled"
        );
        Ok(())
    }
}
pub(crate) fn trusted_download(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url
            .host_str()
            .is_some_and(|s| s == "gamebanana.com" || s.ends_with(".gamebanana.com"))
}

pub(crate) fn redirects() -> Policy {
    Policy::custom(|a| {
        if a.previous().len() < 8 && trusted_download(a.url()) {
            a.follow()
        } else {
            a.stop()
        }
    })
}
pub(crate) const USER_AGENT: &str = concat!(
    "ModStation/",
    env!("CARGO_PKG_VERSION"),
    " (ZZMI desktop manager)"
);
pub fn client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(12))
            .timeout(Duration::from_secs(25))
            .redirect(redirects())
            .build()
            .unwrap()
    })
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Listing {
    #[serde(default)]
    pub sensitive: Option<bool>,
    #[serde(default)]
    pub archives: Vec<u64>,
    pub updated: u64,
    pub download_size: Option<(u64, bool)>,
    pub older: bool,
    pub id: u64,
    pub name: String,
    pub by: String,
    pub image: String,
    pub preview: String,
    pub likes: u64,
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct FileChoice {
    pub id: u64,
    pub name: String,
    pub size: u64,
    pub added: u64,
    pub checksum: String,
}
pub enum Msg {
    Results(Vec<Listing>, bool, usize),
    Ranked(Box<crate::discover::Page>),
    Creator(u64, Option<u64>),
    Images,
    Profile(
        u64,
        Vec<FileChoice>,
        Vec<Photo>,
        u64,
        crate::description::Description,
    ),
    Progress(u64, u64, f64),
    Retrying,
    Delayed(String),
    Status(String),
    Done,
    Error(String),
}
fn array<'a>(v: &'a Value, k: &str) -> Result<&'a Vec<Value>> {
    v[k].as_array().context("Unexpected GameBanana response")
}
fn string(v: &Value) -> String {
    v.as_str().unwrap_or("").into()
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Rating {
    Hide,
    All,
    Only,
}
impl Rating {
    pub fn load() -> Self {
        match fs::read_to_string(home().join("store-rating")).as_deref() {
            Ok("hide") => Self::Hide,
            Ok("only") => Self::Only,
            _ => Self::All,
        }
    }
    pub fn save(self) -> Result<()> {
        fs::create_dir_all(home())?;
        let key = match self {
            Self::Hide => "hide",
            Self::All => "all",
            Self::Only => "only",
        };
        atomic(&home().join("store-rating"), key.as_bytes())
    }
    pub fn matches_flag(self, sensitive: Option<bool>) -> bool {
        match self {
            Self::All => true,
            Self::Only => sensitive == Some(true),
            Self::Hide => sensitive == Some(false),
        }
    }
    fn matches(self, record: &Value) -> bool {
        self.matches_flag(Self::sensitive(record))
    }
    fn sensitive(record: &Value) -> Option<bool> {
        match record["_sInitialVisibility"].as_str() {
            Some("warn" | "hide") => Some(true),
            Some("show") => Some(false),
            _ => record["_bHasContentRatings"].as_bool(),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StoreSort {
    Newest,
    Updated,
    Viewed,
    Downloads,
    Liked,
}

impl StoreSort {
    pub const OPTIONS: [Self; 5] = [
        Self::Newest,
        Self::Updated,
        Self::Viewed,
        Self::Downloads,
        Self::Liked,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Newest => "Newest",
            Self::Updated => "Recently updated",
            Self::Viewed => "Most viewed",
            Self::Downloads => "Most downloads",
            Self::Liked => "Most liked",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Newest => "Generic_Newest",
            Self::Updated => "Generic_LatestUpdated",
            Self::Viewed => "Generic_MostViewed",
            Self::Downloads => "Generic_MostDownloaded",
            Self::Liked => "Generic_MostLiked",
        }
    }
}

#[cfg(test)]
pub fn browse(
    cat: u64,
    q: &str,
    page: usize,
    sort: StoreSort,
    rating: Rating,
) -> Result<(Vec<Listing>, bool)> {
    let (rows, more, _) = listings(cat, None, q, page, sort, rating)?;
    Ok((rows, more))
}

pub fn listings(
    cat: u64,
    creator: Option<u64>,
    q: &str,
    page: usize,
    sort: StoreSort,
    rating: Rating,
) -> Result<(Vec<Listing>, bool, Option<u64>)> {
    let count = if rating == Rating::All { 12 } else { 30 };
    let v=index(cat,creator,q,page,sort,count)?;
    let records=array(&v,"_aRecords")?;
    let rows = records.iter().filter(|x|rating.matches(x))
        .filter_map(listing)
        .collect();
    Ok((
        rows,
        v["_aMetadata"]["_nRecordCount"].as_u64().unwrap_or(0) > page as u64 * count,
        v["_aMetadata"]["_nRecordCount"].as_u64(),
    ))
}

pub(crate) fn index(cat:u64,creator:Option<u64>,q:&str,page:usize,sort:StoreSort,count:u64)->Result<Value>{
    let mut params = vec![
        ("_nPage", page.to_string()),
        ("_nPerpage", count.to_string()),
        ("_sSort", sort.key().into()),
        ("_aFilters[Generic_Game]", "19567".into()),
    ];
    if let Some(id) = creator {
        ensure!(id > 0, "Invalid creator account");
        params.push(("_aFilters[Generic_Submitter]", id.to_string()))
    } else if cat > 0 {
        params.push(("_aFilters[Generic_Category]", cat.to_string()))
    }
    if !q.trim().is_empty() {
        params.push(("_aFilters[Generic_Name]", format!("contains,{}", q.trim())))
    }
    let v: Value = client()
        .get(format!("{API}/Index"))
        .query(&params)
        .timeout(Duration::from_secs(30))
        .send()?
        .error_for_status()?
        .json()?;
    let records = array(&v, "_aRecords")?;
    if let Some(id) = creator {
        ensure!(records.iter().all(|r| submitter(r) == Some(id)),
            "GameBanana returned a different creator");
    }
    Ok(v)
}
pub(crate) fn listing(x:&Value)->Option<Listing>{
            let img = &x["_aPreviewMedia"]["_aImages"][0];
            let image = if img["_sFile220"].is_null() && img["_sFile530"].is_null() {
                String::new()
            } else {
                format!(
                    "{}/{}",
                    string(&img["_sBaseUrl"]),
                    string(if img["_sFile220"].is_null() {
                        &img["_sFile530"]
                    } else {
                        &img["_sFile220"]
                    })
                )
            };
            let updated = ["_tsDateUpdated", "_tsDateModified", "_tsDateAdded"]
                .iter()
                .filter_map(|k| x[*k].as_u64())
                .max()
                .unwrap_or(0);
            Some(Listing {
                sensitive: Rating::sensitive(x),
                archives: vec![],
                updated,
                download_size: None,
                older: crate::repair::older(updated),
                id: x["_idRow"].as_u64()?,
                name: string(&x["_sName"]),
                by: string(&x["_aSubmitter"]["_sName"]),
                preview: if image.is_empty() || img["_sFile530"].is_null() {
                    image.clone()
                } else {
                    format!(
                        "{}/{}",
                        string(&img["_sBaseUrl"]),
                        string(&img["_sFile530"])
                    )
                },
                image,
                likes: x["_nLikeCount"].as_u64().unwrap_or(0),
            })
}
pub(crate) fn submitter(record: &Value) -> Option<u64> {
    record["_aSubmitter"]["_idRow"].as_u64().filter(|&id| id > 0)
}
pub fn thumb(id: u64) -> PathBuf {
    home().join(format!("Pictures/{id}.jpg"))
}
pub fn wide_thumb(id: u64) -> PathBuf {
    home().join(format!("Pictures/{id}-wide.jpg"))
}
pub fn card_cover(id: u64) -> PathBuf {
    let wide = wide_thumb(id);
    if wide.is_file() { wide } else { thumb(id) }
}
pub fn picture(url: &str, dest: &Path) -> Result<()> {
    if dest.exists() || !url.starts_with("https://images.gamebanana.com/") {
        return Ok(());
    }
    let mut data = vec![];
    client()
        .get(url)
        .timeout(Duration::from_secs(8))
        .send()?
        .error_for_status()?
        .take(2_000_001)
        .read_to_end(&mut data)?;
    ensure!(data.len() < 2_000_001 && data.len() > 32, "Invalid picture");
    // A CDN error page can still return HTTP 200. Don't cache it as an
    // image or prevent the caller from falling back to the small cover.
    let (w, h) = image::ImageReader::new(std::io::Cursor::new(&data))
        .with_guessed_format()?
        .into_dimensions()?;
    ensure!(
        (1..=16_000_000).contains(&(w as u64 * h as u64)),
        "Invalid preview size"
    );
    fs::create_dir_all(dest.parent().unwrap())?;
    atomic(dest, &data)
}
#[derive(Clone, Debug)]
pub struct Photo {
    pub original: String,
    pub small: String,
    pub caption: String,
    pub path: PathBuf,
    pub thumbnail: PathBuf,
}
pub fn gallery(v: &Value, id: u64) -> Vec<Photo> {
    let mut photos = vec![];
    if let Some(images) = v["_aPreviewMedia"]["_aImages"].as_array() {
        for entry in images {
            let base = string(&entry["_sBaseUrl"]);
            let name = string(&entry["_sFile"]);
            if !base.starts_with("https://images.gamebanana.com/")
                || name.is_empty()
                || !name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c))
                || name.starts_with('.')
            {
                continue;
            }
            let original = format!("{base}/{name}");
            let small = ["_sFile220", "_sFile100", "_sFile530"]
                .iter()
                .find_map(|k| entry[*k].as_str().filter(|s| !s.is_empty()))
                .map(|t| format!("{base}/{t}"))
                .unwrap_or_else(|| original.clone());
            let dir = home().join(format!("Pictures/Gallery/{id}"));
            photos.push(Photo {
                original,
                small,
                caption: string(&entry["_sCaption"]),
                path: dir.join(&name),
                thumbnail: dir.join(format!("tn-{name}")),
            });
        }
    }
    photos
}
pub fn original(photo: &Photo) -> Result<()> {
    if photo.path.exists() {
        return Ok(());
    }
    let mut data = vec![];
    client()
        .get(&photo.original)
        .timeout(Duration::from_secs(40))
        .send()?
        .error_for_status()?
        .take(48_000_001)
        .read_to_end(&mut data)?;
    ensure!(data.len() < 48_000_001, "Image too large");
    let (w, h) = image::ImageReader::new(std::io::Cursor::new(&data))
        .with_guessed_format()?
        .into_dimensions()?;
    ensure!(w as u64 * h as u64 <= 64000000, "Image too large");
    fs::create_dir_all(photo.path.parent().unwrap())?;
    atomic(&photo.path, &data)
}
#[cfg(test)]
pub fn files(id: u64) -> Result<Vec<FileChoice>> {
    Ok(profile(id)?.0)
}
pub(crate) fn archive_choices(v: &Value) -> Vec<FileChoice> {
    v["_aFiles"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|x| x["_bIsArchived"] != true && x["_bContainsExe"] != true)
        .filter_map(|x| {
            let name = string(&x["_sFile"]);
            let ext = name.rsplit('.').next()?.to_ascii_lowercase();
            if !matches!(ext.as_str(), "zip" | "7z" | "rar") {
                return None;
            }
            let id = x["_idRow"].as_u64()?;
            let size = x["_nFilesize"].as_u64()?;
            if id == 0 || !(1..=LIMIT).contains(&size) {
                return None;
            }
            Some(FileChoice {
                id,
                name,
                size,
                checksum: string(&x["_sMd5Checksum"]),
                added: x["_tsDateAdded"].as_u64().unwrap_or(0),
            })
        })
        .collect()
}

pub(crate) type Catalog = std::collections::BTreeMap<u64, Vec<FileChoice>>;
/// Use the same response for size hints and variant-level visibility. Avoid
/// warming the cache from negative or truncated responses. Network errors
/// should leave a listing visible, never hide it.
fn archive_cache()
-> &'static std::sync::Mutex<std::collections::BTreeMap<u64, (std::time::Instant, Vec<FileChoice>)>>
{
    use std::{collections::BTreeMap, sync::Mutex, time::Instant};
    static CACHE: OnceLock<Mutex<BTreeMap<u64, (Instant, Vec<FileChoice>)>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}
pub(crate) fn file_index(ids: &[u64]) -> Catalog {
    use std::time::Instant;
    let cache = archive_cache();
    let mut out = Catalog::new();
    let mut missing = Vec::new();
    {
        let c = cache.lock().unwrap_or_else(|e| e.into_inner());
        for &id in ids {
            if let Some((_, files)) = c
                .get(&id)
                .filter(|(t, _)| t.elapsed() < Duration::from_secs(120))
            {
                out.insert(id, files.clone());
            } else if id > 0 {
                missing.push(id);
            }
        }
    }
    missing.sort_unstable();
    missing.dedup();
    for batch in missing.chunks(10) {
        let Ok(rows) = fetch_files(batch) else {
            continue;
        };
        let mut c = cache.lock().unwrap_or_else(|e| e.into_inner());
        if c.len() > 512 {
            c.retain(|_, (t, _)| t.elapsed() < Duration::from_secs(120));
        }
        for (id, files) in rows {
            c.insert(id, (Instant::now(), files.clone()));
            out.insert(id, files);
        }
    }
    out
}

pub(crate) fn fetch_files(ids: &[u64]) -> Result<Catalog> {
    let rows: Vec<Value> = client()
        .get(format!("{API}/Multi"))
        .query(&[
            (
                "_csvRowIds",
                ids.iter()
                    .map(u64::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
                    .as_str(),
            ),
            ("_csvProperties", "_idRow,_aFiles,_aGame"),
        ])
        .timeout(Duration::from_secs(12))
        .send()?
        .error_for_status()?
        .json()?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            let id = row["_idRow"].as_u64()?;
            (ids.contains(&id) && row["_aGame"]["_idRow"] == 19567 && row["_aFiles"].is_array())
                .then(|| (id, archive_choices(row)))
        })
        .collect())
}
impl Listing {
    pub fn set_files(&mut self, files: &[FileChoice]) {
        self.archives = files.iter().map(|f| f.id).collect();
        self.download_size = files
            .iter()
            .map(|f| f.size)
            .filter(|n| *n > 0)
            .min()
            .map(|n| (n, files.iter().any(|f| f.size > n)));
    }
    pub fn fully_installed(&self, installed: &crate::install_status::Installed) -> bool {
        !self.archives.is_empty()
            && self
                .archives
                .iter()
                .all(|&id| installed.destination(self.id, id, "").is_some())
    }
}
#[cfg(test)]
pub fn card_sizes(ids: &[u64]) -> Result<Vec<(u64, u64, bool)>> {
    Ok(file_index(ids)
        .into_iter()
        .filter_map(|(id, files)| {
            let min = files.iter().map(|f| f.size).min()?;
            Some((id, min, files.iter().any(|f| f.size > min)))
        })
        .collect())
}
pub(crate) fn profile_data(id: u64) -> Result<Value> {
    let v: Value = client()
        .get(format!("{API}/{id}/ProfilePage"))
        .timeout(Duration::from_secs(25))
        .send()?
        .error_for_status()?
        .json()?;
    ensure!(
        v["_aGame"]["_idRow"] == 19567,
        "Only ZZZ mods are supported"
    );
    Ok(v)
}
pub fn profile(
    id: u64,
) -> Result<(
    Vec<FileChoice>,
    Vec<Photo>,
    u64,
    crate::description::Description,
)> {
    let v = profile_data(id)?;
    let files = archive_choices(&v);
    if !files.is_empty() {
        let mut table = archive_cache().lock().unwrap_or_else(|e| e.into_inner());
        if table.len() > 512 {
            table.retain(|_, (t, _)| t.elapsed() < Duration::from_secs(120));
        }
        table.insert(id, (std::time::Instant::now(), files.clone()));
    }
    Ok((
        files,
        gallery(&v, id),
        v["_aCategory"]["_idRow"].as_u64().unwrap_or(0),
        crate::description::Description::from_profile(id, &v),
    ))
}
// An unsafe path is an error. A safe path with an unrelated file type is just omitted.
fn admit(path: &str) -> Result<bool> {
    let path = path.strip_suffix(['/', '\\']).unwrap_or(path);
    ensure!(
        path.len() <= 2048 && path.split(['/', '\\']).count() <= 48
            && path.split(['/', '\\']).all(|p| crate::queue::safe_component(p.strip_prefix('.').unwrap_or(p)))
            && !path.chars().any(|c| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')),
        "Unsafe archive path"
    );
    ensure!(!path.to_ascii_lowercase().contains(".modmanager.json"), "Package includes manager settings");
    let ext = Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or_default();
    Ok(matches!(ext.to_ascii_lowercase().as_str(),
        "ini" | "ib" | "vb" | "buf" | "dds" | "hlsl" | "hlsli" | "fx" | "fxh" | "cso"
        | "bin" | "dat" | "fmt" | "json" | "txt" | "md" | "cfg" | "csv"
        | "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "tga" | "tif" | "tiff"
        | "wav" | "ogg" | "mp3" | "mp4" | "webm"
    ))
}

// Check for a renamed Windows program. Raw mesh data can coincidentally start with MZ.
fn disguised(path: &Path) -> Result<bool> {
    use std::io::{Seek, SeekFrom};
    let mut file = fs::File::open(path)?;
    let mut bytes = [0; 64];
    let len = file.read(&mut bytes)?;
    let data = &bytes[..len];
    if data.starts_with(b"\x7fELF") || data.starts_with(b"PK\x03\x04")
        || data.starts_with(b"7z\xbc\xaf\x27\x1c") || data.starts_with(b"Rar!\x1a\x07")
        || data.starts_with(b"\x4c\0\0\0\x01\x14\x02\0")
        || data.starts_with(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1")
    {
        return Ok(true);
    }
    if data.starts_with(b"MZ") && len == 64 {
        let offset = u32::from_le_bytes(bytes[60..64].try_into()?) as u64;
        if offset >= 64 && offset + 4 <= file.metadata()?.len() {
            file.seek(SeekFrom::Start(offset))?;
            let mut sig = [0; 4];
            file.read_exact(&mut sig)?;
            return Ok(sig == *b"PE\0\0" || matches!(&sig[..2], b"NE"| b"LE"| b"LX"));
        }
    }
    Ok(false)
}

#[path = "texture_packs.rs"]
pub(crate) mod textures;
#[path = "pack_dependencies.rs"]
mod dependencies;

// Restore and repair need a complete mod. Interactive installs can also
// compose a texture-only pack with a base explicitly selected by the user.
pub(crate) fn extract(
    archive: &Path,
    dest: &Path,
    zip_format: bool,
    token: &Transfer,
) -> Result<()> {
    ensure!(unpack(archive, dest, zip_format, token)?.is_none(), textures::CHOOSE);
    Ok(())
}
pub(crate) fn unpack(
    archive: &Path,
    dest: &Path,
    zip_format: bool,
    token: &Transfer,
) -> Result<Option<textures::Pack>> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    // Keep the listed archive read-only until extraction has completed.
    let _archive = fs::OpenOptions::new().read(true).share_mode(1).open(archive)?;
    ensure!(fs::read_dir(dest)?.next().is_none(), "Expected an empty staging directory");
    let mut budget = LIMIT * 2;
    // Some authors rename an archive without changing its container.
    let mut header = [0; 8];
    let len = fs::File::open(archive)?.read(&mut header)?;
    let bytes = &header[..len];
    let zip_format = if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        true
    } else if bytes.starts_with(b"Rar!\x1a\x07") || bytes.starts_with(b"7z\xbc\xaf\x27\x1c") {
        false
    } else {
        zip_format
    };
    if zip_format {
        let mut zip = zip::ZipArchive::new(fs::File::open(archive)?)?;
        ensure!(zip.len() < 25000, "Too many files");
        for i in 0..zip.len() {
            token.check()?;
            let mut f = zip.by_index(i)?;
            // Some ZIP writers include the current directory as a root entry
            // and prefix every member with "./". Validate the remaining name
            // before joining, so absolute paths and parent hops still fail.
            let mut name = f.name();
            while let Some(rest) = name.strip_prefix("./").or_else(|| name.strip_prefix(".\\")) {
                name = rest;
            }
            if name.is_empty() && f.is_dir() && !f.is_symlink() && f.size() == 0 {
                continue;
            }
            let keep = admit(name)?;
            ensure!(
                !f.is_symlink() && f.size() <= budget,
                "Invalid entry or size"
            );
            f.enclosed_name().context("Invalid path")?;
            let path = dest.join(name);
            if f.is_dir() {
                fs::create_dir_all(path)?;
                continue;
            }
            if !keep {
                token.skip(f.name());
                continue;
            }
            fs::create_dir_all(path.parent().unwrap())?;
            let mut out = fs::File::create_new(path)?;
            let mut n = 0u64;
            let mut buf = [0; 65536];
            loop {
                token.check()?;
                let read = f.read(&mut buf)?;
                if read == 0 {
                    break;
                }
                n += read as u64;
                ensure!(n <= budget, "Archive too large");
                out.write_all(&buf[..read])?
            }
            ensure!(n == f.size() && n <= budget, "Archive size mismatch");
            budget -= n;
        }
    } else {
        let seven = crate::setup::extractor()
            .context("Archive tools missing. Reinstall Mod Station to open RAR or 7z files.")?;
        let invoke = |args: &[&str], list: Option<&Path>| -> Result<_> {
            token.check()?;
            let log = tempfile::tempfile()?;
            let mut cmd = Command::new(&seven);
            cmd.creation_flags(0x08000000).args(args).arg(archive);
            if let Some(list) = list {
                cmd.arg(format!("@{}", list.display()));
            }
            let mut proc = cmd.current_dir(dest)
                .stdout(log.try_clone()?)
                .stderr(std::process::Stdio::null())
                .stdin(std::process::Stdio::null())
                .spawn()
                .context("Could not start 7-Zip. Reinstall Mod Station to restore archive support.")?;
            let start = std::time::Instant::now();
            loop {
                if let Some(status) = proc.try_wait()? {
                    ensure!(status.success(), "7-Zip could not read this archive");
                    break;
                }
                if token.check().is_err() || start.elapsed() > Duration::from_secs(180) {
                    let _ = proc.kill();
                    let _ = proc.wait();
                    token.check()?;
                    bail!("7-Zip timed out")
                }
                std::thread::sleep(Duration::from_millis(40))
            }
            use std::io::Seek;
            let mut log = log;
            log.rewind()?;
            let mut bytes = Vec::new();
            log.take(32000001).read_to_end(&mut bytes)?;
            ensure!(bytes.len() <= 32000000, "Archive listing too large");
            Ok(String::from_utf8_lossy(&bytes).to_string())
        };
        let list = invoke(&["l", "-slt", "-ba", "-sccUTF-8", "-p-"], None)?;
        ensure!(list.matches("Path = ").count() < 25000, "Too many files");
        let mut names = tempfile::NamedTempFile::new_in(dest.parent().context("No staging area")?)?;
        let mut allowed = std::collections::BTreeSet::new();
        // An explicitly selected directory also selects all its descendants in 7-Zip.
        // List individual files only, with wildcard expansion disabled.
        for record in list.replace("\r\n", "\n").split("\n\n").filter(|r|!r.trim().is_empty()) {
            token.check()?;
            let mut paths = record.lines().filter_map(|l| l.strip_prefix("Path = "));
            let path = paths.next().context("Missing archive path")?;
            ensure!(paths.next().is_none(), "Ambiguous archive path");
            let keep = admit(path)?;
            if record.lines().any(|l| l == "Folder = +" || l.starts_with("Attributes = D")) {
                continue;
            }
            if keep {
                ensure!(allowed.insert(path.replace('\\', "/").to_lowercase()), "Duplicate archive path");
                writeln!(names, "{path}")?;
            } else {
                token.skip(path);
            }
        }
        for l in list.lines() {
            if let Some(n) = l.strip_prefix("Size = ") {
                budget = budget
                    .checked_sub(n.parse()?)
                    .context("Archive too large")?
            }
            ensure!(
                ![
                    "Symbolic Link = ",
                    "Hard Link = ",
                    "Copy Link = ",
                    "Reparse = "
                ]
                .iter()
                .any(|prefix| l
                    .strip_prefix(prefix)
                    .is_some_and(|target| !target.trim().is_empty()))
                    && l != "Alternate Stream = +"
                    && !l.contains(" lrwx"),
                "Links are unsupported"
            );
        }
        ensure!(!allowed.is_empty(), "No supported mod files · {}", token.warning());
        names.flush()?;
        // 7-Zip requires the list file's write handle to be closed first.
        let names = names.into_temp_path();
        let _guard = fs::OpenOptions::new().read(true).share_mode(1).open(&names)?;
        invoke(&["x", "-aos", "-p-", "-y", "-snl-", "-snh-", "-sns-", "-spd", "-scsUTF-8"], Some(&names))?;
        for entry in WalkDir::new(dest) {
            let entry = entry?;
            if entry.file_type().is_file() {
                let key = entry.path().strip_prefix(dest)?.to_string_lossy().replace('\\', "/").to_lowercase();
                ensure!(allowed.remove(&key), "Unexpected file in extraction output");
            }
        }
        ensure!(allowed.is_empty(), "Incomplete archive extraction");
    }
    let mut ini = false;
    for e in WalkDir::new(dest) {
        token.check()?;
        let e = e?;
        ensure!(fs::symlink_metadata(e.path())?.file_attributes() & 0x400 == 0, "Unexpected link");
        if !e.file_type().is_file() {
            continue;
        }
        let rel = e.path().strip_prefix(dest)?.to_string_lossy();
        if !admit(&rel)? || disguised(e.path())? {
            token.skip(&rel);
            // dest is a new, empty temporary directory outside the live library.
            fs::remove_file(e.path())?;
            continue;
        }
        if rel.to_ascii_lowercase().ends_with(".ini")
            && !rel
                .split(['/', '\\'])
                .any(|s| s.to_ascii_lowercase().starts_with("disabled"))
        {
            ini = true
        }
    }
    if ini { Ok(None) } else { textures::classify(dest, token).map(Some) }
}
pub(crate) async fn interruptible<F: std::future::Future<Output = Result<()>>>(
    token: &Transfer,
    job: F,
) -> Result<()> {
    let mut job = std::pin::pin!(job);
    loop {
        token.check()?;
        if let Ok(result) = tokio::time::timeout(Duration::from_millis(80), &mut job).await {
            return result;
        }
    }
}
#[cfg(test)]
pub fn install(
    agent: &str,
    item: &Listing,
    file: &FileChoice,
    tx: &Sender<Msg>,
    token: &Transfer,
) -> Result<u64> {
    install_or_update(agent, item, file, tx, token, None, None)
}
pub fn install_or_update(
    agent: &str,
    item: &Listing,
    file: &FileChoice,
    tx: &Sender<Msg>,
    token: &Transfer,
    replace: Option<&crate::updates::Source>,
    texture_base: Option<&str>,
) -> Result<u64> {
    ensure!(
        (1..=LIMIT).contains(&file.size),
        "File is empty or over 2 GB"
    );
    ensure!(crate::queue::safe_component(agent), "Invalid destination");
    let dir = root().join(agent);
    ensure!(
        !dir.exists() || crate::collection::real(&dir),
        "Invalid destination folder"
    );
    ensure!(root().is_dir(), "ZZMI Mods folder unavailable");
    ensure!(
        !crate::updates::file_exists(agent, file.id),
        "Already installed"
    );
    let staging = tempfile::Builder::new()
        .prefix("modstation-")
        .tempdir_in(root().parent().unwrap())?;
    let archive = staging.path().join("package.bin");
    let payload = staging.path().join("content");
    fs::create_dir(&payload)?;
    let archive = crate::download::cached(&archive, file, tx, token)?;
    token.check()?;
    let _ = tx.send(Msg::Status("Unpacking files…".into()));
    let pack = unpack(
        &archive,
        &payload,
        file.name.to_lowercase().ends_with(".zip"),
        token,
    )?;
    let local = texture_base.or_else(|| replace.filter(|_| item.id != 549141)
        .map(|s| s.key.as_str()));
    let (payload, base) = dependencies::assemble(
        item.id, file, pack, &payload, local, &dir, tx, token,
    )?;
    let variant_base = base.as_deref();
    if let Some(src) = replace {
        crate::updates::replace(src, &payload, file, token, variant_base)?;
        return Ok(file.id);
    }
    let mut meta = json!({"installed":true,"favorite":false,"programs":[],"source":{"site":"gamebanana","modId":item.id,"modName":item.name,"sensitive":item.sensitive,"url":format!("https://gamebanana.com/mods/{}",item.id),"fileId":file.id,"fileName":file.name,"fileAdded":file.added,"installedAt":(now()/1000) as u64,"author":item.by,"ignoredUntil":0}});
    if let Some(key) = variant_base {
        meta["textureBase"] = json!(key);
    }
    fs::write(
        payload.join(".modmanager.json"),
        serde_json::to_vec_pretty(&meta)?,
    )?;
    let clean: String = item
        .name
        .chars()
        .filter(|c| c.is_alphanumeric() || " _-".contains(*c))
        .take(52)
        .collect();
    let name = format!("{} - {}", clean.trim(), file.id);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("DISABLED_{name}"));
    if path.exists() || dir.join(&name).exists() {
        bail!("Already installed")
    }
    let image = card_cover(item.id);
    if image.is_file() && !payload.join("preview.jpg").exists() {
        let _ = fs::copy(image, payload.join("preview.jpg"));
    }
    token.check()?;
    crate::storage::deleted::restore(agent, item.id, file.id, &payload, &path)
        .context("Could not restore saved settings. Turn off Keep mod settings to install fresh.")?;
    token.commit()?;
    fs::rename(payload, path)?;
    Ok(file.id)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Checks GameBanana store sort support"]
    fn live_store_sorts() -> Result<()> {
        for sort in StoreSort::OPTIONS {
            let (rows, more) = browse(0, "", 1, sort, Rating::All)?;
            assert!(!rows.is_empty() && more, "{sort:?}");
        }
        Ok(())
    }
    #[test]
    fn store_visibility() {
        for (row, hide, only) in [
            (json!({"_sInitialVisibility":"hide"}), false, true),
            (json!({"_sInitialVisibility":"warn"}), false, true),
            (
                json!({"_sInitialVisibility":"show","_bHasContentRatings":true}),
                true,
                false,
            ),
            (json!({"_bHasContentRatings":true}), false, true),
            (json!({"_bHasContentRatings":false}), true, false),
            (json!({}), false, false),
        ] {
            assert!(Rating::All.matches(&row));
            assert_eq!(Rating::Hide.matches(&row), hide);
            assert_eq!(Rating::Only.matches(&row), only);
        }
    }
    #[test]
    fn cancel_stalled_transfer() {
        let token = Transfer::default();
        let worker = token.clone();
        let task = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(interruptible(&worker, std::future::pending()))
        });
        std::thread::sleep(Duration::from_millis(100));
        assert!(token.cancel());
        assert!(task.join().unwrap().is_err());
        assert!(token.commit().is_err());
        let done = Transfer::default();
        done.commit().unwrap();
        assert!(!done.cancel());
    }
    #[test]
    fn paths() {
        for p in [
            "../bad.ini",
            "x/../../file",
            "C:\\escape",
            "a\\..\\b",
            "a:stream",
            "dir/NUL.ini",
            "a/.modmanager.json",
        ] {
            assert!(admit(p).is_err())
        }
        for p in ["x.exe", "foo.lnk", "file.DLL", "unknown.foo", "x.py", "image.dds.exe","notes.url"] {
            assert!(!admit(p).unwrap())
        }
        assert!(admit("folder/asset.dds").unwrap())
    }
    #[test]
    fn zip_skips_extras_and_renamed_programs() -> Result<()> {
        let t = tempfile::tempdir()?;
        let dest = t.path().join("content");
        fs::create_dir(&dest)?;
        let file = t.path().join("example.zip");
        let mut z = zip::ZipWriter::new(fs::File::create(&file)?);
        for name in ["Skin/merged.ini", "Skin/Tools/helper.py", "App.EXE", "x.unrelated", "Skin/body.ib", "Skin/preview.jpg"] {
            z.start_file(name, zip::write::SimpleFileOptions::default())?;
            if name.ends_with(".jpg") {
                let mut fake = [0u8; 80];
                fake[..2].copy_from_slice(b"MZ");
                fake[60] = 64;
                fake[64..68].copy_from_slice(b"PE\0\0");
                z.write_all(&fake)?;
            } else {
                z.write_all(b"[KeyBody]\nkey = x")?;
            }
        }
        drop(z.finish()?);
        let token = Transfer::default();
        extract(&file, &dest, true, &token)?;
        assert!(file.is_file() && dest.join("Skin/merged.ini").is_file() && dest.join("Skin/body.ib").is_file());
        assert_eq!(WalkDir::new(&dest).into_iter().flatten().filter(|e| e.file_type().is_file()).count(), 2);
        assert!(token.warning().starts_with("Skipped 4 files") && token.warning().contains("helper.py"));
        Ok(())
    }
    #[test]
    fn zip_current_directory_prefix_keeps_path_checks() -> Result<()> {
        use zip::write::SimpleFileOptions;
        let t = tempfile::tempdir()?;
        for (i, name) in ["./Skin/skin.ini", "./../outside.ini", ".//outside.ini", "./C:/outside.ini"]
            .into_iter().enumerate()
        {
            let dest = t.path().join(i.to_string());
            fs::create_dir(&dest)?;
            let file = t.path().join("package.zip");
            let mut zip = zip::ZipWriter::new(fs::File::create(&file)?);
            zip.add_directory("./", SimpleFileOptions::default())?;
            zip.start_file(name, SimpleFileOptions::default())?;
            zip.write_all(b"[KeyBody]\nkey = x")?;
            drop(zip.finish()?);
            let result = extract(&file, &dest, true, &Transfer::default());
            if i == 0 {
                result?;
                assert!(dest.join("Skin/skin.ini").is_file());
            } else {
                assert!(result.is_err());
                assert!(fs::read_dir(&dest)?.next().is_none());
            }
            assert!(!t.path().join("outside.ini").exists());
        }
        Ok(())
    }

    #[test]
    fn mislabeled_zip_is_extracted_by_signature() -> Result<()> {
        let t = tempfile::tempdir()?;
        let path = t.path().join("archive.rar");
        let dest = t.path().join("stage");
        fs::create_dir(&dest)?;
        let mut zip = zip::ZipWriter::new(fs::File::create(&path)?);
        zip.start_file("Skin/skin.ini", zip::write::SimpleFileOptions::default())?;
        zip.write_all(b"[KeyExample]\nkey = H\n")?;
        drop(zip.finish()?);
        extract(&path, &dest, false, &Transfer::default())?;
        assert!(dest.join("Skin/skin.ini").is_file());
        Ok(())
    }
    #[test]
    fn zip_content() -> Result<()> {
        use zip::write::SimpleFileOptions;
        let t = tempfile::tempdir()?;
        for (i, name) in [
            "Example/mod.ini",
            "../escaped.ini",
            "Example/do.exe",
            "Example/image.png",
        ]
        .iter()
        .enumerate()
        {
            let dest = t.path().join(i.to_string());
            fs::create_dir(&dest)?;
            let file = t.path().join("package.zip");
            let mut z = zip::ZipWriter::new(fs::File::create(&file)?);
            z.start_file(*name, SimpleFileOptions::default())?;
            z.write_all(b"[KeyDemo]\nkey = A\n")?;
            drop(z.finish()?);
            assert_eq!(
                extract(&file, &dest, true, &Transfer::default()).is_ok(),
                i == 0
            );
            assert!(!t.path().join("escaped.ini").exists());
        }
        Ok(())
    }
    #[test]
    #[ignore = "Set MODSTATION_ARCHIVE_QA to an isolated folder with Example.zip, Example.7z and Example.rar"]
    fn packaged_archives() -> Result<()> {
        let fixtures = PathBuf::from(std::env::var_os("MODSTATION_ARCHIVE_QA").context("Missing archive QA directory")?);
        let exe=std::env::current_exe()?;
        ensure!(crate::setup::extractor()==Some(exe.parent().unwrap().join("7-Zip/7z.exe")), "Use the bundled 7-Zip in this test");
        for ext in ["zip", "7z", "rar"] {
            let out=tempfile::tempdir()?;
            let file=fixtures.join(format!("Example.{ext}"));
            extract(&file, out.path(), ext=="zip", &Transfer::default())?;
            assert_eq!(fs::read(out.path().join("Example.ini"))?, fs::read(fixtures.join("Example.ini"))?);
            assert!(!out.path().join("helper.py").exists());
        }
        Ok(())
    }
    #[test]
    #[ignore]
    fn seven_zip() -> Result<()> {
        let t = tempfile::tempdir()?;
        let source = t.path().join("Example.ini");
        fs::write(&source, b"[KeyDemo]\nKey = A")?;
        let helper = t.path().join("merge script.py");
        fs::write(&helper, b"# optional")?;
        let file = t.path().join("test.7z");
        let ok = Command::new(crate::setup::extractor().context("missing extractor")?)
            .args(["a", "-t7z"])
            .arg(&file)
            .arg(source)
            .arg(helper)
            .output()?;
        ensure!(ok.status.success(), "7zip");
        let dest = t.path().join("out");
        fs::create_dir(&dest)?;
        let token = Transfer::default();
        extract(&file, &dest, false, &token)?;
        assert!(dest.join("Example.ini").exists());
        assert!(!dest.join("merge script.py").exists());
        assert_eq!(token.warning(), "Skipped 1 file · merge script.py");
        Ok(())
    }
    #[test]
    #[ignore]
    fn actual_install() -> Result<()> {
        // This test must never write to the real mod tree.
        let root = root();
        ensure!(
            root == std::env::current_dir()?
                .join("target")
                .join("store-test")
                .join("Mods"),
            "Set MODSTATION_MODS to target/store-test/Mods"
        );
        fs::create_dir_all(&root)?;
        let name = format!("Fixture-{}", now());
        let (rows, _) = browse(30580, "Jane Glow Knife", 1, StoreSort::Newest, Rating::All)?;
        let row = rows
            .iter()
            .find(|r| r.id == 745248)
            .context("Expected listing")?;
        let f = files(row.id)?
            .into_iter()
            .find(|f| f.id == 1903086)
            .context("Expected file")?;
        let (tx, _rx) = std::sync::mpsc::channel();
        let token = Transfer::default();
        token.cancel();
        assert!(install(&name, row, &f, &tx, &token).is_err());
        assert!(!root.join(&name).exists());
        install(&name, row, &f, &tx, &Transfer::default())?;
        let installed = items(&name);
        assert!(installed.len() == 1 && !installed[0].enabled && installed[0].file_id == f.id);
        Ok(())
    }
    #[test]
    #[ignore]
    fn api() -> Result<()> {
        let (r, _) = browse(30580, "Honeytrap", 1, StoreSort::Newest, Rating::All)?;
        ensure!(r.iter().any(|x| x.name.contains("Honeytrap")), "search");
        let (f, photos, category, about) = profile(541825)?;
        assert!(!about.body.is_empty());
        assert_eq!(category, 30580);
        assert!(photos.len() >= 15);
        assert!(photos[1].original != photos[0].original);
        assert!(f.iter().any(|x| x.id == 1639523));
        Ok(())
    }
}
