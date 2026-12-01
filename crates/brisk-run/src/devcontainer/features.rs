//! Dev Container Features (`"features"` in devcontainer.json): each one is fetched (an OCI
//! artifact from a registry such as ghcr.io, or a folder next to devcontainer.json), then
//! installed on top of the container's image in a build of its own, one layer per Feature,
//! as the Dev Containers CLI does. Fetching and building happen where the engine is: on
//! this machine, or on the engine's host over ssh.

use super::{Place, Value};
use crate::ssh::{self, quote};

/// Builds `base` with the Features of `spec` (whose file is in the project folder `folder`)
/// and returns the new image's tag; `base` itself when there are none.
pub(super) fn build(place: &Place, spec: &Value, text: &str, folder: &str, base: &str, name: &str, progress: &dyn Fn(&str)) -> Result<String, String> {
    let Some(Value::Object(all)) = spec.get("features") else { return Ok(base.to_string()) };
    if all.is_empty() {
        return Ok(base.to_string());
    }
    // In the order the file lists them (a JSON object has none of its own), unless
    // overrideFeatureInstallOrder says otherwise.
    let mut ids: Vec<&String> = all.keys().collect();
    ids.sort_by_key(|id| text.find(&format!("\"{id}\"")).unwrap_or(usize::MAX));
    if let Some(Value::Array(order)) = spec.get("overrideFeatureInstallOrder") {
        let rank = |id: &str| order.iter().position(|o| o.as_str().is_some_and(|o| base_id(o) == base_id(id))).unwrap_or(usize::MAX);
        ids.sort_by_key(|id| rank(id));
    }

    let dir = place.scratch(&format!("brisk-features-{name}"))?;
    let user = spec.get("remoteUser").or_else(|| spec.get("containerUser")).and_then(Value::as_str).unwrap_or("root");
    let home = if user == "root" { "/root".to_string() } else { format!("/home/{user}") };
    let old_user = place.image_user(base)?;
    let mut dockerfile = format!("FROM {base}\nUSER root\n");
    for (i, id) in ids.iter().enumerate() {
        progress(&format!("Fetching Feature {id}…"));
        let dest = place.join(&dir, &i.to_string());
        if id.starts_with("./") || id.starts_with("../") {
            place.copy_dir(&place.path(&super::relative(folder, id)), &dest)?;
        } else {
            fetch(place, id, &dir, &dest)?;
        }
        let meta = place.read(&place.join(&dest, "devcontainer-feature.json")).ok().and_then(|t| super::parse_jsonc(&t)).unwrap_or_default();
        let env = options_env(&meta, &all[*id], user, &home);
        place.write(&place.join(&dest, "devcontainer-features.env"), env.as_bytes())?;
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
    place.write(&place.join(&dir, "Dockerfile"), dockerfile.as_bytes())?;
    let tag = format!("brisk-dev-{name}-features:latest");
    progress("Installing Features (docker build)…");
    place.docker(&["build".into(), "-t".into(), tag.clone(), "-f".into(), place.join(&dir, "Dockerfile"), dir.clone()])?;
    Ok(tag)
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
    fn scratch(&self, name: &str) -> Result<String, String> {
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

    fn join(&self, a: &str, b: &str) -> String {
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

    fn write(&self, path: &str, data: &[u8]) -> Result<(), String> {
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

    /// The user an image runs as (empty: root); pulls the image first if the engine has not
    /// got it.
    fn image_user(&self, image: &str) -> Result<String, String> {
        let inspect = || self.docker(&["image".into(), "inspect".into(), "-f".into(), "{{.Config.User}}".into(), image.into()]);
        let out = match inspect() {
            Ok(o) => o,
            Err(_) => {
                self.docker(&["pull".into(), image.into()])?;
                inspect()?
            }
        };
        Ok(out.trim().to_string())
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
