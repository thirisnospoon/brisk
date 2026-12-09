//! `LITEBRISK_IDE_SMOKE_HTTPCLIENT=1` (on an empty scratch folder, no network needed): the HTTP
//! Client. Starts a small HTTP server on 127.0.0.1 (std `TcpListener`), writes `api.http`
//! (a file variable, an environment variable, a JSON POST and a slow request) and
//! `http-client.env.json`, then checks: the ▶ marks, the environment choice, the request
//! sent from ▶ gets a Services row with 200, the pretty-printed JSON body and the request's
//! headers as the server saw them, cancelling the slow request, and the saved history.
//! Prints `smoke-httpclient:` lines; exits 1 on a failure.

use crate::editor::run_marks::RunTarget;
use crate::workspace::services_ui::Item;
use crate::workspace::{BottomTool, Workspace};
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn wait(cx: &AsyncWindowContext, ms: u64) -> gpui::Task<()> {
    cx.background_executor().timer(Duration::from_millis(ms))
}

fn check(ok: bool, what: &str, got: impl std::fmt::Debug) {
    if ok {
        eprintln!("smoke-httpclient: ok {what}");
    } else {
        eprintln!("smoke-httpclient: FAIL {what}: {got:?}");
        std::process::exit(1);
    }
}

/// Serves until the process ends: `/slow` waits 10 s, everything else echoes the request
/// line, its `X-Token` header and body as compact JSON. Each request's head is kept in `seen`.
fn serve(seen: Arc<Mutex<Vec<String>>>) -> Option<u16> {
    let l = TcpListener::bind("127.0.0.1:0").ok()?;
    let port = l.local_addr().ok()?.port();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let seen = seen.clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(match s.try_clone() {
                    Ok(c) => c,
                    Err(_) => return,
                });
                let mut head = Vec::new();
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    head.push(line.trim_end().to_string());
                }
                let header =
                    |n: &str| head.iter().find_map(|h| h.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v.trim().to_string()));
                let len: usize = header("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
                let mut body = vec![0; len];
                let _ = r.read_exact(&mut body);
                let line = head.first().cloned().unwrap_or_default();
                if let Ok(mut v) = seen.lock() {
                    v.push(head.join("\n"));
                }
                let mut s = s;
                if line.contains("/slow") {
                    std::thread::sleep(Duration::from_secs(10));
                }
                let out = serde_json::json!({
                    "line": line,
                    "token": header("x-token"),
                    "body": String::from_utf8_lossy(&body),
                })
                .to_string();
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-Server: smoke\r\n\r\n{out}", out.len());
            });
        }
    });
    Some(port)
}

/// The newest response's view state once it is no longer running: (status, error, body).
async fn finished(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, before: usize) -> Option<(Option<u16>, Option<String>, String)> {
    for _ in 0..100 {
        wait(cx, 100).await;
        let r = this
            .update(cx, |t, cx| {
                if t.http.entries.len() <= before {
                    return None;
                }
                let v = t.http.entries.first()?.view.clone()?;
                let v = v.read(cx);
                let s = v.saved.as_ref()?;
                Some((s.status, s.error.clone(), v.body_text(cx).unwrap_or_default()))
            })
            .ok()
            .flatten();
        if r.is_some() {
            return r;
        }
    }
    None
}

impl Workspace {
    pub(in crate::workspace) fn httpclient_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let Some(port) = serve(seen.clone()) else {
            return check(false, "a local server", "cannot bind 127.0.0.1");
        };
        let root = self.root.clone();
        let file = root.join("api.http");
        let _ = std::fs::write(root.join("http-client.env.json"), format!("{{\"dev\": {{\"host\": \"http://127.0.0.1:{port}\", \"token\": \"t-123\"}}}}"));
        let _ = std::fs::write(
            &file,
            "@id = 7\n\n### Create item\nPOST {{host}}/items/{{id}}\nContent-Type: application/json\nX-Token: {{token}}\n\n{\"name\": \"apple\", \"tags\": [\"a\", \"b\"]}\n\n### Slow\n# @timeout 30\nGET {{host}}/slow\n",
        );
        self.open_file(&file, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            wait(cx, 400).await;
            let marks = this.update(cx, |t, cx| t.active_editor().cloned().map(|e| e.update(cx, |e, _| e.run_marks())).unwrap_or_default()).unwrap_or_default();
            let got: Vec<(usize, RunTarget)> = marks.into_iter().map(|m| (m.line, m.target)).collect();
            check(got == [(3, RunTarget::Http), (11, RunTarget::Http)], "▶ on each request line", &got);

            // Without an environment {{host}} is unresolved: the row says so.
            let _ = this.update(cx, |t, cx| {
                if let Some(ed) = t.active_editor().cloned() {
                    t.http_run_at(&ed, 3, cx);
                }
            });
            let r = finished(&this, cx, 0).await;
            check(r.as_ref().is_some_and(|r| r.1.as_deref().is_some_and(|e| e.contains("{{host}}"))), "no environment: unresolved variable", &r);

            // The dev environment, then ▶ on the POST.
            let _ = this.update(cx, |t, cx| {
                let ed = t.active_editor().cloned();
                if let Some(frame) = ed.as_ref().and_then(|e| t.http_frame(e)) {
                    t.http_set_env(&frame, &file, Some("dev".into()), cx);
                }
            });
            let pref = std::fs::read_to_string(root.join(".litebrisk-ide").join("http-client.json")).unwrap_or_default();
            check(pref.contains("\"api.http\": \"dev\""), "the environment is remembered", &pref);
            let _ = this.update(cx, |t, cx| {
                if let Some(ed) = t.active_editor().cloned() {
                    t.http_run_at(&ed, 4, cx);
                }
            });
            let r = finished(&this, cx, 1).await;
            check(r.as_ref().is_some_and(|r| r.0 == Some(200) && r.1.is_none()), "POST answered 200", &r);
            let body = r.map(|r| r.2).unwrap_or_default();
            check(
                body.contains("\n  \"line\": \"POST /items/7 HTTP/1.1\"") && body.contains("\"token\": \"t-123\""),
                "pretty JSON with the substituted request",
                &body,
            );
            let head = seen.lock().map(|v| v.last().cloned().unwrap_or_default()).unwrap_or_default();
            check(head.contains("Content-Type: application/json") && head.contains("User-Agent: Litebrisk IDE/"), "headers as sent", &head);
            let shown = this
                .update(cx, |t, cx| {
                    let id = t.http.entries.first().map(|e| e.id);
                    let summary = t.http.entries.first().and_then(|e| e.view.as_ref()).map(|v| v.read(cx).summary());
                    (t.bottom == Some(BottomTool::Services), t.services.selected == id.map(Item::Http), summary)
                })
                .ok();
            check(shown.as_ref().is_some_and(|s| s.0 && s.1 && s.2.as_deref().is_some_and(|x| x.starts_with("200 OK"))), "Services shows the response", &shown);

            // The slow request, cancelled while it waits.
            let _ = this.update(cx, |t, cx| {
                if let Some(ed) = t.active_editor().cloned() {
                    t.http_run_at(&ed, 11, cx);
                }
            });
            wait(cx, 500).await;
            let running = this.update(cx, |t, cx| t.http.running(cx)).unwrap_or(0);
            check(running == 1, "the slow request is in flight", running);
            let t0 = std::time::Instant::now();
            let _ = this.update(cx, |t, _| {
                if let Some(id) = t.http.entries.first().map(|e| e.id) {
                    t.http_cancel(id);
                }
            });
            let r = finished(&this, cx, 2).await;
            check(
                r.as_ref().is_some_and(|r| r.1.as_deref() == Some("Cancelled")) && t0.elapsed() < Duration::from_secs(3),
                "cancel stops it",
                (&r, t0.elapsed()),
            );

            // History: three saved responses, outside the project's files.
            wait(cx, 300).await;
            let index = std::fs::read_to_string(root.join(".litebrisk-ide").join("http-responses").join("index.json")).unwrap_or_default();
            let n = http_client::history::index(&root.join(".litebrisk-ide").join("http-responses")).len();
            check(n == 3, "responses saved in .litebrisk-ide/http-responses", (n, index.len()));
            eprintln!("smoke-httpclient: OK");
            let _ = this.update(cx, |_, cx| cx.quit());
        })
        .detach();
    }
}
