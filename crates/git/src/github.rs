//! GitHub pull requests through the GitHub CLI (`gh`), as the Pull Requests tool window shows
//! them. Litebrisk IDE keeps no token of its own: `gh` signs in (`gh auth login`) and picks the
//! repository from the folder's remotes, as it does in a terminal.
//!
//! Reading: the list (`gh pr list --json`), one pull request with its description, files,
//! reviews, comments and checks (`gh pr view --json`), its review comments on code (`gh api
//! .../pulls/N/comments`) and its diff (`gh pr diff`). Writing: checking out its branch
//! (`gh pr checkout`), creating one from the current branch (`gh pr create`), and the
//! [`Write`]s: comments, review comments on lines and replies, resolving threads, reviews and
//! merging. Text goes to gh on its standard input, never on the command line.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Which pull requests the list shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PrFilter {
    #[default]
    Open,
    Closed,
    Merged,
    All,
}

impl PrFilter {
    pub const ALL: [PrFilter; 4] = [PrFilter::Open, PrFilter::Merged, PrFilter::Closed, PrFilter::All];

    pub fn label(self) -> &'static str {
        match self {
            PrFilter::Open => "Open",
            PrFilter::Closed => "Closed",
            PrFilter::Merged => "Merged",
            PrFilter::All => "All",
        }
    }

    fn arg(self) -> &'static str {
        match self {
            PrFilter::Open => "open",
            PrFilter::Closed => "closed",
            PrFilter::Merged => "merged",
            PrFilter::All => "all",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrState {
    Open,
    Closed,
    Merged,
}

impl PrState {
    fn parse(s: &str) -> PrState {
        match s {
            "MERGED" => PrState::Merged,
            "CLOSED" => PrState::Closed,
            _ => PrState::Open,
        }
    }
}

/// A row of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct PrSummary {
    pub number: u64,
    pub title: String,
    pub author: String,
    /// The branch with the changes, and the one it goes into.
    pub head: String,
    pub base: String,
    pub state: PrState,
    pub draft: bool,
    /// ISO 8601, as GitHub gives it.
    pub updated: String,
    /// `APPROVED`, `CHANGES_REQUESTED`, `REVIEW_REQUIRED`, or empty.
    pub review: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrFile {
    pub path: String,
    pub additions: u64,
    pub deletions: u64,
    /// `ADDED`, `MODIFIED`, `DELETED`, `RENAMED`, ... (empty on older `gh`).
    pub change: String,
}

/// A review: its verdict and the summary written with it.
#[derive(Clone, Debug, PartialEq)]
pub struct Review {
    pub author: String,
    /// `APPROVED`, `CHANGES_REQUESTED`, `COMMENTED`, `DISMISSED`, `PENDING`.
    pub state: String,
    pub body: String,
    pub submitted: String,
}

/// A comment in the conversation (not on a line of code).
#[derive(Clone, Debug, PartialEq)]
pub struct Comment {
    pub author: String,
    pub body: String,
    pub created: String,
}

/// A review comment on a line of a changed file.
#[derive(Clone, Debug, PartialEq)]
pub struct ReviewComment {
    pub id: u64,
    pub path: String,
    /// 1-based line in the new file (or the old one for a removed line); `None` once the
    /// line is gone from the latest diff (the comment is outdated).
    pub line: Option<u32>,
    pub author: String,
    pub body: String,
    pub created: String,
    /// The comment this one answers, for threads.
    pub reply_to: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckState {
    Pass,
    Fail,
    Pending,
    /// Skipped, neutral or cancelled: neither passed nor failed.
    Skipped,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub name: String,
    /// The workflow of a GitHub Actions job, else empty.
    pub workflow: String,
    pub state: CheckState,
    pub url: String,
}

/// One pull request in full (`gh pr view`).
#[derive(Clone, Debug, PartialEq)]
pub struct PrDetail {
    pub summary: PrSummary,
    pub body: String,
    pub url: String,
    pub created: String,
    pub additions: u64,
    pub deletions: u64,
    pub files: Vec<PrFile>,
    pub reviews: Vec<Review>,
    pub comments: Vec<Comment>,
    pub checks: Vec<Check>,
    /// The head commit, which review comments are made on.
    pub head_oid: String,
    /// `MERGEABLE`, `CONFLICTING` or `UNKNOWN` (GitHub has not computed it yet).
    pub mergeable: String,
    /// `CLEAN`, `BLOCKED`, `BEHIND`, `DIRTY`, `DRAFT`, `UNSTABLE`, `HAS_HOOKS`, `UNKNOWN`.
    pub merge_state: String,
}

impl PrDetail {
    /// Checks passed / failed / still running.
    pub fn check_counts(&self) -> (usize, usize, usize) {
        let n = |s| self.checks.iter().filter(|c| c.state == s).count();
        (n(CheckState::Pass), n(CheckState::Fail), n(CheckState::Pending))
    }
}

// --- Parsing ------------------------------------------------------------------------------

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn n(v: &Value, k: &str) -> u64 {
    v.get(k).and_then(Value::as_u64).unwrap_or(0)
}

/// `author` (gh) or `user` (the REST API) login.
fn login(v: &Value) -> String {
    v.get("author").or_else(|| v.get("user")).map(|a| s(a, "login")).filter(|l| !l.is_empty()).unwrap_or_else(|| "ghost".into())
}

fn json(text: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|e| format!("unexpected output from gh: {e}"))
}

fn summary(v: &Value) -> PrSummary {
    PrSummary {
        number: n(v, "number"),
        title: s(v, "title"),
        author: login(v),
        head: s(v, "headRefName"),
        base: s(v, "baseRefName"),
        state: PrState::parse(&s(v, "state")),
        draft: v.get("isDraft").and_then(Value::as_bool).unwrap_or(false),
        updated: s(v, "updatedAt"),
        review: s(v, "reviewDecision"),
    }
}

/// `gh pr list --json` with [`LIST_FIELDS`].
pub fn parse_list(text: &str) -> Result<Vec<PrSummary>, String> {
    let v = json(text)?;
    Ok(v.as_array().map(|a| a.iter().map(summary).collect()).unwrap_or_default())
}

fn check(v: &Value) -> Check {
    // A GitHub Actions (or app) check run, or a commit status from an outside service.
    let (name, state) = if s(v, "__typename") == "StatusContext" || v.get("context").is_some() {
        let state = match s(v, "state").as_str() {
            "SUCCESS" => CheckState::Pass,
            "FAILURE" | "ERROR" => CheckState::Fail,
            _ => CheckState::Pending,
        };
        (s(v, "context"), state)
    } else {
        let state = if s(v, "status") != "COMPLETED" {
            CheckState::Pending
        } else {
            match s(v, "conclusion").as_str() {
                "SUCCESS" => CheckState::Pass,
                "FAILURE" | "TIMED_OUT" | "ACTION_REQUIRED" | "STARTUP_FAILURE" => CheckState::Fail,
                _ => CheckState::Skipped,
            }
        };
        (s(v, "name"), state)
    };
    let url = [s(v, "detailsUrl"), s(v, "targetUrl")].into_iter().find(|u| !u.is_empty()).unwrap_or_default();
    Check { name, workflow: s(v, "workflowName"), state, url }
}

/// `gh pr view --json` with [`VIEW_FIELDS`].
pub fn parse_view(text: &str) -> Result<PrDetail, String> {
    let v = json(text)?;
    let arr = |k: &str| v.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
    let mut checks: Vec<Check> = arr("statusCheckRollup").iter().map(check).collect();
    // Failures first, then running, then the rest; by name within each.
    let rank = |c: &Check| match c.state {
        CheckState::Fail => 0,
        CheckState::Pending => 1,
        CheckState::Pass => 2,
        CheckState::Skipped => 3,
    };
    checks.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name)));
    Ok(PrDetail {
        summary: summary(&v),
        body: s(&v, "body"),
        url: s(&v, "url"),
        created: s(&v, "createdAt"),
        additions: n(&v, "additions"),
        deletions: n(&v, "deletions"),
        files: arr("files")
            .iter()
            .map(|f| PrFile { path: s(f, "path"), additions: n(f, "additions"), deletions: n(f, "deletions"), change: s(f, "changeType") })
            .collect(),
        reviews: arr("reviews").iter().map(|r| Review { author: login(r), state: s(r, "state"), body: s(r, "body"), submitted: s(r, "submittedAt") }).collect(),
        comments: arr("comments").iter().map(|c| Comment { author: login(c), body: s(c, "body"), created: s(c, "createdAt") }).collect(),
        checks,
        head_oid: s(&v, "headRefOid"),
        mergeable: s(&v, "mergeable"),
        merge_state: s(&v, "mergeStateStatus"),
    })
}

/// The REST API's review comments (`repos/{owner}/{repo}/pulls/N/comments`).
pub fn parse_review_comments(text: &str) -> Result<Vec<ReviewComment>, String> {
    let v = json(text)?;
    let line = |c: &Value, k: &str| c.get(k).and_then(Value::as_u64).map(|l| l as u32);
    Ok(v.as_array()
        .map(|a| {
            a.iter()
                .map(|c| ReviewComment {
                    id: n(c, "id"),
                    path: s(c, "path"),
                    line: line(c, "line").or_else(|| line(c, "original_line")).filter(|_| c.get("line").is_some_and(|l| !l.is_null())),
                    author: login(c),
                    body: s(c, "body"),
                    created: s(c, "created_at"),
                    reply_to: c.get("in_reply_to_id").and_then(Value::as_u64),
                })
                .collect()
        })
        .unwrap_or_default())
}

/// Review comments as threads: each top comment followed by its replies, threads ordered by
/// file, then line (outdated ones last in their file).
pub fn threads(comments: &[ReviewComment]) -> Vec<Vec<ReviewComment>> {
    let mut tops: Vec<Vec<ReviewComment>> = comments.iter().filter(|c| c.reply_to.is_none()).map(|c| vec![c.clone()]).collect();
    for c in comments.iter().filter(|c| c.reply_to.is_some()) {
        match tops.iter_mut().find(|t| Some(t[0].id) == c.reply_to) {
            Some(t) => t.push(c.clone()),
            None => tops.push(vec![c.clone()]),
        }
    }
    tops.sort_by(|a, b| (&a[0].path, a[0].line.unwrap_or(u32::MAX)).cmp(&(&b[0].path, b[0].line.unwrap_or(u32::MAX))));
    tops
}

/// `gh pr diff` output split into (path, that file's part of the diff, from its `diff --git`
/// line). The path is the new one (the old one for a deleted file).
pub fn split_diff(diff: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    // In a file's header (before its first `@@`): its lines name the path exactly.
    let mut header = false;
    for line in diff.split_inclusive('\n') {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            // `a/old b/new` is ambiguous when a name has " b/" in it: only a first guess.
            let rest = rest.trim_end();
            let path = rest.rfind(" b/").map(|i| &rest[i + 3..]).unwrap_or(rest).trim_matches('"').to_string();
            out.push((path, String::new()));
            header = true;
        } else if line.starts_with("@@") {
            header = false;
        } else if let (true, Some(last)) = (header, out.last_mut()) {
            let l = line.trim_end_matches(['\n', '\r']);
            // git ends `--- a/x y` and `+++ b/x y` with a TAB when the name has a space in it.
            // A name that itself ends in a TAB is C-quoted, so an unquoted trailing one is git's.
            let file_line = |prefix: &str| l.strip_prefix(prefix).map(|p| p.strip_suffix('\t').unwrap_or(p)).filter(|p| *p != "/dev/null");
            let named = if let Some(p) = file_line("+++ ") {
                unquote_path(p).strip_prefix("b/").map(str::to_string)
            } else if let Some(p) = file_line("--- ") {
                // A deleted file has no `+++ b/` line; a later one overrides this.
                unquote_path(p).strip_prefix("a/").map(str::to_string)
            } else {
                l.strip_prefix("rename to ").map(unquote_path)
            };
            if let Some(p) = named {
                last.0 = p;
            }
        }
        if let Some(last) = out.last_mut() {
            last.1.push_str(line);
        }
    }
    out
}

/// A path as a diff writes it: C-quoted (`"\321\216.py"`, `"a\"b"`) when it has special or
/// non-ASCII bytes, else as is.
fn unquote_path(s: &str) -> String {
    let Some(inner) = s.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else { return s.to_string() };
    let mut bytes = Vec::with_capacity(inner.len());
    let mut it = inner.bytes().peekable();
    while let Some(b) = it.next() {
        if b != b'\\' {
            bytes.push(b);
            continue;
        }
        match it.next() {
            Some(d @ b'0'..=b'7') => {
                let mut v = u32::from(d - b'0');
                for _ in 0..2 {
                    match it.peek() {
                        Some(&n @ b'0'..=b'7') => {
                            v = v * 8 + u32::from(n - b'0');
                            it.next();
                        }
                        _ => break,
                    }
                }
                bytes.push(v as u8);
            }
            Some(b'a') => bytes.push(7),
            Some(b'b') => bytes.push(8),
            Some(b't') => bytes.push(b'\t'),
            Some(b'n') => bytes.push(b'\n'),
            Some(b'v') => bytes.push(11),
            Some(b'f') => bytes.push(12),
            Some(b'r') => bytes.push(b'\r'),
            Some(o) => bytes.push(o),
            None => {}
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// A row of one file's diff as the Files tab shows it.
#[derive(Clone, Debug, PartialEq)]
pub enum DiffRow {
    /// A `@@ -a,b +c,d @@` header, or a note (new file, rename, binary).
    Header(String),
    /// `kind` is '+', '-' or ' '; line numbers in the old and the new file.
    Line { kind: char, old: Option<u32>, new: Option<u32>, text: String },
    /// A review comment, under the line it is on (`reply`: an answer in its thread; `thread`:
    /// the id of the thread's first comment, 0 for a comment not sent yet).
    Comment { author: String, body: String, reply: bool, thread: u64 },
}

/// One file's part of a diff (from [`split_diff`]) as rows, with the review comment threads
/// on that file placed under their lines; threads whose line is not in the diff (outdated)
/// come at the end.
pub fn diff_rows(file_diff: &str, threads: &[Vec<ReviewComment>]) -> Vec<DiffRow> {
    let mut rows = Vec::new();
    let (mut old, mut new) = (0u32, 0u32);
    let mut placed = vec![false; threads.len()];
    let mut in_hunk = false;
    let comment_rows = |t: &Vec<ReviewComment>, rows: &mut Vec<DiffRow>| {
        for (i, c) in t.iter().enumerate() {
            rows.push(DiffRow::Comment { author: c.author.clone(), body: one_line_body(&c.body), reply: i > 0, thread: t[0].id });
        }
    };
    for line in file_diff.lines() {
        if let Some(h) = line.strip_prefix("@@") {
            // @@ -12,7 +12,8 @@ context
            let nums: Vec<u32> = h.split_whitespace().take(2).filter_map(|p| p.trim_start_matches(['-', '+']).split(',').next()?.parse().ok()).collect();
            old = nums.first().copied().unwrap_or(1);
            new = nums.get(1).copied().unwrap_or(1);
            in_hunk = true;
            rows.push(DiffRow::Header(line.to_string()));
            continue;
        }
        if !in_hunk {
            let note = ["new file", "deleted file", "rename from", "rename to", "Binary files", "old mode", "new mode"];
            if note.iter().any(|n| line.starts_with(n)) {
                rows.push(DiffRow::Header(line.to_string()));
            }
            continue;
        }
        let (kind, text) = match line.chars().next() {
            Some(c @ ('+' | '-' | ' ')) => (c, &line[1..]),
            Some('\\') => continue, // "\ No newline at end of file"
            None => (' ', ""),
            _ => {
                // The next file's header (should not happen inside one file's part).
                in_hunk = false;
                continue;
            }
        };
        let (o, nn) = match kind {
            '+' => (None, Some(new)),
            '-' => (Some(old), None),
            _ => (Some(old), Some(new)),
        };
        rows.push(DiffRow::Line { kind, old: o, new: nn, text: text.to_string() });
        if kind != '+' {
            old += 1;
        }
        if kind != '-' {
            new += 1;
            for (i, t) in threads.iter().enumerate() {
                if !placed[i] && t[0].line == nn {
                    placed[i] = true;
                    comment_rows(t, &mut rows);
                }
            }
        }
    }
    if placed.iter().any(|p| !p) {
        rows.push(DiffRow::Header("Outdated comments".into()));
        for (i, t) in threads.iter().enumerate() {
            if !placed[i] {
                comment_rows(t, &mut rows);
            }
        }
    }
    rows
}

/// A comment's text on one line: whitespace runs as one space.
fn one_line_body(s: &str) -> String {
    plain_body(s).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A Markdown body as plain text to read: HTML comments (templates, bots' markers) and
/// carriage returns out, at most two blank lines in a row kept as one.
pub fn plain_body(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("<!--") {
        out.push_str(&rest[..i]);
        rest = match rest[i..].find("-->") {
            Some(j) => &rest[i + j + 3..],
            None => "",
        };
    }
    out.push_str(rest);
    let out = out.replace('\r', "");
    let mut text = String::new();
    let mut blank = 0;
    for line in out.lines() {
        if line.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        text.push_str(line.trim_end());
        text.push('\n');
    }
    text.trim().to_string()
}

/// "3 days ago" for an ISO 8601 time, against `now` (seconds since the Unix epoch).
pub fn ago(iso: &str, now: u64) -> String {
    let Some(t) = parse_iso(iso) else { return String::new() };
    let d = now.saturating_sub(t);
    let (v, unit) = match d {
        0..=59 => return "just now".into(),
        60..=3599 => (d / 60, "minute"),
        3600..=86_399 => (d / 3600, "hour"),
        86_400..=2_591_999 => (d / 86_400, "day"),
        2_592_000..=31_535_999 => (d / 2_592_000, "month"),
        _ => (d / 31_536_000, "year"),
    };
    format!("{v} {unit}{} ago", if v == 1 { "" } else { "s" })
}

/// "3h", "2d" for an ISO 8601 time, against `now`: [`ago`] for narrow columns.
pub fn ago_short(iso: &str, now: u64) -> String {
    let Some(t) = parse_iso(iso) else { return String::new() };
    let d = now.saturating_sub(t);
    match d {
        0..=59 => "now".into(),
        60..=3599 => format!("{}m", d / 60),
        3600..=86_399 => format!("{}h", d / 3600),
        86_400..=2_591_999 => format!("{}d", d / 86_400),
        2_592_000..=31_535_999 => format!("{}mo", d / 2_592_000),
        _ => format!("{}y", d / 31_536_000),
    }
}

/// `2026-12-02T11:06:02Z` to seconds since the Unix epoch (UTC only, as GitHub writes it).
fn parse_iso(iso: &str) -> Option<u64> {
    let num = |r: std::ops::Range<usize>| iso.get(r)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (num(0..4)?, num(5..7)?, num(8..10)?, num(11..13)?, num(14..16)?, num(17..19)?);
    // Days from civil (Howard Hinnant's algorithm).
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (mo + if mo > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + h * 3600 + mi * 60 + se).ok()
}

// --- Merge state --------------------------------------------------------------------------

/// What stands in the way of merging, as GitHub's merge box says it: (text, whether it stops
/// the merge). Empty when the pull request can be merged as it is.
pub fn merge_blockers(d: &PrDetail) -> Vec<(String, bool)> {
    let p = &d.summary;
    let mut out = Vec::new();
    match p.state {
        PrState::Merged => return vec![("Merged".into(), true)],
        PrState::Closed => return vec![("Closed".into(), true)],
        PrState::Open => {}
    }
    if p.draft || d.merge_state == "DRAFT" {
        out.push(("Draft: mark it ready for review on GitHub first".into(), true));
    }
    if d.mergeable == "CONFLICTING" || d.merge_state == "DIRTY" {
        out.push((format!("Conflicts with {}: resolve them first", p.base), true));
    }
    let (_, bad, run) = d.check_counts();
    if bad > 0 {
        out.push((format!("{bad} check{} failing", if bad == 1 { "" } else { "s" }), false));
    }
    if run > 0 {
        out.push((format!("{run} check{} still running", if run == 1 { "" } else { "s" }), false));
    }
    match p.review.as_str() {
        "CHANGES_REQUESTED" => out.push(("Changes requested".into(), false)),
        "REVIEW_REQUIRED" => out.push(("Review required".into(), false)),
        _ => {}
    }
    if d.merge_state == "BEHIND" {
        out.push((format!("Behind {}: update the branch first", p.base), false));
    }
    if d.merge_state == "BLOCKED" {
        out.push(("Blocked by the branch's protection rules".into(), true));
    }
    if d.mergeable == "UNKNOWN" && d.merge_state != "DIRTY" {
        out.push(("GitHub is still checking whether it can be merged".into(), false));
    }
    out
}

/// How a pull request is merged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeMethod {
    Merge,
    Squash,
    Rebase,
}

impl MergeMethod {
    pub fn label(self) -> &'static str {
        match self {
            MergeMethod::Merge => "Merge commit",
            MergeMethod::Squash => "Squash and merge",
            MergeMethod::Rebase => "Rebase and merge",
        }
    }

    fn flag(self) -> &'static str {
        match self {
            MergeMethod::Merge => "--merge",
            MergeMethod::Squash => "--squash",
            MergeMethod::Rebase => "--rebase",
        }
    }
}

/// The merge methods the repository allows, and whether it deletes head branches on merge.
#[derive(Clone, Debug, PartialEq)]
pub struct MergeSettings {
    pub methods: Vec<MergeMethod>,
    pub delete_branch: bool,
}

pub const MERGE_FIELDS: &str = "mergeCommitAllowed,squashMergeAllowed,rebaseMergeAllowed,deleteBranchOnMerge";

/// `gh repo view --json` with [`MERGE_FIELDS`]. A field missing (older `gh`) counts as allowed.
pub fn parse_merge_settings(text: &str) -> Result<MergeSettings, String> {
    let v = json(text)?;
    let yes = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(true);
    let methods = [("mergeCommitAllowed", MergeMethod::Merge), ("squashMergeAllowed", MergeMethod::Squash), ("rebaseMergeAllowed", MergeMethod::Rebase)]
        .into_iter()
        .filter(|(k, _)| yes(k))
        .map(|(_, m)| m)
        .collect();
    Ok(MergeSettings { methods, delete_branch: v.get("deleteBranchOnMerge").and_then(Value::as_bool).unwrap_or(false) })
}

// --- Review threads -----------------------------------------------------------------------

/// A review thread's GraphQL id (what resolving needs) and whether it is resolved.
#[derive(Clone, Debug, PartialEq)]
pub struct ThreadState {
    pub id: String,
    pub resolved: bool,
}

const THREADS_QUERY: &str = "query($owner:String!,$name:String!,$number:Int!){repository(owner:$owner,name:$name){pullRequest(number:$number){\
reviewThreads(first:100){nodes{id isResolved comments(first:1){nodes{databaseId}}}}}}}";

/// The answer to [`THREADS_QUERY`], by the id of each thread's first comment (the REST id
/// [`ReviewComment::id`] has).
pub fn parse_thread_states(text: &str) -> Result<std::collections::HashMap<u64, ThreadState>, String> {
    let v = json(text)?;
    let nodes = v.pointer("/data/repository/pullRequest/reviewThreads/nodes").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(nodes
        .iter()
        .filter_map(|t| {
            let first = t.pointer("/comments/nodes/0/databaseId")?.as_u64()?;
            Some((first, ThreadState { id: s(t, "id"), resolved: t.get("isResolved").and_then(Value::as_bool).unwrap_or(false) }))
        })
        .collect())
}

// --- Writing ------------------------------------------------------------------------------

/// A review's verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewEvent {
    Approve,
    RequestChanges,
    Comment,
}

impl ReviewEvent {
    pub const ALL: [ReviewEvent; 3] = [ReviewEvent::Comment, ReviewEvent::Approve, ReviewEvent::RequestChanges];

    pub fn label(self) -> &'static str {
        match self {
            ReviewEvent::Approve => "Approve",
            ReviewEvent::RequestChanges => "Request changes",
            ReviewEvent::Comment => "Comment",
        }
    }

    fn api(self) -> &'static str {
        match self {
            ReviewEvent::Approve => "APPROVE",
            ReviewEvent::RequestChanges => "REQUEST_CHANGES",
            ReviewEvent::Comment => "COMMENT",
        }
    }
}

/// A comment on a line of the diff: `line` in the new file (`left`: in the old one, for a
/// removed line).
#[derive(Clone, Debug, PartialEq)]
pub struct LineNote {
    pub path: String,
    pub line: u32,
    pub left: bool,
    pub body: String,
}

impl LineNote {
    fn json(&self) -> Value {
        serde_json::json!({"path": self.path, "line": self.line, "side": if self.left { "LEFT" } else { "RIGHT" }, "body": self.body})
    }
}

/// Something sent to GitHub. Each one is shown to the user (see [`Write::question`]) before it goes.
#[derive(Clone, Debug, PartialEq)]
pub enum Write {
    /// A comment in the conversation.
    Comment {
        number: u64,
        body: String,
    },
    /// A single review comment on a line, on the head commit.
    LineComment {
        number: u64,
        commit: String,
        note: LineNote,
    },
    /// An answer in a review thread (`to`: the thread's first comment).
    Reply {
        number: u64,
        to: u64,
        body: String,
    },
    Resolve {
        thread: String,
        resolve: bool,
    },
    /// A review with its verdict, its summary and the pending line comments.
    Review {
        number: u64,
        commit: String,
        event: ReviewEvent,
        body: String,
        notes: Vec<LineNote>,
    },
    Merge {
        number: u64,
        method: MergeMethod,
        delete_branch: bool,
    },
}

/// `gh` arguments and what goes to its standard input.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub args: Vec<String>,
    pub input: Option<String>,
}

fn call(args: &[&str], input: Option<String>) -> Call {
    Call { args: args.iter().map(|a| a.to_string()).collect(), input }
}

/// `gh api` with a JSON body on standard input (so text never passes through the command line).
fn post(endpoint: &str, body: Value) -> Call {
    call(&["api", "--method", "POST", endpoint, "--input", "-"], Some(body.to_string()))
}

const RESOLVE: &str = "mutation($id:ID!){resolveReviewThread(input:{threadId:$id}){thread{isResolved}}}";
const UNRESOLVE: &str = "mutation($id:ID!){unresolveReviewThread(input:{threadId:$id}){thread{isResolved}}}";

impl Write {
    pub fn call(&self) -> Call {
        let pulls = |n: &u64| format!("repos/{{owner}}/{{repo}}/pulls/{n}");
        match self {
            Write::Comment { number, body } => call(&["pr", "comment", &number.to_string(), "--body-file", "-"], Some(body.clone())),
            Write::LineComment { number, commit, note } => {
                let mut b = note.json();
                b["commit_id"] = commit.as_str().into();
                post(&format!("{}/comments", pulls(number)), b)
            }
            Write::Reply { number, to, body } => post(&format!("{}/comments/{to}/replies", pulls(number)), serde_json::json!({ "body": body })),
            Write::Resolve { thread, resolve } => {
                call(&["api", "graphql", "-f", &format!("query={}", if *resolve { RESOLVE } else { UNRESOLVE }), "-f", &format!("id={thread}")], None)
            }
            Write::Review { number, commit, event, body, notes } => {
                let mut b = serde_json::json!({"commit_id": commit, "event": event.api(), "comments": notes.iter().map(LineNote::json).collect::<Vec<_>>()});
                if !body.trim().is_empty() {
                    b["body"] = body.as_str().into();
                }
                post(&format!("{}/reviews", pulls(number)), b)
            }
            Write::Merge { number, method, delete_branch } => {
                let n = number.to_string();
                let mut a = vec!["pr", "merge", n.as_str(), method.flag()];
                if *delete_branch {
                    a.push("--delete-branch");
                }
                call(&a, None)
            }
        }
    }

    /// The confirmation asked before it is sent.
    pub fn question(&self) -> String {
        let n_notes = |n: usize| if n == 0 { String::new() } else { format!(" with {n} line comment{}", if n == 1 { "" } else { "s" }) };
        match self {
            Write::Comment { number, .. } => format!("Post this comment on #{number}?"),
            Write::LineComment { number, note, .. } => format!("Post this comment on {}:{} in #{number}?", note.path, note.line),
            Write::Reply { number, .. } => format!("Post this reply in #{number}?"),
            Write::Resolve { resolve: true, .. } => "Resolve this thread?".into(),
            Write::Resolve { resolve: false, .. } => "Unresolve this thread?".into(),
            Write::Review { number, event, notes, .. } => {
                let what = match event {
                    ReviewEvent::Approve => "Approve",
                    ReviewEvent::RequestChanges => "Request changes on",
                    ReviewEvent::Comment => "Submit a review of",
                };
                format!("{what} #{number}{}?", n_notes(notes.len()))
            }
            Write::Merge { number, method, delete_branch } => {
                format!("{} #{number}{}?", method.label(), if *delete_branch { " and delete its branch" } else { "" })
            }
        }
    }

    /// What the status says once it went through.
    pub fn done(&self) -> String {
        match self {
            Write::Comment { number, .. } => format!("Commented on #{number}"),
            Write::LineComment { note, .. } => format!("Commented on {}:{}", note.path, note.line),
            Write::Reply { .. } => "Replied".into(),
            Write::Resolve { resolve: true, .. } => "Thread resolved".into(),
            Write::Resolve { resolve: false, .. } => "Thread unresolved".into(),
            Write::Review { number, event, .. } => format!("{} #{number}: review submitted", event.label()),
            Write::Merge { number, .. } => format!("Merged #{number}"),
        }
    }
}

/// A failed `gh` call in a few words: gh's message (`gh: Validation Failed (HTTP 422)`,
/// `GraphQL: ...`) with the reasons the API gave in its JSON answer.
pub fn error_text(stdout: &str, stderr: &str) -> String {
    let mut parts: Vec<String> = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
    if let Ok(v) = serde_json::from_str::<Value>(stdout.trim()) {
        let mut reasons: Vec<String> = Vec::new();
        for e in v.get("errors").and_then(Value::as_array).into_iter().flatten() {
            match e {
                Value::String(t) => reasons.push(t.clone()),
                _ => reasons.extend([s(e, "message"), s(e, "code")].into_iter().find(|t| !t.is_empty())),
            }
        }
        if reasons.is_empty() {
            reasons.extend(Some(s(&v, "message")).filter(|m| !m.is_empty()));
        }
        for r in reasons {
            if !parts.iter().any(|p| p.contains(&r)) {
                parts.push(r);
            }
        }
    }
    let t = parts.join(" · ");
    let t = t.strip_prefix("gh: ").unwrap_or(&t).to_string();
    if t.is_empty() {
        "gh failed".into()
    } else {
        t
    }
}

// --- Running gh ---------------------------------------------------------------------------

pub const LIST_FIELDS: &str = "number,title,author,headRefName,baseRefName,isDraft,state,updatedAt,reviewDecision";
pub const VIEW_FIELDS: &str =
    "number,title,body,author,state,isDraft,headRefName,baseRefName,url,createdAt,updatedAt,additions,deletions,files,reviews,comments,statusCheckRollup,reviewDecision,headRefOid,mergeable,mergeStateStatus";

/// What creating a pull request needs.
#[derive(Clone, Debug, Default)]
pub struct NewPr {
    pub title: String,
    pub body: String,
    /// Empty: the repository's default branch.
    pub base: String,
    pub draft: bool,
}

impl NewPr {
    /// `gh pr create` for it. The body goes through standard input: the command line has a
    /// length limit and is visible to other processes.
    pub fn call(&self) -> Call {
        let mut args = vec!["pr", "create", "--title", &self.title, "--body-file", "-"];
        if !self.base.trim().is_empty() {
            args.extend(["--base", self.base.trim()]);
        }
        if self.draft {
            args.push("--draft");
        }
        call(&args, Some(self.body.clone()))
    }
}

/// A repository of the signed-in user, for Get from Version Control.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GhRepo {
    /// `owner/name`.
    pub full_name: String,
    pub url: String,
    pub description: String,
}

pub const REPO_LIST_FIELDS: &str = "name,owner,url,description";

/// `gh repo list --json name,owner,url,description`.
pub fn parse_repo_list(text: &str) -> Result<Vec<GhRepo>, String> {
    let v = json(text)?;
    let list = v.as_array().ok_or("gh returned no list")?;
    Ok(list
        .iter()
        .filter_map(|r| {
            let url = s(r, "url");
            let name = s(r, "name");
            if url.is_empty() || name.is_empty() {
                return None;
            }
            let owner = r.get("owner").map(|o| s(o, "login")).unwrap_or_default();
            let full_name = if owner.is_empty() { name } else { format!("{owner}/{name}") };
            Some(GhRepo { full_name, url, description: s(r, "description") })
        })
        .collect())
}

/// `gh` in a repository folder.
#[derive(Clone, Debug)]
pub struct Gh {
    root: PathBuf,
    exe: PathBuf,
    /// `owner/name` instead of the folder's remotes (`GH_REPO`), for the live test.
    repo: Option<String>,
}

/// Why there is no list.
pub const NO_GH: &str = "GitHub CLI (gh) is not installed. Install it from cli.github.com, run gh auth login, then Refresh.";

impl Gh {
    /// `gh` from `LITEBRISK_IDE_GH` or PATH, for the repository at `root`; `None` when not installed.
    pub fn find(root: &Path) -> Option<Gh> {
        let exe = std::env::var_os("LITEBRISK_IDE_GH").map(PathBuf::from).or_else(|| which("gh"))?;
        Some(Gh { root: root.to_path_buf(), exe, repo: None })
    }

    /// The same `gh` on the repository `owner/name`, whatever the folder's remotes are.
    pub fn on_repo(mut self, repo: &str) -> Gh {
        self.repo = Some(repo.to_string());
        self
    }

    fn cmd<S: AsRef<std::ffi::OsStr>>(&self, args: &[S]) -> Command {
        let mut c = Command::new(&self.exe);
        if let Some(r) = &self.repo {
            c.env("GH_REPO", r);
        }
        c.args(args)
            .current_dir(&self.root)
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("NO_COLOR", "1")
            .env("GH_PAGER", "")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null());
        platform::process::no_window(&mut c);
        c
    }

    fn run(&self, args: &[&str]) -> Result<String, String> {
        let out = self.cmd(args).output().map_err(|e| format!("cannot run gh: {e}"))?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() { format!("gh {} failed", args.first().unwrap_or(&"")) } else { err })
    }

    /// Runs `c`, its input written to gh's standard input; gh's output, or [`error_text`].
    pub fn run_call(&self, c: &Call) -> Result<String, String> {
        use std::io::Write as _;
        let mut cmd = self.cmd(&c.args);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        if c.input.is_some() {
            cmd.stdin(Stdio::piped());
        }
        let mut child = cmd.spawn().map_err(|e| format!("cannot run gh: {e}"))?;
        if let (Some(input), Some(mut stdin)) = (&c.input, child.stdin.take()) {
            stdin.write_all(input.as_bytes()).map_err(|e| format!("cannot write to gh: {e}"))?;
        }
        let out = child.wait_with_output().map_err(|e| format!("cannot run gh: {e}"))?;
        let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned());
        if out.status.success() {
            Ok(stdout)
        } else {
            Err(error_text(&stdout, &stderr))
        }
    }

    /// Sends `w` to GitHub; returns gh's output.
    pub fn write(&self, w: &Write) -> Result<String, String> {
        self.run_call(&w.call())
    }

    /// The review threads' ids and resolved states (GraphQL; REST has neither).
    pub fn thread_states(&self, number: u64) -> Result<std::collections::HashMap<u64, ThreadState>, String> {
        let n = format!("number={number}");
        let q = format!("query={THREADS_QUERY}");
        parse_thread_states(&self.run_call(&call(&["api", "graphql", "-F", "owner={owner}", "-F", "name={repo}", "-F", &n, "-f", &q], None))?)
    }

    pub fn merge_settings(&self) -> Result<MergeSettings, String> {
        parse_merge_settings(&self.run(&["repo", "view", "--json", MERGE_FIELDS])?)
    }

    pub fn list(&self, filter: PrFilter, limit: usize) -> Result<Vec<PrSummary>, String> {
        let limit = limit.to_string();
        parse_list(&self.run(&["pr", "list", "--state", filter.arg(), "--limit", &limit, "--json", LIST_FIELDS])?)
    }

    pub fn view(&self, number: u64) -> Result<PrDetail, String> {
        parse_view(&self.run(&["pr", "view", &number.to_string(), "--json", VIEW_FIELDS])?)
    }

    pub fn review_comments(&self, number: u64) -> Result<Vec<ReviewComment>, String> {
        parse_review_comments(&self.run(&["api", &format!("repos/{{owner}}/{{repo}}/pulls/{number}/comments?per_page=100")])?)
    }

    /// The whole diff, split by file (see [`split_diff`]).
    pub fn diff(&self, number: u64) -> Result<Vec<(String, String)>, String> {
        Ok(split_diff(&self.run(&["pr", "diff", &number.to_string(), "--color", "never"])?))
    }

    /// Checks out the pull request's branch (a local branch tracking it); returns gh's words.
    pub fn checkout(&self, number: u64) -> Result<String, String> {
        // gh runs plain git (fetch, checkout): an untrusted repository's hooks, filters and
        // ssh command would run.
        if platform::trust::restricted() {
            return Err("Restricted mode: trust the project to check out pull requests".into());
        }
        let out = self.cmd(&["pr", "checkout", &number.to_string()]).output().map_err(|e| format!("cannot run gh: {e}"))?;
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)).trim().to_string();
        if out.status.success() {
            Ok(text)
        } else {
            Err(text)
        }
    }

    /// The repository's default branch (the base a new pull request goes into).
    pub fn default_branch(&self) -> Result<String, String> {
        let v = json(&self.run(&["repo", "view", "--json", "defaultBranchRef"])?)?;
        Ok(v.get("defaultBranchRef").map(|b| s(b, "name")).unwrap_or_default())
    }

    /// The signed-in user's repositories (fails when gh is not signed in).
    pub fn repo_list(&self, limit: usize) -> Result<Vec<GhRepo>, String> {
        let limit = limit.to_string();
        parse_repo_list(&self.run(&["repo", "list", "--limit", &limit, "--json", REPO_LIST_FIELDS])?)
    }

    /// Creates a pull request from the current branch (which must be pushed); returns its URL.
    pub fn create(&self, pr: &NewPr) -> Result<String, String> {
        let out = self.run_call(&pr.call())?;
        Ok(out.lines().rev().find(|l| l.starts_with("https://")).unwrap_or(out.trim()).to_string())
    }
}

/// `name` on PATH (with `.exe` on Windows).
fn which(name: &str) -> Option<PathBuf> {
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(&exe)).find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"[
      {"author":{"id":"U1","is_bot":false,"login":"babakks","name":"B"},"baseRefName":"trunk","headRefName":"babakks/refresh","isDraft":false,
       "number":15213,"reviewDecision":"REVIEW_REQUIRED","state":"OPEN","title":"Warn when a token cannot be refreshed","updatedAt":"2026-12-02T11:09:22Z"},
      {"author":{"login":"app/dependabot","is_bot":true},"baseRefName":"trunk","headRefName":"deps","isDraft":true,
       "number":15200,"reviewDecision":"","state":"MERGED","title":"Bump x","updatedAt":"2026-11-30T08:00:00Z"},
      {"author":null,"number":1,"state":"CLOSED","title":"Old"}
    ]"#;

    #[test]
    fn list() {
        let l = parse_list(LIST).unwrap();
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].number, 15213);
        assert_eq!(l[0].author, "babakks");
        assert_eq!((l[0].head.as_str(), l[0].base.as_str()), ("babakks/refresh", "trunk"));
        assert_eq!(l[0].review, "REVIEW_REQUIRED");
        assert!(l[1].draft);
        assert_eq!(l[1].state, PrState::Merged);
        // A deleted account and missing fields do not fail the list.
        assert_eq!((l[2].author.as_str(), l[2].state), ("ghost", PrState::Closed));
        assert!(parse_list("[]").unwrap().is_empty());
        assert!(parse_list("To get started with GitHub CLI, please run: gh auth login").is_err());
    }

    const VIEW: &str = r#"{
      "number":7,"title":"Add search","body":"Adds **search**.\n\nFixes #3","author":{"login":"ana"},"state":"OPEN","isDraft":false,
      "headRefName":"search","baseRefName":"main","url":"https://github.com/o/r/pull/7","createdAt":"2026-12-01T10:00:00Z","updatedAt":"2026-12-02T10:00:00Z",
      "additions":95,"deletions":2,"reviewDecision":"CHANGES_REQUESTED","headRefOid":"abc123","mergeable":"UNKNOWN","mergeStateStatus":"UNKNOWN",
      "files":[{"path":"src/a.rs","additions":90,"deletions":2,"changeType":"MODIFIED"},{"path":"src/b.rs","additions":5,"deletions":0}],
      "reviews":[{"author":{"login":"bob"},"state":"CHANGES_REQUESTED","body":"Needs a test","submittedAt":"2026-12-02T09:00:00Z"}],
      "comments":[{"author":{"login":"ana"},"body":"Ready for review","createdAt":"2026-12-01T11:00:00Z"}],
      "statusCheckRollup":[
        {"__typename":"CheckRun","name":"build","status":"COMPLETED","conclusion":"SUCCESS","detailsUrl":"https://ci/1","workflowName":"CI"},
        {"__typename":"CheckRun","name":"lint","status":"IN_PROGRESS","conclusion":"","detailsUrl":"https://ci/2","workflowName":"CI"},
        {"__typename":"CheckRun","name":"test","status":"COMPLETED","conclusion":"FAILURE","detailsUrl":"https://ci/3","workflowName":"CI"},
        {"__typename":"CheckRun","name":"deploy","status":"COMPLETED","conclusion":"SKIPPED","detailsUrl":""},
        {"__typename":"StatusContext","context":"ci/external","state":"PENDING","targetUrl":"https://ext/4"}
      ]}"#;

    #[test]
    fn view() {
        let d = parse_view(VIEW).unwrap();
        assert_eq!(d.summary.number, 7);
        assert_eq!(d.summary.review, "CHANGES_REQUESTED");
        assert_eq!(d.body, "Adds **search**.\n\nFixes #3");
        assert_eq!(d.url, "https://github.com/o/r/pull/7");
        assert_eq!((d.additions, d.deletions), (95, 2));
        assert_eq!(d.files.len(), 2);
        assert_eq!(d.files[0].change, "MODIFIED");
        assert_eq!(d.files[1].change, "");
        assert_eq!(d.reviews[0].state, "CHANGES_REQUESTED");
        assert_eq!(d.comments[0].body, "Ready for review");
        // Failed first, then running, then passed, then skipped.
        let names: Vec<_> = d.checks.iter().map(|c| (c.name.as_str(), c.state)).collect();
        assert_eq!(
            names,
            [
                ("test", CheckState::Fail),
                ("ci/external", CheckState::Pending),
                ("lint", CheckState::Pending),
                ("build", CheckState::Pass),
                ("deploy", CheckState::Skipped)
            ]
        );
        assert_eq!(d.checks[1].url, "https://ext/4");
        assert_eq!(d.check_counts(), (1, 1, 2));
    }

    #[test]
    fn review_comments_and_threads() {
        let text = r#"[
          {"id":10,"path":"src/b.rs","line":4,"original_line":4,"body":"Typo","user":{"login":"bob"},"created_at":"2026-12-02T09:00:00Z"},
          {"id":11,"path":"src/a.rs","line":null,"original_line":12,"body":"Old","user":{"login":"bob"},"created_at":"2026-12-02T09:01:00Z"},
          {"id":12,"path":"src/a.rs","line":3,"original_line":3,"body":"Why?","user":{"login":"bob"},"created_at":"2026-12-02T09:02:00Z"},
          {"id":13,"path":"src/a.rs","line":3,"original_line":3,"body":"Because","user":{"login":"ana"},"created_at":"2026-12-02T09:03:00Z","in_reply_to_id":12}
        ]"#;
        let c = parse_review_comments(text).unwrap();
        assert_eq!(c.len(), 4);
        assert_eq!(c[1].line, None, "outdated");
        assert_eq!(c[3].reply_to, Some(12));
        let t = threads(&c);
        let shape: Vec<Vec<u64>> = t.iter().map(|t| t.iter().map(|c| c.id).collect()).collect();
        assert_eq!(shape, vec![vec![12, 13], vec![11], vec![10]]);
    }

    #[test]
    fn diff_by_file() {
        let diff = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-x\n+y\n\
                    diff --git a/old name.txt b/new name.txt\nsimilarity index 90%\nrename from old name.txt\nrename to new name.txt\n";
        let f = split_diff(diff);
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].0, "src/a.rs");
        assert!(f[0].1.starts_with("diff --git") && f[0].1.ends_with("+y\n"));
        assert_eq!(f[1].0, "new name.txt");
        assert!(split_diff("").is_empty());
    }

    #[test]
    fn diff_paths_with_b_slash_quotes_and_deletions() {
        // A name with " b/" in it: the header alone reads it as "c.txt".
        let diff = "diff --git a/x b/c.txt b/x b/c.txt\nindex 1..2 100644\n--- a/x b/c.txt\n+++ b/x b/c.txt\n@@ -1 +1 @@\n-x\n+y\n\
                    diff --git \"a/\\321\\216.py\" \"b/\\321\\216.py\"\nnew file mode 100644\nindex 0..1\n--- /dev/null\n+++ \"b/\\321\\216.py\"\n@@ -0,0 +1 @@\n+++ not a header\n\
                    diff --git a/gone.py b/gone.py\ndeleted file mode 100644\nindex 1..0\n--- a/gone.py\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n\
                    diff --git a/old b/new dir/f.py b/new dir/f.py\nsimilarity index 50%\nrename from old b/new\nrename to new dir/f.py\nindex 1..2\n--- a/old b/new\n+++ b/new dir/f.py\n@@ -1 +1 @@\n-x\n+y\n";
        let paths: Vec<String> = split_diff(diff).into_iter().map(|f| f.0).collect();
        assert_eq!(paths, ["x b/c.txt", "ю.py", "gone.py", "new dir/f.py"]);
        assert_eq!(unquote_path("\"a\\\"b\\\\c\\tq\""), "a\"b\\c\tq");
        assert_eq!(unquote_path("plain"), "plain");
    }

    /// git ends the `---` and `+++` lines with a TAB when the name has a space, quoted or not.
    #[test]
    fn diff_paths_with_spaces_lose_gits_tab() {
        let diff = "diff --git a/my file.txt b/my file.txt\nindex 1..2 100644\n--- a/my file.txt\t\n+++ b/my file.txt\t\n@@ -1 +1 @@\n-x\n+y\n\
                    diff --git a/gone file.py b/gone file.py\ndeleted file mode 100644\nindex 1..0\n--- a/gone file.py\t\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n\
                    diff --git \"a/\\321\\216 x.py\" \"b/\\321\\216 x.py\"\nnew file mode 100644\nindex 0..1\n--- /dev/null\n+++ \"b/\\321\\216 x.py\"\t\n@@ -0,0 +1 @@\n+x\n\
                    diff --git \"a/t\\t\" \"b/t\\t\"\nindex 1..2 100644\n--- \"a/t\\t\"\n+++ \"b/t\\t\"\n@@ -1 +1 @@\n-x\n+y\n";
        let paths: Vec<String> = split_diff(diff).into_iter().map(|f| f.0).collect();
        assert_eq!(paths, ["my file.txt", "gone file.py", "ю x.py", "t\t"]);
    }

    #[test]
    fn rows_with_comments() {
        let diff = "diff --git a/a.py b/a.py\nindex 1..2 100644\n--- a/a.py\n+++ b/a.py\n@@ -1,3 +1,3 @@ def f():\n x = 1\n-y = 2\n+y = 3\n z = 4\n\\ No newline at end of file\n";
        let c = |id, line, reply_to, body: &str| ReviewComment {
            id,
            path: "a.py".into(),
            line,
            author: "bob".into(),
            body: body.into(),
            created: String::new(),
            reply_to,
        };
        let threads = vec![vec![c(1, Some(2), None, "Why  3?\n\nok"), c(2, Some(2), Some(1), "Because")], vec![c(3, None, None, "<!-- x -->Old")]];
        let rows = diff_rows(diff, &threads);
        let line = |kind, old, new, text: &str| DiffRow::Line { kind, old, new, text: text.into() };
        let com = |body: &str, reply, thread| DiffRow::Comment { author: "bob".into(), body: body.into(), reply, thread };
        assert_eq!(
            rows,
            vec![
                DiffRow::Header("@@ -1,3 +1,3 @@ def f():".into()),
                line(' ', Some(1), Some(1), "x = 1"),
                line('-', Some(2), None, "y = 2"),
                line('+', None, Some(2), "y = 3"),
                com("Why 3? ok", false, 1),
                com("Because", true, 1),
                line(' ', Some(3), Some(3), "z = 4"),
                DiffRow::Header("Outdated comments".into()),
                com("Old", false, 3),
            ]
        );
        let new_file = diff_rows("diff --git a/n b/n\nnew file mode 100644\n--- /dev/null\n+++ b/n\n@@ -0,0 +1 @@\n+hi\n", &[]);
        assert_eq!(new_file[0], DiffRow::Header("new file mode 100644".into()));
        assert_eq!(new_file[2], line('+', None, Some(1), "hi"));
    }

    #[test]
    fn body() {
        assert_eq!(plain_body("<!-- template -->\r\n## Summary\r\n\r\n\r\n\r\nText  \n<!-- open"), "## Summary\n\nText");
        assert_eq!(plain_body(""), "");
    }

    #[test]
    fn merge_state() {
        let mut d = parse_view(VIEW).unwrap();
        d.mergeable = "MERGEABLE".into();
        d.merge_state = "BLOCKED".into();
        let texts = |d: &PrDetail| merge_blockers(d).into_iter().map(|(t, hard)| format!("{t}{}", if hard { " !" } else { "" })).collect::<Vec<_>>();
        assert_eq!(texts(&d), ["1 check failing", "2 checks still running", "Changes requested", "Blocked by the branch's protection rules !"]);
        d.checks.clear();
        d.summary.review = "APPROVED".into();
        d.merge_state = "CLEAN".into();
        assert!(merge_blockers(&d).is_empty());
        d.mergeable = "CONFLICTING".into();
        d.merge_state = "DIRTY".into();
        assert_eq!(texts(&d), ["Conflicts with main: resolve them first !"]);
        d.summary.draft = true;
        assert_eq!(texts(&d)[0], "Draft: mark it ready for review on GitHub first !");
        d.summary.state = PrState::Merged;
        assert_eq!(texts(&d), ["Merged !"]);
        assert_eq!(d.head_oid, "abc123");
    }

    #[test]
    fn repo_list() {
        let text = r#"[{"description":"","name":"litebrisk","owner":{"id":"U1","login":"me"},"url":"https://github.com/me/litebrisk"},
                      {"description":"Notes","name":"notes","owner":{"login":"me"},"url":"https://github.com/me/notes"},{"name":"x"}]"#;
        let v = parse_repo_list(text).unwrap();
        assert_eq!(v.len(), 2);
        assert_eq!(v[0], GhRepo { full_name: "me/litebrisk".into(), url: "https://github.com/me/litebrisk".into(), description: String::new() });
        assert_eq!(v[1].description, "Notes");
    }

    #[test]
    fn merge_settings() {
        let m = parse_merge_settings(r#"{"mergeCommitAllowed":false,"squashMergeAllowed":true,"rebaseMergeAllowed":true,"deleteBranchOnMerge":true}"#).unwrap();
        assert_eq!(m, MergeSettings { methods: vec![MergeMethod::Squash, MergeMethod::Rebase], delete_branch: true });
        assert_eq!(parse_merge_settings("{}").unwrap().methods.len(), 3);
    }

    #[test]
    fn thread_states() {
        let text = r#"{"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[
            {"id":"PRRT_a","isResolved":true,"comments":{"nodes":[{"databaseId":12}]}},
            {"id":"PRRT_b","isResolved":false,"comments":{"nodes":[{"databaseId":10}]}},
            {"id":"PRRT_c","isResolved":false,"comments":{"nodes":[]}}]}}}}}"#;
        let t = parse_thread_states(text).unwrap();
        assert_eq!(t.len(), 2);
        assert_eq!(t[&12], ThreadState { id: "PRRT_a".into(), resolved: true });
        assert!(!t[&10].resolved);
        assert!(parse_thread_states(r#"{"data":{"repository":null}}"#).unwrap().is_empty());
    }

    #[test]
    fn write_calls() {
        let args = |w: &Write| w.call().args.join(" ");
        let input = |w: &Write| serde_json::from_str::<Value>(&w.call().input.unwrap()).unwrap();
        let c = Write::Comment { number: 7, body: "--looks good\n\"quoted\"".into() };
        assert_eq!(args(&c), "pr comment 7 --body-file -");
        assert_eq!(c.call().input.as_deref(), Some("--looks good\n\"quoted\""), "text goes through stdin, never as an argument");
        let note = LineNote { path: "src/a.rs".into(), line: 12, left: false, body: "Why?".into() };
        let l = Write::LineComment { number: 7, commit: "abc".into(), note: note.clone() };
        assert_eq!(args(&l), "api --method POST repos/{owner}/{repo}/pulls/7/comments --input -");
        assert_eq!(input(&l), serde_json::json!({"path":"src/a.rs","line":12,"side":"RIGHT","body":"Why?","commit_id":"abc"}));
        let r = Write::Reply { number: 7, to: 12, body: "Because".into() };
        assert_eq!(args(&r), "api --method POST repos/{owner}/{repo}/pulls/7/comments/12/replies --input -");
        assert_eq!(input(&r), serde_json::json!({"body":"Because"}));
        let res = Write::Resolve { thread: "PRRT_a".into(), resolve: true };
        assert!(args(&res).starts_with("api graphql -f query=mutation($id:ID!){resolveReviewThread("));
        assert!(args(&res).ends_with(" -f id=PRRT_a"));
        assert!(args(&Write::Resolve { thread: "PRRT_a".into(), resolve: false }).contains("unresolveReviewThread"));
        let old = LineNote { left: true, line: 3, ..note };
        let rv = Write::Review { number: 7, commit: "abc".into(), event: ReviewEvent::RequestChanges, body: "Needs a test".into(), notes: vec![old] };
        assert_eq!(args(&rv), "api --method POST repos/{owner}/{repo}/pulls/7/reviews --input -");
        assert_eq!(
            input(&rv),
            serde_json::json!({"commit_id":"abc","event":"REQUEST_CHANGES","body":"Needs a test","comments":[{"path":"src/a.rs","line":3,"side":"LEFT","body":"Why?"}]})
        );
        assert_eq!(rv.question(), "Request changes on #7 with 1 line comment?");
        let approve = Write::Review { number: 7, commit: "abc".into(), event: ReviewEvent::Approve, body: " ".into(), notes: vec![] };
        assert!(input(&approve).get("body").is_none(), "no empty summary");
        assert_eq!(approve.question(), "Approve #7?");
        let m = Write::Merge { number: 7, method: MergeMethod::Squash, delete_branch: true };
        assert_eq!(args(&m), "pr merge 7 --squash --delete-branch");
        assert!(m.call().input.is_none());
        assert_eq!(m.question(), "Squash and merge #7 and delete its branch?");
        assert_eq!(args(&Write::Merge { number: 7, method: MergeMethod::Rebase, delete_branch: false }), "pr merge 7 --rebase");
    }

    #[test]
    fn create_sends_the_body_on_stdin() {
        let body = "Fixes the parser.\n\n".to_string() + &"x".repeat(40_000);
        let pr = NewPr { title: "Parser fix".into(), body: body.clone(), base: " main ".into(), draft: true };
        let c = pr.call();
        assert_eq!(c.args, ["pr", "create", "--title", "Parser fix", "--body-file", "-", "--base", "main", "--draft"]);
        assert_eq!(c.input, Some(body));
        let c = NewPr { title: "t".into(), ..Default::default() }.call();
        assert_eq!(c.args, ["pr", "create", "--title", "t", "--body-file", "-"]);
    }

    #[test]
    fn errors() {
        let out = r#"{"message":"Validation Failed","errors":[{"resource":"PullRequestReviewComment","code":"custom","field":"pull_request_review_thread.line","message":"could not be resolved"}],"status":"422"}"#;
        assert_eq!(error_text(out, "gh: Validation Failed (HTTP 422)\n"), "Validation Failed (HTTP 422) · could not be resolved");
        assert_eq!(error_text(r#"{"message":"Not Found","status":"404"}"#, "gh: Not Found (HTTP 404)"), "Not Found (HTTP 404)");
        assert_eq!(
            error_text("", "GraphQL: Could not resolve to a node with the global id of 'x' (resolveReviewThread)"),
            "GraphQL: Could not resolve to a node with the global id of 'x' (resolveReviewThread)"
        );
        assert_eq!(
            error_text(r#"{"errors":["Can not approve your own pull request"]}"#, "gh: Unprocessable Entity (HTTP 422)"),
            "Unprocessable Entity (HTTP 422) · Can not approve your own pull request"
        );
        assert_eq!(error_text("", ""), "gh failed");
    }

    /// Writes to GitHub, so it is ignored by default. It only ever writes to the repository
    /// `LITEBRISK_IDE_PR_TEST_REPO` names (`owner/name`, a scratch one), on its pull request
    /// `LITEBRISK_IDE_PR_TEST_PR` (with at least one added line): a comment, a line comment, a reply,
    /// resolve and unresolve, a Comment review with a line comment. It never merges.
    /// `cargo test -p git -- --ignored live_writes`
    #[test]
    #[ignore = "writes to GitHub: set LITEBRISK_IDE_PR_TEST_REPO and LITEBRISK_IDE_PR_TEST_PR"]
    fn live_writes() {
        let Ok(repo) = std::env::var("LITEBRISK_IDE_PR_TEST_REPO") else {
            eprintln!("LITEBRISK_IDE_PR_TEST_REPO is not set: nothing is sent");
            return;
        };
        let number: u64 =
            std::env::var("LITEBRISK_IDE_PR_TEST_PR").expect("LITEBRISK_IDE_PR_TEST_PR: a pull request of the scratch repository").parse().expect("a number");
        let gh = Gh::find(Path::new(".")).expect("gh on PATH").on_repo(&repo);
        let d = gh.view(number).unwrap();
        let diff = gh.diff(number).unwrap();
        let (path, line) = diff
            .iter()
            .find_map(|(p, t)| {
                diff_rows(t, &[]).iter().find_map(|r| if let DiffRow::Line { kind: '+', new, .. } = r { new.map(|n| (p.clone(), n)) } else { None })
            })
            .expect("an added line");
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let say = |what: &str| format!("Litebrisk IDE live test {stamp}: {what}");
        gh.write(&Write::Comment { number, body: say("comment") }).unwrap();
        let note = LineNote { path, line, left: false, body: say("line comment") };
        let out = gh.write(&Write::LineComment { number, commit: d.head_oid.clone(), note: note.clone() }).unwrap();
        let id = json(&out).unwrap()["id"].as_u64().expect("the new comment's id");
        gh.write(&Write::Reply { number, to: id, body: say("reply") }).unwrap();
        let thread = gh.thread_states(number).unwrap().remove(&id).expect("its thread");
        gh.write(&Write::Resolve { thread: thread.id.clone(), resolve: true }).unwrap();
        assert!(gh.thread_states(number).unwrap()[&id].resolved);
        gh.write(&Write::Resolve { thread: thread.id, resolve: false }).unwrap();
        assert!(!gh.thread_states(number).unwrap()[&id].resolved);
        let notes = vec![LineNote { body: say("review line comment"), ..note }];
        gh.write(&Write::Review { number, commit: d.head_oid, event: ReviewEvent::Comment, body: say("review"), notes }).unwrap();
        // A reply to a comment that is not there: GitHub's reason comes back.
        let e = gh.write(&Write::Reply { number, to: 1, body: say("bad") }).unwrap_err();
        eprintln!("expected error: {e}");
        assert!(e.contains("404") || e.contains("Not Found"), "{e}");
        assert!(!gh.merge_settings().unwrap().methods.is_empty());
    }

    #[test]
    fn times() {
        let t = parse_iso("2026-12-02T11:06:02Z").unwrap();
        assert_eq!(parse_iso("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_iso("2000-03-01T00:00:00Z"), Some(951_868_800));
        assert_eq!(ago("2026-12-02T11:06:02Z", t + 30), "just now");
        assert_eq!(ago("2026-12-02T11:06:02Z", t + 3 * 3600), "3 hours ago");
        assert_eq!(ago("2026-12-02T11:06:02Z", t + 86_400), "1 day ago");
        assert_eq!(ago("garbage", t), "");
        assert_eq!(ago_short("2026-12-02T11:06:02Z", t + 2 * 86_400), "2d");
        assert_eq!(ago_short("2026-12-02T11:06:02Z", t + 5), "now");
    }
}
