//! Windows Explorer -> the existing ZZMI extractor. Stage outside Mods and publish disabled.
use super::*;
use anyhow::{Context as _, Result, ensure};
use std::path::{Path, PathBuf};
#[derive(Default)]
pub(super) struct State {
    review: Option<Review>,
    busy: Option<store::Transfer>,
}
struct Review {
    agent: String,
    files: Vec<PathBuf>,
    issues: Vec<String>,
    complete: usize,
    texture_base: Option<String>,
    texture_files: Vec<PathBuf>,
    options: Vec<(String, String)>,
}
impl State {
    pub(super) fn open(&self) -> bool {
        self.review.is_some()
    }
    pub(super) fn busy(&self) -> bool {
        self.busy.is_some()
    }
}
fn validate(path: &Path) -> Result<String> {
    ensure!(
        path.is_absolute() && path.is_file(),
        "Drop an archive from Explorer"
    );
    ensure!(
        matches!(
            path.extension()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str(),
            "zip" | "7z" | "rar"
        ),
        "Choose ZIP, 7z or RAR files"
    );
    let len = path.metadata()?.len();
    ensure!(
        (1..=2_000_000_000).contains(&len),
        "Empty file or larger than 2 GB"
    );
    let mut name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .context("Invalid archive name")?
        .trim()
        .to_owned();
    if name.to_ascii_lowercase().starts_with("disabled") {
        name = name[8..].trim_start_matches([' ', '-', '_']).to_owned();
    }
    ensure!(
        queue::safe_component(&name)
            && !name.to_ascii_lowercase().starts_with("disabled")
            && name.encode_utf16().count() < 220,
        "Rename the archive before importing"
    );
    Ok(name)
}
#[cfg(test)]
fn install(base: &Path, agent: &str, path: &Path, token: &store::Transfer) -> Result<PathBuf> {
    install_with_base(base, agent, path, token, None)
}
fn install_with_base(
    base: &Path,
    agent: &str,
    path: &Path,
    token: &store::Transfer,
    texture_base: Option<&str>,
) -> Result<PathBuf> {
    let name = validate(path)?;
    ensure!(
        queue::safe_component(agent) && base.is_dir(),
        "Invalid character library"
    );
    let dest = base.join(agent);
    ensure!(
        !dest.try_exists()? || collection::real(&dest),
        "Invalid character folder"
    );
    let stage = tempfile::Builder::new()
        .prefix("modstation-import-")
        .tempdir_in(base.parent().context("No staging area")?)?;
    let payload = stage.path().join("content");
    fs::create_dir(&payload)?;
    let pack = store::unpack(
        path,
        &payload,
        path.extension().unwrap().eq_ignore_ascii_case("zip"),
        token,
    )?;
    let payload = if let Some(pack) = pack {
        let variant = stage.path().join("variant");
        pack.build(&dest, texture_base, &variant, token)?;
        variant
    } else {
        ensure!(texture_base.is_none(), "Archive changed since review");
        payload
    };
    token.check()?;
    fs::create_dir_all(&dest)?;
    ensure!(collection::real(&dest), "Invalid character folder");
    let final_path = dest.join(format!("DISABLED_{name}"));
    let key = collection::key(&final_path);
    for f in fs::read_dir(&dest)? {
        ensure!(
            collection::key(&f?.path()) != key,
            "Already installed. Rename to keep a second copy."
        );
    }
    token.check()?;
    fs::rename(&payload, &final_path)?;
    Ok(final_path)
}
impl Ui {
    pub(super) fn review_drop(
        &mut self,
        idx: Option<usize>,
        paths: &[PathBuf],
        cx: &mut Context<Self>,
    ) {
        if self.dropped.open()
            || self.preset_locked()
            || self.prefs
            || self.preset_edit.is_some()
            || self.controls.settings
            || self.wardrobe.open()
            || self.cover_editor.is_some()
            || self.tools.power.is_some()
            || self.delete_popup_open()
            || self.imports.open
            || self.app_update.open
            || self.alerts.open
            || self.folders.dialog.is_some()
            || self.preset_bar.is_open()
            || self.downloads.closing
        {
            return;
        }
        if idx.is_none() && !self.clean_library() && self.expanded.is_none() {
            self.preset_notice(
                "Drop the archive on a character in the sidebar".into(),
                true,
                cx,
            );
            return;
        }
        let Some(a) = self.agents.get(idx.unwrap_or(self.selected)) else {
            return;
        };
        let agent = if a.id == other::ID {
            "Others".to_owned()
        } else {
            a.name.clone()
        };
        let result = (|| -> Result<()> {
            ensure!(
                !paths.is_empty() && paths.len() <= 25,
                "Choose 1 to 25 archives"
            );
            for path in paths {
                validate(path)?;
            }
            Ok(())
        })();
        if let Err(e) = result {
            self.preset_notice(e.to_string(), true, cx);
            return;
        }
        self.portrait.hide();
        self.tools.menu = None;
        self.controls.cancel();
        self.field = Field::None;
        self.capture = None;
        self.dropped.review = Some(Review {
            agent,
            files: paths.to_vec(),
            issues: vec![],
            complete: 0,
            texture_base: None,
            texture_files: vec![],
            options: vec![],
        });
        cx.notify()
    }
    pub(super) fn cancel_drop(&mut self) {
        if let Some(token) = &self.dropped.busy {
            token.cancel();
        } else {
            self.dropped.review = None
        }
    }
    fn begin_drop(&mut self, cx: &mut Context<Self>) {
        if self.dropped.busy() || self.preset_locked() {
            return;
        }
        let Some(v) = &mut self.dropped.review else {
            return;
        };
        if v.complete != 0 {
            return;
        }
        let agent = v.agent.clone();
        let paths = v.files.clone();
        let texture_base = v.texture_base.clone();
        let token = store::Transfer::default();
        self.dropped.busy = Some(token.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut ok = 0;
            for path in paths {
                if token.cancelled() {
                    break;
                }
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                let t = token.clone();
                let a = agent.clone();
                let file = path.clone();
                let key = texture_base.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move { install_with_base(&root(), &a, &file, &t, key.as_deref()) })
                    .await;
                if result.is_ok() {
                    ok += 1
                }
                if this
                    .update(cx, |s, cx| {
                        if let Some(v) = &mut s.dropped.review {
                            v.complete += 1;
                            if let Err(e) = result {
                                if e.to_string().starts_with(store::textures::NEEDS_BASE) {
                                    v.texture_files.push(path);
                                    if v.options.is_empty() {
                                        v.options = store::textures::bases(&root().join(&v.agent));
                                    }
                                }
                                v.issues.push(format!("{name} · {e}"))
                            }
                        }
                        cx.notify()
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |s, cx| {
                s.dropped.busy = None;
                if ok > 0 {
                    s.refresh();
                    s.tools.scanned = false;
                }
                if token.cancelled()
                    || s.dropped
                        .review
                        .as_ref()
                        .is_some_and(|v| v.issues.is_empty())
                {
                    s.dropped.review = None;
                    let mut message = format!("{agent} · {ok} installed disabled");
                    let warning = token.warning();
                    if !warning.is_empty() {
                        message.push_str(&format!(" · {warning}"));
                    }
                    s.preset_notice(message, false, cx);
                    s.chime(true)
                }
                cx.notify()
            });
        })
        .detach()
    }
    pub(super) fn drop_view(&self, cx: &mut Context<Self>) -> Div {
        let r = self.dropped.review.as_ref().unwrap();
        let busy = self.dropped.busy();
        let mut files = col().id("drop-files").min_h_0().overflow_y_scroll().gap_1();
        for path in &r.files {
            files = files.child(
                text(
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string(),
                    13.,
                    WHITE,
                )
                .flex_none()
                .truncate(),
            )
        }
        for issue in &r.issues {
            files = files.child(text(issue.clone(), 13., 0xff9365).flex_none())
        }
        if !busy && !r.texture_files.is_empty() {
            files = files.child(text(
                "Choose the required base to make separate disabled copies.",
                13.,
                WHITE,
            ));
            if r.options.is_empty() {
                files = files.child(text(
                    "Install the base outfit first, then drop the texture packs again.",
                    13.,
                    DIM,
                ));
            }
            for (i, (key, label)) in r.options.iter().enumerate() {
                let key = key.clone();
                files = files.child(
                    btn(("drop-base", i))
                        .flex_none()
                        .child(text(label.clone(), 13., WHITE).truncate())
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if let Some(v) = &mut s.dropped.review {
                                v.files = std::mem::take(&mut v.texture_files);
                                v.texture_base = Some(key.clone());
                                v.issues.clear();
                                v.complete = 0;
                                s.begin_drop(cx);
                            }
                        })),
                );
            }
        }
        preferences::modal().child(
            preferences::panel(530.)
                .max_h(px(self.tools.height - 42.))
                .child(
                    row()
                        .gap_2()
                        .flex_none()
                        .child(skin::slashes(accent()))
                        .child(text(format!("Install · {}", r.agent), 20., WHITE).truncate()),
                )
                .child(
                    text(
                        "Installed disabled. Your original archives stay in place.",
                        13.,
                        DIM,
                    )
                    .flex_none(),
                )
                .child(files)
                .child(
                    row()
                        .flex_none()
                        .gap_2()
                        .child(
                            text(
                                if busy {
                                    format!("Extracting · {} / {}", r.complete + 1, r.files.len())
                                } else if r.complete > 0 {
                                    format!("{} installed", r.complete - r.issues.len())
                                } else {
                                    format!("{} selected", r.files.len())
                                },
                                13.,
                                accent(),
                            )
                            .flex_1(),
                        )
                        .child(
                            btn("cancel-local")
                                .child(if busy {
                                    "Stop"
                                } else if r.complete > 0 {
                                    "Done"
                                } else {
                                    "Cancel"
                                })
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.cancel_drop();
                                    cx.notify()
                                })),
                        )
                        .when(!busy && r.complete == 0, |d| {
                            d.child(
                                primary("install-local")
                                    .child("Install")
                                    .on_click(cx.listener(|s, _, _, cx| s.begin_drop(cx))),
                            )
                        }),
                ),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::{fs, install, store};
    use std::io::Write;
    #[test]
    fn archive_drop_never_overwrites_or_enables() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("Mods");
        fs::create_dir(&root)?;
        let make = |name: &str, file: &str| -> anyhow::Result<_> {
            let path = dir.path().join(name);
            let mut zip = zip::ZipWriter::new(fs::File::create(&path)?);
            zip.start_file(file, zip::write::SimpleFileOptions::default())?;
            zip.write_all(b"[KeyBody]\nkey = x")?;
            zip.finish()?;
            Ok(path)
        };
        let a = make("Test.ZIP", "nested/Body.ini")?;
        let t = store::Transfer::default();
        let p = install(&root, "Belle", &a, &t)?;
        assert!(p.ends_with("DISABLED_Test") && p.join("nested/Body.ini").is_file() && a.is_file());
        assert!(install(&root, "Belle", &a, &t).is_err());
        assert!(install(&root, "Belle", &make("Bad.zip", "../bad.ini")?, &t).is_err());
        assert!(install(&root, "Belle", &make("Script.zip", "script.exe")?, &t).is_err());
        assert_eq!(fs::read_dir(root.join("Belle"))?.count(), 1);
        Ok(())
    }
}
