//! Older exporters bind Position and Blend together on the position hash.
//! Convert only a complete, verified draw with a dormant vertex-limit section.
use super::*;

// Position, blend, UV, IB, skinned output, allowed first indices.
pub(super) static PROFILES: LazyLock<Vec<[&str; 6]>> = LazyLock::new(|| {
    include_str!("position_data.txt")
        .lines()
        .map(|line| {
            line.split_ascii_whitespace()
                .collect::<Vec<_>>()
                .try_into()
                .unwrap()
        })
        .chain(draws::npc_rows().map(|r| [r[2], r[3], r[4], r[5], r[6], r[9]]))
        .collect()
});

fn span(all: &[Section], s: &Section, len: usize) -> Range<usize> {
    s.start
        ..all
            .iter()
            .find(|x| x.start > s.start)
            .map_or(len, |x| x.start)
}

fn bare(data: &[u8], all: &[Section], s: &Section) -> Option<()> {
    // The INI field parser deliberately ignores branches and bare commands.
    // Never discard them while rewriting a section.
    let text = std::str::from_utf8(&data[span(all, s, data.len())]).ok()?;
    let lines = text
        .lines()
        .skip(1)
        .map(|l| l.split(';').next().unwrap().trim())
        .filter(|l| !l.is_empty());
    (lines.count() == s.fields.len()).then_some(())
}

pub(super) fn candidate(s: &Section) -> bool {
    s.name.starts_with("textureoverride")
        && s.name.ends_with("position")
        && s.has("draw")
        && s.has("vb2")
        && s.value("handling") == "skip"
}

struct Patch<'a> {
    edits: Vec<(Range<usize>, String)>,
    blend: &'a str,
    output: &'a str,
    count: usize,
}

fn prepare<'a>(
    dir: &Path,
    data: &[u8],
    all: &'a [Section],
    pos: &Section,
    limit: &'a Section,
    staged: &[(PathBuf, Vec<u8>)],
) -> Option<Patch<'a>> {
    let stem = pos.name.strip_suffix("position")?;
    let resource = pos.value("vb0").strip_suffix("position")?;
    if !resource.starts_with("resource")
        || resource.len() <= 8
        || pos.value("vb2") != format!("{resource}blend")
        || !resource
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return None;
    }
    let find = |name: &str| {
        let mut matches = all.iter().filter(|x| x.name == name);
        let x = matches.next()?;
        matches.next().is_none().then_some(x)
    };
    find(&pos.name)?;
    find(&limit.name)?;
    let uv = find(&format!("{stem}texcoord"))?;
    let ib = find(&format!("{stem}ib"))?;
    let inherited = ib.value("drawindexed") == "auto";
    if uv.value("vb1") != format!("{resource}texcoord")
        || ib.value("handling") != "skip"
        || ib.fields.len() != 2 + usize::from(inherited)
        || limit.fields.len() != 1
        || uv.fields.len() != 2
    {
        return None;
    }
    for s in [pos, limit, uv, ib] {
        bare(data, all, s)?;
    }
    let active = pos.has("$active");
    if pos.fields.len() != 5 + usize::from(active) || (active && pos.value("$active") != "1") {
        return None;
    }
    let output = limit.value("hash");
    let mut profiles = PROFILES.iter().filter(|p| {
        p[0] == pos.value("hash")
            && p[2] == uv.value("hash")
            && p[3] == ib.value("hash")
            && p[4] == output
    });
    let profile = profiles.next()?;
    let blend = profile[1];
    if profiles.next().is_some()
        || all.iter().any(|x| {
            x.name == format!("{stem}blend")
                || x.value("hash") == blend
                || (x.start != pos.start
                    && (x.value("hash") == pos.value("hash") || x.value("vb0") == pos.value("vb0")))
                || (x.start != limit.start && x.value("hash") == output)
        })
    {
        return None;
    }
    let n = mesh::stream(dir, find(pos.value("vb0"))?, 40)?;
    let tex = find(uv.value("vb1"))?;
    let stride = tex.value("stride").parse::<u64>().ok()?;
    if !draws::uv_stride([blend, profile[2], profile[3], output], stride)
        || !(mesh::stream(dir, tex, stride) == Some(n)
            || staged.iter().any(|(file, bytes)| {
                file.parent() == Some(dir)
                    && file
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.eq_ignore_ascii_case(tex.value("filename")))
                    && bytes.len() == n * stride as usize
            }))
        || mesh::stream(dir, find(pos.value("vb2"))?, 32) != Some(n)
        || pos.value("draw").replace([' ', '\t'], "") != format!("{n},0")
    {
        return None;
    }
    let eol = if data.windows(2).any(|s| s == b"\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut edits = Vec::new();
    let mut seen = HashSet::new();
    if inherited {
        let start = ib.one("drawindexed")?.1.start;
        let line = data[..start].iter().rposition(|&b| b == 10)? + 1;
        edits.push((
            line..line,
            "; Switchboard moved this draw to each verified part · ".to_owned(),
        ));
    }
    let mut high = None;
    for part in all
        .iter()
        .filter(|x| x.value("hash") == ib.value("hash") && x.start != ib.start)
    {
        if !part.name.starts_with(stem)
            || part.has("drawindexed") == inherited
            || !seen.insert(part.value("match_first_index"))
            || !profile[5]
                .split(',')
                .any(|i| i == part.value("match_first_index"))
            || part.has("match_last_index")
            || part.has("match_index_count")
            || !part.value("ib").starts_with(resource)
            || !part.value("ib").ends_with("ib")
        {
            return None;
        }
        let resource_ib = find(part.value("ib"))?;
        let index = mesh::max_index(dir, resource_ib, if inherited { ib } else { part })?;
        if inherited {
            // Earlier XXMI exports put "auto" on a shared IB section. Resolve
            // the actual local IB before issuing exactly one draw per part.
            bare(data, all, part)?;
            if part.fields.iter().any(|(k, v, _)| match k.as_str() {
                "hash" | "match_first_index" | "ib" => false,
                "run" => v != "commandlistskintexture" && v != r"commandlist\zzmi\settextures",
                _ => !k.starts_with(r"resource\zzmi\") || !v.starts_with("ref resource"),
            }) {
                return None;
            }
            let width = match resource_ib
                .value("format")
                .trim_start_matches("dxgi_format_")
            {
                "r16_uint" => 2,
                "r32_uint" => 4,
                _ => return None,
            };
            let count = fs::metadata(dir.join(resource_ib.value("filename")))
                .ok()?
                .len()
                / width;
            if count == 0 {
                return None;
            }
            let at = span(all, part, data.len()).end;
            edits.push((
                at..at,
                format!("{eol}drawindexed = {count}, 0, 0{eol}{eol}"),
            ));
        }
        high = high.max(Some(index));
    }
    if high?.checked_add(1)? != n || (inherited && profile[5].split(',').count() != seen.len()) {
        return None;
    }
    let head = span(all, pos, data.len());
    let mut replacement = String::new();
    if data[head.clone()].starts_with(&[239, 187, 191]) {
        replacement.push('\u{feff}')
    }
    let name = std::str::from_utf8(&data[head.clone()])
        .ok()?
        .lines()
        .next()?
        .split(']')
        .next()?
        .split('[')
        .nth(1)?
        .trim();
    let prefix = name.get(..name.len().checked_sub("position".len())?)?;
    let binding = |key| std::str::from_utf8(&data[pos.one(key)?.1]).ok();
    replacement += &format!(
        "[{prefix}Blend]{eol}hash = {blend}{eol}handling = skip{eol}if DRAW_TYPE == 2 || DRAW_TYPE == 4{eol}    vb1 = {}{eol}    vb2 = {}{eol}    checktextureoverride = ib{eol}elif DRAW_TYPE == 1{eol}    vb2 = {}{eol}    vb0 = {}{eol}    draw = {n}, 0{eol}endif{eol}",
        std::str::from_utf8(&data[uv.one("vb1")?.1]).ok()?,
        binding("vb2")?,
        binding("vb2")?,
        binding("vb0")?
    );
    if active {
        replacement += &format!("$active = 1{eol}")
    }
    for line in std::str::from_utf8(&data[head.clone()]).ok()?.lines() {
        if let Some((_, comment)) = line.split_once(';') {
            replacement += &format!(";{comment}{eol}")
        }
    }
    replacement += eol;
    let end = span(all, limit, data.len()).end;
    let settings =
        format!("{eol}override_vertex_count = {n}{eol}override_byte_stride = 40{eol}{eol}");
    edits.extend([(head, replacement), (end..end, settings)]);
    Some(Patch {
        edits,
        blend,
        output,
        count: n,
    })
}

pub(super) fn handles(
    dir: &Path,
    data: &[u8],
    all: &[Section],
    pos: &Section,
    limit: &Section,
    staged: &[(PathBuf, Vec<u8>)],
) -> bool {
    candidate(pos)
        && pos
            .name
            .strip_suffix("position")
            .is_some_and(|stem| limit.name == format!("{stem}vertexlimitraise"))
        && prepare(dir, data, all, pos, limit, staged).is_some()
}

pub(super) fn apply(
    path: &Path,
    data: &mut Vec<u8>,
    report: &mut Report,
    staged: &[(PathBuf, Vec<u8>)],
) {
    let all = sections(data);
    let mut edits = Vec::new();
    for pos in all.iter().filter(|s| candidate(s)) {
        let stem = pos.name.strip_suffix("position").unwrap();
        let Some(limit) = all
            .iter()
            .find(|x| x.name == format!("{stem}vertexlimitraise"))
        else {
            continue;
        };
        if limit.has("override_vertex_count") {
            continue;
        }
        let label = stem.trim_start_matches("textureoverride");
        if let Some(patch) = prepare(path.parent().unwrap(), data, &all, pos, limit, staged) {
            report.lines.push(format!("Change   {label} · Position {} → Blend {} · restored limit of {} vertices at stride 40",pos.value("hash"),patch.blend,patch.count));
            report
                .meshes
                .insert(patch.output.to_owned(), (patch.count, 40));
            report.fixes += 1;
            report.draw_fixes += 1;
            edits.extend(patch.edits)
        } else {
            report.issue(format!("{label} · Legacy position draw has no active vertex limit. Could not verify its streams and draw commands."))
        }
    }
    edits.sort_by_key(|e| (e.0.start, e.0.end));
    for (range, replacement) in edits.into_iter().rev() {
        data.splice(range, replacement.bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Result<(tempfile::TempDir, PathBuf, String)> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("mod");
        fs::create_dir(&root)?;
        let ini = root.join("Body.ini");
        let mut src = String::from(
            "[TextureOverrideBodyPosition]\nhash = 28b188d4\nhandling = skip\nvb0 = ResourceBodyPosition\nvb2 = ResourceBodyBlend\ndraw = 6,0\n$active = 1\n[TextureOverrideBodyTexcoord]\nhash = 38b31082\nvb1 = ResourceBodyTexcoord\n[TextureOverrideBodyVertexLimitRaise]\nhash = 2c856fbc\n; override_vertex_count = 6\n; override_byte_stride = 100\n[TextureOverrideBodyIB]\nhash = 3afb3865\nhandling = skip\n[TextureOverrideBodyA]\nhash = 3afb3865\nmatch_first_index = 0\nib = ResourceBodyAIB\nif $body == 0\n drawindexed = 3, 0, 0\nelse\n drawindexed = 3, 3, 0\nendif\n[ResourceBodyAIB]\nformat = DXGI_FORMAT_R32_UINT\nfilename = BodyA.ib\n",
        );
        for (name, stride) in [("Position", 40), ("Blend", 32), ("Texcoord", 28)] {
            src += &format!("[ResourceBody{name}]\nstride = {stride}\nfilename = Body{name}.buf\n");
            fs::write(root.join(format!("Body{name}.buf")), vec![0; stride * 6])?;
        }
        fs::write(
            root.join("BodyA.ib"),
            (0..6u32).flat_map(u32::to_le_bytes).collect::<Vec<_>>(),
        )?;
        Ok((temp, ini, src.replace('\n', "\r\n")))
    }
    #[test]
    fn npc_16_byte_uv_requires_complete_reference_and_bounded_draw() -> Result<()> {
        let (temp, ini, src) = fixture()?;
        let root = ini.parent().unwrap();
        let base = temp.path().join("history");
        let body = src
            .replace("28b188d4", "67b612e2")
            .replace("38b31082", "a0689190")
            .replace("2c856fbc", "2ebdbddf")
            .replace("3afb3865", "f0c684ab")
            .replace("draw = 6,0", "draw = 60000,0");
        let run = |undo| execute(root, &base, undo, |_, _| {});
        fs::write(&ini, &body)?;
        assert_eq!(run(false).fixes, 0, "wrong NPC UV layout");
        fs::write(root.join("BodyTexcoord.buf"), vec![0; 16 * 6])?;
        let input = body.replace("stride = 28", "stride = 16");
        fs::write(&ini, &input)?;
        let r = run(false);
        assert!(r.fixes > 0, "{:?}", r.lines);
        assert_eq!(r.meshes["2ebdbddf"].0, 6);
        let after = fs::read_to_string(&ini)?;
        assert!(after.contains("hash = cf8527d6") && after.contains("draw = 6, 0"));
        assert_eq!(run(false).fixes, 0);
        assert!(run(true).title.starts_with("Rolled back"));
        assert_eq!(fs::read_to_string(&ini)?, input);
        assert!(!draws::uv_stride(
            ["e31a3b5f", "b3c0a13c", "7f32eeae", "5fdaccd2"],
            16
        ));
        Ok(())
    }

    #[test]
    fn koleda_preserves_presets_and_rolls_back() -> Result<()> {
        let (temp, ini, src) = fixture()?;
        fs::write(&ini, &src)?;
        let run = |undo| {
            execute(
                ini.parent().unwrap(),
                &temp.path().join("history"),
                undo,
                |_, _| {},
            )
        };
        let first = run(false);
        assert_eq!((first.fixes, first.issues), (1, 0), "{:?}", first.lines);
        assert_eq!(first.meshes["2c856fbc"], (6, 40));
        let out = fs::read_to_string(&ini)?;
        assert!(out.contains("hash = ad8e1d95\r\n"));
        assert!(out.contains("if DRAW_TYPE == 1\r\n"));
        assert!(out.contains("endif\r\n$active = 1"));
        assert!(out.contains("\r\noverride_vertex_count = 6\r\noverride_byte_stride = 40\r\n"));
        assert_eq!(
            out.split_once("[TextureOverrideBodyIB]").unwrap().1,
            src.split_once("[TextureOverrideBodyIB]").unwrap().1
        );
        let repeat = run(false);
        assert_eq!((repeat.fixes, repeat.issues), (0, 0));
        assert_eq!(repeat.meshes, first.meshes);
        assert!(run(true).title.starts_with("Rolled back"));
        assert_eq!(fs::read_to_string(ini)?, src);
        Ok(())
    }
    #[test]
    fn reject_unsafe_legacy_draws() -> Result<()> {
        let (_temp, ini, src) = fixture()?;
        let path = ini.parent().unwrap().canonicalize()?.join("Body.ini");
        let unchanged = |input: &str| {
            let mut data = input.as_bytes().to_vec();
            let mut report = Report::default();
            apply(&path, &mut data, &mut report, &[]);
            assert_eq!(report.fixes, 0);
            assert_eq!(data, input.as_bytes());
        };
        for bad in [
            src.replace("28b188d4", "ffffffff"),
            src.replace("index = 0", "index = 99"),
            src.replace("draw = 6", "draw = 4"),
            src.replace("vb0 =", "if $custom\r\nvb0 ="),
            src.replace("3, 3, 0", "3, 5, 0"),
            src.replace("; override_vertex_count", "override_vertex_count"),
            src.replace("stride = 28", "stride = 20"),
            format!("{src}[TextureOverrideExtra]\nhash = ad8e1d95\n"),
        ] {
            unchanged(&bad);
        }
        fs::write(path.parent().unwrap().join("BodyA.ib"), [255; 24])?;
        unchanged(&src);
        Ok(())
    }

    #[test]
    fn inherited_auto_is_drawn_once_after_binding() -> Result<()> {
        let (tmp, ini, src) = fixture()?;
        let (head, rest) = src.split_once("[TextureOverrideBodyA]").unwrap();
        let (_, resources) = rest.split_once("[ResourceBodyAIB]").unwrap();
        let input = format!(
            "{head}drawindexed = auto\r\n[TextureOverrideBodyA]\r\nhash = 3afb3865\r\nmatch_first_index = 0\r\nrun = CommandListSkinTexture\r\nib = ResourceBodyAIB\r\n[ResourceBodyAIB]{resources}"
        );
        fs::write(&ini, &input)?;
        let run = |undo| {
            execute(
                ini.parent().unwrap(),
                &tmp.path().join("history"),
                undo,
                |_, _| {},
            )
        };
        assert_eq!(run(false).fixes, 1);
        let all = sections(&fs::read(&ini)?);
        assert_eq!(all.iter().filter(|s| s.has("drawindexed")).count(), 1);
        assert_eq!(
            all.iter()
                .find(|s| s.value("ib") == "resourcebodyaib")
                .unwrap()
                .value("drawindexed"),
            "6, 0, 0"
        );
        assert_eq!(run(false).fixes, 0);
        assert!(run(true).title.starts_with("Rolled back"));
        assert_eq!(fs::read_to_string(ini)?, input);
        Ok(())
    }
}
