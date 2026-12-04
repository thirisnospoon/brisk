//! HTTP Client, as in PyCharm: ▶ in the gutter of an `.http` / `.rest` file sends that
//! request, Run All Requests sends every one in order. Requests go out on a background thread
//! (`brisk_http::client`); each response gets a row in Services › HTTP Client and the view
//! on the right (status, time, size, body, headers). The newest responses are saved in the
//! project's `.brisk/http-responses` and listed again after a restart.
//!
//! The environment (`http-client.env.json` next to the file) is picked in the bar above the
//! editor; the choice is kept per file in `.brisk/http-client.json`.

use super::menu_ui::Entry as MenuEntry;
use super::services_ui::Item;
use super::{BottomTool, Workspace};
use crate::editor::Editor;
use crate::http_view::{status_color, HttpFrame, HttpResponseView, ResponseEvent};
use crate::theme::{ui_px, Theme};
use crate::ui_kit::OneLine as _;
use brisk_http::history::{self, Saved};
use brisk_http::{Cancel, Envs, HttpFile};
use gpui::prelude::*;
use gpui::{div, px, Context, Entity, Pixels, Point, Window};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// A response in Services: one sent in this session, or one saved by an earlier one (its
/// view is made when it is first selected).
pub struct Entry {
    pub id: u64,
    /// Index data; for a request in flight only the title and the file.
    meta: Saved,
    pub view: Option<Entity<HttpResponseView>>,
    cancel: Option<Cancel>,
}

#[derive(Default)]
pub struct Http {
    /// Newest first.
    pub entries: Vec<Entry>,
    history_loaded: bool,
    last_id: u64,
    /// The environment picked for each `.http` file (path relative to the project).
    envs: Option<BTreeMap<String, String>>,
}

fn prefs_path(root: &Path) -> PathBuf {
    root.join(".brisk").join("http-client.json")
}

pub fn history_dir(root: &Path) -> PathBuf {
    root.join(".brisk").join("http-responses")
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

impl Http {
    fn new_id(&mut self) -> u64 {
        self.last_id = now_ms().max(self.last_id + 1);
        self.last_id
    }

    pub fn ids(&self) -> Vec<u64> {
        self.entries.iter().map(|e| e.id).collect()
    }

    pub fn view(&self, id: u64) -> Option<Entity<HttpResponseView>> {
        self.entries.iter().find(|e| e.id == id).and_then(|e| e.view.clone())
    }

    pub fn running(&self, cx: &gpui::App) -> usize {
        self.entries.iter().filter(|e| e.view.as_ref().is_some_and(|v| v.read(cx).is_running())).count()
    }
}

impl Workspace {
    fn http_envs(&mut self) -> &mut BTreeMap<String, String> {
        let root = self.root.clone();
        self.http.envs.get_or_insert_with(|| {
            std::fs::read_to_string(prefs_path(&root))
                .ok()
                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                .and_then(|v| v.get("env").and_then(Value::as_object).cloned())
                .map(|m| m.into_iter().filter_map(|(k, v)| Some((k, v.as_str()?.to_string()))).collect())
                .unwrap_or_default()
        })
    }

    /// An `.http` file was opened: its environment as last picked, and the environments of
    /// the files next to it (read in the background).
    pub(super) fn http_frame_opened(&mut self, frame: &Entity<HttpFrame>, path: &Path, cx: &mut Context<Self>) {
        let rel = self.rel(path);
        let env = self.http_envs().get(&rel).cloned();
        frame.update(cx, |f, _| f.env = env);
        self.http_reload_envs(frame, path, cx);
        self.http_load_history(cx);
    }

    fn http_reload_envs(&mut self, frame: &Entity<HttpFrame>, path: &Path, cx: &mut Context<Self>) {
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_else(|| self.root.clone());
        let task = cx.background_executor().spawn(async move { Envs::load(&dir) });
        let frame = frame.downgrade();
        cx.spawn(async move |this, cx| {
            let envs = task.await;
            let _ = frame.update(cx, |f, cx| {
                f.env_names = envs.names.clone();
                cx.notify();
            });
            if let Some(e) = envs.errors.first().cloned() {
                let _ = this.update(cx, |this, cx| {
                    this.status = e;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The environment button: no environment, each one found, and the environment file.
    pub(super) fn http_env_menu(&mut self, frame: Entity<HttpFrame>, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(path) = frame.read(cx).editor().and_then(|e| e.read(cx).path.clone()) else { return };
        // The files may have changed since: read them again for next time.
        self.http_reload_envs(&frame, &path, cx);
        let (current, names) = {
            let f = frame.read(cx);
            (f.env.clone(), f.env_names.clone())
        };
        let pick = |label: String, env: Option<String>, frame: Entity<HttpFrame>, path: PathBuf| MenuEntry::Item {
            label,
            shortcut: String::new(),
            enabled: true,
            run: Rc::new(move |this: &mut Workspace, _, cx| this.http_set_env(&frame, &path, env.clone(), cx)),
        };
        let mark = |on: bool, s: &str| if on { format!("✓ {s}") } else { format!("   {s}") };
        let mut v = vec![pick(mark(current.is_none(), "No environment"), None, frame.clone(), path.clone())];
        for n in names {
            v.push(pick(mark(current.as_deref() == Some(n.as_str()), &n), Some(n.clone()), frame.clone(), path.clone()));
        }
        v.push(MenuEntry::Separator);
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_else(|| self.root.clone());
        for file in [brisk_http::vars::ENV_FILE, brisk_http::vars::PRIVATE_ENV_FILE] {
            let p = dir.join(file);
            v.push(MenuEntry::Item {
                label: if p.exists() { format!("Open {file}") } else { format!("Create {file}") },
                shortcut: String::new(),
                enabled: true,
                run: Rc::new(move |this: &mut Workspace, window, cx| {
                    if !p.exists() {
                        let sample = "{\n  \"dev\": {\n    \"host\": \"http://127.0.0.1:8000\"\n  }\n}\n";
                        if let Err(e) = brisk_platform::fs::write_atomic(&p, sample.as_bytes()) {
                            return this.show_toast(format!("Cannot create {}: {e}", p.display()), true, cx);
                        }
                    }
                    this.open_file(&p, window, cx);
                }),
            });
        }
        self.open_menu(pos, v, cx);
    }

    pub(super) fn http_set_env(&mut self, frame: &Entity<HttpFrame>, path: &Path, env: Option<String>, cx: &mut Context<Self>) {
        frame.update(cx, |f, cx| {
            f.env = env.clone();
            cx.notify();
        });
        let rel = self.rel(path);
        let envs = self.http_envs();
        match env {
            Some(e) => envs.insert(rel, e),
            None => envs.remove(&rel),
        };
        let v = json!({ "env": envs.clone() });
        let p = prefs_path(&self.root);
        let res = p
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| brisk_platform::fs::write_atomic(&p, serde_json::to_string_pretty(&v).unwrap_or_default().as_bytes()));
        if let Err(e) = res {
            self.status = format!("Cannot save the environment choice: {e}");
        }
    }

    /// The saved responses of earlier sessions, read once in the background.
    pub(super) fn http_load_history(&mut self, cx: &mut Context<Self>) {
        if self.http.history_loaded {
            return;
        }
        self.http.history_loaded = true;
        let dir = history_dir(&self.root);
        let task = cx.background_executor().spawn(async move { history::index(&dir) });
        cx.spawn(async move |this, cx| {
            let saved = task.await;
            let _ = this.update(cx, |this, cx| {
                for s in saved {
                    if !this.http.entries.iter().any(|e| e.id == s.id) {
                        this.http.entries.push(Entry { id: s.id, meta: s, view: None, cancel: None });
                    }
                }
                this.http.entries.sort_by_key(|e| std::cmp::Reverse(e.id));
                cx.notify();
            });
        })
        .detach();
    }

    /// ▶ on a request line.
    pub(super) fn http_run_at(&mut self, ed: &Entity<Editor>, line: usize, cx: &mut Context<Self>) {
        let (path, text) = {
            let e = ed.read(cx);
            (e.path.clone(), e.text_string())
        };
        let Some(path) = path else { return };
        let file = brisk_http::parse(&text);
        match file.request_at(line) {
            Some(ix) => self.http_send(path, file, vec![ix], cx),
            None => self.status = "No request here".into(),
        }
    }

    pub(super) fn http_run_all(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) {
        let (path, text) = {
            let e = ed.read(cx);
            (e.path.clone(), e.text_string())
        };
        let Some(path) = path else { return };
        let file = brisk_http::parse(&text);
        if file.requests.is_empty() {
            self.status = "No requests in this file".into();
            return;
        }
        let all = (0..file.requests.len()).collect();
        self.http_send(path, file, all, cx);
    }

    /// Run the HTTP request at the caret of the active `.http` editor (the Run action).
    pub(super) fn http_run_current(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(ed) = self.active_editor().cloned() else { return false };
        if !ed.read(cx).path.as_deref().is_some_and(brisk_http::is_http_path) {
            return false;
        }
        let line = ed.read(cx).caret_line_col().0;
        self.http_run_at(&ed, line, cx);
        true
    }

    /// Run All Requests, and Run Context (Ctrl+Shift+F10) in an `.http` file.
    pub(super) fn http_action(&mut self, action: brisk_keymap::Action, cx: &mut Context<Self>) -> bool {
        match action {
            brisk_keymap::Action::RunAllHttpRequests => {
                match self.active_editor().cloned().filter(|e| e.read(cx).path.as_deref().is_some_and(brisk_http::is_http_path)) {
                    Some(ed) => self.http_run_all(&ed, cx),
                    None => self.status = "Open an .http file to run its requests".into(),
                }
                true
            }
            brisk_keymap::Action::RunContext => self.http_run_current(cx),
            _ => false,
        }
    }

    /// Rerun from a response: the request at that line of the file, as it is now.
    fn http_rerun(&mut self, path: &Path, line: usize, cx: &mut Context<Self>) {
        let text =
            self.editors().find(|e| e.read(cx).path.as_deref() == Some(path)).map(|e| e.read(cx).text_string()).or_else(|| std::fs::read_to_string(path).ok());
        let Some(text) = text else { return self.show_toast(format!("Cannot read {}", path.display()), true, cx) };
        let file = brisk_http::parse(&text);
        match file.request_at(line) {
            Some(ix) => self.http_send(path.to_path_buf(), file, vec![ix], cx),
            None => self.show_toast(format!("No request at line {} of {} any more", line + 1, self.rel(path)), true, cx),
        }
    }

    /// Send requests `ixs` of `file` one after another; each gets its row in Services.
    fn http_send(&mut self, path: PathBuf, file: HttpFile, ixs: Vec<usize>, cx: &mut Context<Self>) {
        let rel = self.rel(&path);
        let env = self.http_envs().get(&rel).cloned();
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_else(|| self.root.clone());
        let store = history_dir(&self.root);
        self.http_load_history(cx);
        self.bottom = Some(BottomTool::Services);
        cx.spawn(async move |this, cx| {
            for ix in ixs {
                let r = &file.requests[ix];
                let title = r.title();
                let cancel = Cancel::default();
                let Ok((id, view)) = this.update(cx, |this, cx| {
                    let id = this.http.new_id();
                    let request_line = format!("{} {}", r.method, r.url);
                    let view = cx.new(|_| HttpResponseView::running(id, path.clone(), title.clone(), request_line));
                    cx.subscribe(&view, |this: &mut Self, _, ev: &ResponseEvent, cx| this.http_response_event(ev, cx)).detach();
                    let meta =
                        Saved { id, file: rel.clone(), line: r.line, title: title.clone(), method: r.method.clone(), url: r.url.clone(), ..Default::default() };
                    this.http.entries.insert(0, Entry { id, meta, view: Some(view.clone()), cancel: Some(cancel.clone()) });
                    this.services.selected = Some(Item::Http(id));
                    this.status = format!("Sending {title}…");
                    cx.notify();
                    (id, view)
                }) else {
                    return;
                };
                let (file2, dir2, env2, cancel2) = (file.clone(), dir.clone(), env.clone(), cancel.clone());
                // A ticking "Sending… 1.2 s" while it waits.
                let tick = {
                    let view = view.downgrade();
                    let bg = cx.background_executor().clone();
                    cx.spawn(async move |cx| loop {
                        bg.timer(std::time::Duration::from_millis(200)).await;
                        let alive = view.update(cx, |v, cx| {
                            cx.notify();
                            v.is_running()
                        });
                        if !matches!(alive, Ok(true)) {
                            break;
                        }
                    })
                };
                let saved = cx
                    .background_executor()
                    .spawn(async move {
                        let envs = Envs::load(&dir2);
                        let mut s = Saved {
                            id,
                            line: file2.requests[ix].line,
                            title: file2.requests[ix].title(),
                            method: file2.requests[ix].method.clone(),
                            ..Default::default()
                        };
                        match brisk_http::prepare(&file2, ix, &envs, env2.as_deref(), &dir2) {
                            Err(e) => {
                                s.url = file2.requests[ix].url.clone();
                                s.error = Some(e);
                            }
                            Ok(p) => {
                                s.url = p.url.clone();
                                s.request_headers = p.headers.clone();
                                match brisk_http::send(&p, &cancel2) {
                                    Ok(resp) => {
                                        s.status = Some(resp.status);
                                        s.reason = resp.reason.clone();
                                        s.elapsed_ms = resp.elapsed.as_millis() as u64;
                                        s.size = resp.body.len();
                                        s.headers = resp.headers;
                                        s.body = resp.body;
                                    }
                                    Err(e) => s.error = Some(e),
                                }
                            }
                        }
                        s
                    })
                    .await;
                drop(tick);
                let cancelled = saved.error.as_deref() == Some("Cancelled");
                let _ = this.update(cx, |this, cx| {
                    let mut s = saved;
                    s.file = rel.clone();
                    this.status = match (&s.error, s.status) {
                        (Some(e), _) => format!("{}: {e}", s.title),
                        (None, Some(st)) => format!("{}: {st} {} · {}", s.title, s.reason, brisk_http::body::took(s.elapsed_ms)),
                        _ => String::new(),
                    };
                    if let Some(e) = this.http.entries.iter_mut().find(|e| e.id == id) {
                        e.cancel = None;
                        e.meta = Saved { body: Vec::new(), headers: Vec::new(), request_headers: Vec::new(), ..s.clone() };
                    }
                    view.update(cx, |v, cx| v.finish(s.clone(), cx));
                    // Saved off the UI thread; a failure only costs the reopening.
                    let store = store.clone();
                    cx.background_executor()
                        .spawn(async move {
                            let _ = history::save(&store, &s);
                        })
                        .detach();
                    cx.notify();
                });
                if cancelled {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn http_response_event(&mut self, ev: &ResponseEvent, cx: &mut Context<Self>) {
        match ev {
            ResponseEvent::Cancel(id) => self.http_cancel(*id),
            ResponseEvent::Status(s) => self.status = s.clone(),
            ResponseEvent::Rerun(path, line) => self.http_rerun(path, *line, cx),
        }
        cx.notify();
    }

    pub(super) fn http_cancel(&mut self, id: u64) {
        if let Some(c) = self.http.entries.iter().find(|e| e.id == id).and_then(|e| e.cancel.as_ref()) {
            c.cancel();
            self.status = "Cancelling the request…".into();
        }
    }

    /// A row was selected in Services: a saved response is read on first use.
    pub(super) fn http_selected(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(e) = self.http.entries.iter().find(|e| e.id == id) else { return };
        if e.view.is_some() {
            return;
        }
        let meta = e.meta.clone();
        let file = self.root.join(&meta.file);
        let view = cx.new(|_| HttpResponseView::running(id, file, meta.title.clone(), format!("{} {}", meta.method, meta.url)));
        cx.subscribe(&view, |this: &mut Self, _, ev: &ResponseEvent, cx| this.http_response_event(ev, cx)).detach();
        if let Some(e) = self.http.entries.iter_mut().find(|e| e.id == id) {
            e.view = Some(view.clone());
        }
        let dir = history_dir(&self.root);
        let task = cx.background_executor().spawn(async move { history::load(&dir, id) });
        cx.spawn(async move |_, cx| {
            let s = task.await.unwrap_or_else(|err| Saved { error: Some(err), ..meta });
            let _ = view.update(cx, |v, cx| v.finish(s, cx));
        })
        .detach();
    }

    /// Services › HTTP Client: a row per response.
    pub(super) fn http_rows(&self, sel: Option<Item>, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let mut rows = Vec::new();
        for e in self.http.entries.iter().take(history::KEEP) {
            let id = e.id;
            let on = sel == Some(Item::Http(id));
            let view = e.view.as_ref().map(|v| v.read(cx));
            let running = view.is_some_and(|v| v.is_running());
            let meta = view.and_then(|v| v.saved.as_ref()).unwrap_or(&e.meta);
            let (glyph, color, detail) = if running {
                ("▶", Theme::file_added(), "sending…".to_string())
            } else if let Some(err) = &meta.error {
                ("✗", Theme::error(), err.clone())
            } else {
                let st = meta.status.map(|s| format!("{s} · ")).unwrap_or_default();
                ("●", status_color(meta.status), format!("{st}{}", brisk_http::body::took(meta.elapsed_ms)))
            };
            let title = meta.title.clone();
            let tip = format!("{} {}  ({})", meta.method, meta.url, meta.file);
            rows.push(
                div()
                    .id(("svc-http", id))
                    .w_full()
                    .h(ui_px(24.))
                    .pl(px(14.))
                    .pr(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .when(on, |d| d.bg(Theme::selection_row()))
                    .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
                    .tooltip(move |_, cx| cx.new(|_| super::Tip(tip.clone().into())).into())
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _, w, cx| {
                            this.services_select(Item::Http(id), cx);
                            w.focus(&this.services.focus.clone());
                        }),
                    )
                    .child(div().w(px(14.)).flex().items_center().child(crate::icons::glyph(glyph, 12., color)))
                    .child(div().flex_shrink_0().max_w(px(150.)).overflow_hidden().one_line().child(title))
                    .child(div().flex_1().min_w_0().overflow_hidden().one_line().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(detail))
                    .into_any_element(),
            );
        }
        rows
    }

    pub(super) fn render_http_pane(&self, id: u64) -> gpui::AnyElement {
        match self.http.view(id) {
            Some(v) => div().flex_1().min_w_0().h_full().child(v).into_any_element(),
            None => crate::ui_kit::empty_state("play", "Select a response").into_any_element(),
        }
    }

    /// Endpoints › Generate HTTP Request: the route's request at the end of `requests.http`
    /// in the project root, opened at it.
    pub(super) fn http_generate(&mut self, method: &str, route: &str, framework: brisk_web::Framework, window: &mut Window, cx: &mut Context<Self>) {
        let base = match framework {
            brisk_web::Framework::Flask => "http://127.0.0.1:5000",
            _ => "http://127.0.0.1:8000",
        };
        let text = brisk_http::generate::request_text(method, base, route);
        let path = self.root.join("requests.http");
        // The open file gets the text in its editor (unsaved edits stay); else the disk.
        let open = self.editors().find(|e| e.read(cx).path.as_deref() == Some(path.as_path())).cloned();
        if let Some(ed) = open {
            self.open_file(&path, window, cx);
            ed.update(cx, |e, cx| {
                let cur = e.text_string();
                let sep = if cur.is_empty() || cur.ends_with("\n\n") {
                    ""
                } else if cur.ends_with('\n') {
                    "\n"
                } else {
                    "\n\n"
                };
                let line = e.buffer.len_lines().saturating_sub(1) + sep.matches('\n').count();
                e.replace_all_text(&format!("{cur}{sep}{text}"), cx);
                e.go_to_line(line, cx);
            });
            return;
        }
        let cur = std::fs::read_to_string(&path).unwrap_or_default();
        let sep = if cur.is_empty() || cur.ends_with("\n\n") {
            ""
        } else if cur.ends_with('\n') {
            "\n"
        } else {
            "\n\n"
        };
        let line = cur.lines().count() + sep.matches('\n').count();
        if let Err(e) = brisk_platform::fs::write_atomic(&path, format!("{cur}{sep}{text}").as_bytes()) {
            return self.show_toast(format!("Cannot write requests.http: {e}"), true, cx);
        }
        self.open_file(&path, window, cx);
        if let Some(ed) = self.active_editor().cloned() {
            ed.update(cx, |e, cx| e.go_to_line(line, cx));
        }
        self.status = format!("Added {} {route} to requests.http", if method.is_empty() { "GET" } else { method });
    }
}
