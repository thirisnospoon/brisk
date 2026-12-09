use super::Env;
use std::path::PathBuf;

/// `%USERPROFILE%\Litebrisk IDE`, or the folder named in `%LOCALAPPDATA%\Litebrisk IDE\location`
/// when the user moved it.
pub fn config_dir(env: Env) -> Option<PathBuf> {
    if let Some(moved) = super::non_empty(env, "LOCALAPPDATA").and_then(|l| super::pointed(&l.join(super::NAME).join("location"))) {
        return Some(moved);
    }
    home(env).map(|h| h.join(super::NAME))
}

/// Where Brisk, the old name, kept its settings: `%APPDATA%\Brisk`.
pub fn old_config_dir(env: Env) -> Option<PathBuf> {
    roaming_app_data(env).map(|a| a.join("Brisk"))
}

/// The per-user cache folder: `%LOCALAPPDATA%\Litebrisk IDE`.
pub fn cache_dir(env: Env) -> Option<PathBuf> {
    super::non_empty(env, "LOCALAPPDATA").map(|l| l.join(super::NAME))
}

pub fn roaming_app_data(env: Env) -> Option<PathBuf> {
    env("APPDATA").map(PathBuf::from)
}

pub fn home(env: Env) -> Option<PathBuf> {
    super::non_empty(env, "USERPROFILE")
}

pub fn roots() -> Vec<PathBuf> {
    // SAFETY: no arguments; returns a bit mask of the drive letters.
    drive_roots(unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() })
}

/// `C:\` and the like for the set bits of a `GetLogicalDrives` mask (bit 0 is `A:`).
pub fn drive_roots(mask: u32) -> Vec<PathBuf> {
    (0..26u8).filter(|i| mask & (1 << i) != 0).map(|i| PathBuf::from(format!("{}:\\", (b'A' + i) as char))).collect()
}

/// Desktop, Documents and Downloads where the shell keeps them (OneDrive can move them).
pub fn known_user_folders() -> Vec<PathBuf> {
    use windows_sys::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, SHGetKnownFolderPath};
    let mut v = Vec::new();
    for id in [FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads] {
        let mut p: windows_sys::core::PWSTR = std::ptr::null_mut();
        // SAFETY: a valid GUID and out pointer; the returned string is freed with CoTaskMemFree.
        let hr = unsafe { SHGetKnownFolderPath(&id, 0, std::ptr::null_mut(), &mut p) };
        if hr >= 0 && !p.is_null() {
            // SAFETY: `p` is a NUL-terminated wide string owned by us until freed.
            let len = (0..).take_while(|&i| unsafe { *p.add(i) } != 0).count();
            let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) });
            v.push(PathBuf::from(s));
        }
        // SAFETY: frees what SHGetKnownFolderPath allocated (null is allowed).
        unsafe { windows_sys::Win32::System::Com::CoTaskMemFree(p as *const _) };
    }
    v
}
