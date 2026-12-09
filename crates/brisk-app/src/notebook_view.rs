//! A Jupyter notebook (`.ipynb`) in an editor tab, as PyCharm shows one: a column of code and
//! Markdown cells, each code cell with its `[n]:` count and its outputs under it (text,
//! errors, pictures, Markdown). Cells are Brisk editors that grow with their text.
//!
//! Cells run in a kernel of the project interpreter (`brisk_notebook::Kernel`), started with
//! the first run. Shift+Enter runs a cell and moves to the next one, Ctrl+Enter runs it in
//! place; the toolbar runs all, interrupts, restarts and clears. The notebook is saved like
//! any file (Save All, closing the tab, leaving the window), in Jupyter's own format.

use crate::editor::Editor;
use crate::markdown_view::{OnLink, Prepared};
use crate::theme::{mono_font, ui_font, ui_px, Theme};
use brisk_notebook::{output, Cell, CellKind, Event, Kernel, Notebook, Shown};
use gpui::prelude::*;
use gpui::{div, img, px, AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, ObjectFit, ScrollHandle, SharedString, Subscription, Window};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// Text outputs longer than this are cut (the rest is counted).
const MAX_OUTPUT_LINES: usize = 1_000;

pub enum NbEvent {
    /// A cell is to run and no kernel is up: the workspace starts one ([`NotebookView::start_kernel`]).
    NeedKernel,
    /// Install a package into the project interpreter (`ipykernel`).
    Install(String),
    /// A message for the status bar and a toast.
    Status(String, bool),
}

impl EventEmitter<NbEvent> for NotebookView {}

#[derive(Clone, Debug, PartialEq)]
pub enum KState {
    Off,
    Starting,
    /// Up, with the interpreter's version.
    Idle(String),
    Busy(String),
    /// Could not start, or stopped on its own: why.
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Run {
    Idle,
    Queued,
    Running,
}

enum Out {
    Text { text: SharedString, err: bool, more: usize },
    Error { head: SharedString, traceback: SharedString },
    Image(Arc<gpui::Image>),
    Markdown(Rc<Prepared>),
    Html(String),
    Note(SharedString),
}

struct CellView {
    uid: u64,
    kind: CellKind,
    editor: Entity<Editor>,
    outputs: Vec<Value>,
    shown: Vec<Out>,
    count: Option<u64>,
    run: Run,
    /// `clear_output(wait=True)`: clear when the next output comes.
    clear_next: bool,
    /// A Markdown cell shows its editor instead of the rendered text.
    editing: bool,
    /// The rendered Markdown and the buffer version it is of.
    md: Option<(u64, Rc<Prepared>)>,
    rest: Map<String, Value>,
    /// Lines of the editor at the last layout: the cell grows when they change.
    lines: usize,
    _watch: gpui::Subscription,
}

pub struct NotebookView {
    pub path: PathBuf,
    pub title: String,
    dir: PathBuf,
    focus: FocusHandle,
    meta: Map<String, Value>,
    with_ids: bool,
    cells: Vec<CellView>,
    selected: usize,
    /// Cells added, removed or moved, or outputs changed, since the last save.
    changed: bool,
    /// The file is not a notebook Brisk can read: shown instead of the cells, never saved.
    pub load_error: Option<String>,
    kernel: Option<Kernel>,
    pub kstate: KState,
    /// Cells to send once the kernel is up.
    waiting: Vec<u64>,
    /// The interpreter lacks this package (`ipykernel`).
    missing: Option<String>,
    python: Option<PathBuf>,
    /// The end of what the bridge wrote to stderr, for when it fails.
    stderr: String,
    next_uid: u64,
    /// Bumped per kernel: an old poll loop stops.
    generation: u64,
    scroll: ScrollHandle,
}

fn new_editor(kind: CellKind, text: &str, cx: &mut Context<NotebookView>) -> Entity<Editor> {
    cx.new(|cx| {
        let mut e = Editor::scratch(text, cx);
        e.set_language(match kind {
            CellKind::Code => Some(brisk_syntax::Lang::Python),
            CellKind::Markdown => brisk_syntax::Lang::from_path(Path::new("cell.md")),
            CellKind::Raw => None,
        });
        e.fit_height = true;
        e.show_gutter = false;
        e.buffer.mark_saved();
        e
    })
}

/// Lays the notebook out again when cell `uid`'s editor gains or loses lines (typing alone
/// redraws only the editor).
fn watch(uid: u64, editor: &Entity<Editor>, cx: &mut Context<NotebookView>) -> Subscription {
    cx.observe(editor, move |v, ed, cx| {
        let n = ed.read(cx).buffer.len_lines();
        if let Some(c) = v.cells.iter_mut().find(|c| c.uid == uid) {
            if c.lines != n {
                c.lines = n;
                cx.notify();
            }
        }
    })
}

impl NotebookView {
    pub fn open(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let title = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let (nb, load_error) = match std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| Notebook::parse(&t)) {
            Ok(nb) => (nb, None),
            Err(e) => (Notebook { cells: Vec::new(), rest: Map::new() }, Some(e)),
        };
        let mut v = NotebookView {
            path,
            title,
            dir,
            focus: cx.focus_handle(),
            with_ids: nb.has_ids(),
            meta: nb.rest,
            cells: Vec::new(),
            selected: 0,
            changed: false,
            load_error,
            kernel: None,
            kstate: KState::Off,
            waiting: Vec::new(),
            missing: None,
            python: None,
            stderr: String::new(),
            next_uid: 1,
            generation: 0,
            scroll: ScrollHandle::new(),
        };
        for c in nb.cells {
            let cv = v.cell_view(c, cx);
            v.cells.push(cv);
        }
        v
    }

    fn cell_view(&mut self, c: Cell, cx: &mut Context<Self>) -> CellView {
        let uid = self.next_uid;
        self.next_uid += 1;
        let editor = new_editor(c.kind, &c.source, cx);
        let lines = editor.read(cx).buffer.len_lines();
        let _watch = watch(uid, &editor, cx);
        let mut cv = CellView {
            uid,
            kind: c.kind,
            editor,
            outputs: c.outputs,
            shown: Vec::new(),
            count: c.execution_count,
            run: Run::Idle,
            clear_next: false,
            editing: c.source.trim().is_empty(),
            md: None,
            rest: c.rest,
            lines,
            _watch,
        };
        cv.shown = cv.outputs.iter().map(|o| out_of(o, &self.dir)).collect();
        cv
    }

    /// The notebook as it would be saved.
    pub fn notebook(&self, cx: &App) -> Notebook {
        let cells = self
            .cells
            .iter()
            .map(|c| Cell {
                kind: c.kind,
                source: c.editor.read(cx).text_string(),
                outputs: if c.kind == CellKind::Code { c.outputs.clone() } else { Vec::new() },
                execution_count: c.count.filter(|_| c.kind == CellKind::Code),
                rest: c.rest.clone(),
            })
            .collect();
        Notebook { cells, rest: self.meta.clone() }
    }

    pub fn is_dirty(&self, cx: &App) -> bool {
        self.load_error.is_none() && (self.changed || self.cells.iter().any(|c| c.editor.read(cx).buffer.is_dirty()))
    }

    /// Writes the notebook when it changed. Ok(true) when it was written.
    pub fn save(&mut self, cx: &mut Context<Self>) -> Result<bool, String> {
        if !self.is_dirty(cx) {
            return Ok(false);
        }
        let text = self.notebook(cx).to_text();
        brisk_platform::fs::write_atomic(&self.path, text.as_bytes()).map_err(|e| format!("Cannot save {}: {e}", self.title))?;
        self.changed = false;
        for c in &self.cells {
            c.editor.update(cx, |e, _| e.buffer.mark_saved());
        }
        Ok(true)
    }

    /// The cell editor that has keyboard focus.
    pub fn focused_editor(&self, window: &Window, cx: &App) -> Option<Entity<Editor>> {
        self.cells.iter().map(|c| &c.editor).find(|e| e.read(cx).focus_handle(cx).is_focused(window)).cloned()
    }

    /// What gets focus when the tab is shown: the selected cell's editor when it is one.
    pub fn tab_focus(&self, cx: &App) -> FocusHandle {
        match self.cells.get(self.selected) {
            Some(c) if c.kind != CellKind::Markdown || c.editing => c.editor.read(cx).focus_handle(cx),
            _ => self.focus.clone(),
        }
    }

    /// The cell whose editor has the keyboard is the selected one.
    fn sync_selection(&mut self, window: &Window, cx: &App) {
        if let Some(i) = self.cells.iter().position(|c| c.editor.read(cx).focus_handle(cx).is_focused(window)) {
            self.selected = i;
        }
    }

    fn select(&mut self, i: usize, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.cells.get(i) else { return };
        self.selected = i;
        if focus {
            if c.kind == CellKind::Markdown && !c.editing {
                window.focus(&self.focus);
            } else {
                let f = c.editor.read(cx).focus_handle(cx);
                window.focus(&f);
            }
        }
        self.scroll.scroll_to_item(i);
        cx.notify();
    }

    // --- Running ---------------------------------------------------------------

    /// Runs cell `i`: code goes to the kernel (started first when needed), Markdown is shown
    /// rendered.
    pub fn run_cell(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.load_error.is_some() {
            return;
        }
        let Some(c) = self.cells.get_mut(i) else { return };
        match c.kind {
            CellKind::Markdown => {
                c.editing = false;
                cx.notify();
                return;
            }
            CellKind::Raw => return,
            CellKind::Code => {}
        }
        if c.run != Run::Idle {
            return;
        }
        c.outputs.clear();
        c.shown.clear();
        c.clear_next = false;
        c.run = Run::Queued;
        self.changed = true;
        let (uid, code) = (c.uid, c.editor.read(cx).text_string());
        match (&self.kstate, self.kernel.as_mut()) {
            (KState::Idle(_) | KState::Busy(_), Some(k)) => {
                if let Err(e) = k.execute(uid, &code) {
                    self.kernel_failed(format!("Cannot reach the kernel: {e}"), cx);
                }
            }
            (KState::Starting, Some(_)) => self.waiting.push(uid),
            _ => {
                self.waiting.push(uid);
                self.missing = None;
                self.kstate = KState::Starting;
                cx.emit(NbEvent::NeedKernel);
            }
        }
        cx.notify();
    }

    /// Shift+Enter: run the selected cell and go to the next one (a new code cell after the
    /// last one).
    pub fn run_and_advance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_selection(window, cx);
        let i = self.selected;
        self.run_cell(i, cx);
        if i + 1 >= self.cells.len() {
            self.insert_cell(i + 1, CellKind::Code, cx);
        }
        self.select(i + 1, true, window, cx);
    }

    pub fn run_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_selection(window, cx);
        let i = self.selected;
        self.run_cell(i, cx);
        if self.cells.get(i).is_some_and(|c| c.kind == CellKind::Markdown) {
            window.focus(&self.focus);
        }
    }

    pub fn run_all(&mut self, cx: &mut Context<Self>) {
        for i in 0..self.cells.len() {
            self.run_cell(i, cx);
        }
    }

    pub fn interrupt(&mut self, cx: &mut Context<Self>) {
        if let Some(k) = self.kernel.as_mut() {
            if let Err(e) = k.interrupt() {
                self.kernel_failed(format!("Cannot reach the kernel: {e}"), cx);
            }
        }
    }

    pub fn restart(&mut self, cx: &mut Context<Self>) {
        let Some(k) = self.kernel.as_mut() else { return };
        if let Err(e) = k.restart() {
            self.kernel_failed(format!("Cannot reach the kernel: {e}"), cx);
            return;
        }
        self.kstate = KState::Starting;
        cx.notify();
    }

    pub fn clear_outputs(&mut self, cx: &mut Context<Self>) {
        for c in &mut self.cells {
            if !c.outputs.is_empty() || c.count.is_some() {
                c.outputs.clear();
                c.shown.clear();
                c.count = None;
                self.changed = true;
            }
        }
        cx.notify();
    }

    /// Starts a kernel with `python` in `cwd`; the workspace calls this on `NeedKernel`.
    pub fn start_kernel(&mut self, python: PathBuf, cwd: &Path, env: &HashMap<String, String>, cx: &mut Context<Self>) {
        self.kernel = None;
        self.stderr.clear();
        self.python = Some(python.clone());
        match Kernel::start(&python, cwd, env) {
            Ok(k) => {
                self.kernel = Some(k);
                self.kstate = KState::Starting;
                self.generation += 1;
                self.poll(self.generation, cx);
            }
            Err(e) => self.kernel_failed(format!("Cannot start {}: {e}", python.display()), cx),
        }
        cx.notify();
    }

    /// The workspace would not start a kernel (restricted mode, a remote interpreter).
    pub fn kernel_refused(&mut self, why: String, cx: &mut Context<Self>) {
        self.kernel_failed(why, cx);
    }

    fn kernel_failed(&mut self, why: String, cx: &mut Context<Self>) {
        self.kernel = None;
        self.kstate = KState::Failed(why);
        self.waiting.clear();
        for c in &mut self.cells {
            c.run = Run::Idle;
        }
        cx.notify();
    }

    fn poll(&mut self, generation: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            let busy = this.update(cx, |v, cx| (v.generation == generation).then(|| v.pump(cx))).ok().flatten();
            let Some(busy) = busy else { return };
            let ms = if busy { 30 } else { 250 };
            cx.background_executor().timer(Duration::from_millis(ms)).await;
        })
        .detach();
    }

    /// Applies the kernel's events. True while something runs or starts (poll faster).
    fn pump(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(k) = self.kernel.as_mut() else { return false };
        let events = k.events();
        if events.is_empty() {
            return matches!(self.kstate, KState::Starting | KState::Busy(_));
        }
        for e in events {
            match e {
                Event::Missing(m) => {
                    self.kernel = None;
                    self.kstate = KState::Off;
                    self.missing = Some(m);
                    self.waiting.clear();
                    for c in &mut self.cells {
                        c.run = Run::Idle;
                    }
                }
                Event::Ready(version) => {
                    self.kstate = KState::Idle(version);
                    let waiting = std::mem::take(&mut self.waiting);
                    for uid in waiting {
                        let Some(code) = self.cells.iter().find(|c| c.uid == uid).map(|c| c.editor.read(cx).text_string()) else { continue };
                        if let Some(k) = self.kernel.as_mut() {
                            let _ = k.execute(uid, &code);
                        }
                    }
                }
                Event::Started { id, count } => {
                    if let Some(c) = self.cell_mut(id) {
                        c.run = Run::Running;
                        c.count = count;
                    }
                    if let KState::Idle(v) = &self.kstate {
                        self.kstate = KState::Busy(v.clone());
                    }
                }
                Event::Output { id, output } => {
                    let dir = self.dir.clone();
                    if let Some(c) = self.cell_mut(id) {
                        if std::mem::take(&mut c.clear_next) {
                            c.outputs.clear();
                        }
                        output::append(&mut c.outputs, output);
                        c.shown = c.outputs.iter().map(|o| out_of(o, &dir)).collect();
                        self.changed = true;
                    }
                }
                Event::Clear { id, wait } => {
                    if let Some(c) = self.cell_mut(id) {
                        if wait {
                            c.clear_next = true;
                        } else {
                            c.outputs.clear();
                            c.shown.clear();
                        }
                    }
                }
                Event::Done { id, .. } => {
                    if let Some(c) = self.cell_mut(id) {
                        c.run = Run::Idle;
                    }
                    if self.cells.iter().all(|c| c.run == Run::Idle) {
                        if let KState::Busy(v) = &self.kstate {
                            self.kstate = KState::Idle(v.clone());
                        }
                    }
                }
                Event::Restarted => {
                    let v = self.python_version();
                    self.kstate = KState::Idle(v);
                    for c in &mut self.cells {
                        c.run = Run::Idle;
                    }
                    cx.emit(NbEvent::Status("Kernel restarted".into(), false));
                }
                Event::Died => self.kernel_failed("The kernel stopped: it crashed or ran out of memory. Run a cell to start a new one.".into(), cx),
                Event::Fail(msg) => {
                    if self.kstate == KState::Starting {
                        self.kernel_failed(msg, cx);
                    } else {
                        cx.emit(NbEvent::Status(msg, true));
                    }
                }
                Event::Stderr(t) => {
                    self.stderr.push_str(&t);
                    if self.stderr.len() > 8_000 {
                        let cut = self.stderr.len() - 4_000;
                        let cut = (cut..self.stderr.len()).find(|&i| self.stderr.is_char_boundary(i)).unwrap_or(0);
                        self.stderr.drain(..cut);
                    }
                }
                Event::Exited(code) => {
                    if self.kernel.is_some() && !matches!(self.kstate, KState::Failed(_) | KState::Off) {
                        let tail = self.stderr.trim().lines().last().unwrap_or("").to_string();
                        let code = code.map_or(String::new(), |c| format!(" (exit code {c})"));
                        let why = if tail.is_empty() { format!("The kernel stopped{code}") } else { format!("The kernel stopped{code}: {tail}") };
                        self.kernel_failed(why, cx);
                    }
                    self.kernel = None;
                }
            }
        }
        cx.notify();
        true
    }

    fn python_version(&self) -> String {
        match &self.kstate {
            KState::Idle(v) | KState::Busy(v) => v.clone(),
            _ => String::new(),
        }
    }

    fn cell_mut(&mut self, uid: u64) -> Option<&mut CellView> {
        self.cells.iter_mut().find(|c| c.uid == uid)
    }

    // --- Editing cells -----------------------------------------------------------

    pub fn insert_cell(&mut self, at: usize, kind: CellKind, cx: &mut Context<Self>) {
        let cell = Cell::new(kind, "", self.with_ids);
        let cv = self.cell_view(cell, cx);
        let at = at.min(self.cells.len());
        self.cells.insert(at, cv);
        self.changed = true;
        cx.notify();
    }

    fn add_below(&mut self, kind: CellKind, window: &mut Window, cx: &mut Context<Self>) {
        let at = if self.cells.is_empty() { 0 } else { self.selected + 1 };
        self.insert_cell(at, kind, cx);
        self.select(at, true, window, cx);
    }

    fn delete_cell(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i >= self.cells.len() {
            return;
        }
        self.cells.remove(i);
        self.changed = true;
        if self.cells.is_empty() {
            self.insert_cell(0, CellKind::Code, cx);
        }
        self.select(i.min(self.cells.len() - 1), true, window, cx);
    }

    fn move_cell(&mut self, i: usize, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let j = if up { i.checked_sub(1) } else { Some(i + 1).filter(|&j| j < self.cells.len()) };
        let Some(j) = j else { return };
        self.cells.swap(i, j);
        self.changed = true;
        self.select(j, true, window, cx);
    }

    fn set_kind(&mut self, i: usize, kind: CellKind, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.cells.get(i) else { return };
        if c.kind == kind {
            return;
        }
        let text = c.editor.read(cx).text_string();
        let editor = new_editor(kind, &text, cx);
        let uid = self.cells[i].uid;
        let watcher = watch(uid, &editor, cx);
        let c = &mut self.cells[i];
        c.kind = kind;
        c.editor = editor;
        c._watch = watcher;
        c.outputs.clear();
        c.shown.clear();
        c.count = None;
        c.editing = true;
        c.md = None;
        c.rest.remove("attachments");
        self.changed = true;
        self.select(i, true, window, cx);
    }

    /// Up on the first line or Down on the last one moves to the cell above or below. True
    /// when it did.
    pub fn arrow(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.sync_selection(window, cx);
        let Some(c) = self.cells.get(self.selected) else { return false };
        let ed = c.editor.read(cx);
        if ed.completion_open() || ed.buffer.selections.len() != 1 || !ed.buffer.primary().is_empty() {
            return false;
        }
        let (line, _) = ed.buffer.pos_to_line_col(ed.buffer.primary().head);
        let last = ed.buffer.len_lines().saturating_sub(1);
        let target = if up && line == 0 {
            self.selected.checked_sub(1)
        } else if !up && line >= last {
            Some(self.selected + 1).filter(|&j| j < self.cells.len())
        } else {
            None
        };
        let Some(t) = target else { return false };
        // Into the cell above at its end, below at its start.
        let ed = self.cells[t].editor.clone();
        ed.update(cx, |e, _| {
            let pos = if up { e.buffer.len_chars() } else { 0 };
            e.buffer.set_caret(pos, false);
        });
        self.select(t, true, window, cx);
        true
    }

    /// Esc in a Markdown cell's editor shows it rendered.
    pub fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.sync_selection(window, cx);
        let Some(c) = self.cells.get_mut(self.selected) else { return false };
        if c.kind != CellKind::Markdown || !c.editing || c.editor.read(cx).completion_open() {
            return false;
        }
        c.editing = false;
        window.focus(&self.focus);
        cx.notify();
        true
    }

    // --- Smokes --------------------------------------------------------------------

    #[cfg(feature = "smoke")]
    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }

    #[cfg(feature = "smoke")]
    pub fn cell_text(&self, i: usize, cx: &App) -> String {
        self.cells.get(i).map(|c| c.editor.read(cx).text_string()).unwrap_or_default()
    }

    #[cfg(feature = "smoke")]
    pub fn cell_editor(&self, i: usize) -> Option<Entity<Editor>> {
        self.cells.get(i).map(|c| c.editor.clone())
    }

    /// What cell `i` shows under it, one line per output: its text, `image`, `error: head`.
    #[cfg(feature = "smoke")]
    pub fn output_summary(&self, i: usize) -> Vec<String> {
        let Some(c) = self.cells.get(i) else { return Vec::new() };
        c.shown
            .iter()
            .map(|o| match o {
                Out::Text { text, .. } => text.to_string(),
                Out::Error { head, .. } => format!("error: {head}"),
                Out::Image(_) => "image".into(),
                Out::Markdown(_) => "markdown".into(),
                Out::Html(_) => "html".into(),
                Out::Note(n) => n.to_string(),
            })
            .collect()
    }

    #[cfg(feature = "smoke")]
    pub fn count_of(&self, i: usize) -> Option<u64> {
        self.cells.get(i).and_then(|c| c.count)
    }

    #[cfg(feature = "smoke")]
    pub fn selected(&self) -> usize {
        self.selected
    }

    #[cfg(feature = "smoke")]
    pub fn busy(&self) -> bool {
        matches!(self.kstate, KState::Starting | KState::Busy(_)) || self.cells.iter().any(|c| c.run != Run::Idle)
    }
}

/// What to draw for one output, decoded once.
fn out_of(o: &Value, dir: &Path) -> Out {
    match output::show(o) {
        Shown::Text { text, err } => {
            let text = text.strip_suffix('\n').unwrap_or(&text);
            let n = text.lines().count();
            let (text, more) = if n > MAX_OUTPUT_LINES {
                let end = text.match_indices('\n').nth(MAX_OUTPUT_LINES - 1).map_or(text.len(), |(i, _)| i);
                (&text[..end], n - MAX_OUTPUT_LINES)
            } else {
                (text, 0)
            };
            Out::Text { text: text.to_string().into(), err, more }
        }
        Shown::Error { head, traceback } => Out::Error { head: head.into(), traceback: traceback.into() },
        Shown::Png(b) => Out::Image(Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, b))),
        Shown::Jpeg(b) => Out::Image(Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Jpeg, b))),
        Shown::Svg(b) => Out::Image(Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Svg, b))),
        Shown::Markdown(t) => Out::Markdown(Rc::new(Prepared::new(&t, dir))),
        Shown::Html(h) => Out::Html(h),
        Shown::Other(m) if m.is_empty() => Out::Note("(empty output)".into()),
        Shown::Other(m) => Out::Note(format!("Output Brisk cannot show: {}", m.join(", ")).into()),
    }
}

/// Links in Markdown cells: web and mail links open in the browser.
fn on_link() -> OnLink {
    Rc::new(|url, cx| {
        if let Some(url) = crate::links::external_url(url) {
            if !crate::smoke::active() {
                let _ = crate::links::open_url(cx, &url);
            }
        }
    })
}

impl Focusable for NotebookView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn tool(id: &'static str, icon: &'static str, tip: &'static str, enabled: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size(ui_px(26.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(Theme::hover_row())))
        .tooltip(move |_, cx| cx.new(|_| crate::workspace::Tip(tip.into())).into())
        .child(crate::icons::ui_icon(icon, 16., if enabled { Theme::text_muted() } else { Theme::text_dim().opacity(0.5) }))
}

fn text_tool(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(ui_px(26.))
        .px(px(8.))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .rounded(px(4.))
        .cursor_pointer()
        .hover(|s| s.bg(Theme::hover_row()))
        .text_size(ui_px(12.5))
        .text_color(Theme::text_muted())
        .child(crate::icons::ui_icon("plus", 14., Theme::text_muted()))
        .child(label)
}

impl NotebookView {
    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let up = self.kernel.is_some();
        let busy = matches!(self.kstate, KState::Busy(_)) || self.cells.iter().any(|c| c.run != Run::Idle);
        let status = match &self.kstate {
            KState::Off => "Kernel not started".to_string(),
            KState::Starting => "Starting kernel…".to_string(),
            KState::Idle(v) => format!("Python {v} · idle"),
            KState::Busy(v) => format!("Python {v} · busy"),
            KState::Failed(_) => "Kernel stopped".to_string(),
        };
        div()
            .flex_none()
            .h(ui_px(36.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(2.))
            .border_b_1()
            .border_color(Theme::divider())
            .bg(Theme::panel())
            .font_family(ui_font())
            .child(tool("nb-run-all", "tw-run", "Run All", true).on_click(cx.listener(|v, _, _, cx| v.run_all(cx))))
            .child(tool("nb-interrupt", "tw-stop", "Interrupt Kernel", up && busy).on_click(cx.listener(|v, _, _, cx| v.interrupt(cx))))
            .child(tool("nb-restart", "tw-rerun", "Restart Kernel", up).on_click(cx.listener(|v, _, _, cx| v.restart(cx))))
            .child(tool("nb-clear", "eraser", "Clear All Outputs", true).on_click(cx.listener(|v, _, _, cx| v.clear_outputs(cx))))
            .child(div().w(px(1.)).h(ui_px(18.)).mx(px(6.)).bg(Theme::divider()))
            .child(text_tool("nb-add-code", "Code").on_click(cx.listener(|v, _, window, cx| v.add_below(CellKind::Code, window, cx))))
            .child(text_tool("nb-add-md", "Markdown").on_click(cx.listener(|v, _, window, cx| v.add_below(CellKind::Markdown, window, cx))))
            .child(div().flex_1())
            .when(matches!(self.kstate, KState::Starting | KState::Busy(_)), |d| d.child(crate::icons::ui_icon("loader-circle", 14., Theme::text_muted())))
            .child(div().pl(px(6.)).pr(px(4.)).text_size(ui_px(12.)).text_color(Theme::text_muted()).child(status))
    }

    fn render_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (text, install) = if let Some(m) = &self.missing {
            let py = self.python.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
            (format!("{m} is not installed in {py}. Notebooks run in a Jupyter kernel of the project interpreter."), Some(m.clone()))
        } else if let KState::Failed(why) = &self.kstate {
            (why.clone(), None)
        } else {
            return None;
        };
        Some(
            div()
                .flex_none()
                .px(px(12.))
                .py(px(7.))
                .flex()
                .items_center()
                .gap(px(10.))
                .bg(Theme::warning_bg())
                .border_b_1()
                .border_color(Theme::divider())
                .font_family(ui_font())
                .text_size(ui_px(12.5))
                .child(crate::icons::ui_icon("triangle-alert", 14., Theme::warning()))
                .child(div().flex_1().min_w_0().child(text))
                .when_some(install, |d, m| {
                    let label: SharedString = format!("Install {m}").into();
                    d.child(
                        div()
                            .id("nb-install")
                            .px(px(10.))
                            .h(ui_px(24.))
                            .flex()
                            .items_center()
                            .rounded(px(4.))
                            .bg(Theme::accent())
                            .text_color(gpui::white())
                            .cursor_pointer()
                            .child(label)
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.missing = None;
                                cx.emit(NbEvent::Install(m.clone()));
                                cx.notify();
                            })),
                    )
                })
                .into_any_element(),
        )
    }

    fn render_out(&self, uid: u64, ix: usize, o: &Out, cx: &mut Context<Self>) -> AnyElement {
        let copy = |text: String| {
            div()
                .id(SharedString::from(format!("nb-copy-{uid}-{ix}")))
                .absolute()
                .top(px(2.))
                .right(px(2.))
                .size(ui_px(22.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .invisible()
                .group_hover("nb-out", |s| s.visible())
                .cursor_pointer()
                .bg(Theme::panel())
                .hover(|s| s.bg(Theme::hover_row()))
                .tooltip(|_, cx| cx.new(|_| crate::workspace::Tip("Copy Output".into())).into())
                .child(crate::icons::ui_icon("copy", 13., Theme::text_muted()))
                .on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone())))
        };
        let mono = |d: gpui::Div| d.font_family(mono_font()).text_size(ui_px(13.)).line_height(gpui::relative(1.35));
        let body = match o {
            Out::Text { text, err, more } => mono(div().w_full().px(px(6.)).py(px(3.)))
                .when(*err, |d| d.bg(Theme::diff_deleted_bg()).rounded(px(3.)))
                .child(text.clone())
                .when(*more > 0, |d| d.child(div().pt(px(4.)).text_color(Theme::text_muted()).font_family(ui_font()).child(format!("… {more} more lines"))))
                .child(copy(text.to_string()))
                .into_any_element(),
            Out::Error { head, traceback } => mono(div().w_full().px(px(6.)).py(px(4.)).rounded(px(3.)).bg(Theme::diff_deleted_bg()))
                .child(div().text_color(Theme::error()).font_weight(gpui::FontWeight::SEMIBOLD).child(head.clone()))
                .when(!traceback.is_empty(), |d| d.child(div().pt(px(4.)).text_color(Theme::text_muted()).child(traceback.clone())))
                .child(copy(format!("{head}\n{traceback}")))
                .into_any_element(),
            Out::Image(im) => div().py(px(4.)).child(img(im.clone()).max_w_full().object_fit(ObjectFit::ScaleDown)).into_any_element(),
            Out::Markdown(p) => div().w_full().px(px(6.)).child(p.render(on_link())).into_any_element(),
            Out::Html(html) => {
                let html = html.clone();
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(6.))
                    .text_size(ui_px(12.5))
                    .text_color(Theme::text_muted())
                    .child("HTML output")
                    .child(
                        div()
                            .id(SharedString::from(format!("nb-html-{uid}-{ix}")))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_color(Theme::accent())
                            .cursor_pointer()
                            .child(crate::icons::ui_icon("external-link", 12., Theme::accent()))
                            .child("Open in Browser")
                            .on_click(cx.listener(move |_, _, _, cx| {
                                let file = std::env::temp_dir().join(format!("brisk-notebook-output-{uid}-{ix}.html"));
                                match std::fs::write(&file, html.as_bytes()) {
                                    Ok(()) => cx.open_with_system(&file),
                                    Err(e) => cx.emit(NbEvent::Status(format!("Cannot write {}: {e}", file.display()), true)),
                                }
                            })),
                    )
                    .into_any_element()
            }
            Out::Note(n) => div().px(px(6.)).text_size(ui_px(12.5)).text_color(Theme::text_muted()).child(n.clone()).into_any_element(),
        };
        div().relative().w_full().group("nb-out").child(body).into_any_element()
    }

    fn render_cell(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let selected = i == self.selected;
        let c = &self.cells[i];
        let uid = c.uid;
        let focused = c.editor.read(cx).focus_handle(cx).is_focused(window);
        let label = match (c.kind, c.run) {
            (CellKind::Code, Run::Running | Run::Queued) => "[*]:".to_string(),
            (CellKind::Code, Run::Idle) => format!("[{}]:", c.count.map_or(" ".to_string(), |n| n.to_string())),
            _ => String::new(),
        };
        let lines = c.editor.read(cx).buffer.len_lines().max(1);
        let lh = crate::editor::line_height();
        let edit_box = |editor: Entity<Editor>| {
            div()
                .w_full()
                .h(px(lines as f32 * lh + 12.))
                .relative()
                .rounded(px(4.))
                .border_1()
                .border_color(if focused { Theme::accent() } else { Theme::divider() })
                .bg(Theme::editor_bg())
                .child(div().absolute().top(px(6.)).bottom(px(5.)).left(px(6.)).right(px(4.)).child(editor))
        };
        let content: AnyElement = match c.kind {
            CellKind::Markdown if !c.editing => {
                let version = c.editor.read(cx).buffer.version();
                let fresh = c.md.as_ref().filter(|(v, _)| *v == version).map(|(_, p)| p.clone());
                let p = match fresh {
                    Some(p) => p,
                    None => {
                        let p = Rc::new(Prepared::new(&c.editor.read(cx).text_string(), &self.dir));
                        self.cells[i].md = Some((version, p.clone()));
                        p
                    }
                };
                div()
                    .id(SharedString::from(format!("nb-md-{uid}")))
                    .w_full()
                    .px(px(8.))
                    .py(px(4.))
                    .child(p.render(on_link()))
                    .on_click(cx.listener(move |v, e: &gpui::ClickEvent, window, cx| {
                        let Some(i) = v.cells.iter().position(|c| c.uid == uid) else { return };
                        if e.click_count() >= 2 {
                            v.cells[i].editing = true;
                        }
                        v.select(i, true, window, cx);
                    }))
                    .into_any_element()
            }
            _ => edit_box(c.editor.clone()).into_any_element(),
        };
        let c = &self.cells[i];
        let outs: Vec<AnyElement> = c.shown.iter().enumerate().map(|(ix, o)| self.render_out(uid, ix, o, cx)).collect();
        let kind = c.kind;
        let actions = div()
            .absolute()
            .top(px(2.))
            .right(px(8.))
            .flex()
            .gap(px(1.))
            .p(px(1.))
            .rounded(px(5.))
            .bg(Theme::panel())
            .border_1()
            .border_color(Theme::divider())
            .child(
                div()
                    .id(SharedString::from(format!("nb-kind-{uid}")))
                    .px(px(6.))
                    .h(ui_px(22.))
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.bg(Theme::hover_row()))
                    .text_size(ui_px(11.5))
                    .text_color(Theme::text_muted())
                    .tooltip(|_, cx| cx.new(|_| crate::workspace::Tip("Switch between code and Markdown".into())).into())
                    .child(if kind == CellKind::Markdown { "Markdown" } else { "Code" })
                    .on_click(cx.listener(move |v, _, window, cx| {
                        let Some(i) = v.cells.iter().position(|c| c.uid == uid) else { return };
                        let to = if v.cells[i].kind == CellKind::Markdown { CellKind::Code } else { CellKind::Markdown };
                        v.set_kind(i, to, window, cx);
                    })),
            )
            .child(tool_small(uid, "up", "arrow-up", "Move Cell Up").on_click(cx.listener(move |v, _, window, cx| {
                if let Some(i) = v.cells.iter().position(|c| c.uid == uid) {
                    v.move_cell(i, true, window, cx);
                }
            })))
            .child(tool_small(uid, "down", "arrow-down", "Move Cell Down").on_click(cx.listener(move |v, _, window, cx| {
                if let Some(i) = v.cells.iter().position(|c| c.uid == uid) {
                    v.move_cell(i, false, window, cx);
                }
            })))
            .child(tool_small(uid, "delete", "x", "Delete Cell").on_click(cx.listener(move |v, _, window, cx| {
                if let Some(i) = v.cells.iter().position(|c| c.uid == uid) {
                    v.delete_cell(i, window, cx);
                }
            })));
        let run = div()
            .id(SharedString::from(format!("nb-run-{uid}")))
            .size(ui_px(22.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .hover(|s| s.bg(Theme::hover_row()))
            .tooltip(|_, cx| cx.new(|_| crate::workspace::Tip("Run Cell (Ctrl+Enter)".into())).into())
            .child(crate::icons::ui_icon("play", 13., Theme::run_icon()))
            .on_click(cx.listener(move |v, _, window, cx| {
                if let Some(i) = v.cells.iter().position(|c| c.uid == uid) {
                    v.select(i, false, window, cx);
                    v.run_cell(i, cx);
                }
            }));
        div()
            .id(SharedString::from(format!("nb-cell-{uid}")))
            .group("nb-cell")
            .relative()
            .w_full()
            .flex()
            .py(px(5.))
            .pr(px(16.))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |v, _, _, cx| {
                    if let Some(i) = v.cells.iter().position(|c| c.uid == uid) {
                        if v.selected != i {
                            v.selected = i;
                            cx.notify();
                        }
                    }
                }),
            )
            .child(div().absolute().left_0().top(px(5.)).bottom(px(5.)).w(px(3.)).rounded(px(2.)).when(selected, |d| d.bg(Theme::accent())))
            .child(
                div()
                    .w(px(72.))
                    .flex_none()
                    .pt(px(4.))
                    .pr(px(6.))
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(2.))
                    .font_family(mono_font())
                    .text_size(ui_px(12.))
                    .text_color(if c.run == Run::Idle { Theme::text_muted() } else { Theme::accent() })
                    .child(label)
                    .when(kind == CellKind::Code, |d| {
                        d.child(div().invisible().when(selected, |d| d.visible()).group_hover("nb-cell", |s| s.visible()).child(run))
                    }),
            )
            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(4.)).child(content).children(outs))
            .when(selected, |d| d.child(actions))
            .into_any_element()
    }
}

fn tool_small(uid: u64, what: &str, icon: &'static str, tip: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(format!("nb-{what}-{uid}")))
        .size(ui_px(22.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .cursor_pointer()
        .hover(|s| s.bg(Theme::hover_row()))
        .tooltip(move |_, cx| cx.new(|_| crate::workspace::Tip(tip.into())).into())
        .child(crate::icons::ui_icon(icon, 13., Theme::text_muted()))
}

impl Render for NotebookView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A click into a cell's editor selects that cell.
        self.sync_selection(window, cx);
        self.selected = self.selected.min(self.cells.len().saturating_sub(1));
        let root = div().id("notebook").track_focus(&self.focus).key_context("Notebook").size_full().flex().flex_col().bg(Theme::editor_bg());
        if let Some(err) = &self.load_error {
            return root
                .child(
                    div()
                        .p(px(24.))
                        .font_family(ui_font())
                        .text_size(ui_px(13.))
                        .text_color(Theme::text_muted())
                        .child(format!("Cannot show {}: {err}", self.title)),
                )
                .into_any_element();
        }
        let toolbar = self.render_toolbar(cx);
        let banner = self.render_banner(cx);
        let cells: Vec<AnyElement> = (0..self.cells.len()).map(|i| self.render_cell(i, window, cx)).collect();
        root.child(toolbar)
            .children(banner)
            .child(
                div()
                    .id("nb-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .pt(px(10.))
                    .pb(px(160.))
                    .flex()
                    .flex_col()
                    .children(cells),
            )
            .into_any_element()
    }
}
