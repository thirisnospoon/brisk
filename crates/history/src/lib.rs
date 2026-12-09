//! Local History, like PyCharm's: a copy of a file at every save, when it is opened with
//! contents we have not seen, after an external change, before a revert, a refactoring, a
//! reformat or a delete. Kept for 5 days (at most 200 revisions per file, 200 MB in all) in
//! `<config dir>/LocalHistory/<hash of the path>/` as gzip (`<ms>-<label>.txt.gz`; older
//! plain `.txt` revisions are still read); user labels ("Put Label") in `labels.tsv` there.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const KEEP: Duration = Duration::from_secs(5 * 24 * 3600);
const MAX_REVISIONS: usize = 200;
const MAX_BYTES: usize = 2 * 1024 * 1024;
/// All revisions together: beyond it the oldest go first.
const MAX_TOTAL: u64 = 200 * 1024 * 1024;
/// Files and bytes kept when a folder is deleted.
const MAX_TREE_FILES: usize = 2000;
const MAX_TREE_BYTES: u64 = 32 * 1024 * 1024;
/// Files and folders [`record_path`] looks at in all, kept or not.
const MAX_TREE_ENTRIES: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Label {
    Saved,
    Opened,
    External,
    BeforeRevert,
    BeforeRefactor,
    BeforeReformat,
    Deleted,
}

impl Label {
    fn slug(self) -> &'static str {
        match self {
            Label::Saved => "saved",
            Label::Opened => "opened",
            Label::External => "external",
            Label::BeforeRevert => "before-revert",
            Label::BeforeRefactor => "before-refactor",
            Label::BeforeReformat => "before-reformat",
            Label::Deleted => "deleted",
        }
    }
    fn from_slug(s: &str) -> Self {
        match s {
            "opened" => Label::Opened,
            "external" => Label::External,
            "before-revert" => Label::BeforeRevert,
            "before-refactor" => Label::BeforeRefactor,
            "before-reformat" => Label::BeforeReformat,
            "deleted" => Label::Deleted,
            _ => Label::Saved,
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Label::Saved => "Saved",
            Label::Opened => "Opened",
            Label::External => "External change",
            Label::BeforeRevert => "Before revert",
            Label::BeforeRefactor => "Before refactoring",
            Label::BeforeReformat => "Before reformat",
            Label::Deleted => "Deleted",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Revision {
    /// Milliseconds since the Unix epoch.
    pub at: u64,
    pub label: Label,
    file: PathBuf,
}

impl Revision {
    /// The revision's text. An error, never an empty text, when the file cannot be read or
    /// unpacked: reverting to "" would empty the file.
    pub fn text(&self) -> Result<String, String> {
        let bytes = std::fs::read(&self.file).map_err(|e| format!("Cannot read the revision: {e}"))?;
        if self.file.extension().is_some_and(|e| e == "gz") {
            gunzip(&bytes).ok_or_else(|| "The revision is damaged (it does not unpack)".to_string())
        } else {
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        }
    }

    /// "just now", "5 min ago", "3 h ago", "2 days ago".
    pub fn age(&self) -> String {
        age(self.at)
    }
}

/// "just now", "5 min ago", "3 h ago", "2 days ago" for a time in ms since the epoch.
pub fn age(at: u64) -> String {
    let secs = now_ms().saturating_sub(at) / 1000;
    match secs {
        0..=44 => "just now".into(),
        45..=3599 => format!("{} min ago", (secs + 30) / 60),
        3600..=86_399 => format!("{} h ago", secs / 3600),
        _ if secs < 2 * 86_400 => "yesterday".into(),
        _ => format!("{} days ago", secs / 86_400),
    }
}

fn gzip(text: &str) -> std::io::Result<Vec<u8>> {
    use std::io::Write;
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(text.as_bytes())?;
    e.finish()
}

fn gunzip(bytes: &[u8]) -> Option<String> {
    use std::io::Read;
    let mut s = String::new();
    flate2::read::GzDecoder::new(bytes).read_to_string(&mut s).ok()?;
    Some(s)
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn root() -> PathBuf {
    platform::dirs::config_dir().join("LocalHistory")
}

/// A path as a comparable key: forward slashes, lowercase (Windows paths).
fn key(file: &Path) -> String {
    file.to_string_lossy().replace('\\', "/").to_lowercase()
}

/// FNV-1a of the lowercased path: one folder per file.
fn dir_for(file: &Path) -> PathBuf {
    dir_in(&root(), file)
}

fn dir_in(root: &Path, file: &Path) -> PathBuf {
    let key = key(file);
    let mut h: u64 = 0xcbf29ce484222325;
    for b in key.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    root.join(format!("{h:016x}"))
}

/// Revisions of `file`, newest first.
pub fn revisions(file: &Path) -> Vec<Revision> {
    revisions_in(&dir_for(file))
}

fn revisions_in(dir: &Path) -> Vec<Revision> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<Revision> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let stem = name.strip_suffix(".txt.gz").or_else(|| name.strip_suffix(".txt"))?;
            let (at, label) = stem.split_once('-')?;
            Some(Revision { at: at.parse().ok()?, label: Label::from_slug(label), file: e.path() })
        })
        .collect();
    v.sort_by_key(|r| std::cmp::Reverse(r.at));
    v
}

/// [`record`] on a worker thread, for callers on the UI thread without a `Context` (save,
/// reload): it reads the newest revision back and gzips. One thread keeps the order of
/// revisions of a file.
pub fn record_later(file: PathBuf, text: String, label: Label) {
    use std::sync::{mpsc, OnceLock};
    static TX: OnceLock<mpsc::Sender<(PathBuf, String, Label)>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<(PathBuf, String, Label)>();
        // If the thread cannot start, `rx` is dropped and every send fails into the fallback.
        let _ = std::thread::Builder::new().name("local-history".into()).spawn(move || {
            for (f, t, l) in rx {
                record(&f, &t, l);
            }
        });
        tx
    });
    if let Err(mpsc::SendError((f, t, l))) = tx.send((file, text, label)) {
        record(&f, &t, l);
    }
}

/// Keep `text` (with '\n' line ends) as a revision of `file`, unless it equals the newest one.
/// Calls from several threads (the save worker, the UI thread) take turns: each reads the
/// newest revision and writes the next one as a whole.
pub fn record(file: &Path, text: &str, label: Label) {
    if text.len() > MAX_BYTES || std::env::var_os("LITEBRISK_IDE_NO_LOCAL_HISTORY").is_some() {
        return;
    }
    if record_in(&root(), file, text, label, CHECK_EVERY) {
        cleanup_later();
    }
}

/// Bytes of revisions written since the last check of the [`MAX_TOTAL`] budget.
static WRITTEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// How much may be written between two checks of the budget (it is checked at startup too).
const CHECK_EVERY: u64 = 16 * 1024 * 1024;

/// Changes to one file's folder take turns: [`record_in`] for a whole revision, [`cleanup_in`]
/// one folder (or one file) at a time, so a record on the UI thread never waits for a scan
/// of all of Local History.
fn turn() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// [`cleanup`] on its own thread, one at a time: [`record`] runs on the UI thread too.
fn cleanup_later() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static RUNNING: AtomicBool = AtomicBool::new(false);
    if RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new().name("local-history-cleanup".into()).spawn(|| {
        cleanup();
        RUNNING.store(false, Ordering::Release);
    });
    if spawned.is_err() {
        RUNNING.store(false, Ordering::Release);
    }
}

/// Writes the revision; returns whether the [`MAX_TOTAL`] budget is due a check (every
/// `check_every` bytes written).
fn record_in(root: &Path, file: &Path, text: &str, label: Label, check_every: u64) -> bool {
    let _turn = turn();
    let dir = dir_in(root, file);
    let revs = revisions_in(&dir);
    if revs.first().is_some_and(|r| r.text().is_ok_and(|t| t == text)) {
        // Same text: a delete still marks it, so the folder history shows the file as gone.
        if label != Label::Deleted {
            return false;
        }
    }
    if std::fs::create_dir_all(&dir).is_err() {
        return false;
    }
    // Each file is written whole or not at all (a temp file swapped in): a crash halfway
    // leaves no truncated revision behind.
    let path_file = dir.join("path.txt");
    if std::fs::read(&path_file).ok().as_deref() != Some(file.to_string_lossy().as_bytes()) {
        let _ = platform::fs::write_atomic(&path_file, file.to_string_lossy().as_bytes());
    }
    let mut at = now_ms();
    if let Some(r) = revs.first() {
        at = at.max(r.at + 1);
    }
    // Gzip: source text shrinks 3-5 times, so 200 revisions of a file cost little disk.
    let (name, bytes) = match gzip(text) {
        Ok(gz) => (format!("{at}-{}.txt.gz", label.slug()), gz),
        Err(_) => (format!("{at}-{}.txt", label.slug()), text.as_bytes().to_vec()),
    };
    let mut check_budget = false;
    if platform::fs::write_atomic(&dir.join(name), &bytes).is_ok() {
        use std::sync::atomic::Ordering;
        // The budget for all files, checked as revisions add up, not only at startup.
        if WRITTEN.fetch_add(bytes.len() as u64, Ordering::Relaxed) + bytes.len() as u64 >= check_every {
            WRITTEN.store(0, Ordering::Relaxed);
            check_budget = true;
        }
    }
    // Old revisions go (always keeping the newest).
    let cutoff = now_ms().saturating_sub(KEEP.as_millis() as u64);
    for (i, r) in revs.iter().enumerate() {
        if i + 1 >= MAX_REVISIONS || r.at < cutoff {
            let _ = std::fs::remove_file(&r.file);
        }
    }
    check_budget
}

/// Keep `file` (or every text file under it, for a folder) as it is on disk, before a delete,
/// move or rename. Folders: at most [`MAX_TREE_FILES`] files, without VCS and venv folders.
/// Symlinks and junctions are not followed (a delete removes the link, not its target, and a
/// junction loop would never end), and the walk stops after [`MAX_TREE_ENTRIES`] entries so a
/// folder of 50k images does not freeze the UI thread it runs on.
pub fn record_path(path: &Path, label: Label) {
    let (mut n, mut bytes, mut seen) = (0, 0u64, 0usize);
    let mut stack = vec![path.to_path_buf()];
    while let Some(p) = stack.pop() {
        seen += 1;
        if seen > MAX_TREE_ENTRIES {
            return;
        }
        let Ok(meta) = std::fs::symlink_metadata(&p) else { continue };
        if meta.is_dir() {
            let Ok(rd) = std::fs::read_dir(&p) else { continue };
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if !matches!(name.as_str(), ".git" | ".venv" | "venv" | "node_modules" | "__pycache__" | ".idea" | ".litebrisk-ide" | ".brisk") {
                    stack.push(e.path());
                }
            }
        } else if meta.is_file() && meta.len() as usize <= MAX_BYTES {
            if n >= MAX_TREE_FILES || bytes + meta.len() > MAX_TREE_BYTES {
                return;
            }
            if let Ok(text) = std::fs::read_to_string(&p) {
                record(&p, &text.replace("\r\n", "\n"), label);
                n += 1;
                bytes += meta.len();
            }
        }
    }
}

/// A revision of some file under a folder (Show History on a folder).
#[derive(Clone, Debug)]
pub struct Change {
    pub path: PathBuf,
    pub rev: Revision,
}

/// The revisions of every file under `dir` (deleted ones too), newest first, at most `limit`.
pub fn history_under(dir: &Path, limit: usize) -> Vec<Change> {
    let prefix = key(dir);
    let prefix = if prefix.ends_with('/') { prefix } else { format!("{prefix}/") };
    let Ok(rd) = std::fs::read_dir(root()) else { return Vec::new() };
    let mut v = Vec::new();
    for e in rd.flatten() {
        let Ok(path) = std::fs::read_to_string(e.path().join("path.txt")) else { continue };
        let path = PathBuf::from(path.trim());
        if !key(&path).starts_with(&prefix) {
            continue;
        }
        for rev in revisions_in(&e.path()) {
            v.push(Change { path: path.clone(), rev });
        }
    }
    v.sort_by_key(|c| std::cmp::Reverse(c.rev.at));
    v.truncate(limit);
    v
}

/// A named point in time of a project ("Put Label").
#[derive(Clone, Debug, PartialEq)]
pub struct UserLabel {
    pub at: u64,
    pub name: String,
}

fn labels_file() -> PathBuf {
    root().join("labels.tsv")
}

/// `labels.tsv` is appended to by [`put_label`] and rewritten by [`cleanup`]: in this process
/// they take turns.
fn labels_turn() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Put a label on the project at `project` now.
pub fn put_label(project: &Path, name: &str) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(root())?;
    let name = name.replace(['\t', '\n', '\r'], " ");
    let line = format!("{}\t{}\t{}\n", now_ms(), key(project), name.trim());
    let _turn = labels_turn();
    // One write of a whole line in append mode: lines from other Litebrisk IDE windows do not mix.
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(labels_file())?;
    f.write_all(line.as_bytes())
}

/// Drop the labels older than `cutoff`. The file is replaced whole (a temporary file renamed
/// over it), and only while it still holds what was read: a label another Litebrisk IDE window put
/// meanwhile is read again rather than lost.
fn prune_labels(path: &Path, cutoff: u64) {
    let _turn = labels_turn();
    for _ in 0..3 {
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let keep: Vec<&str> = text.lines().filter(|l| l.split('\t').next().and_then(|a| a.parse::<u64>().ok()).is_some_and(|a| a >= cutoff)).collect();
        if keep.len() == text.lines().count() {
            return;
        }
        let tmp = path.with_extension(format!("tsv.tmp{}", std::process::id()));
        if std::fs::write(&tmp, keep.iter().map(|l| format!("{l}\n")).collect::<String>()).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return;
        }
        if std::fs::read_to_string(path).is_ok_and(|now| now == text) && platform::fs::replace_atomic(&tmp, path).is_ok() {
            return;
        }
        let _ = std::fs::remove_file(&tmp);
    }
}

/// The labels of the project that contains `path` (or is `path`), newest first.
pub fn labels_for(path: &Path) -> Vec<UserLabel> {
    let Ok(text) = std::fs::read_to_string(labels_file()) else { return Vec::new() };
    parse_labels(&text, &key(path), now_ms().saturating_sub(KEEP.as_millis() as u64))
}

fn parse_labels(text: &str, k: &str, cutoff: u64) -> Vec<UserLabel> {
    let mut v: Vec<UserLabel> = text
        .lines()
        .filter_map(|l| {
            let mut it = l.splitn(3, '\t');
            let at: u64 = it.next()?.parse().ok()?;
            let project = it.next()?.trim_end_matches('/');
            let name = it.next()?.to_string();
            let inside = k == project || k.starts_with(&format!("{project}/"));
            (inside && at >= cutoff).then_some(UserLabel { at, name })
        })
        .collect();
    v.sort_by_key(|r| std::cmp::Reverse(r.at));
    v
}

/// Drop revisions older than [`KEEP`] (the newest of a file stays), then the oldest ones
/// until all fit in [`MAX_TOTAL`]; empty folders and old labels go too. Returns (files
/// removed, bytes kept). Run once at startup, off the UI thread.
pub fn cleanup() -> (usize, u64) {
    cleanup_in(&root(), now_ms().saturating_sub(KEEP.as_millis() as u64), MAX_TOTAL)
}

fn cleanup_in(root: &Path, cutoff: u64, max_total: u64) -> (usize, u64) {
    let Ok(rd) = std::fs::read_dir(root) else { return (0, 0) };
    let mut removed = 0;
    // (at, size, file)
    let mut all: Vec<(u64, u64, PathBuf)> = Vec::new();
    for e in rd.flatten() {
        if !e.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let _turn = turn();
        let revs = revisions_in(&e.path());
        if revs.is_empty() {
            let _ = std::fs::remove_dir_all(e.path());
            continue;
        }
        for (i, r) in revs.iter().enumerate() {
            if i > 0 && r.at < cutoff {
                if std::fs::remove_file(&r.file).is_ok() {
                    removed += 1;
                }
                continue;
            }
            let size = std::fs::metadata(&r.file).map(|m| m.len()).unwrap_or(0);
            all.push((r.at, size, r.file.clone()));
        }
    }
    let mut total: u64 = all.iter().map(|a| a.1).sum();
    if total > max_total {
        all.sort_by_key(|a| a.0);
        for (_, size, file) in &all {
            if total <= max_total {
                break;
            }
            let _turn = turn();
            if std::fs::remove_file(file).is_ok() {
                removed += 1;
                total -= size;
                if let Some(dir) = file.parent() {
                    if revisions_in(dir).is_empty() {
                        let _ = std::fs::remove_dir_all(dir);
                    }
                }
            }
        }
    }
    prune_labels(&root.join("labels.tsv"), cutoff);
    (removed, total)
}

/// Lines added / removed going from `old` to `new` ("+3 −1").
pub fn change_summary(old: &str, new: &str) -> String {
    let rows = git::align(old, new);
    let (mut add, mut del) = (0, 0);
    for r in &rows {
        match r.kind {
            git::RowKind::Added => add += 1,
            git::RowKind::Deleted => del += 1,
            git::RowKind::Modified => {
                add += 1;
                del += 1;
            }
            _ => {}
        }
    }
    if add == 0 && del == 0 {
        "same as now".into()
    } else {
        format!("+{add} −{del} vs now")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rev(dir: &Path, at: u64, text: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(format!("{at}-saved.txt")), text).unwrap();
    }

    #[test]
    fn cleanup_keeps_newest_and_fits_budget() {
        let root = std::env::temp_dir().join(format!("litebrisk-lh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let a = root.join("a");
        let b = root.join("b");
        // a: two old revisions and a recent one; b: only an old one (the newest stays).
        rev(&a, 100, "old1");
        rev(&a, 200, "old2");
        rev(&a, 5000, "new");
        rev(&b, 150, "b-old");
        std::fs::write(root.join("labels.tsv"), "50\tc:/p\told\n6000\tc:/p\tnew\n").unwrap();
        let (removed, total) = cleanup_in(&root, 1000, u64::MAX);
        assert_eq!((removed, total), (2, 3 + 5));
        assert_eq!(revisions_in(&a).iter().map(|r| r.at).collect::<Vec<_>>(), vec![5000]);
        assert_eq!(revisions_in(&b).len(), 1);
        assert_eq!(std::fs::read_to_string(root.join("labels.tsv")).unwrap(), "6000\tc:/p\tnew\n");
        // A 4-byte budget drops the oldest ("b-old", 5 bytes) and its folder, keeps "new".
        let (removed, total) = cleanup_in(&root, 0, 4);
        assert_eq!((removed, total), (1, 3));
        assert!(!b.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn gzip_round_trip() {
        let dir = std::env::temp_dir().join(format!("litebrisk-lh-gz-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = "def f():\n    return 'привет'\n".repeat(50);
        std::fs::write(dir.join("7-saved.txt.gz"), gzip(&text).unwrap()).unwrap();
        std::fs::write(dir.join("5-opened.txt"), "plain").unwrap();
        let revs = revisions_in(&dir);
        assert_eq!(revs.iter().map(|r| (r.at, r.label)).collect::<Vec<_>>(), vec![(7, Label::Saved), (5, Label::Opened)]);
        assert_eq!(revs[0].text().unwrap(), text);
        assert_eq!(revs[1].text().unwrap(), "plain");
        assert!(std::fs::metadata(dir.join("7-saved.txt.gz")).unwrap().len() < text.len() as u64 / 5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_revision_is_an_error_not_an_empty_text() {
        let dir = std::env::temp_dir().join(format!("litebrisk-lh-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let gz = gzip("some text").unwrap();
        std::fs::write(dir.join("9-saved.txt.gz"), &gz[..gz.len() / 2]).unwrap();
        assert!(revisions_in(&dir)[0].text().is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Threads that record at once each get their own revision (none overwrites another),
    /// and the size budget holds as revisions are added, not only at startup.
    #[test]
    fn record_from_many_threads_within_budget() {
        let root = std::env::temp_dir().join(format!("litebrisk-lh-threads-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let file = Path::new("c:/p/a.py");
        let threads: Vec<_> = (0..8)
            .map(|t| {
                let root = root.clone();
                std::thread::spawn(move || {
                    for i in 0..5 {
                        record_in(&root, file, &format!("thread {t} edit {i}\n"), Label::Saved, u64::MAX);
                    }
                })
            })
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        let revs = revisions_in(&dir_in(&root, file));
        assert_eq!(revs.len(), 40);
        let texts: std::collections::HashSet<String> = revs.iter().map(|r| r.text().unwrap()).collect();
        assert_eq!(texts.len(), 40);
        let _ = std::fs::remove_dir_all(&root);
        // A budget of a few revisions, checked after every write.
        let other = Path::new("c:/p/b.py");
        for i in 0..20 {
            if record_in(&root, other, &format!("{i} {}", "x".repeat(4000 + i)), Label::Saved, 0) {
                cleanup_in(&root, now_ms().saturating_sub(KEEP.as_millis() as u64), 200);
            }
        }
        let revs = revisions_in(&dir_in(&root, other));
        let total: u64 = revs.iter().map(|r| std::fs::metadata(&r.file).unwrap().len()).sum();
        assert!(total <= 200 && revs.len() < 20, "{total} bytes in {} revisions", revs.len());
        assert!(revs[0].text().unwrap().starts_with("19 "), "the newest stays");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn labels_belong_to_their_project() {
        let text = "100\tc:/work/app\tbefore upgrade\n200\tc:/work/other\tx\n300\tc:/work/app\tfixed\n";
        let v = parse_labels(text, "c:/work/app/src/main.py", 0);
        assert_eq!(v.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), vec!["fixed", "before upgrade"]);
        assert!(parse_labels(text, "c:/work/application/x.py", 0).is_empty());
        assert_eq!(parse_labels(text, "c:/work/app", 150).len(), 1);
    }
}
