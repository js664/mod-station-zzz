//! Fetch data missing from the exact GameBanana release an outfit came from.
//! This is a read-only preparation step. The repair transaction owns publication.
use crate::{
    download, repair,
    store::{self, FileChoice, Msg, Transfer},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{ErrorKind, Read},
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    sync::mpsc,
    thread,
    time::Duration,
};
use walkdir::WalkDir;

#[path = "repair_addons.rs"]
mod addons;
use addons::Dependency;

const MAX_FILES: usize = 128;
const MAX_BYTES: u64 = 512 * 1024 * 1024;
const MAX_INI: u64 = 8 * 1024 * 1024;
const REPARSE: u32 = 0x400;

#[derive(Debug, PartialEq, Eq)]
struct Release {
    listing: u64,
    file: u64,
    name: String,
    added: u64,
}

fn regular(path: &Path) -> Result<fs::Metadata> {
    let info = fs::symlink_metadata(path)?;
    ensure!(
        info.file_attributes() & REPARSE == 0,
        "Linked paths cannot be restored"
    );
    Ok(info)
}

fn identity(root: &Path) -> Result<Release> {
    ensure!(regular(root)?.is_dir(), "Outfit folder unavailable");
    let path = root.join(".modmanager.json");
    let info = regular(&path)?;
    ensure!(
        info.is_file() && info.len() <= 1024 * 1024,
        "Missing installation record"
    );
    let bytes = fs::read(path)?;
    let v: Value = serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))?;
    let src = &v["source"];
    ensure!(
        src["site"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("gamebanana")),
        "Unknown archive source"
    );
    let number = |key: &str| {
        src[key]
            .as_u64()
            .filter(|n| *n > 0)
            .context("Incomplete GameBanana record")
    };
    let name = src["fileName"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .context("Original archive name missing")?;
    Ok(Release {
        listing: number("modId")?,
        file: number("fileId")?,
        added: number("fileAdded")?,
        name: name.into(),
    })
}

pub(crate) fn available(root: &Path) -> bool {
    identity(root).is_ok()
}

pub(crate) fn requires_base(root: &Path) -> bool {
    identity(root).is_ok_and(|id| Dependency::detect(root, &id).is_some())
}

fn select(v: &Value, id: &Release) -> Result<FileChoice> {
    ensure!(
        v["_idRow"] == id.listing && v["_aGame"]["_idRow"] == 19567,
        "GameBanana listing does not match this ZZZ mod"
    );
    let files = v["_aFiles"]
        .as_array()
        .context("Original file unavailable")?;
    let mut matched = files.iter().filter(|f| f["_idRow"] == id.file);
    let entry = matched
        .next()
        .context("The original download is no longer listed")?;
    ensure!(
        matched.next().is_none()
            && entry["_sAvResult"] == "clean"
            && entry["_sAnalysisResult"] == "ok",
        "The original archive could not be verified"
    );
    let file = store::archive_choices(v)
        .into_iter()
        .find(|f| f.id == id.file)
        .context("The exact archive is unavailable")?;
    ensure!(
        file.name == id.name && file.added == id.added,
        "The original file has been replaced on GameBanana"
    );
    ensure!(
        (1..=2_000_000_000).contains(&file.size)
            && file.checksum.len() == 32
            && file.checksum.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid archive size or missing checksum"
    );
    Ok(file)
}

// Use the same metadata as Update Center, with interruptible lookup for the
// repair panel. Never follow URLs provided by a local installation record.
fn lookup(id: &Release, token: &Transfer) -> Result<FileChoice> {
    let mut data = Vec::new();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            store::interruptible(token, async {
                let client = reqwest::Client::builder()
                    .user_agent(concat!(
                        "ModStation/",
                        env!("CARGO_PKG_VERSION"),
                        " (ZZMI desktop manager)"
                    ))
                    .timeout(Duration::from_secs(20))
                    .redirect(store::redirects())
                    .build()?;
                let mut response = client
                    .get("https://gamebanana.com/apiv11/Mod/Multi")
                    .query(&[
                        ("_csvRowIds", id.listing.to_string()),
                        ("_csvProperties", "_idRow,_aFiles,_aGame".into()),
                    ])
                    .send()
                    .await?
                    .error_for_status()?;
                while let Some(chunk) = response.chunk().await? {
                    ensure!(
                        data.len().saturating_add(chunk.len()) <= 4 * 1024 * 1024,
                        "Unexpected archive listing size"
                    );
                    data.extend_from_slice(&chunk);
                }
                Ok(())
            })
            .await
        })?;
    let rows: Vec<Value> = serde_json::from_slice(&data)?;
    let [row] = rows.as_slice() else {
        bail!("Original listing unavailable")
    };
    select(row, id)
}

fn download_archive(
    path: &Path,
    file: &FileChoice,
    token: &Transfer,
    progress: &impl Fn(u32, String),
) -> Result<()> {
    let (tx, rx) = mpsc::channel();
    thread::scope(|scope| {
        let task = scope.spawn(move || download::run(path, file, &tx, token));
        for msg in rx {
            match msg {
                Msg::Progress(n, size, _) if size != 0 => {
                    let percent = (n.min(size) * 100 / size) as u32;
                    progress(
                        8 + percent * 62 / 100,
                        format!(
                            "Downloading original archive · {:.1} of {:.1} MB",
                            n.min(size) as f64 / 1e6,
                            size as f64 / 1e6
                        ),
                    );
                }
                Msg::Retrying => progress(8, "Retrying original download".into()),
                _ => {}
            }
        }
        task.join()
            .map_err(|_| anyhow::anyhow!("Original download interrupted"))?
    })
}

fn key(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\").to_lowercase()
}

fn valid_relative(p: &Path) -> bool {
    !p.as_os_str().is_empty()
        && p.components().all(|c| {
            let Component::Normal(name) = c else {
                return false;
            };
            let Some(s) = name.to_str() else { return false };
            if s.contains([':', ';', '\0'])
                || s.ends_with([' ', '.'])
                || s.to_ascii_lowercase().starts_with("disabled")
            {
                return false;
            }
            let stem = s
                .split('.')
                .next()
                .unwrap_or_default()
                .trim_end()
                .to_ascii_lowercase();
            !matches!(
                stem.as_str(),
                "con" | "prn" | "aux" | "nul" | "conin$" | "conout$"
            ) && !stem
                .strip_prefix("com")
                .or_else(|| stem.strip_prefix("lpt"))
                .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
        })
}

// A junction can point outside the library even though its lexical path
// begins with the outfit folder. Reject linked components on both sides.
pub(crate) fn location(root: &Path, rel: &Path) -> Result<PathBuf> {
    ensure!(valid_relative(rel), "Unsafe resource path");
    let mut dir = root.to_owned();
    for piece in rel
        .parent()
        .context("Resource parent unavailable")?
        .components()
    {
        dir.push(piece);
        // Texture add-ons may omit entire variant folders. Validate each
        // existing ancestor without creating anything during the scan.
        if absent(&dir)? {
            continue;
        }
        ensure!(regular(&dir)?.is_dir(), "Resource folder unavailable");
        dir = dir.canonicalize()?;
        ensure!(dir.starts_with(root), "Resource folder outside package");
    }
    Ok(dir.join(rel.file_name().context("Missing resource name")?))
}

fn absent(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e.into()),
    }
}

type Targets = BTreeMap<String, PathBuf>;
fn targets(input: &Path, root: &Path, missing: &[PathBuf]) -> Result<Targets> {
    ensure!(
        (1..=MAX_FILES).contains(&missing.len()),
        "Select between one and 128 missing files"
    );
    let mut paths = Targets::new();
    for path in missing {
        let rel = if path.is_absolute() {
            path.strip_prefix(root)
                .or_else(|_| path.strip_prefix(input))
                .context("Not an outfit resource")?
        } else {
            path
        };
        let rel = rel.strip_prefix(Path::new(".")).unwrap_or(rel);
        let file = key(rel);
        ensure!(
            matches!(
                file.rsplit_once('.').map(|(_, x)| x),
                Some("dds" | "buf" | "ib")
            ),
            "Only texture and mesh files can be recovered"
        );
        let target = location(root, rel)?;
        if absent(&target)? {
            paths.entry(file).or_insert(target);
        }
    }
    ensure!(!paths.is_empty(), "All requested files already exist");
    let nested: Vec<_> = paths
        .iter()
        .filter(|(_, file)| file.parent().is_some_and(|p| !p.exists()))
        .collect();
    if !nested.is_empty() {
        let declared = bindings(root, &paths, &Transfer::default())?;
        ensure!(
            nested.iter().all(|(name, _)| declared.contains_key(*name)),
            "Missing folder was not requested by the outfit"
        );
    }
    Ok(paths)
}

#[derive(Eq, PartialEq, Hash, Debug, Clone)]
struct Binding {
    ini: String,
    name: String,
    stride: String,
    format: String,
}
type Bindings = HashMap<String, HashSet<Binding>>;

fn bindings(root: &Path, files: &Targets, token: &Transfer) -> Result<Bindings> {
    let mut result = Bindings::new();
    let mut budget = 64 * 1024 * 1024u64;
    let walk = WalkDir::new(root)
        .min_depth(1)
        .into_iter()
        .filter_entry(|e| {
            !e.file_name()
                .to_string_lossy()
                .to_ascii_lowercase()
                .starts_with("disabled")
                && fs::symlink_metadata(e.path()).is_ok_and(|m| m.file_attributes() & REPARSE == 0)
        });
    for entry in walk {
        token.check()?;
        let e = entry?;
        let path = e.path();
        if !e.file_type().is_file()
            || !path
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("ini"))
        {
            continue;
        }
        let rel = path.strip_prefix(root)?;
        if !valid_relative(rel) {
            continue;
        }
        let len = regular(path)?.len();
        ensure!(
            len <= MAX_INI && len <= budget,
            "Outfit configuration is too large to match"
        );
        budget -= len;
        let original = fs::read(path)?;
        ensure!(
            len == original.len() as u64,
            "Outfit changed during recovery"
        );
        for (name, file, stride, format) in repair::asset_declarations(&original) {
            let path = Path::new(&file);
            if !path
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
            {
                continue;
            }
            let relpath = rel.parent().unwrap_or(Path::new("")).join(path);
            let name_key = key(&relpath
                .components()
                .filter(|c| matches!(c, Component::Normal(_)))
                .collect::<PathBuf>());
            if !files.contains_key(&name_key) {
                continue;
            }
            let binding = Binding {
                ini: key(rel),
                name,
                stride,
                format,
            };
            result.entry(name_key).or_default().insert(binding);
        }
    }
    Ok(result)
}

fn compatible(file: &str, bytes: &[u8], binding: &Binding) -> bool {
    if bytes.is_empty() {
        return false;
    }
    if file.ends_with(".dds") {
        if bytes.len() <= 128 || &bytes[..8] != b"DDS |\0\0\0" {
            return false;
        }
        let field = |offset| u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
        return (1..=16_384).contains(&field(12))
            && (1..=16_384).contains(&field(16))
            && field(76) == 32
            && (&bytes[84..88] != b"DX10" || bytes.len() > 148);
    }
    let width = match binding.format.trim_start_matches("dxgi_format_") {
        "r16_uint" => Some(2),
        "r32_uint" => Some(4),
        _ => None,
    };
    if file.ends_with(".ib") || width.is_some() && binding.stride.is_empty() {
        return width
            .is_some_and(|w| bytes.len() <= 32_000_000 && bytes.len().is_multiple_of(3 * w));
    }
    file.ends_with(".buf")
        && binding.stride.parse::<usize>().is_ok_and(|w| {
            (1..=256).contains(&w) && bytes.len().is_multiple_of(w) && bytes.len() / w <= 2_000_000
        })
}

fn gather(
    root: &Path,
    unpacked: &Path,
    paths: &Targets,
    token: &Transfer,
) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    token.check()?;
    let current = bindings(root, paths, token)?;
    let archived = bindings(unpacked, paths, token)?;
    let mut budget = MAX_BYTES;
    let mut recovery = Vec::new();
    for (name, target) in paths {
        token.check()?;
        let (Some(local), Some(original)) = (current.get(name), archived.get(name)) else {
            continue;
        };
        if !local.is_subset(original) {
            continue;
        }
        let rel = target.strip_prefix(root)?;
        let Ok(src) = location(unpacked, rel) else {
            continue;
        };
        let Ok(info) = regular(&src) else { continue };
        if !info.is_file() || info.len() == 0 || !src.canonicalize()?.starts_with(unpacked) {
            continue;
        }
        budget = budget
            .checked_sub(info.len())
            .context("Recovery would exceed 512 MiB")?;
        let mut f = fs::File::open(src)?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(info.len() as usize)
            .context("Not enough memory to restore these files")?;
        let mut buffer = [0; 64 * 1024];
        loop {
            token.check()?;
            let n = f.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            ensure!(
                (bytes.len() + n) as u64 <= info.len(),
                "Archive changed during recovery"
            );
            bytes.extend_from_slice(&buffer[..n]);
        }
        ensure!(bytes.len() as u64 == info.len(), "Incomplete archive file");
        if !local.iter().all(|b| compatible(name, &bytes, b)) {
            continue;
        }
        if location(root, rel)? == *target && absent(target)? {
            recovery.push((target.clone(), bytes));
        }
    }
    token.check()?;
    ensure!(
        !recovery.is_empty(),
        "No missing files matched the original archive and this outfit's INIs"
    );
    Ok(recovery)
}

// Only run in the installer’s private staging directory. Never copy a
// parent controller over an add-on or publish a half-assembled package.
pub(crate) fn prepare_nested(
    page: u64,
    file: &FileChoice,
    payload: &Path,
    token: &Transfer,
    tx: &mpsc::Sender<Msg>,
) -> Result<Option<u64>> {
    let Some(dep) = Dependency::nested_release(page, file) else {
        return Ok(None);
    };
    let root = payload.canonicalize()?;
    let staging = tempfile::tempdir_in(root.parent().context("Missing staging area")?)?;
    let history = staging.path().join("history");
    let report = repair::execute(&root, &history, false, |_, _| {});
    ensure!(
        report.title == "Done" && report.fixes == 0 && !report.missing.is_empty(),
        "Unexpected add-on layout"
    );
    let paths = targets(&root, &root, &report.missing)?;
    token.check()?;
    let _ = tx.send(Msg::Status("Downloading the matching base outfit…".into()));
    let base = lookup(&dep.release(), token)?;
    dep.validate(&base)?;
    let archive = staging.path().join("base.zip");
    download::run(&archive, &base, tx, token)?;
    let content = staging.path().join("content");
    fs::create_dir(&content)?;
    store::extract(&archive, &content, true, token)?;
    let files = dep.gather(&root, &content.canonicalize()?, &paths, token)?;
    token.check()?;
    let _ = tx.send(Msg::Status("Checking outfit variants…".into()));
    let result = repair::recover(&root, &history, files, |_, _| {});
    ensure!(
        result.title == "Done"
            && result.missing.is_empty()
            && result.recovered == paths.len()
            && result.verified_draws > 0,
        "Could not verify the required base outfit"
    );
    token.check()?;
    Ok(Some(base.id))
}

pub(crate) fn fetch(
    root: &Path,
    missing: &[PathBuf],
    token: &Transfer,
    progress: impl Fn(u32, String),
) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    token.check()?;
    let id = identity(root)?;
    let folder = root.canonicalize()?;
    let paths = targets(root, &folder, missing)?;
    ensure!(
        !bindings(&folder, &paths, token)?.is_empty(),
        "No matching texture or mesh declarations"
    );
    let dependency = Dependency::detect(&folder, &id);
    let release = dependency.map(Dependency::release);
    progress(
        4,
        if dependency.is_some() {
            "Checking required GameBanana base mod"
        } else {
            "Checking original GameBanana version"
        }
        .into(),
    );
    let file = lookup(release.as_ref().unwrap_or(&id), token)?;
    if let Some(base) = dependency {
        base.validate(&file)?;
    }
    token.check()?;
    let temp = std::env::temp_dir().canonicalize()?;
    ensure!(
        !temp.starts_with(&folder)
            && !crate::library::root()
                .canonicalize()
                .is_ok_and(|p| temp.starts_with(p)),
        "Choose a temp folder outside ZZMI Mods"
    );
    let staging = tempfile::Builder::new()
        .prefix("modstation-original-")
        .tempdir_in(temp)?;
    let archive = staging.path().join("archive.bin");
    let content = staging.path().join("content");
    fs::create_dir(&content)?;
    progress(8, "Downloading original archive".into());
    download_archive(&archive, &file, token, &progress)?;
    token.check()?;
    progress(74, "Checking original files".into());
    store::extract(
        &archive,
        &content,
        file.name.to_ascii_lowercase().ends_with(".zip"),
        token,
    )?;
    progress(84, "Matching original meshes and textures".into());
    let content = content.canonicalize()?;
    let files = if let Some(base) = dependency {
        base.gather(&folder, &content, &paths, token)?
    } else {
        gather(&folder, &content, &paths, token)?
    };
    ensure!(
        root.canonicalize()? == folder && identity(root)? == id,
        "Installation changed during recovery"
    );
    token.check()?;
    progress(
        90,
        format!(
            "Verified {} original file{}",
            files.len(),
            if files.len() == 1 { "" } else { "s" }
        ),
    );
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    const INI: &str = "[KeyColor]\nkey=ctrl K\n[ResourceBody]\nstride = 40\nfilename=.\\Buffers\\body.buf\n[ResourceBodyIB]\nformat=DXGI_FORMAT_R16_UINT\nfilename=Buffers/body.ib\n[ResourceSkin]\nfilename=\"skin.dds\"\n";

    fn record() -> Value {
        json!({"site":"gamebanana","modId":101,"fileId":303,"fileName":"color.zip","fileAdded":553})
    }
    fn listing() -> Value {
        json!({"_idRow":101,"_aGame":{"_idRow":19567},"_aFiles":[
        {"_idRow":404,"_sFile":"newer.zip","_nFilesize":995,"_sMd5Checksum":"1".repeat(32),"_tsDateAdded":655},
        {"_idRow":303,"_sFile":"color.zip","_nFilesize":209,"_sMd5Checksum":"a".repeat(32),"_tsDateAdded":553,
            "_sAnalysisResult":"ok","_sAvResult":"clean","_bContainsExe":false,"_bIsArchived":false} ]})
    }

    fn dds() -> Vec<u8> {
        let mut bytes = vec![0u8; 144];
        bytes[..8].copy_from_slice(b"DDS |\0\0\0");
        bytes[12] = 2;
        bytes[16] = 2;
        bytes[76] = 32;
        bytes
    }
    fn package(tmp: &Path) -> Result<(PathBuf, PathBuf)> {
        let installed = tmp.join("DISABLED_outfit");
        fs::create_dir_all(installed.join("Model/Buffers"))?;
        fs::write(
            installed.join("Model/Avatar.ini"),
            INI.replace("ctrl K", "alt R"),
        )?;
        fs::write(
            installed.join(".modmanager.json"),
            serde_json::to_vec(&json!({"source":record()}))?,
        )?;
        let unpacked = tmp.join("unpacked");
        fs::create_dir(&unpacked)?;
        let archive = tmp.join("sample.zip");
        let mut z = zip::ZipWriter::new(fs::File::create(&archive)?);
        for (path, data) in [
            ("Model/Avatar.ini", INI.as_bytes().to_vec()),
            ("Model/Buffers/body.buf", vec![0; 120]),
            ("Model/Buffers/body.ib", vec![0, 0, 1, 0, 2, 0]),
            ("Model/skin.dds", dds()),
            ("Variants/Buffers/body.buf", vec![7; 120]),
        ] {
            z.start_file(path, SimpleFileOptions::default())?;
            z.write_all(&data)?;
        }
        drop(z.finish()?);
        store::extract(&archive, &unpacked, true, &Transfer::default())?;
        Ok((installed.canonicalize()?, unpacked.canonicalize()?))
    }

    #[test]
    fn exact_release_only() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let (p, _) = package(tmp.path())?;
        assert!(available(&p));
        let id = identity(&p)?;
        assert_eq!(select(&listing(), &id)?.id, 303);
        for (pointer, value) in [
            ("/_aGame/_idRow", json!(0)),
            ("/_idRow", json!(17)),
            ("/_aFiles/1/_idRow", json!(33)),
            ("/_aFiles/1/_sFile", json!("different.zip")),
            ("/_aFiles/1/_tsDateAdded", json!(77)),
            ("/_aFiles/1/_sAnalysisResult", json!("pending")),
            ("/_aFiles/1/_sAvResult", json!("error")),
            ("/_aFiles/1/_sMd5Checksum", json!("x".repeat(32))),
            ("/_aFiles/1/_nFilesize", json!(0)),
            ("/_aFiles/1/_bContainsExe", json!(true)),
            ("/_aFiles/1/_bIsArchived", json!(true)),
        ] {
            let mut v = listing();
            *v.pointer_mut(pointer).unwrap() = value;
            assert!(select(&v, &id).is_err(), "{pointer}");
        }
        let mut dup = listing();
        let data = dup["_aFiles"][1].clone();
        dup["_aFiles"].as_array_mut().unwrap().push(data);
        assert!(select(&dup, &id).is_err());
        let mut other = record();
        other["site"] = json!("other");
        fs::write(
            p.join(".modmanager.json"),
            serde_json::to_vec(&json!({"source":other}))?,
        )?;
        assert!(!available(&p));
        Ok(())
    }

    #[test]
    fn missing_streams_only_preserve_local_keys_and_assets() -> Result<()> {
        let t = tempfile::tempdir()?;
        let (p, unpacked) = package(t.path())?;
        let bytes = fs::read(p.join("Model/Avatar.ini"))?;
        let existing = p.join("Model/skin.dds");
        fs::write(&existing, b"custom")?;
        let path = p.join("Model/Buffers/body.buf");
        let index = p.join("Model/Buffers/body.ib");
        let list = targets(
            &p,
            &p,
            &[
                path.clone(),
                PathBuf::from("Model/Buffers/body.ib"),
                existing.clone(),
                path.clone(),
            ],
        )?;
        let result = gather(&p, &unpacked, &list, &Transfer::default())?;
        assert_eq!(result.len(), 2);
        assert!(result.contains(&(path.clone(), vec![0; 120])));
        assert!(result.contains(&(index.clone(), vec![0, 0, 1, 0, 2, 0])));
        assert!(!path.exists() && !index.exists());
        assert_eq!(fs::read(existing)?, b"custom");
        assert_eq!(fs::read(p.join("Model/Avatar.ini"))?, bytes);
        Ok(())
    }

    #[test]
    fn missing_variant_directory_is_rebuilt_from_matching_declarations() -> Result<()> {
        let t = tempfile::tempdir()?;
        let (p, unpacked) = package(t.path())?;
        let history = t.path().join("history");
        fs::remove_dir(p.join("Model/Buffers"))?;
        let ini = p.join("Model/Avatar.ini");
        fs::write(
            &ini,
            format!(
                "[TextureOverrideDemo]\nhash=adb3ff22\nvb0=ResourceBody\nib=ResourceBodyIB\ndrawindexed=3,0,0\n{INI}"
            ),
        )?;
        let scan = repair::execute(&p, &history, false, |_, _| {});
        assert_eq!(scan.missing.len(), 2, "{:?}", scan.lines);
        let files = targets(&p, &p, &scan.missing)?;
        let results = gather(&p, &unpacked, &files, &Transfer::default())?;
        assert_eq!(results.len(), 2);
        assert!(!p.join("Model/Buffers").exists());
        let report = repair::recover(&p, &history, results, |_, _| {});
        assert_eq!(report.recovered, 2, "{:?}", report.lines);
        assert!(p.join("Model/Buffers/body.ib").exists());
        assert!(
            repair::execute(&p, &history, true, |_, _| {})
                .title
                .starts_with("Rolled back")
        );
        assert!(!p.join("Model/Buffers/body.ib").exists());
        Ok(())
    }

    #[test]
    fn mismatches_are_skipped_and_other_variants_never_substitute() -> Result<()> {
        let t = tempfile::tempdir()?;
        let (p, unpacked) = package(t.path())?;
        let buf = p.join("Model/Buffers/body.buf");
        let index = p.join("Model/Buffers/body.ib");
        let skin = p.join("Model/skin.dds");
        let list = targets(&p, &p, &[buf.clone(), index.clone(), skin.clone()])?;
        let token = Transfer::default();
        for changed in [
            INI.replace("stride = 40", "stride = 32"),
            INI.replace("ResourceBody]", "ResourceWrong]"),
            format!("{INI}\n[ResourceBody]\nstride=40\nfilename=Buffers/body.buf"),
        ] {
            fs::write(p.join("Model/Avatar.ini"), changed)?;
            let repaired = gather(&p, &unpacked, &list, &token)?;
            assert_eq!(repaired.len(), 2);
            assert!(!repaired.iter().any(|(name, _)| name == &buf));
        }
        fs::write(p.join("Model/Avatar.ini"), INI)?;
        fs::remove_file(unpacked.join("Model/Buffers/body.buf"))?;
        fs::write(unpacked.join("Model/Buffers/body.ib"), [0, 0, 1, 0])?;
        assert_eq!(
            gather(&p, &unpacked, &list, &token)?,
            vec![(skin.clone(), dds())]
        );
        fs::write(&skin, b"appeared during transfer")?;
        assert!(gather(&p, &unpacked, &list, &token).is_err());
        assert_eq!(fs::read(skin)?, b"appeared during transfer");
        Ok(())
    }

    #[test]
    fn paths_cancellation_and_duplicate_targets_are_checked_offline() -> Result<()> {
        let t = tempfile::tempdir()?;
        let (p, unpacked) = package(t.path())?;
        for path in [
            "../other.dds",
            "disabled_look.dds",
            "file.buf:extra.ib",
            "nul.dds",
            "COM1.ib",
            "a./x.dds",
            "foo.exe",
            "Model/Avatar.ini",
            "Model/Absent/data.ib",
        ] {
            assert!(targets(&p, &p, &[path.into()]).is_err(), "accepted {path}");
        }
        assert!(targets(&p, &p, &[unpacked.join("outside.buf")]).is_err());
        assert!(targets(&p, &p, &vec!["mesh.ib".into(); 129]).is_err());
        let list = targets(&p, &p, &["Model/skin.dds".into(), "model/SKIN.dds".into()])?;
        assert_eq!(list.len(), 1);
        let token = Transfer::default();
        assert!(token.cancel());
        assert!(gather(&p, &unpacked, &list, &token).is_err());
        assert!(
            fetch(&p, &["Model/skin.dds".into()], &token, |_, _| panic!(
                "cancelled before lookup"
            ))
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn nested_assets_round_trip_through_the_repair_transaction() -> Result<()> {
        let t = tempfile::tempdir()?;
        let (p, unpacked) = package(t.path())?;
        let base = t.path().join("history");
        let text = format!(
            "[TextureOverrideDemo]\nhash=adb3ff22\nvb0=ResourceBody\nib=ResourceBodyIB\ndrawindexed=3,0,0\n{}",
            INI.replace("ctrl K", "alt R")
        );
        let ini = p.join("Model/Avatar.ini");
        fs::write(&ini, text.as_bytes())?;
        let existing = p.join("Model/skin.dds");
        fs::write(&existing, dds())?;
        let scan = repair::execute(&p, &base, false, |_, _| {});
        assert_eq!(scan.missing.len(), 2, "{:?}", scan.lines);
        let files = targets(&p, &p, &scan.missing)?;
        let results = gather(&p, &unpacked, &files, &Transfer::default())?;
        let restored = repair::recover(&p, &base, results, |_, _| {});
        assert_eq!(restored.recovered, 2, "{:?}", restored.lines);
        assert!(restored.missing.is_empty());
        assert_eq!(
            fs::read(p.join("Model/Buffers/body.ib"))?,
            vec![0, 0, 1, 0, 2, 0]
        );
        assert_eq!(fs::read(p.join("Model/Buffers/body.buf"))?, vec![0; 120]);
        let undo = repair::execute(&p, &base, true, |_, _| {});
        assert!(undo.title.starts_with("Rolled back"), "{:?}", undo.lines);
        assert!(!p.join("Model/Buffers/body.ib").exists());
        assert!(!p.join("Model/Buffers/body.buf").exists());
        assert_eq!(fs::read(existing)?, dds());
        assert_eq!(fs::read_to_string(ini)?, text);
        Ok(())
    }
}

// Optional release smoke test. The supplied folder contains subfolders with
// intact outfits and their installation records. Only private copies are edited.
#[cfg(test)]
#[test]
#[ignore = "Downloads the exact original GameBanana archive for each test fixture"]
fn original_missing_asset_from_gamebanana() -> Result<()> {
    let source = PathBuf::from(
        std::env::var_os("MODSTATION_ARCHIVE_FIXTURE").context("Choose intact test outfits")?,
    );
    let mut cases = 0;
    for entry in fs::read_dir(source)? {
        let path = entry?.path();
        if !path.is_dir() || !available(&path) {
            continue;
        }
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("outfit");
        fs::create_dir(&root)?;
        let root = root.canonicalize()?;
        let mut files = vec![];
        for item in WalkDir::new(&path).sort_by_file_name() {
            let item = item?;
            if !item.file_type().is_file() {
                continue;
            }
            let dst = root.join(item.path().strip_prefix(&path)?);
            fs::create_dir_all(dst.parent().unwrap())?;
            fs::copy(item.path(), &dst)?;
            if dst
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("ib"))
                && dst.metadata()?.len() > 0
            {
                files.push(dst);
            }
        }
        let target = files.first().context("Need a referenced index file")?;
        let original = fs::read(target)?;
        fs::remove_file(target)?;
        let history = temp.path().join("history");
        let probe = repair::execute(&root, &history, false, |_, _| {});
        assert!(!probe.missing.is_empty(), "{:?}", probe.lines);
        let token = Transfer::default();
        let recovered = fetch(&root, &probe.missing, &token, |_, msg| eprintln!("{msg}"))?;
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].1, original);
        assert!(!target.exists());
        token.commit()?;
        let result = repair::recover(&root, &history, recovered, |_, _| {});
        assert_eq!(result.recovered, 1, "{:?}", result.lines);
        assert!(result.missing.is_empty());
        assert_eq!(fs::read(target)?, original);
        let second = repair::execute(&root, &history, false, |_, _| {});
        assert_eq!(second.fixes, 0, "{:?}", second.lines);
        let undo = repair::execute(&root, &history, true, |_, _| {});
        assert!(!target.exists(), "{:?}", undo.lines);
        eprintln!(
            "Verified {} bytes from file {}",
            original.len(),
            identity(&path)?.file
        );
        cases += 1;
    }
    ensure!(cases > 0, "No matching fixture folders");
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "Downloads a pinned GameBanana base archive for the verified add-on"]
fn original_base_for_addon() -> Result<()> {
    let source = PathBuf::from(
        std::env::var_os("MODSTATION_ADDON_FIXTURE").context("Choose a supported add-on folder")?,
    );
    ensure!(requires_base(&source), "Unknown or modified asset set");
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("addon");
    fs::create_dir(&root)?;
    let root = root.canonicalize()?;
    for item in WalkDir::new(&source) {
        let item = item?;
        if !item.file_type().is_file() {
            continue;
        }
        let dst = root.join(item.path().strip_prefix(&source)?);
        fs::create_dir_all(dst.parent().unwrap())?;
        fs::copy(item.path(), dst)?;
    }
    let history = temp.path().join("history");
    let result = repair::execute(&root, &history, false, |_, _| {});
    ensure!(!result.missing.is_empty(), "No missing files");
    eprintln!("{} required assets", result.missing.len());
    let token = Transfer::default();
    let files = fetch(&root, &result.missing, &token, |_, msg| eprintln!("{msg}"))?;
    let count = files.len();
    let bytes = files.iter().map(|(_, b)| b.len()).sum::<usize>();
    let original = files.iter().map(|(f, _)| f.clone()).collect::<Vec<_>>();
    ensure!(
        count == result.missing.len() && original.iter().all(|p| !p.exists()),
        "Incomplete recovery"
    );
    token.commit()?;
    let new = repair::recover(&root, &history, files, |_, _| {});
    for line in new
        .lines
        .iter()
        .filter(|s| s.starts_with("Note") || s.starts_with("Change") && !s.contains("Restored "))
    {
        eprintln!("{line}")
    }
    assert_eq!(new.recovered, count, "{:?}", new.lines);
    assert!(new.missing.is_empty(), "{:?}", new.missing);
    assert!(requires_base(&root), "Some custom assets changed");
    assert!(original.iter().all(|p| p.exists()));
    eprintln!(
        "Restored {count} assets ({bytes} bytes), {} draw repairs",
        new.draw_fixes
    );
    let repeat = repair::execute(&root, &history, false, |_, _| {});
    assert_eq!(repeat.fixes, 0, "{:?}", repeat.lines);
    let undone = repair::execute(&root, &history, true, |_, _| {});
    assert!(original.iter().all(|p| !p.exists()), "{:?}", undone.lines);
    assert!(requires_base(&root));
    Ok(())
}
