//! SSH interpreters, like PyCharm's: a Python on another machine reached through the system
//! `ssh` (so `~/.ssh/config`, keys and the agent work as in a terminal; Litebrisk IDE never asks for
//! or stores a password). The project is uploaded to a folder on the host before each run
//! (only what changed), the run executes there, and paths in its output map back to the
//! project.

use crate::{Command, RunConfig, RunKind};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

/// The scheme of an SSH interpreter in `run.json`'s `interpreter`: `ssh://dev-server/usr/bin/python3`.
pub const SCHEME: &str = "ssh://";

/// Marks a run's command as remote, with `<remote root>\t<local root>`, so the console maps
/// paths in the output back to the project.
pub const MAP_ENV: &str = "LITEBRISK_IDE_REMOTE_MAP";
/// The host of a remote run's command (what to sync to before it starts).
pub const HOST_ENV: &str = "LITEBRISK_IDE_REMOTE_HOST";
/// What the console shows as a container run's command line in place of the `ssh` / `docker`
/// plumbing around it: `docker exec <container> <python> <args>`.
pub const SHOW_ENV: &str = "LITEBRISK_IDE_REMOTE_SHOW";
/// A remote test run's events file on the host and the host's Python: `<file>\t<python>`.
pub const TESTS_ENV: &str = "LITEBRISK_IDE_REMOTE_TESTS";
/// A container server's forward, `<port>\t<relay port>`: the `-L` target (the container's
/// address on its engine's host) is looked up when the run starts, see [`resolve_forward`].
pub const FORWARD_ENV: &str = "LITEBRISK_IDE_REMOTE_FORWARD";

/// Runs next to a server in a container: listens on the relay port on all of the container's
/// addresses and passes each connection to the server's port on the container's loopback,
/// where dev servers listen by default. Ends when the server does (its parent changes).
///
/// The forward reaches the relay at the container's own address (docker's port publishing
/// and ssh `-L` on the engine's host both connect to it there), so in a container with its
/// own network the relay cannot listen on loopback only; that network is the engine's
/// private bridge. A container on the host's network shares the host's interfaces, where
/// all addresses would put the server on the LAN: there (a bridge of the engine is among
/// the interfaces) it listens on loopback only, which is where the forward then connects.
pub(crate) const RELAY: &str = r#"import os,socket,sys,threading,time
p,r=int(sys.argv[1]),int(sys.argv[2])
pp=os.getppid()
h="0.0.0.0"
if any(os.path.exists("/sys/class/net/"+n) for n in ("docker0","podman0","cni-podman0")):
    h="127.0.0.1"
s=socket.socket()
s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1)
try:
    s.bind((h,r))
except OSError as e:
    sys.stderr.write("Litebrisk IDE cannot forward port %d: %s\n"%(p,e))
    sys.exit()
s.listen(64)
def pump(a,b):
    try:
        while True:
            d=a.recv(65536)
            if not d:
                break
            b.sendall(d)
    except OSError:
        pass
    try:
        b.shutdown(socket.SHUT_WR)
    except OSError:
        pass
def serve(c):
    try:
        u=socket.create_connection(("127.0.0.1",p))
    except OSError:
        c.close()
        return
    t=threading.Thread(target=pump,args=(c,u),daemon=True)
    t.start()
    pump(u,c)
    t.join()
    c.close()
    u.close()
def watch():
    while os.getppid()==pp:
        time.sleep(1)
    os._exit(0)
threading.Thread(target=watch,daemon=True).start()
while True:
    c,_=s.accept()
    threading.Thread(target=serve,args=(c,),daemon=True).start()
"#;

/// The relay's port in the container for a server's `port`: away from the usual dev ports.
pub(crate) fn relay_port(port: u16) -> u16 {
    if port < 45000 {
        port + 20000
    } else {
        port - 20000
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshInterpreter {
    /// What `ssh` takes: an alias from `~/.ssh/config` or `user@host`, optionally `:port`.
    pub host: String,
    /// Absolute path of the interpreter on the host.
    pub python: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
    /// The project's folder on the host.
    #[serde(rename = "remoteRoot")]
    pub remote_root: String,
}

impl SshInterpreter {
    pub fn uri(&self) -> String {
        match container_of(&self.host) {
            Some(_) => format!("{DOCKER_SCHEME}{}{}", &self.host[CONTAINER.len()..], self.python),
            None => format!("{SCHEME}{}{}", self.host, self.python),
        }
    }

    /// "Remote Python 3.12 (dev-server)", "Docker Python 3.12 (app on dev-server)".
    pub fn label(&self) -> String {
        let v: String = self.version.split('.').take(2).collect::<Vec<_>>().join(".");
        let v = if v.is_empty() { "Python".to_string() } else { format!("Python {v}") };
        match container_of(&self.host) {
            Some(_) => format!("Docker {v} ({})", place(&self.host)),
            None => format!("Remote {v} ({})", self.host),
        }
    }
}

/// The scheme of an interpreter in a running container: `docker://app@dev-server/usr/local/bin/python`
/// (an engine reached over SSH, as `docker -H ssh://dev-server`), or `docker://app/...` (this
/// machine's engine, through its `docker` CLI). It works like an SSH interpreter: the project
/// is uploaded into the container and runs there with `docker exec`.
pub const DOCKER_SCHEME: &str = "docker://";

/// What stands for the host of a container interpreter everywhere a host goes (syncing,
/// helpers, scripts): `docker:app@dev-server` or `docker:app`.
const CONTAINER: &str = "docker:";

/// An SSH or container interpreter's URI.
pub fn is_uri(s: &str) -> bool {
    s.starts_with(SCHEME) || s.starts_with(DOCKER_SCHEME)
}

/// The "host" of container `name` on the engine reached through `via` (an SSH host), or on
/// this machine's engine.
pub fn container_host(name: &str, via: Option<&str>) -> String {
    match via {
        Some(h) => format!("{CONTAINER}{name}@{h}"),
        None => format!("{CONTAINER}{name}"),
    }
}

/// A container's "host" as (container, SSH host of its engine); None for a plain SSH host.
pub fn container_of(host: &str) -> Option<(&str, Option<&str>)> {
    let rest = host.strip_prefix(CONTAINER)?;
    Some(match rest.split_once('@') {
        Some((name, via)) => (name, Some(via)),
        None => (rest, None),
    })
}

/// A host as people read it: "dev-server", "app on dev-server", "app".
pub fn place(host: &str) -> String {
    match container_of(host) {
        Some((name, Some(via))) => format!("{name} on {via}"),
        Some((name, None)) => name.to_string(),
        None => host.to_string(),
    }
}

/// `ssh://host/abs/python` or `docker://container[@host]/abs/python` → (host, python).
pub fn parse_uri(s: &str) -> Option<(String, String)> {
    let (rest, container) = match s.strip_prefix(SCHEME) {
        Some(r) => (r, false),
        None => (s.strip_prefix(DOCKER_SCHEME)?, true),
    };
    let slash = rest.find('/')?;
    let (host, python) = rest.split_at(slash);
    let host = if container { format!("{CONTAINER}{host}") } else { host.to_string() };
    check_host(&host).ok().map(|_| (host, python.to_string()))
}

/// The `docker` CLI for a container on this machine's engine: on PATH, else where Docker
/// Desktop puts it.
pub fn docker_exe() -> PathBuf {
    platform::process::docker_program()
}

/// The program and arguments that run a shell `script` at `host`: `ssh host script`, or for
/// a container `docker exec` (over ssh to its engine's host). `tty` asks for a terminal, as a
/// run's console wants; `ssh_opts` go to ssh before the host (forwards, `-q`).
///
/// `docker exec` leaves the process running when the client goes away with a terminal, so
/// Stop would not stop it: the host's shell records the process and ends it (its process
/// group, with SIGHUP as a hangup would) once `docker exec` returns. Without a terminal the
/// process sees its input close instead.
pub fn invocation(host: &str, script: &str, tty: bool, ssh_opts: &[String]) -> (PathBuf, Vec<String>) {
    let t = if tty { "-tt" } else { "-T" };
    match container_of(host) {
        None => {
            let mut a = vec![t.to_string()];
            a.extend(ssh_opts.iter().cloned());
            a.extend(connect_args(host));
            a.push(script.to_string());
            (ssh_exe(), a)
        }
        Some((name, Some(via))) => {
            let remote = if tty {
                let inner = format!("echo $$ > \"$LITEBRISK_IDE_PIDFILE\" && exec sh -c {}", quote(script));
                let end =
                    "p=$(cat \"$LITEBRISK_IDE_PIDFILE\" 2>/dev/null) && rm -f \"$LITEBRISK_IDE_PIDFILE\" && [ -d /proc/$p ] && { kill -HUP -$p 2>/dev/null || kill -HUP $p; }";
                format!(
                    "f=/tmp/litebrisk-exec-$$; trap : HUP; docker exec -it -e LITEBRISK_IDE_PIDFILE=$f {n} sh -c {}; rc=$?; docker exec -e LITEBRISK_IDE_PIDFILE=$f {n} sh -c {} >/dev/null 2>&1; exit $rc",
                    quote(&inner),
                    quote(end),
                    n = quote(name)
                )
            } else {
                format!("docker exec -i {} sh -c {}", quote(name), quote(script))
            };
            let mut a = vec![t.to_string()];
            a.extend(ssh_opts.iter().cloned());
            a.extend(connect_args(via));
            a.push(remote);
            (ssh_exe(), a)
        }
        Some((name, None)) => {
            let a = vec!["exec".to_string(), if tty { "-it" } else { "-i" }.into(), name.to_string(), "sh".into(), "-c".into(), script.to_string()];
            (docker_exe(), a)
        }
    }
}

/// The `ssh` program: on PATH, else Windows' built-in OpenSSH.
pub fn ssh_exe() -> PathBuf {
    platform::process::ssh_program()
}

/// Options for every connection: never prompt (no password or host key questions in a
/// hidden process), give up on a dead host quickly. `user@host:port` becomes `-p port`.
/// The host comes from the repository's `run.json`, so `--` ends the options before it: a
/// host such as `-oProxyCommand=...` is then only a bad host name.
pub fn connect_args(host: &str) -> Vec<String> {
    let mut a = vec!["-o".to_string(), "BatchMode=yes".into(), "-o".into(), "ConnectTimeout=15".into(), "-o".into(), "ServerAliveInterval=30".into()];
    match host.rsplit_once(':').filter(|(_, p)| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) {
        Some((h, port)) => {
            a.extend(["-p".to_string(), port.to_string(), "--".into(), h.to_string()]);
        }
        None => a.extend(["--".to_string(), host.to_string()]),
    }
    a
}

/// A single-quoted shell word.
pub fn quote(s: &str) -> String {
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-=:,+@%".contains(&b)) {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// A host that ssh would read as an option is refused outright (see [`connect_args`]).
pub fn check_host(host: &str) -> Result<(), String> {
    if let Some((name, via)) = container_of(host) {
        // Docker's names: [a-zA-Z0-9][a-zA-Z0-9_.-]*, so never an option of docker or ssh.
        let ok = name.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b));
        if !ok {
            return Err(format!("invalid container name: {name:?}"));
        }
        return via.map_or(Ok(()), check_host);
    }
    if host.trim().is_empty() || host.starts_with('-') {
        return Err(format!("invalid SSH host: {host:?}"));
    }
    Ok(())
}

/// A process that runs `script` at `host` (see [`invocation`]), without a terminal.
fn script_command(host: &str, script: &str) -> std::process::Command {
    let (program, args) = invocation(host, script, false, &[]);
    let mut c = std::process::Command::new(program);
    c.args(args);
    platform::process::no_window(&mut c);
    c
}

/// Runs a shell script on the host; its stdout, or the error ssh or the script printed.
pub fn run_script(host: &str, script: &str, input: Option<&[u8]>) -> Result<String, String> {
    check_host(host)?;
    let mut c = script_command(host, script);
    c.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| format!("Cannot start ssh: {e}"))?;
    if let (Some(data), Some(stdin)) = (input, child.stdin.take()) {
        platform::process::feed_stdin(stdin, data.to_vec());
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
        Err(if line.is_empty() { format!("ssh {host} failed ({})", out.status) } else { line })
    }
}

/// Runs a shell script on the host; its stdout as bytes (an archive), or the error.
pub fn run_script_bytes(host: &str, script: &str) -> Result<Vec<u8>, String> {
    check_host(host)?;
    let mut c = script_command(host, script);
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let out = c.output().map_err(|e| format!("Cannot start ssh: {e}"))?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let line = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
    Err(if line.is_empty() { format!("ssh {host} failed ({})", out.status) } else { line })
}

/// Host aliases from `~/.ssh/config` (no wildcards), for the host list.
pub fn config_hosts() -> Vec<String> {
    let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) else { return Vec::new() };
    let Ok(text) = std::fs::read_to_string(PathBuf::from(home).join(".ssh").join("config")) else { return Vec::new() };
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        let Some(rest) = t.strip_prefix("Host ").or_else(|| t.strip_prefix("host ")).or_else(|| t.strip_prefix("Host\t")) else { continue };
        if let Some(first) = rest.split_whitespace().next().filter(|h| !h.contains(['*', '?', '!'])) {
            if !out.iter().any(|h| h == first) {
                out.push(first.to_string());
            }
        }
    }
    out
}

/// What [`probe`] found on a host: its home folder and the Pythons with their versions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostInfo {
    pub home: String,
    pub pythons: Vec<(String, String)>,
}

const PROBE: &str = r#"echo "HOME $HOME"
for p in python3 python python3.14 python3.13 python3.12 python3.11 python3.10 python3.9 \
    "$HOME"/.venv/bin/python "$HOME"/venv/bin/python "$HOME"/*/.venv/bin/python "$HOME"/*/venv/bin/python \
    "$HOME"/.pyenv/shims/python "$HOME"/miniconda3/bin/python "$HOME"/anaconda3/bin/python /opt/conda/bin/python; do
  f=$(command -v "$p" 2>/dev/null) || continue
  case "$f" in /*) ;; *) continue ;; esac
  v=$("$f" -c 'import sys; print(".".join(map(str, sys.version_info[:3])))' 2>/dev/null) || continue
  echo "PY $f $v"
done"#;

/// Connects and lists the host's Pythons (`which` ones and common venv / conda places).
pub fn probe(host: &str) -> Result<HostInfo, String> {
    let out = run_script(host, PROBE, None)?;
    Ok(parse_probe(&out))
}

fn parse_probe(out: &str) -> HostInfo {
    let mut info = HostInfo::default();
    for line in out.lines() {
        if let Some(h) = line.strip_prefix("HOME ") {
            info.home = h.trim().to_string();
        } else if let Some(rest) = line.strip_prefix("PY ") {
            if let Some((path, v)) = rest.rsplit_once(' ') {
                if !info.pythons.iter().any(|(p, _)| p == path) {
                    info.pythons.push((path.to_string(), v.to_string()));
                }
            }
        }
    }
    info
}

/// The default project folder on the host: `<home>/litebrisk-projects/<project name>-<hash>`,
/// the hash of the whole local path, so that `C:\a\backend` and `C:\b\backend` do not upload
/// over each other, and the same project always finds its copy. (An interpreter keeps the
/// folder it was set up with.)
pub fn default_remote_root(home: &str, root: &Path) -> String {
    let name: String = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "project".into());
    let name: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
    format!("{}/litebrisk-projects/{name}-{:06x}", home.trim_end_matches('/'), crate::devcontainer::path_hash(root))
}

// --- Upload ---------------------------------------------------------------------------------

/// What one sync did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncStats {
    pub uploaded: usize,
    pub deleted: usize,
    pub bytes: u64,
}

/// Files over this size are not uploaded (datasets, models): the run reports them missing.
const MAX_FILE: u64 = 50 << 20;

#[derive(Serialize, Deserialize, Default)]
struct Manifest {
    /// Written to `<remote root>/.litebrisk-ide-sync` by the last sync; when the host's copy differs
    /// (the folder was deleted or another machine synced), everything is uploaded again.
    id: String,
    files: HashMap<String, (u64, u64)>,
}

fn manifest_path(host: &str, root: &Path, remote_root: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (host, root, remote_root).hash(&mut h);
    std::env::temp_dir().join("litebrisk-ssh-sync").join(format!("{:016x}.json", h.finish()))
}

/// Uploads the project's files (`.gitignore`d ones, `.git`, venvs and caches excluded) to
/// `remote_root`: only files changed since the last sync, and removes files deleted locally.
pub fn sync(host: &str, root: &Path, remote_root: &str) -> Result<SyncStats, String> {
    let list = project::FileList::scan(root);
    let mut now: HashMap<String, (u64, u64)> = HashMap::new();
    for rel in list.files {
        let Ok(m) = std::fs::metadata(root.join(&rel)) else { continue };
        if m.len() > MAX_FILE {
            continue;
        }
        let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(0);
        now.insert(rel, (m.len(), mtime));
    }
    let mpath = manifest_path(host, root, remote_root);
    let old: Manifest = std::fs::read(&mpath).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let rr = quote(remote_root);
    let remote_id = run_script(host, &format!("cat {rr}/.litebrisk-ide-sync 2>/dev/null; true"), None)?.trim().to_string();
    let fresh = old.id.is_empty() || remote_id != old.id;
    let mut changed: Vec<&String> = now.iter().filter(|(k, v)| fresh || old.files.get(*k) != Some(v)).map(|(k, _)| k).collect();
    changed.sort();
    let deleted: Vec<&String> = if fresh { Vec::new() } else { old.files.keys().filter(|k| !now.contains_key(*k)).collect() };
    let id = format!("{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    let mut stats = SyncStats { uploaded: changed.len(), deleted: deleted.len(), bytes: 0 };
    let mut tar = Vec::new();
    for rel in &changed {
        let data = std::fs::read(root.join(rel.as_str())).map_err(|e| format!("{rel}: {e}"))?;
        stats.bytes += data.len() as u64;
        tar_entry(&mut tar, rel, &data, now[*rel].1 / 1000)?;
    }
    tar.extend(std::iter::repeat_n(0u8, 1024));
    let mut script = format!("set -e\nmkdir -p {rr}\ncd {rr}\n");
    for d in &deleted {
        script.push_str(&format!("rm -f -- {}\n", quote(d)));
    }
    script.push_str(&format!("tar -xmf - 2>/dev/null || tar -xf -\necho {id} > .litebrisk-ide-sync\n"));
    run_script(host, &script, Some(&tar))?;
    let m = Manifest { id, files: now };
    if let Some(dir) = mpath.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&mpath, serde_json::to_vec(&m).unwrap_or_default());
    Ok(stats)
}

/// One ustar entry; long paths use the 155-byte prefix field.
pub(crate) fn tar_entry(out: &mut Vec<u8>, path: &str, data: &[u8], mtime: u64) -> Result<(), String> {
    let mut h = [0u8; 512];
    let bytes = path.as_bytes();
    let (prefix, name) = if bytes.len() <= 100 {
        (&b""[..], bytes)
    } else {
        // On bytes: a multi-byte name may straddle byte 156, and `/` is never part of one.
        let split = bytes[..bytes.len().min(156)]
            .iter()
            .rposition(|&b| b == b'/')
            .filter(|&i| path.len() - i - 1 <= 100)
            .ok_or_else(|| format!("path too long to upload: {path}"))?;
        (&bytes[..split], &bytes[split + 1..])
    };
    h[..name.len()].copy_from_slice(name);
    let octal = |field: &mut [u8], v: u64| {
        let s = format!("{:0width$o}\0", v, width = field.len() - 1);
        field.copy_from_slice(s.as_bytes());
    };
    octal(&mut h[100..108], 0o644);
    octal(&mut h[108..116], 0);
    octal(&mut h[116..124], 0);
    octal(&mut h[124..136], data.len() as u64);
    octal(&mut h[136..148], mtime);
    h[156] = b'0';
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    h[345..345 + prefix.len()].copy_from_slice(prefix);
    h[148..156].copy_from_slice(b"        ");
    let sum: u32 = h.iter().map(|&b| b as u32).sum();
    let s = format!("{sum:06o}\0 ");
    h[148..156].copy_from_slice(s.as_bytes());
    out.extend_from_slice(&h);
    out.extend_from_slice(data);
    let pad = (512 - data.len() % 512) % 512;
    out.extend(std::iter::repeat_n(0u8, pad));
    Ok(())
}

// --- Running --------------------------------------------------------------------------------

/// A local path inside the project as the host's path; anything else unchanged.
pub fn to_remote(root: &Path, remote_root: &str, s: &str) -> String {
    let local = root.display().to_string();
    let rr = remote_root.trim_end_matches('/');
    let starts = s.len() >= local.len() && s.is_char_boundary(local.len()) && s[..local.len()].eq_ignore_ascii_case(&local);
    if !starts {
        return s.to_string();
    }
    let rest = &s[local.len()..];
    if !rest.is_empty() && !rest.starts_with(['\\', '/']) {
        return s.to_string();
    }
    format!("{rr}{}", rest.replace('\\', "/"))
}

/// A path the host printed (`/home/dev/litebrisk-projects/app/x.py`) as the project's file.
pub fn to_local(cmd_env: &HashMap<String, String>, path: &str) -> Option<PathBuf> {
    let (rr, local) = cmd_env.get(MAP_ENV)?.split_once('\t')?;
    remote_to_local(Path::new(local), rr, path)
}

/// A host path inside `remote_root` as the file under the local `root`.
pub fn remote_to_local(root: &Path, remote_root: &str, path: &str) -> Option<PathBuf> {
    let rest = path.strip_prefix(remote_root.trim_end_matches('/'))?;
    if !rest.is_empty() && !rest.starts_with('/') {
        return None;
    }
    let rel = rest.trim_start_matches('/');
    Some(if rel.is_empty() { root.to_path_buf() } else { root.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR)) })
}

/// The port a web server configuration listens on, for forwarding it to this machine.
pub fn server_port(kind: RunKind, args: &[String]) -> Option<u16> {
    let after = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).and_then(|p| p.parse().ok());
    let eq = |flag: &str| args.iter().find_map(|a| a.strip_prefix(flag)).and_then(|p| p.parse().ok());
    match kind {
        RunKind::FastApi => after("--port").or_else(|| eq("--port=")).or(Some(8000)),
        RunKind::Flask => after("--port").or_else(|| after("-p")).or_else(|| eq("--port=")).or(Some(5000)),
        RunKind::Django => {
            let i = args.iter().position(|a| a == "runserver")?;
            let addr = args[i + 1..].iter().find(|a| !a.starts_with('-'));
            addr.and_then(|a| a.rsplit(':').next()).and_then(|p| p.parse().ok()).or(Some(8000))
        }
        _ => None,
    }
}

/// Turns a local run command into one that runs on the host: `ssh -tt host 'cd … && exec env
/// … python …'`. Paths inside the project become the host's; the configuration's variables
/// go along (not the local PATH or venv); a web server's port is forwarded to localhost.
/// Stopping the local `ssh` hangs up the remote process.
pub fn wrap(root: &Path, remote: &SshInterpreter, cfg: &RunConfig, cmd: &Command) -> Command {
    let map = |s: &str| to_remote(root, &remote.remote_root, s);
    let cwd = map(&cmd.cwd.display().to_string());
    // Tests report to a file on the host (Litebrisk IDE's runner is uploaded next to debugpy), which
    // a second connection follows into the test tree (see [`follow_events`]).
    let mut cmd = cmd.clone();
    let events = cfg.kind.is_tests().then(|| {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        crate::pytest::swap_runner(&mut cmd, cfg.kind);
        let plugins = match cmd.env.get("PYTEST_PLUGINS") {
            Some(p) if !p.is_empty() => format!("{p},{}", crate::pytest::PLUGIN_MODULE),
            _ => crate::pytest::PLUGIN_MODULE.to_string(),
        };
        cmd.env.insert("PYTEST_PLUGINS".into(), plugins);
        let file = format!("/tmp/litebrisk-test-events-{}-{}.jsonl", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        cmd.env.insert("LITEBRISK_IDE_TEST_EVENTS".into(), file.clone());
        file
    });
    let env = remote_env(root, remote, &cmd.env);
    let args: Vec<String> = cmd.args.iter().map(|a| map(a)).collect();
    let port = server_port(cfg.kind, &args);
    // A server in a container listens on the container's loopback, which the engine's host
    // cannot reach: a relay inside opens it on the container's address, and ssh forwards to
    // that (the address is filled in at start). Not for this machine's engine yet.
    let relay = port.filter(|_| matches!(container_of(&remote.host), Some((_, Some(_))))).map(|p| (p, relay_port(p)));
    let mut script = format!("cd {} && ", quote(&cwd));
    if let Some((p, r)) = relay {
        script.push_str(&format!("{{ {} -c {} {p} {r} </dev/null >/dev/null & }} && ", quote(&remote.python), quote(RELAY)));
    }
    script.push_str(&format!("{}exec env", path_export(remote)));
    for (k, v) in &env {
        // The runner's folder is in the home folder, which only the host's shell knows.
        if k == "PYTHONPATH" && events.is_some() {
            script.push_str(&format!(" \"PYTHONPATH=$HOME/.litebrisk-ide/helpers/{}:\"{}", runner_name(), quote(v)));
            continue;
        }
        script.push_str(&format!(" {}", quote(&format!("{k}={v}"))));
    }
    script.push(' ');
    script.push_str(&quote(&remote.python));
    for a in &args {
        script.push(' ');
        script.push_str(&quote(a));
    }
    let mut opts = vec!["-q".to_string()];
    let forward = match (relay, container_of(&remote.host)) {
        (Some((p, r)), _) => Some(format!("{p}:127.0.0.1:{r}")),
        (None, None) => port.map(|p| format!("{p}:127.0.0.1:{p}")),
        (None, Some(_)) => None,
    };
    if let Some(f) = forward {
        opts.extend(["-o".into(), "ExitOnForwardFailure=no".into(), "-L".into(), f]);
    }
    let (program, ssh_args) = invocation(&remote.host, &script, true, &opts);
    let mut local_env = HashMap::new();
    local_env.insert(HOST_ENV.to_string(), remote.host.clone());
    local_env.insert(MAP_ENV.to_string(), format!("{}\t{}", remote.remote_root.trim_end_matches('/'), root.display()));
    if let Some((name, _)) = container_of(&remote.host) {
        let shown: Vec<String> = std::iter::once(remote.python.as_str()).chain(args.iter().map(String::as_str)).map(quote).collect();
        local_env.insert(SHOW_ENV.to_string(), format!("docker exec {name} {}", shown.join(" ")));
    }
    if let Some((p, r)) = relay {
        local_env.insert(FORWARD_ENV.to_string(), format!("{p}\t{r}"));
    }
    if let Some(f) = events {
        local_env.insert(TESTS_ENV.to_string(), format!("{f}\t{}", remote.python));
    }
    Command { program, args: ssh_args, cwd: cmd.cwd.clone(), env: local_env }
}

/// The test runner's folder name in `~/.litebrisk-ide/helpers`: changes with its sources.
fn runner_name() -> String {
    let mut h: u32 = 0x811c9dc5;
    for (_, src) in crate::pytest::runner_files() {
        for b in src.bytes() {
            h = (h ^ b as u32).wrapping_mul(0x01000193);
        }
    }
    format!("test-runner-{h:08x}")
}

/// Uploads Litebrisk IDE's test runner to the host once, for a remote test run's command.
pub fn ensure_test_runner(host: &str) -> Result<String, String> {
    let files: Vec<(String, Vec<u8>)> = crate::pytest::runner_files().into_iter().map(|(n, s)| (n, s.as_bytes().to_vec())).collect();
    upload_helper(host, &runner_name(), files)
}

/// The events file of a remote test run and the host's Python: `(file, python)`.
pub fn test_events(cmd: &Command) -> Option<(String, String)> {
    let (f, py) = cmd.env.get(TESTS_ENV)?.split_once('\t')?;
    Some((f.to_string(), py.to_string()))
}

/// Follows the events file on the host, line by line, until the run reports `done` (or the
/// connection ends), then removes it.
const FOLLOW: &str = r#"import json, os, sys, time
p, pos, buf = sys.argv[1], 0, b""
while os.getppid() != 1:
    try:
        with open(p, "rb") as f:
            f.seek(pos)
            data = f.read()
    except OSError:
        data = b""
    pos += len(data)
    buf += data
    *lines, buf = buf.split(b"\n")
    done = False
    for l in lines:
        sys.stdout.buffer.write(l + b"\n")
        try:
            done = done or json.loads(l).get("event") == "done"
        except ValueError:
            pass
    sys.stdout.flush()
    if done:
        break
    time.sleep(0.1)
try:
    os.remove(p)
except OSError:
    pass
"#;

/// A connection copying a remote test run's events into a local file; dropping it hangs up.
pub struct EventsFollower {
    child: std::process::Child,
    copier: Option<std::thread::JoinHandle<()>>,
}

impl EventsFollower {
    /// Waits up to `timeout` for the run's last events (the follower ends after `done`).
    pub fn finish(&mut self, timeout: std::time::Duration) {
        let start = std::time::Instant::now();
        while start.elapsed() < timeout {
            if !matches!(self.child.try_wait(), Ok(None)) {
                // Its output is all in the pipe: the copier ends at its end.
                if let Some(c) = self.copier.take() {
                    let _ = c.join();
                }
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

impl Drop for EventsFollower {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Starts copying a remote test run's events (see [`wrap`]) into `local`, the file the test
/// tree reads; paths of the host's project folder become the project's.
pub fn follow_events(cmd: &Command, local: &Path) -> Option<std::io::Result<EventsFollower>> {
    let (file, python) = test_events(cmd)?;
    let (host, root, rr) = sync_target(cmd)?;
    let script = format!("exec {} -u -c {} {}", quote(&python), quote(FOLLOW), quote(&file));
    let mut c = script_command(&host, &script);
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = match c.spawn() {
        Ok(c) => c,
        Err(e) => return Some(Err(e)),
    };
    let out = child.stdout.take();
    let local = local.to_path_buf();
    let copier = std::thread::spawn(move || {
        use std::io::BufRead;
        let (Some(out), Ok(mut f)) = (out, std::fs::OpenOptions::new().append(true).open(&local)) else { return };
        for line in std::io::BufReader::new(out).lines() {
            let Ok(line) = line else { break };
            let _ = writeln!(f, "{}", local_event(&line, &root, &rr));
        }
    });
    Some(Ok(EventsFollower { child, copier: Some(copier) }))
}

/// An event line with the host's project paths (`rootdir`, a test's `file`) made local.
fn local_event(line: &str, root: &Path, rr: &str) -> String {
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(line) else { return line.to_string() };
    fn walk(v: &mut serde_json::Value, f: &dyn Fn(&str) -> Option<String>) {
        match v {
            serde_json::Value::Object(m) => {
                for (k, x) in m.iter_mut() {
                    match x {
                        serde_json::Value::String(s) if k == "rootdir" || k == "file" => {
                            if let Some(l) = f(s) {
                                *s = l;
                            }
                        }
                        _ => walk(x, f),
                    }
                }
            }
            serde_json::Value::Array(a) => a.iter_mut().for_each(|x| walk(x, f)),
            _ => {}
        }
    }
    walk(&mut v, &|s| remote_to_local(root, rr, s).map(|p| p.display().to_string()));
    v.to_string()
}

/// The `bin` folder of a venv or conda interpreter on the host (its tools go on `PATH`).
fn env_bin(remote: &SshInterpreter) -> Option<&str> {
    let bin = remote.python.rsplit_once('/').map(|(d, _)| d).filter(|d| d.ends_with("/bin"))?;
    (remote.python.contains("venv") || remote.python.contains("conda")).then_some(bin)
}

/// `export PATH=<venv bin>:"$PATH" && ` for a venv or conda interpreter, else nothing.
fn path_export(remote: &SshInterpreter) -> String {
    env_bin(remote).map(|bin| format!("export PATH={}:\"$PATH\" && ", quote(bin))).unwrap_or_default()
}

/// A run's environment on the host: the configuration's variables with project paths
/// mapped (not the local PATH or venv), `PYTHONPATH` with the project and its source and
/// test roots, and `VIRTUAL_ENV` for a venv interpreter. Sorted.
pub fn remote_env(root: &Path, remote: &SshInterpreter, env: &HashMap<String, String>) -> Vec<(String, String)> {
    let map = |s: &str| to_remote(root, &remote.remote_root, s);
    let mut out: Vec<(String, String)> =
        env.iter().filter(|(k, _)| !matches!(k.as_str(), "PATH" | "VIRTUAL_ENV" | "PYTHONPATH")).map(|(k, v)| (k.clone(), map(v))).collect();
    let roots = project::Structure::load(root);
    let pp: Vec<String> = std::iter::once(remote.remote_root.clone())
        .chain(roots.sources.iter().chain(&roots.tests).filter(|d| !d.is_empty()).map(|d| format!("{}/{d}", remote.remote_root)))
        .collect();
    out.push(("PYTHONPATH".into(), pp.join(":")));
    if let Some(bin) = env_bin(remote) {
        out.push(("VIRTUAL_ENV".into(), bin.trim_end_matches("/bin").to_string()));
    }
    out.sort();
    out
}

// --- Helpers on the host (debugpy for debugging) --------------------------------------------

/// Makes sure `~/.litebrisk-ide/helpers/<name>` on the host holds the files of `local` (a folder
/// shipped with Litebrisk IDE, such as the bundled debugpy), uploading it once; Windows binaries are
/// left out. Returns the folder's absolute path on the host.
pub fn ensure_helper(host: &str, local: &Path, name: &str) -> Result<String, String> {
    let mut files = Vec::new();
    let mut stack = vec![local.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if p.file_name().is_some_and(|n| n != "__pycache__") {
                    stack.push(p);
                }
                continue;
            }
            if matches!(p.extension().and_then(|x| x.to_str()), Some("dll" | "exe" | "pyd" | "pdb" | "pyc")) {
                continue;
            }
            let Ok(rel) = p.strip_prefix(local) else { continue };
            let rel = rel.to_string_lossy().replace('\\', "/");
            let data = std::fs::read(&p).map_err(|e| format!("{rel}: {e}"))?;
            files.push((rel, data));
        }
    }
    upload_helper(host, name, files)
}

/// `~/.litebrisk-ide/helpers/<name>` on the host with these files (relative path, contents), unless
/// an earlier upload completed. Returns the folder's absolute path there.
fn upload_helper(host: &str, name: &str, files: Vec<(String, Vec<u8>)>) -> Result<String, String> {
    let name: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
    let check = format!("d=\"$HOME/.litebrisk-ide/helpers/{name}\"; echo \"$d\"; test -f \"$d/.complete\" && echo READY; true");
    let out = run_script(host, &check, None)?;
    let mut lines = out.lines();
    let dir = lines.next().unwrap_or("").trim().to_string();
    if !dir.starts_with('/') {
        return Err(format!("cannot find the home folder on {host}"));
    }
    if lines.any(|l| l.trim() == "READY") {
        return Ok(dir);
    }
    let mut tar = Vec::new();
    for (rel, data) in &files {
        tar_entry(&mut tar, rel, data, 0)?;
    }
    tar.extend(std::iter::repeat_n(0u8, 1024));
    let d = quote(&dir);
    let script = format!("set -e\nrm -rf {d}\nmkdir -p {d}\ncd {d}\ntar -xmf - 2>/dev/null || tar -xf -\ntouch .complete\n");
    run_script(host, &script, Some(&tar))?;
    Ok(dir)
}

/// debugpy's adapter on the host, talking DAP over the `ssh` connection's stdin and stdout:
/// `helper` is where [`ensure_helper`] put debugpy. The adapter starts the program there
/// itself (the `launch` request), so no port is opened. Pure-Python pydevd is used: the
/// bundled compiled speedups are Windows'.
pub fn debug_adapter(remote: &SshInterpreter, helper: &str) -> (PathBuf, Vec<String>) {
    let boot = format!(
        "import sys, runpy; sys.path.insert(0, {}); sys.argv = ['debugpy.adapter']; runpy.run_module('debugpy.adapter', run_name='__main__', alter_sys=True)",
        serde_json::to_string(helper).unwrap_or_default()
    );
    let script = format!(
        "mkdir -p {rr} && cd {rr} && {}exec env PYDEVD_USE_CYTHON=NO PYDEVD_USE_FRAME_EVAL=NO {} -c {}",
        path_export(remote),
        quote(&remote.python),
        quote(&boot),
        rr = quote(&remote.remote_root)
    );
    invocation(&remote.host, &script, false, &["-q".to_string()])
}

/// A Python program on the host talking over the `ssh` connection's stdin and stdout (the
/// Python Console): `python -u -X utf8 -c <code>` in the project folder there, with the
/// project on `PYTHONPATH` as for a run. Hanging up ends it (its stdin closes).
pub fn python_pipe(root: &Path, remote: &SshInterpreter, code: &str) -> (PathBuf, Vec<String>) {
    let mut script =
        format!("mkdir -p {rr} && cd {rr} && {}exec env PYTHONIOENCODING=utf-8 PYTHONUNBUFFERED=1", path_export(remote), rr = quote(&remote.remote_root));
    for (k, v) in remote_env(root, remote, &HashMap::new()) {
        script.push_str(&format!(" {}", quote(&format!("{k}={v}"))));
    }
    script.push_str(&format!(" {} -u -X utf8 -c {}", quote(&remote.python), quote(code)));
    invocation(&remote.host, &script, false, &["-q".to_string()])
}

/// Runs the host's interpreter with `args` (in the home folder) and waits: its output, or
/// why ssh could not start.
pub fn python_output(remote: &SshInterpreter, args: &[&str]) -> Result<std::process::Output, String> {
    check_host(&remote.host)?;
    let mut script = format!("{}exec {}", path_export(remote), quote(&remote.python));
    for a in args {
        script.push(' ');
        script.push_str(&quote(a));
    }
    let mut c = script_command(&remote.host, &script);
    c.stdin(Stdio::null());
    c.output().map_err(|e| format!("Cannot start ssh: {e}"))
}

/// Whether a command is a remote run made by [`wrap`].
pub fn is_remote(cmd: &Command) -> bool {
    cmd.env.contains_key(MAP_ENV)
}

/// What a remote run's command syncs before it starts: host, local root, remote root.
/// Points a container server's forward at the container's current address on its engine's
/// host (it changes when the container restarts). Blocks on ssh; a command without such a
/// forward is left alone.
pub fn resolve_forward(cmd: &mut Command) -> Result<(), String> {
    let Some((p, r)) = cmd.env.get(FORWARD_ENV).and_then(|f| f.split_once('\t')).map(|(p, r)| (p.to_string(), r.to_string())) else {
        return Ok(());
    };
    let Some((name, Some(via))) = cmd.env.get(HOST_ENV).and_then(|h| container_of(h).map(|(n, v)| (n.to_string(), v.map(str::to_string)))) else {
        return Ok(());
    };
    // A container on the host's network has no address of its own: its ports are the host's.
    let ip = container_ip(&name, &via)?;
    let prefix = format!("{p}:");
    if let Some(i) = cmd.args.windows(2).position(|a| a[0] == "-L" && a[1].starts_with(&prefix)) {
        cmd.args[i + 1] = format!("{p}:{ip}:{r}");
    }
    Ok(())
}

/// The address of container `name` on its engine's host `via` (the host's own for a
/// container on the host's network).
fn container_ip(name: &str, via: &str) -> Result<String, String> {
    let out = run_script(via, &format!("docker inspect -f {} {}", quote("{{range .NetworkSettings.Networks}}{{.IPAddress}} {{end}}"), quote(name)), None)?;
    Ok(out.split_whitespace().next().unwrap_or("127.0.0.1").to_string())
}

/// An `ssh -N` that keeps `ports` of container `name` (on the engine behind `via`) on the same
/// ports here, through the relays in the container (see [`crate::devcontainer`]'s
/// forwardPorts). Blocks on ssh to find the container's address.
pub fn port_tunnel(name: &str, via: &str, ports: &[u16]) -> Result<std::process::Command, String> {
    let ip = container_ip(name, via)?;
    let mut c = std::process::Command::new(ssh_exe());
    c.args(["-N", "-o", "ExitOnForwardFailure=no"]);
    for &p in ports {
        c.args(["-L".to_string(), format!("{p}:{ip}:{}", relay_port(p))]);
    }
    c.args(connect_args(via));
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    platform::process::no_window(&mut c);
    Ok(c)
}

pub fn sync_target(cmd: &Command) -> Option<(String, PathBuf, String)> {
    let host = cmd.env.get(HOST_ENV)?.clone();
    let (rr, local) = cmd.env.get(MAP_ENV)?.split_once('\t')?;
    Some((host, PathBuf::from(local), rr.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_round_trip_and_label() {
        let s = SshInterpreter {
            host: "dev-server".into(),
            python: "/usr/bin/python3".into(),
            version: "3.12.3".into(),
            remote_root: "/home/dev/litebrisk-projects/app".into(),
        };
        assert_eq!(s.uri(), "ssh://dev-server/usr/bin/python3");
        assert_eq!(parse_uri(&s.uri()), Some(("dev-server".into(), "/usr/bin/python3".into())));
        assert_eq!(s.label(), "Remote Python 3.12 (dev-server)");
        assert_eq!(parse_uri("C:\\py\\python.exe"), None);
    }

    #[test]
    fn container_interpreters() {
        let s = SshInterpreter {
            host: container_host("app-1", Some("dev-server")),
            python: "/usr/local/bin/python".into(),
            version: "3.12.8".into(),
            remote_root: "/root/litebrisk-projects/app".into(),
        };
        assert_eq!(s.uri(), "docker://app-1@dev-server/usr/local/bin/python");
        assert!(is_uri(&s.uri()));
        assert_eq!(parse_uri(&s.uri()), Some((s.host.clone(), s.python.clone())));
        assert_eq!(s.label(), "Docker Python 3.12 (app-1 on dev-server)");
        assert_eq!(parse_uri("docker://app/usr/bin/python3"), Some(("docker:app".into(), "/usr/bin/python3".into())));
        // Neither docker nor ssh may read the name or the host as an option.
        assert_eq!(parse_uri("docker://-it@dev-server/usr/bin/python3"), None);
        assert_eq!(parse_uri("docker://app@-oX=y/usr/bin/python3"), None);
        assert!(check_host("docker:a b").is_err());

        let (p, a) = invocation(&s.host, "echo hi", false, &["-q".into()]);
        assert_eq!(p, ssh_exe());
        assert_eq!(a[..2], ["-T".to_string(), "-q".into()]);
        assert_eq!(a.last().unwrap(), "docker exec -i app-1 sh -c 'echo hi'");
        let (_, a) = invocation(&s.host, "echo hi", true, &[]);
        let remote = a.last().unwrap();
        assert!(a[0] == "-tt" && remote.contains("docker exec -it -e LITEBRISK_IDE_PIDFILE=$f app-1 sh -c") && remote.ends_with("exit $rc"), "{remote}");
        let (p, a) = invocation("docker:app", "echo hi", false, &[]);
        assert_eq!((p, a), (docker_exe(), vec!["exec".to_string(), "-i".into(), "app".into(), "sh".into(), "-c".into(), "echo hi".into()]));

        // A server in the container: a relay next to it, ssh forwarding to the relay's port.
        let root = Path::new(r"C:\work\app");
        let cfg = RunConfig { kind: RunKind::Flask, ..Default::default() };
        let cmd =
            Command { program: s.python.clone().into(), args: vec!["-m".into(), "flask".into(), "run".into()], cwd: root.to_path_buf(), env: HashMap::new() };
        let w = wrap(root, &s, &cfg, &cmd);
        assert!(w.args.windows(2).any(|a| a[0] == "-L" && a[1] == "5000:127.0.0.1:25000"), "{:?}", w.args);
        assert_eq!(w.env.get(FORWARD_ENV).map(String::as_str), Some("5000\t25000"));
        let remote = w.args.last().unwrap();
        assert!(remote.contains("/usr/local/bin/python -c") && remote.contains("5000 25000"), "{remote}");
        // Not for this machine's engine, nor for a script that is not a server.
        let local = SshInterpreter { host: container_host("app", None), ..s.clone() };
        assert!(!wrap(root, &local, &cfg, &cmd).args.iter().any(|a| a == "-L"));
        let plain = RunConfig { kind: RunKind::Python, ..Default::default() };
        assert!(!wrap(root, &s, &plain, &cmd).env.contains_key(FORWARD_ENV));
    }

    /// Against a running container on a host's engine:
    /// `LITEBRISK_IDE_SSH_TEST_HOST=dev-server LITEBRISK_IDE_TEST_CONTAINER=name cargo test -p run -- --ignored container`.
    /// Uploads a project into it, and checks that hanging up a run with a terminal ends the
    /// process in the container (`docker exec` alone would leave it running).
    #[test]
    #[ignore]
    fn container_sync_and_hangup() {
        let (Ok(via), Ok(name)) = (std::env::var("LITEBRISK_IDE_SSH_TEST_HOST"), std::env::var("LITEBRISK_IDE_TEST_CONTAINER")) else { return };
        let host = container_host(&name, Some(&via));
        let root = std::env::temp_dir().join(format!("litebrisk-ctr-{}", std::process::id()));
        std::fs::create_dir_all(root.join("pkg")).unwrap();
        std::fs::write(root.join("pkg").join("a.txt"), "inside").unwrap();
        let rr = format!("/tmp/litebrisk-ctr-{}", std::process::id());
        sync(&host, &root, &rr).unwrap();
        assert_eq!(run_script(&host, &format!("cat {rr}/pkg/a.txt"), None).unwrap(), "inside");

        let marker = format!("sleep 31{}", std::process::id() % 10);
        let (program, args) = invocation(&host, &format!("cd {rr} && exec {marker}"), true, &["-q".into()]);
        let mut child = std::process::Command::new(program).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(4));
        let ps = procs(&marker);
        assert_eq!(run_script(&host, &ps, None).unwrap().trim(), "1");
        child.kill().unwrap();
        let _ = child.wait();
        std::thread::sleep(std::time::Duration::from_secs(3));
        assert_eq!(run_script(&host, &ps, None).unwrap().trim(), "0");
        run_script(&host, &format!("rm -rf {rr}"), None).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A script that counts the processes whose command line starts with `pattern` (a grep
    /// pattern), from /proc: slim images have no `ps`.
    fn procs(pattern: &str) -> String {
        format!("for f in /proc/[0-9]*/cmdline; do tr '\\000' ' ' < $f 2>/dev/null; echo; done | grep -c '^{pattern}' || true")
    }

    /// Against a running container with Python, as above: a server listening on the
    /// container's loopback answers on this machine's port, and Stop ends the relay too.
    #[test]
    #[ignore]
    fn container_server_forward() {
        use std::io::{Read, Write};
        let (Ok(via), Ok(name)) = (std::env::var("LITEBRISK_IDE_SSH_TEST_HOST"), std::env::var("LITEBRISK_IDE_TEST_CONTAINER")) else { return };
        let host = container_host(&name, Some(&via));
        let root = std::env::temp_dir().join(format!("litebrisk-fwd-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let server = "import http.server,sys\np=int(sys.argv[sys.argv.index('--port')+1])\nclass H(http.server.BaseHTTPRequestHandler):\n    def do_GET(self):\n        self.send_response(200)\n        self.end_headers()\n        self.wfile.write(b'litebrisk-forward-ok')\nhttp.server.HTTPServer(('127.0.0.1',p),H).serve_forever()\n";
        std::fs::write(root.join("server.py"), server).unwrap();
        let rr = format!("/tmp/litebrisk-fwd-{}", std::process::id());
        sync(&host, &root, &rr).unwrap();
        let python = run_script(&host, "command -v python3", None).unwrap().trim().to_string();
        let remote = SshInterpreter { host: host.clone(), python: python.clone(), version: String::new(), remote_root: rr.clone() };
        let port = 18000 + (std::process::id() % 1000) as u16;
        let cfg = RunConfig { kind: RunKind::FastApi, ..Default::default() };
        let cmd = Command {
            program: python.into(),
            args: vec![root.join("server.py").display().to_string(), "--port".into(), port.to_string()],
            cwd: root.clone(),
            env: HashMap::new(),
        };
        let mut w = wrap(&root, &remote, &cfg, &cmd);
        resolve_forward(&mut w).unwrap();
        let mut child = std::process::Command::new(&w.program).args(&w.args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let mut body = String::new();
        for _ in 0..20 {
            std::thread::sleep(std::time::Duration::from_millis(500));
            let Ok(mut s) = std::net::TcpStream::connect(("127.0.0.1", port)) else { continue };
            let _ = s.write_all(b"GET / HTTP/1.0\r\n\r\n");
            body.clear();
            let _ = s.read_to_string(&mut body);
            if body.contains("litebrisk-forward-ok") {
                break;
            }
        }
        // A kill right after output can lose ssh's last packets, leaving the session open on
        // the host (the Run window interrupts first, see `Session::interrupt_then_kill`).
        std::thread::sleep(std::time::Duration::from_secs(2));
        child.kill().unwrap();
        let _ = child.wait();
        assert!(body.contains("litebrisk-forward-ok"), "{body:?}");
        std::thread::sleep(std::time::Duration::from_secs(3));
        assert_eq!(run_script(&host, &procs("[^ ]*python[^ ]* -c import os,socket"), None).unwrap().trim(), "0");
        run_script(&host, &format!("rm -rf {rr}"), None).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn host_with_port() {
        assert!(connect_args("dev@10.0.0.5:2222").ends_with(&["-p".to_string(), "2222".into(), "--".into(), "dev@10.0.0.5".into()]));
        assert_eq!(connect_args("dev-server").last().unwrap(), "dev-server");
    }

    #[test]
    fn host_cannot_be_an_option() {
        let a = connect_args("-oProxyCommand=calc");
        assert_eq!(a[a.len() - 2..], ["--".to_string(), "-oProxyCommand=calc".into()]);
        assert!(check_host("-oProxyCommand=calc").is_err());
        assert!(run_script("-oProxyCommand=calc", "true", None).is_err());
        assert_eq!(parse_uri("ssh://-oX=y/usr/bin/python3"), None);
        assert!(check_host("dev@host:22").is_ok());
    }

    #[test]
    fn long_tar_path_with_multibyte_names() {
        // Byte 156 falls inside a two-byte 'я'.
        let path = format!("a{}/b{}", "я".repeat(70), "я".repeat(20));
        assert!(!path.is_char_boundary(156));
        tar_entry(&mut Vec::new(), &path, b"x", 0).unwrap();
        let path = format!("{}/{}", "я".repeat(100), "f".repeat(20));
        assert!(tar_entry(&mut Vec::new(), &path, b"x", 0).is_err());
    }

    /// The relay is valid Python, and on the host's network it listens on loopback only.
    #[test]
    fn relay_script() {
        assert!(RELAY.contains("h=\"127.0.0.1\"") && RELAY.contains("s.bind((h,r))"));
        let python = if cfg!(windows) { "python" } else { "python3" };
        if !std::process::Command::new(python).args(["-c", "pass"]).output().is_ok_and(|o| o.status.success()) {
            return;
        }
        let check = std::process::Command::new(python)
            .args(["-c", "import sys; compile(sys.argv[1], 'relay', 'exec')", RELAY])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output();
        if let Ok(out) = check {
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        }
    }

    #[test]
    fn quoting() {
        assert_eq!(quote("/usr/bin/python3"), "/usr/bin/python3");
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert_eq!(quote(""), "''");
    }

    #[test]
    fn probe_output() {
        let info = parse_probe("HOME /home/dev\nPY /usr/bin/python3 3.12.3\nPY /home/dev/.venv/bin/python 3.12.3\nPY /usr/bin/python3 3.12.3\n");
        assert_eq!(info.home, "/home/dev");
        assert_eq!(info.pythons.len(), 2);
        // A native path: on Linux `C:\work\My App` is a single file name.
        let local = Path::new("work").join("My App");
        let rr = default_remote_root("/home/dev/", &local);
        assert!(rr.starts_with("/home/dev/litebrisk-projects/My_App-") && rr.len() == "/home/dev/litebrisk-projects/My_App-".len() + 6, "{rr}");
        assert_eq!(default_remote_root("/home/dev", &local), rr, "the same on every call");
        assert_ne!(default_remote_root("/home/dev", &Path::new("other").join("My App")), rr, "another folder of the same name");
    }

    #[test]
    fn paths_both_ways() {
        let root = Path::new(r"C:\work\app");
        assert_eq!(to_remote(root, "/srv/app", r"C:\work\app\pkg\main.py"), "/srv/app/pkg/main.py");
        assert_eq!(to_remote(root, "/srv/app", r"c:\WORK\app"), "/srv/app");
        assert_eq!(to_remote(root, "/srv/app", r"C:\work\application\x.py"), r"C:\work\application\x.py");
        assert_eq!(to_remote(root, "/srv/app", "-m"), "-m");
        let mut env = HashMap::new();
        env.insert(MAP_ENV.to_string(), "/srv/app\tC:\\work\\app".to_string());
        assert_eq!(to_local(&env, "/srv/app/pkg/main.py"), Some(PathBuf::from(r"C:\work\app").join("pkg").join("main.py")));
        assert_eq!(to_local(&env, "/srv/application/x.py"), None);
        assert_eq!(to_local(&env, "/usr/lib/python3.12/x.py"), None);
    }

    #[test]
    fn wrapped_command() {
        let root = Path::new(r"C:\work\app");
        let remote = SshInterpreter {
            host: "dev-server".into(),
            python: "/home/dev/.venv/bin/python".into(),
            version: String::new(),
            remote_root: "/home/dev/litebrisk-projects/app".into(),
        };
        let cfg = RunConfig { kind: RunKind::FastApi, ..Default::default() };
        let mut env = HashMap::new();
        env.insert("PYTHONUNBUFFERED".to_string(), "1".to_string());
        env.insert("PATH".to_string(), r"C:\Windows".to_string());
        env.insert("PYTHONPATH".to_string(), r"C:\work\app".to_string());
        env.insert("DATA".to_string(), r"C:\work\app\data".to_string());
        let cmd = Command {
            program: "/home/dev/.venv/bin/python".into(),
            args: vec!["-m".into(), "uvicorn".into(), "main:app".into(), "--port".into(), "8001".into()],
            cwd: root.to_path_buf(),
            env,
        };
        let w = wrap(root, &remote, &cfg, &cmd);
        assert!(is_remote(&w));
        let script = w.args.last().unwrap();
        assert!(script.starts_with("cd /home/dev/litebrisk-projects/app && export PATH=/home/dev/.venv/bin:\"$PATH\" && exec env"), "{script}");
        assert!(
            script.contains("DATA=/home/dev/litebrisk-projects/app/data")
                && script.contains("PYTHONPATH=/home/dev/litebrisk-projects/app")
                && !script.contains("Windows"),
            "{script}"
        );
        assert!(script.ends_with("/home/dev/.venv/bin/python -m uvicorn main:app --port 8001"), "{script}");
        assert!(w.args.windows(2).any(|a| a[0] == "-L" && a[1] == "8001:127.0.0.1:8001"));
        assert_eq!(server_port(RunKind::Django, &["manage.py".into(), "runserver".into(), "0.0.0.0:8005".into()]), Some(8005));
        assert_eq!(server_port(RunKind::Python, &[]), None);
    }

    /// Against a real host: `LITEBRISK_IDE_SSH_TEST_HOST=dev-server cargo test -p run ssh -- --ignored`.
    /// Uploads a small project to `~/litebrisk-projects/litebrisk-ssh-test-<pid>`, changes and deletes
    /// a file, syncs again, runs the script there, and removes the folder.
    #[test]
    #[ignore]
    fn sync_and_run_on_a_host() {
        let Ok(host) = std::env::var("LITEBRISK_IDE_SSH_TEST_HOST") else { return };
        let info = probe(&host).unwrap();
        let (python, _) = info.pythons.first().cloned().expect("a Python on the host");
        let root = std::env::temp_dir().join(format!("litebrisk-ssh-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("pkg")).unwrap();
        std::fs::write(
            root.join("main.py"),
            "import pkg.util
print('sum', pkg.util.add(2, 3))
",
        )
        .unwrap();
        std::fs::write(root.join("pkg/__init__.py"), "").unwrap();
        std::fs::write(
            root.join("pkg/util.py"),
            "def add(a, b):
    return a + b
",
        )
        .unwrap();
        std::fs::write(root.join("old.txt"), "x").unwrap();
        let rr = default_remote_root(&info.home, &root);
        let first = sync(&host, &root, &rr).unwrap();
        assert_eq!((first.uploaded, first.deleted), (4, 0));
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(
            root.join("pkg/util.py"),
            "def add(a, b):
    return a + b + 100
",
        )
        .unwrap();
        std::fs::remove_file(root.join("old.txt")).unwrap();
        let second = sync(&host, &root, &rr).unwrap();
        assert_eq!((second.uploaded, second.deleted), (1, 1));
        let out = run_script(&host, &format!("cd {} && PYTHONPATH=. {} main.py && ls", quote(&rr), quote(&python)), None).unwrap();
        assert!(out.contains("sum 105") && !out.contains("old.txt"), "{out}");
        run_script(&host, &format!("rm -rf {}", quote(&rr)), None).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Against a real host: a unittest run there reports its events into a local file, with
    /// the host's paths made local.
    #[test]
    #[ignore]
    fn remote_tests_report_events() {
        let Ok(host) = std::env::var("LITEBRISK_IDE_SSH_TEST_HOST") else { return };
        let info = probe(&host).unwrap();
        let (python, version) = info.pythons.first().cloned().expect("a Python on the host");
        let root = std::env::temp_dir().join(format!("litebrisk-ssh-tests-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("tests")).unwrap();
        std::fs::write(root.join("tests/__init__.py"), "").unwrap();
        std::fs::write(
            root.join("tests/test_a.py"),
            "import unittest\n\nclass T(unittest.TestCase):\n    def test_ok(self):\n        pass\n\n    def test_bad(self):\n        self.assertEqual(1, 2)\n",
        )
        .unwrap();
        let remote = SshInterpreter { host: host.clone(), python, version, remote_root: default_remote_root(&info.home, &root) };
        sync(&host, &root, &remote.remote_root).unwrap();
        ensure_test_runner(&host).unwrap();
        let cfg = RunConfig { name: "t".into(), kind: RunKind::Unittest, target: "tests/test_a.py".into(), ..Default::default() };
        let local = crate::build(&root, &cfg, Path::new(&remote.python));
        let cmd = wrap(&root, &remote, &cfg, &local);
        let events = crate::pytest::new_events_file().unwrap();
        let mut f = follow_events(&cmd, &events).unwrap().unwrap();
        let out = cmd.to_std().stdin(Stdio::null()).output().unwrap();
        f.finish(std::time::Duration::from_secs(10));
        let text = std::fs::read_to_string(&events).unwrap();
        let tree = crate::pytest::TestTree::from_events(&text);
        assert!(text.contains("\"done\""), "{text}\n{}", String::from_utf8_lossy(&out.stdout));
        assert_eq!(tree.rootdir.as_deref(), Some(root.join("tests").as_path()), "{text}");
        assert_eq!(tree.failed_ids().len(), 1, "{text}");
        run_script(&host, &format!("rm -rf {}", quote(&remote.remote_root)), None).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_file(&events);
    }

    #[test]
    fn tar_entries_are_valid_ustar() {
        let mut t = Vec::new();
        tar_entry(&mut t, "pkg/a.py", b"print(1)\n", 0).unwrap();
        assert_eq!(t.len(), 1024);
        assert_eq!(&t[257..262], b"ustar");
        let long = format!("{}/{}", "d".repeat(120), "f.py");
        tar_entry(&mut t, &long, b"", 0).unwrap();
        assert_eq!(&t[1024 + 345..1024 + 345 + 120], "d".repeat(120).as_bytes());
    }
}
