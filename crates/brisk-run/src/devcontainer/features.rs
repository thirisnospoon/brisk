//! Dev Container Features (`"features"` in devcontainer.json): each one is fetched (an OCI
//! artifact from a registry such as ghcr.io, or a folder next to devcontainer.json), then
//! installed on top of the container's image in a build of its own, one layer per Feature,
//! as the Dev Containers CLI does. Fetching and building happen where the engine is: on
//! this machine, or on the engine's host over ssh.

use super::{Place, Value};
use crate::ssh::{self, quote};

/// Builds `base` with the Features of `spec` (whose file is in the project folder `folder`)
/// and returns the new image's tag; `base` itself when there are none. An image already
/// built from the same `base` image and the same Features is used again unless `force`.
#[allow(clippy::too_many_arguments)]
pub(super) fn build(
    place: &Place,
    spec: &Value,
    text: &str,
    folder: &str,
    base: &str,
    name: &str,
    force: bool,
    progress: &dyn Fn(&str),
) -> Result<String, String> {
    let Some(Value::Object(all)) = spec.get("features") else { return Ok(base.to_string()) };
    if all.is_empty() {
        return Ok(base.to_string());
    }
    let tag = format!("brisk-dev-{name}-features:latest");
    let (base_id_, old_user) = place.image_id_user(base)?;
    let stamp = format!(
        "{:016x}",
        super::fnv(format!("{base_id_}\n{}\n{}", spec["features"], spec.get("overrideFeatureInstallOrder").unwrap_or(&Value::Null)).as_bytes())
    );
    if !force && place.image_label(&tag, "brisk.features").is_some_and(|l| l == stamp) {
        return Ok(tag);
    }

    // In the order the file lists them (a JSON object has none of its own).
    let mut wanted: Vec<(String, Value)> = all.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    wanted.sort_by_key(|(id, _)| text.find(&format!("\"{id}\"")).unwrap_or(usize::MAX));

    let dir = place.scratch(&format!("brisk-features-{name}"))?;
    let user = spec.get("remoteUser").or_else(|| spec.get("containerUser")).and_then(Value::as_str).unwrap_or("root");
    let home = if user == "root" { "/root".to_string() } else { format!("/home/{user}") };
    // Fetched in turn; a Feature's dependsOn adds the ones not asked for.
    let mut metas: Vec<Value> = Vec::new();
    let mut i = 0;
    while i < wanted.len() {
        let id = wanted[i].0.clone();
        progress(&format!("Fetching Feature {id}…"));
        let dest = place.join(&dir, &i.to_string());
        if id.starts_with("./") || id.starts_with("../") {
            place.copy_dir(&place.path(&super::relative(folder, &id)), &dest)?;
        } else {
            fetch(place, &id, &dir, &dest, None)?;
        }
        let meta = place.read(&place.join(&dest, "devcontainer-feature.json")).ok().and_then(|t| super::parse_jsonc(&t)).unwrap_or_default();
        if let Some(Value::Object(deps)) = meta.get("dependsOn") {
            for (d, opts) in deps {
                if !wanted.iter().any(|(w, _)| base_id(w) == base_id(d)) {
                    wanted.push((d.clone(), opts.clone()));
                }
            }
        }
        let env = options_env(&meta, &wanted[i].1, user, &home);
        place.write(&place.join(&dest, "devcontainer-features.env"), env.as_bytes())?;
        metas.push(meta);
        i += 1;
    }
    let ids: Vec<&str> = wanted.iter().map(|(id, _)| id.as_str()).collect();
    let order = install_order(&ids, &metas, spec.get("overrideFeatureInstallOrder"))?;

    let mut dockerfile = format!("FROM {base}\nUSER root\n");
    for i in order {
        let meta = &metas[i];
        dockerfile.push_str(&format!(
            "COPY {i} /tmp/brisk-features/{i}\nRUN cd /tmp/brisk-features/{i} && chmod +x install.sh && set -a && . ./devcontainer-features.env && set +a && ./install.sh\n"
        ));
        if let Some(Value::Object(env)) = meta.get("containerEnv") {
            for (k, v) in env {
                dockerfile.push_str(&format!("ENV {k}={}\n", serde_json::to_string(v.as_str().unwrap_or_default()).unwrap_or_default()));
            }
        }
    }
    if !old_user.is_empty() && old_user != "root" {
        dockerfile.push_str(&format!("USER {old_user}\n"));
    }
    dockerfile.push_str(&format!("LABEL brisk.features={stamp}\n"));
    place.write(&place.join(&dir, "Dockerfile"), dockerfile.as_bytes())?;
    progress("Installing Features (docker build)…");
    place.docker(&["build".into(), "-t".into(), tag.clone(), "-f".into(), place.join(&dir, "Dockerfile"), dir.clone()])?;
    Ok(tag)
}

/// The order to install Features `ids` (with their devcontainer-feature.json `metas`) in:
/// each after what its `dependsOn` and `installsAfter` name; otherwise the
/// overrideFeatureInstallOrder ones first, in that order, then the rest as listed.
fn install_order(ids: &[&str], metas: &[Value], over: Option<&Value>) -> Result<Vec<usize>, String> {
    let rank = |id: &str| match over {
        Some(Value::Array(o)) => o.iter().position(|o| o.as_str().is_some_and(|o| base_id(o) == base_id(id))).unwrap_or(usize::MAX),
        _ => usize::MAX,
    };
    let find = |d: &str| ids.iter().position(|i| base_id(i) == base_id(d));
    let after: Vec<Vec<usize>> = metas
        .iter()
        .enumerate()
        .map(|(me, m)| {
            let mut v: Vec<usize> = Vec::new();
            if let Some(Value::Object(d)) = m.get("dependsOn") {
                v.extend(d.keys().filter_map(|d| find(d)));
            }
            if let Some(Value::Array(a)) = m.get("installsAfter") {
                v.extend(a.iter().filter_map(Value::as_str).filter_map(find));
            }
            v.retain(|&x| x != me);
            v
        })
        .collect();
    let mut done = vec![false; ids.len()];
    let mut out = Vec::new();
    while out.len() < ids.len() {
        let next = (0..ids.len()).filter(|&i| !done[i] && after[i].iter().all(|&a| done[a])).min_by_key(|&i| (rank(ids[i]), i)).ok_or_else(|| {
            let left: Vec<&str> = (0..ids.len()).filter(|&i| !done[i]).map(|i| ids[i]).collect();
            format!("Features {} wait for each other (dependsOn / installsAfter)", left.join(", "))
        })?;
        done[next] = true;
        out.push(next);
    }
    Ok(out)
}

/// `ghcr.io/devcontainers/features/node:1` → `ghcr.io/devcontainers/features/node`.
fn base_id(id: &str) -> &str {
    let id = id.split('@').next().unwrap_or(id);
    match id.rfind(':') {
        Some(i) if !id[i..].contains('/') => &id[..i],
        _ => id,
    }
}

/// A Feature's registry, repository and tag (or `sha256:…` digest).
fn oci_ref(id: &str) -> Option<(&str, &str, &str)> {
    let (registry, rest) = id.split_once('/')?;
    if registry.starts_with('.') || !registry.contains('.') && !registry.contains(':') && registry != "localhost" {
        return None;
    }
    let (repo, tag) = match rest.split_once('@') {
        Some((r, d)) => (r, d),
        None => {
            let repo = base_id(rest);
            (repo, rest.get(repo.len() + 1..).filter(|t| !t.is_empty()).unwrap_or("latest"))
        }
    };
    Some((registry, repo, tag))
}

/// Downloads a Feature from its registry and unpacks it into `dest`. The registry's
/// challenge decides the login: a token from its token service, or the user and password
/// themselves; both use what `docker login` stored where the engine runs (anonymous when
/// there is nothing), as public Features need no login. `docker_config` is the folder of
/// Docker's config.json when not the usual one.
fn fetch(place: &Place, id: &str, dir: &str, dest: &str, docker_config: Option<&str>) -> Result<(), String> {
    let (registry, repo, tag) = oci_ref(id).ok_or_else(|| format!("Feature {id}: not a registry reference (registry/path:version)"))?;
    // A registry on this host speaks plain HTTP, as Docker allows.
    let scheme = if registry.starts_with("localhost") || registry.starts_with("127.0.0.1") { "http" } else { "https" };
    let creds = place.registry_login(registry, docker_config);
    let user = |c: &mut String| {
        if let Some(u) = &creds {
            c.push_str(&format!("user = {}\n", curl_str(u)));
        }
    };
    // curl reads the secrets from its config on stdin, so that they are on no command line.
    let mut config = String::new();
    let head = place.curl_with(&["-sS".into(), "-i".into(), format!("{scheme}://{registry}/v2/")], "").unwrap_or_default();
    match challenge(&head) {
        Some((kind, params)) if kind.eq_ignore_ascii_case("bearer") => {
            let realm = params.iter().find(|(k, _)| k == "realm").map(|(_, v)| v.clone()).unwrap_or(format!("{scheme}://{registry}/token"));
            let service = params.iter().find(|(k, _)| k == "service").map(|(_, v)| v.clone()).unwrap_or(registry.to_string());
            let mut c = String::new();
            user(&mut c);
            let url = format!("{realm}?scope=repository:{repo}:pull&service={service}");
            let token = place.curl_with(&["-fsSL".into(), url], &c).map_err(|e| format!("Feature {id}: the registry refused the login ({e})"))?;
            let token = serde_json::from_str::<Value>(&token)
                .ok()
                .and_then(|v| v.get("token").or_else(|| v.get("access_token")).and_then(Value::as_str).map(str::to_string))
                .ok_or_else(|| format!("Feature {id}: the registry sent no token"))?;
            config.push_str(&format!("header = {}\n", curl_str(&format!("Authorization: Bearer {token}"))));
        }
        Some((kind, _)) if kind.eq_ignore_ascii_case("basic") => user(&mut config),
        _ => {}
    }
    let manifest = place
        .curl_with(
            &[
                "-fsSL".into(),
                "-H".into(),
                "Accept: application/vnd.oci.image.manifest.v1+json".into(),
                format!("{scheme}://{registry}/v2/{repo}/manifests/{tag}"),
            ],
            &config,
        )
        .map_err(|e| {
            let login = if creds.is_none() { " (no docker login for this registry where the engine runs)" } else { "" };
            format!("Feature {id}: {e}{login}")
        })?;
    let manifest: Value = serde_json::from_str(&manifest).map_err(|_| format!("Feature {id}: the registry sent no manifest"))?;
    let digest = manifest
        .get("layers")
        .and_then(|l| l.get(0))
        .and_then(|l| l.get("digest"))
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Feature {id}: the manifest has no layer"))?;
    let tar = place.join(dir, &format!("{}.tar", digest.replace(':', "-")));
    place
        .curl_with(&["-fsSL".into(), "-o".into(), tar.clone(), format!("{scheme}://{registry}/v2/{repo}/blobs/{digest}")], &config)
        .map_err(|e| format!("Feature {id}: {e}"))?;
    place.untar(&tar, dest)
}

/// A string in curl's config syntax.
fn curl_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The scheme and parameters of the `WWW-Authenticate` header in an HTTP response `head`:
/// `Bearer realm="…",service="…"` → ("Bearer", [("realm", …), ("service", …)]).
fn challenge(head: &str) -> Option<(String, Vec<(String, String)>)> {
    let line = head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case("www-authenticate").then(|| v.trim().to_string())
    })?;
    let (kind, rest) = line.split_once(' ').unwrap_or((&line, ""));
    let mut params = Vec::new();
    let mut rest = rest.trim();
    while let Some((k, r)) = rest.split_once('=') {
        let k = k.trim().trim_start_matches(',').trim().to_string();
        let (v, r) = match r.strip_prefix('"') {
            Some(r) => r.split_once('"').unwrap_or((r, "")),
            None => r.split_once(',').unwrap_or((r, "")),
        };
        params.push((k, v.to_string()));
        rest = r.trim_start_matches(',').trim();
    }
    Some((kind.to_string(), params))
}

/// `user:password` from Docker's config.json (`auths` entries as `docker login` writes
/// them), or from its credential helper (`credHelpers`, `credsStore`).
fn login_from(config: &Value, registry: &str, helper: &dyn Fn(&str, &str) -> Option<String>) -> Option<String> {
    let host = |k: &str| k.trim_start_matches("https://").trim_start_matches("http://").split('/').next().unwrap_or("").to_string();
    if let Some(h) = config.get("credHelpers").and_then(|c| c.get(registry)).and_then(Value::as_str) {
        return helper(h, registry);
    }
    let stored = config.get("auths").and_then(Value::as_object).and_then(|a| a.iter().find(|(k, _)| host(k) == registry).map(|(_, v)| v));
    if let Some(auth) = stored.and_then(|v| v.get("auth")).and_then(Value::as_str).filter(|a| !a.is_empty()) {
        return base64(auth).and_then(|b| String::from_utf8(b).ok()).filter(|s| s.contains(':'));
    }
    let store = config.get("credsStore").and_then(Value::as_str)?;
    helper(store, registry)
}

/// The `user:password` a credential helper's `get` printed.
fn helper_login(out: &str) -> Option<String> {
    let v: Value = serde_json::from_str(out).ok()?;
    let user = v.get("Username").and_then(Value::as_str)?;
    let secret = v.get("Secret").and_then(Value::as_str).filter(|s| !s.is_empty())?;
    Some(format!("{user}:{secret}"))
}

fn base64(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    };
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.trim().bytes().filter(|&c| c != b'=') {
        acc = acc << 6 | val(c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// The Feature's options as `KEY="value"` lines for its install.sh: each option of its
/// devcontainer-feature.json with its default, overridden by what devcontainer.json sets
/// (an object of options, or a string for the `version` option), plus the user variables.
fn options_env(meta: &Value, set: &Value, user: &str, home: &str) -> String {
    let mut vals: Vec<(String, String)> = Vec::new();
    let mut put = |k: &str, v: String| {
        let key: String = k.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' }).collect();
        match vals.iter_mut().find(|(k, _)| *k == key) {
            Some(e) => e.1 = v,
            None => vals.push((key, v)),
        }
    };
    let text = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    };
    if let Some(Value::Object(opts)) = meta.get("options") {
        for (k, o) in opts {
            put(k, o.get("default").map(text).unwrap_or_default());
        }
    }
    match set {
        Value::Object(m) => m.iter().for_each(|(k, v)| put(k, text(v))),
        Value::String(s) => put("version", s.clone()),
        _ => {}
    }
    for (k, v) in [("_REMOTE_USER", user), ("_CONTAINER_USER", user), ("_REMOTE_USER_HOME", home), ("_CONTAINER_USER_HOME", home)] {
        put(k, v.to_string());
    }
    vals.iter().map(|(k, v)| format!("{k}={}\n", quote(v))).collect()
}

impl Place<'_> {
    /// An empty folder for a build, where the engine reads it.
    pub(super) fn scratch(&self, name: &str) -> Result<String, String> {
        match self.via {
            Some(via) => ssh::run_script(via, &format!("d=/tmp/{name} && rm -rf \"$d\" && mkdir -p \"$d\" && printf %s \"$d\""), None),
            None => {
                let d = std::env::temp_dir().join(name);
                let _ = std::fs::remove_dir_all(&d);
                std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
                Ok(d.display().to_string())
            }
        }
    }

    pub(super) fn join(&self, a: &str, b: &str) -> String {
        match self.via {
            Some(_) => format!("{}/{b}", a.trim_end_matches('/')),
            None => std::path::Path::new(a).join(b).display().to_string(),
        }
    }

    fn read(&self, path: &str) -> Result<String, String> {
        match self.via {
            Some(via) => ssh::run_script(via, &format!("cat {}", quote(path)), None),
            None => std::fs::read_to_string(path).map_err(|e| e.to_string()),
        }
    }

    pub(super) fn write(&self, path: &str, data: &[u8]) -> Result<(), String> {
        match self.via {
            Some(via) => ssh::run_script(via, &format!("cat > {}", quote(path)), Some(data)).map(|_| ()),
            None => std::fs::write(path, data).map_err(|e| e.to_string()),
        }
    }

    /// `curl -K - args…` with `config` (curl's config syntax) on its stdin: its output.
    fn curl_with(&self, args: &[String], config: &str) -> Result<String, String> {
        match self.via {
            Some(via) => {
                let line: Vec<String> = args.iter().map(|a| quote(a)).collect();
                ssh::run_script(via, &format!("curl -K - {}", line.join(" ")), Some(config.as_bytes()))
            }
            None => local("curl", &[&["-K".to_string(), "-".into()], args].concat(), config.as_bytes()),
        }
    }

    /// `user:password` for `registry` from what `docker login` stored where the engine runs
    /// (config.json in `docker_config`, else `$DOCKER_CONFIG` or `~/.docker`).
    fn registry_login(&self, registry: &str, docker_config: Option<&str>) -> Option<String> {
        let text = match (self.via, docker_config) {
            (Some(via), dir) => {
                let dir = dir.map(quote).unwrap_or("\"${DOCKER_CONFIG:-$HOME/.docker}\"".into());
                ssh::run_script(via, &format!("cat {dir}/config.json 2>/dev/null || true"), None).ok()?
            }
            (None, dir) => {
                let dir = dir
                    .map(std::path::PathBuf::from)
                    .or_else(|| std::env::var_os("DOCKER_CONFIG").map(Into::into))
                    .or_else(|| std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(|h| std::path::PathBuf::from(h).join(".docker")))?;
                std::fs::read_to_string(dir.join("config.json")).ok()?
            }
        };
        let config: Value = serde_json::from_str(&text).ok()?;
        let helper = |name: &str, registry: &str| -> Option<String> {
            let program = format!("docker-credential-{name}");
            let out = match self.via {
                Some(via) => ssh::run_script(via, &format!("{} get", quote(&program)), Some(registry.as_bytes())).ok()?,
                None => local(&program, &["get".into()], registry.as_bytes()).ok()?,
            };
            helper_login(&out)
        };
        login_from(&config, registry, &helper)
    }

    fn untar(&self, file: &str, dir: &str) -> Result<(), String> {
        match self.via {
            Some(via) => ssh::run_script(via, &format!("mkdir -p {d} && tar -xf {} -C {d}", quote(file), d = quote(dir)), None).map(|_| ()),
            None => {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                local("tar", &["-xf".into(), file.into(), "-C".into(), dir.into()], b"").map(|_| ())
            }
        }
    }

    fn copy_dir(&self, src: &str, dst: &str) -> Result<(), String> {
        match self.via {
            Some(via) => ssh::run_script(via, &format!("mkdir -p {d} && cp -R {}/. {d}", quote(src), d = quote(dst)), None).map(|_| ()),
            None => copy_tree(std::path::Path::new(src), std::path::Path::new(dst)).map_err(|e| format!("Cannot copy {src}: {e}")),
        }
    }

    /// An image's ID and its config (`{{json .Config}}`: the image's own, so keys it does
    /// not set are missing, and a Go template that names them fails).
    fn image_config(&self, image: &str) -> Result<(String, Value), String> {
        let out = self.docker(&["image".into(), "inspect".into(), "-f".into(), "{{.Id}} {{json .Config}}".into(), image.into()])?;
        let (id, config) = out.trim().split_once(' ').unwrap_or((out.trim(), "null"));
        Ok((id.to_string(), serde_json::from_str(config).unwrap_or_default()))
    }

    /// An image's ID and the user it runs as (empty: root); pulls the image first if the
    /// engine has not got it.
    fn image_id_user(&self, image: &str) -> Result<(String, String), String> {
        let (id, config) = match self.image_config(image) {
            Ok(c) => c,
            Err(_) => {
                self.docker(&["pull".into(), image.into()])?;
                self.image_config(image)?
            }
        };
        Ok((id, config.get("User").and_then(Value::as_str).unwrap_or_default().to_string()))
    }

    /// Label `key` of image `image`, if the engine has the image and the label.
    fn image_label(&self, image: &str, key: &str) -> Option<String> {
        let (_, config) = self.image_config(image).ok()?;
        config.get("Labels")?.get(key)?.as_str().map(str::to_string)
    }
}

/// A program of this machine (Windows has curl and tar) with `input` on its stdin: its
/// output, or its last error line.
fn local(program: &str, args: &[String], input: &[u8]) -> Result<String, String> {
    use std::io::Write;
    let mut c = std::process::Command::new(program);
    c.args(args).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    brisk_platform::process::no_window(&mut c);
    let mut child = c.spawn().map_err(|e| format!("Cannot start {program}: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input);
    }
    let out = child.wait_with_output().map_err(|e| format!("{program}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("failed").trim().to_string())
    }
}

fn copy_tree(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let to = dst.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_tree(&e.path(), &to)?;
        } else {
            std::fs::copy(e.path(), to)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references() {
        assert_eq!(oci_ref("ghcr.io/devcontainers/features/node:1"), Some(("ghcr.io", "devcontainers/features/node", "1")));
        assert_eq!(oci_ref("ghcr.io/devcontainers/features/git"), Some(("ghcr.io", "devcontainers/features/git", "latest")));
        assert_eq!(oci_ref("localhost:5000/f/x@sha256:ab"), Some(("localhost:5000", "f/x", "sha256:ab")));
        assert_eq!(oci_ref("./local"), None);
        assert_eq!(base_id("ghcr.io/a/b:1.2"), "ghcr.io/a/b");
    }

    /// A registry that wants a login: `-- --ignored private_registry_fetch`. A small
    /// registry in a Python container on the engine's host asks for a Bearer token, which its
    /// token service gives for the user and password of a `docker login` (in a config.json
    /// of the test's own).
    #[test]
    #[ignore]
    fn private_registry_fetch() {
        let Ok(via) = std::env::var("BRISK_DOCKER_TEST_HOST") else { return };
        let image = std::env::var("BRISK_DOCKER_TEST_IMAGE").unwrap_or("python:3.12-slim".into());
        const REGISTRY: &str = r##"
import base64, hashlib, http.server, io, json, tarfile
def feature():
    b = io.BytesIO()
    t = tarfile.open(fileobj=b, mode='w')
    for n, d in [('devcontainer-feature.json', b'{"id": "hello"}'), ('install.sh', b'#!/bin/sh\necho hi\n')]:
        i = tarfile.TarInfo(n); i.size = len(d); i.mode = 0o755
        t.addfile(i, io.BytesIO(d))
    t.close()
    return b.getvalue()
BLOB = feature()
DIGEST = 'sha256:' + hashlib.sha256(BLOB).hexdigest()
MANIFEST = json.dumps({'schemaVersion': 2, 'layers': [{'digest': DIGEST, 'size': len(BLOB)}]}).encode()
BASIC = 'Basic ' + base64.b64encode(b'brisk:s3cret').decode()
class H(http.server.BaseHTTPRequestHandler):
    def reply(s, code, body=b'', headers={}):
        s.send_response(code)
        for k, v in headers.items(): s.send_header(k, v)
        s.send_header('Content-Length', str(len(body))); s.end_headers(); s.wfile.write(body)
    def do_GET(s):
        auth = s.headers.get('Authorization', '')
        if s.path.startswith('/token'):
            return s.reply(200, b'{"token": "t0k"}') if auth == BASIC else s.reply(401)
        if auth != 'Bearer t0k':
            return s.reply(401, b'{}', {'WWW-Authenticate': 'Bearer realm="http://' + s.headers['Host'] + '/token",service="fake"'})
        if s.path == '/v2/f/hello/manifests/1': return s.reply(200, MANIFEST)
        if s.path == '/v2/f/hello/blobs/' + DIGEST: return s.reply(200, BLOB)
        s.reply(404)
http.server.HTTPServer(('', 5000), H).serve_forever()
"##;
        let id = std::process::id();
        let port = 15000 + id % 1000;
        let name = format!("brisk-test-registry-{id}");
        let dir = format!("/tmp/brisk-features-regtest-{id}");
        let setup = format!(
            "mkdir -p {dir}/docker && printf '%s' '{{\"auths\": {{\"localhost:{port}\": {{\"auth\": \"YnJpc2s6czNjcmV0\"}}}}}}' > {dir}/docker/config.json && docker run -d --rm --label brisk.test=1 --name {name} -p 127.0.0.1:{port}:5000 {image} python -c {} >/dev/null && sleep 2",
            quote(REGISTRY)
        );
        ssh::run_script(&via, &setup, None).unwrap();
        let root = std::path::Path::new(".");
        let place = Place { via: Some(&via), dir: dir.clone(), root };
        let feature = format!("localhost:{port}/f/hello:1");
        let anonymous = fetch(&place, &feature, &dir, &format!("{dir}/a"), Some(&format!("{dir}/none")));
        let logged_in = fetch(&place, &feature, &dir, &format!("{dir}/b"), Some(&format!("{dir}/docker")));
        let got = place.read(&format!("{dir}/b/install.sh"));
        let _ = ssh::run_script(&via, &format!("docker rm -f {name} >/dev/null; rm -rf {dir}"), None);
        assert!(anonymous.as_ref().is_err_and(|e| e.contains("refused the login")), "{anonymous:?}");
        logged_in.unwrap();
        assert!(got.unwrap().contains("echo hi"));
    }

    #[test]
    fn logins() {
        let head = "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nwww-authenticate: Bearer realm=\"https://ghcr.io/token\",service=\"ghcr.io\",scope=\"repository:user/image:pull\"\r\n\r\n{}";
        let (kind, params) = challenge(head).unwrap();
        assert_eq!(kind, "Bearer");
        assert_eq!(params[0], ("realm".to_string(), "https://ghcr.io/token".to_string()));
        assert_eq!(params[1], ("service".to_string(), "ghcr.io".to_string()));
        assert_eq!(challenge("WWW-Authenticate: Basic realm=\"Registry\"\r\n").unwrap().0, "Basic");
        assert!(challenge("HTTP/1.1 200 OK\r\n\r\n").is_none());

        assert_eq!(base64("dXNlcjpwQHNz").unwrap(), b"user:p@ss");
        assert_eq!(base64("YQ==").unwrap(), b"a");
        assert_eq!(curl_str(r#"a"b\c"#), r#""a\"b\\c""#);

        let none = |_: &str, _: &str| None;
        let config = serde_json::json!({"auths": {"https://reg.example.com/v1/": {"auth": "dXNlcjpwQHNz"}, "other.io": {}}, "credsStore": "desktop"});
        assert_eq!(login_from(&config, "reg.example.com", &none).as_deref(), Some("user:p@ss"));
        let helper = |name: &str, reg: &str| helper_login(&format!(r#"{{"ServerURL": "{reg}", "Username": "{name}", "Secret": "s3"}}"#));
        assert_eq!(login_from(&config, "other.io", &helper).as_deref(), Some("desktop:s3"));
        let config = serde_json::json!({"credHelpers": {"ghcr.io": "gh"}, "auths": {"ghcr.io": {"auth": "dXNlcjpwQHNz"}}});
        assert_eq!(login_from(&config, "ghcr.io", &helper).as_deref(), Some("gh:s3"));
        assert_eq!(login_from(&serde_json::json!({}), "ghcr.io", &helper), None);
        assert_eq!(helper_login(r#"{"Username": "u", "Secret": ""}"#), None);
    }

    #[test]
    fn order() {
        let m = |s: &str| serde_json::from_str::<Value>(s).unwrap();
        let ids = ["ghcr.io/x/python:1", "ghcr.io/x/common:2", "./local", "ghcr.io/x/node"];
        let metas = [
            m(r#"{"installsAfter": ["ghcr.io/x/common"]}"#),
            m("{}"),
            m(r#"{"dependsOn": {"ghcr.io/x/node:1": {}}}"#),
            m(r#"{"installsAfter": ["ghcr.io/x/absent"]}"#),
        ];
        assert_eq!(install_order(&ids, &metas, None).unwrap(), [1, 0, 3, 2]);
        let over = m(r#"["ghcr.io/x/node", "./local"]"#);
        assert_eq!(install_order(&ids, &metas, Some(&over)).unwrap(), [3, 2, 1, 0]);
        let cycle = [m(r#"{"installsAfter": ["b"]}"#), m(r#"{"installsAfter": ["a"]}"#)];
        assert!(install_order(&["a", "b"], &cycle, None).is_err());
    }

    #[test]
    fn options() {
        let meta: Value =
            serde_json::from_str(r#"{"options": {"version": {"default": "lts"}, "install-tools": {"default": true}, "x": {"type": "string"}}}"#).unwrap();
        let env = options_env(&meta, &serde_json::json!({"installTools": false, "install-tools": false}), "root", "/root");
        for line in ["VERSION=lts", "INSTALL_TOOLS=false", "X=''", "INSTALLTOOLS=false", "_CONTAINER_USER_HOME=/root"] {
            assert!(env.lines().any(|l| l == line), "{line} in {env}");
        }
        let env = options_env(&meta, &Value::String("20".into()), "vscode", "/home/vscode");
        assert!(env.lines().any(|l| l == "VERSION=20") && env.lines().any(|l| l == "_REMOTE_USER=vscode"), "{env}");
    }
}
