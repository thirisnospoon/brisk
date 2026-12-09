//! Docker in Services, like PyCharm's: connections to engines that already run (the local
//! Docker Desktop or Podman pipe, or a machine's engine over ssh), each with its containers
//! and images. A container shows its log (followed while it runs) and can be started,
//! stopped, restarted, removed and opened in a terminal; an image can be removed.
//! Connections added by hand are kept in `docker.json` in the config folder.

use super::services_ui::Item;
use super::{BottomTool, PopupItem, Target, Workspace};
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit::OneLine as _;
use brisk_docker::{Client, Container, Engine, Image, Info, Stamp};
use gpui::prelude::*;
use gpui::{div, px, uniform_list, Context, Focusable, UniformListScrollHandle, Window};
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Log lines kept per container.
const MAX_LOG: usize = 5000;

pub struct EngineView {
    pub engine: Engine,
    client: Arc<Client>,
    /// Added by hand (kept in `docker.json`), not found on the machine.
    saved: bool,
    pub info: Option<Info>,
    pub containers: Vec<Container>,
    pub images: Vec<Image>,
    pub error: Option<String>,
    pub loading: bool,
    pub expanded: bool,
    pub images_open: bool,
    /// Containers and images with an action under way.
    busy: HashSet<String>,
    refreshed: Option<Instant>,
}

/// The selected container's log.
struct LogView {
    engine: usize,
    id: String,
    lines: Vec<String>,
    last: Option<Stamp>,
    error: Option<String>,
    loading: bool,
    scroll: UniformListScrollHandle,
}

#[derive(Default)]
pub struct Docker {
    loaded: bool,
    pub engines: Vec<EngineView>,
    log: Option<LogView>,
    /// `docker inspect` of the selected container, when shown instead of the log.
    inspect: Option<(String, String)>,
    /// The container or image waiting for the Remove confirmation: engine, id, name.
    confirm: Option<(usize, String, String)>,
    polling: bool,
    /// What the project can bring up (its dev containers and Compose services), read when
    /// Add Docker Interpreter opens.
    project: Vec<brisk_run::devcontainer::Target>,
    /// A brought-up dev container and the project folder mounted in it: the interpreter
    /// picked there uses that folder.
    mount: Option<(String, String)>,
    /// `ssh -N` tunnels of dev containers' forwardPorts, by container host; ended when
    /// replaced or when the window closes.
    tunnels: std::collections::HashMap<String, Tunnel>,
}

/// A forwardPorts tunnel; killed when dropped.
pub struct Tunnel(std::process::Child);

impl Drop for Tunnel {
    fn drop(&mut self) {
        brisk_platform::process::kill_tree(&mut self.0);
    }
}

/// A stable small key for a container or image id (the tree's items are `Copy`).
pub fn key(id: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut h);
    h.finish()
}

fn store_path() -> std::path::PathBuf {
    brisk_db::config_dir().join("docker.json")
}

fn saved_engines() -> Vec<Engine> {
    std::fs::read_to_string(store_path())
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v["engines"].as_array().map(|a| a.iter().filter_map(|e| Engine::parse(e.as_str()?)).collect()))
        .unwrap_or_default()
}

fn save_engines(engines: &[Engine]) {
    let path = store_path();
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let v = serde_json::json!({ "engines": engines.iter().map(Engine::spec).collect::<Vec<_>>() });
    if let Ok(t) = serde_json::to_string_pretty(&v) {
        let _ = std::fs::write(path, t);
    }
}

fn view(engine: Engine, saved: bool) -> EngineView {
    EngineView {
        client: Arc::new(Client::new(engine.clone())),
        engine,
        saved,
        info: None,
        containers: Vec::new(),
        images: Vec::new(),
        error: None,
        loading: false,
        expanded: true,
        images_open: false,
        busy: HashSet::new(),
        refreshed: None,
    }
}

impl Docker {
    fn load(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let mut seen = HashSet::new();
        for e in Engine::local() {
            if seen.insert(e.clone()) {
                self.engines.push(view(e, false));
            }
        }
        for e in saved_engines() {
            if seen.insert(e.clone()) {
                self.engines.push(view(e, true));
            }
        }
    }

    pub fn container(&self, e: usize, k: u64) -> Option<&Container> {
        self.engines.get(e)?.containers.iter().find(|c| key(&c.id) == k)
    }

    pub fn image(&self, e: usize, k: u64) -> Option<&Image> {
        self.engines.get(e)?.images.iter().find(|i| key(&i.id) == k)
    }

    /// The tree's Docker rows, in order.
    pub fn items(&self) -> Vec<Item> {
        let mut v = Vec::new();
        for (i, e) in self.engines.iter().enumerate() {
            v.push(Item::DockerEngine(i));
            if !e.expanded {
                continue;
            }
            v.extend(e.containers.iter().map(|c| Item::Container(i, key(&c.id))));
            if !e.images.is_empty() {
                v.push(Item::Images(i));
                if e.images_open {
                    v.extend(e.images.iter().map(|im| Item::Image(i, key(&im.id))));
                }
            }
        }
        v
    }
}

impl Workspace {
    /// Services opened: the engines are read, and their lists refreshed.
    pub(super) fn docker_services_opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.docker.load();
        for i in 0..self.docker.engines.len() {
            self.docker_refresh(i, cx);
        }
        self.docker_poll(window, cx);
    }

    /// Reads an engine's info, containers and images in the background.
    pub(super) fn docker_refresh(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(e) = self.docker.engines.get_mut(i) else { return };
        if e.loading {
            return;
        }
        e.loading = true;
        let client = e.client.clone();
        let spec = e.engine.clone();
        let task = cx.background_executor().spawn(async move {
            let info = client.info()?;
            let containers = client.containers()?;
            let images = client.images()?;
            Ok::<_, String>((info, containers, images))
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(e) = this.docker.engines.iter_mut().find(|e| e.engine == spec) else { return };
                e.loading = false;
                e.refreshed = Some(Instant::now());
                match res {
                    Ok((info, containers, images)) => {
                        e.info = Some(info);
                        e.containers = containers;
                        e.images = images;
                        e.error = None;
                    }
                    Err(err) => e.error = Some(err),
                }
                if this.popup.as_ref().is_some_and(|p| p.kind == super::PopupKind::DockerContainers) {
                    this.refresh_popup();
                }
                // Smoke: select a container by name, so clicks reach only the test's own.
                #[cfg(feature = "smoke")]
                if let Ok(name) = std::env::var("BRISK_SMOKE_DOCKER_SELECT") {
                    let found = this
                        .docker
                        .engines
                        .iter()
                        .enumerate()
                        .find_map(|(i, e)| e.containers.iter().find(|c| c.name == name).map(|c| Item::Container(i, key(&c.id))));
                    if let Some(item) = found.filter(|it| this.services.selected != Some(*it)) {
                        this.services_select(item, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// While Services is open: the selected container's new log lines every 2 s, and the
    /// lists every 10 s.
    fn docker_poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.docker.polling {
            return;
        }
        self.docker.polling = true;
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let open = this
                .update(cx, |this, cx| {
                    if this.bottom != Some(BottomTool::Services) {
                        this.docker.polling = false;
                        return false;
                    }
                    this.docker_log_more(cx);
                    let stale: Vec<usize> = (0..this.docker.engines.len())
                        .filter(|&i| this.docker.engines[i].refreshed.is_some_and(|t| t.elapsed() > Duration::from_secs(10)))
                        .collect();
                    for i in stale {
                        this.docker_refresh(i, cx);
                    }
                    true
                })
                .unwrap_or(false);
            if !open {
                break;
            }
        })
        .detach();
    }

    /// The tree's selection moved to a Docker item: a container's log starts.
    pub(super) fn docker_selected(&mut self, item: Item, cx: &mut Context<Self>) {
        self.docker.confirm = None;
        self.docker.inspect = None;
        let Item::Container(e, k) = item else {
            self.docker.log = None;
            return;
        };
        let Some(id) = self.docker.container(e, k).map(|c| c.id.clone()) else { return };
        if self.docker.log.as_ref().is_some_and(|l| l.engine == e && l.id == id) {
            return;
        }
        self.docker.log = Some(LogView { engine: e, id, lines: Vec::new(), last: None, error: None, loading: false, scroll: UniformListScrollHandle::new() });
        self.docker_log_more(cx);
    }

    /// New lines of the shown log: the last 1000 at first, then what came since.
    fn docker_log_more(&mut self, cx: &mut Context<Self>) {
        let Some(l) = self.docker.log.as_mut() else { return };
        if l.loading {
            return;
        }
        // A stopped container writes nothing more once its log is read.
        let running = self.docker.engines.get(l.engine).and_then(|e| e.containers.iter().find(|c| c.id == l.id)).is_some_and(Container::running);
        if l.last.is_some() && !running {
            return;
        }
        let Some(client) = self.docker.engines.get(l.engine).map(|e| e.client.clone()) else { return };
        l.loading = true;
        let (id, since) = (l.id.clone(), l.last);
        let task = cx.background_executor().spawn({
            let id = id.clone();
            async move { client.logs(&id, since, 1000) }
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(l) = this.docker.log.as_mut().filter(|l| l.id == id) else { return };
                l.loading = false;
                match res {
                    Ok(new) => {
                        let first = l.last.is_none();
                        if let Some((s, _)) = new.last() {
                            l.last = Some(*s);
                        } else if first {
                            l.last = Some((0, 0));
                        }
                        let grew = !new.is_empty();
                        l.lines.extend(new.into_iter().map(|(_, t)| t));
                        if l.lines.len() > MAX_LOG {
                            let n = l.lines.len() - MAX_LOG;
                            l.lines.drain(..n);
                        }
                        l.error = None;
                        if grew || first {
                            l.scroll.scroll_to_item(l.lines.len().saturating_sub(1), gpui::ScrollStrategy::Bottom);
                            cx.notify();
                        }
                    }
                    Err(e) => {
                        l.error = Some(e);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Start, Stop, Restart, Remove of a container; Remove of an image.
    fn docker_action(&mut self, e: usize, id: String, what: &'static str, cx: &mut Context<Self>) {
        let Some(ev) = self.docker.engines.get_mut(e) else { return };
        if !ev.busy.insert(id.clone()) {
            return;
        }
        let client = ev.client.clone();
        let spec = ev.engine.clone();
        self.docker.confirm = None;
        let task = cx.background_executor().spawn({
            let id = id.clone();
            async move {
                match what {
                    "start" => client.start(&id),
                    "stop" => client.stop(&id),
                    "restart" => client.restart(&id),
                    "remove" => client.remove(&id, false),
                    "remove-image" => client.remove_image(&id),
                    _ => Ok(()),
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(i) = this.docker.engines.iter().position(|x| x.engine == spec) else { return };
                this.docker.engines[i].busy.remove(&id);
                if let Err(err) = res {
                    this.show_toast(err, true, cx);
                }
                if what == "start" || what == "restart" {
                    // The log goes on from where it was.
                    if let Some(l) = this.docker.log.as_mut().filter(|l| l.id == id) {
                        l.last = l.last.filter(|s| s.0 > 0);
                    }
                }
                this.docker_refresh(i, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn docker_inspect(&mut self, e: usize, id: String, cx: &mut Context<Self>) {
        if self.docker.inspect.as_ref().is_some_and(|(x, _)| *x == id) {
            self.docker.inspect = None;
            cx.notify();
            return;
        }
        let Some(client) = self.docker.engines.get(e).map(|x| x.client.clone()) else { return };
        let task = cx.background_executor().spawn({
            let id = id.clone();
            async move { client.inspect(&id) }
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                match res {
                    Ok(text) => this.docker.inspect = Some((id, text)),
                    Err(err) => this.show_toast(err, true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A shell in the container, in the Terminal: through ssh for a host's engine, else with
    /// the local `docker` CLI.
    fn docker_terminal(&mut self, e: usize, c: &Container, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ev) = self.docker.engines.get(e) else { return };
        let shell = "command -v bash >/dev/null 2>&1 && exec bash || exec sh";
        let (program, args) = match &ev.engine {
            Engine::Ssh(host) => {
                let mut a = vec!["-t".to_string()];
                a.extend(brisk_run::ssh::connect_args(host));
                a.push(format!("docker exec -it {} sh -c {}", brisk_run::ssh::quote(&c.id), brisk_run::ssh::quote(shell)));
                (brisk_run::ssh::ssh_exe().display().to_string(), a)
            }
            other => {
                let Some(docker) = docker_cli() else {
                    self.show_toast("A terminal in a container needs the docker command (install the Docker CLI)".into(), true, cx);
                    return;
                };
                (docker, vec!["-H".into(), other.spec(), "exec".into(), "-it".into(), c.id.clone(), "sh".into(), "-c".into(), shell.into()])
            }
        };
        let label = c.name.clone();
        let fresh = self.terminal.as_ref().is_none_or(|t| t.read(cx).is_empty());
        if fresh {
            self.bottom = None;
            self.toggle_terminal(window, cx);
        }
        if let Some(t) = self.terminal.clone() {
            t.update(cx, |t, cx| {
                t.new_tab_command(&label, program, args, fresh);
                cx.notify();
            });
            self.bottom = Some(BottomTool::Terminal);
            window.focus(&t.read(cx).focus_handle(cx));
        }
        cx.notify();
    }

    // --- Interpreters in containers ---------------------------------------------------------

    /// Add Docker Interpreter: the engines' running containers, listed as they load.
    pub(super) fn docker_interpreter_start(&mut self, cx: &mut Context<Self>) {
        self.docker.load();
        self.docker.project = brisk_run::devcontainer::targets(&self.root);
        for i in 0..self.docker.engines.len() {
            self.docker_refresh(i, cx);
        }
        self.open_popup(super::PopupKind::DockerContainers);
        cx.notify();
    }

    pub(super) fn docker_container_items(&self, q: &str) -> Vec<PopupItem> {
        let ql = q.trim().to_lowercase();
        let mut v = Vec::new();
        let mut waiting = false;
        for e in &self.docker.engines {
            let Some(via) = exec_via(&e.engine) else { continue };
            waiting |= e.loading && e.refreshed.is_none();
            for (i, t) in self.docker.project.iter().enumerate() {
                if !t.label().to_lowercase().contains(&ql) {
                    continue;
                }
                v.push(PopupItem {
                    label: t.label(),
                    detail: format!("{} · {}", t.file(), e.engine.label()),
                    hint: String::new(),
                    target: Target::DockerUp(i, via.clone(), false),
                });
            }
            let mut rebuild = Vec::new();
            for (i, t) in self.docker.project.iter().enumerate() {
                let label = format!("Rebuild {}", t.label());
                if matches!(t, brisk_run::devcontainer::Target::Dev { .. }) && label.to_lowercase().contains(&ql) {
                    rebuild.push(PopupItem {
                        label,
                        detail: format!("a new container from a fresh image · {}", e.engine.label()),
                        hint: String::new(),
                        target: Target::DockerUp(i, via.clone(), true),
                    });
                }
            }
            for c in e.containers.iter().filter(|c| c.running()) {
                if !(c.name.to_lowercase().contains(&ql) || c.image.to_lowercase().contains(&ql)) {
                    continue;
                }
                let host = brisk_run::ssh::container_host(&c.name, via.as_deref());
                if brisk_run::ssh::check_host(&host).is_err() {
                    continue;
                }
                v.push(PopupItem {
                    label: c.name.clone(),
                    detail: format!("{} · {}", c.image, e.engine.label()),
                    hint: String::new(),
                    target: Target::DockerPython(host),
                });
            }
            // Rebuilds last: they are what one picks least often.
            v.extend(rebuild);
        }
        if waiting {
            v.push(PopupItem { label: "Loading containers…".into(), detail: String::new(), hint: String::new(), target: Target::Cancel });
        } else if v.is_empty() {
            let none = self.docker.engines.iter().all(|e| exec_via(&e.engine).is_none());
            v.push(PopupItem {
                label: if none { "No Docker engine".into() } else { "No running container".into() },
                detail: if none {
                    "add one in Services (Alt+8) with + on Docker; a local engine needs the docker command".into()
                } else {
                    "start the project's container (docker compose up), then add it here".into()
                },
                hint: String::new(),
                target: Target::Cancel,
            });
        }
        v
    }

    /// A dev container or Compose service of the project: brought up on the engine (built,
    /// started, its postCreateCommand run; `rebuild` makes the container anew from a fresh
    /// image), then its Pythons are listed as for a running container.
    pub(super) fn docker_up(&mut self, i: usize, via: Option<String>, rebuild: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.require_trust(cx) {
            return;
        }
        self.popup = None;
        let Some(target) = self.docker.project.get(i).cloned() else { return };
        let place = via.clone().unwrap_or_else(|| "this machine".into());
        let what = if rebuild { "rebuilding" } else { "starting" };
        self.status = format!("{}: {what} on {place}…", target.label());
        cx.notify();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<String>();
        let root = self.root.clone();
        let (t, v) = (target.clone(), via.clone());
        let task = cx.background_executor().spawn(async move {
            let progress = move |m: &str| {
                let _ = tx.unbounded_send(m.to_string());
            };
            brisk_run::devcontainer::up(&root, &t, v.as_deref(), rebuild, &progress)
        });
        cx.spawn_in(window, async move |this, cx| {
            use futures::StreamExt as _;
            let label = target.label();
            while let Some(m) = rx.next().await {
                let _ = this.update(cx, |this, cx| {
                    this.status = format!("{label}: {m}");
                    cx.notify();
                });
            }
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok(up) => {
                    let host = brisk_run::ssh::container_host(&up.container, via.as_deref());
                    if let (Some(v), false) = (via.as_deref(), up.ports.is_empty()) {
                        this.docker_tunnel(host.clone(), up.container.clone(), v.to_string(), up.ports.clone(), cx);
                    }
                    this.docker.mount = up.workspace.map(|w| (host.clone(), w));
                    this.ssh_pick_host(host, window, cx);
                }
                Err(e) => {
                    this.status = format!("{label}: {e}");
                    this.show_toast(format!("Cannot start {label} on {place}: {e}"), true, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// A click on a Compose or Dockerfile run icon: Up / Build on each engine that can run
    /// the docker CLI (this machine's, or a host's over ssh).
    pub(super) fn docker_mark_menu(
        &mut self,
        path: std::path::PathBuf,
        mark: brisk_run::devcontainer::DockerMark,
        at: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        use super::menu_ui::Entry;
        use brisk_run::devcontainer::DockerMark;
        self.docker.load();
        let what = match &mark {
            DockerMark::Compose(Some(s)) => format!("Up '{s}'"),
            DockerMark::Compose(None) => "Up All Services".to_string(),
            DockerMark::Build => "Build Image".to_string(),
        };
        let mut entries = Vec::new();
        for e in &self.docker.engines {
            let Some(via) = exec_via(&e.engine) else { continue };
            let (path, mark) = (path.clone(), mark.clone());
            entries.push(Entry::Item {
                label: format!("{what} in {}", e.engine.label()),
                shortcut: String::new(),
                enabled: true,
                run: std::rc::Rc::new(move |this: &mut Workspace, w: &mut Window, cx: &mut Context<Workspace>| {
                    this.docker_mark_run(path.clone(), mark.clone(), via.clone(), w, cx)
                }),
            });
        }
        if entries.is_empty() {
            entries.push(Entry::Item {
                label: "No Docker engine: add one in Services (Alt+8)".into(),
                shortcut: String::new(),
                enabled: false,
                run: std::rc::Rc::new(|_: &mut Workspace, _: &mut Window, _: &mut Context<Workspace>| {}),
            });
        }
        self.open_menu(at, entries, cx);
    }

    /// Runs a Compose or Dockerfile icon's command in a Run tab, after uploading the project
    /// for an engine over ssh.
    pub(super) fn docker_mark_run(
        &mut self,
        path: std::path::PathBuf,
        mark: brisk_run::devcontainer::DockerMark,
        via: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use brisk_run::devcontainer::{self as dc, DockerMark};
        // The Compose file or Dockerfile is the project's: it builds and runs its containers.
        if !self.require_trust(cx) {
            return;
        }
        let Ok(rel) = path.strip_prefix(&self.root) else {
            self.show_toast("Only files of the project can be run on a Docker engine".into(), true, cx);
            return;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        let name = match &mark {
            DockerMark::Compose(Some(s)) => format!("{rel}: {s}"),
            DockerMark::Compose(None) => rel.clone(),
            DockerMark::Build => format!("{rel}: build"),
        };
        let root = self.root.clone();
        if via.is_some() {
            self.status = format!("'{name}': uploading the project…");
            cx.notify();
        }
        let v = via.clone();
        let task = cx.background_executor().spawn(async move { dc::project_dir(&root, v.as_deref()) });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok(dir) => {
                    let args = dc::mark_args(&this.root, via.as_deref(), &dir, &rel, &mark);
                    let cmd = dc::docker_command(&this.root, via.as_deref(), &dir, &args);
                    let cfg = brisk_run::RunConfig { name, ..Default::default() };
                    this.run_command_now(cfg, cmd, None, window, cx);
                }
                Err(e) => this.show_toast(format!("'{name}': {e}"), true, cx),
            });
        })
        .detach();
    }

    /// Keeps a dev container's forwardPorts open here (replacing an older tunnel to it).
    fn docker_tunnel(&mut self, host: String, container: String, via: String, ports: Vec<u16>, cx: &mut Context<Self>) {
        self.docker.tunnels.remove(&host);
        let task = cx
            .background_executor()
            .spawn(async move { brisk_run::ssh::port_tunnel(&container, &via, &ports).and_then(|mut c| c.spawn().map_err(|e| e.to_string())) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(child) => {
                    brisk_platform::process::adopt(&child);
                    this.docker.tunnels.insert(host, Tunnel(child));
                }
                Err(e) => this.show_toast(format!("Cannot forward the dev container's ports: {e}"), true, cx),
            });
        })
        .detach();
    }

    /// The project folder mounted in the dev container `host`, once, for its interpreter.
    pub(super) fn docker_take_mount(&mut self, host: &str) -> Option<String> {
        if self.docker.mount.as_ref().is_some_and(|(h, _)| h == host) {
            self.docker.mount.take().map(|(_, w)| w)
        } else {
            None
        }
    }

    // --- Connections ------------------------------------------------------------------------

    /// "Add Docker Connection": the local engines not listed yet, `~/.ssh/config` hosts, or a
    /// typed `ssh://user@host` / `user@host`.
    pub(super) fn docker_connection_items(&self, q: &str) -> Vec<PopupItem> {
        let ql = q.trim().to_lowercase();
        let have: HashSet<Engine> = self.docker.engines.iter().map(|e| e.engine.clone()).collect();
        let mut v = Vec::new();
        #[cfg(windows)]
        for (p, label) in [(Engine::DOCKER_PIPE, "Docker Desktop"), (Engine::PODMAN_PIPE, "Podman machine")] {
            let e = Engine::Pipe(p.to_string());
            if !have.contains(&e) && label.to_lowercase().contains(&ql) {
                v.push(PopupItem { label: label.into(), detail: e.spec(), hint: String::new(), target: Target::DockerConnect(e.spec()) });
            }
        }
        for h in brisk_run::ssh::config_hosts() {
            let e = Engine::Ssh(h.clone());
            if !have.contains(&e) && h.to_lowercase().contains(&ql) {
                v.push(PopupItem {
                    label: format!("Docker on {h}"),
                    detail: "ssh, ~/.ssh/config".into(),
                    hint: String::new(),
                    target: Target::DockerConnect(e.spec()),
                });
            }
        }
        let typed = q.trim();
        let engine = Engine::parse(typed)
            .or_else(|| (!typed.is_empty() && !typed.contains(char::is_whitespace) && !typed.contains("://")).then(|| Engine::Ssh(typed.to_string())))
            .filter(|e| !have.contains(e))
            .filter(|e| !matches!(e, Engine::Ssh(h) if brisk_run::ssh::check_host(h).is_err()));
        if let Some(e) = engine {
            if !v.iter().any(|i| matches!(&i.target, Target::DockerConnect(s) if *s == e.spec())) {
                v.insert(
                    0,
                    PopupItem {
                        label: format!("Connect to {}", e.spec()),
                        detail: "DOCKER_HOST form, or user@host".into(),
                        hint: "Enter".into(),
                        target: Target::DockerConnect(e.spec()),
                    },
                );
            }
        }
        if v.is_empty() {
            v.push(PopupItem {
                label: "Type user@host".into(),
                detail: "an engine on another machine, reached with ssh (keys or the agent)".into(),
                hint: String::new(),
                target: Target::Cancel,
            });
        }
        v
    }

    pub(super) fn docker_add_connection(&mut self, spec: String, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        let Some(e) = Engine::parse(&spec) else { return };
        self.docker.load();
        if !self.docker.engines.iter().any(|x| x.engine == e) {
            self.docker.engines.push(view(e, true));
            save_engines(&self.docker.engines.iter().filter(|x| x.saved).map(|x| x.engine.clone()).collect::<Vec<_>>());
        }
        let i = self.docker.engines.iter().position(|x| x.engine.spec() == spec).unwrap_or(0);
        self.docker_refresh(i, cx);
        self.bottom = Some(BottomTool::Services);
        self.services_select(Item::DockerEngine(i), cx);
        self.docker_poll(window, cx);
        cx.notify();
    }

    fn docker_remove_connection(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.docker.engines.get(i).is_none_or(|e| !e.saved) {
            return;
        }
        self.docker.engines.remove(i);
        self.docker.log = None;
        save_engines(&self.docker.engines.iter().filter(|x| x.saved).map(|x| x.engine.clone()).collect::<Vec<_>>());
        self.services.selected = None;
        cx.notify();
    }

    // --- Tree rows --------------------------------------------------------------------------

    /// The Docker part of the Services tree.
    pub(super) fn docker_rows(&self, sel: Option<Item>, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let mut rows = Vec::new();
        let row = |id: gpui::ElementId, item: Item, indent: f32, cx: &mut Context<Self>| {
            let on = sel == Some(item);
            div()
                .id(id)
                .w_full()
                .h(ui_px(24.))
                .pl(px(indent))
                .pr(px(6.))
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .when(on, |d| d.bg(Theme::selection_row()))
                .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, _, w, cx| {
                        this.services_select(item, cx);
                        w.focus(&this.services.focus.clone());
                    }),
                )
        };
        let detail = |t: String| div().flex_1().min_w_0().overflow_hidden().one_line().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(t);
        let chevron = |open: bool| crate::icons::ui_icon(if open { "chevron-down" } else { "chevron-right" }, 12., Theme::text_muted());
        for (i, e) in self.docker.engines.iter().enumerate() {
            let state = match (&e.error, &e.info) {
                (Some(_), _) => "cannot connect".to_string(),
                (None, Some(info)) => format!("{} running · {}", info.running, info.version),
                (None, None) => "connecting…".to_string(),
            };
            rows.push(
                row(("dk-engine", i).into(), Item::DockerEngine(i), 4., cx)
                    .child(div().id(("dk-fold", i)).flex().items_center().child(chevron(e.expanded)).on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(e) = this.docker.engines.get_mut(i) {
                                e.expanded = !e.expanded;
                            }
                            cx.notify();
                        }),
                    ))
                    .child(crate::icons::ui_icon("hard-drive", 13., if e.error.is_some() { Theme::error() } else { Theme::accent() }))
                    .child(div().flex_shrink_0().whitespace_nowrap().child(e.engine.label()))
                    .child(detail(state))
                    .into_any_element(),
            );
            if !e.expanded {
                continue;
            }
            for c in &e.containers {
                let k = key(&c.id);
                let color = if c.running() { Theme::file_added() } else { Theme::text_muted() };
                let name = match &c.compose {
                    Some((p, s)) if !s.is_empty() && c.name.starts_with(p.as_str()) => c.name.clone(),
                    Some((p, _)) => format!("{p} / {}", c.name),
                    None => c.name.clone(),
                };
                rows.push(
                    row(("dk-c", k).into(), Item::Container(i, k), 24., cx)
                        .child(div().w(px(10.)).flex().items_center().child(crate::icons::glyph(if c.running() { "▶" } else { "■" }, 10., color)))
                        .child(div().flex_shrink_0().whitespace_nowrap().child(name))
                        .child(detail(c.image.clone()))
                        .into_any_element(),
                );
            }
            if !e.images.is_empty() {
                let open = e.images_open;
                rows.push(
                    row(("dk-images", i).into(), Item::Images(i), 20., cx)
                        .child(chevron(open))
                        .child(div().flex_shrink_0().child("Images"))
                        .child(detail(e.images.len().to_string()))
                        .into_any_element(),
                );
                if open {
                    for im in &e.images {
                        let k = key(&im.id);
                        rows.push(
                            row(("dk-i", k).into(), Item::Image(i, k), 40., cx)
                                .child(crate::icons::ui_icon("file", 12., Theme::text_muted()))
                                .child(div().flex_shrink_0().whitespace_nowrap().child(im.name()))
                                .child(detail(brisk_docker::size_text(im.size)))
                                .into_any_element(),
                        );
                    }
                }
            }
        }
        rows
    }

    /// Enter or a click on Images: fold or unfold the list.
    pub(super) fn docker_toggle(&mut self, item: Item, cx: &mut Context<Self>) {
        match item {
            Item::Images(i) => {
                if let Some(e) = self.docker.engines.get_mut(i) {
                    e.images_open = !e.images_open;
                }
            }
            Item::DockerEngine(i) => {
                if let Some(e) = self.docker.engines.get_mut(i) {
                    e.expanded = !e.expanded;
                }
            }
            _ => return,
        }
        cx.notify();
    }

    // --- Right pane -------------------------------------------------------------------------

    pub(super) fn render_docker_pane(&mut self, item: Item, cx: &mut Context<Self>) -> gpui::AnyElement {
        use crate::ui_kit;
        let bar = || div().flex().flex_wrap().items_center().gap(px(6.)).px(px(10.)).py(px(5.)).border_b_1().border_color(Theme::divider());
        let line = |k: &str, v: String| {
            div()
                .flex()
                .gap(px(10.))
                .child(div().w(px(110.)).flex_shrink_0().text_color(Theme::text_muted()).child(k.to_string()))
                .child(div().flex_1().min_w_0().child(v))
        };
        let confirm = |this: &Self, cx: &mut Context<Self>| -> Option<gpui::AnyElement> {
            let (e, id, name) = this.docker.confirm.clone()?;
            let image = matches!(this.services.selected, Some(Item::Image(..)));
            Some(
                bar()
                    .bg(Theme::panel())
                    .child(crate::icons::ui_icon("triangle-alert", 14., Theme::warning()))
                    .child(format!("Remove {} {name}?", if image { "image" } else { "container" }))
                    .child(ui_kit::button("dk-yes", "Remove", true, true).on_click(cx.listener(move |this, _, _, cx| {
                        this.docker_action(e, id.clone(), if image { "remove-image" } else { "remove" }, cx);
                    })))
                    .child(ui_kit::button("dk-no", "Cancel", true, false).on_click(cx.listener(|this, _, _, cx| {
                        this.docker.confirm = None;
                        cx.notify();
                    })))
                    .into_any_element(),
            )
        };
        match item {
            Item::DockerEngine(i) => {
                let Some(e) = self.docker.engines.get(i) else { return div().into_any_element() };
                let saved = e.saved;
                let mut body = div().flex().flex_col().gap(px(4.)).p(px(12.)).text_size(ui_px(12.5)).child(line("Engine", e.engine.spec()));
                if let Some(info) = &e.info {
                    body = body
                        .child(line("Version", format!("Docker {}", info.version)))
                        .child(line("System", info.os.clone()))
                        .child(line("Resources", format!("{} CPUs, {:.1} GB memory", info.cpus, info.memory as f64 / 1073741824.)))
                        .child(line("Containers", format!("{} ({} running)", info.containers, info.running)))
                        .child(line("Images", info.images.to_string()));
                }
                if let Some(err) = &e.error {
                    body = body.child(div().pt(px(6.)).text_color(Theme::error()).child(err.clone()));
                }
                let toolbar = bar()
                    .child(ui_kit::tool_title(e.engine.label()))
                    .child(ui_kit::icon_button("dk-refresh", "rotate-cw", !e.loading).on_click(cx.listener(move |this, _, _, cx| this.docker_refresh(i, cx))))
                    .when(saved, |d| {
                        d.child(
                            ui_kit::button("dk-forget", "Remove Connection", true, false)
                                .on_click(cx.listener(move |this, _, _, cx| this.docker_remove_connection(i, cx))),
                        )
                    });
                div().size_full().flex().flex_col().child(toolbar).child(body).into_any_element()
            }
            Item::Images(i) => {
                let n = self.docker.engines.get(i).map(|e| e.images.len()).unwrap_or(0);
                crate::ui_kit::empty_state("file", format!("{n} images. Select one to see it, or press Enter to fold the list.")).into_any_element()
            }
            Item::Image(i, k) => {
                let Some(im) = self.docker.image(i, k).cloned() else { return div().into_any_element() };
                let busy = self.docker.engines.get(i).is_some_and(|e| e.busy.contains(&im.id));
                let (id, name) = (im.id.clone(), im.name());
                let toolbar = bar().child(ui_kit::tool_title(name.clone())).child(ui_kit::button("dk-rmi", "Remove", !busy, false).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.docker.confirm = Some((i, id.clone(), name.clone()));
                        cx.notify();
                    },
                )));
                let tags = if im.tags.is_empty() { "<none>".to_string() } else { im.tags.join(", ") };
                let body = div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .p(px(12.))
                    .text_size(ui_px(12.5))
                    .child(line("Tags", tags))
                    .child(line("ID", im.id.clone()))
                    .child(line("Size", brisk_docker::size_text(im.size)))
                    .child(line("Created", ago(im.created)));
                div().size_full().flex().flex_col().child(toolbar).children(confirm(self, cx)).child(body).into_any_element()
            }
            Item::Container(i, k) => {
                let Some(c) = self.docker.container(i, k).cloned() else { return div().into_any_element() };
                let busy = self.docker.engines.get(i).is_some_and(|e| e.busy.contains(&c.id));
                let running = c.running();
                let tip = |t: &'static str| move |_: &mut gpui::Window, cx: &mut gpui::App| cx.new(|_| super::Tip(t.into())).into();
                // Icons first, in a fixed order, so they stay put as the state changes and fit
                // a small screen; the name and the status take what is left.
                let act =
                    |id: &'static str, icon: &'static str, label: &'static str, what: &'static str, enabled: bool, cid: String, cx: &mut Context<Self>| {
                        ui_kit::icon_button(id, icon, enabled && !busy).tooltip(tip(label)).on_click(cx.listener(move |this, _, _, cx| {
                            if enabled {
                                this.docker_action(i, cid.clone(), what, cx);
                            }
                        }))
                    };
                let (id1, id2, name) = (c.id.clone(), c.id.clone(), c.name.clone());
                let term_c = c.clone();
                let inspecting = self.docker.inspect.as_ref().is_some_and(|(x, _)| *x == c.id);
                let toolbar = bar()
                    .flex_nowrap()
                    .child(act("dk-start", "play", "Start", "start", !running, c.id.clone(), cx))
                    .child(act("dk-stop", "stop-solid", "Stop", "stop", running, c.id.clone(), cx))
                    .child(act("dk-restart", "rotate-cw", "Restart", "restart", running, c.id.clone(), cx))
                    .child(ui_kit::icon_button("dk-term", "terminal", running).tooltip(tip("Terminal (exec a shell)")).on_click(cx.listener(
                        move |this, _, w, cx| {
                            if term_c.running() {
                                this.docker_terminal(i, &term_c, w, cx);
                            }
                        },
                    )))
                    .child(
                        ui_kit::icon_button("dk-inspect", if inspecting { "list" } else { "file-text" }, true)
                            .tooltip(tip(if inspecting { "Show Log" } else { "Inspect" }))
                            .on_click(cx.listener(move |this, _, _, cx| this.docker_inspect(i, id1.clone(), cx))),
                    )
                    .child(ui_kit::icon_button("dk-rm", "x", !running && !busy).tooltip(tip("Remove")).on_click(cx.listener(move |this, _, _, cx| {
                        if !running {
                            this.docker.confirm = Some((i, id2.clone(), name.clone()));
                            cx.notify();
                        }
                    })))
                    .child(div().w(px(6.)).flex_shrink_0())
                    .child(div().flex_shrink_0().max_w(px(260.)).overflow_hidden().one_line().child(ui_kit::tool_title(c.name.clone())))
                    .child(div().min_w_0().overflow_hidden().one_line().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(c.status.clone()));
                let ports = c.ports_text();
                let sub = div()
                    .flex()
                    .gap(px(14.))
                    .px(px(10.))
                    .py(px(3.))
                    .text_size(ui_px(11.5))
                    .text_color(Theme::text_dim())
                    .border_b_1()
                    .border_color(Theme::divider())
                    .child(format!("{} · {}", c.image, c.short_id()))
                    .when(!ports.is_empty(), |d| d.child(format!("ports {ports}")))
                    .when_some(c.compose.clone(), |d, (p, s)| d.child(format!("compose {p}/{s}")));
                let content: gpui::AnyElement = if let Some((_, text)) = self.docker.inspect.as_ref().filter(|(x, _)| *x == c.id) {
                    div()
                        .id("dk-inspect-text")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(px(8.))
                        .font_family(mono_font())
                        .text_size(ui_px(12.))
                        .whitespace_normal()
                        .children(text.lines().map(|l| div().child(l.to_string())))
                        .into_any_element()
                } else {
                    self.render_docker_log(cx)
                };
                div().size_full().flex().flex_col().child(toolbar).children(confirm(self, cx)).child(sub).child(content).into_any_element()
            }
            _ => div().into_any_element(),
        }
    }

    fn render_docker_log(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(l) = &self.docker.log else { return div().into_any_element() };
        if let Some(e) = &l.error {
            return div().p(px(12.)).text_color(Theme::error()).child(e.clone()).into_any_element();
        }
        if l.lines.is_empty() {
            let t = if l.last.is_none() { "Reading the log…" } else { "The container has written nothing yet" };
            return div().p(px(12.)).text_color(Theme::text_muted()).child(t).into_any_element();
        }
        let n = l.lines.len();
        let scroll = l.scroll.clone();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .child(
                uniform_list(
                    "dk-log",
                    n,
                    cx.processor(|this, range: std::ops::Range<usize>, _, _| {
                        let Some(l) = &this.docker.log else { return Vec::new() };
                        range
                            .filter_map(|i| l.lines.get(i))
                            .map(|t| div().px(px(8.)).h(ui_px(18.)).whitespace_nowrap().child(t.clone()).into_any_element())
                            .collect()
                    }),
                )
                .flex_1()
                .font_family(mono_font())
                .text_size(ui_px(12.))
                .track_scroll(scroll),
            )
            .into_any_element()
    }
}

/// "3 days ago" for a Unix time.
fn ago(t: i64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let s = (now - t).max(0);
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} minutes ago", s / 60),
        3600..=86399 => format!("{} hours ago", s / 3600),
        _ => format!("{} days ago", s / 86400),
    }
}

/// The local `docker` CLI, if installed.
fn docker_cli() -> Option<String> {
    let p = brisk_run::ssh::docker_exe();
    p.is_file().then(|| p.display().to_string())
}

/// How a container interpreter reaches containers of this engine: the SSH host, `None` for
/// the local CLI's default engine; not at all for another local engine (Podman's pipe).
fn exec_via(engine: &Engine) -> Option<Option<String>> {
    match engine {
        Engine::Ssh(h) => Some(Some(h.clone())),
        Engine::Pipe(p) if p == Engine::DOCKER_PIPE => docker_cli().map(|_| None),
        Engine::Unix(_) => docker_cli().map(|_| None),
        Engine::Pipe(_) => None,
    }
}
