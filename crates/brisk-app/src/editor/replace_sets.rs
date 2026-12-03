//! Replace Sets: saved, ordered lists of find / replace pairs that run as one operation (one
//! undo step), like a recorded series of Replace All.
//!
//! They live in `replace_sets.json` in the config folder, shared by all projects. The find
//! bar's Sets menu runs one, saves the current pair as a new set or adds it to one, and opens
//! the file for renaming, reordering or removing (it is plain JSON:
//! `{"sets": [{"name": …, "steps": [{"find", "replace", "regex", "case", "words", "extended"}]}]}`).

use super::find::{search_options, FindOpts};
use super::{Editor, EditorEvent};
use gpui::Context;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub find: String,
    pub replace: String,
    pub regex: bool,
    pub case_sensitive: bool,
    pub whole_words: bool,
    pub extended: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReplaceSet {
    pub name: String,
    pub steps: Vec<Step>,
}

pub fn store_path() -> PathBuf {
    brisk_db::config_dir().join("replace_sets.json")
}

/// The saved sets (none when the file is missing or unreadable).
pub fn load() -> Vec<ReplaceSet> {
    std::fs::read_to_string(store_path()).ok().map(|s| parse(&s)).unwrap_or_default()
}

fn parse(s: &str) -> Vec<ReplaceSet> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(s) else { return Vec::new() };
    let flag = |s: &serde_json::Value, k: &str| s[k].as_bool().unwrap_or(false);
    let text = |s: &serde_json::Value, k: &str| s[k].as_str().unwrap_or_default().to_string();
    v["sets"]
        .as_array()
        .map(|sets| {
            sets.iter()
                .map(|set| ReplaceSet {
                    name: text(set, "name"),
                    steps: set["steps"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .filter(|s| !text(s, "find").is_empty())
                                .map(|s| Step {
                                    find: text(s, "find"),
                                    replace: text(s, "replace"),
                                    regex: flag(s, "regex"),
                                    case_sensitive: flag(s, "case"),
                                    whole_words: flag(s, "words"),
                                    extended: flag(s, "extended"),
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn to_json(sets: &[ReplaceSet]) -> String {
    let steps = |s: &ReplaceSet| {
        s.steps
            .iter()
            .map(|p| {
                serde_json::json!({
                    "find": p.find, "replace": p.replace, "regex": p.regex,
                    "case": p.case_sensitive, "words": p.whole_words, "extended": p.extended,
                })
            })
            .collect::<Vec<_>>()
    };
    let v = serde_json::json!({ "sets": sets.iter().map(|s| serde_json::json!({ "name": s.name, "steps": steps(s) })).collect::<Vec<_>>() });
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

pub fn save(sets: &[ReplaceSet]) -> std::io::Result<()> {
    let path = store_path();
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    super::write_atomic(&path, to_json(sets).as_bytes())
}

/// Saves `step` as a new set (`into` None, named after it) or appends it to set `into`.
pub fn add_step(step: Step, into: Option<usize>) -> std::io::Result<String> {
    let mut sets = load();
    let name = match into.and_then(|i| sets.get_mut(i)) {
        Some(set) => {
            set.steps.push(step);
            set.name.clone()
        }
        None => {
            let name = format!("{} → {}", short(&step.find), short(&step.replace));
            sets.push(ReplaceSet { name: name.clone(), steps: vec![step] });
            name
        }
    };
    save(&sets)?;
    Ok(name)
}

fn short(s: &str) -> String {
    let mut t: String = s.chars().take(20).collect();
    if s.chars().count() > 20 {
        t.push('…');
    }
    t
}

impl Step {
    fn opts(&self) -> FindOpts {
        FindOpts {
            query: self.find.clone(),
            case_sensitive: self.case_sensitive,
            whole_words: self.whole_words,
            regex: self.regex,
            extended: self.extended,
            ..Default::default()
        }
    }
}

/// `text` after each step in turn: (new text, replacements made, the first error).
pub fn run_steps(text: &str, steps: &[Step]) -> (String, usize, Option<String>) {
    let mut cur = text.to_string();
    let mut total = 0;
    for (i, s) in steps.iter().enumerate() {
        let q = match brisk_search::Query::new(&search_options(&s.opts())) {
            Ok(q) => q,
            Err(e) => return (cur, total, Some(format!("step {}: {e}", i + 1))),
        };
        let with = if s.extended && !s.regex { brisk_search::unescape_extended(&s.replace) } else { s.replace.clone() };
        let (out, n) = q.replace(&cur, &with);
        cur = out;
        total += n;
    }
    (cur, total, None)
}

impl Editor {
    /// The find bar's current pair, to save as a step.
    pub fn current_replace_step(&self, cx: &gpui::App) -> Option<Step> {
        let f = self.find.as_ref()?;
        let replace = f.replace.as_ref()?.read(cx).buffer.text();
        (!f.opts.query.is_empty()).then(|| Step {
            find: f.opts.query.clone(),
            replace,
            regex: f.opts.regex,
            case_sensitive: f.opts.case_sensitive,
            whole_words: f.opts.whole_words,
            extended: f.opts.extended,
        })
    }

    /// Runs a set over the whole text on a background thread and applies the result as one
    /// edit (the changed middle of the text only, so the lines around keep their marks).
    pub fn run_replace_set(&mut self, set: ReplaceSet, cx: &mut Context<Self>) {
        if self.buffer.read_only {
            return;
        }
        self.text();
        let text = self.text_cache.1.clone();
        let version = self.buffer.version();
        let steps = set.steps.clone();
        let job = cx.background_executor().spawn(async move {
            let (out, n, err) = run_steps(&text, &steps);
            // The changed middle: common prefix and suffix trimmed (on char boundaries).
            let a = text.as_bytes();
            let b = out.as_bytes();
            let mut pre = a.iter().zip(b).take_while(|(x, y)| x == y).count();
            while !text.is_char_boundary(pre) || !out.is_char_boundary(pre) {
                pre -= 1;
            }
            let max_suf = (a.len() - pre).min(b.len() - pre);
            let mut suf = a.iter().rev().zip(b.iter().rev()).take(max_suf).take_while(|(x, y)| x == y).count();
            while !text.is_char_boundary(a.len() - suf) || !out.is_char_boundary(b.len() - suf) {
                suf -= 1;
            }
            let middle = out[pre..b.len() - suf].to_string();
            (pre..a.len() - suf, middle, n, err)
        });
        cx.spawn(async move |this, cx| {
            let (bytes, middle, n, err) = job.await;
            let _ = this.update(cx, |e, cx| {
                if e.buffer.version() != version {
                    cx.emit(EditorEvent::Status("The text changed while the replace set ran: nothing done".into()));
                    return;
                }
                if let Some(err) = err {
                    cx.emit(EditorEvent::Status(format!("Replace set '{}': {err}", set.name)));
                    return;
                }
                if n > 0 && (!bytes.is_empty() || !middle.is_empty()) {
                    let rope = e.buffer.rope();
                    let range = rope.byte_to_char(bytes.start)..rope.byte_to_char(bytes.end);
                    let caret = e.buffer.primary().head;
                    e.buffer.replace_ranges(vec![(range, middle)]);
                    e.buffer.set_caret(caret.min(e.buffer.len_chars()), false);
                    e.refresh_find(false, cx);
                }
                let steps = set.steps.len();
                cx.emit(EditorEvent::Status(format!("Replace set '{}': {n} replacements in {steps} step{}", set.name, if steps == 1 { "" } else { "s" })));
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(find: &str, replace: &str, regex: bool) -> Step {
        Step { find: find.into(), replace: replace.into(), regex, case_sensitive: true, whole_words: false, extended: false }
    }

    #[test]
    fn runs_in_order_and_round_trips() {
        let steps = vec![step("cat", "dog", false), step(r"(\w+)s\b", r"\U$1\E!", true)];
        assert_eq!(run_steps("cats and cat", &steps), ("DOG! and dog".to_string(), 3, None));
        let sets = vec![ReplaceSet { name: "pets".into(), steps }];
        assert_eq!(parse(&to_json(&sets)), sets);
        let bad = vec![step("(", "x", true)];
        assert!(run_steps("a", &bad).2.is_some());
    }
}
