//! Cell outputs as Litebrisk IDE shows them: the richest form it can draw of each nbformat output,
//! with terminal escapes and carriage returns (progress bars) resolved.

use base64::Engine;
use serde_json::Value;

use crate::model::multiline;

#[derive(Clone, Debug, PartialEq)]
pub enum Shown {
    /// stdout, stderr (`err`), or a `text/plain` result.
    Text {
        text: String,
        err: bool,
    },
    /// An exception: `ename: evalue` and the traceback without colors.
    Error {
        head: String,
        traceback: String,
    },
    Png(Vec<u8>),
    Jpeg(Vec<u8>),
    Svg(Vec<u8>),
    Markdown(String),
    /// HTML with no plain-text form (Litebrisk IDE does not draw HTML).
    Html(String),
    /// Nothing Litebrisk IDE can show; the mime types it had.
    Other(Vec<String>),
}

/// What to draw for one output.
pub fn show(o: &Value) -> Shown {
    match o.get("output_type").and_then(Value::as_str) {
        Some("stream") => {
            let err = o.get("name").and_then(Value::as_str) == Some("stderr");
            Shown::Text { text: clean(&multiline(o.get("text").unwrap_or(&Value::Null))), err }
        }
        Some("error") => {
            let name = o.get("ename").and_then(Value::as_str).unwrap_or("Error");
            let value = o.get("evalue").and_then(Value::as_str).unwrap_or("");
            let tb: Vec<String> =
                o.get("traceback").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(clean).collect()).unwrap_or_default();
            let head = if value.is_empty() { name.to_string() } else { format!("{name}: {}", strip_ansi(value)) };
            Shown::Error { head, traceback: tb.join("\n") }
        }
        Some("display_data" | "execute_result" | "update_display_data") => {
            let Some(data) = o.get("data").and_then(Value::as_object) else { return Shown::Other(Vec::new()) };
            let b64 = |m: &str| {
                data.get(m).map(multiline).and_then(|s| base64::engine::general_purpose::STANDARD.decode(s.split_whitespace().collect::<String>()).ok())
            };
            if let Some(b) = b64("image/png") {
                return Shown::Png(b);
            }
            if let Some(b) = b64("image/jpeg") {
                return Shown::Jpeg(b);
            }
            if let Some(s) = data.get("image/svg+xml") {
                return Shown::Svg(multiline(s).into_bytes());
            }
            if let Some(s) = data.get("text/markdown") {
                return Shown::Markdown(multiline(s));
            }
            if let Some(s) = data.get("text/plain") {
                return Shown::Text { text: clean(&multiline(s)), err: false };
            }
            if let Some(s) = data.get("text/html") {
                return Shown::Html(multiline(s));
            }
            if let Some(v) = data.get("application/json") {
                return Shown::Text { text: serde_json::to_string_pretty(v).unwrap_or_default(), err: false };
            }
            Shown::Other(data.keys().cloned().collect())
        }
        _ => Shown::Other(Vec::new()),
    }
}

/// Adds an output the kernel sent to a cell's list. Consecutive text on the same stream is
/// one output, as Jupyter keeps it.
pub fn append(outputs: &mut Vec<Value>, o: Value) {
    if o.get("output_type").and_then(Value::as_str) == Some("stream") {
        if let Some(last) = outputs.last_mut().filter(|l| l.get("output_type").and_then(Value::as_str) == Some("stream") && l.get("name") == o.get("name")) {
            let text = multiline(last.get("text").unwrap_or(&Value::Null)) + &multiline(o.get("text").unwrap_or(&Value::Null));
            last["text"] = Value::String(text);
            return;
        }
    }
    outputs.push(o);
}

/// Text as a terminal would show it: no escape sequences, `\r` going back to the start of
/// the line (a progress bar ends as its last state), backspace removing a character.
pub fn clean(s: &str) -> String {
    let s = strip_ansi(s);
    if !s.contains(['\r', '\u{8}']) {
        return s;
    }
    let mut out = String::with_capacity(s.len());
    for (i, line) in s.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        let mut cur: Vec<char> = Vec::new();
        let mut col: usize = 0;
        for c in line.chars() {
            match c {
                '\r' => col = 0,
                '\u{8}' => col = col.saturating_sub(1),
                c => {
                    if col < cur.len() {
                        cur[col] = c;
                    } else {
                        cur.push(c);
                    }
                    col += 1;
                }
            }
        }
        out.extend(cur);
    }
    out
}

/// Removes terminal escape sequences (colors in tracebacks, cursor moves).
pub fn strip_ansi(s: &str) -> String {
    if !s.contains('\u{1b}') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match it.peek() {
            // CSI: parameters, then one final byte in @..~
            Some('[') => {
                it.next();
                for c in it.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            // OSC: up to BEL or ESC \
            Some(']') => {
                it.next();
                while let Some(c) = it.next() {
                    if c == '\u{7}' {
                        break;
                    }
                    if c == '\u{1b}' && it.peek() == Some(&'\\') {
                        it.next();
                        break;
                    }
                }
            }
            Some(_) => {
                it.next();
            }
            None => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn picks_the_richest_form() {
        let png = base64::engine::general_purpose::STANDARD.encode([0x89, b'P', b'N', b'G']);
        let o = json!({"output_type": "display_data", "data": {"text/plain": "<Figure>", "image/png": format!("{}\n", png)}});
        assert_eq!(show(&o), Shown::Png(vec![0x89, b'P', b'N', b'G']));
        let o = json!({"output_type": "execute_result", "data": {"text/plain": ["   a\n", "0  1"], "text/html": "<table/>"}});
        assert_eq!(show(&o), Shown::Text { text: "   a\n0  1".into(), err: false });
        let o = json!({"output_type": "display_data", "data": {"text/html": "<b>x</b>"}});
        assert_eq!(show(&o), Shown::Html("<b>x</b>".into()));
        let o = json!({"output_type": "display_data", "data": {"application/vnd.x": {}}});
        assert_eq!(show(&o), Shown::Other(vec!["application/vnd.x".into()]));
        let o = json!({"output_type": "stream", "name": "stderr", "text": "warn\n"});
        assert_eq!(show(&o), Shown::Text { text: "warn\n".into(), err: true });
    }

    #[test]
    fn errors_lose_their_colors() {
        let o = json!({"output_type": "error", "ename": "ZeroDivisionError", "evalue": "division by zero",
            "traceback": ["\u{1b}[0;31m---------\u{1b}[0m", "\u{1b}[1;32m----> 1\u{1b}[0m 1/0"]});
        assert_eq!(show(&o), Shown::Error { head: "ZeroDivisionError: division by zero".into(), traceback: "---------\n----> 1 1/0".into() });
    }

    #[test]
    fn streams_merge() {
        let mut v = Vec::new();
        append(&mut v, json!({"output_type": "stream", "name": "stdout", "text": "a\n"}));
        append(&mut v, json!({"output_type": "stream", "name": "stdout", "text": ["b\n"]}));
        append(&mut v, json!({"output_type": "stream", "name": "stderr", "text": "c\n"}));
        append(&mut v, json!({"output_type": "stream", "name": "stdout", "text": "d"}));
        assert_eq!(v.len(), 3);
        assert_eq!(v[0]["text"], "a\nb\n");
        assert_eq!(v[2]["text"], "d");
    }

    #[test]
    fn carriage_returns_and_escapes() {
        assert_eq!(clean("10%\r50%\r100%\ndone"), "100%\ndone");
        assert_eq!(clean("abc\u{8}\u{8}X"), "aXc");
        assert_eq!(clean("line\r\nnext"), "line\nnext");
        assert_eq!(strip_ansi("\u{1b}[31mred\u{1b}[0m \u{1b}]0;title\u{7}ok"), "red ok");
        assert_eq!(strip_ansi("plain"), "plain");
    }
}
