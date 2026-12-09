//! Just enough HTTP/1.1 for the Engine API: one request at a time on a kept-alive stream,
//! bodies by `Content-Length` or chunked.

use std::io::{BufRead, BufReader, Read, Write};

use crate::transport::Stream;

pub(crate) struct Conn {
    io: BufReader<Box<dyn Stream>>,
    /// The server said `Connection: close`: open a new one for the next request.
    pub closed: bool,
}

pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

impl Response {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// The engine's error text (`{"message": "..."}`), else the status.
    pub fn error(&self) -> String {
        serde_json::from_slice::<serde_json::Value>(&self.body)
            .ok()
            .and_then(|v| v["message"].as_str().map(str::to_string))
            .unwrap_or_else(|| format!("the engine answered {}", self.status))
    }
}

impl Conn {
    pub fn new(s: Box<dyn Stream>) -> Self {
        Conn { io: BufReader::with_capacity(64 * 1024, s), closed: false }
    }

    pub fn request(&mut self, method: &str, path: &str, body: Option<&[u8]>) -> std::io::Result<Response> {
        let mut head = format!("{method} {path} HTTP/1.1\r\nHost: docker\r\nUser-Agent: Litebrisk IDE\r\n");
        if let Some(b) = body {
            head.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", b.len()));
        } else if method != "GET" && method != "HEAD" {
            head.push_str("Content-Length: 0\r\n");
        }
        head.push_str("\r\n");
        let w = self.io.get_mut();
        w.write_all(head.as_bytes())?;
        if let Some(b) = body {
            w.write_all(b)?;
        }
        w.flush()?;
        let (status, headers) = self.read_head()?;
        // 1xx, 204 and 304 never have a body (and say no length).
        let body = if method == "HEAD" || status < 200 || status == 204 || status == 304 { Vec::new() } else { self.read_body(&headers, |_| true)? };
        Ok(Response { status, body })
    }

    fn read_line(&mut self) -> std::io::Result<String> {
        let mut l = String::new();
        if self.io.read_line(&mut l)? == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "the engine closed the connection"));
        }
        Ok(l.trim_end_matches(['\r', '\n']).to_string())
    }

    fn read_head(&mut self) -> std::io::Result<(u16, Vec<(String, String)>)> {
        let status_line = self.read_line()?;
        let status = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| std::io::Error::other(format!("not an HTTP answer: {status_line:?}")))?;
        let mut headers = Vec::new();
        loop {
            let l = self.read_line()?;
            if l.is_empty() {
                break;
            }
            if let Some((k, v)) = l.split_once(':') {
                headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
            }
        }
        if headers.iter().any(|(k, v)| k == "connection" && v.eq_ignore_ascii_case("close")) {
            self.closed = true;
        }
        Ok((status, headers))
    }

    fn read_body(&mut self, headers: &[(String, String)], mut chunk: impl FnMut(&[u8]) -> bool) -> std::io::Result<Vec<u8>> {
        let get = |name: &str| headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        let mut out = Vec::new();
        let mut keep = |data: &[u8], out: &mut Vec<u8>| -> bool {
            out.extend_from_slice(data);
            chunk(data)
        };
        if get("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
            loop {
                let size_line = self.read_line()?;
                let size = usize::from_str_radix(size_line.split(';').next().unwrap_or("").trim(), 16)
                    .map_err(|_| std::io::Error::other(format!("bad chunk size {size_line:?}")))?;
                if size == 0 {
                    // Trailers, then the empty line.
                    while !self.read_line()?.is_empty() {}
                    return Ok(out);
                }
                let mut buf = vec![0u8; size];
                self.io.read_exact(&mut buf)?;
                self.read_line()?;
                if !keep(&buf, &mut out) {
                    return Ok(out);
                }
            }
        }
        if let Some(n) = get("content-length").and_then(|v| v.parse::<usize>().ok()) {
            let mut buf = vec![0u8; n];
            self.io.read_exact(&mut buf)?;
            keep(&buf, &mut out);
            return Ok(out);
        }
        // No length: the body runs to the end of the connection.
        self.closed = true;
        let mut buf = [0u8; 16 * 1024];
        loop {
            let n = self.io.read(&mut buf)?;
            if n == 0 || !keep(&buf[..n], &mut out) {
                return Ok(out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// A canned server: what it will answer, and what it was sent.
    struct Fake {
        answer: Cursor<Vec<u8>>,
        sent: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    }
    impl Read for Fake {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            self.answer.read(b)
        }
    }
    impl Write for Fake {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.sent.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn keep_alive_lengths_and_chunks() {
        let answer = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nokHTTP/1.1 404 Not Found\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{\"me\r\n10\r\nssage\":\"no such\"\r\n2\r\n}\n\r\n0\r\n\r\n".to_vec();
        let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut c = Conn::new(Box::new(Fake { answer: Cursor::new(answer), sent: sent.clone() }));
        let r = c.request("GET", "/_ping", None).unwrap();
        assert_eq!((r.status, r.body.as_slice()), (200, b"ok".as_slice()));
        let r = c.request("POST", "/containers/x/start", None).unwrap();
        assert_eq!((r.status, r.error()), (404, "no such".to_string()));
        let sent = String::from_utf8(sent.lock().unwrap().clone()).unwrap();
        assert!(sent.starts_with("GET /_ping HTTP/1.1\r\nHost: docker\r\n"), "{sent}");
        assert!(sent.contains("POST /containers/x/start HTTP/1.1\r\n") && sent.contains("Content-Length: 0\r\n"), "{sent}");
        assert!(!c.closed);
    }
}
