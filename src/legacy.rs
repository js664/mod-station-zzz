//! Convert plain legacy ZZMI exports as a unit. Shared texture IDs are
//! ambiguous globally, so identify the mesh, slot and local files together.
use super::*;

struct Profile {
    stem: &'static str,
    position: &'static str,
    blend: &'static str,
    uv: &'static str,
    output: &'static str,
    ib: &'static str,
    parts: &'static [(&'static str, usize)],
    maps: &'static [(&'static str, &'static str)],
}
const PROFILES: &[Profile] = &[
    Profile {
        stem: "AnbyHair",
        position: "9af848eb",
        blend: "313933a0",
        uv: "496a781d",
        output: "91ffb01c",
        ib: "5c0240db",
        parts: &[("A", 0)],
        maps: &[
            ("Diffuse", "6ea0023c"),
            ("NormalMap", "20890a00"),
            ("LightMap", "057f3c55"),
            ("MaterialMap", "790278b4"),
        ],
    },
    Profile {
        stem: "AnbyBody",
        position: "1c9533eb",
        blend: "137cbdbe",
        uv: "a33e8b5e",
        output: "45b2509c",
        ib: "4816de84",
        parts: &[("A", 0), ("B", 56634)],
        maps: &[
            ("Diffuse", "215ff74d"),
            ("NormalMap", "19226ead"),
            ("LightMap", "59b123c2"),
            ("MaterialMap", "ccca3b8e"),
        ],
    },
    Profile {
        stem: "AnbyHead",
        position: "",
        blend: "",
        uv: "",
        output: "",
        ib: "19df8e84",
        parts: &[("A", 0), ("B", 8442)],
        maps: &[("Diffuse", "2a29cb9b")],
    },
];

pub(super) fn asset(dir: &Path, s: &Section, ext: &str) -> Option<PathBuf> {
    let file = s.value("filename");
    if file.contains(':')
        || !file.ends_with(ext)
        || !Path::new(file)
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let path = dir.join(file).canonicalize().ok()?;
    (path.starts_with(dir) && path.is_file()).then_some(path)
}

fn convert(dir: &Path, data: &[u8], p: &Profile) -> Option<Vec<u8>> {
    use std::io::Read;
    let input = std::str::from_utf8(data).ok()?;
    let stem = p.stem;
    let face = p.position.is_empty();
    let prefix = format!("textureoverride{}", stem.to_lowercase());
    if !input
        .to_ascii_lowercase()
        .contains(&format!("[{prefix}ib]"))
    {
        return None;
    }
    let all = sections(data);
    let get = |name: &str| {
        let mut found = all.iter().filter(|s| s.name.eq_ignore_ascii_case(name));
        let s = found.next()?;
        found.next().is_none().then_some(s)
    };
    let res = |suffix: &str| get(&format!("Resource{stem}{suffix}"));
    let mut old = HashSet::new();
    let mut section = |suffix: &str, keys: &[&str]| {
        let s = if suffix.starts_with(".") {
            get(&format!("textureoverrideanby{suffix}"))?
        } else {
            get(&format!("{prefix}{suffix}"))?
        };
        if s.fields.len() != keys.len() || !keys.iter().all(|key| s.one(key).is_some()) {
            return None;
        }
        old.insert(s.name.clone());
        Some(s)
    };
    let base = section(
        "IB",
        if face {
            &["hash", "handling", "run", "drawindexed"]
        } else {
            &["hash", "handling", "drawindexed"]
        },
    )?;
    if base.value("hash") != p.ib
        || base.value("handling") != "skip"
        || base.value("drawindexed") != "auto"
        || face && base.value("run") != "commandlistskintexture"
    {
        return None;
    }
    let vertices = mesh::stream(dir, res("Position")?, 40)?;
    if mesh::stream(dir, res("Blend")?, 32)? != vertices
        || mesh::stream(dir, res("Texcoord")?, if face { 28 } else { 20 })? != vertices
    {
        return None;
    }
    let mut output = String::new();
    if !face {
        let pos = section("Position", &["hash", "handling", "vb0", "vb2", "draw"])?;
        let uv = section("Texcoord", &["hash", "vb1"])?;
        let limit = section("VertexLimitRaise", &["hash"])?;
        if pos.value("hash") != p.position
            || pos.value("handling") != "skip"
            || pos.value("draw").replace(' ', "") != format!("{vertices},0")
            || pos.value("vb0") != res("Position")?.name
            || pos.value("vb2") != res("Blend")?.name
            || uv.value("hash") != p.uv
            || uv.value("vb1") != res("Texcoord")?.name
            || limit.value("hash") != p.output
            || all.iter().any(|s| s.value("hash") == p.blend)
        {
            return None;
        }
        output += &format!(
            "[TextureOverride{stem}Blend]\nhash = {}\nhandling = skip\nvb2 = Resource{stem}Blend\nif DRAW_TYPE == 1\n    vb0 = Resource{stem}Position\n    draw = {vertices}, 0\nendif\n\n[TextureOverride{stem}Texcoord]\nhash = {}\nvb1 = Resource{stem}Texcoord\n\n[TextureOverride{stem}VertexLimitRaise]\nhash = {}\noverride_vertex_count = {vertices}\noverride_byte_stride = 40\n\n",
            p.blend, p.uv, p.output
        );
    }
    let mut slots = String::new();
    for &(role, id) in p.maps {
        let suffix = format!("A{role}");
        let s = section(&suffix, &["hash", "this"])?;
        let hash = s.value("hash");
        let texture = res(&suffix)?;
        if !(hash == id
            || RULES.get(hash).is_some_and(|r| r.0 == id)
            || (face && hash == "2a23f612"))
            || s.value("this") != texture.name
        {
            return None;
        }
        let mut file = fs::File::open(asset(dir, texture, ".dds")?).ok()?;
        let mut header = [0; 128];
        file.read_exact(&mut header).ok()?;
        if &header[..8] != b"DDS |\0\0\0" || file.metadata().ok()?.len() <= 128 {
            return None;
        }
        slots += &format!("Resource\\ZZMI\\{role} = ref Resource{stem}{suffix}\n");
    }
    if face {
        let alias = section(".HeadA.Diffuse.1024", &["hash", "this"])?;
        if !matches!(alias.value("hash"), "2a23f612" | "cc114f4f" | "692c6d2b")
            || alias.value("this") != res("ADiffuse")?.name
        {
            return None;
        }
    }
    let mut high = 0;
    for &(part, offset) in p.parts {
        let s = section(part, &["hash", "match_first_index", "ib", "run"])?;
        let ib = res(&format!("{part}IB"))?;
        if !(s.value("hash") == p.ib || face && part == "A" && s.value("hash") == "2a23f612")
            || s.value("match_first_index") != offset.to_string()
            || s.value("ib") != ib.name
            || s.value("run") != "commandlistskintexture"
            || ib.value("format") != "dxgi_format_r32_uint"
        {
            return None;
        }
        let count = fs::metadata(asset(dir, ib, ".ib")?).ok()?.len() / 4;
        if face && count != if part == "A" { 8442 } else { 1086 } {
            return None;
        }
        high = high.max(mesh::max_index(dir, ib, base)?);
        output += &format!(
            "[TextureOverride{stem}{part}]\nhash = {}\nmatch_first_index = {offset}\nhandling = skip\nib = Resource{stem}{part}IB\n",
            p.ib
        );
        if !face || part == "A" {
            output += &slots;
            output += "run = CommandList\\ZZMI\\SetTextures\n";
        }
        output += &format!("drawindexed = {count}, 0, 0\n\n");
    }
    if high + 1 != vertices || (face && vertices != 2214) {
        return None;
    }
    // Never fold an extra pass, custom condition or command into the template.
    if all.iter().any(|s| {
        !old.contains(&s.name)
            && (s.name.starts_with(&prefix)
                || s.value("hash") == p.ib
                || s.name == format!("{prefix}blend"))
    }) {
        return None;
    }
    let mut out = String::new();
    let mut replacing = false;
    let mut emitted = false;
    for raw in input.split_inclusive('\n') {
        let line = raw.split(';').next()?.trim_start_matches('\u{feff}').trim();
        if let Some(name) = line.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
            replacing = old.contains(&name.trim().to_ascii_lowercase());
            if replacing && !emitted {
                if raw.starts_with('\u{feff}') {
                    out.push('\u{feff}')
                }
                if input.contains("\r\n") {
                    out += &output.replace('\n', "\r\n")
                } else {
                    out += &output
                }
                emitted = true;
            }
        } else if replacing
            && !line.is_empty()
            && (!line.contains('=') || line.to_ascii_lowercase().starts_with("if "))
        {
            return None;
        }
        if !replacing || line.is_empty() {
            out += raw
        }
    }
    emitted.then(|| out.into_bytes())
}

pub(super) fn upgrade(path: &Path, original: &[u8], report: &mut Report) -> Option<Vec<u8>> {
    let mut changed = None;
    for p in PROFILES {
        if let Some(data) = convert(path.parent()?, changed.as_deref().unwrap_or(original), p) {
            report.lines.push(format!(
                "Change   {} · {} · Scoped textures and indexed draws to mesh {}",
                path.file_name()?.to_string_lossy(),
                p.stem,
                p.ib
            ));
            report.fixes += 1;
            changed = Some(data)
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Uses a local backup of Anby Drip"]
    fn legacy_anby() -> Result<()> {
        let src = PathBuf::from(std::env::var("ANBY_SAMPLE")?).join("AnbyMod");
        let t = tempfile::tempdir()?;
        let root = t.path().join("Anby Demara/Drip");
        let logs = t.path().join("logs");
        fs::create_dir_all(&root)?;
        for e in fs::read_dir(&src)? {
            let e = e?;
            if e.file_type()?.is_file() {
                fs::copy(e.path(), root.join(e.file_name()))?;
            }
        }
        let run = |undo| execute(&root, &logs, undo, |_, _| {});
        let r = run(false);
        println!("{}", r.lines.join("\n"));
        assert_eq!(r.title, "Done");
        assert_eq!((r.fixes, r.issues), (3, 0));
        assert_eq!(r.meshes.len(), 2);
        let body = fs::read_to_string(root.join("Anby.ini"))?;
        let head = fs::read_to_string(root.join("AnbyHead.ini"))?;
        assert!(
            body.contains("drawindexed = 48141, 0, 0") && body.contains("drawindexed = 6, 0, 0")
        );
        assert!(
            head.contains("drawindexed = 8442, 0, 0") && head.contains("drawindexed = 1086, 0, 0")
        );
        assert_eq!(head.matches("hash = 19df8e84").count(), 2);
        assert!(head.contains(r"Resource\ZZMI\Diffuse = ref ResourceAnbyHeadADiffuse"));
        assert!(!flagged(body.as_bytes()) && !flagged(head.as_bytes()));
        assert!(!body.contains("hash = ebac056e"));
        assert_eq!(body.matches(r"Resource\ZZMI\NormalMap").count(), 3);
        let repeat = run(false);
        assert_eq!((repeat.fixes, repeat.issues), (0, 0));
        assert!(run(true).title.starts_with("Rolled back"));
        for f in ["Anby.ini", "AnbyHead.ini"] {
            assert_eq!(fs::read(root.join(f))?, fs::read(src.join(f))?);
        }
        let full = root.canonicalize()?;
        let text = fs::read_to_string(src.join("Anby.ini"))?;
        let custom = text.replace("draw = 3713,0", "if $custom\ndraw = 3713,0\nendif");
        assert!(convert(&full, custom.as_bytes(), &PROFILES[0]).is_none());
        let stale = text
            .replace("057f3c55", "b54f2a3d")
            .replace("790278b4", "2899edd0");
        assert!(convert(&full, stale.as_bytes(), &PROFILES[0]).is_some());
        fs::write(root.join("AnbyBodyB.ib"), [255; 24])?;
        assert!(convert(&full, text.as_bytes(), &PROFILES[1]).is_none());
        Ok(())
    }
}
