//! A trigram index for Find in Files: for each three-byte sequence, the files that contain
//! it. A query becomes a condition on trigrams (all of `def`, `ef `, `f p`, … for
//! `def parse`; one of two sets for `foo|bar`), and only the files that meet it are read and
//! searched as before, so the results are those of a full scan.
//!
//! Text is indexed folded: ASCII letters in lower case, and the two non-ASCII letters whose
//! case folds to an ASCII one (the Kelvin sign and the long s) as that letter, so a query is
//! answered the same with and without Match case. In a search that ignores case, trigrams
//! with other non-ASCII bytes are not required (`Ж` and `ж` differ in every byte).
//!
//! Body layout (little-endian):
//!
//! ```text
//! counts    n_files u32, n_trigrams u32, postings_len u32, strings_len u32
//! files     n_files × { path_off u32, path_len u32, size u64, mtime u64, flags u32 }  28 B
//! trigrams  n_trigrams × { trigram u32, postings_off u32, count u32 }                12 B
//! postings  file ids of each trigram, ascending, as varint deltas
//! strings   the paths
//! ```
//!
//! A file's flags say whether it was indexed (text a search reads) or left out (binary,
//! too big or unreadable, which a search skips as well).

use crate::store::{self, u32_at, u64_at, Bytes, Writer};
use brisk_project::FileList;
use regex_syntax::hir::{Class, Hir, HirKind};
use std::collections::HashMap;
use std::path::Path;

const MAGIC: &[u8; 8] = b"BRSKTRI\0";
const VERSION: u32 = 1;
const FILE_REC: usize = 28;
const TRI_REC: usize = 12;
/// As in `brisk_search`: bigger files are not searched.
const MAX_FILE: u64 = 10 * 1024 * 1024;
const INDEXED: u32 = 1;

pub struct TrigramIndex {
    bytes: Bytes,
    base: usize,
    n_files: usize,
    n_tri: usize,
    files_at: usize,
    tri_at: usize,
    postings_at: usize,
    strings_at: usize,
}

/// Folds `b` as the index does (see the module docs).
fn fold(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            // U+212A KELVIN SIGN folds to k, U+017F LATIN SMALL LETTER LONG S to s.
            0xE2 if b.get(i + 1..i + 3) == Some(&[0x84, 0xAA]) => {
                out.push(b'k');
                i += 3;
            }
            0xC5 if b.get(i + 1) == Some(&0xBF) => {
                out.push(b's');
                i += 2;
            }
            c => {
                out.push(c.to_ascii_lowercase());
                i += 1;
            }
        }
    }
    out
}

fn tri(a: u8, b: u8, c: u8) -> u32 {
    (a as u32) << 16 | (b as u32) << 8 | c as u32
}

/// The distinct trigrams of a file's folded text, sorted.
fn trigrams_of(text: &[u8], seen: &mut [u64], out: &mut Vec<u32>) {
    out.clear();
    let f = fold(text);
    for w in f.windows(3) {
        let t = tri(w[0], w[1], w[2]);
        let (word, bit) = (t as usize / 64, 1u64 << (t % 64));
        if seen[word] & bit == 0 {
            seen[word] |= bit;
            out.push(t);
        }
    }
    for &t in out.iter() {
        seen[t as usize / 64] = 0;
    }
    out.sort_unstable();
}

fn varint(out: &mut Vec<u8>, mut v: u32) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// What the build has for one file.
enum Part {
    /// Not searched (binary, too big, unreadable).
    Skipped((u64, u64)),
    Read((u64, u64), Vec<u32>),
    /// Unchanged: the trigrams are those of this file of the old index.
    Kept((u64, u64), usize),
}

impl TrigramIndex {
    /// The index of the files of `list`, on several threads; files with the size and
    /// modification time they had in `old` are not read again.
    pub fn build(list: &FileList, old: Option<&TrigramIndex>) -> TrigramIndex {
        Self::build_with(list, old, None)
    }

    /// `old` brought up to date with `list` when only the files in `changed` (relative
    /// paths) can differ from what `old` has: those and the files `old` does not have are
    /// read, every other file keeps its trigrams without its folder being listed.
    pub fn update(list: &FileList, old: &TrigramIndex, changed: &std::collections::HashSet<String>) -> TrigramIndex {
        Self::build_with(list, Some(old), Some(changed))
    }

    fn build_with(list: &FileList, old: Option<&TrigramIndex>, changed: Option<&std::collections::HashSet<String>>) -> TrigramIndex {
        // A changed file is read again even when its size and time look the same.
        let by_path: Option<HashMap<&str, usize>> =
            old.map(|o| (0..o.n_files).map(|f| (o.path(f), f)).filter(|(p, _)| !changed.is_some_and(|c| c.contains(*p))).collect());
        let stamps = match (changed, old, &by_path) {
            (Some(changed), Some(o), Some(by)) => {
                list.files.iter().map(|rel| if changed.contains(rel) { None } else { by.get(rel.as_str()).map(|&f| o.stamp(f)) }).collect()
            }
            _ => crate::symbols::stamps_where(list, |_| true),
        };
        let n = list.files.len();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let work = || {
            let mut seen = vec![0u64; 1 << 18];
            let mut out = Vec::new();
            let mut buf = Vec::new();
            loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if i >= n {
                    break;
                }
                let rel = list.files[i].as_str();
                let path = list.root.join(rel);
                let stamp = stamps[i].or_else(|| std::fs::metadata(&path).ok().map(|m| crate::symbols::stamp_of(&m))).unwrap_or((0, 0));
                if let (Some(o), Some(by)) = (old, &by_path) {
                    if let Some(&f) = by.get(rel) {
                        if stamp.1 != 0 && o.stamp(f) == stamp {
                            out.push((i, if o.indexed(f) { Part::Kept(stamp, f) } else { Part::Skipped(stamp) }));
                            continue;
                        }
                    }
                }
                let part = match read_text_bytes(&path, stamp.0) {
                    Some(bytes) => {
                        trigrams_of(&bytes, &mut seen, &mut buf);
                        Part::Read(stamp, buf.clone())
                    }
                    None => Part::Skipped(stamp),
                };
                out.push((i, part));
            }
            out
        };
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1)).clamp(1, 8).min(n / 256 + 1);
        let mut parts: Vec<(usize, Part)> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..threads).map(|_| s.spawn(work)).collect();
            hs.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        });
        parts.sort_unstable_by_key(|p| p.0);

        // Postings of the files read now, per trigram, in file order (so ascending).
        let mut post: HashMap<u32, (Vec<u8>, u32, u32)> = HashMap::new();
        // Old file id -> new one, for the files kept from `old`.
        let mut kept = old.map(|o| vec![u32::MAX; o.n_files]);
        let mut strings: Vec<u8> = Vec::new();
        let mut files = Writer::default();
        for (i, part) in &parts {
            let i32 = *i as u32;
            let rel = list.files[*i].as_str();
            files.u32(strings.len() as u32);
            files.u32(rel.len() as u32);
            strings.extend_from_slice(rel.as_bytes());
            let (stamp, flags) = match part {
                Part::Skipped(s) => (*s, 0),
                Part::Read(s, _) | Part::Kept(s, _) => (*s, INDEXED),
            };
            files.u64(stamp.0);
            files.u64(stamp.1);
            files.u32(flags);
            match part {
                Part::Skipped(_) => {}
                Part::Read(_, ts) => {
                    for &t in ts {
                        let e = post.entry(t).or_insert_with(|| (Vec::new(), 0, 0));
                        varint(&mut e.0, if e.2 == 0 { i32 } else { i32 - e.1 });
                        e.1 = i32;
                        e.2 += 1;
                    }
                }
                Part::Kept(_, f) => {
                    if let Some(k) = kept.as_mut() {
                        k[*f] = i32;
                    }
                }
            }
        }
        let mut keys: Vec<u32> = post.keys().copied().collect();
        if let Some(o) = old.filter(|_| kept.as_ref().is_some_and(|k| k.iter().any(|&n| n != u32::MAX))) {
            keys.extend((0..o.n_tri).map(|k| o.key(k)));
        }
        keys.sort_unstable();
        keys.dedup();
        let mut table = Writer::default();
        let mut postings: Vec<u8> = Vec::new();
        let mut ids: Vec<u32> = Vec::new();
        for &t in &keys {
            ids.clear();
            if let Some((bytes, _, count)) = post.get(&t) {
                decode(bytes, *count as usize, &mut ids);
            }
            if let (Some(o), Some(k)) = (old, &kept) {
                let fresh = ids.len();
                let mut from_old = Vec::new();
                o.postings_into(t, &mut from_old);
                ids.extend(from_old.into_iter().filter_map(|f| k.get(f as usize).copied().filter(|&n| n != u32::MAX)));
                // The two sets are disjoint: no duplicates to drop.
                if ids.len() > fresh {
                    ids.sort_unstable();
                }
            }
            if ids.is_empty() {
                continue;
            }
            table.u32(t);
            table.u32(postings.len() as u32);
            table.u32(ids.len() as u32);
            let mut prev = 0;
            for (n, &id) in ids.iter().enumerate() {
                varint(&mut postings, if n == 0 { id } else { id - prev });
                prev = id;
            }
        }
        let n_keys = table.0.len() / TRI_REC;
        let mut body = Writer::default();
        body.u32(parts.len() as u32);
        body.u32(n_keys as u32);
        body.u32(postings.len() as u32);
        body.u32(strings.len() as u32);
        body.0.extend_from_slice(&files.0);
        body.0.extend_from_slice(&table.0);
        body.0.extend_from_slice(&postings);
        body.0.extend_from_slice(&strings);
        Self::from_body(Bytes::Owned(body.0), 0).expect("an index just built reads back")
    }

    fn from_body(bytes: Bytes, base: usize) -> Option<TrigramIndex> {
        let b = &bytes.as_slice()[base..];
        let (n_files, n_tri, plen, slen) = (u32_at(b, 0)? as usize, u32_at(b, 4)? as usize, u32_at(b, 8)? as usize, u32_at(b, 12)? as usize);
        let files_at: usize = 16;
        let tri_at = files_at.checked_add(n_files.checked_mul(FILE_REC)?)?;
        let postings_at = tri_at.checked_add(n_tri.checked_mul(TRI_REC)?)?;
        let strings_at = postings_at.checked_add(plen)?;
        if b.len() != strings_at.checked_add(slen)? {
            return None;
        }
        let strings = std::str::from_utf8(&b[strings_at..]).ok()?;
        for f in 0..n_files {
            let r = files_at + f * FILE_REC;
            let (off, len) = (u32_at(b, r)? as usize, u32_at(b, r + 4)? as usize);
            if off + len > slen || !strings.is_char_boundary(off) || !strings.is_char_boundary(off + len) {
                return None;
            }
        }
        let mut prev = None;
        for t in 0..n_tri {
            let r = tri_at + t * TRI_REC;
            let (key, off) = (u32_at(b, r)?, u32_at(b, r + 4)? as usize);
            if off > plen || prev.is_some_and(|p| p >= key) {
                return None;
            }
            prev = Some(key);
        }
        Some(TrigramIndex { bytes, base, n_files, n_tri, files_at, tri_at, postings_at, strings_at })
    }

    pub fn load(path: &Path) -> Option<TrigramIndex> {
        let (bytes, base) = store::load(path, MAGIC, VERSION)?;
        Self::from_body(bytes, base)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        store::save(path, MAGIC, VERSION, self.body())
    }

    fn body(&self) -> &[u8] {
        &self.bytes.as_slice()[self.base..]
    }

    pub fn same_content(&self, other: &TrigramIndex) -> bool {
        self.body() == other.body()
    }

    /// Size of the index in bytes (as saved, without the header).
    pub fn size(&self) -> usize {
        self.body().len()
    }

    pub fn file_count(&self) -> usize {
        self.n_files
    }

    pub fn path(&self, f: usize) -> &str {
        let b = self.body();
        let r = self.files_at + f * FILE_REC;
        let (off, len) = (u32_at(b, r).unwrap_or(0) as usize, u32_at(b, r + 4).unwrap_or(0) as usize);
        let s = &b[self.strings_at + off..self.strings_at + off + len];
        // SAFETY: `from_body` checked that the paths are UTF-8 on char boundaries.
        unsafe { std::str::from_utf8_unchecked(s) }
    }

    fn stamp(&self, f: usize) -> (u64, u64) {
        let b = self.body();
        let r = self.files_at + f * FILE_REC;
        (u64_at(b, r + 8).unwrap_or(0), u64_at(b, r + 16).unwrap_or(0))
    }

    fn indexed(&self, f: usize) -> bool {
        u32_at(self.body(), self.files_at + f * FILE_REC + 24).unwrap_or(0) & INDEXED != 0
    }

    fn key(&self, k: usize) -> u32 {
        u32_at(self.body(), self.tri_at + k * TRI_REC).unwrap_or(0)
    }

    /// The ids of the files that contain trigram `t`, ascending.
    fn postings(&self, t: u32) -> Vec<u32> {
        let mut out = Vec::new();
        self.postings_into(t, &mut out);
        out
    }

    fn postings_into(&self, t: u32, out: &mut Vec<u32>) {
        let (mut lo, mut hi) = (0, self.n_tri);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.key(mid) < t {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if lo >= self.n_tri || self.key(lo) != t {
            return;
        }
        let b = self.body();
        let r = self.tri_at + lo * TRI_REC;
        let (off, count) = (u32_at(b, r + 4).unwrap_or(0) as usize, u32_at(b, r + 8).unwrap_or(0) as usize);
        let end = if lo + 1 < self.n_tri { u32_at(b, r + TRI_REC + 4).unwrap_or(0) as usize } else { self.strings_at - self.postings_at };
        decode(&b[self.postings_at + off..self.postings_at + end.max(off)], count, out);
    }
}

impl TrigramIndex {
    /// The files (ids, ascending) that meet `plan`: None when any file can.
    fn eval(&self, plan: &Plan) -> Option<Vec<u32>> {
        match plan {
            Plan::All => None,
            Plan::Tri(t) => Some(self.postings(*t)),
            Plan::And(v) => {
                let mut sets: Vec<Vec<u32>> = v.iter().filter_map(|p| self.eval(p)).collect();
                sets.sort_by_key(Vec::len);
                let mut it = sets.into_iter();
                let mut acc = it.next()?;
                for s in it {
                    if acc.is_empty() {
                        break;
                    }
                    acc = intersect(&acc, &s);
                }
                Some(acc)
            }
            Plan::Or(v) => {
                let mut acc: Vec<u32> = Vec::new();
                for p in v {
                    acc.extend(self.eval(p)?);
                }
                acc.sort_unstable();
                acc.dedup();
                Some(acc)
            }
        }
    }

    /// The files Find in Files has to read for a query with this `plan`, as positions in the
    /// file list the index was built over: those that meet the plan, and every file for
    /// which `dirty` says its text may have changed since. None when the plan does not narrow
    /// the search (read every file).
    pub fn candidates(&self, plan: &Plan, dirty: impl Fn(usize) -> bool) -> Option<Vec<usize>> {
        let hits = self.eval(plan)?;
        let mut out = Vec::with_capacity(hits.len());
        let mut h = hits.iter().peekable();
        for f in 0..self.n_files {
            let hit = h.peek() == Some(&&(f as u32));
            if hit {
                h.next();
            }
            if (hit && self.indexed(f)) || dirty(f) {
                out.push(f);
            }
        }
        Some(out)
    }

    /// Whether the index was built over exactly these files, in this order.
    pub fn covers(&self, files: &[String]) -> bool {
        files.len() == self.n_files && files.iter().enumerate().all(|(f, p)| self.path(f) == p)
    }
}

fn intersect(a: &[u32], b: &[u32]) -> Vec<u32> {
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                out.push(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
    out
}

/// `count` varint deltas from `b`, appended to `out` as ids. Stops early on a short stream.
fn decode(b: &[u8], count: usize, out: &mut Vec<u32>) {
    let (mut at, mut cur) = (0, 0u32);
    for k in 0..count {
        let (mut v, mut shift) = (0u32, 0);
        loop {
            let Some(&byte) = b.get(at) else { return };
            at += 1;
            v |= ((byte & 0x7f) as u32) << shift;
            shift += 7;
            if byte & 0x80 == 0 || shift > 28 {
                break;
            }
        }
        cur = if k == 0 { v } else { cur.wrapping_add(v) };
        out.push(cur);
    }
}

/// A file's bytes as `brisk_search` reads them for a search: None for binary or too big.
fn read_text_bytes(path: &Path, size: u64) -> Option<Vec<u8>> {
    if size > MAX_FILE {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() as u64 > MAX_FILE || memchr::memchr(0, &bytes[..bytes.len().min(8192)]).is_some() {
        return None;
    }
    Some(bytes)
}

/// Which files can match a query: a condition on trigrams.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Any file can (the query has no three bytes that every match contains).
    All,
    Tri(u32),
    And(Vec<Plan>),
    Or(Vec<Plan>),
}

impl Plan {
    fn and(v: Vec<Plan>) -> Plan {
        let mut out = Vec::new();
        for p in v {
            match p {
                Plan::All => {}
                Plan::And(inner) => out.extend(inner),
                p => out.push(p),
            }
        }
        out.sort_by_key(|p| format!("{p:?}"));
        out.dedup();
        match out.len() {
            0 => Plan::All,
            1 => out.pop().unwrap_or(Plan::All),
            _ => Plan::And(out),
        }
    }

    fn or(v: Vec<Plan>) -> Plan {
        let mut out = Vec::new();
        for p in v {
            match p {
                Plan::All => return Plan::All,
                Plan::Or(inner) => out.extend(inner),
                p => out.push(p),
            }
        }
        out.sort_by_key(|p| format!("{p:?}"));
        out.dedup();
        match out.len() {
            0 => Plan::All,
            1 => out.pop().unwrap_or(Plan::All),
            _ => Plan::Or(out),
        }
    }
}

/// Exact strings sets bigger than this stop being expanded.
const MAX_SET: usize = 16;

/// What every match of a piece of the pattern looks like: one of `exact` (when known and
/// small), and in any case meeting `plan`.
struct Info {
    exact: Option<Vec<Vec<u8>>>,
    plan: Plan,
}

struct Planner {
    /// Trigrams with non-ASCII bytes are not required (a search that ignores case).
    ascii_only: bool,
}

impl Planner {
    fn set_plan(&self, set: &[Vec<u8>]) -> Plan {
        Plan::or(
            set.iter()
                .map(|s| {
                    if s.len() < 3 {
                        return Plan::All;
                    }
                    Plan::and(s.windows(3).filter(|w| !self.ascii_only || w.iter().all(u8::is_ascii)).map(|w| Plan::Tri(tri(w[0], w[1], w[2]))).collect())
                })
                .collect(),
        )
    }

    fn whole(&self, i: Info) -> Plan {
        match &i.exact {
            Some(set) => Plan::and(vec![i.plan.clone(), self.set_plan(set)]),
            None => i.plan,
        }
    }

    fn info(&self, h: &Hir) -> Info {
        let exact = |set: Vec<Vec<u8>>| Info { exact: Some(set), plan: Plan::All };
        let any = Info { exact: None, plan: Plan::All };
        match h.kind() {
            HirKind::Empty | HirKind::Look(_) => exact(vec![Vec::new()]),
            HirKind::Literal(l) => exact(vec![fold(&l.0)]),
            HirKind::Class(c) => {
                let mut set: Vec<Vec<u8>> = Vec::new();
                match c {
                    Class::Unicode(u) => {
                        let n: u32 = u.ranges().iter().map(|r| r.end() as u32 - r.start() as u32 + 1).sum();
                        if n as usize > MAX_SET {
                            return any;
                        }
                        for r in u.ranges() {
                            for ch in r.start()..=r.end() {
                                set.push(fold(ch.encode_utf8(&mut [0; 4]).as_bytes()));
                            }
                        }
                    }
                    Class::Bytes(b) => {
                        let n: usize = b.ranges().iter().map(|r| (r.end() - r.start()) as usize + 1).sum();
                        if n > MAX_SET {
                            return any;
                        }
                        for r in b.ranges() {
                            for byte in r.start()..=r.end() {
                                set.push(fold(&[byte]));
                            }
                        }
                    }
                }
                set.sort();
                set.dedup();
                exact(set)
            }
            HirKind::Capture(c) => self.info(&c.sub),
            HirKind::Repetition(r) => {
                if r.min == 0 {
                    return if r.max == Some(0) { exact(vec![Vec::new()]) } else { any };
                }
                let sub = self.info(&r.sub);
                if r.min == 1 && r.max == Some(1) {
                    return sub;
                }
                Info { exact: None, plan: self.whole(sub) }
            }
            HirKind::Concat(items) => {
                let mut plans = Vec::new();
                let mut run: Option<Vec<Vec<u8>>> = Some(vec![Vec::new()]);
                let mut broken = false;
                for it in items {
                    let i = self.info(it);
                    plans.push(i.plan);
                    match (run.take(), i.exact) {
                        (Some(a), Some(b)) if a.len() * b.len() <= MAX_SET => {
                            let mut p = Vec::with_capacity(a.len() * b.len());
                            for x in &a {
                                for y in &b {
                                    p.push([x.as_slice(), y.as_slice()].concat());
                                }
                            }
                            p.sort();
                            p.dedup();
                            run = Some(p);
                        }
                        (a, b) => {
                            if let Some(a) = a {
                                plans.push(self.set_plan(&a));
                            }
                            broken = true;
                            run = b;
                        }
                    }
                }
                if broken {
                    if let Some(a) = run {
                        plans.push(self.set_plan(&a));
                    }
                    Info { exact: None, plan: Plan::and(plans) }
                } else {
                    Info { exact: run, plan: Plan::and(plans) }
                }
            }
            HirKind::Alternation(items) => {
                let infos: Vec<Info> = items.iter().map(|i| self.info(i)).collect();
                if infos.iter().all(|i| i.exact.is_some() && i.plan == Plan::All) {
                    let mut set: Vec<Vec<u8>> = infos.iter().flat_map(|i| i.exact.clone().unwrap_or_default()).collect();
                    set.sort();
                    set.dedup();
                    if set.len() <= MAX_SET {
                        return exact(set);
                    }
                }
                Info { exact: None, plan: Plan::or(infos.into_iter().map(|i| self.whole(i)).collect()) }
            }
        }
    }
}

/// The trigram condition of a Find in Files query (`opts` as for [`brisk_search::Query`]):
/// every file that has a match meets it.
pub fn plan(opts: &brisk_search::Options) -> Plan {
    let mut pat = if opts.regex { opts.query.clone() } else { regex_syntax::escape(&opts.query) };
    if opts.whole_words {
        pat = format!(r"\b(?:{pat})\b");
    }
    let Ok(hir) = regex_syntax::ParserBuilder::new().multi_line(true).build().parse(&pat) else { return Plan::All };
    let p = Planner { ascii_only: !opts.case_sensitive };
    let i = p.info(&hir);
    p.whole(i)
}

#[cfg(test)]
mod tests {
    use super::*;
    use brisk_search::{Options, Query};
    use std::sync::atomic::AtomicBool;

    fn t(s: &str) -> Plan {
        let b = s.as_bytes();
        Plan::Tri(tri(b[0], b[1], b[2]))
    }

    fn opts(q: &str, regex: bool, case: bool, words: bool) -> Options {
        Options { query: q.into(), regex, case_sensitive: case, whole_words: words, ..Default::default() }
    }

    #[test]
    fn plans() {
        assert_eq!(plan(&opts("abcd", false, false, false)), Plan::and(vec![t("abc"), t("bcd")]));
        assert_eq!(plan(&opts("ABcd", false, true, false)), Plan::and(vec![t("abc"), t("bcd")]));
        assert_eq!(plan(&opts("ab", false, false, false)), Plan::All);
        assert_eq!(plan(&opts("foo|barx", true, false, false)), Plan::or(vec![t("foo"), Plan::and(vec![t("bar"), t("arx")])]));
        assert_eq!(plan(&opts("a.*b", true, false, false)), Plan::All);
        assert_eq!(plan(&opts(r"\w+", true, false, false)), Plan::All);
        assert_eq!(plan(&opts("(abc)+x", true, false, false)), t("abc"));
        assert_eq!(plan(&opts(r"def \w+\(self", true, false, false)), Plan::and(vec![t("def"), t("ef "), t("(se"), t("sel"), t("elf")]));
        // A small class is expanded: `[bc]at` is `bat` or `cat`.
        assert_eq!(plan(&opts("[bc]at", true, true, false)), Plan::or(vec![t("bat"), t("cat")]));
        // Not ASCII and ignoring case: not required.
        assert_eq!(plan(&opts("жук", false, false, false)), Plan::All);
        assert_ne!(plan(&opts("жук", false, true, false)), Plan::All);
    }

    fn project(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("brisk-tri-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("pkg/sub")).unwrap();
        let w = |p: &str, b: &[u8]| std::fs::write(d.join(p), b).unwrap();
        w("pkg/models.py", b"class User:\n    def save(self):\n        return self.Parse_Value(1)\n\nMAX_USERS = 10\n");
        w("pkg/sub/views.py", b"def parse(text):\r\n    # TODO: Kelvin \xe2\x84\xaa and long \xc5\xbf\r\n    return text.upper()\r\n");
        w("app.py", b"import os\n\ndef main():\n    print('\xd0\x96\xd1\x83\xd0\xba \xd0\xb6\xd1\x83\xd0\xba Gr\xc3\xb6\xc3\x9fe')\n");
        w("README.md", b"# Read me\nfoo bar baz foobar\nKITTEN kitten\n");
        w("data.bin", b"abc\0def parse");
        w("latin1.txt", b"caf\xe9 parse\n");
        w("long.txt", "xyz ".repeat(5000).as_bytes());
        w("empty.py", b"");
        d
    }

    /// Search over the candidates, with match file ids put back into the full list.
    fn narrowed(root: &Path, files: &[String], idx: &TrigramIndex, o: &Options, q: &Query) -> Option<brisk_search::Results> {
        let c = idx.candidates(&plan(o), |_| false)?;
        let sub: Vec<String> = c.iter().map(|&i| files[i].clone()).collect();
        let mut r = brisk_search::search(root, &sub, q, usize::MAX, &AtomicBool::new(false));
        for m in &mut r.matches {
            m.file = c[m.file];
        }
        Some(r)
    }

    fn check(root: &Path, files: &[String], idx: &TrigramIndex, o: &Options) -> bool {
        let Ok(q) = Query::new(o) else { return false };
        let full = brisk_search::search(root, files, &q, usize::MAX, &AtomicBool::new(false));
        let Some(r) = narrowed(root, files, idx, o, &q) else { return false };
        assert_eq!(r.matches, full.matches, "{o:?}");
        assert_eq!(r.files_with_matches, full.files_with_matches, "{o:?}");
        true
    }

    #[test]
    fn narrowed_search_finds_what_the_scan_finds() {
        let d = project("exact");
        let list = FileList::scan(&d);
        let idx = TrigramIndex::build(&list, None);
        assert!(idx.covers(&list.files));
        let fixed = [
            "parse",
            "PARSE",
            "def parse",
            "Parse_Value",
            "self",
            "kitten",
            "KITTEN",
            "\u{212a}itten",
            "kelvin \u{212a}",
            "long \u{17f}",
            "long s",
            "LONG S",
            "Жук",
            "жук",
            "Größe",
            "grösse",
            "café",
            "foobar",
            "xyz xyz",
            "return",
            "MAX_USERS = 10",
            "\r\n    #",
            "nothing here at all",
        ];
        let regexes =
            [r"def \w+\(", r"foo|baz", r"(?i)ret[u]rn", r"[Kk]itten", r"x.z", r"^class \w+", r"bar\b", r"fo+bar", r"MAX_\w+ = \d+", r"(par|sav)e", r"\d{2}"];
        let mut narrowed_any = 0;
        for case in [false, true] {
            for words in [false, true] {
                for q in fixed {
                    narrowed_any += check(&d, &list.files, &idx, &opts(q, false, case, words)) as usize;
                }
                for q in regexes {
                    narrowed_any += check(&d, &list.files, &idx, &opts(q, true, case, words)) as usize;
                }
            }
        }
        assert!(narrowed_any > 40, "{narrowed_any}");
        // Every substring of the files' text, in both cases.
        let texts: Vec<String> = list.files.iter().filter_map(|f| brisk_search::read_text(&d.join(f))).collect();
        let mut seed = 7u64;
        for _ in 0..400 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let text = &texts[(seed >> 33) as usize % texts.len()];
            let chars: Vec<char> = text.chars().collect();
            if chars.len() < 4 {
                continue;
            }
            let at = (seed >> 20) as usize % (chars.len() - 3);
            let len = 3 + (seed >> 40) as usize % 6;
            let q: String = chars[at..(at + len).min(chars.len())].iter().collect();
            let q = if seed & 1 == 0 { q.to_uppercase() } else { q };
            check(&d, &list.files, &idx, &opts(&q, false, seed & 2 == 0, false));
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn rebuild_reads_only_changed_files_and_saves() {
        let d = project("rebuild");
        let list = FileList::scan(&d);
        let first = TrigramIndex::build(&list, None);
        let file = d.join("idx").join("tri");
        first.save(&file).unwrap();
        let loaded = TrigramIndex::load(&file).unwrap();
        assert!(loaded.same_content(&first));
        assert!(TrigramIndex::build(&list, Some(&loaded)).same_content(&first));
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(d.join("pkg/models.py"), "class Account:\n    pass\n").unwrap();
        std::fs::write(d.join("pkg/sub/new.py"), "def fresh_name(): pass\n").unwrap();
        std::fs::remove_file(d.join("README.md")).unwrap();
        let list = FileList::scan(&d);
        assert!(!loaded.covers(&list.files));
        let again = TrigramIndex::build(&list, Some(&loaded));
        assert!(again.same_content(&TrigramIndex::build(&list, None)));
        let o = opts("fresh_name", false, true, false);
        assert_eq!(again.candidates(&plan(&o), |_| false).unwrap().len(), 1);
        // The old index does not know the new text: a caller must treat the file as dirty.
        let o = opts("Account", false, true, false);
        assert_eq!(first.candidates(&plan(&o), |_| false), Some(vec![]));
        // An update reads the named files and keeps the rest.
        std::fs::write(
            d.join("app.py"),
            "def renamed_main(): pass
",
        )
        .unwrap();
        let changed = ["app.py".to_string()].into();
        let up = TrigramIndex::update(&list, &again, &changed);
        assert!(up.same_content(&TrigramIndex::build(&list, None)));
        assert_eq!(up.candidates(&plan(&opts("renamed_main", false, true, false)), |_| false).unwrap().len(), 1);
        // A damaged file is not read back.
        let g = crate::store::newest(&file).unwrap();
        let mut b = std::fs::read(&g).unwrap();
        let n = b.len() - 3;
        b[n] ^= 0xff;
        drop(loaded);
        std::fs::write(&g, b).unwrap();
        assert!(TrigramIndex::load(&file).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
}
