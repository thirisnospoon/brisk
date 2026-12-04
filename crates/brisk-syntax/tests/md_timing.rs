//! Timing of Markdown reparses while typing (`cargo test -p brisk-syntax --release --test
//! md_timing -- --ignored --nocapture`).

use brisk_syntax::{Lang, SyntaxTree};
use std::time::Instant;

const README: &str = "# Demo project\n\nSome **bold**, *italic*, `code` and ~~gone~~ text with a [link](https://example.com) and [a file](notes.md).\n\n## Install\n\n- one\n  - nested\n- [x] done\n- [ ] todo\n\n1. first\n2. second\n\n> A quote\n> over two lines\n\n```python\ndef main():\n    return 42\n```\n\n| Name | Value |\n|:-----|------:|\n| a | 1 |\n| b | 2 |\n\n---\n\n![logo](logo.png)\n\n## Usage\n\nSee [Install](#install).\n";

fn run(label: &str, base: String) {
    let mut s = SyntaxTree::new(Lang::Markdown);
    let t = Instant::now();
    s.parse(&base);
    let first = t.elapsed().as_secs_f64() * 1000.;
    let mut text = base;
    let mut times = Vec::new();
    for c in "\nTyped here, and some more words.".chars() {
        text.push(c);
        let t = Instant::now();
        s.parse(&text);
        times.push(t.elapsed().as_secs_f64() * 1000.);
    }
    times.sort_by(|a, b| a.total_cmp(b));
    println!("{label}: {} bytes, first parse {first:.2} ms, reparse median {:.2} ms, max {:.2} ms", text.len(), times[times.len() / 2], times[times.len() - 1]);
}

#[test]
#[ignore]
fn markdown_reparse_timing() {
    run("short lines", format!("{README}\n{}", "Usage notes go on for a while here.\n".repeat(400)));
    run("one long line", format!("{README}\n{}\n", "Usage notes go on for a while here. ".repeat(400)));
    run("big readme", format!("{README}\n{}", format!("{README}\n").repeat(200)));
}
