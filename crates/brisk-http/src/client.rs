//! A small HTTP/1.1 client for the requests of `.http` files: plain TCP, or TLS through the
//! system's own stack (native-tls: SChannel on Windows), so it adds no TLS library of its own.
//! One connection per request (`Connection: close`); chunked and length-delimited bodies;
//! gzip and deflate; redirects; connect and read timeouts; cancel from another thread.
//!
//! Not supported: HTTP/2, proxies, cookies, client certificates.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_REDIRECTS: usize = 10;
/// Bodies past this are cut (the response says so).
pub const MAX_BODY: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prepared {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub follow_redirects: bool,
    pub timeout: Duration,
    pub connect_timeout: Duration,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Response {
    pub version: String,
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// The body was longer than [`MAX_BODY`].
    pub truncated: bool,
    pub elapsed: Duration,
    /// The URLs the request was redirected through, in order (the last answered).
    pub redirects: Vec<String>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        header(&self.headers, name)
    }
}

pub fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

/// Stops a request in flight: [`send`] returns `Err` with "Cancelled" soon after.
#[derive(Clone, Default)]
pub struct Cancel {
    flag: Arc<AtomicBool>,
    socket: Arc<Mutex<Option<TcpStream>>>,
}

impl Cancel {
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
        if let Some(s) = self.socket.lock().ok().and_then(|g| g.as_ref().and_then(|s| s.try_clone().ok())) {
            let _ = s.shutdown(Shutdown::Both);
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    fn watch(&self, s: &TcpStream) {
        if let Ok(mut g) = self.socket.lock() {
            *g = s.try_clone().ok();
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Url {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    /// Path and query, starting with `/`.
    pub target: String,
}

impl Url {
    pub fn parse(url: &str) -> Result<Url, String> {
        let url = url.trim();
        let (tls, rest) = match url.split_once("://") {
            Some((s, r)) if s.eq_ignore_ascii_case("https") => (true, r),
            Some((s, r)) if s.eq_ignore_ascii_case("http") => (false, r),
            Some((s, _)) => return Err(format!("Unsupported scheme '{s}' (http and https are)")),
            None => (false, url),
        };
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, target) = rest.split_at(end);
        let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
            let (h, after) = v6.split_once(']').ok_or_else(|| format!("Bad host in {url}"))?;
            (h.to_string(), after.strip_prefix(':'))
        } else {
            match authority.rsplit_once(':') {
                Some((h, p)) => (h.to_string(), Some(p)),
                None => (authority.to_string(), None),
            }
        };
        if host.is_empty() {
            return Err(format!("No host in '{url}'"));
        }
        let port = match port {
            Some(p) => p.parse().map_err(|_| format!("Bad port '{p}' in {url}"))?,
            None if tls => 443,
            None => 80,
        };
        let target = target.split('#').next().unwrap_or("");
        let target = if target.is_empty() || target.starts_with('?') { format!("/{target}") } else { target.to_string() };
        Ok(Url { tls, host, port, target: encode_target(&target) })
    }

    fn host_header(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        if self.port == if self.tls { 443 } else { 80 } {
            host
        } else {
            format!("{host}:{}", self.port)
        }
    }

    fn origin(&self) -> String {
        format!("{}://{}", if self.tls { "https" } else { "http" }, self.host_header())
    }

    /// A `Location` header against this URL.
    fn join(&self, location: &str) -> String {
        if location.contains("://") {
            location.to_string()
        } else if let Some(rest) = location.strip_prefix("//") {
            format!("{}://{rest}", if self.tls { "https" } else { "http" })
        } else if location.starts_with('/') {
            format!("{}{location}", self.origin())
        } else {
            let path = self.target.split('?').next().unwrap_or("/");
            let dir = &path[..path.rfind('/').map_or(0, |i| i + 1)];
            format!("{}{dir}{location}", self.origin())
        }
    }
}

/// Spaces and other bytes a request line cannot carry are percent-encoded; what is already
/// encoded stays.
fn encode_target(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    for b in t.bytes() {
        if b.is_ascii_graphic() {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

enum Stream {
    Plain(TcpStream),
    Tls(Box<native_tls::TlsStream<TcpStream>>),
}

/// How often a read waiting for the server looks at Cancel. Shutting the socket down from
/// another thread does not wake a blocked read on every system, so reads wait in short steps.
const TICK: Duration = Duration::from_millis(100);

/// The connection: reads wait at most `timeout` for data and stop soon after a cancel.
struct Conn {
    io: Stream,
    cancel: Cancel,
    timeout: Duration,
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let start = Instant::now();
        loop {
            let r = match &mut self.io {
                Stream::Plain(s) => s.read(buf),
                Stream::Tls(s) => s.read(buf),
            };
            match r {
                Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => {
                    if self.cancel.is_cancelled() {
                        return Err(std::io::Error::new(std::io::ErrorKind::ConnectionAborted, "Cancelled"));
                    }
                    if start.elapsed() >= self.timeout {
                        return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "timed out"));
                    }
                }
                r => return r,
            }
        }
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.io.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.io.flush()
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Stream::Plain(s) => s.write(buf),
            Stream::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Stream::Plain(s) => s.flush(),
            Stream::Tls(s) => s.flush(),
        }
    }
}

fn connect(url: &Url, req: &Prepared, cancel: &Cancel) -> Result<Conn, String> {
    let addrs: Vec<_> = (url.host.as_str(), url.port).to_socket_addrs().map_err(|e| format!("Cannot resolve {}: {e}", url.host))?.collect();
    let mut last = format!("Cannot resolve {}", url.host);
    let mut tcp = None;
    for a in addrs {
        if cancel.is_cancelled() {
            return Err("Cancelled".into());
        }
        match TcpStream::connect_timeout(&a, req.connect_timeout) {
            Ok(s) => {
                tcp = Some(s);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
                last = format!("Connection to {}:{} timed out after {}", url.host, url.port, secs(req.connect_timeout))
            }
            Err(e) => last = format!("Cannot connect to {}:{}: {e}", url.host, url.port),
        }
    }
    let tcp = tcp.ok_or(last)?;
    cancel.watch(&tcp);
    if cancel.is_cancelled() {
        return Err("Cancelled".into());
    }
    let _ = tcp.set_nodelay(true);
    tcp.set_read_timeout(Some(req.timeout)).map_err(|e| e.to_string())?;
    tcp.set_write_timeout(Some(req.timeout)).map_err(|e| e.to_string())?;
    let conn = |io| Conn { io, cancel: cancel.clone(), timeout: req.timeout };
    if !url.tls {
        tcp.set_read_timeout(Some(TICK.min(req.timeout))).map_err(|e| e.to_string())?;
        return Ok(conn(Stream::Plain(tcp)));
    }
    let tls = native_tls::TlsConnector::new().map_err(|e| format!("TLS: {e}"))?;
    match tls.connect(&url.host, tcp) {
        Ok(s) => {
            // The handshake waited the whole timeout; the response is read in steps.
            s.get_ref().set_read_timeout(Some(TICK.min(req.timeout))).map_err(|e| e.to_string())?;
            Ok(conn(Stream::Tls(Box::new(s))))
        }
        Err(native_tls::HandshakeError::Failure(e)) => Err(format!("TLS handshake with {} failed: {e}", url.host)),
        Err(native_tls::HandshakeError::WouldBlock(_)) => Err(format!("TLS handshake with {} timed out", url.host)),
    }
}

fn secs(d: Duration) -> String {
    if d.subsec_millis() == 0 {
        format!("{} s", d.as_secs())
    } else {
        format!("{} ms", d.as_millis())
    }
}

fn io_err(e: std::io::Error, req: &Prepared, cancel: &Cancel, what: &str) -> String {
    if cancel.is_cancelled() {
        "Cancelled".into()
    } else if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) {
        format!("No response within {} ({what})", secs(req.timeout))
    } else {
        format!("{what}: {e}")
    }
}

fn has(headers: &[(String, String)], name: &str) -> bool {
    header(headers, name).is_some()
}

/// Send the request and read the whole response, following redirects unless told not to.
pub fn send(req: &Prepared, cancel: &Cancel) -> Result<Response, String> {
    let started = Instant::now();
    let mut req = req.clone();
    let mut redirects = Vec::new();
    loop {
        let url = Url::parse(&req.url)?;
        let mut resp = exchange(&url, &req, cancel)?;
        let to = resp.header("location").map(str::to_string);
        if req.follow_redirects && matches!(resp.status, 301 | 302 | 303 | 307 | 308) && redirects.len() < MAX_REDIRECTS {
            if let Some(loc) = to {
                let next = url.join(&loc);
                // 303, and 301 / 302 after a POST, continue as a GET without the body (as
                // browsers and curl do).
                if resp.status == 303 || (matches!(resp.status, 301 | 302) && req.method == "POST") {
                    req.method = "GET".into();
                    req.body.clear();
                    req.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-length") && !k.eq_ignore_ascii_case("content-type"));
                }
                let host_changed = Url::parse(&next).map(|n| n.host != url.host).unwrap_or(true);
                if host_changed {
                    req.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("authorization") && !k.eq_ignore_ascii_case("cookie"));
                }
                redirects.push(next.clone());
                req.url = next;
                continue;
            }
        }
        resp.elapsed = started.elapsed();
        resp.redirects = redirects;
        return Ok(resp);
    }
}

fn exchange(url: &Url, req: &Prepared, cancel: &Cancel) -> Result<Response, String> {
    let mut stream = connect(url, req, cancel)?;
    let mut head = format!("{} {} HTTP/1.1\r\n", req.method, url.target);
    let mut headers = Vec::new();
    if !has(&req.headers, "host") {
        headers.push(("Host".to_string(), url.host_header()));
    }
    headers.extend(req.headers.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("connection")).cloned());
    if !has(&req.headers, "user-agent") {
        headers.push(("User-Agent".into(), concat!("Brisk/", env!("CARGO_PKG_VERSION")).into()));
    }
    if !has(&req.headers, "accept") {
        headers.push(("Accept".into(), "*/*".into()));
    }
    if !has(&req.headers, "accept-encoding") {
        headers.push(("Accept-Encoding".into(), "gzip, deflate".into()));
    }
    if !has(&req.headers, "content-length") && (!req.body.is_empty() || matches!(req.method.as_str(), "POST" | "PUT" | "PATCH")) {
        headers.push(("Content-Length".into(), req.body.len().to_string()));
    }
    headers.push(("Connection".into(), "close".into()));
    for (k, v) in &headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let mut out = head.into_bytes();
    out.extend_from_slice(&req.body);
    stream.write_all(&out).and_then(|_| stream.flush()).map_err(|e| io_err(e, req, cancel, "Sending the request"))?;

    let mut r = BufReader::new(stream);
    let (version, status, reason, headers) = loop {
        let mut line = String::new();
        let n = r.read_line(&mut line).map_err(|e| io_err(e, req, cancel, "Reading the response"))?;
        if n == 0 {
            return Err(if cancel.is_cancelled() { "Cancelled".into() } else { "The server closed the connection without a response".into() });
        }
        let line = line.trim_end();
        let mut parts = line.splitn(3, ' ');
        let version = parts.next().unwrap_or("").to_string();
        if !version.starts_with("HTTP/") {
            return Err(format!("Not an HTTP response: {}", line.chars().take(80).collect::<String>()));
        }
        let status: u16 = parts.next().and_then(|s| s.parse().ok()).ok_or_else(|| format!("Bad status line: {line}"))?;
        let reason = parts.next().unwrap_or("").to_string();
        let mut headers = Vec::new();
        loop {
            let mut h = String::new();
            let n = r.read_line(&mut h).map_err(|e| io_err(e, req, cancel, "Reading the headers"))?;
            let h = h.trim_end();
            if n == 0 || h.is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                headers.push((k.trim().to_string(), v.trim().to_string()));
            }
        }
        // 100 Continue and other interim answers come before the real one.
        if (100..200).contains(&status) && status != 101 {
            continue;
        }
        break (version, status, reason, headers);
    };
    let no_body = req.method == "HEAD" || status == 204 || status == 304 || (100..200).contains(&status);
    let mut truncated = false;
    let raw = if no_body {
        Vec::new()
    } else if header(&headers, "transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked")) {
        read_chunked(&mut r, &mut truncated).map_err(|e| io_err(e, req, cancel, "Reading the body"))?
    } else if let Some(len) = header(&headers, "content-length").and_then(|v| v.trim().parse::<usize>().ok()) {
        let take = len.min(MAX_BODY);
        truncated = len > MAX_BODY;
        let mut buf = vec![0; take];
        r.read_exact(&mut buf).map_err(|e| io_err(e, req, cancel, "Reading the body"))?;
        buf
    } else {
        let mut buf = Vec::new();
        (&mut r).take(MAX_BODY as u64 + 1).read_to_end(&mut buf).map_err(|e| io_err(e, req, cancel, "Reading the body"))?;
        if buf.len() > MAX_BODY {
            buf.truncate(MAX_BODY);
            truncated = true;
        }
        buf
    };
    let body = match header(&headers, "content-encoding").map(|v| v.trim().to_ascii_lowercase()) {
        Some(e) if !truncated && (e == "gzip" || e == "x-gzip") => decode(flate2::read::GzDecoder::new(&raw[..])).unwrap_or(raw),
        Some(e) if !truncated && e == "deflate" => {
            decode(flate2::read::ZlibDecoder::new(&raw[..])).or_else(|| decode(flate2::read::DeflateDecoder::new(&raw[..]))).unwrap_or(raw)
        }
        _ => raw,
    };
    Ok(Response { version, status, reason, headers, body, truncated, elapsed: Duration::ZERO, redirects: Vec::new() })
}

fn decode(r: impl Read) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    r.take(MAX_BODY as u64).read_to_end(&mut out).ok().map(|_| out)
}

fn read_chunked(r: &mut impl BufRead, truncated: &mut bool) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let mut line = String::new();
        if r.read_line(&mut line)? == 0 {
            return Ok(out);
        }
        let size = usize::from_str_radix(line.trim().split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, format!("bad chunk size {:?}", line.trim())))?;
        if size == 0 {
            // Trailers, up to the empty line.
            loop {
                let mut t = String::new();
                if r.read_line(&mut t)? == 0 || t.trim().is_empty() {
                    return Ok(out);
                }
            }
        }
        let keep = size.min(MAX_BODY.saturating_sub(out.len()));
        let start = out.len();
        out.resize(start + keep, 0);
        r.read_exact(&mut out[start..])?;
        if keep < size {
            *truncated = true;
            std::io::copy(&mut r.take((size - keep) as u64), &mut std::io::sink())?;
        }
        let mut crlf = String::new();
        r.read_line(&mut crlf)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// A server for one or more connections: each gets the next canned answer; returns the
    /// address and a channel with the requests it read.
    fn serve(answers: Vec<Vec<u8>>) -> (String, std::sync::mpsc::Receiver<String>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for answer in answers {
                let Ok((mut s, _)) = l.accept() else { return };
                let mut buf = vec![0; 65536];
                let mut got = Vec::new();
                // Read the head, then Content-Length bytes of body.
                loop {
                    let n = s.read(&mut buf).unwrap_or(0);
                    got.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&got).to_string();
                    if let Some(end) = text.find("\r\n\r\n") {
                        let len = text.lines().find_map(|l| l.strip_prefix("Content-Length: ")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                        if got.len() >= end + 4 + len {
                            break;
                        }
                    }
                    if n == 0 {
                        break;
                    }
                }
                let _ = tx.send(String::from_utf8_lossy(&got).to_string());
                if answer.is_empty() {
                    // Never answer: the client times out or is cancelled.
                    std::thread::sleep(Duration::from_secs(5));
                    continue;
                }
                let _ = s.write_all(&answer);
            }
        });
        (addr, rx)
    }

    fn req(method: &str, url: &str) -> Prepared {
        Prepared {
            method: method.into(),
            url: url.into(),
            headers: Vec::new(),
            body: Vec::new(),
            follow_redirects: true,
            timeout: Duration::from_secs(5),
            connect_timeout: Duration::from_secs(5),
        }
    }

    #[test]
    fn content_length_and_request_head() {
        let (addr, rx) = serve(vec![b"HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{\"id\": 42}\n".to_vec()]);
        let mut r = req("POST", &format!("http://{addr}/items?q=a b"));
        r.headers.push(("Content-Type".into(), "application/json".into()));
        r.body = b"{\"name\":\"x\"}".to_vec();
        let resp = send(&r, &Cancel::default()).unwrap();
        assert_eq!((resp.status, resp.reason.as_str()), (201, "Created"));
        assert_eq!(resp.body, b"{\"id\": 42}\n");
        assert_eq!(resp.header("content-type"), Some("application/json"));
        let got = rx.recv().unwrap();
        assert!(got.starts_with("POST /items?q=a%20b HTTP/1.1\r\n"), "{got}");
        assert!(got.contains(&format!("Host: {addr}\r\n")), "{got}");
        assert!(got.contains("Content-Length: 12\r\n") && got.ends_with("{\"name\":\"x\"}"), "{got}");
    }

    #[test]
    fn chunked_gzip_and_redirect() {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(b"hello, compressed world").unwrap();
        let gz = gz.finish().unwrap();
        let mut chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Encoding: gzip\r\n\r\n".to_vec();
        for part in gz.chunks(7) {
            chunked.extend_from_slice(format!("{:x}\r\n", part.len()).as_bytes());
            chunked.extend_from_slice(part);
            chunked.extend_from_slice(b"\r\n");
        }
        chunked.extend_from_slice(b"0\r\n\r\n");
        let (addr, rx) = serve(vec![b"HTTP/1.1 303 See Other\r\nLocation: /done\r\nContent-Length: 0\r\n\r\n".to_vec(), chunked]);
        let mut r = req("POST", &format!("http://{addr}/start"));
        r.body = b"x=1".to_vec();
        let resp = send(&r, &Cancel::default()).unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, b"hello, compressed world");
        assert_eq!(resp.redirects, [format!("http://{addr}/done")]);
        let _ = rx.recv().unwrap();
        assert!(rx.recv().unwrap().starts_with("GET /done HTTP/1.1"));
    }

    #[test]
    fn no_redirect_and_close_delimited() {
        let (addr, _rx) = serve(vec![b"HTTP/1.0 302 Found\r\nLocation: http://elsewhere/\r\n\r\nmoved".to_vec()]);
        let mut r = req("GET", &format!("http://{addr}/"));
        r.follow_redirects = false;
        let resp = send(&r, &Cancel::default()).unwrap();
        assert_eq!(resp.status, 302);
        assert_eq!(resp.body, b"moved");
    }

    #[test]
    fn timeout_and_cancel() {
        let (addr, _rx) = serve(vec![Vec::new(), Vec::new()]);
        let mut r = req("GET", &format!("http://{addr}/slow"));
        r.timeout = Duration::from_millis(300);
        let t = Instant::now();
        let e = send(&r, &Cancel::default()).unwrap_err();
        assert!(e.starts_with("No response within 300 ms"), "{e}");
        assert!(t.elapsed() < Duration::from_secs(3));
        r.timeout = Duration::from_secs(30);
        let cancel = Cancel::default();
        let c2 = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            c2.cancel();
        });
        let t = Instant::now();
        assert_eq!(send(&r, &cancel).unwrap_err(), "Cancelled");
        assert!(t.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn connection_refused() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        drop(l);
        let e = send(&req("GET", &format!("http://{addr}/")), &Cancel::default()).unwrap_err();
        assert!(e.starts_with(&format!("Cannot connect to 127.0.0.1:{}", addr.port())), "{e}");
    }

    #[test]
    fn urls() {
        let u = Url::parse("https://example.org").unwrap();
        assert_eq!((u.tls, u.host.as_str(), u.port, u.target.as_str()), (true, "example.org", 443, "/"));
        let u = Url::parse("localhost:8000/a/b?x=1#frag").unwrap();
        assert_eq!((u.tls, u.port, u.target.as_str()), (false, 8000, "/a/b?x=1"));
        assert_eq!(u.join("c"), "http://localhost:8000/a/c");
        assert_eq!(u.join("/root"), "http://localhost:8000/root");
        let u = Url::parse("http://[::1]:9/x").unwrap();
        assert_eq!((u.host.as_str(), u.port, u.host_header()), ("::1", 9, "[::1]:9".to_string()));
        assert!(Url::parse("ftp://x").is_err());
        assert!(Url::parse("http://:80/").is_err());
        assert!(Url::parse("http://h:99999/").is_err());
    }
}
