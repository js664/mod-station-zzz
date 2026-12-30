//! Resolve dependencies inside the current install's private staging directory.
//! Only archive IDs from the ZZZ catalog can be fetched, never URLs from HTML.
use super::*;
use std::collections::BTreeSet;

fn listed(page: u64, id: u64, md5: &str) -> Result<FileChoice> {
    archive_choices(&profile_data(page)?).into_iter().find(|f| f.id == id && f.checksum.eq_ignore_ascii_case(md5))
        .context("The required file changed on GameBanana. Choose a compatible base outfit.")
}

fn fetch(staging: &Path, file: &FileChoice, tx: &Sender<Msg>, token: &Transfer) -> Result<(PathBuf, Option<textures::Pack>)> {
    token.check()?;
    ensure!(file.checksum.len() == 32 && file.checksum.bytes().all(|b| b.is_ascii_hexdigit()), "Missing dependency checksum");
    let _ = tx.send(Msg::Status(format!("Downloading required file · {}", file.name)));
    let dest = staging.join(format!("dependency-{}", file.id));
    fs::create_dir(&dest)?;
    let path = staging.join(format!("{}.bin", file.id));
    crate::download::run(&path, file, tx, token)?;
    let pack = unpack(&path, &dest, file.name.to_lowercase().ends_with(".zip"), token)?;
    Ok((dest, pack))
}

fn linked_page(profile: &Value) -> Option<u64> {
    let mut ids = BTreeSet::new();
    let mut add = |url: &str| {
        if let Some(id) = url.trim().trim_end_matches('/').strip_prefix("https://gamebanana.com/mods/")
            .and_then(|v| v.parse::<u64>().ok()).filter(|v| *v > 0) {
            ids.insert(id);
        }
    };
    for row in profile["_aRequirements"].as_array().into_iter().flatten() {
        if let Some(url) = row[1].as_str() { add(url); }
    }
    let html = scraper::Html::parse_fragment(profile["_sText"].as_str().unwrap_or_default());
    let text = html.root_element().text().collect::<String>().to_lowercase();
    if ["texture mod for", "texture edit", "requires the", "base mod", "original mod", "requires this", "recolor of", "recolour of"]
        .iter().any(|key| text.contains(key)) {
        for a in html.select(&scraper::Selector::parse("a[href]").ok()?) {
            if let Some(href) = a.value().attr("href") { add(href); }
        }
    }
    (ids.len() == 1).then(|| *ids.first().unwrap())
}

fn tree_entries(tree: &Value, out: &mut BTreeSet<String>) {
    match tree {
        Value::Array(a) => for v in a { tree_entries(v, out); },
        Value::Object(a) => for v in a.values() { tree_entries(v, out); },
        Value::String(s) => {out.insert(s.to_lowercase());}
        _ => {}
    }
}

// Use GameBanana's archive manifest to avoid downloading unrelated options.
// A second possible base always goes back to the manual chooser.
fn discover(page: u64, id: u64, pack: &textures::Pack, token: &Transfer) -> Option<FileChoice> {
    let profile = profile_data(page).ok()?;
    let linked = linked_page(&profile).filter(|other| *other != page);
    let mut candidates = archive_choices(&profile);
    if let Some(other) = linked {
        token.check().ok()?;
        candidates.extend(archive_choices(&profile_data(other).ok()?));
    }
    candidates.retain(|f| f.id != id && f.checksum.len() == 32);
    if candidates.len() > 6 { return None; }
    let mut found = None;
    for file in candidates {
        token.check().ok()?;
        let mut response = client().get(format!("https://gamebanana.com/apiv11/File/{}", file.id))
            .timeout(Duration::from_secs(5)).send().ok()?.error_for_status().ok()?;
        let mut bytes = vec![];
        response.by_ref().take(2_000_001).read_to_end(&mut bytes).ok()?;
        if bytes.len() > 2_000_000 { return None; }
        let info: Value = serde_json::from_slice(&bytes).ok()?;
        if info["_idRow"] != file.id || info["_bIsArchived"] == true {return None;}
        let mut entries = BTreeSet::new();
        tree_entries(&info["_aArchiveFileTree"], &mut entries);
        if entries.iter().any(|n| n.ends_with(".ini") && !n.starts_with("disabled"))
            && pack.names().all(|n| entries.contains(n)) {
            if found.is_some() { return None; }
            found = Some(file);
        }
    }
    found
}

// This author's facial animation fix replaces one component, including
// the obsolete draw, rather than overlaying two active INIs. All paths are
// scoped to the staged copy. The original base is never modified.
fn replace_face(assembled: &Path, patch: &Path, staging: &Path) -> Result<()> {
    let mut matches = WalkDir::new(assembled).into_iter().filter_map(Result::ok)
        .filter(|e| e.file_type().is_dir() && e.file_name() == "9a9780a7");
    let folder = matches.next().context("Base face component missing")?.into_path();
    let new = patch.join("9a9780a7");
    ensure!(matches.next().is_none() && folder.join("9a9780a7.ini").is_file()
        && new.join("9a9780a7.ini").is_file()
        && new.join("75ec3614-BC7_UNORM_SRGB.dds").is_file(), "Incompatible facial animation patch");
    fs::rename(&folder, staging.join("old-face"))?;
    fs::rename(new, folder)?;
    Ok(())
}

pub(super) fn assemble(page: u64, file: &FileChoice, pack: Option<textures::Pack>, payload: &Path,
    local: Option<&str>, agent_dir: &Path, tx: &Sender<Msg>, token: &Transfer) -> Result<(PathBuf, Option<String>)> {
    let staging = payload.parent().context("No staging directory")?;
    if let Some(base) = crate::original_files::prepare_nested(page, file, payload, token, tx)? {
        return Ok((payload.to_owned(), Some(format!("gamebanana:{base}"))));
    }
    let dest = staging.join("variant");
    let belle = page == 549141 && matches!(file.id, 1301253 | 1307318);
    let pack = if belle && file.id == 1307318 {
        let textures = listed(549141, 1301253, "a90d32eeaf9c113d06eeb4b4180fd520")?;
        fetch(staging, &textures, tx, token)?.1.context("Missing Belle texture set")?
    } else if let Some(pack) = pack { pack } else {
        return Ok((payload.to_owned(), None));
    };
    let _ = tx.send(Msg::Status("Matching textures to the outfit…".into()));
    let key = if let Some(key) = local {
        pack.build(agent_dir, Some(key), &dest, token)?;
        key.to_string()
    } else {
        let base = if belle {
            listed(546844, 1294079, "ab2eeb255831974361ddba9dc14258c7")?
        } else if page == 543384 && matches!(file.id, 1291842 | 1291844 | 1289413 | 1289417) {
            listed(542323, 1287198, "4ae7e2b14014c86de9929cbc76ef950c")?
        } else {
            let _ = tx.send(Msg::Status("Looking for the required base outfit…".into()));
            let Some(base) = discover(page, file.id, &pack, token) else {
                token.check()?;
                bail!(textures::CHOOSE);
            };
            base
        };
        let (root, nested) = fetch(staging, &base, tx, token)?;
        ensure!(nested.is_none(), "{}", textures::CHOOSE);
        pack.assemble(&root, &dest, token)?;
        format!("gamebanana:{}", base.id)
    };
    if belle {
        let patch = if file.id == 1307318 {
            payload.to_owned()
        } else {
            let face = listed(549141, 1307318, "505783ae50cabd4257046d8d1473eaa3")?;
            fetch(staging, &face, tx, token)?.0
        };
        token.check()?;
        replace_face(&dest, &patch, staging)?;
    }
    token.check()?;
    Ok((dest, Some(key)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_unambiguous_gamebanana_dependencies() {
        let profile = |html: &str| json!({"_sText":html});
        assert_eq!(linked_page(&profile("Texture mod for <a href='https://gamebanana.com/mods/123'>Base</a>")), Some(123));
        assert_eq!(linked_page(&profile("Base mod <a href='https://unrelated.invalid/mods/123'>link</a>")), None);
        assert_eq!(linked_page(&profile("Base mod <a href='https://gamebanana.com/mods/1'>A</a><a href='https://gamebanana.com/mods/2'>B</a>")), None);
        assert_eq!(linked_page(&profile("Credits <a href='https://gamebanana.com/mods/1'>artist</a>")), None);
    }
}
