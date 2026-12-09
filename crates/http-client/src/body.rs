//! A response body as the response view shows it: JSON pretty-printed (key order kept), text
//! and HTML as they came, binary as a note.

use crate::client::header;

/// Longer text is cut for display (the saved response keeps it whole up to its own limit).
pub const MAX_SHOWN: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Json,
    Html,
    Xml,
    Text,
    Binary,
}

impl Kind {
    /// The file extension the body would have (for highlighting it like a file).
    pub fn ext(self) -> &'static str {
        match self {
            Kind::Json => "json",
            Kind::Html => "html",
            Kind::Xml => "xml",
            Kind::Text | Kind::Binary => "txt",
        }
    }
}

pub fn kind(headers: &[(String, String)], body: &[u8]) -> Kind {
    let ct = header(headers, "content-type").unwrap_or("").to_ascii_lowercase();
    let ct = ct.split(';').next().unwrap_or("").trim();
    if ct.contains("json") {
        return Kind::Json;
    }
    if ct == "text/html" || ct == "application/xhtml+xml" {
        return Kind::Html;
    }
    if ct.ends_with("/xml") || ct.ends_with("+xml") {
        return Kind::Xml;
    }
    if ct.starts_with("text/") || ct.contains("javascript") || ct.contains("x-www-form-urlencoded") {
        return Kind::Text;
    }
    if ct.starts_with("image/")
        || ct.starts_with("audio/")
        || ct.starts_with("video/")
        || ct == "application/octet-stream"
        || ct == "application/pdf"
        || ct.contains("zip")
    {
        return Kind::Binary;
    }
    // No or unknown type: look at the bytes.
    let head = &body[..body.len().min(1024)];
    if std::str::from_utf8(head).is_err() && String::from_utf8_lossy(head).chars().filter(|c| *c == '\u{fffd}').count() > 2 {
        return Kind::Binary;
    }
    let t = String::from_utf8_lossy(head);
    let t = t.trim_start();
    if (t.starts_with('{') || t.starts_with('[')) && serde_json::from_slice::<serde_json::Value>(body).is_ok() {
        Kind::Json
    } else if t.to_ascii_lowercase().starts_with("<!doctype html") || t.to_ascii_lowercase().starts_with("<html") {
        Kind::Html
    } else {
        Kind::Text
    }
}

/// The body's text for display, and its kind.
pub fn display(headers: &[(String, String)], body: &[u8]) -> (Kind, String) {
    let k = kind(headers, body);
    let text = match k {
        Kind::Binary => format!("Binary content, {} ({})", size(body.len()), header(headers, "content-type").unwrap_or("no Content-Type")),
        Kind::Json => match serde_json::from_slice::<serde_json::Value>(body) {
            Ok(v) => serde_json::to_string_pretty(&v).unwrap_or_default(),
            Err(_) => String::from_utf8_lossy(body).into_owned(),
        },
        _ => String::from_utf8_lossy(body).into_owned(),
    };
    let text = text.replace("\r\n", "\n");
    if text.len() > MAX_SHOWN {
        let mut cut = MAX_SHOWN;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        return (k, format!("{}\n\n… cut at {}", &text[..cut], size(MAX_SHOWN)));
    }
    (k, text)
}

/// "512 B", "1.5 KB", "3.2 MB".
pub fn size(n: usize) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
    }
}

/// "85 ms", "1.24 s".
pub fn took(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        format!("{:.2} s", ms as f64 / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(ct: &str) -> Vec<(String, String)> {
        vec![("Content-Type".into(), ct.into())]
    }

    #[test]
    fn kinds_and_pretty_json() {
        let (k, t) = display(&h("application/json; charset=utf-8"), br#"{"b":1,"a":[true,null]}"#);
        assert_eq!(k, Kind::Json);
        assert_eq!(t, "{\n  \"b\": 1,\n  \"a\": [\n    true,\n    null\n  ]\n}");
        assert_eq!(kind(&h("application/problem+json"), b"{}"), Kind::Json);
        assert_eq!(kind(&[], b" [1, 2]"), Kind::Json);
        assert_eq!(kind(&[], b"<!DOCTYPE html><p>"), Kind::Html);
        assert_eq!(kind(&h("text/html"), b"x"), Kind::Html);
        assert_eq!(kind(&h("application/xml"), b"<a/>"), Kind::Xml);
        assert_eq!(kind(&h("image/png"), b"\x89PNG"), Kind::Binary);
        assert_eq!(kind(&[], &[0xff, 0xfe, 0xfd, 0x00, 0x81, 0x82]), Kind::Binary);
        assert_eq!(display(&h("application/json"), b"{broken").1, "{broken");
        assert_eq!(display(&h("text/plain"), b"a\r\nb").1, "a\nb");
    }

    #[test]
    fn sizes_and_times() {
        assert_eq!(size(10), "10 B");
        assert_eq!(size(1536), "1.5 KB");
        assert_eq!(size(3 * 1024 * 1024), "3.0 MB");
        assert_eq!(took(85), "85 ms");
        assert_eq!(took(1240), "1.24 s");
    }
}
