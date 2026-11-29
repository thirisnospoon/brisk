//! Python definitions, signatures, calls and imports from the syntax tree, for the
//! refactorings that change more than one file: Safe Delete, Change Signature and Move.
//! Everything here is text in, byte ranges out; the caller finds the usages (ty) and applies
//! the edits.

use std::ops::Range;
use tree_sitter::{Node, Tree};

pub type Edit = (Range<usize>, String);

fn src<'a>(n: Node, text: &'a str) -> &'a str {
    text.get(n.byte_range()).unwrap_or("")
}

/// A `def` or `class`.
#[derive(Clone, Debug, PartialEq)]
pub struct Definition {
    pub name: String,
    pub name_range: Range<usize>,
    /// Whole lines, decorators included, through the last line's newline.
    pub range: Range<usize>,
    pub class: bool,
    /// Directly in the module.
    pub top_level: bool,
    /// A function in a class body.
    pub method: bool,
    /// The text between the parentheses of a function's parameters.
    pub params_range: Option<Range<usize>>,
    pub params: Vec<Param>,
}

/// A parameter as written.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub name: String,
    pub text: String,
    pub kind: ParamKind,
    pub default: bool,
    pub range: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ParamKind {
    Plain,
    /// After `*` or `*args`.
    KeywordOnly,
    /// `*args`.
    Star,
    /// `**kwargs`.
    DoubleStar,
    /// The bare `*` or `/`.
    Separator,
}

fn line_start(text: &str, b: usize) -> usize {
    text[..b].rfind('\n').map_or(0, |i| i + 1)
}

fn line_end(text: &str, b: usize) -> usize {
    text[b..].find('\n').map_or(text.len(), |i| b + i + 1)
}

fn definition_of(n: Node, text: &str) -> Option<Definition> {
    let class = n.kind() == "class_definition";
    let name = n.child_by_field_name("name")?;
    let outer = n.parent().filter(|p| p.kind() == "decorated_definition").unwrap_or(n);
    let container = outer.parent();
    let top_level = container.is_some_and(|p| p.kind() == "module");
    let method = !class && container.and_then(|b| b.parent()).is_some_and(|c| c.kind() == "class_definition");
    let start = line_start(text, outer.start_byte());
    let end = line_end(text, outer.end_byte().saturating_sub(1).max(outer.start_byte()));
    let (params_range, params) = match n.child_by_field_name("parameters").filter(|_| !class) {
        Some(p) => (Some(p.start_byte() + 1..p.end_byte().saturating_sub(1).max(p.start_byte() + 1)), params_of(p, text)),
        None => (None, Vec::new()),
    };
    Some(Definition { name: src(name, text).to_string(), name_range: name.byte_range(), range: start..end, class, top_level, method, params_range, params })
}

/// The definition whose name is at `byte`, else the innermost `def` or `class` around it.
pub fn definition_at(tree: &Tree, text: &str, byte: usize) -> Option<Definition> {
    let root = tree.root_node();
    let mut n = root.descendant_for_byte_range(byte, byte)?;
    if n.kind() != "identifier" && byte > 0 {
        if let Some(m) = root.descendant_for_byte_range(byte - 1, byte - 1).filter(|m| m.kind() == "identifier") {
            n = m;
        }
    }
    let mut cur = Some(n);
    while let Some(c) = cur {
        if matches!(c.kind(), "function_definition" | "class_definition") {
            return definition_of(c, text);
        }
        cur = c.parent();
    }
    None
}

/// The top-level definition named `name`.
pub fn top_definition(tree: &Tree, text: &str, name: &str) -> Option<Definition> {
    let root = tree.root_node();
    let mut w = root.walk();
    let found = root.named_children(&mut w).find_map(|c| {
        let d = if c.kind() == "decorated_definition" { c.child_by_field_name("definition")? } else { c };
        (matches!(d.kind(), "function_definition" | "class_definition") && d.child_by_field_name("name").is_some_and(|n| src(n, text) == name)).then_some(d)
    });
    found.and_then(|d| definition_of(d, text))
}

fn params_of(p: Node, text: &str) -> Vec<Param> {
    let mut out = Vec::new();
    let mut keyword_only = false;
    let mut w = p.walk();
    for c in p.named_children(&mut w) {
        let t = src(c, text).to_string();
        let ident = |n: Node| -> String {
            match n.child_by_field_name("name") {
                Some(x) => src(x, text).to_string(),
                None => {
                    let mut w = n.walk();
                    let id = n.named_children(&mut w).find(|x| x.kind() == "identifier").map(|x| src(x, text).to_string());
                    id.unwrap_or_else(|| src(n, text).trim_start_matches('*').to_string())
                }
            }
        };
        let (name, kind, default) = match c.kind() {
            "identifier" => (t.clone(), if keyword_only { ParamKind::KeywordOnly } else { ParamKind::Plain }, false),
            "default_parameter" | "typed_default_parameter" => (ident(c), if keyword_only { ParamKind::KeywordOnly } else { ParamKind::Plain }, true),
            "typed_parameter" => {
                let inner = c.named_child(0);
                match inner.map(|i| i.kind()) {
                    Some("list_splat_pattern") => {
                        keyword_only = true;
                        (ident(inner.unwrap_or(c)), ParamKind::Star, false)
                    }
                    Some("dictionary_splat_pattern") => (ident(inner.unwrap_or(c)), ParamKind::DoubleStar, false),
                    _ => (ident(c), if keyword_only { ParamKind::KeywordOnly } else { ParamKind::Plain }, false),
                }
            }
            "list_splat_pattern" => {
                keyword_only = true;
                (ident(c), ParamKind::Star, false)
            }
            "dictionary_splat_pattern" => (ident(c), ParamKind::DoubleStar, false),
            "keyword_separator" => {
                keyword_only = true;
                ("*".into(), ParamKind::Separator, false)
            }
            "positional_separator" => ("/".into(), ParamKind::Separator, false),
            _ => continue,
        };
        out.push(Param { name, text: t, kind, default, range: c.byte_range() });
    }
    out
}

/// A parameter list as the user typed it (`self, b, a, c=1`), parsed as Python.
pub fn parse_params(list: &str) -> Result<Vec<Param>, String> {
    let code = format!("def f({list}):\n    pass\n");
    let tree = crate::parse_full(crate::Lang::Python, &code, None).ok_or("cannot parse")?;
    if tree.root_node().has_error() {
        return Err("not a valid parameter list".into());
    }
    let f = tree.root_node().named_child(0).ok_or("not a valid parameter list")?;
    let p = f.child_by_field_name("parameters").ok_or("not a valid parameter list")?;
    Ok(params_of(p, &code))
}

/// A call's argument.
#[derive(Clone, Debug, PartialEq)]
pub struct Arg {
    pub keyword: Option<String>,
    /// The value (for a keyword argument, after `=`).
    pub value: String,
    /// `*x` or `**x`.
    pub splat: bool,
}

/// A call of the name at a usage.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    /// Between the parentheses.
    pub args_range: Range<usize>,
    pub args: Vec<Arg>,
    /// Called through an attribute (`obj.method(…)`): the receiver fills `self`.
    pub through_attribute: bool,
}

/// The call whose callee is the name at `byte` (`f(…)`, `obj.f(…)`), if it is one.
pub fn call_at(tree: &Tree, text: &str, byte: usize) -> Option<Call> {
    let mut n = tree.root_node().descendant_for_byte_range(byte, byte)?;
    if n.kind() != "identifier" {
        return None;
    }
    let mut through_attribute = false;
    if let Some(p) = n.parent().filter(|p| p.kind() == "attribute" && p.child_by_field_name("attribute") == Some(n)) {
        n = p;
        through_attribute = true;
    }
    let call = n.parent().filter(|p| p.kind() == "call" && p.child_by_field_name("function") == Some(n))?;
    let list = call.child_by_field_name("arguments").filter(|a| a.kind() == "argument_list")?;
    let mut args = Vec::new();
    let mut w = list.walk();
    for a in list.named_children(&mut w) {
        match a.kind() {
            "comment" => continue,
            "keyword_argument" => args.push(Arg {
                keyword: a.child_by_field_name("name").map(|k| src(k, text).to_string()),
                value: a.child_by_field_name("value").map(|v| src(v, text).to_string()).unwrap_or_default(),
                splat: false,
            }),
            "list_splat" | "dictionary_splat" => args.push(Arg { keyword: None, value: src(a, text).to_string(), splat: true }),
            _ => args.push(Arg { keyword: None, value: src(a, text).to_string(), splat: false }),
        }
    }
    Some(Call { args_range: list.start_byte() + 1..list.end_byte().saturating_sub(1).max(list.start_byte() + 1), args, through_attribute })
}

/// Change Signature for one call: the arguments for the `new` parameters, given the `old`
/// ones. Arguments follow their parameters (matched by name); one that can no longer go by
/// position goes by keyword. A dropped parameter's argument is dropped. A new parameter must
/// have a default (the call leaves it out).
pub fn rewrite_args(old: &[Param], new: &[Param], call: &Call, skip_self: bool) -> Result<String, String> {
    if call.args.iter().any(|a| a.splat) {
        return Err("passes *args or **kwargs".into());
    }
    let positional: Vec<&Param> = old.iter().filter(|p| p.kind == ParamKind::Plain).skip(usize::from(skip_self)).collect();
    // Parameter name → (value, given by position).
    let mut given: Vec<(String, String, bool)> = Vec::new();
    let mut pos = 0;
    for a in &call.args {
        match &a.keyword {
            Some(k) => given.push((k.clone(), a.value.clone(), false)),
            None => {
                let p = positional.get(pos).ok_or("passes more arguments than the function takes")?;
                given.push((p.name.clone(), a.value.clone(), true));
                pos += 1;
            }
        }
    }
    let mut out: Vec<String> = Vec::new();
    let mut by_position = true;
    for (i, p) in new.iter().enumerate() {
        if p.kind == ParamKind::Separator || (skip_self && i == 0) {
            continue;
        }
        match given.iter().find(|g| g.0 == p.name) {
            Some((name, value, was_pos)) => {
                if by_position && *was_pos && p.kind == ParamKind::Plain {
                    out.push(value.clone());
                } else {
                    by_position = false;
                    out.push(format!("{name}={value}"));
                }
            }
            None => by_position = false,
        }
    }
    Ok(out.join(", "))
}

/// The names given by keyword or position that the `new` parameters no longer take, for a
/// warning; and the new parameters without defaults the calls cannot fill.
pub fn signature_problems(old: &[Param], new: &[Param]) -> Option<String> {
    let real = |p: &&Param| p.kind != ParamKind::Separator;
    for p in new.iter().filter(real) {
        if !old.iter().any(|o| o.name == p.name) && !p.default && !matches!(p.kind, ParamKind::Star | ParamKind::DoubleStar) {
            return Some(format!("new parameter '{}' needs a default value ({}=…)", p.name, p.name));
        }
    }
    let mut seen = std::collections::HashSet::new();
    for p in new.iter().filter(real) {
        if !seen.insert(&p.name) {
            return Some(format!("duplicate parameter '{}'", p.name));
        }
    }
    None
}

/// An import statement at the top of a module.
#[derive(Clone, Debug, PartialEq)]
pub struct Import {
    /// Whole lines.
    pub range: Range<usize>,
    pub text: String,
    /// `from` this module (`None` for `import x`).
    pub from: Option<String>,
    /// The names it binds (`import a.b` binds `a`; `as y` binds `y`), with what is imported.
    pub names: Vec<(String, String)>,
}

/// The module's import statements (top level only).
pub fn imports(tree: &Tree, text: &str) -> Vec<Import> {
    let root = tree.root_node();
    let mut out = Vec::new();
    let mut w = root.walk();
    for c in root.named_children(&mut w) {
        let from = match c.kind() {
            "import_statement" => None,
            "import_from_statement" => Some(c.child_by_field_name("module_name").map(|m| src(m, text).to_string()).unwrap_or_default()),
            _ => continue,
        };
        let mut names = Vec::new();
        let mut w2 = c.walk();
        for n in c.children_by_field_name("name", &mut w2) {
            let (what, bound) = match n.kind() {
                "aliased_import" => (
                    n.child_by_field_name("name").map(|x| src(x, text).to_string()).unwrap_or_default(),
                    n.child_by_field_name("alias").map(|x| src(x, text).to_string()).unwrap_or_default(),
                ),
                _ => {
                    let w = src(n, text).to_string();
                    let b = if from.is_some() { w.clone() } else { w.split('.').next().unwrap_or("").to_string() };
                    (w, b)
                }
            };
            names.push((bound, what));
        }
        let range = line_start(text, c.start_byte())..line_end(text, c.end_byte().saturating_sub(1).max(c.start_byte()));
        out.push(Import { text: text[range.clone()].to_string(), range, from, names });
    }
    out
}

/// The identifiers used in `range`.
pub fn names_in(tree: &Tree, text: &str, range: Range<usize>) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        if n.end_byte() <= range.start || n.start_byte() >= range.end {
            continue;
        }
        if n.kind() == "identifier" {
            out.insert(src(n, text).to_string());
        }
        let mut w = n.walk();
        stack.extend(n.children(&mut w));
    }
    out
}

/// Move: edits that make the module import `name` from `to` instead of `from`, where it
/// imports it with `from <from> import …`. None when it does not.
/// `to: None` drops the name from the import (the module that now defines it).
pub fn retarget_import(tree: &Tree, text: &str, from: &str, name: &str, to: Option<&str>) -> Option<Vec<Edit>> {
    let imp = imports(tree, text).into_iter().find(|i| i.from.as_deref() == Some(from) && i.names.iter().any(|(_, w)| w == name))?;
    let ours = imp.names.iter().find(|(_, w)| w == name)?.clone();
    let nl = if imp.text.ends_with('\n') { "\n" } else { "" };
    let line = match to {
        Some(to) if ours.0 == ours.1 => format!("from {to} import {name}{nl}"),
        Some(to) => format!("from {to} import {name} as {}{nl}", ours.0),
        None => String::new(),
    };
    if imp.names.len() == 1 {
        return Some(vec![(imp.range, line)]);
    }
    let rest: Vec<String> = imp.names.iter().filter(|(_, w)| w != name).map(|(b, w)| if b == w { w.clone() } else { format!("{w} as {b}") }).collect();
    Some(vec![(imp.range.clone(), format!("from {from} import {}\n{line}", rest.join(", ")))])
}

/// The names the module defines at the top level: functions, classes and assigned names.
pub fn top_names(tree: &Tree, text: &str) -> Vec<String> {
    let root = tree.root_node();
    let mut out = Vec::new();
    let mut w = root.walk();
    for c in root.named_children(&mut w) {
        let d = if c.kind() == "decorated_definition" { c.child_by_field_name("definition").unwrap_or(c) } else { c };
        match d.kind() {
            "function_definition" | "class_definition" => out.extend(d.child_by_field_name("name").map(|n| src(n, text).to_string())),
            "expression_statement" => {
                if let Some(a) = d.named_child(0).filter(|a| a.kind() == "assignment") {
                    out.extend(a.child_by_field_name("left").filter(|l| l.kind() == "identifier").map(|l| src(l, text).to_string()));
                }
            }
            _ => {}
        }
    }
    out
}

/// The names local to the function around `byte`: its parameters and what its body assigns.
pub fn local_names(tree: &Tree, text: &str, byte: usize) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    let mut n = tree.root_node().descendant_for_byte_range(byte, byte);
    while let Some(c) = n {
        if c.kind() == "function_definition" {
            break;
        }
        n = c.parent();
    }
    let Some(f) = n else { return out };
    if let Some(p) = f.child_by_field_name("parameters") {
        out.extend(params_of(p, text).into_iter().filter(|p| p.kind != ParamKind::Separator).map(|p| p.name));
    }
    let mut stack: Vec<Node> = f.child_by_field_name("body").into_iter().collect();
    while let Some(c) = stack.pop() {
        if matches!(c.kind(), "function_definition" | "class_definition") {
            continue;
        }
        let target = match c.kind() {
            "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => c.child_by_field_name("left"),
            "named_expression" => c.child_by_field_name("name"),
            "as_pattern" => c.child_by_field_name("alias"),
            _ => None,
        };
        if let Some(t) = target {
            let mut ids = vec![t];
            while let Some(i) = ids.pop() {
                if i.kind() == "identifier" {
                    out.insert(src(i, text).to_string());
                } else if matches!(i.kind(), "pattern_list" | "tuple_pattern" | "list_pattern" | "as_pattern_target") {
                    let mut w = i.walk();
                    ids.extend(i.named_children(&mut w));
                }
            }
        }
        let mut w = c.walk();
        stack.extend(c.named_children(&mut w));
    }
    out
}

/// Introduce Field: where `self.x = …` goes in the class around `byte`. Some((byte, indent,
/// false)) for the end of `__init__`'s body; (byte, class body indent, true) when the class
/// has no `__init__` and one must be written there (after the class docstring).
pub fn init_insertion(tree: &Tree, text: &str, byte: usize) -> Option<(usize, String, bool)> {
    let mut n = tree.root_node().descendant_for_byte_range(byte, byte);
    while let Some(c) = n {
        if c.kind() == "class_definition" {
            break;
        }
        n = c.parent();
    }
    let body = n?.child_by_field_name("body")?;
    let indent_at = |b: usize| text[line_start(text, b)..b].to_string();
    let mut w = body.walk();
    let kids: Vec<Node> = body.named_children(&mut w).collect();
    for k in &kids {
        let d = if k.kind() == "decorated_definition" { k.child_by_field_name("definition").unwrap_or(*k) } else { *k };
        if d.kind() == "function_definition" && d.child_by_field_name("name").is_some_and(|x| src(x, text) == "__init__") {
            let b = d.child_by_field_name("body")?;
            let first = b.named_child(0)?;
            return Some((line_end(text, b.end_byte().saturating_sub(1)), indent_at(first.start_byte()), false));
        }
    }
    let first = kids.first()?;
    let indent = indent_at(first.start_byte());
    let doc = first.kind() == "expression_statement" && first.named_child(0).is_some_and(|s| s.kind() == "string");
    let at = if doc { line_end(text, first.end_byte().saturating_sub(1)) } else { line_start(text, first.start_byte()) };
    Some((at, indent, true))
}

/// The edit adding `new` (`x=1`) to the parameters of `d`: before `*args`, a bare `*` or the
/// keyword-only ones, else last.
pub fn add_param(d: &Definition, new: &str) -> Option<Edit> {
    let pr = d.params_range.clone()?;
    let before = d
        .params
        .iter()
        .find(|p| matches!(p.kind, ParamKind::Star | ParamKind::DoubleStar | ParamKind::KeywordOnly) || (p.kind == ParamKind::Separator && p.name == "*"));
    Some(match (before, d.params.last()) {
        (Some(p), _) => (p.range.start..p.range.start, format!("{new}, ")),
        (None, Some(last)) => (last.range.end..last.range.end, format!(", {new}")),
        (None, None) => (pr.start..pr.start, new.to_string()),
    })
}

/// The edit putting `set` (`self.x = 1`) at the end of `__init__` of the class around `byte`,
/// writing an `__init__` when the class has none. `None` outside a class, or when `byte` is in
/// `__init__` itself (the caller sets it where it is used).
pub fn init_set(tree: &Tree, text: &str, byte: usize, set: &str) -> Option<Edit> {
    let (at, ind, create) = init_insertion(tree, text, byte)?;
    if !create {
        let in_init = definition_at(tree, text, byte).is_some_and(|d| d.name == "__init__");
        return (!in_init).then(|| (at..at, format!("{ind}{set}\n")));
    }
    let unit = if ind.contains('\t') { "\t" } else { "    " };
    let def = format!("{ind}def __init__(self):\n{ind}{unit}{set}\n");
    let after_doc = text[..at].ends_with('\n') && !text[at..].starts_with(ind.as_str());
    Some((at..at, if after_doc { format!("\n{def}") } else { format!("{def}\n") }))
}

/// `self.name` around `range` in a method (the object being the method's first parameter):
/// the object, the attribute and where the statement using it starts (its line).
pub fn self_attribute(tree: &Tree, text: &str, range: Range<usize>) -> Option<(String, String, usize)> {
    let mut n = tree.root_node().descendant_for_byte_range(range.start, range.end.max(range.start));
    while let Some(c) = n {
        if c.kind() == "attribute" {
            break;
        }
        n = c.parent();
    }
    let attr = n?;
    let obj = attr.child_by_field_name("object").filter(|o| o.kind() == "identifier")?;
    let name = attr.child_by_field_name("attribute")?;
    let d = definition_at(tree, text, attr.start_byte()).filter(|d| d.method)?;
    if d.params.first().map(|p| p.name.as_str()) != Some(src(obj, text)) {
        return None;
    }
    let mut stmt = attr;
    while let Some(p) = stmt.parent() {
        if matches!(p.kind(), "block" | "module") {
            break;
        }
        stmt = p;
    }
    Some((src(obj, text).to_string(), src(name, text).to_string(), line_start(text, stmt.start_byte())))
}

/// Where a new import line goes: after the module's last top-level import, else after its
/// docstring, else at the start.
pub fn import_row_byte(tree: &Tree, text: &str) -> usize {
    if let Some(last) = imports(tree, text).last() {
        return last.range.end;
    }
    let root = tree.root_node();
    let first = root.named_child(0);
    match first {
        Some(f) if f.kind() == "expression_statement" && f.named_child(0).is_some_and(|s| s.kind() == "string") => {
            line_end(text, f.end_byte().saturating_sub(1))
        }
        _ => 0,
    }
}

/// The range to delete for a definition: its lines and the blank lines after it (before
/// it as well when it is the last thing in the file).
pub fn removal_range(text: &str, range: Range<usize>) -> Range<usize> {
    let mut end = range.end;
    while end < text.len() {
        let next = line_end(text, end);
        if !text[end..next].trim().is_empty() {
            break;
        }
        end = next;
    }
    let mut start = range.start;
    if end >= text.len() {
        while start > 0 {
            let prev = line_start(text, start - 1);
            if !text[prev..start].trim().is_empty() {
                break;
            }
            start = prev;
        }
    }
    start..end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(s: &str) -> Tree {
        crate::parse_full(crate::Lang::Python, s, None).unwrap()
    }

    #[test]
    fn finds_definitions() {
        let s = "import os\n\n\n@dec\ndef area(self, w, h=2, *a, k, **kw):\n    return w\n\n\nclass C:\n    def m(self, x):\n        pass\n";
        let t = tree(s);
        let d = definition_at(&t, s, s.find("area").unwrap() + 1).unwrap();
        assert_eq!((d.name.as_str(), d.top_level, d.method, d.class), ("area", true, false, false));
        assert_eq!(&s[d.range.clone()], "@dec\ndef area(self, w, h=2, *a, k, **kw):\n    return w\n");
        let kinds: Vec<(&str, ParamKind, bool)> = d.params.iter().map(|p| (p.name.as_str(), p.kind, p.default)).collect();
        assert_eq!(
            kinds,
            vec![
                ("self", ParamKind::Plain, false),
                ("w", ParamKind::Plain, false),
                ("h", ParamKind::Plain, true),
                ("a", ParamKind::Star, false),
                ("k", ParamKind::KeywordOnly, false),
                ("kw", ParamKind::DoubleStar, false)
            ]
        );
        let m = definition_at(&t, s, s.find("pass").unwrap()).unwrap();
        assert_eq!((m.name.as_str(), m.method, m.top_level), ("m", true, false));
        assert_eq!(top_definition(&t, s, "C").map(|d| d.class), Some(true));
        assert_eq!(&s[removal_range(s, d.range.clone())], "@dec\ndef area(self, w, h=2, *a, k, **kw):\n    return w\n\n\n");
    }

    #[test]
    fn rewrites_calls() {
        let s = "def f(a, b, c=1):\n    pass\n\nf(1, 2, c=3)\nobj.g(5, b=6)\n";
        let t = tree(s);
        let old = definition_at(&t, s, 4).unwrap().params;
        let call = call_at(&t, s, s.find("f(1").unwrap()).unwrap();
        assert_eq!(&s[call.args_range.clone()], "1, 2, c=3");
        // Swap a and b, drop c, add d with a default.
        let new = parse_params("b, a, d=0").unwrap();
        assert_eq!(rewrite_args(&old, &new, &call, false).unwrap(), "2, 1");
        // Drop a: b can still go first by position.
        assert_eq!(rewrite_args(&old, &parse_params("b, c=1").unwrap(), &call, false).unwrap(), "2, c=3");
        // A gap: c goes by keyword after a missing new parameter.
        assert_eq!(rewrite_args(&old, &parse_params("a, d=0, c=1").unwrap(), &call, false).unwrap(), "1, c=3");
        let m = call_at(&t, s, s.find("g(").unwrap()).unwrap();
        assert!(m.through_attribute);
        let mold = parse_params("self, a, b").unwrap();
        assert_eq!(rewrite_args(&mold, &parse_params("self, b, a").unwrap(), &m, true).unwrap(), "b=6, a=5");
        assert!(call_at(&t, s, 4).is_none());
        assert_eq!(signature_problems(&old, &parse_params("a, b, x").unwrap()).as_deref(), Some("new parameter 'x' needs a default value (x=…)"));
        assert!(parse_params("a, (").is_err());
    }

    #[test]
    fn moves_imports() {
        let s = "\"\"\"Doc.\"\"\"\nimport os.path\nfrom shapes import Square, Circle as C\nfrom x import y\n\nprint(Square)\n";
        let t = tree(s);
        let im = imports(&t, s);
        assert_eq!(im[0].names, vec![("os".to_string(), "os.path".to_string())]);
        assert_eq!(im[1].names[1], ("C".to_string(), "Circle".to_string()));
        let e = retarget_import(&t, s, "shapes", "Circle", Some("round")).unwrap();
        assert_eq!(e[0].1, "from shapes import Square\nfrom round import Circle as C\n");
        let e = retarget_import(&t, s, "x", "y", Some("z")).unwrap();
        assert_eq!(e[0].1, "from z import y\n");
        assert!(retarget_import(&t, s, "shapes", "Big", Some("z")).is_none());
        assert_eq!(retarget_import(&t, s, "shapes", "Square", None).unwrap()[0].1, "from shapes import Circle as C\n");
        assert_eq!(retarget_import(&t, s, "x", "y", None).unwrap()[0].1, "");
        assert_eq!(&s[..import_row_byte(&t, s)], "\"\"\"Doc.\"\"\"\nimport os.path\nfrom shapes import Square, Circle as C\nfrom x import y\n");
        let names = names_in(&t, s, s.find("print").unwrap()..s.len());
        assert!(names.contains("Square") && !names.contains("os"));
    }

    #[test]
    fn new_params_and_fields() {
        let ap = |t: &str, new: &str| {
            let tr = tree(t);
            let d = definition_at(&tr, t, t.find("pass").unwrap()).unwrap();
            let (r, s) = add_param(&d, new).unwrap();
            format!("{}{s}{}", &t[..r.start], &t[r.end..])
        };
        assert_eq!(ap("def f(a, *args):\n    pass\n", "x=None"), "def f(a, x=None, *args):\n    pass\n");
        assert_eq!(ap("def f(a):\n    pass\n", "x=None"), "def f(a, x=None):\n    pass\n");
        assert_eq!(ap("def f():\n    pass\n", "x=None"), "def f(x=None):\n    pass\n");
        let set = |t: &str, at: &str| {
            let tr = tree(t);
            init_set(&tr, t, t.find(at).unwrap(), "self.v = None").map(|(r, s)| format!("{}{s}{}", &t[..r.start], &t[r.end..]))
        };
        let t = "class A:\n    def __init__(self):\n        self.a = 1\n\n    def g(self):\n        return self.v\n";
        assert_eq!(
            set(t, "return").unwrap(),
            "class A:\n    def __init__(self):\n        self.a = 1\n        self.v = None\n\n    def g(self):\n        return self.v\n"
        );
        assert_eq!(set(t, "self.a"), None);
        let t = "class A:\n    def g(self):\n        return self.v\n";
        assert_eq!(set(t, "return").unwrap(), "class A:\n    def __init__(self):\n        self.v = None\n\n    def g(self):\n        return self.v\n");
    }

    #[test]
    fn locals_and_fields() {
        let s = "LIMIT = 3


class A:
    \"\"\"Doc.\"\"\"

    def m(self, x):
        y = x + 1
        for i, j in z:
            pass
        return y


class B:
    def __init__(self):
        self.a = 1

    def n(self):
        return 2
";
        let t = tree(s);
        assert_eq!(top_names(&t, s), vec!["LIMIT", "A", "B"]);
        let l = local_names(&t, s, s.find("return y").unwrap());
        let mut v: Vec<&String> = l.iter().collect();
        v.sort();
        assert_eq!(v, vec!["i", "j", "self", "x", "y"]);
        let (at, ind, new) = init_insertion(&t, s, s.find("return y").unwrap()).unwrap();
        assert_eq!((&s[at - 11..at], ind.as_str(), new), ("\"\"\"Doc.\"\"\"\n", "    ", true));
        let (at, ind, new) = init_insertion(&t, s, s.find("return 2").unwrap()).unwrap();
        assert_eq!((&s[at - 11..at], ind.as_str(), new), ("self.a = 1\n", "        ", false));
    }
}
