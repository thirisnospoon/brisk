use super::*;
use futures::StreamExt;

fn script(local: Option<&str>, map: Option<SourceMap>, sources: Vec<Option<&str>>) -> Script {
    Script { url: "http://h/x.js".into(), local: local.map(PathBuf::from), map, sources: sources.into_iter().map(|s| s.map(PathBuf::from)).collect() }
}

#[test]
fn breakpoint_places() {
    let lines = vec![(2u32, None), (5, Some("x > 1".to_string()))];
    // A script that is the file itself: the same lines.
    let plain = script(Some("/p/src/a.js"), None, vec![]);
    let key = path_key(Path::new("/p/src/a.js"));
    assert_eq!(locations(&plain, &key, &lines), vec![(2, 0, None), (5, 0, Some("x > 1".into()))]);
    assert!(locations(&plain, &path_key(Path::new("/p/src/b.js")), &lines).is_empty());
    assert_eq!(original(&plain, 7, 3), Some((PathBuf::from("/p/src/a.js"), 7, 3)));

    // A bundle whose line n+10 is line n of a.ts (one segment per line).
    let mappings = ";".repeat(10) + &["AAAA"].into_iter().chain(std::iter::repeat_n("AACA", 9)).collect::<Vec<_>>().join(";");
    let json = format!(r#"{{"version":3,"sources":["a.ts"],"mappings":"{mappings}"}}"#);
    let map = SourceMap::parse(&json, "http://h/x.js.map").unwrap();
    let bundled = script(None, Some(map), vec![Some("/p/src/a.ts")]);
    let key = path_key(Path::new("/p/src/a.ts"));
    assert_eq!(locations(&bundled, &key, &lines), vec![(12, 0, None), (15, 0, Some("x > 1".into()))]);
    assert_eq!(original(&bundled, 13, 0), Some((PathBuf::from("/p/src/a.ts"), 3, 0)));
    assert_eq!(original(&bundled, 2, 0), None);
}

#[test]
fn values_and_reasons() {
    assert_eq!(describe(&json!({"type": "string", "value": "a\"b"})), r#""a\"b""#);
    assert_eq!(describe(&json!({"type": "number", "value": 42, "description": "42"})), "42");
    assert_eq!(describe(&json!({"type": "number", "unserializableValue": "NaN", "description": "NaN"})), "NaN");
    assert_eq!(describe(&json!({"type": "undefined"})), "undefined");
    assert_eq!(describe(&json!({"type": "object", "subtype": "null", "value": null})), "null");
    assert_eq!(describe(&json!({"type": "object", "className": "Array", "subtype": "array", "description": "Array(3)", "objectId": "1"})), "Array(3)");
    assert_eq!(describe(&json!({"type": "function", "description": "function add(a, b) {\n  return a + b;\n}"})), "ƒ add(a, b)");
    assert_eq!(type_name(&json!({"type": "object", "className": "HTMLDivElement", "subtype": "node"})), "HTMLDivElement");
    assert_eq!(type_name(&json!({"type": "boolean", "value": true})), "boolean");

    assert_eq!(pause_mode(&["raised", "uncaught"]), "all");
    assert_eq!(pause_mode(&["uncaught"]), "uncaught");
    assert_eq!(pause_mode(&["userUnhandled"]), "uncaught");
    assert_eq!(pause_mode(&[]), "none");

    assert_eq!(stop_reason(&json!({"reason": "other", "hitBreakpoints": ["1:2:0:x"]}), None), "breakpoint");
    assert_eq!(stop_reason(&json!({"reason": "other", "hitBreakpoints": []}), Some("step")), "step");
    assert_eq!(stop_reason(&json!({"reason": "exception", "hitBreakpoints": []}), Some("step")), "exception");
    assert_eq!(stop_reason(&json!({"reason": "other"}), None), "breakpoint");

    let call = json!({"type": "log", "args": [{"type": "string", "value": "count"}, {"type": "number", "value": 3, "description": "3"}]});
    assert_eq!(console_text(&call), "count 3");
}

/// The adapter answers through the in-process client before any browser runs.
#[test]
fn in_process_requests() {
    let (client, mut events) = start().unwrap();
    let r = futures::executor::block_on(client.request("initialize", crate::initialize_args())).unwrap().unwrap();
    assert_eq!(r["supportsConfigurationDoneRequest"], json!(true));
    let r = futures::executor::block_on(client.request("threads", json!({}))).unwrap().unwrap();
    assert_eq!(r["threads"][0]["id"], json!(1));
    let e = futures::executor::block_on(client.request("stackTrace", json!({"threadId": 1}))).unwrap();
    assert!(e.unwrap_err().contains("not running"));
    // No URL: launch fails and the adapter ends.
    let e = futures::executor::block_on(client.request("launch", json!({"url": ""}))).unwrap();
    assert!(e.unwrap_err().contains("No URL"));
    let ended = futures::executor::block_on(async {
        while let Some(ev) = events.next().await {
            if matches!(ev, Event::AdapterExited) {
                return true;
            }
        }
        false
    });
    assert!(ended);
}

/// A one-folder HTTP server for the browser test: GET /path serves `dir/path`.
fn serve_dir(dir: PathBuf) -> u16 {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let dir = dir.clone();
            std::thread::spawn(move || {
                let mut s = s;
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => raw.extend_from_slice(&buf[..n]),
                    }
                }
                let req = String::from_utf8_lossy(&raw);
                let path = req.split_whitespace().nth(1).unwrap_or("/").split('?').next().unwrap_or("/").trim_start_matches('/').to_string();
                let path = if path.is_empty() { "index.html".to_string() } else { path };
                let (status, body, ty) = match std::fs::read(dir.join(&path)) {
                    Ok(b) => ("200 OK", b, if path.ends_with(".html") { "text/html" } else { "text/javascript" }),
                    Err(_) => ("404 Not Found", Vec::new(), "text/plain"),
                };
                let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: {ty}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(&body);
            });
        }
    });
    port
}

/// Chrome or Edge on this machine: a breakpoint in a TypeScript file reached through an
/// inline source map, the frame at the original line, a local variable, an evaluation.
/// `cargo test -p brisk-dap browser_session -- --ignored`
#[test]
#[ignore]
fn browser_session() {
    if browser::find(None).is_none() {
        eprintln!("no browser on this machine");
        return;
    }
    let dir = std::env::temp_dir().join(format!("brisk-cdp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("dist")).unwrap();
    // The "compiled" file keeps the lines of the original one.
    let ts = "function add(a: number, b: number) {\n  const sum = a + b;\n  return sum;\n}\nconsole.log('sum', add(2, 3));\n";
    let js = "function add(a, b) {\n  const sum = a + b;\n  return sum;\n}\nconsole.log('sum', add(2, 3));\n";
    std::fs::write(dir.join("src/app.ts"), ts).unwrap();
    let mappings = ["AAAA"].into_iter().chain(std::iter::repeat_n("AACA", 4)).collect::<Vec<_>>().join(";");
    let map = format!(r#"{{"version":3,"sources":["../src/app.ts"],"mappings":"{mappings}"}}"#);
    let js = format!("{js}//# sourceMappingURL=data:application/json;base64,{}\n", ws::base64(map.as_bytes()));
    std::fs::write(dir.join("dist/app.js"), js).unwrap();
    std::fs::write(dir.join("index.html"), "<!doctype html><title>t</title><script src=\"/dist/app.js\"></script>").unwrap();
    let port = serve_dir(dir.clone());

    let (client, mut events) = start().unwrap();
    let req = |c: &str, a: Value| futures::executor::block_on(client.request(c, a)).unwrap();
    let mut wait = |name: &str| {
        futures::executor::block_on(async {
            while let Some(ev) = events.next().await {
                match ev {
                    Event::Dap { event, body } if event == name => return body,
                    Event::Dap { event, body } if event == "output" => eprintln!("output: {}", body["output"]),
                    Event::AdapterExited => panic!("the adapter exited waiting for {name}"),
                    _ => {}
                }
            }
            panic!("no {name}")
        })
    };
    req("initialize", crate::initialize_args()).unwrap();
    req("launch", launch_args(&format!("http://127.0.0.1:{port}/"), "", &dir)).unwrap();
    wait("initialized");
    let ts_path = dir.join("src").join("app.ts");
    let r = req("setBreakpoints", json!({"source": {"path": ts_path.to_string_lossy()}, "breakpoints": [{"line": 3}]})).unwrap();
    assert_eq!(r["breakpoints"][0]["verified"], json!(true));
    req("setExceptionBreakpoints", json!({"filters": ["uncaught"]})).unwrap();
    req("configurationDone", json!({})).unwrap();
    let stopped = wait("stopped");
    assert_eq!(stopped["reason"], json!("breakpoint"));
    let st = req("stackTrace", json!({"threadId": 1})).unwrap();
    let top = &st["stackFrames"][0];
    eprintln!("top frame: {top}");
    assert_eq!(top["name"], json!("add"));
    assert_eq!(top["line"], json!(3));
    assert_eq!(path_key(Path::new(top["source"]["path"].as_str().unwrap())), path_key(&ts_path));
    let scopes = req("scopes", json!({"frameId": 1})).unwrap();
    assert_eq!(scopes["scopes"][0]["name"], json!("Locals"));
    let vars = req("variables", json!({"variablesReference": scopes["scopes"][0]["variablesReference"]})).unwrap();
    let sum = vars["variables"].as_array().unwrap().iter().find(|v| v["name"] == "sum").cloned().unwrap();
    assert_eq!(sum["value"], json!("5"));
    let ev = req("evaluate", json!({"expression": "a * 10 + b", "frameId": 1, "context": "watch"})).unwrap();
    assert_eq!(ev["result"], json!("23"));
    req("next", json!({"threadId": 1})).unwrap();
    assert_eq!(wait("stopped")["reason"], json!("step"));
    req("continue", json!({"threadId": 1})).unwrap();
    let _ = req("disconnect", json!({"terminateDebuggee": true}));
    client.kill();
    let _ = std::fs::remove_dir_all(&dir);
}
