//! `{{name}}` variables: the file's own `@name = value`, the environments of
//! `http-client.env.json` and `http-client.private.env.json` next to the file, and the dynamic
//! ones (`{{$uuid}}`, `{{$timestamp}}`, `{{$isoTimestamp}}`, `{{$randomInt}}`).
//!
//! A file variable wins over the environment's; the private file's value wins over the public
//! one's. `$shared` in either file is part of every environment.

use crate::parse::FileVar;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

pub const ENV_FILE: &str = "http-client.env.json";
pub const PRIVATE_ENV_FILE: &str = "http-client.private.env.json";
const SHARED: &str = "$shared";
/// A variable whose value uses another variable is expanded at most this deep.
const MAX_DEPTH: usize = 8;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Envs {
    /// The environments' names, in the public file's order, then those only in the private one.
    pub names: Vec<String>,
    vars: BTreeMap<String, BTreeMap<String, String>>,
    shared: BTreeMap<String, String>,
    /// Files that could not be read as JSON, with why.
    pub errors: Vec<String>,
}

fn value_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

impl Envs {
    /// The environment files in `dir`. Missing files are no error.
    pub fn load(dir: &Path) -> Envs {
        let mut envs = Envs::default();
        for f in [ENV_FILE, PRIVATE_ENV_FILE] {
            let path = dir.join(f);
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            match serde_json::from_str::<Value>(&text) {
                Ok(Value::Object(m)) => envs.add(m),
                Ok(_) => envs.errors.push(format!("{f}: expected an object of environments")),
                Err(e) => envs.errors.push(format!("{f}: {e}")),
            }
        }
        envs
    }

    fn add(&mut self, m: serde_json::Map<String, Value>) {
        for (env, vars) in m {
            let Value::Object(vars) = vars else { continue };
            let target = if env == SHARED {
                &mut self.shared
            } else {
                if !self.names.contains(&env) {
                    self.names.push(env.clone());
                }
                self.vars.entry(env).or_default()
            };
            for (k, v) in vars {
                target.insert(k, value_text(&v));
            }
        }
    }

    pub fn get(&self, env: Option<&str>, name: &str) -> Option<&str> {
        env.and_then(|e| self.vars.get(e)).and_then(|m| m.get(name)).or_else(|| self.shared.get(name)).map(String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty() && self.shared.is_empty()
    }
}

/// The variables visible to a request.
pub struct Scope<'a> {
    pub file: &'a [FileVar],
    /// File variables on lines before this one count (the request's line).
    pub before_line: usize,
    pub envs: &'a Envs,
    pub env: Option<&'a str>,
}

impl Scope<'_> {
    fn raw(&self, name: &str) -> Option<String> {
        if let Some(v) = self.file.iter().rev().find(|v| v.name == name && v.line < self.before_line) {
            return Some(v.value.clone());
        }
        if let Some(v) = self.envs.get(self.env, name) {
            return Some(v.to_string());
        }
        dynamic(name)
    }

    /// `text` with every `{{name}}` replaced. Names that resolve nowhere are an error that
    /// lists them, so nothing half-filled is sent.
    pub fn substitute(&self, text: &str) -> Result<String, String> {
        let mut missing = Vec::new();
        let out = self.expand(text, 0, &mut missing);
        if missing.is_empty() {
            Ok(out)
        } else {
            missing.dedup();
            let env = match self.env {
                Some(e) => format!(" in environment '{e}'"),
                None if self.envs.names.is_empty() => String::new(),
                None => " (no environment is selected)".to_string(),
            };
            Err(format!(
                "Unresolved variable{} {}{env}",
                if missing.len() > 1 { "s" } else { "" },
                missing.iter().map(|m| format!("{{{{{m}}}}}")).collect::<Vec<_>>().join(", ")
            ))
        }
    }

    fn expand(&self, text: &str, depth: usize, missing: &mut Vec<String>) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(open) = rest.find("{{") {
            out.push_str(&rest[..open]);
            let after = &rest[open + 2..];
            let Some(close) = after.find("}}") else {
                out.push_str(&rest[open..]);
                return out;
            };
            let name = after[..close].trim();
            match self.raw(name) {
                Some(v) if depth < MAX_DEPTH && v.contains("{{") => out.push_str(&self.expand(&v, depth + 1, missing)),
                Some(v) => out.push_str(&v),
                None => {
                    missing.push(name.to_string());
                    out.push_str(&rest[open..open + 2 + close + 2]);
                }
            }
            rest = &after[close + 2..];
        }
        out.push_str(rest);
        out
    }
}

/// A random number from the clock and a counter: good enough for test data, needs no crate.
fn random_u64() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0x9e37_79b9_7f4a_7c15);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    let mut x = t ^ N.fetch_add(0x9e37_79b9_7f4a_7c15, Ordering::Relaxed);
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    x ^ (x >> 33)
}

fn uuid() -> String {
    let (a, b) = (random_u64(), random_u64());
    let b = (b & 0x3fff_ffff_ffff_ffff) | 0x8000_0000_0000_0000;
    let a = (a & 0xffff_ffff_ffff_0fff) | 0x0000_0000_0000_4000;
    format!("{:08x}-{:04x}-{:04x}-{:04x}-{:012x}", a >> 32, (a >> 16) & 0xffff, a & 0xffff, b >> 48, b & 0xffff_ffff_ffff)
}

/// Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// `2024-05-06T07:08:09.123Z` for milliseconds since the epoch.
pub fn iso_time(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let (y, m, d) = civil(secs.div_euclid(86_400));
    let s = secs.rem_euclid(86_400);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", s / 3600, s / 60 % 60, s % 60, ms % 1000)
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn dynamic(name: &str) -> Option<String> {
    Some(match name {
        "$uuid" | "$random.uuid" => uuid(),
        "$timestamp" => (now_ms() / 1000).to_string(),
        "$isoTimestamp" => iso_time(now_ms()),
        "$randomInt" | "$random.integer" => (random_u64() % 1000).to_string(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fv(name: &str, value: &str, line: usize) -> FileVar {
        FileVar { name: name.into(), value: value.into(), line }
    }

    #[test]
    fn precedence_and_nesting() {
        let mut envs = Envs::default();
        envs.add(serde_json::from_str(r#"{"dev": {"host": "localhost:8000", "port": 8000, "base": "http://{{host}}"}, "$shared": {"v": "1"}}"#).unwrap());
        envs.add(serde_json::from_str(r#"{"dev": {"token": "secret"}, "prod": {"host": "example.org"}}"#).unwrap());
        assert_eq!(envs.names, ["dev", "prod"]);
        let file = [fv("host", "file-host", 0), fv("late", "x", 10)];
        let s = Scope { file: &file, before_line: 5, envs: &envs, env: Some("dev") };
        assert_eq!(s.substitute("{{base}}/a?t={{ token }}&v={{v}}&p={{port}}").unwrap(), "http://file-host/a?t=secret&v=1&p=8000");
        assert_eq!(s.substitute("{{late}}").unwrap_err(), "Unresolved variable {{late}} in environment 'dev'");
        let s = Scope { file: &[], before_line: 5, envs: &envs, env: None };
        assert_eq!(s.substitute("{{host}} {{x}}").unwrap_err(), "Unresolved variables {{host}}, {{x}} (no environment is selected)");
        assert_eq!(s.substitute("{{v}} {{ unclosed").unwrap(), "1 {{ unclosed");
    }

    #[test]
    fn self_reference_stops() {
        let envs = Envs::default();
        let file = [fv("a", "<{{a}}>", 0)];
        let s = Scope { file: &file, before_line: 1, envs: &envs, env: None };
        let out = s.substitute("{{a}}").unwrap();
        assert!(out.starts_with("<<<<") && out.len() < 100, "{out}");
    }

    #[test]
    fn dynamic_variables() {
        let envs = Envs::default();
        let s = Scope { file: &[], before_line: 0, envs: &envs, env: None };
        let u = s.substitute("{{$uuid}}").unwrap();
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
        assert_ne!(u, s.substitute("{{$uuid}}").unwrap());
        assert!(s.substitute("{{$timestamp}}").unwrap().parse::<u64>().is_ok());
        assert_eq!(iso_time(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso_time(1_709_251_200_123), "2024-03-01T00:00:00.123Z");
    }

    #[test]
    fn env_files_on_disk() {
        let dir = std::env::temp_dir().join(format!("litebrisk-http-env-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(ENV_FILE), r#"{"local": {"host": "127.0.0.1"}}"#).unwrap();
        std::fs::write(dir.join(PRIVATE_ENV_FILE), "{ not json").unwrap();
        let e = Envs::load(&dir);
        assert_eq!(e.names, ["local"]);
        assert_eq!(e.get(Some("local"), "host"), Some("127.0.0.1"));
        assert_eq!(e.errors.len(), 1);
        assert!(e.errors[0].starts_with(PRIVATE_ENV_FILE));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
