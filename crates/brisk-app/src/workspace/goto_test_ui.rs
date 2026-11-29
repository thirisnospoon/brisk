//! Navigate → Test (Ctrl+Shift+T), as in PyCharm: from `shapes.py` to `test_shapes.py` and
//! back, to `test_area` from `area`, and Create New Test… when there is none. File names
//! only, from the project's file list: nothing is indexed for it.

use super::problems_ui::Intent;
use super::{PopupItem, PopupKind, Target, Workspace};
use brisk_syntax::OutlineKind;
use gpui::{Context, Window};
use std::path::{Path, PathBuf};

impl Workspace {
    pub(super) fn goto_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.focused_editor(window, cx).or_else(|| self.active_editor().cloned()) else { return };
        let Some(path) = ed.read(cx).path.clone().filter(|p| p.extension().is_some_and(|e| e == "py")) else {
            self.status = "Go to Test works in Python files".into();
            return cx.notify();
        };
        // The function or class at the caret (the outermost one: a test class's method maps
        // to the class).
        let sym = {
            let (outline, chain) = ed.update(cx, |e, _| e.caret_scope());
            chain.first().map(|&i| (outline[i].name.clone(), outline[i].kind == OutlineKind::Class))
        };
        let files = self.project_python_files(&self.root.clone());
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if brisk_run::is_test_file(&path) {
            let source = source_stem(&stem);
            let mut found: Vec<PathBuf> =
                files.into_iter().filter(|f| !brisk_run::is_test_file(f) && f.file_stem().is_some_and(|s| s == source.as_str())).collect();
            rank_by_closeness(&mut found, &path);
            let want = sym.and_then(|(n, class)| source_symbol(&n, class));
            match found.len() {
                0 => self.status = format!("No source file found for {stem}.py"),
                1 => self.open_at_symbol(found.remove(0), want.as_deref(), window, cx),
                _ => self.choose_files("Choose Subject for Test", found, None, cx),
            }
        } else {
            let mut found: Vec<PathBuf> =
                files.into_iter().filter(|f| f.file_stem().is_some_and(|s| *s == *format!("test_{stem}") || *s == *format!("{stem}_test"))).collect();
            rank_by_closeness(&mut found, &path);
            let want = sym.as_ref().map(|(n, class)| test_symbol(n, *class));
            if found.len() == 1 {
                return self.open_at_symbol(found.remove(0), want.as_deref(), window, cx);
            }
            self.choose_files("Choose Test", found, Some(Intent::CreateTest(path, sym)), cx);
        }
        cx.notify();
    }

    /// Opens `file`, at `def name` / `class name` when it has one.
    fn open_at_symbol(&mut self, file: PathBuf, name: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let at = name.and_then(|n| self.text_of(&file, cx).and_then(|t| def_line(&t, n)));
        match at {
            Some((line, col)) => self.navigate_to(super::lsp_ui::NavPos { path: file, line, col }, window, cx),
            None => self.open_file(&file, window, cx),
        }
    }

    fn choose_files(&mut self, title: &'static str, files: Vec<PathBuf>, create: Option<Intent>, cx: &mut Context<Self>) {
        let mut items: Vec<PopupItem> = Vec::new();
        if let Some(intent) = create {
            items.push(PopupItem {
                label: "Create New Test…".into(), detail: String::new(), hint: String::new(), target: Target::Intention(Box::new(intent))
            });
        }
        items.extend(files.iter().map(|f| self.file_item(f)));
        self.problems.intents = items;
        self.problems.intents_title = Some(title);
        self.open_popup(PopupKind::Intentions);
        cx.notify();
    }

    /// Create New Test…: `tests/test_<module>.py` when the project has a `tests` folder,
    /// else next to the module, with a test for the function or class at the caret.
    pub(super) fn create_test(&mut self, src: PathBuf, sym: Option<(String, bool)>, window: &mut Window, cx: &mut Context<Self>) {
        let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let dir = ["tests", "test"]
            .iter()
            .map(|d| self.root.join(d))
            .find(|d| d.is_dir())
            .or_else(|| src.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| self.root.clone());
        let file = dir.join(format!("test_{stem}.py"));
        if file.exists() {
            let want = sym.as_ref().map(|(n, c)| test_symbol(n, *c));
            return self.open_at_symbol(file, want.as_deref(), window, cx);
        }
        let module = brisk_lsp::module_name(&self.root, &src).unwrap_or(stem);
        let unittest = self.runs.file.test_runner == Some(brisk_run::TestRunner::Unittest);
        let text = test_template(&module, sym.as_ref().map(|(n, c)| (n.as_str(), *c)), unittest);
        if let Err(e) = std::fs::write(&file, &text) {
            self.status = format!("Cannot create {}: {e}", file.display());
            return cx.notify();
        }
        self.ty_files_rescanned(std::slice::from_ref(&file), &[]);
        let line = text.lines().position(|l| l.trim_start().starts_with("assert False") || l.contains("self.fail()")).unwrap_or(0);
        let col = text.lines().nth(line).map(|l| l.len() - l.trim_start().len()).unwrap_or(0);
        self.navigate_to(super::lsp_ui::NavPos { path: file.clone(), line, col }, window, cx);
        self.status = format!("Created {}", file.strip_prefix(&self.root).unwrap_or(&file).display());
        cx.notify();
    }
}

/// `test_shapes` / `shapes_test` → `shapes`.
fn source_stem(test: &str) -> String {
    test.strip_prefix("test_").or_else(|| test.strip_suffix("_test")).unwrap_or(test).to_string()
}

/// The name a test of `name` has: `test_area`, `TestShape`.
fn test_symbol(name: &str, class: bool) -> String {
    if class {
        format!("Test{name}")
    } else {
        format!("test_{}", name.trim_start_matches('_'))
    }
}

/// What a test is about: `test_area` → `area`, `TestShape` → `Shape`.
fn source_symbol(name: &str, class: bool) -> Option<String> {
    let s = if class { name.strip_prefix("Test") } else { name.strip_prefix("test_") }?;
    (!s.is_empty()).then(|| s.to_string())
}

/// Closest first: the most leading path components shared with `to`.
fn rank_by_closeness(files: &mut [PathBuf], to: &Path) {
    let shared = |f: &Path| f.components().zip(to.components()).take_while(|(a, b)| a == b).count();
    files.sort_by(|a, b| shared(b).cmp(&shared(a)).then_with(|| a.cmp(b)));
}

/// The line and column of `def name` or `class name` at any depth.
fn def_line(text: &str, name: &str) -> Option<(usize, usize)> {
    text.lines().enumerate().find_map(|(i, l)| {
        let t = l.trim_start();
        let t = t.strip_prefix("async ").unwrap_or(t);
        let rest = t.strip_prefix("def ").or_else(|| t.strip_prefix("class "))?;
        let after = rest.strip_prefix(name)?;
        after.starts_with(['(', ':', ' ']).then(|| (i, l.len() - rest.len()))
    })
}

/// A new test module in PyCharm's shape: pytest functions, or a `TestCase` for unittest.
fn test_template(module: &str, sym: Option<(&str, bool)>, unittest: bool) -> String {
    let import = match sym {
        Some((n, _)) => format!("from {module} import {n}\n"),
        None => format!("import {module}\n"),
    };
    let (name, class) = sym.unwrap_or((module.rsplit('.').next().unwrap_or(module), false));
    let test = test_symbol(&name.to_lowercase(), false);
    let class_name = format!("Test{}", if class { name.to_string() } else { camel(name) });
    if unittest {
        format!("from unittest import TestCase\n\n{import}\n\nclass {class_name}(TestCase):\n    def {test}(self):\n        self.fail()\n")
    } else if class {
        format!("{import}\n\nclass {class_name}:\n    def {test}(self):\n        assert False\n")
    } else {
        format!("{import}\n\ndef {test}():\n    assert False\n")
    }
}

/// `area_total` → `AreaTotal`.
fn camel(s: &str) -> String {
    s.split('_')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_map_both_ways() {
        assert_eq!(source_stem("test_shapes"), "shapes");
        assert_eq!(source_stem("shapes_test"), "shapes");
        assert_eq!(test_symbol("area", false), "test_area");
        assert_eq!(test_symbol("_private", false), "test_private");
        assert_eq!(test_symbol("Shape", true), "TestShape");
        assert_eq!(source_symbol("test_area", false).as_deref(), Some("area"));
        assert_eq!(source_symbol("TestShape", true).as_deref(), Some("Shape"));
        assert_eq!(source_symbol("helper", false), None);
    }

    #[test]
    fn finds_definitions_and_ranks_closest() {
        let t = "import x\n\nclass TestShape:\n    async def test_area(self):\n        pass\n";
        assert_eq!(def_line(t, "TestShape"), Some((2, 6)));
        assert_eq!(def_line(t, "test_area"), Some((3, 14)));
        assert_eq!(def_line(t, "test_are"), None);
        let mut f = vec![PathBuf::from("/p/other/tests/test_a.py"), PathBuf::from("/p/pkg/tests/test_a.py")];
        rank_by_closeness(&mut f, Path::new("/p/pkg/a.py"));
        assert_eq!(f[0], PathBuf::from("/p/pkg/tests/test_a.py"));
    }

    #[test]
    fn templates() {
        assert_eq!(test_template("pkg.shapes", Some(("area", false)), false), "from pkg.shapes import area\n\n\ndef test_area():\n    assert False\n");
        assert_eq!(
            test_template("shapes", Some(("Shape", true)), false),
            "from shapes import Shape\n\n\nclass TestShape:\n    def test_shape(self):\n        assert False\n"
        );
        assert!(test_template("shapes", None, true).contains("class TestShapes(TestCase):\n    def test_shapes(self):\n        self.fail()"));
    }
}
