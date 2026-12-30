//! Per-user application updates. Separate from GameBanana mod updates.
mod gamebanana;
use super::*;
const GB_TOOL: Option<&str> = option_env!("MODSTATION_GB_TOOL_ID");
const CHANNEL: &str = if GB_TOOL.is_some() { "GameBanana" } else { "GitHub" };
use anyhow::{Context as _, Result, bail, ensure};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{io::Read, path::PathBuf};
const VERSION: &str = env!("CARGO_PKG_VERSION");
fn version_label() -> String {
    VERSION.strip_suffix("-beta.1").map_or_else(|| format!("v{VERSION}"),|v|format!("Beta {v}"))
}
const REPO: &str = "js664/mod-station-zzz";
const SETUP: &str = "ModStation-Setup.exe";
const LIMIT: u64 = 128 * 1024 * 1024;
#[derive(Deserialize)]
struct Release {
    tag_name: String,
    body: Option<String>,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    id: u64,
    size: u64,
    digest: Option<String>,
}
#[derive(Clone)]
struct Offer {
    version: Version,
    notes: String,
    id: u64,
    size: u64,
    sha: String,
    zipped: bool,
}
#[derive(Default)]
pub(super) struct Updater {
    pub open: bool,
    busy: bool,
    message: String,
    offer: Option<Offer>,
    staged: Option<PathBuf>,
}
fn parse(bytes: &[u8]) -> Result<Option<Offer>> {
    let releases: Vec<Release> = serde_json::from_slice(bytes)?;
    let installed = Version::parse(VERSION)?;
    let latest = releases
        .into_iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let tag = r.tag_name.strip_prefix('v').unwrap_or(&r.tag_name);
            let v = Version::parse(tag).ok()?;
            eligible(&installed, &v, r.prerelease).then_some((v, r))
        })
        .max_by_key(|(v, _)| v.clone());
    let Some((version, r)) = latest else {
        bail!("No compatible release has been published yet.")
    };
    if version <= installed {
        return Ok(None);
    }
    let asset = r
        .assets
        .into_iter()
        .find(|a| a.name == SETUP)
        .context("The latest release has no ModStation-Setup.exe.")?;
    let sha = asset
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .context("Missing GitHub SHA-256 digest.")?;
    ensure!(
        (1..=LIMIT).contains(&asset.size)
            && sha.len() == 64
            && sha.bytes().all(|c| c.is_ascii_hexdigit())
            && asset.id != 0,
        "Invalid installer metadata."
    );
    Ok(Some(Offer {
        version,
        notes: r
            .body
            .unwrap_or_default()
            .trim()
            .chars()
            .take(12000)
            .collect(),
        id: asset.id,
        size: asset.size,
        sha: sha.to_ascii_lowercase(),
        zipped: false,
    }))
}
// A stable client never opts into prereleases. Beta clients also see stable releases.
fn eligible(current:&Version, next:&Version, prerelease:bool) -> bool {
    next.build.is_empty() && if next.pre.is_empty() {
        !prerelease
    } else {
        current.pre.as_str().starts_with("beta.") && next.pre.as_str().starts_with("beta.")
    }
}
fn fetch(id: Option<u64>) -> Result<Vec<u8>> {
    let path = match id {
        Some(id) => format!("repos/{REPO}/releases/assets/{id}"),
        None => format!("repos/{REPO}/releases?per_page=30"),
    };
    let accept = if id.is_some() {
        "application/octet-stream"
    } else {
        "application/vnd.github+json"
    };
    let mut data = vec![];
    reqwest::blocking::Client::builder()
        .user_agent("ModStation-Update")
        .https_only(true)
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            let url = attempt.url();
            if id.is_some()
                && attempt.previous().len() <= 5
                && url.scheme() == "https"
                && url.port().is_none()
                && matches!(url.host_str(), Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com"))
            {
                attempt.follow()
            } else {
                attempt.error("Unexpected GitHub update redirect")
            }
        }))
        .timeout(Duration::from_secs(120))
        .build()?
        .get(format!("https://api.github.com/{path}"))
        .header("Accept", accept)
        .send()?
        .error_for_status()?
        .take(LIMIT + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= LIMIT, "Release too large.");
    Ok(data)
}
// Recipe releases are independent of installer versions. Only the exact
// asset on this project's stable release is eligible. Activate on restart
// so a running batch always evaluates a single revision.
fn update_recipes() -> Result<String> {
    let bytes = fetch(None)?;
    let releases: Vec<Release> = serde_json::from_slice(&bytes)?;
    let mut latest = None;
    for r in releases.into_iter().filter(|r| !r.draft && !r.prerelease) {
        for a in r.assets {
            let Some(rev) = a
                .name
                .strip_prefix("repair-recipes-v")
                .and_then(|s| s.strip_suffix(".json"))
                .and_then(|s| s.parse::<u32>().ok())
            else {
                continue;
            };
            if rev > repair::recipe_revision() && latest.as_ref().is_none_or(|(v, _)| rev > *v) {
                latest = Some((rev, a))
            }
        }
    }
    let Some((revision, asset)) = latest else {
        return Ok(format!(
            "Repair database v{} is current",
            repair::recipe_revision()
        ));
    };
    ensure!(
        asset.id != 0 && (1..=1024 * 1024).contains(&asset.size),
        "Invalid database asset"
    );
    let digest = asset
        .digest
        .as_deref()
        .and_then(|s| s.strip_prefix("sha256:"))
        .context("Missing database checksum")?;
    let data = fetch(Some(asset.id))?;
    ensure!(
        data.len() as u64 == asset.size && format!("{:x}", Sha256::digest(&data)) == digest,
        "Database verification failed"
    );
    ensure!(
        serde_json::from_slice::<serde_json::Value>(&data)?["revision"].as_u64()
            == Some(revision as u64),
        "Database revision mismatch"
    );
    let saved = repair::stage_recipes(&data)?;
    Ok(format!("Database v{saved} ready · Restart Mod Station"))
}
fn verify(offer: &Offer, data: &[u8]) -> Result<()> {
    ensure!(
        (if offer.zipped { data.len() as u64 <= LIMIT } else { data.len() as u64 == offer.size })
            && data.starts_with(b"MZ")
            && format!("{:x}", Sha256::digest(data)) == offer.sha,
        "Installer verification failed. Installation stopped."
    );
    Ok(())
}
fn verify_cached(path: &std::path::Path, offer: &Offer) -> Result<()> {
    let mut bytes = vec![];
    fs::File::open(path)
        .context("The staged installer is missing. Download it again.")?
        .take(if offer.zipped { LIMIT + 1 } else { offer.size + 1 })
        .read_to_end(&mut bytes)?;
    verify(offer, &bytes)
}
fn download(offer: &Offer) -> Result<PathBuf> {
    let dir = home().join("AppUpdates");
    fs::create_dir_all(&dir)?;
    let file = dir.join(format!("ModStation-{CHANNEL}-{}.exe", offer.version));
    if verify_cached(&file, offer).is_ok() {
        return Ok(file);
    }
    let data = if offer.zipped {
        gamebanana::download(offer)?
    } else {
        fetch(Some(offer.id))?
    };
    verify(offer, &data)?;
    atomic(&file, &data)?;
    Ok(file)
}
impl Ui {
    pub fn schedule_app_updates(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                if this
                    .update(cx, |s, cx| {
                        if !s.app_update.busy && s.app_update.staged.is_none() {
                            s.app_check(cx)
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_secs(21600))
                    .await;
            }
        })
        .detach();
    }
    pub(super) fn check_recipes(&mut self, cx: &mut Context<Self>) {
        if !self.tools.settings.repair_alpha || self.check.updating_rules {
            return;
        }
        self.check.updating_rules = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { update_recipes() })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.check.updating_rules = false;
                match result {
                    Ok(msg) => s.say(msg, false),
                    Err(e) => s.say(format!("Database check failed · {e}"), true),
                }
                cx.notify()
            });
        })
        .detach()
    }
    fn app_check(&mut self, cx: &mut Context<Self>) {
        if self.app_update.busy || self.app_update.staged.is_some() {
            return;
        }
        self.app_update.busy = true;
        self.app_update.message = format!("Checking {CHANNEL} releases…");
        // Keep the last known offer visible during refresh and on transient network failures.
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match GB_TOOL {
                        Some(value) => gamebanana::check(value),
                        None => fetch(None).map(|bytes| parse(&bytes)),
                    }
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                let u = &mut s.app_update;
                u.busy = false;
                match result {
                    Ok(Ok(Some(o))) => {
                        u.message = format!("Version {} is available.", o.version);
                        u.offer = Some(o);
                        // The user may have changed the toggle while the check was in flight.
                        if s.tools.settings.app_auto {
                            s.app_download(cx)
                        }
                    }
                    Ok(Ok(None)) => {
                        u.offer = None;
                        u.message = "You’re up to date.".into();
                    }
                    Ok(Err(e)) => {
                        // The channel responded but no longer advertises a usable release.
                        u.offer = None;
                        u.message = e.to_string();
                    }
                    Err(e) => u.message = e.to_string(),
                }
                cx.notify()
            });
        })
        .detach()
    }
    fn app_download(&mut self, cx: &mut Context<Self>) {
        if self.app_update.busy {
            return;
        }
        let Some(o) = self.app_update.offer.clone() else {
            return;
        };
        self.app_update.message = format!(
            "Downloading and verifying v{} · {}",
            o.version,
            size_label(o.size)
        );
        self.app_update.busy = true;
        cx.notify();
        let version = o.version.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { download(&o) })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.app_update.busy = false;
                match result {
                    Ok(path) => {
                        s.app_update.staged = Some(path);
                        s.app_update.message = format!("Version {} verified and ready.", version);
                    }
                    Err(e) => s.app_update.message = e.to_string(),
                }
                cx.notify()
            });
        })
        .detach()
    }
    pub fn start_installer(&mut self, restart: bool) -> Result<()> {
        ensure!(
            self.active.is_none()
                && !self.imports.busy()
                && self.waiting.is_empty()
                && !self.check.busy
                && !self.storage.deleting
                && self.tools.bulk.stop.is_none(),
            "Finish downloads and file operations first."
        );
        let u = &mut self.app_update;
        // If the file vanished or changed, expose Download again instead of
        // keeping a broken Restart & install action until the next launch.
        let path = u.staged.take().context("No installer")?;
        verify_cached(&path, u.offer.as_ref().context("No release")?)?;
        let mut cmd = Command::new(path);
        cmd.args([
            "/VERYSILENT",
            "/SUPPRESSMSGBOXES",
            "/NORESTART",
            "/NOCLOSEAPPLICATIONS",
            "/MSUPDATE=1",
        ]);
        if restart {
            cmd.arg("/MSRELAUNCH=1");
        }
        cmd.spawn()?;
        Ok(())
    }
    pub fn auto_install_on_exit(&mut self) {
        if self.tools.settings.app_auto && self.app_update.staged.is_some() {
            let _ = self.start_installer(false);
        }
    }
    pub fn app_button(&self, cx: &mut Context<Self>) -> Div {
        let badge = self.app_update.offer.is_some();
        let hint=if badge{"Update available · Open app updates"}else{"Check for app updates"};
        row().h(px(43.)).flex_none().px_3().gap_1().border_t_1().border_color(rgb(0x323234))
            .child(self.wardrobe_button(cx))
            .child(row().id("app-panel").size(px(30.)).rounded_full().justify_center().cursor_pointer()
                .bg(rgb(if badge{0xffda18}else{SIDE})).text_color(rgb(if badge{DARK}else{DIM}))
                .hover(|v|v.bg(rgb(PANEL)).text_color(rgb(accent())))
                .child(icon(if badge{"\u{e7ba}"}else{"\u{e895}"}))
                .tooltip(move|_,cx|cx.new(|_|polish::Tip(hint)).into())
                .on_click(cx.listener(|s,_,_,cx|{s.app_update.open=true;cx.notify()})))
            .child(row().id("settings").size(px(30.)).rounded_full().justify_center().cursor_pointer()
                .text_color(rgb(WHITE)).hover(|v|v.bg(rgb(PANEL)).text_color(rgb(accent())))
                .child(icon("\u{e713}"))
                .tooltip(|_,cx|cx.new(|_|polish::Tip("Settings")).into())
                .on_click(cx.listener(|s,_,_,cx|{s.prefs=true;cx.notify()})))
    }
    pub fn app_overlay(&self, cx: &mut Context<Self>) -> Div {
        let u = &self.app_update;
        let auto = self.tools.settings.app_auto;
        let ready = u.staged.is_some();
        let offer = u.offer.is_some();
        let msg = if u.message.is_empty() {
            if GB_TOOL.is_some() { "Check GameBanana for a new version of Mod Station." } else { "Check GitHub for a new version of Mod Station." }
        } else {
            &u.message
        };
        let gold = 0xffdc28;
        let notes = u.offer.as_ref().map(|o| o.notes.as_str()).unwrap_or("");
        let heading = u
            .offer
            .as_ref()
            .map(|o| format!("What’s new in v{}", o.version))
            .unwrap_or_else(|| format!("What’s new in {}",version_label()));
        let changes = if !offer {
            "•  First-run ZZMI checks and built-in ZIP, 7z and RAR support.\n•  Downloads switch away from slow cache servers and keep completed ranges when another stalls.\n•  Follow a creator to see their ZZZ uploads in date order.\n•  Track Rising mods by downloads, views, likes and comments.\n•  Use Browse for the full catalog and search."
        } else if notes.is_empty() {
            "No release notes were provided."
        } else {
            notes
        };
        preferences::modal().child(
            preferences::panel(520.)
                .on_mouse_down_out(cx.listener(|s, e: &MouseDownEvent, _, cx| {
                    if e.button == MouseButton::Left {
                        cx.stop_propagation();
                        s.app_update.open = false;
                        cx.notify();
                    }
                }))
                .child(
                    row()
                        .gap_2()
                        .child(svg().path("logo").size(px(32.)).text_color(rgb(gold)))
                        .child(text("Mod Station", 23., WHITE).flex_1())
                        .child(
                            text(format!("{CHANNEL} · {}",version_label()), 13., gold)
                                .font_weight(FontWeight::BOLD),
                        )
                        .child(
                            btn("close-update")
                                .size(px(32.))
                                .px_0()
                                .child(icon("\u{e711}"))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.app_update.open = false;
                                    cx.notify()
                                })),
                        ),
                )
                .child(
                    col()
                        .rounded(px(12.))
                        .p_3()
                        .gap_2()
                        .bg(rgb(DARK))
                        .child(
                            div()
                                .id("update-status")
                                .max_h(px(55.))
                                .overflow_y_scroll()
                                .text_color(rgb(if ready { accent() } else { gold }))
                                .text_size(px(15.))
                                .font_weight(FontWeight::BOLD)
                                .child(msg.to_owned()),
                        )
                        .child(div().h(px(1.)).bg(rgb(LINE)))
                        .child(text(heading, 16., WHITE))
                        .child(
                            div()
                                .id("release-notes")
                                .max_h(px(142.))
                                .overflow_y_scroll()
                                .text_size(px(14.))
                                .line_height(px(22.))
                                .text_color(rgb(DIM))
                                .child(changes.to_owned()),
                        ),
                )
                .child(text(
                    if auto {
                        "Verified updates install on exit when Mod Station is idle."
                    } else {
                        "Automatic installation is off. You can still check for updates."
                    },
                    13.,
                    DIM,
                ))
                .child(
                    row()
                        .gap_2()
                        .child(
                            btn("auto-app")
                                .px_2()
                                .text_size(px(13.))
                                .child("Auto-update")
                                .child(self.motion.track(usize::MAX - 3, auto))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.tools.settings.app_auto = !s.tools.settings.app_auto;
                                    s.motion.flip(usize::MAX - 3, s.tools.settings.app_auto);
                                    s.save_tools();
                                    if s.tools.settings.app_auto && s.app_update.staged.is_none() {
                                        s.app_check(cx)
                                    }
                                    cx.notify()
                                })),
                        )
                        .child(div().flex_1())
                        .when(offer && !ready && !u.busy, |d| {
                            d.child(
                                btn("recheck-app")
                                    .child("Check again")
                                    .on_click(cx.listener(|s, _, _, cx| s.app_check(cx))),
                            )
                        })
                        .child(
                            control("app-check", Face::Yellow)
                                .child(if u.busy {
                                    "Please wait…"
                                } else if ready {
                                    "Restart & install"
                                } else if offer {
                                    "Download"
                                } else {
                                    "Check now"
                                })
                                .when(u.busy, |d| d.opacity(0.5))
                                .when(!u.busy, |d| {
                                    d.on_click(cx.listener(|s, _, _, cx| {
                                        if s.app_update.staged.is_some() {
                                            match s.start_installer(true) {
                                                Ok(()) => cx.quit(),
                                                Err(e) => s.app_update.message = e.to_string(),
                                            }
                                        } else if s.app_update.offer.is_some() {
                                            s.app_download(cx)
                                        } else {
                                            s.app_check(cx)
                                        }
                                        cx.notify()
                                    }))
                                }),
                        ),
                ),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::{Digest, Sha256, parse, verify};
    #[test]
    fn beta_channel_is_opt_in() {
        let version = |s| semver::Version::parse(s).unwrap();
        let beta = version("1.0.0-beta.1");
        let stable = version("1.0.0");
        assert!(super::eligible(&beta,&stable,false));
        assert!(super::eligible(&beta,&version("1.0.0-beta.2"),true));
        assert!(!super::eligible(&stable,&version("1.1.0-beta.1"),true));
        assert!(!super::eligible(&beta,&version("1.1.0-alpha.1"),true));
        assert!(!super::eligible(&stable,&version("1.1.0"),true));
    }
    #[test]
    fn only_verified_new_stable_installers() {
        let data = b"MZtest";
        let hash = format!("{:x}", Sha256::digest(data));
        let feed=serde_json::json!([{"tag_name":"v99.1.0","body":" Patch notes ","draft":false,"prerelease":false,"assets":[{"id":42,"name":"ModStation-Setup.exe","size":data.len(),"digest":format!("sha256:{hash}")}]}]).to_string();
        let offer = parse(feed.as_bytes()).unwrap().unwrap();
        assert_eq!(offer.notes, "Patch notes");
        assert!(verify(&offer, data).is_ok());
        assert!(verify(&offer, b"MZfail").is_err());
        assert!(
            parse(feed.replace("v99.1.0", "v0.0.1").as_bytes())
                .unwrap()
                .is_none()
        );
        assert!(parse(feed.replace("false", "true").as_bytes()).is_err());
        assert!(parse(feed.replace("sha256", "none").as_bytes()).is_err());
        assert!(parse(feed.replace("v99", "vv99").as_bytes()).is_err());
        let cache = tempfile::tempdir().unwrap();
        let path = cache.path().join("setup.exe");
        assert!(super::verify_cached(&path, &offer).is_err());
        std::fs::write(&path, data).unwrap();
        assert!(super::verify_cached(&path, &offer).is_ok());
        std::fs::write(&path, b"MZtest-extra").unwrap();
        assert!(super::verify_cached(&path, &offer).is_err());
    }
}
