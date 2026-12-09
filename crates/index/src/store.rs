//! The bytes of an index: built in memory, or read back from its file with mmap.
//!
//! A file is a 32-byte header (magic, format version, length of the rest, checksum of the
//! rest) followed by the index's own sections. Anything that does not check out (a short or
//! truncated file, another format, a checksum that differs) reads as no file at all.

use std::path::Path;

const HEADER: usize = 32;

pub(crate) enum Bytes {
    Owned(Vec<u8>),
    Mapped(memmap2::Mmap),
}

impl Bytes {
    pub fn as_slice(&self) -> &[u8] {
        match self {
            Bytes::Owned(v) => v,
            Bytes::Mapped(m) => m,
        }
    }
}

/// FNV-1a over 8 bytes at a time: fast enough to check a file of tens of megabytes as it
/// opens, and enough to tell a damaged or half-written file.
pub(crate) fn hash(b: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let (chunks, rest) = b.as_chunks::<8>();
    for c in chunks {
        h = (h ^ u64::from_le_bytes(*c)).wrapping_mul(0x0100_0000_01b3);
        h ^= h >> 29;
    }
    for &x in rest {
        h = (h ^ x as u64).wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// The saved generations of `base` (`<base>.<n>`), newest first.
fn generations(base: &Path) -> Vec<(u64, std::path::PathBuf)> {
    let (Some(dir), Some(name)) = (base.parent(), base.file_name().map(|n| n.to_string_lossy().into_owned())) else { return Vec::new() };
    let prefix = format!("{name}.");
    let mut v: Vec<(u64, std::path::PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().strip_prefix(&prefix)?.parse::<u64>().ok()?;
            Some((n, e.path()))
        })
        .collect();
    v.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
    v
}

/// Saves `body` with its header as the next generation of `base`, `<base>.<n>`: through a
/// temporary file renamed to a name no reader has open, so a reader never sees half a file.
/// A new name each time because Windows lets no one replace a file that is mapped, and the
/// last index stays mapped while the next one is saved. Older generations are removed when
/// nothing maps them any more (here, or on a later save).
pub(crate) fn save(base: &Path, magic: &[u8; 8], version: u32, body: &[u8]) -> std::io::Result<()> {
    if let Some(d) = base.parent() {
        std::fs::create_dir_all(d)?;
    }
    let old = generations(base);
    let next = old.first().map_or(1, |g| g.0 + 1);
    let path = std::path::PathBuf::from(format!("{}.{next}", base.display()));
    let tmp = std::path::PathBuf::from(format!("{}.tmp{}", base.display(), std::process::id()));
    let mut head = Vec::with_capacity(HEADER);
    head.extend_from_slice(magic);
    head.extend_from_slice(&version.to_le_bytes());
    head.extend_from_slice(&0u32.to_le_bytes());
    head.extend_from_slice(&(body.len() as u64).to_le_bytes());
    head.extend_from_slice(&hash(body).to_le_bytes());
    let res = (|| {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&head)?;
        f.write_all(body)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, &path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res?;
    for (_, p) in old {
        let _ = std::fs::remove_file(p);
    }
    Ok(())
}

/// Removes every saved generation of `base` (those still mapped somewhere stay, on Windows).
pub(crate) fn remove_all(base: &Path) {
    for (_, p) in generations(base) {
        let _ = std::fs::remove_file(p);
    }
}

/// The body of the newest intact generation of `base` of this kind and version.
pub(crate) fn load(base: &Path, magic: &[u8; 8], version: u32) -> Option<(Bytes, usize)> {
    generations(base).into_iter().find_map(|(_, p)| load_file(&p, magic, version))
}

fn load_file(path: &Path, magic: &[u8; 8], version: u32) -> Option<(Bytes, usize)> {
    let f = std::fs::File::open(path).ok()?;
    // SAFETY: the file is Litebrisk IDE's own and is never written after it got its name (see
    // `save`); a file changed under the map anyway fails the checksum or the bounds checks
    // of the reader, which never trusts an offset it has not checked.
    let map = unsafe { memmap2::Mmap::map(&f) }.ok()?;
    let b: &[u8] = &map;
    if b.len() < HEADER || &b[..8] != magic || u32_at(b, 8)? != version {
        return None;
    }
    let len = u64::from_le_bytes(b[16..24].try_into().ok()?) as usize;
    if b.len() != HEADER + len || hash(&b[HEADER..]) != u64::from_le_bytes(b[24..32].try_into().ok()?) {
        return None;
    }
    Some((Bytes::Mapped(map), HEADER))
}

/// The newest saved generation of `base`, for tests and tools.
#[cfg(test)]
pub(crate) fn newest(base: &Path) -> Option<std::path::PathBuf> {
    generations(base).into_iter().next().map(|g| g.1)
}

pub(crate) fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

pub(crate) fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// A byte buffer being filled with little-endian numbers.
#[derive(Default)]
pub(crate) struct Writer(pub Vec<u8>);

impl Writer {
    pub fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    pub fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    pub fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
}
