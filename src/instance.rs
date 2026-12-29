//! One main window per profile. A second Start Menu click restores the
//! original window, including its current transfer and position in the store.
use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::ptr::null;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(attributes: *const (), owner: i32, name: *const u16) -> isize;
    fn GetLastError() -> u32;
    fn CloseHandle(handle: isize) -> i32;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn SetPropW(window: isize, name: *const u16, value: isize) -> i32;
    fn GetPropW(window: isize, name: *const u16) -> isize;
    fn FindWindowExW(parent: isize, after: isize, class: *const u16, title: *const u16) -> isize;
    fn IsIconic(window: isize) -> i32;
    fn IsWindowVisible(window: isize) -> i32;
    fn ShowWindowAsync(window: isize, mode: i32) -> i32;
    fn SetForegroundWindow(window: isize) -> i32;
}

pub(super) struct Instance {
    handle: isize,
    marker: Vec<u16>,
}
impl Drop for Instance {
    fn drop(&mut self) {
        if self.handle != 0 {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

fn name(home: &Path) -> Vec<u16> {
    let path = home.to_string_lossy().replace('/', "\\").to_lowercase();
    let digest = Sha256::digest(path.as_bytes());
    format!("Local\\ModStation.Main.{digest:x}\0")
        .encode_utf16()
        .collect()
}

fn restore(marker: &[u16]) -> bool {
    // Match a tagged main window only. A title alone would also match
    // unrelated windows, development builds and other user profiles.
    unsafe {
        let mut hwnd = 0;
        loop {
            hwnd = FindWindowExW(0, hwnd, null(), null());
            if hwnd == 0 {
                return false;
            }
            if GetPropW(hwnd, marker.as_ptr()) == 1 {
                if IsIconic(hwnd) != 0 || IsWindowVisible(hwnd) == 0 {
                    ShowWindowAsync(hwnd, 9);
                }
                SetForegroundWindow(hwnd);
                return true;
            }
        }
    }
}

impl Instance {
    pub(super) fn acquire(home: &Path) -> Option<Self> {
        const ERROR_ALREADY_EXISTS: u32 = 183;
        let marker = name(home);
        for _ in 0..120 {
            let (handle, status) = unsafe {
                let handle = CreateMutexW(null(), 0, marker.as_ptr());
                (handle, GetLastError())
            };
            let guard = Self {
                handle,
                marker: marker.clone(),
            };
            if handle == 0 || status != ERROR_ALREADY_EXISTS {
                return Some(guard);
            }
            drop(guard);
            if restore(&marker) {
                return None;
            }
            // The first window may still be opening, or the previous owner
            // may be shutting down after saving a partial transfer.
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        None
    }

    pub(super) fn tag(&self, window: &Window) {
        if let Ok(handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(win) = handle.as_raw()
        {
            unsafe {
                SetPropW(win.hwnd.get(), self.marker.as_ptr(), 1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_profiles_can_run_independently() {
        assert_eq!(name(Path::new("C:/QA/App")), name(Path::new(r"c:\qa\app")));
        assert_ne!(name(Path::new("C:/QA/App")), name(Path::new("C:/QA/App2")));
    }
}
