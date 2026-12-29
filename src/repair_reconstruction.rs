//! Recover a broken stream without borrowing the shape of another outfit.
//! Sibling exports often share a mesh. Only trust them if positions, every
//! index buffer, and the surviving attribute are identical byte for byte.
use super::*;

struct Patch {
    edit: (Range<usize>, String),
    file: Option<(PathBuf, Vec<u8>)>,
    description: String,
}

fn regular(path: &Path) -> Option<usize> {
    let meta = fs::symlink_metadata(path).ok()?;
    (meta.is_file()
        && path
            .canonicalize()
            .ok()?
            .as_os_str()
            .eq_ignore_ascii_case(path.as_os_str()))
    .then_some(usize::try_from(meta.len()).ok()?)
}

fn read(path: &Path, budget: &mut usize) -> Option<Vec<u8>> {
    let n = regular(path)?;
    if n > 64 << 20 {
        return None;
    }
    *budget = budget.checked_sub(n)?;
    let bytes = fs::read(path).ok()?;
    (bytes.len() == n).then_some(bytes)
}

fn sibling(audit: &Audit, path: &Path, expected: usize, intact: &[PathBuf]) -> Option<Vec<u8>> {
    let key = path.file_name()?.to_str()?.to_ascii_lowercase();
    let candidates = audit.files.get(&key)?;
    if candidates.len() > 32 {
        return None;
    }
    let dir = path.parent()?;
    let mut budget = 256 << 20;
    let prefix = if path.try_exists().ok()? {
        read(path, &mut budget)?
    } else {
        Vec::new()
    };
    let mut witnesses = vec![];
    for file in intact {
        if file.parent()? != dir {
            return None;
        }
        let bytes = read(file, &mut budget)?;
        if bytes.is_empty() {
            return None;
        }
        witnesses.push((file.file_name()?, bytes));
    }
    let mut choice = None;
    for candidate in candidates {
        let peer = candidate.parent()?;
        if peer == dir
            || peer.parent() != dir.parent()
            || !peer.starts_with(&audit.root)
            || regular(candidate) != Some(expected)
        {
            continue;
        }
        let mut matches = true;
        for (name, bytes) in &witnesses {
            let other = peer.join(name);
            if regular(&other) != Some(bytes.len()) || read(&other, &mut budget)? != *bytes {
                matches = false;
                break;
            }
        }
        if !matches {
            continue;
        }
        let bytes = read(candidate, &mut budget)?;
        if !bytes.starts_with(&prefix) {
            continue;
        }
        if let Some(first) = &choice
            && *first != bytes
        {
            return None;
        }
        choice = Some(bytes);
    }
    choice
}

fn valid(input: &[u8], slot: usize, stride: usize, layout: &str) -> bool {
    input.chunks_exact(stride).all(|row| match slot {
        0 => row
            .chunks_exact(4)
            .all(|x| f32::from_le_bytes(x.try_into().unwrap()).is_finite()),
        1 => attributes::valid_twin(row),
        _ => attributes::valid_uv(row, layout),
    })
}

impl Model<'_> {
    fn stream_patch(&self, p: &Profile, audit: &Audit) -> Option<Patch> {
        let (32, layout) = p.layout()? else {
            return None;
        };
        let hook = self.single(p.blend).or_else(|| self.single(p.position))?;
        let body = self.resolve(hook, "draw")?;
        let uv = self.texture_source(p.uv)?;
        let n = draw_count(body.one("draw")?.0)?;
        if !(3..=1_000_000).contains(&n) || !self.matched_skin(p, &[]) {
            return None;
        }
        let refs = [
            body.one("vb0")?.0,
            one_value(body, "vb2")?,
            uv.one("vb1")?.0,
        ];
        let widths = [40, 32, migrate::width(layout)];
        if widths[2] == 0 || widths[2] > 64 {
            return None;
        }
        let mut paths = vec![];
        let mut broken = None;
        for (slot, &name) in refs.iter().enumerate() {
            let resource = self.get(name)?;
            if !name.starts_with("resource")
                || resource.value("type") != "buffer"
                || resource
                    .fields
                    .iter()
                    .any(|(k, _, _)| !matches!(k.as_str(), "stride" | "type" | "filename"))
            {
                return None;
            }
            let file = Path::new(resource.one("filename")?.0.trim_matches('"'));
            if !recovery::candidate(file) || !file.extension()?.eq_ignore_ascii_case("buf") {
                return None;
            }
            let path = self.dir.join(file);
            if self
                .staged
                .iter()
                .any(|(other, _)| other.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
            {
                return None;
            }
            let len = match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_file() => usize::try_from(meta.len()).ok()?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
                _ => return None,
            };
            let size = n * widths[slot];
            let mismatch = resource.value("stride").parse::<usize>().ok() != Some(widths[slot]);
            if len > size || (mismatch && len != size) {
                return None;
            }
            if len < size || mismatch {
                if broken.replace((slot, resource, mismatch)).is_some() {
                    return None;
                }
            }
            paths.push(path);
        }
        let (slot, resource, mismatch) = broken?;
        self.plain(resource)?;
        let draws = self.draws(p)?;
        if !draws.complete || draws.high + 1 != n {
            return None;
        }
        let caption = ["position", "skin", "UV"][slot];
        let width = widths[slot];
        let mut budget = 128 << 20;
        for (i, file) in paths.iter().enumerate() {
            if i == slot && !mismatch {
                continue;
            }
            let bytes = read(file, &mut budget)?;
            if bytes.len() != n * widths[i] || !valid(&bytes, i, widths[i], layout) {
                return None;
            }
        }
        if mismatch {
            let edit = if resource.has("stride") {
                let (old, range) = resource.one("stride")?;
                old.parse::<usize>().ok()?;
                (range, width.to_string())
            } else {
                let end = self.span(resource)?.end;
                (
                    end..end,
                    format!("{}stride = {width}{}", self.eol, self.eol),
                )
            };
            return Some(Patch {
                edit,
                file: None,
                description: format!(
                    "{} · reconstructed {caption} stride from {n} vertices and verified index ranges · {width} bytes per vertex",
                    p.label
                ),
            });
        }

        // The same topology can be reshaped into an entirely different
        // outfit. A missing position stream is never inferred from siblings.
        if slot == 0 {
            return None;
        }
        let missing = paths.remove(slot);
        for part in draws.parts {
            let ib = self.get(bound_index(part.body)?)?;
            let file = Path::new(ib.one("filename")?.0.trim_matches('"'));
            if !recovery::candidate(file) {
                return None;
            }
            paths.push(self.dir.join(file));
        }
        if paths.len() < 3 {
            return None;
        }
        let bytes = sibling(audit, &missing, n * width, &paths)?;
        if !valid(&bytes, slot, width, layout) {
            return None;
        }
        let prefix = if slot == 1 {
            "modstation-blend-"
        } else {
            "modstation-uv-"
        };
        let file = tempfile::Builder::new()
            .prefix(prefix)
            .suffix(".buf")
            .tempfile_in(self.dir)
            .ok()?;
        let name = file.path().file_name()?.to_str()?.to_owned();
        Some(Patch {
            edit: (resource.one("filename")?.1, name),
            file: Some((file.path().to_owned(), bytes)),
            description: format!(
                "{} · reconstructed {caption} buffer from a sibling with identical positions, indices and remaining attributes · {n} vertices",
                p.label
            ),
        })
    }
}

pub(crate) fn apply(
    path: &Path,
    source: &[u8],
    job: &mut Backup,
    audit: &mut Audit,
) -> Option<Vec<u8>> {
    let dir = path.parent()?;
    let all = sections(source);
    let model = Model::new(dir, source, &all, &job.created);
    let mut patches = vec![];
    let mut seen = HashSet::new();
    for p in PROFILES.iter() {
        if !model.by_hash.contains_key(p.ib)
            || !model.by_hash.contains_key(p.uv)
            || model.single(p.output).is_none()
            || !seen.insert([p.blend, p.uv, p.ib, p.output])
        {
            continue;
        }
        if let Some(patch) = model.stream_patch(p, audit) {
            patches.push((p, patch));
        }
    }
    if patches.is_empty() {
        return None;
    }
    let mut candidate = source.to_vec();
    let edits = patches
        .iter()
        .map(|(_, patch)| patch.edit.clone())
        .collect();
    if !splice(&mut candidate, edits) {
        return None;
    }
    let before = job.created.len();
    job.created.extend(
        patches
            .iter_mut()
            .filter_map(|(_, patch)| patch.file.take()),
    );
    let updated = sections(&candidate);
    let model = Model::new(dir, &candidate, &updated, &job.created);
    if patches.iter().any(|(p, _)| model.plan(p, false).is_none()) {
        job.created.truncate(before);
        return None;
    }
    for (_, patch) in patches {
        audit
            .report
            .lines
            .push(format!("Change   {}", patch.description));
        audit.report.fixes += 1;
        audit.report.draw_fixes += 1;
    }
    Some(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;
    const INI: &str = r#"[TextureOverrideEllenHairBlend]
hash=e91c93e0
handling=skip
if DRAW_TYPE == 2 || DRAW_TYPE == 4
    vb1=ResourceEllenHairTexcoord
    vb2=ResourceEllenHairBlend
    checktextureoverride=ib
elif DRAW_TYPE == 1
    vb2=ResourceEllenHairBlend
    vb0=ResourceEllenHairPosition
    draw=3,0
endif
[TextureOverrideEllenHairTexcoord]
hash=a27a8e1a
vb1=ResourceEllenHairTexcoord
[TextureOverrideEllenHairVertexLimitRaise]
hash=77ac5f85
override_vertex_count=3
override_byte_stride=40
[TextureOverrideEllenHairIB]
hash=d44a8015
handling=skip
[TextureOverrideEllenHairA]
hash=d44a8015
match_first_index=0
ib=ResourceEllenHairAIB
drawindexed=3,0,0
[ResourceEllenHairPosition]
type=Buffer
stride=40
filename=pos.buf
[ResourceEllenHairTexcoord]
type=Buffer
stride=24
filename=uv.buf
[ResourceEllenHairBlend]
type=Buffer
stride=32
filename=skin.buf
[ResourceEllenHairAIB]
type=Buffer
format=DXGI_FORMAT_R32_UINT
filename=a.ib
"#;
    fn mesh(root: &Path) -> Result<()> {
        fs::create_dir_all(root)?;
        let mut points = vec![0; 120];
        points[40..44].copy_from_slice(&1f32.to_le_bytes());
        points[84..88].copy_from_slice(&1f32.to_le_bytes());
        fs::write(root.join("pos.buf"), points)?;
        let mut blend = [0u8; 32];
        blend[..4].copy_from_slice(&1f32.to_le_bytes());
        fs::write(root.join("skin.buf"), blend.repeat(3))?;
        fs::write(root.join("uv.buf"), [1; 72])?;
        fs::write(
            root.join("a.ib"),
            [0u32, 1, 2].map(u32::to_le_bytes).concat(),
        )?;
        Ok(())
    }
    #[test]
    fn missing_uv_or_truncated_skin_copies_only_into_rollback_buffer() -> Result<()> {
        for (file, label) in [("uv.buf", "UV"), ("skin.buf", "skin")] {
            let tmp = tempfile::tempdir()?;
            let root = tmp.path().join("package");
            let dest = root.join("selected");
            let src = root.join("peer");
            let ini = dest.join("Ellen.ini");
            let base = tmp.path().join("history");
            mesh(&dest)?;
            mesh(&src)?;
            fs::write(&ini, INI)?;
            let broken = dest.join(file);
            let good = fs::read(src.join(file))?;
            if file == "uv.buf" {
                fs::remove_file(&broken)?;
            } else {
                fs::write(&broken, &good[..39])?;
            }
            let run = |undo| execute(&root, &base, undo, |_, _| {});
            let r = run(false);
            assert!(
                r.lines
                    .iter()
                    .any(|s| s.contains(&format!("reconstructed {label} buffer"))),
                "{:?}",
                r.lines
            );
            assert_eq!(r.verified_draws, 1);
            let name = sections(&fs::read(&ini)?)
                .into_iter()
                .map(|s| s.value("filename").to_owned())
                .find(|s| s.starts_with("modstation-"))
                .unwrap();
            let generated = dest.join(name);
            assert_eq!(fs::read(&generated)?, good);
            assert_eq!(run(false).fixes, 0);
            assert!(run(true).title.starts_with("Rolled back"));
            assert!(!generated.exists());
            assert_eq!(fs::read(&ini)?, INI.as_bytes());
            assert_eq!(fs::read(src.join(file))?, good);
            if file == "uv.buf" {
                assert!(!broken.exists());
            } else {
                assert_eq!(fs::read(&broken)?, &good[..39]);
            }
        }
        Ok(())
    }
    #[test]
    fn declared_stride_requires_full_coverage_and_real_layout() -> Result<()> {
        for old in ["stride=36", ""] {
            let tmp = tempfile::tempdir()?;
            let root = tmp.path().join("package");
            mesh(&root)?;
            let ini = root.join("Ellen.ini");
            fs::write(&ini, INI.replace("stride=24", old))?;
            let report = execute(&root, &tmp.path().join("history"), false, |_, _| {});
            assert!(
                report
                    .lines
                    .iter()
                    .any(|s| s.contains("reconstructed UV stride")),
                "{:?}",
                report.lines
            );
            assert_eq!(report.verified_draws, 1);
        }
        Ok(())
    }
    #[test]
    fn reject_different_topology_shape_ambiguous_uv_and_partial_mismatches() -> Result<()> {
        for case in [
            "topology",
            "shape",
            "ambiguous",
            "prefix",
            "positions",
            "invalid",
            "overrun",
        ] {
            let tmp = tempfile::tempdir()?;
            let root = tmp.path().join("package");
            let dest = root.join("selected");
            let peer = root.join("peer");
            mesh(&dest)?;
            mesh(&peer)?;
            fs::write(dest.join("Ellen.ini"), INI)?;
            let broken = dest.join(if case == "positions" {
                "pos.buf"
            } else {
                "uv.buf"
            });
            fs::write(&broken, [])?;
            match case {
                "positions" => (),
                "topology" => fs::write(
                    peer.join("a.ib"),
                    [1u32, 0, 2].map(u32::to_le_bytes).concat(),
                )?,
                "shape" => fs::write(peer.join("pos.buf"), [0; 120])?,
                "ambiguous" => {
                    mesh(&root.join("other"))?;
                    fs::write(peer.join("uv.buf"), [2; 72])?;
                }
                "prefix" => fs::write(&broken, [2; 8])?,
                "invalid" => fs::write(peer.join("uv.buf"), [255; 72])?,
                "overrun" => {
                    for d in [&dest, &peer] {
                        fs::write(d.join("a.ib"), [0u32, 1, 3].map(u32::to_le_bytes).concat())?;
                    }
                }
                _ => unreachable!(),
            }
            let r = execute(&root, &tmp.path().join("history"), false, |_, _| {});
            assert!(
                !r.lines
                    .iter()
                    .any(|s| s.contains("reconstructed") && s.contains("buffer from a sibling")),
                "{case} {:?}",
                r.lines
            );
            assert!(!fs::read_to_string(dest.join("Ellen.ini"))?.contains("filename=modstation-"));
        }
        Ok(())
    }
}
