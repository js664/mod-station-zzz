//! Some exports combine a "LegsArms" declaration block with a singular
//! "Leg" consumer and plural "Legs" files. Reconnect these only as one
//! complete component. No searches for similar filenames or other outfits.
use super::*;

struct Layout<'a> {
    profile: &'a Profile,
    canonical: String,
    singular: String,
    stale: String,
    indices: usize,
}

impl<'a> Layout<'a> {
    fn new(profile: &'a Profile) -> Option<Self> {
        let (owner, part) = profile.label.split_once(' ')?;
        let other = match part {
            "Legs" => "Arms",
            "Arms" => "Legs",
            _ => return None,
        };
        let [(0, indices)] = profile.parts.as_slice() else {
            return None;
        };
        if *indices == 0
            || *indices % 3 != 0
            || *indices > 8_000_000
            || profile.layout()? != (32, "Chfh")
        {
            return None;
        }
        let canonical = format!("{owner}{part}");
        Some(Self {
            profile,
            indices: *indices,
            singular: canonical.strip_suffix('s')?.to_ascii_lowercase(),
            stale: format!("{canonical}{other}").to_ascii_lowercase(),
            canonical,
        })
    }

    fn replacement<'b>(&self, m: &Model, audit: &'b Audit, suffix: &str) -> Option<&'b Path> {
        let wanted = format!("{}{suffix}", self.canonical).to_ascii_lowercase();
        let [file] = audit.files.get(&wanted)?.as_slice() else {
            return None;
        };
        if file.parent()? != m.dir
            || file.file_name()?.to_str()?.to_ascii_lowercase() != wanted
            || !file.is_file()
            || file.canonicalize().ok()?.parent()? != m.dir
        {
            return None;
        }
        Some(file)
    }

    // Before the relinker was available the unused-IB cleanup could have
    // commented this exact declaration. Use only its type and format as
    // evidence. Never reactivate arbitrary lines from a comment.
    fn retired_index(&self, m: &Model, audit: &Audit) -> Option<()> {
        let file = format!("{}a.ib", self.stale);
        if audit.files.contains_key(&file) || m.dir.join(&file).try_exists().ok()? {
            return None;
        }
        let expected = format!("[resource{}aib]", self.stale);
        let text = std::str::from_utf8(m.data).ok()?;
        let mut lines = text.lines().map(|line| {
            line.trim_start()
                .strip_prefix("; Mod Station retired · ")
                .map(|code| code.replace([' ', '\t'], "").to_ascii_lowercase())
        });
        while let Some(line) = lines.next() {
            if line.as_deref() != Some(&expected) {
                continue;
            }
            if lines.next()?? != "type=buffer"
                || lines.next()?? != "format=dxgi_format_r32_uint"
                || lines.next()?? != format!("filename={file}")
            {
                return None;
            }
            return Some(());
        }
        None
    }

    fn relink(&self, m: &Model, audit: &Audit) -> Option<(Vec<u8>, String)> {
        let p = self.profile;
        let canonical = self.canonical.to_ascii_lowercase();
        let short = &self.singular;
        let skin = m.single(p.blend)?;
        let uv = m.single(p.uv)?;
        let output = m.single(p.output)?;
        let common = m.get(&format!("textureoverride{short}ib"))?;
        let part = m.get(&format!("textureoverride{short}a"))?;
        let requested = draw_count(skin.value("draw"))?;
        if skin.name != format!("textureoverride{canonical}blend")
            || skin.value("handling") != "skip"
            || m.by_hash.contains_key(p.position)
            || uv.name != format!("textureoverride{canonical}texcoord")
            || uv.fields.len() != 2
            || output.name != format!("textureoverride{canonical}vertexlimitraise")
            || output.fields.len() != 3
            || output.value("override_vertex_count") != requested.to_string()
            || !matches!(output.value("override_byte_stride"), "40" | "92")
            || common.value("hash") != p.ib
            || common.fields.len() != 3
            || common.value("handling") != "skip"
            || common.value("drawindexed") != "auto"
            || m.by_hash.get(p.ib)?.len() != 2
            || part.value("hash") != p.ib
            || part.value("match_first_index") != "0"
            || part.fields.len() != 3 + usize::from(part.value("run") == "commandlistskintexture")
        {
            return None;
        }
        for s in [uv, output, common, part] {
            m.plain(s)?;
        }
        if skin.has("$active") && skin.value("$active") != "1" || skin.has("match_priority") {
            return None;
        }
        let external = qualified_reads(audit)?;
        let mut edits = vec![];
        let mut files = vec![];
        for (binding, key, role, file_role, stride, source) in [
            (skin, "vb0", "Position", "Position.buf", 40, short),
            (skin, "vb2", "Blend", "Blend.buf", 32, &canonical),
            (uv, "vb1", "Texcoord", "Texcoord.buf", 20, &canonical),
            (part, "ib", "AIB", "A.ib", 0, short),
        ] {
            let target = format!("Resource{}{role}", self.canonical);
            let name = target.to_ascii_lowercase();
            let old = format!("resource{}{role}", self.stale).to_ascii_lowercase();
            let (used, range) = binding.one(key)?;
            if used != format!("resource{source}{role}").to_ascii_lowercase()
                || audit.names.contains(used)
                || audit.names.contains(&name)
                || audit.resource_refs.get(used) != Some(&1)
                || audit.bindings.get(used) != Some(&1)
                || external.contains(used)
                || external.contains(&old)
                || external.contains(&name)
                || audit.resource_refs.contains_key(&old)
                || audit.bindings.contains_key(&old)
                || (used != name
                    && (audit.resource_refs.contains_key(&name)
                        || audit.bindings.contains_key(&name)))
            {
                return None;
            }
            let file = self.replacement(m, audit, file_role)?;
            let filename = file.file_name()?.to_str()?;
            files.push(file);
            if used != name {
                edits.push((range, target.clone()));
            }
            if let Some(decl) = m.get(&old) {
                m.plain(decl)?;
                if decl.fields.len() != 3
                    || decl.value("type") != "buffer"
                    || decl.value("filename")
                        != format!("{}{file_role}", self.stale).to_ascii_lowercase()
                    || !m.missing(decl, audit)
                    || if stride == 0 {
                        mesh::index_width(decl)? != 4
                    } else {
                        decl.value("stride") != stride.to_string()
                    }
                {
                    return None;
                }
                let header = m.text(decl)?.lines().next()?;
                let open = header.find('[')? + 1;
                let end = header.find(']')?;
                if !header.get(open..end)?.trim().eq_ignore_ascii_case(&old) {
                    return None;
                }
                edits.push((decl.start + open..decl.start + end, target));
                edits.push((decl.one("filename")?.1, filename.to_owned()));
            } else {
                if stride != 0 || audit.names.contains(&old) {
                    return None;
                }
                self.retired_index(m, audit)?;
                let at = m.data.len();
                let nl = m.eol;
                edits.push((at..at,format!("{nl}[{target}]{nl}type = Buffer{nl}format = DXGI_FORMAT_R32_UINT{nl}filename = {filename}{nl}")));
            }
        }
        // Reject alternates, even if a candidate has a plausible length.
        if audit.files.iter().any(|(name, paths)| {
            name.starts_with(short)
                && (name.ends_with(".buf") || name.ends_with(".ib"))
                && paths
                    .iter()
                    .any(|file| file.parent() == Some(m.dir) && !files.contains(&file.as_path()))
        }) || m.all.iter().any(|s| {
            Path::new(s.value("filename").trim_matches('"'))
                .file_name()
                .is_some_and(|name| {
                    files
                        .iter()
                        .any(|f| f.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name)))
                })
        }) {
            return None;
        }
        let n = geometry(&files, self.indices)?;
        let mut after = m.data.to_vec();
        if !splice(&mut after, edits) {
            return None;
        }
        // Use the ordinary draw planner, including the per-part skip and
        // indexed pass. Do not commit the relink without the count repair.
        let all = sections(&after);
        let trial = Model::new(m.dir, &after, &all, &[]);
        // Require the standard skin branch and no additional custom commands
        // once the linked index is available for the planner to inspect.
        trial.bridge(p, trial.single(p.blend)?, trial.single(p.uv)?, &mut vec![])?;
        let plan = trial.plan(p, false)?;
        if plan.n != n
            || plan.high + 1 != n
            || !plan
                .allocations
                .iter()
                .any(|(h, count, _)| h == p.output && *count == n)
            || !splice(&mut after, plan.edits)
        {
            return None;
        }
        let all = sections(&after);
        let check = Model::new(m.dir, &after, &all, &[]);
        if draw_count(check.single(p.blend)?.value("draw"))? != n
            || check.single(p.output)?.value("override_vertex_count") != n.to_string()
            || !check.plan(p, false)?.edits.is_empty()
        {
            return None;
        }
        Some((
            after,
            format!(
                "{} · reconnected position, blend, UV and index buffers · {} indices address all {n} vertices · {}",
                p.label,
                self.indices,
                plan.notes.join(" · ")
            ),
        ))
    }
}

// This is an identity check for unbound data. Require a fully covered
// triangle list, not just a plausible maximum or equal buffer lengths.
fn geometry(files: &[&Path], indices: usize) -> Option<usize> {
    let [pos, skin, tex, ib] = files else {
        return None;
    };
    let size = |file: &Path| usize::try_from(file.metadata().ok()?.len()).ok();
    let n = size(pos)? / 40;
    if !(3..=2_000_000).contains(&n)
        || n > indices
        || size(pos)? != n * 40
        || size(skin)? != n * 32
        || size(tex)? != n * 20
        || size(ib)? != indices * 4
    {
        return None;
    }
    let mut seen = vec![false; n];
    for v in fs::read(ib).ok()?.chunks_exact(4) {
        *seen.get_mut(u32::from_le_bytes(v.try_into().ok()?) as usize)? = true;
    }
    if seen.contains(&false) {
        return None;
    }
    for v in fs::read(pos).ok()?.chunks_exact(4) {
        if !f32::from_le_bytes(v.try_into().ok()?).is_finite() {
            return None;
        }
    }
    // Chfh is packed RGBA8, a half2, a float2, then a half2.
    for row in fs::read(tex).ok()?.chunks_exact(20) {
        for h in row[4..8].chunks_exact(2).chain(row[16..20].chunks_exact(2)) {
            uv::widen(h)?;
        }
        for v in row[8..16].chunks_exact(4) {
            if !f32::from_le_bytes(v.try_into().ok()?).is_finite() {
                return None;
            }
        }
    }
    for row in fs::read(skin).ok()?.chunks_exact(32) {
        let mut sum = 0.;
        for (weight, joint) in row[..16].chunks_exact(4).zip(row[16..].chunks_exact(4)) {
            let w = f32::from_le_bytes(weight.try_into().ok()?);
            if !(0.0..=1.0).contains(&w)
                || (w > 0.0 && u32::from_le_bytes(joint.try_into().ok()?) > 1024)
            {
                return None;
            }
            sum += w;
        }
        if !(0.97..=1.03).contains(&sum) {
            return None;
        }
    }
    Some(n)
}

pub(super) fn restore(model: &Model, audit: &Audit) -> Option<(Vec<u8>, String)> {
    if !model
        .all
        .iter()
        .any(|s| s.name.ends_with("legsblend") || s.name.ends_with("armsblend"))
    {
        return None;
    }
    for p in PROFILES
        .iter()
        .filter(|p| model.by_hash.contains_key(p.blend) && model.by_hash.contains_key(p.ib))
    {
        let Some(layout) = Layout::new(p) else {
            continue;
        };
        if let Some(success) = layout.relink(model, audit) {
            return Some(success);
        }
    }
    None
}
#[cfg(test)]
mod tests {
    use super::*;
    const EXPORT: &str = r#"[TextureOverrideMiyabiLegsBlend]
hash = bc586fd9
handling = skip
vb2 = ResourceMiyabiLegsBlend
if DRAW_TYPE == 1
    vb0 = ResourceMiyabiLegPosition
    draw = 10115,0
endif
$active = 1

[TextureOverrideMiyabiLegsTexcoord]
hash = fb94d66c
vb1 = ResourceMiyabiLegsTexcoord
[TextureOverrideMiyabiLegsVertexLimitRaise]
hash = 8336ded4
override_vertex_count = 10115
override_byte_stride = 92
[TextureOverrideMiyabiLegIB]
hash = d8003df3
handling = skip
drawindexed = auto
[TextureOverrideMiyabiLegA]
hash = d8003df3
match_first_index = 0
run = CommandListSkinTexture
ib = ResourceMiyabiLegAIB
[ResourceMiyabiLegsArmsPosition]
type = Buffer
stride = 40
filename = MiyabiLegsArmsPosition.buf
[ResourceMiyabiLegsArmsBlend]
type = Buffer
stride = 32
filename = MiyabiLegsArmsBlend.buf
[ResourceMiyabiLegsArmsTexcoord]
type = Buffer
stride = 20
filename = MiyabiLegsArmsTexcoord.buf
; Creator's setting
[ResourceMiyabiLegsArmsAIB]
type = Buffer
format = DXGI_FORMAT_R32_UINT
filename = MiyabiLegsArmsA.ib
"#;
    const VERTICES: usize = 9804;
    fn fixture() -> Result<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        fs::write(root.join("MiyabiLegsPosition.buf"), vec![0; VERTICES * 40])?;
        fs::write(root.join("MiyabiLegsTexcoord.buf"), vec![0; VERTICES * 20])?;
        let mut row = [0; 32];
        row[..4].copy_from_slice(&1f32.to_le_bytes());
        fs::write(root.join("MiyabiLegsBlend.buf"), row.repeat(VERTICES))?;
        let indices = (0..36957)
            .flat_map(|i| ((i % VERTICES) as u32).to_le_bytes())
            .collect::<Vec<_>>();
        fs::write(root.join("MiyabiLegsA.ib"), indices)?;
        Ok(dir)
    }

    fn attempt(root: &Path, src: &str) -> Result<Option<Vec<u8>>> {
        let ini = root.join("Miyabi.ini");
        fs::write(&ini, src)?;
        let mut audit = Audit {
            root: root.to_owned(),
            ..Audit::default()
        };
        index_configs(&[(ini.clone(), src.as_bytes().to_vec())], &mut audit);
        for p in WalkDir::new(root) {
            let p = p?;
            if !p.file_type().is_file() {
                continue;
            }
            audit
                .files
                .entry(p.file_name().to_string_lossy().to_ascii_lowercase())
                .or_default()
                .push(p.path().to_owned());
        }
        let Some(after) = clean(&ini, src.as_bytes(), &mut audit) else {
            return Ok(None);
        };
        assert_eq!(audit.report.draw_fixes, 1);
        assert!(clean(&ini, &after, &mut audit).is_none());
        Ok(Some(after))
    }

    #[test]
    fn restores_all_four_at_once_and_resizes_the_actual_output() -> Result<()> {
        let tmp = fixture()?;
        let root = tmp.path().canonicalize()?;
        let src = EXPORT.replace('\n', "\r\n");
        let (start, tail) = src.split_once("[ResourceMiyabiLegsArmsAIB]").unwrap();
        let retired = format!(
            "{start}; Mod Station retired · [ResourceMiyabiLegsArmsAIB]{}",
            tail.trim_end()
                .replace("\r\n", "\r\n; Mod Station retired · ")
        );
        for source in [src, retired] {
            let after = attempt(&root, &source)?.expect("complete repair");
            let all = sections(&after);
            let fixed = Model::new(&root, &after, &all, &[]);
            let body = fixed.single("bc586fd9").unwrap();
            assert_eq!(body.value("draw"), "9804, 0");
            assert_eq!(body.value("vb0"), "resourcemiyabilegsposition");
            assert_eq!(body.value("$active"), "1");
            assert_eq!(
                fixed
                    .single("8336ded4")
                    .unwrap()
                    .value("override_vertex_count"),
                "9804"
            );
            let part = fixed.single("d8003df3").unwrap();
            assert_eq!(part.value("ib"), "resourcemiyabilegsaib");
            assert_eq!(part.value("drawindexed"), "auto");
            assert_eq!(part.value("handling"), "skip");
            assert!(String::from_utf8_lossy(&after).contains("; Creator's setting\r\n"));
            assert!(
                all.iter()
                    .filter(|s| s.has("filename"))
                    .all(|s| root.join(s.value("filename")).is_file())
            );
        }
        Ok(())
    }

    #[test]
    fn never_guess_among_additional_declarations_commands_or_files() -> Result<()> {
        let tmp = fixture()?;
        let root = tmp.path().canonicalize()?;
        for src in [
            EXPORT.replace("draw = 10115,0", "draw = 10115,0\nrun=CommandListExtra"),
            EXPORT.replace("10115,0", "10115,1"),
            EXPORT.replace("stride = 20", "stride = 24"),
            EXPORT.replace("hash = d8003df3", "hash = d8003df4"),
            format!("{EXPORT}[CommandListMore]\nvb0=ResourceMiyabiLegPosition\n"),
            format!("{EXPORT}[CommandListMore]\nvb0=ResourceMiyabiLegsArmsPosition\n"),
            format!("{EXPORT}[ResourceMiyabiLegsBlend]\nfilename=MiyabiLegsBlend.buf\n"),
            format!("{EXPORT}[TextureOverrideExtra]\nhash=d8003df3\nrun=CommandListSkinTexture\n"),
            EXPORT.replace("10115\noverride_byte_stride", "11751\noverride_byte_stride"),
        ] {
            assert!(attempt(&root, &src)?.is_none(), "{src}")
        }
        fs::write(root.join("MiyabiLegsPosition_backup.buf"), [0; 40])?;
        assert!(attempt(&root, EXPORT)?.is_none());
        fs::remove_file(root.join("MiyabiLegsPosition_backup.buf"))?;
        fs::create_dir(root.join("alternate"))?;
        fs::write(root.join("alternate/MiyabiLegsA.ib"), [0; 12])?;
        assert!(attempt(&root, EXPORT)?.is_none());
        Ok(())
    }

    #[test]
    fn check_every_index_and_every_stream_before_relinking() -> Result<()> {
        let tmp = fixture()?;
        let root = tmp.path().canonicalize()?;
        for (file, offset, bytes) in [
            ("MiyabiLegsPosition.buf", 12, f32::INFINITY.to_le_bytes()),
            ("MiyabiLegsBlend.buf", 0, 2f32.to_le_bytes()),
            ("MiyabiLegsTexcoord.buf", 4, [0, 124, 0, 0]),
            ("MiyabiLegsTexcoord.buf", 8, f32::NAN.to_le_bytes()),
            ("MiyabiLegsA.ib", 0, (VERTICES as u32).to_le_bytes()),
        ] {
            let path = root.join(file);
            let original = fs::read(&path)?;
            let mut corrupted = original.clone();
            corrupted[offset..offset + 4].copy_from_slice(&bytes);
            fs::write(&path, corrupted)?;
            assert!(attempt(&root, EXPORT)?.is_none());
            fs::write(&path, original)?;
        }
        let file = root.join("MiyabiLegsA.ib");
        let mut broken = fs::read(&file)?;
        // A plausible high index is insufficient if an interior vertex is missing.
        for id in broken.chunks_exact_mut(4) {
            if id == 50u32.to_le_bytes() {
                id.copy_from_slice(&51u32.to_le_bytes());
            }
        }
        fs::write(&file, broken)?;
        assert!(attempt(&root, EXPORT)?.is_none());
        Ok(())
    }
}
