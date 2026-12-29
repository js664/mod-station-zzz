//! Determine when a mod targets one specific in-game outfit. This is a
//! property of the installed hooks. It never implies that the outfit is
//! owned, selected, or safe to redirect onto another skeleton.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Proxy,
    Agent,
    Hat,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Requirement {
    pub character: &'static str,
    pub name: &'static str,
    pub kind: Kind,
}

impl Requirement {
    pub fn badge(self) -> String {
        match self.kind {
            Kind::Hat => format!("Hat · {}", self.name),
            _ if self.name.chars().count() <= 19 => format!("Equip {}", self.name),
            _ => self.name.into(),
        }
    }

    pub fn guidance(self) -> String {
        let Self {
            character,
            name,
            kind,
        } = self;
        match kind {
            Kind::Proxy => {
                format!("In the city, press T and equip {name} on {character}. Then press F10.")
            }
            Kind::Hat => format!(
                "In the city, press T and choose Soaring Crane for {character}. Equip the {name} hat, then press F10."
            ),
            Kind::Agent => {
                format!("In Agents, equip {name} on {character} under Outfits. Then press F10.")
            }
        }
    }
}

// Bind the pre-install hint to the precise public archive that was checked.
// Revised packages and similarly named uploads must be assessed separately.
pub(crate) fn archive(mod_id: u64, file: &crate::store::FileChoice) -> Option<Requirement> {
    let (profile, md5) = match (mod_id, file.id) {
        (635505, 1731096) => ("BelleSummer", "02582a41c21edd4d694d0f64dc4d2b1d"),
        (610113, 1731919) => ("WiseSummer", "99479bd9768e12fbf5de1637821c5779"),
        (719975, 1824270) => ("WiseLeisurelySummerHat", "bc7f8ded78e22d5ca4e9bfe459426427"),
        (719975, 1824277) => ("WiseShroomyWealthHat", "cf562298a0457ecbd242fa539ca89899"),
        _ => return None,
    };
    file.checksum
        .eq_ignore_ascii_case(md5)
        .then(|| named(profile))
        .flatten()
}

// Importer labels in draw_data.txt and outfit_history.txt, paired with the
// English names in ZZZ's Agent Outfit and Proxy Outfit menus. Default models,
// alternate forms of an agent and unverified labels have no requirement.
pub(crate) fn named(profile: &str) -> Option<Requirement> {
    use Kind::*;
    let (character, name, kind) = match profile {
        "BelleSummer" => ("Belle", "Summer Skies", Proxy),
        "BelleSunlight" => ("Belle", "Delicate Sunlight", Proxy),
        "BelleBrilliance" => ("Belle", "Brilliance of Stars", Proxy),
        "WiseSummer" => ("Wise", "Peaceful Waves", Proxy),
        "WiseCrane" => ("Wise", "Soaring Crane", Proxy),
        "WiseSkies" => ("Wise", "Oath of Skies", Proxy),
        "WiseLeisurelySummerHat" => ("Wise", "Leisurely Summer", Hat),
        "WiseShroomyWealthHat" => ("Wise", "Shroomy Wealth", Hat),
        "AliceSummer" => ("Alice", "Sea of Thyme", Agent),
        "AriaDiscordant" | "AriaRobotDiscordant" => ("Aria", "Discordant Note", Agent),
        "AriaKfc" => ("Aria", "Cuteness Loading", Agent),
        "AstraChandelier" => ("Astra Yao", "Chandelier", Agent),
        "DracaeneMoonlit" | "EldredaMoonlit" | "LindverneMoonlit" => {
            ("Sunbringer", "Moonlit Promenade", Agent)
        }
        "EllenCampus" => ("Ellen", "On Campus", Agent),
        "JaneSummer" => ("Jane Doe", "Nocturne of Light", Agent),
        "LucySummer" => ("Lucy", "Princess on Holiday", Agent),
        "ManatoWhite" => ("Komano Manato", "White Heart Silhouette", Agent),
        "MiyabiBlossom" => ("Miyabi", "Dignified Blossom", Agent),
        "NangongYuKfc" => ("Nangong Yu", "Heartfelt Support", Agent),
        "NangongYuRapsody" => ("Nangong Yu", "Rhapsody's Muse", Agent),
        "NicoleCutie" => ("Nicole", "Cunning Cutie", Agent),
        "PanYinhuJewel" => ("Pan Yinhu", "Culinary Jewel", Agent),
        "RemielleMoonlight" => ("Remielle", "Moonlight Whispers", Agent),
        "RemielleSummer" => ("Remielle", "Seashade Pas Seul", Agent),
        "RobinCosmic" => ("Robin", "Cosmic Beat", Agent),
        "SeverianImpeccable" => ("Severian", "Solemnly Impeccable", Agent),
        "SigridSummer" => ("Sigrid", "Majestic Wavechaser", Agent),
        "SunnaKfc" => ("Sunna", "Delusions in Business", Agent),
        "SunnaMaid" => ("Sunna", "Afternoon Tea Break", Agent),
        "VelinaLeisure" => ("Velina", "Shade of Leisure", Agent),
        "VivianSummer" => ("Vivian", "Iris of the Shore", Agent),
        "YeShunguangDawnlight" => ("Ye Shunguang", "Touch of Dawnlight", Agent),
        "YixuanTrailsOfInk" => ("Yixuan", "Trails of Ink", Agent),
        "YuzuhaSummer" => ("Yuzuha", "Tanuki in Broad Daylight", Agent),
        _ => return None,
    };
    Some(Requirement {
        character,
        name,
        kind,
    })
}

// Some hair, eyes and other pieces are reused by several outfits. A shared
// tuple cannot establish a requirement or contradict a more specific body.
type Key = [&'static str; 4]; // skin, UV, index, skinned output
type Index = HashMap<&'static str, Vec<(Key, Option<Requirement>)>>;
static INDEX: LazyLock<Index> = LazyLock::new(|| {
    let mut owners = HashMap::<Key, Option<&'static str>>::new();
    let mut add = |owner: &'static str,
                   part: &str,
                   position: &'static str,
                   blend: &'static str,
                   uv: &'static str,
                   ib: &'static str,
                   output: &'static str| {
        if matches!(part, "Face" | "Eyes" | "Eyebrows" | "EyeBrows") {
            return;
        }
        for skin in [blend, position] {
            let key = [skin, uv, ib, output];
            if key.contains(&"-") {
                continue;
            }
            owners
                .entry(key)
                .and_modify(|v| {
                    if *v != Some(owner) {
                        *v = None;
                    }
                })
                .or_insert(Some(owner));
        }
    };
    for p in draws::PROFILES.iter() {
        let (owner, part) = p.label.split_once(' ').unwrap();
        add(owner, part, p.position, p.blend, p.uv, p.ib, p.output);
    }
    for line in include_str!("outfit_history.txt").lines() {
        let fields: Vec<_> = line.split_ascii_whitespace().collect();
        add(
            fields[0], fields[1], fields[2], fields[3], fields[4], fields[5], fields[6],
        );
    }
    // Accessory-only imports are absent from the avatar profiles. Observed
    // Wise hat exports in GameBanana 719975, files 1824270 and 1824277.
    // These are Soaring Crane accessories 412011106 and 412011124.
    add(
        "WiseLeisurelySummerHat",
        "Hat",
        "-",
        "daaeb996",
        "905623cb",
        "d5cde562",
        "66168338",
    );
    add(
        "WiseShroomyWealthHat",
        "Hat",
        "-",
        "f69dd681",
        "8f6fe904",
        "e6ae85c0",
        "e8b9596c",
    );
    let mut by_index = Index::new();
    for (key, owner) in owners {
        if let Some(owner) = owner {
            by_index
                .entry(key[2])
                .or_default()
                .push((key, named(owner)));
        }
    }
    by_index
});

/// Accumulate all enabled INIs of one mod, even when its outer folder is
/// disabled. Never assemble a complete mesh from fragments in unrelated INIs.
#[derive(Default)]
pub(crate) struct Detector {
    pub targets: targets::Scan,
    found: Option<Requirement>,
    mixed: bool,
}

impl Detector {
    /// Returns the existing obsolete-ID flag so the library parses each
    /// active config just once. Outfit requirements are independent of age.
    pub fn inspect(&mut self, data: &[u8]) -> bool {
        let all = sections(data);
        self.targets.add(data, &all);
        let flagged = all.iter().any(|s| {
            s.face()
                || (s.is_override() && RULES.get(s.value("hash")).is_some_and(|r| r.0 != "face"))
        });
        if self.mixed {
            return flagged;
        }
        let mut skin = HashSet::new();
        let mut uv = HashSet::new();
        let mut pieces = HashSet::new();
        let mut output = HashSet::new();
        for s in &all {
            let h = s.value("hash");
            if h.len() != 8 || !s.name.starts_with("textureoverride") {
                continue;
            }
            let command = s.has("run");
            if command || s.has("vb2") || s.has("vb0") && s.has("draw") {
                skin.insert(h);
            }
            if command || s.has("vb1") {
                uv.insert(h);
            }
            if command || s.has("ib") && s.value("ib") != "null" {
                pieces.insert(h);
            }
            if s.has("override_vertex_count") || s.fields.len() == 1 {
                output.insert(h);
            }
        }
        for ib in pieces {
            let Some(entries) = INDEX.get(ib) else {
                continue;
            };
            for ([bind, tex, _, limit], requirement) in entries {
                if !skin.contains(bind) || !uv.contains(tex) || !output.contains(limit) {
                    continue;
                }
                match requirement {
                    Some(r) if self.found.is_none_or(|old| old == *r) => self.found = Some(*r),
                    _ => {
                        self.mixed = true;
                        return flagged;
                    }
                }
            }
        }
        flagged
    }

    pub fn required(&self) -> Option<Requirement> {
        if self.mixed { None } else { self.found }
    }
}

pub(crate) fn for_configs(configs: &[(PathBuf, Vec<u8>)]) -> Option<Requirement> {
    let mut detector = Detector::default();
    for (_, data) in configs {
        detector.inspect(data);
    }
    detector.required()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mesh([skin, uv, ib, limit]: [&str; 4]) -> String {
        format!(
            "[TextureOverrideDemoBlend]\nhash = {skin}\nvb2 = ResourceCustom\n\
                 [TextureOverrideUV]\nhash = {uv}\nvb1 = ResourceUV\n\
                 [TextureOverrideA]\nhash = {ib}\nmatch_first_index = 0\nib = ResourceIB\n\
                 [TextureOverrideLimit]\nhash = {limit}\noverride_vertex_count = 64\n"
        )
    }

    fn requirement(cfg: &str) -> Option<Requirement> {
        let mut d = Detector::default();
        d.inspect(cfg.as_bytes());
        d.required()
    }

    const BELLE: [&str; 4] = ["b36f6834", "91cdde70", "619c5c94", "051d5424"];
    const WISE: [&str; 4] = ["9ab40475", "31d424fc", "19a3f02e", "44accf08"];

    #[test]
    fn current_swimsuits_have_specific_proxy_outfit_requirements() {
        // Observed in 1731096 and 1731919. The cosmetic title, folder name
        // and section names play no part in identifying the source outfit.
        for (ids, who, name) in [
            (BELLE, "Belle", "Summer Skies"),
            (WISE, "Wise", "Peaceful Waves"),
        ] {
            let cfg = mesh(ids);
            let r = requirement(&cfg).unwrap();
            assert_eq!(
                r,
                Requirement {
                    character: who,
                    name,
                    kind: Kind::Proxy
                }
            );
            assert!(r.guidance().contains("press T"));
            assert!(r.guidance().contains(name));
            let indirect = cfg
                .replace("vb2 = ResourceCustom", "run = CommandListSkin")
                .replace("ib = ResourceIB", "run = CommandListPart");
            assert_eq!(requirement(&indirect.to_ascii_uppercase()), Some(r));
        }
    }

    #[test]
    fn same_listing_can_require_two_different_hats() {
        for (ids, name) in [
            (
                ["daaeb996", "905623cb", "d5cde562", "66168338"],
                "Leisurely Summer",
            ),
            (
                ["f69dd681", "8f6fe904", "e6ae85c0", "e8b9596c"],
                "Shroomy Wealth",
            ),
        ] {
            let r = requirement(&mesh(ids)).unwrap();
            assert_eq!(
                r,
                Requirement {
                    character: "Wise",
                    name,
                    kind: Kind::Hat
                }
            );
            assert!(r.guidance().contains("Soaring Crane"));
            assert!(r.guidance().contains(name));
        }
    }

    #[test]
    fn default_shared_incomplete_and_mixed_profiles_do_not_guess() {
        let summer = mesh(BELLE);
        let base = mesh(["3ee01622", "40a897ab", "c2b4ce3a", "bea2b94e"]);
        let shared = mesh(["68e4f572", "774071dd", "d5ca0411", "ef9c0510"]);
        let ambiguous = mesh(["b011756a", "2047c603", "a78033b2", "c128a12b"]);
        for cfg in [
            base.clone(),
            shared.clone(),
            ambiguous,
            summer.replace("hash = 051d5424", "; hash = 051d5424"),
            summer.replace("ib = ResourceIB", "ib = null"),
            summer.replace("TextureOverride", "ShaderOverride"),
            summer.replace("91cdde70", "40a897ab"),
            summer.replace("vb2 = ResourceCustom", ";vb2 = ResourceCustom"),
            format!("{base}{summer}"),
            format!("{summer}{}", mesh(WISE)),
        ] {
            assert!(requirement(&cfg).is_none(), "{cfg}");
        }
        let (first, last) = summer.split_once("[TextureOverrideA]").unwrap();
        let configs = vec![
            (PathBuf::from("a.ini"), first.as_bytes().to_vec()),
            (
                PathBuf::from("b.ini"),
                format!("[TextureOverrideA]{last}").into_bytes(),
            ),
        ];
        assert_eq!(for_configs(&configs), None);
        let mut d = Detector::default();
        d.inspect(summer.as_bytes());
        d.inspect(base.as_bytes());
        assert_eq!(d.required(), None);
        // A shared hair override should not hide a proven outfit requirement.
        assert_eq!(requirement(&(shared + &mesh(WISE))), named("WiseSummer"));
    }

    #[test]
    fn grouped_source_forms_and_legacy_hooks_are_recognized() {
        let body = mesh(["f3dedb50", "d761e076", "d509bdd4", "19e5f486"]);
        assert_eq!(requirement(&body), named("BelleSunlight"));
        let multi = mesh(["efb73505", "eef611ff", "f77bfd08", "593e5239"])
            + &mesh(["2561c92a", "5525e233", "3edcfcdb", "a495e35c"])
            + &mesh(["f01b4f96", "0cd61bf8", "0a2f8d89", "c03835f3"]);
        let r = requirement(&multi).unwrap();
        assert_eq!(
            (r.character, r.name, r.kind),
            ("Sunbringer", "Moonlit Promenade", Kind::Agent)
        );
    }

    #[test]
    fn compact_badges_for_all_known_variants() {
        let names = INDEX
            .values()
            .flatten()
            .filter_map(|(_, r)| *r)
            .map(|r| {
                assert!(r.badge().chars().count() <= 25, "{}", r.badge());
                assert!(r.guidance().contains(r.name));
                r.name
            })
            .collect::<HashSet<_>>();
        assert!(names.len() >= 28);
    }
}
