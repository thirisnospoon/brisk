//! Opening files that are not text (`file_open::kind`): pictures in an image tab, PDF and
//! office documents in the system's app, archives with an offer to extract them.

use super::{Popup, PopupItem, PopupKind, Tab, Target, Workspace};
use crate::file_open::{self, OpenKind};
use crate::image_view::ImageView;
use gpui::{AppContext as _, Context, Window};
use std::path::{Path, PathBuf};

impl Workspace {
    /// Handles `path` if it is not text; false: open it in the editor.
    pub(super) fn open_non_text(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match file_open::kind(path) {
            OpenKind::Text => false,
            OpenKind::Image => {
                self.open_image(path, window, cx);
                true
            }
            OpenKind::System => {
                self.open_in_system_app(path, cx);
                true
            }
            OpenKind::Archive => {
                self.offer_extract(path, cx);
                true
            }
        }
    }

    fn open_image(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let path = path.to_path_buf();
        self.recent.retain(|p| *p != path);
        self.recent.insert(0, path.clone());
        self.recent.truncate(50);
        match self.tabs.iter().position(|t| matches!(t, Tab::Image(v) if v.read(cx).path == path)) {
            Some(i) => self.active = Some(i),
            None => {
                let v = cx.new(|cx| ImageView::new(path.clone(), cx));
                self.add_tab(Tab::Image(v));
                self.enforce_tab_limit(window, cx);
            }
        }
        if let Some(t) = self.active.and_then(|i| self.tabs.get(i)) {
            let f = t.focus(cx);
            window.focus(&f);
        }
        window.set_window_title(&format!("{} – {} - Litebrisk IDE", self.project_name(), path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()));
        cx.notify();
    }

    pub(super) fn open_in_system_app(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.popup = None;
        cx.open_with_system(path);
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        self.show_toast(format!("{name} opened in its system app"), false, cx);
        cx.notify();
    }

    fn offer_extract(&mut self, path: &Path, cx: &mut Context<Self>) {
        let dir = file_open::extract_dir(path);
        let name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let size = std::fs::metadata(path).map(|m| file_open::size_label(m.len())).unwrap_or_default();
        let items = vec![
            PopupItem {
                label: format!("Extract to “{name}”"),
                detail: format!("a new folder next to the archive ({size})"),
                hint: "Enter".into(),
                target: Target::Extract(path.to_path_buf(), dir),
            },
            PopupItem { label: "Open in System App".into(), detail: String::new(), hint: String::new(), target: Target::OpenInSystem(path.to_path_buf()) },
            PopupItem { label: "Cancel".into(), detail: String::new(), hint: "Esc".into(), target: Target::Cancel },
        ];
        self.popup = Some(Popup { kind: PopupKind::Confirm, query: String::new(), selected: 0, items });
        cx.notify();
    }

    /// Extracts off the UI thread, then shows the new folder in the Project tree.
    pub(super) fn extract_archive(&mut self, archive: PathBuf, dir: PathBuf, cx: &mut Context<Self>) {
        self.popup = None;
        let name = archive.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        self.status = format!("Extracting {name}…");
        let (a, d) = (archive.clone(), dir.clone());
        let job = cx.background_executor().spawn(async move { file_open::extract(&a, &d) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(n) => {
                        if let Some(parent) = dir.parent().and_then(|p| this.tree.find(p)) {
                            this.tree.reload(parent);
                        }
                        this.tree.reveal(&dir);
                        this.reindex_files(cx);
                        let folder = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        let msg = format!("Extracted {n} file{} to {folder}", if n == 1 { "" } else { "s" });
                        this.status = msg.clone();
                        this.show_toast(msg, false, cx);
                    }
                    Err(e) => {
                        this.status = String::new();
                        this.show_toast(format!("Cannot extract {name}: {e}"), true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
