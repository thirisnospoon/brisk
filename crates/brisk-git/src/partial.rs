//! Partial commit (PyCharm: the checkboxes on the changes of a diff in the Commit window).
//! Each change block (hunk) can be left out of the commit, and so can single lines of it.
//! The commit is built in a temporary index: HEAD, plus the whole files, plus each partial
//! file as HEAD with just its included changes applied. The working tree and the real index
//! are not touched (except that the committed paths are reset to the new HEAD there), so the
//! excluded changes stay as local changes and other staged files stay staged.
//!
//! What is left out is a set of keys per file: [`hunk_key`] leaves out a whole hunk,
//! [`line_key`] one line of it (a removed base line stays, an added line stays out).

use crate::{git_cmd, GitError, Repo, Result};
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::PathBuf;
use std::process::Stdio;

/// The changed stretches of `current` against `base` as (base lines, current lines), with
/// touching changes merged (one block of the diff window).
pub fn hunks(base: &str, current: &str) -> Vec<(Range<usize>, Range<usize>)> {
    let mut out: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    for c in crate::diff::line_changes(base, current) {
        match out.last_mut() {
            Some((b, n)) if b.end == c.base.start && n.end == c.lines.start => {
                b.end = c.base.end;
                n.end = c.lines.end;
            }
            _ => out.push((c.base, c.lines)),
        }
    }
    out
}

/// A hunk's identity while the file is edited elsewhere: its base lines and its new text.
pub fn hunk_key<'a>(base: &Range<usize>, lines: impl IntoIterator<Item = &'a str>) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for l in lines {
        l.trim_end_matches(['\n', '\r']).hash(&mut h);
    }
    format!("{}:{}:{:x}", base.start, base.end, h.finish())
}

/// The key of line `i` of hunk `hunk` (counted from the hunk's first line): a base line
/// (`old`, a removal) or a current one (an addition).
pub fn line_key(hunk: &str, old: bool, i: usize) -> String {
    format!("{hunk}/{}{i}", if old { '-' } else { '+' })
}

/// Whether line `i` of a hunk is left out of the commit (the whole hunk, or just the line).
pub fn line_excluded(excluded: &HashSet<String>, hunk: &str, old: bool, i: usize) -> bool {
    excluded.contains(hunk) || excluded.contains(&line_key(hunk, old, i))
}

/// A hunk's checkbox: `Some(true)` all of it goes into the commit, `Some(false)` none of it,
/// `None` some of its lines. `old_n` / `new_n`: its base and current line counts.
pub fn hunk_state(excluded: &HashSet<String>, hunk: &str, old_n: usize, new_n: usize) -> Option<bool> {
    if excluded.contains(hunk) {
        return Some(false);
    }
    let out = (0..old_n).filter(|&i| excluded.contains(&line_key(hunk, true, i))).count()
        + (0..new_n).filter(|&i| excluded.contains(&line_key(hunk, false, i))).count();
    match out {
        0 => Some(true),
        n if n == old_n + new_n => Some(false),
        _ => None,
    }
}

/// Include a whole hunk into the commit, or leave all of it out.
pub fn set_hunk(excluded: &mut HashSet<String>, hunk: &str, old_n: usize, new_n: usize, include: bool) {
    for i in 0..old_n {
        excluded.remove(&line_key(hunk, true, i));
    }
    for i in 0..new_n {
        excluded.remove(&line_key(hunk, false, i));
    }
    if include {
        excluded.remove(hunk);
    } else {
        excluded.insert(hunk.to_string());
    }
}

/// Flip one line of a hunk. A hunk with every line left out is stored as the hunk's key, so
/// its checkbox and the line boxes agree whichever way it was reached.
pub fn toggle_line(excluded: &mut HashSet<String>, hunk: &str, old_n: usize, new_n: usize, old: bool, i: usize) {
    let whole = excluded.remove(hunk);
    if whole {
        excluded.extend((0..old_n).map(|j| line_key(hunk, true, j)));
        excluded.extend((0..new_n).map(|j| line_key(hunk, false, j)));
    }
    let k = line_key(hunk, old, i);
    if !excluded.remove(&k) {
        excluded.insert(k);
    }
    if hunk_state(excluded, hunk, old_n, new_n) == Some(false) {
        set_hunk(excluded, hunk, old_n, new_n, false);
    }
}

/// Every key that names a hunk (or a line of one) of `current` against `base`.
pub fn valid_keys(base: &str, current: &str) -> HashSet<String> {
    let (b, c) = (base.replace("\r\n", "\n"), current.replace("\r\n", "\n"));
    let cl: Vec<&str> = c.split_inclusive('\n').collect();
    let mut out = HashSet::new();
    for (br, nr) in hunks(&b, &c) {
        let key = hunk_key(&br, cl.get(nr.clone()).unwrap_or(&[]).iter().copied());
        out.extend((0..br.len()).map(|i| line_key(&key, true, i)));
        out.extend((0..nr.len()).map(|i| line_key(&key, false, i)));
        out.insert(key);
    }
    out
}

/// `base` with the changes of `current` applied, except the `excluded` hunks and lines.
/// Within a hunk the k-th base line and the k-th current line go together, base first, as
/// the diff window pairs them. Line endings are kept as they are in each side.
pub fn compose(base: &str, current: &str, excluded: &HashSet<String>) -> String {
    let (b, c) = (base.replace("\r\n", "\n"), current.replace("\r\n", "\n"));
    let bl: Vec<&str> = base.split_inclusive('\n').collect();
    let cl: Vec<&str> = current.split_inclusive('\n').collect();
    // A kept last line without a newline that gets lines after it needs one.
    let eol = if current.contains("\r\n") || (!current.contains('\n') && base.contains("\r\n")) { "\r\n" } else { "\n" };
    let mut out = String::with_capacity(current.len());
    let mut push = |line: &str| {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str(eol);
        }
        out.push_str(line);
    };
    let mut at = 0;
    for (br, nr) in hunks(&b, &c) {
        bl[at.min(bl.len())..br.start.min(bl.len())].iter().for_each(|l| push(l));
        let old = bl.get(br.clone()).unwrap_or(&[]);
        let new = cl.get(nr.clone()).unwrap_or(&[]);
        let key = hunk_key(&br, new.iter().copied());
        for i in 0..old.len().max(new.len()) {
            if i < old.len() && line_excluded(excluded, &key, true, i) {
                push(old[i]);
            }
            if i < new.len() && !line_excluded(excluded, &key, false, i) {
                push(new[i]);
            }
        }
        at = br.end;
    }
    bl.get(at..).unwrap_or(&[]).iter().for_each(|l| push(l));
    out
}

/// git's test for binary content: a NUL byte in the first 8000 bytes.
pub fn is_binary(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(8000)].contains(&0)
}

impl Repo {
    /// git with its own index file (and optional stdin).
    fn git_index(&self, index: &std::path::Path, args: &[&str], stdin: Option<&[u8]>) -> Result<String> {
        let mut c = git_cmd();
        c.arg("-C").arg(self.root()).args(args).env("GIT_INDEX_FILE", index).stdout(Stdio::piped()).stderr(Stdio::piped());
        if stdin.is_some() {
            c.stdin(Stdio::piped());
        }
        let mut child = c.spawn()?;
        brisk_platform::process::adopt(&child);
        if let (Some(data), Some(pipe)) = (stdin, child.stdin.take()) {
            brisk_platform::process::feed_stdin(pipe, data.to_vec());
        }
        let out = child.wait_with_output()?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let err = if err.is_empty() { String::from_utf8_lossy(&out.stdout).trim().to_string() } else { err };
            return Err(GitError(err));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// The bytes of `rel` at `rev` as stored (no line-ending change); `None` if it is not there.
    fn blob_raw(&self, rev: &str, rel: &str) -> Option<Vec<u8>> {
        let out = self.run(&["show", &format!("{rev}:{rel}")]).ok()?;
        out.status.success().then_some(out.stdout)
    }

    /// Put `rel` into the temporary index as HEAD plus its included changes. A binary file
    /// has no hunks to choose from and goes whole.
    fn stage_partial(&self, index: &std::path::Path, rel: &str, excluded: &HashSet<String>) -> Result<()> {
        let base = self.blob_raw("HEAD", rel);
        let disk = match std::fs::read(self.abs(rel)) {
            Ok(d) => Some(d),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(GitError(format!("{rel}: {e}"))),
        };
        if base.as_deref().is_some_and(is_binary) || disk.as_deref().is_some_and(is_binary) {
            self.git_index(index, &["add", "-A", "--", rel], None)?;
            return Ok(());
        }
        let text = |b: Option<Vec<u8>>| {
            String::from_utf8(b.unwrap_or_default()).map_err(|_| GitError(format!("{rel} is not UTF-8 text: commit the whole file or none of it")))
        };
        let (base_text, disk_text) = (text(base.clone())?, text(disk.clone())?);
        if !excluded.is_subset(&valid_keys(&base_text, &disk_text)) {
            return Err(GitError(format!("{rel} changed after its changes were chosen: check them again in its diff")));
        }
        let out = compose(&base_text, &disk_text, excluded);
        if out.is_empty() && disk.is_none() {
            // Every line of a deleted file is removed: the deletion itself.
            self.git_index(index, &["update-index", "--force-remove", "--", rel], None)?;
            return Ok(());
        }
        if out.is_empty() && base.is_none() {
            // Nothing of a new file is chosen: it stays out.
            return Ok(());
        }
        let sha = self.git_index(index, &["hash-object", "-w", "--stdin", "--path", rel], Some(out.as_bytes()))?;
        let staged = self.git_index(index, &["ls-files", "-s", "--", rel], None)?;
        let mode = staged.split_whitespace().next().filter(|m| m.len() == 6).unwrap_or("100644").to_string();
        let info = format!("{mode},{},{rel}", sha.trim());
        self.git_index(index, &["update-index", "--add", "--cacheinfo", &info], None)?;
        Ok(())
    }

    /// Commit `files` whole and the `partial` files with only their included changes (the
    /// keys in each set are left out). Other staged changes stay out, as in `commit`.
    pub fn commit_partial(&self, message: &str, files: &[String], partial: &[(String, HashSet<String>)], amend: bool) -> Result<String> {
        if message.trim().is_empty() && !amend {
            return Err(GitError("Commit message is empty".into()));
        }
        // `git commit` would finish the operation with this commit: during a merge, a merge
        // commit that records the other branch as merged without all of its changes. git
        // itself refuses `git commit <paths>` there.
        let pending = self.pending_operation().or_else(|| self.rebase_state().map(|_| "rebase"));
        if let Some(op) = pending {
            return Err(GitError(format!("A {op} is in progress: changes cannot be committed in part now. Include the whole files, or finish the {op} first")));
        }
        let git_dir = PathBuf::from(self.git(&["rev-parse", "--absolute-git-dir"])?.trim());
        let index = git_dir.join("brisk-partial-index");
        let res = (|| {
            let has_head = self.run(&["rev-parse", "--verify", "-q", "HEAD"]).is_ok_and(|o| o.status.success());
            if has_head {
                self.git_index(&index, &["read-tree", "HEAD"], None)?;
            } else {
                self.git_index(&index, &["read-tree", "--empty"], None)?;
            }
            if !files.is_empty() {
                let mut args = vec!["add", "-A", "--"];
                args.extend(files.iter().map(String::as_str));
                self.git_index(&index, &args, None)?;
            }
            for (rel, excluded) in partial {
                self.stage_partial(&index, rel, excluded)?;
            }
            let mut args = vec!["commit", "-m", message];
            if amend {
                args.push("--amend");
                if message.trim().is_empty() {
                    args = vec!["commit", "--amend", "--no-edit"];
                }
            }
            self.git_index(&index, &args, None)
        })();
        let _ = std::fs::remove_file(&index);
        res?;
        // The real index: the committed paths as they are in the new HEAD.
        let mut args = vec!["reset", "-q", "--"];
        args.extend(files.iter().map(String::as_str));
        args.extend(partial.iter().map(|p| p.0.as_str()));
        let _ = self.git(&args);
        self.git(&["rev-parse", "--short", "HEAD"]).map(|s| s.trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(base: &str, cur: &str, n: usize) -> (String, usize, usize) {
        let (b, c) = (base.replace("\r\n", "\n"), cur.replace("\r\n", "\n"));
        let (br, nr) = hunks(&b, &c)[n].clone();
        let cl: Vec<&str> = c.split_inclusive('\n').collect();
        (hunk_key(&br, cl[nr.clone()].iter().copied()), br.len(), nr.len())
    }

    #[test]
    fn hunk_subset() {
        let base = "a\nb\nc\nd\ne\n";
        let cur = "a\nB\nc\nd\nE\nf\n";
        assert_eq!(hunks(base, cur), vec![(1..2, 1..2), (4..5, 4..6)]);
        let (k1, k2) = (key(base, cur, 0).0, key(base, cur, 1).0);
        assert_eq!(k2, hunk_key(&(4..5), ["E", "f"]));
        assert_eq!(compose(base, cur, &HashSet::new()), cur);
        assert_eq!(compose(base, cur, &HashSet::from([k2.clone()])), "a\nB\nc\nd\ne\n");
        assert_eq!(compose(base, cur, &HashSet::from([k1, k2])), base);
    }

    #[test]
    fn line_subset() {
        // One hunk: b c -> B C X (two modified lines and an added one).
        let base = "a\nb\nc\nd\n";
        let cur = "a\nB\nC\nX\nd\n";
        let (k, old_n, new_n) = key(base, cur, 0);
        assert_eq!((old_n, new_n), (2, 3));
        let mut ex = HashSet::new();
        // Only the first line's change: b -> B, c stays, C and X stay out.
        toggle_line(&mut ex, &k, old_n, new_n, true, 1);
        toggle_line(&mut ex, &k, old_n, new_n, false, 1);
        toggle_line(&mut ex, &k, old_n, new_n, false, 2);
        assert_eq!(hunk_state(&ex, &k, old_n, new_n), None);
        assert_eq!(compose(base, cur, &ex), "a\nB\nc\nd\n");
        // Only the added line: b and c stay, X goes in after them.
        let mut ex = HashSet::new();
        set_hunk(&mut ex, &k, old_n, new_n, false);
        toggle_line(&mut ex, &k, old_n, new_n, false, 2);
        assert!(!ex.contains(&k), "a partly chosen hunk is stored by lines");
        assert_eq!(compose(base, cur, &ex), "a\nb\nc\nX\nd\n");
        // Unticking the last chosen line leaves the whole hunk out, stored as its key.
        toggle_line(&mut ex, &k, old_n, new_n, false, 2);
        assert_eq!(ex, HashSet::from([k.clone()]));
        assert_eq!(hunk_state(&ex, &k, old_n, new_n), Some(false));
        set_hunk(&mut ex, &k, old_n, new_n, true);
        assert!(ex.is_empty());
        assert!(valid_keys(base, cur).contains(&line_key(&k, false, 2)));
    }

    #[test]
    fn crlf_keeps_each_sides_endings() {
        let base = "a\nb\nc\nd\ne\n";
        let cur = "a\r\nB\r\nc\r\nd\r\nE\r\nf\r\n";
        let k2 = key(base, cur, 1).0;
        assert_eq!(k2, hunk_key(&(4..5), ["E", "f"]));
        assert_eq!(compose(base, cur, &HashSet::from([k2])), "a\nB\r\nc\nd\ne\n");
        // CRLF on both sides, a line left out of a hunk.
        let base = "a\r\nb\r\n";
        let cur = "a\r\nB\r\nX\r\n";
        let (k, o, n) = key(base, cur, 0);
        let mut ex = HashSet::new();
        toggle_line(&mut ex, &k, o, n, false, 1);
        assert_eq!(compose(base, cur, &ex), "a\r\nB\r\n");
    }

    #[test]
    fn new_and_deleted_files() {
        // A new file: base is empty, one hunk of every line.
        let cur = "x = 1\ny = 2\nz = 3\n";
        let (k, o, n) = key("", cur, 0);
        assert_eq!((o, n), (0, 3));
        let mut ex = HashSet::new();
        toggle_line(&mut ex, &k, o, n, false, 1);
        assert_eq!(compose("", cur, &ex), "x = 1\nz = 3\n");
        // A deleted file: keeping one of its lines.
        let base = "x = 1\ny = 2\n";
        let (k, o, n) = key(base, "", 0);
        assert_eq!((o, n), (2, 0));
        let mut ex = HashSet::new();
        toggle_line(&mut ex, &k, o, n, true, 0);
        assert_eq!(compose(base, "", &ex), "x = 1\n");
        assert_eq!(compose(base, "", &HashSet::new()), "");
    }

    #[test]
    fn missing_final_newline() {
        // A kept last line without a newline, followed by an added line.
        let base = "a\nb";
        let cur = "a\nB\nc\n";
        let (k, o, n) = key(base, cur, 0);
        let mut ex = HashSet::new();
        toggle_line(&mut ex, &k, o, n, true, 0);
        toggle_line(&mut ex, &k, o, n, false, 0);
        assert_eq!(compose(base, cur, &ex), "a\nb\nc\n");
    }

    #[test]
    fn binary_detection() {
        assert!(is_binary(b"PNG\0\x01"));
        assert!(!is_binary("plain text, ünïcode\n".as_bytes()));
    }
}
