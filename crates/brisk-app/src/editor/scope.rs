//! The symbols around the caret (class › method) for the breadcrumbs, sticky lines and
//! Structure, cached: the outline is recomputed when the text changes, the chain when the text
//! or the caret line changes, so a frame that changes neither costs nothing.
//!
//! What a frame draws does not wait for a new outline (walking the tree of a 5,000-line file
//! takes milliseconds, every keystroke): [`Editor::outline_view`] gives the last one, its lines
//! moved by the lines the edit added or removed, while [`Editor::refresh_outline`] computes
//! the exact one on a background thread and redraws. Actions (Go to Test, Hierarchy, the
//! breadcrumb popups) use the exact [`Editor::outline_cached`].

use std::rc::Rc;

use brisk_syntax::OutlineItem;
use gpui::Context;

use super::Editor;

/// Cache of `Editor::caret_scope` and the outline.
#[derive(Default)]
pub(super) struct ScopeCache {
    /// (buffer version, line count then, outline).
    outline: Option<(u64, usize, Rc<[OutlineItem]>)>,
    /// (buffer version, caret line, indices of the enclosing items, outermost first).
    chain: Option<(u64, usize, Rc<[usize]>)>,
    /// The version a background outline is being computed for.
    pending: Option<u64>,
}

impl Editor {
    /// The file's outline (classes, functions, methods in document order) for this exact
    /// text, cached per version.
    pub fn outline_cached(&mut self) -> Rc<[OutlineItem]> {
        let v = self.buffer.version();
        if let Some((cv, _, o)) = &self.scope_cache.outline {
            if *cv == v {
                return o.clone();
            }
        }
        let o: Rc<[OutlineItem]> = self.outline().into();
        self.scope_cache.outline = Some((v, self.buffer.len_lines(), o.clone()));
        o
    }

    /// The outline for drawing: exact when known, else the last one with the lines after the
    /// edit moved by the lines it added or removed (exact again after [`Self::refresh_outline`]).
    pub fn outline_view(&mut self) -> Rc<[OutlineItem]> {
        let lines = self.buffer.len_lines();
        let Some((cv, cl, o)) = self.scope_cache.outline.clone() else {
            // None yet: the first one is being computed in the background (a frame without
            // sticky lines rather than a walk of the whole tree here).
            if self.scope_cache.pending.is_some() {
                return Rc::from([]);
            }
            return self.outline_cached();
        };
        if cv == self.buffer.version() || cl == lines {
            return o;
        }
        let shifted: Rc<[OutlineItem]> = shift_lines(&o, self.caret_line_col().0, lines as isize - cl as isize).into();
        self.scope_cache.outline = Some((cv, lines, shifted.clone()));
        shifted
    }

    /// Computes the exact outline off the UI thread when the text changed (one job at a time;
    /// the editor redraws when it lands). Called before each frame.
    pub(super) fn refresh_outline(&mut self, cx: &mut Context<Self>) {
        let v = self.buffer.version();
        let current = self.scope_cache.outline.as_ref().is_some_and(|o| o.0 == v);
        let stale_tree = self.syntax.as_ref().is_some_and(|s| s.is_stale());
        if current || stale_tree || self.scope_cache.pending.is_some() || self.parsed_version != v {
            return;
        }
        let Some(job) = self.syntax.as_ref().and_then(|s| s.outline_job()) else { return };
        self.text();
        let text = self.text_cache.1.clone();
        let lines = self.buffer.len_lines();
        self.scope_cache.pending = Some(v);
        let task = cx.background_executor().spawn(async move { job.run(&text) });
        cx.spawn(async move |this, cx| {
            let items = task.await;
            let _ = this.update(cx, |e, cx| {
                e.scope_cache.pending = None;
                // Newer than what is cached (an exact one may have been computed meanwhile).
                if e.scope_cache.outline.as_ref().is_none_or(|o| o.0 < v) {
                    e.scope_cache.outline = Some((v, lines, items.into()));
                    e.scope_cache.chain = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The cached outline came from an incomplete tree: it is still drawn, and recomputed (on
    /// the next frame, in the background) as if the text had changed.
    pub(super) fn outline_outdated(&mut self) {
        if let Some(o) = self.scope_cache.outline.as_mut() {
            o.0 = 0;
        }
        self.scope_cache.chain = None;
    }

    /// The outline and the items enclosing the caret line, outermost first.
    pub fn caret_scope(&mut self) -> (Rc<[OutlineItem]>, Rc<[usize]>) {
        let outline = self.outline_cached();
        self.chain_in(outline)
    }

    /// [`Self::caret_scope`] for drawing (breadcrumbs, Structure): from [`Self::outline_view`].
    pub fn caret_scope_view(&mut self) -> (Rc<[OutlineItem]>, Rc<[usize]>) {
        let outline = self.outline_view();
        self.chain_in(outline)
    }

    fn chain_in(&mut self, outline: Rc<[OutlineItem]>) -> (Rc<[OutlineItem]>, Rc<[usize]>) {
        let v = self.buffer.version();
        let line = self.caret_line_col().0;
        if let Some((cv, cl, c)) = &self.scope_cache.chain {
            if *cv == v && *cl == line && self.scope_cache.outline.as_ref().is_some_and(|o| Rc::ptr_eq(&o.2, &outline)) {
                return (outline, c.clone());
            }
        }
        let chain: Rc<[usize]> = enclosing(&outline, line).into();
        self.scope_cache.chain = Some((v, line, chain.clone()));
        (outline, chain)
    }
}

/// `outline` after `delta` lines were added (or removed, negative) at `line`: items below move,
/// items around it grow or shrink.
fn shift_lines(outline: &[OutlineItem], line: usize, delta: isize) -> Vec<OutlineItem> {
    let at = |l: usize| l.saturating_add_signed(delta);
    // An insertion happened above the caret's new line, a removal at it.
    let pivot = if delta > 0 { line.saturating_sub(delta as usize) } else { line };
    outline
        .iter()
        .map(|o| {
            let mut o = o.clone();
            if o.line > pivot {
                o.line = at(o.line);
                o.end_line = at(o.end_line);
            } else if o.end_line >= pivot {
                o.end_line = at(o.end_line).max(o.line);
            }
            o
        })
        .collect()
}

/// Indices of the items whose definition spans `line`, outermost first (the outline is in
/// document order, so nested items follow their parent).
pub fn enclosing(outline: &[OutlineItem], line: usize) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    for (i, o) in outline.iter().enumerate() {
        if o.line <= line && line <= o.end_line {
            while out.last().is_some_and(|&p| outline[p].depth >= o.depth) {
                out.pop();
            }
            out.push(i);
        }
    }
    out
}

/// The items on the same level as `item` under the same parent (`None`: the top level), in
/// document order: what a breadcrumb's popup lists.
pub fn siblings(outline: &[OutlineItem], parent: Option<usize>, depth: usize) -> Vec<usize> {
    let (from, to) = match parent {
        Some(p) => (outline[p].line, outline[p].end_line),
        None => (0, usize::MAX),
    };
    outline.iter().enumerate().filter(|(_, o)| o.depth == depth && o.line >= from && o.line <= to).map(|(i, _)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use brisk_syntax::OutlineKind;

    fn item(name: &str, depth: usize, line: usize, end_line: usize) -> OutlineItem {
        OutlineItem { name: name.into(), kind: if depth == 0 { OutlineKind::Class } else { OutlineKind::Method }, depth, byte: 0, line, end_line }
    }

    #[test]
    fn chain_and_siblings() {
        // class A (0-9): f (1-3), g (4-9): inner (5-6); def top (11-12)
        let o = vec![item("A", 0, 0, 9), item("f", 1, 1, 3), item("g", 1, 4, 9), item("inner", 2, 5, 6), item("top", 0, 11, 12)];
        assert_eq!(enclosing(&o, 5), vec![0, 2, 3]);
        assert_eq!(enclosing(&o, 2), vec![0, 1]);
        assert_eq!(enclosing(&o, 8), vec![0, 2]);
        assert_eq!(enclosing(&o, 10), Vec::<usize>::new());
        assert_eq!(enclosing(&o, 12), vec![4]);
        assert_eq!(siblings(&o, None, 0), vec![0, 4]);
        assert_eq!(siblings(&o, Some(0), 1), vec![1, 2]);
        assert_eq!(siblings(&o, Some(2), 2), vec![3]);
    }

    #[test]
    fn shifted() {
        let o = vec![item("A", 0, 0, 9), item("f", 1, 1, 3), item("g", 1, 4, 9), item("top", 0, 11, 12)];
        // Enter on line 2 (inside f): the caret is now on line 3.
        let s = shift_lines(&o, 3, 1);
        let lines: Vec<_> = s.iter().map(|o| (o.line, o.end_line)).collect();
        assert_eq!(lines, vec![(0, 10), (1, 4), (5, 10), (12, 13)]);
        // Line 5 removed: the caret stays on line 5.
        let s = shift_lines(&o, 5, -1);
        let lines: Vec<_> = s.iter().map(|o| (o.line, o.end_line)).collect();
        assert_eq!(lines, vec![(0, 8), (1, 3), (4, 8), (10, 11)]);
    }
}
