//! Restricted mode for a project the user has not trusted yet (`brisk_platform::trust`): the
//! balloon that explains it and trusts the folder, and the check actions make before they
//! start the project's own code.

use super::Workspace;
use crate::theme::{ui_px, Theme};
use gpui::prelude::*;
use gpui::{div, px, Context};
use std::path::Path;

/// Decide the mode for `root` before anything of the project starts. The recent projects are
/// trusted the first time this runs, since the user already worked in them.
pub(crate) fn decide(root: &Path) -> bool {
    brisk_platform::trust::migrate(&super::project_ui::recent_projects());
    // Smokes drive throwaway folders and expect the project's tools to run.
    let restricted = !crate::smoke::active() && !brisk_platform::trust::is_trusted(root);
    brisk_platform::trust::set_restricted(restricted);
    restricted
}

impl Workspace {
    /// False (and the balloon shown again) when the project is not trusted: the caller must
    /// not start anything the project provides.
    pub(super) fn require_trust(&mut self, cx: &mut Context<Self>) -> bool {
        if !brisk_platform::trust::restricted() {
            return true;
        }
        self.trust_balloon = true;
        self.status = "Restricted mode: trust this project to run its code".into();
        cx.notify();
        false
    }

    fn trust_project(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = brisk_platform::trust::trust(&self.root) {
            self.show_toast(format!("Cannot save the trusted projects list: {e}"), true, cx);
        }
        brisk_platform::trust::set_restricted(false);
        self.trust_balloon = false;
        self.status = "Project trusted: its tools, interpreters and run configurations are used from now on".into();
        // ty picks its executable when it starts: from the project interpreter now.
        self.restart_ty(cx);
        self.sync_terminal_env(cx);
        cx.notify();
    }

    pub(super) fn render_trust_balloon(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.trust_balloon || !brisk_platform::trust::restricted() {
            return None;
        }
        let button = |id: &'static str, text: &'static str, primary: bool| {
            div()
                .id(id)
                .h(ui_px(24.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(5.))
                .cursor_pointer()
                .when(primary, |d| d.bg(Theme::accent()).text_color(gpui::white()))
                .when(!primary, |d| d.border_1().border_color(Theme::border()))
                .map(|d| crate::ui_kit::button_states(d, primary))
                .child(text)
        };
        Some(
            div()
                .id("trust-balloon")
                .occlude()
                .absolute()
                .bottom(ui_px(28.) + px(60.))
                .right(super::toast_right())
                .w(ui_px(440.))
                .p(px(12.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .rounded(px(8.))
                .bg(Theme::panel())
                .border_1()
                .border_color(Theme::divider())
                .map(crate::ui_kit::floating)
                .text_size(ui_px(13.))
                .text_color(Theme::text())
                .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child("Do you trust this project?"))
                .child(div().child(
                    "Brisk is in restricted mode: it does not run tools from the project's node_modules or virtual environment, \
                     its interpreter, run configurations, Python console, package manager or Git hooks. \
                     Trust the project only if you trust where its files came from.",
                ))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(button("trust-yes", "Trust Project", true).on_click(cx.listener(|this, _, _, cx| this.trust_project(cx))))
                        .child(button("trust-no", "Stay Restricted", false).on_click(cx.listener(|this, _, _, cx| {
                            this.trust_balloon = false;
                            cx.notify();
                        }))),
                )
                .into_any_element(),
        )
    }
}
