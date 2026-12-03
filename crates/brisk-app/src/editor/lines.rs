//! Edit › Lines: sort, remove duplicates or empty lines, trim, reverse, shuffle, and keep or
//! delete the lines that match the Find query (`brisk_text::lines`).
//!
//! The operation applies to the lines each selection touches, or to the whole file when
//! nothing is selected. It runs on a background thread over a snapshot of the text (a
//! million lines take a few hundred ms there) and lands as one edit, so one Undo reverts it.
//! If the text changes meanwhile, the result is dropped.

use super::{Editor, EditorEvent};
use brisk_text::lines::{self, LineOp};
use gpui::Context;
use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

#[derive(Default)]
pub(super) struct LinesState {
    busy: bool,
    /// The last run: (operation, ms from the request to the edit), for the smoke.
    #[cfg_attr(not(feature = "smoke"), allow(dead_code))]
    last: Option<(LineOp, f32)>,
}

impl Editor {
    /// Char ranges of whole lines to work on: those of each selection over two lines or more
    /// (a selection that ends at a line's start does not take that line), else the whole text.
    fn line_scopes(&self) -> Vec<Range<usize>> {
        let b = &self.buffer;
        let mut out: Vec<Range<usize>> = Vec::new();
        let n = b.len_lines();
        let end_of = |line: usize| if line + 1 < n { b.line_start(line + 1) } else { b.len_chars() };
        let mut sels: Vec<Range<usize>> = b.selections.iter().map(|s| s.range()).filter(|r| !r.is_empty()).collect();
        sels.sort_by_key(|r| r.start);
        for r in sels {
            let first = b.pos_to_line_col(r.start).0;
            let (mut last, col) = b.pos_to_line_col(r.end);
            if col == 0 && last > first {
                last -= 1;
            }
            // A selection inside one line (a word, a Find match) does not narrow the
            // operation: sorting one line does nothing, so the whole file is meant.
            if last == first {
                continue;
            }
            let range = b.line_start(first)..end_of(last);
            match out.last_mut() {
                Some(prev) if range.start <= prev.end => prev.end = prev.end.max(range.end),
                _ => out.push(range),
            }
        }
        if out.is_empty() {
            out.push(0..b.len_chars());
        }
        out
    }

    /// Runs a Lines operation (see the module doc).
    pub fn run_line_op(&mut self, op: LineOp, cx: &mut Context<Self>) {
        if self.buffer.read_only || self.lines.busy {
            return;
        }
        let matcher = match op {
            LineOp::KeepMatching | LineOp::DeleteMatching => {
                let opts = self.find.as_ref().map(|f| f.opts.clone()).unwrap_or_else(|| self.last_find.clone());
                match (!opts.query.is_empty()).then(|| brisk_search::Query::new(&super::find::search_options(&opts))) {
                    Some(Ok(q)) => Some(Arc::new(q)),
                    Some(Err(e)) => {
                        cx.emit(EditorEvent::Status(format!("Find query: {e}")));
                        return;
                    }
                    None => {
                        cx.emit(EditorEvent::Status("Type a Find query first (Ctrl+F): the lines are matched against it".into()));
                        return;
                    }
                }
            }
            _ => None,
        };
        let started = Instant::now();
        let scopes = self.line_scopes();
        let whole = scopes.len() == 1 && scopes[0] == (0..self.buffer.len_chars());
        let rope = self.buffer.rope().clone();
        let version = self.buffer.version();
        self.lines.busy = true;
        let job = cx.background_executor().spawn(async move {
            let m = matcher.map(|q| move |l: &str| !q.ranges(l, 1).is_empty());
            let pred = m.as_ref().map(|f| f as &(dyn Fn(&str) -> bool + Sync));
            let mut before = 0;
            let mut after = 0;
            let edits: Vec<(Range<usize>, String)> = scopes
                .into_iter()
                .filter_map(|r| {
                    let text = rope.slice(r.clone()).to_string();
                    let out = lines::apply(&text, op, pred);
                    let count = |s: &str| s.bytes().filter(|&b| b == b'\n').count() + usize::from(!s.is_empty() && !s.ends_with('\n'));
                    before += count(&text);
                    after += count(&out);
                    (out != text).then_some((r, out))
                })
                .collect();
            (edits, before, after)
        });
        cx.spawn(async move |this, cx| {
            let (edits, before, after) = job.await;
            let _ = this.update(cx, |e, cx| {
                e.lines.busy = false;
                if e.buffer.version() != version {
                    cx.emit(EditorEvent::Status("The text changed while the lines were processed: nothing done".into()));
                    return;
                }
                if edits.is_empty() {
                    cx.emit(EditorEvent::Status("Lines: nothing to change".into()));
                    e.lines.last = Some((op, started.elapsed().as_secs_f32() * 1000.0));
                    return;
                }
                let caret = e.buffer.primary().head;
                // Where each edited range ends up: earlier edits move it by their change in length.
                let mut shift: isize = 0;
                let placed: Vec<Range<usize>> = edits
                    .iter()
                    .map(|(r, s)| {
                        let start = (r.start as isize + shift) as usize;
                        let len = s.chars().count();
                        shift += len as isize - r.len() as isize;
                        start..start + len
                    })
                    .collect();
                e.buffer.replace_ranges(edits);
                if whole {
                    e.buffer.set_caret(caret.min(e.buffer.len_chars()), false);
                } else {
                    e.buffer.selections = placed.into_iter().map(|r| brisk_text::Selection { anchor: r.start, head: r.end, goal_col: None }).collect();
                }
                let removed = before.saturating_sub(after);
                let what = if removed > 0 { format!("{removed} of {before} lines removed") } else { format!("{before} lines") };
                cx.emit(EditorEvent::Status(format!("{}: {what}", label(op))));
                e.lines.last = Some((op, started.elapsed().as_secs_f32() * 1000.0));
                cx.notify();
            });
        })
        .detach();
    }

    /// Smokes: forget the last run (the next one is waited for).
    #[cfg(feature = "smoke")]
    pub fn reset_lines_for_smoke(&mut self) {
        self.lines.last = None;
    }

    /// Smokes: the last Lines run (operation, ms) and whether one is running.
    #[cfg(feature = "smoke")]
    pub fn lines_state(&self) -> (Option<(LineOp, f32)>, bool) {
        (self.lines.last, self.lines.busy)
    }
}

fn label(op: LineOp) -> &'static str {
    match op {
        LineOp::SortAscending | LineOp::SortDescending | LineOp::SortCaseInsensitive | LineOp::SortNumeric | LineOp::SortByLength => "Sorted",
        LineOp::RemoveDuplicatesSorted | LineOp::RemoveDuplicates => "Duplicates removed",
        LineOp::RemoveEmpty => "Empty lines removed",
        LineOp::TrimTrailing => "Trailing whitespace trimmed",
        LineOp::Reverse => "Reversed",
        LineOp::Shuffle(_) => "Shuffled",
        LineOp::KeepMatching => "Kept the matching lines",
        LineOp::DeleteMatching => "Deleted the matching lines",
    }
}

/// The Lines operation of an action, if it is one.
pub fn line_op(a: brisk_keymap::Action) -> Option<LineOp> {
    use brisk_keymap::Action as A;
    Some(match a {
        A::SortLinesAscending => LineOp::SortAscending,
        A::SortLinesDescending => LineOp::SortDescending,
        A::SortLinesIgnoreCase => LineOp::SortCaseInsensitive,
        A::SortLinesNumeric => LineOp::SortNumeric,
        A::SortLinesByLength => LineOp::SortByLength,
        A::RemoveDuplicateLinesSorted => LineOp::RemoveDuplicatesSorted,
        A::RemoveDuplicateLines => LineOp::RemoveDuplicates,
        A::RemoveEmptyLines => LineOp::RemoveEmpty,
        A::TrimTrailingWhitespace => LineOp::TrimTrailing,
        A::ReverseLines => LineOp::Reverse,
        A::ShuffleLines => LineOp::Shuffle(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64)),
        A::KeepMatchingLines => LineOp::KeepMatching,
        A::DeleteMatchingLines => LineOp::DeleteMatching,
        _ => return None,
    })
}
