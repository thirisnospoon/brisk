//! Very long lines (a SQL dump's `INSERT`, minified JavaScript): only the part in view is
//! highlighted and shaped, plus a margin on each side. Shaping a 600 KB line takes most of
//! a second, and a dump has one such line per table. Outside that part, each character
//! counts as one column (`char_w`), as the horizontal scroll range already does.

use gpui::{Pixels, ShapedLine, SharedString, TextRun, Window};
use std::ops::{Deref, Range};
use text::TextRope;

/// Lines longer than this (in bytes) are shaped by the part in view.
pub const LONG_LINE_BYTES: usize = 4096;
/// Columns shaped beyond each side of the view, so a short sideways scroll needs no new shaping.
const MARGIN_COLS: usize = 200;

/// A shaped buffer line as the editor paints it and finds positions in it.
pub struct RowLine {
    pub shaped: ShapedLine,
    part: Option<Part>,
}

/// The shaped part of a long line, and what positions outside it are counted from.
struct Part {
    rope: TextRope,
    /// The line's first byte and first char in the rope.
    line_byte: usize,
    line_char: usize,
    /// The shaped bytes of the line, and where they start and end on screen.
    bytes: Range<usize>,
    x0: Pixels,
    x1: Pixels,
    len: usize,
    char_w: Pixels,
}

impl Deref for RowLine {
    type Target = ShapedLine;
    fn deref(&self) -> &ShapedLine {
        &self.shaped
    }
}

impl From<ShapedLine> for RowLine {
    fn from(shaped: ShapedLine) -> Self {
        RowLine { shaped, part: None }
    }
}

impl RowLine {
    pub fn x_for_index(&self, index: usize) -> Pixels {
        let Some(p) = &self.part else { return self.shaped.x_for_index(index) };
        let index = index.min(p.len);
        if index < p.bytes.start {
            p.x0 - p.char_w * p.chars(index..p.bytes.start) as f32
        } else if index > p.bytes.end {
            p.x1 + p.char_w * p.chars(p.bytes.end..index) as f32
        } else {
            self.shaped.x_for_index(index)
        }
    }

    pub fn closest_index_for_x(&self, x: Pixels) -> usize {
        let Some(p) = &self.part else { return self.shaped.closest_index_for_x(x) };
        if x < p.x0 {
            let back = ((p.x0 - x) / p.char_w).round() as usize;
            p.byte_back(p.bytes.start, back)
        } else if x > p.x1 {
            let on = ((x - p.x1) / p.char_w).round() as usize;
            p.byte_on(p.bytes.end, on)
        } else {
            self.shaped.closest_index_for_x(x)
        }
    }

    pub fn index_for_x(&self, x: Pixels) -> Option<usize> {
        let Some(p) = &self.part else { return self.shaped.index_for_x(x) };
        if x >= self.shaped.width {
            None
        } else if x < p.x0 {
            Some(p.byte_back(p.bytes.start, ((p.x0 - x) / p.char_w).ceil() as usize))
        } else if x > p.x1 {
            Some(p.byte_on(p.bytes.end, ((x - p.x1) / p.char_w).floor() as usize))
        } else {
            self.shaped.index_for_x(x)
        }
    }
}

impl Part {
    fn chars(&self, r: Range<usize>) -> usize {
        self.rope.byte_to_char(self.line_byte + r.end) - self.rope.byte_to_char(self.line_byte + r.start)
    }

    fn byte_back(&self, from: usize, n: usize) -> usize {
        let c = self.rope.byte_to_char(self.line_byte + from).saturating_sub(n).max(self.line_char);
        self.rope.char_to_byte(c) - self.line_byte
    }

    fn byte_on(&self, from: usize, n: usize) -> usize {
        let c = self.rope.byte_to_char(self.line_byte + from) + n;
        (self.rope.char_to_byte(c.min(self.rope.len_chars())) - self.line_byte).min(self.len)
    }
}

/// The bytes of line `line` (of `len` bytes) to shape when the view shows `view_x` of it
/// (in pixels from column 0): whole columns, a margin on each side.
pub fn shown_bytes(rope: &TextRope, line: usize, len: usize, view_x: Range<f32>, char_w: f32) -> Range<usize> {
    let line_char = rope.line_to_char(line);
    let line_byte = rope.char_to_byte(line_char);
    let line_chars = rope.byte_to_char(line_byte + len) - line_char;
    let c0 = ((view_x.start / char_w).floor().max(0.0) as usize).saturating_sub(MARGIN_COLS).min(line_chars);
    let c1 = ((view_x.end / char_w).ceil().max(0.0) as usize + MARGIN_COLS).clamp(c0, line_chars);
    rope.char_to_byte(line_char + c0) - line_byte..rope.char_to_byte(line_char + c1) - line_byte
}

/// Shapes `piece`, the bytes `bytes` of line `line` (of `len` bytes), coloured by `runs`, and
/// places it in the line.
#[allow(clippy::too_many_arguments)]
pub fn shape(
    window: &mut Window,
    rope: &TextRope,
    line: usize,
    len: usize,
    bytes: Range<usize>,
    piece: String,
    runs: &[TextRun],
    font_size: Pixels,
    char_w: Pixels,
) -> RowLine {
    let line_char = rope.line_to_char(line);
    let line_byte = rope.char_to_byte(line_char);
    let before = rope.byte_to_char(line_byte + bytes.start) - line_char;
    let after = rope.byte_to_char(line_byte + len) - rope.byte_to_char(line_byte + bytes.end);
    let piece = window.text_system().shape_line(SharedString::from(piece), font_size, runs, None);
    let x0 = char_w * before as f32;
    let x1 = x0 + piece.width;
    let shaped = piece.placed(bytes.start, x0, x1 + char_w * after as f32, len);
    RowLine { shaped, part: Some(Part { rope: rope.clone(), line_byte, line_char, bytes, x0, x1, len, char_w }) }
}
