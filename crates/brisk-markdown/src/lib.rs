//! Markdown for the preview: the text parsed (CommonMark with GitHub's tables, task lists and
//! strikethrough) into a tree of blocks whose inline content is plain text plus styled ranges,
//! which is what the UI draws. Every top-level block knows its first source line, so the
//! preview can follow the editor's scroll position, and headings get GitHub's anchors so
//! `#section` links can find them.

use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use std::ops::Range;

/// Containers nested deeper than this are flattened into their parent: the tree is drawn by
/// recursion, and `>>>>>…` must not take the drawing down with it.
pub const MAX_DEPTH: usize = 24;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Document {
    pub blocks: Vec<Block>,
    /// Heading anchors (`getting-started`) and the top-level block that holds each.
    pub anchors: Vec<(String, usize)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    /// The first source line (0-based).
    pub line: usize,
    pub kind: BlockKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum BlockKind {
    Heading {
        level: u8,
        text: Rich,
        anchor: String,
    },
    /// Text and images in source order.
    Paragraph(Vec<Piece>),
    List {
        start: Option<u64>,
        items: Vec<Item>,
    },
    Quote(Vec<Block>),
    /// A fenced or indented code block: the fence's language (may be empty) and the code.
    Code {
        lang: String,
        text: String,
    },
    Table {
        aligns: Vec<Align>,
        head: Vec<Rich>,
        rows: Vec<Vec<Rich>>,
    },
    Rule,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    /// A task list item: checked or not.
    pub task: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    None,
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Text(Rich),
    Image(Image),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub src: String,
    pub alt: String,
    /// The link around the image (a badge), if any.
    pub link: Option<String>,
}

/// Text with styled byte ranges. Ranges of different styles may overlap (bold inside a link).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rich {
    pub text: String,
    pub spans: Vec<(Range<usize>, Style)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Style {
    Bold,
    Italic,
    Code,
    Strike,
    Link(String),
}

impl Rich {
    pub fn plain(text: &str) -> Self {
        Rich { text: text.to_string(), spans: Vec::new() }
    }

    /// The links with their ranges, in order.
    pub fn links(&self) -> impl Iterator<Item = (Range<usize>, &str)> {
        self.spans.iter().filter_map(|(r, s)| match s {
            Style::Link(u) => Some((r.clone(), u.as_str())),
            _ => None,
        })
    }
}

impl Document {
    /// The top-level block that shows source line `line`: the last one starting at or before it.
    pub fn block_at_line(&self, line: usize) -> Option<usize> {
        match self.blocks.partition_point(|b| b.line <= line) {
            0 if self.blocks.is_empty() => None,
            0 => Some(0),
            n => Some(n - 1),
        }
    }

    /// The top-level block of anchor `#name` (with or without the `#`).
    pub fn anchor(&self, name: &str) -> Option<usize> {
        let name = name.trim_start_matches('#').to_lowercase();
        self.anchors.iter().find(|(a, _)| *a == name).map(|(_, i)| *i)
    }

    /// Every image, at any depth, in document order.
    pub fn images(&self) -> Vec<&Image> {
        let mut out = Vec::new();
        let mut stack: Vec<&Block> = self.blocks.iter().rev().collect();
        while let Some(b) = stack.pop() {
            match &b.kind {
                BlockKind::Paragraph(pieces) => out.extend(pieces.iter().filter_map(|p| match p {
                    Piece::Image(i) => Some(i),
                    Piece::Text(_) => None,
                })),
                BlockKind::Quote(bs) => stack.extend(bs.iter().rev()),
                BlockKind::List { items, .. } => stack.extend(items.iter().rev().flat_map(|i| i.blocks.iter().rev())),
                _ => {}
            }
        }
        out
    }
}

/// GitHub's heading anchor: lower case, spaces to `-`, punctuation other than `-` and `_` gone.
pub fn slug(text: &str) -> String {
    let mut s = String::with_capacity(text.len());
    for c in text.trim().chars() {
        if c.is_alphanumeric() || c == '-' || c == '_' {
            s.extend(c.to_lowercase());
        } else if c == ' ' {
            s.push('-');
        }
    }
    s
}

fn align(a: &Alignment) -> Align {
    match a {
        Alignment::None => Align::None,
        Alignment::Left => Align::Left,
        Alignment::Center => Align::Center,
        Alignment::Right => Align::Right,
    }
}

/// Inline content being collected.
#[derive(Default)]
struct InlineBuf {
    pieces: Vec<Piece>,
    cur: Rich,
    /// Open styles with where they started in `cur.text`.
    open: Vec<(Style, usize)>,
    /// Inside an image: where its alt text starts, its source, and the link around it.
    image: Option<(usize, String)>,
}

impl InlineBuf {
    fn push_text(&mut self, t: &str) {
        self.cur.text.push_str(t);
    }

    fn open(&mut self, s: Style) {
        self.open.push((s, self.cur.text.len()));
    }

    fn close(&mut self, want: fn(&Style) -> bool) {
        if let Some(i) = self.open.iter().rposition(|(s, _)| want(s)) {
            let (s, start) = self.open.remove(i);
            let end = self.cur.text.len();
            if end > start {
                self.cur.spans.push((start..end, s));
            }
        }
    }

    fn link(&self) -> Option<String> {
        self.open.iter().rev().find_map(|(s, _)| match s {
            Style::Link(u) => Some(u.clone()),
            _ => None,
        })
    }

    /// Ends the text run before an image: styles still open continue in the next run.
    fn cut(&mut self) {
        let end = self.cur.text.len();
        let mut rest = Vec::new();
        for (s, start) in &self.open {
            if end > *start {
                self.cur.spans.push((*start..end, s.clone()));
            }
            rest.push((s.clone(), 0));
        }
        self.open = rest;
        let run = std::mem::take(&mut self.cur);
        if !run.text.trim().is_empty() {
            self.pieces.push(Piece::Text(trim_run(run)));
        }
    }

    fn finish(mut self) -> Vec<Piece> {
        let end = self.cur.text.len();
        for (s, start) in std::mem::take(&mut self.open) {
            if end > start {
                self.cur.spans.push((start..end, s));
            }
        }
        if !self.cur.text.trim().is_empty() {
            let run = std::mem::take(&mut self.cur);
            self.pieces.push(Piece::Text(trim_run(run)));
        }
        self.pieces
    }

    fn finish_rich(self) -> Rich {
        let mut out = Rich::default();
        for p in self.finish() {
            match p {
                Piece::Text(r) => {
                    let base = out.text.len();
                    if base > 0 {
                        out.text.push(' ');
                    }
                    let base = out.text.len();
                    out.text.push_str(&r.text);
                    out.spans.extend(r.spans.into_iter().map(|(rg, s)| (rg.start + base..rg.end + base, s)));
                }
                Piece::Image(i) => {
                    if !out.text.is_empty() {
                        out.text.push(' ');
                    }
                    out.text.push_str(&i.alt);
                }
            }
        }
        out
    }
}

/// Leading and trailing whitespace of a run dropped, the spans moved along.
fn trim_run(mut r: Rich) -> Rich {
    let lead = r.text.len() - r.text.trim_start().len();
    let keep = r.text.trim().len();
    if lead == 0 && keep == r.text.len() {
        return r;
    }
    r.text = r.text[lead..lead + keep].to_string();
    r.spans = r
        .spans
        .into_iter()
        .filter_map(|(rg, s)| {
            let a = rg.start.saturating_sub(lead).min(keep);
            let b = rg.end.saturating_sub(lead).min(keep);
            (b > a).then_some((a..b, s))
        })
        .collect();
    r
}

enum Frame {
    Quote(usize, Vec<Block>),
    List(usize, Option<u64>, Vec<Item>),
    Item(Item),
}

/// A table being read: its line, the alignments, the header, the rows, the row being read.
type TableBuf = (usize, Vec<Align>, Vec<Rich>, Vec<Vec<Rich>>, Vec<Rich>);

struct Builder {
    line_starts: Vec<usize>,
    out: Vec<Block>,
    frames: Vec<Frame>,
    /// Frames not pushed because the nesting was too deep (their ends are skipped too).
    skipped: Vec<bool>,
    inline: Option<(usize, InlineBuf)>,
    heading: Option<u8>,
    code: Option<(usize, String, String)>,
    html: Option<(usize, String)>,
    table: Option<TableBuf>,
}

impl Builder {
    fn line_of(&self, off: usize) -> usize {
        self.line_starts.partition_point(|&s| s <= off).saturating_sub(1)
    }

    fn container(&mut self) -> &mut Vec<Block> {
        for f in self.frames.iter_mut().rev() {
            match f {
                Frame::Quote(_, b) => return b,
                Frame::Item(i) => return &mut i.blocks,
                Frame::List(..) => {}
            }
        }
        &mut self.out
    }

    fn push(&mut self, line: usize, kind: BlockKind) {
        // A block directly in a list (no item open): only after malformed input; keep it.
        if let Some(Frame::List(_, _, items)) = self.frames.last_mut() {
            items.push(Item { task: None, blocks: vec![Block { line, kind }] });
            return;
        }
        self.container().push(Block { line, kind });
    }

    /// A tight list item's text arrives without a paragraph: it gets one implicitly.
    fn inline_buf(&mut self, off: usize) -> &mut InlineBuf {
        if self.inline.is_none() {
            let line = self.line_of(off);
            self.inline = Some((line, InlineBuf::default()));
        }
        &mut self.inline.as_mut().unwrap().1
    }

    fn end_paragraph(&mut self) {
        if let Some((line, buf)) = self.inline.take() {
            let pieces = buf.finish();
            if !pieces.is_empty() {
                self.push(line, BlockKind::Paragraph(pieces));
            }
        }
    }

    fn depth(&self) -> usize {
        self.frames.len()
    }

    fn event(&mut self, ev: Event, range: Range<usize>) {
        // Inside a code block or an HTML block everything is its text.
        if let Some((_, _, code)) = self.code.as_mut() {
            match ev {
                Event::Text(t) => code.push_str(&t),
                Event::End(TagEnd::CodeBlock) => {
                    let (line, lang, mut code) = self.code.take().unwrap();
                    if code.ends_with('\n') {
                        code.pop();
                    }
                    self.push(line, BlockKind::Code { lang, text: code });
                }
                _ => {}
            }
            return;
        }
        if let Some((_, html)) = self.html.as_mut() {
            match ev {
                Event::Html(t) | Event::Text(t) => html.push_str(&t),
                Event::End(TagEnd::HtmlBlock) => {
                    let (line, html) = self.html.take().unwrap();
                    let pieces = html_pieces(&html);
                    if !pieces.is_empty() {
                        self.push(line, BlockKind::Paragraph(pieces));
                    }
                }
                _ => {}
            }
            return;
        }
        match ev {
            Event::Start(tag) => self.start(tag, range),
            Event::End(end) => self.end(end),
            Event::Text(t) => self.inline_buf(range.start).push_text(&t),
            Event::Code(t) | Event::InlineMath(t) | Event::DisplayMath(t) => {
                let b = self.inline_buf(range.start);
                let start = b.cur.text.len();
                b.push_text(&t);
                let end = b.cur.text.len();
                b.cur.spans.push((start..end, Style::Code));
            }
            Event::InlineHtml(h) => {
                let h = h.trim().to_ascii_lowercase();
                if h.starts_with("<br") {
                    self.inline_buf(range.start).push_text("\n");
                }
            }
            Event::Html(h) => {
                // An HTML block's text outside `HtmlBlock` (should not happen); shown as text.
                let pieces = html_pieces(&h);
                let line = self.line_of(range.start);
                if !pieces.is_empty() {
                    self.push(line, BlockKind::Paragraph(pieces));
                }
            }
            Event::FootnoteReference(n) => self.inline_buf(range.start).push_text(&format!("[{n}]")),
            Event::SoftBreak => self.inline_buf(range.start).push_text(" "),
            Event::HardBreak => self.inline_buf(range.start).push_text("\n"),
            Event::Rule => {
                self.end_paragraph();
                let line = self.line_of(range.start);
                self.push(line, BlockKind::Rule);
            }
            Event::TaskListMarker(done) => {
                if let Some(Frame::Item(i)) = self.frames.last_mut() {
                    i.task = Some(done);
                }
            }
        }
    }

    fn start(&mut self, tag: Tag, range: Range<usize>) {
        let line = self.line_of(range.start);
        match tag {
            Tag::Paragraph => {
                self.end_paragraph();
                self.inline = Some((line, InlineBuf::default()));
            }
            Tag::Heading { level, .. } => {
                self.end_paragraph();
                self.heading = Some(level as u8);
                self.inline = Some((line, InlineBuf::default()));
            }
            Tag::BlockQuote(_) | Tag::List(_) | Tag::Item | Tag::FootnoteDefinition(_) | Tag::DefinitionList => {
                self.end_paragraph();
                if self.depth() >= MAX_DEPTH {
                    self.skipped.push(true);
                    return;
                }
                self.skipped.push(false);
                self.frames.push(match tag {
                    Tag::List(start) => Frame::List(line, start, Vec::new()),
                    Tag::Item => Frame::Item(Item::default()),
                    _ => Frame::Quote(line, Vec::new()),
                });
            }
            Tag::CodeBlock(kind) => {
                self.end_paragraph();
                let lang = match kind {
                    CodeBlockKind::Fenced(l) => l.split(|c: char| c.is_whitespace() || c == ',' || c == '{').next().unwrap_or("").to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                self.code = Some((line, lang, String::new()));
            }
            Tag::HtmlBlock => {
                self.end_paragraph();
                self.html = Some((line, String::new()));
            }
            Tag::Table(aligns) => {
                self.end_paragraph();
                self.table = Some((line, aligns.iter().map(align).collect(), Vec::new(), Vec::new(), Vec::new()));
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(t) = self.table.as_mut() {
                    t.4.clear();
                }
            }
            Tag::TableCell => self.inline = Some((line, InlineBuf::default())),
            Tag::Emphasis => self.inline_buf(range.start).open(Style::Italic),
            Tag::Strong => self.inline_buf(range.start).open(Style::Bold),
            Tag::Strikethrough => self.inline_buf(range.start).open(Style::Strike),
            Tag::Link { dest_url, .. } => self.inline_buf(range.start).open(Style::Link(dest_url.to_string())),
            Tag::Image { dest_url, .. } => {
                let b = self.inline_buf(range.start);
                let at = b.cur.text.len();
                b.image = Some((at, dest_url.to_string()));
            }
            Tag::DefinitionListTitle | Tag::DefinitionListDefinition => {
                self.end_paragraph();
                self.inline = Some((line, InlineBuf::default()));
            }
            Tag::Superscript | Tag::Subscript | Tag::MetadataBlock(_) => {}
        }
    }

    fn end(&mut self, end: TagEnd) {
        match end {
            TagEnd::Paragraph | TagEnd::DefinitionListTitle | TagEnd::DefinitionListDefinition => self.end_paragraph(),
            TagEnd::Heading(_) => {
                let level = self.heading.take().unwrap_or(1);
                if let Some((line, buf)) = self.inline.take() {
                    let text = buf.finish_rich();
                    let anchor = slug(&text.text);
                    self.push(line, BlockKind::Heading { level, text, anchor });
                }
            }
            TagEnd::BlockQuote(_) | TagEnd::List(_) | TagEnd::Item | TagEnd::FootnoteDefinition | TagEnd::DefinitionList => {
                self.end_paragraph();
                if self.skipped.pop().unwrap_or(true) {
                    return;
                }
                match self.frames.pop() {
                    Some(Frame::Quote(line, blocks)) => self.push(line, BlockKind::Quote(blocks)),
                    Some(Frame::List(line, start, items)) => self.push(line, BlockKind::List { start, items }),
                    Some(Frame::Item(item)) => match self.frames.last_mut() {
                        Some(Frame::List(_, _, items)) => items.push(item),
                        _ => {
                            let line = item.blocks.first().map_or(0, |b| b.line);
                            for b in item.blocks {
                                self.push(b.line.max(line), b.kind);
                            }
                        }
                    },
                    None => {}
                }
            }
            TagEnd::TableCell => {
                let cell = self.inline.take().map(|(_, b)| b.finish_rich()).unwrap_or_default();
                if let Some(t) = self.table.as_mut() {
                    t.4.push(cell);
                }
            }
            TagEnd::TableHead => {
                if let Some(t) = self.table.as_mut() {
                    t.2 = std::mem::take(&mut t.4);
                }
            }
            TagEnd::TableRow => {
                if let Some(t) = self.table.as_mut() {
                    let row = std::mem::take(&mut t.4);
                    t.3.push(row);
                }
            }
            TagEnd::Table => {
                if let Some((line, aligns, head, rows, _)) = self.table.take() {
                    self.push(line, BlockKind::Table { aligns, head, rows });
                }
            }
            TagEnd::Emphasis => self.close(|s| *s == Style::Italic),
            TagEnd::Strong => self.close(|s| *s == Style::Bold),
            TagEnd::Strikethrough => self.close(|s| *s == Style::Strike),
            TagEnd::Link => self.close(|s| matches!(s, Style::Link(_))),
            TagEnd::Image => {
                let Some((_, b)) = self.inline.as_mut() else { return };
                let Some((at, src)) = b.image.take() else { return };
                let alt = b.cur.text.get(at..).unwrap_or("").to_string();
                b.cur.text.truncate(at);
                b.cur.spans.retain(|(r, _)| r.end <= at);
                let link = b.link();
                b.cut();
                b.pieces.push(Piece::Image(Image { src, alt, link }));
            }
            TagEnd::CodeBlock | TagEnd::HtmlBlock | TagEnd::Superscript | TagEnd::Subscript | TagEnd::MetadataBlock(_) => {}
        }
    }

    fn close(&mut self, want: fn(&Style) -> bool) {
        if let Some((_, b)) = self.inline.as_mut() {
            b.close(want);
        }
    }

    fn finish(mut self) -> Document {
        self.end_paragraph();
        // Unclosed containers (cannot happen with pulldown-cmark, which closes everything).
        while let Some(f) = self.frames.pop() {
            match f {
                Frame::Quote(line, blocks) => self.push(line, BlockKind::Quote(blocks)),
                Frame::List(line, start, items) => self.push(line, BlockKind::List { start, items }),
                Frame::Item(item) => self.container().extend(item.blocks),
            }
        }
        let mut anchors: Vec<(String, usize)> = Vec::new();
        for (i, b) in self.out.iter().enumerate() {
            collect_anchors(b, i, &mut anchors);
        }
        Document { blocks: self.out, anchors }
    }
}

/// Anchors of the headings in `b` (top-level index `top`); repeats get `-1`, `-2`, as on GitHub.
/// The stack keeps nesting from recursing.
fn collect_anchors(b: &Block, top: usize, out: &mut Vec<(String, usize)>) {
    let mut stack = vec![b];
    while let Some(b) = stack.pop() {
        match &b.kind {
            BlockKind::Heading { anchor, .. } => {
                let mut name = anchor.clone();
                let mut n = 0;
                while out.iter().any(|(a, _)| *a == name) {
                    n += 1;
                    name = format!("{anchor}-{n}");
                }
                out.push((name, top));
            }
            BlockKind::Quote(bs) => stack.extend(bs.iter().rev()),
            BlockKind::List { items, .. } => stack.extend(items.iter().rev().flat_map(|i| i.blocks.iter().rev())),
            _ => {}
        }
    }
}

/// An HTML block as the preview shows it: `<img>` tags become images, other tags are dropped
/// and the text between them stays (README headers with a centered logo and badges).
fn html_pieces(html: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut text = String::new();
    let mut link: Option<String> = None;
    let mut rest = html;
    let flush = |text: &mut String, pieces: &mut Vec<Piece>| {
        let t = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !t.is_empty() {
            pieces.push(Piece::Text(Rich::plain(&decode_entities(&t))));
        }
        text.clear();
    };
    while let Some(lt) = rest.find('<') {
        text.push_str(&rest[..lt]);
        let Some(gt) = rest[lt..].find('>') else {
            text.push_str(&rest[lt..]);
            rest = "";
            break;
        };
        let tag = &rest[lt + 1..lt + gt];
        rest = &rest[lt + gt + 1..];
        let lower = tag.to_ascii_lowercase();
        let name = lower.trim_start_matches('/').split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("");
        match name {
            "img" => {
                flush(&mut text, &mut pieces);
                if let Some(src) = attr(tag, "src") {
                    pieces.push(Piece::Image(Image { src, alt: attr(tag, "alt").unwrap_or_default(), link: link.clone() }));
                }
            }
            "a" if !lower.starts_with('/') => link = attr(tag, "href"),
            "a" => link = None,
            "br" | "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "li" | "tr" => text.push(' '),
            _ => {}
        }
    }
    text.push_str(rest);
    flush(&mut text, &mut pieces);
    pieces
}

/// The value of attribute `name` in a tag's inside (`img src="a.png" alt='x'`).
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(name) {
        let at = from + i;
        from = at + name.len();
        let before_ok = at == 0 || lower.as_bytes()[at - 1].is_ascii_whitespace();
        let after = lower[from..].trim_start();
        if !before_ok || !after.starts_with('=') {
            continue;
        }
        let v = tag[tag.len() - after.len() + 1..].trim_start();
        let (q, body) = match v.chars().next() {
            Some(q @ ('"' | '\'')) => (Some(q), &v[1..]),
            _ => (None, v),
        };
        let end = match q {
            Some(q) => body.find(q).unwrap_or(body.len()),
            None => body.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(body.len()),
        };
        // As a browser reads it: `&#92;&#92;host` is `\\host` (the preview checks the
        // decoded value).
        return Some(decode_entities(&body[..end]));
    }
    None
}

/// HTML character references in one pass: the common named ones and every numeric one
/// (`&#92;`, `&#x5C;`). Unknown ones stay as written.
fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.char_indices().take(12).find(|&(_, c)| c == ';').map(|(j, _)| j);
        let decoded = end.and_then(|e| {
            let name = &rest[1..e];
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => ' ',
                _ => {
                    let num = name.strip_prefix('#')?;
                    let n = match num.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => num.parse().ok()?,
                    };
                    char::from_u32(n).filter(|c| *c != '\0')?
                }
            };
            Some((c, e + 1))
        });
        match decoded {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Parse Markdown text into the preview's blocks.
pub fn parse(text: &str) -> Document {
    let mut line_starts = vec![0];
    line_starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_FOOTNOTES;
    let mut b =
        Builder { line_starts, out: Vec::new(), frames: Vec::new(), skipped: Vec::new(), inline: None, heading: None, code: None, html: None, table: None };
    for (ev, range) in Parser::new_ext(text, opts).into_offset_iter() {
        b.event(ev, range);
    }
    b.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rich(b: &Block) -> &Rich {
        match &b.kind {
            BlockKind::Paragraph(p) => match &p[0] {
                Piece::Text(r) => r,
                p => panic!("not text: {p:?}"),
            },
            BlockKind::Heading { text, .. } => text,
            k => panic!("not text: {k:?}"),
        }
    }

    #[test]
    fn headings_and_paragraphs_with_lines() {
        let d = parse("# Title\n\nSome **bold** and *it* `code` ~~gone~~.\n\n## Next Part!\n");
        assert_eq!(d.blocks.len(), 3);
        assert!(matches!(&d.blocks[0].kind, BlockKind::Heading { level: 1, anchor, .. } if anchor == "title"));
        assert_eq!(d.blocks[1].line, 2);
        let r = rich(&d.blocks[1]);
        assert_eq!(r.text, "Some bold and it code gone.");
        let styled = |s: Style| r.spans.iter().find(|(_, x)| *x == s).map(|(rg, _)| &r.text[rg.clone()]);
        assert_eq!(styled(Style::Bold), Some("bold"));
        assert_eq!(styled(Style::Italic), Some("it"));
        assert_eq!(styled(Style::Code), Some("code"));
        assert_eq!(styled(Style::Strike), Some("gone"));
        assert_eq!(d.blocks[2].line, 4);
        assert_eq!(d.anchor("#next-part"), Some(2));
        assert_eq!(d.block_at_line(3), Some(1));
        assert_eq!(d.block_at_line(100), Some(2));
    }

    #[test]
    fn links_and_soft_breaks() {
        let d = parse("See [the docs](https://x.org/docs) and\n[local](src/a.py).\n");
        let r = rich(&d.blocks[0]);
        assert_eq!(r.text, "See the docs and local.");
        let links: Vec<_> = r.links().map(|(rg, u)| (&r.text[rg], u.to_string())).collect();
        assert_eq!(links, vec![("the docs", "https://x.org/docs".to_string()), ("local", "src/a.py".to_string())]);
    }

    #[test]
    fn nested_and_task_lists() {
        let d = parse("- [x] done\n- [ ] todo\n  1. one\n  2. two\n- plain\n");
        let BlockKind::List { start: None, items } = &d.blocks[0].kind else { panic!("{:?}", d.blocks) };
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].task, Some(true));
        assert_eq!(items[1].task, Some(false));
        assert_eq!(items[2].task, None);
        assert_eq!(rich(&items[0].blocks[0]).text, "done");
        let BlockKind::List { start: Some(1), items: inner } = &items[1].blocks[1].kind else { panic!("{:?}", items[1]) };
        assert_eq!(inner.len(), 2);
        assert_eq!(rich(&inner[1].blocks[0]).text, "two");
    }

    #[test]
    fn quotes_code_rules_tables() {
        let d = parse("> quoted\n> more\n\n```python\nx = 1\n```\n\n---\n\n| a | b |\n|:--|--:|\n| 1 | **2** |\n");
        assert!(matches!(&d.blocks[0].kind, BlockKind::Quote(b) if rich(&b[0]).text == "quoted more"));
        assert_eq!(d.blocks[1].kind, BlockKind::Code { lang: "python".into(), text: "x = 1".into() });
        assert_eq!(d.blocks[1].line, 3);
        assert_eq!(d.blocks[2].kind, BlockKind::Rule);
        let BlockKind::Table { aligns, head, rows } = &d.blocks[3].kind else { panic!() };
        assert_eq!(aligns, &[Align::Left, Align::Right]);
        assert_eq!(head.iter().map(|h| h.text.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(rows[0][1].text, "2");
        assert_eq!(rows[0][1].spans[0].1, Style::Bold);
    }

    #[test]
    fn images_and_badges() {
        let d = parse("Logo: ![the logo](img/logo.png) end\n\n[![CI](https://b/ci.svg)](https://ci)\n");
        let BlockKind::Paragraph(p) = &d.blocks[0].kind else { panic!() };
        assert_eq!(p.len(), 3);
        assert_eq!(p[1], Piece::Image(Image { src: "img/logo.png".into(), alt: "the logo".into(), link: None }));
        let BlockKind::Paragraph(p) = &d.blocks[1].kind else { panic!() };
        assert_eq!(p, &[Piece::Image(Image { src: "https://b/ci.svg".into(), alt: "CI".into(), link: Some("https://ci".into()) })]);
    }

    #[test]
    fn html_blocks_keep_images_and_text() {
        let d = parse("<p align=\"center\">\n  <img src=\"docs/logo.svg\" alt='Logo' width=200>\n  <b>Fast</b> &amp; small\n</p>\n");
        let BlockKind::Paragraph(p) = &d.blocks[0].kind else { panic!("{:?}", d.blocks) };
        assert_eq!(p[0], Piece::Image(Image { src: "docs/logo.svg".into(), alt: "Logo".into(), link: None }));
        assert!(matches!(&p[1], Piece::Text(r) if r.text == "Fast & small"));
    }

    /// Attribute values are read as a browser reads them, so the preview's checks see the
    /// real path (here a network share written with character references).
    #[test]
    fn html_attributes_are_decoded() {
        let d = parse("<p>\n<a href=\"https://x/?a=1&amp;b=2\"><img src=\"&#92;&#x5C;host&#92;share&#92;a.png\" alt=\"a &lt; b\"></a>\n</p>\n");
        let BlockKind::Paragraph(p) = &d.blocks[0].kind else { panic!("{:?}", d.blocks) };
        assert_eq!(p[0], Piece::Image(Image { src: r"\\host\share\a.png".into(), alt: "a < b".into(), link: Some("https://x/?a=1&b=2".into()) }));
        assert_eq!(decode_entities("&amp;lt; &unknown; & &#0; &#x110000; caf&#233;"), "&lt; &unknown; & &#0; &#x110000; café");
        assert_eq!(d.images().len(), 1);
        let d = parse("- item\n\n  > ![a](one.png)\n\n![b](two.png)\n");
        let srcs: Vec<&str> = d.images().iter().map(|i| i.src.as_str()).collect();
        assert_eq!(srcs, ["one.png", "two.png"]);
    }

    #[test]
    fn duplicate_anchors_and_slugs() {
        assert_eq!(slug("What's New in 0.7?"), "whats-new-in-07");
        let d = parse("# Usage\n\ntext\n\n# Usage\n");
        assert_eq!(d.anchor("usage"), Some(0));
        assert_eq!(d.anchor("usage-1"), Some(2));
    }

    #[test]
    fn deep_nesting_is_flattened() {
        let text = ">".repeat(5000) + " deep\n";
        let d = parse(&text);
        let mut depth = 0;
        let mut b = &d.blocks[0];
        while let BlockKind::Quote(inner) = &b.kind {
            depth += 1;
            b = &inner[0];
        }
        assert!(depth <= MAX_DEPTH, "{depth}");
        assert_eq!(rich(b).text, "deep");
    }

    #[test]
    fn empty_and_unicode() {
        assert!(parse("").blocks.is_empty());
        let d = parse("Привет **мир** ✓\n");
        let r = rich(&d.blocks[0]);
        let (rg, _) = &r.spans[0];
        assert_eq!(&r.text[rg.clone()], "мир");
    }
}
