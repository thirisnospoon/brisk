use std::path::Path;

/// A rename is already atomic here; the caller copies the permissions and renames.
pub fn replace_file(_: &Path, _: &Path) -> bool {
    false
}

/// No trash can is used yet: the item is deleted.
pub fn to_trash(p: &Path) -> std::io::Result<()> {
    if p.is_dir() {
        std::fs::remove_dir_all(p)
    } else {
        std::fs::remove_file(p)
    }
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    a == b
}

pub const PATH_LIST_SEP: &str = ":";
