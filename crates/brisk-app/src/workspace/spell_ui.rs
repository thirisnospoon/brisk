//! Typos: misspelled words in comments and strings (and in Markdown and text files)
//! underlined in green, as PyCharm's Typo inspection does. The words are checked by the
//! system's own spell checker (`brisk_platform::spell`), so Brisk ships no dictionary;
//! answers are cached per word. Code is not checked: identifiers are full of abbreviations,
//! and any word the file also uses as a name counts as known.

use super::problems_ui::Intent;
use super::{PopupItem, Target, Workspace};
use crate::editor::{DiagSource, Editor};
use brisk_lint::{Diagnostic, Pos, Severity};
use gpui::{Context, Entity};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Words a programmer writes in comments that general dictionaries do not have.
const KNOWN: &[&str] = &[
    "args",
    "kwargs",
    "async",
    "await",
    "bool",
    "boolean",
    "booleans",
    "bytecode",
    "cls",
    "config",
    "configs",
    "const",
    "ctx",
    "dataclass",
    "dataclasses",
    "datetime",
    "deque",
    "dict",
    "dicts",
    "docstring",
    "docstrings",
    "elif",
    "enum",
    "enums",
    "env",
    "eval",
    "fixme",
    "func",
    "funcs",
    "getter",
    "getters",
    "hashable",
    "init",
    "int",
    "ints",
    "iterable",
    "iterables",
    "iterator",
    "json",
    "kwarg",
    "lambda",
    "len",
    "lru",
    "metaclass",
    "middleware",
    "mixin",
    "mixins",
    "mutex",
    "namespace",
    "namespaces",
    "noqa",
    "nullable",
    "param",
    "params",
    "pathlib",
    "pragma",
    "pytest",
    "regex",
    "regexes",
    "repr",
    "setter",
    "setters",
    "stderr",
    "stdin",
    "stdout",
    "str",
    "struct",
    "subclass",
    "subclasses",
    "subclassing",
    "subprocess",
    "tuple",
    "tuples",
    "typeshed",
    "unicode",
    "utf",
    "uuid",
    "venv",
    "virtualenv",
    "whitespace",
    "todo",
    "tz",
    "url",
    "urls",
    "uri",
    "api",
    "apis",
    "http",
    "https",
    "html",
    "css",
    "js",
    "ts",
    "sql",
    "orm",
    "ui",
    "ux",
    "cli",
    "os",
    "io",
    "id",
    "ids",
    "ok",
    "auth",
    "oauth",
    "jwt",
    "csv",
    "yaml",
    "toml",
    "xml",
    "dev",
    "prod",
    "localhost",
    "hostname",
    "timestamp",
    "timestamps",
    "tmp",
    "temp",
    "dir",
    "dirs",
    "filename",
    "filenames",
    "filepath",
    "lookup",
    "lookups",
    "builtin",
    "builtins",
    "runtime",
    "toolchain",
    "refactor",
    "refactoring",
    "linter",
    "lint",
    "linting",
    "formatter",
    "serializer",
    "deserialize",
    "serialize",
    "subcommand",
    "async",
    "coroutine",
    "coroutines",
    "callable",
    "callables",
    "unpacking",
    "decorator",
    "decorators",
    "overridable",
    "pydantic",
    "django",
    "flask",
    "fastapi",
    "numpy",
    "pandas",
    "matplotlib",
    "asyncio",
    "pip",
    "conda",
    "poetry",
    "uv",
    "ruff",
    "mypy",
    "pyright",
    "github",
    "gitlab",
    "readme",
];

/// The longest file checked (in lines), as for other background work on big files.
const MAX_LINES: usize = 20_000;

/// Answers kept per word before the cache starts over.
const CACHE: usize = 50_000;

#[derive(Default)]
pub(super) struct Spell {
    /// Word → misspelled, shared with the background checks.
    cache: Arc<Mutex<HashMap<String, bool>>>,
    /// The user's own words (`dictionary.txt` in the settings folder), loaded on first use.
    dict: Option<Arc<HashSet<String>>>,
}

fn dict_path() -> PathBuf {
    brisk_platform::dirs::config_dir().join("dictionary.txt")
}

/// Files whose whole text is prose.
fn prose_file(path: &Path) -> bool {
    // Requirements files list package names, not prose.
    !brisk_run::env::installed::is_requirements_file(path)
        && path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "md" | "markdown" | "txt" | "rst"))
}

/// Files whose comments and strings are checked.
pub(super) fn spell_wanted(path: &Path) -> bool {
    brisk_settings::spell_check()
        && (prose_file(path)
            || path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e, "py" | "pyi" | "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts")))
}

/// A word in the text: itself and where it is (characters).
#[derive(Clone, Debug, PartialEq)]
struct Word {
    text: String,
    start: Pos,
    end: Pos,
}

impl Workspace {
    fn spell_dict(&mut self) -> Arc<HashSet<String>> {
        self.spell
            .dict
            .get_or_insert_with(|| {
                let words = std::fs::read_to_string(dict_path()).unwrap_or_default();
                Arc::new(words.lines().map(|l| l.trim().to_lowercase()).filter(|l| !l.is_empty()).collect())
            })
            .clone()
    }

    /// Part of the as-you-type check: the typos of this version of the text, found in the
    /// background.
    pub(super) fn spell_check(&mut self, ed: Entity<Editor>, version: u64, text: &str, cx: &mut Context<Self>) {
        let Some(path) = ed.read(cx).path.clone() else { return };
        if !spell_wanted(&path) || ed.read(cx).buffer.len_lines() > MAX_LINES {
            ed.update(cx, |e, _| e.set_diagnostics(DiagSource::Spell, version, Vec::new()));
            return;
        }
        let whole = prose_file(&path);
        let tree = if whole { None } else { ed.read(cx).tree_copy() };
        if !whole && tree.is_none() {
            return;
        }
        let dict = self.spell_dict();
        let cache = self.spell.cache.clone();
        let text = text.to_string();
        let task = cx.background_executor().spawn(async move {
            let prose = match &tree {
                // The tree may be of a slightly older or newer text than this one.
                Some(t) => within(&text, brisk_syntax::prose_ranges(t)),
                None => std::iter::once(0..text.len()).collect(),
            };
            let names = code_words(&text, &prose);
            let words: Vec<Word> = words_in(&text, &prose)
                .into_iter()
                .filter(|w| {
                    let l = w.text.to_lowercase();
                    !KNOWN.contains(&l.as_str()) && !dict.contains(&l) && !names.contains(&l)
                })
                .collect();
            let mut ask: Vec<String> = Vec::new();
            {
                let c = cache.lock().unwrap_or_else(|e| e.into_inner());
                for w in &words {
                    if !c.contains_key(&w.text) && !ask.contains(&w.text) {
                        ask.push(w.text.clone());
                    }
                }
            }
            let answers = brisk_platform::spell::misspelled(&ask);
            let mut c = cache.lock().unwrap_or_else(|e| e.into_inner());
            if c.len() + ask.len() > CACHE {
                c.clear();
            }
            c.extend(ask.into_iter().zip(answers));
            words
                .into_iter()
                .filter(|w| c.get(&w.text).copied().unwrap_or(false))
                .map(|w| Diagnostic {
                    file: PathBuf::new(),
                    code: "typo".into(),
                    message: format!("Typo: In word '{}'", w.text),
                    severity: Severity::Typo,
                    start: w.start,
                    end: w.end,
                    fix: None,
                    noqa_line: None,
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |_, cx| {
            let mut diags = task.await;
            let _ = ed.update(cx, |e, cx| {
                for d in &mut diags {
                    d.file = path.clone();
                }
                if e.set_diagnostics(DiagSource::Spell, version, diags) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Alt+Enter on a typo: Change to '…' for the system's suggestions, then Save to
    /// dictionary.
    pub(super) fn typo_items(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Vec<PopupItem> {
        let e = ed.read(cx);
        let Some(d) = e.problems_at_caret().into_iter().find(|d| d.severity == Severity::Typo) else { return Vec::new() };
        let word: String = e.buffer.line(d.start.line).chars().skip(d.start.col).take(d.end.col.saturating_sub(d.start.col)).collect();
        let (a, z) = (e.buffer.line_col_to_pos(d.start.line, d.start.col), e.buffer.line_col_to_pos(d.end.line, d.end.col));
        let text = e.buffer.rope();
        let (a, z) = (text.char_to_byte(a), text.char_to_byte(z));
        let item = |label: String, intent: Intent| PopupItem { label, detail: String::new(), hint: String::new(), target: Target::Intention(Box::new(intent)) };
        let mut out: Vec<PopupItem> =
            brisk_platform::spell::suggestions(&word, 5).into_iter().map(|s| item(format!("Typo: Change to '{s}'"), Intent::Edits(vec![(a..z, s)]))).collect();
        out.push(item(format!("Save '{word}' to dictionary"), Intent::SaveWord(word.to_lowercase())));
        out
    }

    /// Save to dictionary: the word is known from now on, in every project.
    pub(super) fn save_word(&mut self, word: String, cx: &mut Context<Self>) {
        let mut dict: HashSet<String> = (*self.spell_dict()).clone();
        dict.insert(word.clone());
        let mut list: Vec<&String> = dict.iter().collect();
        list.sort();
        let body: String = list.iter().map(|w| format!("{w}\n")).collect();
        let path = dict_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&path, body) {
            self.status = format!("Cannot save the dictionary: {e}");
        } else {
            self.status = format!("'{word}' saved to the dictionary");
        }
        self.spell.dict = Some(Arc::new(dict));
        // Drop the word's typos everywhere now, not at the next edit.
        for ed in self.editors().cloned().collect::<Vec<_>>() {
            ed.update(cx, |e, cx| {
                let v = e.buffer.version();
                let keep: Vec<Diagnostic> = e
                    .diagnostics
                    .iter()
                    .filter(|d| d.severity == Severity::Typo && !d.message.to_lowercase().contains(&format!("'{word}'")))
                    .cloned()
                    .collect();
                e.set_diagnostics(DiagSource::Spell, v, keep);
                cx.notify();
            });
        }
        cx.notify();
    }
}

/// `ranges` cut to `text`: inside its length and on character boundaries, empty ones dropped.
fn within(text: &str, ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    let fit = |mut b: usize| {
        b = b.min(text.len());
        while !text.is_char_boundary(b) {
            b -= 1;
        }
        b
    };
    ranges.into_iter().map(|r| fit(r.start)..fit(r.end)).filter(|r| r.start < r.end).collect()
}

/// Identifiers in the code (outside `prose`), lowercased and split at `_` and case changes:
/// a word the file also uses as a name is not a typo.
fn code_words(text: &str, prose: &[Range<usize>]) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut from = 0;
    let mut add = |code: &str| {
        for ident in code.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
            for part in split_ident(ident) {
                out.insert(part.to_lowercase());
            }
        }
    };
    for r in prose {
        if r.start > from {
            add(&text[from..r.start]);
        }
        from = from.max(r.end);
    }
    add(&text[from.min(text.len())..]);
    out
}

/// `getUserName` / `get_user_name` → `get`, `User`, `Name`.
fn split_ident(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for part in s.split('_').filter(|p| !p.is_empty()) {
        let mut start = 0;
        let chars: Vec<(usize, char)> = part.char_indices().collect();
        for w in 1..chars.len() {
            let (b, c) = chars[w];
            if c.is_uppercase() && chars[w - 1].1.is_lowercase() {
                out.push(&part[start..b]);
                start = b;
            }
        }
        out.push(&part[start..]);
    }
    out
}

/// The words of the prose to check: whitespace-separated chunks of letters (an inner `'`
/// or `-` allowed), trimmed of punctuation. Chunks with digits, `_`, `/`, `.`, `@`, `=` or
/// other code-like characters, words under three letters, all-capital words and camelCase
/// are left alone.
fn words_in(text: &str, prose: &[Range<usize>]) -> Vec<Word> {
    // Line starts (bytes) for positions; characters counted per line.
    let line_starts: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect();
    let pos = |b: usize| {
        let line = line_starts.partition_point(|&s| s <= b) - 1;
        Pos { line, col: text[line_starts[line]..b].chars().count() }
    };
    let mut out = Vec::new();
    for r in prose {
        let s = &text[r.clone()];
        let mut i = 0;
        while i < s.len() {
            let rest = &s[i..];
            let ws = rest.find(|c: char| !c.is_whitespace()).unwrap_or(rest.len());
            i += ws;
            if i >= s.len() {
                break;
            }
            let len = s[i..].find(char::is_whitespace).unwrap_or(s.len() - i);
            let chunk = &s[i..i + len];
            let lead = chunk.len() - chunk.trim_start_matches(|c: char| !c.is_alphanumeric()).len();
            let core = chunk.trim_matches(|c: char| !c.is_alphanumeric());
            let codeish = core.chars().any(|c| !(c.is_alphabetic() || c == '\'' || c == '-' || c == '’'));
            if !core.is_empty() && !codeish {
                let mut off = 0;
                for part in core.split('-') {
                    let w = part.trim_matches(['\'', '’']);
                    let w_off = off + (part.len() - part.trim_start_matches(['\'', '’']).len());
                    off += part.len() + 1;
                    let n = w.chars().count();
                    let camel = w.chars().skip(1).any(char::is_uppercase) && w.chars().any(char::is_lowercase);
                    if n < 3 || w.chars().all(|c| !c.is_lowercase()) || camel {
                        continue;
                    }
                    let b = r.start + i + lead + w_off;
                    out.push(Word { text: w.to_string(), start: pos(b), end: pos(b + w.len()) });
                }
            }
            i += len;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(text: &str) -> Vec<String> {
        words_in(text, std::slice::from_ref(&(0..text.len()))).into_iter().map(|w| w.text).collect()
    }

    #[test]
    fn prose_words_only() {
        assert_eq!(texts("Teh value, (see below)."), vec!["Teh", "value", "see", "below"]);
        assert_eq!(texts("os.path x_y http://a.b/c v2 NASA getValue it's well-known"), vec!["it's", "well", "known"]);
        assert_eq!(texts("a an the"), vec!["the"]);
    }

    #[test]
    fn positions_are_characters() {
        let t = "x = 1  # héllo wrold\n# second";
        let ws = words_in(t, std::slice::from_ref(&(7..t.len())));
        assert_eq!(ws[0].text, "héllo");
        assert_eq!((ws[1].text.as_str(), ws[1].start, ws[1].end), ("wrold", Pos { line: 0, col: 15 }, Pos { line: 0, col: 20 }));
        assert_eq!(ws[2].start, Pos { line: 1, col: 2 });
    }

    #[test]
    fn ranges_of_another_text_are_cut_to_this_one() {
        // A tree parsed from a longer text: its ranges reach past this one's end, or into
        // the middle of a character.
        let t = "# héllo";
        let r = within(t, vec![0..3, 3..4, 4..58, 60..70]);
        assert_eq!(r, vec![0..3, 3..t.len()]);
        // And the words are found in them without slicing out of the text.
        assert!(code_words(t, &r).is_empty());
        let _ = words_in(t, &r);
    }

    #[test]
    fn names_in_code_are_known() {
        let t = "def fetch_usr_data(cfgValue):\n    # usr data from cfg\n";
        let names = code_words(t, std::slice::from_ref(&(34..t.len())));
        assert!(names.contains("usr") && names.contains("cfg") && names.contains("value"));
        assert!(!names.contains("from"));
    }
}
