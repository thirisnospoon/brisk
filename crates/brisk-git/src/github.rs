//! GitHub pull requests through the GitHub CLI (`gh`), as the Pull Requests tool window shows
//! them. Brisk keeps no token of its own: `gh` signs in (`gh auth login`) and picks the
//! repository from the folder's remotes, as it does in a terminal.
//!
//! Reading: the list (`gh pr list --json`), one pull request with its description, files,
//! reviews, comments and checks (`gh pr view --json`), its review comments on code (`gh api
//! .../pulls/N/comments`) and its diff (`gh pr diff`). Writing: checking out its branch
//! (`gh pr checkout`) and creating one from the current branch (`gh pr create`).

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
    for line in diff.split_inclusive('\n') {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            // `a/old b/new`; paths with spaces are not quoted by git unless they need it.
            let rest = rest.trim_end();
            let path = rest.rfind(" b/").map(|i| &rest[i + 3..]).unwrap_or(rest).trim_matches('"').to_string();
            out.push((path, String::new()));
        }
        if let Some(last) = out.last_mut() {
            last.1.push_str(line);
        }
    }
    out
}

/// A row of one file's diff as the Files tab shows it.
#[derive(Clone, Debug, PartialEq)]
pub enum DiffRow {
    /// A `@@ -a,b +c,d @@` header, or a note (new file, rename, binary).
    Header(String),
    /// `kind` is '+', '-' or ' '; line numbers in the old and the new file.
    Line { kind: char, old: Option<u32>, new: Option<u32>, text: String },
    /// A review comment, under the line it is on (`reply`: an answer in its thread).
    Comment { author: String, body: String, reply: bool },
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
            rows.push(DiffRow::Comment { author: c.author.clone(), body: one_line_body(&c.body), reply: i > 0 });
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

// --- Running gh ---------------------------------------------------------------------------

pub const LIST_FIELDS: &str = "number,title,author,headRefName,baseRefName,isDraft,state,updatedAt,reviewDecision";
pub const VIEW_FIELDS: &str =
    "number,title,body,author,state,isDraft,headRefName,baseRefName,url,createdAt,updatedAt,additions,deletions,files,reviews,comments,statusCheckRollup,reviewDecision";

/// What creating a pull request needs.
#[derive(Clone, Debug, Default)]
pub struct NewPr {
    pub title: String,
    pub body: String,
    /// Empty: the repository's default branch.
    pub base: String,
    pub draft: bool,
}

/// `gh` in a repository folder.
#[derive(Clone, Debug)]
pub struct Gh {
    root: PathBuf,
    exe: PathBuf,
}

/// Why there is no list.
pub const NO_GH: &str = "GitHub CLI (gh) is not installed. Install it from cli.github.com, run gh auth login, then Refresh.";

impl Gh {
    /// `gh` from `BRISK_GH` or PATH, for the repository at `root`; `None` when not installed.
    pub fn find(root: &Path) -> Option<Gh> {
        let exe = std::env::var_os("BRISK_GH").map(PathBuf::from).or_else(|| which("gh"))?;
        Some(Gh { root: root.to_path_buf(), exe })
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(&self.exe);
        c.args(args)
            .current_dir(&self.root)
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("NO_COLOR", "1")
            .env("GH_PAGER", "")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null());
        brisk_platform::process::no_window(&mut c);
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

    /// Creates a pull request from the current branch (which must be pushed); returns its URL.
    pub fn create(&self, pr: &NewPr) -> Result<String, String> {
        let mut args = vec!["pr", "create", "--title", &pr.title, "--body", &pr.body];
        if !pr.base.trim().is_empty() {
            args.extend(["--base", pr.base.trim()]);
        }
        if pr.draft {
            args.push("--draft");
        }
        let out = self.run(&args)?;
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
      "additions":95,"deletions":2,"reviewDecision":"CHANGES_REQUESTED",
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
        let com = |body: &str, reply| DiffRow::Comment { author: "bob".into(), body: body.into(), reply };
        assert_eq!(
            rows,
            vec![
                DiffRow::Header("@@ -1,3 +1,3 @@ def f():".into()),
                line(' ', Some(1), Some(1), "x = 1"),
                line('-', Some(2), None, "y = 2"),
                line('+', None, Some(2), "y = 3"),
                com("Why 3? ok", false),
                com("Because", true),
                line(' ', Some(3), Some(3), "z = 4"),
                DiffRow::Header("Outdated comments".into()),
                com("Old", false),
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
