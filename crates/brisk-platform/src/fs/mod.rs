//! File system operations whose best form differs between operating systems.

use std::path::Path;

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
    let tmp = dir.join(format!(".{name}.{}-{n}.brisk-tmp", std::process::id()));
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
    fn same_paths() {
        assert!(same_path(Path::new("a/b.py"), Path::new("a/b.py")));
        assert_eq!(same_path(Path::new("A/B.py"), Path::new("a/b.py")), cfg!(windows));
        assert!(!same_path(Path::new("a/b.py"), Path::new("a/c.py")));
    }

    #[test]
    fn replace_atomic_round_trip() {
        let dir = std::env::temp_dir().join(format!("brisk-platform-fs-{}", std::process::id()));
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
        let dir = std::env::temp_dir().join(format!("brisk-atomic-{}", std::process::id()));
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
        let dir = std::env::temp_dir().join(format!("brisk-atomic-held-{}", std::process::id()));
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
        assert!(e.to_string().contains("brisk-tmp"), "{e}");
        assert_eq!(std::fs::read(&f).unwrap(), b"new");
        let kept: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".brisk-tmp")).collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read(kept[0].path()).unwrap(), b"newer");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
