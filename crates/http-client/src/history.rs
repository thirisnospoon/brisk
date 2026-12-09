//! The last responses, kept so they can be opened again after a restart: one JSON file per
//! response and an `index.json` listing them (newest first) in a folder the caller picks
//! (the project's `.litebrisk-ide/http-responses`). Only the newest [`KEEP`] stay.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const KEEP: usize = 50;
const INDEX: &str = "index.json";
/// A body longer than this is saved cut.
const MAX_SAVED_BODY: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Saved {
    /// Milliseconds since the epoch when the request was sent; also the file name.
    pub id: u64,
    /// The `.http` file, relative to the project.
    pub file: String,
    /// The request's line in it.
    pub line: usize,
    pub title: String,
    pub method: String,
    pub url: String,
    pub status: Option<u16>,
    pub reason: String,
    /// The request failed: why (no status then).
    pub error: Option<String>,
    pub elapsed_ms: u64,
    /// Body size in bytes as received.
    pub size: usize,
    pub request_headers: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    /// Empty in the index; the body as text (lossy for binary bodies) when loaded.
    pub body: Vec<u8>,
}

fn pairs(v: &[(String, String)]) -> Value {
    Value::Array(v.iter().map(|(k, v)| json!([k, v])).collect())
}

fn from_pairs(v: Option<&Value>) -> Vec<(String, String)> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    let p = p.as_array()?;
                    Some((p.first()?.as_str()?.to_string(), p.get(1)?.as_str()?.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

impl Saved {
    fn meta(&self) -> Value {
        json!({
            "id": self.id, "file": self.file, "line": self.line, "title": self.title, "method": self.method, "url": self.url,
            "status": self.status, "reason": self.reason, "error": self.error, "elapsed_ms": self.elapsed_ms, "size": self.size,
        })
    }

    fn full(&self) -> Value {
        let mut v = self.meta();
        let body = &self.body[..self.body.len().min(MAX_SAVED_BODY)];
        v["request_headers"] = pairs(&self.request_headers);
        v["headers"] = pairs(&self.headers);
        v["body"] = Value::String(String::from_utf8_lossy(body).into_owned());
        v
    }

    fn from_json(v: &Value) -> Option<Saved> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
        Some(Saved {
            id: v.get("id")?.as_u64()?,
            file: s("file"),
            line: n("line") as usize,
            title: s("title"),
            method: s("method"),
            url: s("url"),
            status: v.get("status").and_then(Value::as_u64).and_then(|s| u16::try_from(s).ok()),
            reason: s("reason"),
            error: v.get("error").and_then(Value::as_str).map(str::to_string),
            elapsed_ms: n("elapsed_ms"),
            size: n("size") as usize,
            request_headers: from_pairs(v.get("request_headers")),
            headers: from_pairs(v.get("headers")),
            body: v.get("body").and_then(Value::as_str).map(|b| b.as_bytes().to_vec()).unwrap_or_default(),
        })
    }
}

/// The file is written whole or not at all: a temp file, flushed to disk before it is renamed
/// over the old one (unflushed, a crash after the rename could leave an empty index).
fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(data).and_then(|_| f.sync_all())?;
    drop(f);
    std::fs::rename(&tmp, path)
}

fn entry_path(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id}.json"))
}

/// The saved responses, newest first, without headers and bodies.
pub fn index(dir: &Path) -> Vec<Saved> {
    std::fs::read_to_string(dir.join(INDEX))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.as_array().map(|a| a.iter().filter_map(Saved::from_json).collect()))
        .unwrap_or_default()
}

/// One saved response in full.
pub fn load(dir: &Path, id: u64) -> Result<Saved, String> {
    let path = entry_path(dir, id);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("Cannot read the saved response: {e}"))?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("The saved response is damaged: {e}"))?;
    Saved::from_json(&v).ok_or_else(|| "The saved response is damaged".to_string())
}

/// Keeps the folder out of git: saved requests carry the secrets substituted from
/// `http-client.private.env.json` and the responses may hold tokens.
const GITIGNORE: &str = "# Saved HTTP responses: they can hold secrets. Never commit them.\n*\n";

/// Save a response and drop the oldest past [`KEEP`].
pub fn save(dir: &Path, s: &Saved) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let ignore = dir.join(".gitignore");
    if std::fs::read_to_string(&ignore).ok().as_deref() != Some(GITIGNORE) {
        std::fs::write(&ignore, GITIGNORE)?;
    }
    let full = serde_json::to_vec(&s.full()).map_err(std::io::Error::other)?;
    write_atomic(&entry_path(dir, s.id), &full)?;
    let mut list = index(dir);
    list.retain(|x| x.id != s.id);
    list.insert(0, s.clone());
    for old in list.iter().skip(KEEP) {
        let _ = std::fs::remove_file(entry_path(dir, old.id));
    }
    list.truncate(KEEP);
    let idx = Value::Array(list.iter().map(Saved::meta).collect());
    write_atomic(&dir.join(INDEX), serde_json::to_string_pretty(&idx).map_err(std::io::Error::other)?.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_index_load_and_prune() {
        let dir = std::env::temp_dir().join(format!("litebrisk-http-hist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for i in 0..(KEEP as u64 + 3) {
            let s = Saved {
                id: 1000 + i,
                file: "api/requests.http".into(),
                line: 3,
                title: format!("GET /items/{i}"),
                method: "GET".into(),
                url: format!("http://x/items/{i}"),
                status: Some(200),
                reason: "OK".into(),
                headers: vec![("Content-Type".into(), "application/json".into())],
                body: format!("{{\"i\": {i}}}").into_bytes(),
                size: 9,
                ..Default::default()
            };
            save(&dir, &s).unwrap();
        }
        let idx = index(&dir);
        assert_eq!(idx.len(), KEEP);
        assert_eq!(idx[0].id, 1000 + KEEP as u64 + 2);
        assert!(idx[0].body.is_empty() && idx[0].headers.is_empty());
        assert!(!entry_path(&dir, 1000).exists() && !entry_path(&dir, 1002).exists() && entry_path(&dir, 1003).exists());
        let s = load(&dir, idx[0].id).unwrap();
        assert_eq!(s.headers[0].1, "application/json");
        assert_eq!(s.body, format!("{{\"i\": {}}}", KEEP + 2).into_bytes());
        let e = Saved { id: 5, error: Some("Cannot connect".into()), ..Default::default() };
        save(&dir, &e).unwrap();
        assert_eq!(load(&dir, 5).unwrap().error.as_deref(), Some("Cannot connect"));
        assert!(load(&dir, 6).is_err());
        // Saved secrets stay out of git.
        assert_eq!(std::fs::read_to_string(dir.join(".gitignore")).unwrap(), GITIGNORE);
        assert!(GITIGNORE.lines().any(|l| l == "*"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
