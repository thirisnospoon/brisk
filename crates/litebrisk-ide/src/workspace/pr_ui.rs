//! Pull Requests tool window (GitHub, through `gh`, see `git::github`): the list on the
//! left (Open / Merged / Closed / All), the selected pull request on the right with its
//! description, reviews and comments (Overview), changed files with their diff and review
//! comments under the lines (Files), and checks (Checks). Checkout puts its branch in the
//! working tree; New creates one from the current branch. Comments, reviews and merging are
//! in `write`.

mod write;

use super::{BottomTool, Workspace};
use crate::editor::Editor;
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit::{self, OneLine, CONTROL_H};
use git::github::{self, CheckState, DiffRow, Gh, NewPr, PrDetail, PrFilter, PrState, PrSummary, ReviewComment};
use gpui::prelude::*;
use gpui::{
    div, px, uniform_list, AnyElement, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, ScrollHandle, ScrollStrategy, SharedString,
    UniformListScrollHandle, Window,
};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// (pull request, file) of the cached diff rows.
type RowsKey = (u64, usize);

/// How many pull requests the list asks for.
const LIMIT: usize = 100;

/// The window as `Workspace` holds it: created on first use.
pub struct Pulls {
    pub focus: FocusHandle,
    model: Option<Entity<PrModel>>,
    /// The project has a GitHub remote (the stripe shows the button only then).
    pub github: bool,
}

impl Pulls {
    pub fn new(root: &Path, cx: &mut Context<Workspace>) -> Self {
        Self { focus: cx.focus_handle(), model: None, github: has_github_remote(root) }
    }

    /// The window's text fields: the New Pull Request form's, then the write bar's.
    pub fn fields(&self, cx: &gpui::App) -> Vec<Entity<Editor>> {
        let mut f = self.create_fields(cx);
        f.extend(self.model.as_ref().and_then(|m| m.read(cx).w.composer()));
        f
    }

    /// The text fields of the New Pull Request form, when it is open.
    fn create_fields(&self, cx: &gpui::App) -> Vec<Entity<Editor>> {
        self.model.as_ref().and_then(|m| m.read(cx).create.as_ref().map(|f| vec![f.title.clone(), f.base.clone(), f.body.clone()])).unwrap_or_default()
    }
}

/// Whether `.git/config` (or a worktree's common one) names a github.com remote. Read from
/// disk, no process: it decides whether the stripe shows the button.
fn has_github_remote(root: &Path) -> bool {
    let dot = root.join(".git");
    let config = if dot.is_dir() {
        dot.join("config")
    } else {
        // A worktree or submodule: `gitdir: <dir>`, whose `commondir` names the main one.
        let Some(dir) = std::fs::read_to_string(&dot).ok().and_then(|s| s.strip_prefix("gitdir:").map(|d| PathBuf::from(d.trim()))) else {
            return false;
        };
        let dir = if dir.is_absolute() { dir } else { root.join(dir) };
        match std::fs::read_to_string(dir.join("commondir")) {
            Ok(c) => {
                let c = PathBuf::from(c.trim());
                if c.is_absolute() { c } else { dir.join(c) }.join("config")
            }
            Err(_) => dir.join("config"),
        }
    };
    std::fs::read_to_string(config).is_ok_and(|c| c.lines().any(|l| l.trim_start().starts_with("url") && l.contains("github.com")))
}

/// What the model asks of the workspace.
pub enum PrEvent {
    Toast(String, bool),
    /// A checkout changed the branch: Git views refresh.
    GitChanged,
    FocusEditor,
    /// The action needs a trusted project (restricted mode): the workspace asks.
    NeedTrust,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PrTab {
    Overview,
    Files,
    Checks,
}

/// The pull request shown on the right; its parts arrive one by one.
struct Shown {
    number: u64,
    detail: Option<PrDetail>,
    threads: Vec<Vec<ReviewComment>>,
    diff: Option<Vec<(String, String)>>,
    error: Option<String>,
}

struct CreateForm {
    title: Entity<Editor>,
    base: Entity<Editor>,
    body: Entity<Editor>,
    draft: bool,
    /// The current branch, and why it cannot be used yet (not pushed).
    head: String,
    blocked: Option<String>,
    error: Option<String>,
    busy: bool,
}

pub struct PrModel {
    root: PathBuf,
    gh: Option<Gh>,
    focus: FocusHandle,
    filter: PrFilter,
    list: Vec<PrSummary>,
    loading: bool,
    error: Option<String>,
    selected: usize,
    list_scroll: UniformListScrollHandle,
    shown: Option<Shown>,
    tab: PrTab,
    file: usize,
    overview_scroll: ScrollHandle,
    diff_scroll: UniformListScrollHandle,
    /// Rows of the selected file's diff, for (pull request, file).
    rows_cache: Option<(RowsKey, Rc<Vec<DiffRow>>)>,
    busy: Option<String>,
    create: Option<CreateForm>,
    generation: u64,
    detail_generation: u64,
    w: write::Writing,
}

impl EventEmitter<PrEvent> for PrModel {}

fn field(text: &str, cx: &mut Context<PrModel>) -> Entity<Editor> {
    cx.new(|cx| {
        let mut e = Editor::scratch(text, cx);
        e.buffer.auto_pairs = false;
        e.is_field = true;
        e
    })
}

fn text_of(e: &Entity<Editor>, cx: &gpui::App) -> String {
    e.read(cx).text_string()
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn state_label(p: &PrSummary) -> (&'static str, gpui::Hsla) {
    match (p.state, p.draft) {
        (PrState::Merged, _) => ("Merged", Theme::accent()),
        (PrState::Closed, _) => ("Closed", Theme::error()),
        (PrState::Open, true) => ("Draft", Theme::text_dim()),
        (PrState::Open, false) => ("Open", Theme::file_added()),
    }
}

fn review_label(r: &str) -> Option<(&'static str, gpui::Hsla)> {
    match r {
        "APPROVED" => Some(("Approved", Theme::file_added())),
        "CHANGES_REQUESTED" => Some(("Changes requested", Theme::error())),
        "REVIEW_REQUIRED" => Some(("Review required", Theme::text_muted())),
        _ => None,
    }
}

impl PrModel {
    fn new(root: PathBuf, focus: FocusHandle) -> Self {
        Self {
            gh: Gh::find(&root),
            root,
            focus,
            filter: PrFilter::Open,
            list: Vec::new(),
            loading: false,
            error: None,
            selected: 0,
            list_scroll: UniformListScrollHandle::new(),
            shown: None,
            tab: PrTab::Overview,
            file: 0,
            overview_scroll: ScrollHandle::new(),
            diff_scroll: UniformListScrollHandle::new(),
            rows_cache: None,
            busy: None,
            create: None,
            generation: 0,
            detail_generation: 0,
            w: write::Writing::default(),
        }
    }

    /// Reads the list again (and the selected pull request).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(gh) = self.gh.clone() else {
            self.error = Some(github::NO_GH.into());
            cx.notify();
            return;
        };
        self.loading = true;
        self.generation += 1;
        let gen = self.generation;
        let filter = self.filter;
        let task = cx.background_executor().spawn(async move { gh.list(filter, LIMIT) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |t, cx| {
                if t.generation != gen {
                    return;
                }
                t.loading = false;
                let keep = t.list.get(t.selected).map(|p| p.number);
                match res {
                    Ok(list) => {
                        t.error = None;
                        t.list = list;
                        t.selected = keep.and_then(|n| t.list.iter().position(|p| p.number == n)).unwrap_or(0);
                        t.shown = None;
                        t.rows_cache = None;
                        t.show_selected(cx);
                    }
                    Err(e) => {
                        t.error = Some(e);
                        t.list.clear();
                        t.shown = None;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn set_filter(&mut self, f: PrFilter, cx: &mut Context<Self>) {
        if self.filter != f {
            self.filter = f;
            self.list.clear();
            self.shown = None;
            self.selected = 0;
            self.refresh(cx);
        }
    }

    /// Loads the selected pull request unless it is the one shown.
    fn show_selected(&mut self, cx: &mut Context<Self>) {
        let Some(number) = self.list.get(self.selected).map(|p| p.number) else {
            self.shown = None;
            return;
        };
        if self.shown.as_ref().is_some_and(|s| s.number == number) {
            return;
        }
        let Some(gh) = self.gh.clone() else { return };
        self.shown = Some(Shown { number, detail: None, threads: Vec::new(), diff: None, error: None });
        self.file = 0;
        self.rows_cache = None;
        self.detail_generation += 1;
        let gen = self.detail_generation;
        let bg = cx.background_executor().clone();
        let (g1, g2, g3) = (gh.clone(), gh.clone(), gh);
        let view = bg.spawn(async move { g1.view(number) });
        let comments = bg.spawn(async move { g2.review_comments(number) });
        let diff = bg.spawn(async move { g3.diff(number) });
        self.load_thread_states(number, cx);
        let fresh = move |t: &PrModel| t.detail_generation == gen && t.shown.as_ref().is_some_and(|s| s.number == number);
        cx.spawn(async move |this, cx| {
            let v = view.await;
            let _ = this.update(cx, |t, cx| {
                if !fresh(t) {
                    return;
                }
                let s = t.shown.as_mut().expect("checked");
                match v {
                    Ok(d) => s.detail = Some(d),
                    Err(e) => s.error = Some(e),
                }
                cx.notify();
            });
            let c = comments.await;
            let _ = this.update(cx, |t, cx| {
                if !fresh(t) {
                    return;
                }
                // Review comments are a bonus: without them (no API access) the rest stays.
                t.shown.as_mut().expect("checked").threads = github::threads(&c.unwrap_or_default());
                t.rows_cache = None;
                cx.notify();
            });
            let d = diff.await;
            let _ = this.update(cx, |t, cx| {
                if !fresh(t) {
                    return;
                }
                let s = t.shown.as_mut().expect("checked");
                match d {
                    Ok(d) => s.diff = Some(d),
                    Err(e) => s.diff = Some(vec![(String::new(), format!("Cannot read the diff: {e}"))]),
                }
                t.rows_cache = None;
                cx.notify();
            });
        })
        .detach();
        self.overview_scroll.set_offset(gpui::point(px(0.), px(0.)));
    }

    fn select(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.list.len() {
            self.selected = i;
            self.list_scroll.scroll_to_item(i, ScrollStrategy::Center);
            self.show_selected(cx);
            cx.notify();
        }
    }

    fn checkout(&mut self, cx: &mut Context<Self>) {
        let (Some(gh), Some(n)) = (self.gh.clone(), self.shown.as_ref().map(|s| s.number)) else { return };
        if self.busy.is_some() {
            return;
        }
        // gh fetches and checks out with plain git: the repository's hooks and filters run.
        if platform::trust::restricted() {
            cx.emit(PrEvent::NeedTrust);
            return;
        }
        self.busy = Some(format!("Checking out #{n}…"));
        let task = cx.background_executor().spawn(async move { gh.checkout(n) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |t, cx| {
                t.busy = None;
                match res {
                    Ok(_) => cx.emit(PrEvent::Toast(format!("Checked out pull request #{n}"), false)),
                    Err(e) => cx.emit(PrEvent::Toast(format!("Cannot check out #{n}: {}", e.lines().last().unwrap_or(&e)), true)),
                }
                cx.emit(PrEvent::GitChanged);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Opens the New Pull Request form, filled from the last commit and the default branch.
    pub fn open_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gh) = self.gh.clone() else {
            cx.emit(PrEvent::Toast(github::NO_GH.into(), true));
            return;
        };
        if self.create.is_none() {
            let (title, base, body) = (field("", cx), field("", cx), cx.new(|cx| Editor::scratch("", cx)));
            self.create = Some(CreateForm { title, base, body, draft: false, head: String::new(), blocked: None, error: None, busy: false });
        }
        let f = self.create.as_ref().expect("just set");
        window.focus(&f.title.read(cx).focus_handle(cx));
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move {
            let repo = git::Repo::discover(&root);
            let status = repo.as_ref().and_then(|r| r.status().ok());
            let message = repo.as_ref().and_then(|r| r.commit_message("HEAD").ok()).unwrap_or_default();
            (status, message, gh.default_branch().unwrap_or_default())
        });
        cx.spawn(async move |this, cx| {
            let (status, message, base) = task.await;
            let _ = this.update(cx, |t, cx| {
                let Some(f) = t.create.as_mut() else { return };
                let branch = status.as_ref().and_then(|s| s.branch.clone()).unwrap_or_default();
                f.head = branch.clone();
                f.blocked = match &status {
                    None => Some("The project is not a Git repository".into()),
                    Some(_) if branch.is_empty() => Some("No branch is checked out (detached HEAD)".into()),
                    Some(_) if branch == base => Some(format!("You are on {base}, the base branch: create a branch for the changes first")),
                    Some(s) if s.upstream.is_none() => Some(format!("{branch} is not on GitHub yet: push it first (Git › Push)")),
                    Some(s) if s.ahead > 0 => Some(format!("{} commit(s) of {branch} are not pushed yet: push them first (Git › Push)", s.ahead)),
                    Some(_) => None,
                };
                let (title, base_f, body) = (f.title.clone(), f.base.clone(), f.body.clone());
                let (subject, rest) = message.trim().split_once('\n').unwrap_or((message.trim(), ""));
                let (subject, rest) = (subject.trim().to_string(), rest.trim().to_string());
                if text_of(&title, cx).trim().is_empty() {
                    title.update(cx, |e, cx| e.replace_all_text(&subject, cx));
                }
                if text_of(&base_f, cx).trim().is_empty() {
                    base_f.update(cx, |e, cx| e.replace_all_text(&base, cx));
                }
                if text_of(&body, cx).trim().is_empty() {
                    body.update(cx, |e, cx| e.replace_all_text(&rest, cx));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn cancel_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.create = None;
        window.focus(&self.focus);
        cx.notify();
    }

    fn submit_create(&mut self, cx: &mut Context<Self>) {
        let Some(gh) = self.gh.clone() else { return };
        let Some(f) = self.create.as_mut() else { return };
        if f.busy || f.blocked.is_some() {
            return;
        }
        let pr = NewPr {
            title: text_of(&f.title, cx).trim().to_string(),
            body: text_of(&f.body, cx),
            base: text_of(&f.base, cx).trim().to_string(),
            draft: f.draft,
        };
        if pr.title.is_empty() {
            f.error = Some("Enter a title".into());
            cx.notify();
            return;
        }
        f.busy = true;
        f.error = None;
        let task = cx.background_executor().spawn(async move { gh.create(&pr) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |t, cx| {
                match res {
                    Ok(url) => {
                        t.create = None;
                        cx.emit(PrEvent::Toast(format!("Created {url}"), false));
                        t.filter = PrFilter::Open;
                        t.selected = 0;
                        t.refresh(cx);
                    }
                    Err(e) => {
                        if let Some(f) = t.create.as_mut() {
                            f.busy = false;
                            f.error = Some(e);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// A key with the list focused and no modifier.
    fn key(&mut self, key: &str, cx: &mut Context<Self>) -> Option<PrEvent> {
        let n = self.list.len();
        match key {
            "up" if n > 0 => self.select(self.selected.saturating_sub(1), cx),
            "down" if n > 0 => self.select((self.selected + 1).min(n - 1), cx),
            "home" if n > 0 => self.select(0, cx),
            "end" if n > 0 => self.select(n - 1, cx),
            "escape" if self.w.compose.is_some() => self.w.compose = None,
            "escape" => return Some(PrEvent::FocusEditor),
            _ => return None,
        }
        None
    }

    fn diff_rows(&mut self) -> Rc<Vec<DiffRow>> {
        let Some(s) = &self.shown else { return Rc::default() };
        let key = (s.number, self.file);
        if let Some((k, rows)) = &self.rows_cache {
            if *k == key {
                return rows.clone();
            }
        }
        let Some((path, text)) = s.diff.as_ref().and_then(|d| d.get(self.file)) else { return Rc::default() };
        let rows = if path.is_empty() {
            Rc::new(vec![DiffRow::Header(text.clone())])
        } else {
            let mut threads: Vec<_> = s.threads.iter().filter(|t| &t[0].path == path).cloned().collect();
            // Comments waiting for the review, under their lines (those on removed lines are
            // counted in the bar only).
            for n in self.pending_here().into_iter().filter(|n| &n.path == path && !n.left) {
                let c =
                    ReviewComment { id: 0, path: n.path, line: Some(n.line), author: "Pending".into(), body: n.body, created: String::new(), reply_to: None };
                threads.push(vec![c]);
            }
            Rc::new(github::diff_rows(text, &threads))
        };
        self.rows_cache = Some((key, rows.clone()));
        rows
    }

    // --- Rendering -------------------------------------------------------------------------

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pill = |f: PrFilter, cx: &mut Context<Self>| {
            let on = self.filter == f;
            div()
                .id(SharedString::from(format!("pr-filter-{}", f.label())))
                .px(px(8.))
                .h(ui_px(22.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .cursor_pointer()
                .text_size(ui_px(12.5))
                .when(on, |d| d.bg(Theme::selection_row()).text_color(Theme::text()))
                .when(!on, |d| d.text_color(Theme::text_muted()).hover(|s| s.bg(Theme::hover_row())))
                .child(f.label())
                .on_click(cx.listener(move |t, _, _, cx| t.set_filter(f, cx)))
        };
        let status = if let Some(b) = &self.busy {
            b.clone()
        } else if self.loading {
            "Loading…".into()
        } else if self.gh.is_some() && self.error.is_none() {
            format!("{} pull request{}", self.list.len(), if self.list.len() == 1 { "" } else { "s" })
        } else {
            String::new()
        };
        ui_kit::tool_header()
            .border_b_1()
            .border_color(Theme::divider())
            .child(ui_kit::tool_title("Pull Requests"))
            .children(PrFilter::ALL.map(|f| pill(f, cx)))
            .child(
                ui_kit::header_action("pr-refresh")
                    .ml(px(4.))
                    .child(crate::icons::ui_icon("rotate-cw", 14., Theme::text_muted()))
                    .tooltip(|_, cx| cx.new(|_| super::Tip("Refresh".into())).into())
                    .on_click(cx.listener(|t, _, _, cx| t.refresh(cx))),
            )
            .child(
                ui_kit::header_action("pr-new")
                    .child(crate::icons::ui_icon("plus", 15., Theme::text_muted()))
                    .tooltip(|_, cx| cx.new(|_| super::Tip("New pull request from the current branch".into())).into())
                    .on_click(cx.listener(|t, _, w, cx| t.open_create(w, cx))),
            )
            .child(div().flex_1().min_w_0().pl(px(8.)).one_line().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(status))
    }

    fn list_row(&self, i: usize, p: &PrSummary, now: u64, cx: &mut Context<Self>) -> AnyElement {
        let sel = i == self.selected;
        let (state, color) = state_label(p);
        div()
            .id(("pr-row", i))
            .tooltip(move |_, cx| cx.new(|_| super::Tip(state.into())).into())
            .w_full()
            .h(ui_px(24.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .when(sel, |d| d.bg(Theme::selection_row()))
            .when(!sel, |d| d.hover(|s| s.bg(Theme::hover_row())))
            .child(crate::icons::ui_icon("git-pull-request", 13., color))
            .child(div().flex_none().text_color(Theme::text_dim()).child(format!("#{}", p.number)))
            .child(div().flex_1().min_w(px(60.)).one_line().text_color(if p.draft { Theme::text_muted() } else { Theme::text() }).child(p.title.clone()))
            // Author and age give way first; the icon's colour carries the state.
            .child(div().flex_shrink().min_w_0().max_w(px(130.)).one_line().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(format!(
                "{}{} · {}",
                if p.draft { "Draft · " } else { "" },
                p.author,
                github::ago_short(&p.updated, now)
            )))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |t, _, w, cx| {
                    w.focus(&t.focus);
                    t.select(i, cx);
                }),
            )
            .into_any_element()
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let body = if let Some(e) = &self.error {
            div().p(px(12.)).text_size(ui_px(12.5)).text_color(Theme::text_muted()).whitespace_normal().child(e.clone()).into_any_element()
        } else if self.list.is_empty() {
            let t = if self.loading { "Loading…".to_string() } else { format!("No {} pull requests", self.filter.label().to_lowercase()) };
            div().p(px(12.)).text_size(ui_px(12.5)).text_color(Theme::text_dim()).child(t).into_any_element()
        } else {
            let now = now();
            uniform_list(
                "pr-rows",
                self.list.len(),
                cx.processor(move |t, range: std::ops::Range<usize>, _w, cx| {
                    let list = t.list.clone();
                    range.filter_map(|i| list.get(i).map(|p| t.list_row(i, p, now, cx))).collect()
                }),
            )
            .size_full()
            .track_scroll(self.list_scroll.clone())
            .into_any_element()
        };
        div()
            .id("pr-list")
            .track_focus(&self.focus)
            .w(gpui::relative(0.38))
            .min_w(px(240.))
            .max_w(px(520.))
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(Theme::divider())
            .text_size(ui_px(13.))
            .child(body)
            .into_any_element()
    }

    fn tab_button(&self, tab: PrTab, label: String, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.tab == tab;
        div()
            .id(SharedString::from(format!("pr-tab-{tab:?}")))
            .h_full()
            .px(px(8.))
            .flex()
            .items_center()
            .cursor_pointer()
            .border_b_2()
            .border_color(if on { Theme::accent() } else { gpui::transparent_black() })
            .text_color(if on { Theme::text() } else { Theme::text_muted() })
            .hover(|s| s.text_color(Theme::text()))
            .child(label)
            .on_click(cx.listener(move |t, _, _, cx| {
                t.tab = tab;
                cx.notify();
            }))
    }

    fn render_detail(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(s) = &self.shown else {
            let t = if self.list.is_empty() { "" } else { "Select a pull request" };
            return div().flex_1().p(px(12.)).text_color(Theme::text_dim()).child(t).into_any_element();
        };
        let summary = s.detail.as_ref().map(|d| d.summary.clone()).or_else(|| self.list.iter().find(|p| p.number == s.number).cloned());
        let Some(p) = summary else { return div().flex_1().into_any_element() };
        let (state, color) = state_label(&p);
        let url = s.detail.as_ref().map(|d| d.url.clone()).unwrap_or_default();
        let checkout_ok = p.state == PrState::Open && self.busy.is_none();
        let header = div()
            .flex_none()
            .px(px(12.))
            .pt(px(8.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .one_line()
                            .text_size(ui_px(14.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(Theme::text())
                            .child(format!("{}  #{}", p.title, p.number)),
                    )
                    .child(
                        ui_kit::button("pr-checkout", "Checkout", checkout_ok, false)
                            .h(ui_px(24.))
                            .tooltip(|_, cx| cx.new(|_| super::Tip("Check out the pull request's branch (gh pr checkout)".into())).into())
                            .when(checkout_ok, |d| d.on_click(cx.listener(|t, _, _, cx| t.checkout(cx)))),
                    )
                    .child(
                        ui_kit::header_action("pr-open-web")
                            .child(crate::icons::ui_icon("external-link", 14., Theme::text_muted()))
                            .tooltip(|_, cx| cx.new(|_| super::Tip("Open on GitHub".into())).into())
                            .when(!url.is_empty(), |d| {
                                d.on_click(move |_, _, cx| {
                                    let _ = crate::links::open_url(cx, &url);
                                })
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(ui_px(12.))
                    .text_color(Theme::text_muted())
                    .child(div().flex_none().px(px(6.)).rounded(px(3.)).border_1().border_color(color).text_color(color).child(state))
                    .when_some(review_label(&p.review), |d, (r, c)| d.child(div().flex_none().text_color(c).child(r)))
                    .when_some(self.merge_chip(), |d, (m, c)| d.child(div().flex_none().text_color(c).child(m)))
                    .child(div().min_w_0().one_line().child(format!("{} wants to merge {} into {}", p.author, p.head, p.base))),
            );
        let (files_n, checks) = match &s.detail {
            Some(d) => (d.files.len().to_string(), {
                let (ok, bad, run) = d.check_counts();
                if d.checks.is_empty() {
                    "Checks".to_string()
                } else if bad > 0 {
                    format!("Checks ✗{bad}")
                } else if run > 0 {
                    format!("Checks ⋯{run}")
                } else {
                    format!("Checks ✓{ok}")
                }
            }),
            None => (String::new(), "Checks".to_string()),
        };
        let comments_n = s.detail.as_ref().map_or(0, |d| d.comments.len() + d.reviews.iter().filter(|r| !r.body.trim().is_empty()).count()) + s.threads.len();
        let tabs = div()
            .flex_none()
            .h(ui_px(28.))
            .px(px(6.))
            .flex()
            .items_end()
            .gap(px(2.))
            .text_size(ui_px(12.5))
            .border_b_1()
            .border_color(Theme::divider())
            .child(self.tab_button(PrTab::Overview, if comments_n > 0 { format!("Overview · {comments_n}") } else { "Overview".into() }, cx))
            .child(self.tab_button(PrTab::Files, format!("Files {files_n}"), cx))
            .child(self.tab_button(PrTab::Checks, checks, cx))
            // Writing, at the right of the tabs so the title keeps the header's width.
            .child(div().flex_1())
            .child(div().h_full().flex().items_center().gap(px(3.)).children(self.header_buttons(p.state, cx)));
        let body = match (&s.error, self.tab) {
            (Some(e), _) => div().p(px(12.)).text_color(Theme::error()).whitespace_normal().child(e.clone()).into_any_element(),
            (None, PrTab::Overview) => self.render_overview(cx),
            (None, PrTab::Files) => self.render_files(cx),
            (None, PrTab::Checks) => self.render_checks(cx),
        };
        let bar = self.render_write_bar(window, cx);
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(header)
            .child(tabs)
            .child(div().flex_1().min_h_0().flex().flex_col().child(body))
            .children(bar)
            .into_any_element()
    }

    fn render_overview(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(s) = &self.shown else { return div().into_any_element() };
        let Some(d) = &s.detail else { return div().p(px(12.)).text_color(Theme::text_dim()).child("Loading…").into_any_element() };
        let now = now();
        let block = |who: String, when: &str, what: Option<(&'static str, gpui::Hsla)>, body: String| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .pt(px(8.))
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .text_size(ui_px(12.))
                        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_color(Theme::text()).child(who))
                        .when_some(what, |d, (w, c)| d.child(div().text_color(c).child(w)))
                        .child(div().text_color(Theme::text_dim()).child(github::ago(when, now))),
                )
                .when(!body.is_empty(), |d| d.child(div().text_color(Theme::text()).whitespace_normal().child(body)))
        };
        let desc = github::plain_body(&d.body);
        let mut col = div()
            .flex()
            .flex_col()
            .px(px(12.))
            .pb(px(12.))
            .text_size(ui_px(13.))
            .child(div().pt(px(8.)).text_color(if desc.is_empty() { Theme::text_dim() } else { Theme::text() }).whitespace_normal().child(if desc.is_empty() {
                "No description provided.".to_string()
            } else {
                desc
            }))
            .child(div().pt(px(6.)).text_size(ui_px(12.)).text_color(Theme::text_dim()).child(format!(
                "{} file{} changed, +{} −{} · opened {}",
                d.files.len(),
                if d.files.len() == 1 { "" } else { "s" },
                d.additions,
                d.deletions,
                github::ago(&d.created, now)
            )));
        // The conversation in time order: comments and reviews (verdicts with or without text).
        let mut items: Vec<(String, AnyElement)> = Vec::new();
        for c in &d.comments {
            items.push((c.created.clone(), block(c.author.clone(), &c.created, None, github::plain_body(&c.body)).into_any_element()));
        }
        for r in &d.reviews {
            let verdict = match r.state.as_str() {
                "APPROVED" => Some(("approved", Theme::file_added())),
                "CHANGES_REQUESTED" => Some(("requested changes", Theme::error())),
                "COMMENTED" if r.body.trim().is_empty() => continue,
                "COMMENTED" => Some(("reviewed", Theme::text_muted())),
                "DISMISSED" => Some(("review dismissed", Theme::text_dim())),
                _ => None,
            };
            items.push((r.submitted.clone(), block(r.author.clone(), &r.submitted, verdict, github::plain_body(&r.body)).into_any_element()));
        }
        items.sort_by(|a, b| a.0.cmp(&b.0));
        if !items.is_empty() {
            col = col
                .child(div().pt(px(12.)).text_size(ui_px(12.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(Theme::text_muted()).child("Conversation"));
            col = col.children(items.into_iter().map(|i| i.1));
        }
        if !s.threads.is_empty() {
            col = col.child(div().pt(px(12.)).text_size(ui_px(12.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(Theme::text_muted()).child(format!(
                "Review comments ({} thread{})",
                s.threads.len(),
                if s.threads.len() == 1 { "" } else { "s" }
            )));
            for t in &s.threads {
                let resolved = self.thread_state(t[0].id).is_some_and(|st| st.resolved);
                let at = match t[0].line {
                    Some(l) => format!("{}:{l}", t[0].path),
                    None => format!("{} (outdated)", t[0].path),
                };
                let (to, author) = (t[0].id, t[0].author.clone());
                // A click opens the thread in the write bar: reply, resolve.
                col = col.child(
                    div()
                        .id(("pr-thread", to))
                        .pt(px(8.))
                        .flex()
                        .gap(px(8.))
                        .cursor_pointer()
                        .text_size(ui_px(12.))
                        .child(div().font_family(mono_font()).text_color(Theme::accent()).hover(|s| s.underline()).child(at))
                        .when(resolved, |d| d.child(div().text_color(Theme::file_added()).child("✓ Resolved")))
                        .tooltip(|_, cx| cx.new(|_| super::Tip("Reply or resolve".into())).into())
                        .on_click(cx.listener(move |t, _, w, cx| t.open_compose(write::Compose::Reply { to, author: author.clone() }, w, cx))),
                );
                for c in t {
                    col = col.child(div().pl(px(10.)).child(block(c.author.clone(), &c.created, None, github::plain_body(&c.body))));
                }
            }
        }
        div().id("pr-overview").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.overview_scroll).child(col).into_any_element()
    }

    fn render_files(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(s) = &self.shown else { return div().into_any_element() };
        let Some(d) = &s.detail else { return div().p(px(12.)).text_color(Theme::text_dim()).child("Loading…").into_any_element() };
        let diff_paths: Vec<String> = s.diff.as_ref().map(|d| d.iter().map(|f| f.0.clone()).collect()).unwrap_or_default();
        // The diff's own order is the files' order (it covers renames and binaries too).
        let files: Vec<(String, u64, u64, usize)> = if diff_paths.is_empty() {
            d.files.iter().map(|f| (f.path.clone(), f.additions, f.deletions, 0)).collect()
        } else {
            diff_paths
                .iter()
                .map(|p| {
                    let f = d.files.iter().find(|f| &f.path == p);
                    (p.clone(), f.map_or(0, |f| f.additions), f.map_or(0, |f| f.deletions), s.threads.iter().filter(|t| &t[0].path == p).count())
                })
                .collect()
        };
        let selected = self.file;
        let list = div()
            .id("pr-files")
            .w(gpui::relative(0.32))
            .min_w(px(160.))
            .max_w(px(360.))
            .h_full()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(Theme::divider())
            .text_size(ui_px(12.5))
            .children(files.into_iter().enumerate().map(|(i, (path, a, del, notes))| {
                let name = path.rsplit('/').next().unwrap_or(&path).to_string();
                let sel = i == selected;
                div()
                    .id(("pr-file", i))
                    .h(ui_px(22.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .when(sel, |d| d.bg(Theme::selection_row()))
                    .when(!sel, |d| d.hover(|s| s.bg(Theme::hover_row())))
                    .child(div().flex_1().min_w_0().one_line().text_color(Theme::text()).child(name))
                    .when(notes > 0, |d| d.child(div().flex_none().text_color(Theme::accent()).child(format!("💬{notes}"))))
                    .child(div().flex_none().text_size(ui_px(11.)).text_color(Theme::file_added()).child(format!("+{a}")))
                    .child(div().flex_none().text_size(ui_px(11.)).text_color(Theme::file_deleted()).child(format!("−{del}")))
                    .tooltip(move |_, cx| cx.new(|_| super::Tip(path.clone().into())).into())
                    .on_click(cx.listener(move |t, _, _, cx| {
                        t.file = i;
                        t.diff_scroll.scroll_to_item(0, ScrollStrategy::Top);
                        cx.notify();
                    }))
            }));
        let diff = if s.diff.is_none() {
            div().flex_1().p(px(12.)).text_color(Theme::text_dim()).child("Loading the diff…").into_any_element()
        } else {
            let rows = self.diff_rows();
            uniform_list(
                "pr-diff",
                rows.len(),
                cx.processor(move |_t, range: std::ops::Range<usize>, _w, cx| {
                    range
                        .filter_map(|i| {
                            let r = rows.get(i)?;
                            let clickable = matches!(r, DiffRow::Line { .. } | DiffRow::Comment { thread: 1.., .. });
                            Some(
                                diff_row(r)
                                    .id(("pr-diff-row", i))
                                    .when(clickable, |d| {
                                        d.cursor_pointer().hover(|s| s.bg(Theme::hover_row())).on_click(cx.listener(move |t, _, w, cx| t.pick_row(i, w, cx)))
                                    })
                                    .into_any_element(),
                            )
                        })
                        .collect()
                }),
            )
            .flex_1()
            .h_full()
            .font_family(mono_font())
            .text_size(ui_px(12.))
            .track_scroll(self.diff_scroll.clone())
            .into_any_element()
        };
        div().flex_1().min_h_0().flex().child(list).child(div().flex_1().min_w_0().h_full().flex().child(diff)).into_any_element()
    }

    fn render_checks(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(s) = &self.shown else { return div().into_any_element() };
        let Some(d) = &s.detail else { return div().p(px(12.)).text_color(Theme::text_dim()).child("Loading…").into_any_element() };
        if d.checks.is_empty() {
            return div().p(px(12.)).text_color(Theme::text_dim()).child("No checks").into_any_element();
        }
        div()
            .id("pr-checks")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .text_size(ui_px(12.5))
            .children(d.checks.iter().enumerate().map(|(i, c)| {
                let (mark, color) = match c.state {
                    CheckState::Pass => ("✓", Theme::file_added()),
                    CheckState::Fail => ("✗", Theme::error()),
                    CheckState::Pending => ("●", Theme::warning()),
                    CheckState::Skipped => ("–", Theme::text_dim()),
                };
                let url = c.url.clone();
                div()
                    .id(("pr-check", i))
                    .h(ui_px(22.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(!url.is_empty(), |d| {
                        d.cursor_pointer().hover(|s| s.bg(Theme::hover_row())).on_click(move |_, _, cx| {
                            let _ = crate::links::open_url(cx, &url);
                        })
                    })
                    .child(div().flex_none().w(px(12.)).text_color(color).child(mark))
                    .child(div().flex_1().min_w_0().one_line().text_color(Theme::text()).child(c.name.clone()))
                    .when(!c.workflow.is_empty(), |d| {
                        d.child(div().flex_none().max_w(px(200.)).one_line().text_color(Theme::text_dim()).child(c.workflow.clone()))
                    })
            }))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|_, _, _, _| {}))
            .into_any_element()
    }

    fn render_create(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(f) = &self.create else { return div().into_any_element() };
        let focused = |e: &Entity<Editor>| e.read(cx).focus_handle(cx).is_focused(window);
        let label = |t: &'static str| div().flex_none().w(px(46.)).text_size(ui_px(12.5)).text_color(Theme::text_muted()).child(t);
        let can = !f.busy && f.blocked.is_none();
        let draft = f.draft;
        div()
            .id("pr-create")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .px(px(12.))
            .py(px(8.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().text_size(ui_px(14.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(Theme::text()).child("New Pull Request"))
                    .child(div().flex_1().min_w_0().one_line().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(if f.head.is_empty() {
                        String::new()
                    } else {
                        format!("from {} · Ctrl+Enter creates, Esc cancels", f.head)
                    }))
                    // In the header, so they stay in view in a low window.
                    .child(
                        ui_kit::button("pr-create-go", if f.busy { "Creating…" } else { "Create" }, can, true)
                            .h(ui_px(24.))
                            .when(can, |d| d.on_click(cx.listener(|t, _, _, cx| t.submit_create(cx)))),
                    )
                    .child(ui_kit::button("pr-create-cancel", "Cancel", true, false).h(ui_px(24.)).on_click(cx.listener(|t, _, w, cx| t.cancel_create(w, cx)))),
            )
            .when_some(f.blocked.clone(), |d, b| d.child(div().text_size(ui_px(12.5)).text_color(Theme::warning()).whitespace_normal().child(b)))
            .when_some(f.error.clone(), |d, e| d.child(div().text_size(ui_px(12.5)).text_color(Theme::error()).whitespace_normal().child(e)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(label("Title"))
                    .child(ui_kit::editor_field(&f.title, "Title", focused(&f.title), false, CONTROL_H, cx).flex_1()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(label("Base"))
                    .child(ui_kit::editor_field(&f.base, "Default branch", focused(&f.base), false, CONTROL_H, cx).w(px(220.)))
                    .child(
                        div()
                            .id("pr-draft")
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .cursor_pointer()
                            .text_size(ui_px(12.5))
                            .text_color(Theme::text())
                            .child(
                                div()
                                    .size(ui_px(14.))
                                    .rounded(px(3.))
                                    .border_1()
                                    .border_color(if draft { Theme::accent() } else { Theme::text_dim() })
                                    .when(draft, |d| d.bg(Theme::accent()))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(ui_px(10.))
                                    .text_color(gpui::white())
                                    .when(draft, |d| d.child("✓")),
                            )
                            .child("Draft")
                            .on_click(cx.listener(|t, _, _, cx| {
                                if let Some(f) = t.create.as_mut() {
                                    f.draft = !f.draft;
                                }
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .h(ui_px(88.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(if focused(&f.body) { Theme::accent() } else { Theme::divider() })
                    .bg(Theme::editor_bg())
                    .overflow_hidden()
                    .font_family(mono_font())
                    .child(f.body.clone()),
            )
            .into_any_element()
    }
}

fn diff_row(r: &DiffRow) -> gpui::Div {
    let num =
        |n: Option<u32>| div().flex_none().w(px(40.)).pr(px(6.)).text_right().text_color(Theme::text_dim()).child(n.map(|n| n.to_string()).unwrap_or_default());
    let row = div().w_full().h(ui_px(20.)).flex().items_center().whitespace_nowrap().overflow_hidden();
    match r {
        DiffRow::Header(t) => row.px(px(8.)).bg(Theme::diff_modified_bg()).text_color(Theme::text_muted()).child(t.clone()),
        DiffRow::Line { kind, old, new, text } => {
            let bg = match kind {
                '+' => Some(Theme::diff_added_bg()),
                '-' => Some(Theme::diff_deleted_bg()),
                _ => None,
            };
            row.when_some(bg, |d, bg| d.bg(bg))
                .child(num(*old))
                .child(num(*new))
                .child(div().flex_none().w(px(14.)).text_color(Theme::text_dim()).child(kind.to_string()))
                .child(div().text_color(Theme::text()).child(text.replace('\t', "    ")))
        }
        DiffRow::Comment { author, body, reply, thread } => row
            .pl(px(if *reply { 112. } else { 94. }))
            .pr(px(8.))
            .gap(px(6.))
            .bg(Theme::panel())
            .font_family(crate::theme::ui_font())
            // Pending (not sent yet) comments in the warning colour.
            .child(div().flex_none().text_color(if *thread == 0 { Theme::warning() } else { Theme::accent() }).child(if *reply { "↳" } else { "💬" }))
            .child(div().flex_none().font_weight(gpui::FontWeight::SEMIBOLD).text_color(Theme::text()).child(author.clone()))
            .child(div().min_w_0().one_line().text_color(Theme::text()).child(body.clone())),
    }
}

impl Render for PrModel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let right = if self.create.is_some() { self.render_create(window, cx) } else { self.render_detail(window, cx) };
        div()
            .id("pr-window")
            .size_full()
            .flex()
            .flex_col()
            .child(self.render_toolbar(cx))
            .child(div().flex_1().min_h_0().flex().child(self.render_list(cx)).child(right))
    }
}

impl Workspace {
    fn pr_model(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<PrModel> {
        if let Some(m) = &self.pulls.model {
            return m.clone();
        }
        let m = cx.new(|_| PrModel::new(self.root.clone(), self.pulls.focus.clone()));
        cx.subscribe_in(&m, window, |this, _, ev, window, cx| this.on_pr_event(ev, window, cx)).detach();
        self.pulls.model = Some(m.clone());
        m
    }

    fn on_pr_event(&mut self, ev: &PrEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            PrEvent::Toast(m, err) => self.show_toast(m.clone(), *err, cx),
            PrEvent::GitChanged => self.refresh_git_now(cx),
            PrEvent::FocusEditor => self.focus_editor(window, cx),
            PrEvent::NeedTrust => {
                self.require_trust(cx);
            }
        }
        cx.notify();
    }

    /// The tool window button and View › Tool Windows › Pull Requests.
    pub(super) fn toggle_pull_requests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.pr_model(window, cx);
        self.toggle_bottom(BottomTool::PullRequests, window, cx);
        if self.bottom == Some(BottomTool::PullRequests) {
            m.update(cx, |m, cx| m.refresh(cx));
            window.focus(&self.pulls.focus);
        }
        cx.notify();
    }

    /// Git › View Pull Requests: opens the window (never closes it).
    pub(super) fn view_pull_requests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bottom != Some(BottomTool::PullRequests) {
            self.toggle_pull_requests(window, cx);
        } else {
            window.focus(&self.pulls.focus);
        }
    }

    /// Git › Create Pull Request…: the window with the New Pull Request form.
    pub(super) fn create_pull_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.view_pull_requests(window, cx);
        if let Some(m) = self.pulls.model.clone() {
            m.update(cx, |m, cx| m.open_create(window, cx));
        }
    }

    pub(super) fn pr_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(m) = self.pulls.model.clone() else { return false };
        let k = &e.keystroke;
        let mods = &k.modifiers;
        // The write bar: Ctrl+Enter asks (and on the question, sends), Esc goes back.
        if m.read(cx).w.composer().is_some_and(|c| c.read(cx).focus_handle(cx).is_focused(window)) {
            if k.key == "enter" && mods.control {
                m.update(cx, |m, cx| m.primary(cx));
                return true;
            }
            if k.key == "escape" && !mods.control && !mods.alt && !mods.shift {
                m.update(cx, |m, cx| m.close_compose(window, cx));
                return true;
            }
            return false;
        }
        // The New Pull Request form: Ctrl+Enter creates, Esc cancels, Tab moves on.
        let fields = self.pulls.create_fields(cx);
        if let Some(i) = fields.iter().position(|f| f.read(cx).focus_handle(cx).is_focused(window)) {
            if k.key == "enter" && mods.control {
                m.update(cx, |m, cx| m.submit_create(cx));
                return true;
            }
            if k.key == "escape" && !mods.control && !mods.alt && !mods.shift {
                m.update(cx, |m, cx| m.cancel_create(window, cx));
                return true;
            }
            if k.key == "tab" && !mods.control && !mods.alt {
                let next = if mods.shift { (i + fields.len() - 1) % fields.len() } else { (i + 1) % fields.len() };
                window.focus(&fields[next].read(cx).focus_handle(cx));
                cx.notify();
                return true;
            }
            if k.key == "enter" && i < 2 {
                // Enter in a one-line field: on to the next one.
                window.focus(&fields[i + 1].read(cx).focus_handle(cx));
                cx.notify();
                return true;
            }
            return false;
        }
        if !self.pulls.focus.is_focused(window) || mods.control || mods.alt || mods.platform {
            return false;
        }
        match m.update(cx, |m, cx| m.key(&k.key, cx)) {
            Some(ev) => {
                self.on_pr_event(&ev, window, cx);
                true
            }
            None => matches!(k.key.as_str(), "up" | "down" | "home" | "end"),
        }
    }

    pub(super) fn render_pull_requests(&self) -> AnyElement {
        match &self.pulls.model {
            Some(m) => m.clone().into_any_element(),
            None => div().into_any_element(),
        }
    }

    /// `LITEBRISK_IDE_SMOKE_PULLS=1|hold` on a folder whose `origin` is a GitHub repository with pull
    /// requests (no commits needed): opens the window, waits for the list and the first pull
    /// request, goes through the tabs, then the New Pull Request form (not submitted: the
    /// folder has no branch on GitHub, so it is blocked). Exits with 1 on a failure.
    #[cfg(feature = "smoke")]
    pub(super) fn pulls_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use keymap::Action;
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_PULLS").as_deref() == Ok("hold");
        let tab = std::env::var("LITEBRISK_IDE_SMOKE_PULLS_TAB").unwrap_or_default();
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(std::time::Duration::from_millis(ms));
            let fail = |what: String| {
                eprintln!("smoke-pulls: FAIL {what}");
                std::process::exit(1);
            };
            pause(300).await;
            let _ = this.update_in(cx, |this, window, cx| this.dispatch(Action::ViewPullRequests, window, cx));
            let model = |this: &Workspace| this.pulls.model.clone();
            let mut ok = false;
            for _ in 0..300 {
                pause(100).await;
                let ready = this
                    .update(cx, |this, cx| {
                        model(this).is_some_and(|m| {
                            let m = m.read(cx);
                            m.error.is_some() || m.shown.as_ref().is_some_and(|s| s.detail.is_some() && s.diff.is_some())
                        })
                    })
                    .unwrap_or(false);
                if ready {
                    ok = true;
                    break;
                }
            }
            let report = this
                .update(cx, |this, cx| {
                    let m = model(this)?;
                    let m = m.read(cx);
                    Some((
                        m.error.clone(),
                        m.list.len(),
                        m.shown.as_ref().and_then(|s| s.detail.as_ref().map(|d| (d.summary.number, d.files.len(), d.checks.len()))),
                    ))
                })
                .ok()
                .flatten();
            eprintln!("smoke-pulls: list -> {report:?}");
            match &report {
                Some((None, n, Some(_))) if ok && *n > 0 => eprintln!("smoke-pulls: ok list and detail"),
                _ => fail(format!("list or detail not loaded: {report:?}")),
            }
            for t in [PrTab::Files, PrTab::Checks, PrTab::Overview] {
                let _ = this.update(cx, |this, cx| {
                    if let Some(m) = model(this) {
                        m.update(cx, |m, cx| {
                            m.tab = t;
                            cx.notify();
                        });
                    }
                });
                pause(300).await;
            }
            let rows = this.update(cx, |this, cx| model(this).map(|m| m.update(cx, |m, _| m.diff_rows().len()))).ok().flatten();
            eprintln!("smoke-pulls: diff rows of the first file -> {rows:?}");
            // Down selects the next one.
            let _ = this.update_in(cx, |this, window, cx| {
                window.focus(&this.pulls.focus);
                this.smoke_press("down", window, cx);
            });
            pause(200).await;
            let sel = this.update(cx, |this, cx| model(this).map(|m| m.read(cx).selected)).ok().flatten();
            if sel != Some(1) && report.as_ref().is_some_and(|r| r.1 > 1) {
                fail(format!("Down did not select the next pull request: {sel:?}"));
            }
            let _ = this.update_in(cx, |this, window, cx| this.dispatch(Action::CreatePullRequest, window, cx));
            pause(4000).await;
            let form = this
                .update(cx, |this, cx| model(this).and_then(|m| m.read(cx).create.as_ref().map(|f| (f.head.clone(), f.blocked.clone(), text_of(&f.base, cx)))))
                .ok()
                .flatten();
            eprintln!("smoke-pulls: create form -> {form:?}");
            match &form {
                Some((_, Some(_), base)) if !base.is_empty() => eprintln!("smoke-pulls: ok create form (blocked, base {base})"),
                _ => fail(format!("create form: {form:?}")),
            }
            // A screenshot of the requested tab, else the form.
            if !tab.is_empty() {
                let _ = this.update_in(cx, |this, window, cx| {
                    if let Some(m) = model(this) {
                        m.update(cx, |m, cx| {
                            m.cancel_create(window, cx);
                            // The first one (the newest) usually has checks.
                            m.select(0, cx);
                            m.tab = match tab.as_str() {
                                "files" => PrTab::Files,
                                "checks" => PrTab::Checks,
                                _ => PrTab::Overview,
                            };
                        });
                    }
                });
            }
            // The write bar up to the question for each step; nothing is sent.
            if let Ok(steps) = std::env::var("LITEBRISK_IDE_SMOKE_PULLS_WRITE") {
                let _ = this.update_in(cx, |this, window, cx| {
                    if let Some(m) = model(this) {
                        m.update(cx, |m, cx| {
                            m.cancel_create(window, cx);
                            m.select(0, cx);
                        });
                    }
                });
                for _ in 0..200 {
                    pause(100).await;
                    let ready = this
                        .update(cx, |this, cx| model(this).is_some_and(|m| m.read(cx).shown.as_ref().is_some_and(|s| s.detail.is_some() && s.diff.is_some())))
                        .unwrap_or(false);
                    if ready {
                        break;
                    }
                }
                for step in steps.split(',').map(str::trim) {
                    let r =
                        this.update_in(cx, |this, window, cx| model(this).map(|m| m.update(cx, |m, cx| m.smoke_write_step(step, window, cx)))).ok().flatten();
                    let r = r.unwrap_or_default();
                    let ok = match step {
                        "comment" => r.contains("Post this comment on #"),
                        "line" => r.contains("pending 1"),
                        "review" => r.contains("question \"Request changes on #") && r.contains("with 1 line comment"),
                        "merge" => r.contains("Some(Merge)"),
                        "merge-ask" => r.contains("question \"") || r.contains("pending"),
                        _ => true,
                    };
                    eprintln!("smoke-pulls: write {step} {} -> {r}", if ok { "ok" } else { "FAIL" });
                    pause(2500).await;
                }
            }
            eprintln!("smoke-pulls: done");
            if !hold {
                std::process::exit(0);
            }
        })
        .detach();
    }
}
