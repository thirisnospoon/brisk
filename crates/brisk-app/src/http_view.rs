//! HTTP Client views: the bar above an `.http` file's editor (Run All and the environment)
//! and the response view in Services (status, time, size, the body highlighted by its type,
//! the headers).

use crate::editor::Editor;
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit::OneLine as _;
use brisk_http::body::{self, Kind};
use brisk_http::history::Saved;
use gpui::prelude::*;
use gpui::{div, px, Context, Entity, Pixels, Point, SharedString, WeakEntity, Window};
use std::path::PathBuf;

pub enum HttpFrameEvent {
    RunAll,
    /// The environment button at this window position: show the choices.
    EnvMenu(Point<Pixels>),
}

impl gpui::EventEmitter<HttpFrameEvent> for HttpFrame {}

/// An `.http` file's editor with the HTTP Client bar above it.
pub struct HttpFrame {
    editor: WeakEntity<Editor>,
    /// The selected environment (None: no environment).
    pub env: Option<String>,
    /// The environments of the files next to it, as last read.
    pub env_names: Vec<String>,
}

impl HttpFrame {
    pub fn new(editor: &Entity<Editor>) -> Self {
        HttpFrame { editor: editor.downgrade(), env: None, env_names: Vec::new() }
    }

    pub fn editor(&self) -> Option<Entity<Editor>> {
        self.editor.upgrade()
    }
}

fn bar_button(id: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(ui_px(22.))
        .px(px(6.))
        .flex()
        .items_center()
        .gap(px(4.))
        .rounded(px(4.))
        .cursor_pointer()
        .text_size(ui_px(12.))
        .text_color(Theme::text_muted())
        .hover(|s| s.bg(Theme::hover_row()).text_color(Theme::text()))
        .active(|s| s.bg(Theme::press()))
}

impl Render for HttpFrame {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(ed) = self.editor.upgrade() else { return div().into_any_element() };
        let env = match &self.env {
            Some(e) => e.clone(),
            None if self.env_names.is_empty() => "No environment files".into(),
            None => "No environment".into(),
        };
        let bar = div()
            .flex_none()
            .h(ui_px(28.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(4.))
            .border_b_1()
            .border_color(Theme::divider())
            .bg(Theme::editor_bg())
            .child(
                bar_button("http-run-all")
                    .child(crate::icons::ui_icon("play-solid", 11., Theme::run_icon()))
                    .child("Run All Requests")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(HttpFrameEvent::RunAll))),
            )
            .child(div().flex_1())
            .child(div().text_size(ui_px(12.)).text_color(Theme::text_dim()).child("Environment:"))
            .child(
                bar_button("http-env")
                    .text_color(if self.env.is_some() { Theme::text() } else { Theme::text_muted() })
                    .child(env)
                    .child(crate::icons::ui_icon("chevron-down", 11., Theme::text_muted()))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|_, e: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            cx.emit(HttpFrameEvent::EnvMenu(e.position));
                        }),
                    ),
            );
        div().size_full().flex().flex_col().child(bar).child(div().flex_1().min_h_0().child(ed)).into_any_element()
    }
}

// --- Response view ------------------------------------------------------------------------

pub enum ResponseEvent {
    /// Send the request again: the `.http` file and the request's line.
    Rerun(PathBuf, usize),
    Cancel(u64),
    Status(String),
}

impl gpui::EventEmitter<ResponseEvent> for HttpResponseView {}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    Body,
    Headers,
}

pub struct HttpResponseView {
    pub id: u64,
    /// The `.http` file (absolute) the request came from.
    pub file: PathBuf,
    /// `None` while the request is in flight.
    pub saved: Option<Saved>,
    pub title: String,
    pub request_line: String,
    body: Option<Entity<Editor>>,
    pub kind: Kind,
    pub pane: Pane,
    started: std::time::Instant,
}

/// Color of a status code: 2xx green, 3xx accent, 4xx warning, 5xx and failures red.
pub fn status_color(status: Option<u16>) -> gpui::Hsla {
    match status {
        Some(200..=299) => Theme::file_added(),
        Some(300..=399) => Theme::accent(),
        Some(400..=499) => Theme::warning(),
        _ => Theme::error(),
    }
}

impl HttpResponseView {
    pub fn running(id: u64, file: PathBuf, title: String, request_line: String) -> Self {
        HttpResponseView { id, file, saved: None, title, request_line, body: None, kind: Kind::Text, pane: Pane::Body, started: std::time::Instant::now() }
    }

    /// Show a finished (or failed) request.
    pub fn finish(&mut self, s: Saved, cx: &mut Context<Self>) {
        let (kind, text) = if s.error.is_some() { (Kind::Text, String::new()) } else { body::display(&s.headers, &s.body) };
        self.kind = kind;
        self.body = (s.error.is_none()).then(|| {
            cx.new(|cx| {
                let mut e = Editor::scratch(&text, cx);
                e.set_language(brisk_syntax::Lang::from_path(std::path::Path::new(&format!("response.{}", kind.ext()))));
                e.show_gutter = true;
                e.buffer.read_only = true;
                e.title_override = Some(format!("{} (response)", self.title));
                e
            })
        });
        self.saved = Some(s);
        cx.notify();
    }

    pub fn is_running(&self) -> bool {
        self.saved.is_none()
    }

    /// The body as shown (smokes, Copy).
    pub fn body_text(&self, cx: &gpui::App) -> Option<String> {
        self.body.as_ref().map(|e| e.read(cx).text_string())
    }

    /// "200 OK · 85 ms · 1.2 KB", or the error.
    #[cfg(feature = "smoke")]
    pub fn summary(&self) -> String {
        match &self.saved {
            None => "Sending…".into(),
            Some(s) => match (&s.error, s.status) {
                (Some(e), _) => e.clone(),
                (None, Some(st)) => format!("{st} {} · {} · {}", s.reason, body::took(s.elapsed_ms), body::size(s.size)),
                (None, None) => String::new(),
            },
        }
    }

    fn tab(&self, pane: Pane, label: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.pane == pane;
        div()
            .id(label)
            .h(ui_px(22.))
            .px(px(8.))
            .flex()
            .items_center()
            .rounded(px(4.))
            .cursor_pointer()
            .text_size(ui_px(12.))
            .text_color(if on { Theme::text() } else { Theme::text_muted() })
            .when(on, |d| d.bg(Theme::selection_row()))
            .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.pane = pane;
                cx.notify();
            }))
    }

    fn headers(&self) -> gpui::AnyElement {
        let Some(s) = &self.saved else { return div().into_any_element() };
        let row = |k: &str, v: &str| {
            div()
                .flex()
                .gap(px(6.))
                .child(div().flex_none().text_color(Theme::syntax(brisk_syntax::Highlight::Property)).child(format!("{k}:")))
                .child(div().min_w_0().child(v.to_string()))
        };
        let section = |t: String| div().pt(px(8.)).pb(px(2.)).text_color(Theme::text_dim()).child(t);
        let mut col = div().id("http-headers").size_full().overflow_y_scroll().px(px(12.)).py(px(4.)).font_family(mono_font()).text_size(ui_px(12.5)).child(
            section(match s.status {
                Some(st) => format!("Response: HTTP {st} {}", s.reason),
                None => "Response: none".into(),
            }),
        );
        for (k, v) in &s.headers {
            col = col.child(row(k, v));
        }
        col = col.child(section(format!("Request: {}", self.request_line)));
        for (k, v) in &s.request_headers {
            col = col.child(row(k, v));
        }
        col.into_any_element()
    }
}

impl Render for HttpResponseView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.saved.as_ref().and_then(|s| s.status);
        let failed = self.saved.as_ref().is_some_and(|s| s.error.is_some());
        let (chip, color): (SharedString, gpui::Hsla) = match &self.saved {
            None => (format!("Sending… {:.1} s", self.started.elapsed().as_secs_f32()).into(), Theme::text_muted()),
            Some(s) if s.error.is_some() => ("Failed".into(), Theme::error()),
            Some(s) => (format!("{} {}", s.status.unwrap_or(0), s.reason).into(), status_color(status)),
        };
        let detail = match &self.saved {
            Some(s) if s.error.is_none() => format!("{} · {}", body::took(s.elapsed_ms), body::size(s.size)),
            _ => String::new(),
        };
        let running = self.is_running();
        let (file, line) = (self.file.clone(), self.saved.as_ref().map_or(0, |s| s.line));
        let id = self.id;
        let header = div()
            .flex_none()
            .h(ui_px(30.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(Theme::divider())
            .child(div().flex_none().text_size(ui_px(12.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(color).child(chip))
            .when(!detail.is_empty(), |d| d.child(div().flex_none().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(detail)))
            .child(div().flex_1().min_w_0().overflow_hidden().one_line().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(self.request_line.clone()))
            .when(!failed && !running, |d| d.child(self.tab(Pane::Body, "Body", cx)).child(self.tab(Pane::Headers, "Headers", cx)))
            .when(!running && !failed, |d| {
                d.child(
                    crate::ui_kit::header_action("http-copy")
                        .tooltip(|_, cx| cx.new(|_| crate::workspace::Tip("Copy the response body".into())).into())
                        .child(crate::icons::ui_icon("copy", 13., Theme::text_muted()))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(t) = this.body_text(cx) {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(t));
                                cx.emit(ResponseEvent::Status("Copied the response body".into()));
                            }
                        })),
                )
            })
            .child(if running {
                crate::ui_kit::header_action("http-cancel")
                    .tooltip(|_, cx| cx.new(|_| crate::workspace::Tip("Cancel the request".into())).into())
                    .child(crate::icons::ui_icon("stop-solid", 12., Theme::error()))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(ResponseEvent::Cancel(id))))
            } else {
                crate::ui_kit::header_action("http-rerun")
                    .tooltip(|_, cx| cx.new(|_| crate::workspace::Tip("Send the request again".into())).into())
                    .child(crate::icons::ui_icon("rotate-cw", 13., Theme::file_added()))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(ResponseEvent::Rerun(file.clone(), line))))
            });
        let content = match (&self.saved, &self.body, self.pane) {
            (None, _, _) => crate::ui_kit::empty_state("loader-circle", format!("Sending {}", self.request_line)).into_any_element(),
            (Some(s), _, _) if s.error.is_some() => div()
                .p(px(14.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .text_size(ui_px(13.))
                .child(div().text_color(Theme::error()).child(s.error.clone().unwrap_or_default()))
                .child(div().text_color(Theme::text_muted()).child(self.request_line.clone()))
                .into_any_element(),
            (Some(_), _, Pane::Headers) => self.headers(),
            (Some(_), Some(b), Pane::Body) => b.clone().into_any_element(),
            (Some(_), None, Pane::Body) => div().into_any_element(),
        };
        div().size_full().flex().flex_col().font_family(crate::theme::ui_font()).child(header).child(div().flex_1().min_h_0().child(content))
    }
}
