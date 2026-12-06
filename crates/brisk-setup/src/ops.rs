//! The work behind the screens: install, change and uninstall. Each step reports a fraction
//! and a line for the progress bar; they run on a background thread.

use brisk_platform::install::payload;
use brisk_platform::install::{self, Options};
use std::path::{Path, PathBuf};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub type Report<'a> = &'a (dyn Fn(f32, &str) + Sync);

/// Installs the zip this exe carries into `dir` (a new folder or an existing install, which
/// is updated in place) and registers it with `options`.
pub fn install(dir: &Path, options: &Options, report: Report) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let at = payload::find(&exe).ok_or("this setup has no Brisk inside it (it is the uninstaller)")?;
    report(0.04, "Preparing the folder");
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let zip = dir.join(".brisk-setup.zip");
    report(0.10, "Unpacking Brisk");
    payload::extract(&exe, at, &zip).map_err(|e| format!("cannot write {}: {e}", zip.display()))?;
    report(0.30, "Copying files");
    let res = brisk_update::install(&zip, dir);
    let _ = std::fs::remove_file(&zip);
    res?;
    brisk_update::clean_old(dir);
    report(0.80, "Adding the uninstaller");
    let un = dir.join("uninstall.exe");
    if un.exists() {
        // An older uninstaller may be the file running a modify: move it aside first.
        let old = dir.join("uninstall.exe.brisk-old");
        let _ = std::fs::remove_file(&old);
        let _ = std::fs::rename(&un, &old);
    }
    payload::copy_head(&exe, at.0, &un).map_err(|e| format!("cannot write the uninstaller: {e}"))?;
    report(0.88, "Registering with Windows");
    install::register(dir, VERSION, options)?;
    report(1.0, "Done");
    Ok(())
}

/// Applies new options to the installed Brisk (Apps & features › Modify).
pub fn modify(dir: &Path, version: &str, options: &Options, report: Report) -> Result<(), String> {
    report(0.3, "Updating the Windows integration");
    install::register(dir, version, options)?;
    report(1.0, "Done");
    Ok(())
}

/// Removes the install: what it registered, then its folder; with `settings`, the user's
/// settings, consoles and saved passwords too.
pub fn uninstall(dir: &Path, settings: bool, report: Report) -> Result<(), String> {
    report(0.1, "Removing the Windows integration");
    // A shortcut or PATH that could not be removed does not stop the uninstall: the Apps &
    // features entry is gone by now, so stopping here would leave an install nothing lists.
    let integration = install::unregister().err();
    report(0.35, "Deleting files");
    let (left, at_restart, kept) = remove_install(dir);
    if settings {
        report(0.85, "Deleting settings");
        let cfg = brisk_platform::dirs::config_dir();
        if cfg.is_dir() {
            let _ = remove_dir(&cfg);
        }
    }
    if kept > 0 {
        report(1.0, &format!("Done; {kept} item(s) in {} that Brisk did not install were kept", dir.display()));
    } else {
        report(1.0, "Done");
    }
    let mut problems: Vec<String> = integration.into_iter().collect();
    if left > 0 && at_restart {
        problems.push(format!("{left} file(s) were in use; Windows removes them at the next restart"));
    } else if left > 0 {
        problems.push(format!("{left} file(s) were in use and could not be deleted: close Brisk, then delete {}", dir.display()));
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

/// What the Brisk package and this setup put at the top of the install folder.
const TOP: &[&str] = &[
    "brisk.exe",
    "uninstall.exe",
    "README.md",
    "LICENSE-MIT",
    "LICENSE-APACHE",
    "THIRD-PARTY-NOTICES.txt",
    "portable",
    "lib",
    ".brisk-update",
    ".brisk-download",
    ".brisk-setup.zip",
];

/// What the package puts in `lib`: debugpy, ty and ruff.
fn lib_entry(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    matches!(n.as_str(), "debugpy" | "ty.exe" | "ruff.exe" | "ty.license.txt" | "ruff.license.txt")
        || (n.starts_with("debugpy-") && n.ends_with(".dist-info"))
        || n.ends_with(".brisk-old")
}

fn top_entry(name: &str) -> bool {
    TOP.iter().any(|t| t.eq_ignore_ascii_case(name)) || name.to_ascii_lowercase().ends_with(".brisk-old")
}

/// Deletes what Brisk installed in `dir`, and `dir` itself when nothing else is left. The
/// folder may have been an existing one (`--dir`), so anything Brisk did not put there
/// stays; when such things are there, only the known files in `lib` go too. Returns how
/// many files were left, whether all of them are set to go at the next restart, and how
/// many foreign items were kept.
fn remove_install(dir: &Path) -> (usize, bool, usize) {
    let entries: Vec<(PathBuf, String)> =
        std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| (e.path(), e.file_name().to_string_lossy().into_owned())).collect();
    let mut kept = entries.iter().filter(|(_, n)| !top_entry(n)).count();
    let (mut left, mut at_restart) = (0, true);
    let mut take = |(n, r): (usize, bool)| {
        left += n;
        at_restart &= r;
    };
    for (p, name) in entries.iter().filter(|(_, n)| top_entry(n)) {
        if name.eq_ignore_ascii_case("lib") && kept > 0 && p.is_dir() {
            // Someone else's folder: only the package's own tools.
            for e in std::fs::read_dir(p).into_iter().flatten().flatten() {
                if lib_entry(&e.file_name().to_string_lossy()) {
                    take(remove_any(&e.path()));
                } else {
                    kept += 1;
                }
            }
            let _ = std::fs::remove_dir(p);
        } else {
            take(remove_any(p));
        }
    }
    if kept == 0 && std::fs::remove_dir(dir).is_err() && dir.exists() {
        at_restart &= install::delete_on_reboot(dir);
    }
    (left, at_restart, kept)
}

/// A file, or a folder with everything in it: what is left, and whether it goes at restart.
fn remove_any(p: &Path) -> (usize, bool) {
    if p.is_dir() {
        return remove_dir(p);
    }
    if std::fs::remove_file(p).is_ok() || !p.exists() {
        return (0, true);
    }
    (1, install::delete_on_reboot(p))
}

/// Deletes `dir`; what cannot go now goes at the next restart, if Windows agrees to that.
/// Returns how many files were left, and whether all of what was left is set to go at the
/// next restart.
fn remove_dir(dir: &Path) -> (usize, bool) {
    if std::fs::remove_dir_all(dir).is_ok() || !dir.exists() {
        return (0, true);
    }
    let mut files = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    let mut i = 0;
    while i < dirs.len() {
        for e in std::fs::read_dir(&dirs[i]).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                dirs.push(p);
            } else {
                files.push(p);
            }
        }
        i += 1;
    }
    let (mut left, mut at_restart) = (0, true);
    for f in files {
        if std::fs::remove_file(&f).is_err() {
            at_restart &= install::delete_on_reboot(&f);
            left += 1;
        }
    }
    // Deepest first.
    for d in dirs.iter().rev() {
        if std::fs::remove_dir(d).is_err() {
            at_restart &= install::delete_on_reboot(d);
        }
    }
    (left, at_restart)
}

/// An uninstaller running from the folder it deletes copies itself to the temp folder and
/// runs from there. Returns the copy to start, when that is needed.
pub fn relaunch_copy(dir: &Path) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let inside = exe.parent().is_some_and(|p| p.to_string_lossy().to_lowercase().starts_with(&dir.to_string_lossy().to_lowercase()));
    if !inside {
        return None;
    }
    let tmp = std::env::temp_dir().join(format!("brisk-uninstall-{}.exe", std::process::id()));
    std::fs::copy(&exe, &tmp).ok()?;
    Some(tmp)
}

/// Starts the installed Brisk.
pub fn launch(dir: &Path) {
    // From the home folder, not the install folder. With no recent project Brisk opens the
    // default projects folder for either (`project_ui::startup_root`).
    let home = std::env::var_os("USERPROFILE").map(std::path::PathBuf::from).unwrap_or_else(|| dir.to_path_buf());
    let _ = std::process::Command::new(dir.join("brisk.exe")).current_dir(home).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &Path) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "x").unwrap();
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("brisk-setup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    const PACKAGE: &[&str] = &[
        "brisk.exe",
        "brisk.exe.brisk-old",
        "uninstall.exe",
        "README.md",
        "LICENSE-MIT",
        "lib/ty.exe",
        "lib/ruff.LICENSE.txt",
        "lib/debugpy/__init__.py",
        "lib/debugpy-1.8.22.dist-info/METADATA",
    ];

    #[test]
    fn a_folder_of_its_own_goes_whole() {
        let d = scratch("own");
        for f in PACKAGE {
            write(&d.join(f));
        }
        assert_eq!(remove_install(&d), (0, true, 0));
        assert!(!d.exists());
    }

    /// Installed into a folder that held other files (`--dir`): those stay.
    #[test]
    fn foreign_files_stay() {
        let d = scratch("foreign");
        let foreign = ["notes.txt", "projects/app/main.py", "lib/mine.dll", "data/settings.json"];
        for f in PACKAGE.iter().chain(&foreign) {
            write(&d.join(f));
        }
        assert_eq!(remove_install(&d), (0, true, foreign.len()));
        for f in PACKAGE {
            assert!(!d.join(f).exists(), "{f} is deleted");
        }
        for f in foreign {
            assert!(d.join(f).is_file(), "{f} is kept");
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
