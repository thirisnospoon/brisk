//! Result grid: query output in the Services window and "Edit Data" tabs.
//! Only visible rows are built (uniform_list), so a 500-row page costs the same as 20.
//!
//! - Pages: ◀ ▶ in the header, the page size (a setting) next to them.
//! - Sort by a header click and a WHERE field, on a table's tab and on a console's results
//!   (which are then queried as `SELECT * FROM (statement)`).
//! - A table with a primary key can be edited, as PyCharm's data editor: Enter or a double click
//!   edits a cell, Alt+Insert adds a row, Ctrl+Y deletes rows, Ctrl+Alt+N sets NULL. The
//!   changes stay in the grid until Ctrl+Enter (or Submit) shows their SQL and runs it in one
//!   transaction; Ctrl+Alt+Z reverts them.
//! - Shift+arrows or Shift+click select a range; Ctrl+C copies it as tab-separated values.
//!   Export writes all rows of the result as CSV, JSON or SQL INSERTs.

use crate::editor::Editor;
use crate::theme::{mono_font, ui_font, Theme};
use crate::ui_kit;
use brisk_db::{Driver, QueryOutput, RowChange, TableView};
use gpui::prelude::*;
use gpui::{
    div, px, uniform_list, App, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Keystroke, ScrollHandle, ScrollStrategy,
    Task, UniformListScrollHandle, Window,
};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const ROW_H: f32 = 22.;
const NUM_W: f32 = 52.;
const CHAR_W: f32 = 7.0;
/// The page sizes the header's chip steps through.
const PAGE_SIZES: [u32; 5] = [100, 500, 1000, 5000, 20000];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Csv,
    Json,
    Inserts,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Csv => "csv",
            ExportFormat::Json => "json",
            ExportFormat::Inserts => "sql",
        }
    }
}

pub enum GridEvent {
    Reload,
    Cancel,
    /// The sort or filter changed: run [`GridView::table_query`].
    Query,
    /// Show the page starting after this many rows.
    Page(usize),
    /// Run these statements in one transaction (the reviewed changes).
    Submit(Vec<brisk_db::Statement>),
    /// Write all rows of the result to this file.
    Export(ExportFormat, PathBuf),
}

pub enum GridState {
    Empty,
    Running { sql: String, since: Instant },
    Done { out: Arc<QueryOutput>, message: String },
    Failed(String),
}

/// Changes made in the grid and not submitted yet.
#[derive(Default)]
struct Edits {
    /// (row, column) of a loaded row → its new value (`None`: NULL).
    cells: HashMap<(usize, usize), Option<String>>,
    deleted: BTreeSet<usize>,
    /// New rows; a cell left alone (`None`) gets the column's default.
    added: Vec<Vec<Option<Option<String>>>>,
}

impl Edits {
    fn is_empty(&self) -> bool {
        self.cells.is_empty() && self.deleted.is_empty() && self.added.is_empty()
    }
}

/// How a cell is drawn.
enum Cell {
    Value(Option<String>, bool),
    Default,
}

pub struct GridView {
    pub title: String,
    /// Data source id and query, for reload (Ctrl+F5) and the tab title.
    pub source: Option<(String, String)>,
    pub state: GridState,
    /// Sort and WHERE filter: a table's data tab, or a console's results (with `base`).
    pub table: Option<TableView>,
    pub driver: Option<Driver>,
    /// The table's primary key columns; editing needs them.
    pub pk: Vec<String>,
    /// Where Export suggests saving (the project).
    pub export_dir: Option<PathBuf>,
    /// The next result is a console's: offer sort and filter around its statement.
    pub fresh_console: bool,
    filter: Option<Entity<Editor>>,
    debounce: Option<Task<()>>,
    /// The console file and the line and column (0-based) where the statement starts, to put
    /// the caret on an error.
    pub origin: Option<(PathBuf, usize, usize)>,
    edits: Edits,
    /// The cell being edited and its field.
    editing: Option<(usize, usize, Entity<Editor>)>,
    /// The SQL of the changes, shown before they run.
    preview: Option<Vec<brisk_db::Statement>>,
    export_open: bool,
    /// A message over the result's summary (a failed submit, "Read-only", an export).
    note: Option<(String, bool)>,
    focus: FocusHandle,
    sel: (usize, usize),
    /// The other corner of a range selection.
    anchor: Option<(usize, usize)>,
    widths: Vec<f32>,
    scroll: UniformListScrollHandle,
    hscroll: ScrollHandle,
}

impl EventEmitter<GridEvent> for GridView {}

fn one_line(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (n, c) in s.chars().enumerate() {
        if n >= max_chars {
            out.push('…');
            break;
        }
        out.push(match c {
            '\n' => '⏎',
            '\r' | '\t' => ' ',
            c => c,
        });
    }
    out
}

fn field(text: &str, cx: &mut Context<GridView>) -> Entity<Editor> {
    cx.new(|cx| {
        let mut e = Editor::scratch(text, cx);
        e.buffer.auto_pairs = false;
        e.is_field = true;
        e
    })
}

impl GridView {
    pub fn new(title: impl Into<String>, cx: &mut Context<Self>) -> Self {
        Self {
            title: title.into(),
            source: None,
            state: GridState::Empty,
            table: None,
            driver: None,
            pk: Vec::new(),
            export_dir: None,
            fresh_console: false,
            filter: None,
            debounce: None,
            origin: None,
            edits: Edits::default(),
            editing: None,
            preview: None,
            export_open: false,
            note: None,
            focus: cx.focus_handle(),
            sel: (0, 0),
            anchor: None,
            widths: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            hscroll: ScrollHandle::new(),
        }
    }

    /// Sort and filter this grid with `view` (a table, or a console statement as its `base`).
    pub fn set_table(&mut self, view: TableView, driver: Driver, cx: &mut Context<Self>) {
        match &self.filter {
            Some(f) => {
                let text = view.filter.clone();
                f.update(cx, |e, cx| {
                    e.buffer.set_text(&text);
                    cx.notify();
                });
            }
            None => {
                let f = field(&view.filter, cx);
                cx.observe(&f, |this: &mut Self, f, cx| this.filter_changed(f, cx)).detach();
                self.filter = Some(f);
            }
        }
        self.table = Some(view);
        self.driver = Some(driver);
    }

    /// The WHERE field (for the smoke test and focus).
    #[cfg(feature = "smoke")]
    pub fn filter_field(&self) -> Option<Entity<Editor>> {
        self.filter.clone()
    }

    fn filter_text(&self, cx: &App) -> Option<String> {
        Some(self.filter.as_ref()?.read(cx).text_string().replace(['\r', '\n'], " ").trim().to_string())
    }

    /// The filter as typed: run it once typing pauses (or at once on Enter).
    fn filter_changed(&mut self, _: Entity<Editor>, cx: &mut Context<Self>) {
        let Some(text) = self.filter_text(cx) else { return };
        if self.table.as_ref().is_none_or(|t| t.filter == text) {
            return;
        }
        self.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(900)).await;
            let _ = this.update(cx, |this, cx| this.apply_filter(text, cx));
        }));
    }

    fn apply_filter(&mut self, text: String, cx: &mut Context<Self>) {
        self.debounce = None;
        if let Some(t) = &mut self.table {
            if t.filter != text {
                t.filter = text;
                cx.emit(GridEvent::Query);
            }
        }
    }

    /// The query with the sort and filter.
    pub fn table_query(&self) -> Option<String> {
        Some(self.table.as_ref()?.query(self.driver?))
    }

    /// A header click: ascending, descending, unsorted.
    pub fn sort_by(&mut self, col: usize, cx: &mut Context<Self>) {
        let Some(name) = self.output().and_then(|o| o.columns.get(col).cloned()) else { return };
        if let Some(t) = &mut self.table {
            t.cycle_sort(&name);
            cx.emit(GridEvent::Query);
        }
    }

    /// The first row's offset and whether there is a next page.
    fn paging(&self) -> Option<(usize, bool)> {
        let o = self.output()?;
        (o.offset > 0 || o.truncated).then_some((o.offset, o.truncated))
    }

    /// The next page (▶), if there is one.
    #[cfg(feature = "smoke")]
    pub fn next_page(&self, cx: &mut Context<Self>) -> bool {
        match (self.paging(), self.output()) {
            (Some((offset, true)), Some(o)) => {
                cx.emit(GridEvent::Page(offset + o.rows.len()));
                true
            }
            _ => false,
        }
    }

    /// Step the page size (a setting for all grids) and load the page again.
    fn cycle_page_size(&mut self, cx: &mut Context<Self>) {
        let now = brisk_settings::db_page_size() as u32;
        let next = PAGE_SIZES.iter().copied().find(|n| *n > now).unwrap_or(PAGE_SIZES[0]);
        if let Err(e) = brisk_settings::set_db_page_size(next) {
            self.note = Some((format!("Cannot save the page size: {e}"), true));
        }
        if let Some(o) = self.output() {
            cx.emit(GridEvent::Page(o.offset));
        }
        cx.notify();
    }

    pub fn is_running(&self) -> bool {
        matches!(self.state, GridState::Running { .. })
    }

    pub fn set_running(&mut self, sql: &str, cx: &mut Context<Self>) {
        self.state = GridState::Running { sql: sql.trim().to_string(), since: Instant::now() };
        self.note = None;
        cx.notify();
        // Tick the elapsed time while waiting.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            let running = this.update(cx, |g, cx| {
                cx.notify();
                g.is_running()
            });
            if !matches!(running, Ok(true)) {
                break;
            }
        })
        .detach();
    }

    /// Show a statement's output; for row-less statements show the message only. Unsubmitted
    /// changes of the old rows are dropped.
    pub fn set_output(&mut self, out: QueryOutput, message: String, cx: &mut Context<Self>) {
        let ncol = out.columns.len();
        self.widths = (0..ncol)
            .map(|c| {
                let mut w = out.columns[c].chars().count();
                for r in out.rows.iter().take(200) {
                    let n = r[c].as_ref().map_or(6, |v| v.chars().count().min(60));
                    w = w.max(n);
                }
                (w as f32 * CHAR_W + 18.).clamp(56., 420.)
            })
            .collect();
        self.sel = (0, 0);
        self.anchor = None;
        self.edits = Edits::default();
        self.editing = None;
        self.preview = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.hscroll.set_offset(gpui::point(px(0.), px(0.)));
        self.state = GridState::Done { out: Arc::new(out), message };
        cx.notify();
    }

    pub fn set_error(&mut self, e: String, cx: &mut Context<Self>) {
        self.state = GridState::Failed(e);
        cx.notify();
    }

    /// A submit failed: the changes stay for another try.
    pub fn submit_failed(&mut self, e: String, cx: &mut Context<Self>) {
        self.note = Some((e, true));
        self.preview = None;
        cx.notify();
    }

    pub fn set_note(&mut self, note: String, error: bool, cx: &mut Context<Self>) {
        self.note = Some((note, error));
        cx.notify();
    }

    pub fn output(&self) -> Option<&Arc<QueryOutput>> {
        match &self.state {
            GridState::Done { out, .. } if out.has_rows() => Some(out),
            _ => None,
        }
    }

    /// The SQL shown before a submit, and the header's note (for the smoke test).
    #[cfg(feature = "smoke")]
    pub fn preview_sql(&self) -> Option<Vec<String>> {
        Some(self.preview.as_ref()?.iter().map(|s| s.shown.clone()).collect())
    }

    #[cfg(feature = "smoke")]
    pub fn note_text(&self) -> Option<&str> {
        self.note.as_ref().map(|n| n.0.as_str())
    }

    pub fn has_changes(&self) -> bool {
        !self.edits.is_empty()
    }

    // --- Cells, selection, clipboard -------------------------------------------------------

    /// Loaded rows plus added ones.
    fn row_count(&self) -> usize {
        self.output().map_or(0, |o| o.rows.len()) + self.edits.added.len()
    }

    fn cell(&self, out: &QueryOutput, r: usize, c: usize) -> Cell {
        let n = out.rows.len();
        if r >= n {
            return match self.edits.added.get(r - n).and_then(|row| row.get(c)).cloned().flatten() {
                Some(v) => Cell::Value(v, true),
                None => Cell::Default,
            };
        }
        match self.edits.cells.get(&(r, c)) {
            Some(v) => Cell::Value(v.clone(), true),
            None => Cell::Value(out.rows[r].get(c).cloned().flatten(), false),
        }
    }

    fn range(&self) -> ((usize, usize), (usize, usize)) {
        let (a, b) = (self.anchor.unwrap_or(self.sel), self.sel);
        ((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1)))
    }

    /// Ctrl+C: the selected value, or the selected range as tab-separated values.
    pub fn copy(&self, cx: &mut App) -> bool {
        let Some(out) = self.output().cloned() else { return false };
        let ((r0, c0), (r1, c1)) = self.range();
        let value = |r: usize, c: usize| match self.cell(&out, r, c) {
            Cell::Value(v, _) => v,
            Cell::Default => None,
        };
        let text = if (r0, c0) == (r1, c1) {
            value(r0, c0).unwrap_or_else(|| "NULL".into())
        } else {
            let part = QueryOutput {
                columns: out.columns[c0..=c1].to_vec(),
                rows: (r0..=r1.min(self.row_count().saturating_sub(1))).map(|r| (c0..=c1).map(|c| value(r, c)).collect()).collect(),
                ..Default::default()
            };
            brisk_db::to_tsv(&part)
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        true
    }

    /// All loaded rows as TSV with a header row, for pasting into a spreadsheet.
    fn copy_all(&mut self, cx: &mut Context<Self>) {
        let Some(out) = self.output().cloned() else { return };
        let text = format!("{}\n{}", out.columns.join("\t"), brisk_db::to_tsv(&out));
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.note = Some((format!("Copied {} rows as TSV", out.rows.len()), false));
        self.export_open = false;
        cx.notify();
    }

    /// Grid keys the keymap leaves alone. Returns false for keys the grid doesn't use.
    pub fn key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(out) = self.output() else { return false };
        let (nr, nc) = (self.row_count(), out.columns.len());
        if nr == 0 || nc == 0 {
            return false;
        }
        let m = k.modifiers;
        let (mut r, mut c) = self.sel;
        let page = 15;
        match k.key.as_str() {
            "enter" | "f2" if !m.control && !m.alt => {
                self.start_edit(r, c, window, cx);
                return true;
            }
            "escape" if self.preview.is_some() || self.export_open => {
                self.preview = None;
                self.export_open = false;
                cx.notify();
                return true;
            }
            "a" if m.control => {
                self.anchor = Some((0, 0));
                self.sel = (nr - 1, nc - 1);
                cx.notify();
                return true;
            }
            "up" => r = r.saturating_sub(1),
            "down" => r = (r + 1).min(nr - 1),
            "left" => c = c.saturating_sub(1),
            "right" | "tab" => c = (c + 1).min(nc - 1),
            "pageup" => r = r.saturating_sub(page),
            "pagedown" => r = (r + page).min(nr - 1),
            "home" if m.control => (r, c) = (0, 0),
            "end" if m.control => (r, c) = (nr - 1, nc - 1),
            "home" => c = 0,
            "end" => c = nc - 1,
            _ => return false,
        }
        if m.shift {
            self.anchor.get_or_insert(self.sel);
        } else {
            self.anchor = None;
        }
        self.select(r, c, cx);
        true
    }

    /// Select one cell (dropping a range).
    #[cfg(feature = "smoke")]
    pub fn select_cell(&mut self, r: usize, c: usize, cx: &mut Context<Self>) {
        self.anchor = None;
        self.select(r, c, cx);
    }

    fn select(&mut self, r: usize, c: usize, cx: &mut Context<Self>) {
        self.sel = (r, c);
        self.scroll.scroll_to_item(r, ScrollStrategy::Top);
        // Horizontal: bring the column into view.
        let x0: f32 = NUM_W + self.widths[..c.min(self.widths.len())].iter().sum::<f32>();
        let x1 = x0 + self.widths.get(c).copied().unwrap_or(0.);
        let view_w = f32::from(self.hscroll.bounds().size.width);
        let off = -f32::from(self.hscroll.offset().x);
        if view_w > 0. {
            let new = if x0 < off + NUM_W {
                (x0 - NUM_W).max(0.)
            } else if x1 > off + view_w {
                x1 - view_w
            } else {
                off
            };
            if new != off {
                self.hscroll.set_offset(gpui::point(px(-new), px(0.)));
            }
        }
        cx.notify();
    }

    // --- Editing ----------------------------------------------------------------------

    /// Can rows be changed here? Only a table's own data (not a console's results), and only
    /// with a primary key to find the rows by.
    pub fn editable(&self) -> Result<(), String> {
        match &self.table {
            Some(t) if t.base.is_none() && self.driver.is_some() => {
                if self.pk.is_empty() {
                    Err(format!("Read-only: {} has no primary key", t.table))
                } else {
                    Ok(())
                }
            }
            _ => Err("Read-only: query results. Open the table (F4 in the Database tree) to edit its data".into()),
        }
    }

    fn check_editable(&mut self, cx: &mut Context<Self>) -> bool {
        match self.editable() {
            Ok(()) => true,
            Err(e) => {
                self.note = Some((e, false));
                cx.notify();
                false
            }
        }
    }

    pub fn start_edit(&mut self, r: usize, c: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(out) = self.output().cloned() else { return };
        if !self.check_editable(cx) || self.edits.deleted.contains(&r) || r >= self.row_count() {
            return;
        }
        let text = match self.cell(&out, r, c) {
            Cell::Value(v, _) => v.unwrap_or_default(),
            Cell::Default => String::new(),
        };
        let f = field(&text, cx);
        f.update(cx, |e, cx| {
            let end = e.buffer.rope().len_chars();
            e.buffer.set_caret(end, false);
            cx.notify();
        });
        window.focus(&f.read(cx).focus_handle(cx));
        self.sel = (r, c);
        self.anchor = None;
        self.editing = Some((r, c, f));
        cx.notify();
    }

    /// The edited cell's field, for the smoke test.
    #[cfg(feature = "smoke")]
    pub fn edit_field(&self) -> Option<Entity<Editor>> {
        self.editing.as_ref().map(|e| e.2.clone())
    }

    /// Enter in the cell's field: keep the value as a change.
    pub fn commit_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((r, c, f)) = self.editing.take() else { return };
        let value = f.read(cx).text_string().to_string();
        self.set_cell(r, c, Some(value), cx);
        window.focus(&self.focus);
    }

    fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        window.focus(&self.focus);
        cx.notify();
    }

    fn set_cell(&mut self, r: usize, c: usize, value: Option<String>, cx: &mut Context<Self>) {
        let Some(out) = self.output().cloned() else { return };
        let n = out.rows.len();
        if r >= n {
            if let Some(cell) = self.edits.added.get_mut(r - n).and_then(|row| row.get_mut(c)) {
                *cell = Some(value);
            }
        } else if out.rows[r].get(c) == Some(&value) {
            self.edits.cells.remove(&(r, c));
        } else {
            self.edits.cells.insert((r, c), value);
        }
        self.preview = None;
        cx.notify();
    }

    /// The grid's database actions: Add Row, Delete Rows, Set NULL, Submit, Revert, Export.
    pub fn action(&mut self, a: brisk_keymap::Action, window: &mut Window, cx: &mut Context<Self>) {
        use brisk_keymap::Action as A;
        if a == A::GridExport {
            self.export_open = !self.export_open;
            cx.notify();
            return;
        }
        let Some(out) = self.output().cloned() else { return };
        if !self.check_editable(cx) {
            return;
        }
        let n = out.rows.len();
        match a {
            A::GridAddRow => {
                self.edits.added.push(vec![None; out.columns.len()]);
                let r = n + self.edits.added.len() - 1;
                self.preview = None;
                self.select(r, 0, cx);
                self.start_edit(r, 0, window, cx);
            }
            A::GridDeleteRows => {
                let ((r0, _), (r1, _)) = self.range();
                // Added rows go away; loaded ones are marked (again: unmarked).
                for r in (r0..=r1).rev() {
                    if r >= n {
                        if r - n < self.edits.added.len() {
                            self.edits.added.remove(r - n);
                        }
                    } else if !self.edits.deleted.remove(&r) {
                        self.edits.deleted.insert(r);
                        self.edits.cells.retain(|(x, _), _| *x != r);
                    }
                }
                self.anchor = None;
                self.sel.0 = self.sel.0.min(self.row_count().saturating_sub(1));
                self.preview = None;
                cx.notify();
            }
            A::GridSetNull => {
                let ((r0, c0), (r1, c1)) = self.range();
                for r in r0..=r1 {
                    for c in c0..=c1 {
                        if !self.edits.deleted.contains(&r) {
                            self.set_cell(r, c, None, cx);
                        }
                    }
                }
            }
            A::GridRevert => {
                self.edits = Edits::default();
                self.editing = None;
                self.preview = None;
                self.note = Some(("Changes reverted".into(), false));
                cx.notify();
            }
            A::GridSubmit => {
                if self.editing.is_some() {
                    self.commit_edit(window, cx);
                }
                let stmts = self.change_sql();
                if stmts.is_empty() {
                    self.note = Some(("No changes to submit".into(), false));
                } else if self.preview.as_ref() == Some(&stmts) {
                    self.preview = None;
                    cx.emit(GridEvent::Submit(stmts));
                } else {
                    // First Ctrl+Enter: show what will run; the second one runs it.
                    self.preview = Some(stmts);
                }
                cx.notify();
            }
            _ => {}
        }
    }

    /// The changes as SQL, in the order they run: updates, deletes, inserts.
    pub fn change_sql(&self) -> Vec<brisk_db::Statement> {
        let (Some(out), Some(t), Some(driver)) = (self.output(), &self.table, self.driver) else { return Vec::new() };
        let table = brisk_db::table_name(driver, &t.schema, &t.table);
        let col = |name: &str| out.columns.iter().position(|c| c == name);
        let key = |r: usize| -> Vec<(String, Option<String>)> { self.pk.iter().map(|k| (k.clone(), col(k).and_then(|c| out.rows[r][c].clone()))).collect() };
        let mut changes = Vec::new();
        let mut rows: Vec<usize> = self.edits.cells.keys().map(|(r, _)| *r).collect();
        rows.sort();
        rows.dedup();
        for r in rows {
            let mut set: Vec<(usize, Option<String>)> = self.edits.cells.iter().filter(|((x, _), _)| *x == r).map(|((_, c), v)| (*c, v.clone())).collect();
            set.sort_by_key(|x| x.0);
            let set = set.into_iter().map(|(c, v)| (out.columns[c].clone(), v)).collect();
            changes.push(RowChange::Update { key: key(r), set });
        }
        for r in &self.edits.deleted {
            changes.push(RowChange::Delete { key: key(*r) });
        }
        for row in &self.edits.added {
            changes.push(RowChange::Insert(row.iter().enumerate().filter_map(|(c, v)| Some((out.columns[c].clone(), v.clone()?))).collect()));
        }
        changes.iter().map(|ch| brisk_db::change_sql(driver, &table, ch)).collect()
    }

    // --- Export -----------------------------------------------------------------------

    fn export(&mut self, format: ExportFormat, cx: &mut Context<Self>) {
        self.export_open = false;
        let dir = self.export_dir.clone().unwrap_or_else(std::env::temp_dir);
        let name = format!("{}.{}", self.table.as_ref().filter(|t| t.base.is_none()).map_or("result", |t| t.table.as_str()), format.extension());
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(to))) = rx.await else { return };
            let _ = this.update(cx, |_, cx| cx.emit(GridEvent::Export(format, to)));
        })
        .detach();
        cx.notify();
    }

    // --- Drawing ----------------------------------------------------------------------

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (text, color) = match (&self.note, &self.state) {
            (_, GridState::Running { sql, since }) => (format!("Running {:.1} s… {}", since.elapsed().as_secs_f32(), one_line(sql, 80)), Theme::text_muted()),
            (Some((n, err)), _) => (one_line(n, 400), if *err { Theme::error() } else { Theme::text_muted() }),
            (None, GridState::Empty) => ("Run a statement with Ctrl+Enter in a query console".to_string(), Theme::text_muted()),
            (None, GridState::Done { message, .. }) => (message.clone(), Theme::text_muted()),
            (None, GridState::Failed(e)) => (one_line(e, 400), Theme::error()),
        };
        let running = self.is_running();
        let reload = self.source.is_some() && !running;
        let paging = if running { None } else { self.paging() };
        let has_rows = self.output().is_some() && !running;
        let shown = self.output().map_or(0, |o| o.rows.len());
        let changes = self.has_changes();
        let btn = |id: &'static str, glyph: &'static str| {
            div().id(id).px(px(6.)).rounded(px(4.)).cursor_pointer().hover(|s| s.bg(Theme::hover_row())).child(crate::icons::glyph(
                glyph,
                14.,
                Theme::text_muted(),
            ))
        };
        let size = brisk_settings::db_page_size();
        div()
            .h(px(28.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .border_b_1()
            .border_color(Theme::divider())
            .text_size(px(12.))
            .when(reload, |d| d.child(btn("grid-reload", "⟳").on_click(cx.listener(|_, _, _, cx| cx.emit(GridEvent::Reload)))))
            .when(running, |d| d.child(btn("grid-cancel", "■").text_color(Theme::error()).on_click(cx.listener(|_, _, _, cx| cx.emit(GridEvent::Cancel)))))
            .when(changes, |d| {
                d.child(small_button("grid-submit", "Submit").on_click(cx.listener(|this, _, w, cx| this.action(brisk_keymap::Action::GridSubmit, w, cx))))
                    .child(small_button("grid-revert", "Revert").on_click(cx.listener(|this, _, w, cx| this.action(brisk_keymap::Action::GridRevert, w, cx))))
            })
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_color(color).child(text))
            .when_some(paging, |d, (offset, more)| {
                let page = |id: &'static str, glyph: &'static str, on: bool, to: usize| {
                    btn(id, glyph)
                        .when(!on, |d| d.opacity(0.35).cursor_default())
                        .when(on, |d| d.on_click(cx.listener(move |_, _, _, cx| cx.emit(GridEvent::Page(to)))))
                };
                d.child(page("grid-prev", "◀", offset > 0, offset.saturating_sub(size)))
                    .child(div().flex_shrink_0().text_color(Theme::text_muted()).child(format!("{}–{}", offset + 1, offset + shown)))
                    .child(page("grid-next", "▶", more, offset + shown))
            })
            .when(has_rows, |d| {
                d.child(
                    div()
                        .id("grid-page-size")
                        .flex_shrink_0()
                        .px(px(6.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .text_color(Theme::text_muted())
                        .hover(|s| s.bg(Theme::hover_row()))
                        .tooltip(|_, cx| cx.new(|_| crate::workspace::Tip("Page size: click for the next size".into())).into())
                        .child(format!("{size} ▾"))
                        .on_click(cx.listener(|this, _, _, cx| this.cycle_page_size(cx))),
                )
                .child(btn("grid-export", "⤓").on_click(cx.listener(|this, _, w, cx| this.action(brisk_keymap::Action::GridExport, w, cx))))
            })
    }

    /// Export choices, under the header when ⤓ is open.
    fn render_export(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.export_open {
            return None;
        }
        let choice = |id: &'static str, label: &'static str| small_button(id, label);
        Some(
            div()
                .h(px(32.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(8.))
                .border_b_1()
                .border_color(Theme::divider())
                .font_family(ui_font())
                .text_size(px(12.))
                .child(div().text_color(Theme::text_muted()).child("Export all rows:"))
                .child(choice("exp-csv", "CSV").on_click(cx.listener(|this, _, _, cx| this.export(ExportFormat::Csv, cx))))
                .child(choice("exp-json", "JSON").on_click(cx.listener(|this, _, _, cx| this.export(ExportFormat::Json, cx))))
                .child(choice("exp-sql", "SQL INSERTs").on_click(cx.listener(|this, _, _, cx| this.export(ExportFormat::Inserts, cx))))
                .child(div().w(px(8.)))
                .child(choice("exp-tsv", "Copy page as TSV").on_click(cx.listener(|this, _, _, cx| this.copy_all(cx)))),
        )
    }

    /// The WHERE field.
    fn render_filter(&self, window: &Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let f = self.filter.as_ref()?;
        let focused = f.read(cx).focus_handle(cx).is_focused(window);
        let hint = if self.table.as_ref().is_some_and(|t| t.base.is_some()) { "filter the results: total > 10" } else { "price > 10 and name like 'a%'" };
        Some(
            div()
                .h(px(32.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(8.))
                .border_b_1()
                .border_color(Theme::divider())
                .font_family(ui_font())
                .child(div().text_size(px(12.)).text_color(Theme::text_muted()).child("WHERE"))
                // Enter applies the filter at once.
                .capture_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "enter" && !e.keystroke.modifiers.modified() {
                        if let Some(t) = this.filter_text(cx) {
                            this.apply_filter(t, cx);
                        }
                        cx.stop_propagation();
                    }
                }))
                .child(ui_kit::editor_field(f, hint, focused, false, ui_kit::COMPACT_H, cx).flex_1().min_w_0().max_w(px(520.))),
        )
    }

    /// The SQL a Submit will run, with Submit and Cancel.
    fn render_preview(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let stmts = self.preview.as_ref()?;
        let text: String = stmts.iter().map(|s| format!("{};\n", s.shown)).collect();
        Some(
            div()
                .flex_shrink_0()
                .max_h(px(180.))
                .flex()
                .flex_col()
                .border_t_1()
                .border_color(Theme::divider())
                .bg(Theme::panel_alt())
                .child(
                    div()
                        .h(px(30.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(8.))
                        .font_family(ui_font())
                        .text_size(px(12.))
                        .child(div().flex_1().text_color(Theme::text_muted()).child(format!("{} statement(s) will run in one transaction", stmts.len())))
                        .child(
                            small_button("prev-submit", "Submit (Ctrl+Enter)")
                                .on_click(cx.listener(|this, _, w, cx| this.action(brisk_keymap::Action::GridSubmit, w, cx))),
                        )
                        .child(small_button("prev-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| {
                            this.preview = None;
                            cx.notify();
                        }))),
                )
                .child(div().id("grid-preview-sql").flex_1().min_h_0().overflow_y_scroll().px(px(10.)).pb(px(6.)).whitespace_normal().child(text)),
        )
    }

    fn render_table(&self, out: Arc<QueryOutput>, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let total_w: f32 = NUM_W + self.widths.iter().sum::<f32>();
        let widths = self.widths.clone();
        let sortable = self.table.is_some();
        let sort = self.table.as_ref().and_then(|t| t.sort.clone());
        let offset = out.offset;
        let pk = self.pk.clone();
        let header = div()
            .h(px(ROW_H + 2.))
            .flex()
            .flex_shrink_0()
            .bg(Theme::panel_alt())
            .border_b_1()
            .border_color(Theme::divider())
            .child(div().w(px(NUM_W)).flex_shrink_0())
            .children(out.columns.iter().zip(&widths).enumerate().map(|(c, (name, w))| {
                let arrow = match &sort {
                    Some((s, true)) if s == name => Some("▲"),
                    Some((s, false)) if s == name => Some("▼"),
                    _ => None,
                };
                let key = pk.contains(name);
                div()
                    .id(("grid-col", c))
                    .w(px(*w))
                    .flex_shrink_0()
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .border_r_1()
                    .border_color(Theme::divider())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .gap(px(4.))
                    .when(key, |d| d.child(div().text_color(gpui::rgb(0xe0a85a)).child("⚷")))
                    .child(one_line(name, ((w - 12. - if arrow.is_some() { 14. } else { 0. } - if key { 14. } else { 0. }) / CHAR_W) as usize))
                    .when_some(arrow, |d, a| d.child(div().text_size(px(9.)).text_color(Theme::accent()).child(a)))
                    .when(sortable, |d| {
                        d.cursor_pointer().hover(|s| s.bg(Theme::hover_row())).on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus);
                            this.sort_by(c, cx);
                        }))
                    })
            }));
        let n = self.row_count();
        let _ = window;
        let list = uniform_list(
            "grid-rows",
            n,
            cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                let focused = this.focus.is_focused(window);
                let Some(out) = this.output().cloned() else { return Vec::new() };
                let loaded = out.rows.len();
                let widths = this.widths.clone();
                let ((r0, c0), (r1, c1)) = this.range();
                let editing = this.editing.as_ref().map(|(r, c, f)| (*r, *c, f.clone()));
                range
                    .map(|r| {
                        let deleted = this.edits.deleted.contains(&r);
                        let added = r >= loaded;
                        div()
                            .id(("grid-row", r))
                            .h(px(ROW_H))
                            .flex()
                            .when(r % 2 == 1, |d| d.bg(Theme::panel_alt()))
                            .when(deleted, |d| d.bg(Theme::diff_deleted_bg()).line_through())
                            .when(added, |d| d.bg(Theme::diff_added_bg()))
                            .child(
                                div()
                                    .w(px(NUM_W))
                                    .flex_shrink_0()
                                    .px(px(6.))
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .text_color(Theme::text_dim())
                                    .child(if added { "+".to_string() } else { (offset + r + 1).to_string() }),
                            )
                            .children(widths.iter().enumerate().map(|(c, w)| {
                                let w = *w;
                                let selected = (r0..=r1).contains(&r) && (c0..=c1).contains(&c);
                                let max = ((w - 12.) / CHAR_W).max(1.) as usize;
                                let cell = div()
                                    .id(("cell", r * 4096 + c))
                                    .w(px(w))
                                    .flex_shrink_0()
                                    .px(px(6.))
                                    .flex()
                                    .items_center()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .border_r_1()
                                    .border_color(Theme::indent_guide())
                                    .when(selected, |d| d.bg(if focused { Theme::selection() } else { Theme::hover_row() }))
                                    .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                                        if this.editing.is_some() {
                                            this.commit_edit(window, cx);
                                        }
                                        window.focus(&this.focus);
                                        if e.modifiers().shift {
                                            this.anchor.get_or_insert(this.sel);
                                        } else {
                                            this.anchor = None;
                                        }
                                        this.select(r, c, cx);
                                        if e.click_count() >= 2 {
                                            this.start_edit(r, c, window, cx);
                                        }
                                    }));
                                if let Some((_, _, f)) = editing.as_ref().filter(|(er, ec, _)| (*er, *ec) == (r, c)) {
                                    return cell
                                        .px(px(0.))
                                        .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| match e.keystroke.key.as_str() {
                                            "enter" if !e.keystroke.modifiers.modified() => {
                                                this.commit_edit(window, cx);
                                                cx.stop_propagation();
                                            }
                                            "tab" if !e.keystroke.modifiers.modified() => {
                                                let (r, c) = this.sel;
                                                this.commit_edit(window, cx);
                                                let nc = this.widths.len();
                                                if c + 1 < nc {
                                                    this.select(r, c + 1, cx);
                                                    this.start_edit(r, c + 1, window, cx);
                                                }
                                                cx.stop_propagation();
                                            }
                                            "escape" => {
                                                this.cancel_edit(window, cx);
                                                cx.stop_propagation();
                                            }
                                            _ => {}
                                        }))
                                        .child(ui_kit::editor_field(f, "", true, false, ROW_H, cx).w_full());
                                }
                                match this.cell(&out, r, c) {
                                    Cell::Value(Some(s), edited) => cell.when(edited, |d| d.bg(Theme::diff_modified_bg())).child(one_line(&s, max)),
                                    Cell::Value(None, edited) => {
                                        cell.when(edited, |d| d.bg(Theme::diff_modified_bg())).text_color(Theme::text_dim()).italic().child("<null>")
                                    }
                                    Cell::Default => cell.text_color(Theme::text_dim()).italic().child("<default>"),
                                }
                            }))
                    })
                    .collect()
            }),
        )
        .track_scroll(self.scroll.clone())
        .flex_1();
        div()
            .id("grid-hscroll")
            .flex_1()
            .min_h_0()
            .overflow_x_scroll()
            .track_scroll(&self.hscroll)
            .child(div().w(px(total_w)).h_full().flex().flex_col().child(header).child(list))
    }
}

impl Focusable for GridView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for GridView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let table = self.output().cloned();
        let filter = self.render_filter(window, cx);
        let export = self.render_export(cx);
        let preview = self.render_preview(cx);
        let statement = match &self.state {
            GridState::Done { out, .. } if !out.has_rows() => Some(out.statement.clone()),
            _ => None,
        };
        div()
            .id("grid")
            .key_context("DataGrid")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(Theme::editor_bg())
            .font_family(mono_font())
            .text_size(px(12.5))
            .text_color(Theme::text())
            .child(self.render_header(cx))
            .when_some(export, |d, e| d.child(e))
            .when_some(filter, |d, f| d.child(f))
            .when_some(table, |d, out| d.child(self.render_table(out, window, cx)))
            .when_some(statement, |d, s| d.child(div().p(px(10.)).text_color(Theme::text_muted()).child(one_line(&s, 300))))
            .when_some(preview, |d, p| d.child(p))
    }
}

/// A compact button for the grid's bars.
fn small_button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    ui_kit::button(id, label, true, false).h(px(22.)).px(px(8.)).text_size(px(12.))
}
