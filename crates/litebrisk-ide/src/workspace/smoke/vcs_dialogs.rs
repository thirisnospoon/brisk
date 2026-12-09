//! `LITEBRISK_IDE_SMOKE_REBASE=1` and `LITEBRISK_IDE_SMOKE_CLONE=1` on an empty folder. REBASE makes the
//! folder a repository with four commits and drives Interactively Rebase from Here… through
//! its keys: c3 squashed into c2 with a typed message, c4 reworded, then checks the log. It
//! then rebases from the root with Edit on c1, checks the branch label and VCS Operations
//! while stopped, and continues. CLONE clones a bare repository made in the folder through
//! Get from Version Control… and checks the This Window / New Window question. Both exit
//! with 1 on a failure. `=hold` (REBASE) leaves the dialog open after the squash and reword
//! are set up, for screenshots; CLONE's `=hold` leaves the dialog with a URL typed.

use super::git::{commit_as, sh};
use crate::workspace::{PopupKind, Workspace};
use gpui::{AsyncWindowContext, Context, Focusable, WeakEntity, Window};
use keymap::Action;
use std::path::Path;
use std::time::Duration;

fn check(failed: &mut bool, name: &str, what: &str, ok: bool, got: String) {
    eprintln!("smoke-{name}: {what}: {} ({got})", if ok { "ok" } else { "FAIL" });
    *failed |= !ok;
}

async fn wait_until(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, ms: u64, done: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
    let bg = this.update(cx, |_, cx| cx.background_executor().clone()).ok();
    let Some(bg) = bg else { return false };
    for _ in 0..ms.div_ceil(100) {
        if this.update(cx, |this, cx| done(this, cx)).unwrap_or(false) {
            return true;
        }
        bg.timer(Duration::from_millis(100)).await;
    }
    this.update(cx, |this, cx| done(this, cx)).unwrap_or(false)
}

fn finish(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, name: &str, failed: bool) {
    eprintln!("smoke-{name}: done");
    if failed {
        std::process::exit(1);
    }
    let _ = this.update(cx, |_, cx| cx.quit());
}

fn hold(var: &str) -> bool {
    std::env::var(var).is_ok_and(|v| v == "hold")
}

fn idle(this: &Workspace, cx: &gpui::App) -> bool {
    this.git(cx).is_some_and(|g| g.busy.is_none() && !g.refreshing)
}

impl Workspace {
    pub(in crate::workspace) fn rebase_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        if root.join(".git").exists() {
            eprintln!("smoke-rebase: {} is already a repository; run it on an empty folder", root.display());
            std::process::exit(1);
        }
        sh(&root, &["init", "-q", "-b", "main"]);
        sh(&root, &["config", "user.name", "Smoke"]);
        sh(&root, &["config", "user.email", "smoke@example.com"]);
        sh(&root, &["config", "core.autocrlf", "false"]);
        for i in 1..=4 {
            let _ = std::fs::write(root.join(format!("f{i}.py")), format!("v{i} = {i}\n"));
            commit_as(&root, "Smoke", &format!("2025-0{i}-01T10:00:00"), &format!("c{i}"));
        }
        if let Some(repo) = git::Repo::discover(&root) {
            self.set_git(Some(crate::workspace::git_ui::Git::new(repo, cx)), cx);
            self.refresh_git(cx);
        }
        let c2 = sh(&root, &["rev-parse", "HEAD~2"]).trim().to_string();
        let c1 = sh(&root, &["rev-parse", "HEAD~3"]).trim().to_string();
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            wait_until(&this, cx, 5000, idle).await;
            let _ = this.update_in(cx, |this, window, cx| this.open_rebase(c2, window, cx));
            let opened = wait_until(&this, cx, 5000, |this, _| this.rebase_dialog.is_some()).await;
            let rows = this.update(cx, |this, _| this.rebase_dialog_rows()).ok().flatten().unwrap_or_default();
            check(
                &mut failed,
                "rebase",
                "dialog lists c2..c4, oldest first",
                opened && rows.iter().map(|r| r.0.as_str()).collect::<Vec<_>>() == ["c2", "c3", "c4"],
                format!("{rows:?}"),
            );
            // c3: Squash (the S key). The message editor shows both messages.
            let _ = this.update_in(cx, |this, window, cx| {
                this.rebase_smoke_select("c3", cx);
                this.smoke_press("s", window, cx);
                let text = this.rebase_smoke_message().map(|e| e.read(cx).text_string()).unwrap_or_default();
                check(&mut failed, "rebase", "squash shows the combined message", text == "c2\n\nc3", format!("{text:?}"));
                // Tab into the message, replace it, Tab back to the list.
                this.smoke_press("tab", window, cx);
                if let Some(e) = this.rebase_smoke_message() {
                    let focused = e.read(cx).focus_handle(cx).is_focused(window);
                    check(&mut failed, "rebase", "Tab moves into the message", focused, String::new());
                    e.update(cx, |e, cx| e.replace_all_text("c2 and c3", cx));
                }
                this.smoke_press("tab", window, cx);
                // c4: Reword with R, then a new message; Alt+Up moves it above c3 and back.
                this.rebase_smoke_select("c4", cx);
                this.smoke_press("r", window, cx);
                if let Some(e) = this.rebase_smoke_message() {
                    e.update(cx, |e, cx| e.replace_all_text("c4, reworded", cx));
                }
                this.smoke_press("alt-up", window, cx);
                let moved = this.rebase_dialog_rows().unwrap_or_default();
                this.smoke_press("alt-down", window, cx);
                let back = this.rebase_dialog_rows().unwrap_or_default();
                check(
                    &mut failed,
                    "rebase",
                    "Alt+Up / Alt+Down reorder",
                    moved.iter().map(|r| r.0.as_str()).collect::<Vec<_>>() == ["c2", "c4", "c3"]
                        && back.iter().map(|r| r.0.as_str()).collect::<Vec<_>>() == ["c2", "c3", "c4"],
                    format!("{moved:?} / {back:?}"),
                );
                // The squash message is still the typed one after moving around.
                this.rebase_smoke_select("c2", cx);
                let text = this.rebase_smoke_message().map(|e| e.read(cx).text_string()).unwrap_or_default();
                check(&mut failed, "rebase", "typed message kept", text == "c2 and c3", format!("{text:?}"));
                this.rebase_smoke_select("c4", cx);
                cx.notify();
            });
            if hold("LITEBRISK_IDE_SMOKE_REBASE") {
                eprintln!("smoke-rebase: holding the dialog open");
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| this.smoke_press("ctrl-enter", window, cx));
            let closed = this.update(cx, |this, _| this.rebase_dialog.is_none()).unwrap_or(false);
            check(&mut failed, "rebase", "Ctrl+Enter starts and closes the dialog", closed, String::new());
            wait_until(&this, cx, 15000, |this, cx| idle(this, cx) && this.git(cx).is_some_and(|g| g.status.rebase.is_none())).await;
            let log = sh(&root, &["log", "--format=%s"]);
            check(
                &mut failed,
                "rebase",
                "log after squash and reword",
                log.lines().collect::<Vec<_>>() == ["c4, reworded", "c2 and c3", "c1"],
                format!("{log:?}"),
            );
            let files = sh(&root, &["show", "--format=", "--name-only", "HEAD~1"]);
            check(&mut failed, "rebase", "squashed commit has both files", files.lines().collect::<Vec<_>>() == ["f2.py", "f3.py"], format!("{files:?}"));

            // From the root with Edit on c1: the rebase stops there.
            let _ = this.update_in(cx, |this, window, cx| this.open_rebase(c1, window, cx));
            wait_until(&this, cx, 5000, |this, _| this.rebase_dialog.is_some()).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.rebase_smoke_select("c1", cx);
                this.smoke_press("e enter", window, cx);
            });
            wait_until(&this, cx, 15000, |this, cx| idle(this, cx) && this.git(cx).is_some_and(|g| g.status.rebase.is_some())).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let label = this.branch_label(cx);
                check(&mut failed, "rebase", "branch label while stopped", label.starts_with("Rebasing main"), label);
                this.dispatch(Action::VcsQuickList, window, cx);
                let items: Vec<String> = this
                    .popup
                    .as_ref()
                    .filter(|p| p.kind == PopupKind::VcsOperations)
                    .map(|p| p.items.iter().take(3).map(|i| i.label.clone()).collect())
                    .unwrap_or_default();
                check(
                    &mut failed,
                    "rebase",
                    "VCS Operations offers Continue / Skip / Abort",
                    items == ["Continue Rebase", "Skip Commit", "Abort Rebase"],
                    format!("{items:?}"),
                );
                this.popup = None;
                this.dispatch(Action::ContinueRebase, window, cx);
            });
            wait_until(&this, cx, 15000, |this, cx| idle(this, cx) && this.git(cx).is_some_and(|g| g.status.rebase.is_none())).await;
            let label = this.update(cx, |this, cx| this.branch_label(cx)).unwrap_or_default();
            check(&mut failed, "rebase", "Continue Rebase finishes", label == "main", label);
            let log = sh(&root, &["log", "--format=%s"]);
            check(&mut failed, "rebase", "history unchanged by Edit + Continue", log.lines().count() == 3, format!("{log:?}"));
            finish(&this, cx, "rebase", failed);
        })
        .detach();
    }

    pub(in crate::workspace) fn clone_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        // A source repository and its bare copy, both inside the folder.
        let src = root.join("src repo");
        let _ = std::fs::create_dir_all(&src);
        sh(&src, &["init", "-q", "-b", "main"]);
        sh(&src, &["config", "user.name", "Smoke"]);
        sh(&src, &["config", "user.email", "smoke@example.com"]);
        let _ = std::fs::write(src.join("hello.py"), "print('hello')\n");
        commit_as(&src, "Smoke", "2025-01-01T10:00:00", "first");
        sh(&root, &["clone", "-q", "--bare", "src repo", "bare repo.git"]);
        let url = root.join("bare repo.git").to_string_lossy().into_owned();
        let target = root.join("clones").join("bare repo");
        self.dispatch(Action::GetFromVcs, window, cx);
        let parent = root.join("clones");
        let _ = std::fs::create_dir_all(&parent);
        self.clone_dir_chosen(parent, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some((u, _)) = this.clone_smoke_fields() else { return };
                window.focus(&u.read(cx).focus_handle(cx));
                u.update(cx, |e, cx| e.replace_all_text(&url, cx));
            });
            wait_until(&this, cx, 2000, |this, cx| this.clone_smoke_fields().is_some_and(|(_, d)| d.read(cx).text_string() == target.to_string_lossy())).await;
            let dir = this.update(cx, |this, cx| this.clone_smoke_fields().map(|(_, d)| d.read(cx).text_string())).ok().flatten().unwrap_or_default();
            check(&mut failed, "clone", "directory follows the URL", Path::new(&dir) == target, dir);
            if hold("LITEBRISK_IDE_SMOKE_CLONE") {
                eprintln!("smoke-clone: holding the dialog open");
                return;
            }
            let _ = this.update_in(cx, |this, window, cx| this.smoke_press("enter", window, cx));
            let asked = wait_until(&this, cx, 15000, |this, _| this.popup.as_ref().is_some_and(|p| p.kind == PopupKind::OpenWhere)).await;
            let pending = this.update(cx, |this, _| this.project_pending.clone()).ok().flatten();
            check(&mut failed, "clone", "asks This Window / New Window", asked && pending.as_deref() == Some(target.as_path()), format!("{pending:?}"));
            let ok = target.join("hello.py").is_file();
            check(&mut failed, "clone", "files are there", ok, target.display().to_string());
            // Cloning again into the same folder is refused in the dialog.
            let _ = this.update_in(cx, |this, window, cx| {
                this.popup = None;
                this.dispatch(Action::GetFromVcs, window, cx);
                if let Some((u, d)) = this.clone_smoke_fields() {
                    u.update(cx, |e, cx| e.replace_all_text(&url, cx));
                    d.update(cx, |e, cx| e.replace_all_text(&target.to_string_lossy(), cx));
                }
                this.clone_start(cx);
                let err = this.clone_smoke_error().unwrap_or_default();
                check(&mut failed, "clone", "existing folder refused", err.contains("not empty"), err);
            });
            finish(&this, cx, "clone", failed);
        })
        .detach();
    }
}
