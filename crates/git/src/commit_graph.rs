//! Git's commit-graph file (`objects/info/commit-graph`, or a chain of layers under
//! `objects/info/commit-graphs/`): every commit's parents, generation and commit time in a
//! binary table, so a walk needs no commit object. Git reads it on its own when it is there;
//! Litebrisk IDE reads it to tell whether it is (and covers the branch tips), and writes it when it is
//! missing or stale (`Repo::write_commit_graph`). The format is `gitformat-commit-graph(5)`.
//!
//! Only the parts asked for are read, with seeks: a lookup costs a few small reads, not the
//! whole file (tens of MB, more with Bloom filters, on a large repository). Anything that does
//! not match the format gives `None`, and callers fall back to asking git.

use std::cell::RefCell;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// "No parent in this position" in the commit data.
const NO_PARENT: u32 = 0x7000_0000;
/// Marks a value that points into another chunk (the extra edges, the overflow dates).
const HIGH: u32 = 0x8000_0000;

/// A readable, seekable layer file (a `File`; a byte buffer in tests).
pub trait Source: Read + Seek {}
impl<T: Read + Seek> Source for T {}

/// One commit as the commit-graph stores it. Parents are graph positions ([`CommitGraph::oid`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphCommit {
    pub parents: Vec<u32>,
    /// Generation number v1: the topological level (1 for a root commit).
    pub level: u32,
    /// Committer time, seconds since the epoch.
    pub time: u64,
    /// Generation number v2, the corrected commit date, when the layer stores it.
    pub corrected_date: Option<u64>,
}

struct Layer {
    src: RefCell<Box<dyn Source>>,
    hash_len: usize,
    /// Commits in this layer, and in the layers below it.
    count: u32,
    base: u32,
    fanout: Box<[u32; 256]>,
    oids: u64,
    data: u64,
    edges: Option<(u64, u64)>,
    gen_data: Option<u64>,
    gen_overflow: Option<(u64, u64)>,
    changed_paths: bool,
}

/// A commit-graph file or chain.
pub struct CommitGraph {
    layers: Vec<Layer>,
}

fn read_at(src: &mut dyn Source, at: u64, buf: &mut [u8]) -> Option<()> {
    src.seek(SeekFrom::Start(at)).ok()?;
    src.read_exact(buf).ok()
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

fn hex_to_bytes(hex: &str) -> Option<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()).collect()
}

impl Layer {
    /// The header, the chunk table and the fanout of a layer `len` bytes long, with `bases`
    /// layers (and `base` commits) under it.
    fn parse(mut src: Box<dyn Source>, len: u64, bases: u8, base: u32) -> Option<Layer> {
        let mut head = [0u8; 8];
        read_at(&mut *src, 0, &mut head)?;
        if &head[..4] != b"CGPH" || head[4] != 1 || head[7] != bases {
            return None;
        }
        let hash_len = match head[5] {
            1 => 20,
            2 => 32,
            _ => return None,
        };
        let chunks = head[6] as usize;
        let mut table = vec![0u8; (chunks + 1) * 12];
        read_at(&mut *src, 8, &mut table)?;
        let entries: Vec<([u8; 4], u64)> = table.chunks(12).map(|e| ([e[0], e[1], e[2], e[3]], be64(&e[4..]))).collect();
        if entries[chunks].0 != [0; 4] {
            return None;
        }
        // Chunks lie one after another: each ends where the next entry starts.
        let mut found = std::collections::HashMap::new();
        for w in entries.windows(2) {
            let (start, end) = (w[0].1, w[1].1);
            if end < start || end > len {
                return None;
            }
            found.insert(w[0].0, (start, end - start));
        }
        let chunk = |id: &[u8; 4]| found.get(id).copied();
        let (fan_at, fan_len) = chunk(b"OIDF")?;
        if fan_len != 1024 {
            return None;
        }
        let mut raw = [0u8; 1024];
        read_at(&mut *src, fan_at, &mut raw)?;
        let mut fanout = Box::new([0u32; 256]);
        for (i, f) in fanout.iter_mut().enumerate() {
            *f = be32(&raw[i * 4..]);
        }
        if fanout.windows(2).any(|w| w[0] > w[1]) {
            return None;
        }
        let count = fanout[255];
        let n = count as u64;
        let (oids, oids_len) = chunk(b"OIDL")?;
        let (data, data_len) = chunk(b"CDAT")?;
        if oids_len != n * hash_len as u64 || data_len != n * (hash_len as u64 + 16) {
            return None;
        }
        let gen_data = chunk(b"GDA2").filter(|&(_, l)| l == n * 4).map(|(at, _)| at);
        Some(Layer {
            src: RefCell::new(src),
            hash_len,
            count,
            base,
            fanout,
            oids,
            data,
            edges: chunk(b"EDGE"),
            gen_data,
            gen_overflow: chunk(b"GDO2").filter(|_| gen_data.is_some()),
            changed_paths: chunk(b"BDAT").is_some() && chunk(b"BIDX").is_some(),
        })
    }

    fn read(&self, at: u64, buf: &mut [u8]) -> Option<()> {
        read_at(&mut **self.src.borrow_mut(), at, buf)
    }

    fn u32_at(&self, at: u64) -> Option<u32> {
        let mut b = [0u8; 4];
        self.read(at, &mut b)?;
        Some(be32(&b))
    }

    /// Binary search in the OID table, within the fanout bucket of the first byte.
    fn find(&self, oid: &[u8]) -> Option<u32> {
        let first = *oid.first()? as usize;
        let mut lo = if first == 0 { 0 } else { self.fanout[first - 1] };
        let mut hi = self.fanout[first];
        let mut buf = vec![0u8; self.hash_len];
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            self.read(self.oids + mid as u64 * self.hash_len as u64, &mut buf)?;
            match buf.as_slice().cmp(oid) {
                std::cmp::Ordering::Equal => return Some(mid),
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
            }
        }
        None
    }

    fn commit(&self, local: u32) -> Option<GraphCommit> {
        let size = self.hash_len + 16;
        let mut b = vec![0u8; size];
        self.read(self.data + local as u64 * size as u64, &mut b)?;
        let w = &b[self.hash_len..];
        let (p1, p2, gen_hi, time_lo) = (be32(w), be32(&w[4..]), be32(&w[8..]), be32(&w[12..]));
        let mut parents = Vec::new();
        if p1 != NO_PARENT {
            parents.push(p1);
        }
        if p2 & HIGH != 0 {
            // An octopus merge: parents 2..n in the extra edge list, the last one marked.
            let (at, len) = self.edges?;
            let mut i = (p2 & !HIGH) as u64;
            loop {
                if (i + 1) * 4 > len {
                    return None;
                }
                let v = self.u32_at(at + i * 4)?;
                parents.push(v & !HIGH);
                if v & HIGH != 0 {
                    break;
                }
                i += 1;
            }
        } else if p2 != NO_PARENT {
            parents.push(p2);
        }
        let time = ((gen_hi & 3) as u64) << 32 | time_lo as u64;
        let corrected_date = match self.gen_data {
            None => None,
            Some(at) => {
                let off = self.u32_at(at + local as u64 * 4)?;
                let off = if off & HIGH == 0 {
                    off as u64
                } else {
                    let (at, len) = self.gen_overflow?;
                    let i = (off & !HIGH) as u64;
                    if (i + 1) * 8 > len {
                        return None;
                    }
                    let mut b = [0u8; 8];
                    self.read(at + i * 8, &mut b)?;
                    be64(&b)
                };
                Some(time + off)
            }
        };
        Some(GraphCommit { parents, level: gen_hi >> 2, time, corrected_date })
    }
}

impl CommitGraph {
    /// The commit-graph of an `objects` folder: `info/commit-graph`, else the chain in
    /// `info/commit-graphs/commit-graph-chain` (as git looks for them). `None` when there is
    /// none or it does not read as one.
    pub fn open(objects: &Path) -> Option<CommitGraph> {
        let info = objects.join("info");
        let open = |p: &Path| -> Option<(Box<dyn Source>, u64)> {
            let f = std::fs::File::open(p).ok()?;
            let len = f.metadata().ok()?.len();
            Some((Box::new(std::io::BufReader::with_capacity(4096, f)), len))
        };
        if let Some((src, len)) = open(&info.join("commit-graph")) {
            return CommitGraph::from_layers(vec![(src, len)]);
        }
        let dir = info.join("commit-graphs");
        let chain = std::fs::read_to_string(dir.join("commit-graph-chain")).ok()?;
        let files = chain.lines().map(str::trim).filter(|l| !l.is_empty()).map(|h| open(&dir.join(format!("graph-{h}.graph")))).collect::<Option<Vec<_>>>()?;
        CommitGraph::from_layers(files)
    }

    /// Layers, the base first.
    pub fn from_layers(files: Vec<(Box<dyn Source>, u64)>) -> Option<CommitGraph> {
        let mut layers: Vec<Layer> = Vec::new();
        for (i, (src, len)) in files.into_iter().enumerate() {
            let base = layers.last().map_or(0, |l| l.base + l.count);
            let layer = Layer::parse(src, len, u8::try_from(i).ok()?, base)?;
            if layers.first().is_some_and(|l| l.hash_len != layer.hash_len) {
                return None;
            }
            layers.push(layer);
        }
        (!layers.is_empty()).then_some(CommitGraph { layers })
    }

    /// Commits in all layers.
    pub fn len(&self) -> usize {
        self.layers.last().map_or(0, |l| (l.base + l.count) as usize)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether the newest layer has changed-path Bloom filters (they make `git log -- path`
    /// skip commits that do not touch it).
    pub fn has_changed_paths(&self) -> bool {
        self.layers.last().is_some_and(|l| l.changed_paths)
    }

    /// The graph position of a commit given as a full hex hash.
    pub fn position(&self, hex: &str) -> Option<u32> {
        let oid = hex_to_bytes(hex)?;
        self.layers.iter().filter(|l| l.hash_len == oid.len()).find_map(|l| l.find(&oid).map(|i| l.base + i))
    }

    pub fn contains(&self, hex: &str) -> bool {
        self.position(hex).is_some()
    }

    fn layer_of(&self, pos: u32) -> Option<&Layer> {
        self.layers.iter().find(|l| pos >= l.base && pos - l.base < l.count)
    }

    /// The commit at a graph position.
    pub fn commit(&self, pos: u32) -> Option<GraphCommit> {
        let l = self.layer_of(pos)?;
        l.commit(pos - l.base)
    }

    /// The hex hash at a graph position.
    pub fn oid(&self, pos: u32) -> Option<String> {
        let l = self.layer_of(pos)?;
        let mut b = vec![0u8; l.hash_len];
        l.read(l.oids + (pos - l.base) as u64 * l.hash_len as u64, &mut b)?;
        Some(b.iter().map(|x| format!("{x:02x}")).collect())
    }
}

impl crate::Repo {
    /// The repository's commit-graph, when it has one that reads.
    pub fn commit_graph(&self) -> Option<CommitGraph> {
        CommitGraph::open(&crate::locate::common_dir(self.git_dir.as_ref()?).join("objects"))
    }

    /// Whether a commit-graph is worth writing: there is none, or it lacks one of `tips`
    /// (branch heads, HEAD), so git parses every commit newer than it on each log.
    pub fn commit_graph_stale<'a>(&self, tips: impl IntoIterator<Item = &'a str>) -> bool {
        match self.commit_graph() {
            None => true,
            Some(g) => tips.into_iter().any(|t| !g.contains(t)),
        }
    }

    /// Write the commit-graph for all refs, as `git maintenance` does: a new layer for the
    /// commits the existing ones lack (`--split`), with changed-path Bloom filters for the
    /// Paths filter. Skipped where `core.commitGraph` is turned off.
    pub fn write_commit_graph(&self) -> crate::Result<()> {
        if self.git(&["config", "--bool", "core.commitGraph"]).is_ok_and(|v| v.trim() == "false") {
            return Ok(());
        }
        self.git(&["commit-graph", "write", "--reachable", "--split", "--changed-paths", "--no-progress"]).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// One commit for [`file`]: OID (callers list them sorted), parents, level, time and an
    /// optional corrected-date offset.
    struct C {
        oid: Vec<u8>,
        parents: Vec<u32>,
        level: u32,
        time: u64,
        offset: Option<u64>,
    }

    fn c(first: u8, parents: &[u32], level: u32, time: u64, offset: Option<u64>) -> C {
        let mut oid = vec![0u8; 20];
        oid[0] = first;
        oid[19] = first ^ 0x5a;
        C { oid, parents: parents.to_vec(), level, time, offset }
    }

    /// A commit-graph layer as git writes it (SHA-1), `bases` layers deep.
    fn file(commits: &[C], bases: u8) -> Vec<u8> {
        let h = 20;
        let mut fan = vec![0u32; 256];
        for c in commits {
            for f in fan.iter_mut().skip(c.oid[0] as usize) {
                *f += 1;
            }
        }
        let mut oidf = Vec::new();
        fan.iter().for_each(|f| oidf.extend(f.to_be_bytes()));
        let oidl: Vec<u8> = commits.iter().flat_map(|c| c.oid.clone()).collect();
        let (mut cdat, mut edge, mut gda2, mut gdo2) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for c in commits {
            cdat.extend(vec![0xee; h]);
            let p1 = c.parents.first().copied().unwrap_or(NO_PARENT);
            let p2 = match c.parents.len() {
                0 | 1 => NO_PARENT,
                2 => c.parents[1],
                _ => {
                    let at = (edge.len() / 4) as u32;
                    for (i, p) in c.parents[1..].iter().enumerate() {
                        let last = i == c.parents.len() - 2;
                        edge.extend((if last { p | HIGH } else { *p }).to_be_bytes());
                    }
                    at | HIGH
                }
            };
            cdat.extend(p1.to_be_bytes());
            cdat.extend(p2.to_be_bytes());
            cdat.extend((c.level << 2 | (c.time >> 32) as u32).to_be_bytes());
            cdat.extend((c.time as u32).to_be_bytes());
            let off = c.offset.unwrap_or(0);
            if off < HIGH as u64 {
                gda2.extend((off as u32).to_be_bytes());
            } else {
                gda2.extend(((gdo2.len() / 8) as u32 | HIGH).to_be_bytes());
                gdo2.extend(off.to_be_bytes());
            }
        }
        let mut chunks: Vec<(&[u8; 4], Vec<u8>)> = vec![(b"OIDF", oidf), (b"OIDL", oidl), (b"CDAT", cdat)];
        if !edge.is_empty() {
            chunks.push((b"EDGE", edge));
        }
        if commits.iter().any(|c| c.offset.is_some()) {
            chunks.push((b"GDA2", gda2));
            if !gdo2.is_empty() {
                chunks.push((b"GDO2", gdo2));
            }
        }
        let mut out = vec![b'C', b'G', b'P', b'H', 1, 1, chunks.len() as u8, bases];
        let mut at = (8 + (chunks.len() + 1) * 12) as u64;
        for (id, body) in &chunks {
            out.extend(*id);
            out.extend(at.to_be_bytes());
            at += body.len() as u64;
        }
        out.extend([0u8; 4]);
        out.extend(at.to_be_bytes());
        chunks.iter().for_each(|(_, b)| out.extend(b));
        out.extend([0u8; 20]); // the trailing checksum (not checked)
        out
    }

    fn graph(layers: Vec<Vec<u8>>) -> Option<CommitGraph> {
        CommitGraph::from_layers(
            layers
                .into_iter()
                .map(|b| {
                    let len = b.len() as u64;
                    (Box::new(Cursor::new(b)) as Box<dyn Source>, len)
                })
                .collect(),
        )
    }

    fn hex(oid: &[u8]) -> String {
        oid.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn reads_parents_levels_times_and_corrected_dates() {
        let commits = vec![
            c(0x01, &[], 1, 1_000, Some(0)),
            c(0x10, &[0], 2, 1_100, Some(5)),
            c(0x11, &[0], 2, 1_200, Some(0)),
            // A merge of two, and an octopus of three (parents 2..3 in the extra edges).
            c(0x80, &[1, 2], 3, 1_300, Some(0)),
            c(0xf0, &[3, 1, 2], 4, (1 << 33) + 7, Some(u64::from(u32::MAX) + 10)),
        ];
        let g = graph(vec![file(&commits, 0)]).expect("a well-formed file");
        assert_eq!(g.len(), 5);
        assert!(!g.has_changed_paths());
        for (i, want) in commits.iter().enumerate() {
            let pos = g.position(&hex(&want.oid)).expect("every commit is found");
            assert_eq!(pos, i as u32);
            assert_eq!(g.oid(pos).unwrap(), hex(&want.oid));
            let got = g.commit(pos).unwrap();
            assert_eq!(got.parents, want.parents, "commit {i}");
            assert_eq!(got.level, want.level);
            assert_eq!(got.time, want.time, "times past 2^32 keep their two high bits");
            assert_eq!(got.corrected_date, Some(want.time + want.offset.unwrap()), "offsets past 31 bits come from GDO2");
        }
        assert_eq!(g.position(&"ab".repeat(20)), None, "not in the graph");
        assert_eq!(g.position("0102"), None, "a short hash is not looked up");
        assert_eq!(g.position(&"zz".repeat(20)), None, "not hex");
        assert_eq!(g.commit(5), None, "past the end");
    }

    #[test]
    fn layers_of_a_chain_number_on_from_their_base() {
        let base = file(&[c(0x20, &[], 1, 10, None), c(0x40, &[0], 2, 20, None)], 0);
        let top = file(&[c(0x30, &[1], 3, 30, None), c(0x50, &[2, 0], 4, 40, None)], 1);
        let g = graph(vec![base, top]).expect("a chain");
        assert_eq!(g.len(), 4);
        let p = g.position(&hex(&c(0x50, &[], 0, 0, None).oid)).unwrap();
        assert_eq!(p, 3, "the second commit of the second layer");
        assert_eq!(g.commit(p).unwrap().parents, vec![2, 0], "parents in the lower layer by global position");
        assert_eq!(g.commit(2).unwrap().corrected_date, None, "no GDA2 chunk");
        assert_eq!(g.oid(1).unwrap(), hex(&c(0x40, &[], 0, 0, None).oid));
    }

    #[test]
    fn anything_off_format_is_none() {
        let good = file(&[c(0x01, &[], 1, 1, None)], 0);
        assert!(graph(vec![good.clone()]).is_some());
        let broken = |at: usize, v: u8| {
            let mut b = good.clone();
            b[at] = v;
            graph(vec![b]).is_none()
        };
        assert!(broken(0, b'X'), "signature");
        assert!(broken(4, 2), "version");
        assert!(broken(5, 9), "hash version");
        assert!(broken(7, 1), "a base count that does not match its place in the chain");
        // Fanout entry 255 (the commit count) claims more commits than the tables hold.
        assert!(broken(8 + 4 * 12 + 1023, 2), "fanout and table sizes disagree");
        assert!(graph(vec![good[..40].to_vec()]).is_none(), "truncated");
        assert!(graph(vec![]).is_none(), "no layers");
    }
}
