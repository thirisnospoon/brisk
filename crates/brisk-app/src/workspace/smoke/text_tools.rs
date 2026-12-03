//! `BRISK_SMOKE_TEXTTOOLS=1` on an empty folder: the Notepad++-style text tools on a
//! 1,000,000-line file. Runs every Edit › Lines operation through its action (as the menu and
//! Find Action do), times it from the request to the edit, and checks that one Undo restores
//! the text. Then Replace All with a million matches (time and one-step undo), the regex case
//! escapes (`\U$1\E`, `\u${name}`), the inline preview, Extended mode (`\t`) and a Replace
//! Set. Prints `smoke-texttools:` lines; exits 1 when a check fails or a Lines operation takes
//! over 600 ms or Replace All over 1 s (`=report` only prints).

use crate::editor::Editor;
use crate::workspace::Workspace;
use brisk_keymap::Action;
use gpui::{AsyncWindowContext, Context, Entity, WeakEntity, Window};
use std::time::{Duration, Instant};

const LINES: usize = 1_000_000;
// From the request to the edit on the screen's thread, a million lines; most of it is
// copying the text in and out, so a busy machine adds a lot.
const LINE_OP_MS: f32 = 600.0;
const REPLACE_ALL_MS: f32 = 1000.0;

fn big_text() -> String {
    let words = ["alpha", "Beta", "gamma", "Delta", "epsilon", "zeta"];
    let mut s = String::with_capacity(LINES * 24);
    let mut x: u64 = 0x9e3779b97f4a7c15;
    for i in 0..LINES {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        match i % 50 {
            0 => s.push('\n'),
            1 => s.push_str("item duplicate line\n"),
            // About 20 bytes a line: the file stays under the 20 MB limit for text.
            _ => s.push_str(&format!("{} it {} {}{}\n", x % 100, words[(x % 6) as usize], i, if i % 3 == 0 { "  " } else { "" })),
        }
    }
    s
}

/// A cheap fingerprint of the text: length and a few lines.
fn print_of(e: &Editor) -> (usize, usize, String, String) {
    let b = &e.buffer;
    let n = b.len_lines();
    (b.len_chars(), n, b.line(1), b.line(n / 2))
}

impl Workspace {
    pub(in crate::workspace) fn text_tools_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let report_only = std::env::var("BRISK_SMOKE_TEXTTOOLS").as_deref() == Ok("report");
        let big = self.root.join("lines_1m.txt");
        let small = self.root.join("small.txt");
        let t0 = Instant::now();
        let _ = std::fs::write(&big, big_text());
        let _ = std::fs::write(&small, "hello world\nfoo bar\ncats and dogs\na\tb\n");
        eprintln!("smoke-texttools: wrote {LINES} lines in {:.0?}", t0.elapsed());
        self.open_file(&big, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let mut failed = Vec::<String>::new();
            let mut check = |ok: bool, what: String| {
                eprintln!("smoke-texttools: {} {what}", if ok { "ok" } else { "FAIL" });
                if !ok {
                    failed.push(what);
                }
            };
            let Some(ed) = wait_lines(&this, cx, LINES).await else {
                eprintln!("smoke-texttools: FAIL the file did not load");
                std::process::exit(1);
            };
            let original = ed.read_with(cx, |e, _| print_of(e)).unwrap_or_default();
            let ops = [
                Action::SortLinesAscending,
                Action::SortLinesDescending,
                Action::SortLinesIgnoreCase,
                Action::SortLinesNumeric,
                Action::SortLinesByLength,
                Action::RemoveDuplicateLines,
                Action::RemoveDuplicateLinesSorted,
                Action::RemoveEmptyLines,
                Action::TrimTrailingWhitespace,
                Action::ReverseLines,
                Action::ShuffleLines,
            ];
            // Keep / Delete Matching use the last Find query.
            let _ = this.update_in(cx, |t, window, cx| {
                if let Some(e) = t.active_editor().cloned() {
                    e.update(cx, |e, cx| {
                        e.smoke_set_find("alpha", None, false, false, window, cx);
                        e.close_find(window, cx);
                    });
                }
            });
            for a in ops.into_iter().chain([Action::KeepMatchingLines, Action::DeleteMatchingLines]) {
                crate::stall::reset();
                let _ = this.update_in(cx, |t, window, cx| {
                    t.focus_editor(window, cx);
                    t.dispatch(a, window, cx);
                });
                let started = Instant::now();
                let mut ms = None;
                while started.elapsed() < Duration::from_secs(20) {
                    bg.timer(Duration::from_millis(10)).await;
                    let (last, busy) = ed.read_with(cx, |e, _| e.lines_state()).unwrap_or((None, true));
                    if !busy && last.is_some() {
                        ms = last.map(|l| l.1);
                        break;
                    }
                }
                let after = ed.read_with(cx, |e, _| print_of(e)).unwrap_or_default();
                let (stall, during) = crate::stall::worst();
                let ms = ms.unwrap_or(f32::NAN);
                eprintln!("smoke-texttools: {:<34} {ms:>6.0} ms, {} -> {} lines, worst UI stall {stall} ms {during}", a.info().title, original.1, after.1);
                check(ms <= LINE_OP_MS || report_only, format!("{} under {LINE_OP_MS} ms ({ms:.0} ms)", a.info().title));
                check(after != original, format!("{} changed the text", a.info().title));
                let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::Undo, window, cx));
                bg.timer(Duration::from_millis(50)).await;
                let undone = ed.read_with(cx, |e, _| print_of(e)).unwrap_or_default();
                check(undone == original, format!("{}: one Undo restores the text", a.info().title));
                ed.update(cx, |e, _| e.reset_lines_for_smoke()).ok();
            }

            // A selection: only its lines are sorted.
            let _ = ed.update(cx, |e, _| {
                let (a, b) = (e.buffer.line_start(2), e.buffer.line_start(6));
                e.buffer.selections = vec![brisk_text::Selection { anchor: a, head: b, goal_col: None }];
            });
            let before: Vec<String> = ed.read_with(cx, |e, _| (0..8).map(|l| e.buffer.line(l)).collect()).unwrap_or_default();
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::SortLinesAscending, window, cx));
            wait_idle(&ed, cx).await;
            let after: Vec<String> = ed.read_with(cx, |e, _| (0..8).map(|l| e.buffer.line(l)).collect()).unwrap_or_default();
            let mut want = before.clone();
            want[2..6].sort();
            check(after == want, format!("sorting a selection sorts its lines only: {:?}", &after[1..7]));
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::Undo, window, cx));

            // Replace All with a million matches (no selection left, so not In Selection).
            let _ = ed.update(cx, |e, _| e.buffer.selections = vec![brisk_text::Selection { anchor: 0, head: 0, goal_col: None }]);
            let _ = this.update_in(cx, |t, window, cx| {
                if let Some(e) = t.active_editor().cloned() {
                    e.update(cx, |e, cx| e.smoke_set_find("it", Some("entry"), false, false, window, cx));
                }
            });
            let (n, ms) = ed
                .update(cx, |e, cx| {
                    let t = Instant::now();
                    let n = e.replace_all(cx);
                    (n, t.elapsed().as_secs_f32() * 1000.0)
                })
                .unwrap_or((0, f32::NAN));
            eprintln!("smoke-texttools: Replace All: {n} replacements in {ms:.0} ms");
            check(n >= LINES * 9 / 10, format!("Replace All replaced {n}"));
            check(ms <= REPLACE_ALL_MS || report_only, format!("Replace All under {REPLACE_ALL_MS} ms ({ms:.0} ms)"));
            let _ = ed.update(cx, |e, _| e.buffer.undo());
            bg.timer(Duration::from_millis(50)).await;
            let undone = ed.read_with(cx, |e, _| print_of(e)).unwrap_or_default();
            check(undone == original, "Replace All: one Undo restores the text".into());

            // Case escapes, named groups, the inline preview, Extended mode and a Replace Set.
            let _ = this.update_in(cx, |t, window, cx| {
                t.open_file(&t.root.join("small.txt"), window, cx);
            });
            let Some(sm) = wait_lines(&this, cx, 5).await else {
                eprintln!("smoke-texttools: FAIL small.txt did not open");
                std::process::exit(1);
            };
            let line = |cx: &mut AsyncWindowContext, l: usize| sm.read_with(cx, |e, _| e.buffer.line(l)).unwrap_or_default();
            let _ = this.update_in(cx, |_, window, cx| {
                sm.update(cx, |e, cx| e.smoke_set_find(r"(hello|foo) (?<second>\w+)", Some(r"\U$1\E \u${second}!"), true, false, window, cx));
            });
            let previews = sm.update(cx, |e, cx| e.smoke_previews(0, cx)).unwrap_or_default();
            check(previews == ["→ HELLO World!"], format!("inline preview {previews:?}"));
            let n = sm.update(cx, |e, cx| e.replace_all(cx)).unwrap_or(0);
            let (l0, l1) = (line(cx, 0), line(cx, 1));
            check(n == 2 && l0 == "HELLO World!" && l1 == "FOO Bar!", format!("case escapes: {l0:?} {l1:?}"));
            let _ = this.update_in(cx, |_, window, cx| {
                sm.update(cx, |e, cx| e.smoke_set_find(r"a\tb", Some(r"a\nb"), false, true, window, cx));
            });
            let n = sm.update(cx, |e, cx| e.replace_all(cx)).unwrap_or(0);
            let (l3, l4) = (line(cx, 3), line(cx, 4));
            check(n == 1 && l3 == "a" && l4 == "b", format!("Extended \\t -> \\n: {l3:?} {l4:?}"));
            let set = crate::editor::replace_sets::ReplaceSet {
                name: "smoke".into(),
                steps: vec![
                    crate::editor::replace_sets::Step {
                        find: "cats".into(),
                        replace: "birds".into(),
                        regex: false,
                        case_sensitive: true,
                        whole_words: false,
                        extended: false,
                    },
                    crate::editor::replace_sets::Step {
                        find: r"(\w+)s\b".into(),
                        replace: r"\U$1".into(),
                        regex: true,
                        case_sensitive: true,
                        whole_words: false,
                        extended: false,
                    },
                ],
            };
            let v = sm.read_with(cx, |e, _| e.buffer.version()).unwrap_or(0);
            let _ = sm.update(cx, |e, cx| e.run_replace_set(set, cx));
            for _ in 0..100 {
                bg.timer(Duration::from_millis(20)).await;
                if sm.read_with(cx, |e, _| e.buffer.version()).unwrap_or(v) != v {
                    break;
                }
            }
            let l2 = line(cx, 2);
            check(l2 == "BIRD and DOG", format!("replace set: {l2:?}"));
            let _ = sm.update(cx, |e, _| e.buffer.undo());
            check(line(cx, 2) == "cats and dogs", "replace set: one Undo".into());

            eprintln!("smoke-texttools: {}", if failed.is_empty() { "OK".to_string() } else { format!("FAIL {failed:?}") });
            std::process::exit(if failed.is_empty() || report_only { 0 } else { 1 });
        })
        .detach();
    }
}

async fn wait_lines(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, at_least: usize) -> Option<Entity<Editor>> {
    let bg = cx.background_executor().clone();
    for _ in 0..600 {
        bg.timer(Duration::from_millis(50)).await;
        let ed = this.update(cx, |t, _| t.active_editor().cloned()).ok().flatten();
        if let Some(ed) = ed {
            if ed.read_with(cx, |e, _| e.buffer.len_lines()).unwrap_or(0) >= at_least {
                return Some(ed);
            }
        }
    }
    None
}

async fn wait_idle(ed: &Entity<Editor>, cx: &mut AsyncWindowContext) {
    let bg = cx.background_executor().clone();
    for _ in 0..1000 {
        bg.timer(Duration::from_millis(10)).await;
        if ed.read_with(cx, |e, _| !e.lines_state().1).unwrap_or(true) {
            return;
        }
    }
}
