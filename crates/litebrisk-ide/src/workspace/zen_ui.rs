//! View › Appearance › Distraction Free Mode and Zen Mode, as in PyCharm. Distraction Free
//! hides the tool windows, their stripes and the editor tabs, and centers the code at the
//! right margin's width without line numbers or gutter icons. Zen does the same, hides the
//! toolbar and the status bar too, and makes the window full screen. The same action (or the
//! other mode's) brings back the layout from before; the mode is not kept across restarts.

use super::{BottomTool, LeftTool, Workspace};
use gpui::{Context, Window};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Mode {
    DistractionFree,
    Zen,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::DistractionFree => "Distraction Free Mode",
            Mode::Zen => "Zen Mode",
        }
    }
}

/// The mode, and the layout to bring back.
pub(super) struct Zen {
    pub mode: Mode,
    left: Option<LeftTool>,
    bottom: Option<BottomTool>,
    db_open: bool,
    plots_open: bool,
    /// Zen made the window full screen: leaving it ends that.
    fullscreen: bool,
}

impl Workspace {
    /// Enter `mode`, or leave it when it is on (from the other mode: switch to this one).
    pub(super) fn toggle_zen(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.zen.take();
        let same = was.as_ref().is_some_and(|z| z.mode == mode);
        if let Some(z) = was {
            self.left = z.left;
            self.bottom = z.bottom;
            self.db.open = z.db_open;
            self.plots.open = z.plots_open;
            // Switching between the two keeps the full screen only for Zen.
            if z.fullscreen && window.is_fullscreen() && (same || mode != Mode::Zen) {
                window.toggle_fullscreen();
            }
        }
        if same {
            self.status = format!("Left {}", mode.name());
        } else {
            let fullscreen = mode == Mode::Zen && !window.is_fullscreen() && !crate::smoke::active();
            if fullscreen {
                window.toggle_fullscreen();
            }
            self.zen = Some(Zen { mode, left: self.left, bottom: self.bottom, db_open: self.db.open, plots_open: self.plots.open, fullscreen });
            self.left = None;
            self.bottom = None;
            self.db.open = false;
            self.plots.open = false;
            self.status = format!("{}: run the same action again (View › Appearance, or Ctrl+Shift+A) to leave it", mode.name());
        }
        crate::editor::set_distraction_free(self.zen.is_some());
        self.focus_editor(window, cx);
        window.refresh();
        cx.notify();
    }

    /// Tool window stripes and editor tabs are hidden.
    pub(super) fn zen_on(&self) -> bool {
        self.zen.is_some()
    }

    /// The toolbar and the status bar are hidden too.
    pub(super) fn zen_bars_hidden(&self) -> bool {
        self.zen.as_ref().is_some_and(|z| z.mode == Mode::Zen)
    }

    /// The menu label of a mode's action: Enter … / Exit ….
    pub(super) fn zen_label(&self, mode: Mode) -> String {
        let on = self.zen.as_ref().is_some_and(|z| z.mode == mode);
        format!("{} {}", if on { "Exit" } else { "Enter" }, mode.name())
    }

    /// Smokes: the mode and what is hidden.
    #[cfg(feature = "smoke")]
    pub(super) fn zen_for_smoke(&self) -> String {
        format!(
            "mode={:?} left={} bottom={} stripes_hidden={} bars_hidden={}",
            self.zen.as_ref().map(|z| z.mode),
            self.left.is_some(),
            self.bottom.is_some(),
            self.zen_on(),
            self.zen_bars_hidden()
        )
    }
}
