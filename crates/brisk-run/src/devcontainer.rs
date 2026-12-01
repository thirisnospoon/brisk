//! Containers the project describes itself: `.devcontainer/devcontainer.json` and Compose
//! files. [`targets`] lists what can be brought up, [`up`] brings one up on a Docker engine
//! (this machine's, through the `docker` CLI, or another machine's over ssh, where the
//! project is uploaded first) and returns the container's name, for a Docker interpreter.

use crate::ssh::{self, quote};
use serde_json::Value;
use std::path::Path;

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
    let mut out = Vec::new();
    let mut inside = false;
    let mut indent: Option<usize> = None;
    for line in text.lines() {
        let t = line.trim_end();
        if t.trim_start().is_empty() || t.trim_start().starts_with('#') {
            continue;
        }
        let lead = t.len() - t.trim_start().len();
        if lead == 0 {
            inside = t.starts_with("services:");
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
                out.push(key.to_string());
            }
        }
    }
    out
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

/// A brought-up container: its name, and the project folder inside it when the project is
/// mounted there (a dev container's `workspaceFolder`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Up {
    pub container: String,
    pub workspace: Option<String>,
}

/// Where `docker` runs: this machine (the project folder as it is) or an engine's host over
/// ssh (an uploaded copy in `~/brisk-projects/<name>`).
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
    let dir = match via {
        Some(h) => {
            progress("Uploading the project…");
            let home = ssh::run_script(h, "printf %s \"$HOME\"", None)?;
            let dir = ssh::default_remote_root(&home, root);
            ssh::sync(h, root, &dir)?;
            dir
        }
        None => root.display().to_string(),
    };
    let place = Place { via, dir, root };
    match target {
        Target::Compose { file, service } => compose_up(&place, root, file, service, rebuild, progress).map(|container| Up { container, workspace: None }),
        Target::Dev { file, .. } => dev_up(&place, root, file, rebuild, progress),
    }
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

fn dev_up(place: &Place, root: &Path, file: &str, rebuild: bool, progress: &dyn Fn(&str)) -> Result<Up, String> {
    let text = std::fs::read_to_string(root.join(file)).map_err(|e| format!("Cannot read {file}: {e}"))?;
    let spec = parse_jsonc(&text).ok_or_else(|| format!("{file} is not valid JSON"))?;
    let folder = file.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    // Paths in devcontainer.json are relative to its folder.
    let rel = |p: &str| {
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
    };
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
        base.extend(["-p".into(), format!("{name}_devcontainer")]);
        let mut a = base.clone();
        a.extend(compose_up_args(rebuild));
        a.push(service.clone());
        if let Some(Value::Array(more)) = spec.get("runServices") {
            a.extend(more.iter().filter_map(Value::as_str).map(str::to_string));
        }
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
        return Ok(Up { container, workspace });
    }

    let container = format!("brisk-dev-{name}");
    let workspace = str_of("workspaceFolder")
        .unwrap_or_else(|| format!("/workspaces/{}", root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(name.clone())));
    // A changed devcontainer.json makes a new container; an unchanged one is started again.
    let stamp = format!("{:016x}", fnv(text.as_bytes()));
    let existing = place.docker(&[
        "ps".into(),
        "-a".into(),
        "--filter".into(),
        format!("name=^{container}$"),
        "--format".into(),
        "{{.State}} {{.Label \"brisk.devcontainer\"}}".into(),
    ])?;
    if let Some(line) = existing.lines().map(str::trim).find(|l| !l.is_empty()) {
        let (state, label) = line.split_once(' ').unwrap_or((line, ""));
        if label == stamp && !rebuild {
            if state != "running" {
                progress("Starting the dev container…");
                place.docker(&["start".into(), container.clone()])?;
                lifecycle(place, &spec, &container, Some(&workspace), &["postStartCommand"], progress)?;
            }
            return Ok(Up { container, workspace: Some(workspace) });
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
            let tag = format!("brisk-dev-{name}:latest");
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

    progress("Starting the dev container…");
    let mut a = vec![
        "run".to_string(),
        "-d".into(),
        "--name".into(),
        container.clone(),
        "--label".into(),
        format!("brisk.devcontainer={stamp}"),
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
    Ok(Up { container, workspace: Some(workspace) })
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

    #[test]
    fn jsonc() {
        let v = parse_jsonc("{\n // name\n \"name\": \"app // not a comment\", /* x */\n \"forwardPorts\": [8000,],\n}\n").unwrap();
        assert_eq!(v["name"], "app // not a comment");
        assert_eq!(v["forwardPorts"][0], 8000);
        assert!(parse_jsonc("{ \"a\": 1, // trailing\n }").is_some());
    }

    #[test]
    fn services_of_a_compose_file() {
        let text = "version: '3'\nservices:\n  web:\n    build: .\n    ports:\n      - \"8000:8000\"\n  db:\n    image: postgres\n  # cache:\n\"x-anchors\":\n  foo: 1\nvolumes:\n  data:\n";
        assert_eq!(compose_services(text), ["web", "db"]);
    }

    #[test]
    fn finds_targets() {
        let root = std::env::temp_dir().join(format!("brisk-devc-{}", std::process::id()));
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

    /// Against an engine's host: `BRISK_DOCKER_TEST_HOST=dev-server cargo test -p brisk-run -- --ignored dev_container_up`.
    /// Needs `python:3.12-slim` there, or the image in `BRISK_DOCKER_TEST_IMAGE`. Brings up a
    /// dev container from an image with postCreateCommand and postStartCommand, checks the
    /// project is mounted, starts it again stopped, rebuilds it, then removes it.
    #[test]
    #[ignore]
    fn dev_container_up() {
        let Ok(via) = std::env::var("BRISK_DOCKER_TEST_HOST") else { return };
        let image = std::env::var("BRISK_DOCKER_TEST_IMAGE").unwrap_or("python:3.12-slim".into());
        let root = std::env::temp_dir().join(format!("brisk-devup-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".devcontainer")).unwrap();
        std::fs::write(root.join("app.py"), "print('hi')\n").unwrap();
        std::fs::write(root.join(".devcontainer/devcontainer.json"), "{\n // test\n \"image\": \"IMAGE\",\n \"runArgs\": [\"--label\", \"brisk.test=1\"],\n \"postCreateCommand\": \"touch /tmp/created\",\n \"postStartCommand\": [\"sh\", \"-c\", \"echo x >> /tmp/started\"],\n}\n".replace("IMAGE", &image)).unwrap();
        let t = targets(&root).remove(0);
        let up = up(&root, &t, Some(&via), false, &|_| {}).unwrap();
        let host = ssh::container_host(&up.container, Some(&via));
        let ws = up.workspace.clone().unwrap();
        assert_eq!(ssh::run_script(&host, &format!("cat {ws}/app.py && ls /tmp/created && cat /tmp/started"), None).unwrap(), "print('hi')\n/tmp/created\nx\n");
        // Unchanged and running: the same container, nothing run again.
        assert_eq!(super::up(&root, &t, Some(&via), false, &|_| {}).unwrap(), up);
        assert_eq!(ssh::run_script(&host, "cat /tmp/started", None).unwrap(), "x\n");
        // Stopped: started again, and postStartCommand runs again.
        ssh::run_script(&via, &format!("docker stop -t 1 {}", up.container), None).unwrap();
        assert_eq!(super::up(&root, &t, Some(&via), false, &|_| {}).unwrap(), up);
        assert_eq!(ssh::run_script(&host, "cat /tmp/started", None).unwrap(), "x\nx\n");
        // Rebuild: a new container, so /tmp starts empty and both commands run once.
        assert_eq!(super::up(&root, &t, Some(&via), true, &|_| {}).unwrap(), up);
        assert_eq!(ssh::run_script(&host, "ls /tmp/created && cat /tmp/started", None).unwrap(), "/tmp/created\nx\n");
        ssh::run_script(&via, &format!("docker rm -f {} && rm -rf ~/brisk-projects/{}", up.container, root.file_name().unwrap().to_string_lossy()), None)
            .unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// As above, for a Compose service: `-- --ignored compose_service_up`.
    #[test]
    #[ignore]
    fn compose_service_up() {
        let Ok(via) = std::env::var("BRISK_DOCKER_TEST_HOST") else { return };
        let root = std::env::temp_dir().join(format!("brisk-compose-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("compose.yaml"),
            "services:
  app:
    image: python:3.12-slim
    command: sleep 600
    labels:
      brisk.test: \"1\"
",
        )
        .unwrap();
        let t = targets(&root).remove(0);
        assert_eq!(t, Target::Compose { file: "compose.yaml".into(), service: "app".into() });
        let up = up(&root, &t, Some(&via), false, &|_| {}).unwrap();
        let host = ssh::container_host(&up.container, Some(&via));
        assert!(ssh::run_script(&host, "python3 -c 'print(6*7)'", None).unwrap().contains("42"));
        let dir = format!("~/brisk-projects/{}", root.file_name().unwrap().to_string_lossy());
        ssh::run_script(&via, &format!("cd {dir} && docker compose -p {} down && cd && rm -rf {dir}", project_name(&root)), None).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }
}
