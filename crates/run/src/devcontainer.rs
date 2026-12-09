//! Containers the project describes itself: `.devcontainer/devcontainer.json` and Compose
//! files. [`targets`] lists what can be brought up, [`up`] brings one up on a Docker engine
//! (this machine's, through the `docker` CLI, or another machine's over ssh, where the
//! project is uploaded first) and returns the container's name, for a Docker interpreter.

use crate::ssh::{self, quote};
use serde_json::Value;
use std::path::Path;

mod features;

/// Compose file names, in the order `docker compose` looks for them.
const COMPOSE_FILES: [&str; 4] = ["compose.yaml", "compose.yml", "docker-compose.yaml", "docker-compose.yml"];

/// Keeps a dev container running whatever its image's command does, as the Dev Containers
/// CLI does.
const KEEP_ALIVE: &str = "trap 'exit 0' 15; while sleep 1000 & wait $!; do :; done";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A `devcontainer.json`: its folder (relative to the project) and its `name`.
    Dev { file: String, name: String },
    /// A service of a Compose file (relative to the project).
    Compose { file: String, service: String },
}

impl Target {
    pub fn label(&self) -> String {
        match self {
            Target::Dev { name, .. } => format!("Dev Container: {name}"),
            Target::Compose { service, .. } => format!("Compose: {service}"),
        }
    }

    pub fn file(&self) -> &str {
        match self {
            Target::Dev { file, .. } | Target::Compose { file, .. } => file,
        }
    }
}

/// What the project can bring up: its dev container(s), then the services of its Compose
/// file. A dev container that is itself a Compose service is listed once, as the dev
/// container.
pub fn targets(root: &Path) -> Vec<Target> {
    let mut v = Vec::new();
    let mut files = vec![".devcontainer/devcontainer.json".to_string(), ".devcontainer.json".to_string()];
    if let Ok(rd) = std::fs::read_dir(root.join(".devcontainer")) {
        let mut subs: Vec<String> = rd
            .flatten()
            .filter(|e| e.path().join("devcontainer.json").is_file())
            .map(|e| format!(".devcontainer/{}/devcontainer.json", e.file_name().to_string_lossy()))
            .collect();
        subs.sort();
        files.extend(subs);
    }
    for f in files {
        let Some(spec) = std::fs::read_to_string(root.join(&f)).ok().and_then(|s| parse_jsonc(&s)) else { continue };
        let name = spec.get("name").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| project_name(root));
        v.push(Target::Dev { file: f, name });
    }
    if let Some(file) = COMPOSE_FILES.iter().find(|f| root.join(f).is_file()) {
        let text = std::fs::read_to_string(root.join(file)).unwrap_or_default();
        for service in compose_services(&text) {
            v.push(Target::Compose { file: file.to_string(), service });
        }
    }
    v
}

/// The service names of a Compose file: the keys one level under the top-level `services:`.
/// Enough of YAML for the block style Compose files use.
pub fn compose_services(text: &str) -> Vec<String> {
    compose_lines(text).into_iter().filter_map(|(_, s)| s).collect()
}

/// The `services:` line of a Compose file (None) and the line of each service (its name),
/// 0-based.
fn compose_lines(text: &str) -> Vec<(usize, Option<String>)> {
    let mut out = Vec::new();
    let mut inside = false;
    let mut indent: Option<usize> = None;
    for (n, line) in text.lines().enumerate() {
        let t = line.trim_end();
        if t.trim_start().is_empty() || t.trim_start().starts_with('#') {
            continue;
        }
        let lead = t.len() - t.trim_start().len();
        if lead == 0 {
            inside = t.starts_with("services:");
            if inside {
                out.push((n, None));
            }
            indent = None;
            continue;
        }
        if !inside {
            continue;
        }
        let level = *indent.get_or_insert(lead);
        if lead != level {
            continue;
        }
        if let Some(key) = t.trim_start().strip_suffix(':').or_else(|| t.trim_start().split_once(':').filter(|(_, r)| r.trim().is_empty()).map(|(k, _)| k)) {
            let key = key.trim().trim_matches('"').trim_matches('\'');
            if !key.is_empty() && !key.starts_with('-') {
                out.push((n, Some(key.to_string())));
            }
        }
    }
    out
}

/// A run icon of a Compose file or a Dockerfile, as PyCharm puts them in the gutter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DockerMark {
    /// `docker compose up -d`: every service (on `services:`) or one.
    Compose(Option<String>),
    /// `docker build` of a Dockerfile (on its first `FROM`).
    Build,
}

/// `compose.yaml`, `docker-compose.yml`, `compose.prod.yaml` and the like.
pub fn is_compose_file(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    (n.starts_with("compose") || n.starts_with("docker-compose")) && (n.ends_with(".yml") || n.ends_with(".yaml"))
}

/// `Dockerfile`, `Dockerfile.dev`, `app.dockerfile`.
pub fn is_dockerfile(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n == "dockerfile" || n.starts_with("dockerfile.") || n.ends_with(".dockerfile")
}

/// The run icons of the file `name` with `text`: (0-based line, what it runs).
pub fn docker_marks(name: &str, text: &str) -> Vec<(usize, DockerMark)> {
    if is_compose_file(name) {
        return compose_lines(text).into_iter().map(|(n, s)| (n, DockerMark::Compose(s))).collect();
    }
    if is_dockerfile(name) {
        let from = text.lines().position(|l| l.trim_start().get(..5).is_some_and(|w| w.eq_ignore_ascii_case("from ")));
        return from.map(|n| (n, DockerMark::Build)).into_iter().collect();
    }
    Vec::new()
}

/// The project folder where the engine behind `via` sees it: uploaded to
/// `~/litebrisk-projects/<name>` for an engine over ssh, the folder itself here. Blocks.
pub fn project_dir(root: &Path, via: Option<&str>) -> Result<String, String> {
    match via {
        Some(h) => {
            let home = ssh::run_script(h, "printf %s \"$HOME\"", None)?;
            let dir = ssh::default_remote_root(&home, root);
            ssh::sync(h, root, &dir)?;
            Ok(dir)
        }
        None => Ok(root.display().to_string()),
    }
}

/// The `docker` arguments of `mark` in the file `file` (relative to the project, with `/`),
/// the project being at `dir` for the engine behind `via`.
pub fn mark_args(root: &Path, via: Option<&str>, dir: &str, file: &str, mark: &DockerMark) -> Vec<String> {
    let place = Place { via, dir: dir.to_string(), root };
    let name = project_name(root);
    match mark {
        DockerMark::Compose(service) => {
            let mut a = vec!["compose".to_string(), "-f".into(), place.path(file), "-p".into(), name, "up".into(), "-d".into()];
            a.extend(service.clone());
            a
        }
        DockerMark::Build => {
            let (folder, base) = file.rsplit_once('/').unwrap_or(("", file));
            // `Dockerfile` builds `<project>:latest`; `Dockerfile.dev` and `dev.dockerfile`
            // build `<project>-dev:latest`.
            let lower = base.to_ascii_lowercase();
            let suffix = lower.strip_prefix("dockerfile.").or_else(|| lower.strip_suffix(".dockerfile")).unwrap_or("");
            let tag = if suffix.is_empty() { format!("{name}:latest") } else { format!("{name}-{}:latest", project_name(Path::new(suffix))) };
            let context = if folder.is_empty() { "." } else { folder };
            vec!["build".to_string(), "-t".into(), tag, "-f".into(), place.path(file), place.path(context)]
        }
    }
}

/// A Run tab's process for `docker args…` in the project folder `dir`: through ssh for an
/// engine's host, else the local CLI.
pub fn docker_command(root: &Path, via: Option<&str>, dir: &str, args: &[String]) -> crate::Command {
    match via {
        Some(h) => {
            let line: Vec<String> = args.iter().map(|a| quote(a)).collect();
            let mut a = ssh::connect_args(h);
            a.push(format!("cd {} && docker {}", quote(dir), line.join(" ")));
            crate::Command { program: ssh::ssh_exe(), args: a, cwd: root.to_path_buf(), env: Default::default() }
        }
        None => crate::Command { program: ssh::docker_exe(), args: args.to_vec(), cwd: root.to_path_buf(), env: Default::default() },
    }
}

/// JSON with comments and trailing commas, as `devcontainer.json` allows.
pub fn parse_jsonc(s: &str) -> Option<Value> {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let mut in_str = false;
    while i < b.len() {
        let c = b[i];
        if in_str {
            if c == b'\\' && i + 1 < b.len() {
                out.push_str(&s[i..i + 2]);
                i += 2;
                continue;
            }
            if c == b'"' {
                in_str = false;
            }
        } else if c == b'"' {
            in_str = true;
        } else if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i += 2;
            continue;
        } else if c == b',' {
            // A trailing comma: the next thing that is not blank closes the object or array.
            let next = s[i + 1..].trim_start();
            let next = strip_comments_start(next);
            if next.starts_with('}') || next.starts_with(']') {
                i += 1;
                continue;
            }
        }
        let ch = s[i..].chars().next()?;
        out.push(ch);
        i += ch.len_utf8();
    }
    serde_json::from_str(&out).ok()
}

fn strip_comments_start(mut s: &str) -> &str {
    loop {
        if let Some(r) = s.strip_prefix("//") {
            s = r.split_once('\n').map(|(_, r)| r).unwrap_or("").trim_start();
        } else if let Some(r) = s.strip_prefix("/*") {
            s = r.split_once("*/").map(|(_, r)| r).unwrap_or("").trim_start();
        } else {
            return s;
        }
    }
}

/// The project folder's name as Docker accepts it in names: lowercase letters, digits, `_`
/// and `-`.
pub fn project_name(root: &Path) -> String {
    let n: String = root
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let n = n.trim_matches('-').to_string();
    if n.is_empty() {
        "project".into()
    } else {
        n
    }
}

/// [`project_name`] and a short hash of the whole path, for what Litebrisk IDE itself names per
/// project (a dev container and its images): `C:\a\backend` and `C:\b\backend` must not
/// share a container, or bringing up one removes the other's.
pub fn unique_name(root: &Path) -> String {
    format!("{}-{:06x}", project_name(root), path_hash(root))
}

/// A short hash of the whole project path (as Windows compares paths there), the same on
/// every open.
pub(crate) fn path_hash(root: &Path) -> u64 {
    let path = root.to_string_lossy();
    let key = if cfg!(windows) { path.to_lowercase().replace('/', "\\") } else { path.into_owned() };
    fnv(key.trim_end_matches(['\\', '/']).as_bytes()) & 0xff_ffff
}

/// The label that records, on each dev container, the project folder it was made for.
const PROJECT_LABEL: &str = "litebrisk.project";

/// The dev containers in `listing` (`docker ps` lines of `<name>\t<project folder>`) whose
/// project folder is gone while the folder it was in is still there: the project was
/// renamed or deleted. Its container would keep running and holding the forwarded ports.
/// A folder that is out of reach as a whole (a drive or share not connected) is not taken
/// for gone.
fn orphaned_containers(listing: &str, ours: &str) -> Vec<String> {
    listing
        .lines()
        .filter_map(|l| l.trim().split_once('\t'))
        .filter(|(name, dir)| {
            let dir = Path::new(dir.trim());
            *name != ours && !dir.as_os_str().is_empty() && !dir.exists() && dir.parent().is_some_and(Path::exists)
        })
        .map(|(name, _)| name.to_string())
        .collect()
}

/// A brought-up container: its name, and the project folder inside it when the project is
/// mounted there (a dev container's `workspaceFolder`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Up {
    pub container: String,
    pub workspace: Option<String>,
    /// `forwardPorts` of a dev container: each has a relay in the container on
    /// `relay_port(p)`; for an engine over ssh the caller keeps them open with
    /// [`ssh::port_tunnel`] (a local engine publishes them on 127.0.0.1).
    pub ports: Vec<u16>,
}

/// Where `docker` runs: this machine (the project folder as it is) or an engine's host over
/// ssh (an uploaded copy in `~/litebrisk-projects/<name>`).
struct Place<'a> {
    via: Option<&'a str>,
    /// The project folder where `docker` sees it.
    dir: String,
    root: &'a Path,
}

impl Place<'_> {
    /// Runs `docker args…` in the project folder; its output.
    fn docker(&self, args: &[String]) -> Result<String, String> {
        match self.via {
            Some(via) => {
                let line: Vec<String> = args.iter().map(|a| quote(a)).collect();
                ssh::run_script(via, &format!("cd {} && docker {}", quote(&self.dir), line.join(" ")), None)
            }
            None => {
                let out = std::process::Command::new(ssh::docker_exe())
                    .args(args)
                    .current_dir(self.root)
                    .stdin(std::process::Stdio::null())
                    .output()
                    .map_err(|e| format!("Cannot start docker: {e}"))?;
                if out.status.success() {
                    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
                } else {
                    let err = String::from_utf8_lossy(&out.stderr);
                    Err(err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("docker failed").trim().to_string())
                }
            }
        }
    }

    /// A path of the project (relative, with `/`) where `docker` sees it.
    fn path(&self, rel: &str) -> String {
        match self.via {
            Some(_) => format!("{}/{}", self.dir.trim_end_matches('/'), rel.trim_start_matches("./")),
            None => self.root.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR)).display().to_string(),
        }
    }
}

/// Brings `target` up on the engine reached through `via` (None: this machine's) and returns
/// the container to run Python in. Blocks: uploads, builds and starts can take minutes.
/// `progress` hears what is happening ("Building the image…"). `rebuild` builds the image
/// again (with Docker's cache) and makes a new container, as Rebuild Container does in other
/// IDEs; an image named in devcontainer.json is used as it is.
pub fn up(root: &Path, target: &Target, via: Option<&str>, rebuild: bool, progress: &dyn Fn(&str)) -> Result<Up, String> {
    if via.is_some() {
        progress("Uploading the project…");
    }
    let dir = project_dir(root, via)?;
    let place = Place { via, dir, root };
    match target {
        Target::Compose { file, service } => {
            compose_up(&place, root, file, service, rebuild, progress).map(|container| Up { container, workspace: None, ports: Vec::new() })
        }
        Target::Dev { file, .. } => {
            let mut up = dev_up(&place, root, file, rebuild, progress)?;
            let spec = std::fs::read_to_string(root.join(file)).ok().and_then(|t| parse_jsonc(&t)).unwrap_or_default();
            lifecycle(&place, &spec, &up.container, up.workspace.as_deref(), &["postAttachCommand"], progress)?;
            up.ports = forward_ports(&spec);
            for &p in &up.ports {
                // A relay already running from an earlier bring-up keeps the port; this one
                // then exits.
                let script = format!("P=$(command -v python3 || command -v python) && exec \"$P\" -c \"$0\" {p} {}", ssh::relay_port(p));
                place.docker(&["exec".into(), "-d".into(), up.container.clone(), "sh".into(), "-c".into(), script, ssh::RELAY.into()])?;
            }
            Ok(up)
        }
    }
}

/// The numeric ports of `forwardPorts` (`"service:port"` entries of Compose-based ones are
/// left out).
fn forward_ports(spec: &Value) -> Vec<u16> {
    let Some(Value::Array(a)) = spec.get("forwardPorts") else { return Vec::new() };
    a.iter()
        .filter_map(|v| match v {
            Value::Number(n) => n.as_u64().and_then(|n| u16::try_from(n).ok()),
            Value::String(s) => s.parse().ok(),
            _ => None,
        })
        .collect()
}

/// `docker compose up -d`; a rebuild builds the images again and recreates the containers.
fn compose_up_args(rebuild: bool) -> Vec<String> {
    let mut a = vec!["up".to_string(), "-d".into()];
    if rebuild {
        a.extend(["--build".into(), "--force-recreate".into()]);
    }
    a
}

fn compose_up(place: &Place, root: &Path, file: &str, service: &str, rebuild: bool, progress: &dyn Fn(&str)) -> Result<String, String> {
    progress(&format!("Starting {service} (docker compose up)…"));
    let base = vec!["compose".to_string(), "-f".into(), place.path(file), "-p".into(), project_name(root)];
    let mut a = base.clone();
    a.extend(compose_up_args(rebuild));
    a.push(service.to_string());
    place.docker(&a)?;
    let mut a = base;
    a.extend(["ps".into(), "--format".into(), "{{.Name}}".into(), service.to_string()]);
    let out = place.docker(&a)?;
    out.lines().map(str::trim).find(|l| !l.is_empty()).map(str::to_string).ok_or_else(|| format!("{service} is not running after docker compose up"))
}

/// `p`, relative to the project folder `folder` (with `/`), as a path relative to the project.
fn relative(folder: &str, p: &str) -> String {
    let mut parts: Vec<&str> = if folder.is_empty() { Vec::new() } else { folder.split('/').collect() };
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    }
}

fn dev_up(place: &Place, root: &Path, file: &str, rebuild: bool, progress: &dyn Fn(&str)) -> Result<Up, String> {
    let text = std::fs::read_to_string(root.join(file)).map_err(|e| format!("Cannot read {file}: {e}"))?;
    let spec = parse_jsonc(&text).ok_or_else(|| format!("{file} is not valid JSON"))?;
    let folder = file.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    // Paths in devcontainer.json are relative to its folder.
    let rel = |p: &str| relative(folder, p);
    let name = project_name(root);
    let str_of = |k: &str| spec.get(k).and_then(Value::as_str).map(str::to_string);

    // A dev container that is a Compose service.
    if let Some(compose) = spec.get("dockerComposeFile") {
        let files: Vec<String> = match compose {
            Value::String(s) => vec![s.clone()],
            Value::Array(a) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
            _ => Vec::new(),
        };
        let service = str_of("service").ok_or_else(|| format!("{file} has dockerComposeFile but no service"))?;
        progress(&format!("Starting {service} (docker compose up)…"));
        let mut base = vec!["compose".to_string()];
        for f in &files {
            base.extend(["-f".into(), place.path(&rel(f))]);
        }
        let project = format!("{name}_devcontainer");
        base.extend(["-p".into(), project.clone()]);
        let mut services = vec![service.clone()];
        if let Some(Value::Array(more)) = spec.get("runServices") {
            services.extend(more.iter().filter_map(Value::as_str).filter(|s| *s != service).map(str::to_string));
        }
        let mut a = match compose_features(place, &spec, &text, folder, &base, &project, &services, rebuild, progress)? {
            // The service runs the image with the Features, named in one more Compose file;
            // the images were built just now, so Compose builds none of them again.
            Some(over) => {
                base.extend(["-f".into(), over]);
                let mut a = base.clone();
                a.extend(["up".into(), "-d".into()]);
                if rebuild {
                    a.push("--force-recreate".into());
                }
                a
            }
            None => {
                let mut a = base.clone();
                a.extend(compose_up_args(rebuild));
                a
            }
        };
        a.extend(services);
        place.docker(&a)?;
        let mut a = base;
        a.extend(["ps".into(), "--format".into(), "{{.Name}}".into(), service.clone()]);
        let container = place
            .docker(&a)?
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(str::to_string)
            .ok_or_else(|| format!("{service} is not running after docker compose up"))?;
        let workspace = str_of("workspaceFolder");
        // Compose does not say whether it made the container, so the create commands run on
        // every bring-up here; they are meant to be safe to repeat.
        lifecycle(place, &spec, &container, workspace.as_deref(), &CREATE, progress)?;
        lifecycle(place, &spec, &container, workspace.as_deref(), &["postStartCommand"], progress)?;
        return Ok(Up { container, workspace, ports: Vec::new() });
    }

    let unique = unique_name(root);
    let container = format!("litebrisk-dev-{unique}");
    let workspace = str_of("workspaceFolder")
        .unwrap_or_else(|| format!("/workspaces/{}", root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(name.clone())));
    // A changed devcontainer.json, or project folder on the engine's side (what is mounted),
    // makes a new container; an unchanged one is started again.
    let stamp = format!("{:016x}", fnv(format!("{text}\0{}", place.dir).as_bytes()));
    let existing = place.docker(&[
        "ps".into(),
        "-a".into(),
        "--filter".into(),
        format!("name=^{container}$"),
        "--format".into(),
        "{{.State}} {{.Label \"litebrisk.devcontainer\"}}".into(),
    ])?;
    if let Some(line) = existing.lines().map(str::trim).find(|l| !l.is_empty()) {
        let (state, label) = line.split_once(' ').unwrap_or((line, ""));
        if label == stamp && !rebuild {
            if state != "running" {
                progress("Starting the dev container…");
                place.docker(&["start".into(), container.clone()])?;
                lifecycle(place, &spec, &container, Some(&workspace), &["postStartCommand"], progress)?;
            }
            return Ok(Up { container, workspace: Some(workspace), ports: Vec::new() });
        }
        progress(if rebuild { "Removing the container…" } else { "devcontainer.json changed: recreating the container…" });
        place.docker(&["rm".into(), "-f".into(), container.clone()])?;
    }

    let image = match (str_of("image"), spec.get("build").or_else(|| spec.get("dockerFile").map(|_| &spec))) {
        (Some(image), _) => image,
        (None, Some(build)) => {
            let dockerfile = build
                .get("dockerfile")
                .or_else(|| build.get("dockerFile"))
                .and_then(Value::as_str)
                .ok_or_else(|| format!("{file}: build has no dockerfile"))?;
            let context = build.get("context").and_then(Value::as_str).unwrap_or(".");
            let tag = format!("litebrisk-dev-{unique}:latest");
            progress("Building the image…");
            let mut a = vec!["build".to_string(), "-t".into(), tag.clone(), "-f".into(), place.path(&rel(dockerfile))];
            if let Some(Value::Object(args)) = build.get("args") {
                for (k, v) in args {
                    a.extend(["--build-arg".into(), format!("{k}={}", v.as_str().unwrap_or_default())]);
                }
            }
            if let Some(t) = build.get("target").and_then(Value::as_str) {
                a.extend(["--target".into(), t.to_string()]);
            }
            a.push(place.path(&rel(context)));
            place.docker(&a)?;
            tag
        }
        (None, None) => return Err(format!("{file} has neither image, build nor dockerComposeFile")),
    };
    let image = features::build(place, &spec, &text, folder, &image, &unique, rebuild, progress)?;

    // The containers of this project before it was renamed (or of a deleted project) go:
    // they would hold the same forwarded ports.
    let filter = [
        "ps".into(),
        "-a".into(),
        "--filter".into(),
        format!("label={PROJECT_LABEL}"),
        "--format".into(),
        format!("{{{{.Names}}}}\t{{{{.Label \"{PROJECT_LABEL}\"}}}}"),
    ];
    for old in place.docker(&filter).map(|l| orphaned_containers(&l, &container)).unwrap_or_default() {
        progress(&format!("Removing {old}, the container of a project folder that is gone…"));
        let _ = place.docker(&["rm".into(), "-f".into(), old]);
    }

    progress("Starting the dev container…");
    let mut a = vec![
        "run".to_string(),
        "-d".into(),
        "--name".into(),
        container.clone(),
        "--label".into(),
        format!("litebrisk.devcontainer={stamp}"),
        "--label".into(),
        format!("{PROJECT_LABEL}={}", root.display()),
        "-v".into(),
        format!("{}:{workspace}", place.dir),
        "-w".into(),
        workspace.clone(),
    ];
    if let Some(Value::Object(env)) = spec.get("containerEnv") {
        for (k, v) in env {
            a.extend(["-e".into(), format!("{k}={}", v.as_str().unwrap_or_default())]);
        }
    }
    // On this machine's engine the forwarded ports are published, to their relays.
    if place.via.is_none() {
        for p in forward_ports(&spec) {
            a.extend(["-p".into(), format!("127.0.0.1:{p}:{}", ssh::relay_port(p))]);
        }
    }
    if let Some(Value::Array(run)) = spec.get("runArgs") {
        a.extend(run.iter().filter_map(Value::as_str).map(str::to_string));
    }
    let override_cmd = spec.get("overrideCommand").and_then(Value::as_bool).unwrap_or(true);
    if override_cmd {
        a.extend(["--entrypoint".into(), "/bin/sh".into(), image, "-c".into(), KEEP_ALIVE.into()]);
    } else {
        a.push(image);
    }
    place.docker(&a)?;
    lifecycle(place, &spec, &container, Some(&workspace), &CREATE, progress)?;
    lifecycle(place, &spec, &container, Some(&workspace), &["postStartCommand"], progress)?;
    Ok(Up { container, workspace: Some(workspace), ports: Vec::new() })
}

/// Features of a Compose-based dev container (Compose files `files`, which are the
/// `compose -f … -p project` arguments): builds `service`'s image (and on a rebuild the other
/// `services`' too), then the Features on top of it, and returns one more Compose file that
/// gives the service that image. None when there are no Features.
#[allow(clippy::too_many_arguments)]
fn compose_features(
    place: &Place,
    spec: &Value,
    text: &str,
    folder: &str,
    files: &[String],
    project: &str,
    services: &[String],
    rebuild: bool,
    progress: &dyn Fn(&str),
) -> Result<Option<String>, String> {
    if !spec.get("features").and_then(Value::as_object).is_some_and(|f| !f.is_empty()) {
        return Ok(None);
    }
    let service = &services[0];
    let mut a = files.to_vec();
    a.extend(["config".into(), "--format".into(), "json".into()]);
    let config: Value = serde_json::from_str(&place.docker(&a)?).map_err(|e| format!("docker compose config: {e}"))?;
    let svc = config.get("services").and_then(|s| s.get(service)).ok_or_else(|| format!("The Compose files have no service {service}"))?;
    // Compose names a built image after the project and the service.
    let image = svc.get("image").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| format!("{project}-{service}"));
    let missing = place.docker(&["image".into(), "inspect".into(), image.clone()]).is_err();
    if svc.get("build").is_some() && (rebuild || missing) || rebuild && services.len() > 1 {
        progress("Building the images (docker compose build)…");
        let mut a = files.to_vec();
        a.push("build".into());
        a.extend(if rebuild { services.to_vec() } else { vec![service.clone()] });
        place.docker(&a)?;
    }
    let tag = features::build(place, spec, text, folder, &image, &format!("{}-{service}", project_name(place.root)), rebuild, progress)?;
    let dir = place.scratch(&format!("litebrisk-compose-{project}"))?;
    let over = place.join(&dir, "features.yaml");
    place.write(&over, format!("services:\n  {service}:\n    image: {}\n", serde_json::to_string(&tag).unwrap_or_default()).as_bytes())?;
    Ok(Some(over))
}

/// The commands run once, when the container is made.
const CREATE: [&str; 3] = ["onCreateCommand", "updateContentCommand", "postCreateCommand"];

/// The lifecycle commands `keys` of devcontainer.json, in the workspace folder: a string runs
/// in a shell, an array as the program and its arguments.
fn lifecycle(place: &Place, spec: &Value, container: &str, workspace: Option<&str>, keys: &[&str], progress: &dyn Fn(&str)) -> Result<(), String> {
    for &key in keys {
        let Some(cmd) = spec.get(key) else { continue };
        let line = match cmd {
            Value::String(s) => s.clone(),
            Value::Array(a) => a.iter().filter_map(Value::as_str).map(quote).collect::<Vec<_>>().join(" "),
            _ => continue,
        };
        if line.trim().is_empty() {
            continue;
        }
        progress(&format!("Running {key}…"));
        let script = match workspace {
            Some(w) => format!("cd {} && {line}", quote(w)),
            None => line,
        };
        place.docker(&["exec".into(), container.to_string(), "sh".into(), "-c".into(), script]).map_err(|e| format!("{key} failed: {e}"))?;
    }
    Ok(())
}

fn fnv(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf29ce484222325u64, |h, &x| (h ^ x as u64).wrapping_mul(0x100000001b3))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where a project is uploaded on the engine's host, as the live tests' cleanup writes it.
    fn remote_dir(root: &Path) -> String {
        format!("~{}", ssh::default_remote_root("", root))
    }

    #[test]
    fn containers_of_renamed_projects_are_orphans() {
        let d = std::env::temp_dir().join(format!("litebrisk-orphans-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("kept")).unwrap();
        let listing = format!(
            "litebrisk-dev-kept-1\t{}\nlitebrisk-dev-old-2\t{}\nlitebrisk-dev-ours-3\t{}\nlitebrisk-dev-offline-4\t{}\nlitebrisk-dev-nolabel-5\t\n",
            d.join("kept").display(),
            d.join("old-name").display(),
            d.join("ours").display(),
            d.join("no-such-drive").join("proj").display(),
        );
        assert_eq!(orphaned_containers(&listing, "litebrisk-dev-ours-3"), ["litebrisk-dev-old-2"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn jsonc() {
        let v = parse_jsonc("{\n // name\n \"name\": \"app // not a comment\", /* x */\n \"forwardPorts\": [8000,],\n}\n").unwrap();
        assert_eq!(v["name"], "app // not a comment");
        assert_eq!(v["forwardPorts"][0], 8000);
        assert!(parse_jsonc("{ \"a\": 1, // trailing\n }").is_some());
    }

    #[test]
    fn same_folder_name_in_two_places_gets_two_names() {
        let (a, b) = (Path::new("/a/backend"), Path::new("/b/backend"));
        assert_ne!(unique_name(a), unique_name(b));
        assert!(unique_name(a).starts_with("backend-"));
        assert_eq!(unique_name(a), unique_name(Path::new("/a/backend/")));
        if cfg!(windows) {
            assert_eq!(unique_name(Path::new(r"C:\Work\Backend")), unique_name(Path::new("c:/work/backend")));
        }
    }

    #[test]
    fn services_of_a_compose_file() {
        let text = "version: '3'\nservices:\n  web:\n    build: .\n    ports:\n      - \"8000:8000\"\n  db:\n    image: postgres\n  # cache:\n\"x-anchors\":\n  foo: 1\nvolumes:\n  data:\n";
        assert_eq!(compose_services(text), ["web", "db"]);
    }

    #[test]
    fn marks_of_compose_files_and_dockerfiles() {
        let compose = "# app\nservices:\n  web:\n    build: .\n  db:\n    image: postgres\nvolumes:\n  data:\n";
        assert_eq!(
            docker_marks("compose.yaml", compose),
            [(1, DockerMark::Compose(None)), (2, DockerMark::Compose(Some("web".into()))), (4, DockerMark::Compose(Some("db".into())))]
        );
        assert_eq!(docker_marks("Dockerfile.dev", "# syntax=docker/dockerfile:1\nARG V=3\nFROM python:3.12\nFROM x\n"), [(2, DockerMark::Build)]);
        assert!(docker_marks("notes.yaml", compose).is_empty());
        assert!(
            is_compose_file("docker-compose.prod.yml") && is_dockerfile("app.Dockerfile") && !is_compose_file("compose.json") && !is_dockerfile("Dockerfiles")
        );
        let root = Path::new("C:/work/My App");
        let a = mark_args(root, Some("h"), "/home/u/litebrisk-projects/my-app", "docker/Dockerfile.dev", &DockerMark::Build);
        assert_eq!(
            a,
            ["build", "-t", "my-app-dev:latest", "-f", "/home/u/litebrisk-projects/my-app/docker/Dockerfile.dev", "/home/u/litebrisk-projects/my-app/docker"]
        );
        let a = mark_args(root, Some("h"), "/p", "compose.yaml", &DockerMark::Compose(Some("web".into())));
        assert_eq!(a, ["compose", "-f", "/p/compose.yaml", "-p", "my-app", "up", "-d", "web"]);
    }

    #[test]
    fn finds_targets() {
        let root = std::env::temp_dir().join(format!("litebrisk-devc-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".devcontainer")).unwrap();
        std::fs::write(root.join(".devcontainer/devcontainer.json"), "{ \"name\": \"Py\", \"image\": \"python:3.12\" }").unwrap();
        std::fs::write(root.join("compose.yaml"), "services:\n  api:\n    image: x\n").unwrap();
        let t = targets(&root);
        assert_eq!(
            t,
            [
                Target::Dev { file: ".devcontainer/devcontainer.json".into(), name: "Py".into() },
                Target::Compose { file: "compose.yaml".into(), service: "api".into() }
            ]
        );
        assert_eq!(t[0].label(), "Dev Container: Py");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Against an engine's host: `LITEBRISK_IDE_DOCKER_TEST_HOST=dev-server cargo test -p run -- --ignored dev_container_up`.
    /// Needs `python:3.12-slim` there, or the image in `LITEBRISK_IDE_DOCKER_TEST_IMAGE`. Brings up a
    /// dev container from an image with postCreateCommand and postStartCommand, checks the
    /// project is mounted, starts it again stopped, rebuilds it, then removes it.
    #[test]
    #[ignore]
    fn dev_container_up() {
        let Ok(via) = std::env::var("LITEBRISK_IDE_DOCKER_TEST_HOST") else { return };
        let image = std::env::var("LITEBRISK_IDE_DOCKER_TEST_IMAGE").unwrap_or("python:3.12-slim".into());
        let root = std::env::temp_dir().join(format!("litebrisk-devup-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".devcontainer")).unwrap();
        std::fs::write(root.join("app.py"), "print('hi')\n").unwrap();
        // A Feature next to devcontainer.json: its option reaches install.sh, its containerEnv the container.
        std::fs::create_dir_all(root.join(".devcontainer/hello")).unwrap();
        std::fs::write(
            root.join(".devcontainer/hello/devcontainer-feature.json"),
            r#"{"id": "hello", "options": {"greeting": {"type": "string", "default": "hello"}}, "containerEnv": {"HELLO_FEATURE": "on"}}"#,
        )
        .unwrap();
        std::fs::write(root.join(".devcontainer/hello/install.sh"), "#!/bin/sh\nset -e\necho \"$GREETING $_REMOTE_USER\" > /etc/hello-feature\n").unwrap();
        std::fs::write(root.join(".devcontainer/devcontainer.json"), "{\n // test\n \"image\": \"IMAGE\",\n \"runArgs\": [\"--label\", \"litebrisk.test=1\"],\n \"postCreateCommand\": \"touch /tmp/created\",\n \"postStartCommand\": [\"sh\", \"-c\", \"echo x >> /tmp/started\"],\n \"postAttachCommand\": \"echo a >> /tmp/attached\",\n \"forwardPorts\": [8765],\n \"features\": { \"./hello\": { \"greeting\": \"hiya\" } },\n}\n".replace("IMAGE", &image)).unwrap();
        let t = targets(&root).remove(0);
        let up = up(&root, &t, Some(&via), false, &|_| {}).unwrap();
        let host = ssh::container_host(&up.container, Some(&via));
        let ws = up.workspace.clone().unwrap();
        assert_eq!(ssh::run_script(&host, &format!("cat {ws}/app.py && ls /tmp/created && cat /tmp/started"), None).unwrap(), "print('hi')\n/tmp/created\nx\n");
        assert_eq!(up.ports, [8765]);
        assert_eq!(ssh::run_script(&host, "cat /etc/hello-feature && printf %s \"$HELLO_FEATURE\"", None).unwrap(), "hiya root\non");
        // forwardPorts: a server on the container's loopback, reached here through the tunnel.
        ssh::run_script(&host, "cd /tmp && (python3 -m http.server 8765 --bind 127.0.0.1 >/dev/null 2>&1 &) && sleep 1", None).unwrap();
        let mut tunnel = ssh::port_tunnel(&up.container, &via, &up.ports).unwrap().spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(3));
        let got = std::process::Command::new("curl").args(["-s", "-o", "NUL", "-w", "%{http_code}", "http://127.0.0.1:8765/"]).output().unwrap();
        let _ = tunnel.kill();
        let _ = tunnel.wait();
        assert_eq!(String::from_utf8_lossy(&got.stdout), "200");
        // Unchanged and running: the same container; only postAttachCommand runs again.
        assert_eq!(super::up(&root, &t, Some(&via), false, &|_| {}).unwrap(), up);
        assert_eq!(ssh::run_script(&host, "cat /tmp/started /tmp/attached", None).unwrap(), "x\na\na\n");
        // Stopped: started again, and postStartCommand runs again.
        ssh::run_script(&via, &format!("docker stop -t 1 {}", up.container), None).unwrap();
        assert_eq!(super::up(&root, &t, Some(&via), false, &|_| {}).unwrap(), up);
        assert_eq!(ssh::run_script(&host, "cat /tmp/started", None).unwrap(), "x\nx\n");
        // Rebuild: a new container, so /tmp starts empty and both commands run once.
        assert_eq!(super::up(&root, &t, Some(&via), true, &|_| {}).unwrap(), up);
        assert_eq!(ssh::run_script(&host, "ls /tmp/created && cat /tmp/started", None).unwrap(), "/tmp/created\nx\n");
        ssh::run_script(
            &via,
            &format!(
                "docker rm -f {c} && docker rmi {c}-features && rm -rf {d} /tmp/litebrisk-features-{n}",
                c = up.container,
                d = remote_dir(&root),
                n = root.file_name().unwrap().to_string_lossy()
            ),
            None,
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// As above, for a Compose service: `-- --ignored compose_service_up`.
    #[test]
    #[ignore]
    fn compose_service_up() {
        let Ok(via) = std::env::var("LITEBRISK_IDE_DOCKER_TEST_HOST") else { return };
        let root = std::env::temp_dir().join(format!("litebrisk-compose-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("compose.yaml"),
            "services:
  app:
    image: python:3.12-slim
    command: sleep 600
    labels:
      litebrisk.test: \"1\"
",
        )
        .unwrap();
        let t = targets(&root).remove(0);
        assert_eq!(t, Target::Compose { file: "compose.yaml".into(), service: "app".into() });
        let up = up(&root, &t, Some(&via), false, &|_| {}).unwrap();
        let host = ssh::container_host(&up.container, Some(&via));
        assert!(ssh::run_script(&host, "python3 -c 'print(6*7)'", None).unwrap().contains("42"));
        let dir = remote_dir(&root);
        ssh::run_script(&via, &format!("cd {dir} && docker compose -p {} down && cd && rm -rf {dir}", project_name(&root)), None).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Features of a Compose-based dev container whose service is built from a Dockerfile:
    /// installed in the order dependsOn and installsAfter ask for, and not built again on
    /// the next bring-up.
    #[test]
    #[ignore]
    fn compose_dev_features() {
        let Ok(via) = std::env::var("LITEBRISK_IDE_DOCKER_TEST_HOST") else { return };
        let image = std::env::var("LITEBRISK_IDE_DOCKER_TEST_IMAGE").unwrap_or("python:3.12-slim".into());
        let root = std::env::temp_dir().join(format!("litebrisk-cfeat-{}", std::process::id()));
        let dc = root.join(".devcontainer");
        std::fs::create_dir_all(&dc).unwrap();
        std::fs::write(dc.join("Dockerfile"), format!("FROM {image}\n")).unwrap();
        std::fs::write(dc.join("compose.yaml"), "services:\n  app:\n    build: .\n    command: sleep 600\n    labels:\n      litebrisk.test: \"1\"\n").unwrap();
        std::fs::write(
            dc.join("devcontainer.json"),
            r#"{
  "dockerComposeFile": "compose.yaml",
  "service": "app",
  "workspaceFolder": "/",
  "features": { "./a": {}, "./b": {} }
}"#,
        )
        .unwrap();
        let feature = |id: &str, more: &str| {
            std::fs::create_dir_all(dc.join(id)).unwrap();
            std::fs::write(dc.join(id).join("devcontainer-feature.json"), format!(r#"{{"id": "{id}"{more}}}"#)).unwrap();
            std::fs::write(dc.join(id).join("install.sh"), format!("#!/bin/sh\necho {id} >> /etc/features-order\n")).unwrap();
        };
        feature("a", r#", "installsAfter": ["./b"], "dependsOn": {"./c": {}}"#);
        feature("b", "");
        feature("c", "");
        let t = targets(&root).into_iter().find(|t| matches!(t, Target::Dev { .. })).unwrap();
        let first = up(&root, &t, Some(&via), false, &|m| eprintln!("{m}"));
        let order = first.as_ref().ok().map(|up| ssh::run_script(&ssh::container_host(&up.container, Some(&via)), "cat /etc/features-order", None));
        let built = std::cell::Cell::new(false);
        let again = up(&root, &t, Some(&via), false, &|m| built.set(built.get() || m.contains("Installing Features")));
        let d = remote_dir(&root);
        let p = project_name(&root);
        let _ = ssh::run_script(
            &via,
            &format!(
                "cd {d}/.devcontainer && docker compose -p {p}_devcontainer down; docker rmi litebrisk-dev-{p}-app-features {p}_devcontainer-app; rm -rf {d} /tmp/litebrisk-features-{p}-app /tmp/litebrisk-compose-{p}_devcontainer"
            ),
            None,
        );
        let _ = std::fs::remove_dir_all(&root);
        first.unwrap();
        assert_eq!(order.unwrap().unwrap(), "b\nc\na\n");
        assert!(!again.unwrap().container.is_empty());
        assert!(!built.get(), "the Features were built again");
    }

    /// A Feature from ghcr.io: `-- --ignored registry_feature_up` (downloads the git Feature
    /// and git's packages on the engine's host).
    #[test]
    #[ignore]
    fn registry_feature_up() {
        let Ok(via) = std::env::var("LITEBRISK_IDE_DOCKER_TEST_HOST") else { return };
        let image = std::env::var("LITEBRISK_IDE_DOCKER_TEST_IMAGE").unwrap_or("python:3.12-slim".into());
        let root = std::env::temp_dir().join(format!("litebrisk-feat-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".devcontainer")).unwrap();
        let json = r#"{
  "image": "IMAGE",
  "runArgs": ["--label", "litebrisk.test=1"],
  "features": { "ghcr.io/devcontainers/features/git:1": { "version": "os-provided" } }
}"#;
        std::fs::write(root.join(".devcontainer/devcontainer.json"), json.replace("IMAGE", &image)).unwrap();
        let t = targets(&root).remove(0);
        let res = up(&root, &t, Some(&via), false, &|m| eprintln!("{m}"));
        let n = root.file_name().unwrap().to_string_lossy().to_string();
        let c = format!("litebrisk-dev-{}", unique_name(&root));
        let got = res.as_ref().map(|up| ssh::run_script(&ssh::container_host(&up.container, Some(&via)), "git --version", None));
        let _ = ssh::run_script(&via, &format!("docker rm -f {c}; docker rmi {c}-features; rm -rf {} /tmp/litebrisk-features-{n}", remote_dir(&root)), None);
        let _ = std::fs::remove_dir_all(&root);
        let out = got.unwrap().unwrap();
        assert!(out.starts_with("git version"), "{out}");
    }
}
