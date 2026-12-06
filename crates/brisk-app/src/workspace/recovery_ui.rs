//! Keeping copies of unsaved edits (`crate::recovery`) and putting them back after a crash,
//! and telling the user when the last session ended in one.

use super::{Tab, Workspace};
use crate::editor::Editor;
use gpui::{Context, Entity, Window};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

/// How often unsaved edits are copied: what a crash can lose at most.
const EVERY: Duration = Duration::from_secs(2);

/// Copies to write (path, buffer version, text) and to delete.
type Changes = (Vec<(PathBuf, u64, String)>, Vec<PathBuf>);

impl Workspace {
    /// Editors with a file, the ones live diffs own included.
    fn file_editors(&self, cx: &gpui::App) -> Vec<Entity<Editor>> {
        let mut eds: Vec<_> = self.editors().cloned().collect();
        eds.extend(self.all_tabs().filter_map(|t| if let Tab::Diff(d) = t { d.read(cx).owned_editor() } else { None }));
        eds
    }

    /// What changed since the copies in `kept` (path -> buffer version) were written.
    fn recovery_changes(&self, kept: &HashMap<PathBuf, u64>, cx: &gpui::App) -> Changes {
        let mut write = Vec::new();
        let mut dirty = HashSet::new();
        for ed in self.file_editors(cx) {
            let e = ed.read(cx);
            let Some(path) = e.path.clone() else { continue };
            if !e.buffer.is_dirty() || e.read_error.is_some() {
                continue;
            }
            let version = e.buffer.version();
            if kept.get(&path) != Some(&version) {
                write.push((path.clone(), version, e.text_string()));
            }
            dirty.insert(path);
        }
        let remove = kept.keys().filter(|p| !dirty.contains(*p)).cloned().collect();
        (write, remove)
    }

    pub(super) fn start_recovery(&self, window: &mut Window, cx: &mut Context<Self>) {
        let bg = cx.background_executor().clone();
        let dir = crate::recovery::dir();
        cx.spawn_in(window, async move |this, cx| {
            let mut kept: HashMap<PathBuf, u64> = HashMap::new();
            loop {
                bg.timer(EVERY).await;
                let Ok((write, remove)) = this.update(cx, |this, cx| this.recovery_changes(&kept, cx)) else { break };
                if write.is_empty() && remove.is_empty() {
                    continue;
                }
                for p in &remove {
                    kept.remove(p);
                }
                let dir = dir.clone();
                let written = bg
                    .spawn(async move {
                        for p in &remove {
                            crate::recovery::remove_in(&dir, p);
                        }
                        write.into_iter().filter(|(p, _, text)| crate::recovery::write_in(&dir, p, text).is_ok()).map(|(p, v, _)| (p, v)).collect::<Vec<_>>()
                    })
                    .await;
                kept.extend(written);
            }
        })
        .detach();
    }

    /// At start: unsaved edits a crash left for files of this project go back into their
    /// editors (unsaved, one Undo away from the disk text), and a crash since the last start
    /// is reported with where its log is.
    pub(super) fn recover_on_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move {
            let crashed = crashed_since_last_start();
            (crate::recovery::pending_in(&crate::recovery::dir(), &root), crashed)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (pending, crashed) = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let mut restored = Vec::new();
                let mut missing = 0;
                for snap in pending {
                    if !snap.path.is_file() {
                        missing += 1;
                        continue;
                    }
                    this.open_file(&snap.path, window, cx);
                    let ed = this.editors().find(|e| e.read(cx).path.as_deref() == Some(snap.path.as_path())).cloned();
                    if let Some(ed) = ed.filter(|e| e.read(cx).read_error.is_none()) {
                        ed.update(cx, |e, cx| e.replace_all_text(&snap.text, cx));
                        restored.push(snap.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                    }
                }
                let mut msg = Vec::new();
                if crashed {
                    msg.push(format!("Brisk closed unexpectedly last time. The report is in {}", crate::crash::log_path().display()));
                }
                if !restored.is_empty() {
                    msg.push(format!("Unsaved changes recovered in {} (not saved yet; Undo returns the file's text)", restored.join(", ")));
                }
                if missing > 0 {
                    msg.push(format!("{missing} recovered file(s) no longer exist; their copies are in {}", crate::recovery::dir().display()));
                }
                if !msg.is_empty() {
                    let text = msg.join(". ");
                    this.status = text.clone();
                    this.show_toast(text, crashed, cx);
                }
            });
        })
        .detach();
    }
}

/// Whether `crash.log` changed since the last start looked (a marker file keeps that time).
fn crashed_since_last_start() -> bool {
    let log = crate::crash::log_path();
    let marker = log.with_file_name("crash.seen");
    let Some(logged) = std::fs::metadata(&log).and_then(|m| m.modified()).ok() else { return false };
    let seen = std::fs::metadata(&marker).and_then(|m| m.modified()).ok();
    if seen.is_some_and(|s| s >= logged) {
        return false;
    }
    let _ = std::fs::write(&marker, b"");
    // A first start after an update that brought this marker: only a recent log counts.
    seen.is_some() || logged.elapsed().is_ok_and(|age| age < Duration::from_secs(7 * 24 * 3600))
}
