//! Jupyter notebooks in the workspace: opening `.ipynb` files in a notebook tab, starting
//! their kernels with the project interpreter, their keys (Shift+Enter, Ctrl+Enter, moving
//! between cells) and saving them with the other files.

use super::{Tab, Workspace};
use crate::notebook_view::{NbEvent, NotebookView};
use brisk_run::{InterpKind, Interpreter};
use gpui::{AppContext as _, Context, Entity, KeyDownEvent, Window};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub(super) fn is_notebook(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("ipynb"))
}

impl Workspace {
    pub(super) fn open_notebook(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let path = path.to_path_buf();
        self.recent.retain(|p| *p != path);
        self.recent.insert(0, path.clone());
        self.recent.truncate(50);
        match self.tabs.iter().position(|t| matches!(t, Tab::Notebook(v) if v.read(cx).path == path)) {
            Some(i) => self.active = Some(i),
            None => {
                let v = cx.new(|cx| NotebookView::open(path.clone(), cx));
                cx.subscribe_in(&v, window, |this, v, e: &NbEvent, _, cx| this.on_notebook_event(v.clone(), e, cx)).detach();
                if let Some(err) = v.read(cx).load_error.clone() {
                    self.show_toast(format!("{}: {err}", v.read(cx).title), true, cx);
                }
                self.add_tab(Tab::Notebook(v));
                self.enforce_tab_limit(window, cx);
            }
        }
        if let Some(t) = self.active.and_then(|i| self.tabs.get(i)) {
            let f = t.focus(cx);
            window.focus(&f);
        }
        window.set_window_title(&format!("{} – {}", self.project_name(), path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()));
        cx.notify();
    }

    fn on_notebook_event(&mut self, nb: Entity<NotebookView>, e: &NbEvent, cx: &mut Context<Self>) {
        match e {
            NbEvent::NeedKernel => self.start_notebook_kernel(nb, cx),
            NbEvent::Install(m) => {
                self.queue_install(m.clone(), cx);
                self.show_toast(format!("Installing {m} into the project interpreter. Run the cell again when it is done."), false, cx);
            }
            NbEvent::Status(msg, error) => {
                self.status = msg.clone();
                self.show_toast(msg.clone(), *error, cx);
            }
        }
        cx.notify();
    }

    fn start_notebook_kernel(&mut self, nb: Entity<NotebookView>, cx: &mut Context<Self>) {
        if !self.require_trust(cx) {
            nb.update(cx, |v, cx| v.kernel_refused("Restricted mode: trust this project to run its notebooks.".into(), cx));
            return;
        }
        if self.env.read(cx).ssh().is_some() {
            nb.update(cx, |v, cx| v.kernel_refused("Notebooks run with a local interpreter; the project interpreter is on an SSH host.".into(), cx));
            return;
        }
        let python = self.interpreter(cx).map(|i| i.path).unwrap_or_else(|| PathBuf::from("python"));
        #[cfg(feature = "smoke")]
        let python = std::env::var_os("BRISK_SMOKE_NB_PYTHON").map(PathBuf::from).unwrap_or(python);
        let env = kernel_env(&self.root, &python);
        // Relative paths in a notebook start at its folder, as in Jupyter.
        let cwd = nb.read(cx).path.parent().map(Path::to_path_buf).unwrap_or_else(|| self.root.clone());
        nb.update(cx, |v, cx| v.start_kernel(python, &cwd, &env, cx));
    }

    /// The notebook tab in front, when it has the keyboard.
    fn focused_notebook(&self, window: &Window, cx: &gpui::App) -> Option<Entity<NotebookView>> {
        match self.active.and_then(|i| self.tabs.get(i)) {
            Some(Tab::Notebook(v))
                if gpui::Focusable::focus_handle(v.read(cx), cx).contains_focused(window, cx) || v.read(cx).focused_editor(window, cx).is_some() =>
            {
                Some(v.clone())
            }
            _ => None,
        }
    }

    /// Shift+Enter, Ctrl+Enter, Up and Down at a cell's edge, Esc in a Markdown cell.
    pub(super) fn notebook_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(nb) = self.focused_notebook(window, cx) else { return false };
        let m = e.keystroke.modifiers;
        let plain = !(m.control || m.alt || m.shift || m.platform);
        match e.keystroke.key.as_str() {
            "enter" if m.shift && !m.control && !m.alt => nb.update(cx, |v, cx| v.run_and_advance(window, cx)),
            "enter" if m.control && !m.shift && !m.alt => nb.update(cx, |v, cx| v.run_selected(window, cx)),
            "up" | "down" if plain => return nb.update(cx, |v, cx| v.arrow(e.keystroke.key == "up", window, cx)),
            "escape" if plain => return nb.update(cx, |v, cx| v.escape(window, cx)),
            _ => return false,
        }
        true
    }

    pub(super) fn notebooks(&self) -> impl Iterator<Item = &Entity<NotebookView>> {
        self.all_tabs().filter_map(|t| match t {
            Tab::Notebook(v) => Some(v),
            _ => None,
        })
    }

    /// Saves the changed notebooks: the paths written, and the last error.
    pub(super) fn save_notebooks(&mut self, cx: &mut Context<Self>) -> (Vec<PathBuf>, Option<String>) {
        let mut saved = Vec::new();
        let mut problem = None;
        for v in self.notebooks().cloned().collect::<Vec<_>>() {
            match v.update(cx, |v, cx| v.save(cx)) {
                Ok(true) => saved.push(v.read(cx).path.clone()),
                Ok(false) => {}
                Err(e) => problem = Some(e),
            }
        }
        (saved, problem)
    }
}

/// The kernel's environment: the interpreter activated as in the Terminal, and the project
/// root and its source roots on `PYTHONPATH`, as for runs.
fn kernel_env(root: &Path, python: &Path) -> HashMap<String, String> {
    let kind = if Interpreter::venv_dir_of(python).is_some() {
        InterpKind::Venv
    } else if brisk_platform::python::Layout::host().prefix_of(python).is_some_and(|p| p.join("conda-meta").is_dir()) {
        InterpKind::Conda
    } else {
        InterpKind::System
    };
    let mut env: HashMap<String, String> =
        brisk_run::env::terminal::activation(python, kind).env.into_iter().filter(|(k, _)| k != "VIRTUAL_ENV_PROMPT").collect();
    let mut pp: Vec<String> =
        std::iter::once(root.to_path_buf()).chain(brisk_project::Structure::load(root).import_roots(root)).map(|p| p.display().to_string()).collect();
    if let Ok(old) = std::env::var("PYTHONPATH") {
        if !old.is_empty() {
            pp.push(old);
        }
    }
    env.insert("PYTHONPATH".into(), pp.join(brisk_platform::shell::path_separator()));
    env
}
