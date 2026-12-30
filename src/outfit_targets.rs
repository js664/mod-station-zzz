//! User-selected outfit targets. Source meshes, shortcuts and textures stay in place.
//! New draws are built only from supported palettes and whole validated triangles.
use super::*;
use crate::repair::outfit_requirements::named;
use anyhow::bail;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

#[derive(serde::Deserialize)]
struct Mapping {
    source: String,
    target: String,
    joints: Vec<Option<u32>>,
    #[serde(default)]
    cost: Vec<u16>,
    #[serde(default)]
    estimated: Vec<u32>,
    #[serde(default)]
    limited: Vec<(u32, f32)>,
    #[serde(default)]
    target_joint_count: Option<u32>,
}
#[derive(serde::Deserialize)]
struct Identical {
    source: String,
    target: String,
    #[serde(default)]
    hooks: HashMap<String, String>,
    #[serde(default)]
    textures: HashMap<String, String>,
}
static TABLE: LazyLock<Vec<Mapping>> = LazyLock::new(|| {
    [
        include_str!("wise_targets.json"),
        include_str!("belle_targets.json"),
        include_str!("agent_targets.json"),
        include_str!("default_targets.json"),
    ]
    .into_iter()
    .flat_map(|s| serde_json::from_str::<Vec<Mapping>>(s).unwrap())
    .collect()
});
static EXACT: LazyLock<Vec<Identical>> =
    LazyLock::new(|| serde_json::from_str(include_str!("identical_targets.json")).unwrap());
fn family(label: &str) -> &str {
    label.split_once(' ').map_or(label, |s| s.0)
}
fn profile(label: &str) -> Option<&'static Profile> {
    PROFILES.iter().find(|p| p.label == label)
}
pub(crate) fn label(key: &str) -> &'static str {
    named(key).map_or("Default", |r| r.name)
}
const MARK: &str = "\n; Mod Station outfit target v1 ";
const OFF: &str = ";ms-original|";
fn digest(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}
pub(crate) fn managed(data: &[u8]) -> bool {
    std::str::from_utf8(data).is_ok_and(|s| s.contains(MARK))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Choice {
    pub source: String,
    pub current: String,
    pub options: Vec<String>,
    pub variants: Vec<String>,
}
#[derive(Default)]
pub(crate) struct Scan {
    found: Vec<Choice>,
}
impl Scan {
    pub(in crate::repair) fn add(&mut self, data: &[u8], all: &[Section]) {
        let choice = if managed(data) {
            let Some((original, _, target)) = unpack(data).ok() else {
                return;
            };
            if target.starts_with("paused-") {
                return;
            }
            let Some(mut c) = detect(&sections(&original)) else {
                return;
            };
            c.current = target;
            Some(c)
        } else {
            detect(all)
        };
        if let Some(c) = choice {
            self.found.push(c)
        }
    }
    pub fn finish(mut self) -> Option<Choice> {
        if self.found.len() <= 1 {
            return self.found.pop();
        }
        let mut active = self.found.iter().filter(|c| c.source != c.current);
        if let Some(c) = active.next() {
            if active.next().is_some() {
                return None;
            }
            let mut selected = c.clone();
            selected.options = vec![selected.current.clone()];
            return Some(selected);
        }
        let mut choices = BTreeMap::new();
        let mut base = None;
        for c in self.found {
            if named(&c.source).is_none() {
                continue;
            }
            let t = c.options.iter().find(|t| named(t).is_none())?.clone();
            if base.replace(t.clone()).is_some_and(|b| b != t)
                || choices.insert(c.source.clone(), c).is_some()
            {
                return None;
            }
        }
        let variants = choices.keys().cloned().collect();
        let mut choice = choices.pop_first()?.1;
        choice.options = vec![base?];
        choice.variants = variants;
        Some(choice)
    }
}
fn detect(all: &[Section]) -> Option<Choice> {
    let hashes: HashSet<_> = all
        .iter()
        .filter(|s| s.name.starts_with("textureoverride"))
        .map(|s| s.value("hash"))
        .collect();
    if hashes.is_empty() {
        return None;
    }
    let mut families = BTreeMap::<&str, BTreeSet<&str>>::new();
    static SOURCES: LazyLock<Vec<&'static Profile>> = LazyLock::new(|| {
        PROFILES
            .iter()
            .chain(
                migrate::HISTORY
                    .iter()
                    .filter(|r| r.split == "same")
                    .map(|r| &r.then),
            )
            .filter(|p| TABLE.iter().any(|r| r.source == p.label))
            .collect()
    });
    for p in SOURCES.iter() {
        if [p.blend, p.ib, p.uv, p.output]
            .iter()
            .all(|h| hashes.contains(h))
            && all
                .iter()
                .any(|s| s.value("hash") == p.blend && s.has("draw") && s.has("vb2"))
        {
            families
                .entry(family(&p.label))
                .or_default()
                .insert(&p.label);
        }
    }
    if families.len() > 1
        && families.values().any(|parts| {
            parts
                .iter()
                .any(|p| p.ends_with(" Body") || p.ends_with(" Torso"))
        })
    {
        families.retain(|_, parts| {
            parts
                .iter()
                .any(|p| p.ends_with(" Body") || p.ends_with(" Torso"))
        });
    }
    let (src, options) = if families.len() == 1 {
        let (&src, parts) = families.iter().next()?;
        let has = |part: &str| {
            parts
                .iter()
                .any(|p| p.split_once(' ').is_some_and(|(_, v)| v == part))
        };
        // The leg weights in this outfit span both body and hair draws.
        if src == "AliceSummer" && !has("Body") {
            return None;
        }
        if src == "VivianSummer" && !(has("Body") && has("Hair")) {
            return None;
        }
        if !has("Body") && !has("Torso") && !has("Hair") && !has("Legs") && !has("Arm")
            || has("Body") && src == "Belle" && !has("Legs")
        {
            return None;
        }
        let options = TABLE
            .iter()
            .filter(|r| family(&r.source) == src)
            .map(|r| family(&r.target))
            .filter(|&t| {
                t != src
                    && parts.iter().all(|p| {
                        TABLE
                            .iter()
                            .any(|r| r.source == *p && family(&r.target) == t)
                    })
            })
            .collect::<BTreeSet<_>>();
        (src, options)
    } else if families.is_empty() {
        let mut matches = EXACT.iter().filter(|e| {
            e.hooks
                .keys()
                .chain(e.textures.keys())
                .any(|h| hashes.contains(h.as_str()))
        });
        let e = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        (e.source.as_str(), BTreeSet::from([e.target.as_str()]))
    } else {
        return None;
    };
    if options.is_empty() {
        return None;
    }
    let mut options: Vec<_> = options.into_iter().map(String::from).collect();
    options.sort_by_key(|s| (named(s).is_some(), label(s)));
    Some(Choice {
        source: src.into(),
        current: src.into(),
        options,
        variants: vec![],
    })
}

pub(in crate::repair) fn original(data: &[u8]) -> Option<Vec<u8>> {
    if !managed(data) {
        return None;
    }
    unpack(data).ok().map(|v| v.0)
}

// Only generated overrides are checksummed. Shortcuts and author settings can
// change while a target is active and survive switching back.
fn unpack(data: &[u8]) -> Result<(Vec<u8>, Vec<String>, String)> {
    let s = std::str::from_utf8(data)?;
    let Some((base, rest)) = s.split_once(MARK) else {
        ensure!(
            !s.lines().any(|l| l.starts_with(OFF)),
            "Incomplete outfit target. Restore the original first."
        );
        return Ok((data.to_vec(), vec![], String::new()));
    };
    let (header, block) = rest.split_once('\n').context("Incomplete outfit target")?;
    let (target, sig) = header.split_once(' ').context("Missing outfit label")?;
    ensure!(
        digest(block.as_bytes()) == sig.trim(),
        "Target draw edited outside Mod Station. Keep a copy and restore the original."
    );
    let original: String = base
        .split_inclusive('\n')
        .map(|l| l.strip_prefix(OFF).unwrap_or(l))
        .collect();
    let files = sections(block.as_bytes())
        .into_iter()
        .filter_map(|s| {
            let name = s.value("filename");
            if generated_name(name).is_some() {
                Some(name.to_owned())
            } else {
                None
            }
        })
        .collect();
    Ok((original.into_bytes(), files, target.to_string()))
}
fn generated_name(name: &str) -> Option<&str> {
    let (hash, ext) = name.strip_prefix("msfit-")?.split_once('.')?;
    (matches!(ext, "buf" | "ib") && hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit()))
        .then_some(hash)
}
#[derive(Default)]
struct Output {
    alpha_passes: usize,
    integrated_neck: bool,
    stock_passes: usize,
    off: HashSet<usize>,
    text: String,
    files: BTreeMap<String, Vec<u8>>,
    approximate: bool,
    triangles: usize,
}
impl Output {
    fn resource(&mut self, key: &str, layout: &str, bytes: Vec<u8>, ext: &str) {
        let name = format!("msfit-{}.{ext}", digest(&bytes));
        self.files.entry(name.clone()).or_insert(bytes);
        writeln!(
            self.text,
            "\n[ResourceMSFit{key}]\ntype = Buffer\n{layout}\nfilename = {name}"
        )
        .unwrap();
    }
    fn finish(&self, m: &Model<'_>, target: &str) -> Result<Vec<u8>> {
        let mut s = String::new();
        let mut at = 0;
        for sec in m.all.iter().filter(|sec| self.off.contains(&sec.start)) {
            let rng = m.span(sec).context("Ambiguous outfit section")?;
            s.push_str(std::str::from_utf8(&m.data[at..rng.start])?);
            for line in std::str::from_utf8(&m.data[rng.clone()])?.split_inclusive('\n') {
                s.push_str(OFF);
                s.push_str(line);
            }
            at = rng.end;
        }
        s.push_str(std::str::from_utf8(&m.data[at..])?);
        write!(
            s,
            "{MARK}{target} {}\n{}",
            digest(self.text.as_bytes()),
            self.text
        )?;
        let bytes = s.into_bytes();
        ensure!(
            unpack(&bytes)?.0 == m.data,
            "The source cannot be restored exactly"
        );
        Ok(bytes)
    }
}

const MAX_VERTICES: usize = 500_000;

fn stream(m: &Model<'_>, key: &str, width: usize) -> Result<Vec<u8>> {
    let s = m.get(key).context("Missing vertex stream")?;
    ensure!(
        key.starts_with("resource")
            && s.value("stride").parse::<usize>()? == width
            && m.plain(s).is_some(),
        "Unexpected vertex format"
    );
    let file = legacy::asset(m.dir, s, ".buf").context("Missing local vertex data")?;
    let len = file.metadata()?.len();
    ensure!(
        (3..=MAX_VERTICES as u64).contains(&(len / width as u64)) && len % width as u64 == 0,
        "Invalid stream length"
    );
    Ok(fs::read(file)?)
}
fn uv_row(src: &[u8], from: &str, to: &str, out: &mut Vec<u8>) -> Result<()> {
    if from.starts_with('F') && to.starts_with('C') {
        let mut normalized = Vec::new();
        for c in src[..16].chunks_exact(4) {
            let v = f32::from_le_bytes(c.try_into()?);
            ensure!((0.0..=1.0).contains(&v), "Invalid color");
            normalized.push((v * 255.).round() as u8);
        }
        normalized.extend_from_slice(&src[16..]);
        return uv_row(&normalized, &format!("C{}", &from[1..]), to, out);
    }
    ensure!(
        from.starts_with('C') && to.starts_with('C'),
        "Unsupported colour channel"
    );
    out.extend_from_slice(&src[..4]);
    let mut at = 4;
    for (i, d) in to.bytes().enumerate().skip(1) {
        let f = from.as_bytes().get(i).copied();
        for _ in 0..2 {
            match (f, d) {
                (Some(b'h'), b'f') => {
                    out.extend(uv::widen(&src[at..at + 2]).context("Bad UV")?);
                    at += 2;
                }
                (Some(b'f'), b'h') => {
                    let v = half::f16::from_f32(f32::from_le_bytes(src[at..at + 4].try_into()?));
                    ensure!(v.is_finite(), "Invalid UV");
                    out.extend(v.to_le_bytes());
                    at += 4;
                }
                (Some(a), b) if a == b => {
                    let width = if b == b'h' { 2 } else { 4 };
                    out.extend_from_slice(&src[at..at + width]);
                    at += width;
                }
                (None, b'h') => out.extend([0; 2]),
                (None, b'f') => out.extend([0; 4]),
                _ => bail!("Unsupported UV layout"),
            }
        }
    }
    Ok(())
}
#[derive(Default)]
struct Destination {
    pre_active: bool,
    pos: Vec<u8>,
    blend: Vec<u8>,
    tex: Vec<u8>,
    draws: String,
    indices: Vec<u8>,
}
struct Split<'a> {
    rule: &'a Mapping,
    lookup: Vec<Option<u32>>,
    ib: Vec<u8>,
    prefix: Vec<usize>,
}
// Some exporters leave individual duplicated vertices unweighted. Only use
// a full 40-byte match (including normals/tangents) with agreeing donors.
fn restore_duplicate_weights(pos: &[u8], blend: &mut [u8]) -> bool {
    let mut donors: HashMap<&[u8], Option<&[u8]>> = HashMap::new();
    for (p, b) in pos.chunks_exact(40).zip(blend.chunks_exact(32)) {
        if b[..16] == [0; 16] {
            donors.insert(p, None);
        }
    }
    if donors.is_empty() {
        return false;
    }
    let mut ambiguous = HashSet::new();
    for (p, b) in pos.chunks_exact(40).zip(blend.chunks_exact(32)) {
        if b[..16] == [0; 16] {
            continue;
        }
        if let Some(slot) = donors.get_mut(p) {
            let other = slot.get_or_insert(b);
            if b[16..] != other[16..]
                || (0..16).step_by(4).any(|i| {
                    let weight = |r: &[u8]| f32::from_le_bytes(r[i..i + 4].try_into().unwrap());
                    (weight(b) - weight(other)).abs() > 0.00001
                })
            {
                ambiguous.insert(p);
            }
        }
    }
    let copies = donors
        .into_iter()
        .filter_map(|(p, b)| {
            let row: [u8; 32] = b?.try_into().ok()?;
            (!ambiguous.contains(p)).then_some((p, row))
        })
        .collect::<HashMap<_, _>>();
    for (p, b) in pos.chunks_exact(40).zip(blend.chunks_exact_mut(32)) {
        if b[..16] == [0; 16]
            && let Some(src) = copies.get(p)
        {
            b.copy_from_slice(src);
        }
    }
    !copies.is_empty()
}

fn map_skin(rule: &Mapping, b: &[u8]) -> Option<([u8; 32], bool)> {
    map_skin_split(rule, b, &[])
}

fn map_skin_split(rule: &Mapping, b: &[u8], siblings: &[&Mapping]) -> Option<([u8; 32], bool)> {
    let mut mapped = [0u8; 32];
    mapped[..16].copy_from_slice(&b[..16]);
    let mut estimated = !rule.cost.is_empty();
    let mut sum = 0.;
    let mut residual = 0.;
    let mut strongest = (0., 0);
    for i in 0..4 {
        let w = f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().ok()?);
        if !(0.0..=1.0).contains(&w) {
            return None;
        }
        sum += w;
        if w == 0. {
            continue;
        }
        let j = 16 + i * 4;
        let old = u32::from_le_bytes(b[j..j + 4].try_into().ok()?);
        if rule
            .limited
            .iter()
            .any(|&(joint, max)| old == joint && w > max)
        {
            return None;
        }
        let Some(id) = rule.joints.get(old as usize).copied().flatten() else {
            // Some exporters retain small helper influences beyond the last
            // reference slot. Merge only trace mass into the dominant parent.
            if old > 511
                || rule.cost.is_empty()
                    && !siblings
                        .iter()
                        .any(|r| r.joints.get(old as usize).is_some_and(Option::is_some))
            {
                return None;
            }
            residual += w;
            mapped[i * 4..i * 4 + 4].fill(0);
            continue;
        };
        if w > strongest.0 {
            strongest = (w, i * 4);
        }
        if id >= rule.target_joint_count.unwrap_or(512) {
            return None;
        }
        estimated |= rule.estimated.contains(&old);
        mapped[j..j + 4].copy_from_slice(&id.to_le_bytes());
    }
    if residual > 0. {
        // At a split seam tolerate at most 0.2% weight from a known sibling
        // palette, and only after every exact destination has failed.
        estimated = true;
        let tolerance = if rule.cost.is_empty() { 0.002 } else { 0.05 };
        if residual > tolerance || strongest.0 + residual > 1.00001 {
            return None;
        }
        mapped[strongest.1..strongest.1 + 4]
            .copy_from_slice(&(strongest.0 + residual).min(1.).to_le_bytes());
    }
    (0.90..=1.10).contains(&sum).then_some((mapped, estimated))
}

// A rigid buffer stores exactly one joint. Combine weights first because
// several source joints can share a parent after remapping (e.g. Robin).
fn rigid_joint(row: &[u8; 32]) -> (u32, bool) {
    let mut groups = [(0u32, 0f32); 4];
    let mut count = 0;
    for offset in [0, 4, 8, 12] {
        let weight = f32::from_le_bytes(row[offset..offset + 4].try_into().unwrap());
        if weight == 0. {
            continue;
        }
        let id = u32::from_le_bytes(row[offset + 16..offset + 20].try_into().unwrap());
        if let Some((_, sum)) = groups[..count].iter_mut().find(|(j, _)| *j == id) {
            *sum += weight;
        } else {
            groups[count] = (id, weight);
            count += 1;
        }
    }
    let id = groups
        .into_iter()
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
        .unwrap()
        .0;
    (id, count > 1)
}

// Project a draw range through prefix counts. An entire triangle goes to
// exactly one output even where two palettes share seam vertices.
fn range(raw: &str, prefix: &[usize]) -> Result<(usize, usize)> {
    if raw == "auto" {
        return Ok((prefix.last().copied().unwrap_or(0) * 3, 0));
    }
    let values = raw
        .split(',')
        .map(|x| x.trim().parse::<usize>())
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let [len, start, 0] = values.as_slice() else {
        bail!("Unsupported indexed draw")
    };
    ensure!(
        len % 3 == 0
            && start % 3 == 0
            && start
                .checked_add(*len)
                .is_some_and(|x| x / 3 < prefix.len()),
        "Index range outside the mesh"
    );
    let base = prefix[start / 3];
    Ok(((prefix[(start + len) / 3] - base) * 3, base * 3))
}
// A transparency pass inherits the active IB. A split or merged destination
// needs its own ranges, including the offset of any preceding component.
fn alpha_pass(lines: &[String], prefix: &[usize], offset: usize) -> Result<Option<String>> {
    let mut result = String::new();
    let mut depth = 0usize;
    let mut drawn = false;
    let mut blend = false;
    for line in lines {
        if line.starts_with("if ") {
            depth += 1;
        } else if line == "endif" {
            depth = depth
                .checked_sub(1)
                .context("Unbalanced transparency pass")?;
        } else if line.starts_with("elif ") || line == "else" || line.starts_with("else if ") {
            ensure!(depth > 0, "Unbalanced transparency pass");
        } else {
            let (key, value) = line
                .split_once('=')
                .context("Unknown transparency command")?;
            match key.trim() {
                "blend"
                    if !blend
                        && depth == 0
                        && value
                            .split_whitespace()
                            .eq(["add", "src_alpha", "inv_src_alpha"]) =>
                {
                    blend = true
                }
                "drawindexed" if blend => {
                    let (len, first) = range(value.trim(), prefix)?;
                    if len > 0 {
                        drawn = true;
                        writeln!(result, "drawindexed = {len}, {}, 0", offset + first)?;
                    }
                    continue;
                }
                _ => bail!("This shader needs a separate draw mapping"),
            }
        }
        writeln!(result, "{line}")?;
    }
    ensure!(blend && depth == 0, "Incomplete transparency pass");
    Ok(drawn.then_some(result))
}

fn commands(
    m: &Model<'_>,
    part: &Part<'_>,
    prefix: &[usize],
    offset: usize,
    out: &mut Output,
) -> Result<String> {
    ensure!(
        part.body.start == part.hook.start && one_value(part.body, "ib").is_some(),
        "Unsupported index controller"
    );
    let mut text = String::new();
    let mut bound = false;
    let mut levels = 0;
    let mut drawn = false;
    for line in m.lines(part.body).context("Unreadable outfit commands")? {
        if line.starts_with("if ") {
            levels += 1
        }
        if line == "endif" {
            levels -= 1;
            ensure!(levels >= 0, "Unbalanced outfit conditions")
        }
        if line.starts_with("if ")
            || line.starts_with("elif ")
            || line.starts_with("else ")
            || matches!(line.as_str(), "else" | "endif")
        {
            writeln!(text, "{line}")?;
            continue;
        }
        let (k, v) = line.split_once('=').context("Unsupported draw command")?;
        let (k, v) = (k.trim(), v.trim());
        match k {
            "hash" | "match_first_index" | "match_index_count" | "handling" => (),
            "ib" => {
                if part.inherited {
                    let (count, _) = range("auto", prefix)?;
                    writeln!(text, "drawindexed = {count}, {offset}, 0")?;
                    drawn = true;
                } else {
                    ensure!(!bound && levels == 0, "Conditional index binding");
                }
                bound = true;
            }
            "this" if part.inherited && v == "null" && levels > 0 => (),
            "ps-t9" if v.starts_with("resource") && m.get(v).is_some() => writeln!(text, "{line}")?,
            "drawindexed" => {
                ensure!(bound, "Draw before binding");
                let (len, first) = range(v, prefix)?;
                if len > 0 {
                    drawn = true;
                    writeln!(text, "drawindexed = {len}, {}, 0", offset + first)?;
                }
            }
            "run" if bound && v.starts_with("customshader") => {
                let shader = m.get(v).context("Missing outfit shader")?;
                let lines = m.lines(shader).context("Ambiguous outfit shader")?;
                if let Some(pass) = alpha_pass(&lines, prefix, offset)? {
                    out.alpha_passes += 1;
                    let name = format!("CustomShaderMSFitAlpha{}", out.alpha_passes);
                    ensure!(
                        out.text.len() + pass.len() < 8 * 1024 * 1024,
                        "Too many shader passes"
                    );
                    writeln!(out.text, "\n[{name}]\n{pass}")?;
                    writeln!(text, "run = {name}")?;
                    drawn = true;
                }
            }
            "run" if v == r"commandlist\zzmi\settextures" || v == "commandlistskintexture" => {
                writeln!(text, "{line}")?
            }
            _ if k.starts_with(r"resource\zzmi\") || k.starts_with("$active") && v == "1" => {
                writeln!(text, "{line}")?
            }
            _ => bail!("Unsupported draw controller · {k}"),
        }
    }
    ensure!(
        bound && drawn && levels == 0,
        "No complete draw for this target"
    );
    Ok(text)
}
fn convert_part(
    m: &Model<'_>,
    p: &Profile,
    revision: Option<&migrate::Revision>,
    rules: &[&Mapping],
    out: &mut Output,
    outputs: &mut BTreeMap<String, Destination>,
) -> Result<()> {
    let skin = m.single(p.blend).context("Missing skin hook")?;
    let tex = m.single(p.uv).context("Missing UV hook")?;
    let cap = m.single(p.output).context("Missing vertex limit")?;
    ensure!(
        skin.value("handling") == "skip"
            && !skin.has("run")
            && !tex.has("run")
            && !skin.has("match_first_index"),
        "Custom skinning controller"
    );
    let mut pre_active = false;
    for l in m.lines(skin).context("Unsupported skin script")? {
        let compact = l.replace([' ', '\t'], "");
        if compact == "pre$active=1"
            && l.starts_with("pre")
            && l[3..].starts_with(char::is_whitespace)
        {
            pre_active = true;
            continue;
        }
        ensure!(
            compact == "endif"
                || p.label == "SigridSummer Body"
                    && matches!(compact.as_str(), "match_priority=1" | "$beach=1")
                || compact.starts_with("ifdraw_type==")
                || compact.starts_with("elifdraw_type==")
                || compact.starts_with(r"if$\zzmiv1\is_legacy==0&&(draw_type==")
                || compact.split_once('=').is_some_and(|(k, v)| matches!(
                    k,
                    "hash" | "vb0" | "vb1" | "vb2" | "handling" | "draw" | "checktextureoverride"
                ) || k.starts_with("$active")
                    && v == "1"),
            "A custom visibility condition needs its own mapping"
        );
    }
    ensure!(
        m.plain(tex).is_some() && m.plain(cap).is_some(),
        "Conditional texture coordinates"
    );
    let n = draw_count(skin.value("draw")).context("Unsupported skin draw")?;
    let (bstride, fmt) = revision
        .map_or(p, |r| r.now)
        .layout()
        .context("Unknown source layout")?;
    let fmt = revision.map_or(fmt, |r| r.from);
    let stride = migrate::width(fmt);
    ensure!(
        matches!(bstride, 4 | 16 | 32) && n <= MAX_VERTICES,
        "Unsupported skin format"
    );
    let mut pos = stream(m, skin.value("vb0"), 40)?;
    // Alice's alternate body can use Y-up while her separate belt already
    // uses Z-up. Check the actual body, and rotate all three vectors together.
    if p.label == "AliceSummer Body" {
        let mut hi = [0f32; 2];
        for row in pos.chunks_exact(40) {
            for (i, d) in hi.iter_mut().enumerate() {
                let axis = f32::from_le_bytes(row[4 + i * 4..8 + i * 4].try_into()?);
                ensure!(axis.is_finite(), "Invalid model coordinates");
                *d = d.max(axis.abs());
            }
        }
        if hi[0] > 1. && hi[1] < 0.6 {
            for row in pos.chunks_exact_mut(40) {
                for at in [0, 12, 24] {
                    let y = f32::from_le_bytes(row[at + 4..at + 8].try_into()?);
                    let z = f32::from_le_bytes(row[at + 8..at + 12].try_into()?);
                    row[at + 4..at + 8].copy_from_slice(&(-z).to_le_bytes());
                    row[at + 8..at + 12].copy_from_slice(&y.to_le_bytes());
                }
            }
        } else {
            ensure!(hi[1] > 1. && hi[0] < 0.6, "Unrecognized body orientation")
        }
    }
    let mut blend = stream(
        m,
        one_value(skin, "vb2").context("Multiple bone buffers")?,
        bstride,
    )?;
    if bstride == 4 {
        blend = blend
            .chunks_exact(4)
            .flat_map(|src| {
                let mut row = [0; 32];
                row[..4].copy_from_slice(&1f32.to_le_bytes());
                row[16..20].copy_from_slice(src);
                row
            })
            .collect();
    }
    if bstride == 16 {
        blend = blend
            .chunks_exact(16)
            .flat_map(|b| {
                let mut row = [0u8; 32];
                row[..8].copy_from_slice(&b[..8]);
                row[16..24].copy_from_slice(&b[8..]);
                row
            })
            .collect();
    }
    if let Some(rev) = revision.filter(|r| !r.joints.is_empty()) {
        migrate::remap(&mut blend, &rev.joints).context("Retired joint in this outfit")?;
    }
    let uv = stream(m, tex.value("vb1"), stride)?;
    ensure!(
        pos.len() == n * 40 && blend.len() == n * 32 && uv.len() == n * stride,
        "The vertex counts do not match this outfit"
    );
    out.approximate |= restore_duplicate_weights(&pos, &mut blend);
    let draws = m
        .resolve_draws(p, true)
        .with_context(||{
            let incomplete = m.by_hash.get(p.ib).into_iter().flatten().map(|&i|&m.all[i]).find(|s|s.has("match_first_index") && !s.has("ib") && !m.stock_textures(p,s));
            if let Some(s)=incomplete{
                format!("{} · [{}] has no supported index binding. This draw needs a custom conversion.",p.label,s.name)
            }else{
                format!("{} · Could not verify the index data or draw commands for {}. Check the original mod files.",p.label,p.ib)
            }
        })?;
    // A common unconditional skip also suppresses omitted subparts.
    ensure!(
        (draws.complete
            || draws
                .common
                .is_some_and(|s| s.fields.len() == 2 && m.plain(s).is_some()))
            && draws.high < n,
        "Incomplete draw groups"
    );
    out.off.extend([skin.start, tex.start, cap.start]);
    if let Some(common) = draws.common {
        out.off.insert(common.start);
    }
    let mut routes = rules
        .iter()
        .map(|&rule| Split {
            rule,
            lookup: vec![None; n],
            ib: vec![],
            prefix: vec![],
        })
        .collect::<Vec<_>>();
    let merged = matches!(
        p.label.as_str(),
        "BelleSunlight Body" | "BelleBrilliance Body"
    );
    let body_switch = m.all.iter().any(|s| {
        s.name.starts_with("key")
            && s.value("$body").replace(' ', "") == "0,1"
            && s.value("type") == "cycle"
    });
    let mut collar: [[HashSet<usize>; 2]; 2] = Default::default();
    for part in draws.parts {
        out.off.insert(part.hook.start);
        if !part.body.has("ib") && m.stock_textures(p, part.body) {
            out.stock_passes += 1;
            continue;
        }
        if !part.body.has("ib") || skip_null(part.body) {
            continue;
        }
        let res = m
            .get(one_value(part.body, "ib").context("Multiple index resources")?)
            .context("Missing index resource")?;
        let width = mesh::index_width(res).context("Unsupported indices")?;
        let file = legacy::asset(m.dir, res, ".ib").context("Missing index buffer")?;
        ensure!(
            file.metadata()?.len() <= 24_000_000,
            "Index buffer too large"
        );
        let raw = fs::read(file)?;
        ensure!(
            !raw.is_empty() && raw.len() % (3 * width) == 0,
            "Incomplete triangle"
        );
        for r in &mut routes {
            r.prefix.clear();
            r.prefix.push(0);
            r.ib.clear();
        }
        let visible = if merged {
            // Check every state of a two-way body switch, or require an
            // unconditional collar for more complex scripts.
            let prefix: Vec<_> = (0..=raw.len() / (3 * width)).collect();
            let mut shown = vec![if part.inherited { 3u8 } else { 0 }; prefix.len() - 1];
            let mut group = 0;
            let mut depth = 0i32;
            for line in m.lines(part.body).context("Invalid draw script")? {
                if depth == 0 && line.starts_with("if ") {
                    group = if body_switch && line.replace(' ', "") == "if$body==0" {
                        1
                    } else {
                        0
                    };
                }
                if depth == 1 && (line.starts_with("elif ") || line.starts_with("else")) {
                    group = if group == 1 && line.replace(' ', "") == "elif$body==1" {
                        2
                    } else {
                        0
                    };
                }
                if line.starts_with("if ") {
                    depth += 1;
                }
                if line == "endif" {
                    depth -= 1;
                }
                if let Some((k, v)) = line.split_once('=') {
                    if k.trim() == "drawindexed" && depth <= 1 {
                        let (len, first) = range(v.trim(), &prefix)?;
                        for mask in &mut shown[first / 3..(first + len) / 3] {
                            *mask |= if depth == 0 { 3 } else { group };
                        }
                    }
                }
            }
            shown
        } else {
            Vec::new()
        };
        for (tri_id, tri) in raw.chunks_exact(width * 3).enumerate() {
            let mut ids = [0usize; 3];
            for (id, b) in ids.iter_mut().zip(tri.chunks_exact(width)) {
                *id = if width == 4 {
                    u32::from_le_bytes(b.try_into()?) as usize
                } else {
                    u16::from_le_bytes(b.try_into()?) as usize
                };
                ensure!(*id < n, "Triangle outside skin");
            }
            if merged && visible[tri_id] != 0 {
                for id in ids {
                    let [x, y, z] = coordinates(&pos[id * 40..])?;
                    if x.abs() <= 0.055
                        && y.abs() <= 0.075
                        && (1.34..=1.37).contains(&z)
                        && x.abs() > 0.005
                    {
                        for (v, states) in collar.iter_mut().enumerate() {
                            if visible[tri_id] & (1 << v) != 0 {
                                states[usize::from(x > 0.)].insert(id);
                            }
                        }
                    }
                }
            }
            let best = if routes.len() > 1 && routes.iter().all(|r| !r.rule.cost.is_empty()) {
                routes
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, r)| {
                        let mut sum = 0.;
                        for j in ids {
                            let b = &blend[j * 32..j * 32 + 32];
                            for at in [0, 4, 8, 12] {
                                let w = f32::from_le_bytes(b[at..at + 4].try_into().ok()?);
                                if w == 0. {
                                    continue;
                                }
                                let old = u32::from_le_bytes(b[at + 16..at + 20].try_into().ok()?)
                                    as usize;
                                (*r.rule.joints.get(old)?)?;
                                sum += w * *r.rule.cost.get(old)? as f32;
                            }
                        }
                        Some((idx, sum))
                    })
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(i, _)| i)
            } else {
                None
            };
            let choose = |fallback: bool| {
                rules.iter().enumerate().find_map(|(id, rule)| {
                    if best.is_some_and(|choice| choice != id) {
                        return None;
                    }
                    let mapped = ids.map(|j| {
                        let row = &blend[32 * j..32 * j + 32];
                        if fallback {
                            map_skin_split(rule, row, rules)
                        } else {
                            map_skin(rule, row)
                        }
                    });
                    mapped.iter().all(Option::is_some).then_some((id, mapped))
                })
            };
            let (selected, mapped) = choose(false)
                .or_else(|| if rules.len() > 1 { choose(true) } else { None })
                .with_context(|| format!("{} has joints outside the target skeleton", p.label))?;
            for (route_id, r) in routes.iter_mut().enumerate() {
                if route_id == selected {
                    let dst = outputs.entry(r.rule.target.clone()).or_default();
                    let target = profile(&r.rule.target).context("Unknown target model")?;
                    let (b, to) = target.layout().context("Missing target layout")?;
                    ensure!(matches!(b, 4 | 16 | 32), "Unsupported target skin");
                    for (i, j) in ids.into_iter().enumerate() {
                        let idx = if let Some(idx) = r.lookup[j] {
                            idx
                        } else {
                            let (row, approx) = mapped[i].unwrap();
                            out.approximate |= approx;
                            let idx = (dst.pos.len() / 40) as u32;
                            ensure!((idx as usize) < MAX_VERTICES, "Combined mesh too large");
                            dst.pos.extend_from_slice(&pos[40 * j..40 * j + 40]);
                            match b {
                                4 => {
                                    let (joint, reduced) = rigid_joint(&row);
                                    out.approximate |= reduced;
                                    dst.blend.extend_from_slice(&joint.to_le_bytes());
                                }
                                16 => {
                                    ensure!(
                                        row[8..16] == [0; 8],
                                        "The target accepts only two joint influences"
                                    );
                                    dst.blend.extend_from_slice(&row[..8]);
                                    dst.blend.extend_from_slice(&row[16..24]);
                                }
                                _ => dst.blend.extend(row),
                            }
                            uv_row(&uv[stride * j..stride * j + stride], fmt, to, &mut dst.tex)?;
                            r.lookup[j] = Some(idx);
                            idx
                        };
                        r.ib.extend(idx.to_le_bytes());
                    }
                }
                r.prefix.push(r.ib.len() / 12);
            }
            out.triangles += 1;
        }
        for r in &mut routes {
            if r.ib.is_empty() {
                continue;
            }
            // Multiple parts can share a destination. Bind one index buffer and
            // rebase every conditional range to its own slice.
            let dst = outputs.get_mut(&r.rule.target).unwrap();
            dst.pre_active |= pre_active;
            let commands = commands(m, &part, &r.prefix, dst.indices.len() / 4, out)?;
            dst.draws.push_str(&commands);
            dst.indices.append(&mut r.ib);
        }
    }
    out.integrated_neck |= collar.iter().flatten().all(|side| side.len() >= 4);
    Ok(())
}

fn coordinates(row: &[u8]) -> Result<[f32; 3]> {
    let v = [0, 4, 8].map(|i| f32::from_le_bytes(row[i..i + 4].try_into().unwrap()));
    ensure!(
        v.iter().all(|c| c.is_finite() && c.abs() < 100.),
        "Invalid mesh coordinates"
    );
    Ok(v)
}

// Only carry visibility switches. Geometry needs a full palette conversion.
fn redirect_visibility(m: &Model<'_>, out: &mut Output, from: &str, to: &str) -> Result<()> {
    // A real accessory mesh gets its own projection. Redirect only standalone
    // visibility hooks, never the source IB of an already projected part.
    if !m.by_hash.contains_key(from)
        || PROFILES.iter().any(|p| {
            p.ib == from
                && [p.blend, p.uv, p.output]
                    .iter()
                    .all(|h| m.by_hash.contains_key(h))
        })
    {
        return Ok(());
    }
    let s = m.single(from).context("Duplicate visibility controls")?;
    ensure!(
        !m.by_hash.contains_key(to)
            && s.value("handling") == "skip"
            && s.fields
                .iter()
                .all(|(k, _, _)| matches!(k.as_str(), "handling" | "hash")
                    || k.starts_with("if $")
                    || k.starts_with("elif $")),
        "Unsupported accessory control"
    );
    let mut section = m.text(s).context("Ambiguous accessory control")?.to_owned();
    let range = s.one("hash").context("Missing accessory ID")?.1;
    section.replace_range(range.start - s.start..range.end - s.start, to);
    writeln!(out.text, "{section}")?;
    out.off.insert(s.start);
    Ok(())
}

fn shared_part(p: &Profile, other: &str) -> bool {
    PROFILES.iter().any(|q| {
        family(&q.label) == other
            && q.position == p.position
            && q.blend == p.blend
            && q.ib == p.ib
            && q.uv == p.uv
            && q.output == p.output
            && q.parts == p.parts
    })
}
// Some exporters rebind the body's stream-output buffer under a second
// part to draw sleeves. Move that exact pass back to its owning index
// buffer before splitting. Re-project the disabled sections onto the real
// file so restoration can still recover every original line.
fn render(m: &Model<'_>, src: &str, target: &str) -> Result<Output> {
    let Some(hook) = m
        .all
        .iter()
        .find(|s| s.value("resourcebodyso0") == "ref so0")
    else {
        return render_model(m, src, target);
    };
    let body = profile(&format!("{src} Body")).context("Missing body for shared draw")?;
    let tex = m.single(body.uv).context("Ambiguous shared draw UVs")?;
    let primary = m
        .all
        .iter()
        .find(|s| s.value("hash") == body.ib && s.value("match_first_index") == "0")
        .context("Missing primary index binding")?;
    let other = m
        .all
        .iter()
        .find(|s| s.value("vb0") == "resourcebodyso0")
        .context("Unresolved stream output")?;
    ensure!(
        hook.value("hash") == body.blend
            && other.value("vb3") == "resourcebodyso0"
            && other.value("vb1") == tex.value("vb1")
            && one_value(hook, "vb2") == Some(other.value("vb2"))
            && other
                .fields
                .iter()
                .filter(|(k, _, _)| k == "ib")
                .map(|f| f.1.as_str())
                .collect::<Vec<_>>()
                .as_slice()
                == [
                    other
                        .fields
                        .iter()
                        .find(|f| f.0 == "ib")
                        .context("Missing sleeve draw")?
                        .1
                        .as_str(),
                    primary.value("ib")
                ],
        "Ambiguous second draw pass"
    );
    let mut script = m.lines(other).context("Shared draw script")?;
    let start = script
        .iter()
        .position(|l| l.replace(' ', "") == "resourcetemp0=refvs-cb0")
        .context("Unknown secondary draw")?;
    ensure!(
        start > 0 && script[start - 1].starts_with("if "),
        "Conditional pass missing"
    );
    let pass = script.split_off(start - 1);
    let bind = pass
        .iter()
        .position(|l| l.replace(' ', "") == "vs-cb1=refresourcecaputrecb1")
        .context("Missing draw capture")?;
    let end = pass
        .iter()
        .position(|l| l.replace(' ', "") == "vs-cb0=refresourcetemp0")
        .context("Missing draw restore")?;
    ensure!(
        bind < end
            && pass.len() == end + 3
            && pass.last().unwrap() == "endif"
            && pass[end + 1].replace(' ', "") == "vs-cb1=refresourcetemp1"
            && pass[1..=bind]
                .iter()
                .all(|l| l.split_once('=').is_some_and(|(k, _)| matches!(
                    k.trim(),
                    "resourcetemp0"
                        | "resourcetemp1"
                        | "ib"
                        | "vb0"
                        | "vb1"
                        | "vb2"
                        | "vb3"
                        | "vs-cb0"
                        | "vs-cb1"
                ))),
        "Unsupported secondary draw"
    );
    let mut main = m.lines(primary).context("Primary draw script")?;
    main.retain(|l| {
        !matches!(
            l.replace(' ', "").as_str(),
            "resourcecaputrecb0=copyvs-cb0unless_null" | "resourcecaputrecb1=copyvs-cb1unless_null"
        )
    });
    main.push(pass[0].clone());
    main.extend_from_slice(&pass[bind + 1..end]);
    main.push("endif".into());
    let mut skin = m.lines(hook).context("Primary binding")?;
    skin.retain(|l| l.replace(' ', "") != "resourcebodyso0=refso0");
    let mut data = m.data.to_vec();
    let mut edits = vec![];
    for (sec, lines) in [(other, script), (primary, main), (hook, skin)] {
        edits.push((
            m.span(sec).context("Ambiguous pass")?,
            format!("[{}]\n{}\n", sec.name, lines.join("\n")),
        ));
    }
    ensure!(splice(&mut data, edits), "Overlapping pass");
    let cfg = sections(&data);
    let tmp = Model::new(m.dir, &data, &cfg, &[]);
    let mut output = render_model(&tmp, src, target)?;
    let mut rebound = HashSet::new();
    for s in cfg.iter().filter(|s| output.off.contains(&s.start)) {
        rebound.insert(m.get(&s.name).context("Original section missing")?.start);
    }
    ensure!(
        rebound.len() == output.off.len() && rebound.contains(&other.start),
        "Incomplete second pass"
    );
    output.off = rebound;
    Ok(output)
}

// Some exporters leave dangling IB assignments on texture-only face/hair
// selectors. Reuse game geometry only when both outfits have the same IB
// and part range, and the script contains no actual mesh replacement.
fn shared_selector(m: &Model<'_>, s: &Section, src: &str, target: &str) -> Option<String> {
    let source = PROFILES.iter().find(|p| {
        family(&p.label) == src
            && p.ib == s.value("hash")
            && (p.label.ends_with(" Hair") || p.label.ends_with(" Face"))
            && m.part_matches(p, s).is_some()
    })?;
    let tag = source.label.split_once(' ')?.1;
    let dest = profile(&format!("{target} {tag}"))?;
    if source.ib != dest.ib
        || source.parts != dest.parts
        || [source, dest].iter().any(|p| {
            [p.blend, p.uv, p.output, p.position]
                .iter()
                .any(|h| m.by_hash.contains_key(h))
        })
        || s.value("run") != r"commandlist\zzmi\settextures"
        || s.one("run").is_none()
    {
        return None;
    }
    let mut result = String::new();
    let mut depth = 0usize;
    let mut texture = false;
    let lines = m.lines(s)?;
    for (i, line) in lines.iter().enumerate() {
        if line.starts_with("if ") {
            depth += 1;
        } else if line == "endif" {
            if depth == 0 && i > 0 && i + 1 == lines.len() && lines[i - 1].starts_with("run") {
                continue;
            }
            depth = depth.checked_sub(1)?;
        } else if line.starts_with("elif ") || line == "else" || line.starts_with("else if ") {
            if depth == 0 {
                return None;
            }
        } else {
            let (k, v) = line.split_once('=')?;
            let v = v.trim();
            match k.trim() {
                "hash" | "match_first_index" | "match_index_count" | "run" if depth == 0 => (),
                "ib" if depth == 0
                    && s.one("ib").is_some()
                    && v.starts_with("resource")
                    && !v.contains('\\')
                    && !m.by_name.contains_key(v) =>
                {
                    continue;
                }
                r"resource\zzmi\diffuse"
                | r"resource\zzmi\normalmap"
                | r"resource\zzmi\lightmap"
                | r"resource\zzmi\materialmap"
                | r"resource\zzmi\glowmap" => {
                    let resource = v.strip_prefix("ref ")?.trim();
                    if !resource.starts_with("resource") {
                        return None;
                    }
                    m.get(resource)?.one("filename")?;
                    texture = true;
                }
                _ => return None,
            }
        }
        writeln!(result, "{line}").ok()?;
    }
    (depth == 0 && texture).then_some(result)
}

fn render_model(m: &Model<'_>, src: &str, target: &str) -> Result<Output> {
    let mut out = Output::default();
    ensure!(
        !m.by_name.keys().any(|k| k.contains("msfit")),
        "Reserved resource name already in use"
    );
    let mesh = TABLE
        .iter()
        .filter(|r| family(&r.source) == src)
        .filter_map(|r| profile(&r.source))
        .any(|p| m.by_hash.contains_key(p.blend));
    if let Some(ex) = EXACT
        .iter()
        .find(|e| e.source == src && e.target == target && !mesh)
    {
        let mut hits = HashSet::new();
        for s in m.all.iter().filter(|s| s.is_override()) {
            let h = s.value("hash");
            if let Some(to) = ex.hooks.get(h).or_else(|| ex.textures.get(h)) {
                ensure!(
                    !m.by_hash.contains_key(to.as_str()) && hits.insert(h),
                    "Conflicting target hooks"
                );
                let mut section = m.text(s).context("Ambiguous texture overrides")?.to_owned();
                let range = s.one("hash").unwrap().1;
                section.replace_range(range.start - s.start..range.end - s.start, to);
                writeln!(out.text, "{section}")?;
                out.off.insert(s.start);
            } else if !ex.hooks.is_empty() {
                ensure!(
                    matches!(h, "f6ef8f3a" | "96baf0ee"),
                    "Mixed character overrides cannot use a face-only swap"
                );
            } else {
                ensure!(
                    PROFILES
                        .iter()
                        .filter(|p| family(&p.label) == src)
                        .any(|p| [p.blend, p.uv, p.ib, p.output, p.position].contains(&h)),
                    "This texture set needs a separate mapping"
                );
            }
        }
        ensure!(
            !hits.is_empty() && hits.len() >= ex.hooks.len(),
            "Incomplete target hooks"
        );
        return Ok(out);
    }
    if src == "SigridSummer" {
        redirect_visibility(m, &mut out, "b4f608f5", "add6ff13")?;
        for s in m.all.iter().filter(|s| {
            matches!(s.value("hash"), "018ea72c" | "12febbbd")
                && s.value("$beach") == "0"
                && s.fields.len() == 2
        }) {
            out.off.insert(s.start);
        }
    }
    let mut outputs = BTreeMap::new();
    let mut originals = BTreeSet::new();
    for p in PROFILES.iter().filter(|p| family(&p.label) == src) {
        if p.label.ends_with(" Face") {
            continue;
        }
        let matches = |p: &Profile| {
            [p.blend, p.ib, p.uv, p.output]
                .iter()
                .all(|h| m.by_hash.contains_key(h))
        };
        let revision = if matches(p) {
            None
        } else {
            let mut revisions = migrate::HISTORY
                .iter()
                .filter(|r| r.now.label == p.label && r.split == "same" && matches(&r.then));
            let Some(rev) = revisions.next() else {
                continue;
            };
            ensure!(
                revisions.next().is_none(),
                "Could not identify the original mesh version"
            );
            Some(rev)
        };
        let rules = TABLE
            .iter()
            .filter(|r| r.source == p.label && family(&r.target) == target)
            .collect::<Vec<_>>();
        if rules.is_empty() && shared_part(p, target) {
            continue;
        }
        ensure!(!rules.is_empty(), "{} has no supported conversion", p.label);
        convert_part(
            m,
            revision.map_or(p, |r| &r.then),
            revision,
            &rules,
            &mut out,
            &mut outputs,
        )?;
        originals.insert(p.label.split_once(' ').unwrap().1);
    }
    ensure!(!outputs.is_empty(), "No matching outfit geometry");
    let body = originals.contains("Body") || originals.contains("Torso");
    let core = if profile(&format!("{target} Torso")).is_some() {
        "Torso"
    } else {
        "Body"
    };
    ensure!(
        body || !outputs.contains_key(&format!("{target} {core}")),
        "A separate accessory cannot replace the whole body"
    );
    ensure!(
        originals.contains("Hair") || !outputs.contains_key(&format!("{target} Hair")),
        "A hat alone cannot replace the hair"
    );
    if body {
        ensure!(
            !matches!(
                src,
                "WiseSkies" | "WiseCrane" | "BelleSunlight" | "BelleBrilliance"
            ) || originals.contains("Neck")
                || out.integrated_neck,
            "This outfit needs a complete neck mesh"
        );
        ensure!(
            src != "Belle" || originals.contains("Legs"),
            "A complete default Belle outfit needs both body and legs"
        );
        ensure!(
            outputs.contains_key(&format!("{target} {core}")),
            "Target body is missing"
        );
        if matches!(
            src,
            "AstraChandelier" | "SigridSummer" | "YeShunguangDawnlight"
        ) {
            ensure!(
                outputs.contains_key(&format!("{target} Legs")),
                "This mod has no compatible legs"
            );
        }
        if src == "LucySummer" {
            ensure!(
                outputs.contains_key("Lucy Belt"),
                "Missing lower body geometry"
            )
        }
        if target == "Belle" {
            ensure!(
                outputs.contains_key("Belle Legs"),
                "The source has no leg geometry"
            )
        }
        if matches!(
            target,
            "WiseSkies" | "WiseCrane" | "BelleSunlight" | "BelleBrilliance"
        ) {
            ensure!(
                outputs.contains_key(&format!("{target} Neck")),
                "The source has no neck geometry"
            )
        }
    }
    if src == "JaneSummer" && body {
        ensure!(
            outputs.contains_key("Jane Arms"),
            "The mod has no compatible arm geometry"
        );
    }
    if src == "YuzuhaSummer" {
        ensure!(
            body && outputs.contains_key("Yuzuha Legs"),
            "This outfit needs the hand and leg geometry"
        );
        for (src, dst) in [
            ("51cedd4a", "81bca595"),
            ("d48c957d", "cf3172e4"),
            ("14ac0d52", "e72984d1"),
        ] {
            redirect_visibility(m, &mut out, src, dst)?;
        }
    }
    if src == "AliceSummer" {
        ensure!(
            body && outputs.contains_key("Alice Legs"),
            "The mod has no compatible legs"
        );
        redirect_visibility(m, &mut out, "2fcd160b", "bd2277ef")?;
    }
    if src == "VivianSummer" {
        ensure!(
            originals.contains("Hair") && body && outputs.contains_key("Vivian Hair"),
            "This outfit needs both hair and body"
        );
        redirect_visibility(m, &mut out, "0015d191", "e69dfc8c")?;
    }
    for s in m
        .all
        .iter()
        .filter(|s| s.name.starts_with("textureoverride"))
    {
        if out.off.contains(&s.start) {
            continue;
        }
        let h = s.value("hash");
        if let Some(selector) = shared_selector(m, s, src, target) {
            out.off.insert(s.start);
            writeln!(
                out.text,
                "\n[TextureOverrideMSFitSelector{}]\n{selector}",
                s.start
            )?;
            continue;
        }
        for p in PROFILES.iter().filter(|p| {
            [src, target].contains(&family(&p.label))
                && !p.label.ends_with(" Face")
                && [p.blend, p.ib, p.uv, p.output, p.position].contains(&h)
        }) {
            let other = if family(&p.label) == src { target } else { src };
            if shared_part(p, other) && !outputs.contains_key(&p.label) {
                continue;
            }
            // Stock-UV accessory edits have neither a standalone UV nor a
            // count override. They stay on the original outfit when no
            // corresponding target exists. Never treat a body this way.
            if family(&p.label) == src
                && matches!(
                    p.label.split_once(' ').unwrap().1,
                    "Player" | "Necktie" | "Earring" | "Hairpin" | "Hat"
                )
                && !m.by_hash.contains_key(p.uv)
                && !m.by_hash.contains_key(p.output)
                && (m.by_hash.contains_key(p.blend)
                    || body
                        && h == p.ib
                        && s.has("ib")
                        && m.part_matches(p, s).is_some()
                        && s.has("drawindexed")
                        && m.plain(s).is_some())
                && m.by_hash.contains_key(p.ib)
                && !PROFILES.iter().any(|q| {
                    family(&q.label) == target && [q.blend, q.uv, q.output, q.ib].contains(&h)
                })
            {
                out.approximate = true;
                continue;
            }
            // Suppressing a source-only accessory cannot suppress the new body.
            if family(&p.label) == src
                && h == p.ib
                && s.value("handling") == "skip"
                && s.fields.iter().all(|(k, _, _)| {
                    matches!(
                        k.as_str(),
                        "hash" | "handling" | "match_first_index" | "match_index_count"
                    )
                })
                && m.plain(s).is_some()
                && !PROFILES
                    .iter()
                    .any(|q| family(&q.label) == target && q.ib == h)
            {
                out.off.insert(s.start);
                continue;
            }
            bail!(
                "Extra {} hook {h} would conflict with the new outfit",
                p.label
            );
        }
    }
    for p in PROFILES.iter().filter(|p| family(&p.label) == target) {
        let tag = p.label.split_once(' ').unwrap().1;
        let dst = outputs.remove(&p.label);
        if dst.is_none()
            && !(body
                && matches!(
                    tag,
                    "Bag"
                        | "Shirt"
                        | "Player"
                        | "Necktie"
                        | "BackRibbon"
                        | "Hat"
                        | "ArmsRibbons"
                        | "Tassel"
                        | "TransparentCloth"
                        | "Jacket"
                        | "Cape"
                        | "RedCloth"
                        | "Helmet"
                        | "Coins"
                        | "Earring"
                ))
        {
            continue;
        }
        let mut cmds = None;
        if let Some(d) = dst {
            let n = d.pos.len() / 40;
            let (skin_width, uv) = p.layout().context("Unsupported UV stride")?;
            let width = migrate::width(uv);
            ensure!(
                n >= 3 && n * skin_width == d.blend.len() && n * width == d.tex.len(),
                "Incomplete output streams"
            );
            for (role, step, data) in [
                ("Position", 40, d.pos),
                ("Blend", skin_width, d.blend),
                ("Texcoord", width, d.tex),
            ] {
                out.resource(
                    &format!("{tag}{role}"),
                    &format!("stride = {step}"),
                    data,
                    "buf",
                );
            }
            let active = if d.pre_active {
                "\n    pre $active = 1"
            } else {
                ""
            };
            writeln!(
                out.text,
                r"
[TextureOverrideMSFit{tag}Blend]
hash = {}
handling = skip
vb2 = ResourceMSFit{tag}Blend
if DRAW_TYPE == 2 || DRAW_TYPE == 4
    vb1 = ResourceMSFit{tag}Texcoord
    if $\ZZMIv1\is_legacy == 0
        checktextureoverride = ib
    endif
elif DRAW_TYPE == 1
    vb0 = ResourceMSFit{tag}Position
    draw = {n}, 0{active}
endif

[TextureOverrideMSFit{tag}Texcoord]
hash = {}
vb1 = ResourceMSFit{tag}Texcoord

[TextureOverrideMSFit{tag}VertexLimitRaise]
hash = {}
override_vertex_count = {n}
override_byte_stride = 40",
                p.blend, p.uv, p.output
            )?;
            out.resource(
                &format!("{tag}Indices"),
                "format = DXGI_FORMAT_R32_UINT",
                d.indices,
                "ib",
            );
            cmds = Some(format!("ib = ResourceMSFit{tag}Indices\n{}", d.draws));
        }
        for (i, (start, count)) in p.parts.iter().enumerate() {
            writeln!(
                out.text,
                "\n[TextureOverrideMSFit{tag}Part{i}]\nhash = {}\nmatch_first_index = {start}\nmatch_index_count = {count}\nhandling = skip",
                p.ib
            )?;
            if let Some(draw) = cmds.take() {
                if m.get("constants").is_some_and(|s| s.has("global $active")) {
                    writeln!(out.text, "$active = 1")?;
                }
                if src == "SigridSummer"
                    && tag == "Body"
                    && m.get("constants").is_some_and(|s| s.has("global $beach"))
                {
                    writeln!(out.text, "$beach = 1")?;
                }
                out.text.push_str(&draw);
            } else {
                writeln!(out.text, "ib = null")?;
            }
        }
    }
    ensure!(outputs.is_empty(), "Unknown destination component");
    Ok(out)
}

struct Plan {
    stock_passes: usize,
    companions: Vec<Change>,
    path: PathBuf,
    before: Vec<u8>,
    original: Vec<u8>,
    after: Vec<u8>,
    old_files: Vec<String>,
    used: HashSet<String>,
    created: Vec<(PathBuf, Vec<u8>)>,
    approx: bool,
    triangles: usize,
}
#[derive(Clone, Debug)]
pub(crate) struct Review {
    pub stock_passes: usize,
    pub companions: usize,
    pub triangles: usize,
    pub bytes: u64,
    pub approximate: bool,
    pub conflicts: Vec<String>,
    signature: String,
}
impl Plan {
    fn signature(&self) -> String {
        let mut hash = Sha256::new();
        for (path, before, after) in std::iter::once((&self.path, &self.before, &self.after)).chain(
            self.companions
                .iter()
                .map(|c| (&c.path, &c.before, &c.after)),
        ) {
            hash.update(Sha256::digest(path.as_os_str().as_encoded_bytes()));
            hash.update(Sha256::digest(before));
            hash.update(Sha256::digest(after));
        }
        format!("{:x}", hash.finalize())
    }
}
pub(crate) fn review(
    root: &Path,
    expected: &Choice,
    target: &str,
    others: &[(String, PathBuf)],
) -> Result<Review> {
    let plan = prepare(root, expected, target)?;
    let conflicts = crate::repair::conflicts::preview_conflicts(&plan.after, others)?;
    Ok(Review {
        stock_passes: plan.stock_passes,
        companions: plan.companions.len(),
        triangles: plan.triangles,
        bytes: plan.created.iter().map(|(_, b)| b.len() as u64).sum(),
        approximate: plan.approx,
        conflicts,
        signature: plan.signature(),
    })
}
fn prepare(root: &Path, expected: &Choice, target: &str) -> Result<Plan> {
    ensure!(
        expected.current != target
            && (target == expected.source || expected.options.iter().any(|s| s == target)),
        "Choose another supported outfit"
    );
    ensure!(crate::collection::real(root), "Outfit folder changed");
    let dir = root.canonicalize()?;
    let mut found = None;
    let mut siblings = Vec::new();
    let mut budget = 64 * 1024 * 1024usize;
    for e in WalkDir::new(&dir).into_iter().filter_entry(|e| {
        e.depth() == 0
            || (!e.file_name().to_string_lossy().starts_with('.')
                && crate::collection::active(e.path())
                && (!e.file_type().is_dir() || crate::collection::real(e.path())))
    }) {
        let e = e?;
        if !e.file_type().is_file()
            || !e
                .path()
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("ini"))
        {
            continue;
        }
        ensure!(
            e.metadata()?.len() < 8 * 1024 * 1024,
            "Configuration too large"
        );
        let bytes = fs::read(e.path())?;
        budget = budget
            .checked_sub(bytes.len())
            .context("Too many outfit configurations")?;
        let mut scan = Scan::default();
        scan.add(&bytes, &sections(&bytes));
        if let Some(c) = scan.finish().filter(|c| c.source == expected.source) {
            ensure!(
                found.is_none()
                    && c.current == expected.current
                    && (target == c.source || c.options.iter().any(|t| t == target)),
                "Mod changed or contains duplicate outfits. Refresh the library."
            );
            found = Some((e.into_path(), bytes));
        } else {
            siblings.push((e.into_path(), bytes));
        }
    }
    let (path, before) = found.context("Refresh the library before switching outfits")?;
    let parent = path.parent().unwrap();
    let (original, old_files, _) = unpack(&before)?;
    let mut created = Vec::new();
    let mut used = HashSet::new();
    let mut approx = false;
    let mut stock_passes = 0;
    let mut triangles = 0;
    let after = if target == expected.source {
        original.clone()
    } else {
        let all = sections(&original);
        let model = Model::new(parent, &original, &all, &[]);
        let output = render(&model, &expected.source, target)?;
        let bytes = output.finish(&model, target)?;
        stock_passes = output.stock_passes;
        approx = output.approximate;
        triangles = output.triangles;
        for (name, data) in output.files {
            let file = parent.join(&name);
            used.insert(name);
            if file.try_exists()? {
                ensure!(
                    file.symlink_metadata()?.is_file() && fs::read(&file)? == data,
                    "Target buffer changed outside Mod Station"
                );
            } else {
                created.push((file, data));
            }
        }
        // Re-parse the exact generated configuration. Verify every replacement
        // draw against staged or previously published buffers before writing.
        if triangles > 0 {
            let cfg = sections(&bytes);
            let projected = Model::new(parent, &bytes, &cfg, &created);
            let mut verified = 0;
            for profile in PROFILES.iter().filter(|p| family(&p.label) == target) {
                let Some(hook) = projected
                    .single(profile.blend)
                    .filter(|s| s.name.starts_with("textureoverridemsfit"))
                else {
                    continue;
                };
                let n = draw_count(hook.value("draw")).context("Missing generated vertex count")?;
                let draws = projected
                    .draws(profile)
                    .with_context(|| format!("Could not verify {} draw ranges", profile.label))?;
                ensure!(
                    draws.complete && draws.high < n,
                    "Invalid geometry for {}",
                    profile.label
                );
                verified += 1;
            }
            ensure!(verified > 0, "No compatible output draws");
        }
        bytes
    };
    // A mod pack may already have its own Default INI. Suspend only hooks
    // replaced by the selected variant, preserving unrelated keys and draws.
    let mut companions = Vec::new();
    let pause = format!("paused-{}", expected.source);
    let output_hooks = sections(&after);
    let replaced: HashSet<_> = output_hooks
        .iter()
        .filter(|s| s.name.starts_with("textureoverridemsfit"))
        .map(|s| s.value("hash"))
        .collect();
    for (other, bytes) in siblings {
        let next = if managed(&bytes) {
            let (saved, _, tag) = unpack(&bytes)?;
            ensure!(
                target == expected.source && tag == pause,
                "Restore the other outfit in this pack first"
            );
            saved
        } else {
            if target == expected.source || replaced.is_empty() {
                continue;
            }
            let cfg = sections(&bytes);
            let mut suspended = Output::default();
            for sec in cfg.iter().filter(|s| {
                s.name.starts_with("textureoverride") && replaced.contains(s.value("hash"))
            }) {
                suspended.off.insert(sec.start);
            }
            if suspended.off.is_empty() {
                continue;
            }
            ensure!(
                named(target).is_none()
                    && PROFILES.iter().any(|p| family(&p.label) == target
                        && replaced.contains(p.blend)
                        && [p.blend, p.ib, p.uv, p.output]
                            .iter()
                            .all(|h| cfg.iter().any(|s| s.value("hash") == *h))),
                "A separate INI also controls this part. Restore its original bindings first."
            );
            unpack(&bytes)?;
            let other_model = Model::new(other.parent().unwrap(), &bytes, &cfg, &[]);
            let new = suspended.finish(&other_model, &pause)?;
            ensure!(
                unpack(&new)?.0 == bytes,
                "Cannot restore the bundled default safely"
            );
            new
        };
        companions.push(Change {
            path: other,
            before: bytes,
            after: next,
        });
    }
    companions.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(Plan {
        stock_passes,
        companions,
        path,
        before,
        after,
        original,
        old_files,
        used,
        created,
        approx,
        triangles,
    })
}
#[cfg(test)]
fn apply(root: &Path, expected: &Choice, target: &str) -> Result<bool> {
    let check = review(root, expected, target, &[])?;
    commit(root, expected, target, &check)
}
pub(crate) fn commit(root: &Path, expected: &Choice, target: &str, check: &Review) -> Result<bool> {
    let plan = prepare(root, expected, target)?;
    ensure!(
        plan.signature() == check.signature,
        "Mod changed since preview. Check the outfit again."
    );
    let Plan {
        mut companions,
        path,
        before,
        after,
        original,
        old_files,
        used,
        created,
        approx,
        ..
    } = plan;
    let parent = path.parent().unwrap().to_path_buf();
    let archive = home().join("OutfitTargets");
    fs::create_dir_all(&archive)?;
    let saved = archive.join(format!("{}.ini.bak", digest(&original)));
    if !saved.try_exists()? {
        publish_new(&saved, &original)?;
    }
    ensure!(
        fs::read(&saved)? == original,
        "Could not verify original outfit backup"
    );
    for c in &companions {
        let original = unpack(&c.before)?.0;
        let file = archive.join(format!("{}.ini.bak", digest(&original)));
        if !file.try_exists()? {
            publish_new(&file, &original)?
        }
        ensure!(
            fs::read(file)? == original,
            "Could not verify the bundled INI backup"
        );
    }
    companions.push(Change {
        path: path.clone(),
        before,
        after,
    });
    let job = Backup {
        edits: companions,
        created,
    };
    for (i, (p, bytes)) in job.created.iter().enumerate() {
        if let Err(e) = publish_new(p, bytes) {
            for (prev, data) in &job.created[..i] {
                if fs::read(prev).is_ok_and(|b| b == *data) {
                    let _ = fs::remove_file(prev);
                }
            }
            return Err(e);
        }
    }
    if let Err(e) = job.write(true) {
        job.clean();
        return Err(e);
    }
    for name in old_files {
        if used.contains(&name) {
            continue;
        }
        let file = parent.join(&name);
        if let Some(sig) = generated_name(&name)
            && file
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() < 64000000)
            && fs::read(&file).is_ok_and(|b| digest(&b) == sig)
        {
            let _ = fs::remove_file(&file);
        }
    }
    Ok(approx)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alpha_draws_follow_the_destination_indices() -> Result<()> {
        let lines = "blend = add src_alpha inv_src_alpha\nif $body == 0\ndrawindexed = 6, 3, 0\nelse\ndrawindexed = 3, 0, 0\nendif"
            .lines().map(str::to_string).collect::<Vec<_>>();
        let output = alpha_pass(&lines, &[0, 1, 1, 2], 12)?.unwrap();
        assert!(output.contains(
            "if $body == 0\ndrawindexed = 3, 15, 0\nelse\ndrawindexed = 3, 12, 0\nendif"
        ));
        assert!(alpha_pass(&lines, &[0, 0, 0, 0], 0)?.is_none());
        assert!(alpha_pass(&lines, &[0, 1], 0).is_err());
        assert!(alpha_pass(&lines[..5], &[0, 1, 2, 3], 0).is_err());
        for command in [
            "ib = resourceother",
            "run = customshader2",
            "drawindexed = 3, 0, 1",
        ] {
            let mut custom = lines.clone();
            custom[2] = command.to_owned();
            assert!(alpha_pass(&custom, &[0, 1, 2, 3], 0).is_err());
        }
        Ok(())
    }

    #[test]
    fn duplicate_vertices_require_agreeing_donors() {
        let pos = [0; 120];
        let mut blend = [0; 96];
        for i in [0, 32] {
            blend[i..i + 4].copy_from_slice(&1f32.to_le_bytes());
        }
        blend[16] = 3;
        assert!(!restore_duplicate_weights(&pos, &mut blend));
        assert_eq!(&blend[64..], &[0; 32]);
        blend[48] = 3;
        assert!(restore_duplicate_weights(&pos, &mut blend));
        assert_eq!(&blend[64..], &blend[..32]);
    }

    #[test]
    fn seam_weights_require_a_known_sibling_and_trace_weight() {
        let body = TABLE
            .iter()
            .find(|r| r.source == "BelleBrilliance Body" && r.target == "Belle Body")
            .unwrap();
        let legs = TABLE
            .iter()
            .find(|r| r.source == body.source && r.target == "Belle Legs")
            .unwrap();
        let mut row = [0; 32];
        row[..4].copy_from_slice(&0.999f32.to_le_bytes());
        row[4..8].copy_from_slice(&0.001f32.to_le_bytes());
        row[16] = 12;
        row[20] = 136;
        assert!(map_skin(body, &row).is_none());
        let (mapped, approx) = map_skin_split(body, &row, &[legs]).unwrap();
        assert!(approx);
        assert_eq!(mapped[..4], 1f32.to_le_bytes());
        row[20] = 210;
        assert!(map_skin_split(body, &row, &[legs]).is_none());
        row[20] = 136;
        row[..4].copy_from_slice(&0.99f32.to_le_bytes());
        row[4..8].copy_from_slice(&0.01f32.to_le_bytes());
        assert!(map_skin_split(body, &row, &[legs]).is_none());
    }

    #[test]
    fn shared_hair_accepts_only_stock_geometry() {
        let data = r"[TextureOverrideHair]
hash=aa9ffb85
match_first_index=0
ib=ResourceMissing
if $hair == 0
Resource\ZZMI\Diffuse=ref ResourceColor
endif
run=CommandList\ZZMI\SetTextures
endif
[ResourceColor]
filename=color.dds
";
        let selector = |text: &str| {
            let all = sections(text.as_bytes());
            let m = Model::new(Path::new("."), text.as_bytes(), &all, &[]);
            shared_selector(&m, &all[0], "BelleBrilliance", "Belle")
        };
        let mapped = selector(data).unwrap();
        assert!(!mapped.contains("ib="));
        assert_eq!(mapped.matches("endif").count(), 1);
        assert!(mapped.contains("if $hair == 0"));
        for bad in [
            "ib=null",
            "ib=ResourceColor",
            "handling=skip",
            "drawindexed=auto",
            "run=CustomShader1",
        ] {
            assert!(selector(&data.replace("ib=ResourceMissing", bad)).is_none());
        }
        assert!(selector(&data.replace("match_first_index=0", "match_first_index=4")).is_none());
    }

    #[test]
    fn repeated_branches_still_validate_every_range() {
        let mut data = String::from("[Draw]\n");
        data.push_str(&"drawindexed=3,0,0\n".repeat(12));
        let raw = [0, 0, 1, 0, 2, 0];
        assert_eq!(
            mesh::max_range(&raw, 2, &sections(data.as_bytes())[0]),
            Some(2)
        );
        data.push_str("drawindexed=3,3,0\n");
        assert!(mesh::max_range(&raw, 2, &sections(data.as_bytes())[0]).is_none());
    }

    #[test]
    fn texture_pass_requires_a_matching_secondary_range_and_no_custom_draw() {
        let p = profile("WiseSummer Body").unwrap();
        let data = r"[TextureOverrideSecond]
hash=19a3f02e
match_first_index=51270
match_index_count=1578
Resource\ZZMI\Diffuse=ref ResourceColor
run=CommandList\ZZMI\SetTextures
[ResourceColor]
filename=color.dds
";
        let accepts = |text: &str| {
            let all = sections(text.as_bytes());
            let m = Model::new(Path::new("."), text.as_bytes(), &all, &[]);
            assert!(
                m.resolve_draws(p, true).is_none(),
                "Cannot drop the only part"
            );
            m.stock_textures(p, &all[0])
        };
        assert!(accepts(data));
        assert!(!accepts(&data.replace("1578", "1575")));
        assert!(!accepts(
            &data.replace("51270", "0").replace("1578", "51270")
        ));
        assert!(!accepts(
            &data.replace("ref ResourceColor", "ref ResourceMissing")
        ));
        assert!(!accepts(&data.replace("run=", "drawindexed=auto\nrun=")));
        assert!(!accepts(&data.replace("run=", "ib=ResourceIndex\nrun=")));
        assert!(!accepts(&data.replace("run=", "handling=skip\nrun=")));
        assert!(!accepts(
            &data.replace("run=", "run=CommandListOther\nrun=")
        ));
        assert!(!accepts(&data.replace("run=", "if $toggle\nendif\nrun=")));
    }
    #[test]
    fn default_routes_detect_the_whole_model() {
        let jane=b"[TextureOverrideBlend]\nhash=44071a5e\nvb2=ResourceBlend\ndraw=1,0\n[TextureOverrideUV]\nhash=6845e991\n[TextureOverrideParts]\nhash=ac900322\n[TextureOverrideLimit]\nhash=3f009560\n";
        let c = detect(&sections(jane)).unwrap();
        assert_eq!(c.source, "JaneSummer");
        assert_eq!(c.options, vec!["Jane"]);
        assert!(detect(&sections(&jane[..96])).is_none());
    }
    #[test]
    #[ignore = "Read installed meshes and exercise conversions on disposable copies only"]
    fn agent_roundtrip() -> Result<()> {
        let mut errors = vec![];
        let root = PathBuf::from(std::env::var("MODSTATION_TARGET_QA")?);
        for (name, target, count) in [
            ("SummerWise30.ini", "Wise", 64298),
            ("SummerWise30.ini", "WiseSkies", 64298),
            ("SummerWise30.ini", "WiseCrane", 64298),
            ("1.ini", "Belle", 74734),
            ("SigridBeachBH.ini", "Sigrid", 79453),
            ("BelleDelicateBH.ini", "Belle", 156044),
            ("YixuanSkinBH.ini", "Yixuan", 98802),
            ("YeXiaoGuangBH.ini", "YeShunguang", 121075),
            ("RemielleBlackBH.ini", "Remielle", 149102),
            ("RemielleSwimsuitBH.ini", "Remielle", 163950),
            ("JaneDoeSwimsuitBH.ini", "Jane", 116030usize),
            ("VivianSummerBH.ini", "Vivian", 81117),
            ("AliceBeachBH.ini", "Alice", 58371),
            ("YuzuhaBeachBH.ini", "Yuzuha", 69282),
        ] {
            let check_case = || -> Result<()> {
                let dir = WalkDir::new(&root)
                    .into_iter()
                    .flatten()
                    .find(|e| {
                        e.file_name() == name
                            && (name != "1.ini" || e.path().to_string_lossy().contains("1730731"))
                    })
                    .context("Fixture missing")?
                    .into_path();
                let temp = tempfile::tempdir()?;
                let dst = temp.path().join("DISABLED_outfit");
                fs::create_dir(&dst)?;
                for entry in fs::read_dir(dir.parent().unwrap())? {
                    let f = entry?;
                    if f.file_type()?.is_file()
                        && f.path().extension().is_some_and(|x| {
                            ["buf", "ib", "ini"]
                                .iter()
                                .any(|e| x.eq_ignore_ascii_case(e))
                        })
                    {
                        fs::copy(f.path(), dst.join(f.file_name()))?;
                    }
                }
                let path = dst.join(name);
                let data = fs::read(&path)?;
                let c = detect(&sections(&data)).context("Not recognized")?;
                let n = fs::read_dir(&dst)?.count();
                let check =
                    review(&dst, &c, target, &[]).with_context(|| format!("Reviewing {name}"))?;
                println!(
                    "{name}: {} triangles {} bytes",
                    check.triangles, check.bytes
                );
                assert_eq!(check.triangles, count);
                if name == "SummerWise30.ini" {
                    assert_eq!(check.stock_passes, 1);
                    let mut cfg = data.clone();
                    let mut report = Report::default();
                    super::super::apply(&path.canonicalize()?, &mut cfg, &mut report, &[], false);
                    assert_eq!(cfg, data);
                    assert_eq!(report.meshes.get("44accf08"), Some(&(33421, 40)));
                    let mut bad = String::from_utf8(data.clone())?;
                    let offset = bad.find("[TextureOverrideSummerWise30BodyB]").unwrap();
                    let at = offset + bad[offset..].find("run = CommandList").unwrap();
                    bad.insert_str(at, "ib = ResourceSummerWise30BodyBIB\ndrawindexed = auto\n");
                    fs::write(&path, bad)?;
                    assert!(review(&dst, &c, target, &[]).is_err());
                    fs::write(&path, &data)?;
                }
                assert_eq!(n, fs::read_dir(&dst)?.count());
                assert_eq!(data, fs::read(&path)?);
                let mut changed = data.clone();
                changed.extend_from_slice(b"\n; updated\n");
                fs::write(&path, &changed)?;
                assert!(commit(&dst, &c, target, &check).is_err());
                assert_eq!(fs::read(&path)?, changed);
                fs::write(&path, &data)?;
                commit(&dst, &c, target, &check)?;
                let after = fs::read(&path)?;
                let mut scan = Scan::default();
                scan.add(&after, &sections(&after));
                if name == "SummerWise30.ini" {
                    let generated = std::str::from_utf8(&after)?
                        .split_once(MARK)
                        .unwrap()
                        .1
                        .to_ascii_lowercase();
                    assert!(!generated.contains("summerwise30bodyb"));
                    for label in ["bodya", "hairhata", "hairhatb"] {
                        assert!(generated.contains(&format!("resourcesummerwise30{label}diffuse")));
                    }
                    let total = sections(&after)
                        .into_iter()
                        .filter(|s| s.name.starts_with("textureoverridemsfit"))
                        .flat_map(|s| s.fields)
                        .filter(|(k, _, _)| k == "drawindexed")
                        .map(|(_, v, _)| {
                            v.split(',')
                                .next()
                                .unwrap()
                                .trim()
                                .parse::<usize>()
                                .unwrap()
                        })
                        .sum::<usize>();
                    assert_eq!(total, 64298 * 3);
                }
                if name == "1.ini" {
                    let cfg = sections(&after);
                    for (key, binding) in [("keybody", "k"), ("keycord", "h")] {
                        assert_eq!(
                            cfg.iter().find(|s| s.name == key).unwrap().value("key"),
                            binding
                        );
                    }
                    let generated = std::str::from_utf8(&after)?.split_once(MARK).unwrap().1;
                    for var in ["$body == 3", "$cord == 2"] {
                        assert!(generated.contains(var), "{var}");
                    }
                    assert!(!cfg.iter().any(|s| s.value("hash") == "83967fb0"));
                }
                let next = scan.finish().unwrap();
                assert_eq!(next.current, target);
                assert_eq!(unpack(&after)?.0, data);
                let cfg = sections(&after);
                let canonical = dst.canonicalize()?;
                let m = Model::new(&canonical, &after, &cfg, &[]);
                for p in PROFILES.iter().filter(|p| {
                    family(&p.label) == target
                        && m.single(p.blend)
                            .is_some_and(|s| s.name.starts_with("textureoverridemsfit"))
                }) {
                    let num = draw_count(m.single(p.blend).unwrap().value("draw")).unwrap();
                    let indices = m
                        .draws(p)
                        .with_context(|| format!("Invalid output draws {}", p.label))?;
                    assert!(indices.complete && indices.high < num);
                }
                apply(&dst, &next, &c.source)?;
                assert_eq!(data, fs::read(&path)?);
                assert_eq!(n, fs::read_dir(&dst)?.count());
                Ok(())
            };
            if let Err(e) = check_case() {
                errors.push(format!("{name} {e:#}"));
            }
        }
        ensure!(errors.is_empty(), "{}", errors.join("\n"));
        Ok(())
    }
    #[test]
    #[ignore = "Converts pack copies, including their separate original default INI"]
    fn pack_roundtrip() -> Result<()> {
        let root = PathBuf::from(std::env::var("MODSTATION_TARGET_QA")?);
        let mut errors = vec![];
        for name in [
            "Remielle-HazekerRedux",
            "Sigrid-HazekerRedux",
            "Belle-HazekerRedux",
        ] {
            let Some(entry) = WalkDir::new(&root).into_iter().flatten().find(|e| {
                e.file_name()
                    .to_string_lossy()
                    .trim_start_matches("DISABLED_")
                    == name
            }) else {
                bail!("{name} missing")
            };
            let temp = tempfile::tempdir()?;
            let dst = temp.path().join("pack");
            let mut inis = vec![];
            for e in WalkDir::new(entry.path()).into_iter().flatten() {
                let path = dst.join(e.path().strip_prefix(entry.path())?);
                if e.file_type().is_dir() {
                    fs::create_dir_all(&path)?;
                    continue;
                }
                if !e.file_type().is_file()
                    || !e.path().extension().is_some_and(|x| {
                        ["buf", "ib", "ini"]
                            .iter()
                            .any(|e| x.eq_ignore_ascii_case(e))
                    })
                {
                    continue;
                }
                fs::copy(e.path(), &path)?;
                if path.extension().unwrap().eq_ignore_ascii_case("ini") {
                    inis.push((path, fs::read(e.path())?))
                }
            }
            let scan = || -> Result<Choice> {
                let mut scan = Scan::default();
                for (p, _) in &inis {
                    let bytes = fs::read(p)?;
                    scan.add(&bytes, &sections(&bytes));
                }
                scan.finish().with_context(|| format!("{name} no option"))
            };
            let pack = scan()?;
            let variants = if pack.variants.is_empty() {
                vec![pack.source.clone()]
            } else {
                pack.variants.clone()
            };
            for v in variants {
                let mut c = pack.clone();
                c.source = v.clone();
                c.current = v.clone();
                let t = &c.options[0];
                let r = match review(&dst, &c, t, &[]) {
                    Ok(r) => r,
                    Err(e) => {
                        errors.push(format!("{name} {v} {e:#}"));
                        continue;
                    }
                };
                println!(
                    "{name} {v} -> {t}, {} triangles, {} companion INIs",
                    r.triangles, r.companions
                );
                ensure!(r.companions > 0, "{name} no default hooks suspended");
                commit(&dst, &c, t, &r)?;
                let saved = scan()?;
                ensure!(
                    saved.current == *t && saved.source == v,
                    "Wrong current look"
                );
                apply(&dst, &saved, &v)?;
                for (p, bytes) in &inis {
                    ensure!(fs::read(p)? == *bytes, "Changes after restore in {p:?}")
                }
            }
        }
        ensure!(errors.is_empty(), "{}", errors.join("\n"));
        Ok(())
    }
    #[test]
    fn catalog_has_default_for_every_distinct_named_body() -> Result<()> {
        let mut checked = BTreeSet::new();
        for p in PROFILES.iter().filter(|p| {
            p.label.ends_with(" Body")
                || p.label.ends_with(" Torso")
                || p.label.ends_with(" UpperBody")
        }) {
            let src = family(&p.label);
            if named(src).is_none() {
                continue;
            }
            let dst = PROFILES
                .iter()
                .map(|q| family(&q.label))
                .filter(|n| named(n).is_none() && src.starts_with(n))
                .max_by_key(|n| n.len())
                .unwrap();
            if shared_part(p, dst) {
                continue;
            }
            let mut cfg = String::new();
            for component in PROFILES.iter().filter(|q| {
                family(&q.label) == src && !shared_part(q, dst) && !q.label.ends_with(" Face")
            }) {
                let tag = component.label.split_once(' ').unwrap().1;
                ensure!(
                    TABLE
                        .iter()
                        .any(|r| r.source == component.label && family(&r.target) == dst),
                    "Missing {} -> {dst}",
                    component.label
                );
                for (i, key) in [
                    component.blend,
                    component.uv,
                    component.ib,
                    component.output,
                ]
                .iter()
                .enumerate()
                {
                    writeln!(cfg, "[TextureOverride{tag}{i}]\nhash = {key}")?;
                    if i == 0 {
                        writeln!(cfg, "vb2 = Resource{tag}\ndraw = 3, 0")?;
                    }
                }
            }
            let c = detect(&sections(cfg.as_bytes()))
                .with_context(|| format!("Missing {src} picker"))?;
            ensure!(
                c.source == src && c.options.iter().any(|s| s == dst),
                "Wrong option for {src}"
            );
            checked.insert(src);
        }
        println!("{} distinct alternate body profiles", checked.len());
        assert!(checked.len() >= 33);
        Ok(())
    }

    #[test]
    fn rigid_accessories_use_combined_parent_weight() {
        let mut row = [0; 32];
        for (i, (w, id)) in [(0.4f32, 1u32), (0.3, 0), (0.3, 0)].into_iter().enumerate() {
            row[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
            row[16 + 4 * i..20 + 4 * i].copy_from_slice(&id.to_le_bytes());
        }
        assert_eq!(rigid_joint(&row), (0, true));
    }
    #[test]
    fn generated_joint_table_covers_each_declared_slot() {
        for r in TABLE.iter().filter(|r| !r.cost.is_empty()) {
            assert_eq!(r.joints.len(), r.cost.len());
            assert!(r.source.starts_with(family(&r.target)));
            for (i, id) in r.joints.iter().enumerate() {
                if let Some(id) = id {
                    let mut row = [0u8; 32];
                    row[..4].copy_from_slice(&1f32.to_le_bytes());
                    row[16..20].copy_from_slice(&(i as u32).to_le_bytes());
                    let (result, approx) = map_skin(r, &row).unwrap();
                    assert!(approx);
                    assert_eq!(result[16..20], id.to_le_bytes());
                }
            }
        }
        let r = TABLE
            .iter()
            .find(|r| r.source == "YixuanTrailsOfInk Body")
            .unwrap();
        let mut row = [0u8; 32];
        row[..4].copy_from_slice(&0.96f32.to_le_bytes());
        row[4..8].copy_from_slice(&0.04f32.to_le_bytes());
        row[20..24].copy_from_slice(&133u32.to_le_bytes());
        assert_eq!(map_skin(r, &row).unwrap().0[..4], 1f32.to_le_bytes());
        row[..4].copy_from_slice(&0.9f32.to_le_bytes());
        row[4..8].copy_from_slice(&0.1f32.to_le_bytes());
        assert!(map_skin(r, &row).is_none());
    }
    #[test]
    fn default_projection_exercises_every_new_palette() -> Result<()> {
        // Degenerate triangles exercise every nonempty slot without
        // distributing reference meshes or requiring a ZZZ installation.
        let mut models = BTreeMap::<&str, BTreeSet<&str>>::new();
        for r in TABLE.iter().filter(|r| !r.cost.is_empty()) {
            let src = family(&r.source);
            if TABLE.iter().any(|r| {
                family(&r.source) == src
                    && r.cost.is_empty()
                    && (r.source.ends_with(" Body") || r.source.ends_with(" Torso"))
            }) {
                continue;
            }
            models.entry(src).or_default().insert(&r.source);
        }
        let mut failures = vec![];
        for (src, labels) in models {
            let temp = tempfile::tempdir()?;
            let dir = temp.path().canonicalize()?;
            let mut cfg = String::new();
            let mut total = 0;
            for label in labels {
                let p = profile(label).unwrap();
                let tag = label.split_once(' ').unwrap().1;
                let rule = TABLE.iter().find(|r| r.source == label).unwrap();
                let (stride, fmt) = p.layout().unwrap();
                let mut blend = vec![];
                let mut ids = vec![];
                for (j, id) in rule.joints.iter().enumerate() {
                    if id.is_none() {
                        continue;
                    }
                    for _ in 0..3 {
                        ids.extend_from_slice(&((blend.len() / stride) as u32).to_le_bytes());
                        let mut row = vec![0; stride];
                        if stride == 4 {
                            row.copy_from_slice(&(j as u32).to_le_bytes());
                        } else {
                            row[..4].copy_from_slice(&1f32.to_le_bytes());
                            row[stride / 2..stride / 2 + 4]
                                .copy_from_slice(&(j as u32).to_le_bytes());
                        }
                        blend.extend_from_slice(&row);
                    }
                }
                let n = blend.len() / stride;
                total += n / 3;
                let uv = migrate::width(fmt);
                for (key, width, bytes) in [
                    ("p", 40, vec![0; n * 40]),
                    ("b", stride, blend),
                    ("t", uv, vec![0; n * uv]),
                ] {
                    let filename = format!("{tag}{key}.buf");
                    fs::write(dir.join(&filename), bytes)?;
                    writeln!(
                        cfg,
                        "[Resource{tag}{key}]\ntype=Buffer\nstride={width}\nfilename={filename}"
                    )?;
                }
                fs::write(dir.join(format!("{tag}.ib")), ids)?;
                writeln!(
                    cfg,
                    "[Resource{tag}IB]\ntype=Buffer\nformat=DXGI_FORMAT_R32_UINT\nfilename={tag}.ib"
                )?;
                writeln!(
                    cfg,
                    "[TextureOverride{tag}Blend]\nhash={}\nhandling=skip\nvb2=Resource{tag}b\nvb0=Resource{tag}p\ndraw={n},0\n[TextureOverride{tag}Texcoord]\nhash={}\nvb1=Resource{tag}t\n[TextureOverride{tag}Limit]\nhash={}\noverride_vertex_count={n}\n[TextureOverride{tag}IB]\nhash={}\nhandling=skip\n[TextureOverride{tag}A]\nhash={}\nmatch_first_index=0\nib=Resource{tag}IB\ndrawindexed=auto",
                    p.blend, p.uv, p.output, p.ib, p.ib
                )?;
            }
            fs::write(dir.join("test.ini"), &cfg)?;
            let c = detect(&sections(cfg.as_bytes()))
                .with_context(|| format!("Missing {src} picker"))?;
            match prepare(&dir, &c, &c.options[0]) {
                Ok(p) => ensure!(
                    p.triangles == total && p.approx,
                    "Incomplete default assignment {src}"
                ),
                Err(e) => failures.push(format!("{src} {e:#}")),
            }
        }
        ensure!(failures.is_empty(), "{}", failures.join("\n"));
        Ok(())
    }
    #[test]
    fn profiles_and_ranges() {
        for r in TABLE.iter() {
            assert!(profile(&r.source).is_some(), "{}", r.source);
            assert!(profile(&r.target).is_some(), "{}", r.target);
            assert!(
                r.joints
                    .iter()
                    .flatten()
                    .all(|n| *n < r.target_joint_count.unwrap_or(512))
            );
        }
        let p = [0, 1, 1, 2, 2];
        assert_eq!(range("6,3,0", &p).unwrap(), (3, 3));
        assert_eq!(range("auto", &p).unwrap(), (6, 0));
        for invalid in ["4,0,0", "9,9,0", "3,2,0", "3,0,-1"] {
            assert!(range(invalid, &p).is_err());
        }
    }
    #[test]
    fn unsupported_skin_and_zero_lanes() {
        let r = Mapping {
            source: "".into(),
            target: "".into(),
            joints: vec![Some(3), None],
            cost: vec![],
            estimated: vec![0],
            limited: vec![],
            target_joint_count: Some(4),
        };
        let mut b = [0; 32];
        b[..4].copy_from_slice(&1f32.to_le_bytes());
        b[20] = 255;
        let (new, estimated) = map_skin(&r, &b).unwrap();
        assert!(estimated);
        assert_eq!(new[16], 3);
        assert_eq!(new[20], 0);
        b[16] = 1;
        assert!(map_skin(&r, &b).is_none());
    }
    #[test]
    fn texture_targets_require_exclusive_ids() {
        let cfg = b"[TextureOverrideHair]\nhash=81a04fa6\nthis=ResourceTest\n";
        let all = sections(cfg);
        let c = detect(&all).unwrap();
        assert_eq!(c.source, "Manato");
        let m = Model::new(Path::new("."), cfg, &all, &[]);
        let o = render(&m, &c.source, &c.options[0]).unwrap();
        let bytes = o.finish(&m, &c.options[0]).unwrap();
        assert_eq!(sections(&bytes)[0].value("hash"), "c11e3a48");
        assert_eq!(unpack(&bytes).unwrap().0, cfg);
        let mut tamper = bytes;
        tamper.push(b' ');
        assert!(unpack(&tamper).is_err());
    }
    #[test]
    #[ignore = "Verifies local summer mod conversions on temporary copies"]
    fn outfit_roundtrip() -> Result<()> {
        let path = PathBuf::from(std::env::var("MODSTATION_TARGET_QA")?);
        for (owner, expected) in [("BelleSummer", 96182), ("WiseSummer", 30138)] {
            let temp = tempfile::tempdir()?;
            let dst = temp.path().join("Outfit");
            fs::create_dir(&dst)?;
            let dir = WalkDir::new(&path)
                .into_iter()
                .flatten()
                .filter(|e| {
                    e.file_type().is_file() && e.path().extension().is_some_and(|x| x == "ini")
                })
                .find_map(|e| {
                    let data = fs::read(e.path()).ok()?;
                    (detect(&sections(&data))?.source == owner).then_some(e.into_path())
                })
                .context(format!("Missing {owner}"))?;
            for f in fs::read_dir(dir.parent().unwrap())? {
                let f = f?;
                if f.file_type()?.is_file() {
                    fs::copy(f.path(), dst.join(f.file_name()))?;
                }
            }
            let ini = dst.join(dir.file_name().unwrap());
            let original = fs::read(&ini)?;
            let mut current = detect(&sections(&original)).unwrap();
            let mut edited = original.clone();
            let count = fs::read_dir(&dst)?.count();
            for target in current.options.clone() {
                let all = sections(&original);
                let canonical = dst.canonicalize()?;
                let m = Model::new(&canonical, &original, &all, &[]);
                let out = render(&m, owner, &target)?;
                println!(
                    "{owner} to {target} · {} triangles · {} files · estimated {}",
                    out.triangles,
                    out.files.len(),
                    out.approximate
                );
                if expected != 0 {
                    assert_eq!(out.triangles, expected);
                }
                apply(&dst, &current, &target)?;
                let data = fs::read(&ini)?;
                let mut scan = Scan::default();
                scan.add(&data, &sections(&data));
                current = scan.finish().unwrap();
                assert_eq!(current.current, target);
                for s in sections(&data) {
                    if s.name.starts_with("resourcemsfit") {
                        assert!(dst.join(s.value("filename")).is_file());
                    }
                    if s.has("override_vertex_count") {
                        println!("{} {}", s.name, s.value("override_vertex_count"));
                    }
                }
                if edited == original {
                    let key = if owner == "BelleSummer" {
                        "key = k"
                    } else {
                        "key = 3"
                    };
                    let patch = |b: &[u8]| {
                        String::from_utf8_lossy(b)
                            .replacen(key, "key = F6", 1)
                            .into_bytes()
                    };
                    fs::write(&ini, patch(&data))?;
                    edited = patch(&original);
                    assert_ne!(edited.len(), original.len());
                }
            }
            apply(&dst, &current, owner)?;
            assert_eq!(fs::read(&ini)?, edited);
            assert_eq!(fs::read_dir(&dst)?.count(), count);
        }
        Ok(())
    }
}
