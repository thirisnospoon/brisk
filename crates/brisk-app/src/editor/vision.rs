//! Code Vision's usage counts, as in PyCharm: a grey "3 usages" line above each module-level
//! class and function and each method of a module-level class in a Python file. A click on it
//! is Find Usages of that name.
//!
//! The labels sit on display rows of their own, between the lines: [`Editor::row_of`],
//! [`Editor::line_of_row`] and [`Editor::display_rows`] count them, so scrolling, clicks,
//! folds, sticky lines and the map see the same rows as painting. Which lines get a label
//! comes from the outline the editor keeps anyway; the counts come from the workspace
//! (`code_vision_ui`), which scans the project in the background for the definitions on screen
//! only. When the set of labelled lines changes, the caret's line (or the top line) stays where
//! it was on screen.
//!
//! Off for files over [`MAX_LINES`], outside Python, in diff viewers and one-line fields.

use super::{line_height, Editor, EditorEvent};
use brisk_index::usages::Target;
use brisk_syntax::{OutlineItem, OutlineKind};
use gpui::{Bounds, Context, Pixels, Point};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// Longer files get no labels (the row table and the scans grow with the file).
pub const MAX_LINES: usize = 20_000;

/// A definition with a label.
#[derive(Clone, Debug, PartialEq)]
pub struct VisionDef {
    /// The line the label sits above: the first decorator, else the `def` / `class` line.
    pub line: usize,
    /// Where the name is: line and char column.
    pub def_line: usize,
    pub col: usize,
    /// The label's indent (columns), the definition's.
    pub indent: usize,
    pub target: Target,
}

/// What the workspace counts for an editor.
pub struct VisionRequest {
    pub version: u64,
    pub gen: u64,
    pub targets: Vec<Target>,
    pub text: std::sync::Arc<str>,
    pub path: std::path::PathBuf,
}

/// Where each label was painted: (line, bounds), for clicks.
pub(super) type Painted = Rc<RefCell<Vec<(usize, Bounds<Pixels>)>>>;

#[derive(Default)]
pub(super) struct Vision {
    /// The outline `defs` was built from.
    from: Option<Rc<[OutlineItem]>>,
    defs: Vec<VisionDef>,
    /// Labelled lines not hidden by a fold, sorted.
    shown: Vec<usize>,
    /// The display row of each label in `shown` when lines do not wrap.
    rows: Vec<usize>,
    /// Bumped when `defs` change.
    defs_gen: u64,
    /// What `shown` and `rows` are for: (line count, folds, `defs_gen`).
    key: Option<(usize, u64, u64)>,
    /// Counts by name, kept until new ones arrive (a stale count beats a blank).
    counts: HashMap<Target, usize>,
    /// (buffer version, generation) `counts` were made for.
    counts_for: Option<(u64, u64)>,
    /// Bumped when a file of the project was saved: counts are asked for again.
    gen: u64,
    /// The last request: (version, generation, names on screen).
    asked: Option<(u64, u64, u64)>,
    /// Names on screen, for the next request.
    wanted: Vec<Target>,
    /// The label under the mouse (its line).
    pub(super) hover: Option<usize>,
    /// Where each label was painted: (line, bounds), for clicks.
    pub(super) painted: Painted,
}

/// The labelled definitions of an outline: module-level classes and functions and the methods
/// of module-level classes; dunder methods have none (their usages are implicit).
fn defs_of(outline: &[OutlineItem], line_text: impl Fn(usize) -> String, n_lines: usize) -> Vec<VisionDef> {
    let mut out: Vec<VisionDef> = Vec::new();
    let mut classes: Vec<bool> = Vec::new();
    for it in outline {
        classes.truncate(it.depth);
        let in_class = it.depth == 1 && classes.first() == Some(&true);
        classes.push(it.kind == OutlineKind::Class);
        let wanted = match it.kind {
            OutlineKind::Class | OutlineKind::Function => it.depth == 0,
            OutlineKind::Method => in_class,
            OutlineKind::Variable => false,
        };
        let dunder = it.name.len() > 4 && it.name.starts_with("__") && it.name.ends_with("__");
        if !wanted || dunder || it.line >= n_lines {
            continue;
        }
        let text = line_text(it.line);
        let indent = text.chars().take_while(|c| *c == ' ' || *c == '\t').count();
        let col = find_name(&text, &it.name).unwrap_or(indent);
        // Decorators above it: the label goes over the first one.
        let mut line = it.line;
        let mut l = it.line;
        while l > 0 && it.line - l < 20 {
            l -= 1;
            let t = line_text(l);
            let trimmed = t.trim_start();
            let ind = t.len() - trimmed.len();
            if trimmed.starts_with('@') {
                // A decorator of this definition sits at its indent; one deeper or
                // shallower belongs to something else.
                if ind != indent {
                    break;
                }
                line = l;
            } else if trimmed.is_empty() || trimmed.starts_with('#') || ind <= indent && !trimmed.starts_with(')') {
                break;
            }
        }
        if out.last().is_some_and(|d| d.line >= line) {
            continue;
        }
        out.push(VisionDef { line, def_line: it.line, col, indent, target: Target { name: it.name.clone(), method: it.kind == OutlineKind::Method } });
    }
    out
}

/// The char column of `name` as a whole word in `text`.
fn find_name(text: &str, name: &str) -> Option<usize> {
    let is_id = |c: char| c == '_' || c.is_alphanumeric();
    let mut from = 0;
    while let Some(i) = text[from..].find(name).map(|i| i + from) {
        let before = text[..i].chars().next_back();
        let after = text[i + name.len()..].chars().next();
        if !before.is_some_and(is_id) && !after.is_some_and(is_id) {
            return Some(text[..i].chars().count());
        }
        from = i + name.len();
    }
    None
}

fn hash_lines(v: &[usize]) -> u64 {
    v.iter().fold(v.len() as u64 ^ 0xcbf2_9ce4_8422_2325, |h, &l| (h ^ l as u64).wrapping_mul(0x100_0000_01b3))
}

/// "3 usages", "1 usage", "no usages".
pub fn label(n: usize) -> String {
    match n {
        0 => "no usages".into(),
        1 => "1 usage".into(),
        n => format!("{n} usages"),
    }
}

impl Editor {
    fn vision_enabled(&self) -> bool {
        brisk_settings::code_vision_usages()
            && self.show_gutter
            && !self.is_field
            && !self.diff_bg
            && self.revision.is_none()
            // Tests are run, not called: in a test file every label would say "no usages".
            && self.path.as_deref().is_some_and(|p| !brisk_run::pytest::is_test_file(p))
            && self.is_python()
            && self.buffer.len_lines() <= MAX_LINES
    }

    /// Labels take rows now.
    pub(super) fn vision_active(&self) -> bool {
        !self.vision.shown.is_empty() && !self.diff_bg
    }

    /// Labelled lines not hidden by folds (sorted), and a hash of them, for the wrap cache.
    pub(super) fn vision_shown(&self) -> &[usize] {
        if self.diff_bg {
            return &[];
        }
        &self.vision.shown
    }

    pub(super) fn vision_key(&self) -> u64 {
        hash_lines(self.vision_shown())
    }

    pub(super) fn has_vision_row(&self, line: usize) -> bool {
        self.vision_shown().binary_search(&line).is_ok()
    }

    /// Labels above `line` and on it (rows to add to its fold row), without wrap.
    pub(super) fn vision_rows_through(&self, line: usize) -> usize {
        self.vision_shown().partition_point(|&l| l <= line)
    }

    /// Without wrap: the label on display row `row` (its line), or how many labels come before it.
    pub(super) fn vision_at_row(&self, row: usize) -> Result<usize, usize> {
        if !self.vision_active() {
            return Err(0);
        }
        let k = self.vision.rows.partition_point(|&r| r < row);
        match self.vision.rows.get(k) {
            Some(&r) if r == row => Ok(self.vision.shown[k]),
            _ => Err(k),
        }
    }

    /// Before laying out a frame: which lines get a label, the row table, and a request for
    /// the counts on screen.
    pub(super) fn update_vision(&mut self, view_h: f32, cx: &mut Context<Self>) {
        if !self.vision_enabled() {
            if !self.vision.shown.is_empty() || !self.vision.defs.is_empty() {
                let anchor = self.vision_anchor(view_h);
                self.vision.defs.clear();
                self.vision.from = None;
                self.vision.shown.clear();
                self.vision.rows.clear();
                self.vision.key = None;
                self.vision.hover = None;
                self.refresh_wrap();
                self.vision_restore(anchor);
            }
            return;
        }
        let outline = self.outline_view();
        if !self.vision.from.as_ref().is_some_and(|f| Rc::ptr_eq(f, &outline)) {
            // Typing inside a line gives a new outline with the same items: keep the labels
            // (rebuilding reads the text around every definition).
            let same = self.vision.from.as_ref().is_some_and(|f| {
                f.len() == outline.len()
                    && f.iter().zip(outline.iter()).all(|(a, b)| a.line == b.line && a.depth == b.depth && a.kind == b.kind && a.name == b.name)
            });
            if !same {
                let n = self.buffer.len_lines();
                let b = &self.buffer;
                self.vision.defs = defs_of(&outline, |l| b.line(l).trim_end_matches(['\n', '\r']).to_string(), n);
                self.vision.defs_gen += 1;
            }
            self.vision.from = Some(outline);
        }
        let folds = self.folds.hidden.iter().fold(self.folds.hidden.len() as u64, |h, &(a, z)| h.wrapping_mul(31).wrapping_add((a as u64) << 20 ^ z as u64));
        let key = (self.buffer.len_lines(), folds, self.vision.defs_gen);
        if self.vision.key != Some(key) {
            let shown: Vec<usize> = self.vision.defs.iter().map(|d| d.line).filter(|&l| !self.line_hidden(l)).collect();
            let anchor = if shown == self.vision.shown { None } else { self.vision_anchor(view_h) };
            self.vision.shown = shown;
            self.vision.key = Some(key);
            // Without wrap, label k sits on the fold row of its line plus the k labels above.
            let rows: Vec<usize> = self.vision.shown.iter().enumerate().map(|(k, &l)| self.fold_row_of(l) + k).collect();
            self.vision.rows = rows;
            self.refresh_wrap();
            self.vision_restore(anchor);
        }
        self.vision_ask(view_h, cx);
    }

    /// The line to keep in place when labels come or go: the caret's when it is on screen,
    /// else the top one; with its offset from the top. None at the top of the file.
    fn vision_anchor(&self, view_h: f32) -> Option<(usize, f32)> {
        if self.scroll_y <= 0.0 {
            return None;
        }
        let lh = line_height();
        let (caret, _) = self.caret_line_col();
        let cy = self.row_of(caret) as f32 * lh - self.scroll_y;
        let line = if cy >= 0.0 && cy + lh <= view_h { caret } else { self.line_of_row((self.scroll_y / lh).floor() as usize) };
        Some((line, self.row_of(line) as f32 * lh - self.scroll_y))
    }

    fn vision_restore(&mut self, anchor: Option<(usize, f32)>) {
        if let Some((line, off)) = anchor {
            self.scroll_y = (self.row_of(line) as f32 * line_height() - off).clamp(0.0, self.max_scroll_y().max(0.0));
            self.motion.glide = None;
        }
    }

    /// Asks the workspace for the counts of the names on screen when they are missing or
    /// were made for another text.
    fn vision_ask(&mut self, view_h: f32, cx: &mut Context<Self>) {
        let lh = line_height();
        let top = self.line_of_row((self.scroll_y / lh).floor().max(0.0) as usize);
        let bottom = self.line_of_row(((self.scroll_y + view_h) / lh).ceil() as usize + 1);
        let defs = &self.vision.defs;
        let (a, z) = (defs.partition_point(|d| d.line < top), defs.partition_point(|d| d.line <= bottom + 1));
        let mut names: Vec<Target> = defs[a..z.max(a)].iter().map(|d| d.target.clone()).collect();
        if names.is_empty() {
            return;
        }
        names.sort();
        names.dedup();
        let now = (self.buffer.version(), self.vision.gen);
        if self.vision.counts_for == Some(now) && names.iter().all(|t| self.vision.counts.contains_key(t)) {
            return;
        }
        let h = names
            .iter()
            .fold(0xcbf2_9ce4_8422_2325u64, |h, t| t.name.bytes().chain([t.method as u8, 0]).fold(h, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3)));
        if self.vision.asked == Some((now.0, now.1, h)) {
            return;
        }
        self.vision.asked = Some((now.0, now.1, h));
        self.vision.wanted = names;
        cx.emit(EditorEvent::UsagesWanted);
    }

    /// What to count: the names on screen and the text they are counted in.
    pub fn vision_request(&mut self) -> Option<VisionRequest> {
        if self.vision.wanted.is_empty() || !self.vision_enabled() {
            return None;
        }
        self.text();
        Some(VisionRequest {
            version: self.buffer.version(),
            gen: self.vision.gen,
            targets: self.vision.wanted.clone(),
            text: self.text_cache.1.clone(),
            path: self.path.clone()?,
        })
    }

    /// Counts for the text of `version`, made at generation `gen`.
    pub fn set_vision_counts(&mut self, version: u64, gen: u64, counts: Vec<(Target, usize)>, cx: &mut Context<Self>) {
        if gen != self.vision.gen {
            // A save happened meanwhile: keep them for display, ask again.
            self.vision.counts.extend(counts);
            cx.notify();
            return;
        }
        self.vision.counts.extend(counts);
        self.vision.counts_for = Some((version, gen));
        cx.notify();
    }

    /// Another file of the project changed: count again (the shown counts stay until then).
    pub fn vision_invalidate(&mut self, cx: &mut Context<Self>) {
        self.vision.gen += 1;
        if !self.vision.defs.is_empty() {
            cx.notify();
        }
    }

    /// The label of `line` for painting, if it has one.
    pub(super) fn vision_label(&self, line: usize) -> Option<(String, usize)> {
        if !self.has_vision_row(line) {
            return None;
        }
        let i = self.vision.defs.binary_search_by_key(&line, |d| d.line).ok()?;
        let d = &self.vision.defs[i];
        let text = self.vision.counts.get(&d.target).map(|&n| label(n)).unwrap_or_default();
        Some((text, d.indent))
    }

    /// The label under `p`: its line.
    fn vision_hit(&self, p: Point<Pixels>) -> Option<usize> {
        if !self.vision_active() {
            return None;
        }
        self.vision.painted.borrow().iter().find(|(_, b)| b.contains(&p)).map(|(l, _)| *l)
    }

    /// A press on a label: the caret to the name, then Find Usages.
    pub(super) fn vision_click(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some(line) = self.vision_hit(p) else { return false };
        let Ok(i) = self.vision.defs.binary_search_by_key(&line, |d| d.line) else { return false };
        let d = self.vision.defs[i].clone();
        let pos = self.buffer.line_col_to_pos(d.def_line, d.col);
        self.buffer.set_caret(pos, false);
        self.vision.hover = None;
        cx.emit(EditorEvent::ShowUsagesAtCaret);
        cx.notify();
        true
    }

    /// The mouse moved: the label under it (hand cursor, highlighted). True when it is over one.
    pub(super) fn vision_hover(&mut self, p: Option<Point<Pixels>>, cx: &mut Context<Self>) -> bool {
        let h = p.and_then(|p| self.vision_hit(p));
        if h != self.vision.hover {
            self.vision.hover = h;
            cx.notify();
        }
        h.is_some()
    }

    /// Smokes: the labels as (line the label is above, its text).
    #[cfg(feature = "smoke")]
    pub fn vision_labels(&self) -> Vec<(usize, String)> {
        self.vision.defs.iter().filter(|d| self.has_vision_row(d.line)).filter_map(|d| self.vision_label(d.line).map(|(t, _)| (d.line, t))).collect()
    }

    /// Smokes: a click in the middle of the label above `line`.
    #[cfg(feature = "smoke")]
    pub fn click_vision_for_smoke(&mut self, line: usize, cx: &mut Context<Self>) -> bool {
        let at = self.vision.painted.borrow().iter().find(|(l, _)| *l == line).map(|(_, b)| b.center());
        at.is_some_and(|p| self.vision_click(p, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, kind: OutlineKind, depth: usize, line: usize) -> OutlineItem {
        OutlineItem { name: name.into(), kind, depth, byte: 0, line, end_line: line + 1 }
    }

    #[test]
    fn which_definitions_get_labels() {
        let src = [
            "class Shape:",
            "    def __init__(self):",
            "        def inner():",
            "    @property",
            "    @cache(",
            "        x=1)",
            "    def area(self):",
            "def main():",
            "    def helper():",
        ];
        let outline = vec![
            item("Shape", OutlineKind::Class, 0, 0),
            item("__init__", OutlineKind::Method, 1, 1),
            item("inner", OutlineKind::Method, 2, 2),
            item("area", OutlineKind::Method, 1, 6),
            item("main", OutlineKind::Function, 0, 7),
            item("helper", OutlineKind::Method, 1, 8),
        ];
        let defs = defs_of(&outline, |l| src[l].to_string(), src.len());
        let got: Vec<(usize, usize, usize, &str, bool)> = defs.iter().map(|d| (d.line, d.def_line, d.col, d.target.name.as_str(), d.target.method)).collect();
        assert_eq!(got, [(0, 0, 6, "Shape", false), (3, 6, 8, "area", true), (7, 7, 4, "main", false)]);
        assert_eq!(defs[1].indent, 4);
    }

    #[test]
    fn labels() {
        assert_eq!(label(0), "no usages");
        assert_eq!(label(1), "1 usage");
        assert_eq!(label(12), "12 usages");
        assert_eq!(find_name("def area_x(area):", "area"), Some(11));
    }
}
