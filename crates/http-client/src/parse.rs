//! The requests of an `.http` / `.rest` file, in JetBrains' HTTP Client format:
//!
//! ```text
//! @host = localhost:8000
//!
//! ### Create an item
//! # @name create
//! POST http://{{host}}/items?debug=1
//!     &verbose=true
//! Content-Type: application/json
//!
//! {"name": "x"}
//!
//! ###
//! GET http://{{host}}/items
//! ```
//!
//! `###` separates requests (text after it is the request's name). Before the request line:
//! comments (`#`, `//`), tags (`# @name x`, `# @no-redirect`, `# @timeout 5`,
//! `# @connection-timeout 2`) and file variables (`@name = value`). Then the request line
//! (`METHOD URL [HTTP/1.1]`, or a bare URL for GET), indented `?` / `&` lines continuing the
//! URL, headers up to the first empty line, and the body. In the body `< path` puts a file's
//! contents; response handlers (`> {% … %}`, `> file.js`), `>> file` and `<> file` lines are
//! skipped.

use std::time::Duration;

pub const METHODS: &[&str] = &["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS", "TRACE", "CONNECT"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileVar {
    pub name: String,
    pub value: String,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BodyPart {
    Text(String),
    /// `< path`: the file's bytes, the path relative to the `.http` file.
    File(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    /// The first line of the request's section (its `###`, or the first line of the file).
    pub start_line: usize,
    /// The request line, where the run mark goes.
    pub line: usize,
    /// The last line of the section.
    pub end_line: usize,
    /// From `### name` or `# @name name`.
    pub name: Option<String>,
    pub method: String,
    /// As written, variables not substituted, continuation lines joined.
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<BodyPart>,
    pub no_redirect: bool,
    pub timeout: Option<Duration>,
    pub connect_timeout: Option<Duration>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HttpFile {
    pub vars: Vec<FileVar>,
    pub requests: Vec<Request>,
}

impl Request {
    /// "GET /items" or the name: the title of the response.
    pub fn title(&self) -> String {
        match &self.name {
            Some(n) => n.clone(),
            None => format!("{} {}", self.method, short_url(&self.url)),
        }
    }
}

/// The URL without the scheme and host when it has them (`{{host}}/items` stays as it is).
fn short_url(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    if url.contains("://") {
        rest.find('/').map_or(rest, |i| &rest[i..])
    } else {
        url
    }
}

pub fn is_separator(line: &str) -> bool {
    line.starts_with("###")
}

pub fn is_comment(t: &str) -> bool {
    t.starts_with('#') || t.starts_with("//")
}

/// `@name = value` (or `@name=value`): a file variable.
pub fn file_var(t: &str) -> Option<(&str, &str)> {
    let rest = t.strip_prefix('@')?;
    let (name, value) = rest.split_once('=')?;
    let name = name.trim();
    (!name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == '.')).then_some((name, value.trim()))
}

/// A request line: the method (GET for a bare URL), the URL and the HTTP version if given.
pub fn request_line(t: &str) -> Option<(String, &str)> {
    let t = t.trim();
    let (first, rest) = t.split_once(char::is_whitespace).map_or((t, ""), |(a, b)| (a, b.trim()));
    fn url_of(s: &str) -> &str {
        match s.rsplit_once(char::is_whitespace) {
            Some((u, v)) if v.starts_with("HTTP/") => u.trim_end(),
            _ => s,
        }
    }
    if METHODS.contains(&first) {
        return (!rest.is_empty()).then(|| (first.to_string(), url_of(rest)));
    }
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || t.starts_with("{{") || t.starts_with('/') {
        return Some(("GET".to_string(), url_of(t)));
    }
    None
}

fn tag(t: &str) -> Option<(&str, &str)> {
    let rest = t.strip_prefix('#').or_else(|| t.strip_prefix("//"))?.trim_start();
    let rest = rest.strip_prefix('@')?;
    Some(rest.split_once(char::is_whitespace).map_or((rest.trim(), ""), |(a, b)| (a, b.trim())))
}

fn seconds(v: &str) -> Option<Duration> {
    let v = v.trim();
    let (n, unit) = v.find(|c: char| !c.is_ascii_digit()).map_or((v, ""), |i| (&v[..i], v[i..].trim()));
    let n: u64 = n.parse().ok()?;
    Some(match unit {
        "" | "s" => Duration::from_secs(n),
        "ms" => Duration::from_millis(n),
        "m" => Duration::from_secs(n * 60),
        _ => return None,
    })
}

/// Parse the text of an `.http` file.
pub fn parse(text: &str) -> HttpFile {
    let lines: Vec<&str> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).collect();
    let mut file = HttpFile::default();
    let mut i = 0;
    while i < lines.len() {
        let start = i;
        let mut name = None;
        if is_separator(lines[i]) {
            let n = lines[i].trim_start_matches('#').trim();
            if !n.is_empty() {
                name = Some(n.to_string());
            }
            i += 1;
        }
        let mut end = i;
        while end < lines.len() && !is_separator(lines[end]) {
            end += 1;
        }
        if let Some(r) = parse_section(&lines, start, i, end, name, &mut file.vars) {
            file.requests.push(r);
        }
        i = end;
    }
    file
}

fn parse_section(lines: &[&str], start: usize, from: usize, end: usize, mut name: Option<String>, vars: &mut Vec<FileVar>) -> Option<Request> {
    let mut req = Request { start_line: start, end_line: end.saturating_sub(1).max(start), ..Default::default() };
    let mut i = from;
    // Before the request line.
    loop {
        if i >= end {
            return None;
        }
        let t = lines[i].trim();
        if t.is_empty() {
        } else if let Some((tag, value)) = tag(t) {
            match tag {
                "name" if !value.is_empty() => name = Some(value.to_string()),
                "no-redirect" => req.no_redirect = true,
                "timeout" => req.timeout = seconds(value),
                "connection-timeout" => req.connect_timeout = seconds(value),
                _ => {}
            }
        } else if is_comment(t) {
        } else if let Some((n, v)) = file_var(t) {
            vars.push(FileVar { name: n.to_string(), value: v.to_string(), line: i });
        } else if let Some((method, url)) = request_line(t) {
            req.method = method;
            req.url = url.to_string();
            req.line = i;
            i += 1;
            break;
        } else {
            // Not a request: the section has text we do not understand; no run mark.
            return None;
        }
        i += 1;
    }
    req.name = name;
    // Indented continuation of the URL.
    while i < end {
        let l = lines[i];
        let t = l.trim();
        if l.starts_with([' ', '\t']) && (t.starts_with('?') || t.starts_with('&')) {
            req.url.push_str(t);
            i += 1;
        } else {
            break;
        }
    }
    // Headers.
    while i < end {
        let t = lines[i].trim();
        i += 1;
        if t.is_empty() {
            break;
        }
        if is_comment(t) {
            continue;
        }
        if let Some((k, v)) = t.split_once(':') {
            req.headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    // Body, without response handlers and response references.
    let mut text = String::new();
    let mut in_handler = false;
    while i < end {
        let l = lines[i];
        let t = l.trim();
        i += 1;
        if in_handler {
            in_handler = !t.contains("%}");
            continue;
        }
        if t.starts_with("> {%") {
            in_handler = !t.contains("%}");
            continue;
        }
        if t.starts_with("<> ") || t.starts_with(">> ") || t.starts_with(">>! ") || (t.starts_with("> ") && !text.is_empty() && looks_like_script(t)) {
            continue;
        }
        if let Some(path) = t.strip_prefix("< ") {
            if !text.is_empty() {
                req.body.push(BodyPart::Text(std::mem::take(&mut text)));
            }
            req.body.push(BodyPart::File(path.trim().to_string()));
            continue;
        }
        text.push_str(l);
        text.push('\n');
    }
    let trimmed = text.trim_end_matches(['\n', ' ', '\t']);
    if !trimmed.trim().is_empty() {
        req.body.push(BodyPart::Text(trimmed.to_string()));
    } else if let Some(BodyPart::Text(last)) = req.body.last_mut() {
        let t = last.trim_end_matches(['\n', ' ', '\t']).to_string();
        *last = t;
    }
    Some(req)
}

/// `> handler.js`: a response handler in a file.
fn looks_like_script(t: &str) -> bool {
    let f = t[2..].trim();
    f.ends_with(".js") && !f.contains(char::is_whitespace)
}

impl HttpFile {
    /// The request whose section holds `line`.
    pub fn request_at(&self, line: usize) -> Option<usize> {
        self.requests.iter().position(|r| r.start_line <= line && line <= r.end_line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "@host = localhost:8000\n\
                        @token = abc\n\
                        \n\
                        ### Create item\n\
                        # @no-redirect\n\
                        # @timeout 5\n\
                        POST http://{{host}}/items?debug=1\n    &verbose=true\n\
                        Content-Type: application/json\n\
                        // not a header\n\
                        Authorization: Bearer {{token}}\n\
                        \n\
                        {\"name\": \"x\"}\n\
                        \n\
                        > {%\n  client.global.set('x', 1);\n%}\n\
                        <> 2024-01-01T000000.200.json\n\
                        \n\
                        ###\n\
                        # @name list\n\
                        https://example.org/items HTTP/1.1\n\
                        \n\
                        ###\n\
                        // just a comment\n\
                        ### upload\n\
                        PUT /upload\n\
                        \n\
                        < ./data.bin\n";

    #[test]
    fn sections_requests_and_variables() {
        let f = parse(FILE);
        assert_eq!(f.vars.iter().map(|v| (v.name.as_str(), v.value.as_str())).collect::<Vec<_>>(), [("host", "localhost:8000"), ("token", "abc")]);
        assert_eq!(f.requests.len(), 3);
        let r = &f.requests[0];
        assert_eq!(r.name.as_deref(), Some("Create item"));
        assert_eq!((r.start_line, r.line), (3, 6));
        assert_eq!(r.method, "POST");
        assert_eq!(r.url, "http://{{host}}/items?debug=1&verbose=true");
        assert_eq!(r.headers, [("Content-Type".to_string(), "application/json".to_string()), ("Authorization".into(), "Bearer {{token}}".into())]);
        assert_eq!(r.body, [BodyPart::Text("{\"name\": \"x\"}".into())]);
        assert!(r.no_redirect);
        assert_eq!(r.timeout, Some(Duration::from_secs(5)));
        let r = &f.requests[1];
        assert_eq!((r.method.as_str(), r.url.as_str(), r.name.as_deref()), ("GET", "https://example.org/items", Some("list")));
        assert!(r.body.is_empty());
        let r = &f.requests[2];
        assert_eq!(r.title(), "upload");
        assert_eq!(r.body, [BodyPart::File("./data.bin".into())]);
        assert_eq!(f.request_at(7), Some(0));
        assert_eq!(f.request_at(0), None);
        assert_eq!(f.request_at(24), None, "the comment-only section has no request");
    }

    #[test]
    fn crlf_and_bare_requests() {
        let f = parse("GET http://a/b\r\nAccept: */*\r\n\r\nbody\r\n");
        assert_eq!(f.requests[0].headers, [("Accept".to_string(), "*/*".to_string())]);
        assert_eq!(f.requests[0].body, [BodyPart::Text("body".into())]);
        assert_eq!(f.requests[0].title(), "GET /b");
        assert!(parse("hello world\n").requests.is_empty());
        assert!(parse("").requests.is_empty());
    }

    #[test]
    fn request_lines() {
        assert_eq!(request_line("DELETE {{base}}/x HTTP/2"), Some(("DELETE".into(), "{{base}}/x")));
        assert_eq!(request_line("GET"), None);
        assert_eq!(request_line("{{base}}/x"), Some(("GET".into(), "{{base}}/x")));
        assert_eq!(request_line("Content-Type: x"), None);
        assert_eq!(file_var("@a.b = 1 = 2"), Some(("a.b", "1 = 2")));
        assert_eq!(file_var("@ = 1"), None);
    }
}
