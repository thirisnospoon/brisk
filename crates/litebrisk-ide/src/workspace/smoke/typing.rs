//! `LITEBRISK_IDE_SMOKE_TYPING=1` (on an empty scratch folder; `LITEBRISK_IDE_TSC` for the TypeScript part):
//! typing latency under load. Writes a 5,000-line Python file and a 3,000-line TypeScript
//! file, runs Find in Files (its results stay in the Find window), then in each file, once its
//! language server is ready, types a line of code as real key presses (WM_CHAR posted to the
//! window, about 16 a second). Each key is timed from the moment it is posted to
//! the paint of the first frame that shows it (`stall::key_sent`). Prints p50 / p95 / max per
//! file, split into queue, wait for the frame, the frame itself and the wait for the next
//! display refresh (DWM's timing), and at which refresh after the key it is on screen. Exits
//! with 1 when the key-to-frame p95 is over 16 ms or a key or a frame took over 50 ms
//! (`LITEBRISK_IDE_SMOKE_TYPING=report` only prints). `LITEBRISK_IDE_PAINT_ON_TICK=1` measures GPUI's own
//! scheduling (a frame on the next vsync tick) for comparison.

use crate::workspace::lsp_ui::TyState;
use crate::workspace::Workspace;
use gpui::{Context, Window};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const PY_LINES: usize = 5000;
const TS_LINES: usize = 3000;
/// Between keys: a fast typist.
const GAP_MS: u64 = 60;
const P95_MS: f32 = 16.0;
const MAX_MS: f32 = 50.0;

fn python() -> String {
    let mut s = String::from("\"\"\"Generated for the typing smoke.\"\"\"\nfrom dataclasses import dataclass\nfrom typing import Optional\n\n\n");
    let mut i = 0;
    while s.lines().count() < PY_LINES {
        s.push_str(&format!(
            "@dataclass\nclass Record{i}:\n    \"\"\"A record that we recieve from the servise.\"\"\"\n\n    name: str\n    value: int = 0\n    parent: Optional[\"Record{i}\"] = None\n\n    def total(self, count: int) -> int:\n        # Add the parent's value when there is one.\n        result = self.value * count\n        if self.parent is not None:\n            result += self.parent.total(count)\n        return result\n\n    def label(self) -> str:\n        return f\"{{self.name}}: {{self.value}}\"\n\n\ndef build_{i}(names: list[str]) -> list[Record{i}]:\n    return [Record{i}(n, len(n)) for n in names]\n\n\n"
        ));
        i += 1;
    }
    s
}

fn typescript() -> String {
    let mut s = String::from("// Generated for the typing smoke.\n\n");
    let mut i = 0;
    while s.lines().count() < TS_LINES {
        s.push_str(&format!(
            "export interface Item{i} {{\n  id: number;\n  name: string;\n  tags: string[];\n  parent?: Item{i};\n}}\n\nexport function total{i}(items: Item{i}[], factor: number): number {{\n  // Sum the ids, scaled by the factor.\n  let sum = 0;\n  for (const it of items) {{\n    sum += it.id * factor;\n  }}\n  return sum;\n}}\n\nexport class Store{i} {{\n  private items: Item{i}[] = [];\n\n  add(item: Item{i}): void {{\n    this.items.push(item);\n  }}\n\n  byName(name: string): Item{i} | undefined {{\n    return this.items.find((x) => x.name === name);\n  }}\n}}\n\n"
        ));
        i += 1;
    }
    s
}

fn stats(mut v: Vec<f32>) -> (usize, f32, f32, f32) {
    if v.is_empty() {
        return (0, f32::NAN, f32::NAN, f32::NAN);
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let at = |q: f32| v[((v.len() as f32 - 1.0) * q).round() as usize];
    (v.len(), at(0.5), at(0.95), *v.last().unwrap_or(&0.0))
}

impl Workspace {
    pub(in crate::workspace) fn typing_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let report_only = std::env::var("LITEBRISK_IDE_SMOKE_TYPING").as_deref() == Ok("report");
        let root = self.root.clone();
        let py = root.join("big_module.py");
        let ts = root.join("big_module.ts");
        let _ = std::fs::write(&py, python());
        let _ = std::fs::write(&ts, typescript());
        let _ = std::fs::write(root.join("tsconfig.json"), "{ \"compilerOptions\": { \"strict\": true, \"target\": \"es2022\" } }\n");
        let has_tsc = std::env::var_os("LITEBRISK_IDE_TSC").is_some();
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            // Find in Files, its results kept in the Find window.
            let _ = this.update(cx, |this, cx| this.reindex_files(cx));
            for _ in 0..100 {
                pause(100).await;
                if this.update(cx, |this, _| this.files.as_ref().is_some_and(|f| f.files.len() >= 2)).unwrap_or(true) {
                    break;
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.find.set_query_for_smoke("value");
                this.open_find(false, window, cx);
            });
            for _ in 0..200 {
                pause(100).await;
                if this.update(cx, |this, _| this.find.idle()).unwrap_or(true) {
                    break;
                }
            }
            let _ = this.update_in(cx, |this, window, cx| this.dispatch_find_window_for_smoke(window, cx));
            pause(500).await;
            let find = this.update(cx, |this, _| this.find.summary()).unwrap_or_default();
            eprintln!("smoke-typing: find: {find}");

            let mut failed = false;
            let mut files: Vec<(&str, PathBuf)> = vec![("python", py)];
            if has_tsc {
                files.push(("typescript", ts));
            } else {
                eprintln!("smoke-typing: no LITEBRISK_IDE_TSC, TypeScript skipped");
            }
            for (name, path) in files {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.open_file(&path, window, cx);
                    this.focus_editor(window, cx);
                });
                // The server ready and the file checked (diagnostics or 20 s).
                let t0 = Instant::now();
                let mut state = TyState::Unknown;
                for _ in 0..600 {
                    pause(100).await;
                    let (s, diags) = this
                        .update(cx, |t, cx| {
                            let s = if name == "python" { t.lsp.state.clone() } else { t.lsp.ts.state.clone() };
                            (s, t.active_editor().map_or(0, |e| e.read(cx).diagnostics.len()))
                        })
                        .unwrap_or((TyState::Unknown, 0));
                    state = s;
                    if (state == TyState::Ready && diags > 0) || (t0.elapsed() > Duration::from_secs(20) && !matches!(state, TyState::Starting)) {
                        break;
                    }
                }
                pause(2000).await;
                // A new line in the middle of the file, inside a function body.
                let _ = this.update_in(cx, |this, window, cx| {
                    if let Some(ed) = this.active_editor().cloned() {
                        let lines = ed.read(cx).buffer.len_lines();
                        let target = (lines / 2..lines).find(|&l| ed.read(cx).buffer.line(l).trim_start().starts_with("return")).unwrap_or(lines / 2);
                        ed.update(cx, |e, cx| e.go_to_line(target, cx));
                    }
                    this.focus_editor(window, cx);
                    this.smoke_press("home enter up", window, cx);
                });
                pause(500).await;
                let text = if name == "python" { "        totel = self.value + count * 2 if count else self.value - 1  # recieve the value " } else { "    const totel = items.length + factor * 2 - sum; // recieve the value " };
                crate::stall::take_frames();
                crate::stall::take_keys();
                crate::stall::reset();
                crate::stall::take_spans();
                crate::stall::take_slow();
                crate::stall::take_key_parts();
                let started = Instant::now();
                for ch in text.chars() {
                    let v = this.update(cx, |t, cx| t.active_editor().map_or(0, |e| e.read(cx).buffer.version())).unwrap_or(0);
                    let sent = Instant::now();
                    crate::stall::key_sent(sent, v);
                    super::win_input::type_chars(&ch.to_string());
                    // Next key on the typist's beat (a slow frame delays it, as it would a user).
                    let used = sent.elapsed().as_millis() as u64;
                    pause(GAP_MS.saturating_sub(used).max(5)).await;
                }
                pause(1500).await;
                let keys = crate::stall::take_keys();
                let parts = crate::stall::take_key_parts();
                let slow_frames = crate::stall::take_slow();
                let frames = crate::stall::take_frames();
                let (worst_stall, during) = crate::stall::worst();
                let typed = this
                    .update(cx, |t, cx| {
                        t.active_editor().map(|e| {
                            let e = e.read(cx);
                            e.buffer.line(e.caret_line_col().0).trim_end().to_string()
                        })
                    })
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                let (n, p50, p95, max) = stats(keys.clone());
                let (fnum, _, fp95, fmax) = stats(frames.clone());
                let slow = keys.iter().filter(|&&k| k > MAX_MS).count();
                eprintln!(
                    "smoke-typing: {name} ({state:?}): {n}/{} keys shown in {:.1?}; key-to-frame p50 {p50:.1} ms, p95 {p95:.1} ms, max {max:.1} ms, over {MAX_MS} ms: {slow}; frames {fnum}, p95 {fp95:.1} ms, max {fmax:.1} ms; worst stall {worst_stall} ms {during}",
                    text.chars().count(),
                    started.elapsed()
                );
                eprintln!("smoke-typing: {name} line now: {typed:?}");
                let col = |k: usize| stats(parts.iter().map(|p| p[k]).collect());
                let (q, w, f, v) = (col(0), col(1), col(2), col(3));
                let period = parts.first().map_or(0.0, |p| p[4]);
                let screen = stats(parts.iter().map(|p| p[0] + p[1] + p[2] + p[3]).collect());
                // Refreshes from the key to the one that shows it (1 = the very next one).
                let mut refreshes = [0usize; 4];
                for p in &parts {
                    if p[4] > 0.0 {
                        let k = ((p[1] + p[2] + p[3]) / p[4]).ceil().clamp(1.0, 4.0) as usize;
                        refreshes[k - 1] += 1;
                    }
                }
                eprintln!(
                    "smoke-typing: {name} parts p50/p95: queue {:.1}/{:.1} ms, wait for the frame {:.1}/{:.1} ms, frame {:.1}/{:.1} ms, to the next vblank {:.1}/{:.1} ms (refresh {period:.1} ms)",
                    q.1, q.2, w.1, w.2, f.1, f.2, v.1, v.2
                );
                eprintln!(
                    "smoke-typing: {name} key to screen (next vblank after the paint) p50 {:.1} ms, p95 {:.1} ms, max {:.1} ms; shown at refresh 1/2/3/4+ after the key: {refreshes:?}",
                    screen.1, screen.2, screen.3
                );
                for (ms, top) in &slow_frames {
                    eprintln!("smoke-typing: {name} slow frame {ms:.1} ms: {top}");
                }
                let frames_n = frames.len().max(1) as f32;
                for (span, total, calls, max) in crate::stall::take_spans().into_iter().take(14) {
                    eprintln!("smoke-typing: {name} span {span}: {:.2} ms per frame, {calls} calls, max {max:.1} ms", total / frames_n);
                }
                eprintln!("smoke-typing: {name} keys {:?}", keys.iter().map(|k| k.round() as i32).collect::<Vec<_>>());
                if n < text.chars().count() * 9 / 10 || p95 > P95_MS || fmax > MAX_MS || max > MAX_MS {
                    failed = true;
                }
                // Close a popup the typing left open.
                let _ = this.update_in(cx, |this, window, cx| {
                    this.smoke_press("escape", window, cx);
                });
                pause(300).await;
            }
            eprintln!("smoke-typing: {}", if failed { "FAIL" } else { "OK" });
            std::process::exit(if failed && !report_only { 1 } else { 0 });
        })
        .detach();
    }
}
