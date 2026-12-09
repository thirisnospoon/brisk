//! `LITEBRISK_IDE_SMOKE_CSS=1` on a small frontend project: classes, ids and variables between
//! markup and stylesheets, and Tailwind (workspace/css_ui.rs). Steps are read from
//! `LITEBRISK_IDE_SMOKE_CSS_STEPS`, separated by `;`:
//!
//! - `goto FILE TEXT`: caret on the first TEXT in FILE (relative), Ctrl+B; prints where it lands;
//! - `usages FILE TEXT`: caret there, Alt+F7; prints the status;
//! - `type FILE AFTER TEXT`: caret after the first AFTER, types TEXT; prints the list and the
//!   selected item's documentation;
//! - `doc FILE TEXT`: caret there, Ctrl+Q; prints the popup.
//!
//! With `LITEBRISK_IDE_SMOKE_CSS_HOLD` the last step's popup stays open for a screenshot.

use crate::workspace::Workspace;
use gpui::{Context, Window};
use std::time::Duration;

impl Workspace {
    pub(in crate::workspace) fn css_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let steps = std::env::var("LITEBRISK_IDE_SMOKE_CSS_STEPS").unwrap_or_default();
        let hold = std::env::var_os("LITEBRISK_IDE_SMOKE_CSS_HOLD").is_some();
        let root = self.root.clone();
        let bg = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            pause(1500).await;
            let steps: Vec<String> = steps.split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            for (n, step) in steps.iter().enumerate() {
                let mut parts = step.splitn(3, ' ');
                let (verb, file, rest) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                let path = root.join(file);
                // `type` takes AFTER and TEXT separated by `|`.
                let (find, typed) = match verb {
                    "type" => rest.split_once('|').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or_default(),
                    _ => (rest.to_string(), String::new()),
                };
                let placed = this
                    .update_in(cx, |this, window, cx| {
                        this.open_file(&path, window, cx);
                        let ed = this.active_editor().cloned()?;
                        let text = ed.read(cx).text_string();
                        let byte = text.find(&find)?;
                        let byte = if verb == "type" { byte + find.len() } else { byte + 1 };
                        let pos = ed.read(cx).buffer.rope().byte_to_char(byte);
                        ed.update(cx, |e, cx| e.select_for_smoke(pos, pos, window, cx));
                        match verb {
                            "goto" => {
                                this.css_goto(&ed, None, window, cx);
                            }
                            "usages" => {
                                this.css_find_usages(&ed, None, window, cx);
                            }
                            "doc" => {
                                this.css_doc(&ed, None, cx);
                            }
                            "type" => ed.update(cx, |e, cx| e.type_for_smoke(&typed, cx)),
                            _ => {}
                        }
                        Some(())
                    })
                    .ok()
                    .flatten();
                if placed.is_none() {
                    eprintln!("smoke-css: {step}: cannot find {find:?} in {file}");
                    continue;
                }
                pause(1200).await;
                let _ = this.update(cx, |this, cx| {
                    let ed = this.active_editor().cloned();
                    match verb {
                        "goto" => {
                            let at = ed.map(|e| {
                                let e = e.read(cx);
                                let (l, c) = e.caret_line_col();
                                let p = e
                                    .path
                                    .as_deref()
                                    .and_then(|p| p.strip_prefix(&root).ok())
                                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                                    .unwrap_or_default();
                                format!("{p}:{}:{}", l + 1, c + 1)
                            });
                            eprintln!("smoke-css: {step} -> {at:?} status {:?}", this.status);
                        }
                        "usages" => eprintln!("smoke-css: {step} -> status {:?}", this.status),
                        "type" | "doc" => {
                            let (quick, preview) = ed.as_ref().map(|e| e.read(cx).doc_shown_text()).unwrap_or_default();
                            let list = ed.as_ref().map(|e| e.read(cx).insight_summary()).unwrap_or_default();
                            eprintln!("smoke-css: {step} -> {list}");
                            eprintln!("smoke-css:   doc {quick:?} preview {preview:?}");
                        }
                        _ => {}
                    }
                });
                if !(hold && n + 1 == steps.len()) {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(e) = this.active_editor().cloned() {
                            e.update(cx, |e, _| {
                                e.close_insight();
                            });
                        }
                    });
                }
            }
            if !hold {
                let _ = this.update(cx, |_, cx| cx.quit());
            }
        })
        .detach();
    }
}
