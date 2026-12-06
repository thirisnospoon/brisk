//! Interactive rebase, as in PyCharm: Git log › right click › Interactively Rebase from
//! Here… lists the commits from that one to HEAD (oldest at the top) with an action each
//! (Pick, Reword, Edit, Squash, Fixup, Drop), reorders them with `Alt+↑/↓`, and runs the
//! prepared rebase (`brisk_git::Repo::rebase_interactive`). While a rebase is stopped, VCS
//! Operations offers Continue Rebase, Skip Commit and Abort Rebase.

use super::git_merge_ui::{button, dialog_frame};
use super::git_ui::fmt_time;
use super::Workspace;
use crate::editor::Editor;
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit::OneLine as _;
use brisk_git::{RebaseAction, RebaseCommit, RebaseOutcome, RebaseRange, RebaseStep};
use brisk_keymap::Action;
use gpui::prelude::*;
use gpui::{div, px, Context, Entity, FocusHandle, Focusable, KeyDownEvent, ScrollHandle, Window};

struct Row {
    commit: RebaseCommit,
    action: RebaseAction,
    /// The message typed for this row's group (it heads one); `None`: the default.
    custom: Option<String>,
}

pub(super) struct RebaseDialog {
    base: Option<String>,
    branch: Option<String>,
    /// HEAD when the commits were read: Start refuses if it has moved since.
    head: String,
    rows: Vec<Row>,
    selected: usize,
    /// Tracked files have uncommitted changes: Start stashes them (`--autostash`).
    dirty: bool,
    /// The message editor, holding the message of the group headed by this commit.
    message: Entity<Editor>,
    editing: Option<String>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    error: Option<String>,
}

impl RebaseDialog {
    /// The row a squash / fixup row melds into (the nearest kept row above it), or the row
    /// itself when it is kept; `None` for a dropped row or a meld with nothing above.
    fn head_of(&self, i: usize) -> Option<usize> {
        if self.rows.get(i)?.action == RebaseAction::Drop {
            return None;
        }
        (0..=i).rev().find(|&j| !matches!(self.rows[j].action, RebaseAction::Drop) && !self.rows[j].action.melds())
    }

    /// The rows melded into the head `h`, in order.
    fn members(&self, h: usize) -> Vec<usize> {
        let mut v = Vec::new();
        for (j, r) in self.rows.iter().enumerate().skip(h + 1) {
            match r.action {
                RebaseAction::Drop => {}
                a if a.melds() => v.push(j),
                _ => break,
            }
        }
        v
    }

    /// The group of `h` gets a message of its own: a Reword, or a group with a Squash.
    fn needs_message(&self, h: usize) -> bool {
        self.rows[h].action == RebaseAction::Reword || self.members(h).iter().any(|&j| self.rows[j].action == RebaseAction::Squash)
    }

    /// What the group of `h` would get without typing: its messages combined, Fixups left out.
    fn default_message(&self, h: usize) -> String {
        let mut parts = vec![(self.rows[h].commit.message.as_str(), RebaseAction::Pick)];
        parts.extend(self.members(h).into_iter().map(|j| (self.rows[j].commit.message.as_str(), self.rows[j].action)));
        brisk_git::combined_message(&parts)
    }

    fn message_of(&self, h: usize) -> String {
        self.rows[h].custom.clone().unwrap_or_else(|| self.default_message(h))
    }

    /// The head whose message the editor shows for the selected row.
    fn message_target(&self) -> Option<usize> {
        self.head_of(self.selected).filter(|&h| self.needs_message(h))
    }

    /// Keeps what was typed in the editor with its row.
    fn store_message(&mut self, cx: &gpui::App) {
        let Some(hash) = self.editing.clone() else { return };
        let Some(h) = self.rows.iter().position(|r| r.commit.hash == hash) else { return };
        let text = self.message.read(cx).text_string();
        self.rows[h].custom = (text.trim_end() != self.default_message(h).trim_end()).then_some(text);
    }

    /// Puts the message of the selected row's group into the editor.
    fn load_message(&mut self, cx: &mut gpui::App) {
        let target = self.message_target();
        let hash = target.map(|h| self.rows[h].commit.hash.clone());
        if hash == self.editing {
            return;
        }
        self.editing = hash;
        if let Some(h) = target {
            let text = self.message_of(h);
            self.message.update(cx, |e, cx| e.replace_all_text(&text, cx));
        }
    }

    /// The todo for the library, oldest first.
    fn steps(&self) -> Vec<RebaseStep> {
        (0..self.rows.len())
            .map(|i| {
                let r = &self.rows[i];
                let message = (self.head_of(i) == Some(i) && self.needs_message(i))
                    .then(|| self.message_of(i))
                    .filter(|m| self.rows[i].action != RebaseAction::Reword || !self.members(i).is_empty() || m.trim_end() != r.commit.message.trim_end());
                RebaseStep { hash: r.commit.hash.clone(), action: r.action, message }
            })
            .collect()
    }

    fn pushed(&self) -> usize {
        self.rows.iter().filter(|r| r.commit.pushed).count()
    }
}

fn action_color(a: RebaseAction) -> gpui::Hsla {
    match a {
        RebaseAction::Pick => Theme::text_muted(),
        RebaseAction::Reword | RebaseAction::Edit => Theme::accent(),
        RebaseAction::Squash | RebaseAction::Fixup => Theme::file_added(),
        RebaseAction::Drop => Theme::error(),
    }
}

/// The key that sets each action in the list (as git's todo letters).
fn action_key(key: &str) -> Option<RebaseAction> {
    Some(match key {
        "p" => RebaseAction::Pick,
        "r" => RebaseAction::Reword,
        "e" => RebaseAction::Edit,
        "s" => RebaseAction::Squash,
        "f" => RebaseAction::Fixup,
        "d" | "delete" => RebaseAction::Drop,
        _ => return None,
    })
}

impl Workspace {
    /// Git log › Interactively Rebase from Here…: reads the commits off the UI thread and
    /// opens the dialog, or says why it cannot.
    pub(super) fn open_rebase(&mut self, from: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repo) = self.git(cx).map(|g| g.repo.clone()) else { return };
        let task = cx.background_executor().spawn(async move { repo.rebase_range(&from) });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok(range) => this.show_rebase_dialog(range, window, cx),
                Err(e) => this.show_toast(format!("Cannot rebase: {e}"), true, cx),
            });
        })
        .detach();
    }

    fn show_rebase_dialog(&mut self, range: RebaseRange, window: &mut Window, cx: &mut Context<Self>) {
        if range.commits.is_empty() {
            return self.show_toast("There are no commits to rebase".into(), false, cx);
        }
        let message = cx.new(|cx| {
            let mut e = Editor::scratch("", cx);
            e.buffer.auto_pairs = false;
            e
        });
        let focus = cx.focus_handle();
        window.focus(&focus);
        let rows = range.commits.into_iter().map(|commit| Row { commit, action: RebaseAction::Pick, custom: None }).collect();
        self.rebase_dialog = Some(RebaseDialog {
            base: range.base,
            branch: range.branch,
            head: range.head,
            rows,
            selected: 0,
            dirty: range.dirty,
            message,
            editing: None,
            focus,
            scroll: ScrollHandle::new(),
            error: None,
        });
        cx.notify();
    }

    fn rebase_select(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(mut d) = self.rebase_dialog.take() else { return };
        d.store_message(cx);
        d.selected = i.min(d.rows.len().saturating_sub(1));
        d.scroll.scroll_to_item(d.selected);
        d.load_message(cx);
        self.rebase_dialog = Some(d);
        cx.notify();
    }

    fn rebase_set_action(&mut self, a: RebaseAction, cx: &mut Context<Self>) {
        let Some(mut d) = self.rebase_dialog.take() else { return };
        d.store_message(cx);
        let i = d.selected;
        d.rows[i].action = a;
        d.error = None;
        // A message typed for a group that no longer needs one is dropped with it.
        d.editing = None;
        d.load_message(cx);
        self.rebase_dialog = Some(d);
        cx.notify();
    }

    fn rebase_move(&mut self, up: bool, cx: &mut Context<Self>) {
        let Some(mut d) = self.rebase_dialog.take() else { return };
        d.store_message(cx);
        let i = d.selected;
        let j = if up { i.checked_sub(1) } else { (i + 1 < d.rows.len()).then_some(i + 1) };
        if let Some(j) = j {
            d.rows.swap(i, j);
            d.selected = j;
            d.scroll.scroll_to_item(j);
            d.error = None;
        }
        d.editing = None;
        d.load_message(cx);
        self.rebase_dialog = Some(d);
        cx.notify();
    }

    fn close_rebase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rebase_dialog = None;
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// Start Rebasing: checks the plan, closes the dialog and runs git in the background.
    /// Conflicts open the Conflicts dialog through the refresh that follows.
    fn rebase_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut d) = self.rebase_dialog.take() else { return };
        d.store_message(cx);
        let steps = d.steps();
        if let Err(e) = brisk_git::rebase_todo(&steps) {
            d.error = Some(e.0);
            self.rebase_dialog = Some(d);
            return cx.notify();
        }
        let (base, head, branch, autostash) = (d.base.clone(), d.head.clone(), d.branch.clone(), d.dirty);
        self.focus_editor(window, cx);
        self.save_all(cx);
        let started = self.git_op_with(
            "Rebase",
            move |r| match r.rebase_interactive(base.as_deref(), &head, branch.as_deref(), &steps, autostash) {
                Ok(RebaseOutcome::Done(m)) | Ok(RebaseOutcome::Stopped(m)) => (Ok(m), ()),
                Err(e) => (Err(e), ()),
            },
            |_, _, _, _| {},
            cx,
        );
        if !started {
            self.rebase_dialog = Some(d);
        }
        cx.notify();
    }

    /// Continue Rebase, Skip Commit, Abort Rebase (VCS Operations and the Git menu), and Get
    /// from Version Control. True when `action` is one of them.
    pub(super) fn vcs_dialog_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let run = |r: &brisk_git::Repo, a: Action| -> brisk_git::Result<String> {
            match a {
                Action::ContinueRebase => r.rebase_continue().map(|o| match o {
                    RebaseOutcome::Done(m) | RebaseOutcome::Stopped(m) => m,
                }),
                Action::SkipRebaseCommit => r.rebase_skip().map(|o| match o {
                    RebaseOutcome::Done(m) | RebaseOutcome::Stopped(m) => m,
                }),
                _ => r.rebase_abort(),
            }
        };
        let title = match action {
            Action::ContinueRebase => "Continue Rebase",
            Action::SkipRebaseCommit => "Skip Commit",
            Action::AbortRebase => "Abort Rebase",
            Action::GetFromVcs => {
                self.open_clone_dialog(window, cx);
                return true;
            }
            _ => return false,
        };
        if self.git(cx).is_some_and(|g| g.status.rebase.is_none()) {
            self.show_toast("No rebase is in progress".into(), false, cx);
            return true;
        }
        self.save_all(cx);
        self.git_op(title, move |r| run(r, action), |_, _| {}, cx);
        true
    }

    /// The rows VCS Operations adds while a rebase is stopped.
    pub(super) fn rebase_popup_actions(&self, cx: &gpui::App) -> Vec<Action> {
        if self.git(cx).is_some_and(|g| g.status.rebase.is_some()) {
            vec![Action::ContinueRebase, Action::SkipRebaseCommit, Action::AbortRebase]
        } else {
            Vec::new()
        }
    }

    /// Keys of the open dialog. True when handled; false lets a key typed in the message
    /// editor reach it.
    pub(super) fn rebase_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = &self.rebase_dialog else { return false };
        let k = &e.keystroke;
        let m = k.modifiers;
        let key = k.key.as_str();
        let in_message = d.message.read(cx).focus_handle(cx).is_focused(window);
        let shown = d.message_target().is_some();
        if key == "enter" && m.control {
            self.rebase_start(window, cx);
            return true;
        }
        if in_message {
            match key {
                "escape" | "tab" if !m.control && !m.alt => {
                    let f = d.focus.clone();
                    window.focus(&f);
                    cx.notify();
                    true
                }
                _ => false,
            }
        } else {
            let sel = d.selected;
            match key {
                "escape" => self.close_rebase(window, cx),
                "up" if m.alt => self.rebase_move(true, cx),
                "down" if m.alt => self.rebase_move(false, cx),
                "up" => self.rebase_select(sel.saturating_sub(1), cx),
                "down" => self.rebase_select(sel + 1, cx),
                "home" => self.rebase_select(0, cx),
                "end" => self.rebase_select(usize::MAX, cx),
                "enter" => self.rebase_start(window, cx),
                "tab" if shown => {
                    let f = d.message.read(cx).focus_handle(cx);
                    window.focus(&f);
                    cx.notify();
                }
                _ if !(m.control || m.alt || m.platform) => {
                    if let Some(a) = action_key(key) {
                        self.rebase_set_action(a, cx);
                    }
                }
                _ => {}
            }
            true
        }
    }

    pub(super) fn render_rebase_dialog(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let d = self.rebase_dialog.as_ref()?;
        let target = d.message_target();
        let live = d.message.read(cx).text_string();
        let rows = d.rows.iter().enumerate().map(|(i, r)| {
            let on = i == d.selected;
            let a = r.action;
            let dropped = a == RebaseAction::Drop;
            // A group with its own message shows the new subject, as PyCharm does inline.
            let subject = match d.head_of(i) {
                Some(h) if h == i && d.needs_message(h) => {
                    let m = if d.editing.as_deref() == Some(r.commit.hash.as_str()) { live.clone() } else { d.message_of(h) };
                    m.lines().next().unwrap_or_default().to_string()
                }
                _ => r.commit.subject.clone(),
            };
            let invalid = a.melds() && d.head_of(i).is_none();
            div()
                .id(("rebase-row", i))
                .w_full()
                .h(ui_px(26.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(4.))
                .cursor_pointer()
                .when(on, |x| x.bg(Theme::selection_row()))
                .when(!on, |x| x.hover(|s| s.bg(Theme::hover_row())))
                .child(div().w(px(56.)).flex_shrink_0().text_color(if invalid { Theme::error() } else { action_color(a) }).child(a.label()))
                .child(
                    div()
                        .w(px(64.))
                        .flex_shrink_0()
                        .font_family(mono_font())
                        .text_size(ui_px(12.))
                        .text_color(Theme::text_dim())
                        .child(r.commit.short().to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .one_line()
                        .when(dropped, |x| x.line_through().text_color(Theme::text_dim()))
                        .when(a.melds(), |x| x.pl(px(14.)))
                        .child(subject),
                )
                .when(r.commit.pushed, |x| x.child(div().flex_shrink_0().text_size(ui_px(11.)).text_color(Theme::text_dim()).child("pushed")))
                .child(div().w(px(84.)).flex_shrink_0().one_line().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(r.commit.author.clone()))
                .child(div().w(px(104.)).flex_shrink_0().one_line().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(fmt_time(r.commit.time)))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        if let Some(f) = this.rebase_dialog.as_ref().map(|d| d.focus.clone()) {
                            window.focus(&f);
                        }
                        this.rebase_select(i, cx);
                    }),
                )
        });
        let tool = |id: &'static str, label: &'static str, a: RebaseAction| {
            button(id, label, false).h(ui_px(24.)).px(px(9.)).on_click(cx.listener(move |this, _, _, cx| this.rebase_set_action(a, cx)))
        };
        let toolbar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.))
            .pb(px(8.))
            .child(tool("rb-pick", "Pick", RebaseAction::Pick))
            .child(tool("rb-reword", "Reword", RebaseAction::Reword))
            .child(tool("rb-edit", "Edit", RebaseAction::Edit))
            .child(tool("rb-squash", "Squash", RebaseAction::Squash))
            .child(tool("rb-fixup", "Fixup", RebaseAction::Fixup))
            .child(tool("rb-drop", "Drop", RebaseAction::Drop))
            .child(div().w(px(8.)))
            .child(button("rb-up", "↑ Up", false).h(ui_px(24.)).px(px(9.)).on_click(cx.listener(|this, _, _, cx| this.rebase_move(true, cx))))
            .child(button("rb-down", "↓ Down", false).h(ui_px(24.)).px(px(9.)).on_click(cx.listener(|this, _, _, cx| this.rebase_move(false, cx))));
        let title = format!(
            "Rebasing {} commit{}{}",
            d.rows.len(),
            if d.rows.len() == 1 { "" } else { "s" },
            d.branch.as_ref().map(|b| format!(" of {b}")).unwrap_or_default()
        );
        let pushed = d.pushed();
        let note = |text: String, color: gpui::Hsla| div().pt(px(6.)).text_size(ui_px(12.)).text_color(color).child(text);
        let message = target.map(|h| {
            let what = if d.rows[h].action == RebaseAction::Reword && d.members(h).is_empty() { "New message for" } else { "Message of the combined commit" };
            div()
                .pt(px(8.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(div().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(format!("{what} {}", d.rows[h].commit.short())))
                .child(
                    div()
                        .h(ui_px(84.))
                        .flex_shrink_0()
                        .rounded(px(5.))
                        .border_1()
                        .border_color(Theme::divider())
                        .bg(Theme::editor_bg())
                        .overflow_hidden()
                        .font_family(mono_font())
                        .child(d.message.clone()),
                )
        });
        let start_label = if d.dirty { "Stash and Rebase" } else { "Start Rebasing" };
        let body = dialog_frame("rebase-dialog", 780., &title)
            .child(toolbar)
            .child(
                div()
                    .id("rebase-list")
                    .track_focus(&d.focus)
                    .flex_1()
                    .min_h(ui_px(80.))
                    .max_h(ui_px(300.))
                    .overflow_y_scroll()
                    .track_scroll(&d.scroll)
                    .border_1()
                    .border_color(Theme::divider())
                    .rounded(px(5.))
                    .p(px(3.))
                    .children(rows),
            )
            .children(message)
            .when(pushed > 0, |x| {
                x.child(note(
                    format!(
                        "{pushed} of these commits {} already pushed: rebasing rewrites published history, and the branch will need a force push.",
                        if pushed == 1 { "is" } else { "are" }
                    ),
                    Theme::warning(),
                ))
            })
            .when(d.dirty, |x| {
                x.child(note("You have uncommitted changes. They will be stashed before the rebase and put back after it.".into(), Theme::warning()))
            })
            .children(d.error.clone().map(|e| note(e, Theme::error())))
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
                            .child("P R E S F D set the action · Alt+↑↓ move · Tab message · Ctrl+Enter start · Esc cancel"),
                    )
                    .child(button("rb-cancel", "Cancel", false).on_click(cx.listener(|this, _, w, cx| this.close_rebase(w, cx))))
                    .child(button("rb-start", start_label, true).on_click(cx.listener(|this, _, w, cx| this.rebase_start(w, cx)))),
            );
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(40.)).occlude().child(body).into_any_element())
    }
}

/// Smoke helpers: the dialog driven as a user would, through its own methods and keys.
#[cfg(feature = "smoke")]
impl Workspace {
    pub(super) fn rebase_dialog_rows(&self) -> Option<Vec<(String, &'static str)>> {
        self.rebase_dialog.as_ref().map(|d| d.rows.iter().map(|r| (r.commit.subject.clone(), r.action.label())).collect())
    }

    /// Selects the row with this subject.
    pub(super) fn rebase_smoke_select(&mut self, subject: &str, cx: &mut Context<Self>) -> bool {
        let Some(i) = self.rebase_dialog.as_ref().and_then(|d| d.rows.iter().position(|r| r.commit.subject == subject)) else { return false };
        self.rebase_select(i, cx);
        true
    }

    /// The message editor of the dialog, when one is shown.
    pub(super) fn rebase_smoke_message(&self) -> Option<Entity<Editor>> {
        self.rebase_dialog.as_ref().filter(|d| d.message_target().is_some()).map(|d| d.message.clone())
    }
}
