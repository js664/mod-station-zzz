use super::*;

// Blend, UV, index, skinned output. A single ID can be shared by unrelated outfits.
static SETS: LazyLock<HashSet<[&str; 4]>> = LazyLock::new(|| {
    include_str!("mesh_data.txt")
        .lines()
        .map(|line| {
            line.split_ascii_whitespace()
                .collect::<Vec<_>>()
                .try_into()
                .unwrap()
        })
        .chain(draws::npc_rows().map(|r| [r[3], r[4], r[5], r[6]]))
        .collect()
});

fn unique<'a>(all: &'a [Section], name: &str) -> Option<&'a Section> {
    let mut it = all.iter().filter(|s| s.name == name);
    let s = it.next()?;
    it.next().is_none().then_some(s)
}
pub(super) fn stream(dir: &Path, s: &Section, stride: u64) -> Option<usize> {
    if s.value("stride").parse::<u64>().ok()? != stride {
        return None;
    }
    let bytes = fs::metadata(local(dir, s)?).ok()?.len();
    (bytes % stride == 0 && bytes > 0 && bytes / stride <= 2_000_000)
        .then_some((bytes / stride) as usize)
}
pub(super) fn index_width(s: &Section) -> Option<usize> {
    match s.value("format").trim_start_matches("dxgi_format_") {
        "r32_uint" => Some(4),
        "r16_uint" => Some(2),
        _ => None,
    }
}
pub(super) fn max_index(dir: &Path, s: &Section, part: &Section) -> Option<usize> {
    let width = index_width(s)?;
    let file = s.value("filename").trim_matches('"');
    if file.contains(':')
        || !Path::new(file)
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let f = dir.join(file).canonicalize().ok()?;
    if !f.starts_with(dir)
        || !(file.ends_with(".ib")
            || (file.ends_with(".buf") || named_buffer(s, file)) && !s.has("stride"))
        || fs::metadata(&f).ok()?.len() > 32_000_000
    {
        return None;
    }
    let bytes = fs::read(f).ok()?;
    max_range(&bytes, width, part)
}
pub(super) fn max_range(bytes: &[u8], width: usize, part: &Section) -> Option<usize> {
    if !matches!(width, 2 | 4) || bytes.len() % (3 * width) != 0 {
        return None;
    }
    let mut high = None;
    // Outfit selectors often reuse the same draw in many mutually exclusive
    // branches. Validate every expression but scan each byte range just once.
    let mut seen = HashSet::new();
    let mut budget = bytes.len().checked_mul(4)?;
    for (_, expr, _) in part.fields.iter().filter(|(k, _, _)| k == "drawindexed") {
        let args = expr.split(',').map(str::trim).collect::<Vec<_>>();
        let range = match args.as_slice() {
            ["auto"] => 0..bytes.len(),
            [count, start, "0"] => {
                let offset = start.parse::<usize>().ok()?.checked_mul(width)?;
                let count = count.parse::<usize>().ok()?;
                if count % 3 != 0 {
                    return None;
                }
                let len = count.checked_mul(width)?;
                offset..offset.checked_add(len)?
            }
            _ => return None,
        };
        let draw = bytes.get(range.clone())?;
        if !seen.insert(range) {
            continue;
        }
        budget = budget.checked_sub(draw.len())?;
        for b in draw.chunks_exact(width) {
            let index = if width == 4 {
                u32::from_le_bytes(b.try_into().unwrap()) as usize
            } else {
                u16::from_le_bytes(b.try_into().unwrap()) as usize
            };
            high = high.max(Some(index));
        }
    }
    high
}
/// Refuse ID-only fixes on assets that cannot represent regular avatar
/// draws. A few old packages explicitly require a custom loader. One
/// outlier or an intentional partial draw is not sufficient evidence.
pub(super) fn nonstandard(path: &Path, all: &[Section]) -> Option<String> {
    use std::io::Read;
    let dir = path.parent()?;
    let ids: HashSet<_> = all
        .iter()
        .filter(|s| {
            s.is_override()
                && s.has("drawindexed")
                && s.fields
                    .iter()
                    .any(|(k, v, _)| k == "drawindexed" && v == "auto")
        })
        .flat_map(|s| s.fields.iter())
        .filter(|(k, v, _)| k == "ib" && v.starts_with("resource"))
        .map(|x| x.1.as_str())
        .collect();
    if ids.is_empty()
        || !all
            .iter()
            .any(|s| s.is_override() && s.has("draw") && s.has("vb2") && s.has("vb0"))
    {
        return None;
    }
    for res in all.iter().filter(|s| {
        ids.contains(s.name.as_str()) && s.value("type") == "buffer" && index_width(s) == Some(4)
    }) {
        if res.has("offset") || res.has("stride") {
            continue;
        }
        let Some(file) = legacy::asset(dir, res, ".ib") else {
            continue;
        };
        let Ok(mut f) = fs::File::open(&file) else {
            continue;
        };
        let mut sample = [0u8; 384];
        let implausible = |chunk: &[u8]| u32::from_le_bytes(chunk.try_into().unwrap()) > 2_000_000;
        if f.read_exact(&mut sample).is_err() || !sample.chunks_exact(4).all(implausible) {
            continue;
        }
        let len = f.metadata().ok()?.len();
        if len > 32_000_000 || len % 12 != 0 {
            continue;
        }
        let bytes = fs::read(file).ok()?;
        if bytes.chunks_exact(4).filter(|v| implausible(v)).count() > bytes.len() / 4 * 95 / 100 {
            return Some(res.value("filename").to_owned());
        }
    }
    None
}

pub(super) fn inspect(
    path: &Path,
    all: &[Section],
    edits: &mut Vec<(Range<usize>, String)>,
    report: &mut Report,
    normalize: bool,
) {
    let dir = path.parent().unwrap();
    for blend in all
        .iter()
        .filter(|s| s.is_override() && s.name.ends_with("blend") && s.has("draw"))
    {
        let stem = blend.name.strip_suffix("blend").unwrap();
        let Some(res) = blend.value("vb0").strip_suffix("position") else {
            continue;
        };
        if !res.starts_with("resource")
            || blend.value("vb2") != format!("{res}blend")
            || unique(all, &blend.name).is_none()
        {
            continue;
        }
        let (Some(uv), Some(limit)) = (
            unique(all, &format!("{stem}texcoord")),
            unique(all, &format!("{stem}vertexlimitraise")),
        ) else {
            continue;
        };
        if report.meshes.contains_key(limit.value("hash")) {
            continue;
        }
        if uv.value("vb1") != format!("{res}texcoord") {
            continue;
        }
        let len =
            |suffix: &str, stride| stream(dir, unique(all, &format!("{res}{suffix}"))?, stride);
        let Some(n) = len("position", 40) else {
            continue;
        };
        let Some(uv_stride) =
            unique(all, uv.value("vb1")).and_then(|res| res.value("stride").parse::<u64>().ok())
        else {
            continue;
        };
        if len("blend", 32) != Some(n) || uv_stride == 0 || len("texcoord", uv_stride) != Some(n) {
            continue;
        }
        let label = stem.trim_start_matches("textureoverride");
        let draw = blend
            .value("draw")
            .split(',')
            .map(str::trim)
            .collect::<Vec<_>>();
        let [count, "0"] = draw.as_slice() else {
            continue;
        };
        let Ok(requested) = count.parse::<usize>() else {
            continue;
        };
        if requested < n {
            report.issue(format!("{label} · Draw uses {count} of {n} vertices. Check for an intentional partial draw."));
            continue;
        }
        let excess = requested > n;
        if excess {
            report.lines.push(format!("Check   {label} · Draw requests {requested} vertices but all three buffers contain {n}."));
        }
        let hash = limit.value("hash");
        let mut high = None;
        let mut valid = true;
        for part in all
            .iter()
            .filter(|s| s.is_override() && s.value("ib").starts_with(res) && s.has("drawindexed"))
        {
            let key = [
                blend.value("hash"),
                uv.value("hash"),
                part.value("hash"),
                hash,
            ];
            if !SETS.contains(&key) || !draws::uv_stride(key, uv_stride) {
                valid = false;
                break;
            }
            let Some(index) = unique(all, part.value("ib")).and_then(|s| max_index(dir, s, part))
            else {
                valid = false;
                break;
            };
            high = high.max(Some(index));
        }
        let Some(index) = high.filter(|_| valid) else {
            if excess {
                report.issue(format!(
                    "{label} · Cannot verify the indexed draws. Draw count left unchanged."
                ));
            }
            continue;
        };
        if index >= n {
            report.issue(format!(
                "{label} · Index {index} exceeds the {n}-vertex mesh. Restore matching mesh files."
            ));
            continue;
        }
        let Some((raw, range)) = limit.one("override_vertex_count") else {
            continue;
        };
        let Ok(current) = raw.parse::<usize>() else {
            continue;
        };
        let Ok(stride) = limit.value("override_byte_stride").parse::<usize>() else {
            continue;
        };
        if !(40..=128).contains(&stride)
            || current == 0
            || all.iter().filter(|s| s.value("hash") == hash).count() != 1
        {
            continue;
        }
        let mut capacity = current;
        if excess {
            // A rounded-up full draw can overrun all three vertex streams.
            // A shorter draw or a larger standalone allocation can be deliberate.
            if index + 1 != n
                || requested != current
                || limit.has("uav_byte_stride")
                || all.iter().any(|other| {
                    other.name != blend.name
                        && other
                            .fields
                            .iter()
                            .any(|(k, v, _)| k == "vb0" && v == blend.value("vb0"))
                })
            {
                report.issue(format!(
                    "{label} · Ambiguous vertex range. Draw count left unchanged."
                ));
                continue;
            }
            if normalize {
                let (expr, span) = blend.one("draw").unwrap();
                let suffix = &expr[count.len()..];
                edits.push((span, format!("{n}{suffix}")));
                edits.push((range.clone(), n.to_string()));
                capacity = n;
            } else {
                report.optional_draws += 1;
                report.lines.push(format!("Optional   {label} · Match draw and limit to {n} vertices. The extra {} may be harmless padding.",requested-n));
            }
        }
        report.lines.push(format!(
            "Mesh   {label} · {n} vertices · highest index {index} · limit {capacity}"
        ));
        if current <= index {
            edits.push((range, n.to_string()));
        }
        // Mirror the verified allocation, never the mod commands.
        report
            .meshes
            .entry(hash.to_owned())
            .and_modify(|v| *v = (*v).max((n, stride)))
            .or_insert((n, stride));
    }
}
const HEADER: &str = "; Switchboard mesh reserve v1\r\n";
fn helper(root: &Path) -> PathBuf {
    let key = history(root)
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_ascii_lowercase();
    root.with_file_name(format!(
        "SwitchboardReserve-{:x}.ini",
        key.bytes()
            .fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64)
                .wrapping_mul(0x100000001b3))
    ))
}
pub fn protected(root: &Path) -> bool {
    let file = helper(root);
    fs::symlink_metadata(&file).is_ok_and(|m| m.is_file() && m.len() < 128_000)
        && fs::read_to_string(file).is_ok_and(|s| s.starts_with(HEADER))
}
pub fn unprotect(root: &Path) -> Result<()> {
    if protected(root) {
        fs::remove_file(helper(root))?
    }
    Ok(())
}
pub fn protect(root: &Path, r: &Report) -> Result<()> {
    ensure!(
        root.is_dir() && !r.meshes.is_empty() && r.title == "Done",
        "Scan the mod first"
    );
    let file = helper(root);
    let mut data = HEADER.to_owned();
    for (hash, (n, stride)) in &r.meshes {
        data += &format!(
            "\r\n[TextureOverrideSBReserve{hash}]\r\nhash = {hash}\r\nmatch_priority = -100\r\noverride_vertex_count = {n}\r\noverride_byte_stride = {stride}\r\n"
        );
    }
    let mut tmp = tempfile::NamedTempFile::new_in(root.parent().unwrap())?;
    tmp.write_all(data.as_bytes())?;
    tmp.persist_noclobber(file)
        .context("Reserve already exists or folder unavailable")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn padded_draw_requires_opt_in_and_rolls_back() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().join("outfit");
        fs::create_dir(&root)?;
        let base = t.path().join("history");
        let mut text = String::from(
            "[TextureOverrideDemoBlend]\nhash=e31a3b5f\nvb0=ResourceDemoPosition\nvb2=ResourceDemoBlend\ndraw=16, 0 ; rounded\n[TextureOverrideDemoTexcoord]\nhash=b3c0a13c\nvb1=ResourceDemoTexcoord\n[TextureOverrideDemoVertexLimitRaise]\nhash=5fdaccd2\noverride_vertex_count=16\noverride_byte_stride=92\n[TextureOverrideDemoA]\nhash=7f32eeae\nib=ResourceDemoAIB\ndrawindexed=3,0,0\n[ResourceDemoAIB]\nformat=R16_UINT\nfilename=test.ib\n[ResourceMenuJacket]\nfilename=Jacket.dds\n",
        );
        fs::write(root.join("test.ib"), [0, 0, 1, 0, 2, 0])?;
        for (kind, stride) in [("Position", 40), ("Blend", 32), ("Texcoord", 20)] {
            text += &format!("[ResourceDemo{kind}]\nstride={stride}\nfilename={kind}.buf\n");
            fs::write(root.join(format!("{kind}.buf")), vec![0; stride * 3])?;
        }
        let ini = root.join("outfit.ini");
        fs::write(&ini, &text)?;
        let run = |fix| execute_with_counts(&root, &base, false, fix, |_, _| {});
        let r = run(false);
        assert_eq!(
            (r.fixes, r.optional_draws, r.issues),
            (0, 1, 0),
            "{:?}",
            r.lines
        );
        assert_eq!(fs::read_to_string(&ini)?, text);
        assert_eq!(run(true).fixes, 2);
        assert!(fs::read_to_string(&ini)?.contains("draw=3, 0 ; rounded"));
        assert_eq!(run(true).fixes, 0);
        execute(&root, &base, true, |_, _| {});
        assert_eq!(fs::read_to_string(&ini)?, text);
        fs::write(
            &ini,
            text.replace("3,0,0", "6,0,0")
                + "\n[CommandListA]\nps-t100=ResourceMenuJacket\n[CustomShaderA]\ncs=missing.hlsl\n",
        )?;
        let r = run(true);
        assert_eq!(r.fixes, 0);
        for term in ["indices", "jacket.dds", "missing.hlsl"] {
            assert!(
                r.lines
                    .iter()
                    .any(|l| l.starts_with("Note") && l.contains(term)),
                "{:?}",
                r.lines
            )
        }
        Ok(())
    }
    #[test]
    fn referenced_indices_only() -> Result<()> {
        let t = tempfile::tempdir()?;
        let dir = t.path().canonicalize()?;
        fs::write(dir.join("test.ib"), [0, 0, 1, 0, 2, 0, 9, 0, 9, 0, 9, 0])?;
        let rows=sections(b"[ResourceA]\nfilename=test.ib\nformat=R16_UINT\n[Test]\ndrawindexed=3,0,0\n[Bad]\ndrawindexed=3,5,0\n[Shift]\ndrawindexed=3,0,1\n");
        assert_eq!(max_index(&dir, &rows[0], &rows[1]), Some(2));
        for part in &rows[2..] {
            assert_eq!(max_index(&dir, &rows[0], part), None);
        }
        Ok(())
    }
    #[test]
    #[ignore = "Uses a local copy of School Day Fashion"]
    fn school_day() -> Result<()> {
        let src = PathBuf::from(std::env::var("SB_BELLE_FIXTURE")?);
        let t = tempfile::tempdir()?;
        let root = t.path().join("Belle").join("School");
        fs::create_dir_all(&root)?;
        for e in fs::read_dir(src)? {
            let e = e?;
            if e.file_type()?.is_file() {
                fs::copy(e.path(), root.join(e.file_name()))?;
            }
        }
        let base = t.path().join("logs");
        let run = |undo| execute(&root, &base, undo, |_, _| {});
        let r = run(false);
        println!("{}", r.lines.join("\n"));
        assert_eq!(r.fixes, 0);
        assert_eq!(r.meshes.get("992d149f"), Some(&(7471, 92)));
        protect(&root, &r)?;
        assert!(protected(&root));
        assert_eq!(
            helper(&root),
            helper(&root.with_file_name("DISABLED_School"))
        );
        assert!(protect(&root, &r).is_err());
        assert!(!fs::read_to_string(helper(&root))?.contains("handling"));
        unprotect(&root)?;
        assert!(!protected(&root));
        let ini = root.join("Belle_Basic.ini");
        let broken = fs::read_to_string(&ini)?.replace(
            "override_vertex_count = 7471",
            "override_vertex_count = 4884",
        );
        fs::write(&ini, &broken)?;
        assert_eq!(run(false).fixes, 1);
        assert!(fs::read_to_string(&ini)?.contains("override_vertex_count = 7471"));
        assert_eq!(run(false).fixes, 0);
        assert!(run(true).title.starts_with("Rolled back"));
        assert_eq!(fs::read_to_string(&ini)?, broken);
        let ib = root.join("Belle_BasicHairA.ib");
        let mut bytes = fs::read(&ib)?;
        bytes[0..4].copy_from_slice(&7471u32.to_le_bytes());
        fs::write(ib, bytes)?;
        let r = run(false);
        assert_eq!(r.fixes, 0);
        assert!(r.issues > 0 && !r.meshes.contains_key("992d149f"));
        Ok(())
    }
}
