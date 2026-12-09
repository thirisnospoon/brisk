//! Vitest and Jest, as PyCharm's configurations of the same names: the runner the project
//! already has (nothing is downloaded), the `test` / `it` / `describe` blocks of a test file
//! for the gutter, the command line, and a reporter that writes the pytest plugin's events so
//! the Run window's test tree, Rerun Failed and the Test History work as they do for pytest.

use crate::config::{RunConfig, RunKind};
use crate::{resolve, split_args, Command};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const VITEST_REPORTER: &str = include_str!("litebrisk_vitest.mjs");
const JEST_REPORTER: &str = include_str!("litebrisk_jest.cjs");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Runner {
    Vitest,
    Jest,
}

impl Runner {
    pub fn of(kind: RunKind) -> Option<Runner> {
        match kind {
            RunKind::Vitest => Some(Runner::Vitest),
            RunKind::Jest => Some(Runner::Jest),
            _ => None,
        }
    }

    pub fn kind(self) -> RunKind {
        match self {
            Runner::Vitest => RunKind::Vitest,
            Runner::Jest => RunKind::Jest,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Runner::Vitest => "Vitest",
            Runner::Jest => "Jest",
        }
    }

    fn package(self) -> &'static str {
        match self {
            Runner::Vitest => "vitest",
            Runner::Jest => "jest",
        }
    }
}

const JS_EXTS: [&str; 8] = ["js", "jsx", "ts", "tsx", "mjs", "cjs", "mts", "cts"];

/// The default test file names of both runners: `*.test.ts`, `*.spec.js`, or any JS / TS
/// file in a `__tests__` folder.
pub fn is_test_file(p: &Path) -> bool {
    let Some(name) = p.file_name().and_then(|n| n.to_str()) else { return false };
    let Some((stem, ext)) = name.rsplit_once('.') else { return false };
    if !JS_EXTS.contains(&ext.to_ascii_lowercase().as_str()) {
        return false;
    }
    stem.ends_with(".test") || stem.ends_with(".spec") || p.parent().and_then(|d| d.file_name()).is_some_and(|d| d == "__tests__")
}

/// The runner a folder's package declares: a config file, a dependency, the `jest` key or a
/// script that calls it; else one installed in its `node_modules`. Vitest wins when both are.
fn declared(dir: &Path) -> Option<Runner> {
    let has = |names: &[&str]| names.iter().any(|n| dir.join(n).is_file());
    if has(&["vitest.config.ts", "vitest.config.mts", "vitest.config.js", "vitest.config.mjs", "vitest.config.cts", "vitest.config.cjs", "vitest.workspace.ts"])
    {
        return Some(Runner::Vitest);
    }
    let pj = std::fs::read_to_string(dir.join("package.json")).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok());
    if let Some(pj) = &pj {
        let dep = |name: &str| ["dependencies", "devDependencies"].iter().any(|k| pj.get(k).and_then(|d| d.get(name)).is_some());
        let script = |name: &str| {
            pj.get("scripts")
                .and_then(|s| s.as_object())
                .is_some_and(|s| s.values().filter_map(|v| v.as_str()).any(|v| v.split_whitespace().any(|w| w == name)))
        };
        if dep("vitest") || script("vitest") {
            return Some(Runner::Vitest);
        }
        if dep("jest") || pj.get("jest").is_some() || script("jest") {
            return Some(Runner::Jest);
        }
    }
    if has(&["jest.config.js", "jest.config.ts", "jest.config.mjs", "jest.config.cjs", "jest.config.json"]) {
        return Some(Runner::Jest);
    }
    if pj.is_some() {
        for r in [Runner::Vitest, Runner::Jest] {
            if dir.join("node_modules").join(r.package()).join("package.json").is_file() {
                return Some(r);
            }
        }
    }
    None
}

/// The runner of the package `dir` is in, and that package's folder (the nearest one up
/// that declares a runner: a workspace keeps it at the top).
pub fn detect(dir: &Path) -> Option<(Runner, PathBuf)> {
    dir.ancestors().find_map(|d| declared(d).map(|r| (r, d.to_path_buf())))
}

/// [`detect`] for the editor's gutter, remembered for a few seconds per folder.
pub fn detect_cached(dir: &Path) -> Option<(Runner, PathBuf)> {
    type Cache = HashMap<PathBuf, (Instant, Option<(Runner, PathBuf)>)>;
    static CACHE: Mutex<Option<Cache>> = Mutex::new(None);
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let cache = guard.get_or_insert_with(HashMap::new);
    if let Some((at, r)) = cache.get(dir) {
        if at.elapsed() < Duration::from_secs(10) {
            return r.clone();
        }
    }
    let r = detect(dir);
    cache.insert(dir.to_path_buf(), (Instant::now(), r.clone()));
    r
}

/// The runner's own script in `node_modules` from `dir` up: run with node, so the
/// configuration's node and its options apply (and `--inspect` could).
pub fn entry(dir: &Path, r: Runner) -> Option<PathBuf> {
    let rel: &[&[&str]] = match r {
        Runner::Vitest => &[&["vitest", "vitest.mjs"]],
        Runner::Jest => &[&["jest", "bin", "jest.js"], &["jest-cli", "bin", "jest.js"]],
    };
    dir.ancestors().flat_map(|d| rel.iter().map(move |r| r.iter().fold(d.join("node_modules"), |p, s| p.join(s)))).find(|p| p.is_file())
}

/// The major version of the package an [`entry`] belongs to.
fn major(entry: &Path) -> Option<u32> {
    let pkg = entry.ancestors().find(|d| d.join("package.json").is_file())?;
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(pkg.join("package.json")).ok()?).ok()?;
    v["version"].as_str()?.split('.').next()?.parse().ok()
}

// --- Test blocks -------------------------------------------------------------------------------

/// A `describe` / `test` / `it` call with a literal name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// 0-based.
    pub line: usize,
    /// The names of the enclosing suites, then its own.
    pub scope: Vec<String>,
    pub suite: bool,
    /// 0-based line where the call closes.
    pub end: usize,
}

const SUITES: [&str; 2] = ["describe", "suite"];
const TESTS: [&str; 2] = ["test", "it"];
/// Modifiers that take their own arguments before the name: `describe.each([...])('n %s', ...)`.
const WITH_ARGS: [&str; 4] = ["each", "for", "runIf", "skipIf"];

/// The index after the string or template starting at `i` (a quote).
fn skip_string(b: &[u8], i: usize) -> usize {
    let q = b[i];
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            c if c == q => return j + 1,
            b'$' if q == b'`' && b.get(j + 1) == Some(&b'{') => j = skip_balanced(b, j + 1),
            b'\n' if q != b'`' => return j,
            _ => j += 1,
        }
    }
    b.len()
}

/// The index after a comment starting at `i`, if one starts there.
fn skip_comment(b: &[u8], i: usize) -> Option<usize> {
    match (b.get(i), b.get(i + 1)) {
        (Some(b'/'), Some(b'/')) => Some(b[i..].iter().position(|&c| c == b'\n').map_or(b.len(), |p| i + p)),
        (Some(b'/'), Some(b'*')) => Some(b[i + 2..].windows(2).position(|w| w == b"*/").map_or(b.len(), |p| i + 2 + p + 2)),
        _ => None,
    }
}

/// The index after the bracket that closes the one at `i`.
fn skip_balanced(b: &[u8], i: usize) -> usize {
    let mut depth = 0usize;
    let mut j = i;
    while j < b.len() {
        if let Some(k) = skip_comment(b, j) {
            j = k;
            continue;
        }
        match b[j] {
            b'"' | b'\'' | b'`' => {
                j = skip_string(b, j);
                continue;
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return j + 1;
                }
            }
            _ => {}
        }
        j += 1;
    }
    b.len()
}

fn skip_space(b: &[u8], mut i: usize) -> usize {
    loop {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        match skip_comment(b, i) {
            Some(k) => i = k,
            None => return i,
        }
    }
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$'
}

/// A string literal's text (escapes read; a template's text as written).
fn literal(b: &[u8], i: usize) -> Option<(String, usize)> {
    let q = *b.get(i)?;
    if !matches!(q, b'"' | b'\'' | b'`') {
        return None;
    }
    let end = skip_string(b, i);
    if end > b.len() || b.get(end - 1) != Some(&q) || end - 1 <= i {
        return None;
    }
    let raw = String::from_utf8_lossy(&b[i + 1..end - 1]).into_owned();
    if q == b'`' {
        return Some((raw, end));
    }
    let mut s = String::with_capacity(raw.len());
    let mut it = raw.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') => s.push('\n'),
                Some('t') => s.push('\t'),
                Some(c) => s.push(c),
                None => {}
            }
        } else {
            s.push(c);
        }
    }
    Some((s, end))
}

/// The test blocks of a JS / TS test file, in file order.
pub fn blocks(text: &str) -> Vec<Block> {
    let b = text.as_bytes();
    let line_of = |i: usize| b[..i].iter().filter(|&&c| c == b'\n').count();
    let mut out: Vec<Block> = Vec::new();
    // Open blocks: (index in `out`, bracket depth outside their call).
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut depth = 0usize;
    // The last significant byte, to tell `a.test(` and regex literals apart.
    let mut prev = b'\n';
    let mut i = 0;
    while i < b.len() {
        if let Some(k) = skip_comment(b, i) {
            i = k;
            continue;
        }
        let c = b[i];
        match c {
            b'"' | b'\'' | b'`' => {
                i = skip_string(b, i);
                prev = c;
                continue;
            }
            // A regex literal: `/` where a value starts.
            b'/' if b"(,=:[!&|?{};+-*%<>~^\n".contains(&prev) => {
                let mut j = i + 1;
                let mut class = false;
                while j < b.len() && b[j] != b'\n' {
                    match b[j] {
                        b'\\' => j += 1,
                        b'[' => class = true,
                        b']' => class = false,
                        b'/' if !class => break,
                        _ => {}
                    }
                    j += 1;
                }
                i = j + 1;
                prev = b'/';
                continue;
            }
            b'(' | b'[' | b'{' => {
                depth += 1;
                prev = c;
            }
            b')' | b']' | b'}' => {
                depth = depth.saturating_sub(1);
                prev = c;
                while let Some(&(k, _)) = open.last().filter(|(_, d)| depth <= *d) {
                    out[k].end = line_of(i);
                    open.pop();
                }
            }
            c if is_ident(c) && !(i > 0 && is_ident(b[i - 1])) => {
                let start = i;
                while i < b.len() && is_ident(b[i]) {
                    i += 1;
                }
                let word = &text[start..i];
                let suite = SUITES.contains(&word);
                if prev != b'.' && (suite || TESTS.contains(&word)) {
                    if let Some((name, call)) = call_name(b, i) {
                        let suites = open.iter().filter(|(k, _)| out[*k].suite).map(|(k, _)| out[*k].scope.last().cloned().unwrap_or_default());
                        let scope = suites.chain([name]).collect();
                        let line = line_of(start);
                        // Open until the call's own bracket closes.
                        open.push((out.len(), depth));
                        out.push(Block { line, scope, suite, end: line });
                        // Modifier calls (`.each([...])`) are skipped: on from the call's `(`.
                        i = call;
                        prev = b'(';
                        continue;
                    }
                }
                prev = b'a';
                continue;
            }
            c if !c.is_ascii_whitespace() => prev = c,
            b'\n' if !b"(,=:[!&|?{};".contains(&prev) => prev = b';',
            _ => {}
        }
        i += 1;
    }
    out
}

/// After `describe` / `test` at `i`: the literal name of the call and the index of its `(`.
fn call_name(b: &[u8], mut i: usize) -> Option<(String, usize)> {
    loop {
        i = skip_space(b, i);
        match b.get(i)? {
            b'.' => {
                i = skip_space(b, i + 1);
                let s = i;
                while i < b.len() && is_ident(b[i]) {
                    i += 1;
                }
                let m = std::str::from_utf8(&b[s..i]).ok()?;
                if WITH_ARGS.contains(&m) {
                    i = skip_space(b, i);
                    match b.get(i)? {
                        b'(' => i = skip_balanced(b, i),
                        b'`' => i = skip_string(b, i),
                        _ => return None,
                    }
                }
            }
            b'(' => {
                let open = i;
                let (name, _) = literal(b, skip_space(b, i + 1))?;
                return Some((name, open));
            }
            _ => return None,
        }
    }
}

/// The innermost block around the 0-based `line` (Ctrl+Shift+F10 at the caret).
pub fn block_at(text: &str, line: usize) -> Option<Block> {
    blocks(text).into_iter().rfind(|b| b.line <= line && line <= b.end)
}

/// The 1-based line of the block `scope` in a test file's text.
pub fn locate(text: &str, scope: &[String]) -> Option<usize> {
    let bs = blocks(text);
    bs.iter().find(|b| b.scope == scope).or_else(|| bs.iter().find(|b| names_match(&b.scope, scope))).map(|b| b.line + 1)
}

/// A block whose names are `.each` templates (`adds %i + %i`) against a reported scope.
fn names_match(template: &[String], names: &[String]) -> bool {
    template.len() == names.len() && template.iter().zip(names).all(|(t, n)| regex_lite_match(&format!("^{}$", name_regex(t)), n))
}

/// Enough of a regex matcher for [`name_regex`]'s output: literal text, `\x` escapes and `.*`.
fn regex_lite_match(re: &str, s: &str) -> bool {
    let re = re.trim_start_matches('^').trim_end_matches('$');
    // Split into literal pieces at each `.*`.
    let mut pieces = vec![String::new()];
    let mut it = re.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\\' => {
                if let Some(n) = it.next() {
                    pieces.last_mut().unwrap().push(n);
                }
            }
            '.' if it.peek() == Some(&'*') => {
                it.next();
                pieces.push(String::new());
            }
            c => pieces.last_mut().unwrap().push(c),
        }
    }
    if pieces.len() == 1 {
        return pieces[0] == s;
    }
    let (first, last) = (&pieces[0], &pieces[pieces.len() - 1]);
    if !s.starts_with(first.as_str()) || !s[first.len()..].ends_with(last.as_str()) {
        return false;
    }
    let mut rest = &s[first.len()..s.len() - last.len()];
    for p in &pieces[1..pieces.len() - 1] {
        match rest.find(p.as_str()) {
            Some(k) => rest = &rest[k + p.len()..],
            None => return false,
        }
    }
    true
}

/// A test or suite name as a regex: special characters escaped, `.each` placeholders
/// (`%s`, `%d`, `$a`, `${a.b}`) as `.*`.
pub fn name_regex(name: &str) -> String {
    let mut out = String::new();
    let mut it = name.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '%' => match it.peek() {
                Some('%') => {
                    it.next();
                    out.push('%');
                }
                Some('s' | 'd' | 'i' | 'f' | 'j' | 'o' | 'O' | 'p' | 'c' | '#' | '$') => {
                    it.next();
                    out.push_str(".*");
                }
                _ => out.push('%'),
            },
            '$' if it.peek() == Some(&'{') => {
                let mut depth = 0;
                for n in it.by_ref() {
                    match n {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                out.push_str(".*");
            }
            '$' if it.peek().is_some_and(|n| n.is_alphabetic() || *n == '_') => {
                while it.peek().is_some_and(|n| n.is_alphanumeric() || *n == '_' || *n == '.') {
                    it.next();
                }
                out.push_str(".*");
            }
            c if r"\^$.|?*+()[]{}/".contains(c) => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

/// The `-t` pattern of the scopes to run. Jest matches it against the names joined by
/// spaces; Vitest against `file > suite > test` (older versions: spaces). A scope may be a
/// suite, so its name may be followed by more.
pub fn name_pattern(r: Runner, scopes: &[Vec<String>]) -> String {
    let (sep, head) = match r {
        Runner::Jest => (" ", "^"),
        Runner::Vitest => ("(?: > | )", "(?:^| )"),
    };
    let alts: Vec<String> = scopes.iter().map(|s| s.iter().map(|n| name_regex(n)).collect::<Vec<_>>().join(sep)).collect();
    let body = if alts.len() == 1 { alts[0].clone() } else { format!("(?:{})", alts.join("|")) };
    format!("{head}{body}(?: |$)")
}

// --- Configurations and the command --------------------------------------------------------------

fn quote(t: String) -> String {
    if t.contains(' ') {
        format!("\"{t}\"")
    } else {
        t
    }
}

impl RunConfig {
    /// The temporary Vitest / Jest configuration of a folder, a test file or a block in it,
    /// named as PyCharm does: the file name, or the block's names joined by `›`.
    pub fn for_js_tests(root: &Path, path: &Path, scope: &[String], r: Runner) -> Self {
        let rel = crate::relativize(root, path);
        let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| rel.clone());
        let (name, target) = if scope.is_empty() {
            let name = if path.is_dir() { format!("{} in {file_name}", r.name()) } else { file_name };
            (name, rel)
        } else {
            (scope.join(" › "), format!("{rel}::{}", scope.join("::")))
        };
        RunConfig { name, kind: r.kind(), target: quote(target), temporary: true, ..Default::default() }
    }
}

/// The configuration's targets: (file or folder, block names).
pub fn targets(root: &Path, cfg: &RunConfig) -> Vec<(PathBuf, Vec<String>)> {
    split_args(&cfg.target)
        .iter()
        .map(|t| {
            let parts = crate::split_nodeid(t);
            (resolve(root, parts[0]), parts[1..].iter().map(|s| s.to_string()).collect())
        })
        .collect()
}

/// The program, arguments and working directory of a Vitest / Jest configuration: the
/// runner's script from the project's `node_modules` under node (`node` is the
/// configuration's node, or the one on PATH).
pub fn command(root: &Path, cfg: &RunConfig, node: PathBuf) -> Result<(PathBuf, Vec<String>, PathBuf), String> {
    let r = Runner::of(cfg.kind).ok_or_else(|| format!("'{}' is not a Vitest or Jest configuration", cfg.name))?;
    let targets = targets(root, cfg);
    let cwd = if cfg.working_directory.trim().is_empty() {
        let from = targets.first().map(|(p, _)| if p.is_dir() { p.clone() } else { p.parent().map(Path::to_path_buf).unwrap_or_default() });
        from.and_then(|d| detect(&d)).or_else(|| detect(root)).map(|(_, d)| d).unwrap_or_else(|| root.to_path_buf())
    } else {
        resolve(root, &cfg.working_directory)
    };
    let script = entry(&cwd, r).ok_or_else(|| format!("{} is not installed in this project: run `npm install` in the Terminal", r.package()))?;
    let mut args = split_args(&cfg.interpreter_options);
    args.push(script.display().to_string());
    let rel = |p: &Path| p.strip_prefix(&cwd).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| p.display().to_string().replace('\\', "/"));
    let mut files: Vec<&PathBuf> = Vec::new();
    for (p, _) in &targets {
        if *p != cwd && !files.contains(&p) {
            files.push(p);
        }
    }
    let scopes: Vec<Vec<String>> = targets.iter().filter(|(_, s)| !s.is_empty()).map(|(_, s)| s.clone()).collect();
    // A file run in full next to blocks of another: the pattern would filter it too.
    let whole_file = targets.iter().any(|(_, s)| s.is_empty());
    match r {
        Runner::Vitest => {
            args.push("run".into());
            if major(&script).is_some_and(|m| m >= 3) {
                args.push("--includeTaskLocation".into());
            }
            args.extend(files.iter().map(|p| rel(p)));
        }
        Runner::Jest => {
            args.push("--testLocationInResults".into());
            if files.iter().all(|p| p.is_file()) {
                if !files.is_empty() {
                    args.push("--runTestsByPath".into());
                    args.extend(files.iter().map(|p| p.display().to_string()));
                }
            } else {
                // Folders: Jest's path patterns are regexes over the full path.
                args.extend(files.iter().map(|p| name_regex(&p.display().to_string().replace('\\', "/"))));
            }
        }
    }
    if !scopes.is_empty() && !whole_file {
        args.push("-t".into());
        args.push(name_pattern(r, &scopes));
    }
    args.extend(split_args(&cfg.parameters));
    Ok((node, args, cwd))
}

/// The command that debugs a Vitest / Jest configuration through the Node.js inspector on
/// `port`, waiting for the debugger: Jest in one process (`--runInBand`) under
/// `node --inspect-brk`; Vitest with its own `--inspect-brk` (its test worker opens the
/// inspector) and one worker at a time.
pub fn debug_command(root: &Path, cfg: &RunConfig, port: u16) -> Result<Command, String> {
    let r = Runner::of(cfg.kind).ok_or_else(|| format!("'{}' is not a Vitest or Jest configuration", cfg.name))?;
    let mut cmd = crate::node::build(root, cfg)?;
    // The Debug console shows plain text.
    cmd.env.remove("FORCE_COLOR");
    let script = cmd.args.iter().position(|a| a.ends_with("vitest.mjs") || a.ends_with("jest.js")).ok_or("the runner's script is missing")?;
    let inspect = format!("--inspect-brk=127.0.0.1:{port}");
    match r {
        Runner::Jest => {
            cmd.args.insert(script + 1, "--runInBand".into());
            cmd.args.insert(0, inspect);
        }
        Runner::Vitest => {
            let mut extra = vec![inspect, "--no-file-parallelism".to_string()];
            // Each isolated test file gets a new worker, and each would wait for a debugger.
            let targets = targets(root, cfg);
            let files: std::collections::HashSet<&PathBuf> = targets.iter().map(|(p, _)| p).collect();
            if files.len() != 1 || files.iter().any(|p| !p.is_file()) {
                extra.push("--no-isolate".into());
            }
            cmd.args.splice(script + 2..script + 2, extra);
        }
    }
    Ok(cmd)
}

/// The reporters' folder, written once per IDE session.
fn reporter_dir() -> std::io::Result<PathBuf> {
    static READY: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    if let Some(d) = READY.get().filter(|d| d.join("litebrisk_vitest.mjs").is_file()) {
        return Ok(d.clone());
    }
    let dir = std::env::temp_dir().join("litebrisk-jstest");
    std::fs::create_dir_all(&dir)?;
    for (name, src) in [("litebrisk_vitest.mjs", VITEST_REPORTER), ("litebrisk_jest.cjs", JEST_REPORTER)] {
        let f = dir.join(name);
        if std::fs::read_to_string(&f).ok().as_deref() != Some(src) {
            std::fs::write(&f, src)?;
        }
    }
    let _ = READY.set(dir.clone());
    Ok(dir)
}

/// Add Litebrisk IDE's reporter (next to the runner's default one) to a Vitest / Jest command.
/// Returns the events file it writes to; read it with [`crate::TestFeed`].
pub fn attach(cmd: &mut Command, r: Runner) -> std::io::Result<PathBuf> {
    let events = crate::pytest::new_events_file()?;
    let dir = reporter_dir()?;
    let at = |name: &str| dir.join(name).display().to_string().replace('\\', "/");
    let extra = match r {
        Runner::Vitest => ["--reporter=default".to_string(), format!("--reporter={}", at("litebrisk_vitest.mjs"))],
        Runner::Jest => ["--reporters=default".to_string(), format!("--reporters={}", at("litebrisk_jest.cjs"))],
    };
    // Before the configuration's own parameters, after the runner's script and filters.
    let script = cmd.args.iter().position(|a| a.ends_with("vitest.mjs") || a.ends_with("jest.js")).map_or(0, |i| i + 1);
    let at = (script..cmd.args.len()).find(|&i| cmd.args[i] == "-t").map_or(cmd.args.len(), |i| i + 2).min(cmd.args.len());
    cmd.args.splice(at..at, extra);
    cmd.env.insert("LITEBRISK_IDE_TEST_EVENTS".into(), events.display().to_string());
    Ok(events)
}

#[cfg(test)]
#[path = "jstest_tests.rs"]
mod tests;
