//! Go to Implementation (Ctrl+Alt+B) and Go to Super Method (Ctrl+U), from ty's
//! `textDocument/implementation` and type hierarchy. Nothing runs until asked.

use super::{PopupItem, PopupKind, Target, Workspace};
use crate::editor::Editor;
use brisk_lint::Pos;
use brisk_lsp::{HierItem, Location};
use brisk_syntax::OutlineKind;
use gpui::{Context, Entity, Window};
use std::path::{Path, PathBuf};

/// How deep Go to Super Method looks through base classes for the method.
const SUPER_DEPTH: usize = 6;
/// Type Hierarchy: levels of base classes and of subclasses.
const TYPE_DEPTH: usize = 8;
/// Call Hierarchy: levels of callers (each level is one request per caller).
const CALL_DEPTH: usize = 3;
/// Rows per section of a hierarchy popup.
const MAX_ROWS: usize = 150;

impl Workspace {
    /// Ctrl+Alt+B: the subclasses of a class, the overrides of a method. One goes straight
    /// there, several open "Choose Implementation".
    pub(super) fn goto_implementation(&mut self, ed: Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((ty, path, p)) = self.ty_at_caret(&ed, cx) else { return self.no_ty("Go to Implementation") };
        let fut = ty.implementation(&path, p);
        cx.spawn_in(window, async move |this, cx| {
            let res = fut.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match res {
                    Ok(locs) => {
                        // The declaration under the caret is not one of its implementations.
                        let locs: Vec<Location> = locs.into_iter().filter(|l| !(l.path == path && l.start.line == p.line)).collect();
                        match locs.len() {
                            0 => this.status = "No implementations found".into(),
                            1 => this.navigate_to(
                                super::lsp_ui::NavPos { path: locs[0].path.clone(), line: locs[0].start.line, col: locs[0].start.col },
                                window,
                                cx,
                            ),
                            _ => {
                                let places = locs.into_iter().map(|l| (l.path, l.start)).collect();
                                this.choose_place("Choose Implementation", places, cx);
                            }
                        }
                    }
                    Err(e) => this.status = format!("ty: {e}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Ctrl+U: in a method, the method it overrides (looking up the base classes); in a
    /// class, its base classes.
    pub(super) fn goto_super(&mut self, ed: Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        let (outline, chain) = ed.update(cx, |e, _| e.caret_scope());
        let inner: Vec<&brisk_syntax::OutlineItem> = chain.iter().map(|&i| &outline[i]).collect();
        // The innermost class, and the method directly inside it (if the caret is in one).
        let Some(ci) = inner.iter().rposition(|o| o.kind == OutlineKind::Class) else {
            self.status = "Go to Super Method works in a method or a class".into();
            return cx.notify();
        };
        let class = inner[ci];
        let method = inner.get(ci + 1).filter(|o| o.kind == OutlineKind::Method).map(|o| o.name.clone());
        let at = {
            let e = ed.read(cx);
            let line = e.buffer.line(class.line);
            let col = name_col(&line, "class", &class.name).unwrap_or(0);
            Pos { line: class.line, col }
        };
        let Some((ty, path, _)) = self.ty_at_caret(&ed, cx) else { return self.no_ty("Go to Super Method") };
        let prep = ty.prepare_hierarchy(&path, at, false);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Some(start)) = prep.await.map(|v| v.into_iter().next()) else {
                let _ = this.update(cx, |this, cx| {
                    this.status = "ty does not know this class".into();
                    cx.notify();
                });
                return;
            };
            let mut supers = ty.types(&start, true).await.unwrap_or_default();
            supers.retain(|s| s.name != "object");
            let Some(method) = method else {
                let _ = this.update(cx, |this, cx| {
                    match supers.len() {
                        0 => this.status = "No super classes found".into(),
                        _ => {
                            let places = supers.into_iter().map(|s| (s.path, s.at)).collect();
                            this.choose_place("Choose Super Class", places, cx);
                        }
                    }
                    cx.notify();
                });
                return;
            };
            // Breadth first through the bases (Python's lookup is close to this for the usual
            // single and simple multiple inheritance); `object` is never interesting.
            let mut level: Vec<HierItem> = supers;
            let mut seen: Vec<(PathBuf, usize)> = Vec::new();
            let mut found: Option<(PathBuf, Pos)> = None;
            for _ in 0..SUPER_DEPTH {
                let mut next = Vec::new();
                for s in &level {
                    if s.name == "object" || seen.contains(&(s.path.clone(), s.at.line)) {
                        continue;
                    }
                    seen.push((s.path.clone(), s.at.line));
                    let text = this.update(cx, |this, cx| this.text_of(&s.path, cx)).ok().flatten().unwrap_or_default();
                    if let Some(p) = method_in_class(&text, s.at.line, &method) {
                        found = Some((s.path.clone(), p));
                        break;
                    }
                    next.extend(ty.types(s, true).await.unwrap_or_default());
                }
                if found.is_some() || next.is_empty() {
                    break;
                }
                level = next;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                match found {
                    Some((path, p)) => this.navigate_to(super::lsp_ui::NavPos { path, line: p.line, col: p.col }, window, cx),
                    None => this.status = format!("No super method of '{method}' found"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Ctrl+H (`calls` false): the base classes of the class at the caret and its
    /// subclasses, as trees. Ctrl+Alt+H: the callers of the function at the caret and what it
    /// calls. A popup like PyCharm's hierarchy view, built when asked and then dropped.
    pub(super) fn hierarchy(&mut self, ed: Entity<Editor>, calls: bool, window: &mut Window, cx: &mut Context<Self>) {
        let what = if calls { "Call Hierarchy" } else { "Type Hierarchy" };
        let Some((ty, path, p)) = self.ty_at_caret(&ed, cx) else { return self.no_ty(what) };
        // Without a name under the caret: the enclosing class or function.
        let fallback = {
            let (outline, chain) = ed.update(cx, |e, _| e.caret_scope());
            let want = |o: &&brisk_syntax::OutlineItem| if calls { o.kind != OutlineKind::Class } else { o.kind == OutlineKind::Class };
            chain.iter().map(|&i| &outline[i]).rev().find(want).map(|o| {
                let line = ed.read(cx).buffer.line(o.line);
                let kw = if o.kind == OutlineKind::Class { "class" } else { "def" };
                Pos { line: o.line, col: name_col(&line, kw, &o.name).unwrap_or(0) }
            })
        };
        let prep = move |at: Pos| ty.prepare_hierarchy(&path, at, calls);
        let (first, second) = (prep(p), fallback.map(prep));
        let ty = self.lsp.ty.clone();
        let ty = match ed.read(cx).path.as_deref().and_then(|f| self.server_for(f)).or(ty) {
            Some(t) => t,
            None => return self.no_ty(what),
        };
        cx.spawn_in(window, async move |this, cx| {
            let mut root = first.await.ok().and_then(|v| v.into_iter().next());
            if root.is_none() {
                if let Some(f) = second {
                    root = f.await.ok().and_then(|v| v.into_iter().next());
                }
            }
            let Some(root) = root else {
                let _ = this.update(cx, |this, cx| {
                    this.status = if calls { "No function or method at the caret".into() } else { "No class at the caret".into() };
                    cx.notify();
                });
                return;
            };
            // Subclasses: ty's typeHierarchy/subtypes goes through every module of the
            // environment (seconds, and ty keeps some 170 MB more for good), while its
            // implementations of a class are found from the project at no visible cost. Each
            // one's own base classes then say where it goes in the tree.
            let mut subs: Vec<(HierItem, Vec<(PathBuf, usize)>)> = Vec::new();
            if !calls {
                let locs = ty.implementation(&root.path, root.at).await.unwrap_or_default();
                for l in locs.into_iter().filter(|l| !(l.path == root.path && l.start.line == root.at.line)).take(MAX_ROWS) {
                    let Some(item) = ty.prepare_hierarchy(&l.path, l.start, false).await.ok().and_then(|v| v.into_iter().next()) else { continue };
                    let parents = ty.types(&item, true).await.unwrap_or_default().into_iter().map(|p| (p.path, p.at.line)).collect();
                    subs.push((item, parents));
                }
            }
            // Depth-first, so each node is followed by its children.
            let mut sections: Vec<(String, Vec<(usize, HierItem)>)> = Vec::new();
            let specs: &[(bool, usize)] = if calls { &[(true, CALL_DEPTH), (false, 1)] } else { &[(true, TYPE_DEPTH), (false, TYPE_DEPTH)] };
            for &(up, depth) in specs {
                let mut rows: Vec<(usize, HierItem)> = Vec::new();
                let mut seen: Vec<(PathBuf, usize)> = vec![(root.path.clone(), root.at.line)];
                let mut stack: Vec<(usize, HierItem)> = vec![(0, root.clone())];
                while let Some((d, item)) = stack.pop() {
                    if d > 0 {
                        rows.push((d - 1, item.clone()));
                    }
                    if d >= depth || rows.len() >= MAX_ROWS {
                        continue;
                    }
                    let kids: Vec<HierItem> = if calls {
                        ty.calls(&item, up).await.unwrap_or_default().into_iter().map(|c| c.item).collect()
                    } else if up {
                        ty.types(&item, true).await.unwrap_or_default()
                    } else {
                        let key = (item.path.clone(), item.at.line);
                        subs.iter().filter(|(_, ps)| ps.contains(&key)).map(|(s, _)| s.clone()).collect()
                    };
                    for k in kids.into_iter().rev() {
                        if k.name == "object" || seen.contains(&(k.path.clone(), k.at.line)) {
                            continue;
                        }
                        seen.push((k.path.clone(), k.at.line));
                        stack.push((d + 1, k));
                    }
                }
                let title = match (calls, up) {
                    (true, true) => format!("Callers of '{}'", root.name),
                    (true, false) => format!("Callees of '{}'", root.name),
                    (false, true) => format!("Supertypes of '{}'", root.name),
                    (false, false) => format!("Subtypes of '{}'", root.name),
                };
                sections.push((title, rows));
            }
            let _ = this.update(cx, |this, cx| {
                let mut items = Vec::new();
                for (title, rows) in sections {
                    let empty = rows.is_empty();
                    items.push(PopupItem {
                        label: title,
                        detail: if empty { "none".into() } else { String::new() },
                        hint: String::new(),
                        target: Target::Heading,
                    });
                    for (depth, item) in rows {
                        items.push(this.hier_row(depth + 1, &item, cx));
                    }
                }
                this.problems.intents = items;
                this.problems.intents_title = Some(what);
                this.open_popup(PopupKind::Intentions);
                // The first real row, not the heading.
                if let Some(p) = &mut this.popup {
                    p.selected = this.problems.intents.iter().position(|i| !matches!(i.target, Target::Heading)).unwrap_or(0);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn hier_row(&self, depth: usize, item: &HierItem, cx: &gpui::App) -> PopupItem {
        let text = self.text_of(&item.path, cx).unwrap_or_default();
        let (mut label, kind) = qualified_at(&text, item.at.line);
        if kind == OutlineKind::Variable {
            label = item.name.clone();
        }
        let kind = match item.kind {
            5 => OutlineKind::Class,
            6 => OutlineKind::Method,
            _ if kind == OutlineKind::Variable => OutlineKind::Function,
            _ => kind,
        };
        PopupItem {
            label: format!("{}{label}", "    ".repeat(depth.saturating_sub(1))),
            detail: format!("{}:{}", self.short_path(&item.path), item.at.line + 1),
            hint: String::new(),
            target: Target::Symbol(item.path.clone(), item.at.line, item.at.col, kind),
        }
    }

    /// A path relative to the project, or just the file name for one outside it (a library,
    /// typeshed).
    fn short_path(&self, path: &Path) -> String {
        path.strip_prefix(&self.root)
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
    }

    /// The text of a file: the open editor's, else from disk.
    pub(super) fn text_of(&self, f: &Path, cx: &gpui::App) -> Option<String> {
        match self.editors().find(|e| e.read(cx).path.as_deref() == Some(f)) {
            Some(e) => Some(e.read(cx).text_string()),
            None => brisk_search::read_text(f),
        }
    }

    /// A popup of places to go to, labelled the way PyCharm's choosers are: `Class`,
    /// `Class.method` or `function`, with the file and line on the right.
    pub(super) fn choose_place(&mut self, title: &'static str, mut places: Vec<(PathBuf, Pos)>, cx: &mut Context<Self>) {
        places.sort_by(|a, b| (&a.0, a.1.line).cmp(&(&b.0, b.1.line)));
        places.dedup_by(|a, b| a.0 == b.0 && a.1.line == b.1.line);
        let mut texts: Vec<(PathBuf, String)> = Vec::new();
        let items = places
            .into_iter()
            .map(|(path, p)| {
                if !texts.iter().any(|t| t.0 == path) {
                    let t = self.text_of(&path, cx).unwrap_or_default();
                    texts.push((path.clone(), t));
                }
                let text = &texts.iter().find(|t| t.0 == path).expect("just added").1;
                let (label, kind) = qualified_at(text, p.line);
                let rel = self.short_path(&path);
                PopupItem { label, detail: format!("{rel}:{}", p.line + 1), hint: String::new(), target: Target::Symbol(path, p.line, p.col, kind) }
            })
            .collect();
        self.problems.intents = items;
        self.problems.intents_title = Some(title);
        self.open_popup(PopupKind::Intentions);
    }
}

/// The column of `name` after `keyword` on a definition line (`class Child(Base):`).
fn name_col(line: &str, keyword: &str, name: &str) -> Option<usize> {
    let k = line.find(&format!("{keyword} "))?;
    let rest = &line[k + keyword.len()..];
    let b = k + keyword.len() + rest.find(name)?;
    Some(line[..b].chars().count())
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// `def name` directly in the body of the class declared on `class_line`.
fn method_in_class(text: &str, class_line: usize, name: &str) -> Option<Pos> {
    let lines: Vec<&str> = text.lines().collect();
    let base = indent_of(lines.get(class_line)?);
    let mut body: Option<usize> = None;
    for (i, l) in lines.iter().enumerate().skip(class_line + 1) {
        if l.trim().is_empty() || l.trim_start().starts_with('#') {
            continue;
        }
        let ind = indent_of(l);
        if ind <= base {
            break;
        }
        let body = *body.get_or_insert(ind);
        if ind != body {
            continue;
        }
        let t = l.trim_start();
        let t = t.strip_prefix("async ").unwrap_or(t);
        if let Some(rest) = t.strip_prefix("def ") {
            if rest.strip_prefix(name).is_some_and(|r| r.trim_start().starts_with('(')) {
                return Some(Pos { line: i, col: name_col(l, "def", name).unwrap_or(ind) });
            }
        }
    }
    None
}

/// What is declared on `line`, qualified by the classes around it: `Child`, `Child.run`,
/// `helper`; for any other line, the line itself.
fn qualified_at(text: &str, line: usize) -> (String, OutlineKind) {
    let lines: Vec<&str> = text.lines().collect();
    let Some(l) = lines.get(line) else { return (String::new(), OutlineKind::Function) };
    let t = l.trim_start();
    let t2 = t.strip_prefix("async ").unwrap_or(t);
    let ident = |s: &str| s.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect::<String>();
    let (mut name, kind) = if let Some(r) = t.strip_prefix("class ") {
        (ident(r), OutlineKind::Class)
    } else if let Some(r) = t2.strip_prefix("def ") {
        (ident(r), OutlineKind::Function)
    } else {
        return (t.trim_end().to_string(), OutlineKind::Variable);
    };
    // The enclosing classes, innermost last.
    let mut ind = indent_of(l);
    let mut outer = Vec::new();
    for p in lines[..line].iter().rev() {
        if ind == 0 {
            break;
        }
        if p.trim().is_empty() || indent_of(p) >= ind {
            continue;
        }
        ind = indent_of(p);
        if let Some(r) = p.trim_start().strip_prefix("class ") {
            outer.push(ident(r));
        }
    }
    let in_class = !outer.is_empty();
    outer.reverse();
    if in_class {
        name = format!("{}.{name}", outer.join("."));
    }
    let kind = if kind == OutlineKind::Function && in_class { OutlineKind::Method } else { kind };
    (name, kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "class Base:\n    def run(self):\n        pass\n\n    class Inner:\n        def go(self): ...\n\nclass Child(Base):\n    async def run(self):\n        return 1\n\ndef helper():\n    x = 1\n";

    #[test]
    fn labels_are_qualified() {
        assert_eq!(qualified_at(SRC, 0), ("Base".into(), OutlineKind::Class));
        assert_eq!(qualified_at(SRC, 1), ("Base.run".into(), OutlineKind::Method));
        assert_eq!(qualified_at(SRC, 5), ("Base.Inner.go".into(), OutlineKind::Method));
        assert_eq!(qualified_at(SRC, 8), ("Child.run".into(), OutlineKind::Method));
        assert_eq!(qualified_at(SRC, 11), ("helper".into(), OutlineKind::Function));
        assert_eq!(qualified_at(SRC, 12).1, OutlineKind::Variable);
    }

    #[test]
    fn finds_the_method_in_the_class_body() {
        assert_eq!(method_in_class(SRC, 0, "run"), Some(Pos { line: 1, col: 8 }));
        assert_eq!(method_in_class(SRC, 7, "run"), Some(Pos { line: 8, col: 14 }));
        // Not the nested class's method, not past the class.
        assert_eq!(method_in_class(SRC, 0, "go"), None);
        assert_eq!(method_in_class(SRC, 0, "helper"), None);
        assert_eq!(name_col("class Child(Base):", "class", "Child"), Some(6));
    }
}
