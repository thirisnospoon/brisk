//! File › Manage IDE Settings › Export Settings… / Import Settings…: a dialog with a
//! checkbox per part of the settings folder ([`brisk_settings::transfer`]). Export asks where
//! to write the zip; Import asks for the zip first, lists the parts it holds, applies the
//! picked ones and says which need a restart (with a Restart button).

use super::Workspace;
use crate::theme::{ui_px, Theme};
use brisk_settings::transfer::{self, Part};
use gpui::prelude::*;
use gpui::{div, px, Context, KeyDownEvent, PathPromptOptions, Window};
use std::path::{Path, PathBuf};

pub(super) struct Transfer {
    /// Import: the zip read; Export: None.
    from: Option<PathBuf>,
    parts: Vec<(&'static Part, bool)>,
    /// The checkbox with the keyboard focus (Tab, Space).
    focus: usize,
    /// After an import: what happened, and whether a restart is needed.
    done: Option<(String, bool)>,
}

impl Transfer {
    fn picked(&self) -> Vec<&'static str> {
        self.parts.iter().filter(|(_, on)| *on).map(|(p, _)| p.id).collect()
    }

    /// Smokes: the parts listed.
    #[cfg(feature = "smoke")]
    pub(super) fn part_ids(&self) -> Vec<&'static str> {
        self.parts.iter().map(|(p, _)| p.id).collect()
    }

    /// Smokes: the result after an import.
    #[cfg(feature = "smoke")]
    pub(super) fn done_message(&self) -> Option<(String, bool)> {
        self.done.clone()
    }
}

fn labels(ids: &[&str]) -> String {
    ids.iter().filter_map(|id| transfer::part(id)).map(|p| p.label).collect::<Vec<_>>().join(", ")
}

impl Workspace {
    pub(super) fn transfer_open(&self) -> bool {
        self.transfer.is_some()
    }

    /// Export Settings…: the parts there are to export, all picked.
    pub(super) fn export_settings(&mut self, cx: &mut Context<Self>) {
        let parts: Vec<_> = transfer::available(&brisk_db::config_dir()).into_iter().map(|p| (p, true)).collect();
        if parts.is_empty() {
            self.show_toast("There are no settings to export yet: every setting is at its default".into(), false, cx);
            return;
        }
        self.transfer = Some(Transfer { from: None, parts, focus: 0, done: None });
        cx.notify();
    }

    /// Import Settings…: pick the zip, then the parts.
    pub(super) fn import_settings(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Import".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(p) = paths.into_iter().next() {
                    let _ = this.update(cx, |this, cx| this.import_settings_from(&p, cx));
                }
            }
        })
        .detach();
    }

    /// The import dialog for the zip at `zip`.
    pub(super) fn import_settings_from(&mut self, zip: &Path, cx: &mut Context<Self>) {
        match transfer::contents(zip) {
            Ok(parts) => {
                self.transfer = Some(Transfer { from: Some(zip.to_path_buf()), parts: parts.into_iter().map(|p| (p, true)).collect(), focus: 0, done: None });
            }
            Err(e) => self.show_toast(format!("Cannot import settings: {e}"), true, cx),
        }
        cx.notify();
    }

    /// Export: ask where, then write the zip.
    fn transfer_export_pick(&mut self, cx: &mut Context<Self>) {
        let Some(t) = self.transfer.as_ref() else { return };
        let ids = t.picked();
        let dir = brisk_platform::dirs::home().map(|h| h.join("Documents")).filter(|d| d.is_dir()).unwrap_or_else(|| self.root.clone());
        let rx = cx.prompt_for_new_path(&dir, Some("brisk-settings.zip"));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(to))) = rx.await {
                let _ = this.update(cx, |this, cx| this.export_settings_to(&ids, &to, cx));
            }
        })
        .detach();
    }

    /// Writes the zip (the dialog closes on success).
    pub(super) fn export_settings_to(&mut self, ids: &[&str], to: &Path, cx: &mut Context<Self>) {
        let to = if to.extension().is_none() { to.with_extension("zip") } else { to.to_path_buf() };
        match transfer::export(&brisk_db::config_dir(), ids, &to) {
            Ok(n) => {
                self.transfer = None;
                self.status = format!("Exported {} ({n} file{}) to {}", labels(ids), if n == 1 { "" } else { "s" }, to.display());
                self.show_toast(format!("Settings exported to {}", to.display()), false, cx);
            }
            Err(e) => self.show_toast(format!("Cannot export settings: {e}"), true, cx),
        }
        cx.notify();
    }

    /// Import: write the picked parts and apply what can be applied now.
    pub(super) fn transfer_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.transfer.as_ref() else { return };
        let Some(zip) = t.from.clone() else { return };
        let ids = t.picked();
        match transfer::import(&zip, &brisk_db::config_dir(), &ids) {
            Ok(r) => {
                if r.parts.contains(&"settings") {
                    let s = brisk_settings::load();
                    brisk_settings::apply(&s);
                    window.refresh();
                }
                if r.parts.contains(&"keymap") {
                    crate::keymap_store::reload();
                }
                let mut msg = format!("Imported {}.", labels(&r.parts));
                let restart = !r.restart.is_empty();
                if restart {
                    let verb = if r.restart.len() == 1 { "takes" } else { "take" };
                    msg.push_str(&format!(" {} {verb} effect after a restart.", labels(&r.restart)));
                }
                self.status = msg.clone();
                if let Some(t) = self.transfer.as_mut() {
                    t.done = Some((msg, restart));
                }
            }
            Err(e) => self.show_toast(format!("Cannot import settings: {e}"), true, cx),
        }
        cx.notify();
    }

    /// Restart: save everything, start this brisk.exe on the project again, quit.
    fn transfer_restart(&mut self, cx: &mut Context<Self>) {
        if !self.save_all_for_quit(cx) {
            return;
        }
        match std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg(&self.root).spawn()) {
            Ok(_) => cx.quit(),
            Err(e) => self.show_toast(format!("Cannot start Brisk again: {e}. Start it yourself."), true, cx),
        }
    }

    fn transfer_ok(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.transfer.as_ref() else { return };
        match (&t.done, t.from.is_some()) {
            (Some((_, true)), _) => self.transfer_restart(cx),
            (Some(_), _) => self.transfer = None,
            (None, _) if t.picked().is_empty() => {}
            (None, true) => self.transfer_import(window, cx),
            (None, false) => self.transfer_export_pick(cx),
        }
        cx.notify();
    }

    fn transfer_toggle(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(t) = self.transfer.as_mut().filter(|t| t.done.is_none()) {
            if let Some(p) = t.parts.get_mut(i) {
                p.1 = !p.1;
                t.focus = i;
            }
        }
        cx.notify();
    }

    pub(super) fn transfer_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.transfer.as_ref().map_or(0, |t| t.parts.len());
        match e.keystroke.key.as_str() {
            "escape" => self.transfer = None,
            "enter" => self.transfer_ok(window, cx),
            "space" => {
                let i = self.transfer.as_ref().map_or(0, |t| t.focus);
                self.transfer_toggle(i, cx);
            }
            "down" | "tab" if n > 0 => {
                if let Some(t) = self.transfer.as_mut() {
                    t.focus = (t.focus + 1) % n;
                }
            }
            "up" if n > 0 => {
                if let Some(t) = self.transfer.as_mut() {
                    t.focus = (t.focus + n - 1) % n;
                }
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn render_transfer(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let t = self.transfer.as_ref()?;
        let import = t.from.is_some();
        let title = if import { "Import Settings" } else { "Export Settings" };
        let note = match (&t.from, &t.done) {
            (_, Some((msg, _))) => msg.clone(),
            (Some(z), None) => format!("From {}. Replaced files keep a copy ending in .bak.", z.display()),
            (None, None) => "Passwords, tokens, recent projects and window layout are never exported.".into(),
        };
        let mut list = div().flex().flex_col().gap(px(6.)).px(px(18.)).pb(px(12.));
        if t.done.is_none() {
            for (i, (p, on)) in t.parts.iter().enumerate() {
                let on = *on;
                let focused = t.focus == i;
                list = list.child(
                    div()
                        .id(("transfer-part", i))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .cursor_pointer()
                        .child(
                            div()
                                .relative()
                                .size(ui_px(16.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(3.))
                                .border_1()
                                .border_color(if on { Theme::accent() } else { Theme::divider() })
                                .when(on, |x| x.bg(Theme::accent()).child(crate::icons::ui_icon("check-bold", 12., gpui::white())))
                                .when(focused, |x| x.child(crate::ui_kit::focus_ring(3., if on { 3. } else { 0. }))),
                        )
                        .child(p.label)
                        .when(p.restart && import, |x| x.child(div().text_color(Theme::text_dim()).child("(after a restart)")))
                        .on_click(cx.listener(move |this, _, _, cx| this.transfer_toggle(i, cx))),
                );
            }
        }
        let (ok_label, ok_enabled) = match (&t.done, import) {
            (Some((_, true)), _) => ("Restart", true),
            (Some(_), _) => ("Close", true),
            (None, true) => ("Import", !t.picked().is_empty()),
            (None, false) => ("Export…", !t.picked().is_empty()),
        };
        let restart_later = matches!(t.done, Some((_, true)));
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(70.))
                .occlude()
                .child(
                    div()
                        .id("transfer-dialog")
                        .w(ui_px(460.))
                        .max_w(gpui::relative(0.95))
                        .max_h(gpui::relative(0.9))
                        .flex()
                        .flex_col()
                        .bg(Theme::panel())
                        .border_1()
                        .border_color(Theme::divider())
                        .rounded(px(10.))
                        .map(crate::ui_kit::floating)
                        .text_size(ui_px(13.))
                        .text_color(Theme::text())
                        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).px(px(18.)).pt(px(16.)).pb(px(6.)).child(title))
                        .child(div().px(px(18.)).pb(px(12.)).text_size(ui_px(12.5)).text_color(Theme::text_dim()).child(note))
                        .child(list)
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .px(px(18.))
                                .pb(px(16.))
                                .when(t.done.is_none() || restart_later, |d| {
                                    d.child(crate::ui_kit::button("transfer-cancel", if restart_later { "Later" } else { "Cancel" }, true, false).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.transfer = None;
                                            cx.notify();
                                        }),
                                    ))
                                })
                                .child(
                                    crate::ui_kit::button("transfer-ok", ok_label, ok_enabled, true)
                                        .on_click(cx.listener(|this, _, window, cx| this.transfer_ok(window, cx))),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}
