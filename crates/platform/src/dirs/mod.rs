//! Where Litebrisk IDE keeps its own files, and the per-user folders other tools use.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod sys;

/// The product's name in folder names on Windows and macOS.
pub const NAME: &str = "Litebrisk IDE";
/// The product's name in folder names on Linux, where they are lowercase without spaces.
pub const DIR_NAME: &str = "litebrisk-ide";

/// Replaces the settings folder when set: what smokes and tests use to keep away from the
/// user's own settings.
pub const CONFIG_DIR_VAR: &str = "LITEBRISK_IDE_CONFIG_DIR";

/// The settings folder (or [`CONFIG_DIR_VAR`] when set): the portable `data` folder if there is one, else
/// `%USERPROFILE%\Litebrisk IDE` (or where `%LOCALAPPDATA%\Litebrisk IDE\location` points),
/// `~/Library/Application Support/Litebrisk IDE` or `$XDG_CONFIG_HOME/litebrisk-ide`
/// (`~/.config/litebrisk-ide`).
pub fn config_dir() -> PathBuf {
    config_dir_from(portable(), &|k| std::env::var_os(k))
}

/// The settings folder of an installed (not portable) copy, whatever this exe is.
pub fn user_config_dir() -> PathBuf {
    config_dir_from(None, &|k| std::env::var_os(k))
}

/// Where Brisk, the old name, kept its settings (`%APPDATA%\Brisk`): copied over once by
/// [`migrate_old_config`] and deleted with the new ones by the uninstaller.
pub fn old_user_config_dir() -> Option<PathBuf> {
    sys::old_config_dir(&|k| std::env::var_os(k))
}

/// The per-user cache folder (indexes, copies of remote libraries): `%LOCALAPPDATA%\Litebrisk IDE`
/// or `~/.cache/litebrisk-ide`. `None` when the system names no such folder.
pub fn cache_dir() -> Option<PathBuf> {
    sys::cache_dir(&|k| std::env::var_os(k))
}

/// The file that says a folder is the settings folder, so an uninstall may delete it.
pub const SETTINGS_MARKER: &str = ".litebrisk-ide-settings";
/// The same marker as Brisk, the old name, wrote it.
pub const OLD_SETTINGS_MARKER: &str = ".brisk-settings";

/// Writes [`SETTINGS_MARKER`] into the settings folder when it is not there.
pub fn mark_config_dir() {
    let dir = config_dir();
    let marker = dir.join(SETTINGS_MARKER);
    if !marker.exists() && std::fs::create_dir_all(&dir).is_ok() {
        let _ = std::fs::write(marker, "Litebrisk IDE's settings folder: deleted with Litebrisk IDE when its uninstaller is told to delete settings.\n");
    }
}

/// Settings of Brisk, the old name, move over once: when the settings folder does not exist
/// yet and the old one does, the old folder is copied into it (and kept, so an older copy
/// still installed keeps working). A portable install keeps its `data` folder as it is.
/// Returns how many files were copied.
pub fn migrate_old_config() -> std::io::Result<usize> {
    if portable().is_some() {
        return Ok(0);
    }
    let env = |k: &str| std::env::var_os(k);
    match sys::old_config_dir(&env) {
        Some(old) => copy_once(&old, &config_dir_from(None, &env)),
        None => Ok(0),
    }
}

/// Copies the folder `old` to `new` when `new` does not exist yet (and `old` does): the
/// move of a folder named after Brisk, the old name, that keeps the old one for an older
/// copy still in use. Returns how many files were copied.
pub fn copy_once(old: &Path, new: &Path) -> std::io::Result<usize> {
    if new.exists() || !old.is_dir() {
        return Ok(0);
    }
    // Copied next to the new folder first and renamed into place, so a start that is cut off
    // halfway copies again instead of leaving half the settings.
    let mut part = new.as_os_str().to_os_string();
    part.push(".copying");
    let part = PathBuf::from(part);
    let _ = std::fs::remove_dir_all(&part);
    let n = copy_tree(old, &part)?;
    let _ = std::fs::remove_file(part.join(OLD_SETTINGS_MARKER));
    std::fs::rename(&part, new)?;
    Ok(n)
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<usize> {
    std::fs::create_dir_all(to)?;
    let mut n = 0;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let ty = e.file_type()?;
        let dst = to.join(e.file_name());
        if ty.is_dir() {
            n += copy_tree(&e.path(), &dst)?;
        } else if ty.is_file() {
            std::fs::copy(e.path(), &dst)?;
            n += 1;
        }
    }
    Ok(n)
}

/// The folder named by a pointer file (its first line), when that file exists and names one.
fn pointed(file: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(file).ok()?;
    let line = text.lines().next()?.trim();
    (!line.is_empty()).then(|| PathBuf::from(line))
}

/// The settings folder of a portable install: `<exe dir>/data` when a file named `portable`
/// sits next to the executable.
pub fn portable() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    portable_in(exe.parent()?, |p| p.is_file())
}

/// The per-user roaming application data folder (`%APPDATA%`), where Windows tools such as
/// PyCharm and Poetry keep theirs. `None` on other systems.
pub fn roaming_app_data() -> Option<PathBuf> {
    sys::roaming_app_data(&|k| std::env::var_os(k))
}

/// The user's home folder: `%USERPROFILE%` on Windows, `$HOME` elsewhere.
pub fn home() -> Option<PathBuf> {
    sys::home(&|k| std::env::var_os(k))
}

/// The per-user folders that hold everything else, as places nobody works in directly:
/// Desktop, Documents and Downloads (under the home folder, and where the shell keeps them).
pub fn user_folders() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = home().map(|h| ["Desktop", "Documents", "Downloads"].iter().map(|n| h.join(n)).collect()).unwrap_or_default();
    for p in sys::known_user_folders() {
        if !v.contains(&p) {
            v.push(p);
        }
    }
    v
}

/// Where a path can start: the drive letters on Windows (`C:\`, `D:\`, …), `/` elsewhere.
/// Asks no drive anything, so a dead network drive does not hang it.
pub fn roots() -> Vec<PathBuf> {
    sys::roots()
}

/// The value of `var`, unless it is unset or empty.
fn non_empty(env: Env, var: &str) -> Option<PathBuf> {
    env(var).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn portable_in(exe_dir: &Path, is_file: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    is_file(&exe_dir.join("portable")).then(|| exe_dir.join("data"))
}

type Env<'a> = &'a dyn Fn(&str) -> Option<OsString>;

fn config_dir_from(portable: Option<PathBuf>, env: Env) -> PathBuf {
    if let Some(d) = non_empty(env, CONFIG_DIR_VAR) {
        return d;
    }
    if let Some(p) = portable {
        return p;
    }
    if let Some(d) = sys::config_dir(env) {
        return d;
    }
    if let Some(x) = env("XDG_CONFIG_HOME") {
        return PathBuf::from(x).join(DIR_NAME);
    }
    if let Some(h) = env("HOME").or_else(|| env("USERPROFILE")) {
        return PathBuf::from(h).join(".config").join(DIR_NAME);
    }
    std::env::temp_dir().join(DIR_NAME)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(vars: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        move |k| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| OsString::from(v))
    }

    #[test]
    fn portable_only_with_the_marker_file() {
        let exe_dir = Path::new("litebrisk-install");
        assert_eq!(portable_in(exe_dir, |p| p == exe_dir.join("portable")), Some(exe_dir.join("data")));
        assert_eq!(portable_in(exe_dir, |_| false), None);
    }

    #[test]
    fn portable_wins_over_the_user_folder() {
        let data = Path::new("litebrisk-install").join("data");
        let e = env(&[("APPDATA", "roaming"), ("XDG_CONFIG_HOME", "xdg"), ("HOME", "home")]);
        assert_eq!(config_dir_from(Some(data.clone()), &e), data);
    }

    #[cfg(windows)]
    #[test]
    fn installed_uses_the_home_folder() {
        let e = env(&[("APPDATA", r"C:\Users\u\AppData\Roaming"), ("USERPROFILE", r"C:\Users\u"), ("XDG_CONFIG_HOME", "xdg"), ("HOME", "home")]);
        assert_eq!(config_dir_from(None, &e).as_os_str(), r"C:\Users\u\Litebrisk IDE");
        assert_eq!(sys::old_config_dir(&e), Some(PathBuf::from(r"C:\Users\u\AppData\Roaming\Brisk")));
        assert_eq!(sys::roaming_app_data(&e), Some(PathBuf::from(r"C:\Users\u\AppData\Roaming")));
    }

    #[cfg(windows)]
    #[test]
    fn a_pointer_file_moves_the_settings_folder() {
        let local = std::env::temp_dir().join(format!("litebrisk-pointer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&local);
        std::fs::create_dir_all(local.join(NAME)).unwrap();
        std::fs::write(local.join(NAME).join("location"), "D:\\Settings\\Litebrisk\r\n").unwrap();
        let l = local.clone().into_os_string();
        let e = move |k: &str| match k {
            "LOCALAPPDATA" => Some(l.clone()),
            "USERPROFILE" => Some(OsString::from(r"C:\Users\u")),
            _ => None,
        };
        assert_eq!(config_dir_from(None, &e), PathBuf::from(r"D:\Settings\Litebrisk"));
        std::fs::remove_dir_all(&local).unwrap();
    }

    #[test]
    fn old_settings_are_copied_once() {
        let d = std::env::temp_dir().join(format!("litebrisk-migrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let (old, new) = (d.join("Brisk"), d.join("Litebrisk IDE"));
        std::fs::create_dir_all(old.join("history/ab")).unwrap();
        std::fs::write(old.join("settings.json"), "{}").unwrap();
        std::fs::write(old.join("history/ab/1"), "x").unwrap();
        std::fs::write(old.join(OLD_SETTINGS_MARKER), "").unwrap();
        assert_eq!(copy_once(&old, &new).unwrap(), 3);
        assert_eq!(std::fs::read_to_string(new.join("history/ab/1")).unwrap(), "x");
        assert!(!new.join(OLD_SETTINGS_MARKER).exists(), "the old uninstaller's marker stays behind");
        assert!(old.join("settings.json").is_file(), "the old folder is kept");
        // Once the new folder exists, nothing is copied again.
        std::fs::write(old.join("settings.json"), "{\"theme\": \"light\"}").unwrap();
        assert_eq!(copy_once(&old, &new).unwrap(), 0);
        assert_eq!(std::fs::read_to_string(new.join("settings.json")).unwrap(), "{}");
        assert_eq!(copy_once(&d.join("none"), &d.join("other")).unwrap(), 0);
        assert!(!d.join("other").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(not(windows))]
    #[test]
    fn installed_uses_the_user_config_folder() {
        let home = env(&[("APPDATA", "roaming"), ("HOME", "/home/u")]);
        let expected = if cfg!(target_os = "macos") {
            Path::new("/home/u").join("Library").join("Application Support").join(NAME)
        } else {
            Path::new("/home/u").join(".config").join(DIR_NAME)
        };
        assert_eq!(config_dir_from(None, &home), expected);
        assert_eq!(sys::roaming_app_data(&home), None);
    }

    #[test]
    fn fallbacks_without_the_system_folder() {
        assert_eq!(config_dir_from(None, &env(&[("XDG_CONFIG_HOME", "xdg")])), Path::new("xdg").join(DIR_NAME));
        assert_eq!(config_dir_from(None, &env(&[])), std::env::temp_dir().join(DIR_NAME));
    }

    #[test]
    fn home_from_the_environment() {
        let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        assert_eq!(sys::home(&env(&[("USERPROFILE", "profile"), ("HOME", "home")])), Some(PathBuf::from(if cfg!(windows) { "profile" } else { "home" })));
        let empty: &'static [(&'static str, &'static str)] = if cfg!(windows) { &[("USERPROFILE", "")] } else { &[("HOME", "")] };
        assert_eq!(sys::home(&env(empty)), None, "an empty {var} is no home");
        assert_eq!(sys::home(&env(&[])), None);
    }

    #[test]
    fn roots_are_absolute() {
        let roots = roots();
        assert!(!roots.is_empty());
        assert!(roots.iter().all(|r| r.is_absolute()), "{roots:?}");
    }

    #[cfg(windows)]
    #[test]
    fn drive_letters_from_the_mask() {
        assert_eq!(sys::drive_roots(0b101), vec![PathBuf::from(r"A:\"), PathBuf::from(r"C:\")]);
        assert_eq!(sys::drive_roots(1 << 25), vec![PathBuf::from(r"Z:\")]);
        assert!(sys::drive_roots(0).is_empty());
    }
}
