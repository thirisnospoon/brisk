//! Code insight for an SSH interpreter: ty runs here, so the host's installed packages are
//! copied once into a local cache (their `.py` / `.pyi` sources only, gzipped on the way)
//! and given to ty as extra import paths. The standard library is ty's own typeshed. The copy
//! is made again only when a site-packages folder on the host changed (a package was
//! installed, upgraded or removed), which one `ssh` round trip tells.

use crate::ssh::{quote, run_script, SshInterpreter};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Files bigger than this are generated tables, not API: left out.
const MAX_FILE_KB: u64 = 1024;

/// The host's packages as ty sees them: one local folder per site-packages folder there.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mirror {
    pub dirs: Vec<PathBuf>,
    /// Whether this call copied anything (false: the cache was current).
    pub fetched: bool,
    pub bytes: u64,
}

/// Where the copies live: `%LOCALAPPDATA%\Brisk\remote-libs` (not roamed), else the temp
/// folder.
fn cache_root() -> PathBuf {
    match std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        Some(d) => PathBuf::from(d).join("Brisk").join("remote-libs"),
        None => std::env::temp_dir().join("brisk-remote-libs"),
    }
}

/// The cache folder of one interpreter on one host.
pub fn cache_dir(remote: &SshInterpreter) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&remote.host, &remote.python).hash(&mut h);
    cache_root().join(format!("{:016x}", h.finish()))
}

/// The folders of an earlier copy, without asking the host (an offline start).
pub fn cached(remote: &SshInterpreter) -> Vec<PathBuf> {
    let dir = cache_dir(remote);
    let Ok(fp) = std::fs::read_to_string(dir.join("fingerprint")) else { return Vec::new() };
    (0..fp.lines().count()).map(|i| dir.join(i.to_string())).filter(|d| d.is_dir()).collect()
}

const SITE_DIRS: &str =
    "import os, site\nds = site.getsitepackages() + [site.getusersitepackages()]\nfor d in ds:\n    if os.path.isdir(d):\n        print(int(os.stat(d).st_mtime), d)\n";

/// Brings the cache up to date with the host and returns its folders.
pub fn mirror(remote: &SshInterpreter) -> Result<Mirror, String> {
    let listing = run_script(&remote.host, &format!("{} -c {}", quote(&remote.python), quote(SITE_DIRS)), None)?;
    let fingerprint: String = listing.lines().filter(|l| l.contains(" /")).map(|l| format!("{}\n", l.trim())).collect();
    let dir = cache_dir(remote);
    let have = std::fs::read_to_string(dir.join("fingerprint")).unwrap_or_default();
    let n = fingerprint.lines().count();
    if have == fingerprint && !fingerprint.is_empty() {
        return Ok(Mirror { dirs: (0..n).map(|i| dir.join(i.to_string())).collect(), fetched: false, bytes: 0 });
    }
    // A fresh copy goes next to the old one and replaces it whole.
    let tmp = dir.with_extension("new");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let mut bytes = 0;
    for (i, line) in fingerprint.lines().enumerate() {
        let Some((_, site)) = line.split_once(' ') else { continue };
        let script = format!(
            "cd {} && find . \\( -name __pycache__ -o -name tests -o -name test \\) -prune -o -type f \\( -name '*.py' -o -name '*.pyi' -o -name py.typed \\) -size -{MAX_FILE_KB}k -print0 | tar --null -T - -cf - 2>/dev/null | gzip -1",
            quote(site)
        );
        let gz = crate::ssh::run_script_bytes(&remote.host, &script)?;
        bytes += gz.len() as u64;
        let mut tar = Vec::new();
        flate2::read::GzDecoder::new(&gz[..]).read_to_end(&mut tar).map_err(|e| format!("bad archive from {}: {e}", remote.host))?;
        unpack(&tar, &tmp.join(i.to_string()))?;
    }
    std::fs::write(tmp.join("fingerprint"), &fingerprint).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::rename(&tmp, &dir).map_err(|e| e.to_string())?;
    Ok(Mirror { dirs: (0..n).map(|i| dir.join(i.to_string())).collect(), fetched: true, bytes })
}

/// Writes the regular files of a tar archive (ustar or GNU, as `tar` on Linux makes it)
/// under `dest`. Names that would leave `dest` are skipped.
pub fn unpack(tar: &[u8], dest: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let mut at = 0;
    let mut long_name: Option<String> = None;
    while at + 512 <= tar.len() {
        let h = &tar[at..at + 512];
        if h.iter().all(|&b| b == 0) {
            break;
        }
        let field = |a: usize, b: usize| -> String {
            let f = &h[a..b];
            let end = f.iter().position(|&c| c == 0).unwrap_or(f.len());
            String::from_utf8_lossy(&f[..end]).into_owned()
        };
        let size = u64::from_str_radix(field(124, 136).trim(), 8).map_err(|_| "bad tar header".to_string())? as usize;
        let kind = h[156];
        let data_at = at + 512;
        let data = tar.get(data_at..data_at + size).ok_or("truncated tar")?;
        at = data_at + size.div_ceil(512) * 512;
        let name = match long_name.take() {
            Some(n) => n,
            None => {
                let (prefix, name) = (field(345, 500), field(0, 100));
                if prefix.is_empty() {
                    name
                } else {
                    format!("{prefix}/{name}")
                }
            }
        };
        match kind {
            // GNU: the next entry's long name.
            b'L' => {
                let end = data.iter().position(|&c| c == 0).unwrap_or(data.len());
                long_name = Some(String::from_utf8_lossy(&data[..end]).into_owned());
            }
            b'0' | 0 => {
                let rel = name.trim_start_matches("./");
                let parts: Vec<&str> = rel.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
                if parts.is_empty() || parts.iter().any(|p| *p == ".." || p.contains(':') || p.contains('\\')) {
                    continue;
                }
                let path = parts.iter().fold(dest.to_path_buf(), |p, part| p.join(part));
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                }
                std::fs::write(&path, data).map_err(|e| format!("{}: {e}", path.display()))?;
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpacks_what_tar_entry_writes() {
        let mut t = Vec::new();
        crate::ssh::tar_entry(&mut t, "./pkg/__init__.py", b"x = 1\n", 0).unwrap();
        let long = format!("{}/mod.pyi", "d".repeat(120));
        crate::ssh::tar_entry(&mut t, &long, b"def f() -> int: ...\n", 0).unwrap();
        crate::ssh::tar_entry(&mut t, "../evil.py", b"no", 0).unwrap();
        t.extend(std::iter::repeat_n(0u8, 1024));
        let dest = std::env::temp_dir().join(format!("brisk-unpack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dest);
        unpack(&t, &dest).unwrap();
        assert_eq!(std::fs::read_to_string(dest.join("pkg").join("__init__.py")).unwrap(), "x = 1\n");
        assert!(dest.join("d".repeat(120)).join("mod.pyi").is_file());
        assert!(!dest.parent().unwrap().join("evil.py").exists());
        let _ = std::fs::remove_dir_all(&dest);
    }

    /// `BRISK_SSH_TEST_HOST=dev-server cargo test -p brisk-run ssh_libs -- --ignored`
    #[test]
    #[ignore]
    fn mirrors_a_hosts_packages() {
        let Ok(host) = std::env::var("BRISK_SSH_TEST_HOST") else { return };
        let info = crate::ssh::probe(&host).unwrap();
        let (python, _) = info.pythons.first().cloned().unwrap();
        let remote = SshInterpreter { host, python, ..Default::default() };
        let first = mirror(&remote).unwrap();
        assert!(!first.dirs.is_empty());
        let again = mirror(&remote).unwrap();
        assert!(!again.fetched);
        assert_eq!(cached(&remote), again.dirs);
        let py_files = walk_count(&again.dirs);
        assert!(py_files > 0, "no sources copied");
        eprintln!("mirrored {py_files} files, {} KB gzipped", first.bytes / 1024);
    }

    fn walk_count(dirs: &[PathBuf]) -> usize {
        let mut n = 0;
        let mut stack = dirs.to_vec();
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                if e.path().is_dir() {
                    stack.push(e.path());
                } else {
                    n += 1;
                }
            }
        }
        n
    }
}
