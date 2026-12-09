//! Approximate usage counts for the editor's "N usages" line above Python definitions
//! (PyCharm's Code Vision). Asking ty for the references of every definition on screen is too
//! slow, so a count is a scan of the source: identifiers with the definition's name outside
//! comments and string literals, not counting the names that `def` and `class` introduce.
//! A method counts only attribute accesses (`obj.name`); a module-level function or class
//! counts bare names and attributes (`module.name`, `from module import name`).
//!
//! The scan does not resolve names, so two definitions with one name share their count, and
//! names inside f-string replacement fields are not seen.

/// What a definition's name is looked for as.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Target {
    pub name: String,
    /// A method: only `x.name` counts.
    pub method: bool,
}

/// Counts of one name in one source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hits {
    /// The name on its own (`name(...)`, `import name`).
    pub bare: usize,
    /// The name after a dot (`obj.name`).
    pub attr: usize,
}

impl Hits {
    /// The usages of `t` these hits stand for.
    pub fn usages(self, method: bool) -> usize {
        if method {
            self.attr
        } else {
            self.bare + self.attr
        }
    }
}

fn ident_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

fn ident_char(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

/// Counts each of `names` (sorted, no duplicates) in the Python source `text`; the result is
/// in the order of `names`. One pass over the text whatever the number of names.
pub fn count(text: &str, names: &[&str]) -> Vec<Hits> {
    let mut out = vec![Hits::default(); names.len()];
    if names.is_empty() {
        return out;
    }
    let b = text.as_bytes();
    let mut i = 0;
    // The last two significant tokens: a dot before a name makes it an attribute; `def` or
    // `class` before it makes it a definition.
    let mut prev_dot = false;
    let mut prev_def = false;
    while i < b.len() {
        let c = b[i];
        match c {
            b'#' => {
                i = memchr::memchr(b'\n', &b[i..]).map_or(b.len(), |n| i + n);
                continue;
            }
            b'\'' | b'"' => {
                i = skip_string(b, i);
                prev_dot = false;
                prev_def = false;
                continue;
            }
            b' ' | b'\t' | b'\r' | b'\n' | b'\\' => {
                i += 1;
                continue;
            }
            b'.' => {
                // `...` and numbers like `.5` are not attribute dots; a lone dot is.
                let dots = b[i..].iter().take_while(|&&x| x == b'.').count();
                prev_dot = dots == 1;
                prev_def = false;
                i += dots;
                continue;
            }
            _ => {}
        }
        let ch = text[i..].chars().next().unwrap_or(' ');
        if ident_start(ch) {
            let start = i;
            let mut end = i;
            for (k, ch) in text[i..].char_indices() {
                if !ident_char(ch) {
                    break;
                }
                end = i + k + ch.len_utf8();
            }
            let word = &text[start..end];
            // A string prefix (r'', b"", f'', rb'' …) belongs to the string.
            if end < b.len() && (b[end] == b'\'' || b[end] == b'"') && is_string_prefix(word) {
                i = skip_string(b, end);
                prev_dot = false;
                prev_def = false;
                continue;
            }
            if !prev_def {
                if let Ok(k) = names.binary_search(&word) {
                    if prev_dot {
                        out[k].attr += 1;
                    } else {
                        out[k].bare += 1;
                    }
                }
            }
            prev_def = !prev_dot && (word == "def" || word == "class");
            prev_dot = false;
            i = end;
            continue;
        }
        if ch.is_ascii_digit() {
            // A number (with its suffix letters and dots: 1.5e3j) is not a name.
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'.' || b[i] == b'_') {
                i += 1;
            }
        } else {
            i += ch.len_utf8().max(1);
        }
        prev_dot = false;
        prev_def = false;
    }
    out
}

fn is_string_prefix(w: &str) -> bool {
    w.len() <= 2 && w.chars().all(|c| matches!(c.to_ascii_lowercase(), 'r' | 'b' | 'u' | 'f' | 't'))
}

/// The index after the string literal that starts with the quote at `i` (single or triple
/// quoted; backslash escapes skipped). An unclosed one-line string ends at the line's end.
fn skip_string(b: &[u8], i: usize) -> usize {
    let q = b[i];
    let triple = b.len() >= i + 3 && b[i + 1] == q && b[i + 2] == q;
    let mut j = if triple { i + 3 } else { i + 1 };
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            c if c == q => {
                if !triple {
                    return j + 1;
                }
                if b.len() >= j + 3 && b[j + 1] == q && b[j + 2] == q {
                    return j + 3;
                }
                j += 1;
            }
            b'\n' if !triple => return j,
            _ => j += 1,
        }
    }
    b.len()
}

/// Whether a project file is Python source the counts read.
pub fn is_python_path(rel: &str) -> bool {
    let l = rel.to_ascii_lowercase();
    l.ends_with(".py") || l.ends_with(".pyi")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(text: &str, name: &str) -> Hits {
        count(text, &[name])[0]
    }

    #[test]
    fn counts_names_not_definitions_comments_or_strings() {
        let src = "def area(r):\n    return r * r\n\n# area here\nx = area(2)\ny = 'area'\nz = \"\"\"area\n area\"\"\"\nprint(area)\n";
        assert_eq!(one(src, "area"), Hits { bare: 2, attr: 0 });
    }

    #[test]
    fn attributes_imports_and_prefixed_strings() {
        let src = "from geo import area\nimport geo\ngeo.area(1)\nself.area()\ns = f'{area}' + rb'area'\nclass area_like: pass\n";
        assert_eq!(one(src, "area"), Hits { bare: 1, attr: 2 });
        assert_eq!(Hits { bare: 1, attr: 2 }.usages(true), 2);
        assert_eq!(Hits { bare: 1, attr: 2 }.usages(false), 3);
    }

    #[test]
    fn methods_and_classes() {
        let src = "class Shape:\n    def area(self):\n        return 0\n\nclass Sq(Shape):\n    def area(self):\n        return super().area() + 1\n\ns = Shape()\ns.area()\n";
        let hits = count(src, &["Shape", "area"]);
        assert_eq!(hits[0], Hits { bare: 2, attr: 0 });
        assert_eq!(hits[1], Hits { bare: 0, attr: 2 });
    }

    #[test]
    fn word_boundaries_numbers_and_ellipsis() {
        let src = "areas = area_x = 1\nv = 1.area\nw = ...\narea\nx2area = 3\néarea = 1\n";
        assert_eq!(one(src, "area"), Hits { bare: 1, attr: 0 });
    }

    #[test]
    fn escapes_and_unclosed_strings() {
        let src = "a = 'it\\'s area'\nb = 'open\narea()\nc = \"\"\"x \\\"\"\" area\"\"\"\n";
        assert_eq!(one(src, "area"), Hits { bare: 1, attr: 0 });
    }

    #[test]
    fn python_paths() {
        assert!(is_python_path("pkg/a.py"));
        assert!(is_python_path("stubs/A.PYI"));
        assert!(!is_python_path("a.pyc"));
    }
}
