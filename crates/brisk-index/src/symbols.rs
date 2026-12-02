//! The symbol index and the project's file list, in one flat file.
//!
//! Body layout (little-endian):
//!
//! ```text
//! counts   n_files u32, n_syms u32, strings_len u32, 0 u32
//! files    n_files × { path_off u32, path_len u32, size u64, mtime u64, first_sym u32 }  28 B
//! syms     n_syms  × { name_off u32, container_off u32, line u32, col u32, file u32,
//!                      name_len u16, container_len u16 }                                24 B
//! kinds    n_syms  × u8
//! (padding to 4)
//! strings  strings_len bytes of UTF-8: every path, name and container once
//! ```
//!
//! Files are in the file list's order (path order); a file's symbols are the range from its
//! `first_sym` to the next file's. `size` and `mtime` are the file's when it was parsed (0 and
//! 0 for files that have no symbols to read, which are never looked at), so an index built
//! again parses only files that changed since.

use crate::store::{self, u32_at, u64_at, Bytes, Writer};
use brisk_project::FileList;
use brisk_syntax::{Lang, OutlineKind, SyntaxTree};
use std::collections::HashMap;
use std::path::Path;
use std::time::UNIX_EPOCH;

const MAGIC: &[u8; 8] = b"BRSKSYM\0";
/// Bumped whenever the layout or what is extracted changes; an older file is rebuilt.
const VERSION: u32 = 1;
/// Files bigger than this have no symbols read (generated code, data dumps).
const MAX_FILE: u64 = 2 * 1024 * 1024;
/// Python files bigger than this are read line by line instead of parsed: they are nearly
/// always data (tables of phone prefixes, Unicode names) that take tree-sitter a second each.
const BIG_PYTHON: usize = 256 * 1024;
const FILE_REC: usize = 28;
const SYM_REC: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymKind {
    Class,
    Function,
    Method,
    /// A module-level variable or constant.
    Variable,
}

impl SymKind {
    fn from_u8(b: u8) -> SymKind {
        match b {
            0 => SymKind::Class,
            1 => SymKind::Function,
            2 => SymKind::Method,
            _ => SymKind::Variable,
        }
    }

    fn to_u8(self) -> u8 {
        self as u8
    }

    pub fn outline(self) -> OutlineKind {
        match self {
            SymKind::Class => OutlineKind::Class,
            SymKind::Function => OutlineKind::Function,
            SymKind::Method => OutlineKind::Method,
            SymKind::Variable => OutlineKind::Variable,
        }
    }

    fn of(k: OutlineKind) -> SymKind {
        match k {
            OutlineKind::Class => SymKind::Class,
            OutlineKind::Function => SymKind::Function,
            OutlineKind::Method => SymKind::Method,
            OutlineKind::Variable => SymKind::Variable,
        }
    }
}

/// One symbol: its name, the classes and functions around it (dotted, empty at the top
/// level), the file it is in (an index into the index's file list) and where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sym<'a> {
    pub name: &'a str,
    pub container: &'a str,
    pub kind: SymKind,
    pub file: u32,
    /// 0-based.
    pub line: u32,
    /// 0-based, in chars.
    pub col: u32,
}

/// A file's size and modification time (nanoseconds since 1970) when its symbols were read.
pub type Stamp = (u64, u64);

pub struct SymbolIndex {
    bytes: Bytes,
    /// Where the body starts in `bytes`.
    base: usize,
    n_files: usize,
    n_syms: usize,
    files_at: usize,
    syms_at: usize,
    kinds_at: usize,
    strings_at: usize,
}

/// Files that have symbols: Python, and JS / TS except minified bundles and declaration files.
pub fn has_symbols(rel: &str) -> bool {
    let ext = rel.rsplit_once('.').map_or("", |(_, e)| e);
    match ext {
        "py" | "pyi" => true,
        "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx" => !(rel.ends_with(".min.js") || rel.ends_with(".d.ts") || rel.ends_with(".bundle.js")),
        _ => false,
    }
}

/// A symbol as read from a file, before its strings are interned.
struct Raw {
    name: String,
    /// Index into the file's containers.
    container: u32,
    kind: SymKind,
    line: u32,
    col: u32,
}

/// What the build has for one file of the list.
enum Part {
    /// No symbols to read (another language, too big, unreadable): just its stamp.
    Empty(Stamp),
    /// Read now: the symbols and the dotted containers they refer to.
    Parsed(Stamp, Vec<Raw>, Vec<String>),
    /// Unchanged: the symbols of this file of the old index.
    Kept(Stamp, usize),
}

pub(crate) fn stamp_of(meta: &std::fs::Metadata) -> Stamp {
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64);
    (meta.len(), mtime)
}

/// The symbols of a file's text (empty for a language without symbols).
fn read_symbols(lang: Lang, text: &str) -> (Vec<Raw>, Vec<String>) {
    let mut tree = SyntaxTree::new(lang);
    tree.parse(text);
    // Line starts once, so a column costs a binary search and its own line instead of a
    // scan back through the file.
    let starts: Vec<usize> = std::iter::once(0).chain(memchr::memchr_iter(b'\n', text.as_bytes()).map(|i| i + 1)).collect();
    let col = |byte: usize| {
        let line_start = starts[starts.partition_point(|&s| s <= byte) - 1];
        text.get(line_start..byte).map_or(0, |t| t.chars().count() as u32)
    };
    // `containers[k]` is the dotted name of the k-th container met; `open[d]` the container
    // index of the item at depth d.
    let mut containers = vec![String::new()];
    let mut open: Vec<u32> = Vec::new();
    let mut out = Vec::new();
    for o in tree.outline(text) {
        open.truncate(o.depth);
        let container = open.last().copied().unwrap_or(0);
        out.push(Raw { name: o.name.clone(), container, kind: SymKind::of(o.kind), line: o.line as u32, col: col(o.byte) });
        let dotted = if container == 0 { o.name.clone() } else { format!("{}.{}", containers[container as usize], o.name) };
        containers.push(dotted);
        open.push(containers.len() as u32 - 1);
    }
    for o in tree.module_variables(text) {
        out.push(Raw { name: o.name.clone(), container: 0, kind: SymKind::of(o.kind), line: o.line as u32, col: col(o.byte) });
    }
    (out, containers)
}

/// The outline of a big Python file from its lines: `class` and `def` at any depth (methods
/// in classes), and names assigned at the top level, as the parser would give them for
/// ordinary code. Lines inside brackets and triple-quoted strings are skipped.
fn python_lines(text: &str) -> (Vec<Raw>, Vec<String>) {
    let mut containers = vec![String::new()];
    // Open classes and functions: indentation, kind, container index.
    let mut open: Vec<(usize, SymKind, u32)> = Vec::new();
    let mut out = Vec::new();
    let (mut depth, mut in_str): (i32, Option<&str>) = (0, None);
    for (n, line) in text.lines().enumerate() {
        let continued = depth > 0 || in_str.is_some();
        // Brackets and triple quotes on this line, for the lines after it.
        let b = line.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if let Some(q) = in_str {
                match line[i..].find(q) {
                    Some(k) => {
                        i += k + 3;
                        in_str = None;
                    }
                    None => break,
                }
                continue;
            }
            match b[i] {
                b'#' => break,
                b'"' | b'\'' => {
                    let q = line.get(i..i + 3).unwrap_or("");
                    if q == r#"""""# || q == "'''" {
                        in_str = Some(if q.starts_with('"') { r#"""""# } else { "'''" });
                        i += 3;
                        continue;
                    }
                    // A one-line string: on to its closing quote.
                    let c = b[i];
                    i += 1;
                    while i < b.len() && b[i] != c {
                        i += if b[i] == b'\\' { 2 } else { 1 };
                    }
                }
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => depth = (depth - 1).max(0),
                _ => {}
            }
            i += 1;
        }
        if continued {
            continue;
        }
        let body = line.trim_start();
        let indent = line.len() - body.len();
        if body.is_empty() || body.starts_with('#') {
            continue;
        }
        while open.last().is_some_and(|o| o.0 >= indent) {
            open.pop();
        }
        let ident = |s: &str| -> Option<(String, usize)> {
            let end = s.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(s.len());
            (end > 0 && !s.starts_with(|c: char| c.is_ascii_digit())).then(|| (s[..end].to_string(), end))
        };
        let decl = body
            .strip_prefix("class ")
            .map(|r| (SymKind::Class, r))
            .or_else(|| body.strip_prefix("def ").or_else(|| body.strip_prefix("async def ")).map(|r| (SymKind::Function, r)));
        if let Some((kind, rest)) = decl {
            let rest = rest.trim_start();
            let Some((name, _)) = ident(rest) else { continue };
            let container = open.last().map_or(0, |o| o.2);
            let kind = if kind == SymKind::Function && open.last().is_some_and(|o| o.1 == SymKind::Class) { SymKind::Method } else { kind };
            let col = line[..line.len() - rest.len()].chars().count() as u32;
            out.push(Raw { name: name.clone(), container, kind, line: n as u32, col });
            containers.push(if container == 0 { name } else { format!("{}.{}", containers[container as usize], name) });
            open.push((indent, kind, containers.len() as u32 - 1));
        } else if indent == 0 {
            if let Some((name, end)) = ident(body) {
                let rest = body[end..].trim_start();
                let assigned = (rest.starts_with('=') && !rest.starts_with("==")) || (rest.starts_with(':') && rest.contains('='));
                let keyword = matches!(name.as_str(), "if" | "elif" | "else" | "for" | "while" | "with" | "try" | "except" | "finally" | "return" | "lambda");
                if assigned && !keyword {
                    out.push(Raw { name, container: 0, kind: SymKind::Variable, line: n as u32, col: 0 });
                }
            }
        }
    }
    (out, containers)
}

fn read_part(path: &Path, rel: &str, stamp: Option<Stamp>, old: Option<(&SymbolIndex, &HashMap<&str, usize>)>) -> Part {
    if !has_symbols(rel) {
        return Part::Empty((0, 0));
    }
    let stamp = match stamp {
        Some(s) => s,
        None => match std::fs::metadata(path) {
            Ok(m) => stamp_of(&m),
            Err(_) => return Part::Empty((0, 0)),
        },
    };
    if let Some((idx, by_path)) = old {
        if let Some(&f) = by_path.get(rel) {
            if stamp.1 != 0 && idx.stamp(f) == stamp {
                return Part::Kept(stamp, f);
            }
        }
    }
    if stamp.0 > MAX_FILE {
        return Part::Empty(stamp);
    }
    let Some(lang) = Lang::from_path(path).filter(|l| *l == Lang::Python || l.is_js()) else { return Part::Empty(stamp) };
    let Some(text) = brisk_search::read_text(path) else { return Part::Empty(stamp) };
    let (syms, containers) = if lang == Lang::Python && text.len() > BIG_PYTHON { python_lines(&text) } else { read_symbols(lang, &text) };
    Part::Parsed(stamp, syms, containers)
}

fn stamps(list: &FileList) -> Vec<Option<Stamp>> {
    stamps_where(list, has_symbols)
}

/// The size and modification time of each file `keep` accepts, from listing its folder:
/// on Windows a folder listing carries both, where asking for each file separately costs a
/// system call that opens it. None where the listing did not have the file.
pub(crate) fn stamps_where(list: &FileList, keep: impl Fn(&str) -> bool) -> Vec<Option<Stamp>> {
    let mut by_dir: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, rel) in list.files.iter().enumerate() {
        if keep(rel) {
            by_dir.entry(rel.rsplit_once('/').map_or("", |(d, _)| d)).or_default().push(i);
        }
    }
    let dirs: Vec<(&str, Vec<usize>)> = by_dir.into_iter().collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || {
        let mut found: Vec<(usize, Stamp)> = Vec::new();
        loop {
            let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some((dir, files)) = dirs.get(k) else { break };
            let Ok(rd) = std::fs::read_dir(list.root.join(dir)) else { continue };
            let names: HashMap<&str, usize> = files.iter().map(|&i| (list.files[i].rsplit('/').next().unwrap_or(""), i)).collect();
            for e in rd.flatten() {
                let name = e.file_name();
                let Some(&i) = names.get(name.to_string_lossy().as_ref()) else { continue };
                if let Ok(m) = e.metadata() {
                    found.push((i, stamp_of(&m)));
                }
            }
        }
        found
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).clamp(1, 8).min(dirs.len() / 16 + 1);
    let mut out = vec![None; list.files.len()];
    std::thread::scope(|s| {
        let hs: Vec<_> = (0..threads).map(|_| s.spawn(work)).collect();
        for h in hs {
            for (i, st) in h.join().unwrap_or_default() {
                out[i] = Some(st);
            }
        }
    });
    out
}

/// Strings written once each.
#[derive(Default)]
struct Pool<'a> {
    bytes: Vec<u8>,
    seen: HashMap<&'a str, u32>,
}

impl<'a> Pool<'a> {
    fn add(&mut self, s: &'a str) -> u32 {
        if let Some(&at) = self.seen.get(s) {
            return at;
        }
        let at = self.bytes.len() as u32;
        self.bytes.extend_from_slice(s.as_bytes());
        self.seen.insert(s, at);
        at
    }
}

impl SymbolIndex {
    /// The index of the files of `list`, on several threads. Files whose size and
    /// modification time are those in `old` keep their symbols from it instead of being
    /// parsed again.
    pub fn build(list: &FileList, old: Option<&SymbolIndex>) -> SymbolIndex {
        Self::build_with(list, old, None, false)
    }

    /// `old` brought up to date with `list` when only the files in `changed` (relative
    /// paths) can differ from what `old` has: those and the files `old` does not have are
    /// read, every other file keeps its symbols without its folder being listed.
    pub fn update(list: &FileList, old: &SymbolIndex, changed: &std::collections::HashSet<String>) -> SymbolIndex {
        Self::build_with(list, Some(old), Some(changed), false)
    }

    /// Classes, functions and methods only (no module-level names): an environment's
    /// packages, where the names are what Search Everywhere looks for. Built on two threads
    /// in background mode.
    pub(crate) fn build_defs(list: &FileList, old: Option<&SymbolIndex>) -> SymbolIndex {
        Self::build_with(list, old, None, true)
    }

    fn build_with(list: &FileList, old: Option<&SymbolIndex>, changed: Option<&std::collections::HashSet<String>>, defs_only: bool) -> SymbolIndex {
        // A changed file is read again even when its size and time look the same.
        let by_path: Option<HashMap<&str, usize>> =
            old.map(|o| (0..o.n_files).map(|f| (o.path(f as u32), f)).filter(|(p, _)| !changed.is_some_and(|c| c.contains(*p))).collect());
        let old_ref = old.zip(by_path.as_ref());
        let n = list.files.len();
        let stamps = match (changed, old, &by_path) {
            (Some(changed), Some(o), Some(by)) => {
                list.files.iter().map(|rel| if changed.contains(rel) { None } else { by.get(rel.as_str()).map(|&f| o.stamp(f)) }).collect()
            }
            _ => stamps(list),
        };
        let next = std::sync::atomic::AtomicUsize::new(0);
        let work = || {
            let mut out = Vec::new();
            loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if i >= n {
                    break;
                }
                let rel = &list.files[i];
                let mut part = read_part(&list.root.join(rel), rel, stamps[i], old_ref);
                if let (true, Part::Parsed(_, raw, _)) = (defs_only, &mut part) {
                    raw.retain(|r| r.kind != SymKind::Variable);
                }
                out.push((i, part));
            }
            out
        };
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1)).clamp(1, 8).min(n / 256 + 1);
        // Installed packages: two threads in background mode, out of the way of the editor
        // and of the project's own index.
        let threads = if defs_only { threads.min(2) } else { threads };
        let mut parts: Vec<(usize, Part)> = if threads == 1 && !defs_only {
            work()
        } else {
            std::thread::scope(|s| {
                let hs: Vec<_> = (0..threads)
                    .map(|_| {
                        s.spawn(|| {
                            if defs_only {
                                brisk_platform::thread::background();
                            }
                            work()
                        })
                    })
                    .collect();
                hs.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
            })
        };
        parts.sort_unstable_by_key(|p| p.0);
        Self::assemble(list, &parts, old)
    }

    fn assemble(list: &FileList, parts: &[(usize, Part)], old: Option<&SymbolIndex>) -> SymbolIndex {
        let mut pool = Pool::default();
        let mut files = Writer::default();
        let mut syms = Writer::default();
        let mut kinds: Vec<u8> = Vec::new();
        let mut n_syms = 0u32;
        // One record: name and container (offset, length), then line, col, file, kind.
        let sym = |syms: &mut Writer, kinds: &mut Vec<u8>, name: (u32, usize), cont: (u32, usize), s: (u32, u32, u32, SymKind)| {
            syms.u32(name.0);
            syms.u32(cont.0);
            syms.u32(s.0);
            syms.u32(s.1);
            syms.u32(s.2);
            syms.u16(name.1 as u16);
            syms.u16(cont.1 as u16);
            kinds.push(s.3.to_u8());
        };
        for (i, part) in parts {
            let rel = list.files[*i].as_str();
            let path_off = pool.add(rel);
            let stamp = match part {
                Part::Empty(s) | Part::Parsed(s, ..) | Part::Kept(s, _) => *s,
            };
            files.u32(path_off);
            files.u32(rel.len() as u32);
            files.u64(stamp.0);
            files.u64(stamp.1);
            files.u32(n_syms);
            let file = *i as u32;
            match part {
                Part::Empty(_) => {}
                Part::Parsed(_, raw, containers) => {
                    for r in raw {
                        let c = containers[r.container as usize].as_str();
                        if r.name.len() > u16::MAX as usize || c.len() > u16::MAX as usize {
                            continue;
                        }
                        let (no, co) = (pool.add(&r.name), pool.add(c));
                        sym(&mut syms, &mut kinds, (no, r.name.len()), (co, c.len()), (r.line, r.col, file, r.kind));
                        n_syms += 1;
                    }
                }
                Part::Kept(_, f) => {
                    let o = old.expect("kept from an old index");
                    for k in o.file_syms(*f as u32) {
                        let s = o.get(k);
                        let (no, co) = (pool.add(s.name), pool.add(s.container));
                        sym(&mut syms, &mut kinds, (no, s.name.len()), (co, s.container.len()), (s.line, s.col, file, s.kind));
                        n_syms += 1;
                    }
                }
            }
        }
        let mut body = Writer::default();
        body.u32(parts.len() as u32);
        body.u32(n_syms);
        body.u32(pool.bytes.len() as u32);
        body.u32(0);
        body.0.extend_from_slice(&files.0);
        body.0.extend_from_slice(&syms.0);
        body.0.extend_from_slice(&kinds);
        while body.0.len() % 4 != 0 {
            body.0.push(0);
        }
        body.0.extend_from_slice(&pool.bytes);
        Self::from_body(Bytes::Owned(body.0), 0).expect("an index just built reads back")
    }

    /// Reads an index body at `base` of `bytes`, checking every offset in it.
    fn from_body(bytes: Bytes, base: usize) -> Option<SymbolIndex> {
        let b = &bytes.as_slice()[base..];
        let (n_files, n_syms, strings_len) = (u32_at(b, 0)? as usize, u32_at(b, 4)? as usize, u32_at(b, 8)? as usize);
        let files_at: usize = 16;
        let syms_at = files_at.checked_add(n_files.checked_mul(FILE_REC)?)?;
        let kinds_at = syms_at.checked_add(n_syms.checked_mul(SYM_REC)?)?;
        let strings_at = kinds_at.checked_add(n_syms)?.div_ceil(4) * 4;
        if b.len() != strings_at.checked_add(strings_len)? {
            return None;
        }
        let strings = std::str::from_utf8(&b[strings_at..]).ok()?;
        let ok = |off: u32, len: usize| {
            let (a, e) = (off as usize, off as usize + len);
            e <= strings.len() && strings.is_char_boundary(a) && strings.is_char_boundary(e)
        };
        let mut prev_first = 0;
        for f in 0..n_files {
            let r = files_at + f * FILE_REC;
            let first = u32_at(b, r + 24)?;
            if !ok(u32_at(b, r)?, u32_at(b, r + 4)? as usize) || first < prev_first || first as usize > n_syms {
                return None;
            }
            prev_first = first;
        }
        for s in 0..n_syms {
            let r = syms_at + s * SYM_REC;
            let nlen = u16::from_le_bytes(b[r + 20..r + 22].try_into().ok()?) as usize;
            let clen = u16::from_le_bytes(b[r + 22..r + 24].try_into().ok()?) as usize;
            if !ok(u32_at(b, r)?, nlen) || !ok(u32_at(b, r + 4)?, clen) || u32_at(b, r + 16)? as usize >= n_files {
                return None;
            }
        }
        Some(SymbolIndex { bytes, base, n_files, n_syms, files_at, syms_at, kinds_at, strings_at })
    }

    /// The index saved at `path`, or None when there is none or it is damaged or older.
    pub fn load(path: &Path) -> Option<SymbolIndex> {
        let (bytes, base) = store::load(path, MAGIC, VERSION)?;
        Self::from_body(bytes, base)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        store::save(path, MAGIC, VERSION, self.body())
    }

    fn body(&self) -> &[u8] {
        &self.bytes.as_slice()[self.base..]
    }

    /// Whether both hold the same files, stamps and symbols (an index built again over an
    /// unchanged project need not be saved).
    pub fn same_content(&self, other: &SymbolIndex) -> bool {
        self.body() == other.body()
    }

    /// Whether the index was read back from its file rather than built now.
    pub fn is_mapped(&self) -> bool {
        matches!(self.bytes, Bytes::Mapped(_))
    }

    pub fn len(&self) -> usize {
        self.n_syms
    }

    pub fn is_empty(&self) -> bool {
        self.n_syms == 0
    }

    pub fn file_count(&self) -> usize {
        self.n_files
    }

    /// Size of the index in bytes (as saved, without the header).
    pub fn size(&self) -> usize {
        self.body().len()
    }

    fn str_at(&self, off: u32, len: usize) -> &str {
        let s = &self.body()[self.strings_at + off as usize..self.strings_at + off as usize + len];
        // SAFETY: `from_body` checked that the pool is UTF-8 and that every range in the
        // index starts and ends on a char boundary of it.
        unsafe { std::str::from_utf8_unchecked(s) }
    }

    /// The path of file `f`, relative to the project root, with `/`.
    pub fn path(&self, f: u32) -> &str {
        let r = self.files_at + f as usize * FILE_REC;
        let b = self.body();
        self.str_at(u32_at(b, r).unwrap_or(0), u32_at(b, r + 4).unwrap_or(0) as usize)
    }

    pub fn stamp(&self, f: usize) -> Stamp {
        let r = self.files_at + f * FILE_REC;
        let b = self.body();
        (u64_at(b, r + 8).unwrap_or(0), u64_at(b, r + 16).unwrap_or(0))
    }

    fn first_sym(&self, f: usize) -> usize {
        if f >= self.n_files {
            return self.n_syms;
        }
        u32_at(self.body(), self.files_at + f * FILE_REC + 24).unwrap_or(0) as usize
    }

    /// The symbols of file `f`, as ids for [`SymbolIndex::get`].
    pub fn file_syms(&self, f: u32) -> std::ops::Range<u32> {
        self.first_sym(f as usize) as u32..self.first_sym(f as usize + 1) as u32
    }

    /// The project's files as a file list rooted at `root`.
    pub fn file_list(&self, root: &Path) -> FileList {
        FileList { root: root.to_path_buf(), files: (0..self.n_files as u32).map(|f| self.path(f).to_string()).collect() }
    }

    pub fn get(&self, id: u32) -> Sym<'_> {
        let b = self.body();
        let r = self.syms_at + id as usize * SYM_REC;
        let rec = &b[r..r + SYM_REC];
        let u = |at: usize| u32::from_le_bytes(rec[at..at + 4].try_into().unwrap());
        let nlen = u16::from_le_bytes([rec[20], rec[21]]) as usize;
        let clen = u16::from_le_bytes([rec[22], rec[23]]) as usize;
        Sym {
            name: self.str_at(u(0), nlen),
            container: self.str_at(u(4), clen),
            kind: SymKind::from_u8(b[self.kinds_at + id as usize]),
            file: u(16),
            line: u(8),
            col: u(12),
        }
    }

    /// The kind of symbol `id`, without reading the rest of it.
    pub fn kind(&self, id: u32) -> SymKind {
        SymKind::from_u8(self.body()[self.kinds_at + id as usize])
    }

    /// The name of symbol `id`, without reading the rest of it.
    pub fn name(&self, id: u32) -> &str {
        let b = self.body();
        let r = self.syms_at + id as usize * SYM_REC;
        self.str_at(u32::from_le_bytes(b[r..r + 4].try_into().unwrap()), u16::from_le_bytes([b[r + 20], b[r + 21]]) as usize)
    }

    pub fn iter(&self) -> impl Iterator<Item = Sym<'_>> {
        (0..self.n_syms as u32).map(|i| self.get(i))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("brisk-index-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("pkg")).unwrap();
        std::fs::write(d.join("pkg/models.py"), "class User:\n    def save(self):\n        pass\n\n    class Meta:\n        ordering = 1\n\nMAX_USERS = 10\n")
            .unwrap();
        std::fs::write(d.join("app.py"), "import os\n\ndef main():\n    pass\n").unwrap();
        std::fs::write(d.join("README.md"), "# readme\n").unwrap();
        std::fs::write(d.join("web.ts"), "export class Shop { buy(): void {} }\nexport function ünïcode() {}\n").unwrap();
        d
    }

    fn names(idx: &SymbolIndex) -> Vec<String> {
        idx.iter()
            .map(|s| {
                format!(
                    "{}:{}{}:{}:{}",
                    idx.path(s.file),
                    if s.container.is_empty() { String::new() } else { format!("{}.", s.container) },
                    s.name,
                    s.line,
                    s.col
                )
            })
            .collect()
    }

    #[test]
    fn builds_saves_and_loads() {
        let d = project("roundtrip");
        let list = FileList::scan(&d);
        let idx = SymbolIndex::build(&list, None);
        let got = names(&idx);
        for want in [
            "pkg/models.py:User:0:6",
            "pkg/models.py:User.save:1:8",
            "pkg/models.py:User.Meta:4:10",
            "pkg/models.py:MAX_USERS:7:0",
            "app.py:main:2:4",
            "web.ts:Shop:0:13",
        ] {
            assert!(got.iter().any(|g| g == want), "{want} in {got:?}");
        }
        assert!(got.iter().any(|g| g.starts_with("web.ts:ünïcode:")), "{got:?}");
        assert_eq!(idx.file_count(), 4, "every file of the list, also those without symbols");
        assert_eq!(idx.file_list(&d).files, list.files);
        assert_eq!(idx.get(0).kind, SymKind::Function, "app.py comes first");

        let cache = d.join("cache");
        let base = crate::cache_file(&cache, &d, "symbols");
        idx.save(&base).unwrap();
        let back = SymbolIndex::load(&base).unwrap();
        assert!(back.is_mapped());
        assert_eq!(names(&back), got);
        assert_eq!(back.kind(0), idx.kind(0));
        // Saved again while the last one is mapped: a new generation, read from then on.
        let again = SymbolIndex::build(&list, Some(&back));
        again.save(&base).unwrap();
        drop(back);
        let file = crate::store::newest(&base).unwrap();
        assert!(file.to_string_lossy().ends_with(".2"), "{file:?}");
        assert_eq!(names(&SymbolIndex::load(&base).unwrap()), got);

        // A damaged file, or one of another version, is no index.
        let mut bytes = std::fs::read(&file).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0x55;
        std::fs::write(&file, &bytes).unwrap();
        assert!(SymbolIndex::load(&base).is_none());
        bytes[last] ^= 0x55;
        bytes[8] = 99;
        std::fs::write(&file, &bytes).unwrap();
        assert!(SymbolIndex::load(&base).is_none());
        std::fs::write(&file, &bytes[..20]).unwrap();
        assert!(SymbolIndex::load(&base).is_none());
        assert!(SymbolIndex::load(&cache.join("missing")).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn big_python_files_by_lines() {
        let text = r#"import os
VERSION = '1'
TABLE: dict = {
    'a': 1,
    'class Fake': 2,
}

class Shop(Base):
    """Docs
    def not_this(self):
    """
    def buy(self, x=(1,
                     2)):
        def inner():
            pass

    async def pay(self): ...

def main():
    if x == 1:
        pass
"#;
        let (raw, containers) = python_lines(text);
        let got: Vec<String> = raw
            .iter()
            .map(|r| {
                let c = if r.container == 0 { String::new() } else { format!("{}.", containers[r.container as usize]) };
                format!("{:?} {c}{}:{}:{}", r.kind, r.name, r.line, r.col)
            })
            .collect();
        assert_eq!(
            got,
            [
                "Variable VERSION:1:0",
                "Variable TABLE:2:0",
                "Class Shop:7:6",
                "Method Shop.buy:11:8",
                "Function Shop.buy.inner:13:12",
                "Method Shop.pay:16:14",
                "Function main:18:4",
            ]
        );
    }

    #[test]
    fn rebuild_parses_only_changed_files() {
        let d = project("rebuild");
        let list = FileList::scan(&d);
        let first = SymbolIndex::build(&list, None);
        // A changed file (another size) is parsed again; the others are kept as they were,
        // which a file whose text changed without a new stamp shows.
        std::fs::write(d.join("app.py"), "def main():\n    pass\n\ndef helper():\n    pass\n").unwrap();
        let stamp = first.stamp(list.files.iter().position(|f| f == "pkg/models.py").unwrap());
        let models = d.join("pkg/models.py");
        let mtime = std::fs::metadata(&models).unwrap().modified().unwrap();
        // Longer than the old text: cut to the old size below, it stays text.
        std::fs::write(&models, format!("class Other:\n    pass{}", "\n".repeat(200))).unwrap();
        let f = std::fs::File::options().write(true).open(&models).unwrap();
        f.set_len(stamp.0).unwrap();
        f.set_modified(mtime).unwrap();
        drop(f);
        let second = SymbolIndex::build(&FileList::scan(&d), Some(&first));
        let got = names(&second);
        assert!(got.iter().any(|g| g == "app.py:helper:3:4"), "{got:?}");
        assert!(got.iter().any(|g| g == "pkg/models.py:User:0:6"), "kept: {got:?}");
        assert!(!got.iter().any(|g| g.contains("Other")), "{got:?}");
        // Told that it changed, it is read whatever its stamp.
        let changed: std::collections::HashSet<String> = ["pkg/models.py".to_string()].into();
        let third = SymbolIndex::update(&FileList::scan(&d), &second, &changed);
        let got = names(&third);
        assert!(got.iter().any(|g| g.starts_with("pkg/models.py:Other")), "{got:?}");
        assert!(got.iter().any(|g| g == "app.py:helper:3:4"), "{got:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn update_reads_only_the_named_files() {
        let d = project("update");
        let list = FileList::scan(&d);
        let first = SymbolIndex::build(&list, None);
        // Not named: kept as it was, even though it changed on disk.
        std::fs::write(
            d.join("app.py"),
            "def other():
    pass
",
        )
        .unwrap();
        std::fs::write(
            d.join("pkg/new.py"),
            "class Fresh:
    pass
",
        )
        .unwrap();
        let list = FileList::scan(&d);
        let changed = std::collections::HashSet::new();
        let got = names(&SymbolIndex::update(&list, &first, &changed));
        assert!(got.iter().any(|g| g == "app.py:main:2:4"), "{got:?}");
        assert!(got.iter().any(|g| g == "pkg/new.py:Fresh:0:6"), "a new file is read: {got:?}");
        let changed = ["app.py".to_string()].into();
        let up = SymbolIndex::update(&list, &first, &changed);
        assert!(up.same_content(&SymbolIndex::build(&list, None)));
        let _ = std::fs::remove_dir_all(&d);
    }
}
