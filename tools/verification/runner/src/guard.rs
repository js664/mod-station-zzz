//! Accept local, regular fixture files only. No path is taken from game settings.
use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::OsStr,
    fs::{self, File, Metadata, OpenOptions},
    path::{Component, Path, PathBuf},
};

pub fn name(raw: &OsStr) -> Result<&str> {
    let v = raw.to_str().context("Non-UTF-8 name")?;
    let stem = v.split('.').next().unwrap().trim_end().to_ascii_uppercase();
    ensure!(
        !v.is_empty()
            && !v.ends_with([' ', '.'])
            && !v
                .chars()
                .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c))
            && !matches!(
                stem.as_str(),
                "NUL" | "CON" | "AUX" | "PRN" | "CONIN$" | "CONOUT$"
            )
            && !["COM", "LPT"]
                .iter()
                .any(|p| stem
                    .strip_prefix(p)
                    .is_some_and(|s| s.chars().count() == 1 && "0123456789¹²³".contains(s))),
        "Unsafe file or directory name {v:?}"
    );
    Ok(v)
}

fn app_directory(part: &str) -> bool {
    matches!(
        part.to_ascii_lowercase().as_str(),
        "xxmi"
            | "xxmi launcher"
            | "zzmi"
            | "zenlesszonezero"
            | "zenless zone zero"
            | "zenlesszonezero game"
            | "hoyoplay"
            | "steamapps"
            | "program files"
            | "program files (x86)"
            | "roaming"
            | "windows"
            | "repairs"
    )
}

fn plain(meta: &Metadata) -> Result<()> {
    ensure!(
        !meta.is_symlink() && (meta.is_file() || meta.is_dir()),
        "Refusing link or special file"
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT,
        };
        ensure!(
            meta.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE) == 0,
            "Refusing reparse point or offline file"
        );
    }
    Ok(())
}

#[cfg(windows)]
fn local(path: &Path) -> Result<()> {
    use std::{os::windows::ffi::OsStrExt, path::Prefix};
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        bail!("Expected a local drive")
    };
    ensure!(
        matches!(prefix.kind(), Prefix::Disk(_)),
        "Network and device roots are not fixtures"
    );
    let volume: Vec<u16> = prefix.as_os_str().encode_wide().chain([92, 0]).collect();
    // SAFETY: volume is a live, NUL-terminated drive root, e.g. D:\.
    ensure!(
        matches!(unsafe { GetDriveTypeW(volume.as_ptr()) }, 2 | 3 | 6),
        "Expected a local drive"
    );
    Ok(())
}

#[cfg(target_os = "linux")]
fn local(path: &Path) -> Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let path = CString::new(path.as_os_str().as_bytes())?;
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: path is a NUL-terminated filesystem path and info has space for statfs.
    if unsafe { libc::statfs(path.as_ptr(), info.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: statfs returned success.
    let magic = unsafe { info.assume_init() }.f_type as u32;
    // ext, btrfs, tmpfs, overlay, xfs, ZFS, FAT, NTFS and exFAT.
    ensure!(
        matches!(
            magic,
            0xef53
                | 0x9123683e
                | 0x01021994
                | 0x794c7630
                | 0x58465342
                | 0x2fc12fc1
                | 0x4d44
                | 0x5346544e
                | 0x2011bab0
        ),
        "Expected a local filesystem"
    );
    Ok(())
}

#[cfg(not(any(windows, target_os = "linux")))]
fn local(_: &Path) -> Result<()> {
    bail!("Local-volume checks are supported on Windows and Linux")
}

pub fn directory(path: &Path) -> Result<PathBuf> {
    let raw = path.to_str().context("Non-UTF-8 path")?;
    ensure!(
        !raw.is_empty()
            && !raw.starts_with("\\")
            && !raw.starts_with("//")
            && !path.components().any(|c| c == Component::ParentDir),
        "Expected a local path without parent traversal"
    );
    #[cfg(windows)]
    ensure!(
        path.is_absolute() || !raw.contains(':'),
        "Drive-relative paths are unsafe"
    );
    // Validate before Windows normalizes aliases such as a trailing dot or space.
    for component in path.components() {
        if let Component::Normal(part) = component {
            name(part)?;
        }
    }
    let absolute = std::path::absolute(path)?;
    #[cfg(windows)]
    local(&absolute)?;
    let mut current = PathBuf::new();
    for component in absolute.components() {
        current.push(component);
        if let Component::Normal(n) = component {
            let item = name(n)?;
            ensure!(
                !app_directory(item),
                "Use fixtures outside game, loader and application folders"
            );
            let meta = fs::symlink_metadata(&current)?;
            plain(&meta)?;
            ensure!(meta.is_dir(), "Expected a directory");
            #[cfg(unix)]
            local(&current)?;
            for marker in [
                "d3dx.ini",
                "ZZMI.dll",
                "ZenlessZoneZero.exe",
                "XXMI Launcher.exe",
                "ModStation.exe",
            ] {
                match fs::symlink_metadata(current.join(marker)) {
                    Ok(_) => bail!("App folder marker {marker} found"),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(e) => return Err(e.into()),
                }
            }
        }
    }
    let canonical = absolute.canonicalize()?;
    ensure!(
        canonical.parent().is_some(),
        "A volume root is not a fixture folder"
    );
    for component in canonical.components() {
        if let Component::Normal(n) = component {
            ensure!(
                !app_directory(name(n)?),
                "Resolved folder is inside an app directory"
            );
        }
    }
    Ok(canonical)
}

pub fn new_lab(source: &Path, destination: &Path) -> Result<PathBuf> {
    let leaf = name(
        destination
            .file_name()
            .context("Choose a new lab directory")?,
    )?;
    ensure!(!app_directory(leaf), "Choose a neutral lab name");
    let parent = destination.parent().context("Expected an output parent")?;
    let parent = directory(if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    })?;
    let mut ancestor = Some(parent.as_path());
    while let Some(p) = ancestor {
        ensure!(
            !same_file::is_same_file(source, p)?,
            "Lab cannot be inside the originals"
        );
        ancestor = p.parent();
    }
    let lab = parent.join(leaf);
    fs::create_dir(&lab).context("Choose an unused lab directory")?;
    Ok(lab)
}

pub fn entry(path: &Path) -> Result<Metadata> {
    let meta = fs::symlink_metadata(path)?;
    plain(&meta)?;
    #[cfg(unix)]
    local(path)?;
    Ok(meta)
}

pub fn open(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let f = options.open(path)?;
    let meta = f.metadata()?;
    plain(&meta)?;
    ensure!(meta.is_file(), "Expected a regular file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(meta.nlink() == 1, "Refusing hard-linked file");
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
        };
        let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
        // SAFETY: the File owns a valid handle and info has the required size.
        if unsafe { GetFileInformationByHandle(f.as_raw_handle(), info.as_mut_ptr()) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        // SAFETY: the call above initialized info.
        ensure!(
            unsafe { info.assume_init() }.nNumberOfLinks == 1,
            "Refusing hard-linked file"
        );
    }
    Ok(f)
}
