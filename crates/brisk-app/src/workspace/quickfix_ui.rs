//! Quick fixes PyCharm offers that ty does not: Install package for an unresolved import and
//! for a requirement that is not installed (requirements files are checked against the
//! interpreter's site-packages folder, no Python started), Create class for a call of an
//! unknown capitalized name, Create parameter for an unknown name in a function, Create
//! attribute for an unknown `self.x`.

use super::problems_ui::Intent;
use super::refactor_ui::{byte_of, parse, pos_of};
use super::{PopupItem, Target, Workspace};
use crate::editor::{DiagSource, Editor};
use brisk_lint::{Diagnostic, Severity};
use brisk_run::env::installed::{self, Requirement};
use brisk_syntax::signature as sig;
use gpui::{Context, Entity};
use std::path::PathBuf;

/// The code of a requirement that is not installed.
const MISSING: &str = "requirement";

fn item(label: String, detail: String, intent: Intent) -> PopupItem {
    PopupItem { label, detail, hint: String::new(), target: Target::Intention(Box::new(intent)) }
}

impl Workspace {
    /// Part of the as-you-type check of a requirements file: the requirements the project
    /// interpreter does not have.
    pub(super) fn requirements_check(&mut self, ed: Entity<Editor>, version: u64, text: &str, cx: &mut Context<Self>) {
        let Some(path) = ed.read(cx).path.clone().filter(|p| installed::is_requirements_file(p)) else { return };
        let Some(python) = self.interpreter(cx).map(|i| i.path) else {
            ed.update(cx, |e, _| e.set_diagnostics(DiagSource::Requirements, version, Vec::new()));
            return;
        };
        let text = text.to_string();
        let task = cx.background_executor().spawn(async move {
            let Some(have) = installed::installed(&python) else { return Vec::new() };
            installed::requirements(&text)
                .into_iter()
                .filter(|r| !have.contains(&brisk_run::env::packages::normalize(&r.name)))
                .map(|r: Requirement| Diagnostic {
                    file: PathBuf::new(),
                    code: MISSING.into(),
                    message: format!("Package requirement '{}' is not satisfied", r.spec),
                    severity: Severity::Warning,
                    start: pos_of(&text, r.range.start),
                    end: pos_of(&text, r.range.end),
                    fix: None,
                    noqa_line: None,
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |_, cx| {
            let mut diags = task.await;
            let _ = ed.update(cx, |e, cx| {
                for d in &mut diags {
                    d.file = path.clone();
                }
                if e.set_diagnostics(DiagSource::Requirements, version, diags) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Alt+Enter in a requirements file: install the requirement at the caret, or all the
    /// missing ones.
    pub(super) fn requirement_items(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Vec<PopupItem> {
        let e = ed.read(cx);
        if !e.path.as_deref().is_some_and(installed::is_requirements_file) {
            return Vec::new();
        }
        let text = e.text_string();
        let spec_of = |d: &Diagnostic| {
            let b = byte_of(&text, d.start).unwrap_or(0);
            installed::requirements(&text).into_iter().find(|r| r.range.start == b).map(|r| r.spec)
        };
        let mut out = Vec::new();
        if let Some(s) = e.problems_at_caret().iter().filter(|d| d.code == MISSING).find_map(spec_of) {
            out.push(item(format!("Install requirement '{s}'"), String::new(), Intent::Install(vec![s])));
        }
        let all: Vec<String> = e.diagnostics.iter().filter(|d| d.code == MISSING).filter_map(spec_of).collect();
        if all.len() > 1 {
            out.push(item(format!("Install all missing requirements ({})", all.len()), String::new(), Intent::Install(all)));
        }
        out
    }

    /// Alt+Enter on a Python problem: Install package, Create class / parameter / attribute.
    pub(super) fn create_items(&self, ed: &Entity<Editor>, probs: &[Diagnostic], cx: &gpui::App) -> Vec<PopupItem> {
        let e = ed.read(cx);
        let text = e.text_string();
        let Some(tree) = e.tree_copy().or_else(|| parse(&text)) else { return Vec::new() };
        let mut out = Vec::new();
        for d in probs {
            let (Some(a), Some(z)) = (byte_of(&text, d.start), byte_of(&text, d.end)) else { continue };
            match d.code.as_str() {
                "unresolved-import" | "import-not-found" => {
                    let span = text[a..z].trim();
                    // `import a.b` / `from a.b import c` (the span), else the module in the message.
                    let module = if !span.is_empty() && span.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.') {
                        span.to_string()
                    } else {
                        d.message.split('`').nth(1).unwrap_or("").to_string()
                    };
                    if module.is_empty() || module.starts_with('.') {
                        continue;
                    }
                    let dist = installed::dist_for_module(&module);
                    out.push(item(format!("Install package '{dist}'"), String::new(), Intent::Install(vec![dist])));
                }
                "F821" | "unresolved-reference" => {
                    let name = &text[a..z];
                    if let Some((n, edit)) = brisk_syntax::create_class(&tree, &text, a).filter(|(n, _)| n == name) {
                        out.push(item(format!("Create class '{n}'"), String::new(), Intent::Edits(vec![edit])));
                    }
                    let called = brisk_syntax::create_function(&tree, &text, a).is_some();
                    let def = sig::definition_at(&tree, &text, a).filter(|d| !d.class && d.params_range.is_some());
                    if let Some(def) = def.filter(|_| !called) {
                        if let Some(edit) = sig::add_param(&def, &format!("{name}=None")) {
                            out.push(item(format!("Create parameter '{name}'"), format!("in '{}'", def.name), Intent::Edits(vec![edit])));
                        }
                    }
                }
                "unresolved-attribute" | "missing-attribute" | "possibly-missing-attribute" => {
                    let Some((me, attr, stmt)) = sig::self_attribute(&tree, &text, a..z) else { continue };
                    let set = format!("{me}.{attr} = None");
                    let edit = sig::init_set(&tree, &text, a, &set).unwrap_or_else(|| {
                        let indent: String = text[stmt..].chars().take_while(|c| *c == ' ' || *c == '\t').collect();
                        (stmt..stmt, format!("{indent}{set}\n"))
                    });
                    out.push(item(format!("Create attribute '{attr}'"), String::new(), Intent::Edits(vec![edit])));
                }
                _ => {}
            }
        }
        out.dedup_by(|a, b| a.label == b.label);
        out
    }

    /// Install package / requirement: the packages go through the Python Packages queue (into
    /// pyproject.toml for a uv or Poetry project), the window does not have to be open.
    pub(super) fn install_specs(&mut self, specs: Vec<String>, cx: &mut Context<Self>) {
        if self.interpreter(cx).is_none() {
            self.status = "No Python interpreter: set one for the project to install packages".into();
            return;
        }
        for s in specs {
            self.queue_install(s, cx);
        }
    }

    /// After a package was installed: check requirements files and the Python files that
    /// have unresolved imports again.
    pub(super) fn after_install(&mut self, cx: &mut Context<Self>) {
        // ty does not watch site-packages: tell it what the install just wrote there.
        if let Some(py) = self.interpreter(cx).map(|i| i.path) {
            let recent = |p: &std::path::Path| {
                std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age.as_secs() < 300)
            };
            let created: Vec<PathBuf> = installed::site_packages(&py)
                .iter()
                .flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()))
                .filter(|p| recent(p))
                .collect();
            self.ty_files_rescanned(&created, &[]);
        }
        let eds: Vec<_> = self
            .editors()
            .filter(|e| {
                let e = e.read(cx);
                e.path.as_deref().is_some_and(installed::is_requirements_file)
                    || e.diagnostics.iter().any(|d| matches!(d.code.as_str(), "unresolved-import" | "import-not-found"))
            })
            .cloned()
            .collect();
        for ed in eds {
            ed.update(cx, |e, _| e.lint_sent = u64::MAX);
            self.schedule_lint(ed, std::time::Duration::ZERO, cx);
        }
    }
}
