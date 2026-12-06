//! Workspace trust. A project folder can carry executables and configuration that run code:
//! `node_modules` tools (Biome, TypeScript, ESLint and its config, Prettier and its config),
//! ruff and ty in a committed virtual environment, a `run.json` that names an interpreter or a
//! Before launch command, a `.git/config` with hooks or an fsmonitor. Until the user trusts the
//! folder, Brisk runs in restricted mode: tool finders skip everything the project provides
//! (PATH, bundled and downloaded tools still work) and actions that start the project's code
//! ask first.
//!
//! One window is one process, so restricted mode is a process-wide switch, set when the window
//! opens its project. The list of trusted folders lives in Brisk's settings folder, never in
//! the project.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static RESTRICTED: AtomicBool = AtomicBool::new(false);

/// Whether this window's project is not trusted: nothing it provides may run.
pub fn restricted() -> bool {
    RESTRICTED.load(Ordering::Relaxed)
}

pub fn set_restricted(on: bool) {
    RESTRICTED.store(on, Ordering::Relaxed);
}

fn store() -> PathBuf {
    crate::dirs::config_dir().join("trusted-projects.json")
}

/// How a folder is compared: separators unified, no trailing separator, case-folded on
/// Windows.
fn key(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let s = s.trim_end_matches('/');
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.to_string()
    }
}

fn load(file: &Path) -> Option<Vec<String>> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// Whether `root` or a folder above it is trusted, by the list in `file`.
fn trusted_in(file: &Path, root: &Path) -> bool {
    let k = key(root);
    load(file).unwrap_or_default().iter().any(|t| k == *t || k.strip_prefix(t.as_str()).is_some_and(|rest| rest.starts_with('/')))
}

fn add_in(file: &Path, roots: &[&Path]) -> std::io::Result<()> {
    let mut list = load(file).unwrap_or_default();
    for r in roots {
        let k = key(r);
        if !k.is_empty() && !list.contains(&k) {
            list.push(k);
        }
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&list).map_err(std::io::Error::other)?)?;
    std::fs::rename(&tmp, file)
}

pub fn is_trusted(root: &Path) -> bool {
    trusted_in(&store(), root)
}

pub fn trust(root: &Path) -> std::io::Result<()> {
    add_in(&store(), &[root])
}

/// The first time a version with trust runs, the projects the user already worked in are
/// trusted: they were opened before Brisk asked. Later projects are asked about.
pub fn migrate(known: &[PathBuf]) {
    let file = store();
    if file.exists() {
        return;
    }
    let roots: Vec<&Path> = known.iter().map(PathBuf::as_path).collect();
    let _ = add_in(&file, &roots);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusted_folders_and_their_subfolders() {
        let dir = std::env::temp_dir().join(format!("brisk-trust-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("trusted.json");
        assert!(!trusted_in(&file, Path::new("/work/app")));
        add_in(&file, &[Path::new("/work/app/")]).unwrap();
        assert!(trusted_in(&file, Path::new("/work/app")));
        assert!(trusted_in(&file, Path::new("/work/app/sub")));
        assert!(!trusted_in(&file, Path::new("/work/app2")));
        assert!(!trusted_in(&file, Path::new("/work")));
        add_in(&file, &[Path::new("/work/app")]).unwrap();
        assert_eq!(load(&file).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
