use super::*;
use crate::{TestStatus, TestTree};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("litebrisk-jstest-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn test_file_names() {
    for yes in ["src/a.test.ts", "a.spec.js", "x/__tests__/util.tsx", "b.test.mjs", "c.spec.TSX"] {
        assert!(is_test_file(Path::new(yes)), "{yes}");
    }
    for no in ["src/a.ts", "test.ts", "a.test.py", "__tests__/data.json", "spec.js"] {
        assert!(!is_test_file(Path::new(no)), "{no}");
    }
}

#[test]
fn detects_the_runner() {
    let d = tmp("detect");
    let pkg = d.join("pkg");
    let src = pkg.join("src");
    std::fs::create_dir_all(&src).unwrap();
    assert_eq!(detect(&src), None);
    std::fs::write(pkg.join("package.json"), r#"{"devDependencies": {"jest": "^29"}}"#).unwrap();
    assert_eq!(detect(&src), Some((Runner::Jest, pkg.clone())));
    std::fs::write(pkg.join("package.json"), r#"{"scripts": {"test": "vitest run"}}"#).unwrap();
    assert_eq!(detect(&src), Some((Runner::Vitest, pkg.clone())));
    std::fs::write(pkg.join("package.json"), r#"{"jest": {"testEnvironment": "node"}}"#).unwrap();
    assert_eq!(detect(&src).map(|r| r.0), Some(Runner::Jest));
    // Nothing declared here: the workspace root above declares it.
    std::fs::write(pkg.join("package.json"), r#"{"name": "pkg"}"#).unwrap();
    std::fs::write(d.join("package.json"), r#"{"devDependencies": {"vitest": "3.0.0"}}"#).unwrap();
    assert_eq!(detect(&src), Some((Runner::Vitest, d.clone())));
    // Installed but not declared.
    std::fs::create_dir_all(pkg.join("node_modules").join("jest")).unwrap();
    std::fs::write(pkg.join("node_modules").join("jest").join("package.json"), "{}").unwrap();
    assert_eq!(detect(&src), Some((Runner::Jest, pkg.clone())));
    // A config file wins.
    std::fs::write(pkg.join("vitest.config.ts"), "export default {}").unwrap();
    assert_eq!(detect(&src), Some((Runner::Vitest, pkg.clone())));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn blocks_of_a_test_file() {
    let src = r#"import { describe, it, expect, test } from 'vitest'
// test('commented out', () => {})
describe('math', () => {
  it('adds', () => {
    expect(/it's ('a') regex/.test("x")).toBe(false)
  })

  describe.each([[1, 2], [3, 4]])('pair %i', (a, b) => {
    test.each`
      a    | b
      ${1} | ${2}
    `('sums $a and $b', ({ a, b }) => {})
    it.skip("skipped \"one\"", () => {})
  })

  test.concurrent(`template ${'name'}`, async () => {})
})

const s = "describe('in a string', () => {})"
test('top level', () => {})
it(name, () => {})
"#;
    let got: Vec<(usize, Vec<String>, bool)> = blocks(src).into_iter().map(|b| (b.line + 1, b.scope, b.suite)).collect();
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(
        got,
        vec![
            (3, s(&["math"]), true),
            (4, s(&["math", "adds"]), false),
            (8, s(&["math", "pair %i"]), true),
            (9, s(&["math", "pair %i", "sums $a and $b"]), false),
            (13, s(&["math", "pair %i", "skipped \"one\""]), false),
            (16, s(&["math", "template ${'name'}"]), false),
            (20, s(&["top level"]), false),
        ]
    );
    assert_eq!(locate(src, &s(&["math", "adds"])), Some(4));
    // At the caret (0-based lines): inside `adds`, between tests, outside everything.
    assert_eq!(block_at(src, 4).map(|b| b.scope), Some(s(&["math", "adds"])));
    assert_eq!(block_at(src, 6).map(|b| b.scope), Some(s(&["math"])));
    assert_eq!(block_at(src, 13).map(|b| (b.scope, b.end)), Some((s(&["math", "pair %i"]), 13)));
    assert_eq!(block_at(src, 17), None);
    // A reported `.each` case finds its template.
    assert_eq!(locate(src, &s(&["math", "pair 3", "sums 1 and 2"])), Some(9));
    assert_eq!(locate(src, &s(&["nope"])), None);
}

#[test]
fn name_patterns() {
    assert_eq!(name_regex("a (b) + c.d"), r"a \(b\) \+ c\.d");
    assert_eq!(name_regex("adds %i + %i = %d, 100%%"), r"adds .* \+ .* = .*, 100%");
    assert_eq!(name_regex("sums $a and ${b.c}"), "sums .* and .*");
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(name_pattern(Runner::Jest, &[s(&["math", "adds"])]), "^math adds(?: |$)");
    assert_eq!(name_pattern(Runner::Jest, &[s(&["a"]), s(&["b", "c?"])]), r"^(?:a|b c\?)(?: |$)");
    assert_eq!(name_pattern(Runner::Vitest, &[s(&["math", "adds"])]), "(?:^| )math(?: > | )adds(?: |$)");
}

/// A project with fake runner packages: only their files' presence and versions matter.
fn fake_project(name: &str, runner: Runner, version: &str) -> PathBuf {
    let d = tmp(name);
    let (pkg, script) = match runner {
        Runner::Vitest => ("vitest", "vitest.mjs"),
        Runner::Jest => ("jest", "bin/jest.js"),
    };
    std::fs::write(d.join("package.json"), format!(r#"{{"devDependencies": {{"{pkg}": "{version}"}}}}"#)).unwrap();
    let p = d.join("node_modules").join(pkg);
    std::fs::create_dir_all(p.join("bin")).unwrap();
    std::fs::write(p.join("package.json"), format!(r#"{{"version": "{version}"}}"#)).unwrap();
    std::fs::write(p.join(script), "").unwrap();
    std::fs::create_dir_all(d.join("src")).unwrap();
    std::fs::write(d.join("src").join("math.test.ts"), "").unwrap();
    std::fs::write(d.join("src").join("other.test.ts"), "").unwrap();
    d
}

#[test]
fn vitest_command() {
    let d = fake_project("vitest-cmd", Runner::Vitest, "3.2.0");
    let file = d.join("src").join("math.test.ts");
    let mut c = RunConfig::for_js_tests(&d, &file, &["math".into(), "adds two".into()], Runner::Vitest);
    assert_eq!(c.name, "math › adds two");
    assert_eq!(c.kind, RunKind::Vitest);
    assert_eq!(c.target, "\"src/math.test.ts::math::adds two\"");
    c.parameters = "--bail 1".into();
    let (node, args, cwd) = command(&d, &c, PathBuf::from("node")).unwrap();
    assert_eq!(node, PathBuf::from("node"));
    assert_eq!(cwd, d);
    let script = d.join("node_modules").join("vitest").join("vitest.mjs").display().to_string();
    assert_eq!(args, [&script, "run", "--includeTaskLocation", "src/math.test.ts", "-t", "(?:^| )math(?: > | )adds two(?: |$)", "--bail", "1"]);

    // The reporter goes before the configuration's own parameters.
    let mut cmd = Command { program: node, args, cwd, env: Default::default() };
    let events = attach(&mut cmd, Runner::Vitest).unwrap();
    assert_eq!(cmd.args[6], "--reporter=default");
    assert!(cmd.args[7].starts_with("--reporter=") && cmd.args[7].ends_with("litebrisk-jstest/litebrisk_vitest.mjs"), "{}", cmd.args[7]);
    assert_eq!(cmd.args[8..], ["--bail", "1"]);
    assert_eq!(cmd.env["LITEBRISK_IDE_TEST_EVENTS"], events.display().to_string());
    let _ = std::fs::remove_file(events);

    // Older Vitest has no --includeTaskLocation; a whole file next to a block drops -t.
    let d2 = fake_project("vitest-cmd-old", Runner::Vitest, "1.6.0");
    let c = RunConfig { kind: RunKind::Vitest, target: "src/math.test.ts \"src/other.test.ts::x y\"".into(), ..Default::default() };
    let (_, args, _) = command(&d2, &c, PathBuf::from("node")).unwrap();
    assert_eq!(args[1..], ["run", "src/math.test.ts", "src/other.test.ts"]);
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&d2);
}

#[test]
fn jest_command() {
    let d = fake_project("jest-cmd", Runner::Jest, "29.7.0");
    let file = d.join("src").join("math.test.ts");
    // Rerun Failed: absolute targets with their blocks.
    let failed = [format!("{}::sum::adds", file.display()), format!("{}::sum::breaks", file.display())];
    let c = RunConfig { kind: RunKind::Jest, target: failed.iter().map(|f| format!("\"{f}\"")).collect::<Vec<_>>().join(" "), ..Default::default() };
    let (_, args, cwd) = command(&d, &c, PathBuf::from("node")).unwrap();
    assert_eq!(cwd, d);
    assert_eq!(args[1..], ["--testLocationInResults", "--runTestsByPath", &file.display().to_string(), "-t", "^(?:sum adds|sum breaks)(?: |$)"]);
    // A folder: a path pattern.
    let c = RunConfig::for_js_tests(&d, &d.join("src"), &[], Runner::Jest);
    assert_eq!(c.name, "Jest in src");
    let (_, args, _) = command(&d, &c, PathBuf::from("node")).unwrap();
    assert_eq!(args[1..], ["--testLocationInResults", &name_regex(&d.join("src").display().to_string().replace('\\', "/"))]);
    // Not installed.
    std::fs::remove_dir_all(d.join("node_modules")).unwrap();
    assert!(command(&d, &c, PathBuf::from("node")).unwrap_err().contains("jest is not installed"));
    let _ = std::fs::remove_dir_all(&d);
}

/// The events as the reporters write them, read into the Run window's tree.
#[test]
fn reporter_events_build_the_tree() {
    let events = r#"{"event":"session","rootdir":"/p"}
{"event":"collected","tests":[{"id":"src/math.test.ts::math::adds","file":"/p/src/math.test.ts","line":4},{"id":"src/math.test.ts::math::fails","file":"/p/src/math.test.ts","line":7}]}
{"event":"start","id":"src/math.test.ts::math::adds"}
{"event":"finish","id":"src/math.test.ts::math::adds","outcome":"passed","duration":0.012,"message":"","output":"----- stdout -----\nhello\n"}
{"event":"start","id":"src/math.test.ts::math::fails"}
{"event":"finish","id":"src/math.test.ts::math::fails","outcome":"failed","duration":0.003,"message":"AssertionError: expected 3 to be 4","output":""}
{"event":"collecterror","id":"src/broken.test.ts","message":"SyntaxError: Unexpected token"}
{"event":"done","exitstatus":1}
"#;
    let t = TestTree::from_events(events);
    let node = |id: &str| t.nodes.iter().find(|n| n.id == id).unwrap_or_else(|| panic!("no {id}"));
    assert_eq!(node("src/math.test.ts").name, "math.test");
    assert_eq!(node("src/math.test.ts::math").status, TestStatus::Failed);
    let adds = node("src/math.test.ts::math::adds");
    assert_eq!((adds.status, adds.line, adds.duration), (TestStatus::Passed, Some(4), 0.012));
    assert!(adds.output.contains("hello"));
    assert_eq!(node("src/math.test.ts::math::fails").message, "AssertionError: expected 3 to be 4");
    assert_eq!(node("src/broken.test.ts").status, TestStatus::Error);
    assert_eq!(t.done, Some(1));
    let failed = t.failed_targets();
    assert_eq!(failed.len(), 2);
    assert!(failed[0].replace('\\', "/").ends_with("/p/src/math.test.ts::math::fails"), "{failed:?}");
}

/// Run a reporter under node with fake runner objects; None without node on PATH.
fn drive(name: &str, ext: &str, script: &str) -> Option<TestTree> {
    let node = crate::node::on_path("node")?;
    let d = tmp(name);
    let reporters = reporter_dir().unwrap();
    let root = d.display().to_string().replace('\\', "/");
    let url = |f: &str| format!("file:///{}", reporters.join(f).display().to_string().replace('\\', "/").trim_start_matches('/'));
    let script = script
        .replace("ROOT", &root)
        .replace("VITEST_URL", &url("litebrisk_vitest.mjs"))
        .replace("JEST_PATH", &reporters.join("litebrisk_jest.cjs").display().to_string().replace('\\', "/"));
    let driver = d.join(format!("driver.{ext}"));
    std::fs::write(&driver, script).unwrap();
    let events = d.join("events.jsonl");
    let out = std::process::Command::new(node).arg(&driver).env("LITEBRISK_IDE_TEST_EVENTS", &events).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = std::fs::read_to_string(&events).unwrap();
    let _ = std::fs::remove_dir_all(&d);
    Some(TestTree::from_events(&text))
}

fn find<'a>(t: &'a TestTree, id: &str) -> &'a crate::pytest::TestNode {
    t.nodes.iter().find(|n| n.id == id).unwrap_or_else(|| panic!("no {id} in {:?}", t.nodes.iter().map(|n| &n.id).collect::<Vec<_>>()))
}

#[test]
fn vitest_reporter_output() {
    let script = r#"import Reporter from 'VITEST_URL'
const r = new Reporter()
r.onInit({ config: { root: 'ROOT' } })
r.onTestRunStart([])
const tests = []
const mod = { type: 'module', moduleId: 'ROOT/src/math.test.ts', children: { *allTests() { yield* tests } }, errors: () => [] }
const suite = { type: 'suite', name: 'math', parent: mod }
const t = (id, name, parent, line, result, ms) => ({ id, name, parent, module: mod, location: { line, column: 3 }, result: () => result, diagnostic: () => ({ duration: ms }) })
tests.push(t('a', 'adds', suite, 4, { state: 'passed', errors: [] }, 12))
tests.push(t('b', 'fails', suite, 7, { state: 'failed', errors: [{ name: 'AssertionError', message: '\x1b[31mexpected 3 to be 4\x1b[39m', diff: '- 4\n+ 3', stacks: [{ method: '', file: 'ROOT/src/math.test.ts', line: 8, column: 14 }] }] }, 3))
tests.push(t('c', 'later', mod, 11, { state: 'skipped', errors: [] }, 0))
r.onTestModuleCollected(mod)
r.onTestCaseReady(tests[0])
r.onUserConsoleLog({ taskId: 'a', type: 'stdout', content: 'hello\n' })
for (const x of tests) r.onTestCaseResult(x)
r.onTestRunEnd([mod], [], 'failed')
"#;
    let Some(t) = drive("vitest-rep", "mjs", script) else { return };
    let adds = find(&t, "src/math.test.ts::math::adds");
    assert_eq!((adds.status, adds.line, adds.duration), (TestStatus::Passed, Some(4), 0.012));
    assert_eq!(adds.output, "----- stdout -----\nhello\n");
    let fails = find(&t, "src/math.test.ts::math::fails");
    assert_eq!(fails.status, TestStatus::Failed);
    assert!(fails.message.starts_with("AssertionError: expected 3 to be 4\n\n- 4\n+ 3\n"), "{}", fails.message);
    assert!(fails.message.contains("/src/math.test.ts:8:14)"), "{}", fails.message);
    assert_eq!(find(&t, "src/math.test.ts::later").status, TestStatus::Skipped);
    assert_eq!(t.done, Some(1));
    assert_eq!(t.counts().total, 3);
}

#[test]
fn vitest_legacy_reporter_output() {
    let script = r#"import Reporter from 'VITEST_URL'
const r = new Reporter()
const idMap = new Map()
r.onInit({ config: { root: 'ROOT' }, state: { idMap } })
const file = { type: 'suite', name: 'src/a.test.ts', filepath: 'ROOT/src/a.test.ts', tasks: [] }
const outer = { type: 'suite', name: 'outer', file, suite: file, tasks: [] }
const works = { type: 'test', id: 'w', name: 'works', file, suite: outer, location: { line: 3 } }
const todo = { type: 'test', id: 't', name: 'todo', file, suite: file, mode: 'todo' }
outer.tasks.push(works)
file.tasks.push(outer, todo)
idMap.set('w', works)
r.onCollected([file])
r.onTaskUpdate([['w', { state: 'run' }]])
works.result = { state: 'pass', duration: 5 }
r.onTaskUpdate([['w', works.result]])
r.onFinished([file], [])
"#;
    let Some(t) = drive("vitest-legacy", "mjs", script) else { return };
    let works = find(&t, "src/a.test.ts::outer::works");
    assert_eq!((works.status, works.line, works.duration), (TestStatus::Passed, Some(3), 0.005));
    assert_eq!(find(&t, "src/a.test.ts::todo").status, TestStatus::Skipped);
    assert_eq!(t.done, Some(0));
}

#[test]
fn jest_reporter_output() {
    let script = r#"const Reporter = require('JEST_PATH')
const path = require('node:path')
const root = path.resolve('ROOT')
const r = new Reporter({ rootDir: root })
r.onRunStart()
const test = { path: path.join(root, 'src', 'sum.test.js') }
const adds = { ancestorTitles: ['sum'], title: 'adds', status: 'passed', duration: 7, failureMessages: [], location: { line: 2, column: 3 } }
const breaks = { ancestorTitles: ['sum'], title: 'breaks', status: 'failed', duration: 1, failureMessages: ['\x1b[31mError: expect(received).toBe(expected)\x1b[39m\n    at Object.<anonymous> (src/sum.test.js:5:10)'], location: { line: 5, column: 3 } }
r.onTestCaseStart(test, { ancestorTitles: ['sum'], title: 'adds', fullName: 'sum adds' })
r.onTestCaseResult(test, adds)
r.onTestCaseResult(test, breaks)
r.onTestResult(test, { testResults: [adds, breaks, { ancestorTitles: [], title: 'pending one', status: 'pending', duration: null, failureMessages: [] }] })
r.onTestResult({ path: path.join(root, 'src', 'broken.test.js') }, { testResults: [], failureMessage: 'SyntaxError: Unexpected token', testExecError: { message: 'x' } })
r.onRunComplete(new Set(), { numFailedTests: 1, numRuntimeErrorTestSuites: 1 })
"#;
    let Some(t) = drive("jest-rep", "cjs", script) else { return };
    let adds = find(&t, "src/sum.test.js::sum::adds");
    assert_eq!((adds.status, adds.line, adds.duration), (TestStatus::Passed, Some(2), 0.007));
    let breaks = find(&t, "src/sum.test.js::sum::breaks");
    assert_eq!((breaks.status, breaks.line), (TestStatus::Failed, Some(5)));
    assert!(breaks.message.starts_with("Error: expect(received).toBe(expected)\n"), "{}", breaks.message);
    assert_eq!(find(&t, "src/sum.test.js::pending one").status, TestStatus::Skipped);
    assert_eq!(find(&t, "src/broken.test.js").status, TestStatus::Error);
    assert_eq!(t.done, Some(1));
    assert_eq!(t.counts().total, 4);
}

/// Tests `-t` leaves out are reported as skipped by the runners: the tree leaves them out.
#[test]
fn filtered_tests_are_left_out() {
    let script = r#"const Reporter = require('JEST_PATH')
const path = require('node:path')
const root = path.resolve('ROOT')
const r = new Reporter({ rootDir: root, testNamePattern: '^sum breaks(?: |$)' })
r.onRunStart()
const test = { path: path.join(root, 'sum.test.js') }
r.onTestResult(test, { testResults: [
  { ancestorTitles: ['sum'], title: 'adds', status: 'pending', duration: 0, failureMessages: [] },
  { ancestorTitles: ['sum'], title: 'breaks', status: 'failed', duration: 2, failureMessages: ['boom'] },
] })
r.onRunComplete(new Set(), { numFailedTests: 1 })
"#;
    let Some(t) = drive("jest-filter", "cjs", script) else { return };
    assert_eq!(t.counts().total, 1);
    assert_eq!(find(&t, "sum.test.js::sum::breaks").status, TestStatus::Failed);
}
