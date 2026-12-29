//! Leave author INIs and the shared ZZMI notification channel intact.
//! The standard exporter tests a non-persistent, per-mod "already shown" flag.
use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, io::Write, os::windows::fs::MetadataExt, path::Path};
use walkdir::WalkDir;

const FILE: &str = "000-ModStation-Credits.ini";
const HEADER: &str = "; Mod Station creator notices v1 ";
const LIMIT: u64 = 16 * 1024 * 1024;

fn credit_namespace(data: &str, fallback: &str) -> Option<String> {
    if !data
        .as_bytes()
        .windows(11)
        .any(|s| s.eq_ignore_ascii_case(b"$creditinfo"))
    {
        return None;
    }
    let mut namespace = fallback.to_lowercase();
    let mut section = String::new();
    let (mut declared, mut invoked, mut guarded, mut posted, mut marked) =
        (false, false, false, false, false);
    for line in data.trim_start_matches('\u{feff}').lines() {
        let line = line.split(';').next()?.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            section = line.to_ascii_lowercase();
            continue;
        }
        if section.is_empty()
            && let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("namespace")
        {
            namespace = value.trim().trim_matches('\\').to_lowercase();
            continue;
        }
        if !line.contains('$')
            && section != "[commandlistcreditinfo]"
            && !line.to_ascii_lowercase().contains("commandlistcreditinfo")
        {
            continue;
        }
        let compact: String = line
            .split_ascii_whitespace()
            .collect::<String>()
            .to_ascii_lowercase();
        match (section.as_str(), compact.as_str()) {
            ("[constants]", "global$creditinfo=0" | "global$creditinfo") => declared = true,
            (
                sec,
                "run=commandlistcreditinfo"
                | "prerun=commandlistcreditinfo"
                | "postrun=commandlistcreditinfo",
            ) if sec == "[present]"
                || sec.starts_with("[textureoverride")
                || sec.starts_with("[shaderoverride")
                || (sec.starts_with("[commandlist") && sec != "[commandlistcreditinfo]") =>
            {
                invoked = true
            }
            ("[commandlistcreditinfo]", "$creditinfo=1") => marked = true,
            ("[commandlistcreditinfo]", s)
                if s == "if$creditinfo==0" || s.starts_with("if$creditinfo==0&&") =>
            {
                guarded = true
            }
            ("[commandlistcreditinfo]", s)
                if s.trim_start_matches("pre")
                    .strip_prefix(r"resource\shaderfixes\help.ini\notification=resourcecreditinfo")
                    .is_some_and(|suffix| {
                        suffix.is_empty()
                            || suffix.strip_prefix('.').is_some_and(|n| {
                                !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())
                            })
                    }) =>
            {
                posted = true
            }
            ("[commandlistcreditinfo]", s)
                if s == "endif"
                    || s == "else"
                    || s.starts_with("if$swapvar==")
                    || s.starts_with("elseif$swapvar==")
                    || s.trim_start_matches("pre")
                        == r"run=customshader\shaderfixes\help.ini\formattext"
                    || s.trim_start_matches("pre")
                        .starts_with(r"$\shaderfixes\help.ini\notification_timeout=") =>
            {
                ()
            }
            ("[commandlistcreditinfo]", _) => return None,
            (sec, "$creditinfo=0") if sec.starts_with("[key") => (),
            (_, s) if s.contains("$creditinfo") => return None,
            _ => (),
        }
    }
    if !declared
        || !invoked
        || !guarded
        || !posted
        || !marked
        || namespace.is_empty()
        || namespace.contains([';', '=', '\u{fffd}'])
        || namespace.chars().any(char::is_control)
    {
        return None;
    }
    Some(namespace)
}

// Inspect disabled outfits too so Settings can show coverage before enabling one.
// Only loaded namespaces may appear in the generated file.
fn scan(base: &Path) -> Result<(BTreeSet<String>, usize)> {
    let mut slots = BTreeSet::new();
    let mut dormant = 0;
    for entry in WalkDir::new(base).into_iter().filter_entry(|e| {
        e.depth() == 0
            || ((crate::collection::active(e.path()) || (e.depth() == 2 && e.file_type().is_dir()))
                && !e.file_name().to_string_lossy().starts_with('.')
                && (!e.file_type().is_dir() || crate::collection::real(e.path())))
    }) {
        let e = entry?;
        if !e.file_type().is_file()
            || !e
                .path()
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("ini"))
            || e.file_name().eq_ignore_ascii_case(FILE)
        {
            continue;
        }
        let meta = e.metadata()?;
        if meta.file_attributes() & 0x400 != 0 || meta.len() > LIMIT {
            continue;
        }
        let bytes = fs::read(e.path())?;
        let relative = e
            .path()
            .strip_prefix(base.parent().unwrap_or(base))?
            .to_string_lossy()
            .replace('/', "\\");
        if let Some(slot) = credit_namespace(&String::from_utf8_lossy(&bytes), &relative) {
            if e.path()
                .strip_prefix(base)?
                .components()
                .any(|c| !crate::collection::active(Path::new(c.as_os_str())))
            {
                dormant += 1;
            } else {
                slots.insert(slot);
            }
        }
    }
    Ok((slots, dormant))
}

fn generate(slots: &BTreeSet<String>) -> String {
    // Set flags after initialization, then cover merged mods that reset the
    // flag when cycling variants. Sort this file before the mod directories.
    let mut block = String::from(
        "[Constants]\r\npost run = CommandListHideCredits\r\n\r\n[Present]\r\npre run = CommandListHideCredits\r\n\r\n[CommandListHideCredits]\r\n",
    );
    for slot in slots {
        block.push_str(&format!("$\\{slot}\\creditinfo = 1\r\n"));
    }
    format!("{HEADER}{:x}\r\n{block}", Sha256::digest(block.as_bytes()))
}

pub(super) fn sync(base: &Path, on: bool) -> Result<(usize, usize, bool)> {
    if !on && !base.try_exists()? {
        return Ok((0, 0, false));
    }
    let root = base.canonicalize()?;
    ensure!(crate::collection::real(&root), "Mods folder unavailable");
    let path = root.join(FILE);
    let previous = match path.symlink_metadata() {
        Ok(meta) => {
            ensure!(
                meta.is_file() && meta.file_attributes() & 0x400 == 0 && meta.len() <= LIMIT,
                "Check {FILE} in Mods"
            );
            let data = fs::read_to_string(&path)?;
            ensure!(
                data.split_once("\r\n").is_some_and(|(header, body)| header
                    == format!("{HEADER}{:x}", Sha256::digest(body.as_bytes()))),
                "Custom {FILE} found. Move it aside first."
            );
            Some(data)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let (slots, dormant) = if on { scan(&root)? } else { Default::default() };
    let next = (!slots.is_empty()).then(|| generate(&slots));
    if next == previous {
        return Ok((slots.len(), dormant, false));
    }
    if let Some(old) = previous {
        ensure!(
            fs::read(&path)? == old.as_bytes(),
            "Creator helper changed during scan. Retry."
        );
        match next {
            Some(data) => crate::library::atomic(&path, data.as_bytes())?,
            None => fs::remove_file(&path)?,
        }
    } else if let Some(data) = next {
        let mut f = tempfile::NamedTempFile::new_in(&root)?;
        f.write_all(data.as_bytes())?;
        f.as_file().sync_all()?;
        f.persist_noclobber(&path)?;
    }
    Ok((slots.len(), dormant, true))
}

#[cfg(test)]
mod tests {
    use super::*;
    const EXPORT: &str = r#"[Constants]
global $CreditInfo = 0
[Present]
run = CommandListCreditInfo
[CommandListCreditInfo]
if $creditinfo == 0 && $active > 0
    pre Resource\ShaderFixes\help.ini\Notification = ResourceCreditInfo
    pre run = CustomShader\ShaderFixes\help.ini\FormatText
    pre $\ShaderFixes\help.ini\notification_timeout = time + 7.0
    $creditinfo = 1
endif
[ResourceCreditInfo]
data = "Created by example""#;
    #[test]
    fn standard_and_merged_only() {
        let custom = format!(
            "\u{feff}namespace = JANE\n[KeyCycle]\n$creditinfo = 0\n{}",
            EXPORT.replace("ResourceCreditInfo", "ResourceCreditInfo.1")
        );
        assert_eq!(credit_namespace(&custom, "x").as_deref(), Some("jane"));
        for changed in [
            EXPORT.replace("global $", "global persist $"),
            EXPORT.replace("run = CommandList", "; run = CommandList"),
            EXPORT.replace("ResourceCreditInfo", "ResourceKeyHelp"),
            EXPORT.replace("endif", "run = CommandListGameplay\nendif"),
            format!("namespace = a\n$creditinfo = 3\n{EXPORT}"),
            format!("namespace = x = y\n{EXPORT}"),
        ] {
            assert_eq!(credit_namespace(&changed, "x"), None)
        }
    }
    #[test]
    fn recognizes_direct_and_nested_calls_without_muting_unrelated_help() {
        for section in ["[Present]", "[TextureOverrideBody]", "[CommandListDraw]"] {
            let code = EXPORT.replace("[Present]", section).replace("pre ", "");
            assert_eq!(credit_namespace(&code, "test").as_deref(), Some("test"));
            assert!(
                credit_namespace(
                    &code.replace("ResourceCreditInfo", "ResourceCreditInfoInstructions"),
                    "test"
                )
                .is_none()
            );
        }
    }
    #[test]
    fn toggle_isolated_and_reversible() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path().join("Mods");
        let p = root.join("Jane Doe").join("New  Mod");
        fs::create_dir_all(&p)?;
        fs::write(p.join("test.ini"), EXPORT)?;
        fs::write(p.join("DISABLEDcopy.ini"), EXPORT)?;
        let file = root.join(FILE);
        assert_eq!(sync(&root, true)?, (1, 0, true));
        let helper = fs::read_to_string(&file)?;
        assert!(helper.contains(r"$\mods\jane doe\new  mod\test.ini\creditinfo = 1"));
        assert!(!helper.contains("Notification"));
        assert_eq!(sync(&root, true)?, (1, 0, false));
        let disabled = p.with_file_name("DISABLED_New  Mod");
        fs::rename(&p, &disabled)?;
        assert_eq!(sync(&root, true)?, (0, 1, true));
        assert!(!file.exists());
        fs::rename(&disabled, &p)?;
        assert_eq!(sync(&root, true)?, (1, 0, true));
        assert_eq!(sync(&root, false)?, (0, 0, true));
        assert!(!file.exists());
        assert_eq!(fs::read_to_string(p.join("test.ini"))?, EXPORT);
        fs::write(&file, format!("{helper}; edited"))?;
        assert!(sync(&root, false).is_err());
        assert!(sync(&root, true).is_err());
        assert_eq!(fs::read_to_string(&file)?, format!("{helper}; edited"));
        Ok(())
    }
}
