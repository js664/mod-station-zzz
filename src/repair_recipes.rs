//! Declarative recipes supplement the importer profiles. A pack can identify
//! inputs, never supply INI text, executable instructions or asset locations.
use super::*;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Pack {
    schema: u32,
    pub revision: u32,
    pub profiles: String,
    pub components: Vec<Conversion>,
    dependencies: Vec<Dependency>,
    pub aliases: Vec<Alias>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Alias {
    pub profile: String,
    pub role: String,
    pub old: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Conversion {
    pub source: String,
    pub streams: [String; 4],
    pub secondary: Option<String>,
    #[serde(default)]
    pub first: usize,
    #[serde(default)]
    pub indices: Vec<Option<u32>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Dependency {
    ini: String,
    identity: String,
    files: BTreeMap<String, String>,
}

fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn leaf(s: &str) -> bool {
    s.len() <= 128
        && !s.starts_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
pub(super) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn parse(bytes: &[u8]) -> Option<Pack> {
    let p: Pack = serde_json::from_slice(bytes).ok()?;
    let mut keys = HashSet::new();
    if p.schema != 1
        || p.profiles != "d61069f"
        || p.revision == 0
        || p.aliases.len() > 4096
        || p.components.len() > 512
        || p.dependencies.len() > 256
    {
        return None;
    }
    for a in &p.aliases {
        if !matches!(a.role.as_str(), "uv" | "output" | "ib" | "position")
            || (a.role == "position" && !draws::preflight::known_position(&a.profile, &a.old))
            || !hex(&a.old, 8)
            || !draws::PROFILES.iter().any(|q| q.label == a.profile)
            || !keys.insert((&a.profile, &a.role, &a.old))
        {
            return None;
        }
    }
    let mut seen = HashSet::new();
    for c in &p.components {
        if !hex(&c.source, 8)
            || !c.streams.iter().all(|v| hex(v, 64))
            || !seen.insert(&c.streams)
            || c.first > 512
            || c.indices.len() > 512
            || c.secondary.is_some() != !c.indices.is_empty()
            || c.secondary.as_ref().is_some_and(|s| {
                s != "Belle Hair"
                    || c.source != "11e38ebb"
                    || c.indices.iter().flatten().any(|&v| v > 34)
            })
        {
            return None;
        }
    }
    let mut known = HashSet::new();
    for d in &p.dependencies {
        if !leaf(&d.ini)
            || !d.ini.ends_with(".ini")
            || !hex(&d.identity, 64)
            || !known.insert(&d.identity)
            || !(1..=128).contains(&d.files.len())
            || d.files
                .iter()
                .any(|(f, h)| !leaf(f) || !recovery::candidate(Path::new(f)) || !hex(h, 64))
        {
            return None;
        }
    }
    Some(p)
}

pub(super) fn validated_revision(bytes: &[u8]) -> Option<u32> {
    Some(parse(bytes)?.revision)
}

pub(super) static PACK: LazyLock<Pack> = LazyLock::new(|| {
    let base = parse(include_bytes!("repair_recipes.json")).expect("built-in repair recipes");
    let file = home().join("repair-recipes.json");
    fs::symlink_metadata(&file)
        .ok()
        .filter(|m| m.is_file() && m.len() <= 1024 * 1024)
        .and_then(|_| fs::read(file).ok())
        .and_then(|b| parse(&b))
        .filter(|p| p.revision > base.revision)
        .unwrap_or(base)
});

// Only use the installed peer if every requested byte matches the pinned
// release, including files that are already present. Never use a near match.
fn read_local(file: &Path, limit: u64) -> Option<Vec<u8>> {
    let m = fs::symlink_metadata(file).ok()?;
    if !m.is_file() || m.len() == 0 || m.len() > limit || file.canonicalize().ok()? != file {
        return None;
    }
    fs::read(file).ok()
}
pub(super) fn local_base(root: &Path) -> Option<Vec<(PathBuf, Vec<u8>)>> {
    let root = root.canonicalize().ok()?;
    let d = PACK.dependencies.iter().find(|d| {
        read_local(&root.join(&d.ini), 8 << 20).is_some_and(|v| digest(&v) == d.identity)
    })?;
    let mut missing = Vec::new();
    for (name, expected) in &d.files {
        let path = root.join(name);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => missing.push((name, expected)),
            _ if digest(&read_local(&path, 64 << 20)?) == *expected => (),
            _ => return None,
        }
    }
    if missing.is_empty() {
        return None;
    }
    let parent = root.parent()?;
    if parent.parent()? != crate::library::root().canonicalize().ok()? {
        return None;
    }
    for sibling in fs::read_dir(parent).ok()?.flatten().take(512) {
        let folder = sibling.path();
        if folder == root || !crate::collection::real(&folder) {
            continue;
        }
        let mut files = vec![];
        let mut budget = 256u64 << 20;
        for &(name, expected) in &missing {
            let Some(data) = read_local(&folder.join(name), budget.min(64 << 20)) else {
                break;
            };
            if digest(&data) != *expected {
                break;
            }
            budget -= data.len() as u64;
            files.push((root.join(name), data));
        }
        if files.len() == missing.len() {
            return Some(files);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_invalid_updates() {
        let value: serde_json::Value =
            serde_json::from_slice(include_bytes!("repair_recipes.json")).unwrap();
        assert_eq!(
            validated_revision(&serde_json::to_vec(&value).unwrap()),
            Some(6)
        );
        for (pointer, change) in [
            ("/profiles", "future"),
            ("/aliases/0/role", "run"),
            ("/aliases/0/role", "position"),
            ("/aliases/0/old", "00000000\nrun=bad"),
            ("/dependencies/0/ini", "../bad.ini"),
            ("/components/0/streams/0", "aa"),
            ("/components/0/secondary", "Wrong target"),
        ] {
            let mut v = value.clone();
            *v.pointer_mut(pointer).unwrap() = serde_json::json!(change);
            assert!(
                parse(&serde_json::to_vec(&v).unwrap()).is_none(),
                "{pointer}"
            );
        }
    }
}
