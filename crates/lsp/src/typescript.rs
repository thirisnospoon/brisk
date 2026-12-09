//! Where TypeScript 7's native `tsc` comes from: the project's own `node_modules` (its
//! platform package), else the copy Litebrisk IDE downloaded into its settings folder. Downloading
//! fetches only the one platform package from the npm registry (about 10 MB) through the
//! system's `curl` and unpacks it with its `tar`.

use std::path::{Path, PathBuf};
use std::process::Stdio;

/// npm's name for this platform's native package: `@typescript/typescript-win32-x64`.
pub fn platform_package() -> Option<String> {
    let os = match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        "linux" => "linux",
        _ => return None,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => return None,
    };
    Some(format!("@typescript/typescript-{os}-{arch}"))
}

fn exe() -> &'static str {
    if cfg!(windows) {
        "tsc.exe"
    } else {
        "tsc"
    }
}

/// Litebrisk IDE's own copies: `<settings>/tools/typescript/<version>/lib/tsc`.
pub fn tools_dir() -> PathBuf {
    platform::dirs::config_dir().join("tools").join("typescript")
}

/// The native `tsc` of the project (`node_modules` in the root or a folder above it).
pub fn in_project(root: &Path) -> Option<PathBuf> {
    if platform::trust::restricted() {
        return None;
    }
    let pkg = platform_package()?;
    root.ancestors().map(|d| d.join("node_modules").join(&pkg).join("lib").join(exe())).find(|p| p.is_file())
}

/// The newest copy Litebrisk IDE downloaded.
pub fn downloaded() -> Option<PathBuf> {
    let mut versions: Vec<(Vec<u32>, PathBuf)> = std::fs::read_dir(tools_dir())
        .ok()?
        .flatten()
        .filter_map(|e| {
            let v: Vec<u32> = e.file_name().to_str()?.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
            let tsc = e.path().join("lib").join(exe());
            tsc.is_file().then_some((v, tsc))
        })
        .collect();
    versions.sort();
    versions.pop().map(|(_, p)| p)
}

/// `LITEBRISK_IDE_TSC` (smokes and tests), the project's, else Litebrisk IDE's download.
pub fn find(root: &Path) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("LITEBRISK_IDE_TSC") {
        return Some(PathBuf::from(p)).filter(|p| p.is_file());
    }
    in_project(root).or_else(downloaded)
}

pub(crate) fn system_tool(name: &str) -> PathBuf {
    if cfg!(windows) {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let p = PathBuf::from(root).join("System32").join(format!("{name}.exe"));
            if p.is_file() {
                return p;
            }
        }
    }
    PathBuf::from(name)
}

pub(crate) fn run_tool(c: &mut std::process::Command, what: &str) -> Result<Vec<u8>, String> {
    let out = c.stdin(Stdio::null()).output().map_err(|e| format!("cannot start {what}: {e}"))?;
    if !out.status.success() {
        let e = String::from_utf8_lossy(&out.stderr);
        return Err(format!("{what}: {}", e.trim().trim_start_matches("curl: ")));
    }
    Ok(out.stdout)
}

pub(crate) fn curl(url: &str) -> std::process::Command {
    let mut c = platform::process::command(system_tool("curl"));
    // HTTPS only, redirects included.
    c.args([
        "--silent",
        "--show-error",
        "--fail",
        "--location",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--connect-timeout",
        "10",
        "--max-time",
        "600",
    ])
    .arg(url);
    c
}

/// An npm version that is safe as a folder name under the tools folder: starts with a
/// digit, only letters, digits, `.`, `-` and `+`, no `..`, and no trailing dot (Windows
/// drops it, so `7.` would name the folder `7`).
pub(crate) fn valid_version(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 64
        && v.starts_with(|c: char| c.is_ascii_digit())
        && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
        && !v.contains("..")
        && !v.ends_with('.')
}

fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Checks a downloaded npm tarball against the `dist.integrity` (`sha512-<base64>`) of the
/// registry's metadata. A package without a SHA-512 integrity is refused.
pub(crate) fn check_integrity(meta: &serde_json::Value, file: &Path) -> Result<(), String> {
    use sha2::Digest;
    let want = meta.pointer("/dist/integrity").and_then(|v| v.as_str()).unwrap_or("");
    let Some(want) = want.split_whitespace().find_map(|s| s.strip_prefix("sha512-")) else {
        return Err("npm registry: the package has no SHA-512 integrity".into());
    };
    let mut f = std::fs::File::open(file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    let mut h = sha2::Sha512::new();
    std::io::copy(&mut f, &mut h).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    if base64(&h.finalize()) != want {
        return Err("the download does not match the npm registry's checksum".into());
    }
    Ok(())
}

/// Downloads the latest TypeScript 7 for this platform into [`tools_dir`] (blocking: run it
/// off the UI thread); the path of its `tsc`.
pub fn download() -> Result<PathBuf, String> {
    let pkg = platform_package().ok_or("TypeScript has no native build for this platform")?;
    let meta = run_tool(curl(&format!("https://registry.npmjs.org/{pkg}/latest")).args(["-H", "Accept: application/json"]), "npm registry")?;
    let meta: serde_json::Value = serde_json::from_slice(&meta).map_err(|e| format!("npm registry: {e}"))?;
    let version = meta["version"].as_str().ok_or("npm registry: no version")?.to_string();
    let tarball = meta.pointer("/dist/tarball").and_then(|v| v.as_str()).ok_or("npm registry: no tarball")?;
    if !valid_version(&version) || version.split('.').next().and_then(|m| m.parse::<u32>().ok()).is_none_or(|m| m < 7) {
        return Err(format!("unexpected TypeScript version {version}"));
    }
    let dir = tools_dir().join(&version);
    let tsc = dir.join("lib").join(exe());
    if tsc.is_file() {
        return Ok(tsc);
    }
    let tmp = tools_dir().join(format!(".{version}.part"));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
    let archive = tmp.join("package.tgz");
    run_tool(curl(tarball).arg("--output").arg(&archive), "download")?;
    if let Err(e) = check_integrity(&meta, &archive) {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    // npm tarballs hold everything under `package/`.
    run_tool(platform::process::command(system_tool("tar")).arg("-xzf").arg(&archive).arg("-C").arg(&tmp).args(["--strip-components", "1"]), "tar")?;
    let _ = std::fs::remove_file(&archive);
    if !tmp.join("lib").join(exe()).is_file() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err("the package has no tsc".into());
    }
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::rename(&tmp, &dir).map_err(|e| format!("cannot move {}: {e}", dir.display()))?;
    Ok(tsc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_stay_inside_the_tools_folder() {
        for ok in ["7.0.0", "7.0.0-dev.20251201.1", "7.1.0+build"] {
            assert!(valid_version(ok), "{ok}");
        }
        for bad in ["", "..", "7/../../x", "7\\..\\x", "7..", "7.", "x7", "7.0.0 ", "7:0", "7.0.0/..", "../7"] {
            assert!(!valid_version(bad), "{bad}");
        }
    }

    #[test]
    fn integrity_is_checked() {
        let d = std::env::temp_dir().join(format!("litebrisk-tsc-integrity-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("package.tgz");
        std::fs::write(&f, b"abc").unwrap();
        // SHA-512 of "abc", base64.
        let good = "sha512-3a81oZNherrMQXNJriBBMRLm+k6JqX6iCp7u5ktV05ohkpkqJ0/BqDa6PCOj/uu9RU1EI2Q86A4qmslPpUyknw==";
        assert!(check_integrity(&serde_json::json!({"dist": {"integrity": good}}), &f).is_ok());
        let bad = serde_json::json!({"dist": {"integrity": good.replace("3a81", "3a82")}});
        assert!(check_integrity(&bad, &f).unwrap_err().contains("does not match"));
        assert!(check_integrity(&serde_json::json!({"dist": {"shasum": "x"}}), &f).is_err());
        assert!(check_integrity(&serde_json::json!({"dist": {"integrity": "sha1-qZk+NkcGgWq6PiVxeFDCbJzQ2J0="}}), &f).is_err());
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn finds_the_project_copy() {
        let root = std::env::temp_dir().join(format!("litebrisk-tsc-find-{}", std::process::id()));
        let Some(pkg) = platform_package() else { return };
        let lib = root.join("node_modules").join(&pkg).join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::write(lib.join(exe()), "").unwrap();
        std::fs::create_dir_all(root.join("apps/web")).unwrap();
        assert_eq!(in_project(&root.join("apps/web")), Some(lib.join(exe())));
        let _ = std::fs::remove_dir_all(&root);
    }
}
