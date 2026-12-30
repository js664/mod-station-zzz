//! Pinned base releases for add-ons that intentionally omit a parent outfit.
//! Never resolve a URL, executable or script from an author's readme. Each
//! approved pair requires exact installation metadata, local data signatures,
//! a known parent INI and matching declarations in both packages.
use super::*;
use sha2::{Digest, Sha256};

pub(super) struct Dependency {
    addon: (u64, u64, u64, &'static str),
    local_dir: &'static str,
    signatures: &'static [(&'static str, &'static str)],
    base: (u64, u64, u64, &'static str),
    base_dir: &'static str,
    ini: &'static str,
    ini_sha256: &'static str,
    checksum: &'static str,
}

// Lucy Schoolgirl with Helmet v3.1 explicitly names the original v1.3
// GameBanana listing 542524 and its v12 ZIP in FAQ.txt. The base helmet
// uses just four vertices. It must NEVER replace the custom 1,656-row one.
const TABLE: &[Dependency] = &[
    // The MegaToggle v6 controller ships with textures but omits all 11
    // mesh variants. The six-look download on the same page is incomplete.
    Dependency {
        addon: (569655, 1899683, 1795344771, "zybh-megatoggle-v6.zip"),
        local_dir: "ZhuYuan",
        signatures: &[
            (
                "ZhuYuanMenu.hlsl",
                "78fff28c2a6eb1ebed2e20bbdce93ae5ababafbef85f749d9f648c0420f2297c",
            ),
            (
                "ZhuYuanRecolor.hlsl",
                "e83647f0cd297e9da8c02fe9953cbe8d3bfc60c2e268758e756592958c1019cb",
            ),
        ],
        base: (
            538625,
            1290815,
            1727739326,
            "zhu_yuan_-_bottom_heavy_nsfw_.zip",
        ),
        base_dir: "ZhuYuan-BottomHeavy(NSFW)",
        ini: "merged.ini",
        ini_sha256: "dd970a448d05f9b44d01bb7623921fc00066df3f62362e1d9121d256aeb92eaf",
        checksum: "f6481219c409d76f8febad73e88882ae",
    },
    // The SFW Clothing Break package is INI-only. Its paired archive has
    // different geometry from the other download on the same listing.
    Dependency {
        addon: (
            586745,
            1416081,
            1743927177,
            "qinyi_bottom_heavy_clothing_break_sfw.zip",
        ),
        local_dir: "",
        signatures: &[(
            "QinyiBH.ini",
            "0b25ebe998e107a4a14db63cf0e0963362ef2a38686719edbc94446c35039d14",
        )],
        base: (580703, 1415009, 1743807059, "qingyi_-_bottom_heavy.zip"),
        base_dir: "Qinyi-BottomHeavy",
        ini: "QinyiBH.ini",
        ini_sha256: "349997d6c392715ab9d1f8e4bfb7d0fa2896d9d92ceca8c4ae788d3cbb460ca3",
        checksum: "ae2dfc5f8bf9c013d5a1a909778878cf",
    },
    Dependency {
        addon: (
            556661,
            1355577,
            1735918473,
            "lucy_schoolgirl_with_helmet_-_addon_v310.7z",
        ),
        local_dir: "Lucy Schoolgirl with Helmet - addon v3.1",
        signatures: &[
            (
                "FAQ.txt",
                "fc4606c900139394bcfa186557203c198ee5e2e2de3e5436d10d33d04483e85c",
            ),
            (
                "LucyHelmetA.ib",
                "da8fbf8ce1ab65c3b465a3e2a81faefa60a4bc8d4ac0b5e757b3a0a775cea716",
            ),
            (
                "LucyHelmetBlend.buf",
                "95c638f6fc7cfad14176eeee0cfa65451409835a84e96ae205edb8c384f1db2b",
            ),
            (
                "LucyHelmetPosition.buf",
                "84706f556035cce751be7fe5f949c92e5d28c6b9fa4b4feab6e9be3d3e45a4e6",
            ),
            (
                "LucyHelmetTexcoord.buf",
                "0b2cba2c1e909702732bd7346f545cd5cdf4b836ca4411d57b0de2b233daef2e",
            ),
        ],
        base: (
            542524,
            1318142,
            1731098305,
            "lucy_-_schoolgirl_cosplay_-_leotorrez_v12.zip",
        ),
        base_dir: "Lucy - Schoolgirl Cosplay - LeoTorreZ",
        ini: "Lucy.ini",
        ini_sha256: "471ab691dce1d8b524fce2c2c21a08d4e818e55fe2d831d4a70462db39ea2e32",
        checksum: "e3be81d9baa3269c4e4c09cf960a9d17",
    },
    // The author's README names Tales of Ying & Yang as the base for the
    // black/white toggle. Keep all eight override textures, even if the
    // original also contains an asset of the same name.
    Dependency {
        addon: (
            600014,
            1456850,
            1749682928,
            "yixuan_-_b_w_override_files.7z",
        ),
        local_dir: "Yixuan - B&W override files",
        signatures: &[
            (
                "README.txt",
                "da8e261843d8e3d71afd9e1f247f54e2b565f41a7dd90d148538b58afd0c36a8",
            ),
            (
                "YixuanSkinBodyADiffuseBlack.dds",
                "e060742549e2502ad36f1b517ae10f493ceeee43af3c4409be5ddf73129e5315",
            ),
            (
                "YixuanSkinBodyADiffuseWhite.dds",
                "11f4cf583ba6b6bb6f4a8e9844545368f622df03976d4779c3e8d18977cdd583",
            ),
            (
                "YixuanSkinBodyAMaterialMapBlack.dds",
                "07401814c9201007e2515852cde3d0b673785041a8f5baa7dbbc090274e83673",
            ),
            (
                "YixuanSkinBodyAMaterialMapWhite.dds",
                "ce79ed68f3a503fad50cd2f24423f7d66a8c5cec049fcbc1becf3ec880cbdbb3",
            ),
            (
                "YixuanSkinBodyBDiffuseBlack.dds",
                "2c7c14ed88fad26b7b6dba9b19ff4a90e4f39080439f827a759a41bbe631493c",
            ),
            (
                "YixuanSkinBodyBDiffuseWhite.dds",
                "6815ec53ef4657126276e21c13b34c79558d4c82ac1ac63f9d4b9e7ebe149a30",
            ),
            (
                "YixuanSkinBodyBLightMap.dds",
                "cd0838db13b47c33860adec2a720b7d643fc6496d57c9872a2b801bc4be10030",
            ),
            (
                "YixuanSkinBodyBMaterialMap.dds",
                "5274eb8cd783fb651e63ebd5faa063be2260bbf0a6c3cf4ed39cc9bf24751024",
            ),
        ],
        base: (599015, 1453779, 1749258034, "tales_of_ying_and_yang.zip"),
        base_dir: "Yunkui Tales",
        ini: "YixuanSkin.ini",
        ini_sha256: "2860e9d1e3a04b5912e71a95f5c4693dd99bd10d86944d30d971a1f5ae4fff83",
        checksum: "4dfb9f1365911cd137601dfbd12c2619",
    },
];

fn matches(path: &Path, expected: &str) -> bool {
    regular(path).is_ok_and(|f| f.is_file() && f.len() <= MAX_INI)
        && fs::read(path).is_ok_and(|bytes| format!("{:x}", Sha256::digest(&bytes)) == expected)
}

impl Dependency {
    pub(super) fn nested_release(page: u64, file: &FileChoice) -> Option<&'static Self> {
        TABLE.iter().find(|row| {
            row.nested() && (page, file.id, file.added, file.name.as_str()) == row.addon
        })
    }
    fn nested(&self) -> bool {
        self.addon.1 == 1899683
    }

    pub(super) fn detect(root: &Path, id: &Release) -> Option<&'static Self> {
        TABLE.iter().find(|row| {
            (id.listing, id.file, id.added, id.name.as_str()) == row.addon && row.verified(root)
        })
    }
    fn verified(&self, root: &Path) -> bool {
        let dir = root.join(self.local_dir);
        regular(&dir).is_ok_and(|f| f.is_dir())
            && regular(&dir.join(self.ini)).is_ok_and(|f| f.is_file() && f.len() <= MAX_INI)
            && self
                .signatures
                .iter()
                .all(|&(key, sha)| matches(&dir.join(key), sha))
    }
    pub(super) fn release(&self) -> Release {
        let (listing, file, added, name) = self.base;
        Release {
            listing,
            file,
            name: name.into(),
            added,
        }
    }
    pub(super) fn validate(&self, file: &FileChoice) -> Result<()> {
        ensure!(
            file.checksum.eq_ignore_ascii_case(self.checksum),
            "The required base release changed"
        );
        Ok(())
    }
    pub(super) fn gather(
        &self,
        root: &Path,
        unpacked: &Path,
        paths: &Targets,
        token: &Transfer,
    ) -> Result<Vec<(PathBuf, Vec<u8>)>> {
        let local = root.join(self.local_dir);
        let source = unpacked.join(self.base_dir);
        ensure!(
            self.verified(root)
                && regular(&source)?.is_dir()
                && source.canonicalize()? == source
                && matches(&source.join(self.ini), self.ini_sha256),
            "The add-on or its original base folder changed"
        );
        let mut subset = Targets::new();
        for path in paths.values() {
            let Ok(rel) = path.strip_prefix(&local) else {
                continue;
            };
            if !valid_relative(rel)
                || (!self.nested() && rel.components().count() != 1)
                || self
                    .signatures
                    .iter()
                    .any(|(name, _)| name.eq_ignore_ascii_case(&key(rel)))
            {
                continue;
            }
            subset.insert(key(rel), path.clone());
        }
        let files = super::gather(&local, &source, &subset, token)?;
        ensure!(
            files.len() == subset.len(),
            "The base mod does not match all required add-on files"
        );
        Ok(files)
    }
}
