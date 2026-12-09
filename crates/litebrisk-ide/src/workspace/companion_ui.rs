//! Views that wrap a file's editor in its tab: the Markdown preview (`markdown_view.rs`) and
//! the HTTP Client bar (`http_view.rs`). They are made when a `.md`, `.http` or `.rest` file
//! is opened, so nothing of them exists for other files. They hold the editor weakly: the
//! tab owns it, and a closed tab's wrapper is dropped on the next open.
//!
//! Each Markdown file's view mode is kept in `.litebrisk-ide/markdown-preview.json`; the last choice
//! is the default for files opened later.

use super::Workspace;
use crate::editor::Editor;
use crate::http_view::{HttpFrame, HttpFrameEvent};
use crate::markdown_view::{MarkdownView, MdEvent, Mode};
use gpui::prelude::*;
use gpui::{AnyElement, Context, Entity, EntityId, Window};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

pub enum Companion {
    Markdown(Entity<MarkdownView>),
    Http(Entity<HttpFrame>),
}

#[derive(Default)]
pub struct Companions {
    map: HashMap<EntityId, Companion>,
    md: Option<MdPrefs>,
}

#[derive(Default)]
struct MdPrefs {
    default: Option<Mode>,
    files: BTreeMap<String, Mode>,
}

fn md_prefs_path(root: &Path) -> PathBuf {
    root.join(".litebrisk-ide").join("markdown-preview.json")
}

impl MdPrefs {
    fn load(root: &Path) -> Self {
        let v: Value = std::fs::read_to_string(md_prefs_path(root)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
        let files = v
            .get("files")
            .and_then(Value::as_object)
            .map(|m| m.iter().filter_map(|(k, v)| Some((k.clone(), Mode::from_key(v.as_str()?)?))).collect())
            .unwrap_or_default();
        MdPrefs { default: v.get("default").and_then(Value::as_str).and_then(Mode::from_key), files }
    }

    fn save(&self, root: &Path) -> std::io::Result<()> {
        let files: serde_json::Map<String, Value> = self.files.iter().map(|(k, m)| (k.clone(), Value::from(m.key()))).collect();
        let v = json!({ "default": self.default.map(Mode::key), "files": files });
        let path = md_prefs_path(root);
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        platform::fs::write_atomic(&path, serde_json::to_string_pretty(&v).unwrap_or_default().as_bytes())
    }
}

pub fn is_markdown_path(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
}

impl Workspace {
    /// A newly opened editor: wrap it when it is a Markdown or HTTP file.
    pub(super) fn attach_companion(&mut self, ed: &Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        // Wrappers of closed tabs go now.
        self.companions.map.retain(|_, c| match c {
            Companion::Markdown(v) => v.read(cx).editor().is_some(),
            Companion::Http(f) => f.read(cx).editor().is_some(),
        });
        let Some(path) = ed.read(cx).path.clone() else { return };
        if is_markdown_path(&path) {
            let rel = self.rel(&path);
            let prefs = self.companions.md.get_or_insert_with(|| MdPrefs::load(&self.root));
            let mode = prefs.files.get(&rel).or(prefs.default.as_ref()).copied().unwrap_or(Mode::Split);
            let view = cx.new(|cx| MarkdownView::new(ed, mode, cx));
            cx.subscribe_in(&view, window, move |this: &mut Self, _, ev: &MdEvent, window, cx| match ev {
                MdEvent::ModeChanged(m) => {
                    let prefs = this.companions.md.get_or_insert_with(Default::default);
                    prefs.default = Some(*m);
                    prefs.files.insert(rel.clone(), *m);
                    if let Err(e) = prefs.save(&this.root) {
                        this.status = format!("Cannot save the preview mode: {e}");
                    }
                }
                MdEvent::OpenFile(p, anchor) => {
                    this.open_file(p, window, cx);
                    if let (Some(a), Some(v)) = (anchor, this.active_editor().cloned().and_then(|e| this.markdown_view(&e))) {
                        v.update(cx, |v, cx| {
                            v.scroll_to_anchor(a);
                            cx.notify();
                        });
                    }
                }
                MdEvent::Status(s) => {
                    this.status = s.clone();
                    cx.notify();
                }
            })
            .detach();
            self.companions.map.insert(ed.entity_id(), Companion::Markdown(view));
        } else if http_client::is_http_path(&path) {
            let frame = cx.new(|_| HttpFrame::new(ed));
            let weak_ed = ed.downgrade();
            cx.subscribe(&frame, move |this: &mut Self, frame, ev: &HttpFrameEvent, cx| {
                let Some(ed) = weak_ed.upgrade() else { return };
                match ev {
                    HttpFrameEvent::RunAll => this.http_run_all(&ed, cx),
                    HttpFrameEvent::EnvMenu(pos) => this.http_env_menu(frame, *pos, cx),
                }
            })
            .detach();
            self.http_frame_opened(&frame, &path, cx);
            self.companions.map.insert(ed.entity_id(), Companion::Http(frame));
        }
    }

    /// What the tab shows for this editor: its wrapper, or the editor itself.
    pub(super) fn editor_frame(&self, e: &Entity<Editor>) -> AnyElement {
        match self.companions.map.get(&e.entity_id()) {
            Some(Companion::Markdown(v)) => v.clone().into_any_element(),
            Some(Companion::Http(f)) => f.clone().into_any_element(),
            None => e.clone().into_any_element(),
        }
    }

    pub(super) fn markdown_view(&self, e: &Entity<Editor>) -> Option<Entity<MarkdownView>> {
        match self.companions.map.get(&e.entity_id()) {
            Some(Companion::Markdown(v)) => Some(v.clone()),
            _ => None,
        }
    }

    #[cfg(feature = "smoke")]
    pub(super) fn http_frame(&self, e: &Entity<Editor>) -> Option<Entity<HttpFrame>> {
        match self.companions.map.get(&e.entity_id()) {
            Some(Companion::Http(f)) => Some(f.clone()),
            _ => None,
        }
    }
}
