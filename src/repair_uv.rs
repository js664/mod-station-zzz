//! Historical hair/body vertex format changes. See REPAIRS.md for sources.
//! Pair the old UV ID with a current component before converting a private copy.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Format {
    Color,
    Widen,
    Same,
}
use Format::*;
const RULES_UV: &[(&str, &str, usize, usize, Format)] = &[
    // Old hash, current hash, input and output byte strides, conversion.
    ("39538886", "496a781d", 32, 20, Color), // Anby hair
    ("d21f32ad", "89d903ba", 32, 20, Color), // Grace hair
    ("c8ad344e", "fa617c9a", 36, 24, Color), // Jane hair
    ("fd1b9c29", "1c6d41af", 32, 20, Color), // Piper hair
    ("0643440c", "53a2b66e", 36, 24, Color), // Qingyi hair
    ("fdc045fc", "f3c092c5", 32, 20, Color), // Zhu Yuan hair
    ("a72f760f", "a91eeef2", 32, 20, Color), // Seth hair
    ("5c33833e", "a27a8e1a", 36, 24, Color), // Ellen hair 1.1
    ("9cddb082", "a27a8e1a", 24, 24, Same),  // Ellen 1.0 and 1.2 share this format
    ("1a9b182a", "e35571a9", 20, 28, Widen), // Koleda hair
    ("e3021a32", "38b31082", 20, 28, Widen), // Koleda body
    ("af291513", "72537fa3", 20, 28, Widen), // Caesar hair
    ("3b2a70a5", "0ca81129", 24, 36, Widen), // Caesar body
];

pub(super) fn widen(b: &[u8]) -> Option<[u8; 4]> {
    let bits = u16::from_le_bytes(b.try_into().ok()?);
    let exponent = (bits >> 10) & 31;
    let mantissa = (bits & 1023) as f32;
    let value = match exponent {
        31 => return None,
        0 => mantissa * 2.0f32.powi(-24),
        _ => (1024. + mantissa) * 2.0f32.powi(exponent as i32 - 25),
    };
    Some((if bits & 0x8000 != 0 { -value } else { value }).to_le_bytes())
}

fn transcode(bytes: &[u8], from: usize, to: usize, fmt: Format) -> Option<Vec<u8>> {
    if bytes.is_empty() || bytes.len() % from != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / from * to);
    for row in bytes.chunks_exact(from) {
        match fmt {
            Color => {
                for c in row[..16].chunks_exact(4) {
                    let f = f32::from_le_bytes(c.try_into().ok()?);
                    if !(0.0..=1.0).contains(&f) {
                        return None;
                    }
                    out.push((f * 255.) as u8)
                }
                out.extend_from_slice(&row[16..]);
            }
            Widen => {
                // UNORM8 RGBA, half2, float2, half2, optional half2.
                out.extend_from_slice(&row[..4]);
                for b in row[4..8].chunks_exact(2) {
                    out.extend(widen(b)?)
                }
                out.extend_from_slice(&row[8..16]);
                for b in row[16..].chunks_exact(2) {
                    out.extend(widen(b)?)
                }
            }
            Same => out.extend_from_slice(row),
        }
    }
    (out.len() == bytes.len() / from * to).then_some(out)
}

pub(super) fn known(h: &str) -> bool {
    RULES_UV.iter().any(|r| r.0 == h)
}

fn prepare(
    dir: &Path,
    all: &[Section],
    s: &Section,
    job: &mut Backup,
    edits: &mut Vec<(Range<usize>, String)>,
) -> Option<()> {
    let (old, hash) = s.one("hash")?;
    let &(_, target, from, to, fmt) = RULES_UV.iter().find(|r| r.0 == old)?;
    let prefix = s.name.strip_suffix("texcoord")?;
    let res = s.value("vb1").strip_suffix("texcoord")?;
    if !prefix.starts_with("textureoverride")
        || !res.starts_with("resource")
        || s.fields.len() != 2
        || all.iter().any(|other| {
            other.start != s.start
                && (other.value("hash") == old
                    || other.value("hash") == target
                    || other.fields.iter().any(|(_, v, _)| v == s.value("vb1")))
        })
    {
        return None;
    }
    let find = |name: &str| {
        let mut it = all.iter().filter(|x| x.name == name);
        let x = it.next()?;
        it.next().is_none().then_some(x)
    };
    find(&s.name)?;
    let tex = find(s.value("vb1"))?;
    let source = local(dir, tex)?;
    let (stride, srange) = tex.one("stride")?;
    let (_, frange) = tex.one("filename")?;
    if stride.parse::<usize>().ok()? != from
        || edits.iter().any(|(r, _)| *r == frange || *r == srange)
    {
        return None;
    }
    let n = mesh::stream(dir, tex, from as u64)?;
    if mesh::stream(dir, find(&format!("{res}position"))?, 40) != Some(n)
        || mesh::stream(dir, find(&format!("{res}blend"))?, 32) != Some(n)
    {
        return None;
    }
    let matches = |suffix: &str, h: &str| {
        find(&format!("{prefix}{suffix}")).is_some_and(|x| {
            x.value("hash") == h || RULES.get(x.value("hash")).is_some_and(|r| r.0 == h)
        })
    };
    if !position::PROFILES.iter().any(|p| {
        p[2] == target
            && matches("ib", p[3])
            && (matches("position", p[0])
                || matches("blend", p[1])
                || matches("vertexlimitraise", p[4]))
    }) {
        return None;
    }
    if fmt != Same {
        let bytes = fs::read(source).ok()?;
        if bytes.len() != n * from {
            return None;
        }
        let converted = transcode(&bytes, from, to, fmt)?;
        let file = tempfile::Builder::new()
            .prefix("switchboard-uv-")
            .suffix(".buf")
            .tempfile_in(dir)
            .ok()?;
        let path = file.path().to_owned();
        drop(file);
        edits.push((frange, path.file_name()?.to_str()?.to_owned()));
        edits.push((srange, to.to_string()));
        job.created.push((path, converted));
    }
    edits.push((hash, target.to_owned()));
    Some(())
}
pub(super) fn plan(
    locked: &HashSet<&str>,
    dir: &Path,
    all: &[Section],
    job: &mut Backup,
    edits: &mut Vec<(Range<usize>, String)>,
    report: &mut Report,
) {
    for s in all
        .iter()
        .filter(|s| s.is_override() && known(s.value("hash")) && !locked.contains(s.value("hash")))
    {
        if prepare(dir, all, s, job, edits).is_none() {
            report.issue(format!("[{}] · Legacy UV format {} needs matching streams and mesh IDs. Kept the original buffer.",s.name,s.value("hash")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_components() {
        for &(src, dst, _, _, _) in RULES_UV {
            assert_eq!(RULES[src].0, "!");
            assert!(position::PROFILES.iter().any(|p| p[2] == dst))
        }
        let mut row = vec![0; 20];
        row[4..8].copy_from_slice(&[0x00, 0x3c, 0x00, 0xc0]);
        row[8..16].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        row[16..20].copy_from_slice(&[1, 0, 0, 0x80]);
        let out = transcode(&row, 20, 28, Widen).unwrap();
        assert_eq!(&out[4..8], &1f32.to_le_bytes());
        assert_eq!(&out[8..12], &(-2f32).to_le_bytes());
        assert_eq!(&out[12..20], &row[8..16]);
        assert_eq!(&out[20..24], &2f32.powi(-24).to_le_bytes());
        assert_eq!(&out[24..], &(-0f32).to_le_bytes());
        row[4..6].copy_from_slice(&[0, 0x7c]);
        assert!(transcode(&row, 20, 28, Widen).is_none());
        let mut row = vec![0; 32];
        row[0..4].copy_from_slice(&0.5f32.to_le_bytes());
        row[4..8].copy_from_slice(&1f32.to_le_bytes());
        assert_eq!(
            &transcode(&row, 32, 20, Color).unwrap()[..4],
            &[127, 255, 0, 0]
        );
        row[0..4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(transcode(&row, 32, 20, Color).is_none());
    }

    #[test]
    fn legacy_buffer_roundtrip_for_each_profile() -> Result<()> {
        for &(src, dst, from, to, _) in RULES_UV {
            let tmp = tempfile::tempdir()?;
            let root = tmp.path().join("outfit");
            fs::create_dir(&root)?;
            let history = tmp.path().join("history");
            let profile = position::PROFILES.iter().find(|p| p[2] == dst).unwrap();
            let text = format!(
                "[TextureOverrideDemoIB]\nhash={}\n[TextureOverrideDemoBlend]\nhash={}\n[TextureOverrideDemoTexcoord]\nhash={src}\nvb1=ResourceDemoTexcoord\n[ResourceDemoTexcoord]\nstride={from}\nfilename=old.buf\n[ResourceDemoPosition]\nstride=40\nfilename=p.buf\n[ResourceDemoBlend]\nstride=32\nfilename=b.buf\n",
                profile[3], profile[1]
            );
            let ini = root.join("outfit.ini");
            fs::write(&ini, &text)?;
            fs::write(root.join("p.buf"), [0; 120])?;
            fs::write(root.join("b.buf"), [0; 96])?;
            let run = |undo| execute(&root, &history, undo, |_, _| {});
            fs::write(root.join("old.buf"), vec![0; from * 2])?;
            assert_eq!(run(false).fixes, 0);
            fs::write(root.join("old.buf"), vec![0; from * 3])?;
            let first = run(false);
            assert!(
                first.fixes > 0 && first.issues == 0,
                "{src} {:?}",
                first.lines
            );
            let rows = sections(&fs::read(&ini)?);
            assert_eq!(rows[2].value("hash"), dst);
            assert_eq!(rows[3].value("stride"), to.to_string());
            let file = root.join(rows[3].value("filename"));
            assert_eq!(fs::metadata(&file)?.len(), (to * 3) as u64);
            assert_eq!(run(false).fixes, 0);
            assert!(run(true).title.starts_with("Rolled back"));
            assert_eq!(fs::read_to_string(&ini)?, text);
            assert_eq!(fs::read(root.join("old.buf"))?, vec![0; from * 3]);
            if from != to {
                assert!(!file.exists())
            }
        }
        Ok(())
    }
}
