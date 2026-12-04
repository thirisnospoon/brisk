//! Before Commit checks in the Commit window, as PyCharm's commit options (the gear by
//! Amend): Reformat code, Optimize imports, Analyze code and Run tests, on the files being
//! committed. They run one after another in the background; a problem stops the commit with
//! a question (Review / Commit Anyway / Cancel). The options are kept per project in
//! `.brisk/commit.json` and read the first time the Commit window needs them.

use super::git_ui::{checkbox, CommitRequest};
use super::problems_ui::ProblemsTab;
use super::{BottomTool, Workspace};
use crate::theme::{ui_px, Theme};
use crate::ui_kit::OneLine as _;
use brisk_git::FileStatus;
use brisk_lint::{Diagnostic, Severity};
use brisk_project::CommitChecks;
use gpui::prelude::*;
use gpui::{div, px, Context, SharedString, Window};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The checks' state in the Commit window (one per repository).
#[derive(Default)]
pub struct Checks {
    /// The saved options, once read.
    opts: Option<CommitChecks>,
    /// The options panel is shown.
    open: bool,
    /// The list of run configurations under Run tests is shown.
    picking: bool,
    /// A commit waiting for its checks.
    run: Option<Run>,
    /// Bumped per commit and on Cancel: a check that finishes for an older one is ignored.
    gen: u64,
    /// The options still to be written (the latest wins; writes run one at a time).
    pending_save: Arc<Mutex<Option<CommitChecks>>>,
}

struct Run {
    gen: u64,
    req: CommitRequest,
    stage: Stage,
}

enum Stage {
    Fixing,
    Analyzing,
    /// Waiting for this run configuration to finish.
    Tests(String),
    /// A check found a problem. `after_tests`: Commit Anyway commits (else Run tests is next).
    Ask {
        text: String,
        review: Option<Review>,
        after_tests: bool,
    },
}

enum Review {
    Problems(Vec<Diagnostic>),
    RunWindow,
}

/// "2 errors and 1 warning in 2 files".
fn problems_summary(diags: &[Diagnostic]) -> String {
    let errors = diags.iter().filter(|d| d.severity == Severity::Error).count();
    let warnings = diags.len() - errors;
    let files = {
        let mut f: Vec<&Path> = diags.iter().map(|d| d.file.as_path()).collect();
        f.dedup();
        f.len()
    };
    let n = |k: usize, what: &str| format!("{k} {what}{}", if k == 1 { "" } else { "s" });
    let what = match (errors, warnings) {
        (0, w) => n(w, "warning"),
        (e, 0) => n(e, "error"),
        (e, w) => format!("{} and {}", n(e, "error"), n(w, "warning")),
    };
    format!("Code analysis found {what} in {}", n(files, "file"))
}

fn is_python(rel: &str) -> bool {
    rel.ends_with(".py") || rel.ends_with(".pyi")
}

impl Workspace {
    fn checks_do<R>(&self, cx: &mut gpui::App, f: impl FnOnce(&mut Checks) -> R) -> Option<R> {
        self.git_mut(cx).map(|mut g| f(&mut g.checks))
    }

    /// The options, read from disk the first time.
    fn commit_options(&mut self, cx: &mut gpui::App) -> CommitChecks {
        let root = self.root.clone();
        self.checks_do(cx, |c| c.opts.get_or_insert_with(|| CommitChecks::load(&root)).clone()).unwrap_or_default()
    }

    pub(super) fn set_commit_option(&mut self, f: impl FnOnce(&mut CommitChecks), cx: &mut Context<Self>) {
        let root = self.root.clone();
        let Some((opts, pending)) = self.checks_do(cx, |c| {
            let o = c.opts.get_or_insert_with(|| CommitChecks::load(&root));
            f(o);
            (o.clone(), c.pending_save.clone())
        }) else {
            return;
        };
        *pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(opts);
        let task = cx.background_executor().spawn(async move {
            let mut p = pending.lock().unwrap_or_else(|e| e.into_inner());
            p.take().map_or(Ok(()), |o| o.save(&root))
        });
        cx.spawn(async move |this, cx| {
            if let Err(e) = task.await {
                let _ = this.update(cx, |this, cx| this.show_toast(format!("Cannot save the commit options: {e}"), true, cx));
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn commit_checks_running(&self, cx: &gpui::App) -> bool {
        self.git(cx).is_some_and(|g| g.checks.run.is_some())
    }

    /// Start the enabled checks for `req`; it is handed back when there are none.
    pub(super) fn start_commit_checks(&mut self, req: CommitRequest, window: &mut Window, cx: &mut Context<Self>) -> Option<CommitRequest> {
        if !self.commit_options(cx).any() {
            return Some(req);
        }
        let gen = self.checks_do(cx, move |c| {
            c.gen += 1;
            c.picking = false;
            c.run = Some(Run { gen: c.gen, req, stage: Stage::Fixing });
            c.gen
        })?;
        self.checks_fix(gen, window, cx);
        None
    }

    fn checks_stage(&mut self, gen: u64, stage: Stage, cx: &mut Context<Self>) -> bool {
        let ok = self
            .checks_do(cx, |c| match c.run.as_mut().filter(|r| r.gen == gen) {
                Some(r) => {
                    r.stage = stage;
                    true
                }
                None => false,
            })
            .unwrap_or(false);
        cx.notify();
        ok
    }

    /// The Python files of the commit that exist on disk; `whole`: only the ones committed
    /// whole (reformatting a partly committed file would change what was chosen).
    fn checked_files(&self, gen: u64, whole: bool, cx: &gpui::App) -> Option<Vec<PathBuf>> {
        let g = self.git(cx)?;
        let r = g.checks.run.as_ref().filter(|r| r.gen == gen)?;
        Some(
            r.req
                .files
                .iter()
                .filter(|c| c.status != FileStatus::Deleted && is_python(&c.path))
                .filter(|c| !whole || !r.req.partial.iter().any(|p| p.0 == c.path))
                .map(|c| g.repo.abs(&c.path))
                .collect(),
        )
    }

    /// Optimize imports, then reformat (as Actions on Save does), in the background.
    fn checks_fix(&mut self, gen: u64, window: &mut Window, cx: &mut Context<Self>) {
        let opts = self.commit_options(cx);
        let files = self.checked_files(gen, true, cx).unwrap_or_default();
        if !(opts.reformat || opts.optimize_imports) || files.is_empty() {
            return self.checks_analyze(gen, window, cx);
        }
        let Some(ruff) = self.ruff(cx) else {
            self.show_toast("ruff not found: Reformat code and Optimize imports were skipped (pip install ruff)".into(), true, cx);
            return self.checks_analyze(gen, window, cx);
        };
        self.status = "Before commit: reformatting…".into();
        let open: HashMap<PathBuf, String> = self.editors().filter_map(|e| Some((e.read(cx).path.clone()?, e.read(cx).text_string()))).collect();
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move {
            files
                .into_iter()
                .filter_map(|f| {
                    let (text, is_open) = match open.get(&f) {
                        Some(t) => (t.clone(), true),
                        None => (std::fs::read_to_string(&f).ok()?, false),
                    };
                    let mut out = text.clone();
                    if opts.optimize_imports {
                        out = brisk_lint::optimize_imports(&ruff, &root, &f, &out).ok().filter(|o| !o.is_empty()).unwrap_or(out);
                    }
                    if opts.reformat {
                        out = brisk_lint::format_text(&ruff, &root, &f, &out, None).ok().filter(|o| !o.is_empty()).unwrap_or(out);
                    }
                    (out != text).then_some((f, text, out, is_open))
                })
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let changed = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.checks_stage(gen, Stage::Fixing, cx) {
                    return;
                }
                if !changed.is_empty() {
                    this.apply_ruff_outputs(changed, cx);
                    // The commit reads the files from disk.
                    this.save_all(cx);
                }
                this.checks_analyze(gen, window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// ruff check on the committed files as saved.
    fn checks_analyze(&mut self, gen: u64, window: &mut Window, cx: &mut Context<Self>) {
        let files = self.checked_files(gen, false, cx).unwrap_or_default();
        if !self.commit_options(cx).analyze || files.is_empty() {
            return self.checks_tests(gen, window, cx);
        }
        let Some(ruff) = self.ruff(cx) else {
            self.show_toast("ruff not found: Analyze code was skipped (pip install ruff)".into(), true, cx);
            return self.checks_tests(gen, window, cx);
        };
        if !self.checks_stage(gen, Stage::Analyzing, cx) {
            return;
        }
        self.status = "Before commit: analyzing code…".into();
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move {
            let mut all = Vec::new();
            for f in files {
                let Ok(text) = std::fs::read_to_string(&f) else { continue };
                match brisk_lint::check_text(&ruff, &root, &f, &text) {
                    Ok(d) => all.extend(d),
                    Err(e) => return Err(e),
                }
            }
            Ok(all)
        });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let stage = match res {
                    Ok(d) if d.is_empty() => return this.checks_tests(gen, window, cx),
                    Ok(d) => Stage::Ask { text: problems_summary(&d), review: Some(Review::Problems(d)), after_tests: false },
                    Err(e) => Stage::Ask { text: format!("Code analysis failed: {e}"), review: None, after_tests: false },
                };
                this.status.clear();
                this.checks_stage(gen, stage, cx);
            });
        })
        .detach();
    }

    /// Run the chosen configuration and wait for it (`commit_checks_run_finished`).
    fn checks_tests(&mut self, gen: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.commit_options(cx).tests().map(str::to_string) else {
            return self.checks_commit(gen, cx);
        };
        self.reload_runs(cx);
        let ask = |text: String| Stage::Ask { text, review: None, after_tests: true };
        let Some(cfg) = self.runs.file.get(&name).cloned() else {
            self.checks_stage(gen, ask(format!("Run tests: there is no run configuration '{name}'")), cx);
            return;
        };
        if self.runs.panel.as_ref().is_some_and(|p| p.read(cx).running_named(&name)) {
            self.checks_stage(gen, ask(format!("Run tests: '{name}' is already running")), cx);
            return;
        }
        if !self.checks_stage(gen, Stage::Tests(name.clone()), cx) {
            return;
        }
        self.run_config(cfg, window, cx);
        // A run that did not start (no interpreter, pytest missing…) has said why already.
        let started = self.before.is_some() || self.runs.panel.as_ref().is_some_and(|p| p.read(cx).running_named(&name));
        if !started {
            self.checks_stage(gen, ask(format!("Run tests: '{name}' did not start")), cx);
        } else {
            self.status = format!("Before commit: running '{name}'…");
        }
    }

    /// A Run tab finished: if it is the commit's tests, commit or ask.
    pub(super) fn commit_checks_run_finished(&mut self, name: &str, code: Option<i32>, tests: Option<(bool, String)>, cx: &mut Context<Self>) {
        let Some(gen) = self.git(cx).and_then(|g| g.checks.run.as_ref().filter(|r| matches!(&r.stage, Stage::Tests(n) if n == name)).map(|r| r.gen)) else {
            return;
        };
        let failed = match (&tests, code) {
            (Some((true, summary)), _) => Some(format!("Tests failed: {summary}")),
            (_, Some(0)) => None,
            (_, Some(c)) => Some(format!("'{name}' exited with code {c}")),
            (_, None) => Some(format!("'{name}' was stopped")),
        };
        match failed {
            None => self.checks_commit(gen, cx),
            Some(text) => {
                self.checks_stage(gen, Stage::Ask { text, review: Some(Review::RunWindow), after_tests: true }, cx);
            }
        }
    }

    fn checks_commit(&mut self, gen: u64, cx: &mut Context<Self>) {
        let Some(req) = self.checks_do(cx, |c| c.run.take_if(|r| r.gen == gen).map(|r| r.req)).flatten() else { return };
        self.status.clear();
        self.commit_now(req, cx);
    }

    pub(super) fn checks_cancel(&mut self, cx: &mut Context<Self>) {
        self.checks_do(cx, |c| {
            c.run = None;
            c.gen += 1;
        });
        self.status = "Commit cancelled".into();
        cx.notify();
    }

    pub(super) fn checks_commit_anyway(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((gen, after_tests)) = self.git(cx).and_then(|g| match g.checks.run.as_ref()? {
            Run { gen, stage: Stage::Ask { after_tests, .. }, .. } => Some((*gen, *after_tests)),
            _ => None,
        }) else {
            return;
        };
        if after_tests {
            self.checks_commit(gen, cx);
        } else {
            self.checks_tests(gen, window, cx);
        }
    }

    /// Review: the commit is cancelled and the problems (or the test run) are shown.
    fn checks_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let review = self
            .checks_do(cx, |c| match c.run.take()?.stage {
                Stage::Ask { review, .. } => review,
                _ => None,
            })
            .flatten();
        self.checks_do(cx, |c| c.gen += 1);
        match review {
            Some(Review::Problems(d)) => {
                self.problems.scope = None;
                self.problems.selected = 0;
                self.problems.set_project(Some(Ok(d)));
                self.problems.tab = ProblemsTab::Project;
                self.bottom = Some(BottomTool::Problems);
                window.focus(&self.problems.focus.clone());
            }
            Some(Review::RunWindow) => self.bottom = Some(BottomTool::Run),
            None => {}
        }
        self.status = "Commit cancelled".into();
        cx.notify();
    }

    /// The question a check asked, if one waits (smoke checks).
    #[cfg(feature = "smoke")]
    pub(super) fn commit_checks_question(&self, cx: &gpui::App) -> Option<String> {
        match &self.git(cx)?.checks.run.as_ref()?.stage {
            Stage::Ask { text, .. } => Some(text.clone()),
            _ => None,
        }
    }

    /// What the checks are doing, for the Commit window's status line.
    pub(super) fn commit_checks_status(&self, cx: &gpui::App) -> Option<String> {
        Some(match &self.git(cx)?.checks.run.as_ref()?.stage {
            Stage::Fixing => "reformatting".into(),
            Stage::Analyzing => "analyzing code".into(),
            Stage::Tests(n) => format!("running '{n}'"),
            Stage::Ask { .. } => "waiting for an answer".into(),
        })
    }

    // --- UI -----------------------------------------------------------------------------

    /// The gear by Amend: shows or hides the Before Commit options.
    pub(super) fn commit_options_button(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let open = self.git(cx).is_some_and(|g| g.checks.open);
        div()
            .id("commit-options")
            .size(ui_px(22.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .when(open, |d| d.bg(Theme::selection_row()))
            .when(!open, |d| d.hover(|s| s.bg(Theme::hover_row())))
            .tooltip(|_, cx| cx.new(|_| super::Tip("Commit Options: Before Commit checks".into())).into())
            .child(crate::icons::ui_icon("settings-2", 14., if open { Theme::text() } else { Theme::text_muted() }))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_commit_options(cx)))
            .into_any_element()
    }

    pub(super) fn toggle_commit_options(&mut self, cx: &mut Context<Self>) {
        if self.git(cx).is_some_and(|g| !g.checks.open) {
            self.commit_options(cx);
        }
        self.checks_do(cx, |c| {
            c.open = !c.open;
            c.picking = false;
        });
        cx.notify();
    }

    /// The Before Commit options, when the gear is on.
    pub(super) fn render_commit_options(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (open, picking) = self.git(cx).map(|g| (g.checks.open, g.checks.picking))?;
        if !open {
            return None;
        }
        let o = self.commit_options(cx);
        let row = |id: &'static str, label: &'static str, on: bool, set: fn(&mut CommitChecks, bool), cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(6.))
                .h(ui_px(22.))
                .cursor_pointer()
                .child(checkbox(Some(on)))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.set_commit_option(|o| set(o, !on), cx)))
        };
        let configs: Vec<String> = if picking {
            self.runs
                .file
                .configurations
                .iter()
                .filter(|c| !matches!(c.kind, brisk_run::RunKind::Compound | brisk_run::RunKind::JsDebug))
                .map(|c| c.name.clone())
                .collect()
        } else {
            Vec::new()
        };
        let chosen: SharedString = o.test_config.clone().unwrap_or_else(|| "Choose configuration".into()).into();
        let tests_row = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .min_w_0()
            .child(row("opt-tests", "Run tests:", o.run_tests, |o, v| o.run_tests = v, cx).flex_shrink_0())
            .child(
                div()
                    .id("opt-tests-config")
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(6.))
                    .h(ui_px(22.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(Theme::divider())
                    .cursor_pointer()
                    .hover(|s| s.bg(Theme::hover_row()))
                    .child(div().min_w_0().overflow_hidden().one_line().child(chosen))
                    .child(crate::icons::ui_icon("chevron-down", 12., Theme::text_muted()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reload_runs(cx);
                        this.checks_do(cx, |c| c.picking = !c.picking);
                        cx.notify();
                    })),
            );
        let list = picking.then(|| {
            let items: Vec<gpui::AnyElement> = if configs.is_empty() {
                vec![div().px(px(6.)).text_color(Theme::text_muted()).child("No run configurations: add one in Run › Edit Configurations…").into_any_element()]
            } else {
                configs
                    .into_iter()
                    .enumerate()
                    .map(|(i, name)| {
                        let on = o.test_config.as_deref() == Some(name.as_str());
                        div()
                            .id(("opt-config", i))
                            .h(ui_px(22.))
                            .px(px(6.))
                            .flex()
                            .items_center()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .when(on, |d| d.bg(Theme::selection_row()))
                            .hover(|s| s.bg(Theme::hover_row()))
                            .child(div().min_w_0().overflow_hidden().one_line().child(name.clone()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let name = name.clone();
                                this.set_commit_option(
                                    move |o| {
                                        o.test_config = Some(name);
                                        o.run_tests = true;
                                    },
                                    cx,
                                );
                                this.checks_do(cx, |c| c.picking = false);
                            }))
                            .into_any_element()
                    })
                    .collect()
            };
            div()
                .id("opt-config-list")
                .ml(px(20.))
                .max_h(ui_px(112.))
                .overflow_y_scroll()
                .rounded(px(4.))
                .border_1()
                .border_color(Theme::divider())
                .bg(Theme::editor_bg())
                .py(px(2.))
                .children(items)
        });
        Some(
            div()
                .flex()
                .flex_col()
                .text_size(ui_px(13.))
                .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).child("BEFORE COMMIT"))
                .child(row("opt-reformat", "Reformat code", o.reformat, |o, v| o.reformat = v, cx))
                .child(row("opt-imports", "Optimize imports", o.optimize_imports, |o, v| o.optimize_imports = v, cx))
                .child(row("opt-analyze", "Analyze code", o.analyze, |o, v| o.analyze = v, cx))
                .child(tests_row)
                .children(list)
                .into_any_element(),
        )
    }

    /// The running check with Cancel, or a check's question.
    pub(super) fn render_commit_checks_bar(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (text, ask, review) = match &self.git(cx)?.checks.run.as_ref()?.stage {
            Stage::Ask { text, review, .. } => (text.clone(), true, review.is_some()),
            _ => (format!("Before commit: {}", self.commit_checks_status(cx)?), false, false),
        };
        // Smaller than dialog buttons: three of them fit the narrow Commit window in two rows.
        let button = |id: &'static str, label: &'static str, primary: bool| {
            crate::ui_kit::button(id, label, true, primary).h(ui_px(24.)).px(px(8.)).text_size(ui_px(12.))
        };
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .when(review, |d| d.child(button("checks-review", "Review", true).on_click(cx.listener(|this, _, window, cx| this.checks_review(window, cx)))))
            .when(ask, |d| {
                d.child(button("checks-anyway", "Commit Anyway", !review).on_click(cx.listener(|this, _, window, cx| this.checks_commit_anyway(window, cx))))
            })
            .child(button("checks-cancel", "Cancel", false).on_click(cx.listener(|this, _, _, cx| this.checks_cancel(cx))));
        Some(
            div()
                .flex()
                .flex_col()
                .justify_between()
                .min_h(ui_px(110.))
                .gap(px(6.))
                .p(px(8.))
                .rounded(px(5.))
                .border_1()
                .border_color(if ask { Theme::warning() } else { Theme::divider() })
                .text_size(ui_px(12.5))
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(6.))
                        .when(ask, |d| d.child(crate::icons::ui_icon("triangle-alert", 14., Theme::warning())))
                        .child(div().min_w_0().child(text)),
                )
                .child(buttons)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diag(file: &str, severity: Severity) -> Diagnostic {
        Diagnostic {
            file: file.into(),
            code: "F401".into(),
            message: "m".into(),
            severity,
            start: Default::default(),
            end: Default::default(),
            fix: None,
            noqa_line: None,
        }
    }

    #[test]
    fn summary_counts_errors_warnings_and_files() {
        let d = vec![diag("a.py", Severity::Error), diag("a.py", Severity::Unused), diag("b.py", Severity::Error)];
        assert_eq!(problems_summary(&d), "Code analysis found 2 errors and 1 warning in 2 files");
        assert_eq!(problems_summary(&d[1..2]), "Code analysis found 1 warning in 1 file");
    }
}
