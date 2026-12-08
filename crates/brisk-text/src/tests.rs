use super::*;

fn buf(t: &str) -> Buffer {
    Buffer::new(t)
}

#[test]
fn typing_and_undo_grouping() {
    let mut b = buf("");
    for c in "hello".chars() {
        b.type_char(c);
    }
    assert_eq!(b.text(), "hello");
    b.undo();
    assert_eq!(b.text(), "", "consecutive typing is one undo step");
    b.redo();
    assert_eq!(b.text(), "hello");
}

#[test]
fn auto_pairs() {
    let mut b = buf("");
    b.type_char('(');
    assert_eq!(b.text(), "()");
    assert_eq!(b.primary().head, 1);
    b.type_char(')');
    assert_eq!(b.text(), "()");
    assert_eq!(b.primary().head, 2);

    let mut b = buf("x");
    b.set_caret(1, false);
    b.type_char('\'');
    assert_eq!(b.text(), "x'", "no pair after identifier char");
}

#[test]
fn backspace_removes_empty_pair_and_indent() {
    let mut b = buf("()");
    b.set_caret(1, false);
    b.backspace();
    assert_eq!(b.text(), "");

    let mut b = buf("        x");
    b.set_caret(8, false);
    b.backspace();
    assert_eq!(b.text(), "    x");
}

#[test]
fn smart_newline_python() {
    let mut b = buf("def f():");
    b.set_caret(8, false);
    b.newline();
    assert_eq!(b.text(), "def f():\n    ");
    assert_eq!(b.primary().head, 13);

    let mut b = buf("f()");
    b.set_caret(2, false);
    b.newline();
    assert_eq!(b.text(), "f(\n    \n)");
    assert_eq!(b.pos_to_line_col(b.primary().head), (1, 4));
}

#[test]
fn duplicate_and_delete_line() {
    let mut b = buf("a\nbc\nd");
    b.set_caret(3, false); // line 1, col 1
    b.duplicate();
    assert_eq!(b.text(), "a\nbc\nbc\nd");
    assert_eq!(b.pos_to_line_col(b.primary().head), (2, 1));
    b.delete_lines();
    assert_eq!(b.text(), "a\nbc\nd");
    b.set_caret(b.len_chars(), false);
    b.delete_lines();
    assert_eq!(b.text(), "a\nbc");
}

#[test]
fn move_lines() {
    let mut b = buf("one\ntwo\nthree");
    b.set_caret(5, false); // "two", col 1
    b.move_lines(true);
    assert_eq!(b.text(), "two\none\nthree");
    assert_eq!(b.pos_to_line_col(b.primary().head), (0, 1));
    b.move_lines(false);
    b.move_lines(false);
    assert_eq!(b.text(), "one\nthree\ntwo");
    assert_eq!(b.pos_to_line_col(b.primary().head), (2, 1));
}

#[test]
fn comment_toggle() {
    let mut b = buf("    x = 1\n    y = 2");
    b.select_all();
    b.toggle_line_comment();
    assert_eq!(b.text(), "#     x = 1\n#     y = 2");
    b.toggle_line_comment();
    assert_eq!(b.text(), "    x = 1\n    y = 2");
}

#[test]
fn comment_toggle_blank_lines_and_partial_selection() {
    // Blank lines inside the selection stay as they are, both ways.
    let mut b = buf("def f():\n\n    return 1\n");
    b.select_all();
    b.toggle_line_comment();
    assert_eq!(b.text(), "# def f():\n\n#     return 1\n");
    b.toggle_line_comment();
    assert_eq!(b.text(), "def f():\n\n    return 1\n");
    // Selection ending at column 0 of the next line leaves that line alone.
    let mut b = buf("a = 1\nb = 2\nc = 3");
    b.selections = vec![Selection { anchor: 0, head: 12, goal_col: None }];
    b.toggle_line_comment();
    assert_eq!(b.text(), "# a = 1\n# b = 2\nc = 3");
    // Only blank lines: they get the marker (PyCharm does the same).
    let mut b = buf("x\n\n\ny");
    b.selections = vec![Selection { anchor: 2, head: 4, goal_col: None }];
    b.toggle_line_comment();
    assert_eq!(b.text(), "x\n# \n# \ny");
    // Mixed: some commented, some not -> all get commented; "#x" without a space uncomments.
    let mut b = buf("#x\ny");
    b.select_all();
    b.toggle_line_comment();
    assert_eq!(b.text(), "# #x\n# y");
    let mut b = buf("#x\n#y");
    b.select_all();
    b.toggle_line_comment();
    assert_eq!(b.text(), "x\ny");
}

#[test]
fn mouse_carets_and_unit_drags() {
    let mut b = buf("alpha beta gamma\nsecond line\nthird");
    b.selections = vec![Selection::caret(0)];
    b.toggle_caret(6);
    assert_eq!(b.selections.len(), 2);
    // Again on the same spot: removed; the last caret is never removed.
    b.toggle_caret(6);
    assert_eq!(b.selections.len(), 1);
    b.toggle_caret(0);
    assert_eq!(b.selections.len(), 1);
    b.toggle_caret(3);
    assert_eq!(b.selections.len(), 2);
    // Double click on "beta" then drag to "gamma" / back to "alpha": whole words.
    b.select_units_to(6..10, 13, false);
    assert_eq!(b.primary().range(), 6..16);
    b.select_units_to(6..10, 2, false);
    assert_eq!((b.primary().anchor, b.primary().head), (10, 0));
    // Triple click on line 1, drag into line 2: whole lines.
    b.select_units_to(17..29, 31, true);
    assert_eq!(b.primary().range(), 17..34);
}

#[test]
fn comment_on_a_blank_line() {
    // Ctrl+/ on an empty line: "# " and the caret after it, on the same line.
    let mut b = buf("def f():\n\n    pass");
    b.selections = vec![Selection::caret(9)];
    b.toggle_line_comment();
    assert_eq!(b.text(), "def f():\n# \n    pass");
    assert_eq!(b.primary().head, 11);
    // An indented blank line keeps its indent before the mark.
    let mut b = buf("def f():\n    \n");
    b.selections = vec![Selection::caret(13)];
    b.toggle_line_comment();
    assert_eq!(b.text(), "def f():\n    # \n");
    assert_eq!(b.primary().head, 15);
}

#[test]
fn comment_style_options() {
    // "Line comment at first column" off: at the block's indent; no space when asked.
    let mut b = buf("    x = 1\n        y = 2");
    b.comment_first_column = false;
    b.select_all();
    b.toggle_line_comment();
    assert_eq!(b.text(), "    # x = 1\n    #     y = 2");
    b.toggle_line_comment();
    assert_eq!(b.text(), "    x = 1\n        y = 2");
    let mut b = buf("x = 1");
    b.comment_space = false;
    b.select_all();
    b.toggle_line_comment();
    assert_eq!(b.text(), "#x = 1");
}

#[test]
fn multi_caret_insert() {
    let mut b = buf("a\nb\nc");
    b.selections = vec![Selection::caret(1), Selection::caret(3), Selection::caret(5)];
    b.insert("!");
    assert_eq!(b.text(), "a!\nb!\nc!");
    assert_eq!(b.selections.iter().map(|s| s.head).collect::<Vec<_>>(), vec![2, 5, 8]);
    b.undo();
    assert_eq!(b.text(), "a\nb\nc");
}

#[test]
fn alt_j_occurrences() {
    let mut b = buf("foo bar foo baz foo");
    b.set_caret(1, false);
    b.add_next_occurrence();
    assert_eq!(b.selected_text(), "foo");
    b.add_next_occurrence();
    b.add_next_occurrence();
    assert_eq!(b.selections.len(), 3);
    b.insert("x");
    assert_eq!(b.text(), "x bar x baz x");
}

#[test]
fn word_movement() {
    let b = buf("self.value = 42");
    assert_eq!(b.word_boundary(0, true), 4);
    assert_eq!(b.word_boundary(4, true), 5);
    assert_eq!(b.word_boundary(5, true), 11);
    assert_eq!(b.word_boundary(15, false), 13);
}

#[test]
fn smart_home_and_goal_column() {
    let mut b = buf("    abc\nx\n    defgh");
    b.set_caret(7, false);
    b.move_carets(Movement::LineStart, false);
    assert_eq!(b.primary().head, 4);
    b.move_carets(Movement::LineStart, false);
    assert_eq!(b.primary().head, 0);

    b.set_caret(7, false); // col 7
    b.move_carets(Movement::Down, false);
    assert_eq!(b.pos_to_line_col(b.primary().head), (1, 1));
    b.move_carets(Movement::Down, false);
    assert_eq!(b.pos_to_line_col(b.primary().head), (2, 7), "goal column preserved");
}

#[test]
fn crlf_roundtrip() {
    let b = buf("a\r\nb\r\n");
    assert_eq!(b.text(), "a\nb\n");
    assert_eq!(b.text_for_save(), "a\r\nb\r\n");
}

#[test]
fn indent_unindent_selection() {
    let mut b = buf("a\nb");
    b.select_all();
    b.indent();
    assert_eq!(b.text(), "    a\n    b");
    b.unindent();
    assert_eq!(b.text(), "a\nb");
}

#[test]
fn join_lines_python() {
    let py = |t: &str| {
        let mut b = buf(t);
        b.python = true;
        b.line_comment = Some("#".into());
        b
    };
    let caret_mark = |b: &Buffer| {
        let mut t = b.text();
        let at = t.char_indices().nth(b.primary().head).map_or(t.len(), |(i, _)| i);
        t.insert(at, '|');
        t
    };
    // `if x:` + `y` -> `if x: y`, the caret at the joint.
    let mut b = py("if x:\n    y = 1\n");
    b.join_lines();
    assert_eq!(caret_mark(&b), "if x:| y = 1\n");
    // A backslash continuation goes.
    let mut b = py("total = a + \\\n    b\n");
    b.join_lines();
    assert_eq!(b.text(), "total = a + b\n");
    // String literals merge, with or without a backslash between them.
    let mut b = py("s = ('abc'\n     'def')\n");
    b.join_lines();
    assert_eq!(caret_mark(&b), "s = ('abc|def')\n");
    let mut b = py("s = \"ab\" \\\n    \"cd\"\n");
    b.join_lines();
    assert_eq!(b.text(), "s = \"abcd\"\n");
    // Different quotes or an f-string stay apart.
    let mut b = py("s = ('a'\n     \"b\")\n");
    b.join_lines();
    assert_eq!(b.text(), "s = ('a' \"b\")\n");
    let mut b = py("s = (f'{a}'\n     '{b}')\n");
    b.join_lines();
    assert_eq!(b.text(), "s = (f'{a}' '{b}')\n");
    // Comment lines: one comment.
    let mut b = py("# first\n# second\nx = 1");
    b.join_lines();
    assert_eq!(b.text(), "# first second\nx = 1");
    // Several lines at once: the selection's lines.
    let mut b = py("f(\n    a,\n    b,\n)\nz");
    b.selections = vec![Selection { anchor: 0, head: 15, goal_col: None }];
    b.join_lines();
    assert_eq!(b.text(), "f(a, b,\n)\nz");
    // Two carets: each joins its line.
    let mut b = py("a\nb\nc\nd");
    b.selections = vec![Selection::caret(0), Selection::caret(4)];
    b.join_lines();
    assert_eq!(b.text(), "a b\nc d");
    assert_eq!(b.selections.len(), 2);
}

#[test]
fn join_and_case() {
    let mut b = buf("x = (\n    1)");
    b.join_lines();
    assert_eq!(b.text(), "x = (1)");
    let mut b = buf("abc");
    b.select_all();
    b.toggle_case();
    assert_eq!(b.text(), "ABC");
}

#[test]
fn replace_ranges_is_one_undo_step() {
    let mut b = Buffer::new("import os\nx == None\n");
    b.set_caret(19, false); // end of the second line
                            // Delete the first line and rewrite the comparison in one quick fix.
    b.replace_ranges(vec![(0..10, String::new()), (10..19, "x is None".into())]);
    assert_eq!(b.text(), "x is None\n");
    assert_eq!(b.primary().head, 9);
    b.undo();
    assert_eq!(b.text(), "import os\nx == None\n");
}

#[test]
fn replace_ranges_puts_insertions_before_a_replacement_at_the_same_place() {
    // LSP order, as `brisk_lint::apply_edits` gives "abRy".
    let mut b = Buffer::new("xy");
    b.replace_ranges(vec![(0..1, "R".into()), (0..0, "a".into()), (0..0, "b".into())]);
    assert_eq!(b.text(), "abRy");
    b.undo();
    assert_eq!(b.text(), "xy");
}

#[test]
fn reset_text_leaves_no_way_back_to_the_old_text() {
    // A placeholder shown while the file could not be read, then the file's text.
    let mut b = Buffer::new("\u{fffd}");
    b.type_char('x');
    let v = b.version();
    b.reset_text("a\r\nb\n");
    assert_eq!(b.text(), "a\nb\n");
    assert!(!b.is_dirty());
    assert!(b.version() > v);
    assert!(!b.undo());
    assert_eq!(b.text(), "a\nb\n");
    assert_eq!(b.changes_since(v), Some(vec![(0, 2, 4)]));
    // Edits after it undo back to it, and it counts as saved.
    b.type_char('z');
    assert!(b.is_dirty());
    b.undo();
    assert_eq!(b.text(), "a\nb\n");
    assert!(!b.is_dirty());
}

#[test]
fn close_carets_with_overlapping_deletes_do_not_panic() {
    // Ctrl+Delete with carets at 1 and 3: edits 1..4 and 3..4 overlap.
    let mut b = Buffer::new("abcd");
    b.set_caret(1, false);
    b.add_caret(3);
    b.delete_word(true);
    assert_eq!(b.text(), "a");
    // Ctrl+Backspace with carets at 2 and 4 inside one word.
    let mut b = Buffer::new("abcd");
    b.set_caret(2, false);
    b.add_caret(4);
    b.delete_word(false);
    assert_eq!(b.text(), "");
    // Backspace in `()` with carets on both sides of `)`.
    let mut b = Buffer::new("()");
    b.set_caret(1, false);
    b.add_caret(2);
    b.backspace();
    assert!(b.text().len() <= 1);
}

#[test]
fn undo_history_is_capped() {
    let mut b = Buffer::new("");
    for i in 0..(UNDO_LIMIT + 50) {
        b.insert(&format!("{i}\n"));
        b.break_undo_group();
    }
    let mut n = 0;
    while b.undo() {
        n += 1;
    }
    assert_eq!(n, UNDO_LIMIT);
}

#[test]
fn paste_spreads_over_carets() {
    let mut b = buf("a\nb\nc\n");
    // Carets at the end of each line, added in another order than the text's.
    b.selections = vec![Selection::caret(5), Selection::caret(1), Selection::caret(3)];
    b.insert_each(&["1".into(), "2".into(), "3".into()]);
    assert_eq!(b.text(), "a1\nb2\nc3\n");
    // Counts differ: every caret gets the joined text.
    let mut b = buf("x\ny");
    b.selections = vec![Selection::caret(1), Selection::caret(3)];
    b.insert_each(&["p".into(), "q".into(), "r".into()]);
    assert_eq!(b.text(), "xp\nq\nr\nyp\nq\nr");
}

#[test]
fn multi_caret_copy_is_in_text_order() {
    let mut b = buf("one two three");
    b.selections = vec![Selection { anchor: 8, head: 13, goal_col: None }, Selection { anchor: 0, head: 3, goal_col: None }];
    assert_eq!(b.selected_text(), "one\nthree");
    b.selections = vec![Selection::caret(9), Selection::caret(0)];
    assert_eq!(b.caret_lines(), vec![0]);
}

fn py(t: &str, caret: usize) -> Buffer {
    let mut b = Buffer::new(t);
    b.python = true;
    b.set_caret(caret, false);
    b
}

fn caret_marked(b: &Buffer) -> String {
    let mut t = b.text();
    t.insert(t.char_indices().nth(b.primary().head).map_or(t.len(), |(i, _)| i), '|');
    t
}

#[test]
fn python_enter_rules() {
    // Docstring: the third quote closes it, Enter opens its own line.
    let mut b = py("def f():\n    ", 13);
    for c in "\"\"\"".chars() {
        b.type_char(c);
    }
    assert_eq!(caret_marked(&b), "def f():\n    \"\"\"|\"\"\"");
    b.newline();
    assert_eq!(caret_marked(&b), "def f():\n    \"\"\"\n    |\n    \"\"\"");
    // An unclosed docstring gets its closing quotes.
    let mut b = py("def f():\n    \"\"\"\nx = 1", 16);
    b.newline();
    assert_eq!(caret_marked(&b), "def f():\n    \"\"\"\n    |\n    \"\"\"\nx = 1");
    // Under a function with parameters or a returned value: PyCharm's reST stub.
    let mut b = py("def f(self, a: int = 1, *args, b=(1, 2), **kw) -> str:\n    ", 59);
    for c in "\"\"\"".chars() {
        b.type_char(c);
    }
    b.newline();
    assert_eq!(
        caret_marked(&b),
        "def f(self, a: int = 1, *args, b=(1, 2), **kw) -> str:\n    \"\"\"\n    |\n    \n    :param a: \n    :param args: \n    :param b: \n    :param kw: \n    :return: \n    \"\"\""
    );
    let mut b = py("def g(\n    x,\n):\n    \"\"\"\n    if x:\n        return x * 2\n", 24);
    b.newline();
    assert_eq!(caret_marked(&b), "def g(\n    x,\n):\n    \"\"\"\n    |\n    \n    :param x: \n    :return: \n    \"\"\"\n    if x:\n        return x * 2\n");
    // `-> None` (no `:return:`), a class (no stub).
    let mut b = py("def h(y) -> None:\n    \"\"\"\n", 25);
    b.newline();
    assert_eq!(caret_marked(&b), "def h(y) -> None:\n    \"\"\"\n    |\n    \n    :param y: \n    \"\"\"\n");
    let mut b = py("class C:\n    \"\"\"\n", 16);
    b.newline();
    assert_eq!(caret_marked(&b), "class C:\n    \"\"\"\n    |\n    \"\"\"\n");
    // Inside a string: two literals, a backslash outside brackets.
    let mut b = py("s = 'abcdef'", 8);
    b.newline();
    assert_eq!(caret_marked(&b), "s = 'abc' \\\n    '|def'");
    let mut b = py("f(f\"abcdef\")", 7);
    b.newline();
    assert_eq!(caret_marked(&b), "f(f\"abc\"\n  f\"|def\")");
    // A comment split in the middle stays a comment.
    let mut b = py("    # one two", 9);
    b.newline();
    assert_eq!(caret_marked(&b), "    # one\n    # | two");
    // Open bracket with arguments: aligned with them.
    let mut b = py("x = foo(a,", 10);
    b.newline();
    assert_eq!(caret_marked(&b), "x = foo(a,\n        |");
    // After return: one level back.
    let mut b = py("def f():\n    return 1", 21);
    b.newline();
    assert_eq!(caret_marked(&b), "def f():\n    return 1\n|");
    // Non-Python buffers keep the plain rules.
    let mut b = buf("    return 1");
    b.set_caret(12, false);
    b.newline();
    assert_eq!(caret_marked(&b), "    return 1\n    |");
}

#[test]
fn python_colon_dedents_else() {
    let mut b = py("if a:\n    x = 1\n    else", 24);
    b.type_char(':');
    assert_eq!(caret_marked(&b), "if a:\n    x = 1\nelse:|");
    let mut b = py("try:\n    for i in y:\n        pass\n        except", 48);
    b.type_char(':');
    assert_eq!(caret_marked(&b), "try:\n    for i in y:\n        pass\nexcept:|");
    // Already at the right place: just the colon.
    let mut b = py("if a:\n    x\nelse", 16);
    b.type_char(':');
    assert_eq!(caret_marked(&b), "if a:\n    x\nelse:|");
}

#[test]
fn python_paste_takes_the_caret_indent() {
    // Copied from `def` (without its indent) into a deeper block.
    let mut b = py("class A:\n    ", 13);
    b.paste_python("def f(self):\n        return 1\n");
    assert_eq!(b.text(), "class A:\n    def f(self):\n        return 1\n");
    // Whole lines with their indent, pasted at the top level.
    let mut b = py("", 0);
    b.paste_python("        x = 1\n        if x:\n            y = 2");
    assert_eq!(b.text(), "x = 1\nif x:\n    y = 2");
    // After other text on the line: as is.
    let mut b = py("z = ", 4);
    b.paste_python("[1,\n    2]");
    assert_eq!(b.text(), "z = [1,\n    2]");
}

#[test]
fn read_only_ignores_edits() {
    let mut b = Buffer::new("abc\n");
    b.read_only = true;
    b.insert("x");
    b.replace_ranges(vec![(0..1, "Z".into())]);
    b.delete_forward();
    assert_eq!(b.text(), "abc\n");
    assert!(!b.undo());
    assert_eq!(b.version(), 0);
}

#[test]
fn set_text_keeps_marks_on_unchanged_lines() {
    let old: String = (0..150).map(|i| format!("line {i}\n")).collect();
    let mut b = buf(&old);
    let v = b.version();
    let marks: Vec<usize> = [40, 80, 120].iter().map(|&l| b.line_start(l)).collect();
    b.set_caret(b.line_col_to_pos(100, 3), false);
    let new = old.replace("line 10\n", "changed ten\nand one more\n");
    b.set_text(&new);
    assert_eq!(b.text(), new);
    let changes = b.changes_since(v).unwrap();
    let lines: Vec<usize> = marks.iter().map(|&p| b.pos_to_line_col(map_through(p, &changes)).0).collect();
    assert_eq!(lines, [41, 81, 121]);
    assert_eq!(b.pos_to_line_col(b.primary().head), (101, 3), "the caret follows its line");
    b.undo();
    assert_eq!(b.text(), old);
    b.set_text(&old);
    assert_eq!(b.version(), v + 2, "same text: no edit");
}

#[test]
fn set_text_char_refinement_round_trips() {
    for (a, z) in [("", "x\n"), ("abc", ""), ("Ã©1\nb\n", "Ã©2\nb\nc"), ("a\nb\nc", "c\nb\na\n"), ("x = 1\n", "x  =  1\n")] {
        let mut b = buf(a);
        b.set_text(z);
        assert_eq!(b.text(), z);
        b.undo();
        assert_eq!(b.text(), a);
    }
}

#[test]
fn undo_is_capped_by_bytes() {
    let mut b = buf("");
    let big = "x".repeat(UNDO_BYTES_LIMIT / 4);
    for i in 0..8 {
        b.set_text(&format!("{i}{big}"));
    }
    assert!(b.undo_bytes <= UNDO_BYTES_LIMIT, "{}", b.undo_bytes);
    let mut steps = 0;
    while b.undo() {
        steps += 1;
    }
    assert!((1..8).contains(&steps), "{steps}");
    assert_eq!(b.undo_bytes, 0);
}

#[test]
fn line_ending_is_the_majority() {
    assert_eq!(detect_line_ending("a\nb\nc\r\n"), LineEnding::Lf);
    assert_eq!(detect_line_ending("a\r\nb\r\nc\n"), LineEnding::CrLf);
    assert_eq!(detect_line_ending("a\r\nb\n"), LineEnding::CrLf, "tie: the first one");
    assert_eq!(detect_line_ending("a\nb\r\n"), LineEnding::Lf);
    assert_eq!(detect_line_ending("abc"), LineEnding::Lf);
    let b = buf("a\nb\r\nc\n");
    assert_eq!(b.text(), "a\nb\nc\n");
    assert_eq!(b.text_for_save(), "a\nb\nc\n");
}

#[test]
fn only_lf_breaks_lines() {
    let b = buf("a\u{b}b\u{c}c\u{85}d\u{2028}e\rf\ng");
    assert_eq!(b.len_lines(), 2);
    let b = buf("a\r\nb\r\n");
    assert_eq!((b.len_lines(), b.line(0).as_str()), (3, "a"));
    assert_eq!(b.text_for_save(), "a\r\nb\r\n");
}

#[test]
fn backspace_keeps_a_caret_at_offset_zero() {
    let mut b = buf("ab\ncd");
    b.selections = vec![Selection::caret(0), Selection::caret(4)];
    b.backspace();
    assert_eq!(b.text(), "ab\nd");
    let heads: Vec<usize> = b.selections.iter().map(|s| s.head).collect();
    assert_eq!(heads, [0, 3]);
}

#[test]
fn set_text_survives_off_by_one_insert_index() {
    // similar reports the insert here at old index 18 though the equal run before it ends at
    // 19: placing the edit by that index moved a space across the line break.
    let old = "def f():\n        return 1\n  x = 2\ny = 3\nz = 4\n";
    let new = "def f():\n        return 1   \nx = 2   ";
    let mut b = buf(old);
    b.set_text(new);
    assert_eq!(b.text(), new);
    b.set_text(old);
    assert_eq!(b.text(), old);
}
#[test]
fn set_text_random_pairs() {
    // Small texts over a tiny alphabet hit similar's odd insert/delete indices often.
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut text = || -> String {
        let n = next() % 40;
        (0..n).map(|_| [' ', '\n', 'a', 'b', 'x'][(next() % 5) as usize]).collect()
    };
    for _ in 0..3000 {
        let (a, c) = (text(), text());
        let mut b = buf(&a);
        b.set_text(&c);
        assert_eq!(b.text(), c, "from {a:?}");
    }
}

#[test]
fn replace_selections_one_undo_step() {
    let mut b = buf("ab\ncd\nef");
    b.selections = vec![Selection { anchor: 0, head: 2, goal_col: None }, Selection::caret(4), Selection { anchor: 8, head: 6, goal_col: None }];
    b.replace_selections(&["X".into(), "123".into(), "".into()], true);
    assert_eq!(b.text(), "X\nc123d\n");
    assert_eq!(b.selections.iter().map(|s| s.range()).collect::<Vec<_>>(), vec![0..1, 3..6, 8..8]);
    b.undo();
    assert_eq!(b.text(), "ab\ncd\nef");
    // Carets after the text, and a count mismatch changes nothing.
    b.selections = vec![Selection::caret(0), Selection::caret(3)];
    b.replace_selections(&["1".into(), "2".into()], false);
    assert_eq!(b.text(), "1ab\n2cd\nef");
    assert_eq!(b.selections.iter().map(|s| (s.anchor, s.head)).collect::<Vec<_>>(), vec![(1, 1), (5, 5)]);
    b.replace_selections(&["x".into()], false);
    assert_eq!(b.text(), "1ab\n2cd\nef");
}

#[test]
fn duplicate_carets_type_once() {
    // Two carets at one place (soft-wrap Up from column 0 on two lines) are one caret.
    let mut b = buf("ab\ncd");
    b.selections = vec![Selection::caret(0), Selection::caret(0)];
    b.insert("x");
    assert_eq!(b.text(), "xab\ncd");
    let mut b = buf("");
    b.selections = vec![Selection::caret(0), Selection::caret(0)];
    b.type_char('(');
    assert_eq!(b.text(), "()");
    let mut b = buf("ab\ncd");
    b.set_selections(vec![Selection::caret(3), Selection::caret(0), Selection::caret(3)]);
    assert_eq!(b.selections, vec![Selection::caret(0), Selection::caret(3)]);
    b.insert("x");
    assert_eq!(b.text(), "xab\nxcd");
    // The same selection twice is replaced once.
    let mut b = buf("ab\ncd");
    b.selections = vec![Selection { anchor: 0, head: 2, goal_col: None }; 2];
    b.toggle_case();
    assert_eq!(b.text(), "AB\ncd");
}

#[test]
fn merged_selections_keep_their_direction() {
    let mut b = buf("abcdef");
    b.set_selections(vec![Selection { anchor: 3, head: 1, goal_col: None }, Selection { anchor: 5, head: 2, goal_col: None }]);
    assert_eq!(b.selections, vec![Selection { anchor: 5, head: 1, goal_col: None }]);
}

#[test]
fn move_and_join_keep_the_final_newline() {
    let mut b = buf("a\nb\n");
    b.set_caret(2, false);
    b.move_lines(false);
    assert_eq!(b.text(), "a\nb\n");
    b.set_caret(4, false);
    b.move_lines(true);
    assert_eq!(b.text(), "a\nb\n");
    b.set_caret(2, false);
    b.join_lines();
    assert_eq!(b.text(), "a\nb\n");
    // Lines above still move and join.
    b.set_caret(0, false);
    b.move_lines(false);
    assert_eq!(b.text(), "b\na\n");
    b.set_caret(0, false);
    b.join_lines();
    assert_eq!(b.text(), "b a\n");
    // Without a final newline the last line still swaps.
    let mut b = buf("a\nb");
    b.set_caret(0, false);
    b.move_lines(false);
    assert_eq!(b.text(), "b\na");
}

#[test]
fn paste_and_cut_are_their_own_undo_steps() {
    let mut b = buf("");
    b.insert("abc");
    b.paste("PASTE");
    b.insert("d");
    assert_eq!(b.text(), "abcPASTEd");
    b.undo();
    assert_eq!(b.text(), "abcPASTE");
    b.undo();
    assert_eq!(b.text(), "abc");
    b.undo();
    assert_eq!(b.text(), "");

    let mut b = buf("hello world");
    b.set_caret(11, false);
    b.insert("!");
    b.selections = vec![Selection { anchor: 0, head: 6, goal_col: None }];
    b.cut();
    b.insert("?");
    assert_eq!(b.text(), "?world!");
    b.undo();
    assert_eq!(b.text(), "world!");
    b.undo();
    assert_eq!(b.text(), "hello world!");
}

#[test]
fn paste_of_lines_at_carets_on_one_line() {
    // Two carets on one line are one caret: both lines go above it, once.
    let mut b = buf("x\ny");
    b.selections = vec![Selection::caret(0), Selection::caret(1)];
    b.paste("a\nb\n");
    assert_eq!(b.text(), "a\nb\nx\ny");
    // A whole line from a copy with no selection goes above the caret's line.
    let mut b = buf("x\ny");
    b.set_caret(3, false);
    b.paste("a\r\n");
    assert_eq!(b.text(), "x\na\ny");
}

#[test]
fn toggle_case_selects_the_new_text() {
    let mut b = buf("straße x");
    b.set_selections(vec![Selection { anchor: 6, head: 0, goal_col: None }, Selection::caret(8)]);
    b.toggle_case();
    assert_eq!(b.text(), "STRASSE x");
    assert_eq!(b.selections, vec![Selection { anchor: 7, head: 0, goal_col: None }, Selection::caret(9)]);
}

#[test]
fn next_occurrence_skips_overlapping_ones() {
    let mut b = buf("aaaa");
    b.set_selections(vec![Selection { anchor: 1, head: 3, goal_col: None }]);
    b.add_next_occurrence();
    assert_eq!(b.selections.len(), 1, "every other `aa` overlaps the selection");
    let mut b = buf("ab ab ab");
    b.set_selections(vec![Selection { anchor: 3, head: 5, goal_col: None }]);
    b.add_next_occurrence();
    b.add_next_occurrence();
    let mut r: Vec<_> = b.selections.iter().map(|s| s.range()).collect();
    r.sort_by_key(|r| r.start);
    assert_eq!(r, vec![0..2, 3..5, 6..8]);
    b.add_next_occurrence();
    assert_eq!(b.selections.len(), 3);
}

#[test]
fn undo_back_to_the_saved_text_is_clean() {
    let mut b = buf("x");
    b.insert("a");
    assert!(b.is_dirty());
    b.undo();
    assert!(!b.is_dirty());
    b.redo();
    assert!(b.is_dirty());
    b.mark_saved();
    assert!(!b.is_dirty());
    // Typing right after the save is a new step, so undoing it gets back to the saved text.
    b.insert("b");
    assert!(b.is_dirty());
    b.undo();
    assert!(!b.is_dirty());
    assert_eq!(b.text(), "ax");
    b.undo();
    assert!(b.is_dirty());
    // A new edit after undoing past the save never comes back to it.
    b.insert("c");
    b.undo();
    assert!(b.is_dirty());
}

#[test]
fn undo_steps_dropped_from_the_bottom_are_not_the_opened_text() {
    let mut b = buf("");
    for _ in 0..UNDO_LIMIT + 1 {
        b.insert("\n");
    }
    while b.undo() {}
    assert_eq!(b.text(), "\n", "the oldest step was dropped");
    assert!(b.is_dirty());
}

#[test]
fn ranges_follow_later_edits() {
    // Inserted before, after, and at the range's ends: it moves and keeps its size.
    assert_eq!(map_range_through(4..6, &[(0, 0, 2), (8, 0, 1)]), Some(6..8));
    assert_eq!(map_range_through(4..6, &[(4, 0, 1)]), Some(5..7));
    assert_eq!(map_range_through(4..6, &[(6, 0, 1)]), Some(4..6));
    assert_eq!(map_range_through(4..4, &[(4, 0, 3)]), Some(7..7));
    assert_eq!(map_range_through(4..6, &[(1, 3, 0)]), Some(1..3));
    // An edit inside or across it: the range is gone.
    assert_eq!(map_range_through(4..6, &[(5, 0, 1)]), None);
    assert_eq!(map_range_through(4..6, &[(3, 2, 0)]), None);
    assert_eq!(map_range_through(4..4, &[(3, 2, 0)]), None);
    let r = Rope::from_str("ab\ncd\n");
    assert_eq!((rope_pos(&r, 1, 1), rope_pos(&r, 0, 9), rope_pos(&r, 7, 0)), (4, 2, 6));
}
