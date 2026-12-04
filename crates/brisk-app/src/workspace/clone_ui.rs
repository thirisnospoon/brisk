//! File › Get from Version Control…, as in PyCharm: a URL, the directory to clone into (by
//! default a folder named after the repository next to the recent projects), and, when the
//! GitHub CLI is signed in, the user's repositories with a filter. `git clone --progress`
//! runs in the background with its progress shown and Cancel; the clone then opens as a
//! project (This Window / New Window).

use super::folder_picker_ui::Purpose;
use super::git_merge_ui::{button, dialog_frame};
use super::Workspace;
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use brisk_git::github::GhRepo;
use brisk_git::CloneProgress;
use gpui::prelude::*;
use gpui::{div, px, Context, Entity, FocusHandle, Focusable, KeyDownEvent, ScrollHandle, Window};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How many repositories `gh repo list` returns.
const REPO_LIMIT: usize = 200;

enum Repos {
    Loading,
    Ready(Vec<GhRepo>),
    /// Why there is no list (no gh, not signed in, or under a smoke).
    Unavailable(String),
}

struct Running {
    cancel: Arc<AtomicBool>,
    progress: Arc<Mutex<CloneProgress>>,
}

pub(super) struct CloneDialog {
    url: Entity<Editor>,
    dir: Entity<Editor>,
    filter: Entity<Editor>,
    /// The folder a new clone goes into, with the repository's name added.
    parent: PathBuf,
    /// What the dialog last put into the directory field: once the field differs, the user
    /// typed a directory and the URL no longer changes it.
    dir_auto: String,
    /// The URL at the last change seen (the editor also notifies for caret moves).
    last_url: String,
    repos: Repos,
    selected: usize,
    scroll: ScrollHandle,
    focus: FocusHandle,
    running: Option<Running>,
    error: Option<String>,
}

fn field(text: &str, cx: &mut Context<Workspace>) -> Entity<Editor> {
    cx.new(|cx| {
        let mut e = Editor::scratch(text, cx);
        e.buffer.auto_pairs = false;
        e.is_field = true;
        e
    })
}

/// Where clones go by default: the folder that holds the recent projects (the most common
/// parent), else `~/PycharmProjects` if it exists, else `~/BriskProjects`.
pub(super) fn default_parent(recent: &[PathBuf], home: Option<&Path>) -> PathBuf {
    let mut counts: Vec<(PathBuf, usize)> = Vec::new();
    for p in recent.iter().filter_map(|p| p.parent()) {
        match counts.iter_mut().find(|(q, _)| q == p) {
            Some((_, n)) => *n += 1,
            None => counts.push((p.to_path_buf(), 1)),
        }
    }
    // The first of the most common: recent projects are newest first.
    let best = counts.iter().map(|(_, n)| *n).max();
    if let Some((p, _)) = counts.into_iter().find(|(_, n)| Some(*n) == best) {
        return p;
    }
    let home = home.map(Path::to_path_buf).unwrap_or_default();
    let pycharm = home.join("PycharmProjects");
    if pycharm.is_dir() {
        pycharm
    } else {
        home.join("BriskProjects")
    }
}

impl CloneDialog {
    fn visible(&self, cx: &gpui::App) -> Vec<&GhRepo> {
        let q = self.filter.read(cx).text_string().trim().to_lowercase();
        match &self.repos {
            Repos::Ready(v) => {
                v.iter().filter(|r| q.is_empty() || r.full_name.to_lowercase().contains(&q) || r.description.to_lowercase().contains(&q)).collect()
            }
            _ => Vec::new(),
        }
    }

    fn fields(&self) -> [&Entity<Editor>; 3] {
        [&self.url, &self.dir, &self.filter]
    }
}

impl Workspace {
    pub(super) fn open_clone_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.clone_dialog.is_some() {
            return;
        }
        self.popup = None;
        let recent = super::project_ui::recent_projects();
        let parent = default_parent(&recent, brisk_platform::dirs::home().as_deref());
        let (url, dir, filter) = (field("", cx), field(&parent.to_string_lossy(), cx), field("", cx));
        // The directory follows the URL until the user types one.
        cx.observe(&url, |this, _, cx| this.clone_url_changed(cx)).detach();
        window.focus(&url.read(cx).focus_handle(cx));
        let smoke = crate::smoke::active();
        self.clone_dialog = Some(CloneDialog {
            url,
            dir,
            filter,
            dir_auto: parent.to_string_lossy().into_owned(),
            last_url: String::new(),
            parent,
            repos: if smoke { Repos::Unavailable("GitHub repositories are not listed under a smoke".into()) } else { Repos::Loading },
            selected: 0,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            running: None,
            error: None,
        });
        if !smoke {
            let root = self.root.clone();
            let task = cx.background_executor().spawn(async move {
                match brisk_git::github::Gh::find(&root) {
                    None => Err("Install the GitHub CLI (gh) and run gh auth login to list your GitHub repositories here".to_string()),
                    Some(gh) => gh.repo_list(REPO_LIMIT).map_err(|_| "Run gh auth login to list your GitHub repositories here".to_string()),
                }
            });
            cx.spawn(async move |this, cx| {
                let res = task.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(d) = this.clone_dialog.as_mut() {
                        d.repos = match res {
                            Ok(v) => Repos::Ready(v),
                            Err(e) => Repos::Unavailable(e),
                        };
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn clone_url_changed(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.clone_dialog.as_mut() else { return };
        let url = d.url.read(cx).text_string();
        if url == d.last_url {
            return;
        }
        d.last_url = url.clone();
        d.error = None;
        let dir_text = d.dir.read(cx).text_string();
        if dir_text != d.dir_auto {
            return cx.notify();
        }
        let new = match brisk_git::repo_name(&url) {
            Some(name) => d.parent.join(name),
            None => d.parent.clone(),
        };
        let new = new.to_string_lossy().into_owned();
        if new != dir_text {
            d.dir_auto = new.clone();
            let dir = d.dir.clone();
            dir.update(cx, |e, cx| e.replace_all_text(&new, cx));
        }
        cx.notify();
    }

    /// The folder picker's choice: the clone goes into a folder named after the repository
    /// inside it.
    pub(super) fn clone_dir_chosen(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.clone_dialog.as_mut() else { return };
        d.parent = dir;
        let url = d.url.read(cx).text_string();
        let new = brisk_git::repo_name(&url).map(|n| d.parent.join(n)).unwrap_or_else(|| d.parent.clone()).to_string_lossy().into_owned();
        d.dir_auto = new.clone();
        let field = d.dir.clone();
        field.update(cx, |e, cx| e.replace_all_text(&new, cx));
        window.focus(&field.read(cx).focus_handle(cx));
        cx.notify();
    }

    fn clone_browse(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &self.clone_dialog else { return };
        let typed = PathBuf::from(d.dir.read(cx).text_string().trim());
        // Start at the typed folder's parent when it exists, else at the default parent.
        let start = typed.parent().filter(|p| p.is_dir()).map(Path::to_path_buf).unwrap_or_else(|| d.parent.clone());
        self.open_folder_picker(Purpose::CloneDir, cx);
        if start.is_dir() {
            self.picker_go(start, None, cx);
        }
    }

    fn clone_pick_repo(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(d) = self.clone_dialog.as_mut() else { return };
        let Some(url) = d.visible(cx).get(i).map(|r| r.url.clone()) else { return };
        d.selected = i;
        let field = d.url.clone();
        field.update(cx, |e, cx| e.replace_all_text(&url, cx));
        cx.notify();
    }

    fn close_clone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(r) = self.clone_dialog.as_ref().and_then(|d| d.running.as_ref()) {
            r.cancel.store(true, Ordering::Relaxed);
            return;
        }
        self.clone_dialog = None;
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// Clone: runs git in the background; the dialog shows its progress until it ends.
    pub(super) fn clone_start(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.clone_dialog.as_mut() else { return };
        if d.running.is_some() {
            return;
        }
        let url = d.url.read(cx).text_string().trim().to_string();
        let dir = PathBuf::from(d.dir.read(cx).text_string().trim().trim_matches('"'));
        if url.is_empty() {
            d.error = Some("Enter the URL of the repository".into());
            return cx.notify();
        }
        if !dir.is_absolute() {
            d.error = Some("Enter the full path of the directory".into());
            return cx.notify();
        }
        if let Some(p) = brisk_git::clone_target_problem(&dir) {
            d.error = Some(p);
            return cx.notify();
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Mutex::new(CloneProgress { phase: "Starting".into(), percent: None }));
        d.running = Some(Running { cancel: cancel.clone(), progress: progress.clone() });
        d.error = None;
        let p = progress.clone();
        let target = dir.clone();
        let task = cx.background_executor().spawn(async move {
            brisk_git::clone_repo(&url, &target, &cancel, |step| {
                if let Ok(mut g) = p.lock() {
                    *g = step.clone();
                }
            })
        });
        // The progress line is redrawn a few times a second while git runs.
        let timer_bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| loop {
            timer_bg.timer(Duration::from_millis(150)).await;
            let open = this.update(cx, |this, cx| {
                cx.notify();
                this.clone_dialog.as_ref().is_some_and(|d| d.running.is_some())
            });
            if !open.unwrap_or(false) {
                break;
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| this.clone_finished(res, dir, cx));
        })
        .detach();
        cx.notify();
    }

    fn clone_finished(&mut self, res: brisk_git::Result<()>, dir: PathBuf, cx: &mut Context<Self>) {
        let Some(d) = self.clone_dialog.as_mut() else { return };
        d.running = None;
        match res {
            Ok(()) => {
                self.clone_dialog = None;
                self.show_toast(format!("Cloned into {}", dir.display()), false, cx);
                self.ask_open_where(dir, cx);
            }
            Err(e) => d.error = Some(e.0),
        }
        cx.notify();
    }

    /// Keys of the dialog. False lets a key typed in one of its fields reach the field.
    pub(super) fn clone_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = &self.clone_dialog else { return false };
        let k = &e.keystroke;
        let m = k.modifiers;
        let fields: Vec<Entity<Editor>> = d.fields().into_iter().cloned().collect();
        let focused = fields.iter().position(|f| f.read(cx).focus_handle(cx).is_focused(window));
        let plain = !(m.control || m.alt || m.platform);
        match k.key.as_str() {
            "escape" => self.close_clone(window, cx),
            "enter" if focused == Some(2) && plain && !m.shift => {
                let sel = d.selected;
                self.clone_pick_repo(sel, cx);
                window.focus(&fields[0].read(cx).focus_handle(cx));
            }
            "enter" => self.clone_start(cx),
            "tab" if !m.control && !m.alt => {
                let n = fields.len();
                let next = match focused {
                    Some(i) if m.shift => (i + n - 1) % n,
                    Some(i) => (i + 1) % n,
                    None => 0,
                };
                window.focus(&fields[next].read(cx).focus_handle(cx));
            }
            "up" | "down" if focused == Some(2) || focused.is_none() => {
                let n = d.visible(cx).len();
                if let Some(d) = self.clone_dialog.as_mut() {
                    d.selected = if k.key == "up" { d.selected.saturating_sub(1) } else { (d.selected + 1).min(n.saturating_sub(1)) };
                    d.scroll.scroll_to_item(d.selected);
                }
            }
            _ if focused.is_some() => return false,
            _ => {}
        }
        cx.notify();
        true
    }

    pub(super) fn render_clone_dialog(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        // The folder picker sits in its place while a directory is chosen.
        if self.folder_picker.is_some() {
            return None;
        }
        let d = self.clone_dialog.as_ref()?;
        let label = |t: &'static str| div().w(px(80.)).flex_shrink_0().text_color(Theme::text_muted()).child(t);
        let field_el = |e: &Entity<Editor>, placeholder: &'static str, cx: &gpui::App| {
            let focused = e.read(cx).focus_handle(cx).is_focused(window);
            ui_kit::editor_field(e, placeholder, focused, false, ui_kit::CONTROL_H, cx).flex_1().min_w_0()
        };
        let running = d.running.as_ref().map(|r| r.progress.lock().map(|p| p.clone()).unwrap_or_default());
        let url_row = div().flex().items_center().gap(px(8.)).child(label("URL:")).child(field_el(&d.url, "https://github.com/owner/repository.git", cx));
        let dir_row = div()
            .pt(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(label("Directory:"))
            .child(field_el(&d.dir, "Folder to clone into", cx))
            .child(button("clone-browse", "Browse…", false).on_click(cx.listener(|this, _, _, cx| this.clone_browse(cx))));
        let visible = d.visible(cx);
        let list: gpui::AnyElement = match &d.repos {
            Repos::Loading => div().p(px(8.)).text_color(Theme::text_dim()).child("Loading your GitHub repositories…").into_any_element(),
            Repos::Unavailable(why) => div().p(px(8.)).text_color(Theme::text_dim()).child(why.clone()).into_any_element(),
            Repos::Ready(all) if all.is_empty() => {
                div().p(px(8.)).text_color(Theme::text_dim()).child("No repositories on your GitHub account").into_any_element()
            }
            Repos::Ready(_) => div()
                .id("clone-repos")
                .flex_1()
                .min_h(ui_px(60.))
                .overflow_y_scroll()
                .track_scroll(&d.scroll)
                .children(visible.iter().enumerate().map(|(i, r)| {
                    let on = i == d.selected;
                    div()
                        .id(("clone-repo", i))
                        .h(ui_px(26.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .when(on, |x| x.bg(Theme::selection_row()))
                        .when(!on, |x| x.hover(|s| s.bg(Theme::hover_row())))
                        .child(div().flex_shrink_0().child(r.full_name.clone()))
                        .child(div().flex_1().min_w_0().one_line().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(r.description.clone()))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                                this.clone_pick_repo(i, cx);
                                if e.click_count == 2 {
                                    this.clone_start(cx);
                                }
                            }),
                        )
                }))
                .into_any_element(),
        };
        let github = div()
            .pt(px(12.))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_shrink_0().font_weight(gpui::FontWeight::SEMIBOLD).child("GitHub"))
                    .when(matches!(d.repos, Repos::Ready(_)), |x| x.child(field_el(&d.filter, "Filter repositories", cx))),
            )
            .child(
                div()
                    .id("clone-repos-frame")
                    .flex_1()
                    .min_h(ui_px(60.))
                    .max_h(ui_px(220.))
                    .flex()
                    .flex_col()
                    .border_1()
                    .border_color(Theme::divider())
                    .rounded(px(5.))
                    .p(px(3.))
                    .child(list),
            );
        let status: Option<gpui::AnyElement> = match (&running, &d.error) {
            (Some(p), _) => Some(
                div()
                    .pt(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(match p.percent {
                        Some(n) => format!("Cloning: {} {n}%", p.phase),
                        None => format!("Cloning: {}…", p.phase),
                    }))
                    .child(
                        div()
                            .h(px(4.))
                            .w_full()
                            .rounded(px(2.))
                            .bg(Theme::divider())
                            .child(div().h_full().rounded(px(2.)).bg(Theme::accent()).w(gpui::relative(f32::from(p.percent.unwrap_or(0)) / 100.))),
                    )
                    .into_any_element(),
            ),
            (None, Some(e)) => Some(div().pt(px(10.)).text_size(ui_px(12.)).text_color(Theme::error()).child(e.clone()).into_any_element()),
            (None, None) => None,
        };
        let busy = running.is_some();
        let body = dialog_frame("clone-dialog", 640., "Get from Version Control")
            .track_focus(&d.focus)
            .child(url_row)
            .child(dir_row)
            .child(github)
            .children(status)
            .child(
                div()
                    .pt(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .one_line()
                            .text_size(ui_px(11.))
                            .text_color(Theme::text_dim())
                            .child("Enter clone · Tab next field · ↑↓ repositories · Esc cancel"),
                    )
                    .child(button("clone-cancel", "Cancel", false).on_click(cx.listener(|this, _, w, cx| this.close_clone(w, cx))))
                    .when(!busy, |x| x.child(button("clone-go", "Clone", true).on_click(cx.listener(|this, _, _, cx| this.clone_start(cx))))),
            );
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(40.)).occlude().child(body).into_any_element())
    }
}

#[cfg(feature = "smoke")]
impl Workspace {
    /// The URL and Directory fields of the open dialog.
    pub(super) fn clone_smoke_fields(&self) -> Option<(Entity<Editor>, Entity<Editor>)> {
        self.clone_dialog.as_ref().map(|d| (d.url.clone(), d.dir.clone()))
    }

    pub(super) fn clone_smoke_error(&self) -> Option<String> {
        self.clone_dialog.as_ref().and_then(|d| d.error.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_parent_is_where_projects_live() {
        let recent = vec![PathBuf::from("/w/a"), PathBuf::from("/x/b"), PathBuf::from("/x/c")];
        assert_eq!(default_parent(&recent, None), PathBuf::from("/x"));
        assert_eq!(default_parent(&recent[..1], None), PathBuf::from("/w"));
        let home = std::env::temp_dir().join(format!("brisk-clone-home-{}", std::process::id()));
        assert_eq!(default_parent(&[], Some(&home)), home.join("BriskProjects"));
    }
}
