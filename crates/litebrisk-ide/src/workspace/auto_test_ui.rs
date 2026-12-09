//! Toggle Auto-test (the Run window's toolbar on a test run, as in PyCharm): while it is on for
//! a tab, saving a file of the project runs that tab's tests again a second later. Saves in
//! that second push the run back; a run still going is stopped and started over. The toggle
//! belongs to the tab: closing the tab ends it, and it is not kept across restarts.

use super::{before_launch_ui, Workspace};
use gpui::{AnyWindowHandle, AppContext, Context, Window};
use std::path::PathBuf;
use std::time::Duration;

/// From the last save to the rerun.
const DELAY: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct AutoTest {
    /// The newest save; an older timer that fires finds it changed and does nothing.
    gen: u64,
    /// The window the Run window is in (saves come without one).
    window: Option<AnyWindowHandle>,
}

impl Workspace {
    /// The toggle was clicked in the Run window.
    pub(super) fn auto_test_toggled(&mut self, on: bool, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.auto_test.window = Some(window.window_handle());
        self.status = if on { format!("Auto-test is on for '{name}': saving a file runs it again") } else { format!("Auto-test is off for '{name}'") };
        cx.notify();
    }

    /// Files were saved: rerun the auto-test tabs after [`DELAY`] without another save.
    pub(super) fn auto_test_saved(&mut self, saved: &[PathBuf], cx: &mut Context<Self>) {
        if !saved.iter().any(|p| p.starts_with(&self.root)) {
            return;
        }
        let (Some(panel), Some(handle)) = (self.runs.panel.clone(), self.auto_test.window) else { return };
        if panel.read(cx).auto_test_runs().is_empty() {
            return;
        }
        self.auto_test.gen += 1;
        let my = self.auto_test.gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DELAY).await;
            let _ = cx.update_window(handle, |_, window, cx| {
                let _ = this.update(cx, |this, cx| this.auto_test_rerun(my, window, cx));
            });
        })
        .detach();
    }

    /// A rerun started another way (Rerun after a save): no Auto-test run on top of it.
    pub(super) fn auto_test_cancel(&mut self) {
        self.auto_test.gen += 1;
    }

    fn auto_test_rerun(&mut self, gen: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.auto_test.gen != gen {
            return;
        }
        let runs = self.runs.panel.as_ref().map(|p| p.read(cx).auto_test_runs()).unwrap_or_default();
        for (cfg, cmd, tab) in runs {
            self.status = format!("Auto-test: running '{}' again", cfg.name);
            if self.before_launch(&cfg, before_launch_ui::Then::Rerun(cmd.clone(), tab), window, cx) {
                continue;
            }
            self.run_command_in(cfg, cmd, Some(tab), window, cx);
        }
        cx.notify();
    }
}
