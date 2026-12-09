//! `DATABASE_URL` in the project's `.env` files: the data source a project already describes,
//! offered when the Database tool window has none.

use crate::{DataSource, Driver};
use std::path::{Path, PathBuf};

/// Files read, in order; the first one with a usable URL wins.
pub const ENV_FILES: &[&str] = &[".env", ".env.local", ".env.development", ".env.dev", ".flaskenv"];
/// Variable names, in order of preference.
pub const URL_VARS: &[&str] = &["DATABASE_URL", "SQLALCHEMY_DATABASE_URI", "POSTGRES_URL", "DB_URL"];

/// A data source found in a `.env` file.
#[derive(Clone, Debug, PartialEq)]
pub struct EnvSource {
    pub file: PathBuf,
    pub var: String,
    pub source: DataSource,
    pub password: Option<String>,
}

/// The value of `var` in the text of a `.env` file: `export`, quotes and trailing comments are
/// handled; `${OTHER}` references are not expanded (such a URL is skipped).
pub fn env_value(text: &str, var: &str) -> Option<String> {
    for line in text.lines() {
        let l = line.trim();
        let l = l.strip_prefix("export ").map(str::trim_start).unwrap_or(l);
        let Some((k, v)) = l.split_once('=') else { continue };
        if k.trim() != var {
            continue;
        }
        let v = v.trim();
        let v = match v.chars().next() {
            Some(q @ ('"' | '\'')) => v[1..].split(q).next().unwrap_or(""),
            _ => v.split(" #").next().unwrap_or(v).trim(),
        };
        return Some(v.to_string());
    }
    None
}

/// The id of the data source found in `file` (relative to the project) under `var`: the same
/// on every open, so its consoles and its saved copy are found again.
pub fn env_id(file: &str, var: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in file.bytes().chain([b'|']).chain(var.bytes()) {
        h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
    }
    format!("env-{h:016x}")
}

/// The first database URL in the project's `.env` files, as a data source named after it.
pub fn find_env_source(root: &Path) -> Option<EnvSource> {
    for f in ENV_FILES {
        let path = root.join(f);
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        for var in URL_VARS {
            let Some(url) = env_value(&text, var) else { continue };
            if url.contains("${") {
                continue;
            }
            let mut ds = DataSource::new(Driver::Postgres);
            let Some(password) = ds.apply_url(&url) else { continue };
            ds.name = format!("{} ({var})", ds.display_name());
            ds.id = env_id(f, var);
            return Some(EnvSource { file: path, var: var.to_string(), source: ds, password });
        }
    }
    None
}
