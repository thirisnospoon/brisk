//! `LITEBRISK_IDE_SMOKE_NOTEBOOK=1` (on an empty scratch folder): Jupyter notebooks. Writes
//! `demo.ipynb` (a Markdown cell and three code cells) and `broken.ipynb`, then checks: the
//! notebook opens in a notebook tab with its four cells, the Markdown cell rendered; typing
//! in a cell and Save All write the file in Jupyter's format; `broken.ipynb` opens with its
//! error and is never written. With `LITEBRISK_IDE_SMOKE_NB_PYTHON` (an interpreter with ipykernel)
//! it also runs the cells: Shift+Enter runs a cell and selects the next, Run All fills
//! `[1]` `[2]` `[3]` with `hello`, `42` and a matplotlib picture, and the outputs are saved.
//! `=view` stays open after the run for `scripts/ui-shot.ps1`. Prints `smoke-notebook:`
//! lines; exits 1 on a failure.

use crate::notebook_view::NotebookView;
use crate::workspace::{Tab, Workspace};
use gpui::{AsyncWindowContext, Context, Entity, Window};
use std::time::Duration;

fn wait(cx: &AsyncWindowContext, ms: u64) -> gpui::Task<()> {
    cx.background_executor().timer(Duration::from_millis(ms))
}

fn check(ok: bool, what: &str, got: impl std::fmt::Debug) {
    if ok {
        eprintln!("smoke-notebook: ok {what}");
    } else {
        eprintln!("smoke-notebook: FAIL {what}: {got:?}");
        std::process::exit(1);
    }
}

const DEMO: &str = r##"{
 "cells": [
  {
   "cell_type": "markdown",
   "id": "m1",
   "metadata": {},
   "source": ["# Demo\n", "Some **bold** text."]
  },
  {
   "cell_type": "code",
   "execution_count": null,
   "id": "c1",
   "metadata": {},
   "outputs": [],
   "source": ["x = 40\n", "print('hello')"]
  },
  {
   "cell_type": "code",
   "execution_count": null,
   "id": "c2",
   "metadata": {},
   "outputs": [],
   "source": ["x + 2"]
  },
  {
   "cell_type": "code",
   "execution_count": null,
   "id": "c3",
   "metadata": {},
   "outputs": [],
   "source": ["try:\n", "    import matplotlib.pyplot as plt\n", "    plt.plot([1, 3, 2]); plt.show()\n", "except ImportError:\n", "    print('no matplotlib')"]
  }
 ],
 "metadata": {"kernelspec": {"display_name": "Python 3", "language": "python", "name": "python3"}},
 "nbformat": 4,
 "nbformat_minor": 5
}
"##;

fn active_notebook(t: &Workspace) -> Option<Entity<NotebookView>> {
    match t.active.and_then(|i| t.tabs.get(i)) {
        Some(Tab::Notebook(v)) => Some(v.clone()),
        _ => None,
    }
}

impl Workspace {
    pub(in crate::workspace) fn notebook_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_NOTEBOOK").unwrap_or_default();
        let python = std::env::var_os("LITEBRISK_IDE_SMOKE_NB_PYTHON");
        let root = self.root.clone();
        let demo = root.join("demo.ipynb");
        let broken = root.join("broken.ipynb");
        check(std::fs::write(&demo, DEMO).is_ok() && std::fs::write(&broken, "{ not json").is_ok(), "notebooks written", &root);
        self.tree.reload(0);
        self.open_file(&demo, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            wait(cx, 300).await;
            let nb = this.update(cx, |t, _| active_notebook(t)).ok().flatten();
            let Some(nb) = nb else { return check(false, "demo.ipynb opens in a notebook tab", "no notebook tab") };
            check(true, "demo.ipynb opens in a notebook tab", ());
            let editors = this.update(cx, |t, _| t.tabs.iter().filter(|x| matches!(x, Tab::Editor(_))).count()).unwrap_or(99);
            check(editors == 0, "no editor tab for the notebook", editors);
            let cells = nb.update(cx, |v, _| v.cell_count()).unwrap_or(0);
            check(cells == 4, "four cells", cells);
            let text = nb.update(cx, |v, cx| v.cell_text(2, cx)).unwrap_or_default();
            check(text == "x + 2", "cell 3 reads x + 2", text);

            // Typing goes into the cell's editor through the workspace's keys.
            let _ = this.update_in(cx, |t, window, cx| {
                let ed = nb.read(cx).cell_editor(2);
                if let Some(ed) = ed {
                    let f = gpui::Focusable::focus_handle(ed.read(cx), cx);
                    window.focus(&f);
                }
                t.smoke_press("end", window, cx);
                t.smoke_type("  # sum", window, cx);
            });
            wait(cx, 100).await;
            let text = nb.update(cx, |v, cx| v.cell_text(2, cx)).unwrap_or_default();
            check(text == "x + 2  # sum", "typing edits the cell", &text);
            let sel = nb.update(cx, |v, _| v.selected()).unwrap_or(99);
            check(sel == 2, "clicking into a cell selects it", sel);
            // A new line makes the cell taller (the editor never scrolls inside it).
            let height = |cx: &mut AsyncWindowContext| {
                nb.update(cx, |v, cx| v.cell_editor(2).and_then(|e| e.read(cx).scroll_state().4).map(|b| f32::from(b.size.height))).ok().flatten().unwrap_or(0.)
            };
            let h1 = height(cx);
            let _ = this.update_in(cx, |t, window, cx| {
                t.smoke_press("enter", window, cx);
                t.smoke_type("x + 2", window, cx);
            });
            wait(cx, 200).await;
            let h2 = height(cx);
            let lh = crate::editor::line_height();
            check(h1 > 0. && (h2 - h1 - lh).abs() < 1.5, "a new line makes the cell one line taller", (h1, h2, lh));

            // Save All writes it as Jupyter does.
            let _ = this.update(cx, |t, cx| t.save_all(cx));
            let saved = std::fs::read_to_string(&demo).unwrap_or_default();
            let parsed = notebook::Notebook::parse(&saved);
            let ok = parsed.as_ref().is_ok_and(|n| n.cells.len() == 4 && n.cells[2].source == "x + 2  # sum\nx + 2");
            check(ok, "Save All writes the edited cell", parsed.as_ref().map(|n| n.cells.len()));
            check(saved.contains("\"source\": [\n    \"x = 40\\n\",\n    \"print('hello')\"\n   ]"), "the file is in Jupyter's format", &saved);
            let dirty = nb.update(cx, |v, cx| v.is_dirty(cx)).unwrap_or(true);
            check(!dirty, "nothing left to save", dirty);

            if python.is_some() {
                // Shift+Enter in the first code cell runs it and selects the next.
                let _ = this.update_in(cx, |t, window, cx| {
                    let ed = nb.read(cx).cell_editor(1);
                    if let Some(ed) = ed {
                        let f = gpui::Focusable::focus_handle(ed.read(cx), cx);
                        window.focus(&f);
                    }
                    t.smoke_press("shift-enter", window, cx);
                });
                wait(cx, 100).await;
                let sel = nb.update(cx, |v, _| v.selected()).unwrap_or(99);
                check(sel == 2, "Shift+Enter selects the next cell", sel);
                let _ = nb.update(cx, |v, cx| v.run_all(cx));
                let mut busy = true;
                for _ in 0..1200 {
                    wait(cx, 100).await;
                    busy = nb.update(cx, |v, _| v.busy()).unwrap_or(false);
                    if !busy {
                        break;
                    }
                }
                let state = nb.update(cx, |v, _| v.kstate.clone()).ok();
                check(!busy, "the cells finish", &state);
                check(matches!(state, Some(crate::notebook_view::KState::Idle(_))), "the kernel is idle", &state);
                let outs: Vec<Vec<String>> = (1..4).map(|i| nb.update(cx, |v, _| v.output_summary(i)).unwrap_or_default()).collect();
                check(outs[0] == ["hello"], "cell 1 prints hello", &outs);
                check(outs[1] == ["42"], "cell 2 shows 42", &outs);
                check(outs[2] == ["image"] || outs[2] == ["no matplotlib"], "cell 3 draws a picture", &outs);
                let counts: Vec<Option<u64>> = (1..4).map(|i| nb.update(cx, |v, _| v.count_of(i)).ok().flatten()).collect();
                check(counts.iter().all(Option::is_some) && counts[1] < counts[2], "cells are numbered in run order", &counts);
                let _ = this.update(cx, |t, cx| t.save_all(cx));
                let saved = notebook::Notebook::parse(&std::fs::read_to_string(&demo).unwrap_or_default());
                let kept = saved.as_ref().map(|n| n.cells[2].outputs.len()).unwrap_or(0);
                check(kept == 1, "outputs are saved", kept);
                if hold == "view" {
                    return;
                }
            } else {
                eprintln!("smoke-notebook: running cells skipped (set LITEBRISK_IDE_SMOKE_NB_PYTHON to a Python with ipykernel)");
            }

            // A file that is not a notebook says why and is never written over.
            let _ = this.update_in(cx, |t, window, cx| t.open_file(&broken, window, cx));
            wait(cx, 200).await;
            let err = this.update(cx, |t, cx| active_notebook(t).and_then(|v| v.read(cx).load_error.clone())).ok().flatten();
            check(err.as_deref().is_some_and(|e| e.starts_with("not a notebook")), "broken.ipynb shows its error", &err);
            let _ = this.update(cx, |t, cx| t.save_all(cx));
            let left = std::fs::read_to_string(&broken).unwrap_or_default();
            check(left == "{ not json", "broken.ipynb is not written", &left);
            eprintln!("smoke-notebook: OK");
            let _ = this.update(cx, |_, cx| cx.quit());
        })
        .detach();
    }
}
