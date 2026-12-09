//! File system operations whose best form differs between operating systems.

use std::path::{Path, PathBuf};

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod sys;

/// Move a file or folder to the system's trash (the Recycle Bin on Windows) so the delete can
/// be undone there; deletes it where there is none.
pub fn to_trash(p: &Path) -> std::io::Result<()> {
    sys::to_trash(p)
}

/// Whether two paths name the same file as the file system compares names (ignoring case on
/// Windows). Neither path is touched on disk.
pub fn same_path(a: &Path, b: &Path) -> bool {
    sys::same_path(a, b)
}

/// Whether `p` names a network or device path rather than a file on a local drive: a UNC
/// share (`\\host\share`, `//host/share`), a device or verbatim path (`\\.\`, `\\?\`,
/// `\\?\UNC\`), or an NT object path (`\??\UNC\host\share`, which Windows passes through
/// unchanged), with either kind of slash. Looking at such a path (a stat, an open) can
/// connect to another machine and hand it the user's Windows credentials, so a path that
/// comes from a project, a document or a program's output is checked here first. Checked
/// the same way on every system.
pub fn remote_or_device(p: &str) -> bool {
    let p = p.trim_start();
    let mut it = p.chars().map(|c| if c == '/' { '\\' } else { c });
    let head: String = it.by_ref().take(4).collect();
    head.starts_with("\\\\") || head == "\\??\\"
}

/// [`remote_or_device`] for a path.
pub fn is_remote_path(p: &Path) -> bool {
    remote_or_device(&p.to_string_lossy())
}

/// `p` without the Windows verbatim prefix that `std::fs::canonicalize` adds:
/// `\\?\C:\x` becomes `C:\x` and `\\?\UNC\server\share\x` becomes `\\server\share\x`.
/// A path that cannot be spelled without the prefix (a volume GUID, a name Windows would
/// change such as a trailing dot or `CON`) is returned as is, so it still names the same file.
/// Elsewhere `p` is returned unchanged.
pub fn strip_verbatim(p: &Path) -> PathBuf {
    if cfg!(windows) {
        if let Some(s) = p.to_str().and_then(strip_verbatim_str) {
            return PathBuf::from(s);
        }
    }
    p.to_path_buf()
}

/// `std::fs::canonicalize` without the verbatim prefix ([`strip_verbatim`]); `p` itself when
/// it cannot be resolved (it does not exist, or the share is offline).
///
/// A path on a mapped network drive keeps its drive letter: canonicalizing `Z:\proj` gives
/// the share (`\\srv\share\proj`), and cmd.exe refuses a UNC current folder, so terminals and
/// run configurations started in the project would start elsewhere.
pub fn canonicalize(p: &Path) -> PathBuf {
    match std::fs::canonicalize(p) {
        Ok(c) => keep_drive_letter(p, strip_verbatim(&c)),
        Err(_) => p.to_path_buf(),
    }
}

/// `canonical` (the resolved form of `p`), unless it is a UNC path while `p` was on a drive
/// letter: then `p` made absolute (`..` and `.` resolved) without resolving the drive mapping.
fn keep_drive_letter(p: &Path, canonical: PathBuf) -> PathBuf {
    use std::path::{Component, Prefix};
    fn prefix_is(q: &Path, f: impl Fn(Prefix) -> bool) -> bool {
        matches!(q.components().next(), Some(Component::Prefix(pre)) if f(pre.kind()))
    }
    if !prefix_is(&canonical, |k| matches!(k, Prefix::UNC(..) | Prefix::VerbatimUNC(..))) {
        return canonical;
    }
    match std::path::absolute(p) {
        Ok(abs) if prefix_is(&abs, |k| matches!(k, Prefix::Disk(_))) => abs,
        _ => canonical,
    }
}

fn strip_verbatim_str(s: &str) -> Option<String> {
    let rest = s.strip_prefix(r"\\?\")?;
    let (out, tail) = if rest.get(..4).is_some_and(|h| h.eq_ignore_ascii_case(r"UNC\")) {
        let unc = &rest[4..];
        (format!(r"\\{unc}"), unc)
    } else {
        let b = rest.as_bytes();
        if b.len() < 2 || !b[0].is_ascii_alphabetic() || b[1] != b':' || (b.len() > 2 && b[2] != b'\\') {
            return None;
        }
        // `\\?\C:` is the drive's root, not its current folder.
        let out = if b.len() == 2 { format!(r"{rest}\") } else { rest.to_string() };
        (out, &rest[2..])
    };
    // Every component must mean the same once Win32 path parsing applies to it.
    const RESERVED: &[&str] = &["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];
    let plain = tail.split('\\').filter(|c| !c.is_empty()).all(|c| {
        let stem = c.split('.').next().unwrap_or(c).trim_end().to_ascii_uppercase();
        let numbered = (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit();
        c != "." && c != ".." && !c.ends_with(['.', ' ']) && !c.contains('/') && !RESERVED.contains(&stem.as_str()) && !numbered
    });
    plain.then_some(out)
}

/// Put the finished file `tmp` in place of `target`, in one step, so a reader sees either the
/// old or the new contents. An existing `target` keeps its metadata: on Windows
/// `ReplaceFileW` keeps its ACLs, attributes and creation time; elsewhere its permissions are
/// copied before the rename. On error `tmp` is left for the caller to remove.
pub fn replace_atomic(tmp: &Path, target: &Path) -> std::io::Result<()> {
    let meta = std::fs::metadata(target).ok();
    if meta.is_some() && sys::replace_file(target, tmp) {
        return Ok(());
    }
    // Unix mode bits (on Windows only the read-only flag).
    if let Some(m) = &meta {
        let _ = std::fs::set_permissions(tmp, m.permissions());
    }
    std::fs::rename(tmp, target)
}

/// Replace `path`'s contents without a window where a crash or full disk leaves it truncated:
/// write a temp file next to it, flush it to disk, then swap it in. On Windows `ReplaceFileW`
/// keeps the original's ACLs, attributes and creation time; elsewhere the permissions are
/// copied. A read-only file fails with a clear error, as a plain write would.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    // Through a symlink: replace the target, not the link.
    let path = match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => std::fs::canonicalize(path)?,
        _ => path.to_path_buf(),
    };
    let meta = std::fs::metadata(&path).ok();
    if meta.as_ref().is_some_and(|m| m.permissions().readonly()) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, format!("{name} is read-only")));
    }
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".{name}.{}-{n}.litebrisk-tmp", std::process::id()));
    let mut f = match std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
        Ok(f) => f,
        // A folder where only the file itself is writable: write in place rather than not at all.
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return std::fs::write(&path, bytes),
        Err(e) => return Err(e),
    };
    if let Err(e) = f.write_all(bytes).and_then(|_| f.sync_all()) {
        // Disk full and the like: the original is untouched.
        drop(f);
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    drop(f);
    // Another program (a virus scanner, an indexer) may hold the file open without delete
    // sharing for a moment: try again before giving up on the swap.
    for wait in [0, 20, 80] {
        std::thread::sleep(std::time::Duration::from_millis(wait));
        if replace_atomic(&tmp, &path).is_ok() {
            return Ok(());
        }
    }
    // Still held: write over it in place, which such a program usually allows. The finished
    // temp file stays until that write is on disk, so a crash halfway through leaves a whole
    // copy next to the file, not only a truncated one.
    let in_place =
        std::fs::OpenOptions::new().write(true).truncate(true).create(true).open(&path).and_then(|mut f| f.write_all(bytes).and_then(|_| f.sync_all()));
    match in_place {
        Ok(()) => {
            let _ = std::fs::remove_file(&tmp);
            Ok(())
        }
        Err(e) => Err(std::io::Error::new(e.kind(), format!("{e} (the new contents are in {})", tmp.display()))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_and_device_paths() {
        for bad in [
            r"\\host\share\x",
            "//host/share/x",
            r"\/host/share",
            r"/\host\share",
            r"\\?\UNC\host\share\x",
            "//?/UNC/host/share/x",
            r"\??\UNC\host\share\x",
            "/??/UNC/host/share/x",
            r"\??/UNC/host/share",
            r"/??\UNC\host\share",
            r"\\.\UNC\host\share\x",
            "//./UNC/host/share",
            r"\\.\pipe\x",
            r"\\?\C:\x",
            r"\??\C:\x",
            r"  \\host\share",
        ] {
            assert!(remote_or_device(bad), "{bad}");
            assert!(is_remote_path(Path::new(bad)), "{bad}");
        }
        for ok in [r"C:\x\y.py", "C:/x", "/usr/x", "a/b", r"\x\y", "?/x", r"\?\x", "", r"\?"] {
            assert!(!remote_or_device(ok), "{ok}");
        }
    }

    #[test]
    fn same_paths() {
        assert!(same_path(Path::new("a/b.py"), Path::new("a/b.py")));
        assert_eq!(same_path(Path::new("A/B.py"), Path::new("a/b.py")), cfg!(windows));
        assert!(!same_path(Path::new("a/b.py"), Path::new("a/c.py")));
    }

    #[test]
    fn verbatim_prefix_is_stripped_to_a_plain_absolute_path() {
        let s = |p: &str| strip_verbatim_str(p);
        assert_eq!(s(r"\\?\C:\proj\a.py").as_deref(), Some(r"C:\proj\a.py"));
        assert_eq!(s(r"\\?\C:").as_deref(), Some(r"C:\"));
        assert_eq!(s(r"\\?\d:\").as_deref(), Some(r"d:\"));
        // A share keeps its two leading backslashes: `UNC\srv\share` would be relative.
        assert_eq!(s(r"\\?\UNC\srv\share\proj").as_deref(), Some(r"\\srv\share\proj"));
        assert_eq!(s(r"\\?\unc\srv\share").as_deref(), Some(r"\\srv\share"));
        assert_eq!(s(r"\\?\UNC\srv\share\Проект").as_deref(), Some(r"\\srv\share\Проект"));
        // Not a verbatim path, or one that needs the prefix to mean the same file.
        assert_eq!(s(r"C:\proj"), None);
        assert_eq!(s(r"\\srv\share"), None);
        assert_eq!(s(r"\\?\Volume{0b1c}\x"), None);
        assert_eq!(s(r"\\?\C:\dir.\x"), None);
        assert_eq!(s(r"\\?\C:\x\con.txt"), None);
        assert_eq!(s(r"\\?\C:\x\COM1"), None);
        assert_eq!(s(r"\\?\C:\x\combo"), Some(r"C:\x\combo".into()));
        if cfg!(windows) {
            for p in [r"\\?\UNC\srv\share\proj", r"\\?\C:\proj"] {
                assert!(strip_verbatim(Path::new(p)).is_absolute(), "{p}");
            }
            let here = std::env::current_dir().unwrap();
            let c = canonicalize(&here);
            assert!(c.is_absolute() && !c.to_string_lossy().starts_with(r"\\?\"), "{}", c.display());
        }
        assert_eq!(canonicalize(Path::new("no/such/dir")), Path::new("no/such/dir"));
    }

    #[cfg(windows)]
    #[test]
    fn mapped_drive_keeps_its_letter() {
        let share = PathBuf::from(r"\\srv\share\proj");
        assert_eq!(keep_drive_letter(Path::new(r"Z:\proj"), share.clone()), Path::new(r"Z:\proj"));
        assert_eq!(keep_drive_letter(Path::new(r"Z:\proj\sub\.."), share.clone()), Path::new(r"Z:\proj"));
        // A UNC path given as UNC, and a local drive, resolve as before.
        assert_eq!(keep_drive_letter(Path::new(r"\\srv\share\proj"), share.clone()), share);
        assert_eq!(keep_drive_letter(Path::new(r"c:\PROJ"), PathBuf::from(r"C:\proj")), Path::new(r"C:\proj"));
    }

    #[test]
    fn replace_atomic_round_trip() {
        let dir = std::env::temp_dir().join(format!("litebrisk-platform-fs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("a.txt");
        let tmp = dir.join("a.txt.tmp");
        // A new file.
        std::fs::write(&tmp, b"first").unwrap();
        replace_atomic(&tmp, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"first");
        assert!(!tmp.exists());
        // Over an existing file.
        std::fs::write(&tmp, b"second").unwrap();
        replace_atomic(&tmp, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"second");
        assert!(!tmp.exists());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_write_replaces_and_refuses_read_only() {
        let dir = std::env::temp_dir().join(format!("litebrisk-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.py");
        write_atomic(&f, b"new file").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"new file");
        write_atomic(&f, b"second").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"second");
        // No temp files left behind.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let original = std::fs::metadata(&f).unwrap().permissions();
        let mut p = original.clone();
        p.set_readonly(true);
        std::fs::set_permissions(&f, p).unwrap();
        let e = write_atomic(&f, b"x").unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
        assert!(e.to_string().contains("read-only"), "{e}");
        assert_eq!(std::fs::read(&f).unwrap(), b"second");
        std::fs::set_permissions(&f, original).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file another program holds open without delete sharing cannot be swapped: it is
    /// written in place; held without write sharing too, the error says where the new
    /// contents are, and that copy is kept.
    #[cfg(windows)]
    #[test]
    fn atomic_write_to_a_held_file() {
        use std::os::windows::fs::OpenOptionsExt;
        const SHARE_READ: u32 = 1;
        const SHARE_WRITE: u32 = 2;
        let dir = std::env::temp_dir().join(format!("litebrisk-atomic-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.txt");
        std::fs::write(&f, b"old").unwrap();
        let held = std::fs::OpenOptions::new().read(true).share_mode(SHARE_READ | SHARE_WRITE).open(&f).unwrap();
        write_atomic(&f, b"new").unwrap();
        drop(held);
        assert_eq!(std::fs::read(&f).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temp file left");
        let held = std::fs::OpenOptions::new().read(true).share_mode(SHARE_READ).open(&f).unwrap();
        let e = write_atomic(&f, b"newer").unwrap_err();
        drop(held);
        assert!(e.to_string().contains("litebrisk-tmp"), "{e}");
        assert_eq!(std::fs::read(&f).unwrap(), b"new");
        let kept: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".litebrisk-tmp")).collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read(kept[0].path()).unwrap(), b"newer");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
