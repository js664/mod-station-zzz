//! Windows signals directory changes. No recursive polling of the mod files.
use super::*;
use std::os::windows::ffi::OsStrExt;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn FindFirstChangeNotificationW(path: *const u16, subtree: i32, filter: u32) -> isize;
    fn FindNextChangeNotification(handle: isize) -> i32;
    fn FindCloseChangeNotification(handle: isize) -> i32;
    fn WaitForSingleObject(handle: isize, timeout: u32) -> u32;
}

struct Watch(isize);
impl Watch {
    fn new(path: &std::path::Path) -> Option<Self> {
        let name = path
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>();
        // FILE_NOTIFY_CHANGE_FILE_NAME, DIR_NAME and LAST_WRITE.
        let handle = unsafe { FindFirstChangeNotificationW(name.as_ptr(), 1, 1 | 2 | 16) };
        (handle != -1 && handle != 0).then(|| Self(handle))
    }
    fn changed(&self) -> Option<bool> {
        // Zero timeout so the UI thread never waits for filesystem activity.
        match unsafe { WaitForSingleObject(self.0, 0) } {
            0 if unsafe { FindNextChangeNotification(self.0) } != 0 => Some(true),
            258 => Some(false),
            _ => None,
        }
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            FindCloseChangeNotification(self.0);
        }
    }
}

impl Ui {
    pub(super) fn watch_library(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut watch = Watch::new(&root());
            let mut pending = false;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(if watch.is_some() {
                        700
                    } else {
                        4000
                    }))
                    .await;
                if this.upgrade().is_none() {
                    break;
                }
                match watch.as_ref().and_then(Watch::changed) {
                    None => {
                        watch = Watch::new(&root());
                        pending = watch.is_some();
                        continue;
                    }
                    Some(true) => {
                        pending = true;
                        continue;
                    }
                    Some(false) if !pending => continue,
                    _ => (),
                }
                let Ok(done) = this.update(cx, |s, cx| {
                    if s.tools.page == Some(manager::Page::Folders)
                        && !s.shop && !s.storage.deleting && !s.delete_popup_open()
                        && s.folders.dialog.is_none() && !s.preset_locked()
                    {
                        s.refresh();
                        s.scan_folder(cx);
                        return true;
                    }
                    if s.shop
                        || s.tools.page.is_some()
                        || s.show_queue
                        || s.check.open
                        || s.storage.open
                        || s.library_flyout.is_some()
                        || s.tools.menu.is_some()
                        || s.capture.is_some()
                        || s.confirm
                        || s.preset_bar.is_open()
                        || s.preset_locked()
                        || s.picks.active
                        || s.tools.power.is_some()
                    {
                        return false;
                    }
                    s.refresh();
                    cx.notify();
                    true
                }) else {
                    break;
                };
                pending = !done;
            }
        })
        .detach()
    }
}

#[cfg(test)]
mod tests {
    use super::Watch;
    #[test]
    fn watches_nested_renames_and_rearms() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let agent = dir.path().join("Agent");
        std::fs::create_dir(&agent)?;
        let watch = Watch::new(dir.path()).unwrap();
        assert_eq!(watch.changed(), Some(false));
        let path = agent.join("Outfit");
        for i in 0..2 {
            if i == 0 {
                std::fs::create_dir(&path)?
            } else {
                std::fs::rename(&path, agent.join("DISABLED_Outfit"))?
            }
            assert!((0..40).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(10));
                watch.changed() == Some(true)
            }));
        }
        Ok(())
    }
}
