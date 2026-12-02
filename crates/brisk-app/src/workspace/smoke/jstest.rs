//! `BRISK_SMOKE_JSTEST=1` on a project with Vitest installed (`node_modules/vitest`) and
//! `src/math.ts` / `src/math.test.ts` as in docs/testing.md: the gutter marks of the test
//! file, a run of the file into the test tree (statuses, the jump to a test's line, the
//! gutter icons' results), Rerun Failed Tests, then a test debugged through the Node.js
//! inspector with a breakpoint in `src/math.ts`. `=tree` stays after the first run and
//! `=debug` stays paused (for screenshots). Exits with code 1 on a failure.

use crate::editor::run_marks::RunTarget;
use crate::workspace::debug::State;
use crate::workspace::Workspace;
use brisk_run::jstest::Runner;
use brisk_run::{RunConfig, TestStatus};
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use std::time::Duration;

fn wait(cx: &AsyncWindowContext, ms: u64) -> gpui::Task<()> {
    cx.background_executor().timer(Duration::from_millis(ms))
}

fn check(ok: bool, what: &str, got: impl std::fmt::Debug) {
    if ok {
        eprintln!("smoke-jstest: ok {what}");
    } else {
        eprintln!("smoke-jstest: FAIL {what}: {got:?}");
        std::process::exit(1);
    }
}

/// Waits for the active Run tab's process to end; the tree's summary.
async fn finished(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext) -> String {
    for _ in 0..600 {
        wait(cx, 100).await;
        let (text, summary) = this
            .update(cx, |t, cx| {
                let p = t.runs.panel.as_ref().map(|p| p.read(cx));
                (p.and_then(|p| p.active_text()).unwrap_or_default(), p.and_then(|p| p.tests_summary()).unwrap_or_default())
            })
            .unwrap_or_default();
        if text.contains("Process finished") {
            return summary;
        }
    }
    String::from("(the run did not finish)")
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

impl Workspace {
    pub(in crate::workspace) fn jstest_smoke(&mut self, mode: String, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let file = root.join("src").join("math.test.ts");
        let lib = root.join("src").join("math.ts");
        self.open_file(&file, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            wait(cx, 600).await;
            let marks = this.update(cx, |t, cx| t.active_editor().cloned().map(|e| e.update(cx, |e, _| e.run_marks())).unwrap_or_default()).unwrap_or_default();
            let got: Vec<(usize, RunTarget)> = marks.into_iter().map(|m| (m.line, m.target)).collect();
            let want = vec![
                (3, RunTarget::Test(s(&["math"]))),
                (4, RunTarget::Test(s(&["math", "adds"]))),
                (9, RunTarget::Test(s(&["math", "multiplies"]))),
                (13, RunTarget::Test(s(&["math", "add(%i, %i) = %i"]))),
                (18, RunTarget::Test(s(&["later"]))),
            ];
            check(got == want, "gutter marks on describe / it / test", &got);

            // Run the file, as the gutter's ▶ on its first line or Ctrl+Shift+F10.
            let f2 = file.clone();
            let _ = this.update_in(cx, |t, window, cx| {
                let cfg = RunConfig::for_js_tests(&t.root, &f2, &[], Runner::Vitest);
                t.launch_context(cfg, false, window, cx);
            });
            let summary = finished(&this, cx).await;
            let tree = this.update(cx, |t, cx| t.runs.panel.as_ref().and_then(|p| p.read(cx).tests_tree_text()).unwrap_or_default()).unwrap_or_default();
            eprintln!("smoke-jstest: {summary}\n{tree}");
            check(summary.starts_with("Tests failed: 1, passed: 3, ignored: 1 of 5 tests"), "the run's summary", &summary);
            check(tree.contains("add(1, 1) = 2") && tree.contains("later"), "the tree has the .each cases", &tree);

            // The failed test: selected, its line, and the gutter icons.
            let loc = this
                .update(cx, |t, cx| {
                    let p = t.runs.panel.clone()?;
                    p.update(cx, |p, _| p.select_test_named("multiplies"));
                    p.read(cx).selected_test()
                })
                .ok()
                .flatten();
            let line = loc.as_ref().and_then(|l| l.1.as_ref()).map(|(p, l)| (p.file_name().map(|n| n.to_string_lossy().into_owned()), *l));
            check(line == Some((Some("math.test.ts".into()), 10)), "jump to the failed test's line", &loc);
            let icons = this
                .update(cx, |t, cx| {
                    let ed = t.active_editor()?.read(cx);
                    Some((ed.test_status(&RunTarget::Test(s(&["math", "adds"]))), ed.test_status(&RunTarget::Test(s(&["math", "multiplies"])))))
                })
                .ok()
                .flatten();
            check(icons == Some((Some(TestStatus::Passed), Some(TestStatus::Failed))), "gutter icons show the results", icons);
            if mode == "tree" {
                return;
            }

            // Rerun Failed Tests: only `multiplies`, the filtered ones left out of the tree.
            let r = this.update(cx, |t, cx| t.runs.panel.clone().map(|p| p.update(cx, |p, _| p.rerun_failed()))).ok().flatten();
            check(matches!(r, Some(Ok(Some(_)))), "rerun failed started", &r);
            let summary = finished(&this, cx).await;
            check(summary.starts_with("Tests failed: 1 of 1 test"), "rerun failed runs only the failed test", &summary);

            // Debug `adds` with a breakpoint in math.ts.
            let (f3, lib2) = (file.clone(), lib.clone());
            let _ = this.update_in(cx, |t, window, cx| {
                t.open_file(&lib2, window, cx);
                if let Some(ed) = t.active_editor().cloned() {
                    let line = ed.read(cx).buffer.text().lines().position(|l| l.contains("const sum = a + b")).unwrap_or(0);
                    ed.update(cx, |e, cx| {
                        e.set_breakpoints(&[]);
                        e.toggle_breakpoint(line, cx);
                    });
                }
                let cfg = RunConfig::for_js_tests(&t.root, &f3, &s(&["math", "adds"]), Runner::Vitest);
                t.launch_context(cfg, true, window, cx);
            });
            let mut paused = false;
            for _ in 0..600 {
                wait(cx, 100).await;
                if matches!(this.update(cx, |t, cx| t.debug.read(cx).state()).ok().flatten(), Some(State::Paused(_))) {
                    paused = true;
                    break;
                }
            }
            wait(cx, 800).await;
            let report = this
                .update(cx, |t, cx| {
                    let d = t.debug.read(cx);
                    let frames: Vec<String> = d
                        .frames
                        .iter()
                        .take(3)
                        .map(|f| {
                            format!(
                                "{} {}:{}",
                                f.name,
                                f.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                                f.line + 1
                            )
                        })
                        .collect();
                    let vars: Vec<String> = d.vars.iter().map(|r| format!("{}={}", r.var.name, r.var.value)).collect();
                    (frames, vars)
                })
                .unwrap_or_default();
            eprintln!("smoke-jstest: debug paused={paused} frames={:?} vars={:?}", report.0, report.1);
            check(paused && report.0.first().is_some_and(|f| f == "add math.ts:2"), "debug stops in math.ts", &report.0);
            check(report.1.iter().any(|v| v == "a=2") && report.1.iter().any(|v| v == "b=3"), "the stop's locals", &report.1);
            if mode == "debug" {
                return;
            }
            let _ = this.update_in(cx, |t, w, cx| t.dispatch(brisk_keymap::Action::Resume, w, cx));
            let mut ended = false;
            for _ in 0..300 {
                wait(cx, 100).await;
                let st = this.update(cx, |t, cx| t.debug.read(cx).state()).ok().flatten();
                if !matches!(st, Some(State::Paused(_) | State::Running)) {
                    ended = true;
                    break;
                }
            }
            let console = this
                .update(cx, |t, cx| {
                    t.debug.read(cx).console.iter().map(|(l, _)| l.as_str()).collect::<Vec<_>>().join(
                        "
",
                    )
                })
                .unwrap_or_default();
            eprintln!("smoke-jstest: debug console tail {:?}", console.lines().rev().take(6).collect::<Vec<_>>());
            check(ended, "the debug session ends after the test", "still running");
            check(console.contains("1 passed"), "the runner's summary in the Debug console", &console);
            eprintln!("smoke-jstest: done");
            let _ = this.update(cx, |_, cx| cx.quit());
        })
        .detach();
    }
}
