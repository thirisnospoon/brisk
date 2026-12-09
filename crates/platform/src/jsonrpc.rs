//! The base protocol language servers (LSP) and debug adapters (DAP) speak over a child
//! process's stdio: `Content-Length: N` headers, a blank line, then N bytes of JSON. One
//! reader for both, so a peer that misbehaves (a huge or missing length, a body that is not
//! JSON) is handled the same way everywhere and never panics or aborts the IDE.

use serde_json::Value;
use std::io::{BufRead, Read, Write};

/// The largest body accepted. A bigger `Content-Length` is a broken or hostile peer: the
/// stream ends there rather than the IDE trying to allocate it.
pub const MAX_BODY: usize = 256 << 20;

/// The longest header line accepted; real ones are a few dozen bytes.
const MAX_HEADER_LINE: u64 = 8 << 10;

pub fn write_msg(w: &mut impl Write, v: &Value) -> std::io::Result<()> {
    let body = serde_json::to_vec(v)?;
    write!(w, "Content-Length: {}\r\n\r\n", body.len())?;
    w.write_all(&body)?;
    w.flush()
}

/// The next message; `Value::Null` for a body that is not JSON (skipped, the framing is
/// intact), `None` once the stream ends or loses its framing (a header line or a body over
/// the limits).
pub fn read_msg(r: &mut impl BufRead) -> Option<Value> {
    let body = read_body(r)?;
    Some(parse(&body))
}

fn read_body(r: &mut impl BufRead) -> Option<Vec<u8>> {
    let mut len = None;
    loop {
        let mut line = Vec::new();
        let n = r.by_ref().take(MAX_HEADER_LINE + 1).read_until(b'\n', &mut line).ok()?;
        if n == 0 || n as u64 > MAX_HEADER_LINE {
            return None;
        }
        let line = line.trim_ascii();
        if line.is_empty() {
            if len.is_some() {
                break;
            }
            continue;
        }
        if let Some(n) = content_length(line) {
            len = n;
        }
    }
    let len = len?;
    if len > MAX_BODY {
        return None;
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).ok()?;
    Some(body)
}

/// The value of a `Content-Length` header line: `Some(None)` when its number does not parse.
/// Stray bytes before the name (a server's stray print, the end of a body that was not
/// framed as its length said) are skipped, so the stream finds its framing again at the
/// next header instead of reading every later message out of step.
fn content_length(line: &[u8]) -> Option<Option<usize>> {
    const NAME: &[u8] = b"content-length:";
    let at = line.windows(NAME.len()).rposition(|w| w.eq_ignore_ascii_case(NAME))?;
    let value = std::str::from_utf8(&line[at + NAME.len()..]).ok().map(str::trim);
    Some(value.and_then(|v| v.parse::<usize>().ok()))
}

/// The body as JSON. Node servers (`JSON.stringify`) can send a lone UTF-16 surrogate such as
/// `"\ud800"`, which strict JSON rejects; it is read as U+FFFD instead of losing the message.
fn parse(body: &[u8]) -> Value {
    serde_json::from_slice(body).or_else(|_| serde_json::from_slice(&replace_lone_surrogates(body))).unwrap_or(Value::Null)
}

/// `\uD800`–`\uDFFF` escapes that are not a high + low pair, as `�`.
fn replace_lone_surrogates(body: &[u8]) -> Vec<u8> {
    let escape = |at: usize| -> Option<u16> {
        let hex = body.get(at..at + 6)?;
        if hex[0] != b'\\' || hex[1] != b'u' {
            return None;
        }
        u16::from_str_radix(std::str::from_utf8(&hex[2..]).ok()?, 16).ok()
    };
    let mut out = Vec::with_capacity(body.len());
    let mut i = 0;
    while i < body.len() {
        if body[i] != b'\\' {
            out.push(body[i]);
            i += 1;
            continue;
        }
        match escape(i) {
            Some(0xd800..=0xdbff) if escape(i + 6).is_some_and(|lo| (0xdc00..=0xdfff).contains(&lo)) => {
                out.extend_from_slice(&body[i..i + 12]);
                i += 12;
            }
            Some(0xd800..=0xdfff) => {
                out.extend_from_slice(b"\\ufffd");
                i += 6;
            }
            // Any other escape, `\\` included, is copied whole so its second byte is not
            // taken for the start of one.
            _ => {
                out.extend_from_slice(&body[i..(i + 2).min(body.len())]);
                i += 2;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read_all(data: &[u8]) -> Vec<Option<Value>> {
        let mut r = std::io::Cursor::new(data);
        let mut out = Vec::new();
        loop {
            let m = read_msg(&mut r);
            let end = m.is_none();
            out.push(m);
            if end {
                return out;
            }
        }
    }

    #[test]
    fn round_trip() {
        let mut buf = Vec::new();
        write_msg(&mut buf, &json!({"id": 1})).unwrap();
        write_msg(&mut buf, &json!({"id": 2})).unwrap();
        assert_eq!(read_all(&buf), [Some(json!({"id": 1})), Some(json!({"id": 2})), None]);
    }

    #[test]
    fn bad_json_is_skipped() {
        let data = b"Content-Length: 5\r\n\r\n{oops\r\nContent-Length: 2\r\n\r\n{}";
        assert_eq!(read_all(data), [Some(Value::Null), Some(json!({})), None]);
    }

    #[test]
    fn huge_length_ends_the_stream() {
        // Would try to allocate the whole length (and abort the IDE) if it were believed.
        let data = format!("Content-Length: {}\r\n\r\n{{}}", usize::MAX);
        assert_eq!(read_all(data.as_bytes()), [None]);
        let data = format!("Content-Length: {}\r\n\r\n{{}}", MAX_BODY + 1);
        assert_eq!(read_all(data.as_bytes()), [None]);
    }

    #[test]
    fn stray_bytes_before_a_header_are_skipped() {
        // A stray byte, a body shorter than its length said (its tail glued to the next
        // header), and bytes that are not UTF-8.
        let data = b"xContent-Length: 2\r\n\r\n{}junk{\"a\":1}Content-Length: 7\r\n\r\n{\"b\":2}\xff\xfeContent-Length: 2\r\n\r\n[]";
        assert_eq!(read_all(data), [Some(json!({})), Some(json!({"b": 2})), Some(json!([])), None]);
    }

    #[test]
    fn endless_header_line_ends_the_stream() {
        let data = vec![b'x'; 64 << 10];
        assert_eq!(read_all(&data), [None]);
    }

    #[test]
    fn lone_surrogates_become_replacement_characters() {
        // `%` stands for a backslash: JSON escapes, not characters of this file.
        let body = r#"{"id":1,"result":"a%ud800b%udc00c","pair":"%ud83d%ude00","esc":"%%ud800"}"#.replace('%', "\\");
        let data = [format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes(), body.as_bytes()].concat();
        let msg = read_all(&data)[0].clone().unwrap();
        assert_eq!(msg["id"], 1);
        assert_eq!(msg["result"], "a\u{fffd}b\u{fffd}c");
        assert_eq!(msg["pair"], "\u{1f600}");
        assert_eq!(msg["esc"], "\\ud800");
    }
}
