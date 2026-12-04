//! Get from Version Control: `git clone --progress` with its progress lines read as they come,
//! and a cancel that stops git (and its helpers) and removes the half-made folder.

use crate::{git_cmd, GitError, Result};
use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// One progress line of `git clone`: "Receiving objects", 42.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CloneProgress {
    pub phase: String,
    pub percent: Option<u8>,
}

/// A progress line of git's stderr, e.g. `remote: Counting objects:  20% (1/5)` or
/// `Receiving objects:  40% (2/5), 1.2 MiB | 3 MiB/s`.
pub fn parse_progress(line: &str) -> Option<CloneProgress> {
    let line = line.trim();
    let line = line.strip_prefix("remote:").map(str::trim).unwrap_or(line);
    let (phase, rest) = line.split_once(':')?;
    if phase.is_empty() || phase.contains('\'') || phase.starts_with("fatal") || phase.starts_with("error") || phase.starts_with("warning") {
        return None;
    }
    let percent = rest.trim().split_once('%').and_then(|(n, _)| n.trim().parse::<u8>().ok()).map(|p| p.min(100));
    Some(CloneProgress { phase: phase.trim().to_string(), percent })
}

/// The folder name `git clone` would make for `url`: the last path part without `.git`.
pub fn repo_name(url: &str) -> Option<String> {
    let u = url.trim().trim_end_matches(['/', '\\']);
    let u = u.strip_suffix(".git").unwrap_or(u).trim_end_matches(['/', '\\']);
    let last = u.rsplit(['/', '\\', ':']).next()?.trim();
    (!last.is_empty() && last != "." && last != "..").then(|| last.to_string())
}

/// Why `dir` cannot receive a clone, if it cannot: an existing file or a folder with files.
pub fn clone_target_problem(dir: &Path) -> Option<String> {
    if dir.as_os_str().is_empty() {
        return Some("Choose a directory".into());
    }
    if dir.is_file() {
        return Some(format!("{} is a file", dir.display()));
    }
    let has_files = std::fs::read_dir(dir).is_ok_and(|mut it| it.next().is_some());
    has_files.then(|| format!("Directory {} already exists and is not empty", dir.display()))
}

/// git's error output as one readable message; credential failures say how to sign in.
pub fn clone_error(stderr: &str) -> String {
    let lines: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty() && parse_progress(l).is_none()).collect();
    let fatal: Vec<&str> = lines.iter().filter_map(|l| l.strip_prefix("fatal:").or_else(|| l.strip_prefix("error:")).map(str::trim)).collect();
    let text = if fatal.is_empty() { lines.join("\n") } else { fatal.join("\n") };
    let low = text.to_lowercase();
    if low.contains("authentication failed")
        || low.contains("could not read username")
        || low.contains("terminal prompts disabled")
        || low.contains("permission denied (publickey)")
    {
        return format!("Authentication failed: {text}. Sign in to the host first (Git Credential Manager, an SSH key, or gh auth login)");
    }
    if low.contains("repository") && low.contains("not found") || low.contains("does not appear to be a git repository") {
        return format!("Repository not found: {text}");
    }
    if text.is_empty() {
        "git clone failed".into()
    } else {
        text
    }
}

/// Clones `url` into `dir`, calling `progress` with each progress line. Setting `cancel`
/// stops git; the folder is then removed if the clone made it (or emptied if it was an empty
/// folder before).
pub fn clone_repo(url: &str, dir: &Path, cancel: &AtomicBool, mut progress: impl FnMut(&CloneProgress)) -> Result<()> {
    if url.trim().is_empty() {
        return Err(GitError("Enter the repository URL".into()));
    }
    if let Some(p) = clone_target_problem(dir) {
        return Err(GitError(p));
    }
    let existed = dir.is_dir();
    let mut child = git_cmd()
        .args(["clone", "--progress", "--", url.trim()])
        .arg(dir)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| GitError(format!("cannot run git: {e}")))?;
    brisk_platform::process::adopt(&child);
    let mut stderr = child.stderr.take().ok_or_else(|| GitError("cannot read git's output".into()))?;
    // git ends progress updates with '\r', other lines with '\n'.
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let reader = std::thread::spawn(move || {
        let mut all = String::new();
        let mut line = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = stderr.read(&mut buf) {
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if b == b'\r' || b == b'\n' {
                    let l = String::from_utf8_lossy(&line).into_owned();
                    line.clear();
                    if !l.trim().is_empty() {
                        all.push_str(&l);
                        all.push('\n');
                        let _ = tx.send(l);
                    }
                } else {
                    line.push(b);
                }
            }
        }
        all.push_str(&String::from_utf8_lossy(&line));
        all
    });
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            brisk_platform::process::kill_tree(&mut child);
            let _ = child.wait();
            let _ = reader.join();
            remove_partial(dir, existed);
            return Err(GitError("Clone cancelled".into()));
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(l) => {
                if let Some(p) = parse_progress(&l) {
                    progress(&p);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break child.wait()?,
        }
    };
    let all = reader.join().unwrap_or_default();
    if status.success() {
        Ok(())
    } else {
        // git removes what it made on a normal failure; a folder it could not remove stays.
        Err(GitError(clone_error(&all)))
    }
}

/// Removes what a cancelled clone left. git's helpers may hold files for a moment after
/// the kill, so it tries a few times.
fn remove_partial(dir: &Path, existed: bool) {
    for _ in 0..20 {
        let gone = if existed {
            std::fs::read_dir(dir).map(|it| it.flatten().all(|e| remove_entry(&e.path()))).unwrap_or(true)
        } else {
            std::fs::remove_dir_all(dir).is_ok() || !dir.exists()
        };
        if gone {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn remove_entry(p: &Path) -> bool {
    if p.is_dir() {
        std::fs::remove_dir_all(p).is_ok()
    } else {
        std::fs::remove_file(p).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_lines() {
        assert_eq!(parse_progress("remote: Counting objects:  20% (1/5)"), Some(CloneProgress { phase: "Counting objects".into(), percent: Some(20) }));
        assert_eq!(
            parse_progress("Receiving objects:  45% (450/1000), 1.20 MiB | 2.00 MiB/s"),
            Some(CloneProgress { phase: "Receiving objects".into(), percent: Some(45) })
        );
        assert_eq!(parse_progress("Resolving deltas: 100% (3/3), done."), Some(CloneProgress { phase: "Resolving deltas".into(), percent: Some(100) }));
        assert_eq!(parse_progress("remote: Enumerating objects: 5, done."), Some(CloneProgress { phase: "Enumerating objects".into(), percent: None }));
        assert_eq!(parse_progress("Cloning into 'x'..."), None);
        assert_eq!(parse_progress("fatal: repository 'x' does not exist"), None);
    }

    #[test]
    fn names_from_urls() {
        assert_eq!(repo_name("https://github.com/astral-sh/uv.git").as_deref(), Some("uv"));
        assert_eq!(repo_name("https://github.com/astral-sh/uv/").as_deref(), Some("uv"));
        assert_eq!(repo_name("git@github.com:owner/my-repo.git").as_deref(), Some("my-repo"));
        assert_eq!(repo_name(r"C:\repos\Some Project.git").as_deref(), Some("Some Project"));
        assert_eq!(repo_name("  ").as_deref(), None);
    }

    #[test]
    fn errors_read_well() {
        let e = clone_error("Cloning into 'x'...\nfatal: could not read Username for 'https://github.com': terminal prompts disabled\n");
        assert!(e.starts_with("Authentication failed"), "{e}");
        let e = clone_error("Cloning into 'x'...\nremote: Repository not found.\nfatal: repository 'https://github.com/a/b.git/' not found\n");
        assert!(e.starts_with("Repository not found"), "{e}");
    }

    fn sh(dir: &Path, args: &[&str]) {
        let out = git_cmd().arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    /// A bare repository with one commit, in a folder whose name has a space.
    fn bare(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let base = std::env::temp_dir().join(format!("brisk clone {name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        std::fs::create_dir_all(&src).unwrap();
        sh(&src, &["init", "-q", "-b", "main"]);
        sh(&src, &["config", "user.name", "Test"]);
        sh(&src, &["config", "user.email", "test@example.com"]);
        std::fs::write(src.join("hello.py"), "print('hi')\n").unwrap();
        sh(&src, &["add", "-A"]);
        sh(&src, &["commit", "-q", "-m", "first"]);
        sh(&base, &["clone", "-q", "--bare", "src", "remote repo.git"]);
        (base.clone(), base.join("remote repo.git"))
    }

    #[test]
    fn clones_a_local_bare_repository() {
        let (base, url) = bare("local");
        let target = base.join("work dir").join("remote repo");
        clone_repo(&url.to_string_lossy(), &target, &AtomicBool::new(false), |_| {}).unwrap();
        // core.autocrlf may turn the line ending into CRLF on checkout.
        assert_eq!(std::fs::read_to_string(target.join("hello.py")).unwrap().trim_end(), "print('hi')");
        assert!(crate::Repo::discover(&target).is_some());
        // Again into the same folder: refused before git starts.
        let e = clone_repo(&url.to_string_lossy(), &target, &AtomicBool::new(false), |_| {}).unwrap_err();
        assert!(e.0.contains("not empty"), "{e}");
        // An empty folder is fine.
        let empty = base.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        clone_repo(&url.to_string_lossy(), &empty, &AtomicBool::new(false), |_| {}).unwrap();
        assert!(empty.join("hello.py").is_file());
        // A missing repository: git's error, and no folder left behind.
        let missing = base.join("missing");
        let e = clone_repo(&base.join("nope.git").to_string_lossy(), &missing, &AtomicBool::new(false), |_| {}).unwrap_err();
        assert!(!e.0.is_empty());
        assert!(!missing.exists());
    }

    #[test]
    fn cancel_removes_the_folder() {
        let (base, url) = bare("cancel");
        let target = base.join("cancelled");
        let e = clone_repo(&url.to_string_lossy(), &target, &AtomicBool::new(true), |_| {}).unwrap_err();
        assert_eq!(e.0, "Clone cancelled");
        assert!(!target.exists());
        // A folder that was there (empty) stays, empty.
        let kept = base.join("kept");
        std::fs::create_dir_all(&kept).unwrap();
        clone_repo(&url.to_string_lossy(), &kept, &AtomicBool::new(true), |_| {}).unwrap_err();
        assert!(kept.is_dir());
        assert_eq!(std::fs::read_dir(&kept).unwrap().count(), 0);
    }
}
