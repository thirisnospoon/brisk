//! BRISK_SMOKE_VISION=1 on a copy of examples/demo_project: the "N usages" lines above the
//! definitions of app/models.py, their counts, the rows they take, a click on one (Find
//! Usages), a count that goes up after another file is saved with a new usage, a fold that
//! hides labels, and the setting turned off. Exits with 1 on a failure. `=hold` stays open
//! with the labels on screen (for ui-shot).

use crate::workspace::Workspace;
use gpui::{Context, Window};
use std::time::Duration;

/// (line the label is above, 0-based; label) in app/models.py.
const EXPECTED: &[(usize, &str)] =
    &[(4, "10 usages"), (14, "2 usages"), (20, "1 usage"), (25, "4 usages"), (29, "2 usages"), (33, "1 usage"), (36, "2 usages"), (40, "no usages")];

fn has(got: &[(usize, String)], want: &[(usize, &str)]) -> bool {
    want.iter().all(|w| got.iter().any(|(l, s)| (*l, s.as_str()) == *w))
}

impl Workspace {
    pub(in crate::workspace) fn vision_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("BRISK_SMOKE_VISION").as_deref() == Ok("hold");
        let models = self.root.join("app").join("models.py");
        let main = self.root.join("app").join("main.py");
        self.open_file(&models, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let mut failed = false;
            let mut check = |ok: bool, what: String| {
                eprintln!("smoke-vision: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let Ok(Some(ed)) = this.update(cx, |t, _| t.active_editor().cloned()) else {
                eprintln!("smoke-vision: FAIL no editor");
                std::process::exit(1);
            };
            // Counts are asked for the definitions on screen only: put the caret on `at` (the
            // view follows it), then wait until every wanted label is there.
            let labels = async |cx: &mut gpui::AsyncWindowContext, at: usize, want: &[(usize, &str)]| {
                let _ = ed.update(cx, |e, cx| {
                    e.go_to_line(at, cx);
                    cx.notify();
                });
                let mut got = Vec::new();
                for _ in 0..100 {
                    pause(100).await;
                    got = ed.read_with(cx, |e, _| e.vision_labels()).unwrap_or_default();
                    if has(&got, want) {
                        break;
                    }
                }
                got
            };
            let got = labels(cx, 0, &EXPECTED[..5]).await;
            check(has(&got, &EXPECTED[..5]) && got.len() == EXPECTED.len(), format!("labels at the top {got:?}"));
            let got = labels(cx, 42, EXPECTED).await;
            check(has(&got, EXPECTED), format!("labels at the end {got:?}"));
            // Rows: one per label above its line; the label's row maps to the line under it.
            let _ = ed.update(cx, |e, cx| e.go_to_line(0, cx));
            pause(200).await;
            let (rows_on, rows, caret) =
                ed.read_with(cx, |e, _| (e.display_rows(), (e.row_of(3), e.row_of(4), e.row_of(5)), e.caret_line_col())).unwrap_or_default();
            let label_row = ed.read_with(cx, |e, _| e.line_of_row(rows.1 - 1)).unwrap_or_default();
            check(
                rows.1 == rows.0 + 2 && rows.2 == rows.1 + 1 && label_row == 4,
                format!("rows of lines 3, 4, 5: {rows:?}; the label's row belongs to line {label_row}"),
            );
            check(caret == (0, 0), format!("caret {caret:?}"));
            if hold {
                let _ = ed.update(cx, |e, cx| e.go_to_line(28, cx));
                eprintln!("smoke-vision: holding");
                return;
            }
            // A click on the label of `save`: the caret on its name, then Find Usages.
            let _ = labels(cx, 29, &EXPECTED[4..5]).await;
            pause(200).await;
            let clicked = ed.update(cx, |e, cx| e.click_vision_for_smoke(29, cx)).unwrap_or(false);
            pause(800).await;
            let caret = ed.read_with(cx, |e, _| e.caret_line_col()).unwrap_or_default();
            let status = this.update(cx, |t, _| t.status.clone()).unwrap_or_default();
            check(clicked && caret == (29, 8), format!("click on 'save' label -> caret {caret:?}, status {status:?}"));
            // Another usage of `save` (and of User) in main.py, saved: the counts follow.
            let _ = this.update_in(cx, |t, window, cx| {
                t.bottom = None;
                t.open_file(&main, window, cx);
                if let Some(m) = t.active_editor().cloned() {
                    m.update(cx, |m, cx| {
                        let text = m.text_string().replace("    return 0\n", "    repo.save(User(id=0, name='x', email='x'))\n    return 0\n");
                        m.replace_all_text(&text, cx);
                    });
                }
                t.dispatch(brisk_keymap::Action::SaveAll, window, cx);
                t.open_file(&models, window, cx);
            });
            let mut want: Vec<(usize, &str)> = EXPECTED.to_vec();
            want[0].1 = "11 usages";
            want[4].1 = "3 usages";
            let got = labels(cx, 0, &want[..1]).await;
            check(has(&got, &want[..1]), format!("after saving a new usage in main.py, at the top -> {got:?}"));
            let got = labels(cx, 29, &want[4..5]).await;
            check(has(&got, &want[4..5]), format!("after saving a new usage in main.py, at save -> {got:?}"));
            // Typing in the file itself: a new attribute use of `find` counts at once.
            let _ = ed.update(cx, |e, cx| {
                let text = e.text_string() + "\n\ndef again(repo):\n    return repo.find(1)\n";
                e.replace_all_text(&text, cx);
            });
            want[5].1 = "2 usages";
            want.push((44, "no usages"));
            let got = labels(cx, 46, &want[5..]).await;
            check(has(&got, &want[5..]) && got.len() == 9, format!("after typing a use of find -> {got:?}"));
            // Folding class UserRepository hides the labels of its methods; its own stays.
            let _ = this.update_in(cx, |t, window, cx| {
                if let Some(e) = t.active_editor().cloned() {
                    e.update(cx, |e, cx| e.go_to_line(25, cx));
                }
                t.dispatch(brisk_keymap::Action::CollapseRegion, window, cx);
            });
            pause(300).await;
            let (n, rows) = ed.read_with(cx, |e, _| (e.vision_labels().len(), e.display_rows())).unwrap_or_default();
            check(n == 6, format!("class UserRepository folded -> {n} labels, {rows} rows"));
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(brisk_keymap::Action::ExpandRegion, window, cx));
            pause(300).await;
            let rows_typed = ed.read_with(cx, |e, _| e.display_rows()).unwrap_or_default();
            // Soft-Wrap on (no line is long enough to wrap): the same rows, labels included.
            let soft = |e: &crate::editor::Editor| (e.display_rows(), e.row_of(3), e.row_of(4), e.row_of(5), e.line_of_row(e.row_of(4) - 1));
            let plain = ed.read_with(cx, |e, _| soft(e)).unwrap_or_default();
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(brisk_keymap::Action::ToggleSoftWrap, window, cx));
            pause(300).await;
            let wrapped = ed.read_with(cx, |e, _| soft(e)).unwrap_or_default();
            check(wrapped == plain, format!("soft-wrap on -> (rows, row of 3, 4, 5, line of the label row) {wrapped:?}, without {plain:?}"));
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(brisk_keymap::Action::ToggleSoftWrap, window, cx));
            pause(200).await;
            // The setting off: no labels, nine rows fewer.
            let mut s = brisk_settings::current();
            s.code_vision_usages = false;
            brisk_settings::apply(&s);
            let _ = ed.update(cx, |_, cx| cx.notify());
            pause(300).await;
            let (n, rows) = ed.read_with(cx, |e, _| (e.vision_labels().len(), e.display_rows())).unwrap_or_default();
            check(n == 0 && rows + 9 == rows_typed, format!("setting off -> {n} labels, {rows} rows (with labels {rows_typed}; at the start {rows_on})"));
            eprintln!("smoke-vision: {}", if failed { "FAILED" } else { "passed" });
            let _ = this.update(cx, |_, cx| cx.quit());
            if failed {
                std::process::exit(1);
            }
        })
        .detach();
    }
}
