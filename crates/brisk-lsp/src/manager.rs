//! The language server manager: the running servers of one project window, each under a
//! [`Policy`] that says when it goes.
//!
//! - Lazy start is the caller's part: it starts a server (off the UI thread) only when a file
//!   of its language is opened or a feature asks for it, then hands it to [`Manager::insert`].
//! - Idle shutdown: [`Manager::sweep`], called every half minute or so, stops a server that
//!   got no request or notification for [`Policy::idle`] and has no request in flight.
//! - Memory cap: the same sweep stops a server whose process (with the processes it started)
//!   uses more than [`Policy::memory_cap`].
//!
//! A stopped server is simply gone from the manager: the next [`Manager::get`] returns None,
//! the caller starts it again the same way it did the first time and sends it the open
//! documents again (a new server knows none). [`Manager::generation`] changes with every
//! insert, so a caller can tell that the documents it sent went to an older server.
//!
//! ```ignore
//! let servers = Manager::new();
//! // On the first .vue file:
//! let server = Server::launch("Volar", &exe, &["--stdio"], &root, &[], Value::Null)?;
//! let server = servers.insert("volar", server, Policy::for_server("volar"));
//! // On every use:
//! if let Some(s) = servers.get("volar") { s.hover(&path, pos); }
//! // From a timer:
//! for stop in servers.sweep() { /* forget what was sent to stop.key */ }
//! ```

use crate::Server;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// When a server is stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    /// Stop after this long without a request or notification; None keeps it running.
    pub idle: Option<Duration>,
    /// Stop (to start afresh on the next need) above this many bytes of working set; None:
    /// no limit.
    pub memory_cap: Option<u64>,
}

const MB: u64 = 1024 * 1024;

impl Policy {
    /// Brisk's defaults for its servers, by key: "ty", "typescript", "biome"; others get the
    /// generic one (10 minutes idle, 1 GB). `BRISK_LSP_IDLE_SECS` and `BRISK_LSP_MEMORY_MB`
    /// override the idle time and the cap for every server (tests, measurements).
    pub fn for_server(key: &str) -> Policy {
        let (idle, cap) = match key {
            // ty keeps the project's types in memory; starting again means checking it again,
            // so it stays longer.
            "ty" => (30 * 60, 1536 * MB),
            "typescript" => (15 * 60, 1536 * MB),
            // Biome's proxy is small; its daemon is shared by every client and stops by itself.
            "biome" => (10 * 60, 512 * MB),
            _ => (10 * 60, 1024 * MB),
        };
        let env = |k: &str| std::env::var(k).ok().and_then(|v| v.trim().parse::<u64>().ok());
        Policy {
            idle: Some(Duration::from_secs(env("BRISK_LSP_IDLE_SECS").unwrap_or(idle))),
            memory_cap: Some(env("BRISK_LSP_MEMORY_MB").map(|m| m * MB).unwrap_or(cap)),
        }
    }
}

/// Why [`Manager::sweep`] stopped a server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// Nothing asked it anything for the policy's idle time.
    Idle(Duration),
    /// It used this many bytes, above the policy's cap.
    Memory(u64),
    /// Its process had ended by itself.
    Exited,
}

/// A server [`Manager::sweep`] stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    pub key: String,
    pub name: &'static str,
    pub reason: Reason,
}

impl Stop {
    /// "ty stopped after 30 min without use", for the status bar.
    pub fn message(&self) -> String {
        match &self.reason {
            Reason::Idle(d) => format!("{} stopped after {} min without use; it starts again when needed", self.name, d.as_secs().div_ceil(60)),
            Reason::Memory(b) => format!("{} used {} MB and was stopped; it starts again when needed", self.name, b / MB),
            Reason::Exited => format!("{} exited", self.name),
        }
    }
}

/// A running server, for a status list.
#[derive(Clone, Debug)]
pub struct Info {
    pub key: String,
    pub name: &'static str,
    pub pid: u32,
    /// Working set of the server and the processes it started, in bytes (0 when unknown).
    pub memory: u64,
    pub idle_for: Duration,
}

struct Slot {
    server: Arc<Server>,
    policy: Policy,
    generation: u64,
}

/// The running language servers of one project, by key.
#[derive(Default)]
pub struct Manager {
    slots: Mutex<HashMap<String, Slot>>,
    next_generation: std::sync::atomic::AtomicU64,
}

impl Manager {
    pub fn new() -> Arc<Manager> {
        Arc::new(Manager::default())
    }

    fn slots(&self) -> std::sync::MutexGuard<'_, HashMap<String, Slot>> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Takes a started server under `key` (replacing and stopping an older one).
    pub fn insert(&self, key: &str, server: Server, policy: Policy) -> Arc<Server> {
        let server = Arc::new(server);
        let generation = self.next_generation.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        self.slots().insert(key.to_string(), Slot { server: server.clone(), policy, generation });
        server
    }

    /// The server under `key` while it runs.
    pub fn get(&self, key: &str) -> Option<Arc<Server>> {
        self.slots().get(key).map(|s| s.server.clone()).filter(|s| s.is_alive())
    }

    /// Changes each time a new server is inserted under `key`; 0 when there is none.
    pub fn generation(&self, key: &str) -> u64 {
        self.slots().get(key).map_or(0, |s| s.generation)
    }

    /// Stops the server under `key` (it is killed once the last handle to it is dropped).
    pub fn remove(&self, key: &str) -> bool {
        self.slots().remove(key).is_some()
    }

    /// Stops what the policies say should stop, and drops servers that exited; returns them.
    /// Reads process memory, so call it from a background thread every half minute or so.
    pub fn sweep(&self) -> Vec<Stop> {
        let snapshot: Vec<(String, Arc<Server>, Policy)> = self.slots().iter().map(|(k, s)| (k.clone(), s.server.clone(), s.policy)).collect();
        let needs_memory = snapshot.iter().any(|(_, _, p)| p.memory_cap.is_some());
        let all = if needs_memory { brisk_platform::process::processes() } else { Vec::new() };
        let mut stops = Vec::new();
        for (key, server, policy) in snapshot {
            let client = server.client();
            let reason = if !server.is_alive() {
                Some(Reason::Exited)
            } else if let Some(idle) = policy.idle.filter(|&d| client.idle_for() >= d && client.in_flight() == 0) {
                Some(Reason::Idle(idle))
            } else {
                policy.memory_cap.and_then(|cap| {
                    let used = tree_memory(&all, client.pid());
                    (used > cap).then_some(Reason::Memory(used))
                })
            };
            if let Some(reason) = reason {
                // Only the server checked above: a newer one inserted meanwhile stays.
                let mut slots = self.slots();
                if slots.get(&key).is_some_and(|s| Arc::ptr_eq(&s.server, &server)) {
                    slots.remove(&key);
                    stops.push(Stop { key, name: server.name, reason });
                }
            }
        }
        stops
    }

    /// The running servers, with their memory.
    pub fn list(&self) -> Vec<Info> {
        let snapshot: Vec<(String, Arc<Server>)> = self.slots().iter().map(|(k, s)| (k.clone(), s.server.clone())).collect();
        let all = brisk_platform::process::processes();
        let mut out: Vec<Info> = snapshot
            .into_iter()
            .map(|(key, s)| Info { key, name: s.name, pid: s.client().pid(), memory: tree_memory(&all, s.client().pid()), idle_for: s.client().idle_for() })
            .collect();
        out.sort_by(|a, b| a.key.cmp(&b.key));
        out
    }
}

/// Working set of `pid` and every process it started, in bytes.
fn tree_memory(all: &[brisk_platform::process::ProcessInfo], pid: u32) -> u64 {
    let own = brisk_platform::process::memory_of(pid).map_or(0, |m| m.0);
    own + brisk_platform::process::descendants(all, pid).iter().map(|p| p.working_set).sum::<u64>()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the real ty (BRISK_TEST_TY or on PATH): a busy server stays, an idle one is
    /// stopped and its process ends, one over its memory cap is stopped too.
    #[test]
    fn real_sweep() {
        let ty = std::env::var_os("BRISK_TEST_TY").map(std::path::PathBuf::from).or_else(|| crate::find_tool("ty", None));
        let Some(ty) = ty else {
            eprintln!("ty not found, skipping");
            return;
        };
        let root = std::env::temp_dir().join(format!("brisk-lsp-manager-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let m = Manager::new();
        let quick = Policy { idle: Some(Duration::from_millis(600)), memory_cap: None };
        let s = m.insert("ty", Server::start(&ty, &root, None, serde_json::Value::Null).unwrap(), quick);
        let pid = s.client().pid();
        let g = m.generation("ty");
        assert!(g > 0 && m.get("ty").is_some());
        assert!(m.sweep().is_empty(), "just started");
        assert!(m.list()[0].memory > 0);
        std::thread::sleep(Duration::from_millis(800));
        let stops = m.sweep();
        assert_eq!(stops.len(), 1);
        assert_eq!(stops[0].reason, Reason::Idle(Duration::from_millis(600)));
        assert!(m.get("ty").is_none() && m.generation("ty") == 0);
        drop(s);
        let gone = (0..50).any(|_| {
            std::thread::sleep(Duration::from_millis(100));
            brisk_platform::process::memory_of(pid).is_none()
        });
        assert!(gone, "ty's process still runs");

        let tiny = Policy { idle: None, memory_cap: Some(1) };
        m.insert("ty", Server::start(&ty, &root, None, serde_json::Value::Null).unwrap(), tiny);
        assert!(m.generation("ty") > g);
        assert!(matches!(m.sweep().as_slice(), [Stop { reason: Reason::Memory(_), .. }]));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn policies() {
        let ty = Policy::for_server("ty");
        let other = Policy::for_server("volar");
        if std::env::var_os("BRISK_LSP_IDLE_SECS").is_none() {
            assert!(ty.idle > other.idle);
        }
        assert!(other.memory_cap.is_some());
        let stop = Stop { key: "ty".into(), name: "ty", reason: Reason::Idle(Duration::from_secs(30 * 60)) };
        assert_eq!(stop.message(), "ty stopped after 30 min without use; it starts again when needed");
        assert!(Stop { reason: Reason::Memory(1600 * MB), ..stop }.message().contains("1600 MB"));
    }
}
