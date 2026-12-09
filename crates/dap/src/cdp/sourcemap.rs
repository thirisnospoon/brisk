//! Source maps (version 3) and the project file behind a script URL. Breakpoints in an
//! original file (`App.vue`, `main.ts`) become positions in the code the browser runs, and
//! the paused frames' positions become lines of the original files again.

use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Mapping {
    gen_line: u32,
    gen_col: u32,
    src: u32,
    line: u32,
    col: u32,
}

#[derive(Clone, Debug, Default)]
pub struct SourceMap {
    /// Each source's URL, resolved against the map's URL and `sourceRoot`.
    pub sources: Vec<String>,
    /// Sorted by generated position.
    mappings: Vec<Mapping>,
}

fn vlq_digit(c: u8) -> Option<i64> {
    Some(match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    } as i64)
}

/// The numbers of one `mappings` segment.
fn vlq(seg: &str) -> Option<Vec<i64>> {
    let mut out = Vec::new();
    let (mut value, mut shift) = (0i64, 0);
    for c in seg.bytes() {
        let d = vlq_digit(c)?;
        value += (d & 31) << shift;
        if d & 32 != 0 {
            shift += 5;
            if shift > 60 {
                return None;
            }
        } else {
            out.push(if value & 1 == 1 { -(value >> 1) } else { value >> 1 });
            value = 0;
            shift = 0;
        }
    }
    (shift == 0).then_some(out)
}

/// `base` joined with a relative or absolute URL (`../a.js`, `/src/a.js`, `webpack://…`).
pub fn join_url(base: &str, rel: &str) -> String {
    if rel.contains("://") || rel.starts_with("data:") || rel.starts_with("webpack:") {
        return rel.to_string();
    }
    let (origin, path) = match base.find("://") {
        Some(i) => {
            let after = &base[i + 3..];
            let slash = after.find('/').map_or(base.len(), |s| i + 3 + s);
            (&base[..slash], &base[slash..])
        }
        None => ("", base),
    };
    let path = path.split(['?', '#']).next().unwrap_or("");
    let mut parts: Vec<&str> = if rel.starts_with('/') {
        Vec::new()
    } else {
        let dir = &path[..path.rfind('/').map_or(0, |i| i + 1)];
        dir.split('/').filter(|s| !s.is_empty()).collect()
    };
    // A Windows drive (`file:///C:/x`) stays the first part.
    for p in rel.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                if parts.len() > 1 || parts.first().is_some_and(|f| !f.ends_with(':')) {
                    parts.pop();
                }
            }
            p => parts.push(p),
        }
    }
    format!("{origin}/{}", parts.join("/"))
}

impl SourceMap {
    /// A map's JSON, with `url` (where it came from) to resolve its sources against.
    pub fn parse(json: &str, url: &str) -> Option<SourceMap> {
        let v: Value = serde_json::from_str(json).ok()?;
        let root = v.get("sourceRoot").and_then(Value::as_str).unwrap_or("");
        let base = if root.is_empty() {
            url.to_string()
        } else {
            let r = if root.ends_with('/') { root.to_string() } else { format!("{root}/") };
            join_url(url, &r)
        };
        let sources = v.get("sources")?.as_array()?.iter().map(|s| join_url(&base, s.as_str().unwrap_or(""))).collect();
        let mut mappings = Vec::new();
        let (mut src, mut line, mut col) = (0i64, 0i64, 0i64);
        for (gen_line, l) in v.get("mappings")?.as_str()?.split(';').enumerate() {
            let mut gen_col = 0i64;
            for seg in l.split(',').filter(|s| !s.is_empty()) {
                let n = vlq(seg)?;
                gen_col += *n.first()?;
                if n.len() >= 4 {
                    src += n[1];
                    line += n[2];
                    col += n[3];
                    if gen_col >= 0 && src >= 0 && line >= 0 && col >= 0 {
                        mappings.push(Mapping { gen_line: gen_line as u32, gen_col: gen_col as u32, src: src as u32, line: line as u32, col: col as u32 });
                    }
                }
            }
        }
        mappings.sort();
        Some(SourceMap { sources, mappings })
    }

    /// The original (source index, line, column) of a generated position, all 0-based.
    pub fn original(&self, line: u32, col: u32) -> Option<(usize, u32, u32)> {
        let i = self.mappings.partition_point(|m| (m.gen_line, m.gen_col) <= (line, col));
        let m = if i > 0 && self.mappings[i - 1].gen_line == line {
            self.mappings[i - 1]
        } else {
            // Before the line's first mapping: that mapping.
            *self.mappings.get(i).filter(|m| m.gen_line == line)?
        };
        Some((m.src as usize, m.line, m.col))
    }

    /// Where the original `line` of source `src` starts in the generated code (the first
    /// mapped position of the line, or of the next mapped line within a few), and the
    /// original line it is on.
    pub fn generated(&self, src: usize, line: u32) -> Option<(u32, u32, u32)> {
        (line..line + 4).find_map(|l| {
            self.mappings.iter().filter(|m| m.src as usize == src && m.line == l).min_by_key(|m| (m.gen_line, m.gen_col)).map(|m| (m.gen_line, m.gen_col, l))
        })
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn decode_base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = match c {
            b'-' => 62,
            b'_' => 63,
            c => vlq_digit(c)? as u32,
        };
        acc = acc << 6 | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The text of a `data:` URL (an inline source map).
pub fn data_url(url: &str) -> Option<String> {
    let rest = url.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    if meta.ends_with(";base64") {
        String::from_utf8(decode_base64(data)?).ok()
    } else {
        Some(percent_decode(data))
    }
}

/// The local file a script or source URL stands for, if it is in the project (or is a
/// `file:` URL): `http://localhost:5173/src/App.vue?t=1` and `webpack://app/./src/App.vue`
/// both give `<root>/src/App.vue`. `exists` says which candidates are files.
pub fn local_file(url: &str, root: &Path, exists: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let url = url.split(['?', '#']).next().unwrap_or(url);
    let native = |p: &str| -> PathBuf {
        let p = percent_decode(p);
        // `/C:/x` on Windows.
        let p = if p.len() > 2 && p.starts_with('/') && p.as_bytes()[2] == b':' { p[1..].to_string() } else { p };
        PathBuf::from(if cfg!(windows) { p.replace('/', "\\") } else { p })
    };
    let in_root = |rel: &str| -> Option<PathBuf> {
        let rel = percent_decode(rel.trim_start_matches("./").trim_start_matches('/'));
        if rel.is_empty() || rel.split('/').any(|s| s == "..") {
            return None;
        }
        let p = rel.split('/').fold(root.to_path_buf(), |p, s| p.join(s));
        exists(&p).then_some(p)
    };
    if let Some(p) = url.strip_prefix("file://") {
        let p = native(p);
        return exists(&p).then_some(p);
    }
    if let Some(rest) = url.strip_prefix("webpack://") {
        // `webpack://name/./src/a.js`, `webpack:///src/a.js`: the path after the name.
        let path = rest.split_once('/').map_or("", |(_, p)| p);
        return in_root(path);
    }
    if let Some(i) = url.find("://") {
        let after = &url[i + 3..];
        let path = after.find('/').map_or("", |s| &after[s..]);
        // Vite serves files outside its root as `/@fs/<absolute path>`.
        if let Some(abs) = path.strip_prefix("/@fs") {
            let p = native(abs);
            return exists(&p).then_some(p);
        }
        return in_root(path);
    }
    let p = PathBuf::from(url);
    if p.is_absolute() {
        return exists(&p).then_some(p);
    }
    in_root(url)
}

/// A key for comparing paths (case-insensitive on Windows).
pub fn path_key(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mappings() {
        // `function f(){}` in a.ts lines 0..=2 compiled to one line; from the source-map spec
        // examples: AAAA = [0,0,0,0], ACAA = [0,1,0,0], etc.
        let json = r#"{"version":3,"sources":["a.ts","b.ts"],"sourceRoot":"","mappings":"AAAA,SAAS;AACT,IAAI;ACEA","names":[]}"#;
        let m = SourceMap::parse(json, "http://localhost:5173/src/a.js.map").unwrap();
        assert_eq!(m.sources, ["http://localhost:5173/src/a.ts", "http://localhost:5173/src/b.ts"]);
        // Line 0: col 0 → a.ts 0:0, col 9 → a.ts 0:9.
        assert_eq!(m.original(0, 0), Some((0, 0, 0)));
        assert_eq!(m.original(0, 12), Some((0, 0, 9)));
        // Line 1: col 0 → a.ts 1:0 (C = +1 line), col 4 → a.ts 1:4.
        assert_eq!(m.original(1, 5), Some((0, 1, 4)));
        // Line 2: b.ts (C: source +1) line 3 (E: line +2), column 4.
        assert_eq!(m.original(2, 0), Some((1, 3, 4)));
        assert_eq!(m.original(5, 0), None);
        assert_eq!(m.generated(0, 1), Some((1, 0, 1)));
        // Line 2 of a.ts has no code: the next line with some (none in a.ts).
        assert_eq!(m.generated(0, 2), None);
        assert_eq!(m.generated(1, 2), Some((2, 0, 3)));
        assert_eq!(vlq("2HwcqxB"), Some(vec![123, 456, 789]));
        assert_eq!(vlq("D"), Some(vec![-1]));
    }

    #[test]
    fn urls() {
        assert_eq!(join_url("http://h:1/a/b/c.js.map", "../x.ts"), "http://h:1/a/x.ts");
        assert_eq!(join_url("http://h:1/a/b/c.js.map", "/src/x.ts"), "http://h:1/src/x.ts");
        assert_eq!(join_url("file:///C:/p/dist/a.js.map", "../src/a.ts"), "file:///C:/p/src/a.ts");
        assert_eq!(join_url("http://h/a.js", "webpack://app/./src/x.js"), "webpack://app/./src/x.js");
        assert_eq!(data_url("data:application/json;charset=utf-8;base64,eyJhIjoxfQ==").as_deref(), Some("{\"a\":1}"));
        assert_eq!(data_url("data:application/json,%7B%7D").as_deref(), Some("{}"));

        let root = Path::new(if cfg!(windows) { r"C:\p" } else { "/p" });
        let files = [root.join("src").join("App.vue"), root.join("main.js")];
        let exists = |p: &Path| files.iter().any(|f| f == p);
        let want = Some(root.join("src").join("App.vue"));
        assert_eq!(local_file("http://localhost:5173/src/App.vue?t=123", root, &exists), want);
        assert_eq!(local_file("webpack://app/./src/App.vue", root, &exists), want);
        assert_eq!(local_file("webpack:///src/App.vue", root, &exists), want);
        assert_eq!(local_file("http://localhost:5173/main.js", root, &exists), Some(root.join("main.js")));
        assert_eq!(local_file("http://localhost:5173/node_modules/x.js", root, &exists), None);
        assert_eq!(local_file("http://localhost:5173/../etc/x", root, &exists), None);
        if cfg!(windows) {
            assert_eq!(local_file("file:///C:/p/src/App.vue", root, &exists), want);
            assert_eq!(local_file("http://localhost:5173/@fs/C:/p/main.js", root, &exists), Some(root.join("main.js")));
            assert_eq!(path_key(Path::new(r"C:\P\Src")), "c:/p/src");
        }
    }
}
