//! `LITEBRISK_IDE_SMOKE_MDPREVIEW=1` (on an empty scratch folder): the Markdown preview. Writes a
//! `README.md` with every kind of block, opens it and checks: the preview is on (Editor and
//! Preview), the blocks are parsed and painted, a heading anchor scrolls, typing at the end
//! updates the preview, the mode toggle is remembered, and the frames while typing stay
//! short. Prints `smoke-mdpreview:` lines; exits 1 on a failure.

use crate::markdown_view::Mode;
use crate::stall;
use crate::workspace::Workspace;
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use markdown::BlockKind;
use std::time::Duration;

const README: &str = "# Demo project\n\nSome **bold**, *italic*, `code` and ~~gone~~ text with a [link](https://example.com) and [a file](notes.md).\n\n## Install\n\n- one\n  - nested\n- [x] done\n- [ ] todo\n\n1. first\n2. second\n\n> A quote\n> over two lines\n\n```python\ndef main():\n    return 42\n```\n\n| Name | Value |\n|:-----|------:|\n| a | 1 |\n| b | 2 |\n\n---\n\n![logo](logo.png)\n\n## Usage\n\nSee [Install](#install).\n";

fn wait(cx: &AsyncWindowContext, ms: u64) -> gpui::Task<()> {
    cx.background_executor().timer(Duration::from_millis(ms))
}

fn check(ok: bool, what: &str, got: impl std::fmt::Debug) {
    if ok {
        eprintln!("smoke-mdpreview: ok {what}");
    } else {
        eprintln!("smoke-mdpreview: FAIL {what}: {got:?}");
        std::process::exit(1);
    }
}

/// (mode, blocks parsed, parsed version, editor version, list items, first block painted)
fn state(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext) -> Option<(Mode, usize, u64, u64, usize, bool)> {
    this.update(cx, |t, cx| {
        let ed = t.active_editor().cloned()?;
        let v = t.markdown_view(&ed)?;
        let v = v.read(cx);
        let (items, painted) = v.painted();
        Some((v.mode, v.doc().blocks.len(), v.parsed_version(), ed.read(cx).buffer.version(), items, painted))
    })
    .ok()
    .flatten()
}

impl Workspace {
    pub(in crate::workspace) fn mdpreview_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let readme = root.join("README.md");
        // A long last paragraph, so the preview can scroll a heading to its top. Written as
        // many short lines (one paragraph all the same), as a README is: the cost of one
        // 15,000-character line in the editor is not what this smoke measures.
        let _ = std::fs::write(&readme, format!("{README}{}\n", "Usage notes go on for a while here.\n".repeat(400)));
        let _ = std::fs::write(root.join("notes.md"), "# Notes\n");
        self.open_file(&readme, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let mut s = None;
            for _ in 0..50 {
                wait(cx, 100).await;
                s = state(&this, cx);
                if s.is_some_and(|s| s.1 > 0 && s.5) {
                    break;
                }
            }
            let Some((mode, blocks, ..)) = s else {
                return check(false, "a preview for README.md", "none");
            };
            check(mode == Mode::Split, "Editor and Preview by default", mode);
            check(s.is_some_and(|s| s.5 && s.4 == blocks), "the preview is painted", s);
            let kinds = this
                .update(cx, |t, cx| {
                    let ed = t.active_editor().cloned()?;
                    let v = t.markdown_view(&ed)?;
                    let doc = v.read(cx).doc();
                    Some(
                        doc.blocks
                            .iter()
                            .map(|b| match &b.kind {
                                BlockKind::Heading { .. } => "h",
                                BlockKind::Paragraph(_) => "p",
                                BlockKind::List { .. } => "list",
                                BlockKind::Quote(_) => "quote",
                                BlockKind::Code { .. } => "code",
                                BlockKind::Table { .. } => "table",
                                BlockKind::Rule => "rule",
                            })
                            .collect::<Vec<_>>(),
                    )
                })
                .ok()
                .flatten()
                .unwrap_or_default();
            check(kinds == ["h", "p", "h", "list", "list", "quote", "code", "table", "rule", "p", "h", "p"], "every kind of block", &kinds);
            // The #install anchor scrolls the preview to the heading.
            let jumped = this
                .update(cx, |t, cx| {
                    let ed = t.active_editor().cloned()?;
                    let v = t.markdown_view(&ed)?;
                    Some(v.update(cx, |v, cx| {
                        let ok = v.scroll_to_anchor("install");
                        cx.notify();
                        ok
                    }))
                })
                .ok()
                .flatten();
            wait(cx, 200).await;
            let top = this.update(cx, |t, cx| t.active_editor().cloned().and_then(|e| t.markdown_view(&e)).map(|v| v.read(cx).top_block())).ok().flatten();
            check(jumped == Some(true) && top == Some(2), "#install scrolls to its heading", (jumped, top));

            // Typing at the end: a paragraph appears once typing pauses.
            stall::take_frames();
            stall::take_spans();
            stall::reset();
            for c in "\nTyped here.".chars() {
                let _ = this.update(cx, |t, cx| {
                    if let Some(ed) = t.active_editor().cloned() {
                        ed.update(cx, |e, cx| {
                            let end = e.buffer.len_chars();
                            e.buffer.set_caret(end, false);
                            if c == '\n' {
                                e.buffer.newline();
                            } else {
                                e.buffer.type_char(c);
                            }
                            cx.notify();
                        });
                    }
                });
                wait(cx, 30).await;
            }
            let mut after = None;
            for _ in 0..40 {
                wait(cx, 100).await;
                after = state(&this, cx);
                if after.is_some_and(|s| s.2 == s.3) {
                    break;
                }
            }
            check(after.is_some_and(|s| s.2 == s.3 && s.1 == blocks + 1), "typing updates the preview", after);
            let last = this
                .update(cx, |t, cx| {
                    let ed = t.active_editor().cloned()?;
                    let v = t.markdown_view(&ed)?;
                    let doc = v.read(cx).doc();
                    match &doc.blocks.last()?.kind {
                        BlockKind::Paragraph(p) => {
                            Some(p.iter().filter_map(|x| if let markdown::Piece::Text(r) = x { Some(r.text.clone()) } else { None }).collect::<String>())
                        }
                        _ => None,
                    }
                })
                .ok()
                .flatten();
            check(last.as_deref() == Some("See Install.Typed here.") || last.as_deref() == Some("Typed here."), "the typed text is in the preview", &last);
            let parse_ms = this.update(cx, |t, cx| t.active_editor().cloned().and_then(|e| t.markdown_view(&e)).map(|v| v.read(cx).parse_ms)).ok().flatten();
            let mut frames = stall::take_frames();
            frames.sort_by(|a, b| a.total_cmp(b));
            let p95 = frames.get(((frames.len() as f32 * 0.95) as usize).min(frames.len().saturating_sub(1))).copied().unwrap_or(0.);
            let max = frames.last().copied().unwrap_or(0.);
            eprintln!(
                "smoke-mdpreview: {} frames while typing, p95 {p95:.1} ms, max {max:.1} ms, parse {parse_ms:?} ms, worst stall {} ms",
                frames.len(),
                stall::worst().0
            );
            for (ms, parts) in stall::take_slow().into_iter().take(3) {
                eprintln!("smoke-mdpreview: slow frame {ms:.1} ms: {parts}");
            }
            let preview_max = stall::take_spans().iter().filter(|s| s.0.starts_with("markdown")).map(|s| s.3).fold(0f32, f32::max);
            eprintln!("smoke-mdpreview: the preview's longest step in a frame {preview_max:.2} ms");
            check(preview_max < 5.0, "the preview takes under 5 ms of a frame", preview_max);
            check(!frames.is_empty() && p95 < 60.0, "frames while typing stay short (p95 < 60 ms)", p95);

            // The mode toggle: Preview is kept in .litebrisk-ide/markdown-preview.json.
            let _ = this.update_in(cx, |t, window, cx| {
                if let Some(v) = t.active_editor().cloned().and_then(|e| t.markdown_view(&e)) {
                    v.update(cx, |v, cx| v.set_mode(Mode::Preview, window, cx));
                }
            });
            wait(cx, 200).await;
            let saved = std::fs::read_to_string(root.join(".litebrisk-ide").join("markdown-preview.json")).unwrap_or_default();
            check(saved.contains("\"README.md\": \"preview\""), "the mode is remembered", &saved);

            // One 15,000-character line, soft-wrapped (the default for *.md) and spell-checked:
            // typing at its end must not repaint the whole line once per wrapped row.
            let long = root.join("long.md");
            let _ = std::fs::write(
                &long,
                format!(
                    "# Long

{}
",
                    "Usage notes go on for a while here. ".repeat(400)
                ),
            );
            let _ = this.update_in(cx, |t, window, cx| t.open_file(&long, window, cx));
            wait(cx, 1500).await;
            let _ = this.update_in(cx, |t, window, cx| {
                if let Some(v) = t.active_editor().cloned().and_then(|e| t.markdown_view(&e)) {
                    v.update(cx, |v, cx| v.set_mode(Mode::Split, window, cx));
                }
            });
            wait(cx, 800).await;
            let wrapped = this.update(cx, |t, cx| t.active_editor().map(|e| e.read(cx).soft_wrap())).ok().flatten();
            check(wrapped == Some(true), "long.md is soft-wrapped", wrapped);
            stall::take_frames();
            stall::take_spans();
            stall::reset();
            for c in " More words typed at the end.".chars() {
                let _ = this.update(cx, |t, cx| {
                    if let Some(ed) = t.active_editor().cloned() {
                        ed.update(cx, |e, cx| {
                            let end = e.buffer.len_chars().saturating_sub(1);
                            e.buffer.set_caret(end, false);
                            e.buffer.type_char(c);
                            cx.notify();
                        });
                    }
                });
                wait(cx, 30).await;
            }
            wait(cx, 600).await;
            let mut frames = stall::take_frames();
            frames.sort_by(|a, b| a.total_cmp(b));
            let p95 = frames.get(((frames.len() as f32 * 0.95) as usize).min(frames.len().saturating_sub(1))).copied().unwrap_or(0.);
            eprintln!("smoke-mdpreview: long line: {} frames while typing, p95 {p95:.1} ms, max {:.1} ms", frames.len(), frames.last().copied().unwrap_or(0.));
            for (ms, parts) in stall::take_slow().into_iter().take(3) {
                eprintln!("smoke-mdpreview: long line: slow frame {ms:.1} ms: {parts}");
            }
            check(!frames.is_empty() && p95 < 60.0, "typing at the end of a 15,000-character line stays smooth (p95 < 60 ms)", p95);
            eprintln!("smoke-mdpreview: OK");
            let _ = this.update(cx, |_, cx| cx.quit());
        })
        .detach();
    }
}
