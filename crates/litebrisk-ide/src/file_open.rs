//! Files that are not text: what opening one does, and Extract for archives. Pictures open
//! in an image tab, PDF and office documents in the system's app for them (as PyCharm does),
//! and an archive asks to be extracted next to itself. Nothing here adds to the binary: the
//! picture decoders come with gpui, `zip` with the settings export, and other archives go
//! through the system's `tar` (bsdtar on Windows 10 and later: tar, gzip, bzip2, xz, 7z, rar).

use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenKind {
    Text,
    Image,
    /// Opened by the system's app for the type.
    System,
    Archive,
}

/// Archive endings, longest first, so `x.tar.gz` drops `.tar.gz` and not `.gz`.
const ARCHIVES: &[&str] = &[".tar.gz", ".tar.bz2", ".tar.xz", ".tgz", ".tbz2", ".txz", ".tar", ".zip", ".whl", ".jar", ".7z", ".rar"];

pub fn kind(path: &Path) -> OpenKind {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    if ARCHIVES.iter().any(|e| name.ends_with(e)) {
        return OpenKind::Archive;
    }
    match name.rsplit_once('.').map(|(_, e)| e).unwrap_or("") {
        // SVG is text: it opens in the editor.
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "tif" | "tiff" => OpenKind::Image,
        "pdf" | "doc" | "docx" | "docm" | "xls" | "xlsx" | "xlsm" | "xlsb" | "ppt" | "pptx" | "odt" | "ods" | "odp" | "rtf" | "pages" | "numbers" | "key"
        | "asice" | "bdoc" | "heic" | "avif" | "mp3" | "wav" | "flac" | "ogg" | "m4a" | "mp4" | "mkv" | "avi" | "mov" | "webm" | "gz" | "bz2" | "xz" => {
            OpenKind::System
        }
        _ => OpenKind::Text,
    }
}

/// The folder an archive extracts to: next to it, named after it without the archive
/// ending; ` (2)`, ` (3)`… when that name is taken.
pub fn extract_dir(archive: &Path) -> PathBuf {
    let name = archive.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let lower = name.to_lowercase();
    let cut = ARCHIVES.iter().find(|e| lower.ends_with(*e)).map_or(name.len(), |e| name.len() - e.len());
    let stem = match name[..cut].trim() {
        "" => "archive",
        s => s,
    };
    let parent = archive.parent().unwrap_or(Path::new("."));
    let mut dir = parent.join(stem);
    let mut n = 2;
    while dir.exists() {
        dir = parent.join(format!("{stem} ({n})"));
        n += 1;
    }
    dir
}

/// Extracts `archive` into `dir` (made here), and says how many files came out. Entries
/// that would land outside `dir` (`..`, absolute paths) are refused by both ways.
pub fn extract(archive: &Path, dir: &Path) -> Result<usize, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    let zip = archive.extension().is_some_and(|e| ["zip", "whl", "jar"].iter().any(|z| e.eq_ignore_ascii_case(z)));
    let result = if zip { extract_zip(archive, dir).or_else(|e| extract_tar(archive, dir).map_err(|_| e)) } else { extract_tar(archive, dir) };
    match result {
        Ok(()) => Ok(count_files(dir)),
        Err(e) => {
            // Nothing half done left behind when nothing came out.
            if std::fs::read_dir(dir).map(|mut d| d.next().is_none()).unwrap_or(false) {
                let _ = std::fs::remove_dir(dir);
            }
            Err(e)
        }
    }
}

fn extract_zip(archive: &Path, dir: &Path) -> Result<(), String> {
    let f = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
    z.extract(dir).map_err(|e| e.to_string())
}

fn extract_tar(archive: &Path, dir: &Path) -> Result<(), String> {
    // Windows' own bsdtar, not a GNU tar from Git or MSYS ahead of it on PATH: that one
    // reads neither zip nor 7z and takes "C:" for a remote host.
    let tar = if cfg!(windows) {
        std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32").join("tar.exe")).unwrap_or_else(|| PathBuf::from("tar.exe"))
    } else {
        PathBuf::from("tar")
    };
    let mut cmd = Command::new(&tar);
    cmd.arg("-xf").arg(archive).arg("-C").arg(dir);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd.output().map_err(|e| format!("Cannot run {}: {e}", tar.display()))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    Err(err.lines().find(|l| !l.trim().is_empty()).unwrap_or("tar failed").trim().to_string())
}

fn count_files(dir: &Path) -> usize {
    let mut n = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(e.path()),
                Ok(_) => n += 1,
                Err(_) => {}
            }
        }
    }
    n
}

/// A picture's width and height from its header (PNG, GIF, BMP, ICO, JPEG, WebP), read
/// without decoding it: the `image` crate's reader would add to the binary what gpui's own
/// decoding does not use.
pub fn image_size(path: &Path) -> Option<(u32, u32)> {
    use std::io::Read;
    let mut head = Vec::new();
    std::fs::File::open(path).ok()?.take(256 * 1024).read_to_end(&mut head).ok()?;
    image_size_of(&head)
}

fn image_size_of(b: &[u8]) -> Option<(u32, u32)> {
    let be32 = |i: usize| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?));
    let le32 = |i: usize| Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
    let be16 = |i: usize| Some(u16::from_be_bytes(b.get(i..i + 2)?.try_into().ok()?) as u32);
    let le16 = |i: usize| Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as u32);
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some((be32(16)?, be32(20)?));
    }
    if b.starts_with(b"GIF8") {
        return Some((le16(6)?, le16(8)?));
    }
    if b.starts_with(b"BM") {
        return Some((le32(18)?, (le32(22)? as i32).unsigned_abs()));
    }
    if b.starts_with(&[0, 0, 1, 0]) {
        // ICO: the first image; 0 means 256.
        let d = |v: u8| if v == 0 { 256 } else { v as u32 };
        return Some((d(*b.get(6)?), d(*b.get(7)?)));
    }
    if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        return match b.get(12..16)? {
            b"VP8 " => Some((le16(26)? & 0x3fff, le16(28)? & 0x3fff)),
            b"VP8L" => {
                let v = le32(21)?;
                Some(((v & 0x3fff) + 1, ((v >> 14) & 0x3fff) + 1))
            }
            b"VP8X" => {
                let w = le32(24)? & 0xff_ffff;
                let h = le32(27)? & 0xff_ffff;
                Some((w + 1, h + 1))
            }
            _ => None,
        };
    }
    if b.starts_with(&[0xff, 0xd8]) {
        // JPEG: walk the segments to the first start-of-frame.
        let mut i = 2;
        while i + 9 < b.len() {
            if b[i] != 0xff {
                i += 1;
                continue;
            }
            let m = b[i + 1];
            if matches!(m, 0xc0..=0xcf) && !matches!(m, 0xc4 | 0xc8 | 0xcc) {
                return Some((be16(i + 7)?, be16(i + 5)?));
            }
            if m == 0xd8 || m == 0x01 || (0xd0..=0xd7).contains(&m) || m == 0xff {
                i += if m == 0xff { 1 } else { 2 };
                continue;
            }
            i += 2 + be16(i + 2)? as usize;
        }
    }
    None
}

/// "1.2 MB", "340 KB", "12 bytes".
pub fn size_label(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1 << 20) as f64),
        b if b >= 1 << 10 => format!("{} KB", (b + 512) >> 10),
        b => format!("{b} bytes"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        let k = |s: &str| kind(Path::new(s));
        assert_eq!(k("Энергия в ритме времени.png"), OpenKind::Image);
        assert_eq!(k("photo.JPG"), OpenKind::Image);
        assert_eq!(k("logo.svg"), OpenKind::Text);
        assert_eq!(k("taryfy.pdf"), OpenKind::System);
        assert_eq!(k("Logins.xlsx"), OpenKind::System);
        assert_eq!(k("report.docx"), OpenKind::System);
        assert_eq!(k("Invoice.pdf.asice"), OpenKind::System);
        assert_eq!(k("Invoice.pdf.asice.zip"), OpenKind::Archive);
        assert_eq!(k("src.tar.gz"), OpenKind::Archive);
        assert_eq!(k("dump.sql.gz"), OpenKind::System);
        assert_eq!(k("main.py"), OpenKind::Text);
        assert_eq!(k("Makefile"), OpenKind::Text);
    }

    #[test]
    fn extract_dirs() {
        let base = std::env::temp_dir().join(format!("litebrisk-extract-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        assert_eq!(extract_dir(&base.join("a.zip")), base.join("a"));
        assert_eq!(extract_dir(&base.join("src-1.0.tar.gz")), base.join("src-1.0"));
        assert_eq!(extract_dir(&base.join("Invoice.pdf.asice.zip")), base.join("Invoice.pdf.asice"));
        assert_eq!(extract_dir(&base.join(".zip")), base.join("archive"));
        std::fs::create_dir(base.join("a")).unwrap();
        assert_eq!(extract_dir(&base.join("a.zip")), base.join("a (2)"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn extracts_a_zip_and_refuses_escapes() {
        use std::io::Write;
        let base = std::env::temp_dir().join(format!("litebrisk-extract-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let zp = base.join("pack.zip");
        {
            let mut w = zip::ZipWriter::new(std::fs::File::create(&zp).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            w.start_file("top.txt", o).unwrap();
            w.write_all(b"top").unwrap();
            w.start_file("dir/inner.txt", o).unwrap();
            w.write_all(b"inner").unwrap();
            w.finish().unwrap();
        }
        let dir = extract_dir(&zp);
        assert_eq!(extract(&zp, &dir), Ok(2));
        assert_eq!(std::fs::read_to_string(dir.join("dir").join("inner.txt")).unwrap(), "inner");

        let bad = base.join("bad.zip");
        {
            let mut w = zip::ZipWriter::new(std::fs::File::create(&bad).unwrap());
            w.start_file("../escaped.txt", zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(b"x").unwrap();
            w.finish().unwrap();
        }
        let _ = extract(&bad, &extract_dir(&bad));
        assert!(!base.join("escaped.txt").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn extracts_a_tar_gz_with_the_system_tar() {
        let base = std::env::temp_dir().join(format!("litebrisk-extract-tgz-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("in").join("d")).unwrap();
        std::fs::write(base.join("in").join("d").join("a.txt"), "a").unwrap();
        let tgz = base.join("src-1.0.tar.gz");
        let tar = if cfg!(windows) { PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32").join("tar.exe") } else { PathBuf::from("tar") };
        let made = Command::new(&tar).arg("-czf").arg(&tgz).arg("-C").arg(base.join("in")).arg("d").status();
        if !made.is_ok_and(|s| s.success()) {
            return; // no tar here: nothing to check
        }
        let dir = extract_dir(&tgz);
        assert_eq!(dir, base.join("src-1.0"));
        assert_eq!(extract(&tgz, &dir), Ok(1));
        assert_eq!(std::fs::read_to_string(dir.join("d").join("a.txt")).unwrap(), "a");
        // Not an archive at all: an error, and no empty folder left behind.
        let junk = base.join("junk.7z");
        std::fs::write(&junk, "not an archive").unwrap();
        assert!(extract(&junk, &extract_dir(&junk)).is_err());
        assert!(!base.join("junk").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn image_sizes() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend_from_slice(&640u32.to_be_bytes());
        png.extend_from_slice(&480u32.to_be_bytes());
        assert_eq!(image_size_of(&png), Some((640, 480)));
        assert_eq!(image_size_of(b"GIF89a\x20\x03\x58\x02"), Some((800, 600)));
        // JPEG: SOI, an APP0 of 16 bytes, then SOF0 of 300 × 200.
        let mut jpg = vec![0xff, 0xd8, 0xff, 0xe0, 0, 16];
        jpg.extend_from_slice(&[0; 14]);
        jpg.extend_from_slice(&[0xff, 0xc0, 0, 17, 8, 0, 200, 1, 44, 3, 0, 0, 0]);
        assert_eq!(image_size_of(&jpg), Some((300, 200)));
        assert_eq!(image_size_of(b"not a picture"), None);
    }

    #[test]
    fn sizes() {
        assert_eq!(size_label(12), "12 bytes");
        assert_eq!(size_label(340 * 1024), "340 KB");
        assert_eq!(size_label(1_258_291), "1.2 MB");
    }
}
