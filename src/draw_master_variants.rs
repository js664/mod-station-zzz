//! Single-selector mergers keep a complete outfit in each sibling INI.
//! Evaluate one closed controller group at a time. Never combine one
//! option's buffers, draw ranges or texture overrides with another's.
use super::*;

fn identity(p: &Profile) -> [&'static str; 5] {
    [p.position, p.blend, p.uv, p.ib, p.output]
}

struct Branch {
    choice: u32,
    profiles: Vec<&'static Profile>,
    legacy: bool,
    plain: Vec<u8>,
    wrappers: HashMap<String, Envelope>,
}

fn read(path: &Path, data: &[u8], namespace: &str, master: &Master) -> Option<Branch> {
    let raw = std::str::from_utf8(data).ok()?;
    if raw
        .trim_start_matches('\u{feff}')
        .lines()
        .any(|l| l.trim_start().to_ascii_lowercase().starts_with("namespace"))
    {
        return None;
    }
    let all = sections(data);
    let model = Model::new(path.parent()?, data, &all, &[]);
    let mut profiles = vec![];
    let mut legacy = None;
    let mut owner = None;
    let mut ids = HashSet::new();
    for s in &all {
        model.get(&s.name)?;
        if s.name.starts_with("resource") {
            model.plain(s)?;
            continue;
        }
        if !s.name.starts_with("textureoverride") {
            return None;
        }
        if !s.has("draw") {
            continue;
        }
        let old = s.name.ends_with("position");
        if (!old && !s.name.ends_with("blend"))
            || !s.has("vb2")
            || legacy.replace(old).is_some_and(|earlier| earlier != old)
        {
            return None;
        }
        let mut candidates = PROFILES.iter().filter(|p| {
            p.position != "-"
                && (if old { p.position } else { p.blend }) == s.value("hash")
                && model.single(p.uv).is_some()
                && model.single(p.output).is_some()
                && model.by_hash.contains_key(p.ib)
                && model.matched_skin(p, &[])
        });
        let p = candidates.next()?;
        let label = p.label.split_once(' ')?.0;
        if candidates.next().is_some()
            || owner.replace(label).is_some_and(|earlier| earlier != label)
            || identity(p).iter().any(|&id| !ids.insert(id))
            || model
                .by_hash
                .contains_key(if old { p.blend } else { p.position })
            || model.single(s.value("hash"))?.start != s.start
        {
            return None;
        }
        profiles.push(p);
    }
    if !profiles.iter().any(|p| p.position == master.hash) {
        return None;
    }
    profiles.sort_by_key(|p| p.ib);
    let legacy = legacy?;
    let mut choice = None;
    let mut wrappers = HashMap::new();
    let mut edits = vec![];
    for s in all.iter().filter(|s| s.name.starts_with("textureoverride")) {
        let lines = commands(&model, s)?;
        let [hash, priority, guard, body @ .., close] = lines.as_slice() else {
            return None;
        };
        let selector = Selector::parse(guard)?;
        if value(hash, "hash") != Some(s.value("hash"))
            || value(priority, "match_priority") != Some(s.value("match_priority"))
            || s.value("match_priority").parse::<u32>().ok()? != selector.choice
            || selector.namespace != namespace
            || !master.choices.contains(&selector.choice)
            || choice
                .replace(selector.choice)
                .is_some_and(|old| old != selector.choice)
            || close.code != "endif"
        {
            return None;
        }
        if !ids.contains(s.value("hash"))
            && ["vb0", "vb1", "vb2", "ib", "drawindexed"]
                .iter()
                .any(|k| s.has(k))
        {
            return None;
        }
        if !legacy {
            continue;
        }
        // No nested flags, custom callbacks or run-time edits inside a
        // wrapper we will reattach. A bare limit override can be empty.
        for line in body {
            let (key, v) = line.code.split_once('=')?;
            if key.trim().contains(char::is_whitespace)
                || key.contains('$')
                || v.contains(['=', '$'])
                || key.trim() == "run" && v.trim() != "commandlistskintexture"
            {
                return None;
            }
        }
        let name = if s.has("draw") {
            format!("{}blend", s.name.strip_suffix("position")?)
        } else {
            s.name.clone()
        };
        let open = format!(
            "{}{}",
            &raw[priority.at..priority.end],
            &raw[guard.at..guard.end]
        );
        let close_text = raw[close.at..close.end].to_string();
        if wrappers
            .insert(
                name,
                Envelope {
                    open,
                    close: close_text,
                },
            )
            .is_some()
        {
            return None;
        }
        for line in [guard, close] {
            edits.push((line.at..line.end, String::new()));
        }
        let hash = s.value("hash");
        if profiles
            .iter()
            .any(|p| hash == p.uv || hash == p.ib && !s.has("match_first_index"))
        {
            edits.push((priority.at..priority.end, String::new()));
        }
    }
    let mut plain = if legacy { data.to_vec() } else { vec![] };
    if legacy && !splice(&mut plain, edits) {
        return None;
    }
    Some(Branch {
        choice: choice?,
        profiles,
        legacy,
        plain,
        wrappers,
    })
}

struct OptionPlan {
    index: usize,
    choice: u32,
    bytes: Option<Vec<u8>>,
    draws: Vec<(&'static Profile, usize, usize)>,
}

fn prepare(
    index: usize,
    (path, data): &(PathBuf, Vec<u8>),
    namespace: &str,
    master: &Master,
) -> Option<OptionPlan> {
    let dir = path.parent()?;
    let mut branch = read(path, data, namespace, master)?;
    let mut counts = HashMap::new();
    let mut bytes = None;
    if branch.legacy {
        // A limit may end exactly where a different component's common
        // IB starts. Recompute spans between plans so an insertion cannot
        // split the comment retiring that neighboring blanket draw.
        for &p in &branch.profiles {
            let all = sections(&branch.plain);
            let model = Model::new(dir, &branch.plain, &all, &[]);
            let requested = draw_count(model.single(p.position)?.value("draw"))?;
            let indices = model.draws(p)?;
            if !indices.complete
                || !indices.common?.has("drawindexed")
                || indices.parts.iter().any(|part| {
                    !part.inherited || part.body.start != part.hook.start || skip_null(part.body)
                })
            {
                return None;
            }
            let plan = model.plan(p, false)?;
            if plan.edits.is_empty()
                || plan.high.checked_add(1)? != plan.n
                || model.stream(
                    model.single(p.uv)?.value("vb1"),
                    &[migrate::width(p.layout()?.1)],
                )? != plan.n
            {
                return None;
            }
            counts.insert(p.ib, (requested, plan.n));
            if !splice(&mut branch.plain, plan.edits) {
                return None;
            }
        }
        // Only transfer geometry. Shared map IDs, PS slots and per-choice
        // texture aliases stay exactly in their original ownership scope.
        let restored = restore_guards(path, &branch.plain, &branch.wrappers)?;
        let current = read(path, &restored, namespace, master)?;
        if current.legacy
            || current.choice != branch.choice
            || !current
                .profiles
                .iter()
                .map(|p| identity(p))
                .eq(branch.profiles.iter().map(|p| identity(p)))
        {
            return None;
        }
        bytes = Some(restored);
    }
    let final_data = bytes.as_ref().unwrap_or(data);
    let all = sections(final_data);
    let model = Model::new(dir, final_data, &all, &[]);
    let mut draws = vec![];
    for &p in &branch.profiles {
        let skin = model.single(p.blend)?;
        if skin.value("handling") != "skip" || skin.value("checktextureoverride") != "ib" {
            return None;
        }
        let n = verified_skin(&model, p, skin)?;
        let (requested, expected) = counts.get(p.ib).copied().unwrap_or((n, n));
        if expected != n {
            return None;
        }
        draws.push((p, requested, n));
    }
    Some(OptionPlan {
        index,
        choice: branch.choice,
        bytes,
        draws,
    })
}

fn group(
    configs: &[(PathBuf, Vec<u8>)],
    namespace: &str,
    master: &Master,
) -> Option<Vec<OptionPlan>> {
    let (parent, controller) = configs
        .iter()
        .find(|(_, d)| master_name(d).as_deref() == Some(namespace))?;
    let root = parent.parent()?;
    let mut choices = master.choices.iter().copied().collect::<HashSet<_>>();
    let declared = sections(controller);
    let initial = declared
        .iter()
        .find(|s| s.name == "constants")?
        .fields
        .iter()
        .find(|f| matches!(f.0.as_str(), "global persist $swapvar" | "global $swapvar"))?
        .1
        .parse::<u32>()
        .ok()?;
    if choices.len() != master.choices.len()
        || choices.len() >= configs.len()
        || !choices.contains(&initial)
    {
        return None;
    }
    let mut plans = vec![];
    let mut foreign = HashSet::new();
    let needle = format!(r"$\{namespace}\");
    for (i, (path, data)) in configs.iter().enumerate() {
        let referenced = std::str::from_utf8(data).ok()?.lines().any(|l| {
            l.split(';')
                .next()
                .unwrap()
                .to_ascii_lowercase()
                .contains(&needle)
        });
        if !referenced {
            for s in sections(data).iter().filter(|s| s.is_override()) {
                if path == parent
                    && s.fields.len() == 2
                    && s.value("$active") == "1"
                    && s.value("hash") == master.hash
                {
                    continue;
                }
                foreign.extend(
                    s.fields
                        .iter()
                        .filter(|f| f.0 == "hash")
                        .map(|f| f.1.clone()),
                );
            }
            continue;
        }
        if !path.starts_with(root) {
            return None;
        }
        let plan = prepare(i, &configs[i], namespace, master)?;
        if !choices.remove(&plan.choice) {
            return None;
        }
        plans.push(plan);
    }
    let first = plans.first()?;
    if !choices.is_empty()
        || first
            .draws
            .iter()
            .any(|(p, _, _)| identity(p).iter().any(|&id| foreign.contains(id)))
        || plans.iter().any(|b| {
            b.bytes.is_some() != first.bytes.is_some()
                || !b
                    .draws
                    .iter()
                    .map(|d| identity(d.0))
                    .eq(first.draws.iter().map(|d| identity(d.0)))
        })
    {
        return None;
    }
    Some(plans)
}

pub(super) fn apply(
    configs: &mut [(PathBuf, Vec<u8>)],
    masters: &Masters,
    actions: &mut [Vec<String>],
    report: &mut Report,
) -> bool {
    let mut changed = false;
    for (name, controller) in masters {
        let Some(options) = controller.as_ref().and_then(|m| group(configs, name, m)) else {
            continue;
        };
        for option in options {
            for (p, requested, n) in option.draws {
                report
                    .meshes
                    .entry(p.output.into())
                    .and_modify(|v| *v = (*v).max((n, 40)))
                    .or_insert((n, 40));
                if option.bytes.is_none() {
                    continue;
                }
                let vertices = if requested == n {
                    n.to_string()
                } else {
                    format!("{requested} → {n}")
                };
                actions[option.index].push(format!("Change   {} · Position {} → Blend {} · draw {vertices} vertices · reserved {n} · moved indexed draws after each binding · preserved {name} = {}",p.label,p.position,p.blend,option.choice));
                report.fixes += 1;
                report.draw_fixes += 1;
            }
            if let Some(after) = option.bytes {
                configs[option.index].1 = after;
                changed = true;
            }
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    type Config = (PathBuf, Vec<u8>);
    fn profiles() -> [&'static Profile; 2] {
        let eligible = |p: &Profile| {
            p.position != "-"
                && p.layout() == Some((32, "Chfh"))
                && PROFILES.iter().filter(|q| q.blend == p.blend).count() == 1
        };
        PROFILES
            .iter()
            .find_map(|hair| {
                let (owner, suffix) = hair.label.split_once(' ')?;
                if !eligible(hair) || suffix != "Hair" || hair.parts.len() != 1 {
                    return None;
                }
                let body = PROFILES.iter().find(|p| {
                    eligible(p) && p.label == format!("{owner} Body") && p.parts.len() == 2
                })?;
                Some([hair, body])
            })
            .unwrap()
    }
    fn fixture(root: &Path) -> Result<Vec<Config>> {
        let [hair, body] = profiles();
        let master = format!(
            r"namespace = Styles\Master
[Constants]
global persist $swapvar = 0
global $active
[KeySwap]
condition=$active==1
key=K
back=J
type=cycle
$swapvar=0,1
[TextureOverrideDetector]
hash={}
$active=1
",
            hair.position
        );
        let mut files = vec![(root.join("switch.ini"), master.into_bytes())];
        for choice in 0..2 {
            let dir = root.join(choice.to_string());
            fs::create_dir_all(&dir)?;
            let mut s = String::new();
            for (p, name, asked) in [(hair, "Hair", 3), (body, "Body", 9)] {
                let mut hook = |suffix: &str, hash: &str, commands: &str| {
                    s += &format!(
                        "[TextureOverride{name}{suffix}]\nhash={hash}\nmatch_priority = {choice} ; priority\nif $\\Styles\\Master\\swapvar=={choice} ; on\n{commands}\nendif ; off\n\n"
                    );
                };
                hook(
                    "Position",
                    p.position,
                    &format!(
                        "handling=skip\nvb0=Resource{name}Position\nvb2=Resource{name}Blend\ndraw={asked},0"
                    ),
                );
                hook("Texcoord", p.uv, &format!("vb1=Resource{name}Texcoord"));
                hook("VertexLimitRaise", p.output, "");
                hook("IB", p.ib, "handling=skip\ndrawindexed=auto");
                hook(
                    "A",
                    p.ib,
                    &format!(
                        "match_first_index=0\nrun=CommandListSkinTexture\nib=Resource{name}AIB"
                    ),
                );
                if name == "Body" {
                    hook(
                        "B",
                        p.ib,
                        &format!(
                            "match_first_index={}\nrun=CommandListSkinTexture\nib=ResourceBodyBIB",
                            p.parts[1].0
                        ),
                    );
                }
                let n = if name == "Hair" { 3 } else { 6 + choice };
                for (suffix, stride) in [("Position", 40), ("Blend", 32), ("Texcoord", 20)] {
                    let file = format!("{name}{suffix}.buf");
                    fs::write(dir.join(&file), vec![0; n * stride])?;
                    s += &format!(
                        "[Resource{name}{suffix}]\ntype=Buffer\nstride={stride}\nfilename={file}\n"
                    );
                }
                for &letter in &["A", "B"][..p.parts.len()] {
                    let file = format!("{name}{letter}.ib");
                    fs::write(
                        dir.join(&file),
                        [0, 0, 1, 0, if letter == "A" { 2 } else { (n - 1) as u8 }, 0],
                    )?;
                    s += &format!(
                        "[Resource{name}{letter}IB]\ntype=Buffer\nformat=DXGI_FORMAT_R16_UINT\nfilename={file}\n"
                    );
                }
            }
            // Grouping all stream overrides before the IB overrides places
            // different components' insertions at the very same byte.
            if choice == 1 {
                let (early, late) = if hair.ib < body.ib {
                    ("Hair", "Body")
                } else {
                    ("Body", "Hair")
                };
                let start = s
                    .find(&format!("[TextureOverride{late}VertexLimitRaise]"))
                    .unwrap();
                let end = s.find(&format!("[TextureOverride{late}IB]")).unwrap();
                let limit = s.drain(start..end).collect::<String>();
                let at = s.find(&format!("[TextureOverride{early}IB]")).unwrap();
                s.insert_str(at, &limit);
            }
            files.push((
                dir.join("costume.ini"),
                s.replace('\n', "\r\n").into_bytes(),
            ));
        }
        Ok(files)
    }
    fn repair(files: &mut [Config]) -> (bool, Report, Vec<Vec<String>>) {
        let mut report = Report::default();
        let mut logs = vec![vec![]; files.len()];
        let change = link_package(files, &Audit::default(), &mut logs, &mut report);
        (change, report, logs)
    }
    fn unchanged(mut files: Vec<Config>) {
        let before = files.clone();
        let (changed, report, _) = repair(&mut files);
        assert!(!changed);
        assert_eq!(report.fixes, 0);
        assert_eq!(files, before);
    }

    #[test]
    fn variants_keep_exact_switches_and_use_their_own_buffers() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut files = fixture(&dir.path().canonicalize()?)?;
        let controller = files[0].clone();
        let (changed, report, logs) = repair(&mut files);
        assert!(changed);
        assert_eq!(report.draw_fixes, 4);
        assert_eq!(report.meshes.get(profiles()[1].output), Some(&(7, 40)));
        assert_eq!(controller, files[0]);
        for i in 0..2 {
            let s = std::str::from_utf8(&files[i + 1].1)?;
            assert_eq!(
                s.matches(&format!(
                    "match_priority = {i} ; priority\r\nif $\\Styles\\Master\\swapvar=={i} ; on\r\n"
                ))
                .count(),
                9
            );
            assert_eq!(s.matches("endif ; off").count(), 9);
            assert_eq!(s.matches("drawindexed = auto").count(), 3);
            assert_eq!(s.matches("run=CommandListSkinTexture").count(), 3);
            for (p, stem) in [(profiles()[0], "Hair"), (profiles()[1], "Body")] {
                assert!(s.contains(&format!(
                    "[TextureOverride{stem}Blend]\r\nhash = {}\r\n",
                    p.blend
                )));
                assert!(s.contains(&format!("vb2 = Resource{stem}Blend")));
            }
            assert!(s.contains("draw = 3, 0"));
            assert!(s.contains(&format!("draw = {}, 0", 6 + i)));
            assert!(s.contains(&format!("override_vertex_count = {}", 6 + i)));
            assert!(
                logs[i + 1]
                    .iter()
                    .any(|l| l.contains(&format!("9 → {}", 6 + i)))
            );
        }
        let prior = files.clone();
        let (again, repeat, _) = repair(&mut files);
        assert!(!again);
        assert_eq!(repeat.fixes, 0);
        assert_eq!(repeat.meshes, report.meshes);
        assert_eq!(files, prior);
        Ok(())
    }

    #[test]
    fn invalid_or_missing_controller_and_cross_file_collisions_abort_the_group() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().canonicalize()?;
        let files = fixture(&root)?;
        unchanged(files[1..].to_vec());
        unchanged(files[..2].to_vec());
        for (i, key, value) in [
            (0, "$swapvar = 0", "$swapvar = 7"),
            (0, "$swapvar=0,1", "$swapvar=0,2"),
            (0, "$swapvar=0,1", "$swapvar=0,0"),
            (1, r"if $\Styles\Master", r"if $\Unknown\Master"),
            (1, "swapvar==0", "swapvar==1"),
            (1, "swapvar==0", "swapvar==0 || $another"),
            (2, "match_priority = 1", "match_priority = 0"),
            (2, "handling=skip", "if $optional\r\nhandling=skip\r\nendif"),
            (2, "filename=BodyBlend.buf", "filename=missing.buf"),
            (2, "filename=BodyB.ib", r"filename=..\0\BodyB.ib"),
            (2, "stride=20", "stride=24"),
        ] {
            let mut bad = files.clone();
            let text = std::str::from_utf8(&bad[i].1)?;
            assert!(text.contains(key));
            bad[i].1 = text.replacen(key, value, 1).into_bytes();
            unchanged(bad);
        }
        for extra in [
            files[0].1.clone(),
            files[1].1.clone(),
            format!(
                "[TextureOverrideOther]\nhash={}\nhandling=skip\ndraw=6,0\n",
                profiles()[1].blend
            )
            .into_bytes(),
            b"[KeySelect]\nkey=N\n$\\Styles\\Master\\swapvar=0\n".to_vec(),
        ] {
            let mut bad = files.clone();
            bad.push((root.join("extra.ini"), extra));
            unchanged(bad);
        }
        // The second option alone has an invalid last index.
        for index in [4u8, 7] {
            fs::write(root.join("1").join("BodyB.ib"), [0, 0, 1, 0, index, 0])?;
            unchanged(files.clone());
        }
        Ok(())
    }
}
