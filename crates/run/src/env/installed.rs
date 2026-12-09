//! What an interpreter has installed, read from its site-packages folder (no Python started),
//! the requirement lines of a requirements file, and the distribution an import comes from.

use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};

use super::packages::normalize;

/// The interpreter's site-packages folders: a virtual environment's, or a Windows install's
/// `Lib\site-packages`. Empty when they can't be told without starting Python.
pub fn site_packages(python: &Path) -> Vec<PathBuf> {
    let base =
        crate::Interpreter::venv_dir_of(python).or_else(|| python.parent().filter(|d| d.join("Lib").join("site-packages").is_dir()).map(Path::to_path_buf));
    let Some(base) = base else { return Vec::new() };
    let win = base.join("Lib").join("site-packages");
    if win.is_dir() {
        return vec![win];
    }
    let Ok(lib) = std::fs::read_dir(base.join("lib")) else { return Vec::new() };
    lib.flatten().map(|d| d.path().join("site-packages")).filter(|p| p.is_dir()).collect()
}

/// The normalized names of the installed distributions (`*.dist-info`, `*.egg-info`), or
/// `None` when the site-packages folder is not known.
pub fn installed(python: &Path) -> Option<HashSet<String>> {
    let dirs = site_packages(python);
    if dirs.is_empty() {
        return None;
    }
    let mut out = HashSet::new();
    for d in dirs {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if let Some(stem) = n.strip_suffix(".dist-info").or_else(|| n.strip_suffix(".egg-info")) {
                // `Name-1.2.3` (the version never has a `-`).
                let name = stem.rsplit_once('-').map_or(stem, |(n, _)| n);
                out.insert(normalize(name));
            }
        }
    }
    Some(out)
}

/// A requirement of a requirements file: the project name and where it is (bytes of the
/// whole text).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Requirement {
    pub name: String,
    pub range: Range<usize>,
    /// The whole requirement, as pip takes it (`requests[socks]>=2`).
    pub spec: String,
}

/// The requirements of a requirements file: options (`-r`, `-e`, `--index-url`), URLs, paths
/// and comments are skipped; markers are kept in the spec.
pub fn requirements(text: &str) -> Vec<Requirement> {
    let mut out = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let start = at;
        at += line.len();
        let body = line.split(" #").next().unwrap_or("").trim_end();
        let lead = body.len() - body.trim_start().len();
        let body = body.trim_start();
        if body.is_empty() || body.starts_with(['#', '-', '.', '/']) || body.contains("://") || body.contains(" @ ") {
            continue;
        }
        let end = body.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))).unwrap_or(body.len());
        if end == 0 {
            continue;
        }
        let a = start + lead;
        out.push(Requirement { name: body[..end].to_string(), range: a..a + end, spec: body.to_string() });
    }
    out
}

/// Whether a file is a requirements file (`requirements.txt`, `requirements-dev.txt`, …).
pub fn is_requirements_file(p: &Path) -> bool {
    p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        let n = n.to_ascii_lowercase();
        n.ends_with(".txt") && (n.starts_with("requirements") || n.contains("-requirements") || n.starts_with("constraints"))
    })
}

/// Imports whose distribution has another name.
const DISTS: &[(&str, &str)] = &[
    ("PIL", "Pillow"),
    ("cv2", "opencv-python"),
    ("sklearn", "scikit-learn"),
    ("skimage", "scikit-image"),
    ("yaml", "PyYAML"),
    ("bs4", "beautifulsoup4"),
    ("dateutil", "python-dateutil"),
    ("dotenv", "python-dotenv"),
    ("jwt", "PyJWT"),
    ("magic", "python-magic"),
    ("serial", "pyserial"),
    ("usb", "pyusb"),
    ("Crypto", "pycryptodome"),
    ("OpenSSL", "pyOpenSSL"),
    ("git", "GitPython"),
    ("docx", "python-docx"),
    ("pptx", "python-pptx"),
    ("fitz", "PyMuPDF"),
    ("google.protobuf", "protobuf"),
    ("attr", "attrs"),
    ("win32api", "pywin32"),
    ("win32con", "pywin32"),
    ("win32com", "pywin32"),
    ("MySQLdb", "mysqlclient"),
    ("psycopg2", "psycopg2-binary"),
    ("zmq", "pyzmq"),
    ("telegram", "python-telegram-bot"),
    ("discord", "discord.py"),
    ("socks", "PySocks"),
    ("Levenshtein", "python-Levenshtein"),
    ("slugify", "python-slugify"),
    ("multipart", "python-multipart"),
    ("jose", "python-jose"),
    ("ldap", "python-ldap"),
    ("tensorflow_hub", "tensorflow-hub"),
    ("sentencepiece", "sentencepiece"),
    ("kafka", "kafka-python"),
    ("pkg_resources", "setuptools"),
    ("websocket", "websocket-client"),
];

/// The distribution to install for an unresolved import (`cv2.data` → `opencv-python`).
pub fn dist_for_module(module: &str) -> String {
    let m = module.trim_start_matches('.');
    if let Some((_, d)) = DISTS.iter().find(|(k, _)| m == *k || m.strip_prefix(*k).is_some_and(|r| r.starts_with('.'))) {
        return d.to_string();
    }
    m.split('.').next().unwrap_or(m).replace('_', "-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requirement_lines() {
        let t = "# deps\nrequests[socks]>=2  # http\n-r dev.txt\n  numpy==1.26 ; python_version > '3'\ngit+https://x/y.git\n./local\nFlask_Login\n";
        let r = requirements(t);
        assert_eq!(r.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["requests", "numpy", "Flask_Login"]);
        assert_eq!(&t[r[1].range.clone()], "numpy");
        assert_eq!(r[0].spec, "requests[socks]>=2");
        assert!(is_requirements_file(Path::new("requirements-dev.txt")));
        assert!(!is_requirements_file(Path::new("notes.txt")));
    }

    #[test]
    fn dists() {
        assert_eq!(dist_for_module("cv2"), "opencv-python");
        assert_eq!(dist_for_module("google.protobuf.message"), "protobuf");
        assert_eq!(dist_for_module("requests.adapters"), "requests");
        assert_eq!(dist_for_module("typing_extensions"), "typing-extensions");
        assert_eq!(dist_for_module("PILLOW"), "PILLOW");
    }

    #[test]
    fn reads_dist_info() {
        let d = std::env::temp_dir().join(format!("litebrisk-site-{}", std::process::id()));
        let site = d.join("Lib").join("site-packages");
        std::fs::create_dir_all(site.join("Flask_Login-0.6.3.dist-info")).unwrap();
        std::fs::create_dir_all(site.join("six-1.16.0.egg-info")).unwrap();
        std::fs::write(d.join("pyvenv.cfg"), "home = x\n").unwrap();
        std::fs::create_dir_all(d.join("Scripts")).unwrap();
        let py = d.join("Scripts").join("python.exe");
        std::fs::write(&py, "").unwrap();
        let got = installed(&py);
        let _ = std::fs::remove_dir_all(&d);
        let got = got.expect("site-packages");
        assert!(got.contains("flask-login") && got.contains("six"), "{got:?}");
    }
}
