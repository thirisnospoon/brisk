//! Brisk's persistent indexes. UI-free.
//!
//! - [`SymbolIndex`]: the project's classes, functions and module-level names for Search
//!   Everywhere, Go to Class and Go to Symbol, together with the project's file list. It is
//!   one file in Brisk's cache folder, read back with mmap when the project opens again, so
//!   Search Everywhere works before the project has been walked or parsed. Strings are
//!   interned in one pool and the records are flat arrays of fixed size, so loading reads
//!   nothing but a header and a checksum.
//! - [`TrigramIndex`]: which files contain which three-byte sequences, so Find in Files reads
//!   only the files that can match instead of every file of a monorepo.
//! - [`env`]: the classes and functions of an environment's packages, one index per
//!   site-packages folder shared by the projects that use it, rebuilt when what is installed
//!   changes.
//! - [`usages`]: approximate usage counts of Python definitions, for the editor's "N usages".
//! - [`imports`]: the modules of the project and of the packages an unresolved name can be
//!   imported from, ranked for Alt+Enter.
//!
//! An index file that is missing, damaged or from an older format is not an error: it is
//! built again, as on the first open.

pub mod env;
pub mod imports;
mod store;
mod symbols;
mod trigram;
pub mod usages;

pub use symbols::{Stamp, Sym, SymKind, SymbolIndex};
pub use trigram::{plan, Plan, TrigramIndex};

use std::path::{Path, PathBuf};

/// Where Brisk keeps its indexes: `BRISK_INDEX_DIR` if set; the portable `data` folder's
/// `index`; else the per-user cache, `%LOCALAPPDATA%\Brisk\index` on Windows and
/// `$XDG_CACHE_HOME/brisk/index` (`~/.cache/brisk/index`) elsewhere. Never the project.
pub fn cache_dir() -> PathBuf {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(d) = var("BRISK_INDEX_DIR") {
        return d;
    }
    if let Some(p) = brisk_platform::dirs::portable() {
        return p.join("index");
    }
    if cfg!(windows) {
        if let Some(d) = var("LOCALAPPDATA") {
            return d.join("Brisk").join("index");
        }
    } else if let Some(d) = var("XDG_CACHE_HOME") {
        return d.join("brisk").join("index");
    }
    match brisk_platform::dirs::home() {
        Some(h) if !cfg!(windows) => h.join(".cache").join("brisk").join("index"),
        _ => brisk_platform::dirs::config_dir().join("index"),
    }
}

/// The file in `cache_dir` that holds the index `kind` (`symbols`, `trigrams`) of the project
/// at `root`: one name per project folder, so projects never share a file.
pub fn cache_file(cache_dir: &Path, root: &Path, kind: &str) -> PathBuf {
    let key = root.to_string_lossy().replace('\\', "/");
    let key = if cfg!(windows) { key.to_lowercase() } else { key };
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).take(40).collect();
    cache_dir.join(format!("{name}-{:016x}.{kind}", store::hash(key.as_bytes())))
}
