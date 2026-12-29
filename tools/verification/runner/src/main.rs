//! Offline fixture runner. The app's repair implementation is compiled directly.
mod guard;
mod tree;

mod skin_settings {
    pub const HELPER: &str = "ModStation-Skin.ini";
}
#[allow(dead_code)]
mod store {
    pub struct FileChoice {
        pub id: u64,
        pub checksum: String,
    }
}
mod collection {
    #[cfg(windows)]
    use std::os::windows::fs::MetadataExt;
    use std::path::Path;
    pub fn active(p: &Path) -> bool {
        !p.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase()
            .starts_with("disabled")
    }
    pub(super) fn clean(p: &Path) -> String {
        let n = p.file_name().unwrap_or_default().to_string_lossy();
        if active(p) {
            n.into_owned()
        } else {
            n[8..].trim_start_matches(['_', ' ', '-']).to_string()
        }
    }
    pub fn key(p: &Path) -> String {
        format!(
            "{}/{}",
            p.parent()
                .and_then(Path::file_name)
                .unwrap_or_default()
                .to_string_lossy(),
            clean(p)
        )
        .to_lowercase()
    }
    pub(super) fn real(p: &Path) -> bool {
        p.symlink_metadata().is_ok_and(|m| {
            #[cfg(windows)]
            if m.file_attributes() & 0x400 != 0 {
                return false;
            }
            m.is_dir()
        })
    }
}

#[allow(dead_code,unused_imports)]
#[rustfmt::skip]
#[path = "../../../../src/repair.rs"]
mod repair;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};
use tree::{Tree, relative, scan};

mod library {
    use super::*;
    use std::sync::OnceLock;

    static PATHS: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();
    pub fn initialize(root: &Path, home: &Path) -> Result<()> {
        PATHS
            .set((root.canonicalize()?, home.canonicalize()?))
            .map_err(|_| anyhow::anyhow!("Already initialized"))
    }
    pub fn root() -> PathBuf {
        PATHS.get().unwrap().0.clone()
    }
    pub fn home() -> PathBuf {
        PATHS.get().unwrap().1.clone()
    }

    pub fn atomic(path: &Path, data: &[u8]) -> Result<()> {
        let parent = path.parent().context("Missing edit directory")?;
        ensure!(
            path.starts_with(root())
                && path.canonicalize()? == path
                && parent.canonicalize()? == parent,
            "Refusing an edit outside the isolated copy"
        );
        guard::open(path)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(data)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }
}

const HELP: &str = "fixture-runner --source PATH --lab NEW_PATH [--tag trial]\n\
    Read local Character/Outfit fixtures, then repair, repeat and roll back fresh copies.\n\
    The lab must not already exist. Only the lab receives writes.";

fn arguments() -> Result<Option<(PathBuf, PathBuf, String)>> {
    let (mut source, mut lab, mut tag) = (None, None, None);
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--help" | "-h") => {
                println!("{HELP}");
                return Ok(None);
            }
            Some("--source") if source.is_none() => {
                source = Some(PathBuf::from(args.next().context(HELP)?))
            }
            Some("--lab") if lab.is_none() => lab = Some(PathBuf::from(args.next().context(HELP)?)),
            Some("--tag") if tag.is_none() => {
                tag = Some(
                    args.next()
                        .context(HELP)?
                        .into_string()
                        .map_err(|_| anyhow::anyhow!("Invalid tag"))?,
                )
            }
            _ => bail!("{HELP}"),
        }
    }
    let tag = tag.unwrap_or_else(|| "trial".to_string());
    guard::name(tag.as_ref())?;
    ensure!(
        !tag.eq_ignore_ascii_case("mods")
            && tag.len() <= 56
            && tag
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
        "Unsafe tag"
    );
    Ok(Some((source.context(HELP)?, lab.context(HELP)?, tag)))
}

fn event(lab: &Path, r: &repair::Report) -> Result<Value> {
    let relative_path = relative(r.path.strip_prefix(lab)?)?;
    ensure!(
        r.path.is_file() && r.path.canonicalize()? == r.path,
        "Missing or redirected report"
    );
    Ok(
        json!({"title":r.title,"references":r.checked,"fixes":r.fixes,"issues":r.issues,
         "verified_draws":r.verified_draws,"optional_draws":r.optional_draws,"meshes":r.meshes.len(),"report":relative_path,
         "applied":r.path.parent().unwrap().join("applied").is_file()}),
    )
}

fn run_batch(lab: &Path, root: &Path, initial: &Tree) -> Result<(Value, String, bool)> {
    let mut records = BTreeMap::<String, Value>::new();
    let mut manifest = String::new();
    let mut ok = true;
    let mut digests = json!({"initial":initial.summary()});
    let mut first = None;
    for phase in ["first", "repeat", "rollback"] {
        repair::with_conflict_index(|| -> Result<()> {
            for rel in initial.packages.keys() {
                let folder = root.join(rel);
                let key = relative(rel)?;
                let history = repair::history(&folder);
                ensure!(
                    history.starts_with(library::home()),
                    "Unexpected history path"
                );
                let record = records
                    .entry(key.clone())
                    .or_insert_with(|| json!({"initial_sha256":initial.packages[rel]}));
                if phase == "rollback" {
                    let mut attempts = Vec::new();
                    while let Some(applied) = repair::latest(&history) {
                        ensure!(attempts.len() < 2, "Unexpected repair history depth");
                        let r = repair::execute(&folder, &history, true, |_, _| {});
                        attempts.push(event(lab, &r)?);
                        if !applied.join("restored").is_file() || applied.join("applied").exists() {
                            ok = false;
                            break;
                        }
                    }
                    record["rollback"] =
                        json!({"attempts":attempts,"remaining":repair::latest(&history).is_some()});
                } else {
                    let r = repair::execute(&folder, &history, false, |_, _| {});
                    let details = event(lab, &r)?;
                    ok &= r.title == "Done" && (r.fixes > 0) == (details["applied"] == true);
                    if phase == "first" {
                        use std::fmt::Write as _;
                        writeln!(
                            manifest,
                            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                            key,
                            r.title,
                            r.checked,
                            r.fixes,
                            r.issues,
                            r.optional_draws,
                            r.meshes.len(),
                            details["report"].as_str().unwrap()
                        )?;
                    } else {
                        ok &= r.fixes == 0;
                    }
                    record[phase] = details;
                }
            }
            Ok(())
        })?;
        let current = scan(root, None, false)?;
        ensure!(
            current.packages.keys().eq(initial.packages.keys()),
            "Outfit set changed"
        );
        for (rel, digest) in &current.packages {
            let record = records.get_mut(&relative(rel)?).unwrap();
            record[phase]["sha256"] = json!(digest);
            if phase == "first" {
                ok &= (digest != &initial.packages[rel]) == (record[phase]["applied"] == true);
            }
        }
        digests[phase] = current.summary();
        match phase {
            "first" => first = Some(current),
            "repeat" => ok &= first.as_ref() == Some(&current),
            "rollback" => ok &= initial == &current,
            _ => unreachable!(),
        }
    }
    let repeated = digests["first"] == digests["repeat"];
    let restored = digests["initial"] == digests["rollback"];
    Ok((
        json!({"copies":digests,"repeat_unchanged":repeated,"rollback_exact":restored,"outfits":records}),
        manifest,
        ok,
    ))
}

fn main() -> Result<()> {
    let Some((source, lab, tag)) = arguments()? else {
        return Ok(());
    };
    let source = guard::directory(&source)?;
    let original = scan(&source, None, true).context("Rejected source")?;
    let lab = guard::new_lab(&source, &lab)?;
    let root = lab.join("Mods");
    let home = lab.join(&tag);
    fs::create_dir(&root)?;
    fs::create_dir(&home)?;
    library::initialize(&root, &home)?;
    let copied = scan(&source, Some(&root), true)?;
    let initial = scan(&root, None, true)?;
    ensure!(
        copied == original && initial == original,
        "Source changed or copy failed verification"
    );
    let batch = run_batch(&lab, &root, &initial);
    let end = scan(&source, None, false).context("Could not verify original files")?;
    let unchanged = original == end;
    let (mut summary, manifest, valid) = batch?;
    summary["tag"] = json!(tag);
    summary["source_before"] = original.summary();
    summary["source_after"] = end.summary();
    summary["originals_unchanged"] = json!(unchanged);
    summary["passed"] = json!(unchanged && valid);
    let mut evidence = File::create_new(lab.join("evidence.json"))?;
    serde_json::to_writer_pretty(&mut evidence, &summary)?;
    evidence.sync_all()?;
    ensure!(
        unchanged,
        "Original file contents or names changed during the run"
    );
    ensure!(
        valid,
        "Run failed the repeat, repair or rollback checks. See evidence.json"
    );
    let mut tsv = File::create_new(lab.join(format!("{tag}.tsv")))?;
    tsv.write_all(manifest.as_bytes())?;
    tsv.sync_all()?;
    println!(
        "Checked {} outfits. Original files unchanged. Repeat and rollback verified.",
        initial.packages.len()
    );
    println!(
        "Wrote {tag}.tsv and evidence.json. Verify draws with --mode installed --lab pointing to this lab."
    );
    Ok(())
}
