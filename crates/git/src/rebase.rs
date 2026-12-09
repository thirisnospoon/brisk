//! Interactive rebase (the Log's "Interactively Rebase from Here…"), run without an editor.
//!
//! The dialog prepares the whole todo list. `git rebase -i` gets it through
//! `GIT_SEQUENCE_EDITOR`, a `cp` of the prepared file run by git's own shell, and
//! `GIT_EDITOR=:`, which git treats as "keep the message as it is". New messages (Reword, and
//! the message of a squashed group) are written to files and applied by an `exec git commit
//! --amend -F` line after the group. That line finds its file through `git rev-parse
//! --git-path`, so it also works when the rebase is continued later from a terminal, and no
//! path is ever quoted into the todo list.

use crate::{git_cmd, GitError, Repo, Result};
use std::path::PathBuf;

/// What happens to one commit, as in PyCharm's rebase dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RebaseAction {
    Pick,
    /// Pick with a new message.
    Reword,
    /// Pick, then stop so the commit can be amended.
    Edit,
    /// Meld into the previous commit; the messages are combined.
    Squash,
    /// Meld into the previous commit, dropping this message.
    Fixup,
    Drop,
}

impl RebaseAction {
    pub fn label(self) -> &'static str {
        match self {
            RebaseAction::Pick => "Pick",
            RebaseAction::Reword => "Reword",
            RebaseAction::Edit => "Edit",
            RebaseAction::Squash => "Squash",
            RebaseAction::Fixup => "Fixup",
            RebaseAction::Drop => "Drop",
        }
    }

    /// Melds into the commit above it in the list.
    pub fn melds(self) -> bool {
        matches!(self, RebaseAction::Squash | RebaseAction::Fixup)
    }
}

/// A commit of the range, oldest first.
#[derive(Clone, Debug)]
pub struct RebaseCommit {
    pub hash: String,
    pub subject: String,
    /// The full message.
    pub message: String,
    pub author: String,
    pub time: i64,
    /// Reachable from a remote-tracking branch: rewriting it changes published history.
    pub pushed: bool,
}

impl RebaseCommit {
    pub fn short(&self) -> &str {
        &self.hash[..self.hash.len().min(8)]
    }
}

/// What "Interactively Rebase from Here" works on: the commits from the chosen one to HEAD.
#[derive(Clone, Debug)]
pub struct RebaseRange {
    /// The parent of the oldest commit; `None` when the range starts at the root commit.
    pub base: Option<String>,
    pub commits: Vec<RebaseCommit>,
    /// Tracked files have uncommitted changes (git refuses to rebase over them).
    pub dirty: bool,
    /// The branch being rebased; `None` on a detached HEAD.
    pub branch: Option<String>,
    /// HEAD when the range was read: the rebase does not start if it has moved since.
    pub head: String,
}

/// One line of the prepared todo list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RebaseStep {
    pub hash: String,
    pub action: RebaseAction,
    /// On the first commit of a group (a commit and the squash / fixup lines under it): the
    /// group's final message. `None` keeps what git makes.
    pub message: Option<String>,
}

/// The result of a rebase command that did not fail outright.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RebaseOutcome {
    /// Finished; the text says what happened.
    Done(String),
    /// The repository is left mid-rebase (conflicts, an Edit stop, a failed message step).
    Stopped(String),
}

/// A rebase in progress, for the status bar and the branch widget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RebaseState {
    /// The branch being rebased (`None`: a detached HEAD).
    pub branch: Option<String>,
    /// The step git is at and how many there are (0 when unknown).
    pub step: usize,
    pub total: usize,
}

/// The folder inside the git directory with the prepared todo and the message files.
const WORK_DIR: &str = "litelitebrisk-rebase";
/// More commits than this make the list unusable; pick a newer commit.
pub const MAX_COMMITS: usize = 500;

/// The todo list for `steps` and the message files it reads, as (file name, text). Errors
/// name what makes the list impossible (squashing into nothing).
pub fn rebase_todo(steps: &[RebaseStep]) -> Result<(String, Vec<(String, String)>)> {
    if steps.is_empty() {
        return Err(GitError("There are no commits to rebase".into()));
    }
    let mut todo = String::new();
    let mut files = Vec::new();
    // The message of the open group, written after its last line.
    let mut pending: Option<String> = None;
    let mut seen_kept = false;
    let flush = |todo: &mut String, files: &mut Vec<(String, String)>, pending: &mut Option<String>| {
        if let Some(text) = pending.take() {
            let name = format!("msg-{}.txt", files.len() + 1);
            // `--allow-empty`: a group that ends up empty still gets its message, as git's
            // own reword would; the path is resolved by git, never quoted here.
            todo.push_str(&format!(
                "exec git commit --amend --allow-empty --quiet --cleanup=whitespace -F \"$(git rev-parse --git-path {WORK_DIR}/{name})\"\n"
            ));
            files.push((name, text));
        }
    };
    for s in steps {
        if s.hash.is_empty() || !s.hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(GitError(format!("Not a commit hash: {:?}", s.hash)));
        }
        match s.action {
            RebaseAction::Drop => {
                todo.push_str(&format!("drop {}\n", s.hash));
                continue;
            }
            a if a.melds() => {
                if !seen_kept {
                    return Err(GitError(format!(
                        "{} {} has no earlier commit to meld into: the first commit kept cannot be squashed or fixed up",
                        a.label(),
                        &s.hash[..s.hash.len().min(8)]
                    )));
                }
                let word = if a == RebaseAction::Squash { "squash" } else { "fixup" };
                todo.push_str(&format!("{word} {}\n", s.hash));
            }
            a => {
                flush(&mut todo, &mut files, &mut pending);
                seen_kept = true;
                let word = if a == RebaseAction::Edit { "edit" } else { "pick" };
                todo.push_str(&format!("{word} {}\n", s.hash));
            }
        }
        if let Some(m) = &s.message {
            if m.trim().is_empty() {
                return Err(GitError(format!("The message of {} is empty", &s.hash[..s.hash.len().min(8)])));
            }
            let text = if m.ends_with('\n') { m.clone() } else { format!("{m}\n") };
            pending = Some(text);
        }
    }
    flush(&mut todo, &mut files, &mut pending);
    Ok((todo, files))
}

/// The message a squashed group gets by default: each message in order, Fixup ones left out.
pub fn combined_message(messages: &[(&str, RebaseAction)]) -> String {
    messages.iter().filter(|(_, a)| *a != RebaseAction::Fixup && *a != RebaseAction::Drop).map(|(m, _)| m.trim_end()).collect::<Vec<_>>().join("\n\n")
}

/// `p` for git's shell: forward slashes (MSYS `cp` takes `C:/x`).
fn sh_path(p: &std::path::Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

impl Repo {
    /// The git directory (per worktree), without starting git when it is known.
    pub(crate) fn rebase_git_dir(&self) -> Option<PathBuf> {
        self.git_dir.clone().or_else(|| self.git(&["rev-parse", "--absolute-git-dir"]).ok().map(|s| PathBuf::from(s.trim())))
    }

    /// A rebase is in progress (stopped on a conflict, an Edit, or a failed step). Reads two
    /// small files; no git process.
    pub fn rebase_state(&self) -> Option<RebaseState> {
        let d = self.rebase_git_dir()?;
        let (dir, step, total) = if d.join("rebase-merge").is_dir() {
            (d.join("rebase-merge"), "msgnum", "end")
        } else if d.join("rebase-apply").is_dir() && !d.join("rebase-apply").join("applying").exists() {
            (d.join("rebase-apply"), "next", "last")
        } else {
            return None;
        };
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).ok().map(|s| s.trim().to_string());
        let num = |f: &str| read(f).and_then(|s| s.parse().ok()).unwrap_or(0);
        let branch = read("head-name").and_then(|h| h.strip_prefix("refs/heads/").map(str::to_string));
        Some(RebaseState { branch, step: num(step), total: num(total) })
    }

    /// The commits from `from` to HEAD for the rebase dialog, oldest first. Refuses a commit
    /// that is not on the current branch, a range with merge commits, a rebase already in
    /// progress, and very long ranges.
    pub fn rebase_range(&self, from: &str) -> Result<RebaseRange> {
        if self.rebase_state().is_some() {
            return Err(GitError("A rebase is already in progress: continue or abort it first".into()));
        }
        if self.pending_operation().is_some() {
            return Err(GitError("A merge, cherry-pick or revert is in progress: finish or abort it first".into()));
        }
        if !self.run(&["merge-base", "--is-ancestor", from, "HEAD"])?.status.success() {
            return Err(GitError("The commit is not in the history of the current branch".into()));
        }
        let parent = self.git(&["rev-parse", "-q", "--verify", &format!("{from}^")]).ok().map(|s| s.trim().to_string());
        // One HEAD for everything read here, and for the check at Start.
        let head = self.git(&["rev-parse", "HEAD"])?.trim().to_string();
        let range = match &parent {
            Some(p) => format!("{p}..{head}"),
            None => head.clone(),
        };
        let merges = self.git(&["rev-list", "--merges", "--count", &range])?;
        if merges.trim() != "0" {
            return Err(GitError("The commits contain a merge commit; interactive rebase of merges is not supported".into()));
        }
        let count: usize = self.git(&["rev-list", "--count", &range])?.trim().parse().unwrap_or(0);
        if count > MAX_COMMITS {
            return Err(GitError(format!("{count} commits are too many to rebase interactively; choose a more recent commit")));
        }
        let out = self.git(&["log", "--reverse", "--format=%H%x1f%an%x1f%at%x1f%s%x1f%B%x1e", &range])?;
        let unpushed: std::collections::HashSet<String> = self.git(&["rev-list", &range, "--not", "--remotes"])?.lines().map(str::to_string).collect();
        let commits = out
            .split('\x1e')
            .filter_map(|rec| {
                let f: Vec<&str> = rec.trim_start_matches(['\n', '\r']).splitn(5, '\x1f').collect();
                if f.len() < 5 {
                    return None;
                }
                Some(RebaseCommit {
                    hash: f[0].to_string(),
                    author: f[1].to_string(),
                    time: f[2].parse().unwrap_or(0),
                    subject: f[3].to_string(),
                    message: f[4].trim_end().to_string(),
                    pushed: !unpushed.contains(f[0]),
                })
            })
            .collect();
        let dirty = !self.git(&["status", "--porcelain", "--untracked-files=no"])?.trim().is_empty();
        let branch = self.git(&["symbolic-ref", "-q", "--short", "HEAD"]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        Ok(RebaseRange { base: parent, commits, dirty, branch, head })
    }

    /// Runs the prepared rebase. `autostash` stashes uncommitted changes first and puts them
    /// back at the end (`--autostash`). `head` and `branch` are what the steps were prepared
    /// from ([`RebaseRange`]): if HEAD or the branch moved since, the rebase does not start,
    /// as the steps would leave out the new commits or rewrite another branch.
    pub fn rebase_interactive(&self, base: Option<&str>, head: &str, branch: Option<&str>, steps: &[RebaseStep], autostash: bool) -> Result<RebaseOutcome> {
        let (todo, files) = rebase_todo(steps)?;
        if self.rebase_state().is_some() {
            return Err(GitError("A rebase is already in progress: continue or abort it first".into()));
        }
        let now_branch = self.git(&["symbolic-ref", "-q", "--short", "HEAD"]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if now_branch.as_deref() != branch {
            let name = |b: Option<&str>| b.map_or_else(|| "a detached HEAD".to_string(), |b| format!("branch {b}"));
            return Err(GitError(format!(
                "The rebase was prepared on {}, but {} is checked out now: open Interactively Rebase from Here again",
                name(branch),
                name(now_branch.as_deref())
            )));
        }
        let now_head = self.git(&["rev-parse", "-q", "--verify", "HEAD"]).map(|s| s.trim().to_string()).unwrap_or_default();
        if now_head != head {
            return Err(GitError(
                "HEAD has moved since the rebase was prepared (a new commit, a reset or a pull): open Interactively Rebase from Here again".into(),
            ));
        }
        let git_dir = self.rebase_git_dir().ok_or_else(|| GitError("Cannot find the git directory".into()))?;
        let work = git_dir.join(WORK_DIR);
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work).map_err(|e| GitError(format!("Cannot write {}: {e}", work.display())))?;
        let todo_path = work.join("todo.txt");
        let write = |p: PathBuf, text: &str| std::fs::write(&p, text).map_err(|e| GitError(format!("Cannot write {}: {e}", p.display())));
        write(todo_path.clone(), &todo)?;
        for (name, text) in &files {
            write(work.join(name), text)?;
        }
        // A commit of the range missing from the todo stops the rebase instead of being
        // dropped without a word (git's default is `ignore`); dropped commits have `drop` lines.
        let mut args = vec!["-c", "rebase.missingCommitsCheck=error", "rebase", "-i"];
        if autostash {
            args.push("--autostash");
        }
        match base {
            Some(b) => args.push(b),
            None => args.push("--root"),
        }
        self.allowed(&args)?;
        let out = git_cmd()
            .arg("-C")
            .arg(self.root())
            .args(&args)
            .env("LITEBRISK_IDE_REBASE_TODO", sh_path(&todo_path))
            .env("GIT_SEQUENCE_EDITOR", "cp \"$LITEBRISK_IDE_REBASE_TODO\"")
            .env("GIT_EDITOR", ":")
            .output()?;
        // A commit came in between the check above and git reading HEAD: nothing has been
        // replayed yet, so put the branch back as it was.
        if self.rebase_state().is_some() && String::from_utf8_lossy(&out.stderr).contains("may have been dropped") {
            let _ = self.git(&["rebase", "--abort"]);
            return Err(GitError("HEAD has moved since the rebase was prepared: open Interactively Rebase from Here again".into()));
        }
        let kept = steps.iter().filter(|s| s.action != RebaseAction::Drop).count();
        let melded = steps.iter().filter(|s| s.action.melds()).count();
        self.after_rebase_step(out, || {
            let mut parts = vec![format!("Rebased {} commit{}", kept - melded, if kept - melded == 1 { "" } else { "s" })];
            if melded > 0 {
                parts.push(format!("{melded} melded"));
            }
            let dropped = steps.len() - kept;
            if dropped > 0 {
                parts.push(format!("{dropped} dropped"));
            }
            parts.join(", ")
        })
    }

    /// Continue Rebase: after resolving conflicts or amending at an Edit stop.
    pub fn rebase_continue(&self) -> Result<RebaseOutcome> {
        self.rebase_command("--continue")
    }

    /// Skip Commit: drop the commit the rebase stopped on and go on.
    pub fn rebase_skip(&self) -> Result<RebaseOutcome> {
        self.rebase_command("--skip")
    }

    /// Abort Rebase: back to the branch as it was before.
    pub fn rebase_abort(&self) -> Result<String> {
        if self.rebase_state().is_none() {
            return Err(GitError("No rebase is in progress".into()));
        }
        self.git(&["rebase", "--abort"])?;
        Ok("Rebase aborted".into())
    }

    fn rebase_command(&self, flag: &str) -> Result<RebaseOutcome> {
        if self.rebase_state().is_none() {
            return Err(GitError("No rebase is in progress".into()));
        }
        self.allowed(&["rebase", flag])?;
        let out = git_cmd().arg("-C").arg(self.root()).args(["rebase", flag]).env("GIT_EDITOR", ":").output()?;
        self.after_rebase_step(out, || "Rebase finished".into())
    }

    /// Reads where a rebase command left the repository: finished, stopped (and why), or
    /// failed without starting.
    fn after_rebase_step(&self, out: std::process::Output, done: impl FnOnce() -> String) -> Result<RebaseOutcome> {
        let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
        let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
        let Some(state) = self.rebase_state() else {
            if out.status.success() {
                return Ok(RebaseOutcome::Done(done()));
            }
            let err = if stderr.is_empty() { stdout } else { stderr };
            return Err(GitError(err.lines().filter(|l| !l.starts_with("hint:")).collect::<Vec<_>>().join("\n")));
        };
        let at = if state.total > 0 { format!(" at {}/{}", state.step, state.total) } else { String::new() };
        let conflicts = self.conflicts().map(|c| c.len()).unwrap_or(0);
        let msg = if conflicts > 0 {
            format!("Rebase stopped{at} on conflicts in {conflicts} file(s): resolve them, then Continue Rebase")
        } else if out.status.success() {
            let head = self.git(&["rev-parse", "--short", "HEAD"]).map(|s| s.trim().to_string()).unwrap_or_default();
            format!("Rebase stopped{at} at {head} for editing: amend the commit, then Continue Rebase")
        } else {
            let why =
                stderr.lines().chain(stdout.lines()).find(|l| !l.trim().is_empty() && !l.starts_with("hint:")).unwrap_or("git stopped").trim().to_string();
            format!("Rebase stopped{at}: {why}")
        };
        Ok(RebaseOutcome::Stopped(msg))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn sh(dir: &Path, args: &[&str]) -> String {
        let out = git_cmd().arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// A repository in a folder with a space in its name, with commits `c1`..`cN`, each
    /// adding the file `f<i>.txt`. Returns the hashes, oldest first.
    fn repo_with(name: &str, n: usize) -> (PathBuf, Repo, Vec<String>) {
        let d = std::env::temp_dir().join(format!("litebrisk rebase {name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        sh(&d, &["init", "-q", "-b", "main"]);
        sh(&d, &["config", "user.name", "Test"]);
        sh(&d, &["config", "user.email", "test@example.com"]);
        sh(&d, &["config", "core.autocrlf", "false"]);
        let mut hashes = Vec::new();
        for i in 1..=n {
            std::fs::write(d.join(format!("f{i}.txt")), format!("{i}\n")).unwrap();
            sh(&d, &["add", "-A"]);
            sh(&d, &["commit", "-q", "-m", &format!("c{i}"), "-m", &format!("body {i}")]);
            hashes.push(sh(&d, &["rev-parse", "HEAD"]));
        }
        let repo = Repo::discover(&d).unwrap();
        (d, repo, hashes)
    }

    fn subjects(d: &Path) -> Vec<String> {
        sh(d, &["log", "--format=%s"]).lines().map(str::to_string).collect()
    }

    fn step(hash: &str, action: RebaseAction) -> RebaseStep {
        RebaseStep { hash: hash.to_string(), action, message: None }
    }

    /// The rebase as the dialog starts it: prepared on the current HEAD of `main`.
    fn start(repo: &Repo, base: Option<&str>, steps: &[RebaseStep], autostash: bool) -> Result<RebaseOutcome> {
        let head = repo.git(&["rev-parse", "HEAD"]).unwrap();
        repo.rebase_interactive(base, head.trim(), Some("main"), steps, autostash)
    }

    #[test]
    fn refuses_to_start_when_head_or_branch_moved() {
        let (d, repo, h) = repo_with("moved", 3);
        let range = repo.rebase_range(&h[1]).unwrap();
        assert_eq!(range.head, h[2]);
        let steps: Vec<RebaseStep> = range.commits.iter().rev().map(|c| step(&c.hash, RebaseAction::Pick)).collect();
        let run = |r: &RebaseRange| repo.rebase_interactive(r.base.as_deref(), &r.head, r.branch.as_deref(), &steps, false);

        // A commit made while the dialog is open would be left out of the todo.
        std::fs::write(d.join("late.txt"), "late\n").unwrap();
        sh(&d, &["add", "late.txt"]);
        sh(&d, &["commit", "-q", "-m", "late"]);
        let e = run(&range).unwrap_err();
        assert!(e.0.contains("HEAD has moved"), "{e}");
        assert_eq!(subjects(&d), ["late", "c3", "c2", "c1"]);
        assert!(repo.rebase_state().is_none());
        let main = sh(&d, &["rev-parse", "main"]);

        // Another branch checked out meanwhile (at the very commit HEAD was) is not rewritten.
        sh(&d, &["switch", "-q", "-c", "other", &h[2]]);
        let e = run(&range).unwrap_err();
        assert!(e.0.contains("branch main") && e.0.contains("branch other"), "{e}");
        assert_eq!(subjects(&d), ["c3", "c2", "c1"]);
        assert_eq!(sh(&d, &["rev-parse", "main"]), main);
        assert!(repo.rebase_state().is_none());
    }

    #[test]
    fn a_commit_missing_from_the_todo_is_not_dropped() {
        let (d, repo, h) = repo_with("missing", 4);
        let before = sh(&d, &["rev-parse", "HEAD"]);
        // c4 is in the range but has no line: git must not drop it.
        let e = start(&repo, Some(&h[0]), &[step(&h[2], RebaseAction::Pick), step(&h[1], RebaseAction::Pick)], false).unwrap_err();
        assert!(e.0.contains("HEAD has moved"), "{e}");
        assert!(repo.rebase_state().is_none());
        assert_eq!(sh(&d, &["rev-parse", "main"]), before);
        assert_eq!(subjects(&d), ["c4", "c3", "c2", "c1"]);
    }

    #[test]
    fn todo_lines() {
        let steps = vec![
            step("aaa1", RebaseAction::Pick),
            RebaseStep { hash: "bbb2".into(), action: RebaseAction::Reword, message: Some("new b".into()) },
            step("ccc3", RebaseAction::Drop),
            RebaseStep { hash: "ddd4".into(), action: RebaseAction::Edit, message: Some("d and e".into()) },
            step("eee5", RebaseAction::Squash),
            step("fff6", RebaseAction::Fixup),
            step("aaa7", RebaseAction::Pick),
        ];
        let (todo, files) = rebase_todo(&steps).unwrap();
        let words: Vec<String> = todo.lines().map(|l| l.split(' ').take(2).collect::<Vec<_>>().join(" ")).collect();
        assert_eq!(words, ["pick aaa1", "pick bbb2", "drop ccc3", "exec git", "edit ddd4", "squash eee5", "fixup fff6", "exec git", "pick aaa7"]);
        assert!(todo.contains("--git-path litelitebrisk-rebase/msg-1.txt"), "{todo}");
        assert_eq!(files, vec![("msg-1.txt".to_string(), "new b\n".to_string()), ("msg-2.txt".to_string(), "d and e\n".to_string())]);

        // Nothing kept above a squash: there is nothing to meld into.
        let e = rebase_todo(&[step("aaa1", RebaseAction::Drop), step("bbb2", RebaseAction::Fixup)]).unwrap_err();
        assert!(e.0.contains("cannot be squashed"), "{e}");
        let e = rebase_todo(&[RebaseStep { hash: "aaa1".into(), action: RebaseAction::Reword, message: Some(" \n".into()) }]).unwrap_err();
        assert!(e.0.contains("empty"), "{e}");
        assert!(rebase_todo(&[step("not a hash", RebaseAction::Pick)]).is_err());
        assert!(rebase_todo(&[]).is_err());
    }

    #[test]
    fn combined_messages_skip_fixups() {
        let m = combined_message(&[("a\n\nbody\n", RebaseAction::Pick), ("b", RebaseAction::Squash), ("c", RebaseAction::Fixup)]);
        assert_eq!(m, "a\n\nbody\n\nb");
    }

    #[test]
    fn range_reports_pushed_dirty_and_refuses_merges() {
        let (d, repo, h) = repo_with("range", 4);
        // c2 is on the remote: c2 and older are pushed.
        sh(&d, &["update-ref", "refs/remotes/origin/main", &h[1]]);
        let r = repo.rebase_range(&h[1]).unwrap();
        assert_eq!(r.base.as_deref(), Some(h[0].as_str()));
        assert_eq!(r.commits.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(), ["c2", "c3", "c4"]);
        assert_eq!(r.commits.iter().map(|c| c.pushed).collect::<Vec<_>>(), [true, false, false]);
        assert_eq!(r.commits[0].message, "c2\n\nbody 2");
        assert_eq!(r.branch.as_deref(), Some("main"));
        assert!(!r.dirty);
        std::fs::write(d.join("f1.txt"), "changed\n").unwrap();
        assert!(repo.rebase_range(&h[1]).unwrap().dirty);
        // An untracked file does not count.
        sh(&d, &["checkout", "--", "f1.txt"]);
        std::fs::write(d.join("new.txt"), "x\n").unwrap();
        assert!(!repo.rebase_range(&h[1]).unwrap().dirty);
        // The root commit: no base.
        assert_eq!(repo.rebase_range(&h[0]).unwrap().base, None);

        // A merge in the range is refused.
        sh(&d, &["switch", "-q", "-c", "side", &h[1]]);
        std::fs::write(d.join("side.txt"), "s\n").unwrap();
        sh(&d, &["add", "side.txt"]);
        sh(&d, &["commit", "-q", "-m", "side"]);
        sh(&d, &["switch", "-q", "main"]);
        sh(&d, &["merge", "-q", "--no-edit", "side"]);
        let e = repo.rebase_range(&h[1]).unwrap_err();
        assert!(e.0.contains("merge commit"), "{e}");
        // A commit of another branch is not "from here".
        sh(&d, &["switch", "-q", "-c", "other", &h[0]]);
        let e = repo.rebase_range(&h[3]).unwrap_err();
        assert!(e.0.contains("not in the history"), "{e}");
    }

    #[test]
    fn reorder_and_drop() {
        let (d, repo, h) = repo_with("reorder", 4);
        let steps = vec![step(&h[3], RebaseAction::Pick), step(&h[2], RebaseAction::Drop), step(&h[1], RebaseAction::Pick)];
        let out = start(&repo, Some(&h[0]), &steps, false).unwrap();
        assert_eq!(out, RebaseOutcome::Done("Rebased 2 commits, 1 dropped".into()));
        assert_eq!(subjects(&d), ["c2", "c4", "c1"]);
        assert!(!d.join("f3.txt").exists());
        assert!(repo.rebase_state().is_none());
    }

    #[test]
    fn squash_with_message_and_reword() {
        let (d, repo, h) = repo_with("squash", 4);
        let steps = vec![
            RebaseStep { hash: h[1].clone(), action: RebaseAction::Pick, message: Some("c2 and c3\n\nmelded".into()) },
            step(&h[2], RebaseAction::Squash),
            RebaseStep { hash: h[3].clone(), action: RebaseAction::Reword, message: Some("fourth, reworded\n\n# not a comment".into()) },
        ];
        let out = start(&repo, Some(&h[0]), &steps, false).unwrap();
        assert_eq!(out, RebaseOutcome::Done("Rebased 2 commits, 1 melded".into()));
        assert_eq!(subjects(&d), ["fourth, reworded", "c2 and c3", "c1"]);
        assert_eq!(sh(&d, &["log", "-1", "--format=%B", "HEAD~1"]), "c2 and c3\n\nmelded");
        assert_eq!(sh(&d, &["log", "-1", "--format=%B", "HEAD"]), "fourth, reworded\n\n# not a comment");
        assert_eq!(sh(&d, &["show", "--format=", "--name-only", "HEAD~1"]).lines().collect::<Vec<_>>(), ["f2.txt", "f3.txt"]);
        // The author stays.
        assert_eq!(sh(&d, &["log", "-1", "--format=%an", "HEAD"]), "Test");
    }

    #[test]
    fn fixup_keeps_the_first_message_and_root_reword() {
        let (d, repo, h) = repo_with("root", 3);
        let steps = vec![
            RebaseStep { hash: h[0].clone(), action: RebaseAction::Reword, message: Some("first".into()) },
            step(&h[1], RebaseAction::Fixup),
            step(&h[2], RebaseAction::Pick),
        ];
        start(&repo, None, &steps, false).unwrap();
        assert_eq!(subjects(&d), ["c3", "first"]);
        let (d, repo, h) = repo_with("fixup", 3);
        start(&repo, Some(&h[0]), &[step(&h[1], RebaseAction::Pick), step(&h[2], RebaseAction::Fixup)], false).unwrap();
        assert_eq!(subjects(&d), ["c2", "c1"]);
        assert_eq!(sh(&d, &["log", "-1", "--format=%B"]), "c2\n\nbody 2");
    }

    #[test]
    fn edit_stops_then_continues() {
        let (d, repo, h) = repo_with("edit", 3);
        let out = start(&repo, Some(&h[0]), &[step(&h[1], RebaseAction::Edit), step(&h[2], RebaseAction::Pick)], false).unwrap();
        match out {
            RebaseOutcome::Stopped(m) => assert!(m.contains("for editing"), "{m}"),
            o => panic!("{o:?}"),
        }
        let st = repo.rebase_state().unwrap();
        assert_eq!(st.branch.as_deref(), Some("main"));
        assert_eq!((st.step, st.total), (1, 2));
        // Amend at the stop, then go on.
        std::fs::write(d.join("f2.txt"), "amended\n").unwrap();
        sh(&d, &["commit", "-q", "-a", "--amend", "--no-edit"]);
        assert_eq!(repo.rebase_continue().unwrap(), RebaseOutcome::Done("Rebase finished".into()));
        assert!(repo.rebase_state().is_none());
        assert_eq!(subjects(&d), ["c3", "c2", "c1"]);
        assert_eq!(std::fs::read_to_string(d.join("f2.txt")).unwrap(), "amended\n");
    }

    /// Splitting a commit at an edit stop: part of a file is committed, the rest stays a
    /// local change, and the rebase goes on.
    #[test]
    fn partial_commit_at_an_edit_stop() {
        use crate::{hunk_key, line_key};
        let (d, repo, h) = repo_with("edit-partial", 3);
        let out = start(&repo, Some(&h[0]), &[step(&h[1], RebaseAction::Edit), step(&h[2], RebaseAction::Pick)], false).unwrap();
        assert!(matches!(out, RebaseOutcome::Stopped(_)), "{out:?}");
        std::fs::write(d.join("split.txt"), "a\nb\n").unwrap();
        let k = hunk_key(&(0..0), ["a", "b"]);
        let partial = vec![("split.txt".to_string(), std::collections::HashSet::from([line_key(&k, false, 1)]))];
        repo.commit_partial("split, first part", &[], &partial, false).unwrap();
        assert_eq!(repo.file_at("HEAD", "split.txt").unwrap().as_deref(), Some("a\n"));
        assert_eq!(std::fs::read_to_string(d.join("split.txt")).unwrap(), "a\nb\n");
        sh(&d, &["commit", "-q", "-a", "-m", "split, second part"]);
        assert_eq!(repo.rebase_continue().unwrap(), RebaseOutcome::Done("Rebase finished".into()));
        assert_eq!(subjects(&d), ["c3", "split, second part", "split, first part", "c2", "c1"]);
    }

    #[test]
    fn conflict_stops_then_aborts_or_skips() {
        let (d, repo, h) = repo_with("conflict", 1);
        let mut h = h;
        for (i, text) in ["one\n", "two\n"].iter().enumerate() {
            std::fs::write(d.join("a.txt"), text).unwrap();
            sh(&d, &["add", "a.txt"]);
            sh(&d, &["commit", "-q", "-m", &format!("a{}", i + 1)]);
            h.push(sh(&d, &["rev-parse", "HEAD"]));
        }
        let before = sh(&d, &["rev-parse", "HEAD"]);
        // a2 before a1: a2 changes a file a1 has not added yet.
        let steps = [step(&h[2], RebaseAction::Pick), step(&h[1], RebaseAction::Pick)];
        match start(&repo, Some(&h[0]), &steps, false).unwrap() {
            RebaseOutcome::Stopped(m) => assert!(m.contains("conflicts in 1 file"), "{m}"),
            o => panic!("{o:?}"),
        }
        assert!(repo.rebase_state().is_some());
        assert_eq!(repo.conflicts().unwrap(), ["a.txt"]);
        // A commit in part would be made from HEAD, past the conflicts.
        let e = repo.commit_partial("x", &[], &[("a.txt".to_string(), Default::default())], false).unwrap_err();
        assert!(e.0.contains("resolve them"), "{e}");
        // Continue with the conflict unresolved changes nothing.
        let _ = repo.rebase_continue();
        assert!(repo.rebase_state().is_some());
        assert_eq!(repo.rebase_abort().unwrap(), "Rebase aborted");
        assert!(repo.rebase_state().is_none());
        assert_eq!(sh(&d, &["rev-parse", "HEAD"]), before);
        assert_eq!(sh(&d, &["symbolic-ref", "--short", "HEAD"]), "main");
        assert!(repo.rebase_abort().is_err());

        // The same stop, then Skip Commit drops a2.
        start(&repo, Some(&h[0]), &steps, false).unwrap();
        let out = repo.rebase_skip().unwrap();
        assert!(matches!(out, RebaseOutcome::Done(_)), "{out:?}");
        assert_eq!(subjects(&d), ["a1", "c1"]);
    }

    #[test]
    fn autostash_keeps_local_changes() {
        let (d, repo, h) = repo_with("autostash", 3);
        std::fs::write(d.join("f1.txt"), "local\n").unwrap();
        let steps = [step(&h[2], RebaseAction::Pick), step(&h[1], RebaseAction::Pick)];
        assert!(start(&repo, Some(&h[0]), &steps, false).is_err());
        assert!(repo.rebase_state().is_none());
        start(&repo, Some(&h[0]), &steps, true).unwrap();
        assert_eq!(subjects(&d), ["c2", "c3", "c1"]);
        assert_eq!(std::fs::read_to_string(d.join("f1.txt")).unwrap(), "local\n");
    }
}
