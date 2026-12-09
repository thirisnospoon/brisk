//! Chrome or Edge on this machine, started for debugging: its own temporary profile (so it
//! runs beside the user's browser), `--remote-debugging-port=0`, and the port read back from
//! the profile's `DevToolsActivePort`. Also a tiny HTTP GET for the DevTools endpoint list
//! and for source maps a dev server serves.

use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The browsers Litebrisk IDE looks for, in order (`LITEBRISK_IDE_BROWSER` first).
pub fn candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(p) = std::env::var_os("LITEBRISK_IDE_BROWSER") {
        out.push(PathBuf::from(p));
    }
    if cfg!(windows) {
        let dirs: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"].iter().filter_map(std::env::var_os).map(PathBuf::from).collect();
        for rel in [
            r"Google\Chrome\Application\chrome.exe",
            r"Microsoft\Edge\Application\msedge.exe",
            r"Chromium\Application\chrome.exe",
            r"BraveSoftware\Brave-Browser\Application\brave.exe",
        ] {
            out.extend(dirs.iter().map(|d| d.join(rel)));
        }
    } else if cfg!(target_os = "macos") {
        for app in
            ["Google Chrome.app/Contents/MacOS/Google Chrome", "Microsoft Edge.app/Contents/MacOS/Microsoft Edge", "Chromium.app/Contents/MacOS/Chromium"]
        {
            out.push(Path::new("/Applications").join(app));
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for name in ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "microsoft-edge", "msedge", "chrome"] {
            let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
            out.extend(std::env::split_paths(&path).map(|d| d.join(&exe)));
        }
    }
    out
}

/// The first browser found, or the configured one (`explicit`, when not empty).
pub fn find(explicit: Option<&str>) -> Option<PathBuf> {
    if let Some(e) = explicit.map(str::trim).filter(|e| !e.is_empty()) {
        return Some(PathBuf::from(e)).filter(|p| p.is_file());
    }
    candidates().into_iter().find(|p| p.is_file())
}

/// A readable name for the status: "Chrome", "Edge".
pub fn label(exe: &Path) -> &'static str {
    let n = exe.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    if n.contains("edge") {
        "Edge"
    } else if n.contains("brave") {
        "Brave"
    } else if n.contains("chromium") {
        "Chromium"
    } else {
        "Chrome"
    }
}

pub fn args(profile: &Path) -> Vec<String> {
    vec![
        "--remote-debugging-port=0".into(),
        format!("--user-data-dir={}", profile.display()),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-search-engine-choice-screen".into(),
        "about:blank".into(),
    ]
}

/// `DevToolsActivePort`: the port on its first line.
pub fn parse_port(text: &str) -> Option<u16> {
    text.lines().next()?.trim().parse().ok().filter(|p| *p != 0)
}

pub struct Launched {
    pub child: Child,
    pub port: u16,
    pub profile: PathBuf,
}

/// Starts the browser with a new profile under the temp folder and waits for its port.
pub fn launch(exe: &Path) -> Result<Launched, String> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    sweep_profiles(&std::env::temp_dir());
    let profile = std::env::temp_dir().join(format!("litebrisk-browser-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&profile);
    std::fs::create_dir_all(&profile).map_err(|e| format!("cannot create the browser profile: {e}"))?;
    let mut c = Command::new(exe);
    c.args(args(&profile)).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let child = c.spawn().map_err(|e| format!("cannot start {}: {e}", exe.display()))?;
    platform::process::adopt(&child);
    let mut l = Launched { child, port: 0, profile };
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(30) {
        if let Some(p) = std::fs::read_to_string(l.profile.join("DevToolsActivePort")).ok().as_deref().and_then(parse_port) {
            l.port = p;
            return Ok(l);
        }
        if let Ok(Some(status)) = l.child.try_wait() {
            // Chrome hands the URL to a running instance and exits when it cannot use the
            // profile; with our own profile this means it failed.
            return Err(format!("{} exited ({status}) before it was ready", label(exe)));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    platform::process::kill_tree(&mut l.child);
    Err(format!("{} did not open its debugging port", label(exe)))
}

/// Profiles left by sessions that ended without cleaning up (Litebrisk IDE was killed): those whose
/// browser no longer listens on its port.
fn sweep_profiles(tmp: &Path) {
    let Ok(dirs) = std::fs::read_dir(tmp) else { return };
    for d in dirs.flatten() {
        let name = d.file_name();
        if !name.to_string_lossy().starts_with("litebrisk-browser-") {
            continue;
        }
        let port = std::fs::read_to_string(d.path().join("DevToolsActivePort")).ok().as_deref().and_then(parse_port);
        let listening = port.is_some_and(|p| TcpStream::connect_timeout(&([127, 0, 0, 1], p).into(), Duration::from_millis(300)).is_ok());
        // A profile without a port file may be one starting right now: only old ones go.
        let old = d.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e > Duration::from_secs(600));
        if !listening && (port.is_some() || old) {
            let _ = std::fs::remove_dir_all(d.path());
        }
    }
}

/// The body of a chunked HTTP response.
fn dechunk(mut body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(eol) = body.windows(2).position(|w| w == b"\r\n") {
        let size = std::str::from_utf8(&body[..eol]).ok().and_then(|s| usize::from_str_radix(s.split(';').next().unwrap_or("").trim(), 16).ok());
        let Some(size) = size.filter(|s| *s > 0) else { break };
        let start = eol + 2;
        let end = start.saturating_add(size).min(body.len());
        out.extend_from_slice(&body[start..end]);
        body = body.get(end + 2..).unwrap_or(&[]);
    }
    out
}

/// The largest response [`http_get`] reads: source maps of big bundles are tens of MB.
const MAX_RESPONSE: usize = 256 << 20;
/// The longest status or header line [`http_get`] reads.
const MAX_LINE: u64 = 64 << 10;

/// GET `http://host[:port]/path` (no TLS: the browser's endpoint and local dev servers).
pub fn http_get(url: &str) -> Result<String, String> {
    let rest = url.strip_prefix("http://").ok_or_else(|| format!("only http:// is supported: {url}"))?;
    let slash = rest.find('/').unwrap_or(rest.len());
    let (host, path) = (&rest[..slash], if slash < rest.len() { &rest[slash..] } else { "/" });
    let addr = if host.contains(':') { host.to_string() } else { format!("{host}:80") };
    let addr = addr.replacen("localhost:", "127.0.0.1:", 1);
    let mut s = TcpStream::connect(&addr).map_err(|e| format!("{url}: {e}"))?;
    s.set_read_timeout(Some(Duration::from_secs(10))).ok();
    // One write: a server that reads the request once still gets all of it.
    let req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nAccept: */*\r\n\r\n");
    s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut r = BufReader::new(s);
    let mut status = String::new();
    (&mut r).take(MAX_LINE).read_line(&mut status).map_err(|e| e.to_string())?;
    if !status.split_whitespace().nth(1).is_some_and(|c| c.starts_with('2')) {
        return Err(format!("{url}: {}", status.trim()));
    }
    let (mut chunked, mut len) = (false, None);
    loop {
        let mut line = String::new();
        let n = (&mut r).take(MAX_LINE + 1).read_line(&mut line).map_err(|e| e.to_string())?;
        if n as u64 > MAX_LINE {
            return Err(format!("{url}: a response header is too long"));
        }
        if n == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
            if k == "transfer-encoding" && v.eq_ignore_ascii_case("chunked") {
                chunked = true;
            } else if k == "content-length" {
                len = v.parse::<usize>().ok();
            }
        }
    }
    let mut body = Vec::new();
    match (chunked, len) {
        (false, Some(n)) if n > MAX_RESPONSE => return Err(format!("{url}: the response is too large ({n} bytes)")),
        (false, Some(n)) => {
            body.resize(n, 0);
            r.read_exact(&mut body).map_err(|e| e.to_string())?;
        }
        _ => {
            // Until the server closes; a reset after the body (some servers close that way)
            // keeps what came.
            if let Err(e) = (&mut r).take(MAX_RESPONSE as u64 + 1).read_to_end(&mut body) {
                if body.is_empty() {
                    return Err(e.to_string());
                }
            }
            if body.len() > MAX_RESPONSE {
                return Err(format!("{url}: the response is too large"));
            }
        }
    }
    if chunked {
        body = dechunk(&body);
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// The DevTools WebSocket URL of the browser's first page.
pub fn page_target(port: u16) -> Result<String, String> {
    let start = Instant::now();
    loop {
        let list = http_get(&format!("http://127.0.0.1:{port}/json/list"))?;
        let v: Value = serde_json::from_str(&list).map_err(|e| format!("DevTools list: {e}"))?;
        let page = v.as_array().into_iter().flatten().find(|t| t.get("type").and_then(Value::as_str) == Some("page"));
        if let Some(url) = page.and_then(|t| t.get("webSocketDebuggerUrl")).and_then(Value::as_str) {
            return Ok(url.to_string());
        }
        if start.elapsed() > Duration::from_secs(10) {
            return Err("the browser has no page to debug".into());
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces() {
        assert_eq!(parse_port("53211\n/devtools/browser/abc\n"), Some(53211));
        assert_eq!(parse_port(""), None);
        assert_eq!(dechunk(b"4\r\nWiki\r\n6\r\npedia \r\n0\r\n\r\n"), b"Wikipedia ");
        assert_eq!(label(Path::new(r"C:\x\msedge.exe")), "Edge");
        assert_eq!(label(Path::new("/usr/bin/google-chrome")), "Chrome");
        let a = args(Path::new("/tmp/p"));
        assert!(a.contains(&"--remote-debugging-port=0".to_string()) && a.iter().any(|x| x.starts_with("--user-data-dir=")));
        assert!(find(Some("/no/such/browser")).is_none());
    }

    /// A one-shot HTTP server on a free port, answering `body` with `chunked` framing or not.
    fn serve(body: &'static str, chunked: bool) -> u16 {
        let resp = if chunked {
            format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n", body.len())
        } else {
            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len())
        };
        serve_raw(resp)
    }

    /// A one-shot HTTP server on a free port answering `resp` as is.
    fn serve_raw(resp: String) -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 1024];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                match s.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => req.extend_from_slice(&buf[..n]),
                }
            }
            let _ = s.write_all(resp.as_bytes());
        });
        port
    }

    #[test]
    fn stale_profiles() {
        let tmp = std::env::temp_dir().join(format!("litebrisk-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let live = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let dead_port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        for (name, port) in [("litebrisk-browser-1-0", dead_port), ("litebrisk-browser-2-0", live.local_addr().unwrap().port())] {
            std::fs::create_dir_all(tmp.join(name)).unwrap();
            std::fs::write(tmp.join(name).join("DevToolsActivePort"), format!("{port}\n/devtools/browser/x\n")).unwrap();
        }
        std::fs::create_dir_all(tmp.join("litebrisk-browser-3-0")).unwrap();
        std::fs::create_dir_all(tmp.join("other")).unwrap();
        sweep_profiles(&tmp);
        assert!(!tmp.join("litebrisk-browser-1-0").exists(), "its browser is gone");
        assert!(tmp.join("litebrisk-browser-2-0").exists(), "its browser listens");
        assert!(tmp.join("litebrisk-browser-3-0").exists(), "may be starting");
        assert!(tmp.join("other").exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn get() {
        let p = serve(r#"[{"type":"page","webSocketDebuggerUrl":"ws://127.0.0.1:1/devtools/page/X"}]"#, false);
        assert_eq!(page_target(p).unwrap(), "ws://127.0.0.1:1/devtools/page/X");
        let p = serve("{\"version\":3}", true);
        assert_eq!(http_get(&format!("http://localhost:{p}/a.js.map")).unwrap(), "{\"version\":3}");
    }

    #[test]
    fn hostile_responses_are_errors() {
        // A length that would abort the IDE if it were allocated.
        let p = serve_raw(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{{}}", usize::MAX));
        assert!(http_get(&format!("http://127.0.0.1:{p}/a.js.map")).unwrap_err().contains("too large"));
        // An endless header line.
        let p = serve_raw(format!("HTTP/1.1 200 OK\r\nX: {}", "x".repeat(MAX_LINE as usize + 10)));
        assert!(http_get(&format!("http://127.0.0.1:{p}/a.js.map")).unwrap_err().contains("too long"));
        // A chunk size that overflows.
        assert_eq!(dechunk(b"ffffffffffffffff\r\nabc"), b"abc");
    }
}
