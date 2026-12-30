//! Resolve avatar mesh bindings before attempting a structural edit.
//! A section name isn't evidence. Match the override IDs, actual files and
//! indexed ranges together, including command lists shared by detail levels.
use super::*;
#[path = "draw_assets.rs"]
pub(super) mod assets;
#[path = "draw_attributes.rs"]
pub(super) mod attributes;
#[path = "draw_components.rs"]
pub(super) mod components;
#[path = "draw_conditions.rs"]
pub(super) mod conditions;
#[cfg(test)]
#[path = "draw_fixture_tests.rs"]
mod draw_fixture_tests;
#[path = "draw_duplicates.rs"]
pub(super) mod duplicates;
#[path = "draw_implicit.rs"]
pub(super) mod implicit;
#[path = "draw_jane_split.rs"]
pub(super) mod jane_split;
#[path = "draw_migrate.rs"]
pub(super) mod migrate;
#[path = "draw_placeholders.rs"]
pub(super) mod placeholders;
#[path = "draw_reserve.rs"]
pub(super) mod preflight;
#[path = "draw_reconstruct.rs"]
pub(super) mod reconstruct;
#[path = "repair_reconstruction.rs"]
pub(super) mod reconstruction;
#[path = "draw_slots.rs"]
pub(super) mod slots;
#[path = "draw_split.rs"]
mod split;
#[path = "draw_swimsuit.rs"]
pub(super) mod swimsuit;
#[path = "outfit_targets.rs"]
pub(crate) mod targets;
#[path = "draw_variants.rs"]
mod variants;
#[path = "draw_wise.rs"]
pub(super) mod wise;

pub(super) struct Profile {
    pub label: String,
    pub position: &'static str,
    pub blend: &'static str,
    pub uv: &'static str,
    pub ib: &'static str,
    pub output: &'static str,
    pub parts: Vec<(usize, usize)>,
}

const NPC: &str = include_str!("npc_draws.txt");

pub(super) fn npc_rows() -> impl Iterator<Item = [&'static str; 10]> {
    NPC.lines().map(|line| {
        line.split_ascii_whitespace()
            .collect::<Vec<_>>()
            .try_into()
            .unwrap()
    })
}

pub(super) static PROFILES: LazyLock<Vec<Profile>> = LazyLock::new(|| {
    include_str!("draw_data.txt")
        .lines()
        .chain(NPC.lines())
        .map(|line| {
            let w = line.split_ascii_whitespace().collect::<Vec<_>>();
            let parts = w[7]
                .split(',')
                .map(|v| {
                    let (start, count) = v.split_once(':').unwrap();
                    (start.parse().unwrap(), count.parse().unwrap())
                })
                .collect();
            Profile {
                label: format!("{} {}", w[0], w[1]),
                position: w[2],
                blend: w[3],
                uv: w[4],
                ib: w[5],
                output: w[6],
                parts,
            }
        })
        .collect()
});

// Only indexed parts with an unambiguous one-to-one history are safe to
// compare across game versions when choosing an outfit.
pub(super) fn switch_alias(id: &str) -> Option<(&'static Profile, &'static Profile)> {
    let mut candidates = migrate::HISTORY.iter().filter(|r| r.then.ib == id);
    let rev = candidates.next()?;
    // Multiple UV formats can describe the same indexed draw. Require
    // all revisions to agree on a one-to-one mapping of its parts.
    if rev.split != "same"
        || rev.then.parts.len() != rev.now.parts.len()
        || rev.then.ib == rev.now.ib
        || PROFILES.iter().any(|p| p.ib == id)
        || candidates.any(|r| {
            r.split != "same"
                || r.then.parts != rev.then.parts
                || r.now.ib != rev.now.ib
                || r.now.parts != rev.now.parts
        })
    {
        return None;
    }
    Some((&rev.then, rev.now))
}

type LayoutKey = [&'static str; 4];
type Layout = (usize, &'static str);
static LAYOUTS: LazyLock<HashMap<LayoutKey, Layout>> = LazyLock::new(|| {
    include_str!("draw_layouts.txt")
        .lines()
        .map(|line| {
            let [blend, tex, ib, out, stride, fmt]: [&str; 6] = line
                .split_ascii_whitespace()
                .collect::<Vec<_>>()
                .try_into()
                .unwrap();
            ([blend, tex, ib, out], (stride.parse().unwrap(), fmt))
        })
        .chain(npc_rows().map(|r| ([r[3], r[4], r[5], r[6]], (32, r[8]))))
        .collect()
});
pub(super) fn uv_stride(key: [&str; 4], stride: u64) -> bool {
    if let Some((_, fmt)) = LAYOUTS.get(&key)
        && migrate::width(fmt) == 16
    {
        return stride == 16;
    }
    matches!(stride, 20 | 24 | 28 | 32 | 36 | 48)
}

impl Profile {
    fn layout(&self) -> Option<Layout> {
        LAYOUTS
            .get(&[self.blend, self.uv, self.ib, self.output])
            .copied()
    }
    fn skin_stride(&self) -> usize {
        self.layout().map_or(32, |l| l.0)
    }
}
type Edits = Vec<(Range<usize>, String)>;

pub(super) fn splice(data: &mut Vec<u8>, mut edits: Edits) -> bool {
    edits.sort_by_key(|(r, _)| (r.start, r.end));
    if edits.windows(2).any(|p| p[0].0.end > p[1].0.start)
        || edits
            .iter()
            .any(|(r, _)| r.end > data.len() || r.start > r.end)
    {
        return false;
    }
    for (r, value) in edits.into_iter().rev() {
        data.splice(r, value.bytes());
    }
    true
}

struct Model<'a> {
    dir: &'a Path,
    data: &'a [u8],
    all: &'a [Section],
    staged: &'a [(PathBuf, Vec<u8>)],
    by_name: HashMap<&'a str, Option<usize>>,
    by_hash: HashMap<&'a str, Vec<usize>>,
    eol: &'static str,
}
impl<'a> Model<'a> {
    fn new(
        dir: &'a Path,
        data: &'a [u8],
        all: &'a [Section],
        staged: &'a [(PathBuf, Vec<u8>)],
    ) -> Self {
        let mut by_name = HashMap::new();
        let mut by_hash = HashMap::<_, Vec<_>>::new();
        for (i, s) in all.iter().enumerate() {
            by_name
                .entry(s.name.as_str())
                .and_modify(|x| *x = None)
                .or_insert(Some(i));
            if s.name.starts_with("textureoverride") && s.value("hash").len() == 8 {
                by_hash.entry(s.value("hash")).or_default().push(i);
            }
        }
        let eol = if data.windows(2).any(|v| v == b"\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        Self {
            dir,
            data,
            all,
            staged,
            by_name,
            by_hash,
            eol,
        }
    }
    fn get(&self, key: &str) -> Option<&'a Section> {
        Some(&self.all[self.by_name.get(key).copied().flatten()?])
    }
    fn single(&self, h: &str) -> Option<&'a Section> {
        let [i] = self.by_hash.get(h)?.as_slice() else {
            return None;
        };
        self.get(&self.all[*i].name)
    }
    fn span(&self, s: &Section) -> Option<Range<usize>> {
        let i = self.by_name.get(s.name.as_str()).copied().flatten()?;
        Some(
            s.start
                ..self
                    .all
                    .get(i + 1)
                    .map_or(self.data.len(), |next| next.start),
        )
    }
    fn text(&self, s: &Section) -> Option<&'a str> {
        std::str::from_utf8(&self.data[self.span(s)?]).ok()
    }
    fn lines(&self, s: &Section) -> Option<Vec<String>> {
        Some(
            self.text(s)?
                .lines()
                .skip(1)
                .map(|l| l.split(';').next().unwrap().trim().to_ascii_lowercase())
                .filter(|v| !v.is_empty())
                .collect(),
        )
    }
    fn plain(&self, s: &Section) -> Option<()> {
        let lines = self.lines(s)?;
        (lines.len() == s.fields.len()
            && lines.iter().all(|l| {
                l.contains('=') && !["if ", "elif ", "else "].iter().any(|p| l.starts_with(p))
            }))
        .then_some(())
    }
    fn raw(&self, s: &Section, key: &str) -> Option<&'a str> {
        std::str::from_utf8(&self.data[s.one(key)?.1]).ok()
    }
    fn callers(&self, command: &str) -> Vec<&'a Section> {
        self.all
            .iter()
            .filter(|s| {
                s.fields
                    .iter()
                    .any(|(k, v, _)| k.ends_with("run") && v == command)
            })
            .collect()
    }
    fn resolve(&self, s: &'a Section, field: &str) -> Option<&'a Section> {
        let mut found = s.has(field).then_some(s);
        for (k, v, _) in &s.fields {
            if k != "run"
                || !v.starts_with("commandlist")
                || v.contains('\\')
                || v == "commandlistskintexture"
            {
                continue;
            }
            let other = self.get(v)?;
            if other.has(field) && found.replace(other).is_some() {
                return None;
            }
        }
        found
    }
    fn stream(&self, name: &str, strides: &[usize]) -> Option<usize> {
        if !name.starts_with("resource") {
            return None;
        }
        let res = self.get(name)?;
        let stride = res.value("stride").parse::<usize>().ok()?;
        if stride == 0 || !strides.contains(&stride) {
            return None;
        }
        if let Some((_, bytes)) = self.staged.iter().find(|(f, _)| {
            f.parent() == Some(self.dir)
                && f.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case(res.value("filename")))
        }) {
            return (bytes.len() % stride == 0 && bytes.len() > 0).then_some(bytes.len() / stride);
        }
        mesh::stream(self.dir, res, stride as u64)
    }
    fn count(&self, p: &Profile, pos: &str, blend: &str, uv: &str) -> Option<usize> {
        let n = self.stream(pos, &[40])?;
        let uv_width = p.layout().map_or(0, |l| migrate::width(l.1));
        let strides: &[usize] = if uv_width == 16 {
            &[16]
        } else {
            &[20, 24, 28, 32, 36, 48, uv_width]
        };
        (self.stream(blend, &[p.skin_stride()])? == n && self.stream(uv, strides)? == n)
            .then_some(n)
    }
    fn insertion(&self, s: &Section, field: &str) -> Option<usize> {
        let end = s.one(field)?.1.end;
        Some(end + self.data[end..].iter().position(|b| *b == 10)? + 1)
    }
    fn comment(&self, s: &Section, key: &str, edits: &mut Edits) -> Option<()> {
        let start = s.one(key)?.1.start;
        let line = self.data[..start].iter().rposition(|b| *b == 10)? + 1;
        edits.push((line..line, "; Mod Station moved · ".into()));
        Some(())
    }
    fn retire(&self, s: &Section, edits: &mut Edits) -> Option<()> {
        let mut i = s.start;
        for line in self.text(s)?.split_inclusive('\n') {
            let trimmed = line.trim_start_matches('\u{feff}').trim_start();
            if !trimmed.is_empty() && !trimmed.starts_with(';') {
                let at = i + line.len() - trimmed.len();
                edits.push((at..at, "; Mod Station retired · ".into()));
            }
            i += line.len();
        }
        Some(())
    }
    fn part_matches(&self, p: &Profile, s: &Section) -> Option<usize> {
        if s.has("match_last_index") {
            return None;
        }
        let start = s.value("match_first_index").parse().ok()?;
        let (_, expected) = p.parts.iter().find(|(first, _)| *first == start)?;
        if s.has("match_index_count")
            && (*expected == 0 || s.value("match_index_count").parse::<usize>().ok()? != *expected)
        {
            return None;
        }
        Some(start)
    }
    fn indices(&self, resource: &str, commands: &Section) -> Option<usize> {
        let ib = self.get(resource)?;
        let highest = |part: &Section| {
            if let Some((_, bytes)) = self.staged.iter().find(|(f, _)| {
                f.parent() == Some(self.dir)
                    && f.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.eq_ignore_ascii_case(ib.value("filename")))
            }) {
                return mesh::max_range(bytes, mesh::index_width(ib)?, part);
            }
            mesh::max_index(self.dir, ib, part)
        };
        let mut high = highest(commands)?;
        // A custom transparency pass can draw additional ranges from the same IB.
        for (k, v, _) in &commands.fields {
            if k != "run" || v.contains('\\') || v == "commandlistskintexture" {
                continue;
            }
            if !v.starts_with("customshader") && !v.starts_with("commandlist") {
                return None;
            }
            let pass = self.get(v)?;
            if pass.has("ib") || pass.has("run") && pass.has("drawindexed") {
                return None;
            }
            if pass.has("drawindexed") {
                high = high.max(highest(pass)?);
            }
        }
        Some(high)
    }
}

fn one_value<'a>(s: &'a Section, key: &str) -> Option<&'a str> {
    let mut values = s.fields.iter().filter(|f| f.0 == key).map(|f| f.1.as_str());
    let first = values.next()?;
    values.all(|v| v == first).then_some(first)
}
pub(super) fn draw_count(expr: &str) -> Option<usize> {
    let (a, b) = expr.split_once(',')?;
    (b.trim() == "0").then(|| a.trim().parse().ok())?
}
fn bound_index(s: &Section) -> Option<&str> {
    if let Some((v, _)) = s.one("ib") {
        return Some(v);
    }
    let mut fields = s.fields.iter().filter(|(k, _, _)| k == "ib");
    let (_, source, first) = fields.next()?;
    let (_, alias, last) = fields.next()?;
    if fields.next().is_some()
        || !alias.starts_with("resource")
        || s.value(alias) != "ref ib"
        || s.one(alias)?.1.start >= first.start
        || s.fields
            .iter()
            .any(|(k, _, r)| k == "drawindexed" && (r.start < first.start || r.start > last.start))
    {
        return None;
    }
    Some(source)
}
fn skip_null(part: &Section) -> bool {
    part.value("ib") == "null"
        && part
            .fields
            .iter()
            .filter(|f| f.0 == "drawindexed")
            .all(|f| f.1.replace([' ', '\t'], "") == "0,0,0")
}
fn numeric(value: &str) -> Option<usize> {
    value.parse::<usize>().ok().filter(|v| *v <= 2_000_000)
}

// Resolve each high-detail indexed hook. Keep the loader's match constraints
// separate from drawindexed, which refers to the mod's own index buffer.
struct Part<'a> {
    hook: &'a Section,
    body: &'a Section,
    inherited: bool,
    moved_match: bool,
}
struct Draws<'a> {
    common: Option<&'a Section>,
    parts: Vec<Part<'a>>,
    high: usize,
    complete: bool,
}

impl<'a> Model<'a> {
    fn effect_only(&self, s: &Section) -> bool {
        s.value("run") == r"commandlist\rabbitfx\run"
            && s.has("match_first_index")
            && self.plain(s).is_some()
            && s.fields.iter().all(|(k, v, _)| {
                matches!(k.as_str(), "run" | "hash" | "match_first_index" | "ps-t17")
                    || k.starts_with(r"$\rabbitfx\") && v.parse::<f32>().is_ok_and(f32::is_finite)
            })
    }
    // A stock secondary submesh can have textures but no custom geometry.
    // Resource declarations alone do not bind an IB. Never guess a filename
    // or interpret a custom command list as a texture-only pass.
    fn stock_textures(&self, p: &Profile, s: &Section) -> bool {
        if !s.name.starts_with("textureoverride")
            || s.value("hash") != p.ib
            || !s.has("match_index_count")
            || !self.part_matches(p, s).is_some_and(|first| first > 0)
            || s.value("run") != r"commandlist\zzmi\settextures"
            || self.plain(s).is_none()
        {
            return false;
        }
        let mut textures = HashSet::new();
        for (k, v, _) in &s.fields {
            match k.as_str() {
                "hash" | "match_first_index" | "match_index_count" | "run" => (),
                r"resource\zzmi\diffuse"
                | r"resource\zzmi\normalmap"
                | r"resource\zzmi\lightmap"
                | r"resource\zzmi\materialmap"
                | r"resource\zzmi\glowmap" => {
                    let Some(res) = v.strip_prefix("ref ").map(str::trim) else {
                        return false;
                    };
                    if !res.starts_with("resource")
                        || !textures.insert(k)
                        || !self.get(res).is_some_and(|r| r.one("filename").is_some())
                    {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        !textures.is_empty() && s.fields.last().is_some_and(|(k, _, _)| k == "run")
    }
    fn draws(&self, p: &Profile) -> Option<Draws<'a>> {
        self.resolve_draws(p, false)
    }
    fn resolve_draws(&self, p: &Profile, project_inherited: bool) -> Option<Draws<'a>> {
        let mut common = None;
        let mut parts = vec![];
        let mut high = None;
        let mut seen = HashSet::new();
        let hooks = self.by_hash.get(p.ib)?;
        for &idx in hooks {
            let s = self.get(&self.all[idx].name)?;
            if !s.has("match_first_index")
                && s.value("handling") == "skip"
                && !s.has("run")
                && !s.has("ib")
            {
                let gate = self.export_gate(s)?;
                let auto = s.value("drawindexed") == "auto";
                if !gate.is_empty() && (gate != "if $active" || auto) {
                    return None;
                }
                if s.fields.len() != 2 + usize::from(auto) || common.replace(s).is_some() {
                    return None;
                }
            }
        }
        let inherited = common.is_some_and(|s| s.value("drawindexed") == "auto");
        let mut stock = false;
        for &idx in hooks {
            let s = self.get(&self.all[idx].name)?;
            if common.is_some_and(|x| x.start == s.start) || self.effect_only(s) {
                continue;
            }
            if project_inherited && common.is_none() && !s.has("ib") && self.stock_textures(p, s) {
                if !seen.insert(self.part_matches(p, s)?) {
                    return None;
                }
                stock = true;
                parts.push(Part {
                    hook: s,
                    body: s,
                    inherited: false,
                    moved_match: false,
                });
                continue;
            }
            if project_inherited
                && !s.has("ib")
                && s.has("match_first_index")
                && s.has("match_index_count")
                && self.plain(s).is_some()
                && s.fields.iter().all(|(k, _, _)| {
                    matches!(
                        k.as_str(),
                        "match_first_index" | "match_index_count" | "hash" | "handling"
                    )
                })
                && (!s.has("handling") || s.value("handling") == "skip")
            {
                let at = self.part_matches(p, s)?;
                // Header-only placeholders on a tiny secondary group have
                // no replacement indices. Never infer a missing primary draw.
                if at == 0
                    || s.value("match_index_count").parse::<usize>().ok()? > 512
                    || !seen.insert(at)
                {
                    return None;
                }
                parts.push(Part {
                    hook: s,
                    body: s,
                    inherited: false,
                    moved_match: false,
                });
                continue;
            }
            let body = self.resolve(s, "ib")?;
            let moved_match = !s.has("match_first_index")
                && body.start != s.start
                && body.has("match_first_index");
            if !moved_match && body.start != s.start && body.has("match_first_index") {
                return None;
            }
            let at = self.part_matches(p, if moved_match { body } else { s })?;
            if !seen.insert(at) {
                return None;
            }
            // Outfit projection emits a draw inside each branch that binds
            // this same IB. Ordinary repairs still require a single binding.
            let ib = if project_inherited && inherited {
                one_value(body, "ib")?
            } else {
                bound_index(body)?
            };
            if !skip_null(body) {
                if !ib.starts_with("resource") {
                    return None;
                }
                let max = if inherited {
                    if body.has("drawindexed") || s.has("drawindexed") {
                        return None;
                    }
                    self.indices(ib, common?)?
                } else {
                    self.indices(ib, body)?
                };
                high = Some(high.map_or(max, |prior: usize| prior.max(max)));
            }
            parts.push(Part {
                hook: s,
                body,
                inherited,
                moved_match,
            });
        }
        if stock
            && !parts.iter().any(|d| {
                self.part_matches(p, d.hook) == Some(0)
                    && d.hook.value("handling") == "skip"
                    && !skip_null(d.body)
                    && d.body.has("ib")
                    && d.body.has("drawindexed")
            })
        {
            return None;
        }
        Some(Draws {
            parts,
            common,
            high: high?,
            complete: seen.len() == p.parts.len(),
        })
    }

    fn limits(
        &self,
        hook: &'a Section,
        body: &Section,
        uv: &Section,
        limit: &'a Section,
    ) -> Option<Vec<&'a Section>> {
        let mut result = vec![limit];
        if hook.start == body.start {
            return Some(result);
        }
        // A shared command changes every LOD. Require each alias to have a
        // corresponding output reservation and bind the identical UV stream.
        for other in self.callers(&body.name) {
            if other.start == hook.start {
                continue;
            }
            if other.value("run") != body.name
                || !other.name.starts_with("textureoverride")
                || !other.name.contains("lod")
            {
                return None;
            }
            let (left, right) = other.name.rsplit_once("blend")?;
            let other_uv = self.get(&format!("{left}texcoord{right}"))?;
            let other_limit = self.get(&format!("{left}vertexlimitraise{right}"))?;
            if other_uv.value("vb1") != uv.value("vb1")
                || other_limit.value("hash").len() != 8
                || self.single(other_limit.value("hash"))?.start != other_limit.start
                || other_limit.value("override_vertex_count")
                    != limit.value("override_vertex_count")
                || other_limit.value("override_byte_stride") != limit.value("override_byte_stride")
            {
                return None;
            }
            result.push(other_limit);
        }
        Some(result)
    }

    // Only migrate a blanket skip if all original parts are accounted for.
    // The local handler must bind an IB before its draw, even with aliases.
    fn localize(&self, draws: &Draws, edits: &mut Edits) -> Option<()> {
        if !draws.complete && draws.common.is_some() {
            return None;
        }
        let gate = if let Some(common) = draws.common {
            self.export_gate(common)?
        } else {
            String::new()
        };
        let mut retired = HashSet::new();
        if let Some(common) = draws.common {
            self.retire(common, edits)?;
            retired.insert(common.start);
        }
        for part in &draws.parts {
            let body = part.body;
            let shared = body.start != part.hook.start;
            let siblings = if shared {
                self.callers(&body.name)
            } else {
                vec![part.hook]
            };
            if !siblings.iter().any(|s| s.start == part.hook.start) {
                return None;
            }
            for h in siblings {
                if !h.name.starts_with("textureoverride") || self.get(&h.name)?.start != h.start {
                    return None;
                }
                if shared {
                    self.plain(h)?;
                    if h.value("run") != body.name
                        || h.fields.iter().any(|(key, _, _)| {
                            !matches!(
                                key.as_str(),
                                "run"
                                    | "hash"
                                    | "match_priority"
                                    | "match_first_index"
                                    | "match_index_count"
                                    | "handling"
                            )
                        })
                    {
                        return None;
                    }
                    if h.start != part.hook.start {
                        if !h.name.contains("lod") || h.value("hash").len() != 8 {
                            return None;
                        }
                        let group = self.by_hash.get(h.value("hash"))?;
                        for &j in group {
                            let peer = &self.all[j];
                            if peer.has("match_first_index") || peer.has("run") {
                                continue;
                            }
                            if peer.fields.len() != 2 || peer.value("handling") != "skip" {
                                return None;
                            }
                            // A LOD can have extra parts not shared by the primary draw.
                            // Retain that broader skip unless every LOD call belongs to this batch.
                            let covered = group.iter().all(|&j| {
                                let alias = &self.all[j];
                                alias.start == peer.start
                                    || draws
                                        .parts
                                        .iter()
                                        .any(|p| alias.value("run") == p.body.name)
                            });
                            if covered && retired.insert(peer.start) {
                                self.plain(peer)?;
                                self.retire(peer, edits)?;
                            }
                        }
                    }
                }
                let nl = self.eol;
                let mut insert = String::new();
                if part.moved_match {
                    if h.has("match_first_index")
                        || body.has("match_index_count")
                        || body.has("match_last_index")
                    {
                        return None;
                    }
                    insert += &format!(
                        "match_first_index = {}{nl}",
                        body.value("match_first_index")
                    );
                }
                if !h.has("handling") {
                    // A conditional bind must never acquire a new unconditional skip.
                    // Moving an existing blanket skip preserves its scope for these parts.
                    if draws.common.is_none() {
                        self.plain(h)?;
                        self.plain(body)?;
                    }
                    if gate.is_empty() {
                        insert += &format!("handling = skip{nl}");
                    } else {
                        if shared || part.inherited {
                            return None;
                        }
                        insert += &format!("{gate}{nl}    handling = skip{nl}endif{nl}");
                    }
                } else if h.value("handling") != "skip" {
                    return None;
                }
                if !insert.is_empty() {
                    let at = self.insertion(h, "hash")?;
                    edits.push((at..at, insert));
                }
            }
            if part.moved_match {
                self.comment(body, "match_first_index", edits)?
            }
            if part.inherited && !skip_null(body) {
                self.plain(body)?;
                if body.fields.iter().any(|(key, val, _)| match key.as_str() {
                    "hash" | "ib" | "match_first_index" | "match_index_count" | "handling"
                    | "match_priority" => false,
                    "run" => !matches!(
                        val.as_str(),
                        "commandlistskintexture"
                            | r"commandlist\zzmi\settextures"
                            | r"commandlist\rabbitfx\run"
                    ),
                    key if key.starts_with(r"$\rabbitfx\") => val.parse::<f32>().is_err(),
                    _ => {
                        !key.starts_with(r"resource\zzmi\")
                            && !key.starts_with("ps-t")
                            && key != "checktextureoverride"
                    }
                }) {
                    return None;
                }
                let end = self.span(body)?.end;
                let nl = self.eol;
                edits.push((end..end, format!("{nl}drawindexed = auto{nl}{nl}")));
            }
        }
        Some(())
    }

    fn export_gate(&self, s: &Section) -> Option<String> {
        if self.plain(s).is_some() {
            return Some(String::new());
        }
        let lines = self.lines(s)?;
        if lines.len() != s.fields.len() + 2
            || lines.last()? != "endif"
            || !lines[0].starts_with("hash")
            || s.has("match_priority")
        {
            return None;
        }
        let name = lines[1].strip_prefix("if $")?;
        if name.is_empty()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || lines[2..lines.len() - 1]
                .iter()
                .any(|l| !l.contains('=') || l.starts_with("if ") || l.starts_with("elif "))
        {
            return None;
        }
        Some(lines[1].clone())
    }
    fn convert_position(
        &self,
        p: &Profile,
        pos: &Section,
        uv: &Section,
        limit: &Section,
        n: usize,
        edits: &mut Edits,
    ) -> Option<()> {
        let gate = self.export_gate(pos)?;
        let uv_gate = self.export_gate(uv)?;
        let detect = gate == "if $active" && uv_gate.is_empty() && uv.value("$active") == "1";
        if gate != uv_gate && !detect {
            return None;
        }
        let packed = pos
            .name
            .strip_prefix("textureoverride")
            .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()));
        let suffix = if pos.name.ends_with(".lod0") {
            self.paired_lod0(p, pos, uv, limit, n)?;
            ".lod0"
        } else {
            ""
        };
        let stem = if packed {
            // The archive uses matching opaque labels for each resource, its
            // stream file and its hook, not a common Position/Blend stem.
            for (key, section) in [
                (pos.value("vb0"), pos),
                (pos.value("vb2"), self.single(p.blend)?),
                (uv.value("vb1"), uv),
            ] {
                let resource = self.get(key)?;
                if !named_buffer(resource, resource.value("filename"))
                    || key.strip_prefix("resource")?
                        != section.name.strip_prefix("textureoverride")?
                {
                    return None;
                }
            }
            ""
        } else {
            if pos.value("vb0").strip_suffix("position")?
                != pos.value("vb2").strip_suffix("blend")?
            {
                return None;
            }
            pos.name.strip_suffix(suffix)?.strip_suffix("position")?
        };
        // A numbered detector belongs to its own preset key. Keep the exact
        // variable rather than switching that key to the generic $active.
        let mut detectors = pos
            .fields
            .iter()
            .filter(|(k, _, _)| k.starts_with("$active"));
        let detector = detectors.next();
        if detectors.next().is_some() {
            return None;
        }
        if let Some((name, _, range)) = detector
            && name != "$active"
            && (!name["$active".len()..].bytes().all(|c| c.is_ascii_digit())
                || !gate.is_empty()
                || pos.fields.last()?.2 != *range)
        {
            return None;
        }
        // A multi-frame visibility detector is reset by the skin pass
        // and decremented once in Present. Preserve its exact count and
        // refuse unrelated arithmetic or a second writer in Present.
        if let Some((name, value, range)) = detector
            && value != "1"
        {
            if name != "$active"
                || !gate.is_empty()
                || pos.fields.last()?.2 != *range
                || !matches!(value.as_str(), "2" | "3" | "4")
            {
                return None;
            }
            let present = self.get("present")?;
            self.plain(present)?;
            if present.value("post $active").replace([' ', '\t'], "") != "$active-1"
                || present.has("$active")
                || self.get("constants")?.value("global $active") != "0"
            {
                return None;
            }
        }
        if pos.fields.iter().any(|(k, v, _)| match k.as_str() {
            "hash" | "vb0" | "vb2" | "draw" | "handling" | "match_priority" => false,
            key if key.starts_with("$active") => false,
            "run" => v != r"commandlist\delete",
            _ => true,
        }) || uv.fields.iter().any(|(k, v, _)| {
            !matches!(k.as_str(), "hash" | "vb1")
                && !(detect && k == "$active" && v == "1")
                && !(k.starts_with("ps-t") && v.starts_with("resource") && self.get(v).is_some())
        }) || pos.value("handling") != "skip"
        {
            return None;
        }
        if pos.has("run") && self.all.iter().any(|v| v.name == "commandlistdelete") {
            return None;
        }
        if let Some(indices) = self.by_hash.get(p.blend) {
            let [index] = indices.as_slice() else {
                return None;
            };
            let passive = &self.all[*index];
            self.plain(passive)?;
            if passive.fields.len() != 1
                || (!packed && passive.name != format!("{stem}blend{suffix}"))
            {
                return None;
            }
            self.retire(passive, edits)?;
        } else if self
            .by_name
            .contains_key(format!("{stem}blend{suffix}").as_str())
        {
            return None;
        }
        let span = self.span(pos)?;
        let nl = self.eol;
        let label = self
            .text(pos)?
            .lines()
            .next()?
            .split_once('[')?
            .1
            .split_once(']')?
            .0
            .trim();
        let title = if packed {
            label.to_owned()
        } else {
            let end = label.len().checked_sub(suffix.len())?;
            format!(
                "{}Blend{}",
                label.get(..end.checked_sub(8)?)?,
                label.get(end..)?
            )
        };
        let pre = if self.data[span.clone()].starts_with(&[239, 187, 191]) {
            "\u{feff}"
        } else {
            ""
        };
        let position = self.raw(pos, "vb0")?;
        let blend = self.raw(pos, "vb2")?;
        let texcoord = self.raw(uv, "vb1")?;
        let check = self.ib_check(p)?;
        let mut out = format!("{pre}[{title}]{nl}hash = {}{nl}", p.blend);
        if pos.has("match_priority") {
            out += &format!("match_priority = {}{nl}", self.raw(pos, "match_priority")?)
        }
        if detect {
            out += &format!("if DRAW_TYPE == 2 || DRAW_TYPE == 4{nl}    $active = 1{nl}endif{nl}");
        }
        if !gate.is_empty() {
            out += &format!("{gate}{nl}");
        }
        out += &format!("handling = skip{nl}");
        let mut slots = String::new();
        for (k, _, _) in &uv.fields {
            if k.starts_with("ps-t") {
                slots += &format!("    {k} = {}{nl}", self.raw(uv, k)?)
            }
        }
        out += &format!(
            "if DRAW_TYPE == 2 || DRAW_TYPE == 4{nl}    vb1 = {texcoord}{nl}    vb2 = {blend}{nl}{slots}    {check}{nl}elif DRAW_TYPE == 1{nl}    vb0 = {position}{nl}    vb2 = {blend}{nl}    draw = {n}, 0{nl}endif{nl}"
        );
        if let Some((name, value, _)) = detector {
            out += &format!("{name} = {value}{nl}")
        }
        if !gate.is_empty() {
            out += &format!("endif{nl}");
        }
        if pos.has("run") {
            out += &format!(
                "; Mod Station retired legacy call · run = {}{nl}",
                self.raw(pos, "run")?
            )
        }
        for comment in self
            .text(pos)?
            .lines()
            .filter_map(|line| line.split_once(';').map(|x| x.1))
        {
            out += &format!(";{comment}{nl}");
        }
        out += nl;
        edits.push((span, out));
        if limit.has("override_byte_stride") && limit.value("override_byte_stride") != "40" {
            edits.push((limit.one("override_byte_stride")?.1, "40".into()));
        }
        Some(())
    }
    fn ib_check(&self, p: &Profile) -> Option<String> {
        let restores = self
            .draws(p)?
            .parts
            .iter()
            .any(|s| s.body.fields.iter().filter(|(k, _, _)| k == "ib").count() > 1);
        let nl = self.eol;
        Some(if restores {
            // In legacy mode ZZMI already checks IB after vb2. Restoration
            // would make that second check match and duplicate the draw.
            format!(
                "if $\\ZZMIv1\\is_legacy == 0{nl}        checktextureoverride = ib{nl}    endif"
            )
        } else {
            "checktextureoverride = ib".into()
        })
    }
    fn bridge(&self, p: &Profile, body: &Section, uv: &Section, edits: &mut Edits) -> Option<()> {
        let check = self.ib_check(p)?;
        let nl = self.eol;
        let lines = self.lines(body)?;
        let start = lines.iter().position(|v| v.starts_with("vb2"))?;
        if lines.get(start + 1)?.replace([' ', '\t'], "") != "ifdraw_type==1"
            || lines.iter().filter(|l| l.starts_with("if ")).count() != 1
        {
            return None;
        }
        if lines
            .iter()
            .any(|l| l.starts_with("elif") || l.starts_with("else"))
            || lines.iter().filter(|l| *l == "endif").count() != 1
        {
            return None;
        }
        if body.fields.iter().any(|(k, _, _)| {
            !matches!(
                k.as_str(),
                "hash"
                    | "handling"
                    | "vb2"
                    | "vb0"
                    | "draw"
                    | "$active"
                    | "match_priority"
                    | "if draw_type"
            )
        }) {
            return None;
        }
        let mut keys = lines
            .iter()
            .skip(start + 2)
            .map(|s| s.split_once('=').map_or(s.as_str(), |v| v.0.trim()))
            .filter(|k| *k != "$active");
        if !keys.by_ref().eq(["vb0", "draw", "endif"]) {
            return None;
        }
        if lines[..start].iter().any(|l| {
            !matches!(
                l.split_once('=').map_or(l.as_str(), |x| x.0.trim()),
                "hash" | "handling" | "match_priority" | "$active"
            )
        }) {
            return None;
        }
        let val = self.raw(body, "vb2")?;
        let uv = self.raw(uv, "vb1")?;
        let off = body.one("vb2")?.1.start;
        let first = self.data[..off].iter().rposition(|b| *b == 10)? + 1;
        let end = self.insertion(body, "vb2")?;
        let condition = std::str::from_utf8(&self.data[end..])
            .ok()?
            .split_inclusive('\n')
            .find(|s| !s.split(';').next().unwrap().trim().is_empty())?;
        let stop = condition.as_ptr() as usize - self.data.as_ptr() as usize + condition.len();
        let comments = std::str::from_utf8(&self.data[first..stop])
            .ok()?
            .lines()
            .filter_map(|s| s.split_once(';').map(|x| format!(";{}{nl}", x.1)))
            .collect::<String>();
        let text = comments
            + &format!(
                "if DRAW_TYPE == 2 || DRAW_TYPE == 4{nl}    vb1 = {uv}{nl}    vb2 = {val}{nl}    {check}{nl}elif DRAW_TYPE == 1{nl}    vb2 = {val}{nl}"
            );
        edits.push((first..stop, text));
        Some(())
    }
}

struct Plan {
    edits: Edits,
    notes: Vec<String>,
    allocations: Vec<(String, usize, usize)>,
    rebuild: bool,
    high: usize,
    n: usize,
}

impl<'a> Model<'a> {
    // Multiple outfits can share all legacy IDs except the destination
    // Blend. The export can disambiguate via its explicit Blend, an exact
    // historical transition, or an independently matched sibling component.
    fn matched_skin(&self, p: &Profile, resolved: &[&str]) -> bool {
        let same = |q: &&Profile| {
            q.position == p.position && q.uv == p.uv && q.ib == p.ib && q.output == p.output
        };
        if !PROFILES.iter().filter(same).any(|q| q.blend != p.blend) {
            return true;
        }
        let candidates = PROFILES.iter().filter(same);
        let explicit: HashSet<_> = candidates
            .clone()
            .filter(|q| self.by_hash.contains_key(q.blend))
            .map(|q| q.blend)
            .collect();
        if !explicit.is_empty() {
            return explicit.len() == 1 && explicit.contains(p.blend);
        }
        let migrated: HashSet<_> = candidates
            .clone()
            .filter(|q| resolved.contains(&q.blend))
            .map(|q| q.blend)
            .collect();
        if !migrated.is_empty() {
            return migrated.len() == 1 && migrated.contains(p.blend);
        }
        let siblings: HashSet<_> = candidates
            .filter(|q| {
                let owner = q.label.split_once(' ').unwrap().0;
                PROFILES.iter().any(|other| {
                    other.ib != q.ib
                        && other.label.split_once(' ').unwrap().0 == owner
                        && self.by_hash.contains_key(other.ib)
                        && self.by_hash.contains_key(other.uv)
                        && self.by_hash.contains_key(other.output)
                        && (self.by_hash.contains_key(other.blend)
                            || self.by_hash.contains_key(other.position))
                })
            })
            .map(|q| q.blend)
            .collect();
        siblings.len() == 1 && siblings.contains(p.blend)
    }
    fn plan(&self, p: &Profile, force: bool) -> Option<Plan> {
        let pos = self
            .single(p.position)
            .filter(|s| s.has("draw"))
            .or_else(|| self.face_position(p));
        let old = pos.is_some();
        let hook = pos.or_else(|| self.single(p.blend))?;
        let body = self.resolve(hook, "draw")?;
        let uv = self.texture_source(p.uv)?;
        let tex = uv.value("vb1");
        let skin = one_value(body, "vb2")?;
        let vb = body.value("vb0");
        let limit = self.single(p.output);
        if limit.is_none() && self.by_hash.contains_key(p.output) {
            return None;
        }
        // Don't confuse another mod's passive detector with our own hook.
        if hook.value("handling") != "skip" && body.value("handling") != "skip" {
            return None;
        }
        if hook.has("match_first_index")
            || hook.has("match_index_count")
            || hook.has("match_last_index")
        {
            return None;
        }
        if body.has("vb1") && one_value(body, "vb1")? != tex {
            return None;
        }
        let n = self.count(p, vb, skin, tex)?;
        let requested = draw_count(body.value("draw"))?;
        if requested == 0 || requested > 2_000_000 {
            return None;
        }
        let draws = if let Some(draws) = self.draws(p) {
            draws
        } else {
            // Audit a mixed replacement without localizing the game-owned
            // pass or silently inserting a skip into the original mod.
            if old
                || requested != n
                || hook.start != body.start
                || !self
                    .by_hash
                    .get(p.ib)?
                    .iter()
                    .any(|&i| self.stock_textures(p, &self.all[i]))
            {
                return None;
            }
            let mixed = self.resolve_draws(p, true)?;
            let output = limit?;
            let capacity = numeric(output.value("override_vertex_count"))?;
            let stride = numeric(output.value("override_byte_stride"))?;
            if !mixed.complete
                || mixed.high >= n
                || capacity < n
                || stride != 40
                || mixed.parts.iter().any(|part| {
                    if !part.body.has("ib") {
                        !self.stock_textures(p, part.body)
                    } else {
                        part.hook.value("handling") != "skip" || part.moved_match
                    }
                })
            {
                return None;
            }
            return Some(Plan {
                edits: vec![],
                notes: vec![],
                allocations: vec![(p.output.to_owned(), capacity, stride)],
                rebuild: false,
                high: mixed.high,
                n,
            });
        };
        if draws.high >= n {
            return None;
        }
        let end = draws.high + 1;
        let mut edits = vec![];
        let mut notes = vec![];
        let mut allocations = vec![];
        let nl = self.eol;
        let mut count_mismatch = false;
        let mut damaged = false;
        let mut repair_match = false;
        for part in &draws.parts {
            if part.moved_match {
                repair_match = true
            }
        }
        let missing_skip = draws.common.is_none()
            && draws
                .parts
                .iter()
                .any(|d| d.hook.value("handling") != "skip" && d.body.value("handling") != "skip");
        let aliases = if let Some(limit) = limit {
            self.limits(hook, body, uv, limit)?
        } else {
            vec![]
        };
        let bridge_needed = !body.has("checktextureoverride") && !body.has("vb1");
        // Preserve deliberately partial draws when their referenced vertices
        // fit. Correct a short draw only if its own IB needs the final vertex.
        if requested != n {
            if end != n
                || limit.is_none()
                || aliases.iter().any(|lim| {
                    lim.has("uav_byte_stride")
                        || lim.has("override_vertex_count")
                            && numeric(lim.value("override_vertex_count"))
                                .is_none_or(|k| k != requested && k != n)
                })
                || self.all.iter().any(|s| {
                    s.start != body.start && s.fields.iter().any(|(k, v, _)| k == "vb0" && v == vb)
                })
            {
                return None;
            }
            if !self
                .lines(body)?
                .iter()
                .any(|l| l.replace([' ', '\t'], "").ends_with("draw_type==1"))
                && !old
            {
                return None;
            }
            if !old {
                edits.push((body.one("draw")?.1, format!("{n}, 0")));
            }
            notes.push(format!("draw {requested} → {n} vertices"));
            count_mismatch = true;
            damaged = true;
        }
        if let Some(output) = limit {
            if old && end != n {
                return None;
            }
            for lim in &aliases {
                self.plain(lim)?;
                if lim.fields.iter().any(|f| {
                    !matches!(
                        f.0.as_str(),
                        "hash"
                            | "override_vertex_count"
                            | "override_byte_stride"
                            | "match_priority"
                    )
                }) {
                    return None;
                }
                let mut stride = if lim.has("override_byte_stride") {
                    numeric(lim.value("override_byte_stride"))?
                } else {
                    40
                };
                let current = if lim.has("override_vertex_count") {
                    numeric(lim.value("override_vertex_count"))?
                } else {
                    0
                };
                let mut capacity = current;
                if current < n || (count_mismatch && current == requested) {
                    if end != n {
                        return None;
                    }
                    if lim.has("override_vertex_count") {
                        edits.push((lim.one("override_vertex_count")?.1, n.to_string()));
                    } else {
                        let at = self.span(lim)?.end;
                        edits.push((at..at, format!("{nl}override_vertex_count = {n}{nl}")));
                    }
                    capacity = n;
                    damaged = true;
                }
                if !lim.has("override_byte_stride") {
                    if end != n {
                        return None;
                    }
                    let at = self.span(lim)?.end;
                    edits.push((at..at, format!("{nl}override_byte_stride = 40{nl}")));
                    damaged = true;
                } else if !(40..=128).contains(&stride) {
                    return None;
                }
                if old {
                    stride = 40
                }
                allocations.push((lim.value("hash").to_string(), capacity, stride));
            }
            if damaged {
                let desc = if aliases.len() > 1 {
                    format!("{} detail levels", aliases.len())
                } else {
                    "skinned output".to_owned()
                };
                notes.push(format!("reserved {n} vertices for {desc}"));
            }
            if old {
                // Keep the existing specialized converter for its plain export layout.
                if !output.has("override_vertex_count")
                    && !count_mismatch
                    && position::handles(self.dir, self.data, self.all, hook, output, self.staged)
                {
                    return None;
                }
                self.convert_position(p, hook, uv, output, n, &mut edits)?;
                notes.push(format!(
                    "Position {} → Blend {} with separate skinning and indexed passes",
                    hook.value("hash"),
                    p.blend
                ));
            }
        } else {
            if old
                || hook.start != body.start
                || end != n
                || p.position == "-"
                || !hook.name.ends_with("blend")
                || !draws.complete
            {
                return None;
            }
            let name = format!("{}vertexlimitraise", hook.name.strip_suffix("blend")?);
            if self.by_name.contains_key(name.as_str()) {
                return None;
            }
            let at = self.data.len();
            edits.push((at..at,format!("{nl}[{name}]{nl}hash = {}{nl}override_vertex_count = {n}{nl}override_byte_stride = 40{nl}",p.output)));
            notes.push(format!(
                "restored missing {} output reservation for {n} vertices",
                p.output
            ));
            allocations.push((p.output.into(), n, 40));
            damaged = true;
        }
        let needs_placement = draws
            .common
            .is_some_and(|s| s.value("drawindexed") == "auto");
        let must = old || repair_match || missing_skip || needs_placement;
        let try_rebuild = !old && bridge_needed && end == n && draws.complete;
        let mut rebuilt = false;
        if must || try_rebuild {
            let mut routing = vec![];
            let ok = self.localize(&draws, &mut routing).is_some();
            if !ok && must {
                return None;
            }
            if ok {
                rebuilt = try_rebuild && self.bridge(p, body, uv, &mut routing).is_some();
                if must || rebuilt && (force || damaged) {
                    if rebuilt {
                        notes.push("bound UVs and index checks on the indexed pass".into())
                    }
                    if repair_match {
                        notes.push("moved index filters out of command lists".into())
                    }
                    if needs_placement {
                        notes.push("moved automatic draws after local index binding".into())
                    }
                    if missing_skip {
                        notes.push("suppressed original draw on replaced parts".into())
                    }
                    edits.extend(routing);
                }
            }
        }
        if !notes.is_empty() && body.start != hook.start {
            notes.push(format!("shared {}", body.name));
        }
        if !edits.is_empty() && notes.is_empty() {
            return None;
        }
        Some(Plan {
            edits,
            notes,
            allocations,
            rebuild: rebuilt && !must && !damaged && !force,
            high: draws.high,
            n,
        })
    }
}
pub(super) fn coupled_overrun(
    dir: &Path,
    data: &[u8],
    source: &Section,
    n: usize,
    count: u64,
) -> Option<()> {
    let all = sections(data);
    let model = Model::new(dir, data, &all, &[]);
    let part = model.get(&source.name)?;
    model.plain(part)?;
    let start = part.value("match_first_index").parse().ok()?;
    let p = PROFILES.iter().find(|p| {
        p.ib == part.value("hash")
            && p.parts
                .contains(&(start, count.try_into().unwrap_or(usize::MAX)))
    })?;
    let blend = model.single(p.blend)?;
    let requested = draw_count(blend.value("draw"))?;
    if requested <= n
        || model.single(p.output)?.value("override_vertex_count") != requested.to_string()
        || !model.draws(p)?.complete
        || model.single(p.uv).is_none()
    {
        return None;
    }
    let plan = model.plan(p, false)?;
    let range = blend.one("draw")?.1;
    (plan.n == n
        && plan.high.checked_add(1)? == n
        && plan
            .edits
            .iter()
            .any(|(r, v)| *r == range && draw_count(v) == Some(n)))
    .then_some(())
}

#[cfg(test)]
pub(super) fn apply(
    path: &Path,
    data: &mut Vec<u8>,
    report: &mut Report,
    staged: &[(PathBuf, Vec<u8>)],
    force: bool,
) {
    apply_known(path, data, report, staged, force, &[]);
}
pub(super) fn apply_known(
    path: &Path,
    data: &mut Vec<u8>,
    report: &mut Report,
    staged: &[(PathBuf, Vec<u8>)],
    force: bool,
    resolved: &[&str],
) {
    let all = sections(data);
    let Some(dir) = path.parent() else { return };
    let model = Model::new(dir, data, &all, staged);
    let mut plans = Vec::new();
    let mut seen = HashSet::new();
    let mut uncertain = HashSet::new();
    let mut edits = vec![];
    for p in PROFILES.iter() {
        if !model.by_hash.contains_key(p.ib)
            || !model.by_hash.contains_key(p.uv)
            || seen.contains(p.output)
        {
            continue;
        }
        if !model.matched_skin(p, resolved) {
            continue;
        }
        // Some authored or newer layouts intentionally differ. Preserve
        // live data and do not count these as verified against this snapshot.
        if let Some((skin, format)) = p.layout()
            && let Some(hook) = model.single(p.blend)
            && let Some(body) = model.resolve(hook, "draw")
            && let Some(uv) = model.single(p.uv)
            && let Some(tex) = model.get(uv.value("vb1"))
            && let Some(blend) = one_value(body, "vb2").and_then(|v| model.get(v))
            && let (Some(a), Some(b)) =
                (numeric(tex.value("stride")), numeric(blend.value("stride")))
            && (a != migrate::width(format) || b != skin)
            && uncertain.insert(p.output)
        {
            report.lines.push(format!("Info   {} · UV and skin strides {a}/{b} differ from reference {}/{}. Custom layout left intact.",p.label,migrate::width(format),skin));
        }
        let Some(plan) = model
            .plan(p, force)
            .or_else(|| model.split_bound(p))
            .or_else(|| model.variants(p))
            .or_else(|| model.menu_variants(p))
        else {
            continue;
        };
        if plan
            .allocations
            .iter()
            .any(|(h, _, _)| seen.contains(h.as_str()))
        {
            continue;
        }
        seen.extend(plan.allocations.iter().map(|(h, _, _)| h.clone()));
        plans.push((p, plan));
    }
    let affected: HashSet<_> = plans
        .iter()
        .filter(|(_, plan)| !plan.edits.is_empty())
        .map(|(p, _)| p.label.split(' ').next().unwrap())
        .collect();
    for (p, plan) in &mut plans {
        if plan.rebuild && affected.contains(p.label.split(' ').next().unwrap()) {
            if let Some(replacement) = model.plan(p, true) {
                *plan = replacement;
            }
        }
        edits.append(&mut plan.edits);
    }
    if !splice(data, edits) {
        report.issue(
            "Two incompatible mesh changes target the same lines. Original draw commands retained.",
        );
        return;
    }
    for (p, plan) in plans {
        if plan.rebuild {
            report.rebuildable += 1
        }
        if !plan.notes.is_empty() {
            report.fixes += 1;
            report.draw_fixes += 1;
            report
                .lines
                .push(format!("Change   {} · {}", p.label, plan.notes.join(" · ")));
        }
        for (hash, count, stride) in plan.allocations {
            report
                .meshes
                .entry(hash)
                .and_modify(|v| *v = (*v).max((count, stride)))
                .or_insert((count, stride));
        }
        if uncertain.contains(p.output) {
            report.lines.push(format!(
                "Mesh   {} · {} vertices · highest index {} · custom layout",
                p.label, plan.n, plan.high
            ));
            continue;
        }
        report.verified_draws += 1;
        report.lines.push(format!(
            "Mesh   {} · {} vertices · highest index {} · verified draw and {} output",
            p.label, plan.n, plan.high, p.output
        ));
    }
}
