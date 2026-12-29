//! An old two-state clothing export declares a cycle key but never sets
//! its activation flag. A shared, unconditional IB draw runs before the
//! conditional binding. Only repair a closed, fully verified export.
use super::*;
use sha2::{Digest, Sha256};

// After a partial ID-only fix, two old Belle skeleton revisions can have
// the same hooks and strides. Accept only the known original four files.
const VEST_GEOMETRY: &str = "8e8cbf814c48bd9f2172386c1a7ced350a8fa65fa160563d119db6922471cc2d";

impl Model<'_> {
    pub(in super::super) fn migrate_binary_toggle(
        &self,
        rev: &migrate::Revision,
    ) -> Option<migrate::ChangeSet> {
        let p = rev.now;
        let old = &rev.then;
        let &[(0, expected)] = old.parts.as_slice() else {
            return None;
        };
        if rev.split != "extra"
            || !rev.joints.is_empty()
            || self.all.len() != 11
            || old.ib == p.ib
            || !self.by_hash.contains_key(old.ib)
            || p.parts.first() != Some(&(0, expected))
            || p.parts.len() < 2
            || expected == 0
            || p.layout()? != (32, rev.to)
            || rev.from != "Chfh"
            || rev.to != "Chfhh"
        {
            return None;
        }
        let constants = self.get("constants")?;
        let prefix = std::str::from_utf8(self.data.get(..constants.start)?).ok()?;
        if !prefix
            .trim_start_matches('\u{feff}')
            .lines()
            .all(|l| l.trim().is_empty() || l.trim_start().starts_with(';'))
        {
            return None;
        }
        let (&[a, b], key) = (
            self.by_hash.get(old.ib)?.as_slice(),
            self.all.iter().find(|s| s.name.starts_with("key"))?,
        ) else {
            return None;
        };
        let (common, part) = if self.all[a].has("match_first_index") {
            (b, a)
        } else {
            (a, b)
        };
        let common = self.get(&self.all[common].name)?;
        let part = self.get(&self.all[part].name)?;
        let partial = !self.by_hash.contains_key(old.blend);
        let source = if partial { p } else { old };
        let skin = self.single(source.blend)?;
        let tex = self.single(source.uv)?;
        let limit = self.single(source.output)?;
        let stem = skin.name.strip_suffix("blend")?;
        let resource = skin.value("vb0").strip_suffix("position")?;
        let requested = draw_count(skin.value("draw"))?;
        if !resource.starts_with("resource")
            || resource.get(8..)? != stem.strip_prefix("textureoverride")?
            || tex.name != format!("{stem}texcoord")
            || common.name != format!("{stem}ib")
            || limit.name != format!("{stem}vertexlimitraise")
            || part.name != format!("{stem}a")
            || skin.value("vb2") != format!("{resource}blend")
            || tex.value("vb1") != format!("{resource}texcoord")
            || part.value("ib") != format!("{resource}aib")
            || requested > 2_000_000
        {
            return None;
        }
        let declaration_text = self
            .text(constants)?
            .lines()
            .skip(1)
            .map(|line| line.split(';').next().unwrap().trim())
            .find(|s| !s.is_empty())?;
        let mut terms = declaration_text.split_once('=')?.0.split_ascii_whitespace();
        if !terms.next()?.eq_ignore_ascii_case("global")
            || !terms.next()?.eq_ignore_ascii_case("persist")
        {
            return None;
        }
        let variable = terms.next()?;
        if terms.next().is_some() || self.lines(key)?.last()? != "endif" {
            return None;
        }
        let vars = compact(self.lines(constants)?);
        let [declaration] = vars.as_slice() else {
            return None;
        };
        let (var, initial) = declaration.strip_prefix("globalpersist")?.split_once('=')?;
        if !variable.eq_ignore_ascii_case(var)
            || var == "$active"
            || !(2..=64).contains(&var.len())
            || !var
                .strip_prefix('$')?
                .bytes()
                .all(|x| x.is_ascii_alphanumeric() || x == b'_')
            || !matches!(initial, "0" | "1")
            || key.value("key").is_empty()
            || key.value("back").is_empty()
            || key.value("key") == key.value("back")
        {
            return None;
        }
        let directive = format!("if{var}==1");
        if compact(self.lines(key)?)
            != [
                "condition=$active==1".to_owned(),
                format!("key={}", key.value("key").replace([' ', '\t'], "")),
                format!("back={}", key.value("back").replace([' ', '\t'], "")),
                "type=cycle".to_owned(),
                format!("{var}=0,1"),
                "endif".to_owned(),
            ]
            || compact(self.lines(skin)?)
                != [
                    format!("hash={}", source.blend),
                    directive.clone(),
                    "handling=skip".to_owned(),
                    format!("vb2={resource}blend"),
                    "ifdraw_type==1".to_owned(),
                    format!("vb0={resource}position"),
                    format!("draw={requested},0"),
                    "endif".to_owned(),
                    "endif".to_owned(),
                ]
            || compact(self.lines(tex)?)
                != [
                    format!("hash={}", source.uv),
                    directive.clone(),
                    format!("vb1={resource}texcoord"),
                    "endif".to_owned(),
                ]
            || compact(self.lines(limit)?)
                != [
                    format!("hash={}", source.output),
                    format!("override_vertex_count={requested}"),
                    "override_byte_stride=92".to_owned(),
                ]
            || compact(self.lines(common)?)
                != [
                    format!("hash={}", old.ib),
                    "handling=skip".to_owned(),
                    "drawindexed=auto".to_owned(),
                ]
            || compact(self.lines(part)?)
                != [
                    format!("hash={}", old.ib),
                    directive,
                    "match_first_index=0".to_owned(),
                    format!("ib={resource}aib"),
                    "endif".to_owned(),
                ]
        {
            return None;
        }

        let n = self.stream(skin.value("vb0"), &[40])?;
        if n < 3 || n >= requested {
            return None;
        }
        let mut files = HashSet::new();
        let mut digest = Sha256::new();
        for (res, stride) in [
            (skin.value("vb0"), 40),
            (skin.value("vb2"), 32),
            (tex.value("vb1"), 20),
        ] {
            let item = self.get(res)?;
            self.plain(item)?;
            let path = legacy::asset(self.dir, item, ".buf")?;
            if item.fields.len() != 3
                || item.value("type") != "buffer"
                || self.stream(res, &[stride])? != n
                || !files.insert(path.clone())
            {
                return None;
            }
            if partial {
                digest.update(fs::read(path).ok()?);
            }
        }
        let ib = part.value("ib");
        let (file, len) = self.full_index_file(ib)?;
        let width = mesh::index_width(self.get(ib)?)?;
        let indices = fs::read(&file).ok()?;
        if len >= expected || len * width != indices.len() || !files.insert(file) {
            return None;
        }
        ranges::full_coverage(&indices, width, n)?;
        if partial {
            digest.update(&indices);
            if p.label != "Belle Body" || format!("{:x}", digest.finalize()) != VEST_GEOMETRY {
                return None;
            }
        }

        let mut job = migrate::ChangeSet::default();
        if p.label == "Belle Body" {
            self.body_bindings(skin, tex, n, &mut job)?;
        } else {
            self.update_uv(tex, rev.from, rev.to, n, &mut job)?;
        }
        let nl = self.eol;
        let flag = self.span(constants)?.end;
        job.lines.push((
            flag..flag,
            format!("global $active = 0{nl}{nl}[Present]{nl}post $active = 0{nl}{nl}"),
        ));
        // Preserve the actual shortcut text (including reassigned keys),
        // whitespace and comments, disabling just the unpaired closing token.
        let mut at = key.start;
        for line in self.text(key)?.split_inclusive('\n') {
            if line.split(';').next()?.trim().eq_ignore_ascii_case("endif") {
                job.lines
                    .push((at..at, "; Mod Station retired unmatched ".into()));
            }
            at += line.len();
        }
        let gate = format!("if {variable} == 1");
        let uv = self.raw(tex, "vb1")?;
        let vb0 = self.raw(skin, "vb0")?;
        let vb2 = self.raw(skin, "vb2")?;
        // Detect the character even in the stock state so the key can turn
        // the clothing back on. Only the custom branch replaces a draw.
        self.template(skin,&skin.name,&format!(
            "hash = {}{nl}if DRAW_TYPE == 2 || DRAW_TYPE == 4{nl}    $active = 1{nl}endif{nl}{gate}{nl}    vb2 = {vb2}{nl}    if DRAW_TYPE == 2 || DRAW_TYPE == 4{nl}        vb1 = {uv}{nl}        if $\\ZZMIv1\\is_legacy == 0{nl}            checktextureoverride = ib{nl}        endif{nl}    elif DRAW_TYPE == 1{nl}        handling = skip{nl}        vb0 = {vb0}{nl}        draw = {n}, 0{nl}    endif{nl}endif",
            p.blend),&mut job.lines)?;
        self.template(
            tex,
            &tex.name,
            &format!("hash = {}{nl}{gate}{nl}    vb1 = {uv}{nl}endif", p.uv),
            &mut job.lines,
        )?;
        self.retire(common, &mut job.lines)?;
        self.template(part,&part.name,&format!(
            "hash = {}{nl}match_first_index = 0{nl}match_index_count = {expected}{nl}{gate}{nl}    handling = skip{nl}    ib = {}{nl}    drawindexed = auto{nl}endif",
            p.ib,self.raw(part,"ib")?),&mut job.lines)?;
        // Keep the larger vertex reservation for the game's unchanged branch.
        job.lines.push((limit.one("hash")?.1, p.output.to_owned()));
        job.lines
            .push((limit.one("override_byte_stride")?.1, "40".to_owned()));

        let mut rewritten = self.data.to_vec();
        if !splice(&mut rewritten, job.lines.clone()) {
            return None;
        }
        let all = sections(&rewritten);
        let check = Model::new(self.dir, &rewritten, &all, &job.files);
        let plan = check.plan(p, false)?;
        if plan.n != n
            || plan.high + 1 != n
            || !plan.edits.is_empty()
            || !plan
                .allocations
                .contains(&(p.output.to_owned(), requested, 40))
        {
            return None;
        }
        job.notes.push(format!("draw {requested} → {n} vertices · {} → {} · restored the two-way outfit key and moved the indexed draw after its binding · kept the original game branch",old.ib,p.ib));
        Some(job)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INI: &str = r#"; User toggle
[Constants]
global persist $Coat = 1
[KeyCoat]
condition = $active == 1
key = ctrl H
back = ctrl O
type = cycle
$Coat = 0,1
endif
[TextureOverrideDemoBlend]
hash = c92a17d8
if $Coat == 1
    handling = skip
    vb2 = ResourceDemoBlend
    if DRAW_TYPE == 1
        vb0 = ResourceDemoPosition
        draw = 18,0
    endif
endif
[TextureOverrideDemoTexcoord]
hash = 801edbf4
if $Coat == 1
    vb1 = ResourceDemoTexcoord
endif
[TextureOverrideDemoVertexLimitRaise]
hash = ac1c8f80
override_vertex_count = 18
override_byte_stride = 92
[TextureOverrideDemoIB]
hash = 1817f3ca
handling = skip
drawindexed = auto
[TextureOverrideDemoA]
hash = 1817f3ca
if $Coat == 1
    match_first_index = 0
    ib = ResourceDemoAIB
endif
[ResourceDemoPosition]
type = Buffer
stride = 40
filename = p.buf
[ResourceDemoBlend]
type = Buffer
stride = 32
filename = b.buf
[ResourceDemoTexcoord]
type = Buffer
stride = 20
filename = t.buf
[ResourceDemoAIB]
type = Buffer
format = DXGI_FORMAT_R32_UINT
filename = a.ib
"#;

    // A minimal set of weight keys from the history table. Use test
    // positions, UVs and triangles, with several distinct dominant joints.
    fn fixture() -> Result<tempfile::TempDir> {
        let d = tempfile::tempdir()?;
        let root = d.path();
        fs::write(root.join("p.buf"), [0u8; 40 * 12])?;
        let mut b = Vec::new();
        for (q, id) in [
            ([6636, 3256, 108, 0], 3u32),
            ([6269, 3391, 340, 0], 3),
            ([6889, 2730, 381, 0], 4),
            ([6845, 3026, 129, 0], 4),
            ([6445, 1325, 1148, 1082], 18),
            ([5200, 2986, 1104, 710], 18),
            ([5328, 3008, 1082, 581], 22),
            ([4878, 3838, 932, 352], 24),
            ([5197, 3360, 770, 673], 37),
            ([6118, 2331, 1064, 487], 37),
            ([5831, 2565, 1170, 433], 23),
            ([6143, 3190, 411, 255], 23),
        ] {
            b.extend(q.map(|w| (w as f32 / 10000.).to_le_bytes()).concat());
            b.extend([id, 8, 7, 6].map(u32::to_le_bytes).concat());
        }
        fs::write(root.join("b.buf"), b)?;
        let mut uv = [2u8; 20];
        uv[2] = 12;
        fs::write(root.join("t.buf"), uv.repeat(12))?;
        fs::write(
            root.join("a.ib"),
            (0u32..12).flat_map(u32::to_le_bytes).collect::<Vec<_>>(),
        )?;
        Ok(d)
    }

    fn patch(root: &Path, ini: &str) -> Option<migrate::ChangeSet> {
        let data = ini.as_bytes();
        let all = sections(data);
        let canonical = root.canonicalize().unwrap();
        let m = Model::new(&canonical, data, &all, &[]);
        migrate::HISTORY
            .iter()
            .find_map(|r| m.migrate_binary_toggle(r))
    }

    #[test]
    fn gated_toggle_retains_shortcuts_and_original_branch() -> Result<()> {
        let d = fixture()?;
        for input in [
            INI.to_string(),
            format!(
                "\u{feff}{}",
                INI.replace('\n', "\r\n").replace("$Coat = 1", "$Coat = 0")
            ),
        ] {
            let job = patch(d.path(), &input).expect("old two-state export");
            let mut out = input.into_bytes();
            assert!(splice(&mut out, job.lines));
            let out = String::from_utf8(out)?;
            assert_eq!(job.files.len(), 2);
            let (path, buf) = &job.files[1];
            assert!(!path.exists());
            assert_eq!(buf.len(), 12 * 24);
            let mut expected = [2u8; 20];
            expected[2] = 0;
            assert!(
                buf.chunks_exact(24)
                    .all(|row| row[..20] == expected && row[20..] == [0; 4])
            );
            assert_eq!(fs::read(d.path().join("t.buf"))?[2], 12);
            let orig = fs::read(d.path().join("b.buf"))?;
            let blend = &job.files[0].1;
            assert_eq!(blend.len(), 12 * 32);
            for ((before, after), id) in orig
                .chunks_exact(32)
                .zip(blend.chunks_exact(32))
                .zip([4u32, 4, 3, 3, 12, 12, 23, 25, 39, 39, 24, 24])
            {
                assert_eq!(after[..16], before[..16]);
                assert_eq!(after[16..20], id.to_le_bytes());
            }
            let all = sections(out.as_bytes());
            let m = Model::new(d.path(), out.as_bytes(), &all, &job.files);
            let key = m.get("keycoat").unwrap();
            assert_eq!(m.raw(key, "key"), Some("ctrl H"));
            assert_eq!(m.raw(key, "back"), Some("ctrl O"));
            assert_eq!(m.lines(key).unwrap().last().unwrap(), "$coat = 0,1");
            assert!(out.contains("global $active = 0"));
            assert!(out.contains("post $active = 0"));
            assert_eq!(
                m.single("bea2b94e").unwrap().value("override_vertex_count"),
                "18"
            );
            let skin = compact(m.lines(m.single("3ee01622").unwrap()).unwrap());
            assert_eq!(
                &skin[1..5],
                &[
                    "ifdraw_type==2||draw_type==4",
                    "$active=1",
                    "endif",
                    "if$coat==1"
                ]
            );
            assert!(skin.contains(&"draw=12,0".to_owned()));
            let ib = compact(m.lines(m.single("c2b4ce3a").unwrap()).unwrap());
            assert_eq!(
                ib,
                [
                    "hash=c2b4ce3a",
                    "match_first_index=0",
                    "match_index_count=31275",
                    "if$coat==1",
                    "handling=skip",
                    "ib=resourcedemoaib",
                    "drawindexed=auto",
                    "endif"
                ]
            );
            assert!(!m.by_hash.contains_key("1817f3ca"));
            assert!(patch(d.path(), &out).is_none());
        }
        Ok(())
    }

    #[test]
    fn rejects_different_controllers_edited_exports_and_unproven_joint_history() -> Result<()> {
        let d = fixture()?;
        for (old, new) in [
            ("$active == 1", "$enabled == 1"),
            ("type = cycle", "type = toggle"),
            ("ctrl O", "ctrl H"),
            ("0,1\nendif", "0,1"),
            ("0,1\nendif", "0,1,2\nendif"),
            ("0,1\nendif", "0,1\nendi f"),
            ("if $Coat == 1", "if $Coat == 0"),
            ("handling = skip", "handling = skip\nrun = CommandListUser"),
            ("draw = 18,0", "draw = 3,0"),
            ("draw = 18,0", "draw = 18,1"),
            ("drawindexed = auto", "drawindexed = 3,0,0"),
            ("override_vertex_count = 18", "override_vertex_count = 10"),
            ("match_first_index = 0", "match_first_index = 8"),
            ("ib = ResourceDemoAIB", "ib = null"),
            ("1817f3ca", "00000000"),
            ("c92a17d8", "d7ca821f"),
            ("[Constants]", "[Present]\npost $active=0\n[Constants]"),
            ("[Constants]", "namespace = external\n[Constants]"),
            ("stride = 20", "stride = 24"),
            ("filename = t.buf", "filename = p.buf"),
        ] {
            assert!(
                patch(d.path(), &INI.replacen(old, new, 1)).is_none(),
                "{old} -> {new}"
            );
        }
        let partial = INI
            .replace("c92a17d8", "3ee01622")
            .replace("801edbf4", "40a897ab")
            .replace("ac1c8f80", "bea2b94e");
        assert!(patch(d.path(), &partial).is_none());
        Ok(())
    }

    #[test]
    fn rejects_partial_index_coverage_and_truncated_streams() -> Result<()> {
        let d = fixture()?;
        let root = d.path();
        for seq in [
            [0u32, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 12],
            [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 0],
            [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 11],
        ] {
            fs::write(root.join("a.ib"), seq.map(u32::to_le_bytes).concat())?;
            assert!(patch(root, INI).is_none());
        }
        fs::write(
            root.join("a.ib"),
            (0u32..12).flat_map(u32::to_le_bytes).collect::<Vec<_>>(),
        )?;
        fs::write(root.join("t.buf"), [0u8; 60])?;
        assert!(patch(root, INI).is_none());
        Ok(())
    }
}
