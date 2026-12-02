//! Debugging a page in Chrome or Edge, as PyCharm's "JavaScript Debug" configuration: an
//! adapter that runs inside Brisk, speaks the Debug Adapter Protocol to the Debug window
//! (through [`Client::in_process`], so the window works as with debugpy) and the Chrome
//! DevTools Protocol to the browser.
//!
//! - `launch` finds the browser ([`browser::find`]), starts it with a temporary profile and
//!   connects to its page; `configurationDone` opens the URL, so breakpoints in code that
//!   runs at load are hit.
//! - The browser pauses before each script runs (an instrumentation breakpoint); by then
//!   the script's source map is read and the breakpoints of the files it comes from are
//!   placed in it. Without a map, a script served from the project (`/src/main.js`) is the
//!   file itself.
//! - Paused frames are shown at their original files and lines; scopes and variables come
//!   from `Runtime.getProperties`, expressions from `Debugger.evaluateOnCallFrame`.
//!
//! The same adapter debugs Node.js ([`node_launch_args`]: Vitest and Jest tests): the process
//! starts with the inspector waiting, and `configurationDone` lets it run.

pub mod browser;
pub mod node;
pub mod sourcemap;
pub mod ws;

use crate::{read_msg, write_msg, Client, Event};
use serde_json::{json, Value};
use sourcemap::{local_file, path_key, SourceMap};
use std::collections::HashMap;
use std::io::{BufReader, PipeReader, PipeWriter};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

/// The `launch` request's arguments: the page, the browser (empty: the first found) and the
/// project folder the page's files come from.
pub fn launch_args(url: &str, browser: &str, root: &Path) -> Value {
    json!({ "url": url, "browser": browser, "webRoot": root.to_string_lossy() })
}

/// The `launch` request's arguments for a Node.js process whose command already starts the
/// inspector on `port`, waiting for the debugger; `root` is the project folder.
pub fn node_launch_args(program: &Path, args: &[String], cwd: &Path, env: &HashMap<String, String>, port: u16, root: &Path) -> Value {
    json!({
        "program": program.to_string_lossy(),
        "args": args,
        "cwd": cwd.to_string_lossy(),
        "env": env,
        "port": port,
        "webRoot": root.to_string_lossy(),
    })
}

/// What [`Client::kill`] stops: the browser or the Node.js process, and the connection.
#[derive(Default)]
struct Ctl {
    browser: Mutex<Option<(Child, PathBuf)>>,
    process: Mutex<Option<Child>>,
    ws: Mutex<Option<ws::Sender>>,
}

impl Ctl {
    fn close_ws(&self) {
        if let Some(ws) = self.ws.lock().unwrap_or_else(|e| e.into_inner()).take() {
            ws.close();
        }
    }

    /// The Node.js process's exit code, once it ends within `wait`.
    fn wait_process(&self, wait: Duration) -> Option<i32> {
        let start = std::time::Instant::now();
        loop {
            {
                let mut p = self.process.lock().unwrap_or_else(|e| e.into_inner());
                match p.as_mut().map(|c| c.try_wait()) {
                    Some(Ok(Some(status))) => return Some(status.code().unwrap_or(1)),
                    Some(Ok(None)) => {}
                    _ => return None,
                }
            }
            if start.elapsed() >= wait {
                return None;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn running(&self) -> bool {
        let mut p = self.process.lock().unwrap_or_else(|e| e.into_inner());
        p.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }

    fn stop(&self) {
        self.close_ws();
        if let Some(mut child) = self.process.lock().unwrap_or_else(|e| e.into_inner()).take() {
            brisk_platform::process::kill_tree(&mut child);
        }
        if let Some((mut child, profile)) = self.browser.lock().unwrap_or_else(|e| e.into_inner()).take() {
            brisk_platform::process::kill_tree(&mut child);
            // The profile is ours; the browser may hold it for a moment after it exits.
            std::thread::spawn(move || {
                for _ in 0..20 {
                    if std::fs::remove_dir_all(&profile).is_ok() || !profile.exists() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
            });
        }
    }
}

/// Starts the adapter; the Debug window then sends `initialize` and `launch` as to debugpy.
pub fn start() -> std::io::Result<(Arc<Client>, futures::channel::mpsc::UnboundedReceiver<Event>)> {
    let ctl = Arc::new(Ctl::default());
    let c2 = ctl.clone();
    Client::in_process(move |reqs, out| serve(reqs, out, ctl), move || c2.stop())
}

/// Messages to the Debug window.
struct Dap(Mutex<Option<PipeWriter>>);

impl Dap {
    fn send(&self, v: Value) {
        if let Some(w) = self.0.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = write_msg(w, &v);
        }
    }

    fn respond(&self, seq: i64, command: &str, res: Result<Value, String>) {
        match res {
            Ok(body) => self.send(json!({"seq": 0, "type": "response", "request_seq": seq, "success": true, "command": command, "body": body})),
            Err(e) => self.send(json!({"seq": 0, "type": "response", "request_seq": seq, "success": false, "command": command, "message": e})),
        }
    }

    fn event(&self, event: &str, body: Value) {
        self.send(json!({"seq": 0, "type": "event", "event": event, "body": body}));
    }

    fn output(&self, category: &str, text: impl Into<String>) {
        self.event("output", json!({"category": category, "output": text.into()}));
    }

    /// The session is over: closing the pipe tells the Debug window.
    fn close(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

/// The DevTools connection: requests with replies; events go to the event thread.
struct Cdp {
    tx: ws::Sender,
    next: AtomicI64,
    pending: Mutex<HashMap<i64, mpsc::Sender<Result<Value, String>>>>,
}

impl Cdp {
    fn post(&self, id: i64, method: &str, params: Value) -> Result<(), String> {
        let msg = json!({"id": id, "method": method, "params": params});
        self.tx.send(&msg.to_string()).map_err(|e| format!("the browser connection is closed: {e}"))
    }

    fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let (tx, rx) = mpsc::channel();
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        // Waiting before the request goes, so a fast reply finds its waiter.
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).insert(id, tx);
        if let Err(e) = self.post(id, method, params) {
            self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
            return Err(e);
        }
        match rx.recv_timeout(Duration::from_secs(15)) {
            Ok(r) => r,
            Err(_) => {
                self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                Err(format!("the browser did not answer {method}"))
            }
        }
    }

    /// A request whose reply nobody waits for.
    fn send(&self, method: &str, params: Value) {
        let _ = self.post(self.next.fetch_add(1, Ordering::Relaxed), method, params);
    }
}

struct Script {
    url: String,
    /// The project file this script is, when it has no source map.
    local: Option<PathBuf>,
    map: Option<SourceMap>,
    /// The project file of each of the map's sources.
    sources: Vec<Option<PathBuf>>,
}

#[derive(Default)]
struct St {
    scripts: HashMap<String, Script>,
    /// Breakpoints by file (key: [`path_key`]): 0-based lines and conditions.
    wanted: HashMap<String, Vec<(u32, Option<String>)>>,
    /// The browser's breakpoint ids placed for each file.
    placed: HashMap<String, Vec<String>>,
    /// The paused call frames.
    frames: Vec<Value>,
    /// variablesReference − 1 → the object's id.
    refs: Vec<String>,
    /// Why the next pause happens ("step", "pause"), set by the request that caused it.
    expect: Option<&'static str>,
    /// The exception of the current pause: (class, description).
    exception: Option<(String, String)>,
    pause_on: &'static str,
    url: String,
    /// A Node.js process (no page): Node pauses once on start, before the program.
    node: bool,
    /// The user has seen a stop (the runner's own start stops come before any).
    stopped_once: bool,
}

struct Inner {
    dap: Dap,
    cdp: Cdp,
    st: Mutex<St>,
    root: PathBuf,
}

/// Where breakpoints on `lines` of file `key` go in `script`: (line, column, condition),
/// 0-based generated positions.
fn locations(script: &Script, key: &str, lines: &[(u32, Option<String>)]) -> Vec<(u32, u32, Option<String>)> {
    let mut out = Vec::new();
    if script.local.as_deref().is_some_and(|p| path_key(p) == key) {
        out.extend(lines.iter().map(|(l, c)| (*l, 0, c.clone())));
    }
    if let Some(map) = &script.map {
        for (src, p) in script.sources.iter().enumerate() {
            if p.as_deref().is_some_and(|p| path_key(p) == key) {
                out.extend(lines.iter().filter_map(|(l, c)| map.generated(src, *l).map(|(gl, gc, _)| (gl, gc, c.clone()))));
            }
        }
    }
    out
}

/// A generated position as (file, 0-based line, column) of the project, when known.
fn original(script: &Script, line: u32, col: u32) -> Option<(PathBuf, u32, u32)> {
    if let Some(map) = &script.map {
        let (src, l, c) = map.original(line, col)?;
        return Some((script.sources.get(src)?.clone()?, l, c));
    }
    Some((script.local.clone()?, line, col))
}

/// How a value shows in the Variables tree and in evaluate results.
pub fn describe(o: &Value) -> String {
    let s = |k: &str| o.get(k).and_then(Value::as_str);
    match s("type").unwrap_or("") {
        "string" => serde_json::to_string(o.get("value").unwrap_or(&Value::Null)).unwrap_or_default(),
        "undefined" => "undefined".into(),
        "object" if s("subtype") == Some("null") => "null".into(),
        "function" => {
            let d = s("description").unwrap_or("function");
            let head = d.lines().next().unwrap_or(d);
            let head = head.split('{').next().unwrap_or(head).trim();
            format!("ƒ {}", head.trim_start_matches("function").trim_start_matches("async function").trim())
        }
        _ => s("unserializableValue")
            .map(str::to_string)
            .or_else(|| o.get("value").filter(|v| !v.is_null()).map(|v| v.to_string()))
            .or_else(|| s("description").map(str::to_string))
            .unwrap_or_default(),
    }
}

/// The type shown beside a value: `Array`, `string`, `HTMLDivElement`.
fn type_name(o: &Value) -> String {
    let s = |k: &str| o.get(k).and_then(Value::as_str);
    match s("type") {
        Some("object") => s("className").or(s("subtype")).unwrap_or("Object").to_string(),
        Some(t) => t.to_string(),
        None => String::new(),
    }
}

/// The browser's pause-on-exceptions mode for the Debug window's filters (debugpy's names
/// and the generic ones).
pub fn pause_mode(filters: &[&str]) -> &'static str {
    if filters.iter().any(|f| matches!(*f, "raised" | "all" | "caught")) {
        "all"
    } else if filters.iter().any(|f| matches!(*f, "uncaught" | "userUnhandled")) {
        "uncaught"
    } else {
        "none"
    }
}

/// The DAP `stopped` reason for `Debugger.paused`.
pub fn stop_reason(params: &Value, expected: Option<&'static str>) -> &'static str {
    let hit = params.get("hitBreakpoints").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
    match params.get("reason").and_then(Value::as_str).unwrap_or("") {
        "exception" | "promiseRejection" => "exception",
        _ if hit => "breakpoint",
        _ => match expected {
            Some(r) => r,
            // A `debugger;` statement.
            None => "breakpoint",
        },
    }
}

/// The text of a `console.*` call: its arguments, as the browser's console prints them.
fn console_text(params: &Value) -> String {
    let args = params.get("args").and_then(Value::as_array).cloned().unwrap_or_default();
    let parts: Vec<String> = args
        .iter()
        .map(|a| match a.get("type").and_then(Value::as_str) {
            Some("string") => a.get("value").and_then(Value::as_str).unwrap_or("").to_string(),
            _ => describe(a),
        })
        .collect();
    parts.join(" ")
}

impl Inner {
    fn st(&self) -> std::sync::MutexGuard<'_, St> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The source map of a script, read from where `sourceMapURL` points.
    fn load_map(&self, url: &str, map_url: &str) -> Option<SourceMap> {
        if map_url.is_empty() {
            return None;
        }
        if let Some(text) = sourcemap::data_url(map_url) {
            return SourceMap::parse(&text, url);
        }
        let abs = sourcemap::join_url(url, map_url);
        let text = if abs.starts_with("http://") {
            browser::http_get(&abs).ok()?
        } else {
            let p = local_file(&abs, &self.root, &|p| p.is_file())?;
            std::fs::read_to_string(p).ok()?
        };
        SourceMap::parse(&text, &abs)
    }

    fn script_parsed(&self, p: &Value) {
        let (Some(id), Some(url)) = (p.get("scriptId").and_then(Value::as_str), p.get("url").and_then(Value::as_str)) else { return };
        if url.is_empty() || url.starts_with("chrome") || url.starts_with("devtools") {
            return;
        }
        let map = self.load_map(url, p.get("sourceMapURL").and_then(Value::as_str).unwrap_or(""));
        let exists = |p: &Path| p.is_file();
        let sources = map.as_ref().map(|m| m.sources.iter().map(|s| local_file(s, &self.root, &exists)).collect()).unwrap_or_default();
        let local = if map.is_none() { local_file(url, &self.root, &exists) } else { None };
        let script = Script { url: url.to_string(), local, map, sources };
        let mut st = self.st();
        type Places = Vec<(u32, u32, Option<String>)>;
        let todo: Vec<(String, Places)> = st.wanted.iter().map(|(k, lines)| (k.clone(), locations(&script, k, lines))).filter(|(_, l)| !l.is_empty()).collect();
        for (key, locs) in todo {
            for (line, col, cond) in locs {
                if let Some(bp) = self.set_breakpoint(id, line, col, cond) {
                    st.placed.entry(key.clone()).or_default().push(bp);
                }
            }
        }
        st.scripts.insert(id.to_string(), script);
    }

    fn set_breakpoint(&self, script: &str, line: u32, col: u32, cond: Option<String>) -> Option<String> {
        let mut params = json!({"location": {"scriptId": script, "lineNumber": line, "columnNumber": col}});
        if let Some(c) = cond.filter(|c| !c.trim().is_empty()) {
            params["condition"] = json!(c);
        }
        let r = self.cdp.call("Debugger.setBreakpoint", params).ok()?;
        r.get("breakpointId").and_then(Value::as_str).map(str::to_string)
    }

    /// The Debug window's breakpoints for one file replace the ones placed before.
    fn set_breakpoints(&self, args: &Value) -> Value {
        let path = PathBuf::from(args.pointer("/source/path").and_then(Value::as_str).unwrap_or(""));
        let key = path_key(&path);
        let bps = args.get("breakpoints").and_then(Value::as_array).cloned().unwrap_or_default();
        let lines: Vec<(u32, Option<String>)> = bps
            .iter()
            .map(|b| {
                let line = b.get("line").and_then(Value::as_u64).unwrap_or(1).saturating_sub(1) as u32;
                (line, b.get("condition").and_then(Value::as_str).map(str::to_string))
            })
            .collect();
        let mut st = self.st();
        for id in st.placed.remove(&key).unwrap_or_default() {
            self.cdp.send("Debugger.removeBreakpoint", json!({"breakpointId": id}));
        }
        let mut placed = Vec::new();
        for (sid, script) in &st.scripts {
            for (line, col, cond) in locations(script, &key, &lines) {
                if let Some(bp) = self.set_breakpoint(sid, line, col, cond) {
                    placed.push(bp);
                }
            }
        }
        st.placed.insert(key.clone(), placed);
        if lines.is_empty() {
            st.wanted.remove(&key);
        } else {
            st.wanted.insert(key, lines.clone());
        }
        // A file the page has not loaded yet gets its breakpoints when it loads.
        json!({ "breakpoints": lines.iter().map(|(l, _)| json!({"verified": true, "line": l + 1})).collect::<Vec<_>>() })
    }

    /// A pause the user asked for: a breakpoint of ours, an exception, a step or Pause, or a
    /// `debugger` statement (not at the first line, where the runners put theirs).
    fn users_stop(&self, p: &Value) -> bool {
        let st = self.st();
        let hit: Vec<&str> = p.get("hitBreakpoints").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
        if hit.iter().any(|h| st.placed.values().flatten().any(|b| b == h)) || st.expect.is_some() {
            return true;
        }
        let reason = p.get("reason").and_then(Value::as_str).unwrap_or("");
        if matches!(reason, "Break on start" | "instrumentation") {
            return false;
        }
        let line = p.pointer("/callFrames/0/location/lineNumber").and_then(Value::as_u64).unwrap_or(0);
        reason != "other" || (hit.is_empty() && line > 0)
    }

    fn paused(&self, p: &Value) {
        let starting = {
            let st = self.st();
            st.node && !st.stopped_once
        };
        if starting && !self.users_stop(p) {
            // `node --inspect-brk` stops before the program, Vitest's at the first line of the
            // first test file: not stops of the user's.
            self.cdp.send("Debugger.resume", json!({}));
            return;
        }
        if p.get("reason").and_then(Value::as_str) == Some("instrumentation") {
            // Before a script runs: its breakpoints are placed (scriptParsed came first).
            self.cdp.send("Debugger.resume", json!({}));
            return;
        }
        let mut st = self.st();
        st.stopped_once = true;
        st.frames = p.get("callFrames").and_then(Value::as_array).cloned().unwrap_or_default();
        st.refs.clear();
        let reason = stop_reason(p, st.expect.take());
        let mut body = json!({"reason": reason, "threadId": 1, "allThreadsStopped": true});
        st.exception = None;
        if reason == "exception" {
            let data = p.get("data").cloned().unwrap_or(Value::Null);
            let class = data.get("className").and_then(Value::as_str).unwrap_or("Error").to_string();
            let desc = data.get("description").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| describe(&data));
            let first = desc.lines().next().unwrap_or("").to_string();
            body["text"] = json!(first);
            body["description"] = json!(first);
            st.exception = Some((class, desc));
        }
        drop(st);
        self.dap.event("stopped", body);
    }

    fn stack_trace(&self) -> Value {
        let st = self.st();
        let frames: Vec<Value> = st
            .frames
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let name = f.get("functionName").and_then(Value::as_str).filter(|n| !n.is_empty()).unwrap_or("(anonymous)");
                let loc = f.get("location").cloned().unwrap_or(Value::Null);
                let sid = loc.get("scriptId").and_then(Value::as_str).unwrap_or("");
                let line = loc.get("lineNumber").and_then(Value::as_u64).unwrap_or(0) as u32;
                let col = loc.get("columnNumber").and_then(Value::as_u64).unwrap_or(0) as u32;
                let script = st.scripts.get(sid);
                match script.and_then(|s| original(s, line, col)) {
                    Some((path, l, c)) => {
                        let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        json!({"id": i + 1, "name": name, "line": l + 1, "column": c + 1, "source": {"name": file, "path": path.to_string_lossy()}})
                    }
                    None => {
                        let url = script.map(|s| s.url.as_str()).or_else(|| f.get("url").and_then(Value::as_str)).unwrap_or("");
                        let file = url.split(['?', '#']).next().unwrap_or(url).rsplit('/').next().unwrap_or(url);
                        json!({"id": i + 1, "name": name, "line": line + 1, "column": col + 1, "source": {"name": file}, "presentationHint": "subtle"})
                    }
                }
            })
            .collect();
        json!({"stackFrames": frames, "totalFrames": frames.len()})
    }

    fn reference(st: &mut St, object_id: &str) -> usize {
        st.refs.push(object_id.to_string());
        st.refs.len()
    }

    fn scopes(&self, frame: usize) -> Value {
        let mut st = self.st();
        let chain = st.frames.get(frame.wrapping_sub(1)).and_then(|f| f.get("scopeChain")).and_then(Value::as_array).cloned().unwrap_or_default();
        let mut scopes = Vec::new();
        for s in chain {
            let Some(oid) = s.pointer("/object/objectId").and_then(Value::as_str) else { continue };
            let kind = s.get("type").and_then(Value::as_str).unwrap_or("");
            let name = match kind {
                "local" => "Locals".to_string(),
                "global" => "Globals".to_string(),
                "closure" => match s.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()) {
                    Some(n) => format!("Closure ({n})"),
                    None => "Closure".to_string(),
                },
                k => {
                    let mut c = k.chars();
                    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
                }
            };
            let r = Self::reference(&mut st, oid);
            scopes.push(json!({"name": name, "variablesReference": r, "expensive": kind == "global"}));
        }
        json!({ "scopes": scopes })
    }

    fn variable(st: &mut St, name: &str, o: &Value) -> Value {
        let r = match (o.get("type").and_then(Value::as_str), o.get("objectId").and_then(Value::as_str)) {
            (Some("object"), Some(id)) if o.get("subtype").and_then(Value::as_str) != Some("null") => Self::reference(st, id),
            _ => 0,
        };
        json!({"name": name, "value": describe(o), "type": type_name(o), "variablesReference": r})
    }

    fn variables(&self, reference: usize) -> Result<Value, String> {
        let oid = self.st().refs.get(reference.wrapping_sub(1)).cloned().ok_or("unknown variables reference")?;
        let r = self.cdp.call("Runtime.getProperties", json!({"objectId": oid, "ownProperties": true, "generatePreview": false}))?;
        let mut st = self.st();
        let mut vars = Vec::new();
        let mut proto = None;
        for p in r.get("result").and_then(Value::as_array).into_iter().flatten() {
            let (Some(name), Some(value)) = (p.get("name").and_then(Value::as_str), p.get("value")) else { continue };
            let v = Self::variable(&mut st, name, value);
            if name == "__proto__" {
                proto = Some(v);
            } else {
                vars.push(v);
            }
        }
        vars.extend(proto);
        Ok(json!({ "variables": vars }))
    }

    fn evaluate(&self, args: &Value) -> Result<Value, String> {
        let expr = args.get("expression").and_then(Value::as_str).unwrap_or("");
        let silent = args.get("context").and_then(Value::as_str) != Some("repl");
        let frame = args.get("frameId").and_then(Value::as_u64).map(|f| f as usize);
        let call_frame = frame.and_then(|f| self.st().frames.get(f.wrapping_sub(1)).and_then(|c| c.get("callFrameId").cloned()));
        let r = match call_frame {
            Some(cf) => self.cdp.call("Debugger.evaluateOnCallFrame", json!({"callFrameId": cf, "expression": expr, "silent": silent})),
            None => self.cdp.call("Runtime.evaluate", json!({"expression": expr, "silent": silent, "replMode": true})),
        }?;
        if let Some(ex) = r.get("exceptionDetails") {
            let d = ex.pointer("/exception/description").and_then(Value::as_str).or_else(|| ex.get("text").and_then(Value::as_str)).unwrap_or("error");
            return Err(d.lines().next().unwrap_or(d).to_string());
        }
        let o = r.get("result").cloned().unwrap_or(Value::Null);
        let mut st = self.st();
        let v = Self::variable(&mut st, "", &o);
        Ok(json!({"result": v["value"], "type": v["type"], "variablesReference": v["variablesReference"]}))
    }

    fn event(&self, method: &str, p: &Value) {
        match method {
            "Debugger.scriptParsed" => self.script_parsed(p),
            "Debugger.paused" => self.paused(p),
            "Debugger.resumed" => {
                let mut st = self.st();
                st.frames.clear();
                st.refs.clear();
                drop(st);
                self.dap.event("continued", json!({"threadId": 1, "allThreadsContinued": true}));
            }
            "Runtime.executionContextsCleared" => {
                // A reload or navigation: the scripts (and breakpoints placed in them) go.
                let mut st = self.st();
                st.scripts.clear();
                st.placed.clear();
            }
            "Runtime.consoleAPICalled" => {
                let kind = p.get("type").and_then(Value::as_str).unwrap_or("log");
                let cat = if matches!(kind, "error" | "warning" | "assert") { "stderr" } else { "stdout" };
                self.dap.output(cat, console_text(p) + "\n");
            }
            "Runtime.exceptionThrown" => {
                let d = p
                    .pointer("/exceptionDetails/exception/description")
                    .and_then(Value::as_str)
                    .or_else(|| p.pointer("/exceptionDetails/text").and_then(Value::as_str));
                self.dap.output("stderr", format!("Uncaught {}\n", d.unwrap_or("exception")));
            }
            _ => {}
        }
    }
}

/// The CDP reader: replies to their callers, events (and the end) to `events`.
fn read_cdp(mut rx: ws::Receiver, inner: std::sync::Weak<Inner>, events: mpsc::Sender<Option<(String, Value)>>) {
    while let Some(text) = rx.recv() {
        let Ok(msg) = serde_json::from_str::<Value>(&text) else { continue };
        if let Some(id) = msg.get("id").and_then(Value::as_i64) {
            let Some(inner) = inner.upgrade() else { break };
            let waiter = inner.cdp.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
            if let Some(w) = waiter {
                let r = match msg.get("error") {
                    Some(e) => Err(e.get("message").and_then(Value::as_str).unwrap_or("error").to_string()),
                    None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
                };
                let _ = w.send(r);
            }
        } else if let Some(method) = msg.get("method").and_then(Value::as_str) {
            if method == "Inspector.detached" {
                break;
            }
            let _ = events.send(Some((method.to_string(), msg.get("params").cloned().unwrap_or(Value::Null))));
        }
    }
    let _ = events.send(None);
}

/// Starts the Node.js process and connects to its inspector; the session's state.
fn launch_node(l: node::Launch, root: PathBuf, dap: Dap, ctl: &Arc<Ctl>, pause_on: &'static str) -> Result<Arc<Inner>, (Dap, String)> {
    let (child, lines) = match node::spawn(&l) {
        Ok(c) => c,
        Err(e) => return Err((dap, format!("Cannot start {}: {e}", l.program.display()))),
    };
    *ctl.process.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
    let connected = node::target(l.port, &mut || ctl.running()).and_then(|u| ws::connect(&u).map_err(|e| e.to_string()));
    let (tx, rx) = match connected {
        Ok(c) => c,
        Err(e) => {
            // What the process printed tells why (a broken config, a missing package).
            ctl.stop();
            let said: String = lines.try_iter().map(|(_, l)| l).collect();
            return Err((dap, if said.trim().is_empty() { e } else { format!("{e}\n{}", said.trim_end()) }));
        }
    };
    *ctl.ws.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx.clone());
    let inner = Arc::new(Inner {
        dap,
        cdp: Cdp { tx, next: AtomicI64::new(1), pending: Mutex::default() },
        st: Mutex::new(St { pause_on, node: true, ..Default::default() }),
        root,
    });
    // The process's output goes to the Debug console. Node waiting for the debugger to go,
    // once the tests are done, ends the connection.
    let out = inner.clone();
    let ctl_out = ctl.clone();
    let printer = std::thread::spawn(move || {
        for (cat, line) in lines {
            if line.contains(node::WAITING) {
                ctl_out.close_ws();
                continue;
            }
            if line.starts_with("Debugger listening on") || line.starts_with("For help, see: https://nodejs.org") || line.trim() == "Debugger attached." {
                continue;
            }
            out.dap.output(cat, line);
        }
    });
    let (etx, erx) = mpsc::channel();
    let weak = Arc::downgrade(&inner);
    std::thread::spawn(move || read_cdp(rx, weak, etx));
    let ev = inner.clone();
    let ctl2 = ctl.clone();
    std::thread::spawn(move || {
        while let Ok(Some((method, params))) = erx.recv() {
            ev.event(&method, &params);
        }
        // The inspected process (Jest, or Vitest's worker) is done: the runner prints its
        // summary and exits.
        let code = ctl2.wait_process(Duration::from_secs(30));
        if code.is_none() {
            ctl2.stop();
        }
        let _ = printer.join();
        ev.dap.event("terminated", json!({}));
        ev.dap.event("exited", json!({"exitCode": code.unwrap_or(1)}));
        ev.dap.close();
        ctl2.stop();
    });
    let c = &inner.cdp;
    for m in ["Runtime.enable", "Debugger.enable"] {
        if let Err(e) = c.call(m, json!({})) {
            ctl.stop();
            return Err((Dap(Mutex::new(None)), e));
        }
    }
    c.send("Debugger.setPauseOnExceptions", json!({"state": pause_on}));
    c.send("Debugger.setAsyncCallStackDepth", json!({"maxDepth": 32}));
    Ok(inner)
}

/// Starts the browser (or a Node.js process) and connects; the session's state.
fn launch(args: &Value, dap: Dap, ctl: &Arc<Ctl>, pause_on: &'static str) -> Result<Arc<Inner>, (Dap, String)> {
    if let Some(l) = node::Launch::from_args(args) {
        let root = PathBuf::from(args.get("webRoot").and_then(Value::as_str).unwrap_or("."));
        return launch_node(l, root, dap, ctl, pause_on);
    }
    let url = args.get("url").and_then(Value::as_str).unwrap_or("").trim().to_string();
    if url.is_empty() {
        return Err((dap, "No URL to open: set it in the configuration".into()));
    }
    let root = PathBuf::from(args.get("webRoot").and_then(Value::as_str).unwrap_or("."));
    let Some(exe) = browser::find(args.get("browser").and_then(Value::as_str)) else {
        return Err((dap, "Neither Chrome nor Edge was found: install one, or set the browser in the configuration".into()));
    };
    let launched = match browser::launch(&exe) {
        Ok(l) => l,
        Err(e) => return Err((dap, e)),
    };
    let port = launched.port;
    *ctl.browser.lock().unwrap_or_else(|e| e.into_inner()) = Some((launched.child, launched.profile));
    let connected = browser::page_target(port).and_then(|u| ws::connect(&u).map_err(|e| e.to_string()));
    let (tx, rx) = match connected {
        Ok(c) => c,
        Err(e) => {
            ctl.stop();
            return Err((dap, e));
        }
    };
    *ctl.ws.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx.clone());
    dap.output("console", format!("{} started for debugging (port {port}): {url}\n", browser::label(&exe)));
    let inner = Arc::new(Inner {
        dap,
        cdp: Cdp { tx, next: AtomicI64::new(1), pending: Mutex::default() },
        st: Mutex::new(St { pause_on, url, ..Default::default() }),
        root,
    });
    let (etx, erx) = mpsc::channel();
    let weak = Arc::downgrade(&inner);
    std::thread::spawn(move || read_cdp(rx, weak, etx));
    let ev = inner.clone();
    let ctl2 = ctl.clone();
    std::thread::spawn(move || {
        while let Ok(Some((method, params))) = erx.recv() {
            ev.event(&method, &params);
        }
        // The browser closed (or the page went away).
        ev.dap.event("terminated", json!({}));
        ev.dap.event("exited", json!({"exitCode": 0}));
        ev.dap.close();
        ctl2.stop();
    });
    let c = &inner.cdp;
    for m in ["Runtime.enable", "Debugger.enable"] {
        if let Err(e) = c.call(m, json!({})) {
            ctl.stop();
            return Err((Dap(Mutex::new(None)), e));
        }
    }
    c.send("Debugger.setInstrumentationBreakpoint", json!({"instrumentation": "beforeScriptExecution"}));
    c.send("Debugger.setPauseOnExceptions", json!({"state": pause_on}));
    c.send("Debugger.setAsyncCallStackDepth", json!({"maxDepth": 32}));
    Ok(inner)
}

/// The adapter thread: DAP requests in, replies and events out.
fn serve(mut reqs: BufReader<PipeReader>, out: PipeWriter, ctl: Arc<Ctl>) {
    let mut dap = Some(Dap(Mutex::new(Some(out))));
    let mut inner: Option<Arc<Inner>> = None;
    let mut pause_on = "uncaught";
    while let Some(msg) = read_msg(&mut reqs) {
        let seq = msg.get("seq").and_then(Value::as_i64).unwrap_or(0);
        let command = msg.get("command").and_then(Value::as_str).unwrap_or("").to_string();
        let args = msg.get("arguments").cloned().unwrap_or(Value::Null);
        let d = inner.as_ref().map(|i| &i.dap).or(dap.as_ref());
        let Some(d) = d else { break };
        let res: Result<Value, String> = match (command.as_str(), &inner) {
            ("initialize", _) => Ok(json!({
                "supportsConfigurationDoneRequest": true,
                "supportsEvaluateForHovers": true,
                "supportsConditionalBreakpoints": true,
                "exceptionBreakpointFilters": [
                    {"filter": "all", "label": "All exceptions"},
                    {"filter": "uncaught", "label": "Uncaught exceptions", "default": true}
                ]
            })),
            ("launch", None) => {
                let Some(dp) = dap.take() else { break };
                match launch(&args, dp, &ctl, pause_on) {
                    Ok(i) => {
                        i.dap.respond(seq, &command, Ok(Value::Null));
                        i.dap.event("initialized", json!({}));
                        inner = Some(i);
                        continue;
                    }
                    Err((dp, e)) => {
                        dp.respond(seq, &command, Err(e));
                        dp.close();
                        break;
                    }
                }
            }
            ("setExceptionBreakpoints", i) => {
                let filters: Vec<&str> = args.get("filters").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
                pause_on = pause_mode(&filters);
                if let Some(i) = i {
                    i.st().pause_on = pause_on;
                    i.cdp.send("Debugger.setPauseOnExceptions", json!({"state": pause_on}));
                }
                Ok(Value::Null)
            }
            ("disconnect", _) => {
                d.respond(seq, &command, Ok(Value::Null));
                d.event("terminated", json!({}));
                d.close();
                break;
            }
            ("threads", _) => Ok(json!({"threads": [{"id": 1, "name": "Page"}]})),
            (_, None) => Err(format!("{command}: the browser is not running")),
            ("setBreakpoints", Some(i)) => Ok(i.set_breakpoints(&args)),
            ("configurationDone", Some(i)) => {
                let (node, url) = {
                    let st = i.st();
                    (st.node, st.url.clone())
                };
                if node {
                    i.cdp.call("Runtime.runIfWaitingForDebugger", json!({})).map(|_| Value::Null)
                } else {
                    i.cdp.call("Page.navigate", json!({"url": url})).map(|_| Value::Null)
                }
            }
            ("continue", Some(i)) => i.cdp.call("Debugger.resume", json!({})).map(|_| json!({"allThreadsContinued": true})),
            ("next" | "stepIn" | "stepOut", Some(i)) => {
                i.st().expect = Some("step");
                let m = match command.as_str() {
                    "next" => "Debugger.stepOver",
                    "stepIn" => "Debugger.stepInto",
                    _ => "Debugger.stepOut",
                };
                i.cdp.call(m, json!({})).map(|_| Value::Null)
            }
            ("pause", Some(i)) => {
                i.st().expect = Some("pause");
                i.cdp.call("Debugger.pause", json!({})).map(|_| Value::Null)
            }
            ("stackTrace", Some(i)) => Ok(i.stack_trace()),
            ("scopes", Some(i)) => Ok(i.scopes(args.get("frameId").and_then(Value::as_u64).unwrap_or(0) as usize)),
            ("variables", Some(i)) => i.variables(args.get("variablesReference").and_then(Value::as_u64).unwrap_or(0) as usize),
            ("evaluate", Some(i)) => i.evaluate(&args),
            ("exceptionInfo", Some(i)) => match i.st().exception.clone() {
                Some((class, desc)) => Ok(json!({
                    "exceptionId": class,
                    "description": desc.lines().next().unwrap_or(""),
                    "breakMode": "always",
                    "details": {"typeName": class, "message": desc.lines().next().unwrap_or(""), "stackTrace": desc}
                })),
                None => Err("no exception".into()),
            },
            _ => Err(format!("{command} is not supported in browser debugging")),
        };
        d.respond(seq, &command, res);
    }
    ctl.stop();
    if let Some(i) = inner {
        i.dap.close();
    }
}

#[cfg(test)]
mod tests;
