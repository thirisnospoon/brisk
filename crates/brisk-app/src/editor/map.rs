//! The scrollbar's map mode (Settings › Editor › General › Scrollbar: Map), as in Visual
//! Studio: the vertical scrollbar becomes a miniature of the file, with the error stripe's
//! marks on top, the part in view shaded, a click or a drag scrolls, and hovering shows the
//! code at that point.
//!
//! Nothing here shapes text. Each line is reduced to an `Ink`: where its text starts and ends
//! and the average of its syntax colours, from a small lexer (comments, strings, keywords,
//! numbers, with the state of multi-line strings and comments carried from line to line).
//! The inks are built once (on a background thread for a long file), and an edit re-lexes
//! only the lines it touched, plus the following ones while a multi-line string or comment
//! changes their state. The inks are then summed into one bucket per pixel row of the map, so
//! a frame paints at most a few hundred quads whatever the file's length; an edit inside one
//! line updates only its bucket.

use super::{line_height, Editor};
use crate::theme::Theme;
use brisk_syntax::Highlight;
use gpui::{fill, point, px, size, Bounds, Context, Hsla, PaintQuad, Pixels, Point, Rgba};
#[cfg(feature = "smoke")]
use std::time::{Duration, Instant};

/// At most this many px per display row (a short file is not stretched over the track).
const MAX_K: f32 = 3.0;
/// The map's width shows this many columns.
const COLS: f32 = 100.0;
/// Longer files are lexed on a background thread when the map is built from scratch.
const BG_LINES: usize = 20_000;
/// Lines re-lexed in one frame when an edit changes a multi-line string or comment.
const CASCADE_STEP: usize = 20_000;
/// Lines shown in the hover preview.
const PREVIEW_LINES: usize = 9;
/// The marks column on the map's right edge: a press there goes to a mark.
pub(super) const MARKS_W: f32 = 8.0;

/// Character classes the lexer tells apart; the palette has one colour for each.
const TEXT: usize = 0;
const KEYWORD: usize = 1;
const STRING: usize = 2;
const COMMENT: usize = 3;
const NUMBER: usize = 4;
const DECORATOR: usize = 5;
const CLASSES: usize = 6;

/// One line of the map: its text spans columns `indent..end`, in the colour `rgb`; `state` is
/// the lexer's state after the line (inside a block comment or a multi-line string).
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) struct Ink {
    indent: u8,
    end: u8,
    state: u8,
    rgb: [u8; 3],
}

/// Comment and string syntax.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Family {
    /// `#` comments, `"""` / `'''` strings.
    Python,
    /// `#` comments (TOML, YAML, shell).
    Hash,
    /// `//` and `/* */` comments, backtick strings.
    CLike,
    /// `--` and `/* */` comments.
    Sql,
    /// `<!-- -->` comments.
    Html,
    /// No comments or strings (Markdown, plain text).
    Plain,
}

impl Family {
    fn of(lang: &str) -> Family {
        match lang {
            "Python" => Family::Python,
            "TOML" | "YAML" | "Shell Script" => Family::Hash,
            "SQL" => Family::Sql,
            "HTML" => Family::Html,
            "Markdown" | "Plain text" => Family::Plain,
            _ => Family::CLike,
        }
    }
}

/// Lexer states carried to the next line.
const NORMAL: u8 = 0;
const BLOCK_COMMENT: u8 = 1;
const TRIPLE_DOUBLE: u8 = 2;
const TRIPLE_SINGLE: u8 = 3;
const BACKTICK: u8 = 4;

fn is_keyword(f: Family, w: &str) -> bool {
    const PY: &[&str] = &[
        "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else", "except", "finally",
        "for", "from", "global", "if", "import", "in", "is", "lambda", "match", "case", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
        "with", "yield",
    ];
    const SH: &[&str] =
        &["if", "then", "else", "elif", "fi", "for", "while", "do", "done", "case", "esac", "function", "in", "return", "local", "export", "true", "false"];
    const C: &[&str] = &[
        "abstract",
        "as",
        "async",
        "await",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "default",
        "delete",
        "do",
        "else",
        "enum",
        "export",
        "extends",
        "false",
        "finally",
        "fn",
        "for",
        "from",
        "function",
        "if",
        "impl",
        "implements",
        "import",
        "in",
        "instanceof",
        "interface",
        "let",
        "loop",
        "match",
        "mod",
        "mut",
        "new",
        "null",
        "of",
        "private",
        "protected",
        "pub",
        "public",
        "readonly",
        "return",
        "static",
        "struct",
        "super",
        "switch",
        "this",
        "throw",
        "trait",
        "true",
        "try",
        "type",
        "typeof",
        "undefined",
        "use",
        "var",
        "void",
        "where",
        "while",
        "yield",
    ];
    const SQL: &[&str] = &[
        "add",
        "all",
        "alter",
        "and",
        "as",
        "asc",
        "begin",
        "between",
        "by",
        "case",
        "commit",
        "create",
        "delete",
        "desc",
        "distinct",
        "drop",
        "else",
        "end",
        "exists",
        "foreign",
        "from",
        "group",
        "having",
        "in",
        "index",
        "inner",
        "insert",
        "into",
        "is",
        "join",
        "key",
        "left",
        "like",
        "limit",
        "not",
        "null",
        "offset",
        "on",
        "or",
        "order",
        "outer",
        "primary",
        "references",
        "right",
        "rollback",
        "select",
        "set",
        "table",
        "then",
        "trigger",
        "union",
        "update",
        "values",
        "view",
        "when",
        "where",
        "with",
    ];
    match f {
        Family::Python => PY.contains(&w),
        Family::Hash => SH.contains(&w) || w == "true" || w == "false",
        Family::CLike => C.contains(&w),
        Family::Sql => w.len() <= 10 && SQL.iter().any(|k| k.eq_ignore_ascii_case(w)),
        Family::Html | Family::Plain => false,
    }
}

/// Lex one line: adds each character's class to `counts` (blanks are not counted) and returns
/// (indent column, end column, state after the line). Tabs count as 4 columns.
fn lex(line: &str, f: Family, mut state: u8, counts: &mut [u32; CLASSES]) -> (usize, usize, u8) {
    let b = line.as_bytes();
    let n = b.len();
    let starts = |i: usize, s: &[u8]| b.len() >= i + s.len() && &b[i..i + s.len()] == s;
    // Characters (not continuation bytes) in b[a..z].
    let chars = |a: usize, z: usize| b[a..z].iter().filter(|&&c| c & 0xC0 != 0x80).count() as u32;
    let mut col = 0usize;
    let mut indent: Option<usize> = None;
    let mut end = 0usize;
    // Columns: walk once for indent and end.
    for &c in b {
        match c {
            b'\t' => col += 4,
            b' ' | b'\r' => col += 1,
            c if c & 0xC0 == 0x80 => {}
            _ => {
                if indent.is_none() {
                    indent = Some(col);
                }
                col += 1;
                end = col;
            }
        }
    }
    let Some(indent) = indent else { return (0, 0, state) };
    let mut i = 0;
    while i < n {
        match state {
            BLOCK_COMMENT => {
                let close: &[u8] = if f == Family::Html { b"-->" } else { b"*/" };
                let at = (i..n).find(|&j| starts(j, close));
                let z = at.map_or(n, |j| j + close.len());
                counts[COMMENT] += chars(i, z);
                i = z;
                if at.is_some() {
                    state = NORMAL;
                }
                continue;
            }
            TRIPLE_DOUBLE | TRIPLE_SINGLE | BACKTICK => {
                let close: &[u8] = match state {
                    TRIPLE_DOUBLE => b"\"\"\"",
                    TRIPLE_SINGLE => b"'''",
                    _ => b"`",
                };
                let mut j = i;
                let mut at = None;
                while j < n {
                    if b[j] == b'\\' {
                        j += 2;
                        continue;
                    }
                    if starts(j, close) {
                        at = Some(j);
                        break;
                    }
                    j += 1;
                }
                let z = at.map_or(n, |j| j + close.len());
                counts[STRING] += chars(i, z.min(n));
                i = z.min(n);
                if at.is_some() {
                    state = NORMAL;
                }
                continue;
            }
            _ => {}
        }
        let c = b[i];
        if c == b' ' || c == b'\t' || c == b'\r' {
            i += 1;
            continue;
        }
        let rest_comment = match f {
            Family::Python | Family::Hash => c == b'#',
            Family::CLike => starts(i, b"//"),
            Family::Sql => starts(i, b"--"),
            _ => false,
        };
        if rest_comment {
            counts[COMMENT] += chars(i, n);
            break;
        }
        if matches!(f, Family::CLike | Family::Sql) && starts(i, b"/*") {
            state = BLOCK_COMMENT;
            counts[COMMENT] += 2;
            i += 2;
            continue;
        }
        if f == Family::Html && starts(i, b"<!--") {
            state = BLOCK_COMMENT;
            counts[COMMENT] += 4;
            i += 4;
            continue;
        }
        if f == Family::Python && (starts(i, b"\"\"\"") || starts(i, b"'''")) {
            state = if c == b'"' { TRIPLE_DOUBLE } else { TRIPLE_SINGLE };
            counts[STRING] += 3;
            i += 3;
            continue;
        }
        if f == Family::CLike && c == b'`' {
            state = BACKTICK;
            counts[STRING] += 1;
            i += 1;
            continue;
        }
        if f != Family::Plain && (c == b'"' || c == b'\'') {
            // To the closing quote on this line (or its end).
            let mut j = i + 1;
            while j < n && b[j] != c {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            let z = (j + 1).min(n);
            counts[STRING] += chars(i, z);
            i = z;
            continue;
        }
        if c.is_ascii_digit() {
            let z = (i..n).find(|&j| !(b[j].is_ascii_alphanumeric() || b[j] == b'.' || b[j] == b'_')).unwrap_or(n);
            counts[NUMBER] += (z - i) as u32;
            i = z;
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' || c >= 0x80 {
            let z = (i..n).find(|&j| !(b[j].is_ascii_alphanumeric() || b[j] == b'_' || b[j] >= 0x80)).unwrap_or(n);
            let w = &line[i..z];
            let class = if f != Family::Plain && is_keyword(f, w) { KEYWORD } else { TEXT };
            counts[class] += chars(i, z);
            i = z;
            continue;
        }
        if c == b'@' && f == Family::Python {
            let z = (i + 1..n).find(|&j| !(b[j].is_ascii_alphanumeric() || b[j] == b'_' || b[j] == b'.')).unwrap_or(n);
            counts[DECORATOR] += (z - i) as u32;
            i = z;
            continue;
        }
        counts[TEXT] += 1;
        i += if c >= 0x80 { (i + 1..n).find(|&j| b[j] & 0xC0 != 0x80).unwrap_or(n) - i } else { 1 };
    }
    (indent, end, state)
}

/// The colours of the classes, as RGB (0..1).
pub(super) type Palette = [[f32; 3]; CLASSES];

fn palette() -> Palette {
    let rgb = |h: Hsla| {
        let c: Rgba = h.into();
        [c.r, c.g, c.b]
    };
    [
        rgb(Theme::text()),
        rgb(Theme::syntax(Highlight::Keyword)),
        rgb(Theme::syntax(Highlight::String)),
        rgb(Theme::syntax(Highlight::Comment)),
        rgb(Theme::syntax(Highlight::Number)),
        rgb(Theme::syntax(Highlight::Decorator)),
    ]
}

fn palette_key() -> u64 {
    brisk_settings::is_light() as u64
}

/// One line's ink: lex it and average its colours.
fn ink_of(line: &str, f: Family, state: u8, pal: &Palette) -> Ink {
    // A rope line ends with its line break; a split one does not.
    let line = line.trim_end_matches(['\n', '\r']);
    let mut counts = [0u32; CLASSES];
    let (indent, end, state) = lex(line, f, state, &mut counts);
    let total: u32 = counts.iter().sum();
    let mut rgb = [0u8; 3];
    if total > 0 {
        for (k, out) in rgb.iter_mut().enumerate() {
            let v: f32 = counts.iter().zip(pal).map(|(&n, c)| n as f32 * c[k]).sum::<f32>() / total as f32;
            *out = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    Ink { indent: indent.min(255) as u8, end: end.min(255) as u8, state, rgb }
}

/// Inks of a whole text.
fn build(text: &str, f: Family, pal: &Palette) -> Vec<Ink> {
    let mut out = Vec::with_capacity(text.len() / 32 + 1);
    let mut state = NORMAL;
    for line in text.split('\n') {
        let ink = ink_of(line, f, state, pal);
        state = ink.state;
        out.push(ink);
    }
    out
}

/// One pixel row of the map: columns `x0..x1` (x1 == 0: empty) in colour `rgb`.
#[derive(Clone, Copy, Default)]
struct Bucket {
    x0: u8,
    x1: u8,
    rgb: [u8; 3],
}

#[derive(Clone, Copy, PartialEq)]
struct BucketKey {
    lines: usize,
    rows: usize,
    count: usize,
    folds: u64,
    wrap: bool,
    palette: u64,
}

#[derive(Default)]
pub(super) struct MapState {
    /// Shared with a background bucket build (copied only if an edit lands meanwhile).
    ink: std::sync::Arc<Vec<Ink>>,
    /// The buffer version, language and palette the inks are for.
    version: Option<u64>,
    family: Option<Family>,
    palette: u64,
    /// A background build is running for this version.
    building: Option<u64>,
    /// Lines from here on may still have a stale lexer state (an edit opened or closed a
    /// multi-line string or comment): re-lexed a step per frame.
    cascade: Option<usize>,
    buckets: Vec<Bucket>,
    bkey: Option<BucketKey>,
    /// Lines whose inks changed since the buckets were built (first, last).
    dirty: Option<(usize, usize)>,
    /// A background bucket build is running, and the lines changed since it took its copy.
    bucket_job: bool,
    job_dirty: Option<(usize, usize)>,
    /// The pointer over the map: its y in the editor and the display row there.
    pub(super) hover: Option<(f32, usize)>,
    /// Statistics for the smoke test: full builds, patched lines, bucket rebuilds.
    pub(super) stats: (usize, usize, usize),
}

impl Editor {
    /// Whether the vertical scrollbar is a map.
    pub(super) fn map_on(&self) -> bool {
        self.show_gutter && !self.is_field && brisk_settings::scrollbar_map().is_some()
    }

    /// The vertical scrollbar's width: the plain bar's, or the map's (narrower in a narrow
    /// editor: at most an eighth of it, not less than 36 px).
    pub(super) fn bar_w(&self) -> f32 {
        match brisk_settings::scrollbar_map() {
            Some(w) if self.show_gutter && !self.is_field => {
                let ed_w = self.layout.as_ref().map_or(800.0, |l| f32::from(l.bounds.size.width));
                w.min((ed_w / 8.0).max(36.0))
            }
            _ => super::scroll::BAR,
        }
    }

    /// Px per display row on the map.
    pub(super) fn map_k(&self, vh: f32) -> f32 {
        (vh / self.display_rows() as f32).min(MAX_K)
    }

    /// Px per display row on the vertical scrollbar, for the marks: the map's scale, or the
    /// whole track for the whole text.
    pub(super) fn track_k(&self, vh: f32, total: f32) -> f32 {
        if self.map_on() {
            self.map_k(vh)
        } else {
            line_height() / total * vh
        }
    }

    /// Before a frame: bring the inks and the buckets up to date.
    /// `vh`: the editor's height in this frame.
    pub(super) fn update_map(&mut self, vh: f32, cx: &mut Context<Self>) {
        if !self.map_on() {
            if !self.map.ink.is_empty() {
                self.map = MapState::default();
            }
            return;
        }
        let v = self.buffer.version();
        let fam = Family::of(self.language_name());
        let pk = palette_key();
        let fresh = self.map.family == Some(fam) && self.map.palette == pk;
        if !fresh || self.map.version.is_none() {
            self.map_full(fam, pk, cx);
        } else if self.map.version != Some(v) {
            match self.buffer.changes_since(self.map.version.unwrap_or_default()) {
                Some(ch) => self.map_patch(&ch, fam),
                None => self.map_full(fam, pk, cx),
            }
        }
        if let Some(from) = self.map.cascade {
            self.map_cascade(from, fam);
            if self.map.cascade.is_some() {
                cx.notify();
            }
        }
        self.update_buckets(vh, cx);
    }

    fn map_full(&mut self, fam: Family, pk: u64, cx: &mut Context<Self>) {
        // A build is under way: the edits since are patched in once it lands.
        if self.map.building.is_some() {
            return;
        }
        let v = self.buffer.version();
        let pal = palette();
        self.text();
        let text = self.text_cache.1.clone();
        self.map.stats.0 += 1;
        if self.buffer.len_lines() <= BG_LINES {
            self.map.ink = std::sync::Arc::new(build(&text, fam, &pal));
            (self.map.version, self.map.family, self.map.palette, self.map.cascade) = (Some(v), Some(fam), pk, None);
            self.map.bkey = None;
            return;
        }
        self.map.building = Some(v);
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let ink = bg.spawn(async move { build(&text, fam, &pal) }).await;
            let _ = this.update(cx, |ed, cx| {
                ed.map.building = None;
                ed.map.ink = std::sync::Arc::new(ink);
                (ed.map.version, ed.map.family, ed.map.palette, ed.map.cascade) = (Some(v), Some(fam), pk, None);
                ed.map.bkey = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// Re-lex the lines the edits since the inks' version touched.
    fn map_patch(&mut self, changes: &[(usize, usize, usize)], fam: Family) {
        let v = self.buffer.version();
        self.map.version = Some(v);
        let Some((lo, hi)) = dirty_span(changes) else { return };
        let b = &self.buffer;
        let n = b.len_lines();
        let old_n = self.map.ink.len();
        if old_n == 0 {
            return;
        }
        let hi = hi.min(b.len_chars());
        let (l0, l1) = (b.pos_to_line_col(lo.min(hi)).0, b.pos_to_line_col(hi).0);
        let delta = n as isize - old_n as isize;
        // Old lines l0..=old_l1 became new lines l0..=l1; the lines after are the same text.
        let old_l1 = ((l1 as isize - delta).max(l0 as isize) as usize).min(old_n - 1);
        if l0 > old_l1 {
            self.map.version = None;
            return;
        }
        // The state the old text had after its last replaced line: the re-lexing can stop
        // once a line ends in the state it had before.
        let old_after = self.map.ink[old_l1].state;
        let pal = palette();
        let mut state = if l0 > 0 { self.map.ink.get(l0 - 1).map_or(NORMAL, |i| i.state) } else { NORMAL };
        let mut new: Vec<Ink> = Vec::with_capacity(l1 + 1 - l0);
        for l in l0..=l1.min(n - 1) {
            let ink = ink_of(&std::borrow::Cow::<str>::from(b.rope().line(l)), fam, state, &pal);
            state = ink.state;
            new.push(ink);
        }
        std::sync::Arc::make_mut(&mut self.map.ink).splice(l0..old_l1 + 1, new);
        self.map.stats.1 += l1 + 1 - l0;
        self.mark_dirty(l0, l1);
        if self.map.ink.len() != n {
            // Out of step (should not happen): start over next frame.
            self.map.version = None;
            return;
        }
        if old_after != state && l1 + 1 < n {
            self.map.cascade = Some(l1 + 1);
        }
    }

    /// Re-lex lines from `from` on until one ends in the state it ended in before.
    fn map_cascade(&mut self, from: usize, fam: Family) {
        let pal = palette();
        let n = self.map.ink.len().min(self.buffer.len_lines());
        let mut state = if from > 0 { self.map.ink.get(from - 1).map_or(NORMAL, |i| i.state) } else { NORMAL };
        let mut l = from;
        let stop = (from + CASCADE_STEP).min(n);
        let mut settled = false;
        while l < stop {
            let old = self.map.ink[l].state;
            let ink = ink_of(&std::borrow::Cow::<str>::from(self.buffer.rope().line(l)), fam, state, &pal);
            state = ink.state;
            std::sync::Arc::make_mut(&mut self.map.ink)[l] = ink;
            l += 1;
            if state == old {
                settled = true;
                break;
            }
        }
        self.map.stats.1 += l - from;
        if l > from {
            self.mark_dirty(from, l - 1);
        }
        self.map.cascade = if settled || l >= n { None } else { Some(l) };
    }

    fn mark_dirty(&mut self, a: usize, z: usize) {
        let merge = |d: Option<(usize, usize)>| Some(d.map_or((a, z), |(x, y)| (x.min(a), y.max(z))));
        self.map.dirty = merge(self.map.dirty);
        if self.map.bucket_job {
            self.map.job_dirty = merge(self.map.job_dirty);
        }
    }

    fn bucket_key(&self, vh: f32) -> BucketKey {
        let rows = self.display_rows();
        let k = self.map_k(vh);
        let count = ((rows as f32 * k).ceil() as usize).clamp(1, rows.max(1));
        let folds = self.folds.hidden.iter().fold(self.folds.hidden.len() as u64, |h, &(a, z)| h.wrapping_mul(31).wrapping_add((a * 7 + z) as u64));
        // Code Vision labels take rows too: buckets are summed row by row as with soft wraps.
        BucketKey { lines: self.map.ink.len(), rows, count, folds, wrap: self.wrap_active() || self.vision_active(), palette: self.map.palette }
    }

    fn update_buckets(&mut self, vh: f32, cx: &mut Context<Self>) {
        if self.map.ink.is_empty() || self.map.ink.len() != self.buffer.len_lines() {
            return;
        }
        let key = self.bucket_key(vh);
        let old = self.map.bkey;
        let same_shape = old.is_some_and(|o| o.count == key.count && o.folds == key.folds && o.wrap == key.wrap && o.palette == key.palette);
        if old == Some(key) {
            if let Some((a, z)) = self.map.dirty.take() {
                self.refill_buckets(a, z, &key);
            }
            return;
        }
        // A long file (the line count changed, or a fold): the buckets are summed on a
        // background thread, and until they land the old ones are shown, with the changed lines
        // refilled (one line off in thousands per pixel row).
        if key.lines > BG_LINES && !key.wrap {
            if same_shape {
                if let (Some(o), Some((a, z))) = (old, self.map.dirty.take()) {
                    self.refill_buckets(a, z, &o);
                }
            }
            if !self.map.bucket_job {
                self.spawn_buckets(key, cx);
            }
            return;
        }
        self.rebuild_buckets(key);
    }

    fn spawn_buckets(&mut self, key: BucketKey, cx: &mut Context<Self>) {
        let ink = self.map.ink.clone();
        let hidden = self.folds.hidden.clone();
        self.map.bucket_job = true;
        self.map.job_dirty = None;
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let buckets = bg.spawn(async move { sum_buckets(&ink, &hidden, &key) }).await;
            let _ = this.update(cx, |ed, cx| {
                ed.map.bucket_job = false;
                ed.map.buckets = buckets;
                ed.map.bkey = Some(key);
                // Edits made while it ran are refilled by the next frame.
                ed.map.dirty = ed.map.job_dirty.take();
                ed.map.stats.2 += 1;
                cx.notify();
            });
        })
        .detach();
    }

    /// The display row of each shown line, in order, via `f(line, row)`.
    fn for_each_row(&self, lines: std::ops::Range<usize>, mut f: impl FnMut(usize, usize)) {
        if self.wrap_active() || self.vision_active() {
            for l in lines {
                if !self.is_hidden_line(l) {
                    f(l, self.row_of(l));
                }
            }
            return;
        }
        walk_rows(&self.folds.hidden, lines, f);
    }

    fn is_hidden_line(&self, l: usize) -> bool {
        let h = &self.folds.hidden;
        let i = h.partition_point(|&(_, z)| z < l);
        h.get(i).is_some_and(|&(a, _)| a <= l)
    }

    fn rebuild_buckets(&mut self, key: BucketKey) {
        self.map.buckets = if key.wrap {
            let mut acc = vec![Acc::default(); key.count];
            let rows = key.rows.max(1);
            let ink = &self.map.ink;
            self.for_each_row(0..ink.len(), |l, r| acc[(r * key.count / rows).min(key.count - 1)].add(ink[l]));
            acc.into_iter().map(Acc::bucket).collect()
        } else {
            sum_buckets(&self.map.ink, &self.folds.hidden, &key)
        };
        self.map.bkey = Some(key);
        self.map.dirty = None;
        self.map.stats.2 += 1;
    }

    /// Recompute the buckets lines `a..=z` fall in.
    fn refill_buckets(&mut self, a: usize, z: usize, key: &BucketKey) {
        let rows = key.rows.max(1);
        let n = self.map.ink.len();
        let (a, z) = (a.min(n.saturating_sub(1)), z.min(n.saturating_sub(1)));
        let p0 = (self.row_of(a) * key.count / rows).min(key.count - 1);
        let p1 = (self.row_of(z) * key.count / rows).min(key.count - 1);
        // Rows of buckets p0..=p1, and the lines on them.
        let r0 = (p0 * rows).div_ceil(key.count);
        let r1 = ((p1 + 1) * rows).div_ceil(key.count).min(rows);
        let (la, lz) = (self.line_of_row(r0), if r1 >= rows { n } else { self.line_of_row(r1) });
        let mut acc = vec![Acc::default(); p1 + 1 - p0];
        let ink = &self.map.ink;
        self.for_each_row(la..lz.max(la), |l, r| {
            let p = (r * key.count / rows).min(key.count - 1);
            if (p0..=p1).contains(&p) {
                acc[p - p0].add(ink[l]);
            }
        });
        for (i, a) in acc.into_iter().enumerate() {
            self.map.buckets[p0 + i] = a.bucket();
        }
    }

    /// The shaded part in view on the map: (top, height), relative to the editor's top.
    fn map_region(&self, vh: f32) -> (f32, f32) {
        let k = self.map_k(vh);
        let lh = line_height();
        let top = self.scroll_y / lh * k;
        let h = (vh / lh * k).max(6.0);
        (top, h)
    }

    /// The map's quads: background, lines, and the shaded part in view.
    pub(super) fn map_paint(&self, bounds: Bounds<Pixels>, out: &mut Vec<PaintQuad>) {
        let vh = f32::from(bounds.size.height);
        let w = self.bar_w();
        let left = bounds.right() - px(w);
        out.push(fill(Bounds::new(point(left, bounds.top()), size(px(w), px(vh))), Theme::editor_bg()));
        out.push(fill(Bounds::new(point(left, bounds.top()), size(px(1.), px(vh))), Theme::divider().opacity(0.6)));
        if let Some(key) = self.map.bkey {
            let rows = key.rows.max(1);
            let k = self.map_k(vh);
            let bh = rows as f32 * k / key.count as f32;
            let h = if bh >= 2.0 { bh * 0.7 } else { bh.max(1.0) };
            let cw = (w - MARKS_W - 4.0).max(4.0) / COLS;
            let max_x = w - MARKS_W - 2.0;
            for (p, bk) in self.map.buckets.iter().enumerate() {
                if bk.x1 <= bk.x0 {
                    continue;
                }
                let x0 = 3.0 + bk.x0 as f32 * cw;
                if x0 >= max_x {
                    continue;
                }
                let x1 = (3.0 + bk.x1 as f32 * cw).min(max_x).max(x0 + 1.0);
                let c = Hsla::from(Rgba { r: bk.rgb[0] as f32 / 255.0, g: bk.rgb[1] as f32 / 255.0, b: bk.rgb[2] as f32 / 255.0, a: 0.85 });
                out.push(fill(Bounds::new(point(left + px(x0), bounds.top() + px(p as f32 * bh)), size(px(x1 - x0), px(h))), c));
            }
        }
        if self.max_scroll_y() > 0.0 {
            let (top, h) = self.map_region(vh);
            let hot = self.bar_hot(super::scroll::Bar::Vertical);
            // A light veil with a firmer edge above and below, brighter while hovered or dragged.
            let (veil, edge) = if hot { (0.16, 0.45) } else { (0.10, 0.30) };
            let at = |y: f32, hh: f32| Bounds::new(point(left + px(1.), bounds.top() + px(y)), size(px(w - 1.), px(hh)));
            out.push(fill(at(top, h), Theme::text().opacity(veil)));
            out.push(fill(at(top, 1.), Theme::text().opacity(edge)));
            out.push(fill(at(top + h - 1., 1.), Theme::text().opacity(edge)));
        }
    }

    /// A press on the map at editor-relative `y`: in the shaded part, grab it; elsewhere,
    /// center that point and grab the middle. Returns the grab offset.
    pub(super) fn map_down(&mut self, y: f32) -> f32 {
        let vh = self.layout.as_ref().map_or(600.0, |l| f32::from(l.bounds.size.height));
        let (top, h) = self.map_region(vh);
        if y >= top && y <= top + h {
            return y - top;
        }
        self.map_drag(y, h / 2.0);
        h / 2.0
    }

    /// Dragging the shaded part: its top follows the pointer less the grab offset.
    pub(super) fn map_drag(&mut self, y: f32, grab: f32) {
        let vh = self.layout.as_ref().map_or(600.0, |l| f32::from(l.bounds.size.height));
        let k = self.map_k(vh).max(1e-6);
        self.scroll_y = (((y - grab) / k) * line_height()).clamp(0.0, self.max_scroll_y());
    }

    /// The pointer moved over the editor (None: it left): the row under it on the map.
    pub(super) fn map_hover(&mut self, p: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let hover = p.and_then(|p| {
            let l = self.layout.as_ref()?;
            if !self.map_on() || self.drag.is_some() {
                return None;
            }
            let x = f32::from(p.x - l.bounds.left());
            let w = f32::from(l.bounds.size.width);
            let vh = f32::from(l.bounds.size.height);
            let y = f32::from(p.y - l.bounds.top());
            // The marks column shows the marks' tips instead.
            if x < w - self.bar_w() || x >= w - MARKS_W || !(0.0..vh).contains(&y) {
                return None;
            }
            let row = (y / self.map_k(vh)) as usize;
            (row < self.display_rows()).then_some((y, row))
        });
        if hover.map(|h| h.1) != self.map.hover.map(|h| h.1) {
            self.map.hover = hover;
            cx.notify();
        }
    }

    /// The hover preview: the code around the hovered point, left of the map.
    pub(super) fn render_map_preview(&self) -> Option<gpui::AnyElement> {
        use gpui::{div, prelude::*, HighlightStyle, StyledText};
        let (y, row) = self.map.hover?;
        let l = self.layout.as_ref()?;
        let n = self.buffer.len_lines();
        let mid = self.line_of_row(row);
        let first = mid.saturating_sub(PREVIEW_LINES / 2);
        let last = (first + PREVIEW_LINES).min(n);
        let text = &self.text_cache.1;
        let fresh = self.text_cache.0 == self.buffer.version();
        let digits = last.to_string().len();
        let mut body = String::new();
        let mut hl: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
        let dim = HighlightStyle { color: Some(Theme::text_dim()), ..Default::default() };
        for ln in first..last {
            let num = format!("{:>digits$}  ", ln + 1);
            hl.push((body.len()..body.len() + num.len(), dim));
            body.push_str(&num);
            let line = self.buffer.line(ln);
            let line = line.trim_end_matches(['\n', '\r']);
            let shown: String = line.chars().take(120).collect::<String>().replace('\t', "    ");
            let at = body.len();
            body.push_str(&shown);
            // Syntax colours where the tree's highlights map onto the shown text unchanged.
            if let (Some(s), true, false) = (self.syntax.as_ref(), fresh, line.contains('\t')) {
                let lb = self.buffer.rope().line_to_byte(ln);
                let le = lb + line.len();
                for sp in s.highlights(text, lb..le) {
                    let (a, z) = (sp.range.start.max(lb) - lb, sp.range.end.min(le).saturating_sub(lb));
                    if a < z && z <= shown.len() {
                        hl.push((at + a..at + z, HighlightStyle { color: Some(Theme::syntax(sp.kind)), ..Default::default() }));
                    }
                }
            }
            body.push('\n');
        }
        body.pop();
        hl.sort_by_key(|h| h.0.start);
        let vh = f32::from(l.bounds.size.height);
        let lh = brisk_settings::line_height() * 0.9;
        let box_h = lh * (last - first) as f32 + 16.0;
        let top = (y - box_h / 2.0).clamp(4.0, (vh - box_h - 4.0).max(4.0));
        let font = brisk_settings::editor_font();
        Some(
            div()
                .absolute()
                .right(px(self.bar_w() + 6.))
                .top(px(top))
                .max_w(px(560.))
                .px(px(10.))
                .py(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(Theme::divider())
                .bg(Theme::editor_bg())
                .shadow_md()
                .overflow_hidden()
                .font_family(font)
                .text_size(px(brisk_settings::font_size() * 0.9))
                .line_height(px(lh))
                .text_color(Theme::text())
                .whitespace_nowrap()
                .child(StyledText::new(body).with_highlights(hl))
                .into_any_element(),
        )
    }

    /// Smoke: (full builds, lines patched, bucket rebuilds, buckets, inks).
    #[cfg(feature = "smoke")]
    pub fn map_stats_for_smoke(&self) -> (usize, usize, usize, usize, usize) {
        (self.map.stats.0, self.map.stats.1, self.map.stats.2, self.map.buckets.len(), self.map.ink.len())
    }

    /// Smoke: whether the map's inks are current (no background build or cascade pending).
    #[cfg(feature = "smoke")]
    pub fn map_ready_for_smoke(&self) -> bool {
        self.map.version == Some(self.buffer.version())
            && self.map.building.is_none()
            && self.map.cascade.is_none()
            && self.map.bkey.is_some()
            && !self.map.bucket_job
    }

    /// Smoke: the map's quads for the editor's last bounds, and how long building them took.
    #[cfg(feature = "smoke")]
    pub fn map_paint_for_smoke(&self) -> (usize, Duration) {
        let Some(l) = self.layout.as_ref() else { return (0, Duration::ZERO) };
        let t = Instant::now();
        let mut q = Vec::new();
        self.map_paint(l.bounds, &mut q);
        (q.len(), t.elapsed())
    }

    /// Smoke: the colour of the bucket for a buffer line, as RGB.
    #[cfg(feature = "smoke")]
    pub fn map_ink_for_smoke(&self, line: usize) -> Option<(u8, u8, [u8; 3])> {
        self.map.ink.get(line).map(|i| (i.indent, i.end, i.rgb))
    }

    /// Smoke: hover / press / drag the map at an editor-relative y.
    #[cfg(feature = "smoke")]
    pub fn map_point_for_smoke(&self, y: f32) -> Option<Point<Pixels>> {
        let l = self.layout.as_ref()?;
        Some(point(l.bounds.right() - px(self.bar_w() / 2.0), l.bounds.top() + px(y)))
    }

    /// Smoke: bring the map up to date now; how long that took.
    #[cfg(feature = "smoke")]
    pub fn map_update_for_smoke(&mut self, cx: &mut Context<Self>) -> Duration {
        let t = Instant::now();
        let vh = self.layout.as_ref().map_or(600.0, |l| f32::from(l.bounds.size.height));
        self.update_map(vh, cx);
        t.elapsed()
    }

    /// Smoke: a press on the map at `p`, then a drag to `to`, through the scrollbar's handlers.
    #[cfg(feature = "smoke")]
    pub fn map_press_for_smoke(&mut self, p: Point<Pixels>, to: Option<Point<Pixels>>) -> bool {
        let pressed = self.scrollbar_down(p);
        if let (Some(q), Some(super::scroll::Drag::Map(grab)), Some(top)) = (to, self.drag, self.layout.as_ref().map(|l| l.bounds.top())) {
            self.map_drag(f32::from(q.y - top), grab);
        }
        self.drag = None;
        pressed
    }

    /// Smoke: whether the hover preview renders.
    #[cfg(feature = "smoke")]
    pub fn map_preview_for_smoke(&self) -> bool {
        self.render_map_preview().is_some()
    }

    /// Smoke: the vertical scrollbar's width.
    #[cfg(feature = "smoke")]
    pub fn bar_w_for_smoke(&self) -> f32 {
        self.bar_w()
    }

    #[cfg(feature = "smoke")]
    pub fn map_hover_for_smoke(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) -> Option<usize> {
        self.map_hover(Some(p), cx);
        self.map.hover.map(|h| self.line_of_row(h.1))
    }
}

/// The display row of each shown line in `lines`, via `f(line, row)`, without soft wraps:
/// `hidden` holds the folded line ranges (sorted, merged).
fn walk_rows(hidden: &[(usize, usize)], lines: std::ops::Range<usize>, mut f: impl FnMut(usize, usize)) {
    let mut h = hidden.partition_point(|&(_, z)| z < lines.start);
    // Hidden lines above `l`.
    let mut before: usize = hidden[..h].iter().map(|&(a, z)| z + 1 - a).sum();
    let mut l = lines.start;
    while l < lines.end {
        if let Some(&(a, z)) = hidden.get(h) {
            if l >= a {
                before += z + 1 - a;
                l = z + 1;
                h += 1;
                continue;
            }
        }
        f(l, l - before);
        l += 1;
    }
}

/// The buckets of all inks (no soft wraps).
fn sum_buckets(ink: &[Ink], hidden: &[(usize, usize)], key: &BucketKey) -> Vec<Bucket> {
    let mut acc = vec![Acc::default(); key.count];
    let rows = key.rows.max(1);
    walk_rows(hidden, 0..ink.len(), |l, r| acc[(r * key.count / rows).min(key.count - 1)].add(ink[l]));
    acc.into_iter().map(Acc::bucket).collect()
}

/// Sum of inks in one bucket.
#[derive(Clone, Copy, Default)]
struct Acc {
    x0: u8,
    x1: u8,
    w: u32,
    sum: [u32; 3],
}

impl Acc {
    fn add(&mut self, i: Ink) {
        if i.end <= i.indent {
            return;
        }
        let w = (i.end - i.indent) as u32;
        if self.w == 0 {
            (self.x0, self.x1) = (i.indent, i.end);
        } else {
            (self.x0, self.x1) = (self.x0.min(i.indent), self.x1.max(i.end));
        }
        self.w += w;
        for k in 0..3 {
            self.sum[k] += i.rgb[k] as u32 * w;
        }
    }

    fn bucket(self) -> Bucket {
        if self.w == 0 {
            return Bucket::default();
        }
        Bucket { x0: self.x0, x1: self.x1, rgb: [0, 1, 2].map(|k| (self.sum[k] / self.w) as u8) }
    }
}

/// The span of the final text the edits (start, removed, inserted; in order) touched, as
/// chars: (first, past the last).
fn dirty_span(changes: &[(usize, usize, usize)]) -> Option<(usize, usize)> {
    let mut span: Option<(usize, usize)> = None;
    for &(s, r, i) in changes {
        let map = |p: usize, end: bool| {
            if p < s || (p == s && !end) {
                p
            } else if p >= s + r {
                p - r + i
            } else if end {
                s + i
            } else {
                s
            }
        };
        span = Some(match span {
            None => (s, s + i),
            Some((a, z)) => (map(a, false).min(s), map(z, true).max(s + i)),
        });
    }
    span
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classes(line: &str, f: Family, state: u8) -> ([u32; CLASSES], u8) {
        let mut c = [0; CLASSES];
        let (_, _, s) = lex(line, f, state, &mut c);
        (c, s)
    }

    #[test]
    fn lexes_python() {
        let (c, s) = classes("    def f(x):  # note", Family::Python, NORMAL);
        assert_eq!(c[KEYWORD], 3);
        assert_eq!(c[COMMENT], 6);
        assert_eq!(s, NORMAL);
        let (c, s) = classes("x = \"\"\"start", Family::Python, NORMAL);
        assert_eq!((c[STRING], s), (8, TRIPLE_DOUBLE));
        let (c, s) = classes("still \"\"\" + 1", Family::Python, TRIPLE_DOUBLE);
        assert_eq!((c[STRING], c[NUMBER], s), (9, 1, NORMAL));
        let (c, _) = classes("@app.route('/')", Family::Python, NORMAL);
        assert_eq!((c[DECORATOR], c[STRING]), (10, 3));
    }

    #[test]
    fn lexes_c_like_and_sql() {
        let (c, s) = classes("let a = 1; /* open", Family::CLike, NORMAL);
        assert_eq!((c[KEYWORD], c[NUMBER], c[COMMENT], s), (3, 1, 7, BLOCK_COMMENT));
        let (c, s) = classes("close */ x // y", Family::CLike, BLOCK_COMMENT);
        assert_eq!((c[COMMENT], c[TEXT], s), (12, 1, NORMAL));
        let (c, s) = classes("const s = `a", Family::CLike, NORMAL);
        assert_eq!((c[STRING], s), (2, BACKTICK));
        let (c, _) = classes("SELECT a FROM t -- all", Family::Sql, NORMAL);
        assert_eq!((c[KEYWORD], c[COMMENT]), (10, 6));
        // Prose keeps its apostrophes as text.
        let (c, _) = classes("it's a 'word'", Family::Plain, NORMAL);
        assert_eq!(c[STRING], 0);
    }

    #[test]
    fn columns_and_colour() {
        let pal: Palette = [[1.0, 1.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3], [0.0; 3]];
        let i = ink_of("\tif x:", Family::Python, NORMAL, &pal);
        assert_eq!((i.indent, i.end), (4, 9));
        // "if" red (2), "x" and ":" white (2): half red, half white.
        assert_eq!(i.rgb, [255, 128, 128]);
        let blank = ink_of("   ", Family::Python, NORMAL, &pal);
        assert_eq!((blank.indent, blank.end), (0, 0));
        // Multi-byte characters count once.
        assert_eq!(ink_of("é = 1", Family::Python, NORMAL, &pal).end, 5);
    }

    #[test]
    fn edits_map_to_one_span() {
        // Type "ab" at 10 (two edits), then delete 3 chars at 2.
        assert_eq!(dirty_span(&[(10, 0, 1), (11, 0, 1), (2, 3, 0)]), Some((2, 9)));
        assert_eq!(dirty_span(&[(5, 2, 0)]), Some((5, 5)));
        assert_eq!(dirty_span(&[]), None);
    }

    #[test]
    fn builds_with_state() {
        let pal = [[0.5; 3]; CLASSES];
        let ink = build("a = '''\nin string\n'''\nb = 1", Family::Python, &pal);
        assert_eq!(ink.iter().map(|i| i.state).collect::<Vec<_>>(), vec![TRIPLE_SINGLE, TRIPLE_SINGLE, NORMAL, NORMAL]);
    }
}
