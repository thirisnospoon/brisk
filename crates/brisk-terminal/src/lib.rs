//! Terminal sessions: PTY (ConPTY on Windows, openpty on Unix) + VT emulation via
//! `alacritty_terminal`, or a process on pipes whose output goes into a compact log (the Run
//! console without "Emulate terminal"). UI-free: the app takes [`Snapshot`]s and sends input
//! bytes, the same way for both.

mod keys;
mod log;
mod pipe;

pub use keys::{encode_key, KeyMods};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, TermMode};
use alacritty_terminal::tty::{self, Options, Shell};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use alacritty_terminal::Term;
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

/// Events the UI cares about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermEvent {
    /// New output; redraw.
    Wakeup,
    Title(String),
    Bell,
    /// The child process exited with this code (sent before [`TermEvent::Exit`]).
    ChildExit(Option<i32>),
    /// The PTY is closed and all output has been read.
    Exit,
}

type Callback = Arc<dyn Fn(TermEvent) + Send + Sync>;

#[derive(Clone)]
pub struct Listener {
    callback: Callback,
    // Set right after the event loop is created; used to answer terminal queries (DSR etc.).
    sender: Arc<OnceLock<EventLoopSender>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        match event {
            Event::Wakeup => (self.callback)(TermEvent::Wakeup),
            Event::Title(t) => (self.callback)(TermEvent::Title(t)),
            Event::ResetTitle => (self.callback)(TermEvent::Title(String::new())),
            Event::Bell => (self.callback)(TermEvent::Bell),
            Event::ChildExit(status) => (self.callback)(TermEvent::ChildExit(status.code())),
            Event::Exit => (self.callback)(TermEvent::Exit),
            Event::PtyWrite(s) => {
                if let Some(tx) = self.sender.get() {
                    let _ = tx.send(Msg::Input(Cow::Owned(s.into_bytes())));
                }
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

#[derive(Clone, Debug, Default)]
pub struct SpawnOptions {
    /// Program and args; `None` = platform default (PowerShell on Windows, $SHELL on Unix).
    pub shell: Option<(String, Vec<String>)>,
    pub cwd: Option<PathBuf>,
    pub env: HashMap<String, String>,
}

impl SpawnOptions {
    /// PyCharm-like defaults: start in the project root and activate its virtualenv
    /// by putting `.venv` first on PATH (works for every shell, no activate script needed).
    pub fn for_project(root: &Path) -> Self {
        let mut env = HashMap::new();
        env.insert("TERM".into(), "xterm-256color".into());
        env.insert("COLORTERM".into(), "truecolor".into());
        env.insert("TERMINAL_EMULATOR".into(), "Brisk".into());
        // Restricted mode (an untrusted project): its virtual environment stays off PATH.
        let venvs: &[&str] = if brisk_platform::trust::restricted() { &[] } else { &[".venv", "venv"] };
        for name in venvs {
            let venv = root.join(name);
            let bin = brisk_platform::python::Layout::host().scripts_dir(&venv);
            if bin.is_dir() {
                let sep = brisk_platform::shell::path_separator();
                let old = std::env::var("PATH").unwrap_or_default();
                env.insert("PATH".into(), format!("{}{sep}{old}", bin.display()));
                env.insert("VIRTUAL_ENV".into(), venv.display().to_string());
                break;
            }
        }
        Self { shell: default_shell(), cwd: Some(root.to_path_buf()), env }
    }
}

/// alacritty writes the program into the ConPTY command line verbatim (no application name
/// is passed), so a path with spaces such as `C:\Program Files\Git\bin\bash.exe` must be
/// quoted or Windows runs `C:\Program`.
fn quote_program(p: String) -> String {
    if cfg!(windows) && !p.starts_with('"') && p.contains([' ', '\t']) {
        format!("\"{p}\"")
    } else {
        p
    }
}

pub use brisk_platform::shell::default_shell;

enum Io {
    /// The flag is set once the child exited (its pid may then be reused).
    Pty(EventLoopSender, Arc<AtomicBool>),
    /// Plain pipes (PyCharm's Run console without "Emulate terminal"): exact output, stderr
    /// in red, line-buffered input echoed locally.
    Pipe(pipe::PipeIo),
    /// No process: a saved run shown again (input goes nowhere).
    None,
}

/// Lines a Run console keeps above the screen: beyond it the oldest lines are dropped, so a
/// chatty process cannot grow memory without bound. With Emulate terminal a line is a grid
/// row of about 24 bytes per column (4 MB per 1,000 rows at 170 columns); through pipes it is
/// its text plus a few bytes.
pub const RUN_HISTORY_LINES: usize = 20_000;

/// Bytes of text a Run console on pipes keeps at most (long lines reach it before the line
/// limit does).
pub const RUN_HISTORY_BYTES: usize = 8 << 20;

/// Matches a console search returns at most.
pub const MAX_FOUND: usize = 10_000;

/// What a session's output goes into.
enum Screen {
    /// A terminal grid: Terminal tabs and Run with Emulate terminal.
    Grid(Arc<FairMutex<Term<Listener>>>),
    /// A log of lines: Run on pipes and saved runs.
    Log(Arc<FairMutex<log::Log>>),
}

/// One terminal tab or one running process.
pub struct Session {
    screen: Screen,
    io: Io,
    size: Size,
    pid: Option<u32>,
}

/// A cell ready for painting. Colors are resolved to RGB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellView {
    pub c: char,
    pub fg: [u8; 3],
    pub bg: Option<[u8; 3]>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub wide: bool,
    pub selected: bool,
    /// Part of an OSC 8 hyperlink (see [`Session::hyperlink_at`]).
    pub link: bool,
}

/// A search match. Matching goes over logical lines (rows joined where the output was
/// soft-wrapped), so a match may continue on the next rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// Grid line of the match's start: negative in the history, `0..rows` on the screen (as
    /// `display_offset` 0).
    pub line: i32,
    /// Columns of the match on `line`.
    pub cols: std::ops::Range<usize>,
    /// The rest of a match that continues on the following rows: `(line, columns)`.
    pub more: Vec<(i32, std::ops::Range<usize>)>,
    /// First row of the logical line.
    pub row: i32,
    /// The whole logical line, trailing blanks trimmed (shared by the line's matches).
    pub text: Arc<str>,
}

impl Found {
    /// Every row piece of the match: `(line, columns)`.
    pub fn parts(&self) -> impl Iterator<Item = (i32, std::ops::Range<usize>)> + '_ {
        std::iter::once((self.line, self.cols.clone())).chain(self.more.iter().cloned())
    }
}

/// Collects at most [`MAX_FOUND`] matches, top to bottom. When there are more, matches above
/// the view (line < `top`) give way to later ones, so the view and what follows it stay
/// found whether it is at the start, in the middle or at the end of the output.
pub(crate) struct Capped {
    out: Vec<Found>,
    start: usize,
    top: i32,
}

impl Capped {
    pub(crate) fn new(top: i32) -> Self {
        Self { out: Vec::new(), start: 0, top }
    }

    /// No later match will be kept.
    pub(crate) fn full(&self) -> bool {
        self.out.len() - self.start >= MAX_FOUND && self.out[self.start].line >= self.top
    }

    /// Adds a match; false (and nothing added) once full.
    pub(crate) fn push(&mut self, f: Found) -> bool {
        if self.out.len() - self.start >= MAX_FOUND {
            if self.full() {
                return false;
            }
            self.start += 1;
            if self.start >= MAX_FOUND {
                self.out.drain(..self.start);
                self.start = 0;
            }
        }
        self.out.push(f);
        true
    }

    pub(crate) fn finish(mut self) -> Vec<Found> {
        self.out.drain(..self.start);
        self.out
    }
}

/// One grid row for [`find_in_rows`]: its line, its `(column, char)` cells and whether it
/// continues on the next row (soft wrap).
pub struct SearchRow {
    pub line: i32,
    pub cells: Vec<(usize, char)>,
    pub wrapped: bool,
}

/// Matches of `needle` (case-insensitive unless `case`) in rows joined into logical lines, at
/// most [`MAX_FOUND`] (see [`Capped`]; `top` is the first line in view).
pub fn find_in_rows(rows: impl IntoIterator<Item = SearchRow>, needle: &str, case: bool, top: i32) -> Vec<Found> {
    let fold = |c: char| match c {
        _ if case => c,
        _ if c.is_ascii() => c.to_ascii_lowercase(),
        _ => c.to_lowercase().next().unwrap_or(c),
    };
    let pat: Vec<char> = needle.chars().map(fold).collect();
    let mut out = Capped::new(top);
    if pat.is_empty() {
        return Vec::new();
    }
    // (line, column, char) of the logical line being collected.
    let mut logical: Vec<(i32, usize, char)> = Vec::new();
    let search = |logical: &mut Vec<(i32, usize, char)>, out: &mut Capped| {
        if logical.is_empty() {
            return;
        }
        let chars: Vec<char> = logical.iter().map(|&(_, _, c)| fold(c)).collect();
        // The line's text, built once and only for a line that has a match.
        let mut text: Option<Arc<str>> = None;
        let row = logical[0].0;
        let mut i = 0;
        while i + pat.len() <= chars.len() && !out.full() {
            if chars[i..i + pat.len()] != pat[..] {
                i += 1;
                continue;
            }
            // Split the match into row pieces.
            let mut parts: Vec<(i32, std::ops::Range<usize>)> = Vec::new();
            for &(l, c, _) in &logical[i..i + pat.len()] {
                match parts.last_mut() {
                    Some((pl, r)) if *pl == l => r.end = c + 1,
                    _ => parts.push((l, c..c + 1)),
                }
            }
            let (line, cols) = parts.remove(0);
            let text = text.get_or_insert_with(|| Arc::from(logical.iter().map(|&(_, _, c)| c).collect::<String>().trim_end())).clone();
            out.push(Found { line, cols, more: parts, row, text });
            i += pat.len();
        }
        logical.clear();
    };
    for r in rows {
        if out.full() {
            break;
        }
        logical.extend(r.cells.iter().map(|&(c, ch)| (r.line, c, ch)));
        if !r.wrapped {
            search(&mut logical, &mut out);
        }
    }
    search(&mut logical, &mut out);
    out.finish()
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub cols: usize,
    pub rows: usize,
    /// Row-major, `rows * cols`. Spacer cells of wide characters are `'\0'`.
    pub cells: Vec<CellView>,
    /// Per screen row: the line goes on in the next row (soft-wrapped at the right edge).
    pub wrapped: Vec<bool>,
    /// (row, col) on screen, if visible.
    pub cursor: Option<(usize, usize)>,
    pub display_offset: usize,
    pub alt_screen: bool,
}

impl Session {
    pub fn spawn(
        opts: SpawnOptions,
        cols: usize,
        rows: usize,
        cell_w: u16,
        cell_h: u16,
        on_event: impl Fn(TermEvent) + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        Self::spawn_pty(opts, cols, rows, cell_w, cell_h, 10_000, "", on_event)
    }

    /// A Run process through a pseudo-terminal (PyCharm's "Emulate terminal in output
    /// console"): like [`Session::spawn_process`], `header` (the command line) comes first.
    pub fn spawn_process_pty(
        opts: SpawnOptions,
        header: &str,
        cols: usize,
        rows: usize,
        on_event: impl Fn(TermEvent) + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        Self::spawn_pty(opts, cols, rows, 8, 16, RUN_HISTORY_LINES, header, on_event)
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_pty(
        opts: SpawnOptions,
        cols: usize,
        rows: usize,
        cell_w: u16,
        cell_h: u16,
        history: usize,
        header: &str,
        on_event: impl Fn(TermEvent) + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let size = Size { cols: cols.max(2), rows: rows.max(1) };
        let exited = Arc::new(AtomicBool::new(false));
        let flag = exited.clone();
        let callback: Callback = Arc::new(move |e: TermEvent| {
            if matches!(e, TermEvent::ChildExit(_) | TermEvent::Exit) {
                flag.store(true, Ordering::SeqCst);
            }
            on_event(e)
        });
        let listener = Listener { callback, sender: Arc::new(OnceLock::new()) };
        let config = Config { scrolling_history: history, ..Config::default() };
        let term = Arc::new(FairMutex::new(Term::new(config, &size, listener.clone())));
        if !header.is_empty() {
            let mut p: alacritty_terminal::vte::ansi::Processor = alacritty_terminal::vte::ansi::Processor::new();
            p.advance(&mut *term.lock(), format!("{header}\r\n").as_bytes());
        }

        let pty_opts = Options {
            shell: opts.shell.map(|(p, a)| Shell::new(quote_program(p), a)),
            working_directory: opts.cwd,
            drain_on_exit: true,
            env: opts.env,
            #[cfg(windows)]
            escape_args: true,
        };
        let ws = WindowSize { num_lines: size.rows as u16, num_cols: size.cols as u16, cell_width: cell_w, cell_height: cell_h };
        let pty = tty::new(&pty_opts, ws, 0)?;
        #[cfg(windows)]
        let pid = pty.child_watcher().pid().map(|p| p.get());
        #[cfg(windows)]
        if let Some(pid) = pid {
            brisk_platform::process::adopt_pid(pid);
        }
        #[cfg(unix)]
        let pid = Some(pty.child().id());
        let event_loop = EventLoop::new(term.clone(), listener.clone(), pty, true, false)?;
        let tx = event_loop.channel();
        let _ = listener.sender.set(tx.clone());
        event_loop.spawn();
        Ok(Self { screen: Screen::Grid(term), io: Io::Pty(tx, exited), size, pid })
    }

    pub fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        let bytes = bytes.into();
        if bytes.is_empty() {
            return;
        }
        // Typing jumps back to the live screen, like every terminal.
        match &self.screen {
            Screen::Grid(term) => term.lock().scroll_display(Scroll::Bottom),
            Screen::Log(log) => log.lock().scroll(i32::MIN),
        }
        match (&self.io, &self.screen) {
            (Io::Pty(tx, _), _) => {
                let _ = tx.send(Msg::Input(bytes));
            }
            (Io::Pipe(p), Screen::Log(log)) => p.input(log, &bytes),
            _ => {}
        }
    }

    /// Paste text, honoring bracketed paste mode.
    pub fn paste(&self, text: &str) {
        let bracketed = match &self.screen {
            Screen::Grid(term) => term.lock().mode().contains(TermMode::BRACKETED_PASTE),
            Screen::Log(_) => false,
        };
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if bracketed {
            let clean = text.replace('\x1b', "");
            self.write(format!("\x1b[200~{clean}\x1b[201~").into_bytes());
        } else {
            self.write(text.into_bytes());
        }
    }

    pub fn resize(&mut self, cols: usize, rows: usize, cell_w: u16, cell_h: u16) {
        let cols = cols.max(2);
        let rows = rows.max(1);
        if cols == self.size.cols && rows == self.size.rows {
            return;
        }
        self.size = Size { cols, rows };
        match &self.screen {
            Screen::Grid(term) => term.lock().resize(self.size),
            Screen::Log(log) => log.lock().resize(cols, rows),
        }
        if let Io::Pty(tx, _) = &self.io {
            let _ = tx.send(Msg::Resize(WindowSize { num_lines: rows as u16, num_cols: cols as u16, cell_width: cell_w, cell_height: cell_h }));
        }
    }

    pub fn size(&self) -> (usize, usize) {
        (self.size.cols, self.size.rows)
    }

    pub fn scroll(&self, lines: i32) {
        match &self.screen {
            Screen::Grid(term) => term.lock().scroll_display(Scroll::Delta(lines)),
            Screen::Log(log) => log.lock().scroll(lines),
        }
    }

    pub fn app_cursor(&self) -> bool {
        match &self.screen {
            Screen::Grid(term) => term.lock().mode().contains(TermMode::APP_CURSOR),
            Screen::Log(_) => false,
        }
    }

    pub fn alt_screen(&self) -> bool {
        match &self.screen {
            Screen::Grid(term) => term.lock().mode().contains(TermMode::ALT_SCREEN),
            Screen::Log(_) => false,
        }
    }

    fn grid_point(term: &Term<Listener>, size: Size, row: usize, col: usize) -> Point {
        let offset = term.grid().display_offset() as i32;
        Point::new(Line(row as i32 - offset), Column(col.min(size.cols - 1)))
    }

    pub fn start_selection(&self, row: usize, col: usize, kind: SelectKind) {
        match &self.screen {
            Screen::Grid(term) => {
                let mut term = term.lock();
                let p = Self::grid_point(&term, self.size, row, col);
                let ty = match kind {
                    SelectKind::Simple => SelectionType::Simple,
                    SelectKind::Word => SelectionType::Semantic,
                    SelectKind::Line => SelectionType::Lines,
                };
                term.selection = Some(Selection::new(ty, p, Side::Left));
            }
            Screen::Log(log) => log.lock().start_selection(row, col, kind),
        }
    }

    pub fn update_selection(&self, row: usize, col: usize, right_half: bool) {
        match &self.screen {
            Screen::Grid(term) => {
                let mut term = term.lock();
                let p = Self::grid_point(&term, self.size, row, col);
                if let Some(s) = term.selection.as_mut() {
                    s.update(p, if right_half { Side::Right } else { Side::Left });
                }
            }
            Screen::Log(log) => log.lock().update_selection(row, col, right_half),
        }
    }

    pub fn clear_selection(&self) {
        match &self.screen {
            Screen::Grid(term) => term.lock().selection = None,
            Screen::Log(log) => log.lock().clear_selection(),
        }
    }

    pub fn selection_text(&self) -> Option<String> {
        match &self.screen {
            Screen::Grid(term) => term.lock().selection_to_string(),
            Screen::Log(log) => log.lock().selection_text(),
        }
        .filter(|s| !s.is_empty())
    }

    /// Process id of the child.
    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// Kill the child and its whole process tree (Stop in the Run window).
    pub fn kill(&self) {
        let Some(pid) = self.pid else { return };
        // Never signal a finished process: its pid may already belong to someone else.
        let exited = match &self.io {
            Io::Pty(_, e) => e.load(Ordering::SeqCst),
            Io::Pipe(p) => p.exited(),
            Io::None => true,
        };
        if !exited {
            kill_tree(pid);
        }
    }

    /// Ctrl+C into the terminal, and a kill after `grace` if the child is still running. For
    /// an `ssh -tt` session: the key reaches the remote terminal, which interrupts the remote
    /// process, and ssh then ends the session cleanly. Killed at once, ssh can leave the
    /// remote process running (its last packets lost, the server never learns it is gone).
    /// False (nothing done) without a terminal.
    pub fn interrupt_then_kill(&self, grace: std::time::Duration) -> bool {
        let (Some(pid), Io::Pty(tx, exited)) = (self.pid, &self.io) else { return false };
        if exited.load(Ordering::SeqCst) {
            return true;
        }
        let _ = tx.send(Msg::Input(Cow::Borrowed(b"\x03")));
        let exited = exited.clone();
        std::thread::spawn(move || {
            std::thread::sleep(grace);
            if !exited.load(Ordering::SeqCst) {
                kill_tree(pid);
            }
        });
        true
    }

    /// Start a program with pipes instead of a PTY; its output goes into a log of lines.
    /// `header` is printed first (PyCharm shows the command line there).
    pub fn spawn_process(
        cmd: std::process::Command,
        header: &str,
        cols: usize,
        rows: usize,
        on_event: impl Fn(TermEvent) + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let size = Size { cols: cols.max(2), rows: rows.max(1) };
        let callback: Callback = Arc::new(on_event);
        let log = Arc::new(FairMutex::new(log::Log::new(size.cols, size.rows, RUN_HISTORY_LINES, RUN_HISTORY_BYTES, Some(callback.clone()))));
        let (io, pid) = pipe::PipeIo::spawn(cmd, header, log.clone(), callback)?;
        Ok(Self { screen: Screen::Log(log), io: Io::Pipe(io), size, pid: Some(pid) })
    }

    /// A console with `text` and no process behind it (a run from the Test History).
    pub fn offline(text: &str, cols: usize, rows: usize) -> Self {
        let size = Size { cols: cols.max(2), rows: rows.max(1) };
        let log = Arc::new(FairMutex::new(log::Log::new(size.cols, size.rows, RUN_HISTORY_LINES, RUN_HISTORY_BYTES, None)));
        let s = Self { screen: Screen::Log(log), io: Io::None, size, pid: None };
        s.inject(format!("{}\x1b[?25l", text.replace('\n', "\r\n")).as_bytes());
        s
    }

    /// Feed bytes to the console as if the program printed them (IDE messages such as
    /// "Process finished with exit code 0"). Use only after the child has exited.
    pub fn inject(&self, bytes: &[u8]) {
        match &self.screen {
            Screen::Grid(term) => {
                let mut term = term.lock();
                let mut p: alacritty_terminal::vte::ansi::Processor = alacritty_terminal::vte::ansi::Processor::new();
                p.advance(&mut *term, bytes);
                term.scroll_display(Scroll::Bottom);
            }
            Screen::Log(log) => log.lock().inject(bytes),
        }
    }

    /// (lines scrolled back from the bottom, screen lines, lines above the screen).
    pub fn scroll_pos(&self) -> (usize, usize, usize) {
        match &self.screen {
            Screen::Grid(term) => {
                let term = term.lock();
                let g = term.grid();
                (g.display_offset(), g.screen_lines(), g.history_size())
            }
            Screen::Log(log) => log.lock().scroll_pos(),
        }
    }

    /// Lines kept above the screen; at [`RUN_HISTORY_LINES`] the oldest output is being dropped.
    pub fn history_lines(&self) -> usize {
        self.scroll_pos().2
    }

    /// Plain text of the whole buffer (history and screen), trailing blanks trimmed.
    pub fn text(&self) -> String {
        let term = match &self.screen {
            Screen::Grid(term) => term.lock(),
            Screen::Log(log) => return log.lock().text(),
        };
        let grid = term.grid();
        let top = -(grid.history_size() as i32);
        let bottom = grid.screen_lines() as i32;
        let mut out = String::new();
        for l in top..bottom {
            let row = &grid[Line(l)];
            let mut line = String::new();
            for c in 0..grid.columns() {
                let cell = &row[Column(c)];
                if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    line.push(cell.c);
                }
            }
            out.push_str(line.trim_end());
            if !row[Column(grid.columns() - 1)].flags.contains(Flags::WRAPLINE) {
                out.push('\n');
            }
        }
        out.trim_end().to_string()
    }

    /// Matches of `needle` in the whole buffer (history and screen), top to bottom, at most
    /// [`MAX_FOUND`] (the ones around the view when there are more).
    pub fn find(&self, needle: &str, case: bool) -> Vec<Found> {
        let term = match &self.screen {
            Screen::Grid(term) => term.lock(),
            Screen::Log(log) => return log.lock().find(needle, case),
        };
        let grid = term.grid();
        let top = -(grid.history_size() as i32);
        let rows = (top..grid.screen_lines() as i32).map(|l| {
            let row = &grid[Line(l)];
            let wrapped = row[Column(grid.columns() - 1)].flags.contains(Flags::WRAPLINE);
            // Trailing blanks of a row that ends its line never take part in a match.
            let end = if wrapped { grid.columns() } else { (0..grid.columns()).rev().find(|&c| row[Column(c)].c != ' ').map_or(0, |c| c + 1) };
            let cells = (0..end).filter_map(|c| {
                let cell = &row[Column(c)];
                (!cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)).then_some((c, cell.c))
            });
            SearchRow { line: l, cells: cells.collect(), wrapped }
        });
        find_in_rows(rows, needle, case, -(grid.display_offset() as i32))
    }

    /// Scroll so that grid `line` is visible (centered when it was off screen).
    pub fn scroll_to(&self, line: i32) {
        let mut term = match &self.screen {
            Screen::Grid(term) => term.lock(),
            Screen::Log(log) => return log.lock().scroll_to(line),
        };
        let (offset, rows, history) = {
            let g = term.grid();
            (g.display_offset() as i32, g.screen_lines() as i32, g.history_size() as i32)
        };
        if line >= -offset && line < rows - offset {
            return;
        }
        let target = (rows / 2 - line).clamp(0, history);
        term.scroll_display(Scroll::Delta(target - offset));
    }

    pub fn shutdown(&self) {
        match &self.io {
            Io::Pty(tx, _) => {
                let _ = tx.send(Msg::Shutdown);
            }
            Io::Pipe(_) => self.kill(),
            Io::None => {}
        }
    }

    /// The OSC 8 hyperlink (`ESC ]8;;uri ESC \\ text ESC ]8;; ESC \\`) under a screen cell.
    pub fn hyperlink_at(&self, row: usize, col: usize) -> Option<String> {
        let term = match &self.screen {
            Screen::Grid(term) => term.lock(),
            Screen::Log(log) => return log.lock().hyperlink_at(row, col),
        };
        let grid = term.grid();
        let line = Line(row as i32 - grid.display_offset() as i32);
        if col >= term.columns() || row >= term.screen_lines() {
            return None;
        }
        grid[Point::new(line, Column(col))].hyperlink().map(|h| h.uri().to_string())
    }

    /// Copy the visible screen. Holds the lock only for the copy.
    pub fn snapshot(&self) -> Snapshot {
        let term = match &self.screen {
            Screen::Grid(term) => term.lock(),
            Screen::Log(log) => return log.lock().snapshot(),
        };
        let content = term.renderable_content();
        let cols = term.columns();
        let rows = term.screen_lines();
        let offset = content.display_offset as i32;
        let palette = Palette { overrides: content.colors };
        let blank = CellView {
            c: ' ',
            fg: palette.named(NamedColor::Foreground),
            bg: None,
            bold: false,
            italic: false,
            underline: false,
            wide: false,
            selected: false,
            link: false,
        };
        let mut cells = vec![blank; cols * rows];
        let sel = content.selection;
        for ind in content.display_iter {
            let row = ind.point.line.0 + offset;
            if row < 0 || row as usize >= rows {
                continue;
            }
            let (row, col) = (row as usize, ind.point.column.0);
            if col >= cols {
                continue;
            }
            let cell = ind.cell;
            let f = cell.flags;
            let mut fg = palette.resolve(cell.fg, f.contains(Flags::BOLD), f.contains(Flags::DIM));
            let mut bg = match cell.bg {
                Color::Named(NamedColor::Background) => None,
                c => Some(palette.resolve(c, false, false)),
            };
            if f.contains(Flags::INVERSE) {
                let b = bg.unwrap_or(palette.named(NamedColor::Background));
                bg = Some(fg);
                fg = b;
            }
            let selected = sel.is_some_and(|s| {
                let p = ind.point;
                if s.is_block {
                    p.line >= s.start.line && p.line <= s.end.line && p.column >= s.start.column && p.column <= s.end.column
                } else {
                    p >= s.start && p <= s.end
                }
            });
            let spacer = f.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
            cells[row * cols + col] = CellView {
                c: if spacer {
                    '\0'
                } else if f.contains(Flags::HIDDEN) {
                    ' '
                } else {
                    cell.c
                },
                fg,
                bg,
                bold: f.contains(Flags::BOLD),
                italic: f.contains(Flags::ITALIC),
                underline: f.intersects(Flags::UNDERLINE | Flags::DOUBLE_UNDERLINE | Flags::UNDERCURL),
                wide: f.contains(Flags::WIDE_CHAR),
                selected,
                link: cell.hyperlink().is_some(),
            };
        }
        let cur = content.cursor.point;
        let crow = cur.line.0 + offset;
        let cursor = (crow >= 0 && (crow as usize) < rows && !content.mode.contains(TermMode::VI) && content.mode.contains(TermMode::SHOW_CURSOR))
            .then(|| (crow as usize, cur.column.0.min(cols.saturating_sub(1))));
        let display_offset = content.display_offset;
        let alt_screen = content.mode.contains(TermMode::ALT_SCREEN);
        let grid = term.grid();
        let wrapped = (0..rows).map(|r| cols > 0 && grid[Line(r as i32 - offset)][Column(cols - 1)].flags.contains(Flags::WRAPLINE)).collect();
        Snapshot { cols, rows, cells, wrapped, cursor, display_offset, alt_screen }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectKind {
    Simple,
    Word,
    Line,
}

/// Our own dark ANSI palette (readable on #1e1f22), overridable by OSC 4/10/11.
struct Palette<'a> {
    overrides: &'a alacritty_terminal::term::color::Colors,
}

const ANSI: [[u8; 3]; 16] = [
    [0x1e, 0x1f, 0x22], // black
    [0xf0, 0x5d, 0x5d], // red
    [0x5f, 0xb8, 0x65], // green
    [0xe0, 0xa8, 0x5a], // yellow
    [0x56, 0x8a, 0xf2], // blue
    [0xc7, 0x7d, 0xbb], // magenta
    [0x2a, 0xac, 0xb8], // cyan
    [0xbc, 0xbe, 0xc4], // white
    [0x6f, 0x73, 0x7a], // bright black
    [0xff, 0x7b, 0x72], // bright red
    [0x7e, 0xd3, 0x84], // bright green
    [0xf2, 0xc5, 0x5c], // bright yellow
    [0x7c, 0xa8, 0xff], // bright blue
    [0xe0, 0x9e, 0xd6], // bright magenta
    [0x5c, 0xd2, 0xdc], // bright cyan
    [0xf0, 0xf1, 0xf3], // bright white
];
const FG: [u8; 3] = [0xdf, 0xe1, 0xe5];
const BG: [u8; 3] = [0x1e, 0x1f, 0x22];

fn rgb(c: Rgb) -> [u8; 3] {
    [c.r, c.g, c.b]
}

fn dim(c: [u8; 3]) -> [u8; 3] {
    [c[0] / 3 * 2, c[1] / 3 * 2, c[2] / 3 * 2]
}

impl Palette<'_> {
    fn named(&self, n: NamedColor) -> [u8; 3] {
        if let Some(c) = self.overrides[n] {
            return rgb(c);
        }
        let i = n as usize;
        match n {
            NamedColor::Foreground | NamedColor::BrightForeground => FG,
            NamedColor::Background => BG,
            NamedColor::Cursor => FG,
            NamedColor::DimForeground => dim(FG),
            _ if i < 16 => ANSI[i],
            // Dim variants (DimBlack..DimWhite) follow Cursor in the enum.
            _ => {
                let base = i.saturating_sub(NamedColor::DimBlack as usize).min(7);
                dim(ANSI[base])
            }
        }
    }

    fn indexed(&self, i: u8) -> [u8; 3] {
        if let Some(c) = self.overrides[i as usize] {
            return rgb(c);
        }
        match i {
            0..=15 => ANSI[i as usize],
            16..=231 => {
                let i = i - 16;
                let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
                [level(i / 36), level((i / 6) % 6), level(i % 6)]
            }
            _ => {
                let v = 8 + (i - 232) * 10;
                [v, v, v]
            }
        }
    }

    fn resolve(&self, c: Color, bold: bool, is_dim: bool) -> [u8; 3] {
        let out = match c {
            Color::Spec(rgb_) => rgb(rgb_),
            Color::Indexed(i) => self.indexed(if bold && i < 8 { i + 8 } else { i }),
            Color::Named(n) => {
                let n = if bold && (n as usize) < 8 { unsafe_bright(n) } else { n };
                self.named(n)
            }
        };
        if is_dim {
            dim(out)
        } else {
            out
        }
    }
}

/// Bold + normal ANSI color renders as the bright variant (xterm behavior).
fn unsafe_bright(n: NamedColor) -> NamedColor {
    use NamedColor::*;
    match n {
        Black => BrightBlack,
        Red => BrightRed,
        Green => BrightGreen,
        Yellow => BrightYellow,
        Blue => BrightBlue,
        Magenta => BrightMagenta,
        Cyan => BrightCyan,
        White => BrightWhite,
        other => other,
    }
}

/// Ends process `pid` and its children.
fn kill_tree(pid: u32) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .status();
    }
    #[cfg(unix)]
    {
        // The child is a session leader on its PTY: signal the whole group.
        let _ = std::process::Command::new("kill").args(["-TERM", "--", &format!("-{pid}")]).status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    #[test]
    fn finds_in_rows() {
        let row = |l: i32, t: &str, wrapped: bool| SearchRow { line: l, cells: t.chars().enumerate().collect(), wrapped };
        // A wide char: its spacer column is missing from the row.
        let wide = SearchRow { line: 2, cells: vec![(0, '日'), (2, 'E'), (3, 'r'), (4, 'r')], wrapped: false };
        let rows = || vec![row(-1, "Error: x  error", false), row(0, "ok", false), wide_clone(&wide)];
        fn wide_clone(w: &SearchRow) -> SearchRow {
            SearchRow { line: w.line, cells: w.cells.clone(), wrapped: w.wrapped }
        }
        let f = find_in_rows(rows(), "error", false, 0);
        assert_eq!(f.iter().map(|f| (f.line, f.cols.clone())).collect::<Vec<_>>(), vec![(-1, 0..5), (-1, 10..15)]);
        assert_eq!(&*f[0].text, "Error: x  error");
        assert_eq!(find_in_rows(rows(), "Error", true, 0).len(), 1);
        assert_eq!(find_in_rows(rows(), "err", false, 0).last().map(|f| (f.line, f.cols.clone())), Some((2, 2..5)));
        assert!(find_in_rows(rows(), "", false, 0).is_empty());
        // A match broken by soft wrap: "needle" over rows 5 and 6.
        let wrapped = vec![row(5, "xxxxxxxnee", true), row(6, "dle yy", false), row(7, "dle", false)];
        let f = find_in_rows(wrapped, "needle", false, 0);
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].line, f[0].cols.clone(), f[0].more.clone(), f[0].row), (5, 7..10, vec![(6, 0..3)], 5));
        assert_eq!(&*f[0].text, "xxxxxxxneedle yy");
    }

    #[test]
    fn quotes_program_with_spaces() {
        assert_eq!(quote_program("cmd.exe".into()), "cmd.exe");
        let bash = r"C:\Program Files\Git\bin\bash.exe";
        let quoted = quote_program(bash.into());
        if cfg!(windows) {
            assert_eq!(quoted, format!("\"{bash}\""));
            assert_eq!(quote_program(quoted.clone()), quoted);
        } else {
            assert_eq!(quoted, bash);
        }
    }

    /// A big paste into a program that never reads stdin must not block the caller (the UI).
    #[test]
    fn pipe_input_does_not_block() {
        let mut cmd = if cfg!(windows) { std::process::Command::new("ping") } else { std::process::Command::new("sleep") };
        if cfg!(windows) {
            cmd.args(["-n", "10", "127.0.0.1"]);
        } else {
            cmd.arg("10");
        }
        let s = Session::spawn_process(cmd, "", 80, 24, |_| {}).expect("spawn");
        let t = Instant::now();
        // Far more than a pipe buffer holds.
        let line = "x".repeat(256 * 1024);
        for _ in 0..4 {
            s.write(format!("{line}\r").into_bytes());
        }
        assert!(t.elapsed() < Duration::from_secs(8), "input blocked for {:?}", t.elapsed());
        s.kill();
    }

    /// A flood through the bounded pipe channel: every line reaches the console before the
    /// exit is reported, and the console keeps only the newest lines.
    #[test]
    fn pipe_flood_arrives_before_exit() {
        let path = std::env::temp_dir().join(format!("brisk-flood-{}.txt", std::process::id()));
        let mut data = String::new();
        for i in 0..300_000 {
            data.push_str(&format!("line {i} {}\n", "x".repeat(i % 40)));
        }
        std::fs::write(&path, &data).unwrap();
        let mut cmd = if cfg!(windows) { std::process::Command::new("cmd") } else { std::process::Command::new("cat") };
        if cfg!(windows) {
            cmd.args(["/C", "type"]);
        }
        cmd.arg(&path);
        let (tx, rx) = mpsc::channel();
        let s = Arc::new(std::sync::Mutex::new(None::<Session>));
        let seen = s.clone();
        let session = Session::spawn_process(cmd, "flood", 120, 30, move |e| {
            // At the exit the output must all be in.
            if e == TermEvent::Exit {
                let text = seen.lock().unwrap().as_ref().map(|s: &Session| s.text()).unwrap_or_default();
                let _ = tx.send(text);
            }
        })
        .expect("spawn");
        *s.lock().unwrap() = Some(session);
        let text = rx.recv_timeout(Duration::from_secs(60)).expect("no exit");
        let last = text.lines().last().unwrap_or("");
        assert_eq!(last, format!("line 299999 {}", "x".repeat(299_999 % 40)));
        let guard = s.lock().unwrap();
        let session = guard.as_ref().unwrap();
        assert_eq!(session.history_lines(), RUN_HISTORY_LINES);
        assert_eq!(
            text.lines().next(),
            Some(format!("line {} {}", 300_000 - RUN_HISTORY_LINES - 29, "x".repeat((300_000 - RUN_HISTORY_LINES - 29) % 40)).as_str())
        );
        let _ = std::fs::remove_file(&path);
    }

    /// A PTY session remembers that its child exited, so Stop never hits a reused pid.
    #[test]
    fn pty_exit_is_tracked() {
        let (tx, rx) = mpsc::channel();
        let shell = if cfg!(windows) { ("cmd.exe".into(), vec!["/C".into(), "exit 3".into()]) } else { ("/bin/sh".into(), vec!["-c".into(), "exit 3".into()]) };
        let opts = SpawnOptions { cwd: Some(std::env::temp_dir()), shell: Some(shell), ..SpawnOptions::default() };
        let s = Session::spawn(opts, 80, 24, 8, 16, move |e| {
            let _ = tx.send(e);
        })
        .expect("spawn");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !matches!(rx.recv_timeout(Duration::from_millis(200)), Ok(TermEvent::ChildExit(_) | TermEvent::Exit)) {
            assert!(Instant::now() < deadline, "no exit event");
        }
        let Io::Pty(_, exited) = &s.io else { panic!("not a pty") };
        assert!(exited.load(Ordering::SeqCst));
    }

    /// Spawns a real shell, runs a command and reads it back from the grid.
    #[test]
    fn echo_roundtrip() {
        let (tx, rx) = mpsc::channel();
        let opts = SpawnOptions { cwd: Some(std::env::temp_dir()), ..SpawnOptions::default() };
        let opts = if cfg!(windows) {
            SpawnOptions { shell: Some(("cmd.exe".into(), vec![])), ..opts }
        } else {
            SpawnOptions { shell: Some(("/bin/sh".into(), vec![])), ..opts }
        };
        let s = Session::spawn(opts, 80, 24, 8, 16, move |e| {
            let _ = tx.send(e);
        })
        .expect("spawn");
        s.write(b"echo brisk-ok-42\r".to_vec());
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let _ = rx.recv_timeout(Duration::from_millis(200));
            let snap = s.snapshot();
            let text: String = snap.cells.iter().map(|c| c.c).collect();
            // The echoed command and its output: the marker appears at least twice.
            if text.matches("brisk-ok-42").count() >= 2 {
                break;
            }
            assert!(Instant::now() < deadline, "no output; screen:\n{}", text);
        }
    }
}
