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
            fetch(place, &id, &dir, &dest)?;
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

/// Downloads a Feature from its registry (anonymous pull, as public Features allow) and
/// unpacks it into `dest`.
fn fetch(place: &Place, id: &str, dir: &str, dest: &str) -> Result<(), String> {
    let (registry, repo, tag) = oci_ref(id).ok_or_else(|| format!("Feature {id}: not a registry reference (registry/path:version)"))?;
    let token = place
        .curl(&[format!("https://{registry}/token?scope=repository:{repo}:pull&service={registry}")])
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("token").or_else(|| v.get("access_token")).and_then(Value::as_str).map(str::to_string));
    let auth: Vec<String> = token.map(|t| vec!["-H".into(), format!("Authorization: Bearer {t}")]).unwrap_or_default();
    let mut a = auth.clone();
    a.extend(["-H".into(), "Accept: application/vnd.oci.image.manifest.v1+json".into(), format!("https://{registry}/v2/{repo}/manifests/{tag}")]);
    let manifest: Value =
        serde_json::from_str(&place.curl(&a).map_err(|e| format!("Feature {id}: {e}"))?).map_err(|_| format!("Feature {id}: the registry sent no manifest"))?;
    let digest = manifest
        .get("layers")
        .and_then(|l| l.get(0))
        .and_then(|l| l.get("digest"))
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Feature {id}: the manifest has no layer"))?;
    let tar = place.join(dir, &format!("{}.tar", digest.replace(':', "-")));
    let mut a = auth;
    a.extend(["-o".into(), tar.clone(), format!("https://{registry}/v2/{repo}/blobs/{digest}")]);
    place.curl(&a).map_err(|e| format!("Feature {id}: {e}"))?;
    place.untar(&tar, dest)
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

    /// `curl -fsSL args…`: its output.
    fn curl(&self, args: &[String]) -> Result<String, String> {
        match self.via {
            Some(via) => {
                let line: Vec<String> = args.iter().map(|a| quote(a)).collect();
                ssh::run_script(via, &format!("curl -fsSL {}", line.join(" ")), None)
            }
            None => local("curl", &[&["-fsSL".to_string()], args].concat()),
        }
    }

    fn untar(&self, file: &str, dir: &str) -> Result<(), String> {
        match self.via {
            Some(via) => ssh::run_script(via, &format!("mkdir -p {d} && tar -xf {} -C {d}", quote(file), d = quote(dir)), None).map(|_| ()),
            None => {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                local("tar", &["-xf".into(), file.into(), "-C".into(), dir.into()]).map(|_| ())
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

/// A program of this machine (Windows has curl and tar): its output, or its last error line.
fn local(program: &str, args: &[String]) -> Result<String, String> {
    let mut c = std::process::Command::new(program);
    c.args(args).stdin(std::process::Stdio::null());
    brisk_platform::process::no_window(&mut c);
    let out = c.output().map_err(|e| format!("Cannot start {program}: {e}"))?;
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
