//! File › Manage IDE Settings › Export Settings / Import Settings (PyCharm's settings zip):
//! the parts of the settings folder a user may want on another machine, packed in one zip.
//!
//! Only files that hold no secrets are parts: saved database passwords, GitHub tokens, recent
//! projects, window layout, Local History and indexes never go into the zip. Data sources live
//! in each project (`.litebrisk-ide/dataSources.json`), not in the settings folder.

use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

/// One part of the settings folder: a file, or a folder of files.
#[derive(Debug, PartialEq, Eq)]
pub struct Part {
    pub id: &'static str,
    pub label: &'static str,
    /// The file or folder, relative to the settings folder (and its name in the zip).
    pub path: &'static str,
    pub dir: bool,
    /// A running Litebrisk IDE reads it only at start: an import takes effect after a restart.
    pub restart: bool,
}

pub const PARTS: &[Part] = &[
    Part { id: "settings", label: "Settings (settings.json)", path: "settings.json", dir: false, restart: false },
    Part { id: "keymap", label: "Keymap (keymap.json)", path: "keymap.json", dir: false, restart: false },
    Part { id: "file-templates", label: "File templates", path: "fileTemplates", dir: true, restart: false },
    Part { id: "replace-sets", label: "Replace Sets", path: "replace_sets.json", dir: false, restart: false },
    Part { id: "dictionary", label: "Spelling dictionary", path: "dictionary.txt", dir: false, restart: true },
];

/// The zip's own description of what it holds.
const MANIFEST: &str = "litebrisk-settings.json";
/// Larger entries are refused (a settings zip holds a few KB).
const MAX_ENTRY: u64 = 16 << 20;
/// All entries together: a zip that unpacks to more is refused (a zip bomb).
const MAX_TOTAL: u64 = 64 << 20;
/// More entries than this and the zip is refused without reading them.
const MAX_ENTRIES: usize = 4096;

pub fn part(id: &str) -> Option<&'static Part> {
    PARTS.iter().find(|p| p.id == id)
}

/// The files of `p` in `config`, as names relative to `config` with `/`.
fn files_of(config: &Path, p: &Part) -> Vec<String> {
    if !p.dir {
        return if config.join(p.path).is_file() { vec![p.path.to_string()] } else { Vec::new() };
    }
    let mut out = Vec::new();
    let mut stack = vec![(config.join(p.path), p.path.to_string())];
    while let Some((dir, rel)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                stack.push((e.path(), format!("{rel}/{name}")));
            } else if t.is_file() {
                out.push(format!("{rel}/{name}"));
            }
        }
    }
    out.sort();
    out
}

/// The parts that exist in `config` (what Export can offer).
pub fn available(config: &Path) -> Vec<&'static Part> {
    PARTS.iter().filter(|p| !files_of(config, p).is_empty()).collect()
}

/// Writes the parts `ids` of `config` to the zip `out`. Returns the number of files written.
pub fn export(config: &Path, ids: &[&str], out: &Path) -> Result<usize, String> {
    let parts: Vec<&Part> = ids.iter().filter_map(|id| part(id)).collect();
    if parts.is_empty() {
        return Err("nothing selected to export".into());
    }
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut n = 0;
    let mut written = Vec::new();
    for p in &parts {
        let files = files_of(config, p);
        if files.is_empty() {
            continue;
        }
        for rel in files {
            let bytes = std::fs::read(config.join(&rel)).map_err(|e| format!("cannot read {rel}: {e}"))?;
            zip.start_file(rel.as_str(), opts).map_err(|e| e.to_string())?;
            zip.write_all(&bytes).map_err(|e| e.to_string())?;
            n += 1;
        }
        written.push(p.id);
    }
    if n == 0 {
        return Err("the selected settings are not there to export".into());
    }
    let manifest = serde_json::json!({ "format": 1, "litebrisk-ide": env!("CARGO_PKG_VERSION"), "parts": written });
    zip.start_file(MANIFEST, opts).map_err(|e| e.to_string())?;
    zip.write_all(serde_json::to_string_pretty(&manifest).unwrap_or_default().as_bytes()).map_err(|e| e.to_string())?;
    let bytes = zip.finish().map_err(|e| e.to_string())?.into_inner();
    if let Some(d) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(d).map_err(|e| format!("cannot create {}: {e}", d.display()))?;
    }
    platform::fs::write_atomic(out, &bytes).map_err(|e| format!("cannot write {}: {e}", out.display()))?;
    Ok(n)
}

/// A file of a settings zip: its part and where it goes, relative to the settings folder.
struct Entry {
    part: &'static Part,
    rel: PathBuf,
    bytes: Vec<u8>,
}

/// Reads the known files of a settings zip. Names that would leave the settings folder and
/// files of no known part are ignored.
fn read_entries(zip_path: &Path) -> Result<Vec<Entry>, String> {
    let f = std::fs::File::open(zip_path).map_err(|e| format!("cannot open {}: {e}", zip_path.display()))?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| format!("{} is not a zip file ({e})", zip_path.display()))?;
    if z.len() > MAX_ENTRIES {
        return Err(format!("{} has too many files for a settings zip ({})", zip_path.display(), z.len()));
    }
    let mut out = Vec::new();
    let mut total = 0u64;
    for i in 0..z.len() {
        let mut e = z.by_index(i).map_err(|e| e.to_string())?;
        if e.is_dir() {
            continue;
        }
        let Some(rel) = e.enclosed_name() else { continue };
        if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
            continue;
        }
        let first = rel.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned()).unwrap_or_default();
        let depth = rel.components().count();
        let Some(p) = PARTS.iter().find(|p| p.path == first && (p.dir == (depth > 1))) else { continue };
        if e.size() > MAX_ENTRY {
            return Err(format!("{} is too large for a settings file", rel.display()));
        }
        // The declared size can lie: what is read counts, against both limits.
        let room = MAX_ENTRY.min(MAX_TOTAL - total);
        let mut bytes = Vec::with_capacity(e.size().min(room) as usize);
        (&mut e).take(room + 1).read_to_end(&mut bytes).map_err(|err| format!("cannot read {} from the zip: {err}", rel.display()))?;
        if bytes.len() as u64 > room {
            return Err(if room < MAX_ENTRY {
                format!("{} unpacks to more than {} MB", zip_path.display(), MAX_TOTAL >> 20)
            } else {
                format!("{} is too large for a settings file", rel.display())
            });
        }
        total += bytes.len() as u64;
        out.push(Entry { part: p, rel, bytes });
    }
    Ok(out)
}

/// The parts a settings zip holds, in the order of [`PARTS`].
pub fn contents(zip_path: &Path) -> Result<Vec<&'static Part>, String> {
    let entries = read_entries(zip_path)?;
    let parts: Vec<&'static Part> = PARTS.iter().filter(|p| entries.iter().any(|e| e.part.id == p.id)).collect();
    if parts.is_empty() {
        return Err(format!("{} holds no Litebrisk IDE settings", zip_path.display()));
    }
    Ok(parts)
}

/// What an import did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Imported {
    pub files: usize,
    pub parts: Vec<&'static str>,
    /// Parts that take effect after a restart.
    pub restart: Vec<&'static str>,
}

/// Writes the parts `ids` from the zip into `config`. A file that is replaced keeps a copy
/// with `.bak` added to its name; files of a folder part that the zip lacks stay.
pub fn import(zip_path: &Path, config: &Path, ids: &[&str]) -> Result<Imported, String> {
    let entries = read_entries(zip_path)?;
    let mut done = Imported::default();
    for e in entries.iter().filter(|e| ids.contains(&e.part.id)) {
        let target = config.join(&e.rel);
        if let Some(d) = target.parent() {
            std::fs::create_dir_all(d).map_err(|err| format!("cannot create {}: {err}", d.display()))?;
        }
        if target.is_file() && std::fs::read(&target).ok().as_deref() != Some(&e.bytes[..]) {
            let mut bak = target.clone().into_os_string();
            bak.push(".bak");
            std::fs::copy(&target, &bak).map_err(|err| format!("cannot back up {}: {err}", target.display()))?;
        }
        platform::fs::write_atomic(&target, &e.bytes).map_err(|err| format!("cannot write {}: {err}", target.display()))?;
        done.files += 1;
        if !done.parts.contains(&e.part.id) {
            done.parts.push(e.part.id);
            if e.part.restart {
                done.restart.push(e.part.id);
            }
        }
    }
    if done.files == 0 {
        return Err("the zip has none of the selected settings".into());
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("litebrisk-transfer-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn round_trip() {
        let src = temp("src");
        std::fs::write(src.join("settings.json"), "{\"theme\": \"light\"}").unwrap();
        std::fs::write(src.join("keymap.json"), "{}").unwrap();
        std::fs::create_dir_all(src.join("fileTemplates/sub")).unwrap();
        std::fs::write(src.join("fileTemplates/Python Script.py"), "# ${NAME}\n").unwrap();
        std::fs::write(src.join("fileTemplates/sub/x.txt"), "x").unwrap();
        // Never exported: not a part.
        std::fs::write(src.join("recent.json"), "[]").unwrap();
        let ids: Vec<&str> = available(&src).iter().map(|p| p.id).collect();
        assert_eq!(ids, ["settings", "keymap", "file-templates"]);

        let zip = src.join("out/settings.zip");
        assert_eq!(export(&src, &["settings", "file-templates", "dictionary"], &zip).unwrap(), 3);
        let parts: Vec<&str> = contents(&zip).unwrap().iter().map(|p| p.id).collect();
        assert_eq!(parts, ["settings", "file-templates"]);

        let dst = temp("dst");
        std::fs::write(dst.join("settings.json"), "{\"theme\": \"dark\"}").unwrap();
        std::fs::create_dir_all(dst.join("fileTemplates")).unwrap();
        std::fs::write(dst.join("fileTemplates/Mine.py"), "mine").unwrap();
        let r = import(&zip, &dst, &["settings", "file-templates"]).unwrap();
        assert_eq!(r, Imported { files: 3, parts: vec!["settings", "file-templates"], restart: vec![] });
        assert_eq!(std::fs::read_to_string(dst.join("settings.json")).unwrap(), "{\"theme\": \"light\"}");
        assert_eq!(std::fs::read_to_string(dst.join("settings.json.bak")).unwrap(), "{\"theme\": \"dark\"}");
        assert_eq!(std::fs::read_to_string(dst.join("fileTemplates/sub/x.txt")).unwrap(), "x");
        assert!(dst.join("fileTemplates/Mine.py").is_file());
        assert!(!dst.join("recent.json").exists());

        // Only the parts picked are written.
        let dst2 = temp("dst2");
        let r = import(&zip, &dst2, &["file-templates"]).unwrap();
        assert_eq!(r.parts, ["file-templates"]);
        assert!(!dst2.join("settings.json").exists());
        assert!(import(&zip, &dst2, &["keymap"]).is_err());
        for d in [src, dst, dst2] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn foreign_and_unsafe_entries_are_ignored() {
        let d = temp("unsafe");
        let zip_path = d.join("x.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        for (name, body) in [("../evil.json", "x"), ("passwords.json", "secret"), ("settings.json/inner", "x"), ("dictionary.txt", "litebrisk\n")] {
            z.start_file(name, o).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        let parts: Vec<&str> = contents(&zip_path).unwrap().iter().map(|p| p.id).collect();
        assert_eq!(parts, ["dictionary"]);
        let cfg = d.join("cfg");
        let r = import(&zip_path, &cfg, &["dictionary", "settings"]).unwrap();
        assert_eq!(r.restart, ["dictionary"]);
        assert!(!d.join("evil.json").exists() && !cfg.join("passwords.json").exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn zip_bombs_are_refused() {
        let d = temp("bomb");
        // Many entries: refused before any is read.
        let many = d.join("many.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&many).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        for i in 0..=MAX_ENTRIES {
            z.start_file(format!("fileTemplates/{i}.txt"), o).unwrap();
        }
        z.finish().unwrap();
        assert!(contents(&many).unwrap_err().contains("too many files"));
        // Entries each under the per-file limit that together unpack past the total.
        let big = d.join("big.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&big).unwrap());
        let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let chunk = vec![b' '; (MAX_ENTRY - 1) as usize];
        for i in 0..(MAX_TOTAL / MAX_ENTRY + 1) {
            z.start_file(format!("fileTemplates/{i}.txt"), o).unwrap();
            z.write_all(&chunk).unwrap();
        }
        z.finish().unwrap();
        assert!(std::fs::metadata(&big).unwrap().len() < 1 << 20, "the bomb is small on disk");
        assert!(contents(&big).unwrap_err().contains("unpacks to more than"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn not_a_zip() {
        let d = temp("bad");
        std::fs::write(d.join("a.zip"), "nope").unwrap();
        assert!(contents(&d.join("a.zip")).is_err());
        assert!(contents(&d.join("missing.zip")).is_err());
        let _ = std::fs::remove_dir_all(d);
    }
}
