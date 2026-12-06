//! Node.js under the inspector, for debugging Vitest and Jest tests: the process is started
//! by the adapter with the inspector on a free port (the caller's command already asks for
//! it), its output goes to the Debug console, and the adapter connects to the first target
//! the inspector lists (Jest's process with `--runInBand`, Vitest's test worker).

use serde_json::Value;
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// What Node prints when the program ended but an inspector client is still attached.
pub const WAITING: &str = "Waiting for the debugger to disconnect";

/// A port nothing listens on right now.
pub fn free_port() -> std::io::Result<u16> {
    Ok(std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?.port())
}

/// The command of the `launch` request: `program`, `args`, `cwd`, `env`, `port`.
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub port: u16,
}

impl Launch {
    pub fn from_args(v: &Value) -> Option<Launch> {
        let program = PathBuf::from(v.get("program")?.as_str()?);
        let strs = |k: &str| v.get(k).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>();
        let env = v.get("env").and_then(Value::as_object).into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect();
        Some(Launch {
            program,
            args: strs("args"),
            cwd: PathBuf::from(v.get("cwd").and_then(Value::as_str).unwrap_or(".")),
            env,
            port: v.get("port").and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok())?,
        })
    }
}

/// Start the process; its output lines (stdout or stderr, text) arrive on the channel.
pub fn spawn(l: &Launch) -> std::io::Result<(Child, mpsc::Receiver<(&'static str, String)>)> {
    let mut cmd = Command::new(&l.program);
    cmd.args(&l.args).current_dir(&l.cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, v) in &l.env {
        cmd.env(k, v);
    }
    brisk_platform::process::no_window(&mut cmd);
    let mut child = cmd.spawn()?;
    // Dies with Brisk, and `kill_tree` on stop ends the test workers it started.
    brisk_platform::process::adopt(&child);
    let (tx, rx) = mpsc::channel();
    fn pump(r: impl Read + Send + 'static, cat: &'static str, tx: mpsc::Sender<(&'static str, String)>) {
        std::thread::spawn(move || {
            let mut r = BufReader::new(r);
            let mut line = Vec::new();
            while r.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
                if tx.send((cat, String::from_utf8_lossy(&line).into_owned())).is_err() {
                    break;
                }
                line.clear();
            }
        });
    }
    if let Some(o) = child.stdout.take() {
        pump(o, "stdout", tx.clone());
    }
    if let Some(e) = child.stderr.take() {
        pump(e, "stderr", tx);
    }
    Ok((child, rx))
}

/// The WebSocket URL of the first inspector target on `port`, waiting while the process
/// starts (a test runner may take a while to reach its tests). `alive` stops the wait.
pub fn target(port: u16, alive: &mut dyn FnMut() -> bool) -> Result<String, String> {
    let start = Instant::now();
    loop {
        if let Ok(list) = super::browser::http_get(&format!("http://127.0.0.1:{port}/json/list")) {
            let v: Value = serde_json::from_str(&list).unwrap_or(Value::Null);
            if let Some(url) = v.as_array().into_iter().flatten().find_map(|t| t.get("webSocketDebuggerUrl").and_then(Value::as_str)) {
                return Ok(url.to_string());
            }
        }
        if !alive() {
            return Err("the tests ended before the debugger could attach".into());
        }
        if start.elapsed() > Duration::from_secs(120) {
            return Err(format!("no Node.js inspector on port {port}"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
