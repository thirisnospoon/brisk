//! Docker in Litebrisk IDE, like PyCharm's Docker plugin: Litebrisk IDE talks the Docker Engine API to an
//! engine that already runs (Docker Desktop's or Podman's pipe, a Unix socket, or another
//! machine's engine through `ssh`). No `docker` CLI is needed and Litebrisk IDE does not start a VM.
//! Every call blocks: run them in the background.

mod http;
pub mod transport;

pub use http::Response;
pub use transport::Engine;

use std::collections::BTreeMap;
use std::sync::Mutex;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub version: String,
    pub os: String,
    pub cpus: u64,
    pub memory: u64,
    pub containers: u64,
    pub running: u64,
    pub images: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Port {
    pub private: u16,
    pub public: Option<u16>,
    pub proto: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub image: String,
    /// `running`, `exited`, `paused`, `created`, `restarting`, `dead`.
    pub state: String,
    /// "Up 3 minutes", "Exited (0) 2 hours ago".
    pub status: String,
    pub ports: Vec<Port>,
    /// The Compose project and service it belongs to, if any.
    pub compose: Option<(String, String)>,
    pub created: i64,
}

impl Container {
    pub fn running(&self) -> bool {
        matches!(self.state.as_str(), "running" | "restarting" | "paused")
    }

    pub fn short_id(&self) -> &str {
        &self.id[..self.id.len().min(12)]
    }

    /// "0.0.0.0:8000→8000/tcp" style, published ports first.
    pub fn ports_text(&self) -> String {
        let mut v: Vec<String> = self
            .ports
            .iter()
            .map(|p| match p.public {
                Some(h) => format!("{h}→{}/{}", p.private, p.proto),
                None => format!("{}/{}", p.private, p.proto),
            })
            .collect();
        v.dedup();
        v.join(", ")
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Image {
    pub id: String,
    /// `repo:tag` names; `<none>` for a dangling image.
    pub tags: Vec<String>,
    pub size: u64,
    pub created: i64,
}

impl Image {
    pub fn short_id(&self) -> &str {
        let id = self.id.strip_prefix("sha256:").unwrap_or(&self.id);
        &id[..id.len().min(12)]
    }

    pub fn name(&self) -> String {
        self.tags.first().cloned().unwrap_or_else(|| format!("<none> {}", self.short_id()))
    }
}

/// One engine. Requests go one at a time over a kept-alive connection, which is opened again
/// when the engine or `ssh` dropped it.
pub struct Client {
    pub engine: Engine,
    conn: Mutex<Option<http::Conn>>,
}

impl Client {
    pub fn new(engine: Engine) -> Self {
        Client { engine, conn: Mutex::new(None) }
    }

    /// A request, retried once on a fresh connection if the kept one had gone.
    pub fn request(&self, method: &str, path: &str, body: Option<&[u8]>) -> Result<Response, String> {
        let mut guard = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        for attempt in 0..2 {
            let fresh = guard.is_none();
            if fresh {
                *guard = Some(http::Conn::new(self.engine.connect().map_err(|e| self.cannot_reach(e))?));
            }
            let Some(c) = guard.as_mut() else { continue };
            match c.request(method, path, body) {
                Ok(r) => {
                    if c.closed {
                        *guard = None;
                    }
                    return Ok(r);
                }
                Err(e) => {
                    *guard = None;
                    if fresh || attempt == 1 {
                        return Err(self.cannot_reach(e));
                    }
                }
            }
        }
        Err("the engine does not answer".into())
    }

    fn cannot_reach(&self, e: std::io::Error) -> String {
        match &self.engine {
            Engine::Ssh(h) => format!("Cannot reach Docker on {h}: {e} (is Docker installed there, and may this user run it?)"),
            _ => format!("Cannot reach the Docker engine: {e}"),
        }
    }

    fn get_json(&self, path: &str) -> Result<serde_json::Value, String> {
        let r = self.request("GET", path, None)?;
        if !r.ok() {
            return Err(r.error());
        }
        serde_json::from_slice(&r.body).map_err(|e| format!("Bad answer from the engine: {e}"))
    }

    fn post(&self, path: &str) -> Result<(), String> {
        let r = self.request("POST", path, None)?;
        // 304: already started / stopped.
        if r.ok() || r.status == 304 {
            Ok(())
        } else {
            Err(r.error())
        }
    }

    pub fn info(&self) -> Result<Info, String> {
        let v = self.get_json("/info")?;
        let n = |k: &str| v[k].as_u64().unwrap_or(0);
        Ok(Info {
            version: v["ServerVersion"].as_str().unwrap_or("").to_string(),
            os: v["OperatingSystem"].as_str().unwrap_or("").to_string(),
            cpus: n("NCPU"),
            memory: n("MemTotal"),
            containers: n("Containers"),
            running: n("ContainersRunning"),
            images: n("Images"),
        })
    }

    pub fn containers(&self) -> Result<Vec<Container>, String> {
        Ok(parse_containers(&self.get_json("/containers/json?all=1")?))
    }

    pub fn images(&self) -> Result<Vec<Image>, String> {
        Ok(parse_images(&self.get_json("/images/json")?))
    }

    pub fn start(&self, id: &str) -> Result<(), String> {
        self.post(&format!("/containers/{}/start", enc(id)))
    }

    pub fn stop(&self, id: &str) -> Result<(), String> {
        self.post(&format!("/containers/{}/stop", enc(id)))
    }

    pub fn restart(&self, id: &str) -> Result<(), String> {
        self.post(&format!("/containers/{}/restart", enc(id)))
    }

    pub fn pause(&self, id: &str) -> Result<(), String> {
        self.post(&format!("/containers/{}/pause", enc(id)))
    }

    pub fn unpause(&self, id: &str) -> Result<(), String> {
        self.post(&format!("/containers/{}/unpause", enc(id)))
    }

    /// Removes a stopped container (`force` also a running one).
    pub fn remove(&self, id: &str, force: bool) -> Result<(), String> {
        let r = self.request("DELETE", &format!("/containers/{}?force={}", enc(id), force as u8), None)?;
        if r.ok() {
            Ok(())
        } else {
            Err(r.error())
        }
    }

    pub fn remove_image(&self, id: &str) -> Result<(), String> {
        let r = self.request("DELETE", &format!("/images/{}", enc(id)), None)?;
        if r.ok() {
            Ok(())
        } else {
            Err(r.error())
        }
    }

    /// `docker inspect`, pretty-printed.
    pub fn inspect(&self, id: &str) -> Result<String, String> {
        let v = self.get_json(&format!("/containers/{}/json", enc(id)))?;
        serde_json::to_string_pretty(&v).map_err(|e| e.to_string())
    }

    /// Log lines after `since` (or the last `tail` lines), each with its time.
    pub fn logs(&self, id: &str, since: Option<Stamp>, tail: usize) -> Result<Vec<(Stamp, String)>, String> {
        let mut path = format!("/containers/{}/logs?stdout=1&stderr=1&timestamps=1", enc(id));
        match since {
            Some(s) => path.push_str(&format!("&since={}.{:09}", s.0, s.1)),
            None => path.push_str(&format!("&tail={tail}")),
        }
        let r = self.request("GET", &path, None)?;
        if !r.ok() {
            return Err(r.error());
        }
        let text = demux(&r.body);
        Ok(text
            .lines()
            .filter_map(|l| {
                let (ts, rest) = l.split_once(' ').unwrap_or((l, ""));
                let st = parse_stamp(ts)?;
                (since.is_none_or(|s| st > s)).then(|| (st, rest.to_string()))
            })
            .collect())
    }
}

/// A log line's time: seconds since 1970 and nanoseconds.
pub type Stamp = (i64, u32);

/// RFC 3339 in UTC as Docker writes it: `2026-11-30T15:26:28.123456789Z`.
pub fn parse_stamp(s: &str) -> Option<Stamp> {
    let s = s.strip_suffix('Z')?;
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, m, dd) = (d.next()??, d.next()??, d.next()??);
    let (hms, frac) = time.split_once('.').unwrap_or((time, ""));
    let mut t = hms.split(':').map(|x| x.parse::<i64>().ok());
    let (h, mi, se) = (t.next()??, t.next()??, t.next()??);
    let nanos = if frac.is_empty() { 0 } else { format!("{frac:0<9}")[..9].parse::<u32>().ok()? };
    // Days since 1970 (Howard Hinnant's days_from_civil).
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + dd - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some((days * 86400 + h * 3600 + mi * 60 + se, nanos))
}

/// A log body: the 8-byte frame headers of a container without a TTY are taken out (the
/// output of a TTY container is plain). Terminal escapes are dropped.
pub fn demux(body: &[u8]) -> String {
    let framed = body.len() >= 8 && body[0] <= 2 && body[1..4] == [0, 0, 0];
    let mut raw = Vec::with_capacity(body.len());
    if framed {
        let mut i = 0;
        while i + 8 <= body.len() {
            let n = u32::from_be_bytes([body[i + 4], body[i + 5], body[i + 6], body[i + 7]]) as usize;
            let end = (i + 8 + n).min(body.len());
            raw.extend_from_slice(&body[i + 8..end]);
            i = end;
        }
    } else {
        raw.extend_from_slice(body);
    }
    strip_ansi(&String::from_utf8_lossy(&raw)).replace('\r', "")
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        if it.peek() == Some(&'[') {
            it.next();
            for c in it.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        }
    }
    out
}

fn enc(id: &str) -> String {
    id.chars().filter(|c| c.is_ascii_alphanumeric() || "_.-:/@".contains(*c)).collect::<String>().replace('/', "%2F")
}

pub fn parse_containers(v: &serde_json::Value) -> Vec<Container> {
    let mut out: Vec<Container> = v
        .as_array()
        .map(|a| {
            a.iter()
                .map(|c| {
                    let labels: BTreeMap<String, String> =
                        c["Labels"].as_object().map(|m| m.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()).unwrap_or_default();
                    let compose =
                        labels.get("com.docker.compose.project").map(|p| (p.clone(), labels.get("com.docker.compose.service").cloned().unwrap_or_default()));
                    let mut ports: Vec<Port> = c["Ports"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter_map(|p| {
                                    Some(Port {
                                        private: p["PrivatePort"].as_u64()? as u16,
                                        public: p["PublicPort"].as_u64().map(|x| x as u16),
                                        proto: p["Type"].as_str().unwrap_or("tcp").to_string(),
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    ports.sort_by_key(|p| (p.public.is_none(), p.private));
                    Container {
                        id: c["Id"].as_str().unwrap_or("").to_string(),
                        name: c["Names"][0].as_str().unwrap_or("").trim_start_matches('/').to_string(),
                        image: c["Image"].as_str().unwrap_or("").to_string(),
                        state: c["State"].as_str().unwrap_or("").to_string(),
                        status: c["Status"].as_str().unwrap_or("").to_string(),
                        ports,
                        compose,
                        created: c["Created"].as_i64().unwrap_or(0),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    // Running first, then by name.
    out.sort_by(|a, b| b.running().cmp(&a.running()).then_with(|| a.name.cmp(&b.name)));
    out
}

pub fn parse_images(v: &serde_json::Value) -> Vec<Image> {
    let mut out: Vec<Image> = v
        .as_array()
        .map(|a| {
            a.iter()
                .map(|i| Image {
                    id: i["Id"].as_str().unwrap_or("").to_string(),
                    tags: i["RepoTags"]
                        .as_array()
                        .map(|t| t.iter().filter_map(|x| x.as_str()).filter(|x| *x != "<none>:<none>").map(str::to_string).collect())
                        .unwrap_or_default(),
                    size: i["Size"].as_u64().unwrap_or(0),
                    created: i["Created"].as_i64().unwrap_or(0),
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by_key(|i| i.name().to_lowercase());
    out
}

/// "83.2 MB", "1.5 GB" (decimal, as `docker images` shows).
pub fn size_text(b: u64) -> String {
    let b = b as f64;
    if b >= 1e9 {
        format!("{:.2} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else {
        format!("{:.0} kB", b / 1e3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_parse() {
        let v: serde_json::Value = serde_json::from_str(
            r#"[{"Id":"abcdef0123456789","Names":["/web-1"],"Image":"node:26","State":"exited","Status":"Exited (0) 1 hour ago","Ports":[],"Labels":{},"Created":1},
                {"Id":"0123456789abcdef","Names":["/app-db-1"],"Image":"postgres:18","State":"running","Status":"Up 2 minutes",
                 "Ports":[{"PrivatePort":5432,"Type":"tcp"},{"IP":"0.0.0.0","PrivatePort":5432,"PublicPort":15432,"Type":"tcp"},{"IP":"::","PrivatePort":5432,"PublicPort":15432,"Type":"tcp"}],
                 "Labels":{"com.docker.compose.project":"app","com.docker.compose.service":"db"},"Created":2}]"#,
        )
        .unwrap();
        let c = parse_containers(&v);
        assert_eq!(c[0].name, "app-db-1");
        assert!(c[0].running() && !c[1].running());
        assert_eq!(c[0].compose, Some(("app".into(), "db".into())));
        assert_eq!(c[0].ports_text(), "15432→5432/tcp, 5432/tcp");
        assert_eq!(c[0].short_id(), "0123456789ab");
        let i = parse_images(
            &serde_json::from_str(
                r#"[{"Id":"sha256:ffff0000aaaa1111","RepoTags":["<none>:<none>"],"Size":5},{"Id":"sha256:1","RepoTags":["caddy:2"],"Size":83200000}]"#,
            )
            .unwrap(),
        );
        assert_eq!(i[0].name(), "<none> ffff0000aaaa");
        assert_eq!(size_text(i[1].size), "83.2 MB");
    }

    #[test]
    fn logs_demux_and_stamps() {
        let mut body = Vec::new();
        for (s, t) in [(1u8, "2026-11-30T15:26:28.5Z out\n"), (2, "2026-11-30T15:26:29Z \x1b[31merr\x1b[0m\r\n")] {
            body.extend_from_slice(&[s, 0, 0, 0]);
            body.extend_from_slice(&(t.len() as u32).to_be_bytes());
            body.extend_from_slice(t.as_bytes());
        }
        assert_eq!(demux(&body), "2026-11-30T15:26:28.5Z out\n2026-11-30T15:26:29Z err\n");
        assert_eq!(demux(b"plain tty\n"), "plain tty\n");
        let a = parse_stamp("2026-11-30T15:26:28.5Z").unwrap();
        let b = parse_stamp("2026-11-30T15:26:29Z").unwrap();
        assert_eq!(a.1, 500_000_000);
        assert_eq!(b.0 - a.0, 1);
        assert!(b > a);
        assert_eq!(parse_stamp("1970-01-02T00:00:01Z"), Some((86401, 0)));
    }

    /// Against a real host: `LITEBRISK_IDE_DOCKER_TEST_HOST=dev-server cargo test -p docker -- --ignored`.
    /// Lists, then starts, stops and removes a container of its own (made from an image the
    /// host already has, labelled `litebrisk.test`), reading its logs on the way.
    #[test]
    #[ignore]
    fn engine_over_ssh() {
        let Ok(host) = std::env::var("LITEBRISK_IDE_DOCKER_TEST_HOST") else { return };
        let c = Client::new(Engine::Ssh(host));
        let info = c.info().unwrap();
        assert!(!info.version.is_empty());
        let images = c.images().unwrap();
        let image = images.iter().find(|i| i.tags.iter().any(|t| t.contains("alpine"))).or(images.first()).expect("an image").name();
        let name = format!("litebrisk-test-{}", std::process::id());
        let body =
            serde_json::json!({ "Image": image, "Entrypoint": ["sh", "-c", "echo hello from litebrisk; sleep 60"], "Labels": { "litebrisk.test": "1" } });
        let r = c.request("POST", &format!("/containers/create?name={name}"), Some(body.to_string().as_bytes())).unwrap();
        assert!(r.ok(), "{}", r.error());
        c.start(&name).unwrap();
        let listed = c.containers().unwrap();
        assert!(listed.iter().any(|x| x.name == name && x.running()), "{listed:?}");
        std::thread::sleep(std::time::Duration::from_millis(800));
        let logs = c.logs(&name, None, 100).unwrap();
        assert_eq!(logs.last().map(|l| l.1.as_str()), Some("hello from litebrisk"), "{logs:?}");
        assert!(c.logs(&name, Some(logs[0].0), 100).unwrap().is_empty());
        assert!(c.remove(&name, false).is_err(), "a running container is not removed without force");
        c.stop(&name).unwrap();
        assert!(!c.containers().unwrap().iter().any(|x| x.name == name && x.running()));
        c.remove(&name, false).unwrap();
        assert!(!c.containers().unwrap().iter().any(|x| x.name == name));
    }
}
