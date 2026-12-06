//! Unsaved edits that survive a crash. While an editor has edits that are not on disk, a copy
//! of its text sits in `<data dir>/recovery/`, rewritten a couple of seconds after it changes
//! and removed once the file is saved or its edits are dropped. Release builds abort on a
//! panic, so this copy is all that is left of the edits when Brisk dies; the next window that
//! opens the file's project puts them back into the editor.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub path: PathBuf,
    pub text: String,
    /// Seconds since the Unix epoch when the copy was written.
    pub at: u64,
}

pub fn dir() -> PathBuf {
    brisk_db::config_dir().join("recovery")
}

/// The copy's file name: a hash of the path, so any path maps to a short, valid name.
fn file_for(dir: &Path, path: &Path) -> PathBuf {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path.to_string_lossy().as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    dir.join(format!("{h:016x}.json"))
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Write (or replace) the copy of `path`'s unsaved text, through a temporary file so a crash
/// mid-write leaves the previous copy.
pub fn write_in(dir: &Path, path: &Path, text: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let snap = Snapshot { path: path.to_path_buf(), text: text.to_string(), at: now() };
    let file = file_for(dir, path);
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec(&snap).map_err(std::io::Error::other)?)?;
    std::fs::rename(&tmp, &file)
}

pub fn remove_in(dir: &Path, path: &Path) {
    let _ = std::fs::remove_file(file_for(dir, path));
}

/// The copies of files under `root` whose text differs from the file on disk (or whose file
/// is gone). Copies that match the disk were saved after all: they are deleted.
pub fn pending_in(dir: &Path, root: &Path) -> Vec<Snapshot> {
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
        if !snap.path.starts_with(root) {
            continue;
        }
        let on_disk = std::fs::read(&snap.path).ok().map(|b| String::from_utf8_lossy(&b).replace("\r\n", "\n"));
        if on_disk.as_deref() == Some(snap.text.replace("\r\n", "\n").as_str()) {
            let _ = std::fs::remove_file(&file);
            continue;
        }
        out.push(snap);
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_cleanup() {
        let tmp = std::env::temp_dir().join(format!("brisk-recovery-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let (dir, root) = (tmp.join("recovery"), tmp.join("proj"));
        std::fs::create_dir_all(&root).unwrap();
        let (a, b, gone, other) = (root.join("a.py"), root.join("b.py"), root.join("gone.py"), tmp.join("elsewhere.py"));
        std::fs::write(&a, "saved\r\n").unwrap();
        std::fs::write(&b, "old\n").unwrap();
        write_in(&dir, &a, "saved\n").unwrap();
        write_in(&dir, &b, "new\n").unwrap();
        write_in(&dir, &gone, "only here\n").unwrap();
        write_in(&dir, &other, "x").unwrap();
        let pending = pending_in(&dir, &root);
        let paths: Vec<_> = pending.iter().map(|s| s.path.clone()).collect();
        assert_eq!(paths, vec![b.clone(), gone.clone()]);
        assert_eq!(pending[0].text, "new\n");
        // The copy that matched the disk is gone; the one outside the project stays.
        assert!(!file_for(&dir, &a).exists());
        assert!(file_for(&dir, &other).exists());
        remove_in(&dir, &b);
        assert_eq!(pending_in(&dir, &root).len(), 1);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
