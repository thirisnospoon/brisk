//! `BRISK_SMOKE_COMMIT=1` on an empty scratch folder: makes it a Git repository and checks
//! the Commit window's partial commit and Before Commit checks. Never run it on a real
//! project: it commits there.
//!
//! 1. A file with three changes: the third is left out in its diff, and one added line of the
//!    second; another file has unsaved edits. Reformat code and Analyze code are on: the
//!    analysis finds the unused import and asks, Commit Anyway commits. `git show` must hold
//!    only the chosen changes, the working tree all of them.
//! 2. Run tests with a configuration that fails: the commit asks, Cancel leaves HEAD as it was.

use crate::workspace::smoke::git::{commit_as, sh};
use crate::workspace::{LeftTool, Tab, Workspace};
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use std::path::Path;
use std::time::Duration;

fn base() -> String {
    (1..=12).map(|i| format!("c{i} = {i}\n")).collect()
}

fn changed() -> String {
    base().replace("c2 = 2\n", "c2 = 20\n").replace("c6 = 6\nc7 = 7\n", "c6 = 60\nc7 = 70\nc7b = 7\n").replace("c10 = 10\n", "c10 = 100\n")
}

/// What HEAD must hold: the first change, the second without its added line, not the third.
fn expected() -> String {
    base().replace("c2 = 2\n", "c2 = 20\n").replace("c6 = 6\nc7 = 7\n", "c6 = 60\nc7 = 70\n")
}

/// Poll `f` every 100 ms for up to `secs` seconds.
async fn wait(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, secs: u64, f: impl Fn(&mut Workspace, &mut Context<Workspace>) -> bool) -> bool {
    let bg = cx.background_executor().clone();
    for _ in 0..secs * 10 {
        bg.timer(Duration::from_millis(100)).await;
        if this.update(cx, |this, cx| f(this, cx)).unwrap_or(false) {
            return true;
        }
    }
    false
}

/// `BRISK_SMOKE_COMMIT_HOLD=diff` stops with the partly chosen diff and the commit options
/// shown; `ask` with the analysis' question in the Commit window.
fn hold(phase: &str) -> bool {
    std::env::var("BRISK_SMOKE_COMMIT_HOLD").is_ok_and(|v| v == phase)
}

fn check(ok: bool, what: &str) {
    eprintln!("smoke-commit: {}{what}", if ok { "" } else { "FAIL " });
}

impl Workspace {
    pub(in crate::workspace) fn commit_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        if root.join(".git").exists() {
            eprintln!("smoke-commit: {} is already a repository; run it on an empty folder", root.display());
            cx.quit();
            return;
        }
        sh(&root, &["init", "-q", "-b", "main"]);
        sh(&root, &["config", "user.name", "Smoke"]);
        sh(&root, &["config", "user.email", "smoke@example.com"]);
        sh(&root, &["config", "core.autocrlf", "false"]);
        let _ = std::fs::write(root.join("calc.py"), base());
        let _ = std::fs::write(root.join("extra.py"), "x = 1\n");
        let _ = std::fs::write(root.join("fail.py"), "import sys\nprint('tests fail')\nsys.exit(1)\n");
        commit_as(&root, "Alice", "2024-05-01T10:00:00", "Start");
        let _ = std::fs::write(root.join("calc.py"), changed());
        let _ = std::fs::write(root.join("extra.py"), "x = 1\ny = 2\n");
        let mut runs = brisk_run::load(&root).0;
        runs.configurations.push(brisk_run::RunConfig { name: "failing".into(), target: "fail.py".into(), ..Default::default() });
        let _ = brisk_run::save(&root, &runs);
        self.reload_runs(cx);
        if let Some(repo) = brisk_git::Repo::discover(&root) {
            self.set_git(Some(crate::workspace::git_ui::Git::new(repo, cx)), cx);
            self.refresh_git(cx);
        }
        cx.spawn_in(window, async move |this, cx| {
            if !Self::smoke_commit_partial(&this, cx, &root).await {
                eprintln!("smoke-commit: holding");
                return;
            }
            Self::smoke_commit_tests(&this, cx, &root).await;
            let _ = this.update(cx, |_, cx| {
                eprintln!("smoke-commit: done");
                cx.quit();
            });
        })
        .detach();
    }

    /// Phase 1; false when it holds (the window stays open).
    async fn smoke_commit_partial(this: &WeakEntity<Self>, cx: &mut AsyncWindowContext, root: &Path) -> bool {
        // The interpreter (and with it ruff) is looked up in the background.
        let ruff = wait(this, cx, 15, |t, cx| t.interpreter(cx).is_some()).await && this.update(cx, |t, cx| t.ruff(cx).is_some()).unwrap_or(false);
        eprintln!("smoke-commit: ruff found {ruff}");
        wait(this, cx, 10, |t, cx| t.git(cx).is_some_and(|g| g.loaded)).await;
        let change = brisk_git::FileChange { path: "calc.py".into(), old_path: None, status: brisk_git::FileStatus::Modified };
        let c2 = change.clone();
        let _ = this.update_in(cx, |this, window, cx| this.show_change_diff(&c2, window, cx));
        let diff = |t: &mut Workspace| match t.active.and_then(|i| t.tabs.get(i)) {
            Some(Tab::Diff(d)) => Some(d.clone()),
            _ => None,
        };
        let opened = wait(this, cx, 10, move |t, cx| diff(t).is_some_and(|d| d.read(cx).hunk_keys(cx).len() == 3)).await;
        check(opened, &format!("diff of calc.py opened with 3 changes -> {opened}"));
        let _ = this.update_in(cx, |this, _, cx| {
            let Some(d) = diff(this) else { return };
            d.update(cx, |d, cx| {
                d.toggle_hunk(2, cx);
                d.toggle_line(1, false, 2, cx);
            });
            let partial = this.git(cx).is_some_and(|g| g.partial(&change));
            check(partial, &format!("third change and one added line left out -> file checkbox partial {partial}"));
        });
        if hold("diff") {
            let _ = this.update_in(cx, |this, _, cx| {
                this.left = Some(LeftTool::Commit);
                this.toggle_commit_options(cx);
            });
            return false;
        }
        // A changed file with more, unsaved edits: they go in with the commit.
        let _ = this.update_in(cx, |this, window, cx| {
            this.open_file(&root.join("extra.py"), window, cx);
            if let Some(ed) = this.active_editor().cloned() {
                ed.update(cx, |e, cx| e.replace_all_text("import os\nx=1\ny = 2\n", cx));
            }
            this.set_commit_option(
                |o| {
                    o.reformat = true;
                    o.analyze = true;
                },
                cx,
            );
            if let Some(message) = this.git(cx).map(|g| g.message.clone()) {
                message.update(cx, |e, cx| e.replace_all_text("Partial commit", cx));
            }
            this.do_commit(false, window, cx);
        });
        if ruff {
            let asked = wait(this, cx, 20, |t, cx| t.commit_checks_question(cx).is_some()).await;
            let q = this.update(cx, |t, cx| t.commit_checks_question(cx)).ok().flatten().unwrap_or_default();
            check(asked && q.contains("1 warning"), &format!("analysis asks before committing -> {q:?}"));
            if hold("ask") {
                let _ = this.update(cx, |this, cx| {
                    this.left = Some(LeftTool::Commit);
                    cx.notify();
                });
                return false;
            }
            let _ = this.update_in(cx, |this, window, cx| this.checks_commit_anyway(window, cx));
        }
        let committed = wait(this, cx, 20, |_, _| sh(root, &["log", "-1", "--format=%s"]).trim() == "Partial commit").await;
        check(committed, &format!("committed -> {committed}"));
        let head = sh(root, &["show", "HEAD:calc.py"]);
        check(head == expected(), &format!("HEAD has only the chosen changes -> {}", head == expected()));
        let show = sh(root, &["show", "HEAD", "--", "calc.py"]);
        let only = show.contains("+c2 = 20") && show.contains("+c6 = 60") && !show.contains("c10 = 100") && !show.contains("c7b");
        check(only, &format!("git show HEAD has no left-out lines -> {only}"));
        let disk = std::fs::read_to_string(root.join("calc.py")).unwrap_or_default();
        check(disk == changed(), &format!("working tree keeps every change -> {}", disk == changed()));
        let extra = sh(root, &["show", "HEAD:extra.py"]);
        let want = if ruff { "import os\n\nx = 1\ny = 2\n" } else { "import os\nx=1\ny = 2\n" };
        let extra_ok = extra.replace("\n\n", "\n") == want.replace("\n\n", "\n");
        check(extra_ok, &format!("unsaved edits committed (reformatted when ruff is there) -> {extra:?}"));
        let status = sh(root, &["status", "--porcelain"]);
        check(status.contains(" M calc.py"), &format!("calc.py still modified -> {:?}", status.trim()));
        true
    }

    async fn smoke_commit_tests(this: &WeakEntity<Self>, cx: &mut AsyncWindowContext, root: &Path) {
        let head = sh(root, &["rev-parse", "HEAD"]);
        wait(this, cx, 5, |t, cx| t.git(cx).is_some_and(|g| g.busy.is_none())).await;
        let _ = this.update(cx, |this, cx| {
            this.set_commit_option(
                |o| {
                    *o = brisk_project::CommitChecks { run_tests: true, test_config: Some("failing".into()), ..Default::default() };
                },
                cx,
            );
            this.refresh_git(cx);
        });
        wait(this, cx, 3, |_, _| false).await;
        let _ = this.update_in(cx, |this, window, cx| {
            if let Some(message) = this.git(cx).map(|g| g.message.clone()) {
                message.update(cx, |e, cx| e.replace_all_text("Must not be committed", cx));
            }
            this.do_commit(false, window, cx);
        });
        let asked = wait(this, cx, 30, |t, cx| t.commit_checks_question(cx).is_some()).await;
        let q = this.update(cx, |t, cx| t.commit_checks_question(cx)).ok().flatten().unwrap_or_default();
        check(asked && q.contains("exited with code 1"), &format!("failing tests ask before committing -> {q:?}"));
        let _ = this.update(cx, |this, cx| this.checks_cancel(cx));
        wait(this, cx, 2, |_, _| false).await;
        let same = sh(root, &["rev-parse", "HEAD"]) == head;
        check(same, &format!("Cancel leaves HEAD as it was -> {same}"));
    }
}
