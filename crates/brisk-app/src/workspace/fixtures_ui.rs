//! pytest fixtures, as PyCharm knows them: Ctrl+B on a test's parameter (or a
//! `usefixtures("…")` string) goes to the fixture, in the test file or the nearest
//! `conftest.py` above it; Ctrl+B or Alt+F7 on a fixture shows the tests that ask for it;
//! completion in a test's parameter list offers the fixtures it can ask for. Only the test
//! file and its conftest chain are read, when asked: no index is kept.

use super::refactor_ui::{parse, pos_of};
use super::Workspace;
use crate::editor::Editor;
use brisk_lint::Pos;
use brisk_syntax::fixtures::{self, Fixture};
use gpui::{Context, Entity, Window};
use std::path::{Path, PathBuf};

/// Folders never searched for tests.
const SKIP: &[&str] = &["node_modules", "__pycache__", "site-packages", "venv", "env", "build", "dist"];

/// The most files Find Usages of a fixture reads.
const MAX_FILES: usize = 2000;

fn is_test_or_conftest(p: &Path) -> bool {
    p.file_name().and_then(|n| n.to_str()) == Some("conftest.py") || brisk_run::pytest::is_test_file(p)
}

impl Workspace {
    /// Where fixtures for `file` come from, nearest first: the file, then `conftest.py` in
    /// its folder and each folder above it up to the project root.
    fn fixture_files(&self, file: &Path) -> Vec<PathBuf> {
        let mut out = vec![file.to_path_buf()];
        let mut dir = file.parent();
        while let Some(d) = dir {
            let c = d.join("conftest.py");
            if c != file && c.is_file() {
                out.push(c);
            }
            if d == self.root || !d.starts_with(&self.root) {
                break;
            }
            dir = d.parent();
        }
        out
    }

    /// The fixtures `file` can ask for, nearest first (a nearer one hides a farther one of the
    /// same name), with the file each is in and its text.
    fn visible_fixtures(&self, file: &Path, cx: &gpui::App) -> Vec<(PathBuf, String, Fixture)> {
        let mut out: Vec<(PathBuf, String, Fixture)> = Vec::new();
        for f in self.fixture_files(file) {
            let Some(text) = self.file_text(&f, cx) else { continue };
            let Some(tree) = parse(&text) else { continue };
            for fx in fixtures::fixtures(&tree, &text) {
                if !out.iter().any(|(_, _, o)| o.name == fx.name) {
                    out.push((f.clone(), text.clone(), fx));
                }
            }
        }
        out
    }

    /// The editor's text, tree and the byte at char `at` (else the caret).
    fn fixture_spot(ed: &Entity<Editor>, at: Option<usize>, cx: &gpui::App) -> Option<(PathBuf, String, brisk_syntax::Tree, usize)> {
        let e = ed.read(cx);
        let path = e.path.clone().filter(|_| e.is_python())?;
        let text = e.text_string();
        let tree = e.tree_copy().or_else(|| parse(&text))?;
        let rope = e.buffer.rope();
        let byte = rope.char_to_byte(at.unwrap_or(e.buffer.primary().head).min(rope.len_chars()));
        Some((path, text, tree, byte))
    }

    /// Ctrl+B on a fixture's parameter goes to the fixture; on a fixture's name, its usages.
    /// False when the caret is on neither (ty answers then).
    pub(super) fn fixture_goto(&mut self, ed: &Entity<Editor>, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((path, text, tree, byte)) = Self::fixture_spot(ed, at, cx) else { return false };
        if let Some(name) = fixtures::requested_at(&tree, &text, byte) {
            let found = self.visible_fixtures(&path, cx).into_iter().find(|(_, _, f)| f.name == name);
            match found {
                Some((file, ftext, f)) => {
                    let p = pos_of(&ftext, f.at.start);
                    self.navigate_to(super::lsp_ui::NavPos { path: file, line: p.line, col: p.col }, window, cx);
                }
                None if fixtures::BUILTIN.contains(&name.as_str()) => self.status = format!("'{name}' is a pytest built-in fixture"),
                // A plugin's fixture, or a plain parameter after all: ty may know it.
                None => return false,
            }
            return true;
        }
        if let Some(name) = fixtures::fixture_defined_at(&tree, &text, byte) {
            self.show_fixture_usages(&path, &name, window, cx);
            return true;
        }
        false
    }

    /// Alt+F7 on a fixture's name: the tests and fixtures that ask for it.
    pub(super) fn fixture_find_usages(&mut self, ed: &Entity<Editor>, at: Option<Pos>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let at = at.map(|p| ed.read(cx).buffer.line_col_to_pos(p.line, p.col));
        let Some((path, text, tree, byte)) = Self::fixture_spot(ed, at, cx) else { return false };
        let name = fixtures::fixture_defined_at(&tree, &text, byte).or_else(|| fixtures::requested_at(&tree, &text, byte));
        let Some(name) = name else { return false };
        // On a parameter: the usages of the fixture it asks for.
        let def = self.visible_fixtures(&path, cx).into_iter().find(|(_, _, f)| f.name == name).map(|(p, ..)| p);
        let Some(def) = def else { return false };
        self.show_fixture_usages(&def, &name, window, cx);
        true
    }

    /// The usages of fixture `name` defined in `def`: in that file, or under the folder of
    /// the `conftest.py` it is in (files defining their own `name` are left out).
    fn show_fixture_usages(&mut self, def: &Path, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut files = vec![def.to_path_buf()];
        if def.file_name().and_then(|n| n.to_str()) == Some("conftest.py") {
            let mut stack: Vec<PathBuf> = def.parent().into_iter().map(Path::to_path_buf).collect();
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                    let p = e.path();
                    let n = e.file_name().to_string_lossy().to_string();
                    if p.is_dir() {
                        if !n.starts_with('.') && !SKIP.contains(&n.as_str()) && !p.join("pyvenv.cfg").is_file() {
                            stack.push(p);
                        }
                    } else if is_test_or_conftest(&p) && p != def && files.len() < MAX_FILES {
                        files.push(p);
                    }
                }
            }
        }
        let mut usages = Vec::new();
        for f in files {
            let Some(text) = self.file_text(&f, cx) else { continue };
            let Some(tree) = parse(&text) else { continue };
            if f != def && fixtures::fixtures(&tree, &text).iter().any(|x| x.name == name) {
                continue;
            }
            for r in fixtures::requests(&tree, &text, name) {
                let p = pos_of(&text, r.start);
                usages.push((f.clone(), p.line, p.col..p.col + text[r].chars().count()));
            }
        }
        if usages.is_empty() {
            self.status = format!("No usages of fixture '{name}' found");
            return;
        }
        let n = self.show_usages(format!("Usages of fixture '{name}'"), usages, window, cx);
        self.status = format!("{n} usage(s) of fixture '{name}'");
    }

    /// Completion in a test's or fixture's parameter list: the fixtures it can ask for, then
    /// pytest's own. `None` elsewhere.
    pub(super) fn fixture_completions(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Option<Vec<brisk_lsp::CompletionItem>> {
        let e = ed.read(cx);
        let path = e.path.clone().filter(|_| e.is_python())?;
        let text = e.text_string();
        let rope = e.buffer.rope();
        let byte = rope.char_to_byte(e.buffer.primary().head.min(rope.len_chars()));
        if !fixtures::in_test_params(&text, byte) {
            return None;
        }
        let own_def = text[..byte].rfind("def ").and_then(|i| text[i + 4..byte].split('(').next()).map(str::trim).unwrap_or("").to_string();
        let item = |label: String, detail: String, k: usize| brisk_lsp::CompletionItem {
            insert: label.clone(),
            label,
            detail,
            kind: 6,
            sort: format!("{k:04}"),
            range: None,
            extra: Vec::new(),
            doc: String::new(),
            resolve: None,
        };
        let mut items: Vec<brisk_lsp::CompletionItem> = Vec::new();
        for (f, _, fx) in self.visible_fixtures(&path, cx) {
            if fx.name != own_def {
                let from = if f == path { "this file".to_string() } else { brisk_lsp::module_name(&self.root, &f).unwrap_or_else(|| "conftest".into()) };
                items.push(item(fx.name, from, items.len()));
            }
        }
        for b in fixtures::BUILTIN {
            if !items.iter().any(|i| i.label == *b) {
                items.push(item(b.to_string(), "pytest".into(), items.len()));
            }
        }
        Some(items)
    }
}
