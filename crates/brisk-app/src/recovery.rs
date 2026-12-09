//! Unsaved edits that survive a crash. While an editor has edits that are not on disk, a copy
//! of its text sits in `<data dir>/recovery/`, rewritten a couple of seconds after it changes
//! and removed once the file is saved or its edits are dropped. Release builds abort on a
//! panic, so this copy is all that is left of the edits when Brisk dies; the next window that
//! opens the file's project puts them back into the editor.
//!
//! Every window is its own process and they share the folder, so a copy names the window
//! that wrote it (process id and project root). A window takes over only copies of its own
//! project root whose window is gone. Closing a window with everything saved removes its
//! copies, so only a crash leaves any.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub path: PathBuf,
    pub text: String,
    /// Seconds since the Unix epoch when the copy was written.
    pub at: u64,
    /// The project root of the window that wrote it (empty in copies from older versions).
    #[serde(default)]
    pub root: PathBuf,
    /// The process of that window (0 in copies from older versions).
    #[serde(default)]
    pub pid: u32,
}

/// A copy left by a window that is gone: what it holds and its file in the recovery folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub snap: Snapshot,
    pub file: PathBuf,
}

pub fn dir() -> PathBuf {
    brisk_db::config_dir().join("recovery")
}

/// Where the text of copies that could not be put back (the file is gone or cannot be read)
/// is kept: out of the recovery folder, so later starts do not offer them again.
pub fn kept_dir(dir: &Path) -> PathBuf {
    dir.join("kept")
}

/// The copy's file name: the writing process and a hash of the path, so any path maps to a
/// short, valid name and two windows never share one.
fn file_for(dir: &Path, pid: u32, path: &Path) -> PathBuf {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path.to_string_lossy().as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    dir.join(format!("{pid}-{h:016x}.json"))
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Per recovery folder, how many times this process removed its copies there (a save, a
/// close). A copy whose text was taken before one is not written: it would bring back edits
/// that were saved meanwhile.
static EPOCHS: Mutex<Vec<(PathBuf, u64)>> = Mutex::new(Vec::new());

fn epochs() -> MutexGuard<'static, Vec<(PathBuf, u64)>> {
    EPOCHS.lock().unwrap_or_else(|e| e.into_inner())
}

fn epoch_of<'a>(epochs: &'a mut Vec<(PathBuf, u64)>, dir: &Path) -> &'a mut u64 {
    let i = match epochs.iter().position(|(d, _)| d == dir) {
        Some(i) => i,
        None => {
            epochs.push((dir.to_path_buf(), 0));
            epochs.len() - 1
        }
    };
    &mut epochs[i].1
}

/// Take this before reading the text to copy, and pass it to [`write_in`].
pub fn epoch_in(dir: &Path) -> u64 {
    *epoch_of(&mut epochs(), dir)
}

/// Write (or replace) this window's copy of `path`'s unsaved text, through a temporary file
/// so a crash mid-write leaves the previous copy. False (nothing written) when copies were
/// removed since `epoch` was taken: the text is from before a save or a close.
pub fn write_in(dir: &Path, root: &Path, path: &Path, text: &str, epoch: u64) -> std::io::Result<bool> {
    static TMP: AtomicU64 = AtomicU64::new(0);
    std::fs::create_dir_all(dir)?;
    let pid = std::process::id();
    let snap = Snapshot { path: path.to_path_buf(), text: text.to_string(), at: now(), root: root.to_path_buf(), pid };
    let file = file_for(dir, pid, path);
    let tmp = file.with_extension(format!("{}.tmp", TMP.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&tmp, serde_json::to_vec(&snap).map_err(std::io::Error::other)?)?;
    let mut guard = epochs();
    if *epoch_of(&mut guard, dir) != epoch {
        drop(guard);
        let _ = std::fs::remove_file(&tmp);
        return Ok(false);
    }
    let r = std::fs::rename(&tmp, &file);
    drop(guard);
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r.map(|_| true)
}

/// Remove this window's copy of `path`, which no longer has unsaved edits.
pub fn remove_in(dir: &Path, path: &Path) {
    let _ = std::fs::remove_file(file_for(dir, std::process::id(), path));
}

/// `path` was saved: remove this window's copy, and drop copies being written from older
/// text.
pub fn forget_in(dir: &Path, path: &Path) {
    let mut epochs = epochs();
    *epoch_of(&mut epochs, dir) += 1;
    let _ = std::fs::remove_file(file_for(dir, std::process::id(), path));
}

pub fn forget(path: &Path) {
    forget_in(&dir(), path);
}

/// Everything is saved and the window closes (or opens another project): remove all of its
/// copies, and drop those being written.
pub fn forget_all_in(dir: &Path) {
    let mut epochs = epochs();
    *epoch_of(&mut epochs, dir) += 1;
    let prefix = format!("{}-", std::process::id());
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(&prefix) && name.ends_with(".json") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

pub fn forget_all() {
    forget_all_in(&dir());
}

/// The same project root, spelled the same way up to case and a trailing separator on
/// Windows.
fn same_root(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    let norm = |p: &Path| {
        let s = p.to_string_lossy().trim_end_matches(['\\', '/']).replace('/', "\\");
        if cfg!(windows) {
            s.to_lowercase()
        } else {
            s
        }
    };
    norm(a) == norm(b)
}

/// The file's text as the editor would show it (its encoding, a BOM, CRLF as LF); None when
/// the editor could not open it as editable text.
fn disk_text(path: &Path) -> Option<String> {
    let (text, _, err) = crate::editor::read_file_text(path);
    err.is_none().then(|| text.replace("\r\n", "\n"))
}

/// The copies a window of `root` takes over at start: written by a window of exactly this
/// root (not a window of a folder above or below it) that is no longer running, with text
/// that differs from the file's (or whose file is gone). Copies that match the disk were
/// saved after all: they are deleted. Sorted by path, the newest copy of a path first.
pub fn pending_in(dir: &Path, root: &Path) -> Vec<Found> {
    pending_for(dir, root, std::process::id(), brisk_platform::instance::process_alive)
}

fn pending_for(dir: &Path, root: &Path, me: u32, alive: impl Fn(u32) -> bool) -> Vec<Found> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out = Vec::new();
    for e in entries.flatten() {
        let file = e.path();
        if file.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let Some(snap) = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<Snapshot>(&b).ok()) else {
            let _ = std::fs::remove_file(&file);
            continue;
        };
        // Copies from before the owner was recorded: any window of a folder holding the file.
        let ours = if snap.root.as_os_str().is_empty() { snap.path.starts_with(root) } else { same_root(&snap.root, root) };
        let running = snap.pid != 0 && (snap.pid == me || alive(snap.pid));
        if !ours || running {
            continue;
        }
        if disk_text(&snap.path).as_deref() == Some(snap.text.replace("\r\n", "\n").as_str()) {
            let _ = std::fs::remove_file(&file);
            continue;
        }
        out.push(Found { snap, file });
    }
    out.sort_by(|a, b| a.snap.path.cmp(&b.snap.path).then(b.snap.at.cmp(&a.snap.at)));
    out
}

/// This window takes over a copy it put back into an editor: its own copy replaces the dead
/// window's, so closing normally removes it and a crash leaves it again.
pub fn claim_in(dir: &Path, root: &Path, found: &Found, epoch: u64) {
    // Not written because the file was saved or the window closed meanwhile: nothing to keep.
    if write_in(dir, root, &found.snap.path, &found.snap.text, epoch).is_ok() {
        let _ = std::fs::remove_file(&found.file);
    }
}

/// Move a copy that could not be put back to [`kept_dir`], as a plain file with its file's
/// name (numbered when taken), so it is not offered again. Where it went.
pub fn keep_in(dir: &Path, found: &Found) -> std::io::Result<PathBuf> {
    let kept = kept_dir(dir);
    std::fs::create_dir_all(&kept)?;
    let name = found.snap.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "untitled".into());
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.clone(), String::new()),
    };
    let mut target = kept.join(&name);
    let mut n = 2;
    while target.exists() {
        target = kept.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    std::fs::write(&target, &found.snap.text)?;
    let _ = std::fs::remove_file(&found.file);
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let tmp = std::env::temp_dir().join(format!("brisk-recovery-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let (dir, root) = (tmp.join("recovery"), tmp.join("proj"));
        std::fs::create_dir_all(&root).unwrap();
        (tmp, dir, root)
    }

    /// The copies a later start of `root` takes over, with this process taken as gone.
    fn after_crash(dir: &Path, root: &Path) -> Vec<Found> {
        pending_for(dir, root, u32::MAX, |_| false)
    }

    fn paths(found: &[Found]) -> Vec<PathBuf> {
        found.iter().map(|f| f.snap.path.clone()).collect()
    }

    #[test]
    fn round_trip_and_cleanup() {
        let (tmp, dir, root) = scratch("round-trip");
        let (a, b, gone, other) = (root.join("a.py"), root.join("b.py"), root.join("gone.py"), tmp.join("elsewhere.py"));
        std::fs::write(&a, "saved\r\n").unwrap();
        std::fs::write(&b, "old\n").unwrap();
        let e = epoch_in(&dir);
        write_in(&dir, &root, &a, "saved\n", e).unwrap();
        write_in(&dir, &root, &b, "new\n", e).unwrap();
        write_in(&dir, &root, &gone, "only here\n", e).unwrap();
        write_in(&dir, &tmp, &other, "x", e).unwrap();
        let pending = after_crash(&dir, &root);
        assert_eq!(paths(&pending), vec![b.clone(), gone.clone()]);
        assert_eq!(pending[0].snap.text, "new\n");
        // The copy that matched the disk is gone; the one of another project stays.
        assert!(!file_for(&dir, std::process::id(), &a).exists());
        assert!(file_for(&dir, std::process::id(), &other).exists());
        remove_in(&dir, &b);
        assert_eq!(after_crash(&dir, &root).len(), 1);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn saving_or_closing_removes_the_copies() {
        // Typed, copied, typed more and saved (or closed) before the next copy: the older
        // copy must not come back over the saved file.
        let (tmp, dir, root) = scratch("save-close");
        let (a, b) = (root.join("a.py"), root.join("b.py"));
        let e = epoch_in(&dir);
        write_in(&dir, &root, &a, "abc\n", e).unwrap();
        write_in(&dir, &root, &b, "xyz\n", e).unwrap();
        std::fs::write(&a, "abcd\n").unwrap();
        forget_in(&dir, &a);
        assert_eq!(paths(&after_crash(&dir, &root)), vec![b.clone()]);
        // A copy taken before the save is not written after it.
        assert!(!write_in(&dir, &root, &a, "abc\n", e).unwrap());
        assert_eq!(paths(&after_crash(&dir, &root)), vec![b.clone()]);
        forget_all_in(&dir);
        assert!(after_crash(&dir, &root).is_empty());
        // Edits after that are copied again.
        assert!(write_in(&dir, &root, &a, "abcde\n", epoch_in(&dir)).unwrap());
        assert_eq!(after_crash(&dir, &root).len(), 1);
        forget_all_in(&dir);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_copy_equal_to_the_files_text_in_its_encoding_is_not_offered() {
        let (tmp, dir, root) = scratch("encoding");
        let (c, d) = (root.join("c.py"), root.join("d.py"));
        let (bytes, _, _) = brisk_text::encoding::encoding_rs::WINDOWS_1251.encode("# \u{43f}\u{440}\u{438}\u{432}\u{435}\u{442}\r\n");
        std::fs::write(&c, &bytes).unwrap();
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice(b"x = 1\n");
        std::fs::write(&d, &bom).unwrap();
        let e = epoch_in(&dir);
        // cp1251 is what non-UTF-8 files are read as on a Russian system only.
        let legacy_ok = brisk_text::encoding::system_legacy() == brisk_text::encoding::encoding_rs::WINDOWS_1251;
        write_in(&dir, &root, &c, "# \u{43f}\u{440}\u{438}\u{432}\u{435}\u{442}\n", e).unwrap();
        write_in(&dir, &root, &d, "x = 1\n", e).unwrap();
        let left = paths(&after_crash(&dir, &root));
        assert!(!left.contains(&d), "{left:?}");
        if legacy_ok {
            assert!(left.is_empty(), "{left:?}");
        }
        forget_all_in(&dir);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn only_copies_of_this_root_whose_window_is_gone() {
        let (tmp, dir, root) = scratch("owners");
        let sub = root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let f = sub.join("f.py");
        std::fs::write(&f, "disk\n").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let put = |owner_root: &Path, pid: u32, text: &str| {
            let snap = Snapshot { path: f.clone(), text: text.into(), at: 1, root: owner_root.to_path_buf(), pid };
            std::fs::write(file_for(&dir, pid, &f), serde_json::to_vec(&snap).unwrap()).unwrap();
        };
        // A window of the folder below (pid 7) and one of this root (pid 8), both running.
        put(&sub, 7, "sub window\n");
        put(&root, 8, "root window\n");
        assert!(pending_for(&dir, &root, 1, |_| true).is_empty());
        // Both gone: only this root's copy is taken; the sub window's waits for its own root.
        let found = pending_for(&dir, &root, 1, |_| false);
        assert_eq!(found.iter().map(|f| f.snap.text.as_str()).collect::<Vec<_>>(), ["root window\n"]);
        assert_eq!(pending_for(&dir, &sub, 1, |_| false).len(), 1);
        // Copies from before owners were recorded go to any window holding the file.
        let old = Snapshot { path: f.clone(), text: "old format\n".into(), at: 1, root: PathBuf::new(), pid: 0 };
        let mut json = serde_json::to_value(&old).unwrap();
        json.as_object_mut().unwrap().retain(|k, _| k != "root" && k != "pid");
        std::fs::write(dir.join("0000000000000001.json"), serde_json::to_vec(&json).unwrap()).unwrap();
        assert_eq!(pending_for(&dir, &root, 1, |_| false).len(), 2);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn copies_are_offered_once() {
        let (tmp, dir, root) = scratch("once");
        let (a, gone) = (root.join("a.py"), root.join("gone.py"));
        std::fs::write(&a, "disk\n").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let put = |path: &Path, pid: u32, text: &str| {
            let snap = Snapshot { path: path.to_path_buf(), text: text.into(), at: 1, root: root.clone(), pid };
            std::fs::write(file_for(&dir, pid, path), serde_json::to_vec(&snap).unwrap()).unwrap();
        };
        put(&a, 5, "mine\n");
        put(&gone, 5, "lost file\n");
        let found = after_crash(&dir, &root);
        assert_eq!(paths(&found), vec![a.clone(), gone.clone()]);
        // `a` is put back and taken over by this window; `gone` is kept aside, named.
        claim_in(&dir, &root, &found[0], epoch_in(&dir));
        let kept = keep_in(&dir, &found[1]).unwrap();
        assert_eq!(kept, kept_dir(&dir).join("gone.py"));
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "lost file\n");
        // While this window runs, nothing is offered; the next start (this window gone)
        // offers only the copy it took over, and the kept file is not offered at all.
        assert!(pending_for(&dir, &root, std::process::id(), |_| true).is_empty());
        assert_eq!(paths(&after_crash(&dir, &root)), vec![a.clone()]);
        // A second kept copy of the same name is numbered.
        let again = Found { snap: found[1].snap.clone(), file: dir.join("none.json") };
        assert_eq!(keep_in(&dir, &again).unwrap(), kept_dir(&dir).join("gone (2).py"));
        forget_all_in(&dir);
        assert!(after_crash(&dir, &root).is_empty());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
