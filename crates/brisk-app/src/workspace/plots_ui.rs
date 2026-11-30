//! The Plots tool window (right side), as PyCharm's: the matplotlib figures that runs and
//! debug sessions showed with `plt.show()` (see `brisk_run::plots`), the selected one fitted
//! to the window, the others as thumbnails. The folder is read while a run or debug session
//! is alive (once a second) and when it ends; nothing else watches it.

use super::Workspace;
use crate::theme::{ui_px, Theme};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    div, img, px, Context, FocusHandle, InteractiveElement, IntoElement, ObjectFit, ParentElement, StatefulInteractiveElement, Styled, StyledImage, Task,
    Window,
};
use std::path::PathBuf;
use std::time::Duration;

pub struct Plots {
    pub open: bool,
    pub focus: FocusHandle,
    pub files: Vec<PathBuf>,
    pub sel: usize,
    poll: Option<Task<()>>,
}

impl Plots {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        Self { open: false, focus: cx.focus_handle(), files: Vec::new(), sel: 0, poll: None }
    }
}

impl Workspace {
    fn plots_dir(&self) -> PathBuf {
        brisk_run::plots::plots_dir(&self.root)
    }

    /// A run or debug session of `cmd` starts: its figures go to the Plots window.
    pub(super) fn plots_for(&mut self, cmd: &mut brisk_run::Command, cx: &mut Context<Self>) {
        if !brisk_settings::current().python_plots {
            return;
        }
        if brisk_run::plots::apply(cmd, &self.root).is_ok() {
            self.watch_plots(cx);
        }
    }

    /// A run of Python (not Node, a shell script or a tool): figures can come from it.
    pub(super) fn run_is_python(&self, cmd: &brisk_run::Command) -> bool {
        let stem = cmd.program.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        stem.starts_with("python") || stem == "py" || stem == "uv"
    }

    fn something_runs(&self, cx: &gpui::App) -> bool {
        self.runs.panel.as_ref().is_some_and(|p| p.read(cx).any_running()) || self.debug.read(cx).is_live()
    }

    /// Reads the folder once a second while something runs, and once more after.
    fn watch_plots(&mut self, cx: &mut Context<Self>) {
        if self.plots.poll.is_some() {
            return;
        }
        self.plots.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(1000)).await;
                let Ok(running) = this.update(cx, |t, cx| {
                    t.scan_plots(cx);
                    t.something_runs(cx)
                }) else {
                    return;
                };
                if !running {
                    break;
                }
            }
            let _ = this.update(cx, |t, _| t.plots.poll = None);
        }));
    }

    fn scan_plots(&mut self, cx: &mut Context<Self>) {
        let files = brisk_run::plots::list(&self.plots_dir());
        if files == self.plots.files {
            return;
        }
        let new = files.len() > self.plots.files.len();
        self.plots.files = files;
        if new {
            // As PyCharm: the newest plot, in the window, which opens.
            self.plots.sel = self.plots.files.len() - 1;
            self.plots.open = true;
            self.db.open = false;
        }
        self.plots.sel = self.plots.sel.min(self.plots.files.len().saturating_sub(1));
        cx.notify();
    }

    pub(super) fn toggle_plots(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.plots.open && self.plots.focus.is_focused(window) {
            self.plots.open = false;
            self.focus_editor(window, cx);
        } else {
            self.plots.open = true;
            self.db.open = false;
            self.scan_plots(cx);
            window.focus(&self.plots.focus);
        }
        cx.notify();
    }

    fn plot_step(&mut self, d: isize, cx: &mut Context<Self>) {
        let n = self.plots.files.len();
        if n > 0 {
            self.plots.sel = (self.plots.sel as isize + d).clamp(0, n as isize - 1) as usize;
            cx.notify();
        }
    }

    fn delete_plot(&mut self, all: bool, cx: &mut Context<Self>) {
        let gone: Vec<PathBuf> = if all { self.plots.files.clone() } else { self.plots.files.get(self.plots.sel).cloned().into_iter().collect() };
        for p in &gone {
            let _ = std::fs::remove_file(p);
        }
        self.plots.files.retain(|p| !gone.contains(p));
        self.plots.sel = self.plots.sel.min(self.plots.files.len().saturating_sub(1));
        self.status = match gone.len() {
            1 => "Plot deleted".into(),
            n => format!("{n} plots deleted"),
        };
        cx.notify();
    }

    fn save_plot(&mut self, cx: &mut Context<Self>) {
        let Some(src) = self.plots.files.get(self.plots.sel).cloned() else { return };
        let rx = cx.prompt_for_new_path(&self.root, Some("plot.png"));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(to))) = rx.await else { return };
            let msg = match std::fs::copy(&src, &to) {
                Ok(_) => format!("Plot saved to {}", to.display()),
                Err(e) => format!("Cannot save the plot: {e}"),
            };
            let _ = this.update(cx, |t, cx| {
                t.status = msg;
                cx.notify();
            });
        })
        .detach();
    }

    fn copy_plot(&mut self, cx: &mut Context<Self>) {
        let Some(bytes) = self.plots.files.get(self.plots.sel).and_then(|p| std::fs::read(p).ok()) else { return };
        cx.write_to_clipboard(gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes)));
        self.status = "Plot copied to the clipboard".into();
        cx.notify();
    }

    pub(super) fn plots_key(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = &e.keystroke.modifiers;
        match e.keystroke.key.as_str() {
            "left" | "up" if !m.modified() => self.plot_step(-1, cx),
            "right" | "down" if !m.modified() => self.plot_step(1, cx),
            "delete" if !m.modified() => self.delete_plot(false, cx),
            "c" if m.secondary() && !m.shift && !m.alt => self.copy_plot(cx),
            "escape" => {
                self.focus_editor(window, cx);
                cx.notify();
            }
            _ => return false,
        }
        true
    }

    pub(super) fn render_plots(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let n = self.plots.files.len();
        let sel = self.plots.sel.min(n.saturating_sub(1));
        let any = n > 0;
        let action = |id: &'static str, icon: &'static str, on: bool| {
            crate::ui_kit::header_action(id).when(!on, |d| d.opacity(0.4)).child(crate::icons::ui_icon(icon, 15., Theme::text_muted()))
        };
        let header = crate::ui_kit::tool_header()
            .child(crate::ui_kit::tool_title("Plots"))
            .when(any, |d| d.child(div().text_color(Theme::text_dim()).text_size(ui_px(12.)).child(format!("{} of {n}", sel + 1))))
            .child(div().flex_1())
            .child(action("plot-prev", "chevron-left", sel > 0).on_click(cx.listener(|t, _, _, cx| t.plot_step(-1, cx))))
            .child(action("plot-next", "chevron-right", sel + 1 < n).on_click(cx.listener(|t, _, _, cx| t.plot_step(1, cx))))
            .child(action("plot-save", "save", any).on_click(cx.listener(|t, _, _, cx| t.save_plot(cx))))
            .child(action("plot-copy", "copy", any).on_click(cx.listener(|t, _, _, cx| t.copy_plot(cx))))
            .child(action("plot-delete", "x", any).on_click(cx.listener(|t, _, _, cx| t.delete_plot(false, cx))))
            .child(action("plot-clear", "eraser", any).on_click(cx.listener(|t, _, _, cx| t.delete_plot(true, cx))));
        let body: gpui::AnyElement = match self.plots.files.get(sel) {
            None => crate::ui_kit::empty_state(
                "tw-plots",
                "Plots from matplotlib appear here: run or debug a script that calls plt.show(). Settings → Tools → Python Plots turns it off.",
            )
            .into_any_element(),
            Some(cur) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(div().flex_1().min_h_0().p(px(8.)).child(fitted(cur.clone())))
                .when(n > 1, |d| {
                    d.child(div().id("plot-thumbs").flex_none().h(px(76.)).px(px(6.)).pb(px(6.)).flex().gap(px(6.)).overflow_x_scroll().children(
                        self.plots.files.iter().enumerate().map(|(i, p)| {
                            div()
                                .id(("plot-thumb", i))
                                .flex_none()
                                .w(px(88.))
                                .h(px(66.))
                                .p(px(2.))
                                .overflow_hidden()
                                .rounded(px(4.))
                                .border_2()
                                .border_color(if i == sel { Theme::accent() } else { gpui::transparent_black() })
                                .cursor_pointer()
                                .hover(|s| s.bg(Theme::hover_row()))
                                .child(fitted(p.clone()))
                                .on_click(cx.listener(move |t, _, _, cx| {
                                    t.plots.sel = i;
                                    cx.notify();
                                }))
                        }),
                    ))
                })
                .into_any_element(),
        };
        div()
            .id("plots-panel")
            .track_focus(&self.plots.focus)
            .size_full()
            .flex()
            .flex_col()
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|t, _, w, _| w.focus(&t.plots.focus)))
            .child(header)
            .child(body)
            .into_any_element()
    }
}

/// A picture fitted into its box. Laid out in flow, an `img` takes the picture's aspect
/// ratio and a tall one grows past a short box; placed absolutely it keeps the box's size
/// and `Contain` letterboxes it.
fn fitted(path: PathBuf) -> gpui::Div {
    div().relative().size_full().overflow_hidden().child(img(path).absolute().top_0().left_0().size_full().object_fit(ObjectFit::Contain))
}
