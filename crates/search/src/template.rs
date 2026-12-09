//! Replacement templates and Find's Extended mode.

/// A regex replacement: `$1`, `${1}`, `$name`, `${name}` and `$$` as in the `regex` crate,
/// plus `\U` / `\L` (upper / lower case until `\E` or the end), `\u` / `\l` (the next
/// character only), and `\n`, `\t`, `\r`, `\\` (as in Notepad++ and PyCharm).
pub fn expand_template(caps: &regex::Captures, with: &str, out: &mut String) {
    let mut case = Case::Keep;
    let mut next = Case::Keep;
    let b = with.as_bytes();
    let mut i = 0;
    // Start of the literal run not yet written.
    let mut lit = 0;
    while i < b.len() {
        match b[i] {
            b'\\' if i + 1 < b.len() => {
                let esc = b[i + 1];
                let text = match esc {
                    b'U' | b'L' | b'E' | b'u' | b'l' => None,
                    b'n' => Some("\n"),
                    b't' => Some("\t"),
                    b'r' => Some("\r"),
                    b'\\' => Some("\\"),
                    _ => {
                        // Not ours: the backslash stays, as part of the literal run.
                        i += 1;
                        continue;
                    }
                };
                push(&with[lit..i], case, &mut next, out);
                match esc {
                    b'U' => case = Case::Upper,
                    b'L' => case = Case::Lower,
                    b'E' => case = Case::Keep,
                    b'u' => next = Case::Upper,
                    b'l' => next = Case::Lower,
                    _ => push(text.unwrap_or(""), case, &mut next, out),
                }
                i += 2;
                lit = i;
            }
            b'$' => {
                push(&with[lit..i], case, &mut next, out);
                let rest = &with[i + 1..];
                if rest.starts_with('$') {
                    push("$", case, &mut next, out);
                    i += 2;
                    lit = i;
                    continue;
                }
                let (name, used) = match rest.strip_prefix('{') {
                    Some(r) => match r.find('}') {
                        Some(e) => (Some(&r[..e]), e + 2),
                        None => (None, 0),
                    },
                    None => {
                        // `$12x` is group 12 then "x"; a name starts with a letter or `_`.
                        let n = if rest.starts_with(|c: char| c.is_ascii_digit()) {
                            rest.bytes().take_while(u8::is_ascii_digit).count()
                        } else {
                            rest.bytes().take_while(|c| c.is_ascii_alphanumeric() || *c == b'_').count()
                        };
                        ((n > 0).then(|| &rest[..n]), n)
                    }
                };
                match name {
                    Some(name) => {
                        let m = match name.parse::<usize>() {
                            Ok(n) => caps.get(n),
                            Err(_) => caps.name(name),
                        };
                        push(m.map_or("", |m| m.as_str()), case, &mut next, out);
                        i += 1 + used;
                    }
                    None => {
                        push("$", case, &mut next, out);
                        i += 1;
                    }
                }
                lit = i;
            }
            _ => i += 1,
        }
    }
    push(&with[lit..], case, &mut next, out);
}

#[derive(Clone, Copy, PartialEq)]
enum Case {
    Keep,
    Upper,
    Lower,
}

fn push(s: &str, case: Case, next: &mut Case, out: &mut String) {
    for c in s.chars() {
        let c_case = if *next != Case::Keep { std::mem::replace(next, Case::Keep) } else { case };
        match c_case {
            Case::Keep => out.push(c),
            Case::Upper => out.extend(c.to_uppercase()),
            Case::Lower => out.extend(c.to_lowercase()),
        }
    }
}

/// Find's Extended mode (no regex): `\n`, `\r`, `\t`, `\0`, `\\` and `\xNN` become the
/// characters they name; any other backslash stays as typed.
pub fn unescape_extended(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let ch = match it.peek().map(|p| p.1) {
            Some('n') => Some('\n'),
            Some('r') => Some('\r'),
            Some('t') => Some('\t'),
            Some('0') => Some('\0'),
            Some('\\') => Some('\\'),
            Some('x') => {
                let hex = s.get(i + 2..i + 4).filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(v) => {
                        it.next();
                        it.next();
                        Some(char::from(v))
                    }
                    None => None,
                }
            }
            _ => None,
        };
        match ch {
            Some(ch) => {
                out.push(ch);
                it.next();
            }
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rx(pat: &str, text: &str, with: &str) -> String {
        let re = regex::Regex::new(pat).unwrap();
        let caps = re.captures(text).unwrap();
        let mut out = String::new();
        expand_template(&caps, with, &mut out);
        out
    }

    #[test]
    fn case_and_groups() {
        assert_eq!(rx(r"(\w+) (\w+)", "hello world", r"\U$1\E $2"), "HELLO world");
        assert_eq!(rx(r"(?<first>\w+) (\w+)", "hello World", r"\u${first} \L$2"), "Hello world");
        assert_eq!(rx(r"(\w+)", "Hello", r"\l$1!"), "hello!");
        assert_eq!(rx(r"(\w+)", "ab", r"$1$$\n\t\\"), "ab$\n\t\\");
        assert_eq!(rx(r"(\w+)", "ab", r"\d$9x"), r"\dx");
        assert_eq!(rx(r"(\w+)", "ab", "${1}_x$"), "ab_x$");
    }

    #[test]
    fn extended() {
        assert_eq!(unescape_extended(r"a\nb\tc\r\0\\\x41\xZZ\q"), "a\nb\tc\r\0\\A\\xZZ\\q");
        assert_eq!(unescape_extended(r"end\"), "end\\");
    }
}
