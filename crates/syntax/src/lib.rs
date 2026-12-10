//! Syntax highlighting and structure via tree-sitter.
//!
//! Highlighting is computed only for the visible byte range, so cost does not grow with file size.

pub mod css;
pub mod fixtures;
mod generate;
pub mod html;
mod intentions;
mod js_scope;
mod refactor;
mod scope;
pub mod signature;
mod sql;
mod structure;
mod template_tags;
pub use generate::{
    class_at, class_named, data_fields, gen_eq, gen_init, gen_override, gen_property, gen_repr, object_methods, property_candidates, ClassInfo, Field, Method,
};
pub use intentions::{create_class, create_function, hint_target, import_edit, intentions_at, HintTarget, Intention, Returned};
pub use refactor::{constant_row, expressions_at, extract_method, inline_at, text_occurrences, Inline, MethodPlan};
pub use scope::{name_refs_of, occurrences_of, NameRefs};
pub use sql::{highlight_sql, SqlSync};
pub use structure::{statement_move, unwrap_options, Unwrap};
pub use tree_sitter::Tree;

use std::ops::Range;
use std::path::Path;
use streaming_iterator::StreamingIterator;
use tree_sitter::{InputEdit, Language, Parser, Point, Query, QueryCursor};

/// Python nodes that can contain a `class` or `def` (besides definitions themselves). An
/// `ERROR` node can hold anything while a statement is half typed.
const PY_DEF_CONTAINERS: &[&str] = &[
    "module",
    "block",
    "decorated_definition",
    "if_statement",
    "elif_clause",
    "else_clause",
    "for_statement",
    "while_statement",
    "try_statement",
    "except_clause",
    "except_group_clause",
    "finally_clause",
    "with_statement",
    "match_statement",
    "case_clause",
    "ERROR",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Highlight {
    Keyword,
    Function,
    FunctionBuiltin,
    Method,
    Type,
    String,
    Escape,
    Comment,
    Number,
    Constant,
    ConstantBuiltin,
    Property,
    Decorator,
    Operator,
    Punctuation,
    SelfParam,
    /// A function or method call (PyCharm leaves calls in the text color; definitions are
    /// colored).
    Call,
    /// `name=` in a call.
    KeywordArg,
    /// `{` `}` around an f-string expression.
    FStringBrace,
}

fn classify(lang: Lang, capture: &str) -> Option<Highlight> {
    use Highlight::*;
    Some(match capture {
        // Ours (Lang::extra_query); before the generic prefixes below.
        "function.call" => Call,
        "keyword.argument" => KeywordArg,
        "string.fbrace" => FStringBrace,
        // PyCharm leaves attributes, class names and capitalized names in the text color.
        "property" | "constructor" if lang == Lang::Python => return None,
        c if c.starts_with("keyword") => Keyword,
        // HTML/CSS tags, CSS at-rules, Markdown headings.
        c if c.starts_with("tag") => Keyword,
        "charset" | "import" | "keyframes" | "media" | "namespace" | "supports" => Keyword,
        "text.title" => Keyword,
        "text.literal" => String,
        "text.uri" => Constant,
        "text.reference" => Function,
        "boolean" => ConstantBuiltin,
        // JSON / YAML keys.
        "string.special.key" | "label" => Property,
        "decorator" => Decorator,
        "function.builtin" => FunctionBuiltin,
        "function.method" | "method" => Method,
        c if c.starts_with("function") || c == "constructor" => Function,
        c if c.starts_with("type") => Type,
        "string.escape" | "escape" => Escape,
        c if c.starts_with("string") => String,
        c if c.starts_with("comment") => Comment,
        "number" | "float" => Number,
        "constant.builtin" => ConstantBuiltin,
        c if c.starts_with("constant") => Constant,
        "property" | "attribute" => Property,
        "punctuation.special" | "embedded" => Punctuation,
        "operator" => Operator,
        c if c.starts_with("punctuation") => Punctuation,
        "variable.builtin" => SelfParam,
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    Python,
    Json,
    Toml,
    Yaml,
    Markdown,
    Html,
    Css,
    JavaScript,
    TypeScript,
    Tsx,
    Shell,
}

impl Lang {
    pub fn from_path(p: &Path) -> Option<Self> {
        let name = p.file_name()?.to_str()?.to_ascii_lowercase();
        let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
        Some(match ext {
            "py" | "pyi" | "pyw" => Lang::Python,
            "json" | "jsonc" | "ipynb" | "geojson" | "babelrc" | "eslintrc" => Lang::Json,
            "toml" => Lang::Toml,
            "yaml" | "yml" => Lang::Yaml,
            "md" | "markdown" => Lang::Markdown,
            "html" | "htm" | "xhtml" | "jinja" | "jinja2" | "j2" => Lang::Html,
            "css" => Lang::Css,
            "js" | "mjs" | "cjs" | "jsx" => Lang::JavaScript,
            "ts" | "mts" | "cts" => Lang::TypeScript,
            "tsx" => Lang::Tsx,
            "sh" | "bash" | "zsh" => Lang::Shell,
            _ => match name.as_str() {
                "pipfile" | "poetry.lock" | "uv.lock" => Lang::Toml,
                ".bashrc" | ".profile" | ".zshrc" | ".envrc" => Lang::Shell,
                _ => return None,
            },
        })
    }

    /// Status bar name.
    pub fn name(self) -> &'static str {
        match self {
            Lang::Python => "Python",
            Lang::Json => "JSON",
            Lang::Toml => "TOML",
            Lang::Yaml => "YAML",
            Lang::Markdown => "Markdown",
            Lang::Html => "HTML",
            Lang::Css => "CSS",
            Lang::JavaScript => "JavaScript",
            Lang::TypeScript => "TypeScript",
            Lang::Tsx => "TypeScript JSX",
            Lang::Shell => "Shell Script",
        }
    }

    /// JavaScript, TypeScript or TSX.
    pub fn is_js(self) -> bool {
        matches!(self, Lang::JavaScript | Lang::TypeScript | Lang::Tsx)
    }

    /// Line comment prefix for Ctrl+/ (None: block comments only).
    pub fn line_comment(self) -> Option<&'static str> {
        match self {
            Lang::Python | Lang::Toml | Lang::Yaml | Lang::Shell => Some("#"),
            Lang::JavaScript | Lang::TypeScript | Lang::Tsx | Lang::Json => Some("//"),
            Lang::Markdown | Lang::Html | Lang::Css => None,
        }
    }

    fn ts(self) -> Language {
        match self {
            Lang::Python => tree_sitter_python::LANGUAGE.into(),
            Lang::Json => tree_sitter_json::LANGUAGE.into(),
            Lang::Toml => tree_sitter_toml_ng::LANGUAGE.into(),
            Lang::Yaml => tree_sitter_yaml::LANGUAGE.into(),
            Lang::Markdown => tree_sitter_md::LANGUAGE.into(),
            Lang::Html => tree_sitter_html::LANGUAGE.into(),
            Lang::Css => tree_sitter_css::LANGUAGE.into(),
            Lang::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Lang::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Lang::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Lang::Shell => tree_sitter_bash::LANGUAGE.into(),
        }
    }
    fn highlights_query(self) -> String {
        match self {
            Lang::Python => tree_sitter_python::HIGHLIGHTS_QUERY.into(),
            Lang::Json => tree_sitter_json::HIGHLIGHTS_QUERY.into(),
            // The bundled query paints whole pairs as keys.
            Lang::Toml => TOML_QUERY.into(),
            Lang::Yaml => tree_sitter_yaml::HIGHLIGHTS_QUERY.into(),
            Lang::Markdown => tree_sitter_md::HIGHLIGHT_QUERY_BLOCK.into(),
            Lang::Html => tree_sitter_html::HIGHLIGHTS_QUERY.into(),
            Lang::Css => tree_sitter_css::HIGHLIGHTS_QUERY.into(),
            Lang::JavaScript => format!(
                "{}
{}",
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_javascript::JSX_HIGHLIGHT_QUERY
            ),
            // The TypeScript query extends the JavaScript one.
            Lang::TypeScript => format!(
                "{}
{}",
                tree_sitter_typescript::HIGHLIGHTS_QUERY,
                tree_sitter_javascript::HIGHLIGHT_QUERY
            ),
            Lang::Tsx => format!(
                "{}
{}
{}",
                tree_sitter_typescript::HIGHLIGHTS_QUERY,
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_javascript::JSX_HIGHLIGHT_QUERY
            ),
            Lang::Shell => tree_sitter_bash::HIGHLIGHT_QUERY.into(),
        }
    }
    /// Extra patterns on top of the grammar's query, to look closer to PyCharm.
    fn extra_query(self) -> &'static str {
        match self {
            Lang::Python => {
                r#"
                ((identifier) @variable.builtin (#match? @variable.builtin "^(self|cls)$"))
                (decorator) @decorator
                (decorator (identifier) @decorator)
                (decorator (attribute) @decorator)
                (decorator (call function: (_) @decorator))
                (keyword_argument name: (identifier) @keyword.argument)
                (call function: (identifier) @function.call)
                (call function: (attribute attribute: (identifier) @function.call))
                (interpolation "{" @string.fbrace "}" @string.fbrace)
                ; Builtin types in annotations look like builtins elsewhere, as in PyCharm.
                ((type (identifier) @function.builtin) (#match? @function.builtin "^(int|float|str|bool|bytes|bytearray|complex|list|dict|set|frozenset|tuple|type|object)$"))
                ((generic_type (identifier) @function.builtin) (#match? @function.builtin "^(int|float|str|bool|bytes|bytearray|complex|list|dict|set|frozenset|tuple|type|object)$"))
                ((type (binary_operator (identifier) @function.builtin)) (#match? @function.builtin "^(int|float|str|bool|bytes|bytearray|complex|list|dict|set|frozenset|tuple|type|object)$"))
                ((type (binary_operator (binary_operator (identifier) @function.builtin))) (#match? @function.builtin "^(int|float|str|bool|bytes|bytearray|complex|list|dict|set|frozenset|tuple|type|object)$"))
                ["def" "class" "if" "elif" "else" "for" "while" "return" "import" "from" "as"
                 "try" "except" "finally" "with" "pass" "break" "continue" "raise" "lambda"
                 "yield" "await" "async" "global" "nonlocal" "assert" "del" "in" "not" "and" "or" "is"] @keyword
                "#
            }
            Lang::Html => "(doctype) @keyword",
            _ => "",
        }
    }
}

const TOML_QUERY: &str = r#"
(table (bare_key) @type)
(table (dotted_key (bare_key) @type))
(table_array_element (bare_key) @type)
(table_array_element (dotted_key (bare_key) @type))
(pair (bare_key) @property)
(pair (dotted_key (bare_key) @property))
(quoted_key) @string
(boolean) @boolean
(comment) @comment
(string) @string
[(integer) (float)] @number
[(offset_date_time) (local_date_time) (local_date) (local_time)] @string.special
["." ","] @punctuation.delimiter
"=" @operator
["[" "]" "[[" "]]" "{" "}"] @punctuation.bracket
"#;

pub struct SyntaxTree {
    lang: Lang,
    parser: Parser,
    /// Compiled once per language (compiling the Python query takes milliseconds, and every
    /// opened file has a tree).
    query: std::sync::Arc<Query>,
    names: std::sync::Arc<[Option<Highlight>]>,
    /// Before the first complete parse of a long file: a tree of its first bytes only (that
    /// many), so the lines in view at the top are highlighted at once (`preview`).
    preview: Option<(usize, Tree)>,
    tree: Option<Tree>,
    /// The text `tree` was parsed from: the next parse diffs against it and reparses only
    /// the changed region (a full parse of a 50k-line file takes seconds).
    parsed: String,
    /// `tree` is the previous tree, edited to `parsed` but not reparsed (see `parse_within`).
    stale: bool,
    /// Changes whenever `tree` or `preview` does.
    generation: u64,
    /// Highlights of the last few byte ranges (the view, sticky lines) for `generation`: a
    /// frame that only blinks the caret does not run the query again.
    hl_cache: std::cell::RefCell<(u64, Vec<HlEntry>)>,
}

/// A cached highlight: (byte range, text length) and its spans.
type HlEntry = ((Range<usize>, usize), Vec<Span>);

/// A complete parse with its own parser (for a background thread), reusing `old` edited to
/// `text` when given.
pub fn parse_full(lang: Lang, text: &str, old: Option<&Tree>) -> Option<Tree> {
    let mut parser = Parser::new();
    parser.set_language(&lang.ts()).ok()?;
    parser.parse(text, old)
}

/// A highlighted span, in **byte** offsets of the source text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub range: Range<usize>,
    pub kind: Highlight,
}

impl SyntaxTree {
    pub fn new(lang: Lang) -> Self {
        let mut parser = Parser::new();
        parser.set_language(&lang.ts()).expect("grammar version mismatch");
        let src = format!("{}\n{}", lang.highlights_query(), lang.extra_query());
        type Compiled = (std::sync::Arc<Query>, std::sync::Arc<[Option<Highlight>]>);
        static QUERIES: std::sync::Mutex<Vec<(Lang, Compiled)>> = std::sync::Mutex::new(Vec::new());
        let mut cache = QUERIES.lock().unwrap_or_else(|e| e.into_inner());
        let (query, names) = match cache.iter().find(|(l, _)| *l == lang) {
            Some((_, c)) => c.clone(),
            None => {
                let query = Query::new(&lang.ts(), &src).expect("bad highlight query");
                let names: std::sync::Arc<[Option<Highlight>]> = query.capture_names().iter().map(|n| classify(lang, n)).collect();
                let c = (std::sync::Arc::new(query), names);
                cache.push((lang, c.clone()));
                c
            }
        };
        drop(cache);
        Self { lang, parser, query, names, preview: None, tree: None, parsed: String::new(), stale: false, generation: 0, hl_cache: Default::default() }
    }

    pub fn lang(&self) -> Lang {
        self.lang
    }

    /// Reparses only what changed since the previous parse (the old tree is edited by the
    /// diff of the two texts, so any kind of change works: several carets, Undo, Replace All,
    /// a reload from disk).
    pub fn parse(&mut self, text: &str) {
        self.parse_within(text, None);
    }

    /// Moves the old tree to the positions of `text` without parsing and leaves it stale: the
    /// parse itself runs elsewhere (`stale_job` / `adopt`). Costs a diff of the two texts.
    pub fn shift(&mut self, text: &str) {
        if self.parsed == text {
            return;
        }
        if let Some(tree) = self.tree.as_mut() {
            tree.edit(&text_edit(&self.parsed, text));
        }
        self.generation += 1;
        self.stale = true;
        self.parsed.clear();
        self.parsed.push_str(text);
    }

    /// The first parse of a long file, done by halves: only `text[..prefix]` is parsed here
    /// (the lines in view on opening, highlighted by [`Self::highlights`]); the whole text
    /// is left stale for a background `parse_full` (`stale_job` / `adopt`). Until then
    /// there is no tree: outline and folds wait for it.
    pub fn preview(&mut self, text: &str, prefix: usize) {
        let prefix = (0..=prefix.min(text.len())).rev().find(|&i| text.is_char_boundary(i)).unwrap_or(0);
        self.preview = self.parser.parse(&text[..prefix], None).map(|t| (prefix, t));
        self.tree = None;
        self.generation += 1;
        self.stale = true;
        self.parsed.clear();
        self.parsed.push_str(text);
    }

    /// Like `parse`, but gives up after `budget`. Error recovery can take seconds in a large
    /// file (an unclosed bracket turns the rest of it into one error). Then the old tree,
    /// edited to the new positions, stays in place: highlights shift with the text but may be
    /// stale around the change, and `is_stale()` is true until a parse completes (for example
    /// `parse_full` on a background thread, handed back through `adopt`).
    pub fn parse_within(&mut self, text: &str, budget: Option<std::time::Duration>) {
        let old = match self.tree.take() {
            Some(mut tree) if !self.parsed.is_empty() || self.stale => {
                if self.parsed == text {
                    self.tree = Some(tree);
                    return;
                }
                tree.edit(&text_edit(&self.parsed, text));
                Some(tree)
            }
            _ => None,
        };
        let parsed = match budget {
            None => self.parser.parse(text, old.as_ref()),
            Some(budget) => {
                let start = std::time::Instant::now();
                let mut cancel = |_: &tree_sitter::ParseState| start.elapsed() > budget;
                let bytes = text.as_bytes();
                let options = tree_sitter::ParseOptions::new().progress_callback(&mut cancel);
                let tree = self.parser.parse_with_options(&mut |i, _| &bytes[i.min(bytes.len())..], old.as_ref(), Some(options));
                // An aborted parse leaves state behind; the next one must start over.
                if tree.is_none() {
                    self.parser.reset();
                }
                tree
            }
        };
        // Out of budget: keep the old tree (if any; the first parse of a large file has none)
        // until a background parse brings a complete one.
        self.stale = parsed.is_none();
        if parsed.is_some() {
            self.preview = None;
        }
        self.tree = parsed.or(old);
        self.generation += 1;
        self.parsed.clear();
        self.parsed.push_str(text);
    }

    /// The last parse ran out of its budget; the tree is the previous one, shifted.
    pub fn is_stale(&self) -> bool {
        self.stale
    }

    /// What a background `parse_full` needs: the current text and tree.
    pub fn stale_job(&self) -> Option<(Lang, String, Option<Tree>)> {
        if !self.stale {
            return None;
        }
        Some((self.lang, self.parsed.clone(), self.tree.clone()))
    }

    /// Installs a tree that `parse_full` built for `text`. If the text changed meanwhile, the
    /// tree is edited to the current text and stays stale (a newer job follows). A tree that
    /// arrives after a complete parse on the UI thread is older than that one and is dropped.
    pub fn adopt(&mut self, text: &str, mut tree: Tree) {
        if !self.stale {
            return;
        }
        if text != self.parsed {
            tree.edit(&text_edit(text, &self.parsed));
        } else {
            self.stale = false;
        }
        self.preview = None;
        self.tree = Some(tree);
        self.generation += 1;
    }

    pub fn tree(&self) -> Option<&Tree> {
        self.tree.as_ref()
    }

    /// Drops the tree and everything derived from it (the copy of the parsed text, cached
    /// highlights, the parser's scratch memory) for a file nobody looks at; the next
    /// [`Self::parse`] parses the text again from scratch. Returns about how many bytes went.
    pub fn unload(&mut self) -> usize {
        let freed = self.retained_bytes();
        self.tree = None;
        self.preview = None;
        self.parsed = String::new();
        self.stale = false;
        self.generation += 1;
        *self.hl_cache.borrow_mut() = Default::default();
        self.parser.reset();
        freed
    }

    /// Whether there is a tree (or a preview of one) to unload.
    pub fn is_loaded(&self) -> bool {
        self.tree.is_some() || self.preview.is_some() || !self.parsed.is_empty()
    }

    /// A rough size of what [`Self::unload`] frees: the parsed text's copy and the tree,
    /// which tree-sitter does not report (about three times the text in practice).
    pub fn retained_bytes(&self) -> usize {
        let text = self.parsed.capacity();
        let tree = if self.tree.is_some() || self.preview.is_some() { self.parsed.len() * 3 } else { 0 };
        let hl: usize = self.hl_cache.borrow().1.iter().map(|(_, s)| s.capacity() * std::mem::size_of::<Span>()).sum();
        text + tree + hl
    }

    /// Spans intersecting `bytes`, non-overlapping and sorted. Innermost capture wins.
    pub fn highlights(&self, text: &str, bytes: Range<usize>) -> Vec<Span> {
        const KEEP: usize = 8;
        let key = (bytes.clone(), text.len());
        {
            let c = self.hl_cache.borrow();
            if c.0 == self.generation {
                if let Some((_, v)) = c.1.iter().find(|(k, _)| *k == key) {
                    return v.clone();
                }
            }
        }
        let v = self.highlights_uncached(text, bytes);
        let mut c = self.hl_cache.borrow_mut();
        if c.0 != self.generation {
            *c = (self.generation, Vec::new());
        }
        if c.1.len() >= KEEP {
            c.1.remove(0);
        }
        c.1.push((key, v.clone()));
        v
    }

    fn highlights_uncached(&self, text: &str, bytes: Range<usize>) -> Vec<Span> {
        let (tree, bytes) = match (&self.tree, &self.preview) {
            (Some(t), _) => (t, bytes),
            // Only the previewed prefix has a tree yet.
            (None, Some((n, t))) if bytes.start < *n => (t, bytes.start..bytes.end.min(*n)),
            _ => return Vec::new(),
        };
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(bytes.clone());
        let mut raw: Vec<(Range<usize>, usize, Highlight)> = Vec::new();
        let mut it = cursor.captures(&self.query, tree.root_node(), text.as_bytes());
        while let Some((m, idx)) = it.next() {
            let cap = m.captures[*idx];
            if let Some(kind) = self.names[cap.index as usize] {
                let r = cap.node.byte_range();
                raw.push((r, m.pattern_index, kind));
            }
        }
        if raw.is_empty() && self.lang != Lang::Html {
            return Vec::new();
        }
        // Paint: larger nodes first, then smaller ones on top. Among equal ranges the earliest
        // pattern wins (painted last), matching tree-sitter-highlight precedence.
        // More specific kinds beat generic ones on the same node regardless of query order.
        // Data languages (JSON, YAML): a key is a string too, and the key color wins.
        let keys_win = self.lang != Lang::Python;
        let specificity = |k: Highlight| -> u8 {
            use Highlight::*;
            match k {
                SelfParam | FunctionBuiltin | ConstantBuiltin | Escape | Call | FStringBrace => 2,
                KeywordArg => 2,
                Method | Decorator | Keyword => 1,
                Property if keys_win => 1,
                _ => 0,
            }
        };
        raw.sort_by(|a, b| (b.0.len()).cmp(&a.0.len()).then_with(|| specificity(a.2).cmp(&specificity(b.2))).then_with(|| b.1.cmp(&a.1)));
        let lo = bytes.start;
        let hi = bytes.end.min(text.len());
        if hi <= lo {
            return Vec::new();
        }
        let mut paint: Vec<Option<Highlight>> = vec![None; hi - lo];
        for (r, _, k) in raw {
            let s = r.start.max(lo);
            let e = r.end.min(hi);
            if s >= e {
                continue; // a capture of a match that only partly overlaps the range
            }
            for p in &mut paint[s.saturating_sub(lo)..e.saturating_sub(lo)] {
                *p = Some(k);
            }
        }
        if self.lang == Lang::Html && text.contains('{') {
            template_tags::paint(text, lo, &mut paint);
        }
        let mut out: Vec<Span> = Vec::new();
        let mut i = 0;
        while i < paint.len() {
            if let Some(k) = paint[i] {
                let st = i;
                while i < paint.len() && paint[i] == Some(k) {
                    i += 1;
                }
                out.push(Span { range: lo + st..lo + i, kind: k });
            } else {
                i += 1;
            }
        }
        out
    }

    /// Where the bracketed expression that `byte` continues was opened, when that is before
    /// `line_start` (the line holding `byte` continues an expression from an earlier line: its
    /// indentation is not a block's). The outermost such bracket's start byte.
    pub fn continuation_start(&self, byte: usize, line_start: usize) -> Option<usize> {
        let tree = self.tree.as_ref()?;
        let mut node = tree.root_node().descendant_for_byte_range(byte, byte)?;
        let mut found = None;
        loop {
            if node.start_byte() < line_start && node.child(0).is_some_and(|c| matches!(c.kind(), "(" | "[" | "{")) {
                found = Some(node.start_byte());
            }
            match node.parent() {
                Some(p) => node = p,
                None => break,
            }
        }
        found
    }

    /// The bracket at `byte` and its partner, from the tree (brackets in strings and comments
    /// are not tokens, so they never match). Byte ranges: (this one, the other one).
    pub fn bracket_pair(&self, byte: usize) -> Option<(Range<usize>, Range<usize>)> {
        let tree = self.tree.as_ref()?;
        let leaf = tree.root_node().descendant_for_byte_range(byte, byte + 1)?;
        if leaf.child_count() != 0 || leaf.start_byte() != byte {
            return None;
        }
        let close_of = |k: &str| match k {
            "(" => Some(")"),
            "[" => Some("]"),
            "{" => Some("}"),
            "${" | "#{" => Some("}"),
            _ => None,
        };
        let open_of = |k: &str| match k {
            ")" => Some("("),
            "]" => Some("["),
            "}" => Some("{"),
            _ => None,
        };
        let kind = leaf.kind();
        if close_of(kind).is_none() && open_of(kind).is_none() {
            return None;
        }
        let parent = leaf.parent()?;
        let mut c = parent.walk();
        let kids: Vec<_> = parent.children(&mut c).collect();
        let at = kids.iter().position(|k| k.id() == leaf.id())?;
        if let Some(close) = close_of(kind) {
            // The nearest unmatched closer after it among the siblings.
            let mut depth = 0;
            for k in &kids[at + 1..] {
                if k.kind() == kind {
                    depth += 1;
                } else if k.kind() == close {
                    if depth == 0 {
                        return Some((leaf.byte_range(), k.byte_range()));
                    }
                    depth -= 1;
                }
            }
        } else if let Some(open) = open_of(kind) {
            let mut depth = 0;
            for k in kids[..at].iter().rev() {
                if k.kind() == kind {
                    depth += 1;
                } else if k.kind() == open || (open == "{" && matches!(k.kind(), "${" | "#{")) {
                    if depth == 0 {
                        return Some((leaf.byte_range(), k.byte_range()));
                    }
                    depth -= 1;
                }
            }
        }
        None
    }

    /// Extend Selection: the smallest node that strictly contains `bytes` (byte range); as in
    /// PyCharm, the inside of brackets comes before the brackets (`a, b` then `(a, b)`).
    pub fn enclosing_range(&self, bytes: Range<usize>) -> Option<Range<usize>> {
        let tree = self.tree.as_ref()?;
        let mut node = tree.root_node().descendant_for_byte_range(bytes.start, bytes.end)?;
        let within = |r: &Range<usize>| r.start <= bytes.start && bytes.end <= r.end && *r != bytes;
        loop {
            let r = node.byte_range();
            if within(&r) {
                let n = node.child_count();
                let (open, close) = (node.child(0), n.checked_sub(1).and_then(|i| node.child(i as _)));
                if let (Some(o), Some(c), true) = (open, close, n >= 3) {
                    let inner =
                        node.child(1).map(|f| f.start_byte()).unwrap_or(o.end_byte())..node.child((n - 2) as _).map(|l| l.end_byte()).unwrap_or(c.start_byte());
                    if matches!(o.kind(), "(" | "[" | "{") && matches!(c.kind(), ")" | "]" | "}") && within(&inner) {
                        return Some(inner);
                    }
                }
                return Some(r);
            }
            node = node.parent()?;
        }
    }

    /// The identifier token covering `byte` (for highlighting its other occurrences).
    pub fn identifier_at(&self, byte: usize) -> Option<Range<usize>> {
        identifier_at_of(self.tree.as_ref()?, byte)
    }

    /// Whether the token at `byte` is an identifier of the same kind family (used to skip
    /// matches inside strings and comments).
    pub fn is_identifier(&self, range: Range<usize>) -> bool {
        self.identifier_at(range.start).is_some_and(|r| r == range)
    }

    /// Foldable regions as (first line, last line), sorted by first line: definitions,
    /// compound statements, multi-line literals and argument lists, import groups.
    pub fn fold_ranges(&self) -> Vec<(usize, usize)> {
        self.tree.as_ref().map(|t| fold_ranges_of(self.lang, t)).unwrap_or_default()
    }

    /// Top-level and nested classes/functions for the Structure tool window (Alt+7).
    ///
    /// It runs on every edit (sticky lines, breadcrumbs), so it walks with one cursor and, in
    /// Python, descends only into statements that can hold a definition: expressions, strings
    /// and argument lists, most of the tree's nodes, are skipped.
    pub fn outline(&self, text: &str) -> Vec<OutlineItem> {
        match &self.tree {
            Some(tree) => outline_of(tree, self.lang, text),
            None => Vec::new(),
        }
    }

    /// The outline of the current tree, to compute off the UI thread: a copy of the tree
    /// (cheap, shared nodes) with the text it was parsed from. `None` without a tree.
    pub fn outline_job(&self) -> Option<OutlineJob> {
        Some(OutlineJob { tree: self.tree.clone()?, lang: self.lang })
    }
}

/// [`SyntaxTree::outline`] of a tree copy, for a background thread.
pub struct OutlineJob {
    tree: Tree,
    lang: Lang,
}

impl OutlineJob {
    /// `text` has to be the text the tree was parsed from.
    pub fn run(&self, text: &str) -> Vec<OutlineItem> {
        outline_of(&self.tree, self.lang, text)
    }
}

fn outline_of(tree: &Tree, lang: Lang, text: &str) -> Vec<OutlineItem> {
    {
        let mut out = Vec::new();
        let python = lang == Lang::Python;
        if !python && !lang.is_js() {
            return out;
        }
        let mut cur = tree.walk();
        // The definition depth of the node under the cursor, one entry per level.
        let mut depths: Vec<usize> = vec![0];
        loop {
            let node = cur.node();
            let depth = depths.last().copied().unwrap_or(0);
            let kind = if python {
                match node.kind() {
                    "class_definition" => Some(OutlineKind::Class),
                    "function_definition" => Some(if depth > 0 { OutlineKind::Method } else { OutlineKind::Function }),
                    _ => None,
                }
            } else {
                js_outline_kind(node, depth)
            };
            if let (Some(kind), Some(name)) = (kind, node.child_by_field_name("name")) {
                out.push(OutlineItem {
                    name: text[name.byte_range()].to_string(),
                    kind,
                    depth,
                    byte: name.start_byte(),
                    line: name.start_position().row,
                    end_line: node.end_position().row,
                });
            }
            let child_depth = if kind.is_some() { depth + 1 } else { depth };
            let descend = if python { kind.is_some() || PY_DEF_CONTAINERS.contains(&node.kind()) } else { !JS_LEAVES.contains(&node.kind()) };
            if descend && cur.goto_first_child() {
                depths.push(child_depth);
                continue;
            }
            while !cur.goto_next_sibling() {
                if !cur.goto_parent() {
                    return out;
                }
                depths.pop();
            }
        }
    }
}

impl SyntaxTree {
    /// Module-level assignments (`NAME = ...`, `x: int = ...`, `a, b = ...`), each name once,
    /// for Go to Symbol (PyCharm lists module variables and constants there too). In JS / TS:
    /// top-level `const` / `let` / `var` names (exported or not) that are not functions.
    pub fn module_variables(&self, text: &str) -> Vec<OutlineItem> {
        let mut out: Vec<OutlineItem> = Vec::new();
        let Some(tree) = &self.tree else { return out };
        let root = tree.root_node();
        if self.lang.is_js() {
            let mut c = root.walk();
            for st in root.children(&mut c) {
                let decl = if st.kind() == "export_statement" { st.child_by_field_name("declaration") } else { Some(st) };
                let Some(decl) = decl.filter(|d| matches!(d.kind(), "lexical_declaration" | "variable_declaration")) else { continue };
                let mut dc = decl.walk();
                for v in decl.named_children(&mut dc).filter(|n| n.kind() == "variable_declarator") {
                    let is_fn = v.child_by_field_name("value").is_some_and(|x| JS_FUNCTION_VALUES.contains(&x.kind()));
                    let Some(n) = v.child_by_field_name("name").filter(|n| n.kind() == "identifier") else { continue };
                    if is_fn {
                        continue;
                    }
                    out.push(OutlineItem {
                        name: text[n.byte_range()].to_string(),
                        kind: OutlineKind::Variable,
                        depth: 0,
                        byte: n.start_byte(),
                        line: n.start_position().row,
                        end_line: st.end_position().row,
                    });
                }
            }
            return out;
        }
        let mut c = root.walk();
        for st in root.children(&mut c).filter(|n| n.kind() == "expression_statement") {
            let Some(a) = st.named_child(0).filter(|a| a.kind() == "assignment") else { continue };
            let Some(left) = a.child_by_field_name("left") else { continue };
            let mut names = Vec::new();
            if left.kind() == "identifier" {
                names.push(left);
            } else if matches!(left.kind(), "pattern_list" | "tuple_pattern") {
                let mut lc = left.walk();
                names.extend(left.named_children(&mut lc).filter(|n| n.kind() == "identifier"));
            }
            for n in names {
                let name = &text[n.byte_range()];
                if name == "__all__" || out.iter().any(|o| o.name == name) {
                    continue;
                }
                out.push(OutlineItem {
                    name: name.to_string(),
                    kind: OutlineKind::Variable,
                    depth: 0,
                    byte: n.start_byte(),
                    line: n.start_position().row,
                    end_line: st.end_position().row,
                });
            }
        }
        out
    }
}

/// Values that make a JS `const name = …` a function in Structure.
const JS_FUNCTION_VALUES: &[&str] = &["arrow_function", "function_expression", "function", "generator_function"];

/// JS / TS nodes the outline does not look into: no definition is listed inside them.
const JS_LEAVES: &[&str] = &["string", "template_string", "comment", "regex", "jsx_text", "type_annotation", "import_statement", "number"];

/// What a JS / TS node is in Structure, if anything: classes, interfaces, enums, functions,
/// methods, and `const f = () => …` (in a class, `handle = () => …`).
fn js_outline_kind(node: tree_sitter::Node, depth: usize) -> Option<OutlineKind> {
    let func = |d: usize| if d > 0 { OutlineKind::Method } else { OutlineKind::Function };
    match node.kind() {
        "class_declaration" | "abstract_class_declaration" | "interface_declaration" | "enum_declaration" => Some(OutlineKind::Class),
        "function_declaration" | "generator_function_declaration" => Some(func(depth)),
        "method_definition" | "method_signature" | "abstract_method_signature" => Some(OutlineKind::Method),
        "variable_declarator" | "public_field_definition" => {
            let value = node.child_by_field_name("value")?;
            JS_FUNCTION_VALUES.contains(&value.kind()).then(|| if node.kind() == "public_field_definition" { OutlineKind::Method } else { func(depth) })
        }
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutlineKind {
    Class,
    Function,
    Method,
    /// A module-level variable or constant (Go to Symbol only; not in `outline`).
    Variable,
}

#[derive(Clone, Debug)]
pub struct OutlineItem {
    pub name: String,
    pub kind: OutlineKind,
    pub depth: usize,
    pub byte: usize,
    pub line: usize,
    /// Last line of the whole definition (body included).
    pub end_line: usize,
}

/// The byte ranges of prose in a tree: comments and the text of string literals (not the
/// quotes, not f-string replacement fields), in document order. What spell checking reads.
pub fn prose_ranges(tree: &Tree) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut c = tree.walk();
    'walk: loop {
        let n = c.node();
        let k = n.kind();
        let prose = k.contains("comment") || matches!(k, "string_content" | "string_fragment" | "string_value");
        if prose {
            out.push(n.byte_range());
        } else if c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                break 'walk;
            }
        }
    }
    out
}

/// [`SyntaxTree::identifier_at`] on a copy of the tree.
pub fn identifier_at_of(tree: &Tree, byte: usize) -> Option<Range<usize>> {
    let leaf = tree.root_node().descendant_for_byte_range(byte, byte)?;
    let k = leaf.kind();
    (leaf.child_count() == 0 && (k.contains("identifier") || matches!(k, "bare_key" | "variable_name" | "tag_name" | "property_name" | "class_name")))
        .then(|| leaf.byte_range())
}

/// Foldable regions of `tree` (see `SyntaxTree::fold_ranges`); usable on a background thread.
pub fn fold_ranges_of(lang: Lang, tree: &Tree) -> Vec<(usize, usize)> {
    let foldable = |k: &str| -> bool {
        match lang {
            Lang::Python => matches!(
                k,
                "class_definition"
                    | "function_definition"
                    | "if_statement"
                    | "for_statement"
                    | "while_statement"
                    | "try_statement"
                    | "with_statement"
                    | "match_statement"
                    | "elif_clause"
                    | "else_clause"
                    | "except_clause"
                    | "finally_clause"
                    | "case_clause"
                    | "dictionary"
                    | "list"
                    | "tuple"
                    | "set"
                    | "argument_list"
                    | "parameters"
                    | "string"
                    | "list_comprehension"
                    | "dictionary_comprehension"
                    | "parenthesized_expression"
            ),
            Lang::Markdown => matches!(k, "section" | "fenced_code_block" | "list"),
            Lang::Yaml => matches!(k, "block_mapping_pair" | "block_sequence_item" | "flow_mapping" | "flow_sequence"),
            Lang::Toml => matches!(k, "table" | "table_array_element" | "inline_table" | "array"),
            Lang::Html => matches!(k, "element" | "script_element" | "style_element" | "comment"),
            _ => matches!(
                k,
                "object"
                    | "array"
                    | "statement_block"
                    | "class_body"
                    | "block"
                    | "rule_set"
                    | "arguments"
                    | "formal_parameters"
                    | "object_type"
                    | "interface_body"
                    | "enum_body"
                    | "switch_body"
                    | "template_string"
                    | "comment"
                    | "jsx_element"
                    | "compound_statement"
                    | "do_group"
                    | "declaration_list"
                    | "keyframe_block_list"
                    | "parenthesized_expression"
            ),
        }
    };
    let mut out = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        let (a, mut z) = (node.start_position().row, node.end_position().row);
        // A node ending at column 0 really ends on the line before.
        if node.end_position().column == 0 && z > a {
            z -= 1;
        }
        if z > a && foldable(node.kind()) {
            out.push((a, z));
        }
        let mut c = node.walk();
        let kids: Vec<_> = node.children(&mut c).collect();
        // Python: runs of import statements fold together.
        if lang == Lang::Python {
            let mut i = 0;
            while i < kids.len() {
                let is_import = |k: &tree_sitter::Node| matches!(k.kind(), "import_statement" | "import_from_statement" | "future_import_statement");
                if is_import(&kids[i]) {
                    let st = i;
                    while i + 1 < kids.len() && is_import(&kids[i + 1]) {
                        i += 1;
                    }
                    let (a, z) = (kids[st].start_position().row, kids[i].end_position().row);
                    if z > a {
                        out.push((a, z));
                    }
                }
                i += 1;
            }
        }
        if z > a || node.parent().is_none() {
            stack.extend(kids.into_iter().filter(|k| k.end_position().row > k.start_position().row));
        }
    }
    out.sort();
    out.dedup_by_key(|r| r.0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "import os\n\n@dataclass\nclass User:\n    def name(self) -> str:\n        # hi\n        return \"x\" + str(42)\n";

    #[test]
    fn builtin_types_in_annotations() {
        let src = "total: set[int] = 0\ndef f(a: str | None, b: int | float | None) -> dict[str, list[bytes]]:\n    pass\nset_x: User = 1\n";
        let mut s = SyntaxTree::new(Lang::Python);
        s.parse(src);
        let spans = s.highlights(src, 0..src.len());
        let kind_at = |at: usize| spans.iter().find(|sp| sp.range.contains(&at)).map(|sp| sp.kind);
        for needle in ["set[", "int]", "str |", "int |", "float", "dict[", "list[", "bytes"] {
            assert_eq!(kind_at(src.find(needle).unwrap()), Some(Highlight::FunctionBuiltin), "{needle}");
        }
        assert_ne!(kind_at(src.find("User").unwrap()), Some(Highlight::FunctionBuiltin));
        assert_ne!(kind_at(src.find("total").unwrap()), Some(Highlight::FunctionBuiltin));
    }

    #[test]
    fn highlights_python() {
        let mut s = SyntaxTree::new(Lang::Python);
        s.parse(SRC);
        let spans = s.highlights(SRC, 0..SRC.len());
        let kind_of = |needle: &str| {
            let at = SRC.find(needle).unwrap();
            spans.iter().find(|sp| sp.range.contains(&at)).map(|sp| sp.kind)
        };
        assert_eq!(kind_of("import"), Some(Highlight::Keyword));
        assert_eq!(kind_of("class User"), Some(Highlight::Keyword));
        assert_eq!(kind_of("@dataclass"), Some(Highlight::Decorator));
        assert_eq!(kind_of("# hi"), Some(Highlight::Comment));
        assert_eq!(kind_of("\"x\""), Some(Highlight::String));
        assert_eq!(kind_of("42"), Some(Highlight::Number));
        assert_eq!(kind_of("self"), Some(Highlight::SelfParam));
        assert_eq!(kind_of("str(42)"), Some(Highlight::FunctionBuiltin));
        assert_eq!(kind_of("name(self)"), Some(Highlight::Function));
        // Non-overlapping and sorted.
        for w in spans.windows(2) {
            assert!(w[0].range.end <= w[1].range.start);
        }
    }

    #[test]
    fn python_like_pycharm() {
        let src = "u = User(name=f\"{a.b}\")\nu.save(1)\nx = (1,\n     2)\n";
        let mut s = SyntaxTree::new(Lang::Python);
        s.parse(src);
        let spans = s.highlights(src, 0..src.len());
        let kind_of = |needle: &str| {
            let at = src.find(needle).unwrap();
            spans.iter().find(|sp| sp.range.contains(&at)).map(|sp| sp.kind)
        };
        assert_eq!(kind_of("User"), Some(Highlight::Call));
        assert_eq!(kind_of("name="), Some(Highlight::KeywordArg));
        assert_eq!(kind_of("{a"), Some(Highlight::FStringBrace));
        assert!(matches!(kind_of("b}"), None | Some(Highlight::Punctuation)), "an attribute keeps the text color");
        assert_eq!(kind_of("save"), Some(Highlight::Call));
        let second = src.find("     2").unwrap();
        assert_eq!(s.continuation_start(second + 5, second), Some(src.find("(1,").unwrap()));
        assert_eq!(s.continuation_start(src.find("u.save").unwrap(), src.find("u.save").unwrap()), None);
    }

    #[test]
    fn other_languages() {
        let cases: &[(&str, &str, &str, Highlight)] = &[
            ("a.json", "{\"name\": true, \"n\": 1}", "\"name\"", Highlight::Property),
            ("a.json", "{\"name\": true, \"n\": 1}", "true", Highlight::ConstantBuiltin),
            (
                "pyproject.toml",
                "[project]
name = \"x\" # c
",
                "name",
                Highlight::Property,
            ),
            (
                "pyproject.toml",
                "[project]
name = \"x\" # c
",
                "\"x\"",
                Highlight::String,
            ),
            (
                "ci.yml",
                "jobs:
  test: 1 # c
",
                "jobs",
                Highlight::Property,
            ),
            (
                "ci.yml",
                "jobs:
  test: 1 # c
",
                "# c",
                Highlight::Comment,
            ),
            (
                "README.md",
                "# Title

```py
x
```
",
                "Title",
                Highlight::Keyword,
            ),
            ("index.html", "<div class=\"a\">hi</div>", "div", Highlight::Keyword),
            ("index.html", "<div class=\"a\">hi</div>", "class", Highlight::Property),
            ("t.html", "{% extends \"base.html\" %}<a href=\"{% url 'polls:detail' q.id %}\">{{ q.text|upper }}</a>{# note #}", "{%", Highlight::Keyword),
            ("t.html", "{% extends \"base.html\" %}<a href=\"{% url 'polls:detail' q.id %}\">{{ q.text|upper }}</a>{# note #}", "extends", Highlight::Keyword),
            ("t.html", "{% extends \"base.html\" %}<a href=\"{% url 'polls:detail' q.id %}\">{{ q.text|upper }}</a>{# note #}", "base.html", Highlight::String),
            ("t.html", "{% extends \"base.html\" %}<a href=\"{% url 'polls:detail' q.id %}\">{{ q.text|upper }}</a>{# note #}", "url", Highlight::Keyword),
            (
                "t.html",
                "{% extends \"base.html\" %}<a href=\"{% url 'polls:detail' q.id %}\">{{ q.text|upper }}</a>{# note #}",
                "polls:detail",
                Highlight::String,
            ),
            ("t.html", "{% extends \"base.html\" %}<a href=\"{% url 'polls:detail' q.id %}\">{{ q.text|upper }}</a>{# note #}", "upper", Highlight::Function),
            ("t.html", "{% extends \"base.html\" %}<a href=\"{% url 'polls:detail' q.id %}\">{{ q.text|upper }}</a>{# note #}", "note", Highlight::Comment),
            ("t.html", "{% extends \"base.html\" %}<a href=\"{% url 'polls:detail' q.id %}\">{{ q.text|upper }}</a>{# note #}", "}}", Highlight::Keyword),
            ("s.css", ".a { color: red; }", "color", Highlight::Property),
            (
                "app.js",
                "const x = 'a'; // c
foo(1);",
                "const",
                Highlight::Keyword,
            ),
            (
                "app.js",
                "const x = 'a'; // c
foo(1);",
                "'a'",
                Highlight::String,
            ),
            ("app.ts", "interface A { b: number }", "interface", Highlight::Keyword),
            ("app.tsx", "const a = <div>x</div>;", "const", Highlight::Keyword),
            (
                "run.sh",
                "echo \"hi\" # c
",
                "# c",
                Highlight::Comment,
            ),
        ];
        for (file, src, needle, want) in cases {
            let lang = Lang::from_path(Path::new(file)).unwrap();
            let mut s = SyntaxTree::new(lang);
            s.parse(src);
            let spans = s.highlights(src, 0..src.len());
            let at = src.find(needle).unwrap();
            let got = spans.iter().find(|sp| sp.range.contains(&at)).map(|sp| sp.kind);
            assert_eq!(got, Some(*want), "{file}: {needle} in {spans:?}");
        }
    }

    #[test]
    fn brackets_and_identifiers() {
        let src = "x = f(a, (b), \")\")[0]
";
        let mut s = SyntaxTree::new(Lang::Python);
        s.parse(src);
        let open = src.find('(').unwrap();
        let (_, other) = s.bracket_pair(open).unwrap();
        assert_eq!(&src[other.clone()], ")");
        assert_eq!(other.start, src.find(")[").unwrap());
        assert_eq!(s.bracket_pair(other.start).unwrap().1.start, open);
        // The ")" inside the string is not a bracket.
        assert!(s.bracket_pair(src.find("\")\"").unwrap() + 1).is_none());
        let a = src.find('a').unwrap();
        assert_eq!(s.identifier_at(a), Some(a..a + 1));
        assert_eq!(s.identifier_at(src.find('"').unwrap() + 1), None);
    }

    #[test]
    fn extend_selection_ranges() {
        let src = "x = f(a + b, 2)
";
        let mut s = SyntaxTree::new(Lang::Python);
        s.parse(src);
        let a = src.find('a').unwrap();
        let mut r = a..a + 1;
        let mut seen = Vec::new();
        while let Some(n) = s.enclosing_range(r.clone()) {
            seen.push(src[n.clone()].to_string());
            r = n;
        }
        assert_eq!(seen[0], "a + b");
        assert_eq!(seen[1..3], ["a + b, 2", "(a + b, 2)"], "{seen:?}");
        assert!(seen.contains(&"f(a + b, 2)".to_string()), "{seen:?}");
    }

    #[test]
    fn folds() {
        let src = "import os
import sys

class A:
    def f(self):
        x = [
            1,
        ]
        return x
";
        let mut s = SyntaxTree::new(Lang::Python);
        s.parse(src);
        let f = s.fold_ranges();
        assert!(f.contains(&(0, 1)), "{f:?}");
        assert!(f.contains(&(3, 8)), "{f:?}");
        assert!(f.contains(&(4, 8)), "{f:?}");
        assert!(f.contains(&(5, 7)), "{f:?}");
    }

    #[test]
    fn outline() {
        let mut s = SyntaxTree::new(Lang::Python);
        s.parse(SRC);
        let o = s.outline(SRC);
        assert_eq!(o.len(), 2);
        assert_eq!((o[0].name.as_str(), o[0].kind), ("User", OutlineKind::Class));
        assert_eq!((o[1].name.as_str(), o[1].kind, o[1].depth), ("name", OutlineKind::Method, 1));
    }

    /// The pruned walk finds what a walk over every node finds, in the same order.
    #[test]
    fn outline_matches_full_walk() {
        fn full(s: &SyntaxTree, text: &str) -> Vec<(String, usize, usize)> {
            let mut out = Vec::new();
            let mut stack = vec![(s.tree.as_ref().unwrap().root_node(), 0usize)];
            while let Some((node, depth)) = stack.pop() {
                let def = matches!(node.kind(), "class_definition" | "function_definition");
                if def {
                    if let Some(n) = node.child_by_field_name("name") {
                        out.push((text[n.byte_range()].to_string(), depth, n.start_position().row));
                    }
                }
                let mut c = node.walk();
                let ch: Vec<_> = node.children(&mut c).collect();
                for k in ch.into_iter().rev() {
                    stack.push((k, depth + def as usize));
                }
            }
            out
        }
        let src = "import os\n\
@dec\nclass A(B):\n    x = [1, 2]\n    def f(self):\n        def inner():\n            pass\n        return lambda: 1\n\
if os.name:\n    def g(): pass\nelif x:\n    class C: pass\nelse:\n    def h(): ...\n\
try:\n    def t(): pass\nexcept E:\n    def e(): pass\nfinally:\n    def fi(): pass\n\
with open(p) as f:\n    def w(): pass\nfor i in r:\n    def lo(): pass\nwhile 1:\n    def wh(): pass\n\
match v:\n    case 1:\n        def m(): pass\n\
def broken(:\n    def after(): pass\n";
        let mut s = SyntaxTree::new(Lang::Python);
        s.parse(src);
        let got: Vec<_> = s.outline(src).into_iter().map(|o| (o.name, o.depth, o.line)).collect();
        assert_eq!(got, full(&s, src));
        assert!(got.len() >= 14, "{got:?}");
    }
}

/// The single edit that turns `old` into `new`: the common prefix and suffix stay, the
/// middle changed. Byte offsets; rows and columns as tree-sitter counts them.
fn text_edit(old: &str, new: &str) -> InputEdit {
    let (o, n) = (old.as_bytes(), new.as_bytes());
    // Runs on every edit over the whole text: slices are compared a block at a time and
    // newlines counted with memchr, then only the changed middle is looked at byte by byte.
    let mut prefix = common_prefix(o, n);
    // Keep the edit on character boundaries.
    while prefix > 0 && !(old.is_char_boundary(prefix) && new.is_char_boundary(prefix)) {
        prefix -= 1;
    }
    let max_suffix = o.len().min(n.len()) - prefix;
    let mut suffix = common_suffix(&o[prefix..], &n[prefix..]).min(max_suffix);
    while suffix > 0 && !(old.is_char_boundary(o.len() - suffix) && new.is_char_boundary(n.len() - suffix)) {
        suffix -= 1;
    }
    let (old_end, new_end) = (o.len() - suffix, n.len() - suffix);
    let lines = |s: &[u8]| memchr::memchr_iter(b'\n', s).count();
    let column = |s: &[u8], at: usize| at - memchr::memrchr(b'\n', &s[..at]).map_or(0, |p| p + 1);
    let row = lines(&n[..prefix]);
    InputEdit {
        start_byte: prefix,
        old_end_byte: old_end,
        new_end_byte: new_end,
        start_position: Point { row, column: column(n, prefix) },
        old_end_position: Point { row: row + lines(&o[prefix..old_end]), column: column(o, old_end) },
        new_end_position: Point { row: row + lines(&n[prefix..new_end]), column: column(n, new_end) },
    }
}

/// Length of the common prefix of `a` and `b`.
fn common_prefix(a: &[u8], b: &[u8]) -> usize {
    const BLOCK: usize = 64;
    let len = a.len().min(b.len());
    let mut i = 0;
    while i + BLOCK <= len && a[i..i + BLOCK] == b[i..i + BLOCK] {
        i += BLOCK;
    }
    while i < len && a[i] == b[i] {
        i += 1;
    }
    i
}

/// Length of the common suffix of `a` and `b`.
fn common_suffix(a: &[u8], b: &[u8]) -> usize {
    const BLOCK: usize = 64;
    let len = a.len().min(b.len());
    let (ea, eb) = (a.len(), b.len());
    let mut i = 0;
    while i + BLOCK <= len && a[ea - i - BLOCK..ea - i] == b[eb - i - BLOCK..eb - i] {
        i += BLOCK;
    }
    while i < len && a[ea - i - 1] == b[eb - i - 1] {
        i += 1;
    }
    i
}

#[cfg(test)]
mod text_edit_tests {
    use super::*;

    /// The block-wise version gives the edit the byte-by-byte one gave.
    #[test]
    fn matches_the_bytewise_edit() {
        fn slow(old: &str, new: &str) -> InputEdit {
            let (o, n) = (old.as_bytes(), new.as_bytes());
            let mut prefix = o.iter().zip(n).take_while(|(a, b)| a == b).count();
            while prefix > 0 && !(old.is_char_boundary(prefix) && new.is_char_boundary(prefix)) {
                prefix -= 1;
            }
            let max_suffix = o.len().min(n.len()) - prefix;
            let mut suffix = o.iter().rev().zip(n.iter().rev()).take(max_suffix).take_while(|(a, b)| a == b).count();
            while suffix > 0 && !(old.is_char_boundary(o.len() - suffix) && new.is_char_boundary(n.len() - suffix)) {
                suffix -= 1;
            }
            let point = |s: &[u8], at: usize| {
                let row = s[..at].iter().filter(|&&c| c == b'\n').count();
                let col = at - s[..at].iter().rposition(|&c| c == b'\n').map_or(0, |p| p + 1);
                Point { row, column: col }
            };
            InputEdit {
                start_byte: prefix,
                old_end_byte: o.len() - suffix,
                new_end_byte: n.len() - suffix,
                start_position: point(n, prefix),
                old_end_position: point(o, o.len() - suffix),
                new_end_position: point(n, n.len() - suffix),
            }
        }
        let long: String = (0..300).map(|i| format!("line {i} = ({i}, 'é')\n")).collect();
        let mut cases: Vec<(String, String)> = vec![
            (String::new(), String::new()),
            ("a".into(), "ab".into()),
            ("ab".into(), "a".into()),
            ("aaaa".into(), "aa".into()),
            ("x\ny\n".into(), "x\nzy\n".into()),
            ("é".into(), "è".into()),
            ("ab\ncd".into(), "\n".into()),
        ];
        for at in [0, 1, 63, 64, 65, 500, long.len() / 2, long.len() - 1] {
            let at = (0..=at).rev().find(|&i| long.is_char_boundary(i)).unwrap();
            let mut ins = long.clone();
            ins.insert_str(at, "new\ntext");
            cases.push((long.clone(), ins.clone()));
            cases.push((ins, long.clone()));
            let mut del = long.clone();
            let end = (at + 70).min(long.len());
            let end = (end..=long.len()).find(|&i| long.is_char_boundary(i)).unwrap();
            del.replace_range(at..end, "");
            cases.push((long.clone(), del));
        }
        for (a, b) in &cases {
            let (x, y) = (text_edit(a, b), slow(a, b));
            assert_eq!(
                (x.start_byte, x.old_end_byte, x.new_end_byte, x.start_position, x.old_end_position, x.new_end_position),
                (y.start_byte, y.old_end_byte, y.new_end_byte, y.start_position, y.old_end_position, y.new_end_position),
                "{a:?} -> {b:?}"
            );
        }
    }
}

#[cfg(test)]
mod template_tag_tests {
    use super::*;

    /// Plain names inside a tag lose the HTML string color of the attribute around it.
    #[test]
    fn names_in_tags_are_plain() {
        let src = "<a href=\"{{ q.text }}\">x</a>";
        let mut s = SyntaxTree::new(Lang::Html);
        s.parse(src);
        let spans = s.highlights(src, 0..src.len());
        let at = src.find("text").unwrap();
        assert_eq!(spans.iter().find(|sp| sp.range.contains(&at)).map(|sp| sp.kind), None, "{spans:?}");
    }
}

#[cfg(test)]
mod incremental_tests {
    use super::*;

    #[test]
    fn incremental_parse_any_change_matches_full() {
        // Whatever made the change (several carets, Undo of a big block, Replace All, a reload
        // from disk), the parser sees old text -> new text and one InputEdit over the span
        // between the first and last difference. Tree and highlights must equal a full parse.
        let base: String = (0..300).map(|i| format!("def f{i}(a, b=1):\n    \"\"\"Doc {i}.\"\"\"\n    return a + b  # c{i}\n\n")).collect();
        let check = |inc: &mut SyntaxTree, text: &str| {
            inc.parse(text);
            let mut full = SyntaxTree::new(Lang::Python);
            full.parse(text);
            assert_eq!(inc.tree().unwrap().root_node().to_sexp(), full.tree().unwrap().root_node().to_sexp());
            assert_eq!(inc.highlights(text, 0..text.len()), full.highlights(text, 0..text.len()));
        };
        let mut inc = SyntaxTree::new(Lang::Python);
        inc.parse(&base);
        // Multiple carets far apart: the same insertion at three distant places.
        let mut multi = base.clone();
        for line in [1100, 600, 3] {
            let at = multi.match_indices('\n').nth(line).unwrap().0;
            multi.insert_str(at, " or x");
        }
        check(&mut inc, &multi);
        // Replace All: every `return` becomes `yield`.
        let replaced = multi.replace("return", "yield");
        check(&mut inc, &replaced);
        // Undo of a big block: back to the original.
        check(&mut inc, &base);
        // Delete a large block, then a reload from disk with entirely different text.
        let cut = format!("{}{}", &base[..2000], &base[9000..]);
        check(&mut inc, &cut);
        check(&mut inc, "class A:\n    x = 'é ü'\n");
        // A non-ASCII edit inside a string (the edit must stay on character boundaries).
        check(&mut inc, "class A:\n    x = 'é ö'\n");
        check(&mut inc, "");
        check(&mut inc, &base);
    }

    #[test]
    fn js_outline_and_variables() {
        let src = "import x from 'y';
export const API = '/api';
const add = (a, b) => a + b;
export class Repo {
  items = [];
  load = async () => {};
  save(x) { function inner() {} }
}
interface Shape { area(): number }
function main() {}
";
        let mut t = SyntaxTree::new(Lang::TypeScript);
        t.parse(src);
        let o: Vec<(String, OutlineKind, usize)> = t.outline(src).into_iter().map(|o| (o.name, o.kind, o.depth)).collect();
        assert_eq!(
            o,
            [
                ("add".to_string(), OutlineKind::Function, 0),
                ("Repo".into(), OutlineKind::Class, 0),
                ("load".into(), OutlineKind::Method, 1),
                ("save".into(), OutlineKind::Method, 1),
                ("inner".into(), OutlineKind::Method, 2),
                ("Shape".into(), OutlineKind::Class, 0),
                ("area".into(), OutlineKind::Method, 1),
                ("main".into(), OutlineKind::Function, 0),
            ]
        );
        let v: Vec<String> = t.module_variables(src).into_iter().map(|o| o.name).collect();
        assert_eq!(v, ["API"]);
    }

    #[test]
    fn module_variables_for_go_to_symbol() {
        let src = "import os
MAX: int = 3
a, b = 1, 2
__all__ = []
MAX = 4
x += 1
def f():
    local = 1
class C:
    attr = 2
";
        let mut t = SyntaxTree::new(Lang::Python);
        t.parse(src);
        let v: Vec<(String, usize)> = t.module_variables(src).into_iter().map(|o| (o.name, o.line)).collect();
        assert_eq!(v, [("MAX".to_string(), 1), ("a".to_string(), 2), ("b".to_string(), 2)]);
    }

    #[test]
    fn shifted_tree_is_stale_until_the_background_parse() {
        let mut text: String = (0..500).map(|i| format!("def f{i}(a):\n    return a\n\n")).collect();
        let mut inc = SyntaxTree::new(Lang::Python);
        inc.parse(&text);
        // Two keystrokes shifted without parsing: the tree stays, marked stale.
        text.insert(3000, 'x');
        inc.shift(&text);
        text.insert_str(3001, " = (");
        inc.shift(&text);
        assert!(inc.is_stale() && inc.tree().is_some());
        let (lang, job_text, tree) = inc.stale_job().unwrap();
        inc.adopt(&job_text, parse_full(lang, &job_text, tree.as_ref()).unwrap());
        assert!(!inc.is_stale());
        let mut full = SyntaxTree::new(Lang::Python);
        full.parse(&text);
        assert_eq!(inc.tree().unwrap().root_node().to_sexp(), full.tree().unwrap().root_node().to_sexp());
    }

    #[test]
    fn late_background_tree_does_not_replace_a_newer_parse() {
        let mut text: String = (0..200).map(|i| format!("def f{i}(a):\n    return a\n\n")).collect();
        let mut inc = SyntaxTree::new(Lang::Python);
        inc.parse(&text);
        text.insert(100, '(');
        inc.shift(&text);
        let (lang, job_text, tree) = inc.stale_job().unwrap();
        let built = parse_full(lang, &job_text, tree.as_ref()).unwrap();
        // The UI thread parses a newer text completely before the job is handed back.
        text.remove(100);
        inc.parse(&text);
        let fresh = inc.tree().unwrap().root_node().to_sexp();
        inc.adopt(&job_text, built);
        assert!(!inc.is_stale());
        assert_eq!(inc.tree().unwrap().root_node().to_sexp(), fresh);
    }

    #[test]
    fn over_budget_parse_stays_stale_until_adopted() {
        let base: String = (0..2000).map(|i| format!("def f{i}(a):\n    return a\n\n")).collect();
        let full = |text: &str| {
            let mut f = SyntaxTree::new(Lang::Python);
            f.parse(text);
            f.tree().unwrap().root_node().to_sexp()
        };
        let mut inc = SyntaxTree::new(Lang::Python);
        // A first parse out of budget (a large file on opening): no tree yet, stale.
        inc.parse_within(&base, Some(std::time::Duration::ZERO));
        assert!(inc.is_stale() && inc.tree().is_none());
        let (lang, job_text, tree) = inc.stale_job().unwrap();
        assert!(tree.is_none());
        inc.adopt(&job_text, parse_full(lang, &job_text, None).unwrap());
        assert!(!inc.is_stale());
        assert_eq!(inc.tree().unwrap().root_node().to_sexp(), full(&base));
        // An unclosed bracket near the top, with a zero budget: the parse gives up.
        let mut text = base.clone();
        text.insert(20, '(');
        inc.parse_within(&text, Some(std::time::Duration::ZERO));
        assert!(inc.is_stale());
        // Further edits on a stale tree accumulate; the background parse catches up.
        text.insert_str(5000, "x = 1\n");
        inc.parse_within(&text, Some(std::time::Duration::ZERO));
        let (lang, job_text, tree) = inc.stale_job().unwrap();
        let built = parse_full(lang, &job_text, tree.as_ref()).unwrap();
        // The text changed while it ran: adopted but still stale.
        text.insert_str(9000, "y = 2\n");
        inc.parse_within(&text, Some(std::time::Duration::ZERO));
        inc.adopt(&job_text, built);
        assert!(inc.is_stale());
        let (lang, job_text, tree) = inc.stale_job().unwrap();
        inc.adopt(&job_text, parse_full(lang, &job_text, tree.as_ref()).unwrap());
        assert!(!inc.is_stale());
        assert_eq!(inc.tree().unwrap().root_node().to_sexp(), full(&text));
        // And a normal parse afterwards is incremental and correct again.
        text.insert(20, ')');
        inc.parse_within(&text, Some(std::time::Duration::from_secs(10)));
        assert!(!inc.is_stale());
        assert_eq!(inc.tree().unwrap().root_node().to_sexp(), full(&text));
    }

    #[test]
    fn preview_highlights_the_prefix_until_the_full_parse() {
        let text: String = (0..2000).map(|i| format!("def f{i}(a):\n    return \"s\"\n\n")).collect();
        let full = {
            let mut f = SyntaxTree::new(Lang::Python);
            f.parse(&text);
            f
        };
        let mut t = SyntaxTree::new(Lang::Python);
        t.preview(&text, 300);
        // No tree yet (outline and folds wait), but the first lines are highlighted as in
        // the full parse; past the prefix nothing is.
        assert!(t.tree().is_none() && t.is_stale());
        assert_eq!(t.highlights(&text, 0..200), full.highlights(&text, 0..200));
        assert!(t.highlights(&text, 1000..1200).is_empty());
        let (lang, job_text, tree) = t.stale_job().unwrap();
        assert!(tree.is_none());
        t.adopt(&job_text, parse_full(lang, &job_text, None).unwrap());
        assert!(!t.is_stale());
        assert_eq!(t.highlights(&text, 1000..1200), full.highlights(&text, 1000..1200));
    }

    #[test]
    fn incremental_parse_matches_full() {
        let mut inc = SyntaxTree::new(Lang::Python);
        let mut text = String::from("def f(a):\n    return a\n\nx = f(1)\n");
        inc.parse(&text);
        for (at, ins) in [(14, "1 + "), (0, "import os\n"), (5, "")] {
            text.insert_str(at, ins);
            inc.parse(&text);
            let mut full = SyntaxTree::new(Lang::Python);
            full.parse(&text);
            assert_eq!(inc.tree().unwrap().root_node().to_sexp(), full.tree().unwrap().root_node().to_sexp());
        }
        // Deleting text.
        text.replace_range(0..10, "");
        inc.parse(&text);
        let mut full = SyntaxTree::new(Lang::Python);
        full.parse(&text);
        assert_eq!(inc.tree().unwrap().root_node().to_sexp(), full.tree().unwrap().root_node().to_sexp());
    }
}

#[cfg(test)]
mod prose_tests {
    use super::*;

    #[test]
    fn comments_and_string_text() {
        let src = "# a comment\nx = \"some text\"  # tail\ny = f\"hi {name} there\"\n";
        let mut t = SyntaxTree::new(Lang::Python);
        t.parse(src);
        let got: Vec<&str> = prose_ranges(t.tree().unwrap()).into_iter().map(|r| &src[r]).collect();
        assert_eq!(got, vec!["# a comment", "some text", "# tail", "hi ", " there"]);
    }
}
