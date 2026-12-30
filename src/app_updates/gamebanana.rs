use super::{LIMIT, Offer, SETUP, VERSION, Version, eligible};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::io::{Cursor, Read};
use std::time::Duration;

pub(super) fn tool_id(value: &str) -> Result<u64> {
    value
        .parse::<u64>()
        .ok()
        .filter(|id| *id != 0)
        .context("GameBanana updates aren’t configured in this build.")
}

fn is_mirror(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path().starts_with("/tools/")
        && url.host_str().is_some_and(|host| {
            host == "files.gamebanana.com"
                || host
                    .strip_prefix("filecache")
                    .and_then(|s| s.strip_suffix(".gamebanana.com"))
                    .is_some_and(|digits| {
                        !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit())
                    })
        })
}

fn fetch(url: String, limit: u64, allow_mirrors: bool) -> Result<Vec<u8>> {
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .user_agent("ModStation-Update")
        .timeout(Duration::from_secs(120))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if allow_mirrors && attempt.previous().len() <= 5 && is_mirror(attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("Unexpected GameBanana update redirect")
            }
        }))
        .build()?;
    let mut bytes = vec![];
    client
        .get(url)
        .send()?
        .error_for_status()?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit,
        "GameBanana response too large."
    );
    Ok(bytes)
}

pub(super) fn check(value: &str) -> Result<Result<Option<Offer>>> {
    let id = tool_id(value)?;
    let bytes = fetch(
        format!("https://gamebanana.com/apiv11/Tool/{id}/ProfilePage"),
        4 * 1024 * 1024,
        false,
    )?;
    Ok(parse(&bytes, id))
}

fn parse(bytes: &[u8], id: u64) -> Result<Option<Offer>> {
    let page: Value = serde_json::from_slice(bytes)?;
    ensure!(
        page["_idRow"].as_u64() == Some(id)
            && page["_aGame"]["_idRow"] == 19567
            && page["_bIsTrashed"] == false
            && page["_bIsWithheld"] == false,
        "Unexpected GameBanana tool."
    );
    let installed = Version::parse(VERSION)?;
    let files = page["_aFiles"]
        .as_array()
        .context("No GameBanana files available.")?;
    // GameBanana renames uploads. Use the file's version and description fields.
    let (version, file) = files
        .iter()
        .filter(|f| f["_bIsArchived"] == false)
        .filter(|f| {
            f["_sFile"]
                .as_str()
                .is_some_and(|s| s.to_ascii_lowercase().ends_with(".zip"))
        })
        .filter_map(|f| {
            let tag = f["_sVersion"].as_str()?.trim();
            let version = Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()?;
            eligible(&installed, &version, !version.pre.is_empty()).then_some((version, f))
        })
        .max_by_key(|(v, _)| v.clone())
        .context("No compatible GameBanana release has been published yet.")?;
    if version <= installed {
        return Ok(None);
    }
    ensure!(
        file["_sAnalysisState"] == "done"
            && file["_sAnalysisResult"] == "ok"
            && file["_sAvState"] == "done"
            && file["_sAvResult"] == "clean",
        "GameBanana has not cleared this update. Installation stopped."
    );
    let id = file["_idRow"].as_u64().unwrap_or_default();
    let size = file["_nFilesize"].as_u64().unwrap_or_default();
    ensure!(
        id > 0 && (1..=LIMIT).contains(&size),
        "Invalid GameBanana update metadata."
    );
    let description = file["_sDescription"].as_str().unwrap_or_default().trim();
    let (checksum, notes) = description
        .split_once(char::is_whitespace)
        .unwrap_or((description, ""));
    let sha = checksum
        .strip_prefix("sha256:")
        .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .context("Missing or invalid installer SHA-256 on GameBanana.")?;
    Ok(Some(Offer {
        version,
        id,
        size,
        zipped: true,
        sha: sha.to_ascii_lowercase(),
        notes: notes.trim().chars().take(12000).collect(),
    }))
}

pub(super) fn download(offer: &Offer) -> Result<Vec<u8>> {
    let bytes = fetch(
        format!("https://gamebanana.com/dl/{}", offer.id),
        offer.size,
        true,
    )?;
    ensure!(
        bytes.len() as u64 == offer.size,
        "Incomplete GameBanana update."
    );
    extract(&bytes)
}

fn extract(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    ensure!(
        archive.len() == 1,
        "Expected a single GameBanana installer."
    );
    let file = archive.by_index(0)?;
    let size = file.size();
    ensure!(
        file.name() == SETUP && file.is_file() && (1..=LIMIT).contains(&size),
        "Invalid GameBanana installer package."
    );
    let mut data = vec![];
    file.take(size + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 == size, "Invalid installer size.");
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_updates::verify;
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use std::io::Write;

    fn package(name: &str) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"MZsetup").unwrap();
        zip.finish().unwrap().into_inner()
    }

    fn fixture() -> Value {
        json!({
            "_idRow": 200, "_aGame": {"_idRow": 19567},
            "_bIsTrashed": false, "_bIsWithheld": false,
            "_aFiles": [{
                "_idRow": 1234, "_sFile": "installer_1234.zip",
                "_sVersion": "v99.0.0", "_nFilesize": package(SETUP).len(),
                "_sDownloadUrl": "https://example.org/untrusted",
                "_bIsArchived": false, "_sAvState": "done", "_sAvResult": "clean",
                "_sAnalysisState": "done", "_sAnalysisResult": "ok",
                "_sDescription": format!("sha256:{:x} Patch notes", Sha256::digest(b"MZsetup"))
            }]
        })
    }

    #[test]
    fn gamebanana_verifies_inner_exe_and_rejects_bad_paths() {
        let offer = parse(fixture().to_string().as_bytes(), 200)
            .unwrap()
            .unwrap();
        assert_eq!(offer.id, 1234);
        assert!(offer.zipped);
        assert_eq!(offer.notes, "Patch notes");
        assert!(verify(&offer, &extract(&package(SETUP)).unwrap()).is_ok());
        assert!(verify(&offer, b"MZbogus").is_err());
        assert!(extract(&package("../ModStation-Setup.exe")).is_err());
        assert!(extract(&package("setup.exe")).is_err());
    }

    #[test]
    fn gamebanana_requires_clean_active_release_and_pinned_listing() {
        assert!(check("0").is_err());
        assert!(check("invalid").is_err());
        assert!(parse(fixture().to_string().as_bytes(), 201).is_err());
        for (field, value) in [
            ("_sAvResult", json!("unknown")),
            ("_sAnalysisState", json!("pending")),
            ("_bIsArchived", json!(true)),
            ("_sDescription", json!("sha256:bad")),
            ("_nFilesize", json!(LIMIT + 1)),
            ("_sVersion", json!("99.0.0-alpha.1")),
        ] {
            let mut page = fixture();
            page["_aFiles"][0][field] = value;
            assert!(parse(page.to_string().as_bytes(), 200).is_err(), "{field}");
        }
        let mut page = fixture();
        page["_aFiles"][0]["_sVersion"] = json!("0.0.1");
        assert!(parse(page.to_string().as_bytes(), 200).unwrap().is_none());
    }

    #[test]
    fn only_trusted_gamebanana_mirrors() {
        let allowed = |s: &str| is_mirror(&reqwest::Url::parse(s).unwrap());
        assert!(allowed("https://files.gamebanana.com/tools/a.zip"));
        assert!(allowed("https://filecache42.gamebanana.com/tools/a.zip"));
        assert!(!allowed(
            "https://filecache42.gamebanana.com.example.com/tools/a.zip"
        ));
        assert!(!allowed("https://files.gamebanana.com/mods/a.zip"));
        assert!(!allowed("http://files.gamebanana.com/tools/a.zip"));
        assert!(!allowed("https://files.gamebanana.com:8443/tools/a.zip"));
    }
}
