//! Classes, ids and custom properties (CSS variables) between stylesheets and markup, read
//! from the text without a language server: their definitions (`.card` and `#main` in a
//! selector, `--accent:` in a declaration) and their uses (`class="card"`, `className`,
//! `id="main"`, `clsx("card")`, `var(--accent)`, `@apply card`). Stylesheets are CSS, SCSS,
//! Sass and Less files and `<style>` blocks of HTML, Vue, Svelte and Astro files; markup is
//! HTML, those component files and JSX / TSX.

use std::ops::Range;
use std::path::Path;

/// What a name is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Class,
    Id,
    Var,
}

impl Kind {
    /// The name as CSS writes it: `.card`, `#main`, `--accent`.
    pub fn show(self, name: &str) -> String {
        match self {
            Kind::Class => format!(".{name}"),
            Kind::Id => format!("#{name}"),
            Kind::Var => name.to_string(),
        }
    }
}

/// A name in a text: its kind, whether this place defines or uses it, and its bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub kind: Kind,
    pub name: String,
    pub def: bool,
    pub range: Range<usize>,
}

/// How a file is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    /// CSS (and Sass / SCSS / Less, with `//` comments when `line_comments`).
    Style { line_comments: bool },
    /// Markup with `<style>` blocks (HTML and component files).
    Page,
    /// JSX / TSX and plain JS: only attributes and class helper calls.
    Script,
}

pub fn file_kind(path: &Path) -> Option<FileKind> {
    let name = path.file_name()?.to_str()?;
    if name.ends_with(".min.css") {
        return None;
    }
    Some(match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "css" | "pcss" | "postcss" => FileKind::Style { line_comments: false },
        "scss" | "sass" | "less" | "styl" => FileKind::Style { line_comments: true },
        "html" | "htm" | "vue" | "svelte" | "astro" => FileKind::Page,
        "jsx" | "tsx" | "js" | "mjs" => FileKind::Script,
        _ => return None,
    })
}

/// Every class, id and custom property defined or used in `text`, in order.
pub fn hits(kind: FileKind, text: &str) -> Vec<Hit> {
    let mut out = Vec::new();
    match kind {
        FileKind::Style { line_comments } => style_hits(text, 0, line_comments, &mut out),
        FileKind::Page => {
            for r in style_blocks(text) {
                style_hits(&text[r.clone()], r.start, true, &mut out);
            }
            markup_hits(text, &mut out);
        }
        FileKind::Script => markup_hits(text, &mut out),
    }
    out.sort_by_key(|h| h.range.start);
    out.dedup_by(|a, b| a.range == b.range);
    out
}

/// The hit under (or just before) byte `at`.
pub fn hit_at(kind: FileKind, text: &str, at: usize) -> Option<Hit> {
    hits(kind, text).into_iter().find(|h| h.range.start <= at && at <= h.range.end)
}

/// A file's hits, read from disk (None for other files and files over 1 MB).
pub fn scan_file(path: &Path) -> Option<Vec<Hit>> {
    let kind = file_kind(path)?;
    if std::fs::metadata(path).ok()?.len() > 1 << 20 {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    Some(hits(kind, &text))
}

/// The byte ranges of the contents of `<style>` elements.
pub fn style_blocks(text: &str) -> Vec<Range<usize>> {
    let lower = text.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = lower[from..].find("<style") {
        let open = from + i;
        let after = lower.as_bytes().get(open + 6).copied().unwrap_or(b'>');
        let Some(gt) = lower[open..].find('>') else { break };
        if !(after == b'>' || after.is_ascii_whitespace()) {
            from = open + 6;
            continue;
        }
        let start = open + gt + 1;
        let end = lower[start..].find("</style").map_or(text.len(), |e| start + e);
        out.push(start..end);
        from = end;
    }
    out
}

/// `text` with comments and strings blanked (same bytes, spaces), so offsets still match.
fn mask(text: &str, line_comments: bool) -> Vec<u8> {
    let b = text.as_bytes();
    let mut out = b.to_vec();
    let mut i = 0;
    let blank = |out: &mut Vec<u8>, r: Range<usize>| {
        for c in &mut out[r] {
            if *c != b'\n' {
                *c = b' ';
            }
        }
    };
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let end = text[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2);
                blank(&mut out, i..end);
                i = end;
            }
            // `//` starts a comment in Sass and Less, but not in `url(http://…)`.
            b'/' if line_comments && b.get(i + 1) == Some(&b'/') && (i == 0 || b[i - 1] != b':') => {
                let end = text[i..].find('\n').map_or(b.len(), |e| i + e);
                blank(&mut out, i..end);
                i = end;
            }
            q @ (b'"' | b'\'') => {
                let mut j = i + 1;
                while j < b.len() && b[j] != q && b[j] != b'\n' {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
                let end = (j + 1).min(b.len());
                blank(&mut out, i + 1..end.saturating_sub(1).max(i + 1));
                i = end;
            }
            _ => i += 1,
        }
    }
    out
}

fn is_name_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c == b'-' || c == b'\\' || c >= 0x80
}

/// A CSS identifier (with `\` escapes, as Tailwind's `.md\:flex`) from byte `i`: its end and
/// its value.
fn ident(b: &[u8], mut i: usize) -> (usize, String) {
    let mut name = Vec::new();
    while i < b.len() {
        let c = b[i];
        if c == b'\\' && i + 1 < b.len() {
            name.push(b[i + 1]);
            i += 2;
        } else if c.is_ascii_alphanumeric() || c == b'-' || c == b'_' || c >= 0x80 {
            name.push(c);
            i += 1;
        } else {
            break;
        }
    }
    (i, String::from_utf8_lossy(&name).into_owned())
}

fn style_hits(text: &str, base: usize, line_comments: bool, out: &mut Vec<Hit>) {
    let b = mask(text, line_comments);
    let mut start = 0;
    let mut i = 0;
    let push = |out: &mut Vec<Hit>, kind, name: String, def, r: Range<usize>| {
        if !name.is_empty() {
            out.push(Hit { kind, name, def, range: base + r.start..base + r.end });
        }
    };
    while i <= b.len() {
        let end = i == b.len();
        let c = if end { b';' } else { b[i] };
        // SCSS interpolation `#{…}` is part of the statement, not a block.
        if c == b'{' && i > 0 && b[i - 1] == b'#' {
            i += 1;
            continue;
        }
        if matches!(c, b'{' | b';' | b'}') {
            let seg = start..i;
            let s = &b[seg.clone()];
            let lead = s.iter().position(|c| !c.is_ascii_whitespace()).unwrap_or(s.len());
            let body = &s[lead..];
            let at = seg.start + lead;
            if c == b'{' && !body.starts_with(b"@") && !looks_like_declaration(body) {
                // A selector: its classes and ids.
                let mut k = 0;
                while k < body.len() {
                    let ch = body[k];
                    if (ch == b'.' || ch == b'#') && k + 1 < body.len() && is_name_start(body[k + 1]) {
                        let (e, name) = ident(body, k + 1);
                        let kind = if ch == b'.' { Kind::Class } else { Kind::Id };
                        push(out, kind, name, true, at + k + 1..at + e);
                        k = e;
                    } else {
                        k += 1;
                    }
                }
            } else {
                if body.starts_with(b"--") {
                    let (e, name) = ident(body, 0);
                    if body[e..].iter().find(|c| !c.is_ascii_whitespace()) == Some(&b':') {
                        push(out, Kind::Var, name, true, at..at + e);
                    }
                }
                if let Some(rest) = body.strip_prefix(b"@apply") {
                    // Tailwind's `@apply a b;`: uses of those classes.
                    let mut k = 0;
                    while k < rest.len() {
                        if rest[k].is_ascii_whitespace() {
                            k += 1;
                            continue;
                        }
                        let s = k;
                        while k < rest.len() && !rest[k].is_ascii_whitespace() {
                            k += 1;
                        }
                        let tok = String::from_utf8_lossy(&rest[s..k]).into_owned();
                        if tok != "!important" {
                            push(out, Kind::Class, tok, false, at + 6 + s..at + 6 + k);
                        }
                    }
                }
            }
            // `var(--x)` anywhere in the statement.
            let mut from = 0;
            while let Some(p) = find(&b[seg.clone()][from..], b"var(") {
                let mut k = seg.start + from + p + 4;
                while k < b.len() && b[k].is_ascii_whitespace() {
                    k += 1;
                }
                if b[k..].starts_with(b"--") {
                    let (e, name) = ident(&b, k);
                    push(out, Kind::Var, name, false, k..e);
                }
                from += p + 4;
            }
            start = i + 1;
        }
        i += 1;
    }
}

/// A nested-looking `{` that belongs to a declaration (`--x: { … }` in old custom property
/// sets, `font: { family: … }` in SCSS): a name, then `:` followed by a space or the end.
fn looks_like_declaration(s: &[u8]) -> bool {
    let (e, name) = ident(s, 0);
    !name.is_empty() && s.get(e) == Some(&b':') && s.get(e + 1).is_none_or(|c| c.is_ascii_whitespace())
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Functions whose string arguments are class lists (clsx, classnames, tailwind-merge, …).
const CLASS_FNS: [&str; 8] = ["clsx", "cn", "classNames", "classnames", "cx", "twMerge", "twJoin", "cva"];

fn markup_hits(text: &str, out: &mut Vec<Hit>) {
    for (r, kind) in class_values(text) {
        tokens(text, r, kind, out);
    }
    // `var(--x)` in inline styles and style objects.
    let b = text.as_bytes();
    let mut from = 0;
    while let Some(p) = text[from..].find("var(--") {
        let k = from + p + 4;
        let (e, name) = ident(b, k);
        out.push(Hit { kind: Kind::Var, name, def: false, range: k..e });
        from = e.max(k + 1);
    }
}

/// The class-list strings of a markup text and what they hold: the values of `class`,
/// `className` and `id` attributes (also `className={"…"}` and template literals) and the
/// string arguments of class helper calls.
pub fn class_values(text: &str) -> Vec<(Range<usize>, Kind)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_alphabetic() || (i > 0 && (b[i - 1].is_ascii_alphanumeric() || matches!(b[i - 1], b'-' | b':' | b'.' | b'_' | b'@'))) {
            i += 1;
            continue;
        }
        let (e, word) = ident(b, i);
        let kind = match word.as_str() {
            "class" | "className" | "class:list" => Some(Kind::Class),
            "id" => Some(Kind::Id),
            _ => None,
        };
        if let Some(kind) = kind {
            let mut k = e;
            while k < b.len() && b[k].is_ascii_whitespace() {
                k += 1;
            }
            if b.get(k) == Some(&b'=') {
                k += 1;
                while k < b.len() && b[k].is_ascii_whitespace() {
                    k += 1;
                }
                // `className={"a"}` / `className={`a ${b}`}`.
                let braced = b.get(k) == Some(&b'{');
                if braced {
                    k += 1;
                    while k < b.len() && b[k].is_ascii_whitespace() {
                        k += 1;
                    }
                }
                if let Some(&q) = b.get(k).filter(|q| matches!(q, b'"' | b'\'' | b'`')) {
                    let end = text[k + 1..].find(q as char).map_or(b.len(), |p| k + 1 + p);
                    out.push((k + 1..end, kind));
                    i = end;
                    continue;
                }
            }
        } else if CLASS_FNS.contains(&word.as_str()) && b.get(e) == Some(&b'(') {
            // The strings among the call's arguments, up to its closing parenthesis.
            let mut depth = 0;
            let mut k = e;
            while k < b.len() {
                match b[k] {
                    b'(' | b'[' | b'{' => depth += 1,
                    b')' | b']' | b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    q @ (b'"' | b'\'' | b'`') => {
                        let end = text[k + 1..].find(q as char).map_or(b.len(), |p| k + 1 + p);
                        out.push((k + 1..end, Kind::Class));
                        k = end;
                    }
                    _ => {}
                }
                k += 1;
            }
            i = k;
            continue;
        }
        i = e.max(i + 1);
    }
    out
}

/// The class-list value (and its kind) that byte `at` is in, for completion: the range of
/// the word being typed there, which may be empty.
pub fn class_word_at(text: &str, at: usize) -> Option<(Kind, Range<usize>)> {
    let (r, kind) = class_values(text).into_iter().find(|(r, _)| r.start <= at && at <= r.end)?;
    let v = &text.as_bytes()[r.clone()];
    let rel = at - r.start;
    let s = v[..rel].iter().rposition(|c| c.is_ascii_whitespace()).map_or(0, |p| p + 1);
    let e = v[rel..].iter().position(|c| c.is_ascii_whitespace()).map_or(v.len(), |p| rel + p);
    // Inside `${…}` of a template literal it is code, not a class.
    let before = &text[r.start..at];
    if before.rfind("${").is_some_and(|o| before[o..].find('}').is_none()) {
        return None;
    }
    Some((kind, r.start + s..r.start + e))
}

fn tokens(text: &str, r: Range<usize>, kind: Kind, out: &mut Vec<Hit>) {
    let v = &text[r.clone()];
    let b = v.as_bytes();
    let mut k = 0;
    let mut depth = 0;
    while k < b.len() {
        // Template parts (`${…}`, `{{ … }}`) are code, not classes.
        if b[k] == b'{' {
            depth += 1;
            k += 1;
            continue;
        }
        if b[k] == b'}' {
            depth -= 1;
            k += 1;
            continue;
        }
        if b[k].is_ascii_whitespace() || depth > 0 {
            k += 1;
            continue;
        }
        let s = k;
        while k < b.len() && !b[k].is_ascii_whitespace() && b[k] != b'{' && b[k] != b'}' && b[k] != b'$' {
            k += 1;
        }
        if k == s {
            k += 1;
            continue;
        }
        let tok = &v[s..k];
        if tok.chars().all(|c| !c.is_control()) && !tok.contains(['"', '\'', '<', '>', '=', '(', ')']) {
            out.push(Hit { kind, name: tok.to_string(), def: false, range: r.start + s..r.start + k });
        }
    }
}

/// The custom property name being typed after `var(` at byte `at` (for completion): the
/// range from its `--`. None elsewhere.
pub fn var_word_at(text: &str, at: usize) -> Option<Range<usize>> {
    let before = &text[..at];
    let open = before.rfind("var(")?;
    let typed = before[open + 4..].trim_start();
    if !typed.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return None;
    }
    Some(at - typed.len()..at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(kind: FileKind, text: &str) -> Vec<String> {
        hits(kind, text)
            .iter()
            .map(|h| format!("{}{}{}", if h.def { "def " } else { "" }, h.kind.show(&h.name), if text[h.range.clone()] == h.name { "" } else { "*" }))
            .collect()
    }

    #[test]
    fn stylesheets() {
        let css = ":root { --accent: #f00; }\n/* .nope */\n.card, a.card:hover > #main .x\\:y { color: var(--accent); width: 1.5em; background: #fff; content: \".no\"; }\n@media (min-width: 10px) { .wide { margin: 0 } }\n@keyframes k { 50.5% { opacity: 0 } }\n.btn { @apply px-4 card !important; }";
        assert_eq!(
            names(FileKind::Style { line_comments: false }, css),
            ["def --accent", "def .card", "def .card", "def #main", "def .x:y*", "--accent", "def .wide", "def .btn", ".px-4", ".card"]
        );
        let scss = ".nav {\n  // .commented\n  &.open { color: red; }\n  &__item { x: #{$y}; }\n  .link:not(.active) { c: d }\n}\n";
        assert_eq!(names(FileKind::Style { line_comments: true }, scss), ["def .nav", "def .open", "def .link", "def .active"]);
    }

    #[test]
    fn markup() {
        let html = "<div class=\"card  big\" id='main'><style>.big { color: var(--fg) }</style><p style=\"color: var(--fg)\" data-class=\"no\">";
        assert_eq!(names(FileKind::Page, html), [".card", ".big", "#main", "def .big", "--fg", "--fg"]);
        let jsx = "const A = () => <div className={clsx(\"a\", on && 'b', { c: x })}><span className=\"d\" /><i className={`e ${f ? 'g' : ''}`} /></div>;";
        assert_eq!(names(FileKind::Script, jsx), [".a", ".b", ".d", ".e"]);
        let vue = "<template><div :class=\"{ x: y }\" class=\"z\"></div></template>\n<style scoped>\n.z { color: red }\n</style>";
        assert_eq!(names(FileKind::Page, vue), [".z", "def .z"]);
    }

    #[test]
    fn typing() {
        let t = "<div class=\"card  bi\">";
        let at = t.find("bi").unwrap() + 2;
        assert_eq!(class_word_at(t, at), Some((Kind::Class, at - 2..at)));
        let at = t.find("card").unwrap() + 5;
        assert_eq!(class_word_at(t, at), Some((Kind::Class, at..at)));
        assert_eq!(class_word_at(t, 2), None);
        let t = "<i className={`a ${b`;";
        assert_eq!(class_word_at(t, t.len()), None);
        let css = "a { color: var(--ac";
        assert_eq!(var_word_at(css, css.len()), Some(css.len() - 4..css.len()));
        assert_eq!(var_word_at("a { color: red", 14), None);
    }
}
