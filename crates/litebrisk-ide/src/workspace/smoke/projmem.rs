//! `LITEBRISK_IDE_SMOKE_PROJMEM=<file>;<file>[;...]` (on a real, medium-sized project, with
//! `LITEBRISK_IDE_TSC` for TypeScript files): the memory of a project being worked on, language
//! servers included. Opens the files (their servers start: ty for Python, TypeScript for
//! JS / TS), waits until every started server is ready and has checked its file, then
//! samples the working set of Litebrisk IDE and of every process it started for 30 seconds and
//! prints the peak, per server too. `LITEBRISK_IDE_SMOKE_PROJMEM_MB=<MB>` sets the budget for the
//! total (default 400, `docs/goals.md`); exits with code 1 above it.

use crate::workspace::lsp_ui::TyState;
use crate::workspace::Workspace;
use gpui::{Context, Window};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const DEFAULT_BUDGET_MB: u64 = 400;

fn mb(b: u64) -> u64 {
    b / (1024 * 1024)
}

/// Working set of this process and of every process it started, in bytes.
fn total() -> (u64, u64) {
    let own = platform::process::memory().unwrap_or_default().0;
    let all = platform::process::processes();
    let kids: u64 = platform::process::descendants(&all, std::process::id()).iter().map(|p| p.working_set).sum();
    (own, kids)
}

impl Workspace {
    pub(in crate::workspace) fn projmem_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let arg = std::env::var("LITEBRISK_IDE_SMOKE_PROJMEM").unwrap_or_default();
        let budget = std::env::var("LITEBRISK_IDE_SMOKE_PROJMEM_MB").ok().and_then(|v| v.parse::<u64>().ok()).unwrap_or(DEFAULT_BUDGET_MB);
        let files: Vec<PathBuf> = arg.split(';').filter(|s| !s.trim().is_empty()).map(|s| self.root.join(s.trim())).collect();
        let (own, kids) = total();
        eprintln!("smoke-projmem: start, litebrisk {} MB, children {} MB", mb(own), mb(kids));
        for f in &files {
            self.open_file(f, window, cx);
        }
        let t0 = Instant::now();
        let bg = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let wait = |ms| bg.timer(Duration::from_millis(ms));
            // Servers ready (or failed), then the first diagnostics (the server checked the file).
            for _ in 0..1200 {
                let busy = this.update(cx, |t, _| [&t.lsp.state, &t.lsp.ts.state].iter().any(|s| matches!(s, TyState::Starting))).unwrap_or(false);
                if !busy && t0.elapsed() > Duration::from_secs(3) {
                    break;
                }
                wait(100).await;
            }
            let states = this.update(cx, |t, _| (t.lsp.state.clone(), t.lsp.ts.state.clone())).ok();
            eprintln!("smoke-projmem: servers {:?} after {:.1?}", states, t0.elapsed());
            // Let them index the project and check the open files.
            wait(15_000).await;
            let mut peak = (0u64, 0u64);
            for _ in 0..30 {
                let (own, kids) = total();
                if own + kids > peak.0 + peak.1 {
                    peak = (own, kids);
                }
                wait(1000).await;
            }
            let servers = this.update(cx, |t, _| t.lsp.servers.list()).unwrap_or_default();
            for s in &servers {
                eprintln!("smoke-projmem: server {} ({}) {} MB", s.key, s.name, mb(s.memory));
            }
            let sum = peak.0 + peak.1;
            let ok = mb(sum) <= budget;
            eprintln!(
                "smoke-projmem: peak {} MB (litebrisk {} MB, children {} MB), budget {budget} MB, total {:.1?} -> {}",
                mb(sum),
                mb(peak.0),
                mb(peak.1),
                t0.elapsed(),
                if ok { "OK" } else { "FAIL" }
            );
            std::process::exit(if ok { 0 } else { 1 });
        })
        .detach();
    }
}
