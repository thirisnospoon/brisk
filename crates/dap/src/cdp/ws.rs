//! The small part of WebSocket (RFC 6455) the DevTools protocol needs: a client over plain
//! TCP to the browser on this machine, text messages, ping / pong and close.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};

const TEXT: u8 = 1;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;

/// The largest message accepted, all its frames together (DevTools sends whole scripts and
/// source maps, so tens of MB happen).
const MAX_MESSAGE: usize = 256 << 20;
/// The longest handshake line accepted.
const MAX_LINE: u64 = 64 << 10;

/// `ws://host:port/path` → ("host:port", "/path").
pub fn split_url(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("ws://")?;
    let slash = rest.find('/').unwrap_or(rest.len());
    let path = if slash < rest.len() { &rest[slash..] } else { "/" };
    Some((&rest[..slash], path))
}

pub fn base64(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Four bytes that differ between frames (masking is required of clients, not secrecy).
fn mask_key() -> [u8; 4] {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0x9e37_79b9);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    (N.fetch_add(0x6d2b_79f5, Ordering::Relaxed) ^ t).to_le_bytes()
}

/// One client frame: FIN set, masked with `mask`.
pub fn encode_frame(opcode: u8, payload: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let mut f = vec![0x80 | opcode];
    match payload.len() {
        n if n < 126 => f.push(0x80 | n as u8),
        n if n <= 0xffff => {
            f.push(0x80 | 126);
            f.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            f.push(0x80 | 127);
            f.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    f.extend_from_slice(&mask);
    f.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    f
}

/// The next frame: (fin, opcode, payload); None at the end of the stream.
pub fn read_frame(r: &mut impl Read) -> Option<(bool, u8, Vec<u8>)> {
    let mut h = [0u8; 2];
    r.read_exact(&mut h).ok()?;
    let (fin, opcode, masked) = (h[0] & 0x80 != 0, h[0] & 0x0f, h[1] & 0x80 != 0);
    let len = match h[1] & 0x7f {
        126 => {
            let mut b = [0u8; 2];
            r.read_exact(&mut b).ok()?;
            u16::from_be_bytes(b) as u64
        }
        127 => {
            let mut b = [0u8; 8];
            r.read_exact(&mut b).ok()?;
            u64::from_be_bytes(b)
        }
        n => n as u64,
    };
    let mut mask = [0u8; 4];
    if masked {
        r.read_exact(&mut mask).ok()?;
    }
    // A bigger frame is a broken or hostile peer: the connection ends rather than the IDE
    // trying to allocate it.
    if len > MAX_MESSAGE as u64 {
        return None;
    }
    let mut payload = vec![0u8; usize::try_from(len).ok()?];
    r.read_exact(&mut payload).ok()?;
    if masked {
        payload.iter_mut().enumerate().for_each(|(i, b)| *b ^= mask[i % 4]);
    }
    Some((fin, opcode, payload))
}

/// Sends text messages; shared by the reader (for pongs) and the callers.
#[derive(Clone)]
pub struct Sender(Arc<Mutex<TcpStream>>);

impl Sender {
    fn frame(&self, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
        let f = encode_frame(opcode, payload, mask_key());
        self.0.lock().unwrap_or_else(|e| e.into_inner()).write_all(&f)
    }

    pub fn send(&self, text: &str) -> std::io::Result<()> {
        self.frame(TEXT, text.as_bytes())
    }

    pub fn close(&self) {
        let _ = self.frame(CLOSE, &[]);
        let _ = self.0.lock().unwrap_or_else(|e| e.into_inner()).shutdown(std::net::Shutdown::Both);
    }
}

pub struct Receiver {
    r: BufReader<TcpStream>,
    tx: Sender,
}

impl Receiver {
    /// The next text message; None once the connection is closed.
    pub fn recv(&mut self) -> Option<String> {
        let mut msg = Vec::new();
        loop {
            let (fin, opcode, payload) = read_frame(&mut self.r)?;
            match opcode {
                PING => {
                    let _ = self.tx.frame(PONG, &payload);
                }
                CLOSE => return None,
                PONG => {}
                _ => {
                    if msg.len() + payload.len() > MAX_MESSAGE {
                        return None;
                    }
                    msg.extend_from_slice(&payload);
                    if fin {
                        return Some(String::from_utf8_lossy(&msg).into_owned());
                    }
                }
            }
        }
    }
}

/// Connects to `ws://host:port/path` (the browser's DevTools endpoint).
pub fn connect(url: &str) -> std::io::Result<(Sender, Receiver)> {
    let (host, path) = split_url(url).ok_or_else(|| std::io::Error::other(format!("not a ws:// URL: {url}")))?;
    let stream = TcpStream::connect(host)?;
    stream.set_nodelay(true)?;
    let key = base64(&[mask_key(), mask_key(), mask_key(), mask_key()].concat());
    let mut w = stream.try_clone()?;
    write!(
        w,
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    )?;
    let mut r = BufReader::new(stream.try_clone()?);
    let mut status = String::new();
    (&mut r).take(MAX_LINE).read_line(&mut status)?;
    if !status.split_whitespace().nth(1).is_some_and(|c| c == "101") {
        return Err(std::io::Error::other(format!("the browser refused the connection: {}", status.trim())));
    }
    loop {
        let mut line = String::new();
        let n = (&mut r).take(MAX_LINE + 1).read_line(&mut line)?;
        if n as u64 > MAX_LINE {
            return Err(std::io::Error::other("the browser sent a handshake header that is too long"));
        }
        if n == 0 || line.trim().is_empty() {
            break;
        }
    }
    let tx = Sender(Arc::new(Mutex::new(stream)));
    Ok((tx.clone(), Receiver { r, tx }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames() {
        assert_eq!(split_url("ws://127.0.0.1:9222/devtools/page/AB"), Some(("127.0.0.1:9222", "/devtools/page/AB")));
        assert_eq!(base64(b"hello"), "aGVsbG8=");
        assert_eq!(base64(b"hi!"), "aGkh");
        for len in [5usize, 200, 70_000] {
            let payload: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            let f = encode_frame(TEXT, &payload, [1, 2, 3, 4]);
            assert_eq!(f[0], 0x81);
            let (fin, op, back) = read_frame(&mut &f[..]).unwrap();
            assert!(fin);
            assert_eq!(op, TEXT);
            assert_eq!(back, payload);
        }
        // An unmasked server frame.
        let server = [0x81u8, 2, b'o', b'k'];
        assert_eq!(read_frame(&mut &server[..]), Some((true, TEXT, b"ok".to_vec())));
        assert_eq!(read_frame(&mut &server[..1]), None);
    }

    #[test]
    fn huge_frame_ends_the_connection() {
        for len in [u64::MAX, MAX_MESSAGE as u64 + 1] {
            let mut f = vec![0x81u8, 127];
            f.extend_from_slice(&len.to_be_bytes());
            f.extend_from_slice(b"ok");
            assert_eq!(read_frame(&mut &f[..]), None);
        }
    }
}
