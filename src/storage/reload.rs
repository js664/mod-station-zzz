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
    current_game().map(|g| g.started)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Game {
    pid: u32,
    started: u64,
}

fn current_game() -> Option<Game> {
    let unknown = Some(Game { pid: 0, started: 0 });
    // SAFETY: initialized Win32 structs and output buffers live through each call.
    // Open only a limited-information process handle to read the creation time.
    unsafe {
        let snap = CreateToolhelp32Snapshot(2, 0);
        if snap == -1 {
            return unknown;
        }
        let mut entry: ProcessEntry = std::mem::zeroed();
        entry.size = size_of::<ProcessEntry>() as u32;
        let mut ok = Process32FirstW(snap, &mut entry);
        let mut game = None;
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
                game = if game.is_some() {
                    unknown
                } else {
                    Some(Game {
                        pid: entry.pid,
                        started: created,
                    })
                };
            }
            ok = Process32NextW(snap, &mut entry);
        }
        let complete = std::io::Error::last_os_error().raw_os_error() == Some(18); // ERROR_NO_MORE_FILES
        CloseHandle(snap);
        if complete { game } else { unknown }
    }
}
pub(super) fn needs_confirmation(start: Option<u64>, changed: Option<u64>) -> bool {
    start.is_some_and(|start| changed.is_none_or(|t| t >= start))
}

// Never infer a completed reload from a keypress or from d3dx_user.ini's
// timestamp. Only the newly loaded configuration can execute this Present
// block. The random namespace makes prior saves unusable as acknowledgments.
struct Probe {
    _file: tempfile::TempPath,
    settings: std::path::PathBuf,
    key: String,
}

// XXMI reads [System] after recursive includes. F10 saves the previous
// configuration before loading the new Present block. Ask for the next dirty
// save promptly, without modifying d3dx.ini. The normal interval returns on
// the next ordinary reload. Respect faster intervals and explicit opt-outs.
fn receipt_interval(config: &str) -> &'static str {
    let mut system = false;
    for line in config.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.starts_with('[') {
            system = line.eq_ignore_ascii_case("[System]");
        } else if system
            && let Some((key, value)) = line.split_once('=')
            && key
                .trim()
                .eq_ignore_ascii_case("settings_auto_save_interval")
            && !matches!(value.trim().parse::<i32>(), Ok(3..))
        {
            return "";
        }
    }
    "[System]\r\nsettings_auto_save_interval = 2\r\n"
}

impl Probe {
    fn install(root: &Path, config: &str) -> std::io::Result<Self> {
        use std::io::Write;
        let mut file = tempfile::Builder::new()
            .prefix("ModStationReload")
            .rand_bytes(18)
            .tempfile_in(root)?;
        let name = file
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_ascii_lowercase();
        let path = file.path().with_extension("ini");
        let interval = receipt_interval(config);
        write!(
            file,
            "; Temporary Mod Station reload receipt\r\nnamespace = {name}\r\n\
             {interval}[Constants]\r\nglobal persist $seen = 0\r\nglobal $frames = 0\r\n\
             [Present]\r\nif $frames < 3\r\n    $frames = $frames + 1\r\n\
             else if $seen == 0\r\n    $seen = 1\r\nendif\r\n"
        )?;
        file.as_file().sync_all()?;
        file.into_temp_path().persist_noclobber(&path)?;
        Ok(Self {
            _file: tempfile::TempPath::try_from_path(path)?,
            settings: root.parent().unwrap().join("d3dx_user.ini"),
            key: format!("$\\{name}\\seen"),
        })
    }

    fn acknowledged(&self) -> bool {
        let Ok(data) = std::fs::read_to_string(&self.settings) else {
            return false;
        };
        data.lines().any(|line| {
            line.split_once('=').is_some_and(|(key, value)| {
                key.trim().eq_ignore_ascii_case(&self.key) && value.trim().parse::<f32>() == Ok(1.)
            })
        })
    }
}

fn standard_binding(config: &str) -> bool {
    let mut keys = config.lines().filter_map(|line| {
        let (key, value) = line.trim().split_once('=')?;
        key.trim()
            .eq_ignore_ascii_case("reload_config")
            .then_some(value)
    });
    let Some(value) = keys.next() else {
        return false;
    };
    keys.next().is_none()
        && value
            .split_ascii_whitespace()
            .map(str::to_ascii_lowercase)
            .eq(["no_modifiers", "vk_f10"])
}

// Win64 INPUT is a DWORD followed by an 8-byte aligned 32-byte union.
// Only use an ordinary keyboard event, never focus another window or
// retry a blocked request with elevated rights.
#[repr(C)]
#[derive(Default)]
struct KeyboardInput {
    kind: u32,
    _alignment: u32,
    vk: u16,
    scan: u16,
    flags: u32,
    _rest: [u64; 3],
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetForegroundWindow() -> isize;
    fn GetWindowThreadProcessId(window: isize, pid: *mut u32) -> u32;
    fn GetAsyncKeyState(key: i32) -> i16;
    fn SendInput(n: u32, inputs: *const KeyboardInput, size: i32) -> u32;
}

fn foreground_game(pid: u32) -> bool {
    let mut foreground = 0;
    // SAFETY: the PID out pointer is valid and no window handle is retained.
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), &mut foreground);
        pid != 0 && pid == foreground
    }
}

fn focused_without_modifiers(pid: u32) -> bool {
    // SAFETY: Only inspect the modifier and reload keys while ZZZ is active.
    foreground_game(pid)
        && unsafe {
            [0x10, 0x11, 0x12, 0x5b, 0x5c, 0x79]
                .into_iter()
                .all(|key| GetAsyncKeyState(key) >= 0)
        }
}

fn request_reload(pid: u32) -> bool {
    if !focused_without_modifiers(pid) {
        return false;
    }
    let mut key = KeyboardInput {
        kind: 1,
        vk: 0x79,
        scan: 0x44,
        ..Default::default()
    };
    let size = size_of::<KeyboardInput>() as i32;
    // SAFETY: one initialized x64 INPUT. Pair a successful down with up
    // even if focus changes while ZZMI is polling the key.
    unsafe {
        if SendInput(1, &key, size) != 1 {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        key.flags = 2;
        SendInput(1, &key, size) == 1
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Progress {
    Switch,
    Saving,
    Manual,
    Exit,
    Ready,
}

pub(super) struct Wait {
    game: Option<Game>,
    probe: Option<Probe>,
    automatic: bool,
    focused: bool,
    sent: Option<std::time::Instant>,
}

impl Wait {
    pub(super) fn new(root: &Path) -> Self {
        let game = current_game();
        let config = root
            .parent()
            .and_then(|p| std::fs::read_to_string(p.join("d3dx.ini")).ok())
            .unwrap_or_default();
        let probe = game
            .filter(|g| g.pid != 0)
            .and_then(|_| Probe::install(root, &config).ok());
        let automatic =
            !cfg!(test) && crate::library::override_path().is_none() && standard_binding(&config);
        Self {
            game,
            probe,
            automatic,
            focused: false,
            sent: None,
        }
    }

    pub(super) fn listening(&self) -> bool {
        self.automatic && self.probe.is_some()
    }

    // A user may tap F10 during the focus delay. Do not follow it with
    // another automatic press. Only the receipt can confirm completion.
    pub(super) fn manual_press(&mut self) -> bool {
        if self.automatic && self.game.is_some_and(|g| foreground_game(g.pid))
            // SAFETY: Read the current state of the configured reload key only.
            && unsafe { GetAsyncKeyState(0x79) } < 0
        {
            self.automatic = false;
            self.sent = Some(std::time::Instant::now());
            return true;
        }
        false
    }

    pub(super) fn poll(&mut self) -> Progress {
        self.check(current_game())
    }

    fn check(&mut self, current: Option<Game>) -> Progress {
        let Some(game) = current else {
            return Progress::Ready;
        };
        if current != self.game || game.pid == 0 {
            self.probe = None;
            self.automatic = false;
        }
        let Some(probe) = self.probe.as_ref() else {
            return Progress::Exit;
        };
        if probe.acknowledged() {
            return Progress::Ready;
        }
        if let Some(sent) = self.sent {
            return if sent.elapsed().as_secs() > 75 {
                Progress::Manual
            } else {
                Progress::Saving
            };
        }
        if !self.automatic {
            return Progress::Manual;
        }
        // Give the user time to release Alt when switching from Mod Station.
        let was_focused = self.focused;
        self.focused = focused_without_modifiers(game.pid);
        if !was_focused || !self.focused {
            return Progress::Switch;
        }
        self.automatic = false;
        if request_reload(game.pid) {
            self.sent = Some(std::time::Instant::now());
            Progress::Saving
        } else {
            Progress::Manual
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Game, Probe, Progress, Wait, standard_binding};
    #[test]
    fn only_a_fresh_post_reload_receipt_or_game_exit_releases_the_files() -> std::io::Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path().join("Mods");
        std::fs::create_dir(&root)?;
        let game = Some(Game {
            pid: 42,
            started: 20,
        });
        let probe = Probe::install(&root, "")?;
        let file = probe.settings.clone();
        let key = probe.key.clone();
        let helper = probe._file.to_path_buf();
        let ini = std::fs::read_to_string(&helper)?;
        assert!(ini.contains("[Present]") && ini.contains("global persist $seen = 0"));
        assert!(ini.contains("[System]\r\nsettings_auto_save_interval = 2\r\n[Constants]"));
        let mut w = Wait {
            game,
            probe: Some(probe),
            automatic: false,
            focused: false,
            sent: None,
        };
        for data in [
            "",
            "other=1",
            "$\\other\\seen = 1",
            &format!("{key}=0"),
            &format!(";{key}=1"),
        ] {
            std::fs::write(&file, data)?;
            assert_eq!(w.check(game), Progress::Manual);
        }
        std::fs::write(
            &file,
            format!("[Constants]\r\n{} = 1.000000\r\n", key.to_uppercase()),
        )?;
        assert_eq!(w.check(game), Progress::Ready);
        drop(w);
        assert!(!helper.exists());
        let next = Probe::install(&root, "")?;
        assert!(!next.acknowledged());
        let mut w = Wait {
            game,
            probe: Some(next),
            automatic: false,
            focused: false,
            sent: None,
        };
        assert_eq!(w.check(Some(Game { pid: 0, started: 0 })), Progress::Exit);
        assert_eq!(w.check(game), Progress::Exit);
        assert_eq!(w.check(None), Progress::Ready);
        Ok(())
    }

    #[test]
    fn receipt_preserves_custom_faster_saves_and_opt_out() {
        for seconds in [-1, 0, 1, 2] {
            let config = format!("[system]\r\nSettings_Auto_Save_Interval = {seconds}\r\n");
            assert!(super::receipt_interval(&config).is_empty());
        }
        let default = "[System]\nsettings_auto_save_interval = 60\n";
        assert!(super::receipt_interval(default).contains("interval = 2"));
        assert_eq!(
            super::receipt_interval(""),
            super::receipt_interval(default)
        );
    }

    #[test]
    fn custom_reload_keys_are_never_sent() {
        let normal = "reload_config = no_modifiers VK_F10";
        assert!(standard_binding(normal));
        assert!(!standard_binding("reload_config = ctrl alt VK_F10"));
        assert!(!standard_binding(";reload_config = no_modifiers VK_F10"));
        assert!(!standard_binding(&format!("{normal}\n{normal}")));
        assert_eq!(std::mem::size_of::<super::KeyboardInput>(), 40);
    }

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
