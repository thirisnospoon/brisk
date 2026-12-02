//! Code-insight popups drawn over the editor: completion list, Quick Documentation and
//! Parameter Info. The workspace asks ty and hands the results here.

use super::{line_height, Editor, EditorEvent};
use crate::theme::{mono_font, Theme};
use brisk_lsp::{CompletionItem, DocBlock, Signature};
use gpui::prelude::*;
use gpui::{point, px, Context, HighlightStyle, MouseButton, Pixels, Point, StyledText};
use std::time::Duration;

/// Rows the completion list shows at once.
const VISIBLE: usize = 12;
const ROW_H: f32 = 22.0;
/// Mouse rest before documentation shows, like PyCharm's "Show quick documentation on hover".
const HOVER_DELAY: Duration = Duration::from_millis(500);

pub struct Completion {
    pub items: Vec<CompletionItem>,
    /// Indices into `items` that match the typed prefix.
    pub shown: Vec<usize>,
    pub selected: usize,
    pub top: usize,
    /// Char position where the completed word starts.
    pub start: usize,
    /// The server sent only part of the matches: ask again as the prefix grows.
    pub incomplete: bool,
    /// File and folder names: the typed prefix may hold `.`, `-`, `@`.
    pub paths: bool,
}

#[derive(Clone, Copy)]
pub enum Anchor {
    Caret,
    /// Mouse hover: the char position and the mouse point (window coordinates).
    Mouse(usize, Point<Pixels>),
}

pub struct DocPopup {
    pub blocks: Vec<DocBlock>,
    pub anchor: Anchor,
    /// Where the symbol is defined: shown on top, a click opens it (file, line, label).
    pub source: Option<(std::path::PathBuf, usize, String)>,
    /// A variable with no type hint: where `: type` goes and the type (editor/type_hint.rs).
    pub add_type: Option<(usize, String)>,
}

#[derive(Default)]
pub struct Insight {
    pub completion: Option<Completion>,
    pub doc: Option<DocPopup>,
    pub signature: Option<Signature>,
    /// Mouse-hover documentation timer generation.
    hover_gen: u64,
    /// Char position of the word the mouse rests on.
    hover_word: Option<usize>,
    /// Word start of an incomplete list that closed because nothing matched any more.
    requery: Option<usize>,
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// PyCharm-style matching: prefix (any case) first, then camel-hump / subsequence matches.
fn matches(label: &str, prefix: &str) -> Option<u8> {
    if prefix.is_empty() {
        return Some(1);
    }
    if label.starts_with(prefix) {
        return Some(0);
    }
    if label.to_lowercase().starts_with(&prefix.to_lowercase()) {
        return Some(1);
    }
    let mut it = prefix.chars().map(|c| c.to_ascii_lowercase()).peekable();
    let first = label.chars().next().map(|c| c.to_ascii_lowercase());
    if first != prefix.chars().next().map(|c| c.to_ascii_lowercase()) {
        return None;
    }
    for c in label.chars() {
        if it.peek() == Some(&c.to_ascii_lowercase()) {
            it.next();
        }
    }
    it.peek().is_none().then_some(2)
}

/// One-letter kind badge and its color, like PyCharm's completion icons.
fn kind_badge(kind: u32) -> (&'static str, u32) {
    match kind {
        // Method, function, constructor.
        2 => ("m", 0xc77dbb),
        3 | 4 => ("f", 0xc77dbb),
        // Field, property.
        5 | 10 => ("p", 0xcf8e6d),
        6 | 12 => ("v", 0x6aab73),
        7 | 22 => ("c", 0x56a8f5),
        8 => ("I", 0x56a8f5),
        13 | 20 => ("e", 0x56a8f5),
        25 => ("T", 0x56a8f5),
        9 | 19 => ("▣", 0x8c8c8c),
        14 => ("k", 0xcf8e6d),
        21 => ("C", 0x6aab73),
        15 => ("s", 0x8c8c8c),
        _ => ("·", 0x8c8c8c),
    }
}

/// Char ranges of `edits` (line/column) mapped to char positions, plus how much the text
/// before `before` grows: auto-import lines land above the completed word.
fn extra_ranges(e: &Editor, edits: &[brisk_lint::Edit], before: usize) -> (Vec<(std::ops::Range<usize>, String)>, isize) {
    let mut shift = 0isize;
    let ranges = edits
        .iter()
        .map(|x| {
            let r = e.pos_of(x.start)..e.pos_of(x.end).max(e.pos_of(x.start));
            if r.end <= before {
                shift += x.content.chars().count() as isize - r.len() as isize;
            }
            (r, x.content.clone())
        })
        .collect();
    (ranges, shift)
}

impl Editor {
    /// Start of the identifier before the caret.
    pub fn word_start_before_caret(&self) -> usize {
        let caret = self.buffer.primary().head;
        let rope = self.buffer.rope();
        let mut s = caret;
        while s > 0 && is_ident(rope.char(s - 1)) {
            s -= 1;
        }
        s
    }

    fn typed_prefix(&self, start: usize, paths: bool) -> Option<String> {
        let caret = self.buffer.primary().head;
        if caret < start || self.buffer.selections.len() > 1 {
            return None;
        }
        let p: String = self.buffer.rope().slice(start..caret).to_string();
        p.chars().all(|c| is_ident(c) || paths && matches!(c, '.' | '-' | '@' | '+' | '~')).then_some(p)
    }

    /// File and folder names of a path being typed in a string (`./components/Bu`).
    pub fn show_path_completion(&mut self, items: Vec<CompletionItem>, start: usize, cx: &mut Context<Self>) -> bool {
        self.insight.requery = None;
        self.insight.completion = Some(Completion { items, shown: Vec::new(), selected: 0, top: 0, start, incomplete: false, paths: true });
        self.refilter_completion();
        cx.notify();
        self.completion_open()
    }

    /// Completion results for the word starting at `start`.
    pub fn show_completion_list(&mut self, mut items: Vec<CompletionItem>, start: usize, incomplete: bool, cx: &mut Context<Self>) {
        items.extend(self.postfix_items(start));
        self.insight.requery = None;
        self.insight.completion = Some(Completion { items, shown: Vec::new(), selected: 0, top: 0, start, incomplete, paths: false });
        self.refilter_completion();
        cx.notify();
    }

    pub fn completion_open(&self) -> bool {
        self.insight.completion.is_some()
    }

    /// Typing more of the word should ask the server again (its list was incomplete).
    pub fn completion_needs_requery(&self) -> bool {
        match &self.insight.completion {
            Some(c) => c.incomplete,
            None => self.insight.requery.is_some_and(|s| s == self.word_start_before_caret()),
        }
    }

    /// Re-match the list against what is typed now; closes it when nothing matches.
    pub(super) fn refilter_completion(&mut self) {
        let Some(c) = &self.insight.completion else { return };
        let Some(prefix) = self.typed_prefix(c.start, c.paths) else {
            self.insight.completion = None;
            return;
        };
        let mut ranked: Vec<(u8, usize)> = c.items.iter().enumerate().filter_map(|(i, it)| matches(&it.label, &prefix).map(|r| (r, i))).collect();
        // Names already in scope before auto-imports of the same match quality (PyCharm).
        ranked.sort_by_key(|&(r, i)| (r, !c.items[i].extra.is_empty() && c.items[i].kind != 15, i));
        let shown: Vec<usize> = ranked.into_iter().map(|(_, i)| i).collect();
        // A single exact match needs no list.
        // A single exact match needs no list, unless it is a postfix template (`x.if`).
        let exact_only = shown.len() == 1 && c.items[shown[0]].label == prefix && c.items[shown[0]].kind != 15;
        if shown.is_empty() || exact_only {
            if shown.is_empty() && c.incomplete {
                self.insight.requery = Some(c.start);
            }
            self.insight.completion = None;
            return;
        }
        let c = self.insight.completion.as_mut().unwrap();
        c.shown = shown;
        c.selected = 0;
        c.top = 0;
    }

    /// Keys while the completion list is open. Returns true when the list used the key.
    pub fn completion_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(c) = self.insight.completion.as_mut() else { return false };
        let n = c.shown.len();
        match key {
            "up" => c.selected = if c.selected == 0 { n - 1 } else { c.selected - 1 },
            "down" => c.selected = (c.selected + 1) % n,
            "pageup" => c.selected = c.selected.saturating_sub(VISIBLE),
            "pagedown" => c.selected = (c.selected + VISIBLE).min(n - 1),
            // Tab on a live template's abbreviation ("def" is also a keyword item): expand
            // the template, as PyCharm does.
            // In a template's field Tab goes on to the next field, as in PyCharm.
            "tab" if self.template_active() => {
                self.insight.completion = None;
                if !self.template_next(true, cx) {
                    self.accept_completion(true, cx);
                }
                return true;
            }
            "tab" if self.template_before_caret().is_some() => {
                self.insight.completion = None;
                self.expand_live_template(cx);
                return true;
            }
            "enter" | "tab" => {
                self.accept_completion(key == "tab", cx);
                return true;
            }
            "escape" => self.insight.completion = None,
            _ => return false,
        }
        if let Some(c) = self.insight.completion.as_mut() {
            if c.selected < c.top {
                c.top = c.selected;
            } else if c.selected >= c.top + VISIBLE {
                c.top = c.selected + 1 - VISIBLE;
            }
        }
        cx.notify();
        true
    }

    /// Insert the selected item. Tab replaces the rest of the identifier too (PyCharm).
    /// Functions get `()` with the caret inside, unless a `(` already follows.
    pub fn accept_completion(&mut self, replace: bool, cx: &mut Context<Self>) {
        let Some(c) = self.insight.completion.take() else { return };
        let Some(item) = c.shown.get(c.selected).map(|&i| c.items[i].clone()) else { return };
        let caret = self.buffer.primary().head;
        let rope = self.buffer.rope();
        let mut end = caret;
        if replace {
            while end < rope.len_chars() && is_ident(rope.char(end)) {
                end += 1;
            }
        }
        let next = (end < rope.len_chars()).then(|| rope.char(end));
        let (line, _) = self.buffer.pos_to_line_col(caret);
        let line_text = self.buffer.line(line);
        let in_import = matches!(line_text.split_whitespace().next(), Some("import" | "from"));
        let call = matches!(item.kind, 2..=4) && next != Some('(') && !in_import;
        let text = if call { format!("{}()", item.insert) } else { item.insert.clone() };
        // The import line of an auto-import item goes in the same undo step.
        let (mut edits, shift) = extra_ranges(self, &item.extra, c.start);
        edits.retain(|(r, _)| r.end <= c.start || r.start >= end);
        edits.push((c.start..end, text));
        self.buffer.replace_ranges(edits);
        let start = (c.start as isize + shift).max(0) as usize;
        let p = start + item.insert.chars().count() + usize::from(call);
        self.buffer.set_caret(p, false);
        if let Some(raw) = item.resolve.clone() {
            cx.emit(EditorEvent::ResolveCompletion(raw));
        }
        if call {
            cx.emit(EditorEvent::Typed('('));
        }
        self.ensure_caret_visible();
        cx.notify();
    }

    /// Smoke tests: type like the keyboard does (auto-pairs, events).
    #[cfg(feature = "smoke")]
    pub fn type_for_smoke(&mut self, text: &str, cx: &mut Context<Self>) {
        self.insight.doc = None;
        for c in text.chars() {
            if c == '\n' {
                self.buffer.newline();
                self.insight.completion = None;
            } else {
                let tag_pair = self.tag_pair_before_edit();
                self.buffer.type_char(c);
                self.mirror_tag_pair(tag_pair);
                self.after_tag_char(c);
                self.refilter_completion();
                cx.emit(EditorEvent::Typed(c));
            }
        }
        cx.notify();
    }

    /// Smoke tests: select the completion item with this label.
    #[cfg(feature = "smoke")]
    pub fn select_completion_for_smoke(&mut self, label: &str) -> bool {
        let Some(c) = self.insight.completion.as_mut() else { return false };
        match c.shown.iter().position(|&i| c.items[i].label == label) {
            Some(i) => {
                c.selected = i;
                true
            }
            None => false,
        }
    }

    /// Smoke tests: Esc on the completion list.
    #[cfg(feature = "smoke")]
    pub fn close_completion_for_smoke(&mut self) {
        self.insight.completion = None;
    }

    /// Smoke tests: what the code-insight popups show.
    #[cfg(feature = "smoke")]
    pub fn insight_summary(&self) -> String {
        let c = self.insight.completion.as_ref().map(|c| {
            c.shown
                .iter()
                .take(5)
                .map(|&i| if c.items[i].extra.is_empty() { c.items[i].label.clone() } else { format!("{} [{}]", c.items[i].label, c.items[i].detail) })
                .collect::<Vec<_>>()
        });
        let d = self.insight.doc.as_ref().map(|d| d.blocks.len());
        let s = self.insight.signature.as_ref().map(|s| (s.label.clone(), s.active));
        let preview = self.insight.completion.as_ref().and_then(|c| c.shown.get(c.selected).map(|&i| c.items[i].doc.trim().chars().count())).filter(|&n| n > 0);
        format!("completion {c:?}, preview {preview:?} chars, doc blocks {d:?}, signature {s:?}")
    }

    /// What Quick Documentation and the completion panel show as text, after Markdown:
    /// for smokes checking that no `&gt;` or `\_` leaks through.
    #[cfg(feature = "smoke")]
    pub fn doc_shown_text(&self) -> (Option<String>, Option<String>) {
        let plain = |blocks: &[DocBlock]| {
            blocks
                .iter()
                .map(|b| match b {
                    DocBlock::Code(c) => c.clone(),
                    DocBlock::Text(t) => brisk_lsp::parse_doc_text(t, false).text,
                    DocBlock::Rule => "---".into(),
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let quick = self.insight.doc.as_ref().map(|d| plain(&d.blocks));
        let preview = self
            .insight
            .completion
            .as_ref()
            .and_then(|c| c.shown.get(c.selected).map(|&i| plain(&brisk_lsp::doc_blocks(c.items[i].doc.trim()))))
            .filter(|t| !t.is_empty());
        (quick, preview)
    }

    pub fn signature_open(&self) -> bool {
        self.insight.signature.is_some()
    }

    pub fn show_doc(&mut self, markdown: &str, anchor: Anchor, cx: &mut Context<Self>) {
        if let Anchor::Mouse(p, _) = anchor {
            // The mouse moved on, or a list is in the way.
            if self.insight.hover_word != Some(self.buffer.word_range_at(p).start) || self.insight.completion.is_some() {
                return;
            }
        }
        let blocks = brisk_lsp::doc_blocks(markdown);
        self.insight.doc = (!blocks.is_empty()).then_some(DocPopup { blocks, anchor, source: None, add_type: None });
        cx.notify();
    }

    /// Quick Documentation: where the symbol shown is defined.
    /// Offers "Add type hint" in the open Quick Documentation.
    pub fn set_doc_add_type(&mut self, at: usize, ty: String, cx: &mut Context<Self>) {
        if let Some(d) = self.insight.doc.as_mut() {
            d.add_type = Some((at, ty));
            cx.notify();
        }
    }

    pub fn set_doc_source(&mut self, path: std::path::PathBuf, line: usize, label: String, cx: &mut Context<Self>) {
        if let Some(d) = self.insight.doc.as_mut() {
            d.source = Some((path, line, label));
            cx.notify();
        }
    }

    /// The Quick Documentation's definition link and the Parameter Info lines, for smokes.
    #[cfg(feature = "smoke")]
    pub fn insight_for_smoke(&self) -> (Option<String>, Vec<String>) {
        // The current parameter in **bold**.
        let sig = self
            .insight
            .signature
            .as_ref()
            .map(|s| {
                let mut label: Vec<char> = s.label.chars().collect();
                if let Some(r) = s.active.and_then(|a| s.params.get(a)).filter(|r| r.start <= r.end && r.end <= label.len()) {
                    label.splice(r.end..r.end, ['*', '*']);
                    label.splice(r.start..r.start, ['*', '*']);
                }
                let label: String = label.into_iter().collect();
                if s.overloads.is_empty() {
                    vec![label]
                } else {
                    s.overloads.iter().enumerate().map(|(i, l)| if i == s.current { label.clone() } else { l.clone() }).collect()
                }
            })
            .unwrap_or_default();
        (self.insight.doc.as_ref().and_then(|d| d.source.as_ref().map(|s| s.2.clone())), sig)
    }

    pub fn show_signature(&mut self, sig: Option<Signature>, cx: &mut Context<Self>) {
        self.insight.signature = sig;
        cx.notify();
    }

    /// Escape: close the topmost code-insight popup. Returns false when none was open.
    pub fn close_insight(&mut self) -> bool {
        self.insight.requery = None;
        self.insight.completion.take().is_some() || self.insight.doc.take().is_some() || self.insight.signature.take().is_some()
    }

    /// Called from mouse move when no problem tooltip is shown: after a rest on a word,
    /// ask the workspace for its documentation.
    pub(super) fn hover_for_doc(&mut self, pos: Option<usize>, at: Point<Pixels>, cx: &mut Context<Self>) {
        // Elsewhere hover shows Tailwind classes' CSS (workspace/css_ui.rs).
        if !self.is_python() && !self.path.as_deref().is_some_and(|p| brisk_web::css::file_kind(p).is_some()) {
            return;
        }
        let word = pos.filter(|&p| p < self.buffer.len_chars() && is_ident(self.buffer.rope().char(p))).map(|p| self.buffer.word_range_at(p).start);
        if word == self.insight.hover_word {
            return;
        }
        self.insight.hover_word = word;
        self.insight.hover_gen += 1;
        if matches!(self.insight.doc.as_ref().map(|d| d.anchor), Some(Anchor::Mouse(..))) {
            self.insight.doc = None;
            cx.notify();
        }
        let (Some(p), my) = (pos, self.insight.hover_gen) else { return };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOVER_DELAY).await;
            let _ = this.update(cx, |e, cx| {
                if e.insight.hover_gen == my {
                    cx.emit(EditorEvent::HoverDoc(p, at));
                }
            });
        })
        .detach();
    }

    pub(super) fn mouse_left_text(&mut self, cx: &mut Context<Self>) {
        if self.insight.hover_word.take().is_some() {
            self.insight.hover_gen += 1;
            if matches!(self.insight.doc.as_ref().map(|d| d.anchor), Some(Anchor::Mouse(..))) {
                self.insight.doc = None;
                cx.notify();
            }
        }
    }

    /// Window point of a char position (approximate x from the monospace advance).
    fn point_of(&self, pos: usize) -> Option<Point<Pixels>> {
        let l = self.layout.as_ref()?;
        let (line, col) = self.buffer.pos_to_line_col(pos);
        let y = l.bounds.top() + px(self.row_of(line) as f32 * line_height() - self.scroll_y);
        Some(point(l.text_x + l.char_w * col as f32, y))
    }

    pub(super) fn render_insight(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let mut out = Vec::new();
        let Some(l) = self.layout.as_ref() else { return out };
        let origin = l.bounds.origin;
        // Popups stay inside the editor: near its right edge they move left (a Tailwind class
        // list at the end of a long line would be cut off otherwise).
        let width = l.bounds.size.width;
        let fit = |x: Pixels, w: f32| x.min(width - px(w + 4.)).max(px(0.));
        let char_w = l.char_w;
        let caret = self.buffer.primary().head;
        // Parameter info sits above the caret line.
        if let Some(sig) = &self.insight.signature {
            if let Some(p) = self.point_of(caret) {
                let rel = p - origin;
                let mut hl = Vec::new();
                if let Some(r) = sig.active.and_then(|a| sig.params.get(a)).filter(|r| r.start <= r.end) {
                    let b = |c: usize| sig.label.char_indices().nth(c).map(|(b, _)| b).unwrap_or(sig.label.len());
                    hl.push((
                        b(r.start)..b(r.end),
                        HighlightStyle { font_weight: Some(gpui::FontWeight::BOLD), color: Some(Theme::text()), ..Default::default() },
                    ));
                }
                // As in PyCharm: every overload on its own line, the matching one in full colour
                // with the current parameter in bold; `<no parameters>` for a call without any.
                let active_line = if sig.params.is_empty() && sig.overloads.is_empty() {
                    gpui::div().child("<no parameters>").into_any_element()
                } else {
                    gpui::div().child(StyledText::new(sig.label.clone()).with_highlights(hl)).into_any_element()
                };
                let lines: Vec<gpui::AnyElement> = if sig.overloads.is_empty() {
                    vec![active_line]
                } else {
                    let mut active_line = Some(active_line);
                    sig.overloads
                        .iter()
                        .enumerate()
                        .map(|(i, l)| {
                            if i == sig.current {
                                active_line.take().unwrap_or_else(|| gpui::div().into_any_element())
                            } else {
                                gpui::div().text_color(Theme::text_dim()).child(l.clone()).into_any_element()
                            }
                        })
                        .collect()
                };
                let rows = lines.len() as f32;
                out.push(
                    gpui::div()
                        .absolute()
                        .left(rel.x.max(px(4.)) - px(12.))
                        .top((rel.y - px(8. + rows * (line_height().max(17.)))).max(px(0.)))
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(5.))
                        .border_1()
                        .border_color(Theme::divider())
                        .bg(Theme::panel())
                        .shadow_md()
                        .font_family(mono_font())
                        .text_size(px(12.5))
                        .text_color(Theme::text_muted())
                        .flex()
                        .flex_col()
                        .whitespace_nowrap()
                        .children(lines)
                        .into_any_element(),
                );
            }
        }
        if let Some(c) = &self.insight.completion {
            if let Some(p) = self.point_of(c.start) {
                let mut rel = p - origin + point(px(-22.), px(line_height() + 2.));
                rel.x = fit(rel.x, 440.);
                let rows = c.shown.iter().enumerate().skip(c.top).take(VISIBLE).map(|(i, &ix)| {
                    let it = &c.items[ix];
                    let (badge, color) = kind_badge(it.kind);
                    gpui::div()
                        .id(("completion", i))
                        .h(px(ROW_H))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(6.))
                        .when(i == c.selected, |d| d.bg(Theme::selection_row()))
                        .child(gpui::div().w(px(14.)).text_color(gpui::rgb(color)).child(badge))
                        .child(gpui::div().text_color(Theme::text()).whitespace_nowrap().child(it.label.clone()))
                        .child(
                            gpui::div()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_right()
                                .text_color(Theme::text_dim())
                                .text_size(px(12.))
                                .child(it.detail.clone()),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |e, ev: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                if let Some(c) = e.insight.completion.as_mut() {
                                    c.selected = i;
                                }
                                if ev.click_count >= 2 {
                                    e.accept_completion(false, cx);
                                }
                                cx.notify();
                            }),
                        )
                });
                // Documentation of the selected item, beside the list (PyCharm's preview).
                let doc = c.shown.get(c.selected).map(|&i| c.items[i].doc.trim()).filter(|d| !d.is_empty());
                if let Some(doc) = doc {
                    let blocks = brisk_lsp::doc_blocks(doc);
                    // Beside the list when it fits, else on its left, else under it.
                    let list_h = VISIBLE.min(c.shown.len()) as f32 * ROW_H + 6.;
                    let (dx, dy) = if rel.x + px(444. + 380.) <= width {
                        (rel.x + px(444.), rel.y)
                    } else if rel.x >= px(384.) {
                        (rel.x - px(384.), rel.y)
                    } else {
                        (rel.x, rel.y + px(list_h))
                    };
                    out.push(
                        gpui::div()
                            .id("completion-doc")
                            .absolute()
                            .left(dx)
                            .top(dy)
                            .w(px(380.))
                            .max_h(px(VISIBLE.min(c.shown.len()).max(6) as f32 * ROW_H + 4.))
                            .overflow_hidden()
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(5.))
                            .border_1()
                            .border_color(Theme::divider())
                            .bg(Theme::panel())
                            .shadow_lg()
                            .text_size(px(12.5))
                            .text_color(Theme::text_muted())
                            .cursor(gpui::CursorStyle::Arrow)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .children(super::doc_view::doc_elements(&blocks, "completion-doc-text", true))
                            .into_any_element(),
                    );
                }
                out.push(
                    gpui::div()
                        .id("completion-list")
                        .absolute()
                        .left(rel.x.max(px(0.)))
                        .top(rel.y)
                        .w(px(440.))
                        .py(px(2.))
                        .rounded(px(5.))
                        .border_1()
                        .border_color(Theme::divider())
                        .bg(Theme::panel())
                        .shadow_lg()
                        .text_size(px(13.))
                        .font_family(mono_font())
                        .cursor(gpui::CursorStyle::Arrow)
                        .children(rows)
                        .into_any_element(),
                );
            }
        }
        if let Some(d) = &self.insight.doc {
            let at = match d.anchor {
                Anchor::Caret => self.point_of(caret),
                Anchor::Mouse(pos, m) => self.point_of(pos).map(|p| point(m.x.min(p.x + px(400.)), p.y)),
            };
            if let Some(p) = at {
                let mut rel = p - origin + point(px(0.), px(line_height() + 2.));
                // Width guess for keeping the popup inside the editor: code lines by their
                // length, wrapped text at the popup's full width.
                let guess = d
                    .blocks
                    .iter()
                    .map(|b| match b {
                        DocBlock::Code(c) => c.lines().map(|l| l.chars().count()).max().unwrap_or(0) as f32 * f32::from(char_w) + 24.,
                        DocBlock::Text(t) if t.len() < 60 => t.len() as f32 * 7.5 + 24.,
                        _ => 620.,
                    })
                    .fold(160f32, f32::max)
                    .min(620.);
                rel.x = fit(rel.x, guess).max(px(4.));
                let blocks = super::doc_view::doc_elements(&d.blocks, "quick-doc-text", false);
                // The definition's module and line on top, as PyCharm's header link.
                let source = d.source.clone().map(|(path, line, label)| {
                    gpui::div()
                        .id("quick-doc-source")
                        .px(px(10.))
                        .pt(px(6.))
                        .text_size(px(12.))
                        .text_color(Theme::accent())
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .child(label)
                        .on_click(cx.listener(move |e, _, _, cx| {
                            e.insight.doc = None;
                            cx.emit(super::EditorEvent::OpenLocation(path.clone(), line));
                        }))
                });
                // A variable without a type hint: one click writes the simple type ty inferred.
                let add_type = d.add_type.clone().map(|(at, ty)| {
                    let shown = format!(": {ty}");
                    gpui::div()
                        .id("quick-doc-add-type")
                        .mx(px(8.))
                        .mb(px(8.))
                        .mt(px(2.))
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(5.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .bg(Theme::hover_row())
                        .cursor_pointer()
                        .hover(|s| s.bg(Theme::selection()))
                        .child(crate::icons::icon("plus", 13., Theme::accent()))
                        .child(gpui::div().text_size(px(12.5)).text_color(Theme::text()).child("Add type hint"))
                        .child(gpui::div().text_size(px(12.5)).font_family(mono_font()).text_color(Theme::text_dim()).child(shown))
                        .on_click(cx.listener(move |e, _, _, cx| e.add_type_hint(at, &ty, cx)))
                });
                out.push(
                    gpui::div()
                        .id("quick-doc")
                        .absolute()
                        .left(rel.x.max(px(4.)))
                        .top(rel.y)
                        .max_w(px(620.))
                        .max_h(px(360.))
                        .overflow_y_scroll()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(Theme::divider())
                        .bg(Theme::panel())
                        .shadow_lg()
                        .cursor(gpui::CursorStyle::Arrow)
                        .on_mouse_move(|_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                        .children(source)
                        .children(blocks)
                        .children(add_type)
                        .into_any_element(),
                );
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn completion_matching() {
        assert_eq!(matches("path", "pa"), Some(0));
        assert_eq!(matches("PathLike", "pa"), Some(1));
        assert_eq!(matches("getcwd", "gcw"), Some(2));
        assert_eq!(matches("environ", "gcw"), None);
        assert_eq!(matches("anything", ""), Some(1));
    }
}
