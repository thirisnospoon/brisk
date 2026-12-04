//! Highlighting of `.http` files for the editor: `###` separators and comments, tags
//! (`# @name`), file variables (`@host = …`), the method and HTTP version, header names and
//! values, `{{variables}}` everywhere, and in a body JSON strings, numbers and literals.
//! Lexing starts at the separator above the visible range, so a long file costs only its
//! visible requests.

use crate::parse::{file_var, is_comment, is_separator, request_line};
use brisk_syntax::{Highlight, Span};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    BeforeRequest,
    Url,
    Headers,
    Body,
    Handler,
}

/// Spans of `text` that touch `bytes`.
pub fn highlight(text: &str, bytes: Range<usize>) -> Vec<Span> {
    let hi = bytes.end.min(text.len());
    let lo = bytes.start.min(hi);
    // The section's start: the line of the last `###` at or before the range.
    let mut start = text[..lo].rfind('\n').map_or(0, |i| i + 1);
    loop {
        if text[start..].starts_with("###") || start == 0 {
            break;
        }
        start = text[..start - 1].rfind('\n').map_or(0, |i| i + 1);
    }
    let mut out = Vec::new();
    let mut state = State::BeforeRequest;
    let mut at = start;
    while at < text.len() && at <= hi {
        let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
        let line = &text[at..end];
        let line = line.strip_suffix('\r').unwrap_or(line);
        let visible = end >= lo;
        state = lex_line(line, at, state, if visible { Some(&mut out) } else { None });
        at = end + 1;
    }
    out.retain(|s| s.range.end > lo && s.range.start < hi);
    out
}

fn push(out: &mut Option<&mut Vec<Span>>, r: Range<usize>, kind: Highlight) {
    if let Some(o) = out.as_mut() {
        if r.end > r.start {
            o.push(Span { range: r, kind });
        }
    }
}

/// `{{name}}` in `s` (at byte `base`) as constants, the text between them as `rest` (if
/// any). The spans never overlap: the editor draws them as consecutive runs.
fn vars_in(s: &str, base: usize, rest: Option<Highlight>, out: &mut Option<&mut Vec<Span>>) {
    let mut from = 0;
    while let Some(i) = s[from..].find("{{") {
        let open = from + i;
        let close = s[open..].find("}}").map_or(s.len(), |j| open + j + 2);
        if let Some(h) = rest {
            push(out, base + from..base + open, h);
        }
        push(out, base + open..base + close, Highlight::Constant);
        from = close;
    }
    if let Some(h) = rest {
        push(out, base + from..base + s.len(), h);
    }
}

fn vars(s: &str, base: usize, out: &mut Option<&mut Vec<Span>>) {
    vars_in(s, base, None, out);
}

/// Body text: JSON-ish strings, numbers and literals, and variables.
fn body(s: &str, base: usize, out: &mut Option<&mut Vec<Span>>) {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'"' {
            let st = i;
            i += 1;
            while i < b.len() && b[i] != b'"' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(b.len());
            // A key (followed by `:`) is a property, like JSON highlighting does.
            let key = s[i..].trim_start().starts_with(':');
            push(out, base + st..base + i, if key { Highlight::Property } else { Highlight::String });
            continue;
        }
        if c == b'{' && b.get(i + 1) == Some(&b'{') {
            let close = s[i..].find("}}").map_or(b.len(), |j| i + j + 2);
            push(out, base + i..base + close, Highlight::Constant);
            i = close;
            continue;
        }
        if c.is_ascii_digit() || (c == b'-' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let st = i;
            let word_start = st == 0 || !(b[st - 1].is_ascii_alphanumeric() || b[st - 1] == b'_');
            i += 1;
            while i < b.len() && (b[i].is_ascii_digit() || matches!(b[i], b'.' | b'e' | b'E' | b'+' | b'-')) {
                i += 1;
            }
            if word_start {
                push(out, base + st..base + i, Highlight::Number);
            }
            continue;
        }
        if c.is_ascii_alphabetic() {
            let st = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            if matches!(&s[st..i], "true" | "false" | "null") {
                push(out, base + st..base + i, Highlight::ConstantBuiltin);
            }
            continue;
        }
        i += 1;
    }
}

fn lex_line(line: &str, at: usize, state: State, mut out: Option<&mut Vec<Span>>) -> State {
    let t = line.trim_start();
    let ind = line.len() - t.len();
    let o = &mut out;
    if is_separator(line) {
        push(o, at..at + line.len(), Highlight::Comment);
        return State::BeforeRequest;
    }
    match state {
        State::Handler => {
            push(o, at..at + line.len(), Highlight::Comment);
            if t.contains("%}") {
                State::Body
            } else {
                State::Handler
            }
        }
        State::BeforeRequest => {
            if t.is_empty() {
                return state;
            }
            if is_comment(t) {
                let rest = t.trim_start_matches(['#', '/']).trim_start();
                let tag = rest.starts_with('@');
                push(o, at..at + line.len(), if tag { Highlight::Decorator } else { Highlight::Comment });
                return state;
            }
            if let Some((name, _)) = file_var(t) {
                let name_end = at + ind + 1 + name.len();
                push(o, at + ind..name_end, Highlight::Decorator);
                if let Some(eq) = line.find('=') {
                    vars_in(&line[eq + 1..], at + eq + 1, Some(Highlight::String), o);
                }
                return state;
            }
            if let Some((method, _)) = request_line(t) {
                let mut url_from = ind;
                if t.starts_with(method.as_str()) {
                    push(o, at + ind..at + ind + method.len(), Highlight::Keyword);
                    url_from = ind + method.len();
                }
                let version = line.rfind(" HTTP/").filter(|v| *v >= url_from);
                vars(&line[url_from..version.unwrap_or(line.len())], at + url_from, o);
                if let Some(v) = version {
                    push(o, at + v + 1..at + line.len(), Highlight::Keyword);
                }
                return State::Url;
            }
            state
        }
        State::Url | State::Headers => {
            if state == State::Url && ind > 0 && (t.starts_with('?') || t.starts_with('&')) {
                vars(line, at, o);
                return State::Url;
            }
            if t.is_empty() {
                return State::Body;
            }
            if is_comment(t) {
                push(o, at..at + line.len(), Highlight::Comment);
                return State::Headers;
            }
            if let Some(c) = line.find(':') {
                push(o, at + ind..at + c, Highlight::Property);
                vars_in(&line[c + 1..], at + c + 1, Some(Highlight::String), o);
            }
            State::Headers
        }
        State::Body => {
            if t.starts_with("> {%") {
                push(o, at..at + line.len(), Highlight::Comment);
                return if t.contains("%}") { State::Body } else { State::Handler };
            }
            if t.starts_with("<> ") || t.starts_with(">> ") || t.starts_with("> ") || t.starts_with("< ") {
                push(o, at + ind..at + ind + 2, Highlight::Operator);
                push(o, at + ind + 2..at + line.len(), Highlight::String);
                return State::Body;
            }
            body(line, at, o);
            State::Body
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<(String, Highlight)> {
        highlight(text, 0..text.len()).into_iter().map(|s| (text[s.range].to_string(), s.kind)).collect()
    }

    #[test]
    fn request_parts() {
        let k = kinds("@host = localhost\n### Make\n# @name make\nPOST http://{{host}}/x HTTP/1.1\nContent-Type: application/json\n\n{\"a\": 1, \"b\": [true, \"{{id}}\"]}\n");
        let has = |s: &str, h: Highlight| k.iter().any(|(t, x)| t == s && *x == h);
        assert!(has("@host", Highlight::Decorator), "{k:?}");
        assert!(has(" localhost", Highlight::String));
        assert!(has("### Make", Highlight::Comment));
        assert!(has("# @name make", Highlight::Decorator));
        assert!(has("POST", Highlight::Keyword));
        assert!(has("{{host}}", Highlight::Constant));
        assert!(has("HTTP/1.1", Highlight::Keyword));
        assert!(has("Content-Type", Highlight::Property));
        assert!(has("\"a\"", Highlight::Property));
        assert!(has("1", Highlight::Number));
        assert!(has("true", Highlight::ConstantBuiltin));
        assert!(has("\"{{id}}\"", Highlight::String));
    }

    #[test]
    fn spans_are_sorted_and_disjoint() {
        let text = "@id = a{{x}}b
###
POST {{host}}/i/{{id}} HTTP/1.1
X-Token: {{token}}
Y: pre {{a}} post

{\"k\": \"{{v}}\", \"n\": 1}
";
        let spans = highlight(text, 0..text.len());
        for w in spans.windows(2) {
            assert!(w[0].range.end <= w[1].range.start, "{:?} then {:?}", w[0], w[1]);
        }
        let k = kinds(text);
        assert!(k.contains(&(" pre ".to_string(), Highlight::String)) && k.contains(&("{{a}}".to_string(), Highlight::Constant)), "{k:?}");
    }

    #[test]
    fn range_starts_at_the_section() {
        let text = "###\nGET /a\nX: 1\n\nbody 1\n###\nGET /b\nY: 2\n";
        let from = text.find("Y: 2").unwrap();
        let spans = highlight(text, from..text.len());
        let got: Vec<_> = spans.iter().map(|s| (&text[s.range.clone()], s.kind)).collect();
        assert_eq!(got, [("Y", Highlight::Property), (" 2", Highlight::String)]);
        // A range in the middle of a body knows it is a body.
        let mid = text.find("body 1").unwrap();
        let got: Vec<_> = highlight(text, mid..mid + 6).iter().map(|s| (&text[s.range.clone()], s.kind)).collect();
        assert_eq!(got, [("1", Highlight::Number)]);
        assert!(highlight("", 0..0).is_empty());
        assert!(highlight("é\n", 0..3).is_empty());
    }
}
