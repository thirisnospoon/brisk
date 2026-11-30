//! How Brisk reaches a Docker engine: the local engine's named pipe (Docker Desktop, Podman)
//! or Unix socket, or another machine's engine through `ssh host docker system dial-stdio`,
//! which is what the `docker` CLI does for `ssh://` hosts. Each is a byte stream that carries
//! the Engine API's HTTP.

use std::io::{Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

/// Where an engine is, written as `DOCKER_HOST` would be.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Engine {
    /// `npipe:////./pipe/docker_engine`
    Pipe(String),
    /// `unix:///var/run/docker.sock`
    Unix(String),
    /// `ssh://host` (an alias from `~/.ssh/config`, or `user@host[:port]`)
    Ssh(String),
}

impl Engine {
    /// Docker Desktop's pipe (Podman's when it is the one that exists).
    pub const DOCKER_PIPE: &'static str = r"\\.\pipe\docker_engine";
    pub const PODMAN_PIPE: &'static str = r"\\.\pipe\podman-machine-default";

    pub fn parse(s: &str) -> Option<Engine> {
        let s = s.trim();
        if let Some(rest) = s.strip_prefix("npipe://") {
            // npipe:////./pipe/name → \\.\pipe\name
            let rest = rest.trim_start_matches('/');
            let name = rest.strip_prefix("./pipe/").or_else(|| rest.strip_prefix(".\\pipe\\"))?;
            return (!name.is_empty()).then(|| Engine::Pipe(format!(r"\\.\pipe\{name}")));
        }
        if let Some(rest) = s.strip_prefix("unix://") {
            return (!rest.is_empty()).then(|| Engine::Unix(rest.to_string()));
        }
        if let Some(rest) = s.strip_prefix("ssh://") {
            let host = rest.trim_end_matches('/');
            return brisk_run::ssh::check_host(host).ok().map(|_| Engine::Ssh(host.to_string()));
        }
        None
    }

    /// The `DOCKER_HOST` form.
    pub fn spec(&self) -> String {
        match self {
            Engine::Pipe(p) => format!("npipe:////./pipe/{}", p.rsplit('\\').next().unwrap_or("docker_engine")),
            Engine::Unix(p) => format!("unix://{p}"),
            Engine::Ssh(h) => format!("ssh://{h}"),
        }
    }

    /// What the Services tree calls it.
    pub fn label(&self) -> String {
        match self {
            Engine::Pipe(p) if p.ends_with("podman-machine-default") => "Podman".into(),
            Engine::Pipe(_) | Engine::Unix(_) => "Docker".into(),
            Engine::Ssh(h) => format!("Docker on {h}"),
        }
    }

    /// The engines found on this machine without starting anything: `DOCKER_HOST`, then the
    /// pipes or the socket that exist.
    pub fn local() -> Vec<Engine> {
        let mut v = Vec::new();
        if let Some(e) = std::env::var("DOCKER_HOST").ok().and_then(|s| Engine::parse(&s)) {
            v.push(e);
        }
        #[cfg(windows)]
        for p in [Self::DOCKER_PIPE, Self::PODMAN_PIPE] {
            if std::path::Path::new(p).exists() {
                v.push(Engine::Pipe(p.to_string()));
            }
        }
        #[cfg(unix)]
        {
            let mut socks = vec!["/var/run/docker.sock".to_string()];
            if let Some(rt) = std::env::var_os("XDG_RUNTIME_DIR") {
                socks.push(format!("{}/docker.sock", rt.to_string_lossy()));
                socks.push(format!("{}/podman/podman.sock", rt.to_string_lossy()));
            }
            for s in socks {
                if std::path::Path::new(&s).exists() {
                    v.push(Engine::Unix(s));
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        v.retain(|e| seen.insert(e.clone()));
        v
    }

    pub(crate) fn connect(&self) -> std::io::Result<Box<dyn Stream>> {
        match self {
            Engine::Pipe(p) => open_pipe(p),
            #[cfg(unix)]
            Engine::Unix(p) => Ok(Box::new(std::os::unix::net::UnixStream::connect(p)?)),
            #[cfg(not(unix))]
            Engine::Unix(_) => Err(std::io::Error::other("Unix sockets are not available on this system")),
            Engine::Ssh(h) => SshStream::start(h).map(|s| Box::new(s) as Box<dyn Stream>),
        }
    }
}

pub(crate) trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

#[cfg(windows)]
fn open_pipe(p: &str) -> std::io::Result<Box<dyn Stream>> {
    // All instances busy: wait a little for one, as the CLI does.
    let mut last = None;
    for _ in 0..20 {
        match std::fs::OpenOptions::new().read(true).write(true).open(p) {
            Ok(f) => return Ok(Box::new(f)),
            Err(e) if e.raw_os_error() == Some(231) => {
                last = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(std::io::Error::new(e.kind(), "the engine is not running (its pipe does not exist)"));
            }
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("the engine's pipe is busy")))
}

#[cfg(not(windows))]
fn open_pipe(_: &str) -> std::io::Result<Box<dyn Stream>> {
    Err(std::io::Error::other("named pipes are Windows'"))
}

/// `ssh host docker system dial-stdio`: the engine's API on the connection's stdin and stdout.
/// Dropping it hangs up.
pub(crate) struct SshStream {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
}

impl SshStream {
    fn start(host: &str) -> std::io::Result<Self> {
        brisk_run::ssh::check_host(host).map_err(std::io::Error::other)?;
        let mut c = std::process::Command::new(brisk_run::ssh::ssh_exe());
        c.arg("-T").args(brisk_run::ssh::connect_args(host)).arg("docker system dial-stdio");
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        brisk_platform::process::no_window(&mut c);
        let mut child = c.spawn()?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            return Err(std::io::Error::other("ssh's pipes are missing"));
        };
        Ok(Self { child, stdin, stdout })
    }
}

impl Read for SshStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.stdout.read(buf)
    }
}

impl Write for SshStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.stdin.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.stdin.flush()
    }
}

impl Drop for SshStream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_host_forms() {
        assert_eq!(Engine::parse("npipe:////./pipe/docker_engine"), Some(Engine::Pipe(r"\\.\pipe\docker_engine".into())));
        assert_eq!(Engine::parse("ssh://dev-server"), Some(Engine::Ssh("dev-server".into())));
        assert_eq!(Engine::parse("ssh://-oProxyCommand=x"), None);
        assert_eq!(Engine::parse("unix:///var/run/docker.sock"), Some(Engine::Unix("/var/run/docker.sock".into())));
        assert_eq!(Engine::parse("tcp://1.2.3.4:2375"), None);
        for e in [Engine::Pipe(r"\\.\pipe\docker_engine".into()), Engine::Ssh("u@h:22".into()), Engine::Unix("/s".into())] {
            assert_eq!(Engine::parse(&e.spec()), Some(e));
        }
        assert_eq!(Engine::Ssh("dev-server".into()).label(), "Docker on dev-server");
    }
}
