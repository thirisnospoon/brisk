//! BRISK_SMOKE_AUTOTEST=1 on an empty folder: a unittest run, Toggle Auto-test on its tab, a
//! save that breaks the test (the run starts again by itself and fails), a save while it is
//! off (no run). Exits with 1 on a failure. `=hold` stays open with Auto-test on (for
//! ui-shot).

use crate::workspace::Workspace;
use brisk_run::{RunConfig, RunKind};
use gpui::{Context, Window};
use std::time::Duration;

impl Workspace {
    pub(in crate::workspace) fn autotest_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let file = self.root.join("test_auto.py");
        let _ = std::fs::write(&file, "import unittest\n\n\nclass TestAuto(unittest.TestCase):\n    def test_value(self):\n        self.assertEqual(1, 1)\n");
        self.open_file(&file, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let mut failed = false;
            let mut check = |ok: bool, what: String| {
                eprintln!("smoke-autotest: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            for _ in 0..100 {
                pause(100).await;
                if this.update(cx, |t, cx| t.interpreter(cx).is_some()).unwrap_or(false) {
                    break;
                }
            }
            // The tab's id (a rerun replaces it) and its test summary once finished.
            let state = |t: &Workspace, cx: &gpui::App| {
                let p = t.runs.panel.as_ref().map(|p| p.read(cx));
                let tab = p.and_then(|p| p.active_run()).map(|r| r.2);
                let summary = p.and_then(|p| p.tests_summary()).unwrap_or_default();
                let done = p.and_then(|p| p.active_text()).unwrap_or_default().contains("Process finished");
                (tab, summary, done, p.map(|p| p.auto_test_runs().len()).unwrap_or(0))
            };
            let finished = async |this: &gpui::WeakEntity<Workspace>, cx: &mut gpui::AsyncWindowContext, after: Option<u64>| {
                for _ in 0..150 {
                    pause(100).await;
                    let (tab, _, done, _) = this.update(cx, |t, cx| state(t, cx)).unwrap_or_default();
                    if done && tab.is_some() && tab != after {
                        return tab;
                    }
                }
                None
            };
            let _ = this.update_in(cx, |t, window, cx| {
                t.run_config(RunConfig { name: "auto".into(), kind: RunKind::Unittest, target: "test_auto.py".into(), ..Default::default() }, window, cx)
            });
            let first = finished(&this, cx, None).await;
            let s = this.update(cx, |t, cx| state(t, cx)).unwrap_or_default();
            check(first.is_some(), format!("first run -> {s:?}"));
            // Toggle Auto-test, as the toolbar button does.
            let _ = this.update_in(cx, |t, window, cx| t.toggle_auto_test_for_smoke(window, cx));
            let on = this.update(cx, |t, cx| state(t, cx).3).unwrap_or(0);
            check(on == 1, format!("auto-test on -> {on} tab(s)"));
            if std::env::var("BRISK_SMOKE_AUTOTEST").as_deref() == Ok("hold") {
                eprintln!("smoke-autotest: holding");
                return;
            }
            // Break the test and save: a run starts by itself about a second later.
            let _ = this.update_in(cx, |t, window, cx| {
                if let Some(e) = t.active_editor().cloned() {
                    e.update(cx, |e, cx| {
                        let text = e.text_string().replace("(1, 1)", "(1, 2)");
                        e.replace_all_text(&text, cx);
                    });
                }
                t.dispatch(brisk_keymap::Action::SaveAll, window, cx);
            });
            pause(500).await;
            let early = this.update(cx, |t, cx| state(t, cx).0).unwrap_or_default();
            check(early == first, "no rerun before the delay".into());
            let second = finished(&this, cx, first).await;
            let s = this.update(cx, |t, cx| state(t, cx)).unwrap_or_default();
            check(second.is_some() && s.1.contains("failed") && s.3 == 1, format!("after the save -> {s:?}"));
            // Off: a save starts nothing.
            let _ = this.update_in(cx, |t, window, cx| {
                t.toggle_auto_test_for_smoke(window, cx);
                if let Some(e) = t.active_editor().cloned() {
                    e.update(cx, |e, cx| {
                        let text = e.text_string().replace("(1, 2)", "(2, 2)");
                        e.replace_all_text(&text, cx);
                    });
                }
                t.dispatch(brisk_keymap::Action::SaveAll, window, cx);
            });
            pause(2500).await;
            let s = this.update(cx, |t, cx| state(t, cx)).unwrap_or_default();
            check(s.0 == second && s.3 == 0, format!("auto-test off, saved -> {s:?}"));
            eprintln!("smoke-autotest: {}", if failed { "FAILED" } else { "passed" });
            let _ = this.update(cx, |_, cx| cx.quit());
            if failed {
                std::process::exit(1);
            }
        })
        .detach();
    }

    /// The toolbar's Toggle Auto-test on the active Run tab.
    fn toggle_auto_test_for_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.runs.panel.clone() else { return };
        let (on, name) = p.update(cx, |p, _| p.toggle_auto_test());
        self.auto_test_toggled(on, &name, window, cx);
    }
}
