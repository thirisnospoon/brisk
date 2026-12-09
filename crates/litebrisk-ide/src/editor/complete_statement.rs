//! Code → Complete Current Statement (Ctrl+Shift+Enter), as in PyCharm for Python: closes
//! the open string and brackets of the line, adds the `:` a block statement needs, and starts
//! the next line (indented after the `:`). In other files it starts a new line.

use super::Editor;
use gpui::Context;

/// Keywords that open a block when they start a statement.
const BLOCK: &[&str] = &["if", "elif", "else", "for", "while", "try", "except", "finally", "with", "def", "class", "match", "case"];

impl Editor {
    pub fn complete_statement(&mut self, cx: &mut Context<Self>) {
        let python = self.is_python();
        let b = &mut self.buffer;
        let (line, _) = b.pos_to_line_col(b.primary().head);
        let text = b.line(line);
        let text = text.trim_end_matches(['\n', '\r']);
        let done = if python { complete_line(text) } else { text.to_string() };
        // One undo step: the completed line and the next one, indented after a `:`.
        let indent: String = text.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let extra = if done.split('#').next().unwrap_or("").trim_end().ends_with(':') { b.indent_unit.clone() } else { String::new() };
        let (s, e) = (b.line_start(line), b.line_end(line));
        let new = format!("{done}\n{indent}{extra}");
        let caret = s + new.chars().count();
        b.replace_ranges(vec![(s..e, new)]);
        b.set_caret(caret, false);
        self.ensure_caret_visible();
        cx.notify();
    }
}

/// The line with its string and brackets closed and, for a block statement, the `:`; a
/// trailing comment stays at the end.
pub fn complete_line(line: &str) -> String {
    let mut stack: Vec<char> = Vec::new();
    // The open string: its quote and whether it is triple.
    let mut string: Option<(char, bool)> = None;
    let mut comment: Option<usize> = None;
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        let (b, c) = chars[i];
        match string {
            Some((q, triple)) => {
                if c == '\\' {
                    i += 2;
                    continue;
                }
                if c == q {
                    if !triple {
                        string = None;
                    } else if chars.get(i + 1).is_some_and(|x| x.1 == q) && chars.get(i + 2).is_some_and(|x| x.1 == q) {
                        string = None;
                        i += 2;
                    }
                }
            }
            None => match c {
                '#' => {
                    comment = Some(b);
                    break;
                }
                '"' | '\'' => {
                    let triple = chars.get(i + 1).is_some_and(|x| x.1 == c) && chars.get(i + 2).is_some_and(|x| x.1 == c);
                    string = Some((c, triple));
                    if triple {
                        i += 2;
                    }
                }
                '(' => stack.push(')'),
                '[' => stack.push(']'),
                '{' => stack.push('}'),
                ')' | ']' | '}' if stack.last() == Some(&c) => {
                    stack.pop();
                }
                _ => {}
            },
        }
        i += 1;
    }
    let split = comment.unwrap_or(line.len());
    let code_end = line[..split].trim_end().len();
    let (code, tail) = (&line[..code_end], &line[code_end..]);
    let mut out = code.to_string();
    if let Some((q, triple)) = string {
        out.push_str(&if triple { q.to_string().repeat(3) } else { q.to_string() });
    }
    while let Some(c) = stack.pop() {
        out.push(c);
    }
    let t = out.trim_start();
    let t = t.strip_prefix("async ").unwrap_or(t);
    let first: String = t.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    let rest = &t[first.len()..];
    // `else`, `try`, `finally` alone; the others need something after them (`match(x)` and
    // `case = 1` are not statements of their own).
    let block = BLOCK.contains(&first.as_str())
        && match first.as_str() {
            "else" | "try" | "finally" => rest.trim().is_empty(),
            "match" | "case" => rest.starts_with(' ') && !rest.trim_start().starts_with('='),
            _ => rest.is_empty() || rest.starts_with([' ', '(', ':']),
        };
    if block && !out.trim_end().ends_with(':') && !out.trim().is_empty() {
        out.push(':');
    }
    out.push_str(tail);
    out
}

#[cfg(test)]
mod tests {
    use super::complete_line as c;

    #[test]
    fn closes_and_adds_the_colon() {
        assert_eq!(c("def area(self, x"), "def area(self, x):");
        assert_eq!(c("    if x > (1 + 2"), "    if x > (1 + 2):");
        assert_eq!(c("print(\"hi"), "print(\"hi\")");
        assert_eq!(c("x = [1, {2: (3"), "x = [1, {2: (3)}]");
        assert_eq!(c("else"), "else:");
        assert_eq!(c("try"), "try:");
        assert_eq!(c("async def f("), "async def f():");
        assert_eq!(c("for i in range(3)  # loop"), "for i in range(3):  # loop");
        assert_eq!(c("class A(B"), "class A(B):");
        assert_eq!(c("match command"), "match command:");
    }

    #[test]
    fn leaves_complete_lines_and_non_blocks() {
        assert_eq!(c("x = 1"), "x = 1");
        assert_eq!(c("if x:"), "if x:");
        assert_eq!(c("s = 'a # not a comment'"), "s = 'a # not a comment'");
        assert_eq!(c("iffy = 2"), "iffy = 2");
        assert_eq!(c("match(x)"), "match(x)");
        assert_eq!(c("case = 1"), "case = 1");
        assert_eq!(c("y = 'it\\'s"), "y = 'it\\'s'");
        assert_eq!(c(""), "");
        assert_eq!(c("s = \"\"\"doc"), "s = \"\"\"doc\"\"\"");
    }
}
