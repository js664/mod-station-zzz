//! The early two-color Jane merger reuses the same command lists for three
//! different LODs, splitting each skin draw over two parallel switches.
//! Fold only this known program, then require the normal migration to prove
//! all eight stream sets and every index range before publishing any changes.
use super::*;
use sha2::{Digest, Sha256};

fn materials(part: &str) -> String {
    let base = format!("ResourceJane{part}A");
    let mut text = format!("[CommandListModStationJane{part}Maps]\n");
    for i in 0..2 {
        if i == 0 {
            text += "if $swapvar == 0\n";
        } else {
            text += "else\n";
        }
        text += &format!("    Resource\\ZZMI\\Diffuse = ref {base}Diffuse.{i}\n");
        if part == "Body" {
            text += &format!("    Resource\\ZZMI\\LightMap = ref {base}LightMap.{i}\n");
        }
    }
    text += "endif\n";
    if part == "Hair" {
        text += &format!("Resource\\ZZMI\\LightMap = ref {base}LightMap\n");
    }
    text += &format!(
        "Resource\\ZZMI\\NormalMap = ref {base}NormalMap\nResource\\ZZMI\\MaterialMap = ref {base}MaterialMap\nrun = CommandList\\ZZMI\\SetTextures\n\n"
    );
    text
}

fn compact(text: &str) -> String {
    let mut result = String::new();
    for line in text.lines() {
        let line = line.split(';').next().unwrap().trim();
        if !line.is_empty() {
            result.extend(line.split_ascii_whitespace());
            result.push('\n');
        }
    }
    result.make_ascii_lowercase();
    result
}

// Only the generated texture-only call can accompany a local IB selector.
pub(super) fn maps(model: &Model<'_>, hook: &Section, command: &str) -> bool {
    let part = match (hook.name.as_str(), command) {
        ("textureoverridejanebodya", "commandlistmodstationjanebodymaps") => "Body",
        ("textureoverridejanehaira", "commandlistmodstationjanehairmaps") => "Hair",
        _ => return false,
    };
    model
        .get(command)
        .and_then(|s| model.text(s))
        .is_some_and(|s| compact(s) == compact(&materials(part)))
}

fn program(model: &Model<'_>) -> Option<String> {
    let mut code = String::new();
    let mut keep = String::new();
    let mut logic = String::new();
    let mut count = 0;
    for s in model.all {
        let text = model.text(s)?;
        let name = s.name.as_str();
        if matches!(
            name,
            "constants" | "present" | "keybody" | "keyswap" | "commandlistcreditinfo"
        ) {
            keep += text;
            continue;
        }
        if name.starts_with("resource") {
            if let Some((base, n)) = name.rsplit_once('.')
                && matches!(
                    base,
                    "resourcejanebodyadiffuse" | "resourcejanebodyalightmap"
                )
                && n.parse::<u32>().ok()? > 1
            {
                continue;
            }
            if name != "resourcecreditinfo" {
                let file = s.one("filename")?.0.trim_matches('"');
                if file.ends_with(".dds") {
                    let p = model.dir.join(file).canonicalize().ok()?;
                    if !p.starts_with(model.dir)
                        || !p.is_file()
                        || fs::metadata(p).ok()?.len() < 128
                    {
                        return None;
                    }
                    count += 1;
                }
            }
            keep += text;
            continue;
        }
        logic += &compact(text);
        // Secondary hooks target an obsolete layout and share all the old
        // buffers. Never send the converted streams to those legacy IDs.
        if name.ends_with("lod2")
            || name.ends_with("lod3")
            || ["adiffuse", "anormalmap", "alightmap", "amaterialmap"]
                .iter()
                .any(|k| name.ends_with(k))
        {
            continue;
        }
        if let Some(prefix) = name.strip_prefix("commandlistjane") {
            if prefix.ends_with("blend") {
                continue;
            }
            if let Some(part) = prefix.strip_suffix("position") {
                code += &format!("[{}]\n", s.name);
                for i in 0..4 {
                    if i != 0 {
                        code += "else ";
                    }
                    let resource = format!("resourcejane{part}");
                    let n = model.stream(&format!("{resource}position.{i}"), &[40])?;
                    code += &format!(
                        "if $swapbody == {i}\n    handling = skip\n    vb0 = {resource}position.{i}\n    vb2 = {resource}blend.{i}\n    draw = {n}, 0\n"
                    );
                }
                code += "endif\n\n";
                continue;
            }
        }
        if name.starts_with("textureoverride") && name.ends_with("position") {
            code += &format!(
                "[{name}]\nhash = {}\nrun = {}\n$active = 1\n\n",
                s.value("hash"),
                name.replacen("textureoverride", "commandlist", 1)
            );
        } else if matches!(
            name,
            "textureoverridejanebodya" | "textureoverridejanehaira"
        ) {
            let part = if name.contains("body") {
                "Body"
            } else {
                "Hair"
            };
            code += &format!(
                "[{name}]\nhash = {}\nmatch_first_index = 0\nrun = CommandListJane{part}AIB\nrun = CommandListModStationJane{part}Maps\ndrawindexed = auto\n\n",
                s.value("hash")
            );
            code += &materials(part);
        } else {
            code += text;
        }
    }
    // Fingerprint only the obsolete control flow, never filenames, key
    // assignments, user defaults, resource bytes, comments or whitespace.
    if count != 11
        || format!("{:x}", Sha256::digest(logic.as_bytes()))
            != "35e6b0c060b1cc1c4cb2a973c869274036b957ea9e0ee2477264759355ec9a4b"
        || model.get("keyswap")?.value("$swapvar").replace(' ', "") != "0,1"
        || model.get("keybody")?.value("$swapbody").replace(' ', "") != "0,1,2,3"
    {
        return None;
    }
    let pre = std::str::from_utf8(&model.data[..model.all.first()?.start]).ok()?;
    Some(
        format!("{pre}{keep}\n{code}")
            .replace("\r\n", "\n")
            .replace('\n', model.eol),
    )
}

pub(crate) fn upgrade(
    path: &Path,
    data: &[u8],
    job: &mut Backup,
    report: &mut Report,
) -> Option<Vec<u8>> {
    if !data.windows(8).any(|s| s.eq_ignore_ascii_case(b"06f9bc49")) {
        return None;
    }
    let dir = path.parent()?;
    let all = sections(data);
    let model = Model::new(dir, data, &all, &job.created);
    model.get("commandlistjanebodyblend")?;
    let mut out = program(&model)?.into_bytes();
    let mut staged = Backup {
        edits: vec![],
        created: vec![],
    };
    let mut notes = Report::default();
    let resolved = migrate::upgrade(path, &mut out, &mut staged, &mut notes);
    if resolved.len() != 2 || staged.created.len() != 8 {
        return None;
    }
    let current = sections(&out);
    let after = Model::new(dir, &out, &current, &staged.created);
    for part in ["Jane Body", "Jane Hair"] {
        let p = PROFILES.iter().find(|p| p.label == part)?;
        if !resolved.contains(&p.blend) || !after.variants(p)?.edits.is_empty() {
            return None;
        }
    }
    job.created.extend(staged.created);
    report.fixes += notes.fixes;
    report.draw_fixes += notes.draw_fixes;
    report.lines.push("Change   Jane · rebuilt split body and hair selectors for four presets and bound both color choices locally".into());
    report.lines.extend(notes.lines);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_known_texture_callbacks_are_ignored_by_index_checks() {
        let section = "[TextureOverrideJaneBodyA]\nhash = ba4255a5\n";
        for extra in ["", "drawindexed = auto\n"] {
            let text = format!("{section}{}{extra}", materials("Body"));
            let all = sections(text.as_bytes());
            let m = Model::new(Path::new("."), text.as_bytes(), &all, &[]);
            assert_eq!(
                maps(&m, &all[0], "commandlistmodstationjanebodymaps"),
                extra.is_empty()
            );
            assert!(!maps(&m, &all[0], "commandlistmodstationjanehairmaps"));
        }
    }
}
