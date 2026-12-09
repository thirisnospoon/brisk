//! `LITEBRISK_IDE_SMOKE_SOAK=1` (on a scratch copy of a project: writes `soak/`, makes the folder a
//! Git repository if it is not one): a long session in a loop, to find leaks. Each cycle opens
//! 20 files, edits and undoes each, closes them, runs a short script, opens a Terminal tab and
//! closes it, runs Find in Files, opens and closes Search Everywhere and reloads Git. After
//! each cycle it prints private bytes, working set, handles, threads, GDI and USER objects,
//! child processes and live editors; at the end, the growth per cycle after the first few
//! (warm-up) cycles and the child processes still alive. `=<minutes>` sets the length (default 10).
//! `LITEBRISK_IDE_SMOKE_SOAK_STEPS=files,run,terminal,find,search,git` runs only those steps, to tell
//! which one grows. `LITEBRISK_IDE_SMOKE_SOAK_SITES=1` samples allocations from halfway on and lists,
//! at the end, where the ones still alive were made (slow; build with debug info for names).
//! Exits with 0: the numbers are the result.

use super::git::sh;
use crate::workspace::{Action, Workspace};
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const FILES: usize = 20;
/// Cycles left out of the growth: caches, thread pools and the shell fill up first.
const WARMUP: usize = 3;

#[derive(Clone, Copy, Default)]
struct Sample {
    private: u64,
    working_set: u64,
    handles: u32,
    threads: u32,
    gdi: u32,
    user: u32,
    children: usize,
    editors: usize,
    /// Live heap bytes the allocator counts.
    heap: u64,
}

fn mb(b: u64) -> f64 {
    b as f64 / (1024.0 * 1024.0)
}

/// Child processes of this one, all levels down, by executable name.
fn children() -> Vec<String> {
    let all = platform::process::processes();
    let mut v: Vec<String> = platform::process::descendants(&all, std::process::id()).into_iter().map(|p| p.name).collect();
    v.sort();
    v
}

fn sample() -> Sample {
    let (working_set, private) = platform::process::memory().unwrap_or_default();
    let r = platform::process::resources().unwrap_or_default();
    Sample {
        private,
        working_set,
        handles: r.handles,
        threads: r.threads,
        gdi: r.gdi,
        user: r.user,
        children: children().len(),
        editors: crate::editor::live_editors(),
        heap: crate::alloc_count::live().0.max(0) as u64,
    }
}

async fn wait_for(
    bg: &gpui::BackgroundExecutor,
    this: &WeakEntity<Workspace>,
    cx: &mut AsyncWindowContext,
    max_ms: u64,
    done: impl Fn(&Workspace, &gpui::App) -> bool,
) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(max_ms) {
        bg.timer(Duration::from_millis(100)).await;
        if this.read_with(cx, |w, cx| done(w, cx)).unwrap_or(true) {
            return;
        }
    }
}

fn write_files(root: &Path) -> (Vec<PathBuf>, PathBuf) {
    let dir = root.join("soak");
    let _ = std::fs::create_dir_all(&dir);
    let files = (0..FILES)
        .map(|i| {
            let p = dir.join(format!("mod_{i:02}.py"));
            let body: String = (0..200).map(|n| format!("def f_{i}_{n}(x):\n    return x + {n}  # soakneedle\n\n")).collect();
            let _ = std::fs::write(&p, body);
            p
        })
        .collect();
    let run = dir.join("soak_run.py");
    let _ = std::fs::write(&run, "for i in range(200):\n    print('soak', i)\n");
    (files, run)
}

impl Workspace {
    pub(in crate::workspace) fn soak_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let minutes = std::env::var("LITEBRISK_IDE_SMOKE_SOAK").ok().and_then(|v| v.parse::<u64>().ok()).filter(|&m| m > 1).unwrap_or(10);
        let root = self.root.clone();
        let (files, run) = write_files(&root);
        if !root.join(".git").exists() {
            sh(&root, &["init", "-q"]);
            sh(&root, &["add", "-A"]);
            sh(&root, &["-c", "user.name=Soak", "-c", "user.email=soak@example.com", "commit", "-q", "-m", "soak"]);
            if let Some(repo) = git::Repo::discover(&root) {
                self.set_git(Some(crate::workspace::git_ui::Git::new(repo, cx)), cx);
            }
        }
        let steps = std::env::var("LITEBRISK_IDE_SMOKE_SOAK_STEPS").unwrap_or_default();
        let on = move |step: &str| steps.is_empty() || steps.split(',').any(|s| s.trim() == step);
        let bg = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let t0 = Instant::now();
            let end = Duration::from_secs(minutes * 60);
            wait_for(&bg, &this, cx, 10_000, |w, cx| w.interpreter(cx).is_some() || w.env.read(cx).all.is_some()).await;
            let s0 = sample();
            eprintln!("smoke-soak: {minutes} min; start: private {:.1} MB, handles {}, threads {}, children {:?}", mb(s0.private), s0.handles, s0.threads, children());
            let mut samples: Vec<Sample> = Vec::new();
            let mut cycle = 0;
            let sites = std::env::var_os("LITEBRISK_IDE_SMOKE_SOAK_SITES").is_some();
            let mut sampling = false;
            while t0.elapsed() < end {
                cycle += 1;
                // Allocation sites: what the second half allocates and keeps.
                if sites && !sampling && t0.elapsed() >= end / 2 {
                    sampling = true;
                    crate::alloc_count::start_sites();
                }
                // Files: open, edit, undo, close.
                for f in files.iter().filter(|_| on("files")) {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.open_file(f, window, cx);
                        if let Some(e) = this.active_editor().cloned() {
                            e.update(cx, |e, cx| {
                                e.buffer.set_caret(0, false);
                                e.buffer.insert("# soak edit\n");
                                e.buffer.undo();
                                cx.notify();
                            });
                        }
                    });
                    bg.timer(Duration::from_millis(30)).await;
                }
                bg.timer(Duration::from_millis(300)).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    let eds: Vec<_> = this.editors().filter(|e| e.read(cx).path.as_ref().is_some_and(|p| p.starts_with(root.join("soak")))).cloned().collect();
                    for e in eds {
                        this.close_editor(&e, window, cx);
                    }
                });
                // A short script, as Ctrl+Shift+F10 on it.
                if on("run") {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.open_file(&run, window, cx);
                    this.dispatch(Action::RunContext, window, cx);
                });
                bg.timer(Duration::from_millis(500)).await;
                wait_for(&bg, &this, cx, 30_000, |w, cx| w.runs.panel.as_ref().is_none_or(|p| !p.read(cx).is_running())).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    if let Some(e) = this.active_editor().cloned() {
                        this.close_editor(&e, window, cx);
                    }
                });
                }
                // A Terminal tab: opened, its shell started, closed.
                if on("terminal") {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.dispatch(Action::ToggleTerminalWindow, window, cx);
                    if let Some(t) = &this.terminal {
                        t.update(cx, |t, _| t.new_tab());
                    }
                });
                bg.timer(Duration::from_millis(1500)).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    if let Some(t) = &this.terminal {
                        t.update(cx, |t, _| t.close_active());
                    }
                    this.dispatch(Action::ToggleTerminalWindow, window, cx);
                });
                }
                // Find in Files.
                if on("find") {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.find.set_query_for_smoke("soakneedle");
                    this.open_find(false, window, cx);
                });
                bg.timer(Duration::from_millis(300)).await;
                wait_for(&bg, &this, cx, 20_000, |w, _| w.find.idle()).await;
                let _ = this.update_in(cx, |this, window, cx| this.close_find(window, cx));
                }
                // Search Everywhere.
                if on("search") {
                let _ = this.update_in(cx, |this, window, cx| this.dispatch(Action::SearchEverywhere, window, cx));
                bg.timer(Duration::from_millis(500)).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.popup = None;
                    this.focus_after_popup(window, cx);
                });
                }
                // Git: branches and log read again too.
                if on("git") {
                    let _ = this.update(cx, |this, cx| this.reload_git(cx));
                }
                bg.timer(Duration::from_millis(1500)).await;

                let s = sample();
                eprintln!(
                    "smoke-soak: cycle {cycle} at {:.0?}: private {:.1} MB, heap {:.1} MB, working set {:.1} MB, handles {}, threads {}, gdi {}, user {}, children {}, editors {}",
                    t0.elapsed(),
                    mb(s.private),
                    mb(s.heap),
                    mb(s.working_set),
                    s.handles,
                    s.threads,
                    s.gdi,
                    s.user,
                    s.children,
                    s.editors
                );
                samples.push(s);
            }
            if samples.len() >= 8 {
                // Caches fill for longer than the warm-up: a leak still grows in the second half.
                // A least-squares slope: single samples swing by megabytes (GPU and font buffers).
                let half = &samples[samples.len() / 2..];
                let slope = |f: &dyn Fn(&Sample) -> f64| {
                    let n = half.len() as f64;
                    let (mx, my) = ((n - 1.0) / 2.0, half.iter().map(f).sum::<f64>() / n);
                    let (num, den) = half.iter().enumerate().fold((0.0, 0.0), |(a, b), (i, s)| {
                        let dx = i as f64 - mx;
                        (a + dx * (f(s) - my), b + dx * dx)
                    });
                    num / den
                };
                eprintln!(
                    "smoke-soak: slope over the second half ({} cycles): private {:+.4} MB, heap {:+.4} MB per cycle",
                    half.len(),
                    slope(&|s| mb(s.private)),
                    slope(&|s| mb(s.heap))
                );
            }
            if samples.len() > WARMUP + 1 {
                let (a, b) = (samples[WARMUP - 1], samples[samples.len() - 1]);
                let n = (samples.len() - WARMUP) as f64;
                let per = |x: f64, y: f64| (y - x) / n;
                eprintln!(
                    "smoke-soak: growth per cycle over {} cycles after {WARMUP} warm-up: private {:+.2} MB, working set {:+.2} MB, handles {:+.1}, threads {:+.2}, gdi {:+.1}, user {:+.1}, children {:+.2}, editors {:+.2}",
                    samples.len() - WARMUP,
                    per(mb(a.private), mb(b.private)),
                    per(mb(a.working_set), mb(b.working_set)),
                    per(a.handles as f64, b.handles as f64),
                    per(a.threads as f64, b.threads as f64),
                    per(a.gdi as f64, b.gdi as f64),
                    per(a.user as f64, b.user as f64),
                    per(a.children as f64, b.children as f64),
                    per(a.editors as f64, b.editors as f64),
                );
            }
            if sampling {
                for l in crate::alloc_count::report_sites(30) {
                    eprintln!("smoke-soak: kept {l}");
                }
            }
            eprintln!("smoke-soak: children at the end {:?}", children());
            eprintln!("smoke-soak: done after {cycle} cycles, {:.0?}", t0.elapsed());
            std::process::exit(0);
        })
        .detach();
    }
}
