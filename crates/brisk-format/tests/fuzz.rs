//! Random input must never panic a formatter: the app is built with `panic = "abort"`, so a
//! panic in Reformat Code (or Reformat on save) closes the IDE with unsaved work. The inputs
//! mix ASCII syntax with multi-byte characters (non-breaking and ideographic spaces, accents,
//! Cyrillic, emoji, a combining mark, a BOM) so that byte-indexed code that steps into the
//! middle of a character is caught. The generator is seeded, so a failure always reproduces.

use brisk_format::Kind;

/// xorshift64: small, deterministic, good enough to spread the cases.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

const PIECES: &[&str] = &[
    // ASCII letters, digits, whitespace.
    "a",
    "b",
    "x1",
    "0",
    "1",
    " ",
    "  ",
    "\t",
    "\n",
    "\r",
    "\r\n",
    // Syntax of the formatted languages.
    "{",
    "}",
    "[",
    "]",
    "(",
    ")",
    "<",
    ">",
    "/",
    "\\",
    "\"",
    "'",
    "`",
    ":",
    ";",
    ",",
    ".",
    "=",
    "#",
    "-",
    "*",
    "&",
    "$",
    "@",
    "!",
    "?",
    "\"\"\"",
    "'''",
    "[[",
    "]]",
    "//",
    "/*",
    "*/",
    "--",
    "<!--",
    "-->",
    "<![CDATA[",
    "]]>",
    "<?",
    "?>",
    "</",
    "/>",
    "#{",
    "::",
    "SELECT",
    "FROM",
    "WHERE",
    "AND",
    "BETWEEN",
    "CREATE",
    "TABLE",
    "INSERT",
    "INTO",
    "VALUES",
    ":p",
    "<div>",
    "</div>",
    "<p>",
    "<li>",
    "<script>",
    "</script>",
    "<pre>",
    "<b>",
    "<br>",
    // Multi-byte characters of every UTF-8 length.
    "\u{a0}",
    "é",
    "Я",
    "таблица",
    "б",
    "\u{3000}",
    "中",
    "\u{feff}",
    "\u{301}",
    "🎉",
    "\u{2028}",
    "\u{85}",
];

fn random_text(rng: &mut Rng) -> String {
    let n = 1 + rng.below(48);
    (0..n).map(|_| PIECES[rng.below(PIECES.len())]).collect()
}

fn no_panics(kind: Kind, seed: u64) {
    let mut rng = Rng(seed);
    // `BRISK_FUZZ_CASES=200000` for a longer local run.
    let cases = std::env::var("BRISK_FUZZ_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(4000);
    for case in 0..cases {
        let text = random_text(&mut rng);
        for indent in ["    ", "\t"] {
            let run = std::panic::catch_unwind(|| brisk_format::format(kind, &text, indent));
            assert!(run.is_ok(), "{kind:?} panicked on case {case}: {text:?}");
            // What it produced formats again without a panic either.
            if let Ok(Ok(out)) = run {
                let again = std::panic::catch_unwind(|| brisk_format::format(kind, &out, indent));
                assert!(again.is_ok(), "{kind:?} panicked on its own output of case {case}: {out:?}");
            }
        }
    }
}

#[test]
fn json_never_panics() {
    no_panics(Kind::Json, 0x9e37_79b9_7f4a_7c15);
}

#[test]
fn css_never_panics() {
    no_panics(Kind::Css, 0x2545_f491_4f6c_dd1d);
}

#[test]
fn html_never_panics() {
    no_panics(Kind::Html, 0xd1b5_4a32_d192_ed03);
}

#[test]
fn xml_never_panics() {
    no_panics(Kind::Xml, 0xa076_1d64_78bd_642f);
}

#[test]
fn sql_never_panics() {
    no_panics(Kind::Sql, 0xe703_7ed1_a0b4_28db);
}

#[test]
fn toml_never_panics() {
    no_panics(Kind::Toml, 0x8ebc_6af0_9c88_c6e3);
}

/// The minimal inputs the first fuzzing run found.
#[test]
fn known_crashers() {
    for (kind, text) in
        [(Kind::Toml, "é = 1"), (Kind::Toml, "[таблица]"), (Kind::Toml, "a = 1\nб"), (Kind::Json, "{\"a\":\u{a0}1}"), (Kind::Sql, "SELECT\u{a0}1")]
    {
        let run = std::panic::catch_unwind(|| brisk_format::format(kind, text, "    "));
        assert!(run.is_ok(), "{kind:?} panicked on {text:?}");
    }
}
