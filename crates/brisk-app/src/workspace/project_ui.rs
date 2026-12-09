//! Projects, as in PyCharm's project widget: New Project…, Open…, recent projects, opening in
//! this window or a new one. Also the Classes and Symbols tabs of Search Everywhere, backed by
//! the persistent symbol index of `brisk-index`.

use super::lsp_ui::NavPos;
use super::{PopupItem, PopupKind, Target, Workspace};
use brisk_project::FileList;
use brisk_syntax::OutlineKind;
use gpui::{Context, Window};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const RECENT_FILE: &str = "recentProjects.json";
const RECENT_LIMIT: usize = 20;

#[derive(Clone, Debug)]
pub(super) enum ProjectCmd {
    New,
    Open,
    /// Open the folder; `true` keeps this window and opens another one.
    Go(PathBuf, bool),
}

fn recent_path() -> PathBuf {
    brisk_db::config_dir().join(RECENT_FILE)
}

fn same_path(a: &Path, b: &Path) -> bool {
    brisk_platform::fs::same_path(a, b)
}

/// The project to open when Brisk starts with no argument and no recent project: the current
/// folder when it may be one, else the default projects folder (`~/PycharmProjects` if it
/// exists, else `~/BriskProjects`). Not a project: the home folder (indexing it walks
/// AppData, OneDrive and Downloads), a drive root, the install folder (the Start menu
/// shortcut starts there) and the Windows folder.
pub(crate) fn startup_root(cwd: Option<PathBuf>, home: Option<&Path>, exe_dir: Option<&Path>, windows_dir: Option<&Path>) -> PathBuf {
    let fallback = || super::clone_ui::default_parent(&[], home);
    let Some(cwd) = cwd else {
        return fallback();
    };
    let under = |d: Option<&Path>| d.is_some_and(|d| cwd.ancestors().any(|a| same_path(a, d)));
    let is_home = home.is_some_and(|h| same_path(&cwd, h));
    if home.is_some() && (is_home || cwd.parent().is_none() || under(exe_dir) || under(windows_dir)) {
        fallback()
    } else {
        cwd
    }
}

/// Recently opened projects, newest first; folders that no longer exist are left out.
pub(crate) fn recent_projects() -> Vec<PathBuf> {
    std::fs::read_to_string(recent_path())
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .collect()
}

pub(crate) fn remember_project(root: &Path) {
    let mut v = recent_projects();
    v.retain(|p| !same_path(p, root));
    v.insert(0, root.to_path_buf());
    v.truncate(RECENT_LIMIT);
    let list: Vec<String> = v.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    let path = recent_path();
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(json) = serde_json::to_string_pretty(&list) {
        let _ = std::fs::write(path, json);
    }
}

fn folder_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.to_string_lossy().into_owned())
}

/// A symbol with the index of its file in the file list.
#[derive(Clone, Copy)]
pub(super) struct SymRef<'a> {
    pub name: &'a str,
    pub kind: OutlineKind,
    pub container: &'a str,
    pub file: usize,
    pub line: usize,
    pub col: usize,
}

/// The symbol index ([`brisk_index::SymbolIndex`]): read back from Brisk's cache when the
/// project opens, then built again over the project's files (parsing only what changed) and
/// saved. Its files are those of `Symbols::files`, in the same order.
pub(super) struct SymIndex(brisk_index::SymbolIndex);

impl SymIndex {
    #[cfg(feature = "smoke")]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    fn get(&self, id: u32) -> SymRef<'_> {
        let s = self.0.get(id);
        SymRef { name: s.name, kind: s.kind.outline(), container: s.container, file: s.file as usize, line: s.line as usize, col: s.col as usize }
    }

    pub fn iter(&self) -> impl Iterator<Item = SymRef<'_>> {
        (0..self.0.len() as u32).map(move |i| self.get(i))
    }
}

/// A search hit: score and symbol.
type Hit = (i32, u32);

/// The last search's hits, for narrowing when the next query extends it.
struct LastHits {
    list: std::sync::Weak<SymIndex>,
    query: String,
    classes_only: bool,
    hits: Vec<u32>,
}

#[derive(Default)]
pub(super) struct Symbols {
    pub list: Option<Arc<SymIndex>>,
    /// The files `list` was built over (the file list it saved, until the project has been
    /// walked).
    pub files: Option<Arc<FileList>>,
    pub building: bool,
    /// Files may have changed on disk since the index was built (which ones is not known).
    pub stale: bool,
    /// Files Brisk saved since the index was built (relative paths): an update reads these.
    pub saved_paths: std::collections::HashSet<String>,
    /// The saved index was looked for (it is read once, when the project opens).
    read_saved: bool,
    /// `list` came from the saved index and has not been checked against the files yet.
    saved: bool,
    last: std::cell::RefCell<Option<LastHits>>,
    /// The project interpreter's packages, after the project's own symbols.
    pub lib: LibSymbols,
}

/// The symbols of the project interpreter's site-packages ([`brisk_index::env`]): built once
/// per environment in Brisk's cache and shared by the projects that use it.
#[derive(Default)]
pub(super) struct LibSymbols {
    list: Option<Arc<SymIndex>>,
    files: Option<Arc<FileList>>,
    /// The site-packages folder and the fingerprint of its packages `list` is for (or being
    /// built for).
    site: Option<(PathBuf, u64)>,
    building: bool,
    last: std::cell::RefCell<Option<LastHits>>,
}

/// `BRISK_BUDGET_QUERY=<text>` with `BRISK_BUDGET`: Search Everywhere's All query for the text
/// is run as soon as symbols are there, and the moment it has answered is reported
/// (`search_answered`).
fn budget_query() -> Option<String> {
    std::env::var_os("BRISK_BUDGET").and(std::env::var("BRISK_BUDGET_QUERY").ok())
}

fn saved_index(root: &Path) -> PathBuf {
    brisk_index::cache_file(&brisk_index::cache_dir(), root, "symbols")
}

type Prefetch = (PathBuf, std::thread::JoinHandle<Option<brisk_index::SymbolIndex>>);
static PREFETCH: std::sync::Mutex<Option<Prefetch>> = std::sync::Mutex::new(None);

/// Starts reading the saved symbol index of `root` on a thread of its own, as Brisk starts;
/// the window that opens the project takes it instead of reading it again.
pub(crate) fn prefetch_symbols(root: &Path) {
    let file = saved_index(root);
    let Ok(h) = std::thread::Builder::new().name("symbols-prefetch".into()).spawn(move || brisk_index::SymbolIndex::load(&file)) else { return };
    if let Ok(mut p) = PREFETCH.lock() {
        *p = Some((root.to_path_buf(), h));
    }
}

fn take_prefetched(root: &Path) -> Option<std::thread::JoinHandle<Option<brisk_index::SymbolIndex>>> {
    let mut p = PREFETCH.lock().ok()?;
    if p.as_ref().is_some_and(|(r, _)| r == root) {
        return p.take().map(|(_, h)| h);
    }
    None
}

/// A query for [`name_score`], lowercased once instead of per name.
pub(super) struct NameQuery {
    lower: String,
    /// The letters matched against word starts (`_` left out).
    letters: Vec<char>,
    ascii: bool,
}

impl NameQuery {
    pub(super) fn new(q: &str) -> Self {
        let lower = q.to_lowercase();
        let letters = lower.chars().filter(|c| *c != '_').collect();
        Self { ascii: lower.is_ascii(), lower, letters }
    }

    /// [`name_score`] with this query. ASCII names (nearly all) are compared in place, without
    /// lowercased copies.
    pub(super) fn score(&self, name: &str) -> Option<i32> {
        if !(self.ascii && name.is_ascii()) {
            return name_score_slow(name, self);
        }
        let (n, q) = (name.as_bytes(), self.lower.as_bytes());
        let len = n.len() as i32;
        if n.eq_ignore_ascii_case(q) {
            return Some(4000);
        }
        if n.len() >= q.len() && n[..q.len()].eq_ignore_ascii_case(q) {
            return Some(3000 - len);
        }
        // Word starts: first char, after `_`, and upper-case letters after lower-case ones.
        let mut it = self.letters.iter().peekable();
        for (i, &c) in n.iter().enumerate() {
            if (i == 0 || n[i - 1] == b'_' || (c.is_ascii_uppercase() && n[i - 1].is_ascii_lowercase()))
                && it.peek().is_some_and(|&&l| l == c.to_ascii_lowercase() as char)
            {
                it.next();
            }
        }
        if it.peek().is_none() {
            return Some(2000 - len);
        }
        if q.len() > n.len() {
            return None;
        }
        (0..=n.len() - q.len()).find(|&p| n[p..p + q.len()].eq_ignore_ascii_case(q)).map(|p| 1000 - p as i32 * 10 - len)
    }
}

/// PyCharm-like name matching: exact, prefix, word/camel-hump starts (`gcw` → `get_current_window`),
/// then substring. Higher is better.
pub(super) fn name_score(name: &str, q: &str) -> Option<i32> {
    NameQuery::new(q).score(name)
}

fn name_score_slow(name: &str, q: &NameQuery) -> Option<i32> {
    let (n, ql) = (name.to_lowercase(), q.lower.as_str());
    let len = name.chars().count() as i32;
    if n == ql {
        return Some(4000);
    }
    if n.starts_with(ql) {
        return Some(3000 - len);
    }
    let chars: Vec<char> = name.chars().collect();
    let starts: Vec<char> = chars
        .iter()
        .enumerate()
        .filter(|&(i, c)| i == 0 || chars[i - 1] == '_' || (c.is_uppercase() && chars[i - 1].is_lowercase()))
        .map(|(_, c)| c.to_ascii_lowercase())
        .collect();
    let mut it = q.letters.iter().peekable();
    for c in &starts {
        if it.peek() == Some(&c) {
            it.next();
        }
    }
    if it.peek().is_none() {
        return Some(2000 - len);
    }
    n.find(ql).map(|p| 1000 - p as i32 * 10 - len)
}

/// Every symbol of `list` matching `q`, unsorted. A query that extends the previous one (and
/// has no `.`) only looks at the previous hits, kept in `last`: a name matching `abc` also
/// matches `ab`.
fn hits_in(list: &Arc<SymIndex>, last: &std::cell::RefCell<Option<LastHits>>, q: &str, classes_only: bool) -> Vec<Hit> {
    let q = q.trim();
    if q.is_empty() {
        return Vec::new();
    }
    // `Repo.add` (or `Re.ad`): the member part against the name, the rest against the
    // innermost container, as in PyCharm.
    let (outer, member) = match q.rsplit_once('.') {
        Some((o, m)) if !o.is_empty() => (Some(o.rsplit('.').next().unwrap_or(o)), m),
        _ => (None, q),
    };
    let (member, outer) = (NameQuery::new(member), outer.map(NameQuery::new));
    let idx = &list.0;
    let score = |i: u32| {
        if classes_only && idx.kind(i) != brisk_index::SymKind::Class {
            return None;
        }
        // The name first: most symbols fail there, before the rest of them is read.
        let own = member.score(idx.name(i))?;
        match &outer {
            Some(o) => Some(own + o.score(idx.get(i).container.rsplit('.').next().unwrap_or(""))?),
            None => Some(own),
        }
    };
    let mut last = last.borrow_mut();
    let narrow = last.as_ref().filter(|l| {
        std::sync::Weak::ptr_eq(&l.list, &Arc::downgrade(list))
            && q.is_ascii()
            && l.classes_only == classes_only
            && q.starts_with(l.query.as_str())
            && !q.contains('.')
    });
    let hits: Vec<Hit> = match narrow {
        Some(l) => l.hits.iter().filter_map(|&i| Some((score(i)?, i))).collect(),
        None => (0..idx.len() as u32).filter_map(|i| Some((score(i)?, i))).collect(),
    };
    *last = Some(LastHits { list: Arc::downgrade(list), query: q.to_string(), classes_only, hits: hits.iter().map(|h| h.1).collect() });
    hits
}

/// The best `k` hits, best first; equal scores in path order, then file order.
fn top(hits: &mut Vec<Hit>, k: usize) {
    let cmp = |a: &Hit, b: &Hit| b.0.cmp(&a.0).then(a.1.cmp(&b.1));
    if k == 0 {
        hits.clear();
        return;
    }
    if hits.len() > k {
        hits.select_nth_unstable_by(k - 1, cmp);
        hits.truncate(k);
    }
    hits.sort_unstable_by(cmp);
}

impl Workspace {
    /// `BRISK_BUDGET_QUERY`: marks `search_answered` once the query finds symbols.
    fn budget_query_probe(&self) {
        if let Some(q) = budget_query() {
            let (classes, others) = self.symbol_items_all(&q, 5, 20);
            if !classes.is_empty() || !others.is_empty() {
                super::budget_probe::mark("search_answered");
            }
        }
    }

    /// The symbol index, in the background: first the one saved when the project was last
    /// open (Search Everywhere works with it at once, also before the project has been
    /// walked), then one built over the project's files, again when a file was saved. A build
    /// parses only the files whose size or modification time changed, and is saved for the
    /// next open when it differs from the last one.
    pub(super) fn ensure_symbols(&mut self, cx: &mut Context<Self>) {
        // The Find in Files index follows the same file list.
        self.ensure_text_index(super::text_index_ui::Refresh::List, cx);
        self.ensure_lib_symbols(cx);
        let s = &mut self.symbols;
        if s.building || (s.list.is_some() && !s.stale && !s.saved && s.saved_paths.is_empty()) {
            return;
        }
        let file = saved_index(&self.root);
        if !s.read_saved && s.list.is_none() {
            s.read_saved = true;
            s.building = true;
            let pre = take_prefetched(&self.root);
            let task = cx.background_executor().spawn(async move {
                match pre {
                    Some(h) => h.join().ok().flatten(),
                    None => brisk_index::SymbolIndex::load(&file),
                }
            });
            let root = self.root.clone();
            cx.spawn(async move |this, cx| {
                let saved = task.await;
                let _ = this.update(cx, |this, cx| {
                    this.symbols.building = false;
                    if let Some(idx) = saved {
                        super::budget_probe::mark("symbols_from_disk");
                        let files = Arc::new(idx.file_list(&root));
                        this.symbols.list = Some(Arc::new(SymIndex(idx)));
                        this.symbols.files = Some(files.clone());
                        this.symbols.saved = true;
                        // Go to File too, until the walk of the project replaces the list.
                        if this.files.is_none() {
                            this.files = Some(files);
                        }
                        this.budget_query_probe();
                        this.refresh_popup();
                        cx.notify();
                    }
                    this.ensure_symbols(cx);
                });
            })
            .detach();
            return;
        }
        let Some(files) = self.files.clone() else { return };
        // The saved index's own file list is not the walk of the project: wait for the walk.
        if s.saved && s.files.as_ref().is_some_and(|f| Arc::ptr_eq(f, &files)) {
            return;
        }
        // Only Brisk's own saves since the last build, over the same files: read just those.
        let only = (!s.stale && !s.saved && s.files.as_ref().is_some_and(|f| Arc::ptr_eq(f, &files))).then(|| s.saved_paths.clone());
        s.building = true;
        s.stale = false;
        s.saved = false;
        s.saved_paths.clear();
        let for_task = files.clone();
        let old = s.list.clone();
        let task = cx.background_executor().spawn(async move {
            let idx = match (&old, &only) {
                (Some(o), Some(only)) => brisk_index::SymbolIndex::update(&for_task, &o.0, only),
                _ => brisk_index::SymbolIndex::build(&for_task, old.as_ref().map(|o| &o.0)),
            };
            let changed = old.as_ref().is_none_or(|o| !o.0.same_content(&idx));
            (idx, changed)
        });
        cx.spawn(async move |this, cx| {
            let (idx, changed) = task.await;
            let list = Arc::new(SymIndex(idx));
            let _ = this.update(cx, |this, cx| {
                super::budget_probe::mark("symbols_built");
                this.symbols.building = false;
                this.symbols.list = Some(list.clone());
                this.symbols.files = Some(files);
                // Saved while building: catch up (cheap, only changed files are parsed).
                this.ensure_symbols(cx);
                this.refresh_popup();
                cx.notify();
            });
            if changed {
                let _ = cx.background_executor().spawn(async move { list.0.save(&file) }).await;
            }
        })
        .detach();
    }

    pub(super) fn symbols_indexing(&self) -> bool {
        self.symbols.list.is_none()
    }

    pub(super) fn symbol_items(&self, q: &str, classes_only: bool, limit: usize) -> Vec<PopupItem> {
        let mut hits = self.symbol_hits(q, classes_only);
        top(&mut hits, limit);
        let mut items = self.symbol_popup_items(&hits);
        // The packages' symbols fill the rest, as PyCharm's non-project items.
        if items.len() < limit {
            let mut lib = self.lib_hits(q, classes_only);
            top(&mut lib, limit - items.len());
            items.extend(self.lib_popup_items(&lib));
        }
        items
    }

    /// Builds or reads the index of the interpreter's packages in the background when the
    /// interpreter or what is installed in it changed (one folder listing to tell).
    fn ensure_lib_symbols(&mut self, cx: &mut Context<Self>) {
        let Some(py) = self.interpreter(cx).map(|i| i.path) else { return };
        let Some(site) = brisk_run::env::installed::site_packages(&py).into_iter().next() else { return };
        let l = &mut self.symbols.lib;
        if l.building {
            return;
        }
        let fp = brisk_index::env::fingerprint(&site);
        if l.site.as_ref().is_some_and(|(s, f)| *s == site && *f == fp) {
            return;
        }
        l.building = true;
        l.site = Some((site.clone(), fp));
        // A first build takes a while (two threads in background mode); reading back is quick.
        const INDEXING: &str = "Indexing packages…";
        self.status = INDEXING.into();
        let task = cx.background_executor().spawn(async move { brisk_index::env::load_or_build(&brisk_index::cache_dir(), &site) });
        cx.spawn(async move |this, cx| {
            let env = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.status == INDEXING {
                    this.status.clear();
                }
                let l = &mut this.symbols.lib;
                l.building = false;
                if let Some(e) = env {
                    l.list = Some(Arc::new(SymIndex(e.index)));
                    l.files = Some(Arc::new(e.files));
                }
                this.refresh_popup();
                cx.notify();
            });
        })
        .detach();
    }

    /// The modules that define `name` at their top level: the project's (not `this_file`)
    /// and the installed packages', for Alt+Enter's imports.
    pub(super) fn import_modules(&self, name: &str, this_file: Option<&Path>) -> (Vec<String>, Vec<String>) {
        let mut project = Vec::new();
        if let (Some(list), Some(files)) = (&self.symbols.list, &self.symbols.files) {
            for f in brisk_index::imports::defining_files(&list.0, name) {
                let abs = files.abs(f as usize);
                if this_file != Some(abs.as_path()) {
                    project.extend(brisk_lsp::module_name(&self.root, &abs));
                }
            }
        }
        let mut packages = Vec::new();
        if let (Some(list), Some(files)) = (&self.symbols.lib.list, &self.symbols.lib.files) {
            for f in brisk_index::imports::defining_files(&list.0, name) {
                packages.extend(brisk_index::imports::module_of(&files.files[f as usize]));
            }
        }
        (project, packages)
    }

    fn lib_hits(&self, q: &str, classes_only: bool) -> Vec<Hit> {
        let Some(list) = &self.symbols.lib.list else { return Vec::new() };
        hits_in(list, &self.symbols.lib.last, q, classes_only)
    }

    /// Library symbols, with the package on the right.
    fn lib_popup_items(&self, hits: &[Hit]) -> Vec<PopupItem> {
        let (Some(list), Some(files)) = (&self.symbols.lib.list, &self.symbols.lib.files) else { return Vec::new() };
        hits.iter()
            .map(|h| {
                let s = list.get(h.1);
                let rel = &files.files[s.file];
                let package = rel.split('/').next().unwrap_or(rel).trim_end_matches(".pyi").trim_end_matches(".py");
                let detail = if s.container.is_empty() { format!("{rel}:{}", s.line + 1) } else { format!("{} · {rel}:{}", s.container, s.line + 1) };
                PopupItem { label: s.name.to_string(), detail, hint: package.to_string(), target: Target::Symbol(files.abs(s.file), s.line, s.col, s.kind) }
            })
            .collect()
    }

    /// Search Everywhere's All tab from one pass over the index: the best `classes` classes,
    /// and of the best `others` symbols those that are not classes.
    pub(super) fn symbol_items_all(&self, q: &str, classes: usize, others: usize) -> (Vec<PopupItem>, Vec<PopupItem>) {
        let mut hits = self.symbol_hits(q, false);
        let Some(list) = &self.symbols.list else { return Default::default() };
        let is_class = |h: &Hit| list.0.kind(h.1) == brisk_index::SymKind::Class;
        let mut c: Vec<Hit> = hits.iter().copied().filter(is_class).collect();
        top(&mut c, classes);
        top(&mut hits, others);
        hits.retain(|h| !is_class(h));
        let (mut ci, mut oi) = (self.symbol_popup_items(&c), self.symbol_popup_items(&hits));
        // The packages' symbols fill what the project's leave.
        if let Some(lib) = self.symbols.lib.list.as_ref().filter(|_| ci.len() < classes || oi.len() < others) {
            let mut lh = self.lib_hits(q, false);
            let lib_class = |h: &Hit| lib.0.kind(h.1) == brisk_index::SymKind::Class;
            let mut lc: Vec<Hit> = lh.iter().copied().filter(lib_class).collect();
            top(&mut lc, classes - ci.len());
            top(&mut lh, others - oi.len());
            lh.retain(|h| !lib_class(h));
            ci.extend(self.lib_popup_items(&lc));
            oi.extend(self.lib_popup_items(&lh));
        }
        (ci, oi)
    }

    /// Every symbol of the project matching `q`, unsorted (see [`hits_in`]).
    fn symbol_hits(&self, q: &str, classes_only: bool) -> Vec<Hit> {
        let Some(list) = &self.symbols.list else { return Vec::new() };
        hits_in(list, &self.symbols.last, q, classes_only)
    }

    fn symbol_popup_items(&self, hits: &[Hit]) -> Vec<PopupItem> {
        let (Some(list), Some(files)) = (&self.symbols.list, &self.symbols.files) else { return Vec::new() };
        hits.iter()
            .map(|h| {
                let s = list.get(h.1);
                let rel = &files.files[s.file];
                let detail = if s.container.is_empty() { format!("{rel}:{}", s.line + 1) } else { format!("{} · {rel}:{}", s.container, s.line + 1) };
                PopupItem { label: s.name.to_string(), detail, hint: String::new(), target: Target::Symbol(files.abs(s.file), s.line, s.col, s.kind) }
            })
            .collect()
    }

    pub(super) fn open_symbol(&mut self, path: PathBuf, line: usize, col: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate_to(NavPos { path, line, col }, window, cx);
    }

    // --- Projects --------------------------------------------------------------------

    pub(super) fn project_items(&self, q: &str) -> Vec<PopupItem> {
        let ql = q.to_lowercase();
        let item = |label: &str, detail: String, cmd: ProjectCmd| PopupItem { label: label.into(), detail, hint: String::new(), target: Target::Project(cmd) };
        let mut v = Vec::new();
        if "new project".contains(&ql) {
            v.push(item("New Project…", "create a folder and open it".into(), ProjectCmd::New));
        }
        if "open".contains(&ql) {
            v.push(item("Open…", "a folder with your code".into(), ProjectCmd::Open));
        }
        for p in recent_projects().into_iter().filter(|p| !same_path(p, &self.root)) {
            let name = folder_name(&p);
            let path = p.to_string_lossy().into_owned();
            if name.to_lowercase().contains(&ql) || path.to_lowercase().contains(&ql) {
                v.push(PopupItem { label: name, detail: path, hint: "new window".into(), target: Target::Project(ProjectCmd::Go(p, true)) });
            }
        }
        v
    }

    pub(super) fn open_where_items(&self, q: &str) -> Vec<PopupItem> {
        let Some(path) = self.project_pending.clone() else { return Vec::new() };
        let ql = q.to_lowercase();
        [("This Window", false), ("New Window", true)]
            .into_iter()
            .filter(|(l, _)| l.to_lowercase().contains(&ql))
            .map(|(l, new)| PopupItem {
                label: l.into(),
                detail: path.to_string_lossy().into_owned(),
                hint: String::new(),
                target: Target::Project(ProjectCmd::Go(path.clone(), new)),
            })
            .collect()
    }

    pub(super) fn project_cmd(&mut self, cmd: ProjectCmd, cx: &mut Context<Self>) {
        match cmd {
            ProjectCmd::Open => self.open_folder_picker(super::folder_picker_ui::Purpose::Open, cx),
            ProjectCmd::New => self.open_folder_picker(super::folder_picker_ui::Purpose::New, cx),
            ProjectCmd::Go(p, new_window) => self.open_project(&p, new_window, cx),
        }
    }

    pub(super) fn ask_open_where(&mut self, p: PathBuf, cx: &mut Context<Self>) {
        if same_path(&p, &self.root) {
            self.status = "This project is already open".into();
            cx.notify();
            return;
        }
        self.project_pending = Some(p);
        self.open_popup(PopupKind::OpenWhere);
        cx.notify();
    }

    /// Starts Brisk on `p`. "This Window" saves everything and closes this one.
    fn open_project(&mut self, p: &Path, new_window: bool, cx: &mut Context<Self>) {
        if new_window {
            self.save_all(cx);
        } else if !self.save_all_for_quit(cx) {
            return;
        }
        let exe = match std::env::current_exe() {
            Ok(e) => e,
            Err(e) => {
                self.status = format!("Cannot open project: {e}");
                return;
            }
        };
        // The new window keeps this one's current folder, not the project: Windows looks
        // for DLLs and programs started by bare name in a process's current folder.
        let spawned = std::process::Command::new(exe)
            .arg(p)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        match spawned {
            Ok(_) => {
                remember_project(p);
                if !new_window {
                    cx.quit();
                } else {
                    self.status = format!("Opening {} in a new window", folder_name(p));
                }
            }
            Err(e) => self.status = format!("Cannot open project: {e}"),
        }
        cx.notify();
    }
}

// --- Smoke check (BRISK_SMOKE_UI=1) ----------------------------------------------------
//
// Sends real mouse events to the window: clicks along the Search Everywhere tab row, a click
// outside the popup, then lists the Classes/Symbols results and the project widget's menu.

impl Workspace {
    #[cfg(feature = "smoke")]
    fn smoke_state(&self) -> String {
        match &self.popup {
            None => "closed".into(),
            Some(p) => format!("{:?} items={}", p.kind, p.items.len()),
        }
    }

    #[cfg(feature = "smoke")]
    pub(super) fn ui_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let bg = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let pause = |ms| bg.timer(std::time::Duration::from_millis(ms));
            // Real platform input: WM_LBUTTONDOWN/UP posted to our own window, in physical pixels.
            let scale = cx.update(|window, _| window.scale_factor()).unwrap_or(1.);
            let click = |_: &mut gpui::AsyncWindowContext, x: f32, y: f32| super::smoke::win_input::click(x * scale, y * scale);
            // Wait for the file list and the symbol index.
            for _ in 0..200 {
                pause(50).await;
                if this.update(cx, |this, _| this.symbols.list.is_some()).unwrap_or(true) {
                    break;
                }
            }
            // The window's bounds, not its viewport: a background smoke's window is created
            // hidden, and its viewport can keep the CW_USEDEFAULT size (about -1.7e9 px).
            let width = cx.update(|window, _| f32::from(window.bounds().size.width)).unwrap_or(1400.);
            let _ = this.update(cx, |this, cx| {
                eprintln!("smoke-ui: symbols indexed: {}", this.symbols.list.as_ref().map_or(0, |l| l.len()));
                this.dispatch_smoke(brisk_keymap::Action::SearchEverywhere, cx);
            });
            pause(300).await;
            // Popup is 680 px wide and centered; the tab row is about 112 px from the top.
            let left = (width - 680.) / 2.;
            let mut seen = Vec::new();
            let mut x = left + 14.;
            while x < left + 420. {
                click(cx, x, 112.);
                pause(120).await;
                let s = this.update(cx, |this, _| this.smoke_state()).unwrap_or_default();
                if seen.last() != Some(&s) {
                    eprintln!("smoke-ui: click x={:.0} -> {s}", x - left);
                    seen.push(s);
                }
                x += 12.;
            }
            click(cx, left + 300., 300.);
            pause(150).await;
            eprintln!("smoke-ui: click inside list area -> {}", this.update(cx, |this, _| this.smoke_state()).unwrap_or_default());
            let _ = this.update(cx, |this, cx| {
                this.dispatch_smoke(brisk_keymap::Action::SearchEverywhere, cx);
            });
            pause(200).await;
            click(cx, 30., 700.);
            pause(150).await;
            eprintln!("smoke-ui: click outside -> {}", this.update(cx, |this, _| this.smoke_state()).unwrap_or_default());

            let _ = this.update(cx, |this, cx| {
                for (tab, q) in [
                    (super::SeTab::Classes, "user"),
                    (super::SeTab::Symbols, "fbp"),
                    (super::SeTab::All, "repo"),
                    (super::SeTab::Symbols, "Repo.ad"),
                    (super::SeTab::Symbols, "max_r"),
                ] {
                    this.open_popup(PopupKind::SearchEverywhere(tab));
                    if let Some(p) = this.popup.as_mut() {
                        p.query = q.into();
                    }
                    this.refresh_popup();
                    let p = this.popup.as_ref().unwrap();
                    eprintln!("smoke-ui: {:?} '{q}':", p.kind);
                    for it in p.items.iter().take(6) {
                        eprintln!("smoke-ui:   {} | {}", it.label, it.detail);
                    }
                    this.popup = None;
                }
                this.open_popup(PopupKind::Projects);
                eprintln!("smoke-ui: Projects:");
                for it in &this.popup.as_ref().unwrap().items {
                    eprintln!("smoke-ui:   {} | {} | {}", it.label, it.detail, it.hint);
                }
                cx.notify();
            });
            pause(300).await;
            // The project widget in the toolbar toggles the same menu: click it.
            let _ = this.update(cx, |this, cx| {
                this.popup = None;
                cx.notify();
            });
            pause(200).await;
            click(cx, 60., 20.);
            pause(200).await;
            eprintln!("smoke-ui: click project widget -> {}", this.update(cx, |this, _| this.smoke_state()).unwrap_or_default());
            eprintln!("smoke-ui: done");
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }

    #[cfg(feature = "smoke")]
    fn dispatch_smoke(&mut self, a: brisk_keymap::Action, cx: &mut Context<Self>) {
        self.ensure_symbols(cx);
        if a == brisk_keymap::Action::SearchEverywhere {
            self.open_popup(PopupKind::SearchEverywhere(super::SeTab::All));
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::name_score;

    #[test]
    fn first_start_does_not_open_the_home_or_install_folder() {
        use std::path::Path;
        let tmp = std::env::temp_dir().join(format!("brisk-startup-{}", std::process::id()));
        let home = tmp.join("home");
        let exe = tmp.join("Programs").join("Brisk");
        let win = tmp.join("Windows");
        let root = |cwd: &Path| super::startup_root(Some(cwd.to_path_buf()), Some(&home), Some(&exe), Some(&win));
        let default = home.join("BriskProjects");
        assert_eq!(root(&home), default);
        assert_eq!(root(&exe), default);
        assert_eq!(root(&exe.join("assets")), default);
        assert_eq!(root(&win.join("System32")), default);
        let top = tmp.ancestors().last().unwrap().to_path_buf();
        assert_eq!(root(&top), default);
        assert_eq!(super::startup_root(None, Some(&home), None, None), default);
        // A folder a terminal started `brisk` in is opened as before.
        let proj = home.join("code").join("app");
        assert_eq!(root(&proj), proj);
    }

    #[test]
    fn symbol_matching() {
        assert!(name_score("add", "add").unwrap() > name_score("add_all", "add").unwrap());
        assert!(name_score("get_current_window", "gcw").is_some());
        assert!(name_score("HttpRequest", "hr").is_some());
        assert!(name_score("HttpRequest", "req").is_some());
        assert!(name_score("HttpRequest", "xyz").is_none());
        assert!(name_score("HttpRequest", "http").unwrap() > name_score("HttpRequest", "req").unwrap());
    }

    #[test]
    fn ascii_matching_scores_as_the_general_one() {
        let names = ["add", "add_all", "get_current_window", "HttpRequest", "_private", "__init__", "a", "URLParser", "x2y", "MyHTTPServer", "Ab_Cd"];
        let queries = ["add", "a", "gcw", "hr", "req", "http", "_", "__", "init", "urlp", "up", "xyz", "ADD", "mhs", "a_c", "ab_cd", "toolongquerythanname"];
        for n in names {
            for q in queries {
                let q = super::NameQuery::new(q);
                assert_eq!(q.score(n), super::name_score_slow(n, &q), "{n} / {}", q.lower);
            }
        }
        assert_eq!(name_score("Größe", "grö"), Some(3000 - 5));
    }

    #[test]
    fn top_keeps_the_best_in_order() {
        let mut hits = vec![(10, 2), (30, 5), (30, 4), (20, 0), (30, 1), (5, 3)];
        super::top(&mut hits, 3);
        assert_eq!(hits, vec![(30, 1), (30, 4), (30, 5)]);
        let mut all = vec![(1, 0), (2, 1)];
        super::top(&mut all, 10);
        assert_eq!(all, vec![(2, 1), (1, 0)]);
    }
}
