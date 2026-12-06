//! Text tools in the spirit of Notepad++: Edit › Insert Sequence… and Edit › Convert
//! Selection (Base64, URL, JSON, string escapes, hashes). The conversions are plain functions
//! on one piece of text; the editor runs them per caret as one undo step.

use super::Editor;
use gpui::Context;
use std::fmt::Write as _;

/// One conversion of the selected text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conversion {
    Base64Encode,
    Base64Decode,
    UrlEncode,
    UrlDecode,
    JsonPretty,
    JsonMinify,
    PythonEscape,
    PythonUnescape,
    JsonEscape,
    JsonUnescape,
    Md5,
    Sha256,
}

impl Conversion {
    pub const ALL: [Conversion; 12] = [
        Conversion::Base64Encode,
        Conversion::Base64Decode,
        Conversion::UrlEncode,
        Conversion::UrlDecode,
        Conversion::JsonPretty,
        Conversion::JsonMinify,
        Conversion::PythonEscape,
        Conversion::PythonUnescape,
        Conversion::JsonEscape,
        Conversion::JsonUnescape,
        Conversion::Md5,
        Conversion::Sha256,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Conversion::Base64Encode => "Base64 Encode",
            Conversion::Base64Decode => "Base64 Decode",
            Conversion::UrlEncode => "URL Encode",
            Conversion::UrlDecode => "URL Decode",
            Conversion::JsonPretty => "JSON Pretty Print",
            Conversion::JsonMinify => "JSON Minify",
            Conversion::PythonEscape => "Escape as Python String",
            Conversion::PythonUnescape => "Unescape Python String",
            Conversion::JsonEscape => "Escape as JSON String",
            Conversion::JsonUnescape => "Unescape JSON String",
            Conversion::Md5 => "Copy MD5",
            Conversion::Sha256 => "Copy SHA-256",
        }
    }

    /// The hashes go to the clipboard and leave the text alone.
    pub fn copies(self) -> bool {
        matches!(self, Conversion::Md5 | Conversion::Sha256)
    }

    /// Convert one piece of text; `Err` is a short reason and nothing should change.
    pub fn apply(self, s: &str) -> Result<String, String> {
        match self {
            Conversion::Base64Encode => Ok(base64_encode(s.as_bytes())),
            Conversion::Base64Decode => {
                let bytes = base64_decode(s)?;
                String::from_utf8(bytes).map_err(|_| "The decoded bytes are not UTF-8 text".into())
            }
            Conversion::UrlEncode => Ok(url_encode(s)),
            Conversion::UrlDecode => url_decode(s),
            Conversion::JsonPretty => json(s, true),
            Conversion::JsonMinify => json(s, false),
            Conversion::PythonEscape => Ok(python_escape(s)),
            Conversion::PythonUnescape => python_unescape(s),
            Conversion::JsonEscape => {
                let q = serde_json::to_string(s).unwrap_or_default();
                Ok(q[1..q.len() - 1].to_string())
            }
            Conversion::JsonUnescape => {
                let t = s.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(s);
                serde_json::from_str::<String>(&format!("\"{t}\"")).map_err(|e| format!("Not a JSON string: {}", short_json_error(&e)))
            }
            Conversion::Md5 => {
                use md5::Digest;
                Ok(hex(&md5::Md5::digest(s.as_bytes())))
            }
            Conversion::Sha256 => {
                use sha2::Digest;
                Ok(hex(&sha2::Sha256::digest(s.as_bytes())))
            }
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Standard or URL-safe Base64, padding optional, whitespace ignored.
pub fn base64_decode(s: &str) -> Result<Vec<u8>, String> {
    let bad = || "Not valid Base64".to_string();
    let mut vals = Vec::with_capacity(s.len());
    let mut pad = 0;
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace()) {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => {
                pad += 1;
                continue;
            }
            _ => return Err(bad()),
        };
        if pad > 0 {
            return Err(bad());
        }
        vals.push(v as u32);
    }
    if vals.len() % 4 == 1 || pad > 2 || (pad > 0 && (vals.len() + pad) % 4 != 0) {
        return Err(bad());
    }
    let mut out = Vec::with_capacity(vals.len() * 3 / 4);
    for c in vals.chunks(4) {
        let n = c.iter().enumerate().fold(0u32, |n, (i, v)| n | v << (18 - 6 * i));
        out.push((n >> 16) as u8);
        if c.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if c.len() > 3 {
            out.push(n as u8);
        }
    }
    Ok(out)
}

/// Percent-encoding of everything but the unreserved characters (RFC 3986), as
/// `urllib.parse.quote(s, safe="")` does.
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// `%XX` and `+` (a space, as in a query string).
pub fn url_decode(s: &str) -> Result<String, String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let h = b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
                out.push(h.ok_or_else(|| format!("Bad escape at {}: not %XX", i + 1))?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| "The decoded bytes are not UTF-8 text".into())
}

fn short_json_error(e: &serde_json::Error) -> String {
    format!("{} at line {} column {}", e.to_string().split(" at line").next().unwrap_or_default(), e.line(), e.column())
}

/// Pretty (4 spaces) or minified JSON; key order is kept.
fn json(s: &str, pretty: bool) -> Result<String, String> {
    let v: serde_json::Value = serde_json::from_str(s).map_err(|e| format!("Not valid JSON: {}", short_json_error(&e)))?;
    if !pretty {
        return Ok(v.to_string());
    }
    let mut buf = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, fmt);
    serde::Serialize::serialize(&v, &mut ser).map_err(|e| e.to_string())?;
    Ok(String::from_utf8(buf).unwrap_or_default())
}

/// The inside of a Python string literal: backslash, both quotes and control characters.
pub fn python_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                let _ = write!(out, "\\x{:02x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

/// Python's escapes: `\n \t \r \\ \' \" \a \b \f \v \0`, octal, `\xNN`, `\uXXXX`,
/// `\UXXXXXXXX` and a backslash before a newline. Unknown escapes stay as they are, as in Python.
pub fn python_unescape(s: &str) -> Result<String, String> {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(e) = it.next() else { return Err("Ends with a lone backslash".into()) };
        let mut hex_n = |n: usize, what: &str| -> Result<char, String> {
            let h: String = (0..n).filter_map(|_| it.next()).collect();
            u32::from_str_radix(&h, 16).ok().filter(|_| h.len() == n).and_then(char::from_u32).ok_or_else(|| format!("Bad \\{what} escape: \\{what}{h}"))
        };
        match e {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            'a' => out.push('\x07'),
            'b' => out.push('\x08'),
            'f' => out.push('\x0c'),
            'v' => out.push('\x0b'),
            '\\' | '\'' | '"' => out.push(e),
            '\n' => {}
            'x' => out.push(hex_n(2, "x")?),
            'u' => out.push(hex_n(4, "u")?),
            'U' => out.push(hex_n(8, "U")?),
            '0'..='7' => {
                let mut n = e.to_digit(8).unwrap_or(0);
                for _ in 0..2 {
                    match it.peek().and_then(|d| d.to_digit(8)) {
                        Some(d) => {
                            n = n * 8 + d;
                            it.next();
                        }
                        None => break,
                    }
                }
                out.push(char::from_u32(n).unwrap_or('\u{fffd}'));
            }
            e => {
                out.push('\\');
                out.push(e);
            }
        }
    }
    Ok(out)
}

/// Insert Sequence: decimal or hexadecimal numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Radix {
    #[default]
    Decimal,
    Hex,
}

/// The numbers for `count` carets: `start`, `start + step`, …, zero-padded to `width`.
/// Negative numbers keep the sign before the zeros (`-05`).
pub fn sequence(start: i64, step: i64, width: usize, radix: Radix, count: usize) -> Vec<String> {
    (0..count as i64)
        .map(|i| {
            let n = start.saturating_add(step.saturating_mul(i));
            let digits = match radix {
                Radix::Decimal => n.unsigned_abs().to_string(),
                Radix::Hex => format!("{:X}", n.unsigned_abs()),
            };
            let sign = if n < 0 { "-" } else { "" };
            let pad = width.saturating_sub(sign.len() + digits.len());
            format!("{sign}{}{digits}", "0".repeat(pad))
        })
        .collect()
}

/// A number typed in the sequence popup: decimal, or hex with `0x` (always hex in Hex mode).
pub fn parse_number(s: &str, radix: Radix) -> Option<i64> {
    let s = s.trim();
    let (neg, s) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s),
    };
    let n = match (s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")), radix) {
        (Some(h), _) => i64::from_str_radix(h, 16).ok()?,
        (None, Radix::Hex) => i64::from_str_radix(s, 16).ok()?,
        (None, Radix::Decimal) => s.parse().ok()?,
    };
    Some(if neg { -n } else { n })
}

impl Editor {
    /// Whether any caret has selected text (Convert Selection needs some).
    pub fn has_selected_text(&self) -> bool {
        self.buffer.selections.iter().any(|s| !s.is_empty())
    }

    /// Run `c` on every selection as one undo step. Carets without a selection are left
    /// alone. A hash changes nothing and comes back to be copied (one line per selection).
    /// If any selection cannot be converted, nothing changes and the reason comes back.
    pub fn convert_selections(&mut self, c: Conversion, cx: &mut Context<Self>) -> Result<Option<String>, String> {
        if !self.has_selected_text() {
            return Err("Select the text to convert first".into());
        }
        let many = self.buffer.selections.iter().filter(|s| !s.is_empty()).count() > 1;
        let mut order: Vec<usize> = (0..self.buffer.selections.len()).collect();
        order.sort_by_key(|&i| self.buffer.selections[i].range().start);
        let mut out = vec![String::new(); order.len()];
        for (n, &i) in order.iter().enumerate() {
            let s = self.buffer.selections[i];
            let text = self.buffer.slice(s.range());
            if s.is_empty() {
                continue;
            }
            out[i] = c.apply(&text).map_err(|e| if many { format!("{e} (selection {})", n + 1) } else { e })?;
        }
        if c.copies() {
            let lines: Vec<&str> = order.iter().filter(|&&i| !self.buffer.selections[i].is_empty()).map(|&i| out[i].as_str()).collect();
            return Ok(Some(lines.join(
                "
",
            )));
        }
        // Empty selections keep their (empty) text, so they do not move. Nothing to change
        // (URL-encoding plain words) is no undo step.
        if order.iter().all(|&i| self.buffer.slice(self.buffer.selections[i].range()) == out[i]) {
            return Ok(None);
        }
        if self.buffer.read_only {
            return Err("The file is read-only".into());
        }
        self.buffer.replace_selections(&out, true);
        cx.notify();
        Ok(None)
    }

    /// Insert Sequence's live preview: take back the previous preview (`applied`), then put
    /// `numbers` at the carets. The last preview stays as one undo step.
    pub fn preview_sequence(&mut self, numbers: Option<&[String]>, applied: &mut bool, cx: &mut Context<Self>) {
        // Only the preview itself is taken back: after another edit (a reload, say) the last
        // undo step is that edit, and the preview stays as its own step.
        if std::mem::take(applied) && self.seq_preview == self.buffer.version() {
            self.buffer.undo();
            self.buffer.drop_redo();
        }
        if let Some(n) = numbers.filter(|n| n.len() == self.buffer.selections.len()) {
            let v = self.buffer.version();
            self.buffer.replace_selections(n, false);
            *applied = self.buffer.version() != v;
            self.seq_preview = self.buffer.version();
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Conversion as C;

    #[test]
    fn base64() {
        for (plain, enc) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy"), ("Привіт", "0J/RgNC40LLRltGC")] {
            assert_eq!(C::Base64Encode.apply(plain).unwrap(), enc);
            assert_eq!(C::Base64Decode.apply(enc).unwrap(), plain);
        }
        // Unpadded, URL-safe and wrapped input decodes too.
        assert_eq!(C::Base64Decode.apply("Zg").unwrap(), "f");
        assert_eq!(base64_decode("-_8=").unwrap(), vec![0xfb, 0xff]);
        assert_eq!(C::Base64Decode.apply("Zm9v\nYmFy").unwrap(), "foobar");
        assert!(C::Base64Decode.apply("Zm9v!").is_err());
        assert!(C::Base64Decode.apply("Z").is_err());
        assert!(C::Base64Decode.apply("Zg==Zg").is_err());
        assert_eq!(C::Base64Decode.apply("/w==").unwrap_err(), "The decoded bytes are not UTF-8 text");
    }

    #[test]
    fn url() {
        assert_eq!(C::UrlEncode.apply("a b&c=d/é~").unwrap(), "a%20b%26c%3Dd%2F%C3%A9~");
        assert_eq!(C::UrlDecode.apply("a%20b%26c%3Dd%2F%C3%A9~").unwrap(), "a b&c=d/é~");
        assert_eq!(C::UrlDecode.apply("q=a+b").unwrap(), "q=a b");
        assert!(C::UrlDecode.apply("100%").is_err());
        assert!(C::UrlDecode.apply("%zz").is_err());
    }

    #[test]
    fn json_pretty_and_minify() {
        let src = r#"{"b": 1, "a": [1, 2, {"c": null}], "s": "é"}"#;
        let pretty = C::JsonPretty.apply(src).unwrap();
        assert_eq!(
            pretty,
            "{\n    \"b\": 1,\n    \"a\": [\n        1,\n        2,\n        {\n            \"c\": null\n        }\n    ],\n    \"s\": \"é\"\n}"
        );
        assert_eq!(C::JsonMinify.apply(&pretty).unwrap(), r#"{"b":1,"a":[1,2,{"c":null}],"s":"é"}"#);
        let err = C::JsonPretty.apply("{\"a\": }").unwrap_err();
        assert!(err.starts_with("Not valid JSON: expected value at line 1 column 7"), "{err}");
    }

    #[test]
    fn python_strings() {
        let raw = "a\\b 'q' \"d\"\n\t\r\x01é";
        let esc = C::PythonEscape.apply(raw).unwrap();
        assert_eq!(esc, r#"a\\b \'q\' \"d\"\n\t\r\x01é"#);
        assert_eq!(C::PythonUnescape.apply(&esc).unwrap(), raw);
        assert_eq!(C::PythonUnescape.apply(r"Ж\U0001F600\101\0\d").unwrap(), "Ж😀A\0\\d");
        assert!(C::PythonUnescape.apply(r"\x4").is_err());
        assert!(C::PythonUnescape.apply("a\\").is_err());
    }

    #[test]
    fn json_strings() {
        let raw = "say \"hi\"\n\\ é\u{1}";
        let esc = C::JsonEscape.apply(raw).unwrap();
        assert_eq!(esc, r#"say \"hi\"\n\\ é\u0001"#);
        assert_eq!(C::JsonUnescape.apply(&esc).unwrap(), raw);
        assert_eq!(C::JsonUnescape.apply(r#""Ж""#).unwrap(), "Ж");
        assert!(C::JsonUnescape.apply(r"\q").is_err());
    }

    #[test]
    fn hashes() {
        assert_eq!(C::Md5.apply("").unwrap(), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(C::Md5.apply("abc").unwrap(), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(C::Sha256.apply("abc").unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert!(C::Md5.copies() && !C::Base64Encode.copies());
    }

    #[test]
    fn sequences() {
        assert_eq!(sequence(1, 1, 0, Radix::Decimal, 3), ["1", "2", "3"]);
        assert_eq!(sequence(8, 1, 2, Radix::Decimal, 3), ["08", "09", "10"]);
        assert_eq!(sequence(10, -5, 3, Radix::Decimal, 4), ["010", "005", "000", "-05"]);
        assert_eq!(sequence(250, 3, 4, Radix::Hex, 3), ["00FA", "00FD", "0100"]);
        assert_eq!(parse_number("0x1f", Radix::Decimal), Some(31));
        assert_eq!(parse_number("ff", Radix::Hex), Some(255));
        assert_eq!(parse_number("-3", Radix::Decimal), Some(-3));
        assert_eq!(parse_number("ff", Radix::Decimal), None);
        assert_eq!(parse_number("", Radix::Decimal), None);
    }
}
