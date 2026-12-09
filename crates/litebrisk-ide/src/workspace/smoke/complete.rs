//! `LITEBRISK_IDE_SMOKE_COMPLETE=1`: completion while typing and middle click, with whatever ty there
//! is: none (`LITEBRISK_IDE_TY` set to a missing file and no ty anywhere) gives words of the file,
//! keywords and builtins; the bundled `lib\ty.exe` (or one in the interpreter) gives ty's list.
//! The middle click is a real mouse message on `compute_total` in the last line.

use crate::workspace::Workspace;
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use std::time::{Duration, Instant};

const SRC: &str = "def compute_total(items):\n    return sum(items)\n\n\nclass Order:\n    def __init__(self):\n        self.total_price = 0\n\n\norder = Order()\nvalue = compute_total([1, 2])\n";

impl Workspace {
    pub(in crate::workspace) fn complete_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let t0 = Instant::now();
        let file = self.root.join("comp.py");
        if let Err(e) = std::fs::write(&file, SRC) {
            eprintln!("smoke-complete: cannot write {}: {e}", file.display());
            return;
        }
        self.open_file(&file, window, cx);
        let bg = cx.background_executor().clone();
        let scale = window.scale_factor();
        cx.spawn_in(window, async move |this, cx| {
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let wait = async |this: &WeakEntity<Self>, cx: &mut AsyncWindowContext, f: &dyn Fn(&Self, &gpui::App) -> bool| {
                for _ in 0..200 {
                    if this.update(cx, |this, cx| f(this, cx)).unwrap_or(true) {
                        return true;
                    }
                    pause(50).await;
                }
                false
            };
            use crate::workspace::lsp_ui::TyState;
            wait(&this, cx, &|this, _| this.lsp.state != TyState::Unknown && this.lsp.state != TyState::Starting).await;
            let _ = this.update(cx, |this, _| {
                eprintln!("smoke-complete: ty {:?} after {:.1?}", this.lsp.state, t0.elapsed());
                eprintln!("smoke-complete: status {:?}", this.status);
                eprintln!("smoke-complete: toast {:?}", this.toast);
            });
            // Type key by key at the end of the file; each case starts a new line.
            for (typed, accept) in [("co", false), ("re", false), ("order.", false), ("val", true)] {
                let _ = this.update(cx, |this, cx| {
                    if let Some(ed) = this.active_editor().cloned() {
                        ed.update(cx, |e, cx| {
                            while e.close_insight() {}
                            let end = e.buffer.len_chars();
                            e.buffer.set_caret(end, false);
                            e.type_for_smoke("\n", cx);
                        });
                    }
                });
                for ch in typed.chars() {
                    pause(60).await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(ed) = this.active_editor().cloned() {
                            ed.update(cx, |e, cx| e.type_for_smoke(&ch.to_string(), cx));
                        }
                    });
                }
                let open = wait(&this, cx, &|this, cx| this.active_editor().is_some_and(|e| e.read(cx).completion_open())).await;
                pause(300).await;
                let _ = this.update(cx, |this, cx| {
                    let Some(ed) = this.active_editor().cloned() else { return };
                    eprintln!("smoke-complete: {typed:?} -> open {open}, {}", ed.read(cx).insight_summary());
                    if accept && open {
                        ed.update(cx, |e, cx| e.completion_key("enter", cx));
                        let t = ed.read(cx).text_string();
                        eprintln!("smoke-complete: Enter -> last line {:?}", t.lines().last());
                    }
                });
            }
            // Postfix completion: `.if` on a whole-line expression, `.par` and `.print` on a primary.
            for (typed, pick) in [("value > 1.if", "if"), ("compute_total([1]).par", "par"), ("order.pr", "print")] {
                let _ = this.update(cx, |this, cx| {
                    if let Some(ed) = this.active_editor().cloned() {
                        ed.update(cx, |e, cx| {
                            while e.close_insight() {}
                            let end = e.buffer.len_chars();
                            e.buffer.set_caret(end, false);
                            e.type_for_smoke("\n", cx);
                        });
                    }
                });
                for ch in typed.chars() {
                    pause(30).await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(ed) = this.active_editor().cloned() {
                            ed.update(cx, |e, cx| e.type_for_smoke(&ch.to_string(), cx));
                        }
                    });
                }
                wait(&this, cx, &|this, cx| this.active_editor().is_some_and(|e| e.read(cx).completion_open())).await;
                pause(300).await;
                let _ = this.update(cx, |this, cx| {
                    let Some(ed) = this.active_editor().cloned() else { return };
                    let summary = ed.read(cx).insight_summary();
                    let ok = ed.update(cx, |e, cx| e.accept_postfix(pick, cx));
                    let t = ed.read(cx).text_string();
                    let tail: Vec<&str> = t.lines().rev().take(2).collect::<Vec<_>>().into_iter().rev().collect();
                    eprintln!("smoke-complete: postfix {typed:?} -> {summary}; accepted {pick}: {ok} -> {tail:?}, caret {:?}", ed.read(cx).caret_line_col());
                    // Leave the file valid for ty: give the `if` a body.
                    if pick == "if" {
                        ed.update(cx, |e, cx| e.type_for_smoke("pass", cx));
                    }
                });
            }
            // Live templates: abbreviation + Tab.
            for abbr in ["ifn", "tryexcept"] {
                let _ = this.update_in(cx, |this, window, cx| {
                    let Some(ed) = this.active_editor().cloned() else { return };
                    ed.update(cx, |e, cx| {
                        while e.close_insight() {}
                        let end = e.buffer.len_chars();
                        e.buffer.set_caret(end, false);
                        e.type_for_smoke("\n", cx);
                        e.buffer.insert(abbr);
                        e.close_insight();
                    });
                    this.smoke_press("tab", window, cx);
                    let t = ed.read(cx).text_string();
                    let n = if abbr == "ifn" { 2 } else { 4 };
                    let tail: Vec<&str> = t.lines().rev().take(n).collect::<Vec<_>>().into_iter().rev().collect();
                    eprintln!("smoke-complete: template {abbr} + Tab -> {tail:?}, field active {}", ed.read(cx).template_active());
                    this.smoke_press("escape", window, cx);
                });
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.smoke_press("ctrl-j", window, cx);
                let labels: Vec<String> = this
                    .problems
                    .intents
                    .iter()
                    .map(|i| i.label.clone())
                    .filter(|l| ["main", "iter", "prop", "ifn", "tryexcept"].iter().any(|k| l.starts_with(k)))
                    .collect();
                eprintln!("smoke-complete: Ctrl+J has {labels:?}");
                this.popup = None;
            });
            // Parameter Info (Ctrl+P) and Quick Definition (Ctrl+Shift+I) on `value = compute_total([1, 2])`.
            let call = this
                .update(cx, |this, cx| this.active_editor().and_then(|e| e.read(cx).text_string().lines().position(|l| l.starts_with("value = compute_total"))))
                .ok()
                .flatten();
            if let Some(line) = call {
                let _ = this.update_in(cx, |this, window, cx| {
                    if let Some(ed) = this.active_editor().cloned() {
                        ed.update(cx, |e, cx| {
                            while e.close_insight() {}
                            e.select_on_line(line, 22..22, cx);
                        });
                    }
                    this.smoke_press("ctrl-p", window, cx);
                });
                let shown = wait(&this, cx, &|this, cx| this.active_editor().is_some_and(|e| e.read(cx).signature_open())).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    let Some(ed) = this.active_editor().cloned() else { return };
                    eprintln!("smoke-complete: Ctrl+P -> shown {shown}, {}, status {:?}", ed.read(cx).insight_summary(), this.status);
                    ed.update(cx, |e, cx| {
                        while e.close_insight() {}
                        e.select_on_line(line, 10..10, cx);
                    });
                    this.smoke_press("ctrl-shift-i", window, cx);
                });
                wait(&this, cx, &|this, cx| this.active_editor().is_some_and(|e| e.read(cx).doc_shown_text().0.is_some())).await;
                let _ = this.update(cx, |this, cx| {
                    let Some(ed) = this.active_editor().cloned() else { return };
                    let doc = ed.read(cx).doc_shown_text().0.unwrap_or_default();
                    eprintln!("smoke-complete: Ctrl+Shift+I -> {:?}, status {:?}", doc.lines().take(4).collect::<Vec<_>>(), this.status);
                });
                if std::env::var("LITEBRISK_IDE_SMOKE_COMPLETE_HOLD").as_deref() == Ok("quickdef") {
                    eprintln!("smoke-complete: holding");
                    return;
                }
                // Extract Variable (Ctrl+Alt+V) on `order.total_price`, used twice: replace all,
                // then type the new name over all the carets. Then Surround With (Ctrl+Alt+T).
                let _ = this.update_in(cx, |this, window, cx| {
                    let Some(ed) = this.active_editor().cloned() else { return };
                    ed.update(cx, |e, cx| {
                        while e.close_insight() {}
                        let at = e.buffer.line_start(line);
                        e.buffer.set_caret(at, false);
                        e.buffer.insert("first = order.total_price * 2\nsecond = order.total_price * 3\n");
                        e.select_on_line(line, 8..25, cx);
                    });
                    this.smoke_press("ctrl-alt-v", window, cx);
                    let labels: Vec<String> = this.problems.intents.iter().map(|i| i.label.clone()).collect();
                    eprintln!("smoke-complete: Ctrl+Alt+V -> {:?} {labels:?}", this.problems.intents_title);
                    let all = this.problems.intents.iter().find(|i| i.label.starts_with("Replace all")).map(|i| i.target.clone());
                    this.popup = None;
                    if let Some(crate::workspace::Target::Intention(i)) = all {
                        this.apply_intent(*i, window, cx);
                    }
                    let t = ed.read(cx).text_string();
                    let lines: Vec<&str> = t.lines().skip(line).take(3).collect();
                    eprintln!("smoke-complete: extracted -> {lines:?}, {} carets", ed.read(cx).buffer.selections.len());
                    ed.update(cx, |e, cx| e.type_for_smoke("price", cx));
                    let t = ed.read(cx).text_string();
                    let lines: Vec<&str> = t.lines().skip(line).take(3).collect();
                    eprintln!("smoke-complete: renamed in place -> {lines:?}");
                    // Surround the two uses with try / except.
                    ed.update(cx, |e, cx| {
                        let a = e.buffer.line_start(line + 1);
                        let b = e.buffer.line_start(line + 3);
                        e.buffer.selections = vec![text::Selection { anchor: a, head: b, goal_col: None }];
                        cx.notify();
                    });
                    this.smoke_press("ctrl-alt-t", window, cx);
                    let pick = this.problems.intents.iter().find(|i| i.label == "try / except").map(|i| i.target.clone());
                    this.popup = None;
                    if let Some(crate::workspace::Target::Intention(i)) = pick {
                        this.apply_intent(*i, window, cx);
                    }
                    let t = ed.read(cx).text_string();
                    let lines: Vec<&str> = t.lines().skip(line + 1).take(5).collect();
                    eprintln!("smoke-complete: Surround With try / except -> {lines:?}");
                    this.smoke_press("escape", window, cx);
                });
            }
            // Middle click on `compute_total` in `value = compute_total([1, 2])`.
            let line = this
                .update(cx, |this, cx| {
                    let ed = this.active_editor().cloned()?;
                    let line = ed.read(cx).text_string().lines().position(|l| l.starts_with("value = compute_total"))?;
                    ed.update(cx, |e, cx| {
                        while e.close_insight() {}
                        e.select_on_line(line, 0..0, cx);
                    });
                    Some(line)
                })
                .ok()
                .flatten()
                .unwrap_or(10);
            // With ty, its check after the edits above adds inlay hints (`value: int`) that move
            // the text: wait for them, or the click lands on what the hint pushed under it.
            let ty_on = this.update(cx, |this, _| this.lsp.ty().is_some()).unwrap_or(false);
            if ty_on {
                wait(&this, cx, &|this, cx| this.active_editor().is_some_and(|e| !e.read(cx).inlay_labels(line).is_empty())).await;
            }
            // Wait for the (smooth) scroll to the line to settle: the point must stop moving.
            let mut p = None;
            for _ in 0..20 {
                pause(150).await;
                let now = this.update(cx, |this, cx| this.active_editor().and_then(|e| e.read(cx).char_point(line, 10))).ok().flatten();
                if now.is_some() && now == p {
                    break;
                }
                p = now;
            }
            let Some(p) = p else {
                eprintln!("smoke-complete: line 11 is not on screen");
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(e) = this.active_editor() {
                    let e = e.read(cx);
                    eprintln!("smoke-complete: middle click target line {line} {:?} at {p:?}, caret {:?}", e.buffer.line(line), e.caret_line_col());
                }
            });
            let (x, y) = (f32::from(p.x) * scale, f32::from(p.y) * scale);
            crate::workspace::smoke::win_input::post(crate::workspace::smoke::win_input::Mouse::Move, x, y, false);
            pause(150).await;
            crate::workspace::smoke::win_input::middle_click(x, y);
            wait(&this, cx, &|this, cx| this.active_editor().is_some_and(|e| e.read(cx).caret_line_col().0 != line) || this.status.contains("eclaration"))
                .await;
            pause(200).await;
            let _ = this.update(cx, |this, cx| {
                let caret = this.active_editor().map(|e| e.read(cx).caret_line_col());
                eprintln!("smoke-complete: middle click on compute_total -> caret {caret:?}, status {:?}", this.status);
                eprintln!("smoke-complete: done in {:.1?}", t0.elapsed());
                if std::env::var_os("LITEBRISK_IDE_SMOKE_COMPLETE_HOLD").is_none() {
                    cx.quit();
                }
            });
        })
        .detach();
    }
}
