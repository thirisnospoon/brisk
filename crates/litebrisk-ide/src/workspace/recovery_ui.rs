//! Keeping copies of unsaved edits (`crate::recovery`) and putting them back after a crash,
//! and telling the user when the last session ended in one.

use super::Workspace;
use gpui::{Context, Window};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

/// How often unsaved edits are copied: what a crash can lose at most.
const EVERY: Duration = Duration::from_secs(2);

/// Copies to write (path, buffer version, text) and to delete, and the recovery epoch the
/// text was taken in (`crate::recovery::write_in`).
type Changes = (Vec<(PathBuf, u64, String)>, Vec<PathBuf>, u64);

impl Workspace {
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
        (write, remove, crate::recovery::epoch_in(&crate::recovery::dir()))
    }

    pub(super) fn start_recovery(&self, window: &mut Window, cx: &mut Context<Self>) {
        let bg = cx.background_executor().clone();
        let dir = crate::recovery::dir();
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let mut kept: HashMap<PathBuf, u64> = HashMap::new();
            loop {
                bg.timer(EVERY).await;
                let Ok((write, remove, epoch)) = this.update(cx, |this, cx| this.recovery_changes(&kept, cx)) else { break };
                if write.is_empty() && remove.is_empty() {
                    continue;
                }
                for p in &remove {
                    kept.remove(p);
                }
                let (dir, root) = (dir.clone(), root.clone());
                let written = bg
                    .spawn(async move {
                        for p in &remove {
                            crate::recovery::remove_in(&dir, p);
                        }
                        // Not written after a save or a close: the next round takes the text again.
                        write
                            .into_iter()
                            .filter(|(p, _, text)| crate::recovery::write_in(&dir, &root, p, text, epoch).unwrap_or(false))
                            .map(|(p, v, _)| (p, v))
                            .collect::<Vec<_>>()
                    })
                    .await;
                kept.extend(written);
            }
        })
        .detach();
    }

    /// At start: unsaved edits a crash left for files of this project go back into their
    /// editors (unsaved, one Undo away from the disk text), and a crash since the last start
    /// is reported with where its log is. Each copy is offered once: one put back becomes
    /// this window's own copy (removed when it closes normally); one that cannot be put back
    /// (its file is gone or unreadable) is moved to the "kept" folder the message names.
    pub(super) fn recover_on_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let bg = cx.background_executor().clone();
        let task = bg.spawn(async move {
            let crashed = crashed_since_last_start();
            (crate::recovery::pending_in(&crate::recovery::dir(), &root), crashed)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (pending, crashed) = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let mut restored = Vec::new();
                let (mut claim, mut keep) = (Vec::new(), Vec::new());
                for found in pending {
                    let path = found.snap.path.clone();
                    // An older copy of a file put back already (two windows of this project
                    // crashed), or a file that is gone: kept aside.
                    if !path.is_file() || claim.iter().any(|f: &crate::recovery::Found| f.snap.path == path) {
                        keep.push(found);
                        continue;
                    }
                    this.open_file(&path, window, cx);
                    let ed = this.editors().find(|e| e.read(cx).path.as_deref() == Some(path.as_path())).cloned();
                    match ed.filter(|e| e.read(cx).read_error.is_none()) {
                        Some(ed) => {
                            ed.update(cx, |e, cx| e.replace_all_text(&found.snap.text, cx));
                            restored.push(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                            claim.push(found);
                        }
                        None => keep.push(found),
                    }
                }
                let kept = keep.len();
                if !(claim.is_empty() && keep.is_empty()) {
                    let (dir, root) = (crate::recovery::dir(), this.root.clone());
                    let epoch = crate::recovery::epoch_in(&dir);
                    bg.spawn(async move {
                        for f in &claim {
                            crate::recovery::claim_in(&dir, &root, f, epoch);
                        }
                        for f in &keep {
                            let _ = crate::recovery::keep_in(&dir, f);
                        }
                    })
                    .detach();
                }
                let mut msg = Vec::new();
                if crashed {
                    msg.push(format!("Litebrisk IDE closed unexpectedly last time. The report is in {}", crate::crash::log_path().display()));
                }
                if !restored.is_empty() {
                    msg.push(format!("Unsaved changes recovered in {} (not saved yet; Undo returns the file's text)", restored.join(", ")));
                }
                if kept > 0 {
                    msg.push(format!(
                        "{kept} recovered file(s) could not be put back (deleted, or unreadable); their text is in {}",
                        crate::recovery::kept_dir(&crate::recovery::dir()).display()
                    ));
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
