use super::*;
use futures::executor::block_on;
use futures::StreamExt;
use std::sync::mpsc as std_mpsc;
use std::time::Duration;

fn python() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("LITEBRISK_IDE_TEST_PYTHON") {
        return Some(PathBuf::from(p));
    }
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)?;
    ["Python314", "Python313", "Python312"].iter().map(|v| local.join("Programs").join("Python").join(v).join("python.exe")).find(|p| p.is_file())
}

#[test]
fn breakpoints_json_is_one_based() {
    let v = set_breakpoints_args(
        Path::new("a.py"),
        &[
            SourceBreakpoint { line: 2, condition: Some("x > 1".into()), ..Default::default() },
            SourceBreakpoint { line: 5, log_message: Some("x = {x}".into()), hit_condition: Some(" >= 2".into()), ..Default::default() },
        ],
    );
    assert_eq!(v["breakpoints"][0]["line"], 3);
    assert_eq!(v["breakpoints"][0]["condition"], "x > 1");
    assert!(v["breakpoints"][1].get("condition").is_none());
    assert_eq!(v["breakpoints"][1]["logMessage"], "x = {x}");
    assert_eq!(v["breakpoints"][1]["hitCondition"], ">= 2");
    let back = parse_breakpoints(&json!({"breakpoints": [{"verified": true, "line": 3}, {"verified": false}]}));
    assert_eq!(back, vec![Some(2), None]);
}

#[test]
fn paths_map_both_ways() {
    let m = PathMap { local: PathBuf::from(r"C:\work\app"), remote: "/home/dev/litebrisk-projects/app".into() };
    let mut v = json!({"source": {"path": r"c:\WORK\app\pkg\a.py"}, "other": {"path": r"C:\work\application\x.py"}});
    m.rewrite(&mut v, true);
    assert_eq!(v["source"]["path"], "/home/dev/litebrisk-projects/app/pkg/a.py");
    assert_eq!(v["other"]["path"], r"C:\work\application\x.py");
    let mut back =
        json!({"stackFrames": [{"source": {"path": "/home/dev/litebrisk-projects/app/pkg/a.py"}}, {"source": {"path": "/usr/lib/python3.12/runpy.py"}}]});
    m.rewrite(&mut back, false);
    assert_eq!(back["stackFrames"][0]["source"]["path"], PathBuf::from(r"C:\work\app").join("pkg").join("a.py").to_string_lossy().as_ref());
    assert_eq!(back["stackFrames"][1]["source"]["path"], "/usr/lib/python3.12/runpy.py");
    assert_eq!(m.to_local("/home/dev/litebrisk-projects/application/x.py"), None);
}

#[test]
fn bootstrap_path_is_a_python_literal() {
    // `{:?}` would write the zero-width space as `\u{200b}`, which Python rejects.
    let boot = bootstrap(Path::new("C:\\Users\\a\"b\\lib\u{200b}"));
    assert!(boot.contains("sys.path.insert(0, \"C:\\\\Users\\\\a\\\"b\\\\lib\u{200b}\");"), "{boot}");
}

#[test]
fn bad_json_is_skipped() {
    let data = b"Content-Length: 5\r\n\r\n{oops\r\nContent-Length: 2\r\n\r\n{}";
    let mut r = std::io::Cursor::new(&data[..]);
    assert_eq!(read_msg(&mut r), Some(Value::Null));
    assert_eq!(read_msg(&mut r), Some(json!({})));
    assert_eq!(read_msg(&mut r), None);
}

#[test]
fn huge_length_ends_the_stream() {
    let data = format!("Content-Length: {}\r\n\r\n{{}}", usize::MAX);
    assert_eq!(read_msg(&mut std::io::Cursor::new(data.as_bytes())), None);
}

/// The whole flow against a real debugpy (skipped when there is none).
#[test]
fn debug_a_script() {
    let Some(py) = python() else {
        platform::skip_test("python", "debugpy tests");
        return;
    };
    let Ok(cmd) = adapter_command(&py) else {
        platform::skip_test("debugpy", "debug_a_script");
        return;
    };
    let dir = std::env::temp_dir().join(format!("litebrisk-dap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("prog.py");
    std::fs::write(&script, "def double(n):\n    return n * 2\n\nx = 21\ny = double(x)\nprint('result', y)\n").unwrap();

    let (client, mut events) = Client::start(&cmd.program, &cmd.args, &dir, &[]).expect("adapter");
    let (etx, erx) = std_mpsc::channel();
    std::thread::spawn(move || {
        while let Some(e) = block_on(events.next()) {
            if etx.send(e).is_err() {
                break;
            }
        }
    });
    let wait_for = |name: &str| -> Value {
        loop {
            match erx.recv_timeout(Duration::from_secs(90)).unwrap_or_else(|_| panic!("timed out waiting for {name}")) {
                Event::Dap { event, body } if event == name => return body,
                Event::AdapterExited => panic!("adapter exited waiting for {name}"),
                _ => {}
            }
        }
    };
    block_on(client.request("initialize", initialize_args())).unwrap().unwrap();
    let launch = client.request(
        "launch",
        launch_args(&Launch { python: py.clone(), target: script.to_string_lossy().into(), cwd: dir.clone(), just_my_code: true, ..Default::default() }),
    );
    wait_for("initialized");
    let bp = block_on(client.request("setBreakpoints", set_breakpoints_args(&script, &[SourceBreakpoint { line: 4, ..Default::default() }]))).unwrap().unwrap();
    assert_eq!(parse_breakpoints(&bp), vec![Some(4)]);
    block_on(client.request("setExceptionBreakpoints", json!({"filters": []}))).unwrap().unwrap();
    block_on(client.request("configurationDone", json!({}))).unwrap().unwrap();
    block_on(launch).unwrap().unwrap();

    let stopped = wait_for("stopped");
    let thread = stopped["threadId"].as_i64().unwrap();
    let frames = parse_frames(&block_on(client.request("stackTrace", json!({"threadId": thread}))).unwrap().unwrap());
    assert_eq!(frames[0].line, 4, "{frames:?}");
    let scopes = parse_scopes(&block_on(client.request("scopes", json!({"frameId": frames[0].id}))).unwrap().unwrap());
    let vars = parse_variables(&block_on(client.request("variables", json!({"variablesReference": scopes[0].reference}))).unwrap().unwrap());
    let x = vars.iter().find(|v| v.name == "x").expect("x");
    assert_eq!((x.value.as_str(), x.type_name.as_str()), ("21", "int"));
    let (r, _) =
        parse_evaluate(&block_on(client.request("evaluate", json!({"expression": "x * 2", "frameId": frames[0].id, "context": "repl"}))).unwrap().unwrap());
    assert_eq!(r, "42");

    // Step into double(), then out, then run to the end.
    block_on(client.request("stepIn", json!({"threadId": thread}))).unwrap().unwrap();
    wait_for("stopped");
    let frames = parse_frames(&block_on(client.request("stackTrace", json!({"threadId": thread}))).unwrap().unwrap());
    assert_eq!((frames[0].name.as_str(), frames[0].line), ("double", 1), "{frames:?}");
    block_on(client.request("continue", json!({"threadId": thread}))).unwrap().unwrap();
    let mut out = String::new();
    loop {
        match erx.recv_timeout(Duration::from_secs(90)).expect("event timeout") {
            Event::Dap { event, body } if event == "output" => out.push_str(body["output"].as_str().unwrap_or("")),
            Event::Dap { event, .. } if event == "terminated" => break,
            Event::AdapterExited => break,
            _ => {}
        }
    }
    assert!(out.contains("result 42"), "{out:?}");
    let _ = block_on(client.request("disconnect", json!({})));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn python_processes_filter() {
    let ps = "12\tC:\\Py\\python.exe app.py --x\n13\t\"C:\\Program Files\\Py\\pythonw.exe\" gui.pyw\n14\tpython -m debugpy.adapter\n15\tnode server.js\n16\t/usr/bin/python3 worker.py\nbad line\n17\tpython own.py\n";
    let p = python_processes(ps, 17);
    assert_eq!(p.iter().map(|x| x.0).collect::<Vec<_>>(), [12, 13, 16]);
    assert_eq!(p[0].1, "C:\\Py\\python.exe app.py --x");
    assert_eq!(attach_args(42, true)["processId"], 42);
}

/// A logpoint prints and goes on; a hit count stops on that hit only (real debugpy).
#[test]
fn logpoint_and_hit_count() {
    let Some(py) = python() else {
        platform::skip_test("python", "debugpy tests");
        return;
    };
    let Ok(cmd) = adapter_command(&py) else {
        platform::skip_test("debugpy", "logpoint_and_hit_count");
        return;
    };
    let dir = std::env::temp_dir().join(format!("litebrisk-dap-log-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("loop.py");
    std::fs::write(&script, "total = 0\nfor i in range(5):\n    total += i\n    marker = i\nimport sys\nsys.stdout.write('done %d\\n' % total)\n").unwrap();
    let (client, mut events) = Client::start(&cmd.program, &cmd.args, &dir, &[]).expect("adapter");
    let (etx, erx) = std_mpsc::channel();
    std::thread::spawn(move || {
        while let Some(e) = block_on(events.next()) {
            if etx.send(e).is_err() {
                break;
            }
        }
    });
    let mut out = String::new();
    let mut wait_for = |name: &str| -> Value {
        loop {
            match erx.recv_timeout(Duration::from_secs(90)).unwrap_or_else(|_| panic!("timed out waiting for {name}")) {
                Event::Dap { event, body } if event == "output" => out.push_str(body["output"].as_str().unwrap_or("")),
                Event::Dap { event, body } if event == name => return body,
                Event::AdapterExited => panic!("adapter exited waiting for {name}"),
                _ => {}
            }
        }
    };
    block_on(client.request("initialize", initialize_args())).unwrap().unwrap();
    let launch = client.request(
        "launch",
        launch_args(&Launch { python: py.clone(), target: script.to_string_lossy().into(), cwd: dir.clone(), just_my_code: true, ..Default::default() }),
    );
    wait_for("initialized");
    let bps = [
        SourceBreakpoint { line: 2, log_message: Some("i is {i}".into()), ..Default::default() },
        SourceBreakpoint { line: 3, hit_condition: Some("3".into()), ..Default::default() },
    ];
    block_on(client.request("setBreakpoints", set_breakpoints_args(&script, &bps))).unwrap().unwrap();
    block_on(client.request("setExceptionBreakpoints", json!({"filters": []}))).unwrap().unwrap();
    block_on(client.request("configurationDone", json!({}))).unwrap().unwrap();
    block_on(launch).unwrap().unwrap();

    // The only stop: the third time on `marker = i`.
    let stopped = wait_for("stopped");
    let thread = stopped["threadId"].as_i64().unwrap();
    let frames = parse_frames(&block_on(client.request("stackTrace", json!({"threadId": thread}))).unwrap().unwrap());
    assert_eq!(frames[0].line, 3, "{frames:?}");
    let (i, _) =
        parse_evaluate(&block_on(client.request("evaluate", json!({"expression": "i", "frameId": frames[0].id, "context": "repl"}))).unwrap().unwrap());
    assert_eq!(i, "2");
    block_on(client.request("continue", json!({"threadId": thread}))).unwrap().unwrap();
    wait_for("terminated");
    // The last output can come after `terminated`. Logpoint lines come from debugpy's own
    // thread and can land between the program's writes, so it writes its line at once.
    while !(out.contains("done 10") && out.contains("i is 4")) {
        match erx.recv_timeout(Duration::from_secs(5)) {
            Ok(Event::Dap { event, body }) if event == "output" => out.push_str(body["output"].as_str().unwrap_or("")),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    for k in 0..5 {
        assert!(out.contains(&format!("i is {k}")), "{out:?}");
    }
    assert!(out.contains("done 10"), "{out:?}");
    let _ = block_on(client.request("disconnect", json!({})));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Against a real host: `LITEBRISK_IDE_SSH_TEST_HOST=dev-server cargo test -p dap remote -- --ignored`.
/// The bundled debugpy goes to the host, its adapter runs there over ssh's stdio, a breakpoint
/// set on the local path stops on the host and the frame comes back as the local file.
#[test]
#[ignore]
fn remote_debug_over_ssh() {
    use run::ssh;
    let Ok(host) = std::env::var("LITEBRISK_IDE_SSH_TEST_HOST") else { return };
    let lib = bundled_debugpy().expect("bundled debugpy");
    let info = ssh::probe(&host).unwrap();
    let (python, version) = info.pythons.first().cloned().expect("a Python on the host");
    let root = std::env::temp_dir().join(format!("litebrisk-dap-remote-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let script = root.join("prog.py");
    std::fs::write(&script, "x = 20\ny = x + 1\nprint('y is', y)\n").unwrap();
    let remote = ssh::SshInterpreter { host: host.clone(), python, version, remote_root: ssh::default_remote_root(&info.home, &root) };
    ssh::sync(&host, &root, &remote.remote_root).unwrap();
    let helper = ssh::ensure_helper(&host, &lib, "debugpy-test").unwrap();
    let (program, args) = ssh::debug_adapter(&remote, &helper);
    let map = PathMap { local: root.clone(), remote: remote.remote_root.clone() };
    let (client, mut events) = Client::start_mapped(&program, &args, &root, &[], Some(map.clone())).expect("ssh");
    let (etx, erx) = std_mpsc::channel();
    std::thread::spawn(move || {
        while let Some(e) = block_on(events.next()) {
            if etx.send(e).is_err() {
                break;
            }
        }
    });
    let mut out = String::new();
    let mut wait_for = |name: &str| -> Value {
        loop {
            match erx.recv_timeout(Duration::from_secs(90)).unwrap_or_else(|_| panic!("timed out waiting for {name}")) {
                Event::Dap { event, body } if event == "output" => out.push_str(body["output"].as_str().unwrap_or("")),
                Event::Dap { event, body } if event == name => return body,
                Event::AdapterExited => panic!("adapter exited waiting for {name}"),
                _ => {}
            }
        }
    };
    block_on(client.request("initialize", initialize_args())).unwrap().unwrap();
    let l = Launch {
        python: PathBuf::from(&remote.python),
        target: map.to_remote(&script.to_string_lossy()).unwrap(),
        cwd: PathBuf::from(&remote.remote_root),
        just_my_code: true,
        ..Default::default()
    };
    let launch = client.request("launch", launch_args(&l));
    wait_for("initialized");
    let bp = block_on(client.request("setBreakpoints", set_breakpoints_args(&script, &[SourceBreakpoint { line: 1, ..Default::default() }]))).unwrap().unwrap();
    assert_eq!(parse_breakpoints(&bp), vec![Some(1)]);
    block_on(client.request("setExceptionBreakpoints", json!({"filters": []}))).unwrap().unwrap();
    block_on(client.request("configurationDone", json!({}))).unwrap().unwrap();
    block_on(launch).unwrap().unwrap();
    let stopped = wait_for("stopped");
    let thread = stopped["threadId"].as_i64().unwrap();
    let frames = parse_frames(&block_on(client.request("stackTrace", json!({"threadId": thread}))).unwrap().unwrap());
    assert_eq!((frames[0].path.as_deref(), frames[0].line), (Some(script.as_path()), 1), "{frames:?}");
    let (x, _) =
        parse_evaluate(&block_on(client.request("evaluate", json!({"expression": "x", "frameId": frames[0].id, "context": "repl"}))).unwrap().unwrap());
    assert_eq!(x, "20");
    block_on(client.request("continue", json!({"threadId": thread}))).unwrap().unwrap();
    wait_for("terminated");
    while !out.contains("y is 21") {
        match erx.recv_timeout(Duration::from_secs(5)) {
            Ok(Event::Dap { event, body }) if event == "output" => out.push_str(body["output"].as_str().unwrap_or("")),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(out.contains("y is 21"), "{out:?}");
    let _ = block_on(client.request("disconnect", json!({})));
    ssh::run_script(&host, &format!("rm -rf {} {}", ssh::quote(&remote.remote_root), ssh::quote(&helper)), None).unwrap();
    let _ = std::fs::remove_dir_all(&root);
}
