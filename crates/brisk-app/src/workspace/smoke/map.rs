//! BRISK_SMOKE_MAP=1 on an empty folder: the scrollbar's map mode. Turns the map on (not
//! saved), opens a 3,000-line Python file and checks the map's width, its colours (a comment
//! line in the comment colour, a string line in the string colour), that an edit inside a line
//! re-lexes that line only, that opening a `"""` re-lexes the lines after it and closing it
//! puts them back, a press and a drag on the map scrolling the view, and the hover preview.
//! Then a 1,000,000-line file: how long the map takes to build (in the background), to update
//! after a key, and to paint. Fails when a paint takes 1 ms or more or an update after a key
//! takes 2 ms or more. `=hold` stays on the small file with the preview shown (for ui-shot);
//! `=small` skips the big file.

use crate::workspace::Workspace;
use gpui::{Context, Window};
use std::time::{Duration, Instant};

const BIG_LINES: usize = 1_000_000;

fn sample() -> String {
    let mut s = String::from("\"\"\"A module for the map smoke.\"\"\"\nimport os\n\n\n");
    for i in 0..300 {
        s.push_str(&format!(
            "# Comment number {i}, a long one to fill the line with comment colour.\ndef step_{i}(value):\n    text = \"a fairly long string literal for the colour {i}\"\n    total = value * {i}\n    if total > 10:\n        return total\n    return None\n\n\n\n"
        ));
    }
    s
}

fn big() -> String {
    let mut s = String::with_capacity(BIG_LINES * 32);
    let mut i = 0;
    while i < BIG_LINES {
        s.push_str("def f(x):  # note\n    return x * 2\n\n");
        i += 3;
    }
    s
}

fn close(a: [u8; 3], b: gpui::Hsla) -> bool {
    let c: gpui::Rgba = b.into();
    let d = |x: u8, y: f32| (x as f32 - y * 255.0).abs();
    d(a[0], c.r) + d(a[1], c.g) + d(a[2], c.b) < 30.0
}

impl Workspace {
    pub(in crate::workspace) fn map_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = std::env::var("BRISK_SMOKE_MAP").unwrap_or_default();
        let mut s = brisk_settings::current();
        s.scrollbar_map = true;
        brisk_settings::apply(&s);
        let file = self.root.join("map.py");
        let _ = std::fs::write(&file, sample());
        self.open_file(&file, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let mut fails = 0;
            let mut ok = |good: bool, what: String| {
                eprintln!("smoke-map: {} {what}", if good { "ok" } else { "FAIL" });
                if !good {
                    fails += 1;
                }
            };
            let Ok(Some(ed)) = this.update(cx, |t, _| t.active_editor().cloned()) else { return };
            for _ in 0..100 {
                bg.timer(Duration::from_millis(50)).await;
                if ed.read_with(cx, |e, _| e.map_ready_for_smoke()).unwrap_or(false) {
                    break;
                }
            }
            let (w, stats, ink_comment, ink_string) =
                ed.read_with(cx, |e, _| (e.bar_w_for_smoke(), e.map_stats_for_smoke(), e.map_ink_for_smoke(4), e.map_ink_for_smoke(6))).unwrap_or_default();
            ok((36.0..=96.0).contains(&w), format!("map width {w} px; stats {stats:?}"));
            let comment = brisk_syntax::Highlight::Comment;
            ok(ink_comment.is_some_and(|i| close(i.2, crate::theme::Theme::syntax(comment))), format!("a comment line in the comment colour: {ink_comment:?}"));
            ok(
                ink_string.is_some_and(|i| i.0 == 4 && close(i.2, crate::theme::Theme::syntax(brisk_syntax::Highlight::String))),
                format!("a string line indented 4, mostly the string colour: {ink_string:?}"),
            );
            // An edit inside a line: one line re-lexed, no bucket rebuild.
            let before = stats;
            let t = ed
                .update(cx, |e, cx| {
                    let p = e.buffer.line_start(7) + 4;
                    e.buffer.set_caret(p, false);
                    e.buffer.type_char('x');
                    e.map_update_for_smoke(cx)
                })
                .unwrap_or_default();
            let after = ed.read_with(cx, |e, _| e.map_stats_for_smoke()).unwrap_or_default();
            ok(
                after.1 - before.1 == 1 && after.2 == before.2 && after.0 == before.0,
                format!("a key re-lexes 1 line, no bucket rebuild ({:?}): {before:?} -> {after:?}", t),
            );
            // Open a docstring: the lines after it turn into a string until the next `"""`.
            let original = ed.read_with(cx, |e, _| e.map_ink_for_smoke(20)).ok().flatten();
            let _ = ed.update(cx, |e, cx| {
                let p = e.buffer.line_start(12);
                e.buffer.set_caret(p, false);
                e.buffer.insert("\"\"\"");
                for _ in 0..10 {
                    e.map_update_for_smoke(cx);
                }
            });
            let opened = ed.read_with(cx, |e, _| e.map_ink_for_smoke(20)).ok().flatten();
            ok(
                opened.is_some_and(|i| close(i.2, crate::theme::Theme::syntax(brisk_syntax::Highlight::String))),
                format!("after an open \"\"\" line 21 is a string: {opened:?}"),
            );
            let _ = ed.update(cx, |e, cx| {
                e.buffer.undo();
                for _ in 0..10 {
                    e.map_update_for_smoke(cx);
                }
            });
            let back = ed.read_with(cx, |e, _| e.map_ink_for_smoke(20)).ok().flatten();
            let texts = ed.read_with(cx, |e, _| (e.buffer.line(12), e.buffer.line(20))).unwrap_or_default();
            ok(back == original, format!("undo puts line 21 back: {back:?} (was {original:?}); lines 13, 21 now {texts:?}"));
            bg.timer(Duration::from_millis(200)).await;
            // Press low on the map, then drag up.
            let (p, q) = ed.read_with(cx, |e, _| (e.map_point_for_smoke(400.0), e.map_point_for_smoke(100.0))).ok().unzip();
            let (p, q) = (p.flatten(), q.flatten());
            if let (Some(p), Some(q)) = (p, q) {
                let y0 = ed.read_with(cx, |e, _| e.scroll_state().1).unwrap_or(0.0);
                let _ = ed.update(cx, |e, _| e.map_press_for_smoke(p, None));
                let y1 = ed.read_with(cx, |e, _| e.scroll_state().1).unwrap_or(0.0);
                let _ = ed.update(cx, |e, _| e.map_press_for_smoke(p, Some(q)));
                let y2 = ed.read_with(cx, |e, _| e.scroll_state().1).unwrap_or(0.0);
                ok(y1 > y0 && y2 < y1, format!("press low on the map scrolls down ({y0:.0} -> {y1:.0}), a drag up scrolls back ({y2:.0})"));
                let line = ed.update(cx, |e, cx| e.map_hover_for_smoke(q, cx)).ok().flatten();
                let shown = ed.read_with(cx, |e, _| e.map_preview_for_smoke()).unwrap_or(false);
                ok(line.is_some() && shown, format!("hover shows the code around line {:?}", line.map(|l| l + 1)));
            } else {
                ok(false, "no map".into());
            }
            let (quads, paint) = ed.read_with(cx, |e, _| e.map_paint_for_smoke()).unwrap_or_default();
            ok(paint < Duration::from_millis(1), format!("small file: {quads} quads painted in {paint:?}"));
            if mode == "hold" {
                eprintln!("smoke-map: holding");
                return;
            }
            if mode != "small" {
                let file = this.update(cx, |t, _| t.root.join("big.py")).unwrap_or_default();
                let _ = std::fs::write(&file, big());
                let t0 = Instant::now();
                let _ = cx.update(|window, cx| this.update(cx, |t, cx| t.open_file(&file, window, cx)));
                let Ok(Some(ed)) = this.update(cx, |t, _| t.active_editor().cloned()) else { return };
                let mut ready = false;
                for _ in 0..600 {
                    bg.timer(Duration::from_millis(50)).await;
                    if ed.read_with(cx, |e, _| e.map_ready_for_smoke()).unwrap_or(false) {
                        ready = true;
                        break;
                    }
                }
                let stats = ed.read_with(cx, |e, _| e.map_stats_for_smoke()).unwrap_or_default();
                ok(ready && stats.4 >= BIG_LINES, format!("1M lines: map ready {:?} after opening; stats {stats:?}", t0.elapsed()));
                // Keys: the update after each, and a paint.
                let mut worst = Duration::ZERO;
                let mut worst_paint = Duration::ZERO;
                for i in 0..20 {
                    let t = ed
                        .update(cx, |e, cx| {
                            let p = e.buffer.line_start(500_000 + i * 3) + 4;
                            e.buffer.set_caret(p, false);
                            e.buffer.type_char('y');
                            e.map_update_for_smoke(cx)
                        })
                        .unwrap_or_default();
                    worst = worst.max(t);
                    let (_, paint) = ed.read_with(cx, |e, _| e.map_paint_for_smoke()).unwrap_or_default();
                    worst_paint = worst_paint.max(paint);
                    bg.timer(Duration::from_millis(20)).await;
                }
                let after = ed.read_with(cx, |e, _| e.map_stats_for_smoke()).unwrap_or_default();
                ok(worst < Duration::from_millis(2), format!("1M lines: update after a key at most {worst:?}; stats {after:?}"));
                ok(worst_paint < Duration::from_millis(1), format!("1M lines: paint at most {worst_paint:?} ({} buckets)", after.3));
                // Enter: the line count changes.
                let t = ed
                    .update(cx, |e, cx| {
                        e.buffer.newline();
                        e.map_update_for_smoke(cx)
                    })
                    .unwrap_or_default();
                ok(t < Duration::from_millis(2), format!("1M lines: update after Enter {t:?}"));
                bg.timer(Duration::from_millis(700)).await;
                let t = ed.update(cx, |e, cx| e.map_update_for_smoke(cx)).unwrap_or_default();
                let stats = ed.read_with(cx, |e, _| e.map_stats_for_smoke()).unwrap_or_default();
                eprintln!("smoke-map: 1M lines: the deferred bucket rebuild took {t:?}; stats {stats:?}");
            }
            eprintln!("smoke-map: done, {fails} failed");
            let _ = this.update(cx, |_, cx| cx.quit());
        })
        .detach();
    }
}
