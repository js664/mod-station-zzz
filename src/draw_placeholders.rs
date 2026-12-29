//! Some exporters write empty shells for deliberately removed parts.
//! Require both an explicit null IB for every part and zero-length streams.
//! A single missing or truncated stream on a real draw is never a hide request.
use super::*;
#[path = "draw_countdown.rs"]
mod countdown;
#[path = "draw_lod.rs"]
mod lod;

fn exact(model: &Model<'_>, s: &Section, tokens: &str) -> Option<()> {
    model
        .lines(s)?
        .iter()
        .map(|l| l.replace([' ', '\t'], ""))
        .eq(tokens.split_ascii_whitespace())
        .then_some(())
}

impl Model<'_> {
    // Identically named alternate outfits can share a package while using
    // different local files. Account for every reader before retiring one.
    fn private_empty(&self, res: &Section, audit: &Audit, uses: usize) -> Option<()> {
        let readers = audit.resource_refs.get(&res.name).copied().unwrap_or(0);
        if readers != audit.bindings.get(&res.name).copied().unwrap_or(0) {
            return None;
        }
        if readers == uses {
            return Some(());
        }
        if uses != 1 || !(2..=8).contains(&readers) {
            return None;
        }
        let mut hooks = self.all.iter().filter(|s| {
            s.fields
                .iter()
                .any(|(k, v, _)| matches!(k.as_str(), "vb0" | "vb1" | "vb2") && *v == res.name)
        });
        let holder = hooks.next()?;
        if hooks.next().is_some() {
            return None;
        }
        let files = audit.files.get(res.value("filename"))?;
        if files.len() != readers {
            return None;
        }
        let mut dirs = HashSet::new();
        for file in files {
            let parent = file.parent()?;
            if !dirs.insert(parent) || file.metadata().ok()?.len() != 0 {
                return None;
            }
            if parent == self.dir {
                continue;
            }
            // A sibling must itself have exactly one INI and its verbatim
            // declaration and reader. Reject external and expression users.
            let mut candidates = audit.files.values().flatten().filter(|p| {
                p.parent() == Some(parent)
                    && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ini"))
            });
            let path = candidates.next()?;
            if candidates.next().is_some() || path.metadata().ok()?.len() > 2_000_000 {
                return None;
            }
            let bytes = fs::read(path).ok()?;
            let sibling = sections(&bytes);
            let peer = Model::new(parent, &bytes, &sibling, &[]);
            if peer.lines(peer.get(&res.name)?)? != self.lines(res)?
                || peer.lines(peer.get(&holder.name)?)? != self.lines(holder)?
            {
                return None;
            }
        }
        dirs.contains(self.dir).then_some(())
    }
    // Require all three streams to be present but empty. A missing resource,
    // a live stream or an extra consumer in another INI invalidates the group.
    fn empty_streams(
        &self,
        stem: &str,
        uses: usize,
        audit: &Audit,
        edits: &mut Edits,
    ) -> Option<()> {
        if !stem
            .strip_prefix("resource")?
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'&'))
            || stem.len() <= 8
        {
            return None;
        }
        for suffix in ["position", "blend", "texcoord"] {
            let name = format!("{stem}{suffix}");
            let res = self.get(&name)?;
            self.plain(res)?;
            if res.fields.len() != 3
                || res.value("type") != "buffer"
                || !res.has("stride")
                || legacy::asset(self.dir, res, ".buf")?.metadata().ok()?.len() != 0
            {
                return None;
            }
            self.private_empty(res, audit, uses)?;
            self.retire(res, edits)?;
        }
        Some(())
    }

    fn zero_draw(
        &self,
        skin: &Section,
        uv: &Section,
        stem: &str,
        audit: &Audit,
        edits: &mut Edits,
    ) -> Option<()> {
        if draw_count(skin.value("draw"))? != 0
            || skin.value("handling") != "skip"
            || uv.fields.len() != 2
        {
            return None;
        }
        if skin.value("vb0") != format!("{stem}position")
            || skin.value("vb2") != format!("{stem}blend")
            || uv.value("vb1") != format!("{stem}texcoord")
        {
            return None;
        }
        self.plain(uv)?;
        let mut keys = vec![];
        for line in self.lines(skin)? {
            let compact = line.replace([' ', '\t'], "");
            if matches!(compact.as_str(), "ifdraw_type==1" | "endif") {
                keys.push(compact)
            } else {
                keys.push(line.split_once('=')?.0.trim().to_owned())
            }
        }
        // Some exporters use this same override as an always-on key detector.
        // Leave the original header, hash, and marker in their original scope.
        // An assignment within a branch, or any other side effect, is ineligible.
        let detector = keys.last().is_some_and(|k| k == "$active") && skin.value("$active") == "1";
        if detector {
            keys.pop();
        }
        if keys != ["hash", "handling", "vb0", "vb2", "draw"]
            && keys
                != [
                    "hash",
                    "handling",
                    "vb2",
                    "ifdraw_type==1",
                    "vb0",
                    "draw",
                    "endif",
                ]
        {
            return None;
        }
        let mut draw = vec![];
        self.retire(skin, &mut draw)?;
        if detector {
            let line_start = |key: &str| {
                self.data[..skin.one(key)?.1.start]
                    .iter()
                    .rposition(|b| *b == 10)
                    .map(|p| p + 1)
            };
            let inactive = line_start("handling")?..line_start("$active")?;
            draw.retain(|(range, _)| inactive.contains(&range.start));
        }
        edits.extend(draw);
        self.retire(uv, edits)?;
        self.empty_streams(stem, 1, audit, edits)
    }

    // A verified, explicitly hidden accessory can move to a new IB and
    // output too. Only carry over a one-to-one part table, never infer a split.
    fn old_hide(&self, rev: &migrate::Revision, audit: &Audit) -> Option<Edits> {
        let old = &rev.then;
        let new = rev.now;
        if old.ib == new.ib
            || rev.split != "same"
            || !rev.joints.is_empty()
            || old.parts.len() != new.parts.len()
            || self.by_hash.contains_key(new.ib)
            || old.blend != new.blend && self.by_hash.contains_key(new.blend)
        {
            return None;
        }
        let mut edits = self.hidden(old, audit)?;
        for &idx in self.by_hash.get(old.ib)? {
            let s = &self.all[idx];
            if !s.has("match_first_index") {
                continue;
            }
            let old_first = self.part_matches(old, s)?;
            let slot = old
                .parts
                .iter()
                .position(|(first, _)| *first == old_first)?;
            let (new_first, count) = new.parts[slot];
            edits.push((s.one("hash")?.1, new.ib.into()));
            if old_first != new_first {
                edits.push((s.one("match_first_index")?.1, new_first.to_string()));
            }
            if s.has("match_index_count") && count != old.parts[slot].1 {
                if count == 0 {
                    return None;
                }
                edits.push((s.one("match_index_count")?.1, count.to_string()));
            }
        }
        for (src, dst) in [(old.blend, new.blend), (old.position, new.position)] {
            if src == dst {
                continue;
            }
            if let Some(s) = self
                .single(src)
                .filter(|s| s.has("draw") && s.has("$active"))
            {
                if dst == "-" || self.by_hash.contains_key(dst) {
                    return None;
                }
                edits.push((s.one("hash")?.1, dst.to_owned()));
            }
        }
        Some(edits)
    }

    // The current importer lists Yixuan Ink as one unskinned vertex stream
    // with an independent IB. It has no blend, UV or output-limit override.
    fn single_empty(&self, audit: &Audit) -> Option<Edits> {
        let hook = self.single("24481cb5")?;
        let ib = "0fdae851";
        if self.by_hash.get(ib)?.len() != 2 {
            return None;
        }
        let suffix = hook.name.strip_prefix("textureoverride")?;
        let vb = self.get(hook.value("vb0"))?;
        let common = self.get(&format!("{}ib", hook.name))?;
        let part = self.get(&format!("{}a", hook.name))?;
        let index = self.get(&format!("resource{suffix}aib"))?;
        for s in [hook, vb, common, part, index] {
            self.plain(s)?;
        }
        if hook.fields.len() != 3
            || hook.value("$active") != "1"
            || vb.name != format!("resource{suffix}")
            || vb.fields.len() != 3
            || vb.value("type") != "buffer"
            || vb.value("stride") != "32"
            || legacy::asset(self.dir, vb, ".buf")?.metadata().ok()?.len() != 0
            || common.value("hash") != ib
            || common.value("handling") != "skip"
            || common.fields.len() != 3
            || common.value("drawindexed") != "auto"
            || part.fields.len() != 3
            || part.value("hash") != ib
            || part.value("match_first_index") != "0"
            || part.value("ib") != "null"
            || index.fields.len() != 3
            || index.value("type") != "buffer"
            || mesh::index_width(index).is_none()
            || audit.resource_refs.contains_key(&index.name)
            || audit.bindings.contains_key(&index.name)
            || legacy::asset(self.dir, index, ".ib")?
                .metadata()
                .ok()?
                .len()
                != 0
        {
            return None;
        }
        self.private_empty(vb, audit, 1)?;
        let mut edits = vec![];
        self.comment(hook, "vb0", &mut edits)?;
        for s in [common, vb, index] {
            self.retire(s, &mut edits)?;
        }
        let at = self.insertion(part, "hash")?;
        edits.push((at..at, format!("handling = skip{}", self.eol)));
        Some(edits)
    }
    // A merged on/off outfit has real geometry on one branch and a
    // completely empty export on another. Never use a visible branch's
    // buffers to fill an explicit hide. Keep the original selectors.
    fn mixed_hide(&self, p: &Profile, audit: &Audit) -> Option<(Edits, String)> {
        if p.parts.len() != 1
            || p.parts[0].0 != 0
            || self.by_hash.get(p.ib)?.len() != 2
            || self.by_hash.contains_key(p.blend)
        {
            return None;
        }
        let hook = self.single(p.position)?;
        let stem = hook
            .name
            .strip_prefix("textureoverride")?
            .strip_suffix("position")?;
        let prefix = format!("textureoverride{stem}");
        if self.by_name.contains_key(format!("{prefix}blend").as_str())
            || hook.has("match_first_index")
            || hook.has("match_index_count")
        {
            return None;
        }
        let limit = self.single(p.output)?;
        self.plain(limit)?;
        if limit.fields.len() != 1 {
            return None;
        }
        let tex = self.single(p.uv)?;
        let blanket = self.get(&format!("{prefix}ib"))?;
        let part = self.get(&format!("{prefix}a"))?;
        if tex.name != format!("{prefix}texcoord")
            || tex.has("match_first_index")
            || tex.has("match_index_count")
            || blanket.value("hash") != p.ib
            || blanket.fields.len() != 2
            || part.value("hash") != p.ib
            || self.part_matches(p, part)? != 0
        {
            return None;
        }
        let skin = self.switch(hook, "draw")?;
        let uv = self.switch(tex, "vb1")?;
        let common = self.switch(blanket, "handling")?;
        let ib = self.switch(part, "ib")?;
        if skin.selectors != uv.selectors
            || skin.selectors != common.selectors
            || skin.selectors != ib.selectors
            || ib.tail_auto
        {
            return None;
        }
        if !skin
            .arms
            .iter()
            .any(|arm| draw_count(arm.entry.value("draw")) == Some(0))
        {
            return None;
        }
        let mut edits = vec![];
        let mut capacity = 0;
        let mut hidden = vec![];
        for (i, (key, slot)) in skin.selectors.iter().enumerate() {
            let a = &skin.arms[i];
            let u = &uv.arms[i];
            let guard = &common.arms[i];
            let part = &ib.arms[i];
            if a.keys != ["handling", "vb0", "vb2", "draw"]
                || a.entry.value("handling") != "skip"
                || u.keys != ["vb1"]
                || guard.keys != ["handling", "drawindexed"]
                || guard.entry.value("handling") != "skip"
                || guard.entry.value("drawindexed") != "auto"
            {
                return None;
            }
            let vb = a.entry.value("vb0");
            let blend = a.entry.value("vb2");
            let tex = u.entry.value("vb1");
            let index = format!("resource{stem}aib.{slot}");
            if vb != format!("resource{stem}position.{slot}")
                || blend != format!("resource{stem}blend.{slot}")
                || tex != format!("resource{stem}texcoord.{slot}")
            {
                return None;
            }
            let n = draw_count(a.entry.value("draw"))?;
            let strides = [
                (vb, 40),
                (blend, p.skin_stride()),
                (tex, migrate::width(p.layout()?.1)),
                (index.as_str(), 0),
            ];
            let mut folder = None;
            for (resource, stride) in strides {
                let s = self.get(resource)?;
                self.plain(s)?;
                let uses = usize::from(stride > 0 || n > 0);
                if s.fields.len() != 3
                    || s.value("type") != "buffer"
                    || audit.resource_refs.get(resource).copied().unwrap_or(0) != uses
                    || audit.bindings.get(resource).copied().unwrap_or(0) != uses
                {
                    return None;
                }
                let ext = if stride == 0 {
                    mesh::index_width(s)?;
                    ".ib"
                } else {
                    if numeric(s.value("stride"))? != stride {
                        return None;
                    }
                    ".buf"
                };
                let file = legacy::asset(self.dir, s, ext)?;
                if folder.get_or_insert(file.parent()?.to_owned()) != file.parent()? {
                    return None;
                }
                let size = file.metadata().ok()?.len();
                if (size == 0) != (n == 0) {
                    return None;
                }
                if n == 0 {
                    self.retire(s, &mut edits)?;
                }
            }
            self.comment(&guard.entry, "drawindexed", &mut edits)?;
            if n == 0 {
                if part.keys != ["ib"] || !skip_null(&part.entry) {
                    return None;
                }
                for key in ["handling", "vb0", "vb2", "draw"] {
                    self.comment(&a.entry, key, &mut edits)?;
                }
                self.comment(&u.entry, "vb1", &mut edits)?;
                hidden.push(format!("{key} = {slot}"));
            } else {
                if part.keys != ["ib"]
                    && !(part.keys == ["run", "ib"]
                        && part.entry.value("run") == "commandlistskintexture")
                {
                    return None;
                }
                if part.entry.value("ib") != index
                    || self.count(p, vb, blend, tex)? != n
                    || mesh::max_index(self.dir, self.get(&index)?, &guard.entry)?.checked_add(1)?
                        != n
                {
                    return None;
                }
                capacity = capacity.max(n);
                self.migrate_branch(a, &u.entry, n, &mut edits)?;
                let at = part.at.end;
                edits.push((at..at, format!("    drawindexed = auto{}", self.eol)));
            }
        }
        if hidden.is_empty() || capacity == 0 {
            return None;
        }
        let end = hook.start + self.text(hook)?.lines().next()?.find(']')?;
        let from = end.checked_sub("position".len())?;
        if !self.data[from..end].eq_ignore_ascii_case(b"position") {
            return None;
        }
        edits.push((from..end, "Blend".into()));
        edits.push((hook.one("hash")?.1, p.blend.into()));
        let at = self.insertion(limit, "hash")?;
        let nl = self.eol;
        edits.push((
            at..at,
            format!("override_vertex_count = {capacity}{nl}override_byte_stride = 40{nl}"),
        ));
        let mut trial = self.data.to_vec();
        if !splice(&mut trial, edits.clone()) {
            return None;
        }
        let all = sections(&trial);
        let checked = Model::new(self.dir, &trial, &all, &[]).variants(p)?;
        if checked.n != capacity
            || checked.high.checked_add(1)? != capacity
            || !checked.edits.is_empty()
        {
            return None;
        }
        Some((
            edits,
            format!(
                "{} · rebuilt visible draws for {capacity} vertices, preserved hidden presets ({}) without empty stream binds",
                p.label,
                hidden.join(", ")
            ),
        ))
    }
    fn hidden(&self, p: &Profile, audit: &Audit) -> Option<Edits> {
        let limit = self.single(p.output)?;
        self.plain(limit)?;
        if limit.fields.iter().any(|f| {
            !matches!(
                f.0.as_str(),
                "hash" | "override_vertex_count" | "override_byte_stride"
            )
        }) || limit.has("override_vertex_count") && limit.value("override_vertex_count") != "0"
        {
            return None;
        }
        let mut edits = vec![];
        let skin = self
            .single(p.blend)
            .filter(|s| s.has("draw"))
            .or_else(|| self.single(p.position));
        let uv = self.single(p.uv);
        let stem = if let (Some(skin), Some(uv)) = (skin, uv) {
            let stem = skin.value("vb0").strip_suffix("position")?;
            self.zero_draw(skin, uv, stem, audit, &mut edits)?;
            stem.to_owned()
        } else {
            let name = limit.name.strip_suffix("vertexlimitraise")?;
            let stem = format!("resource{}", name.strip_prefix("textureoverride")?);
            if p.position == "-" && p.label.ends_with(" Face") && skin.is_none() {
                // Older face exports have no recorded position ID. Require a
                // known current/historical UV, output and all current IB parts.
                let pos = self.get(&format!("{name}position"))?;
                let tex = self.get(&format!("{name}texcoord"))?;
                let h = pos.value("hash");
                let t = tex.value("hash");
                if h.len() != 8
                    || !h.bytes().all(|b| b.is_ascii_hexdigit())
                    || self.single(h)?.start != pos.start
                    || self.single(t)?.start != tex.start
                    || self.by_hash.contains_key(p.blend)
                    || PROFILES.iter().any(|other| {
                        [
                            other.position,
                            other.blend,
                            other.uv,
                            other.output,
                            other.ib,
                        ]
                        .contains(&h)
                    })
                    || t != p.uv
                        && (self.by_hash.contains_key(p.uv) || RULES.get(t) != Some(&(p.uv, "-")))
                {
                    return None;
                }
                self.zero_draw(pos, tex, &stem, audit, &mut edits)?;
            } else {
                // Lucy-style exports omit the entire skin/UV pair while still
                // declaring three empty files and a null IB for every part.
                if [p.position, p.blend, p.uv]
                    .iter()
                    .any(|h| audit.override_ids.contains(*h))
                    || ["position", "blend", "texcoord"]
                        .iter()
                        .any(|s| audit.names.contains(&format!("{name}{s}")))
                    || self.get(&format!("{name}ib"))?.value("hash") != p.ib
                {
                    return None;
                }
                self.empty_streams(&stem, 0, audit, &mut edits)?;
            }
            stem
        };
        self.retire(limit, &mut edits)?;
        let mut seen = HashSet::new();
        let mut common = None;
        for &idx in self.by_hash.get(p.ib)? {
            let part = self.get(&self.all[idx].name)?;
            self.plain(part)?;
            if !part.has("match_first_index") {
                if part.value("handling") != "skip"
                    || part.fields.len() != 2 + usize::from(part.value("drawindexed") == "auto")
                    || common.replace(part).is_some()
                {
                    return None;
                }
                continue;
            }
            if !seen.insert(self.part_matches(p, part)?) || !skip_null(part) {
                return None;
            }
            if part.fields.iter().any(|(k, v, _)| match k.as_str() {
                "hash" | "match_first_index" | "match_index_count" | "ib" | "drawindexed" => false,
                "run" => v != "commandlistskintexture",
                "handling" => v != "skip",
                _ => true,
            }) {
                return None;
            }
            if !part.has("handling") {
                let i = self.insertion(part, "hash")?;
                edits.push((i..i, format!("handling = skip{}", self.eol)));
            }
            if part.has("drawindexed") {
                self.comment(part, "drawindexed", &mut edits)?;
            }
            let key = format!("resource{}ib", part.name.strip_prefix("textureoverride")?);
            if let Some(res) = self.get(&key) {
                self.plain(res)?;
                if audit.resource_refs.contains_key(&key)
                    || res.fields.len() != 3
                    || res.value("type") != "buffer"
                    || !res.has("format")
                    || legacy::asset(self.dir, res, ".ib")?.metadata().ok()?.len() != 0
                {
                    return None;
                }
                self.retire(res, &mut edits)?;
            }
        }
        if seen.len() != p.parts.len() {
            return None;
        }
        self.retire(common?, &mut edits)?;
        // A global texture substitution for a hidden part can bleed onto
        // another character. Only remove direct maps named for this part.
        for map in self.all.iter().filter(|s| {
            s.name.starts_with("textureoverride") && s.has("hash") && s.fields.len() == 2
        }) {
            let name = map.value("this");
            let Some(tail) = name.strip_prefix(&stem) else {
                continue;
            };
            if tail.len() < 2
                || !tail.as_bytes()[0].is_ascii_lowercase()
                || !matches!(
                    &tail[1..],
                    "normalmap" | "diffuse" | "materialmap" | "lightmap"
                )
            {
                continue;
            }
            if !self
                .get(name)
                .is_some_and(|s| s.value("filename").ends_with(".dds"))
            {
                continue;
            }
            self.plain(map)?;
            self.retire(map, &mut edits)?;
        }
        Some(edits)
    }
    // Some packages include a small, unlisted companion INI. Without a
    // profile there is no way to enumerate every part. Only retire a single
    // zeroed export, keep its existing blanket skip and leave all maps alone.
    fn companion(&self, skin: &Section, audit: &Audit) -> Option<Edits> {
        let prefix = skin.name.strip_suffix("position")?;
        let id = prefix.strip_prefix("textureoverride")?;
        let uv = self.get(&format!("{prefix}texcoord"))?;
        let limit = self.get(&format!("{prefix}vertexlimitraise"))?;
        let blanket = self.get(&format!("{prefix}ib"))?;
        let part = self.get(&format!("{prefix}a"))?;
        for s in [limit, blanket, part] {
            self.plain(s)?;
        }
        if limit.fields.len() != 1
            || blanket.fields.len() != 3
            || blanket.value("handling") != "skip"
            || blanket.value("drawindexed") != "auto"
            || part.fields.len() != 3
            || part.value("match_first_index") != "0"
            || part.value("ib") != "null"
            || part.value("hash") != blanket.value("hash")
            || self.by_hash.get(blanket.value("hash"))?.len() != 2
        {
            return None;
        }
        for s in [skin, uv, limit] {
            if self.single(s.value("hash"))?.start != s.start {
                return None;
            }
        }
        let hashes = [
            skin.value("hash"),
            uv.value("hash"),
            limit.value("hash"),
            blanket.value("hash"),
        ];
        if hashes.iter().any(|h| {
            h.len() != 8 || !h.bytes().all(|b| b.is_ascii_hexdigit()) || RULES.contains_key(*h)
        }) || PROFILES.iter().any(|p| {
            [p.position, p.blend, p.uv, p.output, p.ib]
                .iter()
                .any(|h| hashes.contains(h))
        }) || !PROFILES
            .iter()
            .any(|p| audit.override_ids.contains(p.ib) && audit.override_ids.contains(p.output))
        {
            return None;
        }
        let ib = self.get(&format!("resource{id}aib"))?;
        self.plain(ib)?;
        if audit.resource_refs.contains_key(&ib.name)
            || audit.bindings.contains_key(&ib.name)
            || ib.fields.len() != 3
            || ib.value("type") != "buffer"
            || !ib.has("format")
            || legacy::asset(self.dir, ib, ".ib")?.metadata().ok()?.len() != 0
        {
            return None;
        }
        let mut edits = vec![];
        self.zero_draw(skin, uv, &format!("resource{id}"), audit, &mut edits)?;
        self.retire(ib, &mut edits)?;
        self.retire(limit, &mut edits)?;
        self.comment(blanket, "drawindexed", &mut edits)?;
        Some(edits)
    }
    pub(super) fn missing(&self, res: &Section, audit: &Audit) -> bool {
        let file = res.value("filename").trim_matches('"');
        let Some(name) = Path::new(file).file_name().and_then(|v| v.to_str()) else {
            return false;
        };
        !file.contains(':')
            && Path::new(file)
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
            && !audit.files.contains_key(name)
            && matches!(self.dir.join(file).try_exists(), Ok(false))
    }
    // A renamed component can leave *all* four old stream paths broken.
    // Use the canonical name only when this whole legacy draw matches a
    // current profile, every replacement lives beside this INI, and the
    // complete mesh checks out. Never combine a live file with another set.
    fn relink(&self, p: &Profile, audit: &Audit) -> Option<(Edits, String)> {
        let skin = self.single(p.position)?;
        let draw = draw_count(skin.value("draw"))?;
        if draw == 0 || skin.value("handling") != "skip" || self.by_hash.contains_key(p.blend) {
            return None;
        }
        let stem = skin
            .value("vb0")
            .strip_suffix("position")?
            .strip_prefix("resource")?;
        let (owner, part) = p.label.split_once(' ')?;
        let expected = format!("{owner}{part}");
        if !stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || !stem.contains(&owner.to_ascii_lowercase())
            || stem.eq_ignore_ascii_case(&expected)
        {
            return None;
        }
        // A base outfit and a skin can deliberately share all four IDs.
        // Do not pick the first database entry if two physical sets exist,
        // or if the old override explicitly names the more specific skin.
        if PROFILES.iter().any(|other| {
            if other.label == p.label
                || [p.position, p.uv, p.ib, p.output]
                    != [other.position, other.uv, other.ib, other.output]
            {
                return false;
            }
            let Some((agent, piece)) = other.label.split_once(' ') else {
                return true;
            };
            (agent.len() > owner.len() && stem.contains(&agent.to_ascii_lowercase()))
                || audit
                    .files
                    .contains_key(&format!("{agent}{piece}position.buf").to_ascii_lowercase())
        }) {
            return None;
        }
        let uv = self.single(p.uv)?;
        let limit = self.single(p.output)?;
        let prefix = format!("textureoverride{stem}");
        if skin.name != format!("{prefix}position")
            || uv.name != format!("{prefix}texcoord")
            || limit.name != format!("{prefix}vertexlimitraise")
            || uv.fields.len() != 2
            || limit.fields.len() != 1
            || uv.value("vb1") != format!("resource{stem}texcoord")
            || skin.value("vb2") != format!("resource{stem}blend")
        {
            return None;
        }
        for s in [skin, uv, limit] {
            self.plain(s)?;
        }
        let mut edits = vec![];
        let mut replace = |suffix: &str, ext: &str, bytes: Option<usize>| -> Option<()> {
            let ib = if ext == ".ib" { "ib" } else { "" };
            let res = self.get(&format!("resource{stem}{suffix}{ib}"))?;
            self.plain(res)?;
            if res.fields.len() != 3
                || res.value("type") != "buffer"
                || audit.resource_refs.get(&res.name) != Some(&1)
                || audit.bindings.get(&res.name) != Some(&1)
                || res.value("filename") != format!("{stem}{suffix}{ext}")
                || !self.missing(res, audit)
            {
                return None;
            }
            let name = format!("{expected}{suffix}{ext}").to_ascii_lowercase();
            let [path] = audit.files.get(&name)?.as_slice() else {
                return None;
            };
            if path.parent()? != self.dir
                || !path.is_file()
                || bytes.is_some_and(|n| path.metadata().ok().is_none_or(|m| m.len() != n as u64))
            {
                return None;
            }
            // An unbound original declaration is useful corroboration if
            // its role and complete layout agree. Never redirect a consumer
            // to a stream another part or outfit already binds.
            let canonical = format!("resource{expected}{suffix}{ib}").to_ascii_lowercase();
            for alias in self.all.iter().filter(|s| {
                Path::new(s.value("filename").trim_matches('"'))
                    .file_name()
                    .is_some_and(|f| f == name.as_str())
            }) {
                self.plain(alias)?;
                if alias.name != canonical
                    || self.get(&canonical)?.start != alias.start
                    || audit.resource_refs.contains_key(&canonical)
                    || audit.bindings.contains_key(&canonical)
                    || alias.fields.len() != 3
                    || alias.value("type") != "buffer"
                    || alias.value("filename") != name
                    || alias.value("format") != res.value("format")
                    || alias.value("stride") != res.value("stride")
                {
                    return None;
                }
            }
            edits.push((
                res.one("filename")?.1,
                path.file_name()?.to_str()?.to_owned(),
            ));
            Some(())
        };
        for (suffix, stride) in [
            ("position", 40),
            ("blend", p.skin_stride()),
            ("texcoord", migrate::width(p.layout()?.1)),
        ] {
            if self
                .get(&format!("resource{stem}{suffix}"))?
                .value("stride")
                .parse::<usize>()
                .ok()?
                != stride
            {
                return None;
            }
            replace(suffix, ".buf", None)?;
        }
        let common = self.get(&format!("{prefix}ib"))?;
        self.plain(common)?;
        if common.value("hash") != p.ib
            || common.value("handling") != "skip"
            || common.value("drawindexed") != "auto"
            || common.fields.len() != 3
            || self.by_hash.get(p.ib)?.len() != p.parts.len() + 1
            || p.parts.is_empty()
            || p.parts.len() > 26
        {
            return None;
        }
        for (i, (start, count)) in p.parts.iter().enumerate() {
            let letter = (b'a' + i as u8) as char;
            let hook = self.get(&format!("{prefix}{letter}"))?;
            self.plain(hook)?;
            let suffix = format!("{letter}ib");
            if *count == 0
                || hook.value("hash") != p.ib
                || self.part_matches(p, hook)? != *start
                || hook.value("ib") != format!("resource{stem}{suffix}")
                || hook.fields.len()
                    != 3 + usize::from(hook.value("run") == "commandlistskintexture")
            {
                return None;
            }
            let width = mesh::index_width(self.get(hook.value("ib"))?)?;
            replace(&letter.to_string(), ".ib", Some(count.checked_mul(width)?))?;
        }
        let mut trial = self.data.to_vec();
        if !splice(&mut trial, edits.clone()) {
            return None;
        }
        let all = sections(&trial);
        let checked = Model::new(self.dir, &trial, &all, &[]);
        let n = checked.count(p, skin.value("vb0"), skin.value("vb2"), uv.value("vb1"))?;
        let draws = checked.draws(p)?;
        if !draws.complete || draws.high.checked_add(1)? != n {
            return None;
        }
        if checked.plan(p, false).is_none()
            && !(draw == n
                && position::handles(
                    self.dir,
                    &trial,
                    &all,
                    checked.single(p.position)?,
                    checked.single(p.output)?,
                    &[],
                ))
        {
            return None;
        }
        Some((
            edits,
            format!(
                "{} · relinked {stem} to {expected} files · {n} vertices · highest index {}",
                p.label, draws.high
            ),
        ))
    }
    // Newer exporters sometimes use .buf for an index list. A numbered
    // declaration is optional only if the matching, verified part is null.
    fn numbered_null(&self, id: &str, file: &str) -> Option<()> {
        let (hash, number) = id.strip_prefix('_')?.split_once("_component")?;
        let slot = number.parse::<usize>().ok()?.checked_sub(1)?;
        if file != format!("{hash}-component{number}.buf") {
            return None;
        }
        let p = PROFILES.iter().find(|p| p.ib == hash)?;
        let start = p.parts.get(slot)?.0;
        let mut matches = self
            .by_hash
            .get(hash)?
            .iter()
            .map(|&i| &self.all[i])
            .filter(|s| self.part_matches(p, s) == Some(start));
        let part = matches.next()?;
        self.plain(part)?;
        if matches.next().is_some()
            || !skip_null(part)
            || !part.name.ends_with(&format!("_component{number}"))
        {
            return None;
        }
        Some(())
    }
    fn unused_vertex_alias(&self, id: &str, file: &str, audit: &Audit) -> Option<()> {
        let stem = id.strip_suffix("vb")?;
        let name = format!("resource{stem}ib");
        let p = PROFILES.iter().find(|p| file.starts_with(p.ib))?;
        if !file.ends_with(".vb0")
            || !audit.bindings.contains_key(&name)
            || !self.by_hash.get(p.ib)?.iter().any(|&i| {
                self.all[i]
                    .fields
                    .iter()
                    .any(|(k, v, _)| k == "ib" && v == &name)
            })
        {
            return None;
        }
        if legacy::asset(self.dir, self.get(&name)?, ".ib")?
            .metadata()
            .ok()?
            .len()
            == 0
        {
            return None;
        }
        Some(())
    }
    // A "NoPart" export can declare an absent IB even though the
    // selector's off branch explicitly binds null. Its active sibling
    // must exist and the dormant entry must be completely unreferenced.
    fn optional_null_declaration(&self, base: &str, letter: &str) -> bool {
        let Some((agent, piece)) = base.split_once("no") else {
            return false;
        };
        if agent.is_empty()
            || piece.is_empty()
            || !PROFILES.iter().any(|p| {
                p.label.eq_ignore_ascii_case(&format!("{agent} {piece}"))
                    && self.by_hash.contains_key(p.ib)
            })
        {
            return false;
        }
        let Some(command) = self.get(&format!("commandlistno{piece}")) else {
            return false;
        };
        let sibling = format!("resource{agent}{piece}{letter}ib");
        let Some(res) = self.get(&sibling) else {
            return false;
        };
        let choices = command
            .fields
            .iter()
            .filter(|(k, _, _)| k == "ib")
            .map(|(_, v, _)| v.as_str())
            .collect::<Vec<_>>();
        choices == [sibling.as_str(), "null"]
            && mesh::index_width(res).is_some()
            && legacy::asset(self.dir, res, ".ib")
                .and_then(|f| fs::metadata(f).ok())
                .is_some_and(|s| s.len() > 0)
            && self.callers(&command.name).len() == 1
    }
    // A texture-only export can retain buffers for omitted components such
    // as medals. Require a same-character listener from the current profile.
    fn recolor_owner(&self, base: &str) -> bool {
        self.all.iter().any(|s| {
            let Some(actor) = s
                .name
                .strip_prefix("textureoverride")
                .and_then(|v| v.strip_suffix("ib"))
            else {
                return false;
            };
            s.value("run") == "commandlistskintexture"
                && s.fields.len() == 2
                && base.starts_with(actor)
                && PROFILES.iter().any(|p| {
                    p.ib == s.value("hash")
                        && p.label.split_once(' ').is_some_and(|(agent, _)| {
                            actor.starts_with(&agent.to_ascii_lowercase())
                        })
                })
        })
    }
    fn cleanup_resource(&self, res: &Section, audit: &Audit) -> Option<(Edits, String)> {
        let mut edits = vec![];
        let original = res.name.strip_prefix("resource")?;
        let (id, variant) = if let Some((id, v)) = original.rsplit_once('.') {
            if v.is_empty()
                || v.len() > 3
                || !v.bytes().all(|b| b.is_ascii_digit())
                || !id.ends_with("ib")
            {
                return None;
            }
            (id, Some(v))
        } else {
            (original, None)
        };
        if !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'&'))
            || id.split('&').any(str::is_empty)
            || audit.resource_refs.contains_key(&res.name)
            || audit.bindings.contains_key(&res.name)
        {
            return None;
        }
        // Ignore aliases in expressions, namespaced calls and other INIs.
        if self.all.iter().any(|s| {
            s.fields.iter().any(|(k, v, _)| {
                [k, v].into_iter().any(|token| {
                    token
                        .split(|c: char| {
                            !c.is_ascii_alphanumeric() && !matches!(c, '_' | '.' | '-' | '&')
                        })
                        .any(|w| w == res.name)
                })
            })
        }) {
            return None;
        }
        self.plain(res)?;
        let filename = res.value("filename").trim_matches('"');
        let file = Path::new(filename).file_name()?.to_str()?;
        let indexed = res.fields.len() == 3
            && res.value("type") == "buffer"
            && mesh::index_width(res).is_some();
        if indexed
            && variant.is_none()
            && (filename.ends_with(".buf") || filename.ends_with(".vb0"))
            && self.missing(res, audit)
        {
            self.numbered_null(id, file)
                .or_else(|| self.unused_vertex_alias(id, file, audit))?;
            self.retire(res, &mut edits)?;
            return Some((
                edits,
                format!("Removed unused buffer declaration {filename} · no binding references it"),
            ));
        }
        if filename.ends_with(".ib") && id.ends_with("ib") && indexed {
            if !self.missing(res, audit)
                && legacy::asset(self.dir, res, ".ib")?.metadata().ok()?.len() != 0
            {
                return None;
            }
            // Only indexed declarations with the exporter naming convention.
            let prefix = id.strip_suffix("ib")?;
            if !prefix.ends_with(file.strip_suffix(".ib")?) || prefix.len() < 2 {
                return None;
            }
            let base = &prefix[..prefix.len() - 1];
            if let Some(v) = variant {
                // Hair-only merged exports can include an orphan BodyAIB.0
                // declaration. Require a live sibling IB in that exact variant.
                let folder = Path::new(filename).parent()?;
                if folder.file_name()?.to_str()? != v || file.strip_suffix(".ib")? != prefix {
                    return None;
                }
                let (agent, _) = PROFILES
                    .iter()
                    .find(|p| p.label.replace(' ', "").eq_ignore_ascii_case(base))?
                    .label
                    .split_once(' ')?;
                let start = format!("resource{}", agent.to_ascii_lowercase());
                let end = format!("ib.{v}");
                if !self.all.iter().any(|s| {
                    s.name.starts_with(&start)
                        && s.name.ends_with(&end)
                        && audit.bindings.contains_key(&s.name)
                        && Path::new(s.value("filename")).parent() == Some(folder)
                        && legacy::asset(self.dir, s, ".ib")
                            .and_then(|p| p.metadata().ok())
                            .is_some_and(|m| m.len() > 0)
                }) {
                    return None;
                }
            } else if !self.all.iter().any(|s| {
                s.name.starts_with(&format!("textureoverride{base}"))
                    || s.name.starts_with(&format!("commandlist{base}"))
                    || s.name == format!("resource{base}position")
            }) && !(file.strip_suffix(".ib")? == prefix
                && (self.recolor_owner(base)
                    || self.optional_null_declaration(base, &prefix[base.len()..])))
            {
                return None;
            }
            self.retire(res, &mut edits)?;
            return Some((
                edits,
                format!("Removed unused index placeholder {filename} · no draw references it"),
            ));
        }
        if variant.is_some() || res.fields.len() != 1 || !self.missing(res, audit) {
            return None;
        }
        if id.starts_with("resource")
            && id.ends_with("icon")
            && file.starts_with(&id["resource".len()..])
            && audit.resource_refs.get(id) == Some(&1)
            && !audit.names.contains(id)
        {
            let hook = self.get(&format!("textureoverride{}", &id[8..]))?;
            self.plain(hook)?;
            if hook.fields.len() != 2 || hook.value("hash").len() != 8 || hook.value("this") != id {
                return None;
            }
            self.retire(hook, &mut edits)?;
            self.retire(res, &mut edits)?;
            return Some((
                edits,
                format!("Restored the original game icon · missing {filename}"),
            ));
        }
        // Partial exports can leave extra numbered colour variants and
        // unbound hair or oil map declarations. Only retire exact local names
        // when the same export has their active base texture. Never touch a
        // bound missing map or any of the user's texture files.
        let base = match id {
            "materialh" | "oilm" => Some(("material", "jpg")),
            "lighth" | "oill" => Some(("light", "jpg")),
            "facea" => Some(("face", "dds")),
            "hair2" | "hair3" | "hair4" => Some(("hair", "dds")),
            "diffuse2" | "diffuse3" | "diffusea" | "diffuse2a" | "diffuse3a" => {
                Some(("diffuse", "dds"))
            }
            _ => None,
        };
        if let Some((base, ext)) = base {
            let sibling = self.get(&format!("resource{base}"))?;
            let expected = format!("{base}.{ext}");
            let [path] = audit.files.get(&expected)?.as_slice() else {
                return None;
            };
            if sibling.value("filename") != expected
                || path.parent() != Some(self.dir)
                || !assets::image(path)
                || !audit.bindings.contains_key(&sibling.name)
                || filename != format!("{id}.{ext}")
                    && !(matches!(
                        (id, filename),
                        ("lighth", "lh.jpg") | ("materialh", "mh.jpg")
                    ))
            {
                return None;
            }
        } else if !file.ends_with(".dds")
            || ![
                "diffuse",
                "diffusemap",
                "materialmap",
                "emissivemap",
                "glowmap",
                "highlightmap",
                "reflectionmap",
                "normalmap",
                "material",
                "lightmap",
                "noisemap",
                "diffusedg",
                "materialdg",
                "lightmapdg",
                "glow",
            ]
            .iter()
            .any(|suffix| id.ends_with(suffix))
        {
            return None;
        }
        self.retire(res, &mut edits)?;
        Some((
            edits,
            format!("Removed unused texture declaration {filename} · no binding references it"),
        ))
    }
}

pub(crate) fn clean(path: &Path, data: &[u8], audit: &mut Audit) -> Option<Vec<u8>> {
    let all = sections(data);
    let model = Model::new(path.parent()?, data, &all, &[]);
    let mut notes = vec![];
    let mut edits = vec![];
    let mut handled = HashSet::new();
    let mut relinked = 0;
    if let Some((changes, note)) = model.companion_lod(audit) {
        edits.extend(changes);
        notes.push(note);
        relinked += 1;
    }
    for p in PROFILES.iter() {
        if handled.contains(p.ib) || !model.by_hash.contains_key(p.ib) {
            continue;
        }
        if let Some(changes) = model.hidden(p, audit) {
            edits.extend(changes);
            handled.insert(p.ib);
            notes.push(format!("{} · kept intentionally hidden parts skipped, removed zero-length draws and their stream overrides",p.label));
        } else if let Some((changes, note)) = model
            .relink(p, audit)
            .or_else(|| model.mixed_hide(p, audit))
            .or_else(|| model.countdown_part(p, audit))
            .or_else(|| model.missing_merged(p, audit))
        {
            edits.extend(changes);
            handled.insert(p.ib);
            notes.push(note);
            relinked += 1;
        }
    }
    // In the dea824b26 asset snapshot, Ben's old Hair used a skinned
    // tuple. The current Face retained its one IB and its only start index.
    // Preserve the author's explicit null, never convert a live head.
    if model.by_hash.contains_key("9c4f1a9a") && model.by_hash.contains_key("94288cca") {
        let retired = Profile {
            label: "Ben Hair".into(),
            position: "4465b35d",
            blend: "18d26bd2",
            uv: "893553e3",
            output: "7e77201a",
            ib: "9c4f1a9a",
            parts: vec![(0, 21009)],
        };
        if let Some(changes) = model.hidden(&retired, audit) {
            edits.extend(changes);
            notes.push(
                "Ben · retired empty legacy hair streams, kept the original null index override"
                    .to_owned(),
            );
        }
    }
    if let Some(changes) = model.single_empty(audit) {
        edits.extend(changes);
        notes.push("Yixuan Ink · preserved the hidden accessory and its active marker, removed an empty vertex binding".to_owned());
    }
    for rev in migrate::HISTORY.iter() {
        let old = &rev.then;
        if handled.contains(old.ib) || !model.by_hash.contains_key(old.ib) {
            continue;
        }
        if let Some(changes) = model.old_hide(rev, audit) {
            edits.extend(changes);
            handled.insert(old.ib);
            notes.push(format!(
                "{} · preserved explicit null parts on the current index buffer {} → {}",
                old.label, old.ib, rev.now.ib
            ));
            relinked += 1;
        }
    }
    for s in all
        .iter()
        .filter(|s| s.name.ends_with("position") && draw_count(s.value("draw")) == Some(0))
    {
        if let Some(changes) = model.companion(s, audit) {
            notes.push(format!("{} · removed empty companion streams and an automatic draw on a null index buffer, kept the existing skip",s.name));
            edits.extend(changes);
        }
    }
    for res in all
        .iter()
        .filter(|s| s.name.starts_with("resource") && s.has("filename"))
    {
        if let Some((changes, note)) = model.cleanup_resource(res, audit) {
            if changes
                .iter()
                .any(|(r, _)| edits.iter().any(|(other, _)| other == r))
            {
                continue;
            }
            edits.extend(changes);
            notes.push(note);
        }
    }
    if edits.is_empty() {
        return None;
    }
    let mut result = data.to_vec();
    if !splice(&mut result, edits) {
        return None;
    }
    audit.report.draw_fixes += relinked;
    for note in notes {
        audit.report.lines.push(format!("Change   {note}"));
        audit.report.fixes += 1;
    }
    Some(result)
}

#[cfg(test)]
#[path = "draw_placeholders_tests.rs"]
mod tests;
