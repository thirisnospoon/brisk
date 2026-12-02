//! `BRISK_SMOKE_BROWSER_DEBUG=<url>|<file>|<text>`: a breakpoint on the line of `file`
//! (relative to the project) that contains `text`, then a JavaScript Debug configuration for
//! `url` debugged (brisk_dap::cdp). Prints the frames, the variables and a watch at the stop,
//! steps once and resumes. With `BRISK_SMOKE_BROWSER_DEBUG_HOLD` it stays paused for a
//! screenshot.

use super::*;
use brisk_run::RunKind;
use std::time::Duration;

impl Workspace {
    #[cfg(feature = "smoke")]
    pub(in crate::workspace) fn browser_debug_smoke(&mut self, spec: String, window: &mut Window, cx: &mut Context<Self>) {
        let mut parts = spec.splitn(3, '|');
        let (url, file, text) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        let path = self.root.join(file);
        self.open_file(&path, window, cx);
        let Some(ed) = self.active_editor().cloned() else {
            eprintln!("smoke-browser: cannot open {file}");
            return;
        };
        let line = ed.read(cx).buffer.text().lines().position(|l| l.contains(text)).unwrap_or(0);
        ed.update(cx, |e, cx| {
            e.set_breakpoints(&[]);
            e.toggle_breakpoint(line, cx);
        });
        eprintln!("smoke-browser: breakpoint on {file}:{}", line + 1);
        let cfg = RunConfig { name: "Page".into(), kind: RunKind::JsDebug, target: url, temporary: true, ..Default::default() };
        self.start_debug(cfg, window, cx);
        let hold = std::env::var_os("BRISK_SMOKE_BROWSER_DEBUG_HOLD").is_some();
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let state =
                |this: &gpui::WeakEntity<Workspace>, cx: &mut gpui::AsyncWindowContext| this.update(cx, |t, cx| t.debug.read(cx).state()).ok().flatten();
            let mut paused = false;
            for _ in 0..300 {
                bg.timer(Duration::from_millis(100)).await;
                if matches!(state(&this, cx), Some(State::Paused(_))) {
                    paused = true;
                    break;
                }
            }
            bg.timer(Duration::from_millis(800)).await;
            let report = |t: &Workspace, cx: &gpui::App| {
                let d = t.debug.read(cx);
                let frames: Vec<String> = d
                    .frames
                    .iter()
                    .map(|f| {
                        format!(
                            "{} {}:{}",
                            f.name,
                            f.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                            f.line + 1
                        )
                    })
                    .collect();
                let vars: Vec<String> = d.vars.iter().map(|r| format!("{}{}={}", "  ".repeat(r.depth), r.var.name, r.var.value)).collect();
                let exec = t.active_editor().and_then(|e| e.read(cx).exec_line).map(|l| l + 1);
                eprintln!("smoke-browser: state={:?} frames={frames:?} exec_line={exec:?}", d.state());
                eprintln!("smoke-browser: variables {vars:?}");
                eprintln!("smoke-browser: watches {:?}", d.watches);
            };
            let _ = this.update(cx, |t, cx| {
                eprintln!("smoke-browser: paused={paused}");
                report(t, cx);
                t.debug.update(cx, |d, cx| d.add_watch("a * 10 + b".into(), cx));
            });
            bg.timer(Duration::from_millis(800)).await;
            let _ = this.update(cx, |t, cx| report(t, cx));
            if hold {
                return;
            }
            let _ = this.update_in(cx, |t, w, cx| t.dispatch(brisk_keymap::Action::StepOver, w, cx));
            bg.timer(Duration::from_millis(1500)).await;
            let _ = this.update(cx, |t, cx| report(t, cx));
            let _ = this.update_in(cx, |t, w, cx| t.dispatch(brisk_keymap::Action::Resume, w, cx));
            bg.timer(Duration::from_millis(1000)).await;
            let _ = this.update_in(cx, |t, w, cx| t.dispatch(brisk_keymap::Action::Stop, w, cx));
            bg.timer(Duration::from_millis(1500)).await;
            let _ = this.update(cx, |t, cx| {
                eprintln!("smoke-browser: after stop state={:?}", t.debug.read(cx).state());
                cx.quit();
            });
        })
        .detach();
    }
}
