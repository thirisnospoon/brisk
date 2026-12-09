//! A picture in an editor tab (PNG, JPEG, GIF, WebP, BMP, ICO, TIFF): fitted to the tab,
//! never enlarged; a click shows it at 100% (scrolling when it is bigger) and back. A line
//! under it gives the size in pixels, the format and the file size. Decoding is gpui's own.

use crate::theme::{ui_px, Theme};
use gpui::prelude::*;
use gpui::{div, img, px, App, Context, FocusHandle, Focusable, ObjectFit, Window};
use std::path::PathBuf;

pub struct ImageView {
    pub path: PathBuf,
    pub title: String,
    focus: FocusHandle,
    /// Width and height in pixels, once read (off the UI thread).
    dims: Option<(u32, u32)>,
    bytes: u64,
    /// 100% instead of fitted.
    actual: bool,
}

impl ImageView {
    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let title = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let p = path.clone();
        let read = cx.background_executor().spawn(async move { crate::file_open::image_size(&p) });
        cx.spawn(async move |this, cx| {
            let dims = read.await;
            let _ = this.update(cx, |v, cx| {
                v.dims = dims;
                cx.notify();
            });
        })
        .detach();
        Self { path, title, focus: cx.focus_handle(), dims: None, bytes, actual: false }
    }

    /// "1920 × 1080 · PNG · 245 KB".
    pub fn info(&self) -> String {
        let ext = self.path.extension().map(|e| e.to_string_lossy().to_uppercase()).unwrap_or_default();
        let ext = if ext == "JPG" { "JPEG".to_string() } else { ext };
        let size = crate::file_open::size_label(self.bytes);
        match self.dims {
            Some((w, h)) => format!("{w} × {h} · {ext} · {size}"),
            None => format!("{ext} · {size}"),
        }
    }

    #[cfg_attr(not(feature = "smoke"), allow(dead_code))]
    pub fn dims(&self) -> Option<(u32, u32)> {
        self.dims
    }
}

impl Focusable for ImageView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ImageView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let picture = match (self.actual, self.dims) {
            (true, Some((w, h))) => div()
                .id("image-scroll")
                .flex_1()
                .min_h_0()
                .overflow_scroll()
                .child(div().p(px(12.)).child(img(self.path.clone()).w(px(w as f32)).h(px(h as f32)).flex_none()))
                .into_any_element(),
            _ => div()
                .flex_1()
                .min_h_0()
                .p(px(12.))
                .child(img(self.path.clone()).size_full().object_fit(ObjectFit::ScaleDown).with_fallback(|| {
                    div().size_full().flex().items_center().justify_center().text_color(Theme::text_muted()).child("Cannot show this image").into_any_element()
                }))
                .into_any_element(),
        };
        let mode = if self.actual { "100% · click to fit" } else { "Fitted · click for 100%" };
        div()
            .id("image-view")
            .key_context("ImageView")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(Theme::editor_bg())
            .cursor_pointer()
            .on_click(cx.listener(|v, _, _, cx| {
                v.actual = !v.actual;
                cx.notify();
            }))
            .child(picture)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .justify_between()
                    .px(px(12.))
                    .py(px(4.))
                    .border_t_1()
                    .border_color(Theme::divider())
                    .text_size(ui_px(12.))
                    .text_color(Theme::text_muted())
                    .child(self.info())
                    .child(mode),
            )
    }
}
