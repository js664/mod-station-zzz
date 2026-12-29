//! A folder rename can leave the last-write timestamp untouched. NTFS ChangeTime
//! includes renames, so it also catches a disable made before an app restart.
//! d3dx_user.ini is autosaved by ZZMI. Its timestamp cannot acknowledge F10.
use std::{
    ffi::c_void,
    fs::OpenOptions,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};

#[repr(C)]
struct ProcessEntry {
    size: u32,
    usage: u32,
    pid: u32,
    heap: usize,
    module: u32,
    threads: u32,
    parent: u32,
    priority: i32,
    flags: u32,
    exe: [u16; 260],
}
#[repr(C)]
#[derive(Default)]
struct BasicInfo {
    created: i64,
    accessed: i64,
    written: i64,
    changed: i64,
    attributes: u32,
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
    fn Process32FirstW(snapshot: isize, entry: *mut ProcessEntry) -> i32;
    fn Process32NextW(snapshot: isize, entry: *mut ProcessEntry) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
    fn GetProcessTimes(
        handle: isize,
        created: *mut u64,
        exit: *mut u64,
        kernel: *mut u64,
        user: *mut u64,
    ) -> i32;
    fn CloseHandle(handle: isize) -> i32;
    fn GetFileInformationByHandleEx(
        handle: *mut c_void,
        class: u32,
        buf: *mut BasicInfo,
        len: u32,
    ) -> i32;
}
/// Compare only FILETIME values (100ns ticks). Treat unknown metadata conservatively.
pub(super) fn changed(path: &Path) -> Option<u64> {
    let dir = OpenOptions::new()
        .access_mode(0x80) // FILE_READ_ATTRIBUTES
        .custom_flags(0x02000000 | 0x00200000) // BACKUP_SEMANTICS | OPEN_REPARSE_POINT
        .open(path)
        .ok()?;
    let mut info = BasicInfo::default();
    // SAFETY: dir owns the handle and the buffer matches FILE_BASIC_INFO.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            dir.as_raw_handle(),
            0,
            &mut info,
            size_of::<BasicInfo>() as u32,
        )
    };
    (ok != 0 && info.changed > 0).then_some(info.changed as u64)
}
/// None if ZZZ is closed. Zero if we cannot establish the session start.
pub(super) fn session() -> Option<u64> {
    // SAFETY: initialized Win32 structs and output buffers live through each call.
    // Open only a limited-information process handle to read the creation time.
    unsafe {
        let snap = CreateToolhelp32Snapshot(2, 0);
        if snap == -1 {
            return Some(0);
        }
        let mut entry: ProcessEntry = std::mem::zeroed();
        entry.size = size_of::<ProcessEntry>() as u32;
        let mut ok = Process32FirstW(snap, &mut entry);
        let mut oldest = None;
        while ok != 0 {
            let end = entry
                .exe
                .iter()
                .position(|&n| n == 0)
                .unwrap_or(entry.exe.len());
            let name = String::from_utf16_lossy(&entry.exe[..end]);
            if name.eq_ignore_ascii_case("ZenlessZoneZero.exe") {
                let handle = OpenProcess(0x1000, 0, entry.pid);
                let (mut created, mut exit, mut kernel, mut user) = (0, 0, 0, 0);
                if handle != 0 {
                    if GetProcessTimes(handle, &mut created, &mut exit, &mut kernel, &mut user) == 0
                    {
                        created = 0
                    }
                    CloseHandle(handle);
                }
                oldest = Some(created.min(oldest.unwrap_or(u64::MAX)));
            }
            ok = Process32NextW(snap, &mut entry);
        }
        let complete = std::io::Error::last_os_error().raw_os_error() == Some(18); // ERROR_NO_MORE_FILES
        CloseHandle(snap);
        if complete { oldest } else { Some(0) }
    }
}
pub(super) fn needs_confirmation(start: Option<u64>, changed: Option<u64>) -> bool {
    start.is_some_and(|start| changed.is_none_or(|t| t >= start))
}
#[cfg(test)]
mod tests {
    use super::{changed, needs_confirmation};
    #[test]
    fn only_a_possible_live_change_prompts() {
        assert!(!needs_confirmation(None, None));
        assert!(!needs_confirmation(Some(200), Some(199)));
        assert!(needs_confirmation(Some(200), Some(200)));
        assert!(needs_confirmation(Some(200), None));
        assert!(needs_confirmation(Some(0), Some(50)));
    }
    #[test]
    fn folder_rename_updates_the_guard() {
        let t = tempfile::tempdir().unwrap();
        let a = t.path().join("Outfit");
        let b = t.path().join("DISABLED_Outfit");
        std::fs::create_dir(&a).unwrap();
        let before = changed(&a).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(45));
        std::fs::rename(a, &b).unwrap();
        assert!(changed(&b).unwrap() > before);
    }
}
