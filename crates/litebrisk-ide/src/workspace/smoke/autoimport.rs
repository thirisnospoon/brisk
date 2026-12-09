//! `LITEBRISK_IDE_SMOKE_AUTOIMPORT=1`: Alt+Enter imports, from ty or from the symbol indexes.
//! Folder: empty, with a virtual environment in `.venv` (`python -m venv --without-pip .venv`).
//! Writes `app/models.py` in the project, a package `fakehttp` (with its `.dist-info`) in the
//! environment's site-packages and `main.py` using `Account` and `HttpClient` without
//! importing them. Marks both names unresolved as ruff would (F821), then checks Alt+Enter:
//! the project's module first for `Account`; for `HttpClient` the package's public module
//! before its `_private` one, with the package name shown. Applies both imports and checks
//! where they go (ty's own edit puts them right after the docstring). `=popup` stops with the popup for `HttpClient` open.

use crate::workspace::{Target, Workspace};
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use lint::{Diagnostic, Pos, Severity};
use std::time::{Duration, Instant};

const MAIN: &str = "\"\"\"Entry point.\"\"\"\nimport os\nfrom pathlib import Path\n\na = Account()\nc = HttpClient()\nprint(os, Path, a, c)\n";

fn pass(ok: bool) -> &'static str {
    if ok {
        "ok"
    } else {
        "FAIL"
    }
}

impl Workspace {
    pub(in crate::workspace) fn autoimport_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let t0 = Instant::now();
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_AUTOIMPORT").ok().filter(|v| v == "popup");
        let site = self.root.join(".venv").join("Lib").join("site-packages");
        let write = |p: std::path::PathBuf, s: &str| {
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = std::fs::write(p, s);
        };
        write(self.root.join("app").join("__init__.py"), "");
        write(self.root.join("app").join("models.py"), "class Account:\n    pass\n");
        write(site.join("fakehttp").join("__init__.py"), "from .client import HttpClient\n");
        write(site.join("fakehttp").join("client.py"), "class HttpClient:\n    def get(self, url): ...\n");
        write(site.join("fakehttp").join("_impl.py"), "class HttpClient:\n    pass\n");
        write(site.join("fakehttp-1.0.dist-info").join("METADATA"), "Name: fakehttp\nVersion: 1.0\n");
        let file = self.root.join("main.py");
        write(file.clone(), MAIN);
        self.reindex_files(cx);
        self.open_file(&file, window, cx);
        let bg = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let wait = async |this: &WeakEntity<Self>, cx: &mut AsyncWindowContext, f: &dyn Fn(&Self, &gpui::App) -> bool| {
                for _ in 0..600 {
                    if this.update(cx, |this, cx| f(this, cx)).unwrap_or(true) {
                        return true;
                    }
                    pause(50).await;
                }
                false
            };
            // Both indexes ready: the project's has Account, the environment's HttpClient.
            let ready = wait(&this, cx, &|this, cx| {
                let _ = cx;
                let (p, l) = this.import_modules_for_smoke();
                p && l
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                eprintln!("smoke-autoimport: indexes {} after {:.1?}, interpreter {:?}", pass(ready), t0.elapsed(), this.interpreter(cx).map(|i| i.path));
            });
            let text = |this: &Self, cx: &gpui::App| this.active_editor().map(|e| e.read(cx).text_string()).unwrap_or_default();
            for (name, want_first, hold_here) in
                [("Account", "Import 'app.models.Account' [", false), ("HttpClient", "Import 'fakehttp.client.HttpClient' [", true)]
            {
                let _ = this.update_in(cx, |this, window, cx| {
                    let Some(ed) = this.active_editor().cloned() else { return };
                    ed.update(cx, |e, _| {
                        let t = e.text_string();
                        let line = t.lines().position(|l| l.contains(&format!("{name}()"))).unwrap_or(0);
                        let col = t.lines().nth(line).and_then(|l| l.find(name)).unwrap_or(0);
                        let path = e.path.clone().unwrap_or_default();
                        e.diagnostics = vec![Diagnostic {
                            file: path,
                            code: "F821".into(),
                            message: format!("Undefined name `{name}`"),
                            severity: Severity::Error,
                            start: Pos { line, col },
                            end: Pos { line, col: col + name.len() },
                            fix: None,
                            noqa_line: None,
                        }];
                        let caret: usize = t.lines().take(line).map(|l| l.chars().count() + 1).sum::<usize>() + col + 1;
                        e.buffer.set_caret(caret, false);
                    });
                    this.problems.intents.clear();
                    this.show_intentions(window, cx);
                });
                wait(&this, cx, &|this, _| !this.problems.intents.is_empty()).await;
                if hold_here && hold.is_some() {
                    eprintln!("smoke-autoimport: holding with the popup open");
                    return;
                }
                let _ = this.update_in(cx, |this, window, cx| {
                    let labels: Vec<String> = this.problems.intents.iter().map(|i| format!("{} [{}]", i.label, i.detail)).collect();
                    let first = labels.iter().find(|l| l.starts_with("Import '")).cloned().unwrap_or_default();
                    eprintln!("smoke-autoimport: {name} first import {} -> {labels:?}", pass(first.starts_with(want_first)));
                    if name == "HttpClient" {
                        let public = labels.iter().position(|l| l.contains("fakehttp.client."));
                        let private = labels.iter().position(|l| l.contains("fakehttp._impl."));
                        eprintln!("smoke-autoimport: public before _private {}", pass(matches!((public, private), (Some(a), Some(b)) if a < b)));
                    }
                    let pick = this.problems.intents.iter().find(|i| format!("{} [{}]", i.label, i.detail) == first).map(|i| i.target.clone());
                    this.popup = None;
                    if let Some(Target::Intention(i)) = pick {
                        this.apply_intent(*i, window, cx);
                    }
                    if let Some(ed) = this.active_editor().cloned() {
                        ed.update(cx, |e, _| e.diagnostics.clear());
                    }
                });
                pause(200).await;
            }
            let _ = this.update(cx, |this, cx| {
                let t = text(this, cx);
                let head: Vec<&str> = t.lines().take(8).collect();
                // The standard library, then the installed package, then the project, each
                // group after the one before and apart by a blank line (isort / PyCharm order).
                let want = [
                    "\"\"\"Entry point.\"\"\"",
                    "import os",
                    "from pathlib import Path",
                    "",
                    "from fakehttp.client import HttpClient",
                    "",
                    "from app.models import Account",
                    "",
                ];
                eprintln!("smoke-autoimport: placement {} {head:?}", pass(head == want));
                eprintln!("smoke-autoimport: done in {:.1?}", t0.elapsed());
                cx.quit();
            });
        })
        .detach();
    }

    /// Whether `Account` has a project module and `HttpClient` a package one yet.
    fn import_modules_for_smoke(&self) -> (bool, bool) {
        (!self.import_modules("Account", None).0.is_empty(), !self.import_modules("HttpClient", None).1.is_empty())
    }
}
