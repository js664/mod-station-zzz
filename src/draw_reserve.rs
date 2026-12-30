//! Older position-driven exports leave the output hook empty. Reserve only
//! verified sizes so a disabled outfit can be protected before its first repair.
use super::*;

fn compatible(r: &migrate::Revision) -> bool {
    r.split == "same" && r.joints.is_empty() && r.then.parts.len() == r.now.parts.len()
}

pub(crate) fn known_position(label: &str, old: &str) -> bool {
    migrate::HISTORY.iter().any(|r| {
        compatible(r) && r.now.label == label && r.then.position == old && old != r.now.position
    })
}

fn capacity(m: &Model<'_>, src: &Profile, skin_stride: usize, fmt: &str) -> Option<usize> {
    let pos = m.single(src.position)?;
    let uv = m.single(src.uv)?;
    let blend = m.single(src.blend)?;
    let output = m.single(src.output)?;
    for (section, fields) in [(pos, 5), (uv, 2), (blend, 1), (output, 1)] {
        m.plain(section)?;
        if section.fields.len() != fields {
            return None;
        }
    }
    let n = draw_count(pos.value("draw"))?;
    if pos.value("handling") != "skip"
        || !(3..=2_000_000).contains(&n)
        || m.stream(pos.value("vb0"), &[40])? != n
        || m.stream(pos.value("vb2"), &[skin_stride])? != n
        || m.stream(uv.value("vb1"), &[migrate::width(fmt)])? != n
    {
        return None;
    }
    let draws = m.draws(src)?;
    (draws.complete && draws.high == n - 1).then_some(n)
}

pub(crate) fn capacities(dir: &Path, data: &[u8], all: &[Section]) -> Vec<(&'static str, usize)> {
    if !all
        .iter()
        .any(|s| s.is_override() && s.has("draw") && s.has("vb0") && s.has("vb2"))
    {
        return vec![];
    }
    let m = Model::new(dir, data, all, &[]);
    let mut matched = HashMap::new();
    let mut check = |src: &Profile, now: &Profile, fmt: &str| {
        if now.output.len() != 8 {
            return;
        }
        if let Some((stride, _)) = now.layout()
            && let Some(n) = capacity(&m, src, stride, fmt)
        {
            let size = Some((now.output, n));
            let found = matched.entry(src.position).or_insert(size);
            if *found != size {
                *found = None;
            }
        }
    };
    for p in PROFILES.iter() {
        if m.by_hash.contains_key(p.position)
            && let Some((_, fmt)) = p.layout()
        {
            check(p, p, fmt);
        }
    }
    for r in migrate::HISTORY.iter() {
        if m.by_hash.contains_key(r.then.position)
            && compatible(r)
            && (r.then.position == r.now.position
                || recipes::PACK.aliases.iter().any(|a| {
                    a.role == "position" && a.profile == r.now.label && a.old == r.then.position
                }))
        {
            check(&r.then, r.now, r.from);
        }
    }
    matched.into_values().flatten().collect()
}

#[cfg(test)]
#[test]
fn historical_position_aliases_resolve_only_with_matching_layouts() -> Result<()> {
    use std::fmt::Write as _;
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().canonicalize()?;
    fs::write(dir.join("index.ib"), [0, 0, 1, 0, 2, 0])?;
    for r in migrate::HISTORY
        .iter()
        .filter(|r| compatible(r) && r.now.position != r.then.position)
    {
        let p = &r.then;
        let (skin, _) = r.now.layout().unwrap();
        let mut ini = format!(
            "[TextureOverridePos]\nhash={}\nvb2=ResourceB\nvb0=ResourceP\nhandling=skip\ndraw=3,0\n\
             [TextureOverrideUV]\nhash={}\nvb1=ResourceT\n\
             [TextureOverrideBlend]\nhash={}\n\
             [TextureOverrideLimit]\nhash={}\n\
             [TextureOverrideIB]\nhash={}\nhandling=skip\n\
             [ResourceIndex]\nformat=R16_UINT\nfilename=index.ib\n",
            p.position, p.uv, p.blend, p.output, p.ib
        );
        for (start, count) in &p.parts {
            writeln!(
                ini,
                "[TextureOverridePart{start}]\nhash={}\nmatch_first_index={start}\nmatch_index_count={count}\nib=ResourceIndex\ndrawindexed=auto",
                p.ib
            )?;
        }
        for (key, stride) in [("P", 40), ("B", skin), ("T", migrate::width(r.from))] {
            writeln!(ini, "[Resource{key}]\nstride={stride}\nfilename={key}.buf")?;
            fs::write(dir.join(format!("{key}.buf")), vec![0u8; 3 * stride])?;
        }
        let check = |s: &str| capacities(&dir, s.as_bytes(), &sections(s.as_bytes()));
        assert_eq!(
            check(&ini),
            vec![(r.now.output, 3)],
            "{} {}",
            p.label,
            p.position
        );
        let wrong = if skin == 32 { 4 } else { 32 };
        fs::write(dir.join("B.buf"), vec![0u8; 3 * wrong])?;
        let bad = ini.replace(
            &format!("stride={skin}\nfilename=B.buf"),
            &format!("stride={wrong}\nfilename=B.buf"),
        );
        assert!(check(&bad).is_empty(), "{} {}", p.label, p.position);
    }
    Ok(())
}
