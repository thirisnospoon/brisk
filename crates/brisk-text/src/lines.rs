//! Whole-line operations (Edit › Lines): sorting, removing duplicates or blank lines,
//! trimming, reversing, shuffling and keeping or deleting the lines that match a query.
//!
//! They work on a piece of text made of whole lines and return the new text; the caller
//! applies it as one edit. Line endings follow the text (`\r\n` when its first line ends
//! with one), and a final line break stays where it was. Pure functions with no buffer
//! access, so they can run on a background thread.

use std::collections::HashSet;

/// One Lines operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineOp {
    SortAscending,
    SortDescending,
    /// Ascending, ignoring case.
    SortCaseInsensitive,
    /// By the number the line starts with (after spaces); lines without one go last.
    SortNumeric,
    /// Shortest first; lines of the same length keep their order.
    SortByLength,
    /// Sorted ascending, each line once.
    RemoveDuplicatesSorted,
    /// The first of each set of equal lines stays where it is.
    RemoveDuplicates,
    /// Lines that are empty or only whitespace.
    RemoveEmpty,
    TrimTrailing,
    Reverse,
    /// In random order, from this seed.
    Shuffle(u64),
    /// Only the lines the predicate accepts stay.
    KeepMatching,
    /// The lines the predicate accepts go.
    DeleteMatching,
}

/// `text` with `op` applied to its lines. `matches` is used by Keep / Delete Matching (a
/// line without its line break); without it they change nothing.
pub fn apply(text: &str, op: LineOp, matches: Option<&(dyn Fn(&str) -> bool + Sync)>) -> String {
    let (body, tail) = match text.strip_suffix('\n') {
        Some(b) => (b, if b.ends_with('\r') { "\r\n" } else { "\n" }),
        None => (text, ""),
    };
    let body = if tail == "\r\n" { &body[..body.len() - 1] } else { body };
    let crlf = tail == "\r\n" || body.split('\n').next().is_some_and(|l| l.ends_with('\r'));
    let mut lines: Vec<&str> = body.split('\n').map(|l| if crlf { l.strip_suffix('\r').unwrap_or(l) } else { l }).collect();
    match op {
        // Equal lines are identical, so an unstable sort gives the same text, faster.
        LineOp::SortAscending => lines.sort_unstable(),
        LineOp::SortDescending => lines.sort_unstable_by(|a, b| b.cmp(a)),
        LineOp::SortCaseInsensitive => {
            // The lower-case key once per line, copied only for lines that have capitals.
            fn lower(l: &str) -> std::borrow::Cow<'_, str> {
                if l.is_ascii() && !l.bytes().any(|c| c.is_ascii_uppercase()) {
                    std::borrow::Cow::Borrowed(l)
                } else {
                    std::borrow::Cow::Owned(l.to_lowercase())
                }
            }
            let mut keyed: Vec<(std::borrow::Cow<'_, str>, &str)> = lines.iter().map(|l| (lower(l), *l)).collect();
            keyed.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
            lines = keyed.into_iter().map(|k| k.1).collect();
        }
        LineOp::SortNumeric => {
            // Each line's number is parsed once; lines without one go last, in their order.
            let mut keyed: Vec<(Option<f64>, &str)> = lines.iter().map(|l| (leading_number(l), *l)).collect();
            keyed.sort_by(|a, b| match (a.0, b.0) {
                (Some(x), Some(y)) => x.total_cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            });
            lines = keyed.into_iter().map(|k| k.1).collect();
        }
        LineOp::SortByLength => lines.sort_by_cached_key(|l| l.chars().count()),
        LineOp::RemoveDuplicatesSorted => {
            lines.sort_unstable();
            lines.dedup();
        }
        LineOp::RemoveDuplicates => {
            let mut seen = HashSet::with_capacity(lines.len());
            lines.retain(|l| seen.insert(*l));
        }
        LineOp::RemoveEmpty => lines.retain(|l| !l.trim().is_empty()),
        LineOp::TrimTrailing => lines.iter_mut().for_each(|l| *l = l.trim_end()),
        LineOp::Reverse => lines.reverse(),
        LineOp::Shuffle(seed) => shuffle(&mut lines, seed),
        LineOp::KeepMatching => {
            if let Some(m) = matches {
                lines.retain(|l| m(l));
            }
        }
        LineOp::DeleteMatching => {
            if let Some(m) = matches {
                lines.retain(|l| !m(l));
            }
        }
    }
    let eol = if crlf { "\r\n" } else { "\n" };
    let mut out = String::with_capacity(text.len());
    for (i, l) in lines.iter().enumerate() {
        if i > 0 {
            out.push_str(eol);
        }
        out.push_str(l);
    }
    // Everything removed: no line left to end.
    if !lines.is_empty() {
        out.push_str(tail);
    }
    out
}

/// The number at the start of a line (after spaces): `-12`, `3.5`, `1e3`.
fn leading_number(line: &str) -> Option<f64> {
    let s = line.trim_start();
    let b = s.as_bytes();
    let mut end = 0;
    if end < b.len() && (b[end] == b'-' || b[end] == b'+') {
        end += 1;
    }
    let digits = end;
    while end < b.len() && (b[end].is_ascii_digit() || b[end] == b'.') {
        end += 1;
    }
    if end == digits {
        return None;
    }
    if end < b.len() && (b[end] == b'e' || b[end] == b'E') {
        let mut e = end + 1;
        if e < b.len() && (b[e] == b'-' || b[e] == b'+') {
            e += 1;
        }
        if e < b.len() && b[e].is_ascii_digit() {
            while e < b.len() && b[e].is_ascii_digit() {
                e += 1;
            }
            end = e;
        }
    }
    s[..end].parse().ok()
}

/// Fisher-Yates with a xorshift generator (no dependency for a random order).
fn shuffle<T>(v: &mut [T], seed: u64) {
    let mut x = seed | 1;
    for i in (1..v.len()).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.swap(i, (x % (i as u64 + 1)) as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(t: &str, op: LineOp) -> String {
        apply(t, op, None)
    }

    #[test]
    fn sorts() {
        assert_eq!(run("b\na\nC\n", LineOp::SortAscending), "C\na\nb\n");
        assert_eq!(run("b\na\nC", LineOp::SortDescending), "b\na\nC");
        assert_eq!(run("b\na\nC\n", LineOp::SortCaseInsensitive), "a\nb\nC\n");
        assert_eq!(run("10 x\n9\nfoo\n-1.5\n1e2\n", LineOp::SortNumeric), "-1.5\n9\n10 x\n1e2\nfoo\n");
        assert_eq!(run("ccc\na\nbb\nd\n", LineOp::SortByLength), "a\nd\nbb\nccc\n");
    }

    #[test]
    fn duplicates_and_blanks() {
        assert_eq!(run("b\na\nb\na\n", LineOp::RemoveDuplicates), "b\na\n");
        assert_eq!(run("b\na\nb\na\n", LineOp::RemoveDuplicatesSorted), "a\nb\n");
        assert_eq!(run("a\n\n  \nb\n", LineOp::RemoveEmpty), "a\nb\n");
        assert_eq!(run("\n\n", LineOp::RemoveEmpty), "");
        assert_eq!(run("a  \nb\t\n", LineOp::TrimTrailing), "a\nb\n");
    }

    #[test]
    fn crlf_reverse_shuffle_matching() {
        assert_eq!(run("a\r\nb\r\nc\r\n", LineOp::Reverse), "c\r\nb\r\na\r\n");
        assert_eq!(run("a\r\nb", LineOp::Reverse), "b\r\na");
        let s = run("1\n2\n3\n4\n5\n", LineOp::Shuffle(7));
        let mut l: Vec<&str> = s.lines().collect();
        l.sort();
        assert_eq!(l, ["1", "2", "3", "4", "5"]);
        let m = |l: &str| l.contains("x");
        assert_eq!(apply("ax\nb\ncx\n", LineOp::KeepMatching, Some(&m)), "ax\ncx\n");
        assert_eq!(apply("ax\nb\ncx\n", LineOp::DeleteMatching, Some(&m)), "b\n");
    }
}
