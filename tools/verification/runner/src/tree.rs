//! Fingerprints include relative paths, directories and file bytes, never host timestamps.
use crate::guard;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

#[derive(Debug, PartialEq, Eq)]
pub struct Tree {
    pub packages: BTreeMap<PathBuf, String>,
    digest: String,
    files: u64,
    bytes: u64,
}

impl Tree {
    pub fn summary(&self) -> Value {
        json!({"sha256":self.digest,"files":self.files,"bytes":self.bytes,"packages":self.packages.len()})
    }
}

pub fn relative(path: &Path) -> Result<String> {
    Ok(path
        .to_str()
        .context("Non-UTF-8 relative path")?
        .replace('\\', "/"))
}

fn appearance_only(text: &str) -> bool {
    ![
        "weapon", "ammo", "sword", "blade", "pistol", "knife", "hammer", "rifle", "sheath", "gun",
        "武器",
    ]
    .iter()
    .any(|token| text.contains(token))
}

fn avatar_config(file: &mut File) -> Result<bool> {
    ensure!(file.metadata()?.len() <= 8_000_000, "Oversized INI");
    let mut raw = Vec::new();
    file.read_to_end(&mut raw)?;
    ensure!(!raw.contains(&0), "Expected plain text INI");
    let mut avatar = false;
    for line in String::from_utf8_lossy(&raw).lines() {
        let line = line
            .split(';')
            .next()
            .unwrap()
            .trim_start_matches('\u{feff}')
            .trim()
            .to_lowercase();
        if line.starts_with('[') && line.ends_with(']') {
            ensure!(
                appearance_only(&line),
                "Only avatar outfit INIs are supported"
            );
            avatar |= (line.starts_with("[textureoverride") || line.starts_with("[shaderoverride"))
                && [
                    "hair", "face", "head", "body", "eyes", "outfit", "hand", "dress", "skin",
                    "torso", "sleeve",
                ]
                .iter()
                .any(|token| line.contains(token));
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if matches!(key.trim(), "filename" | "include" | "include_recursive") {
            let value = value.trim().trim_matches('"');
            ensure!(appearance_only(value), "Only avatar assets are supported");
            for part in value.split(['\\', '/']) {
                if part != "." {
                    guard::name(std::ffi::OsStr::new(part)).context("Unsafe path in INI")?;
                }
            }
        }
    }
    Ok(avatar)
}

fn allowed_data(rel: &Path) -> bool {
    let ext = rel
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let name = rel.file_name().unwrap().to_string_lossy();
    matches!(
        ext.as_str(),
        "ini"
            | "ib"
            | "buf"
            | "dds"
            | "txt"
            | "json"
            | "jpg"
            | "jpeg"
            | "png"
            | "webp"
            | "hlsl"
            | "md"
    ) || (name.len() == 32
        && name.bytes().all(|c| c.is_ascii_hexdigit())
        && rel
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n.eq_ignore_ascii_case("hash")))
}

fn file_hash(path: &Path, destination: Option<&Path>) -> Result<[u8; 32]> {
    let mut source = guard::open(path)?;
    let mut copy = destination.map(File::create_new).transpose()?;
    let mut hash = Sha256::new();
    let mut chunk = [0u8; 65536];
    loop {
        let n = source.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        let data = &chunk[..n];
        hash.update(data);
        if let Some(output) = copy.as_mut() {
            output.write_all(data)?;
        }
    }
    Ok(hash.finalize().into())
}

pub fn scan(root: &Path, destination: Option<&Path>, validate: bool) -> Result<Tree> {
    let mut all = Sha256::new();
    let mut hashes = BTreeMap::<PathBuf, Sha256>::new();
    let mut paths = HashSet::new();
    let mut histories = HashSet::new();
    let mut avatars = HashSet::new();
    let (mut files, mut bytes) = (0, 0);
    for entry in WalkDir::new(root)
        .min_depth(1)
        .follow_links(false)
        .follow_root_links(false)
        .sort_by_file_name()
    {
        let entry = entry?;
        let path = entry.path();
        let meta = guard::entry(path)
            .with_context(|| format!("Unsafe entry {}", entry.file_name().to_string_lossy()))?;
        let name = guard::name(entry.file_name())?;
        let rel = path.strip_prefix(root)?;
        let key = relative(rel)?;
        ensure!(
            paths.insert(key.to_lowercase()),
            "Duplicate path on a case-insensitive filesystem"
        );
        let depth = entry.depth();
        ensure!(
            depth <= 64 && (depth > 2 || meta.is_dir()),
            "Expected Character/Outfit/files"
        );
        let package: PathBuf = rel.components().take(2).collect();
        if depth == 2 {
            let enabled = name.strip_prefix("DISABLED_").unwrap_or(name);
            ensure!(
                !enabled.is_empty()
                    && (!name.to_ascii_lowercase().starts_with("disabled")
                        || (name.starts_with("DISABLED_")
                            && !enabled.starts_with(['_', ' ', '-']))),
                "Ambiguous disabled folder name"
            );
            ensure!(
                histories.insert((
                    relative(rel.parent().unwrap())?.to_lowercase(),
                    enabled.to_lowercase()
                )),
                "Two outfits would share repair history"
            );
            hashes.insert(package.clone(), Sha256::new());
        }
        if validate && depth >= 2 {
            ensure!(
                appearance_only(&name.to_lowercase()),
                "Only avatar outfit fixtures are supported"
            );
        }
        let dst = destination.map(|dir| dir.join(rel));
        let mut digest = Sha256::new();
        digest.update((key.len() as u64).to_le_bytes());
        digest.update(key.as_bytes());
        digest.update([u8::from(meta.is_file())]);
        if meta.is_dir() {
            if let Some(dir) = dst {
                fs::create_dir(dir)?;
            }
        } else {
            if validate {
                ensure!(allowed_data(rel), "Unsupported fixture file {key}");
                if name.to_ascii_lowercase().ends_with(".ini") {
                    let avatar = avatar_config(&mut guard::open(path)?)?;
                    if avatar
                        && !rel.components().skip(2).any(|p| {
                            p.as_os_str()
                                .to_string_lossy()
                                .to_lowercase()
                                .starts_with("disabled")
                        })
                    {
                        avatars.insert(package.clone());
                    }
                }
            }
            files += 1;
            bytes += meta.len();
            digest.update(meta.len().to_le_bytes());
            digest.update(file_hash(path, dst.as_deref())?);
        }
        let value = digest.finalize();
        all.update(value);
        if depth >= 2 {
            hashes
                .get_mut(&package)
                .context("Missing outfit folder")?
                .update(value);
        }
    }
    ensure!(!hashes.is_empty(), "No Character/Outfit directories");
    if validate {
        for package in hashes.keys() {
            ensure!(
                avatars.contains(package),
                "Expected an active avatar override in {}",
                package.display()
            );
        }
    }
    Ok(Tree {
        digest: format!("{:x}", all.finalize()),
        files,
        bytes,
        packages: hashes
            .into_iter()
            .map(|(key, h)| (key, format!("{:x}", h.finalize())))
            .collect(),
    })
}
