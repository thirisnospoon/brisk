//! The symbols of an environment's packages: the classes, functions and methods of the `.py`
//! and `.pyi` files of a site-packages folder, for Search Everywhere.
//!
//! The index is kept apart from the project's, one per site-packages folder, so projects that
//! use the same environment share it. Its file name carries a fingerprint of what is
//! installed (`name-version` of each `*.dist-info` / `*.egg-info`): after an install or
//! upgrade the fingerprint changes, and the new index is built from the one saved for the
//! earlier packages, parsing only the files whose size or modification time changed. The
//! older index is then removed.

use crate::symbols::SymbolIndex;
use brisk_project::FileList;
use std::path::{Path, PathBuf};

/// An environment's index with the file list it was built over (paths relative to `site`).
pub struct EnvIndex {
    pub site: PathBuf,
    pub files: FileList,
    pub index: SymbolIndex,
}

/// The installed distributions, `name-version` of each `*.dist-info` / `*.egg-info` folder of
/// `site`, sorted.
pub fn installed(site: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(site)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.strip_suffix(".dist-info").or_else(|| n.strip_suffix(".egg-info")).map(str::to_string)
        })
        .collect();
    out.sort();
    out
}

/// What is installed in `site`, as a number that changes with any install, upgrade or
/// removal (one folder listing).
pub fn fingerprint(site: &Path) -> u64 {
    crate::store::hash(installed(site).join("\n").as_bytes())
}

/// The kind part of the index file name: `env-<fingerprint>`.
fn kind(site: &Path) -> String {
    format!("env-{:016x}", fingerprint(site))
}

/// The `.py` and `.pyi` files under `site`, relative to it, sorted. Every file counts (a
/// virtual environment's own `.gitignore` of `*` does not apply); `__pycache__` and the
/// distributions' metadata folders are left out.
pub fn package_files(site: &Path) -> FileList {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                if name == "__pycache__" || name.ends_with(".dist-info") || name.ends_with(".egg-info") {
                    continue;
                }
                walk(root, &e.path(), out);
            } else if t.is_file() && (name.ends_with(".py") || name.ends_with(".pyi")) {
                if let Ok(rel) = e.path().strip_prefix(root) {
                    out.push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    let mut files = Vec::new();
    walk(site, site, &mut files);
    files.sort();
    FileList { root: site.to_path_buf(), files }
}

/// The index files of `site` in `cache_dir` saved for other sets of packages (their base
/// names, without the generation number).
fn others(cache_dir: &Path, site: &Path, current: &Path) -> Vec<PathBuf> {
    let probe = crate::cache_file(cache_dir, site, "env-");
    let Some(prefix) = probe.file_name().map(|n| n.to_string_lossy().into_owned()) else { return Vec::new() };
    let mut bases: Vec<PathBuf> = std::fs::read_dir(cache_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            let rest = n.strip_prefix(&prefix)?;
            // `<fingerprint>.<generation>`
            let fp = rest.split('.').next()?;
            Some(cache_dir.join(format!("{prefix}{fp}")))
        })
        .filter(|b| b != current)
        .collect();
    bases.sort();
    bases.dedup();
    bases
}

/// The index of the packages in `site`: the one saved for what is installed now, else built
/// (from an index saved for earlier packages when there is one) and saved, and the indexes
/// of earlier packages removed. None when `site` is not a folder.
pub fn load_or_build(cache_dir: &Path, site: &Path) -> Option<EnvIndex> {
    if !site.is_dir() {
        return None;
    }
    let base = crate::cache_file(cache_dir, site, &kind(site));
    if let Some(index) = SymbolIndex::load(&base) {
        let files = index.file_list(site);
        return Some(EnvIndex { site: site.to_path_buf(), files, index });
    }
    let others = others(cache_dir, site, &base);
    let old = others.iter().find_map(|b| SymbolIndex::load(b));
    let files = package_files(site);
    let index = SymbolIndex::build_defs(&files, old.as_ref());
    drop(old);
    let _ = index.save(&base);
    for b in &others {
        crate::store::remove_all(b);
    }
    Some(EnvIndex { site: site.to_path_buf(), files, index })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_once_per_set_of_packages() {
        let d = std::env::temp_dir().join(format!("brisk-env-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let site = d.join("venv/Lib/site-packages");
        let cache = d.join("cache");
        std::fs::create_dir_all(site.join("pkg/__pycache__")).unwrap();
        std::fs::create_dir_all(site.join("pkg-1.0.dist-info")).unwrap();
        std::fs::create_dir_all(&cache).unwrap();
        // A virtual environment ignores itself for Git: not for this index.
        std::fs::write(d.join("venv/.gitignore"), "*\n").unwrap();
        std::fs::write(site.join("pkg/__init__.py"), "LIMIT = 3\n\nclass Client:\n    def get(self): pass\n\ndef connect(): pass\n").unwrap();
        std::fs::write(site.join("pkg/__pycache__/x.py"), "def cached(): pass\n").unwrap();
        std::fs::write(site.join("pkg/types.pyi"), "class Stub: ...\n").unwrap();
        let names = |e: &EnvIndex| e.index.iter().map(|s| format!("{}:{}", e.files.files[s.file as usize], s.name)).collect::<Vec<_>>();

        let first = load_or_build(&cache, &site).unwrap();
        assert_eq!(names(&first), ["pkg/__init__.py:Client", "pkg/__init__.py:get", "pkg/__init__.py:connect", "pkg/types.pyi:Stub"]);
        assert!(!first.index.is_mapped());
        drop(first);
        // Read back, not built.
        let again = load_or_build(&cache, &site).unwrap();
        assert!(again.index.is_mapped());
        assert_eq!(again.files.files, ["pkg/__init__.py", "pkg/types.pyi"]);
        drop(again);

        // A new package: a new index, the old one goes.
        std::fs::create_dir_all(site.join("extra-2.0.dist-info")).unwrap();
        std::fs::write(site.join("extra.py"), "def helper(): pass\n").unwrap();
        let after = load_or_build(&cache, &site).unwrap();
        assert!(names(&after).contains(&"extra.py:helper".to_string()));
        drop(after);
        let kinds: Vec<String> = std::fs::read_dir(&cache).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(kinds.len(), 1, "{kinds:?}");
        assert!(load_or_build(&cache, &d.join("missing")).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
}
