//! The work behind the screens: install, change and uninstall. Each step reports a fraction
//! and a line for the progress bar; they run on a background thread.

use platform::install::payload;
use platform::install::{self, Options};
use std::path::{Path, PathBuf};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub type Report<'a> = &'a (dyn Fn(f32, &str) + Sync);

/// Installs the zip this exe carries into `dir` (a new folder or an existing install, which
/// is updated in place) and registers it with `options`.
pub fn install(dir: &Path, options: &Options, report: Report) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let at = payload::find(&exe).ok_or("this setup has no Litebrisk IDE inside it (it is the uninstaller)")?;
    report(0.04, "Preparing the folder");
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let zip = dir.join(".brisk-setup.zip");
    report(0.10, "Unpacking Litebrisk IDE");
    payload::extract(&exe, at, &zip).map_err(|e| format!("cannot write {}: {e}", zip.display()))?;
    report(0.30, "Copying files");
    let res = update::install(&zip, dir);
    let _ = std::fs::remove_file(&zip);
    res?;
    update::clean_old(dir);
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

/// Applies new options to the installed Litebrisk IDE (Apps & features › Modify).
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
    let mut settings_kept = None;
    if settings {
        report(0.85, "Deleting settings");
        let cfg = settings_dir(dir);
        if cfg.is_dir() {
            if is_our_settings(&cfg) {
                let _ = remove_dir(&cfg);
            } else {
                settings_kept = Some(cfg);
            }
        }
        // The copy Brisk, the old name, left behind when the settings moved.
        if !dir.join("portable").is_file() {
            if let Some(old) = platform::dirs::old_user_config_dir().filter(|o| o.is_dir() && is_our_settings(o)) {
                let _ = remove_dir(&old);
            }
        }
    }
    if kept > 0 {
        report(1.0, &format!("Done; {kept} item(s) in {} that Litebrisk IDE did not install were kept", dir.display()));
    } else {
        report(1.0, "Done");
    }
    let mut problems: Vec<String> = integration.into_iter().collect();
    if let Some(cfg) = settings_kept {
        problems.push(format!("{} was kept: it does not look like Litebrisk IDE's settings folder", cfg.display()));
    }
    if left > 0 && at_restart {
        problems.push(format!("{left} file(s) were in use; Windows removes them at the next restart"));
    } else if left > 0 {
        problems.push(format!("{left} file(s) were in use and could not be deleted: close Litebrisk IDE, then delete {}", dir.display()));
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

/// The settings of the Litebrisk IDE in `dir`: its `data` folder when it is portable, else the
/// user's (`%USERPROFILE%\Litebrisk IDE`). Not this exe's: the uninstaller runs from a copy in the
/// temporary folder.
fn settings_dir(dir: &Path) -> PathBuf {
    if dir.join("portable").is_file() {
        dir.join("data")
    } else {
        platform::dirs::user_config_dir()
    }
}

/// Whether `cfg` is our settings folder: named after the product (or Brisk, its old name),
/// or marked ([`platform::dirs::SETTINGS_MARKER`], or the old marker). A `data` folder that
/// is someone else's stays.
fn is_our_settings(cfg: &Path) -> bool {
    let names = [platform::dirs::NAME, platform::dirs::DIR_NAME, "brisk"];
    let named = cfg.file_name().is_some_and(|n| names.iter().any(|x| n.eq_ignore_ascii_case(x)));
    let marked = [platform::dirs::SETTINGS_MARKER, platform::dirs::OLD_SETTINGS_MARKER].iter().any(|m| cfg.join(m).is_file());
    !is_link(cfg) && (named || marked)
}

/// Whether `p` is a symbolic link or a junction (not followed when deleting).
fn is_link(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

/// What the Litebrisk IDE package and this setup put at the top of the install folder.
const TOP: &[&str] = &[
    "litebrisk-ide.exe",
    "brisk.exe",
    "uninstall.exe",
    "README.md",
    "LICENSE-MIT",
    "LICENSE-APACHE",
    "THIRD-PARTY-NOTICES.txt",
    "portable",
    update::MANIFEST,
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

/// Deletes what Litebrisk IDE installed in `dir`, and `dir` itself when nothing else is left. The
/// folder may have been an existing one (`--dir`), so anything Litebrisk IDE did not put there
/// stays; when such things are there, only the known files in `lib` go too. Returns how
/// many files were left, whether all of them are set to go at the next restart, and how
/// many foreign items were kept.
fn remove_install(dir: &Path) -> (usize, bool, usize) {
    let entries: Vec<(PathBuf, String)> =
        std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| (e.path(), e.file_name().to_string_lossy().into_owned())).collect();
    let mut kept = entries.iter().filter(|(_, n)| !top_entry(n)).count();
    // README and the licenses go only as the package wrote them: the folder may have held
    // a user's own (`--dir`), or the user changed them. An install from before the record
    // has none; there they go when the folder is Litebrisk IDE's alone.
    let own_folder = kept == 0;
    let ours = |name: &str| update::doc_is_ours(dir, name).unwrap_or(own_folder);
    let docs_kept: Vec<&String> = entries.iter().map(|(_, n)| n).filter(|n| is_doc(n) && !ours(n)).collect();
    kept += docs_kept.len();
    let (mut left, mut at_restart) = (0, true);
    let mut take = |(n, r): (usize, bool)| {
        left += n;
        at_restart &= r;
    };
    for (p, name) in entries.iter().filter(|(_, n)| top_entry(n) && !docs_kept.contains(&n)) {
        if name.eq_ignore_ascii_case("lib") && kept > 0 && p.is_dir() && !is_link(p) {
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

fn is_doc(name: &str) -> bool {
    update::DOCS.iter().any(|d| d.eq_ignore_ascii_case(name))
}

/// A file, or a folder with everything in it: what is left, and whether it goes at restart.
/// A link or junction goes itself; what it points to stays.
fn remove_any(p: &Path) -> (usize, bool) {
    if is_link(p) {
        return remove_link(p);
    }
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
    if is_link(dir) {
        return remove_link(dir);
    }
    // `remove_dir_all` removes links and junctions inside without following them.
    if std::fs::remove_dir_all(dir).is_ok() || !dir.exists() {
        return (0, true);
    }
    let mut files = Vec::new();
    let mut links = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    let mut i = 0;
    while i < dirs.len() {
        for e in std::fs::read_dir(&dirs[i]).into_iter().flatten().flatten() {
            let p = e.path();
            match e.file_type() {
                Ok(t) if t.is_symlink() => links.push(p),
                Ok(t) if t.is_dir() => dirs.push(p),
                _ => files.push(p),
            }
        }
        i += 1;
    }
    let (mut left, mut at_restart) = (0, true);
    for l in links {
        let (n, r) = remove_link(&l);
        left += n;
        at_restart &= r;
    }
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

/// Deletes the link or junction `p` itself, never what it points to.
fn remove_link(p: &Path) -> (usize, bool) {
    // A link to a folder (and a junction) is a directory entry on Windows; to a file, a file.
    if std::fs::remove_file(p).is_ok() || std::fs::remove_dir(p).is_ok() || std::fs::symlink_metadata(p).is_err() {
        return (0, true);
    }
    (1, install::delete_on_reboot(p))
}

/// An uninstaller running from the folder it deletes copies itself to the temp folder and
/// runs from there. Returns the copy to start, when that is needed.
pub fn relaunch_copy(dir: &Path) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let inside = exe.parent().is_some_and(|p| p.to_string_lossy().to_lowercase().starts_with(&dir.to_string_lossy().to_lowercase()));
    if !inside {
        return None;
    }
    let tmp = std::env::temp_dir().join(format!("litebrisk-ide-uninstall-{}.exe", std::process::id()));
    std::fs::copy(&exe, &tmp).ok()?;
    Some(tmp)
}

/// Starts the installed Litebrisk IDE.
pub fn launch(dir: &Path) {
    // From the home folder, not the install folder. With no recent project Litebrisk IDE opens the
    // default projects folder for either (`project_ui::startup_root`).
    let home = std::env::var_os("USERPROFILE").map(std::path::PathBuf::from).unwrap_or_else(|| dir.to_path_buf());
    let _ = std::process::Command::new(dir.join("litebrisk-ide.exe")).current_dir(home).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &Path) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "x").unwrap();
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("litebrisk-ide-setup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    const PACKAGE: &[&str] = &[
        "litebrisk-ide.exe",
        "litebrisk-ide.exe.brisk-old",
        "brisk.exe",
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

    /// README and licenses the user changed, or that were there before, stay.
    #[test]
    fn changed_docs_stay() {
        let d = scratch("docs");
        for f in PACKAGE {
            write(&d.join(f));
        }
        write(&d.join("LICENSE-APACHE"));
        update::record_docs(&d).unwrap();
        std::fs::write(d.join("README.md"), "my notes").unwrap();
        assert_eq!(remove_install(&d), (0, true, 1));
        assert!(d.join("README.md").is_file(), "changed: kept");
        assert!(!d.join("LICENSE-MIT").exists() && !d.join("LICENSE-APACHE").exists(), "unchanged: deleted");
        assert!(!d.join(update::MANIFEST).exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Without a record, a folder that holds other things keeps the docs too.
    #[test]
    fn unrecorded_docs_stay_in_a_shared_folder() {
        let d = scratch("docs-shared");
        for f in PACKAGE.iter().chain(&["notes.txt"]) {
            write(&d.join(f));
        }
        // notes.txt, README.md, LICENSE-MIT
        assert_eq!(remove_install(&d), (0, true, 3));
        assert!(d.join("README.md").is_file() && d.join("LICENSE-MIT").is_file());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A link inside the install goes; what it points to stays.
    #[cfg(windows)]
    #[test]
    fn links_are_not_followed() {
        let d = scratch("link");
        let outside = scratch("link-target");
        write(&outside.join("precious.txt"));
        for f in PACKAGE {
            write(&d.join(f));
        }
        let junction = d.join("lib").join("debugpy").join("j");
        let ok = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&junction).arg(&outside).output().is_ok_and(|o| o.status.success());
        if !ok {
            eprintln!("SKIPPED links_are_not_followed: cannot make a junction");
            return;
        }
        assert_eq!(remove_dir(&d.join("lib")).0, 0);
        assert!(outside.join("precious.txt").is_file(), "the junction's target stays");
        assert!(!junction.exists());
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn settings_only_when_they_are_ours() {
        let d = scratch("settings");
        let data = d.join("data");
        write(&data.join("x.json"));
        assert!(!is_our_settings(&data), "a data folder of someone else's");
        write(&data.join(platform::dirs::SETTINGS_MARKER));
        assert!(is_our_settings(&data));
        let old = d.join("old");
        write(&old.join(platform::dirs::OLD_SETTINGS_MARKER));
        assert!(is_our_settings(&old));
        assert!(is_our_settings(&d.join("Brisk")));
        assert!(is_our_settings(&d.join("Litebrisk IDE")));
        write(&d.join("portable"));
        assert_eq!(settings_dir(&d), data);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Installed into a folder that held other files (`--dir`): those stay.
    #[test]
    fn foreign_files_stay() {
        let d = scratch("foreign");
        let foreign = ["notes.txt", "projects/app/main.py", "lib/mine.dll", "data/settings.json"];
        for f in PACKAGE.iter().chain(&foreign) {
            write(&d.join(f));
        }
        update::record_docs(&d).unwrap();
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
