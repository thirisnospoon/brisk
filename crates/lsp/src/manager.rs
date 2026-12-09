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
//! - Restart backoff: a crash or the memory cap is an unplanned stop. After one the server
//!   may start again only after a delay ([`Manager::may_start`]), and after
//!   [`MAX_UNPLANNED_STOPS`] within [`UNPLANNED_WINDOW`] not at all until
//!   [`Manager::reset`], so a server that cannot fit its cap is not reindexing forever.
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
use std::time::{Duration, Instant};

/// Unplanned stops (a crash, the memory cap) this long ago or less count toward giving up.
pub const UNPLANNED_WINDOW: Duration = Duration::from_secs(30 * 60);
/// This many unplanned stops within [`UNPLANNED_WINDOW`] and the server is not started again
/// until [`Manager::reset`].
pub const MAX_UNPLANNED_STOPS: usize = 3;
/// The wait before a start after the first unplanned stop; each further one waits 12 times
/// longer (5 s, then 1 min).
const FIRST_DELAY: Duration = Duration::from_secs(5);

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
    /// Litebrisk IDE's defaults for its servers, by key: "ty", "typescript", "biome"; others get the
    /// generic one (10 minutes idle, 1 GB). `LITEBRISK_IDE_LSP_IDLE_SECS` and `LITEBRISK_IDE_LSP_MEMORY_MB`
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
            idle: Some(Duration::from_secs(env("LITEBRISK_IDE_LSP_IDLE_SECS").unwrap_or(idle))),
            memory_cap: Some(env("LITEBRISK_IDE_LSP_MEMORY_MB").map(|m| m * MB).unwrap_or(cap)),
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

/// When a server stopped unplanned may start again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restart {
    /// After this delay ([`Manager::may_start`] says false until then).
    After(Duration),
    /// Not until [`Manager::reset`]: it failed [`MAX_UNPLANNED_STOPS`] times in a row.
    GiveUp,
}

/// A server [`Manager::sweep`] or [`Manager::take_exited`] stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    pub key: String,
    pub name: &'static str,
    pub reason: Reason,
    /// For an unplanned stop (exit, memory): when it may start again.
    pub restart: Option<Restart>,
    /// The last lines the server wrote to stderr.
    pub stderr: String,
}

impl Stop {
    /// "ty stopped after 30 min without use", for the status bar.
    pub fn message(&self) -> String {
        let name = self.name;
        let again = match self.restart {
            Some(Restart::GiveUp) => {
                format!("; after {MAX_UNPLANNED_STOPS} such stops in {} min it stays off until the project is reopened", UNPLANNED_WINDOW.as_secs() / 60)
            }
            Some(Restart::After(d)) if d.as_secs() >= 60 => format!("; it starts again in {} min", d.as_secs().div_ceil(60)),
            Some(Restart::After(d)) => format!("; it starts again in {} s", d.as_secs()),
            None => "; it starts again when needed".into(),
        };
        match &self.reason {
            Reason::Idle(d) => format!("{name} stopped after {} min without use{again}", d.as_secs().div_ceil(60)),
            Reason::Memory(b) => {
                let hint = if self.restart == Some(Restart::GiveUp) { " (LITEBRISK_IDE_LSP_MEMORY_MB raises the limit)" } else { "" };
                format!("{name} used {} MB and was stopped{again}{hint}", b / MB)
            }
            Reason::Exited => match exit_reason(&self.stderr) {
                Some(why) => format!("{name} exited ({}){again}", why.trim().chars().take(200).collect::<String>()),
                None => format!("{name} exited{again}"),
            },
        }
    }
}

/// The stderr line that says why a server exited. A Rust panic ends with a `note:` about
/// `RUST_BACKTRACE`: the panic itself is shown (`thread 'main' panicked at src/x.rs:1:2:`
/// with its message from the next line), else the last line that is not a note.
fn exit_reason(stderr: &str) -> Option<String> {
    let lines: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let note = |l: &&str| l.starts_with("note:");
    if let Some(i) = lines.iter().rposition(|l| l.contains("panicked at")) {
        return Some(match lines.get(i + 1).filter(|l| lines[i].ends_with(':') && !note(l)) {
            Some(msg) => format!("{} {msg}", lines[i]),
            None => lines[i].to_string(),
        });
    }
    lines.iter().rev().find(|l| !note(l)).or(lines.last()).map(|l| l.to_string())
}

/// The unplanned stops of one server.
#[derive(Default)]
struct Failures {
    at: Vec<Instant>,
    not_before: Option<Instant>,
    given_up: bool,
}

impl Failures {
    fn record(&mut self, now: Instant) -> Restart {
        self.at.retain(|t| now.duration_since(*t) < UNPLANNED_WINDOW);
        self.at.push(now);
        if self.at.len() >= MAX_UNPLANNED_STOPS {
            self.given_up = true;
            return Restart::GiveUp;
        }
        let delay = FIRST_DELAY * 12u32.pow(self.at.len() as u32 - 1);
        self.not_before = Some(now + delay);
        Restart::After(delay)
    }

    fn may_start(&self, now: Instant) -> bool {
        !self.given_up && self.not_before.is_none_or(|t| now >= t)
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
    failures: Mutex<HashMap<String, Failures>>,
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

    fn failures(&self) -> std::sync::MutexGuard<'_, HashMap<String, Failures>> {
        self.failures.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether the server under `key` may be started now: false for a while after a crash
    /// or a stop at the memory cap, and for good after too many of them.
    pub fn may_start(&self, key: &str) -> bool {
        self.failures().get(key).is_none_or(|f| f.may_start(Instant::now()))
    }

    /// Forgets the unplanned stops of `key` (its setup changed, so it may work now).
    pub fn reset(&self, key: &str) {
        self.failures().remove(key);
    }

    fn unplanned_stop(&self, key: &str) -> Restart {
        self.failures().entry(key.to_string()).or_default().record(Instant::now())
    }

    /// The server under `key` if its process has ended: removed, counted as a crash, and
    /// returned with what it wrote to stderr. None while it runs or when there is none.
    /// Waits up to 200 ms for the end of its stderr: call it off the UI thread.
    pub fn take_exited(&self, key: &str) -> Option<Stop> {
        let server = {
            let mut slots = self.slots();
            if slots.get(key)?.server.is_alive() {
                return None;
            }
            slots.remove(key)?.server
        };
        Some(self.stopped(key.to_string(), &server, Reason::Exited))
    }

    fn stopped(&self, key: String, server: &Server, reason: Reason) -> Stop {
        let restart = matches!(reason, Reason::Exited | Reason::Memory(_)).then(|| self.unplanned_stop(&key));
        Stop { key, name: server.name, reason, restart, stderr: server.client().stderr_tail() }
    }

    /// Stops what the policies say should stop, and drops servers that exited; returns them.
    /// Reads process memory, so call it from a background thread every half minute or so.
    pub fn sweep(&self) -> Vec<Stop> {
        let snapshot: Vec<(String, Arc<Server>, Policy)> = self.slots().iter().map(|(k, s)| (k.clone(), s.server.clone(), s.policy)).collect();
        let needs_memory = snapshot.iter().any(|(_, _, p)| p.memory_cap.is_some());
        let all = if needs_memory { platform::process::processes() } else { Vec::new() };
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
                let removed = {
                    let mut slots = self.slots();
                    slots.get(&key).is_some_and(|s| Arc::ptr_eq(&s.server, &server)) && slots.remove(&key).is_some()
                };
                if removed {
                    stops.push(self.stopped(key, &server, reason));
                }
            }
        }
        stops
    }

    /// The running servers, with their memory.
    pub fn list(&self) -> Vec<Info> {
        let snapshot: Vec<(String, Arc<Server>)> = self.slots().iter().map(|(k, s)| (k.clone(), s.server.clone())).collect();
        let all = platform::process::processes();
        let mut out: Vec<Info> = snapshot
            .into_iter()
            .map(|(key, s)| Info { key, name: s.name, pid: s.client().pid(), memory: tree_memory(&all, s.client().pid()), idle_for: s.client().idle_for() })
            .collect();
        out.sort_by(|a, b| a.key.cmp(&b.key));
        out
    }
}

/// Working set of `pid` and every process it started, in bytes.
fn tree_memory(all: &[platform::process::ProcessInfo], pid: u32) -> u64 {
    let own = platform::process::memory_of(pid).map_or(0, |m| m.0);
    own + platform::process::descendants(all, pid).iter().map(|p| p.working_set).sum::<u64>()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the real ty (LITEBRISK_IDE_TEST_TY or on PATH): a busy server stays, an idle one is
    /// stopped and its process ends, one over its memory cap is stopped too.
    #[test]
    fn real_sweep() {
        let ty = std::env::var_os("LITEBRISK_IDE_TEST_TY").map(std::path::PathBuf::from).or_else(|| crate::find_tool("ty", None));
        let Some(ty) = ty else {
            platform::skip_test("ty", "real_sweep");
            return;
        };
        let root = std::env::temp_dir().join(format!("litebrisk-lsp-manager-{}", std::process::id()));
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
            platform::process::memory_of(pid).is_none()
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
        if std::env::var_os("LITEBRISK_IDE_LSP_IDLE_SECS").is_none() {
            assert!(ty.idle > other.idle);
        }
        assert!(other.memory_cap.is_some());
        let stop = Stop { key: "ty".into(), name: "ty", reason: Reason::Idle(Duration::from_secs(30 * 60)), restart: None, stderr: String::new() };
        assert_eq!(stop.message(), "ty stopped after 30 min without use; it starts again when needed");
        let memory = Stop { reason: Reason::Memory(1600 * MB), restart: Some(Restart::After(Duration::from_secs(5))), ..stop.clone() };
        assert_eq!(memory.message(), "ty used 1600 MB and was stopped; it starts again in 5 s");
        let gave_up = Stop { restart: Some(Restart::GiveUp), ..memory }.message();
        assert!(gave_up.contains("stays off") && gave_up.contains("LITEBRISK_IDE_LSP_MEMORY_MB"), "{gave_up}");
        let crash =
            Stop { reason: Reason::Exited, restart: Some(Restart::After(Duration::from_secs(60))), stderr: "info: x\nerror: out of disk".into(), ..stop };
        assert_eq!(crash.message(), "ty exited (error: out of disk); it starts again in 1 min");
    }

    #[test]
    fn exit_reason_shows_the_panic_not_the_backtrace_note() {
        let note = "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace";
        let new_style = format!("info: x\n\nthread 'main' panicked at src/db.rs:12:5:\nindex out of bounds\n{note}\n");
        assert_eq!(exit_reason(&new_style).as_deref(), Some("thread 'main' panicked at src/db.rs:12:5: index out of bounds"));
        let old_style = format!("thread 'main' panicked at 'boom', src/x.rs:1:2\n{note}");
        assert_eq!(exit_reason(&old_style).as_deref(), Some("thread 'main' panicked at 'boom', src/x.rs:1:2"));
        assert_eq!(exit_reason(&format!("error: no config\n{note}")).as_deref(), Some("error: no config"));
        assert_eq!(exit_reason(note).as_deref(), Some(note));
        assert_eq!(exit_reason("\n"), None);
    }

    /// A server that keeps crashing or outgrowing its cap waits longer each time, then is
    /// given up on; old stops stop counting.
    #[test]
    fn restart_backoff() {
        let t0 = Instant::now();
        let mut f = Failures::default();
        assert!(f.may_start(t0));
        assert_eq!(f.record(t0), Restart::After(FIRST_DELAY));
        assert!(!f.may_start(t0 + Duration::from_secs(1)));
        assert!(f.may_start(t0 + FIRST_DELAY));
        let t1 = t0 + Duration::from_secs(60);
        assert_eq!(f.record(t1), Restart::After(Duration::from_secs(60)));
        assert!(!f.may_start(t1 + Duration::from_secs(59)));
        assert!(f.may_start(t1 + Duration::from_secs(60)));
        let t2 = t1 + Duration::from_secs(120);
        assert_eq!(f.record(t2), Restart::GiveUp);
        assert!(!f.may_start(t2 + UNPLANNED_WINDOW * 10));

        // Stops spread over more than the window never add up to giving up.
        let mut f = Failures::default();
        let mut t = t0;
        for _ in 0..10 {
            assert!(matches!(f.record(t), Restart::After(_)));
            t += UNPLANNED_WINDOW;
        }

        // The manager's side: unplanned stops gate the start, a reset lifts it.
        let m = Manager::new();
        assert!(m.may_start("ty"));
        assert_eq!(m.unplanned_stop("ty"), Restart::After(FIRST_DELAY));
        assert!(!m.may_start("ty") && m.may_start("typescript"));
        m.reset("ty");
        assert!(m.may_start("ty"));
        assert!(m.take_exited("ty").is_none());
    }
}
