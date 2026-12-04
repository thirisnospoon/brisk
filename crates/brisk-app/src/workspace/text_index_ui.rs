//! The trigram index behind Find in Files ([`brisk_index::TrigramIndex`]): read back from
//! Brisk's cache and brought up to date in the background when the project opens (reading
//! only files whose size or modification time changed), again when the file list changes and
//! when Find in Files opens. A search then reads only the files that can match, plus every
//! file saved or open since the index was built; a query the index cannot narrow, or a file
//! list it does not cover, is searched by the full scan.

use super::Workspace;
use brisk_index::TrigramIndex;
use brisk_project::FileList;
use brisk_search::{Options, Query, Results};
use gpui::Context;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct TextIndex {
    idx: Option<Arc<TrigramIndex>>,
    /// The file list `idx` was built over.
    over: Option<Arc<FileList>>,
    building: bool,
    /// Asked to refresh while a build ran.
    again: Option<Refresh>,
    /// Files saved since `idx` was built (relative paths).
    saved: HashSet<String>,
    /// Saved while a build ran (it may have read the text from before the save).
    saved_while_building: HashSet<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Refresh {
    List,
    Saves,
    Disk,
}

/// What a search needs to read fewer files: the index and the files it may not know.
pub(super) struct Narrow {
    idx: Arc<TrigramIndex>,
    dirty: HashSet<String>,
}

fn saved_index(root: &Path) -> PathBuf {
    brisk_index::cache_file(&brisk_index::cache_dir(), root, "trigrams")
}

fn rel(root: &Path, p: &Path) -> Option<String> {
    let r = p.strip_prefix(root).ok()?.to_string_lossy().replace('\\', "/");
    Some(r)
}

impl Workspace {
    /// Brings the index up to date in the background. `Refresh::List` builds it when it is
    /// missing or was built over another file list; `Refresh::Saves` reads only the files
    /// Brisk saved since; `Refresh::Disk` also looks for files other programs changed (one
    /// listing per folder). Only files with a new size or modification time are read.
    pub(super) fn ensure_text_index(&mut self, how: Refresh, cx: &mut Context<Self>) {
        let Some(files) = self.files.clone() else { return };
        let t = &mut self.text_index;
        let same = t.over.as_ref().is_some_and(|o| Arc::ptr_eq(o, &files));
        if t.building {
            t.again = Some(match (t.again, how) {
                (Some(Refresh::Disk), _) | (_, Refresh::Disk) => Refresh::Disk,
                (Some(Refresh::Saves), _) | (_, Refresh::Saves) => Refresh::Saves,
                _ => Refresh::List,
            });
            return;
        }
        let only = match how {
            Refresh::List if same => return,
            Refresh::Saves if same && t.saved.is_empty() => return,
            Refresh::Saves if same => Some(t.saved.clone()),
            _ => None,
        };
        t.building = true;
        t.again = None;
        let read = t.saved.clone();
        let old = t.idx.clone();
        let file = saved_index(&self.root);
        let for_task = files.clone();
        let task = cx.background_executor().spawn(async move {
            let loaded = if old.is_none() { TrigramIndex::load(&file).map(Arc::new) } else { None };
            let old = old.or(loaded);
            let idx = match (&old, &only) {
                (Some(o), Some(only)) => TrigramIndex::update(&for_task, o, only),
                _ => TrigramIndex::build(&for_task, old.as_deref()),
            };
            let changed = old.as_ref().is_none_or(|o| !o.same_content(&idx));
            // Saved, then read back mapped: the built copy's memory is freed.
            let idx = if changed && idx.save(&file).is_ok() { TrigramIndex::load(&file).unwrap_or(idx) } else { idx };
            (idx, changed)
        });
        cx.spawn(async move |this, cx| {
            let (idx, changed) = task.await;
            let _ = this.update(cx, |this, cx| {
                let t = &mut this.text_index;
                t.building = false;
                t.idx = Some(Arc::new(idx));
                t.over = Some(files);
                // Saved again while this ran: still dirty, the next update reads it.
                let later = std::mem::take(&mut t.saved_while_building);
                t.saved.retain(|p| !read.contains(p) || later.contains(p));
                let again = t.again.take();
                // Results read while the index was out of date: search again.
                if changed && this.find.open {
                    this.schedule_search(cx);
                }
                if let Some(how) = again {
                    this.ensure_text_index(how, cx);
                }
            });
        })
        .detach();
    }

    /// Files Brisk saved: searched whatever the index says until an update has read them.
    /// The indexes read them lazily: the symbol index when it is next used, the trigram
    /// index now if Find in Files is open (it is searching), else when it opens.
    pub(super) fn text_files_saved(&mut self, saved: &[PathBuf], cx: &mut Context<Self>) {
        let root = self.root.clone();
        let rels: Vec<String> = saved.iter().filter_map(|p| rel(&root, p)).collect();
        self.symbols.saved_paths.extend(rels.iter().cloned());
        if self.text_index.building {
            self.text_index.saved_while_building.extend(rels.iter().cloned());
        }
        self.text_index.saved.extend(rels);
        if self.find.open {
            self.ensure_text_index(Refresh::Saves, cx);
        }
    }

    /// The index for a search over `self.files` (or a part of it), when it covers that list.
    pub(super) fn find_narrow(&self, cx: &gpui::App) -> Option<Narrow> {
        let t = &self.text_index;
        let (idx, over, files) = (t.idx.as_ref()?, t.over.as_ref()?, self.files.as_ref()?);
        if !Arc::ptr_eq(over, files) {
            return None;
        }
        let mut dirty = t.saved.clone();
        // Open files: reloaded from disk or about to be saved.
        dirty.extend(self.editors().filter_map(|e| e.read(cx).path.as_deref().and_then(|p| rel(&files.root, p))));
        Some(Narrow { idx: idx.clone(), dirty })
    }
}

impl Narrow {
    /// The positions in `files.files` of the files that can match `opts`; None when the
    /// query does not narrow the search.
    pub fn candidates(&self, files: &FileList, opts: &Options) -> Option<Vec<usize>> {
        let plan = brisk_index::plan(opts);
        let idx = &self.idx;
        let cand = idx.candidates(&plan, |f| self.dirty.contains(idx.path(f)))?;
        let cand: HashSet<&str> = cand.into_iter().map(|f| idx.path(f)).collect();
        Some((0..files.files.len()).filter(|&i| cand.contains(files.files[i].as_str())).collect())
    }

    /// [`brisk_search::search`] over the files of `files` that can match: the same results.
    /// None when the query does not narrow the search.
    pub fn search(&self, files: &FileList, opts: &Options, q: &Query, limit: usize, cancel: &AtomicBool) -> Option<Results> {
        let pos = self.candidates(files, opts)?;
        let sub: Vec<String> = pos.iter().map(|&i| files.files[i].clone()).collect();
        let mut r = brisk_search::search(&files.root, &sub, q, limit, cancel);
        for m in &mut r.matches {
            m.file = pos[m.file];
        }
        Some(r)
    }
}
