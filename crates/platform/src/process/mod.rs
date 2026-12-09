//! Child processes. Every long-lived child Litebrisk IDE starts (ty, ruff, debugpy, runs, terminals,
//! consoles, git) is adopted into a group that dies with Litebrisk IDE, and none of them opens a
//! console window.
//!
//! On Windows the group is one Job Object created with `KILL_ON_JOB_CLOSE`. Only Litebrisk IDE holds
//! the job handle, so when Litebrisk IDE exits for any reason (quit, crash, `taskkill`, project
//! switch) Windows kills the whole job, grandchildren included. Litebrisk IDE itself is not in the
//! job, so a browser or a new Litebrisk IDE window it opens is unaffected.
//!
//! Elsewhere `adopt` is a no-op: Unix children already get their own process group and are
//! signalled on stop.

use std::process::{Child, Command};

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod sys;

/// A `Command` for `program` that opens no console window.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = Command::new(program);
    no_window(&mut c);
    c
}

/// Keeps `c` from opening a console window (`CREATE_NO_WINDOW` on Windows).
pub fn no_window(c: &mut Command) -> &mut Command {
    sys::no_window(c)
}

/// Put a freshly spawned child into the group.
pub fn adopt(child: &Child) {
    sys::adopt(child)
}

/// Same for a child known only by pid (the ConPTY shell of a terminal).
pub fn adopt_pid(pid: u32) {
    sys::adopt_pid(pid)
}

/// Kill a child and every process it started (`Child::kill` stops only the child, leaving
/// e.g. debugpy's launcher or a console's subprocesses running). The caller holds the
/// child's handle, so its pid cannot have been reused yet. The rest of the tree goes too
/// when the child itself has already exited (a launcher that left its program running).
///
/// On Windows an adopted child has a job of its own and the whole tree ends in one call;
/// for any other child the tree is found by parent pid. Nothing waits for another process,
/// so this is cheap enough for the UI thread.
pub fn kill_tree(child: &mut Child) {
    sys::kill_tree(child);
    let _ = child.kill();
}

/// [`kill_tree`] for a child known only by pid (the ConPTY shell of a terminal). The caller
/// must know the process is still running, or its pid may belong to someone else by now.
pub fn kill_pid_tree(pid: u32) {
    sys::kill_pid_tree(pid);
}

/// Number of live processes in the group (for the memory/handle smoke). `None` where it is
/// not known, or before any child was adopted.
pub fn live_children() -> Option<u32> {
    sys::live_children()
}

/// This process's working set and private bytes, in bytes.
pub fn memory() -> Option<(u64, u64)> {
    sys::memory()
}

/// What this process holds besides memory, for leak checks (`LITEBRISK_IDE_SMOKE_SOAK`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Resources {
    /// Kernel handles (Windows) or open file descriptors (Linux).
    pub handles: u32,
    pub threads: u32,
    /// GDI and USER objects (Windows only; 0 elsewhere).
    pub gdi: u32,
    pub user: u32,
}

/// This process's handles, threads and GUI objects; `None` where they cannot be read.
pub fn resources() -> Option<Resources> {
    sys::resources()
}

type Feed = (std::process::ChildStdin, Vec<u8>);

/// Writer threads waiting for work.
static IDLE_WRITERS: std::sync::Mutex<Vec<std::sync::mpsc::Sender<Feed>>> = std::sync::Mutex::new(Vec::new());

/// Write `data` to a child's stdin from another thread and close it, so the caller can read
/// the child's output meanwhile (a child may answer before it has read everything). The
/// threads are kept and reused: on Windows each thread that starts and exits leaves about
/// 40 KB behind in a GUI process, and a lint per keystroke started one each time.
pub fn feed_stdin(stdin: std::process::ChildStdin, data: Vec<u8>) {
    let mut job = (stdin, data);
    loop {
        let Some(tx) = IDLE_WRITERS.lock().unwrap_or_else(|e| e.into_inner()).pop() else { break };
        match tx.send(job) {
            Ok(()) => return,
            Err(e) => job = e.0,
        }
    }
    let (tx, rx) = std::sync::mpsc::channel::<Feed>();
    let me = tx.clone();
    if tx.send(job).is_err() {
        return;
    }
    let _ = std::thread::Builder::new().name("stdin writer".into()).spawn(move || {
        for (mut stdin, data) in rx {
            use std::io::Write;
            let _ = stdin.write_all(&data);
            drop(stdin);
            IDLE_WRITERS.lock().unwrap_or_else(|e| e.into_inner()).push(me.clone());
        }
    });
}

/// A process on this machine, as the size and memory budget samples it (`cargo xtask budget`).
#[derive(Clone, Debug)]
pub struct ProcessInfo {
    pub pid: u32,
    pub parent: u32,
    /// The executable's file name (`ty.exe`, `ruff`).
    pub name: String,
    /// Bytes; 0 when the process cannot be opened.
    pub working_set: u64,
}

/// Every process the current user can see, with its parent.
pub fn processes() -> Vec<ProcessInfo> {
    sys::processes()
}

/// `pid` and every process it started, directly or not (`pid` itself left out).
pub fn descendants(all: &[ProcessInfo], pid: u32) -> Vec<ProcessInfo> {
    let mut ids = vec![pid];
    let mut out: Vec<ProcessInfo> = Vec::new();
    loop {
        let more: Vec<ProcessInfo> = all.iter().filter(|p| ids.contains(&p.parent) && !ids.contains(&p.pid)).cloned().collect();
        if more.is_empty() {
            return out;
        }
        ids.extend(more.iter().map(|p| p.pid));
        out.extend(more);
    }
}

/// Working set and private bytes of another process, in bytes.
pub fn memory_of(pid: u32) -> Option<(u64, u64)> {
    sys::memory_of(pid)
}

/// When `child` was created, in milliseconds since the Unix epoch (as the system recorded it,
/// so the time spent in the spawn call itself does not count). `None` where it is not known.
pub fn start_unix_ms(child: &Child) -> Option<u64> {
    sys::start_unix_ms(child)
}

/// Whether `pid` has a visible top-level window of its own (`MainWindowHandle` in .NET).
/// Always false where windows are not tracked per process.
pub fn has_window(pid: u32) -> bool {
    sys::has_window(pid)
}

/// Hardens how this process loads libraries, first thing in `main`: on Windows, DLLs come
/// only from System32, the application's folder and folders added on purpose, never from
/// the current folder or `PATH`, which a project or a download can fill. Nothing elsewhere.
pub fn harden_dll_search() {
    sys::harden_dll_search();
}

/// Moves this process's current folder to the application's folder (already searched for
/// its DLLs), out of any project: Windows looks for programs started by bare name
/// (`CreateProcess` without an application name, as ConPTY does) in the current folder of
/// the process that starts them. Child processes still get the project as their own
/// current folder where they ask for it.
pub fn leave_current_dir() {
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(std::path::Path::to_path_buf)) {
        let _ = std::env::set_current_dir(dir);
    }
}

/// The endings a program's file may have where it is looked up on `PATH`: `.exe`, then the
/// `.cmd` and `.bat` launchers npm and others install, on Windows; none elsewhere.
pub const LAUNCHER_EXTS: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat"] } else { &[""] };

/// `name` (with one of [`LAUNCHER_EXTS`]) in a folder of `PATH`.
pub fn on_path(name: &str) -> Option<std::path::PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).flat_map(|d| LAUNCHER_EXTS.iter().map(move |e| d.join(format!("{name}{e}")))).find(|p| p.is_file())
}

/// `file` (a whole file name) in a folder of `PATH`.
fn file_on_path(file: &str) -> Option<std::path::PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(file)).find(|p| p.is_file())
}

/// The `ssh` program: on PATH; on Windows else its built-in OpenSSH, or the one Git for
/// Windows ships.
pub fn ssh_program() -> std::path::PathBuf {
    use std::path::PathBuf;
    let on_path = file_on_path(&format!("ssh{}", std::env::consts::EXE_SUFFIX));
    if !cfg!(windows) {
        return on_path.unwrap_or_else(|| PathBuf::from("ssh"));
    }
    let sys = PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join(r"System32\OpenSSH\ssh.exe");
    let git = || {
        ["ProgramFiles", "ProgramW6432", "LOCALAPPDATA"]
            .iter()
            .filter_map(std::env::var_os)
            .flat_map(|d| [PathBuf::from(&d).join(r"Git\usr\bin\ssh.exe"), PathBuf::from(&d).join(r"Programs\Git\usr\bin\ssh.exe")])
            .find(|p| p.is_file())
    };
    on_path.or_else(|| sys.is_file().then(|| sys.clone())).or_else(git).unwrap_or(sys)
}

/// The `docker` CLI: on PATH, else (on Windows) where Docker Desktop puts it.
pub fn docker_program() -> std::path::PathBuf {
    use std::path::PathBuf;
    let exe = format!("docker{}", std::env::consts::EXE_SUFFIX);
    let desktop = || {
        cfg!(windows)
            .then(|| std::env::var_os("ProgramFiles"))
            .flatten()
            .map(|d| PathBuf::from(d).join(r"Docker\Docker\resources\bin\docker.exe"))
            .filter(|p| p.is_file())
    };
    file_on_path(&exe).or_else(desktop).unwrap_or_else(|| PathBuf::from(exe))
}

#[cfg(test)]
mod tests {
    #[test]
    fn feed_stdin_writes_closes_and_reuses_its_thread() {
        let data: Vec<u8> = (0..20_000).flat_map(|i| format!("line {i}\n").into_bytes()).collect();
        for _ in 0..4 {
            let mut c = if cfg!(windows) { super::command("findstr") } else { super::command("cat") };
            if cfg!(windows) {
                c.arg("^");
            }
            c.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped());
            let mut child = c.spawn().unwrap();
            super::feed_stdin(child.stdin.take().unwrap(), data.clone());
            let out = child.wait_with_output().unwrap();
            assert_eq!(out.stdout.iter().filter(|&&b| b != 13).count(), data.len(), "all of it, then EOF");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert_eq!(super::IDLE_WRITERS.lock().unwrap().len(), 1, "one thread did all four");
    }

    #[test]
    fn resources_count_this_process() {
        let r = super::resources();
        if !cfg!(any(windows, target_os = "linux")) && r.is_none() {
            return;
        }
        let r = r.expect("readable on Windows and Linux");
        assert!(r.handles > 0 && r.threads >= 1, "{r:?}");
        // More threads while 16 are parked (other tests start and end threads meanwhile).
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
        let parked: Vec<_> = (0..16)
            .map(|_| {
                let rx = rx.clone();
                std::thread::spawn(move || {
                    let _ = rx.lock().map(|r| r.recv());
                })
            })
            .collect();
        let during = super::resources().unwrap();
        assert!(during.threads >= r.threads + 8, "{r:?} -> {during:?}");
        drop(tx);
        parked.into_iter().for_each(|t| t.join().unwrap());
    }

    #[test]
    fn adopted_child_is_counted() {
        #[cfg(windows)]
        {
            let mut c = std::process::Command::new("cmd").args(["/C", "ping -n 3 127.0.0.1 >NUL"]).spawn().unwrap();
            super::adopt(&c);
            assert!(super::live_children().unwrap() >= 1);
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    /// The grandchild (ping under cmd) dies too: it holds the stdout pipe, so EOF comes only
    /// once it is gone.
    #[test]
    fn kill_tree_takes_grandchildren() {
        #[cfg(windows)]
        {
            use std::io::Read;
            let mut c = std::process::Command::new("cmd").args(["/C", "ping -n 30 127.0.0.1"]).stdout(std::process::Stdio::piped()).spawn().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(500));
            let mut out = c.stdout.take().unwrap();
            let t = std::time::Instant::now();
            super::kill_tree(&mut c);
            let _ = c.wait();
            let mut sink = Vec::new();
            let _ = out.read_to_end(&mut sink);
            assert!(t.elapsed() < std::time::Duration::from_secs(10), "grandchild survived");
        }
    }

    /// A child that started a grandchild and exited: the grandchild still ends with the tree,
    /// adopted (its own job) or not (found by parent pid).
    #[test]
    fn kill_tree_after_the_child_exited() {
        #[cfg(windows)]
        for adopt in [true, false] {
            use std::io::Read;
            let mut c = std::process::Command::new("cmd").args(["/C", "start /B ping -n 30 127.0.0.1"]).stdout(std::process::Stdio::piped()).spawn().unwrap();
            if adopt {
                super::adopt(&c);
            }
            let _ = c.wait();
            let mut out = c.stdout.take().unwrap();
            let t = std::time::Instant::now();
            super::kill_tree(&mut c);
            let mut sink = Vec::new();
            let _ = out.read_to_end(&mut sink);
            assert!(t.elapsed() < std::time::Duration::from_secs(10), "grandchild survived (adopted: {adopt})");
        }
    }

    #[test]
    fn kill_pid_tree_takes_the_tree() {
        #[cfg(windows)]
        {
            use std::io::Read;
            let mut c = std::process::Command::new("cmd").args(["/C", "ping -n 30 127.0.0.1"]).stdout(std::process::Stdio::piped()).spawn().unwrap();
            super::adopt_pid(c.id());
            std::thread::sleep(std::time::Duration::from_millis(300));
            let mut out = c.stdout.take().unwrap();
            let t = std::time::Instant::now();
            super::kill_pid_tree(c.id());
            let _ = c.wait();
            let mut sink = Vec::new();
            let _ = out.read_to_end(&mut sink);
            assert!(t.elapsed() < std::time::Duration::from_secs(10), "tree survived");
        }
    }

    #[test]
    fn command_runs() {
        let program = if cfg!(windows) { "cmd" } else { "sh" };
        let arg = if cfg!(windows) { "/C" } else { "-c" };
        let out = super::command(program).args([arg, "echo hi"]).output().unwrap();
        assert!(String::from_utf8_lossy(&out.stdout).contains("hi"));
    }

    #[test]
    fn descendants_follow_the_tree() {
        let p = |pid, parent| super::ProcessInfo { pid, parent, name: String::new(), working_set: 0 };
        let all = [p(1, 0), p(2, 1), p(3, 2), p(4, 1), p(5, 9)];
        let mut d: Vec<u32> = super::descendants(&all, 1).iter().map(|p| p.pid).collect();
        d.sort();
        assert_eq!(d, [2, 3, 4]);
        assert!(super::descendants(&all, 5).is_empty());
    }

    #[test]
    fn a_child_is_listed_with_its_memory_and_start() {
        #[cfg(windows)]
        {
            let before = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
            let mut c = std::process::Command::new("cmd").args(["/C", "ping -n 3 127.0.0.1 >NUL"]).spawn().unwrap();
            let all = super::processes();
            let me = std::process::id();
            let kids = super::descendants(&all, me);
            assert!(kids.iter().any(|k| k.pid == c.id() && k.name.eq_ignore_ascii_case("cmd.exe")), "{kids:?}");
            assert!(super::memory_of(c.id()).is_some_and(|(ws, _)| ws > 0));
            let start = super::start_unix_ms(&c).unwrap();
            assert!(start + 1000 >= before && start <= before + 10_000, "{start} vs {before}");
            assert!(!super::has_window(c.id()));
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}
