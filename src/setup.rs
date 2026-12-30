//! Resolve one library before starting any queue, repair, preset or watcher.
use super::*;
use anyhow::{Context as _, Result, ensure};
use std::path::{Path, PathBuf};

const LOCATION: &str = "mods-location.json";
const REVIEW: &str = "review-setup";
const CHANNEL: &str = "last-app-channel";

// Both editions use the same profile and instance lock. Keep rollback paths,
// partial downloads and presets in place, even for pre-rename installations.
pub(super) fn profile_home(local: &Path) -> PathBuf {
    let legacy = local.join("Switchboard");
    let current = local.join("ModStation");
    if !legacy.is_dir() {
        return current;
    }
    // A leftover Switchboard directory must not shadow a configured profile.
    // Keep the historical precedence when both profiles are established.
    if current.join(CHANNEL).is_file() && !legacy.join(CHANNEL).is_file()
        && saved(&current).is_some()
    {
        return current;
    }
    legacy
}

fn record_channel(base: &Path, gamebanana: bool) -> Result<Option<&'static str>> {
    let marker = base.join(CHANNEL);
    let previous = fs::read_to_string(&marker).unwrap_or_default();
    let channel = if gamebanana { "gamebanana" } else { "github" };
    if previous == channel {
        return Ok(None);
    }
    atomic(&marker, channel.as_bytes())?;
    Ok(match (previous.as_str(), gamebanana) {
        ("gamebanana", false) => Some("GameBanana library and settings loaded · Updates from GitHub"),
        ("github", true) => Some("GitHub library and settings loaded · Updates from GameBanana"),
        _ => None,
    })
}

// Called only after the saved ZZMI root passes validation or setup finishes.
// The marker is informational. It cannot change the compiled update source.
pub(super) fn channel_notice() -> Option<&'static str> {
    if override_path().is_some() {
        return None;
    }
    record_channel(&home(), option_env!("MODSTATION_GB_TOOL_ID").is_some()).ok().flatten()
}

fn find_extractor(app: &Path, system: Option<&Path>) -> Option<PathBuf> {
    std::iter::once(app)
        .chain(system)
        .map(|dir| dir.join("7-Zip"))
        .find(|dir| dir.join("7z.exe").is_file() && dir.join("7z.dll").is_file())
        .map(|dir| dir.join("7z.exe"))
}

pub(super) fn extractor() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let system = std::env::var_os("ProgramFiles").map(PathBuf::from);
    find_extractor(exe.parent()?, system.as_deref())
}

fn config_root(base: &Path) -> Option<PathBuf> {
    let file = base.join("XXMI Launcher Config.json");
    if fs::metadata(&file).ok()?.len() > 8 * 1024 * 1024 {
        return None;
    }
    let json = fs::read_to_string(file).ok()?;
    let config: serde_json::Value =
        serde_json::from_str(json.trim_start_matches('\u{feff}')).ok()?;
    let path = config["Importers"]["ZZMI"]["Importer"]["importer_folder"]
        .as_str()?
        .trim();
    if path.is_empty() {
        return None;
    }
    let folder = Path::new(path);
    Some(
        if folder.is_absolute() {
            folder.to_owned()
        } else {
            base.join(folder)
        }
        .join("Mods"),
    )
}
fn has_loader(dir: &Path) -> bool {
    dir.join("d3dx.ini").is_file()
        && (dir.join("Core/ZZMI").is_dir()
            || (dir
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("ZZMI"))
                && dir.join("d3d11.dll").is_file()))
}
fn is_mods(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|s| s.eq_ignore_ascii_case("Mods"))
}
fn locate(selection: &Path) -> PathBuf {
    if is_mods(selection) {
        return selection.to_owned();
    }
    if has_loader(selection) {
        return selection.join("Mods");
    }
    if let Some(path) = config_root(selection) {
        return path;
    }
    if has_loader(&selection.join("ZZMI")) {
        return selection.join("ZZMI").join("Mods");
    }
    selection.join("Mods")
}
fn detect(base: &Path, local: &Path) -> PathBuf {
    [base, local]
        .into_iter()
        .flat_map(|dir| config_root(dir).into_iter().chain([dir.join("ZZMI").join("Mods")]))
        .find(|p| p.parent().is_some_and(has_loader))
        .unwrap_or_else(|| base.join("ZZMI").join("Mods"))
}
fn probe(dir: &Path) -> Result<()> {
    fs::read_dir(dir).context("Cannot read the folder")?;
    let temp = tempfile::Builder::new()
        .prefix(".modstation-check-")
        .tempfile_in(dir)
        .context("No write access")?;
    temp.close().context("Cannot remove the write test")?;
    Ok(())
}
fn check(path: &Path, create: bool) -> Result<bool> {
    ensure!(
        path.is_absolute() && is_mods(path),
        "Select the ZZMI Mods folder"
    );
    let parent = path.parent().context("Invalid folder")?;
    ensure!(has_loader(parent), "ZZMI was not detected here");
    // Installations stage archives beside Mods before a same-volume rename.
    probe(parent).context("ZZMI folder is not writable")?;
    if !path.exists() {
        if !create {
            return Ok(false);
        }
        fs::create_dir(path).context("Cannot create the Mods folder")?;
    }
    probe(path).context("Mods folder is not writable")?;
    Ok(true)
}
fn saved(base: &Path) -> Option<PathBuf> {
    let data = fs::read(base.join(LOCATION)).ok()?;
    serde_json::from_slice::<PathBuf>(&data)
        .ok()
        .filter(|p| p.is_absolute() && is_mods(p))
}
fn pending(base: &Path) -> bool {
    ["queue.json", "pending.json"].into_iter().any(|name| {
        let path = base.join("Downloads").join(name);
        path.exists()
            && fs::read(path)
                .ok()
                .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
                .is_none_or(|v| {
                    !v["batch"].is_null() || v["jobs"].as_array().is_none_or(|a| !a.is_empty())
                })
    })
}

pub(super) struct Wizard {
    instance: Option<instance::Instance>,
    path: PathBuf,
    previous: PathBuf,
    valid: Result<bool>,
    archive: bool,
    warning: String,
}
impl Wizard {
    pub(super) fn startup() -> Option<Self> {
        // Preserve automation and explicit portable profiles.
        if override_path().is_some() {
            return None;
        }
        let base = home();
        let previous = saved(&base);
        let path = previous.clone().unwrap_or_else(|| {
            let roaming = PathBuf::from(std::env::var_os("APPDATA").unwrap()).join("XXMI Launcher");
            let local =
                PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("XXMI Launcher");
            detect(&roaming, &local)
        });
        let valid = check(&path, false);
        let archive = extractor().is_some();
        if previous.is_some() && matches!(valid, Ok(true)) && !base.join(REVIEW).exists() {
            confirm_root(path);
            return None;
        }
        Some(Self {
            instance: None,
            previous: previous.unwrap_or_else(root),
            path,
            valid,
            archive,
            warning: String::new(),
        })
    }
    pub(super) fn open(
        mut self,
        instance: instance::Instance,
        win: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        instance.tag(win);
        self.instance = Some(instance);
        cx.new(|_| self)
    }
    fn review(&mut self, cx: &mut Context<Self>) {
        self.warning.clear();
        if !self.path.parent().is_some_and(has_loader) && self.path == root() {
            let roaming = PathBuf::from(std::env::var_os("APPDATA").unwrap()).join("XXMI Launcher");
            let local =
                PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("XXMI Launcher");
            self.path = detect(&roaming, &local);
        }
        self.valid = check(&self.path, false);
        self.archive = extractor().is_some();
        cx.notify();
    }
    fn choose(&mut self, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose ZZMI or Mods".into()),
        });
        cx.spawn(async move |this, cx| {
            let selected = prompt.await;
            let _ = this.update(cx, |s, cx| match selected {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.first() {
                        s.path = locate(path);
                        s.review(cx);
                    }
                }
                Ok(Ok(None)) => (),
                _ => {
                    s.warning = "Could not open the folder picker".into();
                    cx.notify()
                }
            });
        })
        .detach()
    }
    fn save(&self) -> Result<()> {
        let base = home();
        if self.previous != self.path && pending(&base) {
            anyhow::bail!("Finish or cancel queued downloads in the original library first.")
        }
        check(&self.path, true)?;
        fs::create_dir_all(&base)?;
        atomic(&base.join(LOCATION), &serde_json::to_vec(&self.path)?)?;
        if base.join(REVIEW).exists() {
            fs::remove_file(base.join(REVIEW))?;
        }
        Ok(())
    }
    fn finish(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = self.save() {
            self.warning = e.to_string();
            cx.notify();
            return;
        }
        if let Some(instance) = self.instance.take() {
            confirm_root(self.path.clone());
            open_library(instance, win, cx, true);
        }
    }
}
fn status(title: &str, detail: &str, ready: bool) -> Div {
    let color = if ready { accent() } else { 0xffac63 };
    row()
        .gap_2()
        .child(div().size(px(8.)).rounded_full().bg(rgb(color)))
        .child(text(title.to_owned(), 14., WHITE).font_weight(FontWeight::BOLD))
        .child(div().flex_1())
        .child(text(detail.to_owned(), 14., color))
}
impl Render for Wizard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let path = self.path.display().to_string();
        let (detail, can_open) = match &self.valid {
            Ok(true) => ("Ready to use".to_owned(), true),
            Ok(false) => ("Mods folder will be created".to_owned(), true),
            Err(e) => (e.to_string(), false),
        };
        let note = if !self.warning.is_empty() {
            &self.warning
        } else if !can_open {
            "Set up ZZMI in XXMI Launcher, then choose its ZZMI or Mods folder."
        } else if !self.archive {
            "Only ZIP is available. Reinstall Mod Station to restore 7z and RAR."
        } else {
            "Existing mods stay in place. Press F10 in ZZZ after changing outfits."
        };
        row().size_full().justify_center().bg(rgb(BG)).text_color(rgb(WHITE)).font_family("Segoe UI")
        .child(preferences::panel(594.)
            .child(row().gap_3()
                .child(svg().path("logo").size(px(47.)).text_color(rgb(accent())))
                .child(col().child(text("Set up Mod Station",24.,WHITE))
                    .child(text("Zenless Zone Zero",13.,DIM))))
            .child(col().gap_2().bg(rgb(DARK)).rounded(px(13.)).p_3()
                .child(status("ZZMI library",&detail,can_open))
                .child(row().gap_2().child(text(path.clone(),13.,DIM).flex_1().min_w_0().truncate()
                    .id("setup-folder").tooltip(move|_,cx|cx.new(|_|preset_cards::CardTip(path.clone())).into()))
                    .child(action("choose-zzmi","folder",0x44cfff).child("Choose folder")
                        .on_click(cx.listener(|s,_,_,cx|s.choose(cx)))))
                .child(div().h(px(1.)).bg(rgb(LINE)))
                .child(status("Archive support",if self.archive {"ZIP, 7z and RAR"} else {"ZIP only"}, self.archive)))
            .child(div().text_size(px(14.)).text_color(rgb(if self.warning.is_empty(){DIM}else{0xffad81})).child(note.to_owned()))
            .child(row().gap_2()
                .child(btn("get-xxmi").child("Get XXMI Launcher").on_click(cx.listener(|_,_,_,cx|cx.open_url("https://github.com/SpectrumQT/XXMI-Launcher/releases/latest"))))
                .child(div().flex_1())
                .child(btn("setup-retry").child("Check again").on_click(cx.listener(|s,_,_,cx|s.review(cx))))
                .child(primary("open-library").child(if matches!(self.valid,Ok(false)){"Create and open"}else{"Open library"})
                    .when(!can_open,|b|b.opacity(0.42))
                    .when(can_open,|b| b.on_click(cx.listener(|s,_,win,cx|s.finish(win,cx)))))))
    }
}
pub(super) fn settings(cx: &mut Context<Ui>) -> Div {
    let locked = override_path().is_some();
    let review = home().join(REVIEW);
    let enabled = review.exists();
    row()
        .gap_2()
        .child(
            col()
                .min_w_0()
                .flex_1()
                .child(text("ZZMI library", 15., WHITE).font_weight(FontWeight::BOLD))
                .child(text(root().display().to_string(), 12., DIM).truncate()),
        )
        .when(locked, |d| d.child(text("Environment override", 13., DIM)))
        .when(!locked, |d| {
            d.child(
                btn("review-setup")
                    .child(if enabled {
                        "Cancel setup on restart"
                    } else {
                        "Set up on next launch"
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        let result = if enabled {
                            fs::remove_file(&review).map_err(anyhow::Error::from)
                        } else {
                            atomic(&review, b"1")
                        };
                        if let Err(e) = result {
                            s.say(e.to_string(), true)
                        }
                        cx.notify()
                    })),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::{check, detect, find_extractor, locate, pending, profile_home, record_channel, saved, LOCATION};
    use anyhow::Result;
    use std::{fs, path::Path};
    #[test]
    fn github_reuses_gamebanana_profile_once_without_copying() -> Result<()> {
        for folder in ["ModStation", "Switchboard"] {
            let t = tempfile::tempdir()?;
            let base = t.path().join(folder);
            let library = t.path().join("Custom/Mods");
            fs::create_dir_all(&library)?;
            fs::create_dir_all(base.join("Downloads"))?;
            fs::write(base.join(LOCATION), serde_json::to_vec(&library)?)?;
            fs::write(base.join("collection.json"), b"presets and settings")?;
            fs::write(base.join("Downloads/queue.json"), br#"{"jobs":[{}]}"#)?;
            assert_eq!(profile_home(t.path()), base);
            assert_eq!(record_channel(&base, true)?, None);
            fs::create_dir_all(t.path().join("Switchboard"))?;
            let imported = profile_home(t.path());
            assert_eq!(imported, base);
            assert_eq!(saved(&imported), Some(library));
            assert!(record_channel(&imported, false)?.unwrap().contains("GameBanana"));
            assert_eq!(record_channel(&imported, false)?, None);
            assert_eq!(fs::read(imported.join("collection.json"))?, b"presets and settings");
            assert!(pending(&imported));
            assert_eq!(fs::read_dir(&imported)?.count(), 4);
        }
        Ok(())
    }
    #[test]
    fn prefers_a_complete_bundled_extractor() -> Result<()> {
        let t = tempfile::tempdir()?;
        let app = t.path().join("Program");
        let system = t.path().join("System");
        for base in [&app, &system] {
            fs::create_dir_all(base.join("7-Zip"))?;
            fs::write(base.join("7-Zip/7z.exe"), b"")?;
        }
        assert!(find_extractor(&app, Some(&system)).is_none());
        fs::write(system.join("7-Zip/7z.dll"), b"")?;
        assert_eq!(
            find_extractor(&app, Some(&system)),
            Some(system.join("7-Zip/7z.exe"))
        );
        fs::write(app.join("7-Zip/7z.dll"), b"")?;
        assert_eq!(
            find_extractor(&app, Some(&system)),
            Some(app.join("7-Zip/7z.exe"))
        );
        Ok(())
    }
    #[test]
    fn custom_launcher_and_folder_selection_agree() -> Result<()> {
        let t = tempfile::tempdir()?;
        let folder = t.path().join("Other drive/Custom Loader");
        let library = folder.join("Mods");
        fs::create_dir_all(folder.join("Core/ZZMI"))?;
        fs::write(folder.join("d3dx.ini"), b"")?;
        for spec in [Path::new("Other drive/Custom Loader"), folder.as_path()] {
            fs::write(
                t.path().join("XXMI Launcher Config.json"),
                serde_json::json!({"Importers":{"ZZMI":{"Importer":{"importer_folder":spec}}}})
                    .to_string(),
            )?;
            assert_eq!(detect(t.path(), t.path()), library);
            for p in [t.path(), &folder, &library] {
                assert_eq!(locate(p), library)
            }
        }
        assert!(!check(&library, false)?);
        assert!(!library.exists());
        assert!(check(&library, true)?);
        assert!(check(&library, false)?);
        assert_eq!(fs::read_dir(&library)?.count(), 0);
        fs::write(t.path().join(LOCATION), serde_json::to_vec(&library)?)?;
        assert_eq!(saved(t.path()), Some(library));
        Ok(())
    }
    #[test]
    fn rejects_other_importers_and_ordinary_directories() -> Result<()> {
        let t = tempfile::tempdir()?;
        for file in ["d3dx.ini", "d3d11.dll"] {
            fs::write(t.path().join(file), b"")?
        }
        assert!(check(&t.path().join("Mods"), true).is_err());
        assert!(!t.path().join("Mods").exists());
        assert!(check(t.path(), false).is_err());
        Ok(())
    }
    #[test]
    fn queued_work_stays_with_its_library() -> Result<()> {
        let t = tempfile::tempdir()?;
        fs::create_dir(t.path().join("Downloads"))?;
        let queue = t.path().join("Downloads/queue.json");
        fs::write(&queue, br#"{"jobs":[],"batch":null}"#)?;
        assert!(!pending(t.path()));
        fs::write(t.path().join("Downloads/pending.json"), br#"{"jobs":[{}]}"#)?;
        assert!(pending(t.path()));
        Ok(())
    }
}
