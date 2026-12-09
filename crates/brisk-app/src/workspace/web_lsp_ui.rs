//! Vue's language server (Volar) and ESLint's, when the project has them in `node_modules`
//! (brisk_lsp::web): Volar for `.vue` files (problems as you type, and the code-insight
//! requests that go through `ty_at_caret`: documentation, completion, go to declaration),
//! ESLint for its problems in JS, TS and Vue files. Both run under the shared server manager
//! (`self.lsp.servers`, keys `volar` / `eslint`): started with the first file that needs
//! them, stopped when idle or too big, started again on the next need. Nothing is
//! downloaded; without the packages nothing happens.

use super::lsp_ui::TyState;
use super::Workspace;
use crate::editor::{DiagSource, Editor};
use brisk_lint::Pos;
use brisk_lsp::manager::Policy;
use brisk_lsp::web::{self, ESLINT, VOLAR};
use brisk_lsp::Ty;
use gpui::{Context, Entity};
use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) struct Slot {
    state: TyState,
    /// Buffer version the server last saw for each open file.
    synced: HashMap<PathBuf, u64>,
}

impl Default for Slot {
    fn default() -> Self {
        Slot { state: TyState::Unknown, synced: HashMap::new() }
    }
}

/// The servers' executables in the project, looked up again after a few seconds (asked on
/// every editor change).
type Found = (Instant, Option<PathBuf>, Option<PathBuf>, Option<PathBuf>);

#[derive(Default)]
pub(super) struct WebLsp {
    volar: Slot,
    eslint: Slot,
    found: Cell<Option<Found>>,
}

impl WebLsp {
    fn slot(&mut self, key: &str) -> &mut Slot {
        if key == VOLAR {
            &mut self.volar
        } else {
            &mut self.eslint
        }
    }
}

fn source(key: &str) -> DiagSource {
    if key == VOLAR {
        DiagSource::Vue
    } else {
        DiagSource::Eslint
    }
}

impl Workspace {
    /// (node, Volar, ESLint) for this project.
    fn web_found(&self) -> (Option<PathBuf>, Option<PathBuf>, Option<PathBuf>) {
        let cell = &self.lsp.web.found;
        let f = match cell.take() {
            Some(f) if f.0.elapsed() < Duration::from_secs(5) => f,
            _ => (Instant::now(), web::node(), web::volar(&self.root), web::eslint(&self.root)),
        };
        let out = (f.1.clone(), f.2.clone(), f.3.clone());
        cell.set(Some(f));
        out
    }

    /// The project servers that check this file.
    fn web_keys(&self, path: &Path) -> Vec<&'static str> {
        let (node, volar, eslint) = self.web_found();
        if node.is_none() {
            return Vec::new();
        }
        let mut keys = Vec::new();
        if volar.is_some() && web::is_vue(path) {
            keys.push(VOLAR);
        }
        if eslint.is_some() && web::eslint_supports(path) {
            keys.push(ESLINT);
        }
        keys
    }

    pub(super) fn web_lsp_wanted(&self, path: &Path) -> bool {
        !self.web_keys(path).is_empty()
    }

    fn ensure_web(&mut self, key: &'static str, cx: &mut Context<Self>) {
        let state = self.lsp.web.slot(key).state.clone();
        if state == TyState::Ready {
            if self.lsp.servers.get(key).is_none() {
                self.lsp.servers.remove(key);
                let slot = self.lsp.web.slot(key);
                slot.synced.clear();
                slot.state = TyState::Failed(format!("{key} exited"));
            }
            return;
        }
        // After a crash or a stop at the memory cap the manager holds it off for a while (or
        // for good after too many), as the status message says.
        if state != TyState::Unknown || !self.lsp.servers.may_start(key) {
            return;
        }
        let (node, volar, eslint) = self.web_found();
        let (Some(node), Some(script)) = (node, if key == VOLAR { volar } else { eslint }) else {
            self.lsp.web.slot(key).state = TyState::Missing;
            return;
        };
        self.lsp.web.slot(key).state = TyState::Starting;
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move {
            if key == VOLAR {
                web::start_volar(&node, &script, &root)
            } else {
                web::start_eslint(&node, &script, &root)
            }
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(s) => {
                        this.lsp.servers.insert(key, s, Policy::for_server(key));
                        let slot = this.lsp.web.slot(key);
                        slot.synced.clear();
                        slot.state = TyState::Ready;
                        this.sweep_servers(cx);
                        this.relint_all(cx);
                    }
                    Err(e) => {
                        this.status = e.clone();
                        this.lsp.web.slot(key).state = TyState::Failed(e);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The manager stopped `key` (Volar or ESLint): start it again on the next need.
    pub(super) fn web_lsp_stopped(&mut self, key: &str) {
        if key == VOLAR || key == ESLINT {
            let slot = self.lsp.web.slot(key);
            slot.synced.clear();
            slot.state = TyState::Unknown;
        }
    }

    fn web_sync(&mut self, key: &'static str, path: &Path, version: u64, text: &str) -> Option<Arc<Ty>> {
        let server = self.lsp.servers.get(key)?;
        let synced = &mut self.lsp.web.slot(key).synced;
        match synced.get(path) {
            Some(&v) if v == version => {}
            Some(_) => server.did_change(path, version, text),
            None => server.did_open(path, version, text),
        }
        synced.insert(path.to_path_buf(), version);
        Some(server)
    }

    /// Part of the as-you-type check: Volar's and ESLint's problems for this text.
    pub(super) fn web_lsp_check(&mut self, ed: Entity<Editor>, path: PathBuf, version: u64, text: &str, cx: &mut Context<Self>) {
        for key in self.web_keys(&path) {
            self.ensure_web(key, cx);
            let Some(server) = self.web_sync(key, &path, version, text) else { continue };
            let fut = server.pushed_diagnostics(&path, version);
            let timeout = cx.background_executor().timer(Duration::from_secs(10));
            let ed = ed.clone();
            cx.spawn(async move |_, cx| {
                use futures::FutureExt;
                let futures::future::Either::Left((Ok(diags), _)) = futures::future::select(fut.boxed(), timeout.boxed()).await else { return };
                let _ = ed.update(cx, |e, cx| {
                    if e.set_diagnostics(source(key), version, diags) {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// A tab closed: the servers can forget its unsaved text.
    pub(super) fn web_lsp_close(&mut self, path: &Path) {
        for key in [VOLAR, ESLINT] {
            if self.lsp.web.slot(key).synced.remove(path).is_some() {
                if let Some(s) = self.lsp.servers.get(key) {
                    s.did_close(path);
                }
            }
        }
    }

    /// A `.vue` file with Volar running: completion as you type goes to it.
    pub(super) fn volar_ready(&self, ed: &Entity<Editor>, cx: &gpui::App) -> bool {
        ed.read(cx).path.as_deref().is_some_and(web::is_vue) && self.lsp.servers.get(VOLAR).is_some()
    }

    /// Volar for a request at the caret of a `.vue` file, with the text synced first.
    pub(super) fn volar_at_caret(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) -> Option<(Arc<Ty>, PathBuf, Pos)> {
        let path = ed.read(cx).path.clone()?;
        if !self.web_keys(&path).contains(&VOLAR) {
            return None;
        }
        self.ensure_web(VOLAR, cx);
        let e = ed.read(cx);
        let (version, text) = (e.buffer.version(), e.text_string());
        let (line, col) = e.caret_line_col();
        let server = self.web_sync(VOLAR, &path, version, &text)?;
        Some((server, path, Pos { line, col }))
    }
}
