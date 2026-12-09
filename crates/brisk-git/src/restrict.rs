//! Git in restricted mode (`brisk_platform::trust`). `git_cmd` switches off what the command
//! line can switch off (hooks, fsmonitor, external diff, signature checks, ssh commands, the
//! `ext::` transport, editors). What it cannot are the drivers a repository's own
//! configuration names: `filter.<x>.clean`/`smudge`/`process` run on status, add, diff and
//! checkout, `diff.<x>.textconv`/`command` on diff and blame, `merge.<x>.driver` on merges,
//! `gpg.program` on signed commits. Git has no switch for all of them, so the repository's
//! configuration (and its submodules') is read, which runs nothing, and while it names one
//! of them Brisk runs no git command that could start it. Fetch, pull and push talk to
//! servers through programs the configuration names (`core.sshCommand`, `uploadpack`,
//! credential helpers) and are refused too.

use crate::{GitError, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Commands that reach a remote.
const NETWORK: &[&str] = &["fetch", "pull", "push", "ls-remote", "submodule", "clone", "archive"];

/// Commands that never start a filter, a textconv or a driver, whatever the configuration
/// says: they read refs and configuration only.
const SAFE: &[&str] = &["rev-parse", "config", "for-each-ref", "rev-list", "symbolic-ref", "show-ref", "remote", "init"];

/// The git subcommand in `args`: the first word that is not a `-c key=value` pair or an
/// option.
pub(crate) fn subcommand<'a>(args: &[&'a str]) -> Option<&'a str> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if *a == "-c" || *a == "-C" {
            it.next();
        } else if !a.starts_with('-') {
            return Some(a);
        }
    }
    None
}

/// Whether a configuration key names a program git runs and the command line cannot turn
/// off.
pub(crate) fn names_program(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    let parts: Vec<&str> = key.split('.').collect();
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    match (first, last, parts.len()) {
        ("filter", "clean" | "smudge" | "process", n) if n >= 3 => true,
        ("diff", "textconv" | "command", n) if n >= 3 => true,
        ("merge", "driver", n) if n >= 3 => true,
        ("gpg", "program", _) => true,
        ("trailer", "command" | "cmd", n) if n >= 3 => true,
        ("difftool" | "mergetool", "cmd" | "path", n) if n >= 3 => true,
        _ => false,
    }
}

/// The keys of a `git config --list --show-scope --name-only` listing that name a program,
/// from the repository's own files (scope `local` or `worktree`, including what they
/// include). With `scoped` false the listing has no scope column (`--file`).
pub(crate) fn program_keys(listing: &str, scoped: bool) -> Vec<String> {
    listing
        .lines()
        .filter_map(|l| {
            if !scoped {
                return Some(l.trim());
            }
            let (scope, key) = l.split_once('\t')?;
            matches!(scope, "local" | "worktree").then_some(key.trim())
        })
        .filter(|k| names_program(k))
        .map(str::to_string)
        .collect()
}

/// The key names a `git config --file <f>` command lists (with what the file includes).
fn listing(mut c: Command) -> Option<String> {
    c.args(["--list", "--includes", "--name-only"]);
    brisk_platform::process::no_window(&mut c);
    let out = c.stdin(std::process::Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn plain_git() -> Command {
    let mut c = Command::new("git");
    c.env("GIT_OPTIONAL_LOCKS", "0").env("LC_ALL", "C");
    c
}

/// Submodule repositories of the working tree at `root` whose git folder is `common`:
/// those absorbed into `<common>/modules`, and those with their own `.git` folder at a path
/// `.gitmodules` names.
fn submodule_git_dirs(root: &Path, common: Option<&Path>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(c) = common {
        let mut stack = vec![(c.join("modules"), 0)];
        while let Some((dir, depth)) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if !e.file_type().is_ok_and(|t| t.is_dir()) || v.len() > 500 {
                    continue;
                }
                if p.join("HEAD").is_file() && p.join("config").is_file() {
                    v.push(p.clone());
                }
                if depth < 8 {
                    stack.push((p, depth + 1));
                }
            }
        }
    }
    let gitmodules = root.join(".gitmodules");
    if gitmodules.is_file() {
        let mut c = plain_git();
        c.arg("config").arg("--file").arg(&gitmodules).args(["-z", "--get-regexp", r"^submodule\..*\.path$"]);
        brisk_platform::process::no_window(&mut c);
        if let Ok(out) = c.stdin(std::process::Stdio::null()).output() {
            for entry in String::from_utf8_lossy(&out.stdout).split('\0') {
                let Some((_, path)) = entry.split_once('\n') else { continue };
                let rel = Path::new(path.trim());
                if rel.is_absolute() || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
                    continue;
                }
                let dot = root.join(rel).join(".git");
                if dot.join("HEAD").is_file() {
                    v.push(dot);
                }
            }
        }
    }
    v
}

/// The program-naming keys in the configuration of the repository at `root` and its
/// submodules; `Err` when it cannot be read (then nothing is run either).
pub(crate) fn scan(root: &Path, git_dir: Option<&Path>) -> std::result::Result<Vec<String>, String> {
    let mut c = plain_git();
    c.arg("-C").arg(root).args(["config", "--list", "--show-scope", "--includes", "--name-only"]);
    brisk_platform::process::no_window(&mut c);
    let out = c.stdin(std::process::Stdio::null()).output().map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let mut keys = program_keys(&String::from_utf8_lossy(&out.stdout), true);
    let common = git_dir.map(crate::locate::common_dir);
    for sub in submodule_git_dirs(root, common.as_deref()) {
        for file in ["config", "config.worktree"] {
            let f = sub.join(file);
            if !f.is_file() {
                continue;
            }
            let mut c = plain_git();
            c.arg("config").arg("--file").arg(&f);
            let text = listing(c).ok_or_else(|| format!("cannot read {}", f.display()))?;
            keys.extend(program_keys(&text, false).into_iter().map(|k| format!("{k} (submodule {})", sub.display())));
        }
    }
    Ok(keys)
}

/// How long a scan is reused: git commands come in bursts (a refresh runs several).
const FRESH: Duration = Duration::from_secs(2);

type Scans = HashMap<PathBuf, (Instant, std::result::Result<Vec<String>, String>)>;

static SCANS: Mutex<Option<Scans>> = Mutex::new(None);

fn scan_cached(root: &Path, git_dir: Option<&Path>) -> std::result::Result<Vec<String>, String> {
    if let Some((at, r)) = SCANS.lock().ok().and_then(|m| m.as_ref()?.get(root).cloned()) {
        if at.elapsed() < FRESH {
            return r;
        }
    }
    let r = scan(root, git_dir);
    if let Ok(mut m) = SCANS.lock() {
        m.get_or_insert_with(HashMap::new).insert(root.to_path_buf(), (Instant::now(), r.clone()));
    }
    r
}

/// Why `args` must not run in the repository at `root` while the project is not trusted,
/// or Ok when it may (always, once trusted).
pub(crate) fn check(root: &Path, git_dir: Option<&Path>, args: &[&str]) -> Result<()> {
    if !brisk_platform::trust::restricted() {
        return Ok(());
    }
    let sub = subcommand(args).unwrap_or("");
    if NETWORK.contains(&sub) {
        return Err(GitError(format!("Restricted mode: git {sub} is off until you trust the project")));
    }
    if SAFE.contains(&sub) {
        return Ok(());
    }
    match scan_cached(root, git_dir) {
        Ok(keys) if keys.is_empty() => Ok(()),
        Ok(keys) => Err(GitError(format!(
            "Restricted mode: Git is off because this repository's configuration names programs Git would run ({}). Trust the project to use Git.",
            keys.join(", ")
        ))),
        Err(e) => Err(GitError(format!("Restricted mode: cannot read this repository's configuration, so Git is off ({e})"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_that_name_programs() {
        for k in [
            "filter.lfs.clean",
            "filter.evil.smudge",
            "filter.x.process",
            "filter.a.b.clean",
            "diff.evil.textconv",
            "diff.evil.command",
            "merge.ours.driver",
            "gpg.program",
            "gpg.ssh.program",
            "gpg.x509.program",
            "trailer.sign.command",
            "difftool.x.cmd",
            "mergetool.x.path",
            "Filter.X.Clean",
        ] {
            assert!(names_program(k), "{k}");
        }
        for k in ["filter.lfs.required", "diff.external", "diff.evil.binary", "core.editor", "user.name", "gpg.format", "filter.clean", "diff.textconv"] {
            assert!(!names_program(k), "{k}");
        }
    }

    #[test]
    fn only_the_repository_scopes_count() {
        let listing = "system\tfilter.lfs.clean\nglobal\tfilter.lfs.smudge\nlocal\tcore.bare\nlocal\tfilter.evil.clean\nworktree\tdiff.x.textconv\ncommand\tdiff.y.textconv\n";
        assert_eq!(program_keys(listing, true), vec!["filter.evil.clean".to_string(), "diff.x.textconv".to_string()]);
        assert_eq!(program_keys("core.bare\nmerge.m.driver\n", false), vec!["merge.m.driver".to_string()]);
    }

    #[test]
    fn the_subcommand() {
        assert_eq!(subcommand(&["status", "--porcelain=v2"]), Some("status"));
        assert_eq!(subcommand(&["-c", "rebase.missingCommitsCheck=error", "rebase", "-i"]), Some("rebase"));
        assert_eq!(subcommand(&["--literal-pathspecs", "add", "--pathspec-from-file=-"]), Some("add"));
        assert_eq!(subcommand(&[]), None);
    }
}
