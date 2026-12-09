//! Links that leave Brisk. GPUI's `open_url` hands its text to the shell (`ShellExecuteW`
//! on Windows), which runs programs, opens UNC shares and handles any registered scheme
//! (`search-ms:`, `ms-msdt:`, ...). The text of a link often comes from somewhere else: a
//! program's output (OSC 8), a docstring, release notes, a pull request. So every such link
//! goes through [`open_url`], which lets only web and mail links through.
//!
//! Project files are opened inside Brisk instead (an editor tab), never through the shell;
//! [`local_path`] says whether a path written in a document may be read at all.

use gpui::App;
use std::path::Path;

/// The URL to open for `url` when it is a web or mail link: `http://`, `https://`,
/// `mailto:`, or `www.` (opened as https). Anything else is None.
pub fn external_url(url: &str) -> Option<String> {
    let url = url.trim();
    if url.chars().any(|c| c.is_control()) {
        return None;
    }
    let lower = url.to_ascii_lowercase();
    let web = |rest: &str| {
        // A host must follow; `http:\\host` or `https:///x` are not web links.
        rest.chars().next().is_some_and(|c| c.is_alphanumeric() || c == '[')
    };
    if let Some(rest) = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://")) {
        return web(rest).then(|| escaped(url));
    }
    if let Some(rest) = lower.strip_prefix("mailto:") {
        return (!rest.is_empty() && !rest.starts_with(['/', '\\'])).then(|| escaped(url));
    }
    if lower.starts_with("www.") && web(&lower) {
        return Some(format!("https://{}", escaped(url)));
    }
    None
}

/// `url` with the characters a URL may not hold as they are percent-encoded: spaces and
/// quotes above all. The shell puts the URL into the browser's command line (`"%1"`), where
/// a quote would end the argument and let the rest pass as the browser's own options.
fn escaped(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for c in url.chars() {
        match c {
            ' ' | '"' | '<' | '>' | '`' | '{' | '}' | '|' | '\\' | '^' => out.push_str(&format!("%{:02X}", c as u32)),
            c if c.is_whitespace() => {
                let mut b = [0; 4];
                for byte in c.encode_utf8(&mut b).bytes() {
                    out.push_str(&format!("%{byte:02X}"));
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// Opens a web or mail link in the system's browser or mail program. Anything else is not
/// opened: the error says so, for the status bar or a toast.
pub fn open_url(cx: &App, url: &str) -> Result<(), String> {
    match external_url(url) {
        Some(u) => {
            cx.open_url(&u);
            Ok(())
        }
        None => Err(refused(url)),
    }
}

/// The message for a link that is not opened.
pub fn refused(url: &str) -> String {
    let shown: String = url.trim().chars().filter(|c| !c.is_control()).take(120).collect();
    format!("Not opened: {shown} (Brisk opens only http, https and mailto links)")
}

/// Opens an HTML file Brisk itself wrote (an exported report) in the browser: only an
/// existing `.html` file, never a program.
pub fn open_report(cx: &App, path: &Path) -> Result<(), String> {
    let s = path.to_string_lossy();
    let html = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"));
    if !html || !path.is_absolute() || !path.is_file() {
        return Err(format!("Not opened: {s}"));
    }
    cx.open_url(&format!("file:///{}", s.replace('\\', "/")));
    Ok(())
}

/// Whether a path written in a document (a Markdown image or link, a terminal link) is a
/// plain local path: relative, or absolute on a drive. Network paths (`\\host\share`,
/// `//host/share`), device paths (`\\.\`, `\\?\`), drive-relative paths (`C:x`) and URLs
/// of any scheme (`file:`, `search-ms:`) are not: just looking at them can connect to
/// another machine and hand it the user's Windows credentials.
pub fn local_path(p: &str) -> bool {
    let p = p.trim();
    if p.is_empty() || p.chars().any(|c| c.is_control()) {
        return false;
    }
    let sep = |c: char| c == '/' || c == '\\';
    // `\\host`, `//host`, `\\?\UNC\`, `\\.\`, `\??\UNC\` and their slash variants.
    if brisk_platform::fs::remote_or_device(p) {
        return false;
    }
    match p.find(':') {
        None => true,
        // `C:\x` or `C:/x`; a one-letter "scheme" is a drive.
        Some(1) if p.as_bytes()[0].is_ascii_alphabetic() => p[2..].starts_with(sep),
        // A colon before any separator starts a scheme (`file:`, `search-ms:`) or, on
        // Windows, names a stream or a device (`a.png:x`, `CON:`).
        Some(i) => !cfg!(windows) && p[..i].contains(sep),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_and_mail_links_open() {
        for ok in ["https://github.com/x/y/pull/1", "http://127.0.0.1:8000/", "mailto:a@b.c", "HTTPS://EXAMPLE.COM", "http://[::1]:5000/"] {
            assert_eq!(external_url(ok).as_deref(), Some(ok), "{ok}");
        }
        assert_eq!(external_url("www.python.org").as_deref(), Some("https://www.python.org"));
        // Quotes and spaces cannot end the browser's argument.
        assert_eq!(
            external_url(r#"https://x.org/a" --gpu-launcher="calc" b"#).as_deref(),
            Some("https://x.org/a%22%20--gpu-launcher=%22calc%22%20b")
        );
        assert_eq!(external_url("mailto:a@b.c?subject=hi there").as_deref(), Some("mailto:a@b.c?subject=hi%20there"));
        assert_eq!(external_url("https://x.org/a\u{3000}b").as_deref(), Some("https://x.org/a%E3%80%80b"));
        for bad in [
            r"C:\Windows\System32\calc.exe",
            "calc.exe",
            "calc",
            r"\\attacker\share\x.exe",
            "//attacker/share",
            "file:///C:/Windows/System32/calc.exe",
            "file://attacker/share/x",
            "search-ms:query=x&crumb=location:\\\\attacker\\share",
            "ms-msdt:/id PCWDiagnostic",
            "javascript:alert(1)",
            r"http:\\attacker\share",
            "https:///x",
            "https://\\\\attacker",
            "mailto:",
            "https://x\n.exe",
            "",
        ] {
            assert_eq!(external_url(bad), None, "{bad}");
        }
    }

    #[test]
    fn local_paths() {
        for ok in ["img/logo.png", "./a b.png", "../docs/x.svg", r"C:\Users\me\x.png", "C:/x.png", "/usr/share/x.png", "a%20b.png"] {
            assert!(local_path(ok), "{ok}");
        }
        for bad in [
            r"\\attacker\share\a.png",
            "//attacker/share/a.png",
            r"\/attacker/share",
            r"/\attacker\share",
            r"\\?\UNC\attacker\share\a.png",
            r"\??\UNC\attacker\share\a.png",
            "/??/UNC/attacker/share/a.png",
            r"\\.\UNC\attacker\share\a.png",
            "//?/UNC/attacker/share/a.png",
            r"\\.\pipe\x",
            "file://attacker/share/a.png",
            "file:///C:/a.png",
            "search-ms:query=x",
            "C:a.png",
            "",
            "a\n.png",
        ] {
            assert!(!local_path(bad), "{bad}");
        }
        if cfg!(windows) {
            assert!(!local_path("a.png:stream"));
            assert!(!local_path("CON:"));
        }
    }
}
