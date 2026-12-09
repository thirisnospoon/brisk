//! pytest fixtures from the syntax tree: the fixtures a file defines, the fixture a test's
//! parameter (or a `usefixtures("…")` string) asks for, and the places that ask for one.
//! The caller decides which files to look in (the test file, then the `conftest.py` files
//! above it).

use std::ops::Range;
use tree_sitter::{Node, Tree};

fn src<'a>(n: Node, text: &'a str) -> &'a str {
    text.get(n.byte_range()).unwrap_or("")
}

/// Fixtures pytest itself provides.
pub const BUILTIN: &[&str] = &[
    "cache",
    "capfd",
    "capfdbinary",
    "caplog",
    "capsys",
    "capsysbinary",
    "doctest_namespace",
    "monkeypatch",
    "pytestconfig",
    "record_property",
    "record_testsuite_property",
    "recwarn",
    "request",
    "tmp_path",
    "tmp_path_factory",
    "tmpdir",
    "tmpdir_factory",
];

/// A fixture defined in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fixture {
    /// The name tests ask for: the function's, or `name=` of the decorator.
    pub name: String,
    /// Where to go: the function's name (bytes).
    pub at: Range<usize>,
}

/// `@pytest.fixture`, `@pytest.fixture(...)`, `@fixture`, `@pytest_asyncio.fixture`: the
/// decorator's `name=` when it gives one.
fn fixture_decorator(d: Node, text: &str) -> Option<Option<String>> {
    let e = d.named_child(0)?;
    let (callee, args) = match e.kind() {
        "call" => (e.child_by_field_name("function")?, e.child_by_field_name("arguments")),
        _ => (e, None),
    };
    let s = src(callee, text);
    if !(s == "fixture" || s.ends_with(".fixture")) {
        return None;
    }
    let mut name = None;
    if let Some(a) = args {
        let mut c = a.walk();
        for k in a.named_children(&mut c).filter(|k| k.kind() == "keyword_argument") {
            if k.child_by_field_name("name").is_some_and(|n| src(n, text) == "name") {
                name = k.child_by_field_name("value").filter(|v| v.kind() == "string").map(|v| unquote(src(v, text)));
            }
        }
    }
    Some(name)
}

fn unquote(s: &str) -> String {
    s.trim_start_matches(|c: char| c.is_ascii_alphabetic()).trim_matches(|c| c == '"' || c == '\'').to_string()
}

/// The fixture a `def` node defines, if it is one.
fn fixture_of(def: Node, text: &str) -> Option<Fixture> {
    let outer = def.parent().filter(|p| p.kind() == "decorated_definition")?;
    let mut c = outer.walk();
    let given = outer.named_children(&mut c).filter(|k| k.kind() == "decorator").find_map(|d| fixture_decorator(d, text))?;
    let n = def.child_by_field_name("name")?;
    Some(Fixture { name: given.unwrap_or_else(|| src(n, text).to_string()), at: n.byte_range() })
}

/// The fixtures defined at the top level of a file and in its classes.
pub fn fixtures(tree: &Tree, text: &str) -> Vec<Fixture> {
    let mut out = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        let mut c = n.walk();
        for k in n.named_children(&mut c) {
            match k.kind() {
                "decorated_definition" => {
                    if let Some(d) = k.child_by_field_name("definition") {
                        match d.kind() {
                            "function_definition" => out.extend(fixture_of(d, text)),
                            "class_definition" => stack.extend(d.child_by_field_name("body")),
                            _ => {}
                        }
                    }
                }
                "class_definition" => stack.extend(k.child_by_field_name("body")),
                _ => {}
            }
        }
    }
    out.sort_by_key(|f| f.at.start);
    out
}

/// Whether a `def` takes fixtures: a test (`test*`) or a fixture itself.
fn takes_fixtures(def: Node, text: &str) -> bool {
    def.child_by_field_name("name").is_some_and(|n| src(n, text).starts_with("test")) || fixture_of(def, text).is_some()
}

/// The parameter's name node of a parameter node.
fn param_name(p: Node) -> Option<Node> {
    match p.kind() {
        "identifier" => Some(p),
        "default_parameter" | "typed_default_parameter" => p.child_by_field_name("name"),
        "typed_parameter" => p.named_child(0).filter(|n| n.kind() == "identifier"),
        _ => None,
    }
}

/// The names of the parameters of a `def` (no `self`, `*args`, `**kwargs`).
fn params(def: Node, text: &str) -> Vec<(String, Range<usize>)> {
    let Some(ps) = def.child_by_field_name("parameters") else { return Vec::new() };
    let mut c = ps.walk();
    ps.named_children(&mut c).filter_map(param_name).map(|n| (src(n, text).to_string(), n.byte_range())).filter(|(n, _)| n != "self" && n != "cls").collect()
}

/// `usefixtures("a", "b")` strings: name and range of the text inside the quotes.
fn usefixtures(n: Node, text: &str, out: &mut Vec<(String, Range<usize>)>) {
    if n.kind() == "call" && n.child_by_field_name("function").is_some_and(|f| src(f, text).ends_with("usefixtures")) {
        if let Some(a) = n.child_by_field_name("arguments") {
            let mut c = a.walk();
            for s in a.named_children(&mut c).filter(|s| s.kind() == "string") {
                let raw = src(s, text);
                let name = unquote(raw);
                if let Some(i) = raw.find(name.as_str()).filter(|_| !name.is_empty()) {
                    out.push((name.clone(), s.start_byte() + i..s.start_byte() + i + name.len()));
                }
            }
        }
        return;
    }
    let mut c = n.walk();
    for k in n.named_children(&mut c) {
        usefixtures(k, text, out);
    }
}

/// The fixture asked for at `byte`: a parameter of a test or fixture, or a `usefixtures`
/// string. `None` on the fixture's own definition.
pub fn requested_at(tree: &Tree, text: &str, byte: usize) -> Option<String> {
    let root = tree.root_node();
    let n = root.descendant_for_byte_range(byte, byte)?;
    let n = if n.kind() != "identifier" && byte > 0 {
        root.descendant_for_byte_range(byte - 1, byte - 1).filter(|m| m.kind() == "identifier").unwrap_or(n)
    } else {
        n
    };
    if n.kind() == "identifier" {
        let mut p = n.parent()?;
        if p.kind() != "parameters" {
            p = p.parent().filter(|q| q.kind() == "parameters")?;
        }
        let def = p.parent().filter(|d| d.kind() == "function_definition")?;
        let name = src(n, text);
        return (takes_fixtures(def, text) && params(def, text).iter().any(|(p, r)| p == name && r.contains(&n.start_byte()))).then(|| name.to_string());
    }
    let mut found = Vec::new();
    usefixtures(root, text, &mut found);
    found.into_iter().find(|(_, r)| r.start <= byte && byte <= r.end).map(|(n, _)| n)
}

/// Whether `byte` is a fixture's name in its `def` (Ctrl+B there shows its usages).
pub fn fixture_defined_at(tree: &Tree, text: &str, byte: usize) -> Option<String> {
    fixtures(tree, text).into_iter().find(|f| f.at.start <= byte && byte <= f.at.end).map(|f| f.name)
}

/// Where a file asks for fixture `name`: parameters of tests and fixtures, `usefixtures`
/// strings. A fixture's parameter of its own name (overriding it) counts too.
pub fn requests(tree: &Tree, text: &str, name: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        if n.kind() == "function_definition" && takes_fixtures(n, text) {
            out.extend(params(n, text).into_iter().filter(|(p, _)| p == name).map(|(_, r)| r));
        }
        let mut c = n.walk();
        stack.extend(
            n.named_children(&mut c).filter(|k| matches!(k.kind(), "module" | "block" | "decorated_definition" | "class_definition" | "function_definition")),
        );
    }
    let mut found = Vec::new();
    usefixtures(tree.root_node(), text, &mut found);
    out.extend(found.into_iter().filter(|(n, _)| n == name).map(|(_, r)| r));
    out.sort_by_key(|r| r.start);
    out
}

/// Whether the caret at `byte` is in the parameter list of a test or fixture being written
/// (`def test_x(cl|`), by the text of its line: the tree is broken while it is typed.
pub fn in_test_params(text: &str, byte: usize) -> bool {
    let line_start = text[..byte].rfind('\n').map_or(0, |i| i + 1);
    let line = text[line_start..byte].trim_start();
    let line = line.strip_prefix("async ").unwrap_or(line);
    let Some(rest) = line.strip_prefix("def ") else { return false };
    let Some((name, args)) = rest.split_once('(') else { return false };
    if args.contains(')') {
        return false;
    }
    if name.trim().starts_with("test") {
        return true;
    }
    // A fixture: `@…fixture…` on the lines right above.
    text[..line_start].lines().rev().take_while(|l| l.trim_start().starts_with('@')).any(|l| l.contains("fixture"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(s: &str) -> Tree {
        crate::parse_full(crate::Lang::Python, s, None).unwrap()
    }

    const T: &str = "import pytest\n\n\n@pytest.fixture\ndef db(tmp_path):\n    return 1\n\n\n@pytest.fixture(name=\"client\")\ndef make_client(db):\n    return db\n\n\n@pytest.mark.usefixtures(\"db\")\nclass TestA:\n    @pytest.fixture\n    def local(self):\n        pass\n\n    def test_one(self, client, db, local):\n        assert db\n\n\ndef helper(db):\n    pass\n";

    #[test]
    fn finds_fixtures_and_requests() {
        let t = tree(T);
        let names: Vec<String> = fixtures(&t, T).into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["db", "client", "local"]);
        // The parameter of a test asks for the fixture; a plain function's does not.
        let at = T.find("client, db").unwrap();
        assert_eq!(requested_at(&t, T, at + 2).as_deref(), Some("client"));
        assert_eq!(requested_at(&t, T, T.find("helper(db").unwrap() + 7), None);
        assert_eq!(requested_at(&t, T, T.find("make_client(db").unwrap() + 12).as_deref(), Some("db"));
        assert_eq!(requested_at(&t, T, T.find("\"db\")").unwrap() + 2).as_deref(), Some("db"));
        assert_eq!(fixture_defined_at(&t, T, T.find("def db").unwrap() + 5).as_deref(), Some("db"));
        // db: make_client's parameter, usefixtures, test_one's parameter (not helper's).
        let r = requests(&t, T, "db");
        assert_eq!(r.len(), 3, "{r:?}");
        assert!(r.iter().all(|r| &T[r.clone()] == "db"));
    }

    #[test]
    fn typing_params() {
        assert!(in_test_params("def test_a(cl", 13));
        assert!(in_test_params("    async def test_a(x, cl", 26));
        assert!(!in_test_params("def helper(cl", 13));
        assert!(in_test_params("@pytest.fixture\ndef f(d", 23));
        assert!(!in_test_params("def test_a(x):", 14));
    }
}
