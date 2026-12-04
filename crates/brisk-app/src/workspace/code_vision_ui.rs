//! Code Vision's usage counts for the editor's "N usages" lines (editor/vision.rs): the
//! workspace counts the names an editor shows, in the background, a moment after it asks.
//!
//! A count is the hits in the editor's own text (counted again for every new version) plus the
//! hits in the other project files. Those are read only where the Find in Files trigram index
//! says the name can be, plus files saved since the index was built, and are cached until a
//! file of the project is saved. Without the index, or for a name under three letters, every
//! Python file is read, up to [`MAX_SCAN`] files; past that the name gets no label.

use super::Workspace;
use crate::editor::Editor;
use brisk_index::usages::{self, Hits, Target};
use brisk_project::FileList;
use gpui::{Context, Entity, EntityId};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

/// After the last request of an editor (typing asks on every key).
const DELAY: Duration = Duration::from_millis(250);
/// Files read for a name the index cannot narrow.
const MAX_SCAN: usize = 3000;
/// Larger files are not read.
const MAX_FILE: u64 = 2 << 20;

#[derive(Default)]
pub(super) struct CodeVision {
    /// The newest request of each editor; a later one supersedes it.
    gen: HashMap<EntityId, u64>,
    /// Hits outside the asking file: (its path relative to the root, name) → hits (None: too
    /// many files to read).
    others: HashMap<(String, Target), Option<usize>>,
    /// Bumped on every save: a count that read the files before it is not cached.
    saves: u64,
}

/// What a background count needs.
struct Job {
    root: std::path::PathBuf,
    files: Option<Arc<FileList>>,
    narrow: Option<super::text_index_ui::Narrow>,
    rel: String,
    text: Arc<str>,
    targets: Vec<Target>,
    missing: Vec<Target>,
}

impl Job {
    /// (hits in the text, hits elsewhere for each missing target).
    fn run(self) -> (Vec<Hits>, Vec<(Target, Option<usize>)>) {
        let names: Vec<&str> = {
            let mut v: Vec<&str> = self.targets.iter().map(|t| t.name.as_str()).collect();
            v.sort();
            v.dedup();
            v
        };
        let here = usages::count(&self.text, &names);
        let by_name = |t: &Target| here[names.binary_search(&t.name.as_str()).unwrap_or(0)];
        let own: Vec<Hits> = self.targets.iter().map(by_name).collect();
        if self.missing.is_empty() {
            return (own, Vec::new());
        }
        let Some(files) = self.files else { return (own, self.missing.into_iter().map(|t| (t, None)).collect()) };
        let python: Vec<usize> = (0..files.files.len()).filter(|&i| usages::is_python_path(&files.files[i]) && files.files[i] != self.rel).collect();
        // Which files each missing name has to be looked for in.
        let mut read: BTreeSet<usize> = BTreeSet::new();
        let mut unknown: Vec<bool> = Vec::with_capacity(self.missing.len());
        for t in &self.missing {
            let opts = brisk_search::Options { query: t.name.clone(), case_sensitive: true, whole_words: true, ..Default::default() };
            match self.narrow.as_ref().and_then(|n| n.candidates(&files, &opts)) {
                Some(c) => {
                    read.extend(c.into_iter().filter(|&i| usages::is_python_path(&files.files[i]) && files.files[i] != self.rel));
                    unknown.push(false);
                }
                None if python.len() <= MAX_SCAN => {
                    read.extend(python.iter().copied());
                    unknown.push(false);
                }
                None => unknown.push(true),
            }
        }
        let mut missing_names: Vec<&str> = self.missing.iter().map(|t| t.name.as_str()).collect();
        missing_names.sort();
        missing_names.dedup();
        let mut total = vec![Hits::default(); missing_names.len()];
        for i in read {
            let path = self.root.join(&files.files[i]);
            if std::fs::metadata(&path).map_or(true, |m| m.len() > MAX_FILE) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            for (k, h) in usages::count(&text, &missing_names).into_iter().enumerate() {
                total[k].bare += h.bare;
                total[k].attr += h.attr;
            }
        }
        let others = self
            .missing
            .iter()
            .zip(unknown)
            .map(|(t, u)| {
                let h = total[missing_names.binary_search(&t.name.as_str()).unwrap_or(0)];
                (t.clone(), (!u).then(|| h.usages(t.method)))
            })
            .collect();
        (own, others)
    }
}

impl Workspace {
    /// An editor shows names whose counts it lacks: count them after a short pause.
    pub(super) fn code_vision_wanted(&mut self, ed: Entity<Editor>, cx: &mut Context<Self>) {
        let id = ed.entity_id();
        let open: std::collections::HashSet<EntityId> = self.editors().map(|e| e.entity_id()).collect();
        self.code_vision.gen.retain(|k, _| open.contains(k) || *k == id);
        let gen = self.code_vision.gen.entry(id).or_default();
        *gen += 1;
        let my = *gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DELAY).await;
            let job = this.update(cx, |this, cx| {
                if this.code_vision.gen.get(&id) != Some(&my) {
                    return None;
                }
                let req = ed.update(cx, |e, _| e.vision_request())?;
                let rel = req.path.strip_prefix(&this.root).ok().map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                let missing: Vec<Target> =
                    req.targets.iter().filter(|t| !this.code_vision.others.contains_key(&(rel.clone(), (*t).clone()))).cloned().collect();
                let job = Job {
                    root: this.root.clone(),
                    files: this.files.clone(),
                    narrow: if missing.is_empty() { None } else { this.find_narrow(cx) },
                    rel,
                    text: req.text,
                    targets: req.targets,
                    missing,
                };
                Some((job, req.version, req.gen, this.code_vision.saves))
            });
            let Ok(Some((job, version, gen, saves))) = job else { return };
            let rel = job.rel.clone();
            let targets = job.targets.clone();
            let (own, others) = cx.background_executor().spawn(async move { job.run() }).await;
            let _ = this.update(cx, |this, cx| {
                if this.code_vision.saves != saves {
                    // A file was saved while this read the old one: count again (the editor
                    // asks, its generation was bumped).
                    return;
                }
                for (t, n) in others {
                    this.code_vision.others.insert((rel.clone(), t), n);
                }
                let counts: Vec<(Target, usize)> = targets
                    .into_iter()
                    .zip(own)
                    .filter_map(|(t, h)| {
                        let elsewhere = (*this.code_vision.others.get(&(rel.clone(), t.clone()))?)?;
                        let n = h.usages(t.method) + elsewhere;
                        Some((t, n))
                    })
                    .collect();
                ed.update(cx, |e, cx| e.set_vision_counts(version, gen, counts, cx));
            });
        })
        .detach();
    }

    /// Files of the project were saved: the counts from other files are out of date.
    pub(super) fn code_vision_saved(&mut self, cx: &mut Context<Self>) {
        self.code_vision.others.clear();
        self.code_vision.saves += 1;
        let eds: Vec<_> = self.editors().cloned().collect();
        for e in eds {
            e.update(cx, |e, cx| e.vision_invalidate(cx));
        }
    }
}
