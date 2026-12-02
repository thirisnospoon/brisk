//! Classes, ids and CSS variables across the project's stylesheets and markup, without a
//! language server (brisk_web::css): `Ctrl+B` on `class="card"` goes to `.card { … }`, on a
//! selector it lists the usages; `Alt+F7` lists usages; typing in a `class` / `className`
//! attribute lists the project's classes, after `var(` its custom properties.

use super::lsp_ui::NavPos;
use super::Workspace;
use crate::editor::Editor;
use brisk_lsp::CompletionItem;
use brisk_web::css::{self, FileKind, Hit, Kind};
use gpui::{Context, Entity, Task, Window};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A name in a project file, with its place as the editor counts it (line, columns in
/// characters).
#[derive(Clone, Debug)]
pub(super) struct Place {
    pub path: PathBuf,
    pub hit: Hit,
    pub line: usize,
    pub cols: std::ops::Range<usize>,
}

type Places = Arc<Vec<Place>>;

/// The last scan of each project, reused for a few seconds (typing asks often).
static CACHE: Mutex<Vec<(PathBuf, Instant, Places)>> = Mutex::new(Vec::new());
const FRESH: Duration = Duration::from_secs(5);

fn places_in(path: &Path, text: &str, hits: Vec<Hit>) -> Vec<Place> {
    let mut line_starts = vec![0];
    line_starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    hits.into_iter()
        .map(|hit| {
            let line = line_starts.partition_point(|&s| s <= hit.range.start) - 1;
            let ls = line_starts[line];
            let c0 = text[ls..hit.range.start].chars().count();
            let c1 = c0 + text[hit.range.clone()].chars().count();
            Place { path: path.to_path_buf(), hit, line, cols: c0..c1 }
        })
        .collect()
}

fn scan(root: &Path, files: Option<Arc<brisk_project::FileList>>) -> Vec<Place> {
    let list = files.map(|f| (*f).clone()).unwrap_or_else(|| brisk_project::FileList::scan(root));
    let mut out = Vec::new();
    for rel in &list.files {
        let path = list.root.join(rel);
        let Some(kind) = css::file_kind(&path) else { continue };
        if std::fs::metadata(&path).map(|m| m.len() > 1 << 20).unwrap_or(true) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let hits = css::hits(kind, &text);
        out.extend(places_in(&path, &text, hits));
    }
    out
}

/// A project's Tailwind: its classes and their completion items, built once per state of
/// its config and stylesheets.
pub(super) struct Tailwind {
    pub classes: brisk_web::tailwind::Classes,
    pub items: Vec<CompletionItem>,
}

/// Per project: when it was last checked, what the setup's files looked like (paths and
/// modification times), and its Tailwind (None: the project does not use it).
type TwEntry = (PathBuf, Instant, u64, Option<Arc<Tailwind>>);
static TAILWIND: Mutex<Vec<TwEntry>> = Mutex::new(Vec::new());

fn setup_stamp(s: &brisk_web::tailwind::Setup) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.version.hash(&mut h);
    for p in s.config.iter().chain(&s.stylesheets).chain(s.package.as_ref().map(|p| p.join("package.json")).as_ref()) {
        p.hash(&mut h);
        std::fs::metadata(p).and_then(|m| m.modified()).ok().hash(&mut h);
    }
    h.finish()
}

fn build_tailwind(setup: &brisk_web::tailwind::Setup) -> Tailwind {
    let theme = brisk_web::tailwind::Theme::load(setup);
    let classes = brisk_web::tailwind::Classes::new(theme);
    let mut items: Vec<CompletionItem> = classes
        .list
        .iter()
        .map(|u| {
            let first = u.css.split("; ").next().unwrap_or_default();
            let detail = if first.len() > 38 { format!("{}…", &first[..first.floor_char_boundary(37)]) } else { first.to_string() };
            CompletionItem {
                label: u.class.clone(),
                insert: u.class.clone(),
                detail,
                kind: if u.color.is_some() { 16 } else { 10 },
                sort: String::new(),
                range: None,
                resolve: None,
                extra: Vec::new(),
                doc: classes.css(&u.class).map(|r| format!("```css\n{r}\n```")).unwrap_or_default(),
            }
        })
        .collect();
    for (v, meaning) in brisk_web::tailwind::variants(&classes.theme) {
        items.push(CompletionItem {
            label: format!("{v}:"),
            insert: format!("{v}:"),
            detail: meaning.clone(),
            kind: 14,
            sort: String::new(),
            range: None,
            resolve: None,
            extra: Vec::new(),
            doc: format!("```css\n{meaning}\n```"),
        });
    }
    Tailwind { classes, items }
}

impl Workspace {
    /// The project's Tailwind, if it uses it: cached, checked again every few seconds and
    /// rebuilt when its config, stylesheets or package changed.
    pub(super) fn tailwind(&mut self, cx: &mut Context<Self>) -> Task<Option<Arc<Tailwind>>> {
        let root = self.root.clone();
        let cached = TAILWIND.lock().ok().and_then(|c| c.iter().find(|e| e.0 == root).cloned());
        if let Some((_, at, _, tw)) = &cached {
            if at.elapsed() < FRESH {
                return Task::ready(tw.clone());
            }
        }
        let files = self.files.clone();
        cx.background_executor().spawn(async move {
            let list = files.map(|f| (*f).clone()).unwrap_or_else(|| brisk_project::FileList::scan(&root));
            let setup = brisk_web::tailwind::detect(&root, &list.files);
            let stamp = setup.as_ref().map_or(0, setup_stamp);
            let tw = match (setup, cached) {
                (None, _) => None,
                (Some(_), Some((_, _, old, Some(tw)))) if old == stamp => Some(tw),
                (Some(s), _) => Some(Arc::new(build_tailwind(&s))),
            };
            if let Ok(mut c) = TAILWIND.lock() {
                c.retain(|e| e.0 != root);
                c.push((root, Instant::now(), stamp, tw.clone()));
            }
            tw
        })
    }

    /// Quick Documentation (Ctrl+Q, hover) on a Tailwind class: the CSS it makes. False when
    /// the caret (or `mouse`) is not on one.
    pub(super) fn css_doc(&mut self, ed: &Entity<Editor>, mouse: Option<(usize, gpui::Point<gpui::Pixels>)>, cx: &mut Context<Self>) -> bool {
        let Some((_, hit, _)) = Self::css_hit(ed, mouse.map(|m| m.0), cx) else { return false };
        if hit.kind != Kind::Class || hit.def {
            return false;
        }
        let task = self.tailwind(cx);
        let ed = ed.clone();
        cx.spawn(async move |this, cx| {
            let Some(tw) = task.await else { return };
            let Some(rule) = tw.classes.css(&hit.name) else {
                return;
            };
            let _ = this.update(cx, |_, cx| {
                let anchor = match mouse {
                    Some((pos, at)) => crate::editor::Anchor::Mouse(pos, at),
                    None => crate::editor::Anchor::Caret,
                };
                ed.update(cx, |e, cx| e.show_doc(&format!("```css\n{rule}\n```"), anchor, cx));
            });
        })
        .detach();
        true
    }

    /// The project's classes, ids and variables: the cached scan when fresh, else a new one
    /// in the background.
    pub(super) fn css_places(&mut self, cx: &mut Context<Self>) -> Task<Places> {
        let root = self.root.clone();
        if let Some((_, at, p)) = CACHE.lock().ok().and_then(|c| c.iter().find(|(r, ..)| *r == root).cloned()) {
            if at.elapsed() < FRESH {
                return Task::ready(p);
            }
        }
        let files = self.files.clone();
        cx.background_executor().spawn(async move {
            let p: Places = Arc::new(scan(&root, files));
            if let Ok(mut c) = CACHE.lock() {
                c.retain(|(r, ..)| *r != root);
                c.push((root, Instant::now(), p.clone()));
            }
            p
        })
    }

    /// The class, id or variable under the caret (or `at`) of a web file, with the file's
    /// own places as the buffer has them now.
    fn css_hit(ed: &Entity<Editor>, at: Option<usize>, cx: &gpui::App) -> Option<(PathBuf, Hit, Vec<Place>)> {
        let e = ed.read(cx);
        let path = e.path.clone()?;
        let kind = css::file_kind(&path)?;
        let text = e.text_string();
        let rope = e.buffer.rope();
        let pos = at.unwrap_or_else(|| e.buffer.primary().head).min(rope.len_chars());
        let byte = rope.char_to_byte(pos);
        let hit = css::hit_at(kind, &text, byte)?;
        let own = places_in(&path, &text, css::hits(kind, &text));
        Some((path, hit, own))
    }

    /// All places of `hit`'s name: the project's, with this file's taken from its buffer.
    fn css_matches(path: &Path, hit: &Hit, own: &[Place], all: &[Place]) -> Vec<Place> {
        let same = |p: &&Place| p.hit.kind == hit.kind && p.hit.name == hit.name;
        let mut v: Vec<Place> = all.iter().filter(|p| p.path != path).filter(same).cloned().collect();
        v.extend(own.iter().filter(same).cloned());
        v.sort_by(|a, b| (&a.path, a.line, a.cols.start).cmp(&(&b.path, b.line, b.cols.start)));
        v
    }

    /// Ctrl+B / Ctrl+Click on a class, id or variable; false when the caret is on none.
    pub(super) fn css_goto(&mut self, ed: &Entity<Editor>, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((path, hit, own)) = Self::css_hit(ed, at, cx) else { return false };
        // On a definition, PyCharm shows the usages.
        if hit.def {
            self.css_show_usages(path, hit, own, window, cx);
            return true;
        }
        let task = self.css_places(cx);
        cx.spawn_in(window, async move |this, cx| {
            let all = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let defs: Vec<Place> = Self::css_matches(&path, &hit, &own, &all).into_iter().filter(|p| p.hit.def).collect();
                let shown = hit.kind.show(&hit.name);
                match defs.as_slice() {
                    [] => this.status = format!("Cannot find declaration of '{shown}'"),
                    [d] => this.navigate_to(NavPos { path: d.path.clone(), line: d.line, col: d.cols.start }, window, cx),
                    _ => {
                        let usages = defs.into_iter().map(|d| (d.path, d.line, d.cols)).collect();
                        this.show_usages(format!("Declarations of '{shown}'"), usages, window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        true
    }

    /// Alt+F7 on a class, id or variable; false when the caret is on none.
    pub(super) fn css_find_usages(&mut self, ed: &Entity<Editor>, at: Option<usize>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((path, hit, own)) = Self::css_hit(ed, at, cx) else { return false };
        self.css_show_usages(path, hit, own, window, cx);
        true
    }

    fn css_show_usages(&mut self, path: PathBuf, hit: Hit, own: Vec<Place>, window: &mut Window, cx: &mut Context<Self>) {
        let task = self.css_places(cx);
        cx.spawn_in(window, async move |this, cx| {
            let all = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let shown = hit.kind.show(&hit.name);
                let uses: Vec<(PathBuf, usize, std::ops::Range<usize>)> =
                    Self::css_matches(&path, &hit, &own, &all).into_iter().filter(|p| !p.hit.def).map(|p| (p.path, p.line, p.cols)).collect();
                if uses.is_empty() {
                    this.status = format!("No usages of '{shown}' found");
                } else {
                    let n = this.show_usages(format!("Usages of '{shown}'"), uses, window, cx);
                    this.status = format!("{n} usage(s) of '{shown}'");
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Completion in a `class` / `className` / `id` value (the project's classes or ids) or
    /// after `var(` (its custom properties); false when the caret is in none.
    pub(super) fn css_name_completion(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) -> bool {
        let (path, text, byte) = {
            let e = ed.read(cx);
            let Some(path) = e.path.clone() else { return false };
            let rope = e.buffer.rope();
            let pos = e.buffer.primary().head.min(rope.len_chars());
            (path, e.text_string(), rope.char_to_byte(pos))
        };
        let Some(kind) = css::file_kind(&path) else { return false };
        let in_style = match kind {
            FileKind::Style { .. } => true,
            FileKind::Page => css::style_blocks(&text).iter().any(|r| r.start <= byte && byte <= r.end),
            FileKind::Script => false,
        };
        // `@apply …` in a stylesheet: Tailwind's classes.
        let stmt_start = text[..byte].rfind([';', '{', '}']).map_or(0, |i| i + 1);
        let applying = in_style && text[stmt_start..byte].trim_start().starts_with("@apply ");
        let (want, start) = if let Some(r) = css::var_word_at(&text, byte).filter(|_| in_style || text[..byte].contains("style")) {
            (Kind::Var, r.start)
        } else if applying {
            let typed_from = text[..byte].rfind(char::is_whitespace).map_or(0, |i| i + 1);
            (Kind::Class, typed_from + text[typed_from..byte].rfind(':').map_or(0, |i| i + 1))
        } else if let Some((k, r)) = css::class_word_at(&text, byte).filter(|_| !in_style) {
            // After a variant (`md:`) the name starts anew.
            let typed = &text[r.start..byte];
            (k, r.start + typed.rfind(':').map_or(0, |i| i + 1))
        } else {
            return false;
        };
        let own = places_in(&path, &text, css::hits(kind, &text));
        let task = self.css_places(cx);
        let tw = (want == Kind::Class).then(|| self.tailwind(cx));
        let ed = ed.clone();
        let root = self.root.clone();
        cx.spawn(async move |_, cx| {
            let all = task.await;
            let tw = match tw {
                Some(t) => t.await,
                None => None,
            };
            let mut seen = std::collections::HashSet::new();
            let mut items: Vec<CompletionItem> = Vec::new();
            for p in all.iter().filter(|p| p.path != path).chain(own.iter()) {
                if !p.hit.def || p.hit.kind != want || !seen.insert(p.hit.name.clone()) {
                    continue;
                }
                let file = p.path.strip_prefix(&root).unwrap_or(&p.path).to_string_lossy().replace('\\', "/");
                items.push(CompletionItem {
                    label: p.hit.name.clone(),
                    insert: p.hit.name.clone(),
                    detail: file,
                    kind: if want == Kind::Var { 6 } else { 7 },
                    sort: String::new(),
                    range: None,
                    resolve: None,
                    extra: Vec::new(),
                    doc: String::new(),
                });
            }
            items.sort_by(|a, b| a.label.cmp(&b.label));
            // The project's own classes first, then Tailwind's.
            if let Some(tw) = tw {
                items.extend(tw.items.iter().filter(|i| !seen.contains(&i.label)).cloned());
            }
            if items.is_empty() {
                return;
            }
            let _ = ed.update(cx, |e, cx| {
                let start = e.buffer.rope().byte_to_char(start.min(e.buffer.rope().len_bytes()));
                // A variable list replaces the property values shown inside `var(`.
                if want == Kind::Var || applying || !e.completion_open() {
                    e.show_path_completion(items, start, cx);
                }
            });
        })
        .detach();
        true
    }

    /// A character typed in a web file: completion of class names or variables as you type.
    pub(super) fn css_typed(&mut self, ed: &Entity<Editor>, c: char, cx: &mut Context<Self>) {
        if ed.read(cx).completion_open() || !ed.read(cx).path.as_deref().is_some_and(|p| css::file_kind(p).is_some()) {
            return;
        }
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '"' | '\'' | '`' | '(' | ':') {
            self.css_name_completion(ed, cx);
        }
    }
}
