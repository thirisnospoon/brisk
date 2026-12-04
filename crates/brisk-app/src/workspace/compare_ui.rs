//! Compare files, as in PyCharm: two files selected in the Project view (Ctrl+click or
//! Shift+click) and Ctrl+D, or Compare Files in the right-click menu, open the side-by-side
//! diff. With one file selected Ctrl+D asks for the other one. Compare with Clipboard
//! (editor menu, Find Action) diffs the clipboard against the selection or the whole file.
//!
//! The right side is the file's editor (the tab's when it is open), so it can be edited in
//! the diff; the left side is read-only.

use super::menu_ui::{Entry, MenuFn};
use super::{PopupItem, PopupKind, Target, Workspace};
use crate::diff_view::DiffView;
use brisk_keymap::Action;
use brisk_project::NodeId;
use gpui::prelude::*;
use gpui::{Context, Modifiers, Window};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Files above this size are not compared (the diff aligns whole files in memory).
const MAX_COMPARE: u64 = 20 * 1024 * 1024;

#[derive(Default)]
pub struct Compare {
    /// Extra rows selected with Ctrl / Shift in the Project view (the main selection is
    /// `tree_selected`).
    pub multi: Vec<NodeId>,
    /// Compare With…: the file chosen first.
    base: Option<PathBuf>,
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A file's text for a diff, or why it cannot be shown.
fn read_text(p: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(p).map_err(|e| format!("Cannot read {}: {e}", name_of(p)))?;
    if meta.len() > MAX_COMPARE {
        return Err(format!("{} is too large to compare", name_of(p)));
    }
    let bytes = std::fs::read(p).map_err(|e| format!("Cannot read {}: {e}", name_of(p)))?;
    let s = String::from_utf8(bytes).map_err(|_| format!("{} is a binary file", name_of(p)))?;
    Ok(s.replace("\r\n", "\n"))
}

impl Workspace {
    /// A click on a row of the Project view: Ctrl adds or removes it, Shift selects the
    /// rows from the selected one to it. Returns true when the click was taken.
    pub(super) fn compare_tree_click(&mut self, id: NodeId, m: &Modifiers, cx: &mut Context<Self>) -> bool {
        if !(m.control || m.shift) || m.alt {
            self.compare.multi.clear();
            return false;
        }
        let Some(cur) = self.tree_selected else {
            self.compare.multi.clear();
            return false;
        };
        if m.shift {
            let rows = self.tree.rows();
            let (Some(a), Some(b)) = (rows.iter().position(|r| r.id == cur), rows.iter().position(|r| r.id == id)) else { return false };
            let (lo, hi) = (a.min(b), a.max(b));
            self.compare.multi = rows[lo..=hi].iter().map(|r| r.id).filter(|r| *r != cur).collect();
        } else if id == cur {
            // Ctrl+click on the main row: the next extra row takes its place.
            match self.compare.multi.pop() {
                Some(next) => self.tree_selected = Some(next),
                None => return true,
            }
        } else if let Some(i) = self.compare.multi.iter().position(|r| *r == id) {
            self.compare.multi.remove(i);
        } else {
            self.compare.multi.push(id);
        }
        cx.notify();
        true
    }

    pub(super) fn tree_row_selected(&self, id: NodeId) -> bool {
        self.tree_selected == Some(id) || self.compare.multi.contains(&id)
    }

    /// The files selected in the Project view, the main selection first.
    fn selected_files(&self) -> Vec<PathBuf> {
        self.tree_selected
            .into_iter()
            .chain(self.compare.multi.iter().copied())
            .filter_map(|id| self.tree.nodes.get(id))
            .filter(|n| !n.is_dir)
            .map(|n| n.path.clone())
            .collect()
    }

    pub(super) fn compare_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match action {
            Action::CompareFiles => {
                let files = self.selected_files();
                match files.as_slice() {
                    [a, b] => self.compare_files(a.clone(), b.clone(), window, cx),
                    [a] => self.compare_with(a.clone()),
                    [] => match self.active_editor().and_then(|e| e.read(cx).path.clone()) {
                        Some(p) if !self.tree_focus.is_focused(window) => self.compare_with(p),
                        _ => self.status = "Select one or two files to compare".into(),
                    },
                    _ => self.status = "Select two files to compare".into(),
                }
                true
            }
            Action::CompareWithClipboard => {
                self.compare_with_clipboard(window, cx);
                true
            }
            _ => false,
        }
    }

    /// Compare With…: pick the second file.
    fn compare_with(&mut self, base: PathBuf) {
        self.status = format!("Compare {} with…", name_of(&base));
        self.compare.base = Some(base);
        self.open_popup(PopupKind::CompareWith);
    }

    pub(super) fn compare_with_items(&self, q: &str) -> Vec<PopupItem> {
        let base = self.compare.base.as_deref();
        self.file_items(q, 50)
            .into_iter()
            .filter_map(|mut it| match it.target {
                Target::File(p) if Some(p.as_path()) != base => {
                    it.target = Target::CompareWith(p);
                    Some(it)
                }
                _ => None,
            })
            .collect()
    }

    pub(super) fn compare_pick(&mut self, other: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(base) = self.compare.base.take() {
            self.compare_files(base, other, window, cx);
        }
    }

    /// The diff of `a` (left, read-only) and `b` (right, its editor). Both are read off the UI
    /// thread; an open tab's text is used as it is.
    pub(super) fn compare_files(&mut self, a: PathBuf, b: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let open_text = |p: &Path, cx: &gpui::App| self.editors().find(|e| e.read(cx).path.as_deref() == Some(p)).map(|e| e.read(cx).text_string());
        let (a_open, b_open) = (open_text(&a, cx), open_text(&b, cx));
        let (a2, b2) = (a.clone(), b.clone());
        let b_is_open = b_open.is_some();
        let task = cx.background_executor().spawn(async move {
            let left = match a_open {
                Some(t) => t,
                None => read_text(&a2)?,
            };
            // The right side's editor reads the file itself; this only checks that it can.
            if b_open.is_none() {
                read_text(&b2)?;
            }
            Ok::<_, String>(left)
        });
        let (ra, rb) = (self.rel(&a), self.rel(&b));
        cx.spawn_in(window, async move |this, cx| {
            let left = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let left = match left {
                    Ok(l) => l,
                    Err(e) => return this.show_toast(e, true, cx),
                };
                let tab = this.editors().find(|e| e.read(cx).path.as_deref() == Some(b.as_path())).cloned();
                let (editor, owned) = match tab {
                    Some(e) => (e, false),
                    None if !b_is_open => (cx.new(|cx| crate::editor::Editor::open(&b, cx)), true),
                    None => return,
                };
                let title = format!("{} ↔ {}", name_of(&a), name_of(&b));
                let view = cx.new(|cx| DiffView::new_live(title, Some(b.clone()), ra, left, rb, editor, owned, cx));
                this.compare.multi.clear();
                this.open_diff(view, window, cx);
            });
        })
        .detach();
    }

    /// The clipboard (left) against the selection or the whole file (right).
    fn compare_with_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor().cloned() else {
            self.status = "Open a file to compare with the clipboard".into();
            return;
        };
        let Some(clip) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            return self.show_toast("The clipboard has no text".into(), true, cx);
        };
        let clip = clip.replace("\r\n", "\n");
        let (path, sel) = {
            let e = ed.read(cx);
            (e.path.clone(), e.buffer.selected_text())
        };
        let name = path.as_deref().map(name_of).unwrap_or_else(|| "Untitled".into());
        let view = if sel.is_empty() {
            let title = format!("Clipboard ↔ {name}");
            cx.new(|cx| DiffView::new_live(title, path.clone(), "Clipboard".into(), clip, name.clone(), ed, false, cx))
        } else {
            let title = format!("Clipboard ↔ selection of {name}");
            cx.new(|cx| DiffView::new(title, path.clone(), "Clipboard".into(), &clip, format!("Selection of {name}"), &sel, cx))
        };
        self.open_diff(view, window, cx);
    }

    /// A right click on a row (before it becomes the selected one): inside the multiple
    /// selection it keeps it, elsewhere it drops it.
    pub(super) fn compare_right_click(&mut self, id: NodeId) {
        match self.compare.multi.iter().position(|r| *r == id) {
            Some(i) => {
                self.compare.multi.remove(i);
                self.compare.multi.extend(self.tree_selected);
            }
            None if self.tree_selected != Some(id) => self.compare.multi.clear(),
            None => {}
        }
    }

    /// Project view right-click entries for files.
    pub(super) fn compare_menu_entries(&self) -> Vec<Entry> {
        let files = self.selected_files();
        let shortcut = self.resolver.keymap().shortcut_label(Action::CompareFiles).unwrap_or_default();
        let run: MenuFn = Rc::new(|this, window, cx| {
            this.compare_action(Action::CompareFiles, window, cx);
        });
        match files.len() {
            2 => vec![Entry::Item { label: "Compare Files".into(), shortcut, enabled: true, run }],
            1 => vec![Entry::Item { label: "Compare With…".into(), shortcut, enabled: true, run }],
            _ => Vec::new(),
        }
    }
}
