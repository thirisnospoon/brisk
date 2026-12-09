use super::Env;
use std::path::PathBuf;

/// `~/Library/Application Support/Litebrisk IDE` on macOS. Elsewhere `None`: the caller uses
/// the XDG folder.
pub fn config_dir(env: Env) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        return env("HOME").map(|h| PathBuf::from(h).join("Library").join("Application Support").join(super::NAME));
    }
    None
}

/// Where Brisk, the old name, kept its settings.
pub fn old_config_dir(env: Env) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        return env("HOME").map(|h| PathBuf::from(h).join("Library").join("Application Support").join("Brisk"));
    }
    if let Some(x) = env("XDG_CONFIG_HOME") {
        return Some(PathBuf::from(x).join("brisk"));
    }
    env("HOME").map(|h| PathBuf::from(h).join(".config").join("brisk"))
}

/// The per-user cache folder: `$XDG_CACHE_HOME/litebrisk-ide` (`~/.cache/litebrisk-ide`).
pub fn cache_dir(env: Env) -> Option<PathBuf> {
    if let Some(x) = env("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(x).join(super::DIR_NAME));
    }
    env("HOME").map(|h| PathBuf::from(h).join(".cache").join(super::DIR_NAME))
}

pub fn roaming_app_data(_: Env) -> Option<PathBuf> {
    None
}

pub fn home(env: Env) -> Option<PathBuf> {
    super::non_empty(env, "HOME")
}

pub fn roots() -> Vec<PathBuf> {
    vec![PathBuf::from("/")]
}

pub fn known_user_folders() -> Vec<PathBuf> {
    Vec::new()
}
