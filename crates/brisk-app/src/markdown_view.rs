//! Markdown files as in PyCharm: the tab shows the editor, the editor and a preview side by
//! side, or the preview alone (the three buttons in its top-right corner). The preview is
//! drawn by GPUI from `brisk_markdown`'s blocks: headings, paragraphs with bold, italics,
//! inline code, strikethrough and links, nested and task lists, quotes, tables, rules, code
//! blocks highlighted like the editor, and local images.
//!
//! The text is parsed on a background thread after typing pauses; the preview keeps the old
//! blocks until the new ones land. In the split view the preview follows the editor's
//! scroll position by source line.

use crate::editor::Editor;
use crate::theme::{mono_font, ui_font, ui_px, Theme};
use brisk_markdown::{Align, Block, BlockKind, Document, Piece, Rich, Style};
use brisk_syntax::Highlight;
use gpui::prelude::*;
use gpui::{
    div, img, list, px, AnyElement, Context, ElementId, FocusHandle, FontStyle, FontWeight, HighlightStyle, InteractiveText, ListAlignment, ListOffset,
    ListState, SharedString, StrikethroughStyle, StyledText, Subscription, UnderlineStyle, WeakEntity, Window,
};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Editor,
    Split,
    Preview,
}

impl Mode {
    pub fn key(self) -> &'static str {
        match self {
            Mode::Editor => "editor",
            Mode::Split => "split",
            Mode::Preview => "preview",
        }
    }

    pub fn from_key(k: &str) -> Option<Mode> {
        Some(match k {
            "editor" => Mode::Editor,
            "split" => Mode::Split,
            "preview" => Mode::Preview,
            _ => return None,
        })
    }
}

pub enum MdEvent {
    /// The mode buttons were used: remember the choice.
    ModeChanged(Mode),
    /// A relative link to a project file: open it (at the anchor, for a Markdown file).
    OpenFile(PathBuf, Option<String>),
    /// A message for the status bar.
    Status(String),
}

impl gpui::EventEmitter<MdEvent> for MarkdownView {}

/// Highlight spans of each code block, in document order.
type CodeSpans = Vec<Vec<(Range<usize>, Highlight)>>;

/// The local image files of a document that exist, by the image's `src` (trimmed).
type Images = std::collections::HashMap<String, PathBuf>;
/// What a click on a link does.
pub type OnLink = std::rc::Rc<dyn Fn(&str, &mut gpui::App)>;

/// Markdown parsed for drawing outside the preview (notebook cells): the blocks, the
/// highlights of their code blocks and their local images.
pub struct Prepared {
    doc: Document,
    code: CodeSpans,
    images: Images,
    code_ix: Vec<usize>,
}

impl Prepared {
    pub fn new(text: &str, dir: &Path) -> Prepared {
        let doc = brisk_markdown::parse(text);
        let code = highlight_code(&doc);
        let images = image_files(&doc, dir);
        let code_ix = code_starts(&doc);
        Prepared { doc, code, images, code_ix }
    }

    /// The blocks in a column, in the preview's look (no padding around them).
    pub fn render(&self, on_link: OnLink) -> AnyElement {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(10.))
            .font_family(ui_font())
            .text_size(ui_px(14.))
            .line_height(gpui::relative(1.5))
            .text_color(Theme::text())
            .children(self.doc.blocks.iter().enumerate().map(|(ix, b)| {
                let mut r = Render { images: &self.images, code: &self.code, code_ix: self.code_ix[ix], on_link: on_link.clone(), block: ix, seq: 0 };
                r.block(b, 0)
            }))
            .into_any_element()
    }
}

/// The file a relative or local link or image `path` (already percent-decoded) names, from
/// the document's folder `dir`. None for a network path, a device, or a URL of another
/// scheme: the preview never reaches out to another machine on its own (a `\\host\share`
/// image would hand the host the user's NTLM hash, and stall until it times out).
fn local_file(dir: &Path, path: &str) -> Option<PathBuf> {
    if !crate::links::local_path(path) {
        return None;
    }
    let p = Path::new(path);
    Some(if p.is_absolute() { p.to_path_buf() } else { dir.join(p) })
}

/// Where each local image of `doc` is, for those that exist. Runs with the parse, off the
/// UI thread.
fn image_files(doc: &Document, dir: &Path) -> Images {
    let mut out = Images::new();
    for im in doc.images() {
        let src = im.src.trim();
        if src.is_empty() || out.contains_key(src) {
            continue;
        }
        let path = percent_decode(src.split(['?', '#']).next().unwrap_or(src));
        if let Some(p) = local_file(dir, &path).filter(|p| p.is_file()) {
            out.insert(src.to_string(), p);
        }
    }
    out
}

/// Typing pauses this long before the preview is rebuilt; longer for long files.
const DEBOUNCE: Duration = Duration::from_millis(120);
const DEBOUNCE_LONG: Duration = Duration::from_millis(400);
const LONG_TEXT: usize = 200_000;

pub struct MarkdownView {
    editor: WeakEntity<Editor>,
    pub mode: Mode,
    /// The file's folder: relative links and images start here.
    dir: PathBuf,
    doc: Arc<Document>,
    code: Arc<CodeSpans>,
    /// The local image files of `doc` that exist, by their `src`: looked up with the parse,
    /// on its thread, so drawing never touches the disk.
    images: Arc<Images>,
    /// Buffer version of `doc` (`u64::MAX`: none yet).
    parsed: u64,
    /// A parse is scheduled or running for this version.
    pending: Option<u64>,
    list: ListState,
    bar: crate::scrollbar::BarState,
    /// The editor's top line the preview was last moved to.
    synced: Option<usize>,
    /// An anchor to show once the blocks are there.
    pending_anchor: Option<String>,
    focus: FocusHandle,
    /// How long the last parse took on its thread, in ms (smokes).
    pub parse_ms: f32,
    /// Times the preview was rebuilt (smokes).
    pub parses: usize,
    _sub: Subscription,
}

impl MarkdownView {
    pub fn new(editor: &gpui::Entity<Editor>, mode: Mode, cx: &mut Context<Self>) -> Self {
        let dir = editor.read(cx).path.as_deref().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_default();
        let sub = cx.observe(editor, |this: &mut Self, ed, cx| this.editor_changed(&ed, cx));
        let mut v = MarkdownView {
            editor: editor.downgrade(),
            mode,
            dir,
            doc: Arc::new(Document::default()),
            code: Arc::new(Vec::new()),
            images: Arc::new(Images::new()),
            parsed: u64::MAX,
            pending: None,
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            bar: Default::default(),
            synced: None,
            pending_anchor: None,
            focus: cx.focus_handle(),
            parse_ms: 0.,
            parses: 0,
            _sub: sub,
        };
        if mode != Mode::Editor {
            v.schedule(editor, false, cx);
        }
        v
    }

    pub fn editor(&self) -> Option<gpui::Entity<Editor>> {
        self.editor.upgrade()
    }

    #[cfg(feature = "smoke")]
    pub fn doc(&self) -> &Document {
        &self.doc
    }

    /// The buffer version the preview shows.
    #[cfg(feature = "smoke")]
    pub fn parsed_version(&self) -> u64 {
        self.parsed
    }

    /// Blocks laid out in the preview's list, and whether the first one was painted (smokes).
    #[cfg(feature = "smoke")]
    pub fn painted(&self) -> (usize, bool) {
        (self.list.item_count(), self.list.bounds_for_item(0).is_some())
    }

    pub fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.synced = None;
        if let Some(ed) = self.editor.upgrade() {
            if mode != Mode::Editor && self.parsed != ed.read(cx).buffer.version() {
                self.schedule(&ed, false, cx);
            }
            // The preview alone takes the keys (none edit the hidden text); the editor gets
            // them back when it shows.
            let f = if mode == Mode::Preview { self.focus.clone() } else { gpui::Focusable::focus_handle(ed.read(cx), cx) };
            window.focus(&f);
        }
        cx.emit(MdEvent::ModeChanged(mode));
        cx.notify();
    }

    fn editor_changed(&mut self, ed: &gpui::Entity<Editor>, cx: &mut Context<Self>) {
        if self.mode == Mode::Editor {
            return;
        }
        let version = ed.read(cx).buffer.version();
        if version != self.parsed && self.pending != Some(version) {
            self.schedule(ed, true, cx);
        }
        if self.mode == Mode::Split && Some(top_line(ed.read(cx))) != self.synced {
            cx.notify();
        }
    }

    /// Parse the editor's text on a background thread (after a pause in typing when
    /// `debounce`), then show it.
    fn schedule(&mut self, ed: &gpui::Entity<Editor>, debounce: bool, cx: &mut Context<Self>) {
        let version = ed.read(cx).buffer.version();
        self.pending = Some(version);
        let long = ed.read(cx).buffer.len_chars() > LONG_TEXT;
        let weak = ed.downgrade();
        let dir = self.dir.clone();
        cx.spawn(async move |this, cx| {
            if debounce {
                cx.background_executor().timer(if long { DEBOUNCE_LONG } else { DEBOUNCE }).await;
            }
            // Typed again meanwhile: the newer version's own task does the work.
            let Ok(Some(text)) = this.update(cx, |v, cx| {
                let ed = weak.upgrade()?;
                (v.pending == Some(version) && ed.read(cx).buffer.version() == version).then(|| ed.read(cx).text_string())
            }) else {
                return;
            };
            let (doc, code, images, ms) = cx
                .background_executor()
                .spawn(async move {
                    let t = std::time::Instant::now();
                    let doc = brisk_markdown::parse(&text);
                    let code = highlight_code(&doc);
                    let images = image_files(&doc, &dir);
                    (doc, code, images, t.elapsed().as_secs_f32() * 1000.)
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                if v.pending == Some(version) {
                    v.pending = None;
                }
                v.apply(doc, code, images, version, ms);
                cx.notify();
            });
        })
        .detach();
    }

    fn apply(&mut self, doc: Document, code: CodeSpans, images: Images, version: u64, ms: f32) {
        let top = self.list.logical_scroll_top();
        let old = self.list.item_count();
        self.list.splice(0..old, doc.blocks.len());
        if top.item_ix < doc.blocks.len() {
            self.list.scroll_to(top);
        }
        self.doc = Arc::new(doc);
        self.code = Arc::new(code);
        self.images = Arc::new(images);
        self.parsed = version;
        self.parse_ms = ms;
        self.parses += 1;
        if let Some(a) = self.pending_anchor.take() {
            if !self.scroll_to_anchor(&a) {
                self.pending_anchor = Some(a);
            }
        }
    }

    /// Show the heading of `#anchor`; false when there is none (yet).
    pub fn scroll_to_anchor(&mut self, anchor: &str) -> bool {
        match self.doc.anchor(anchor) {
            Some(ix) => {
                self.list.scroll_to(ListOffset { item_ix: ix, offset_in_item: px(0.) });
                true
            }
            None => {
                if self.parsed == u64::MAX {
                    self.pending_anchor = Some(anchor.to_string());
                }
                false
            }
        }
    }

    /// The top-level block at the top of the preview (smokes).
    #[cfg(feature = "smoke")]
    pub fn top_block(&self) -> usize {
        self.list.logical_scroll_top().item_ix
    }

    /// Split view: move the preview to the block at the editor's top line.
    fn follow_editor(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.editor.upgrade() else { return };
        let line = top_line(ed.read(cx));
        if self.synced == Some(line) || self.doc.blocks.is_empty() {
            return;
        }
        self.synced = Some(line);
        if let Some(ix) = self.doc.block_at_line(line) {
            // Within a long block (a big table or code block): roughly as far in as the
            // editor is, by lines.
            let next = self.doc.blocks.get(ix + 1).map_or(line + 1, |b| b.line);
            let start = self.doc.blocks[ix].line;
            let frac = if next > start { (line.saturating_sub(start)) as f32 / (next - start) as f32 } else { 0. };
            let h = self.list.bounds_for_item(ix).map_or(0., |b| f32::from(b.size.height));
            self.list.scroll_to(ListOffset { item_ix: ix, offset_in_item: px(h * frac.clamp(0., 1.)) });
        }
    }

    fn open_link(&mut self, url: &str, cx: &mut Context<Self>) {
        let url = url.trim();
        if let Some(anchor) = url.strip_prefix('#') {
            if !self.scroll_to_anchor(anchor) {
                cx.emit(MdEvent::Status(format!("No heading #{anchor} in this file")));
            }
            cx.notify();
            return;
        }
        if let Some(url) = crate::links::external_url(url) {
            cx.emit(MdEvent::Status(format!("Opening {url}")));
            if !crate::smoke::active() {
                let _ = crate::links::open_url(cx, &url);
            }
            return;
        }
        let (path, anchor) = match url.split_once('#') {
            Some((p, a)) => (p, Some(a.to_string())),
            None => (url, None),
        };
        // Any other link is a file of the project, opened in Brisk; a network path or
        // another scheme is not followed (see `links::local_path`).
        let path = percent_decode(path);
        let Some(full) = local_file(&self.dir, &path) else {
            cx.emit(MdEvent::Status(crate::links::refused(&path)));
            return;
        };
        if full.is_file() {
            cx.emit(MdEvent::OpenFile(full, anchor));
        } else if full.is_dir() {
            cx.emit(MdEvent::Status(format!("{path} is a folder")));
        } else {
            cx.emit(MdEvent::Status(format!("Cannot find {path}")));
        }
    }

    fn mode_button(&self, mode: Mode, icon: &'static str, tip: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.mode == mode;
        div()
            .id(SharedString::from(format!("md-mode-{}", mode.key())))
            .size(ui_px(22.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .when(on, |d| d.bg(Theme::selection_row()))
            .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
            .tooltip(move |_, cx| cx.new(|_| crate::workspace::Tip(tip.into())).into())
            .child(crate::icons::ui_icon(icon, 14., if on { Theme::text() } else { Theme::text_muted() }))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| this.set_mode(mode, window, cx)))
    }

    fn render_preview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let doc = self.doc.clone();
        let code = self.code.clone();
        let images = self.images.clone();
        let weak = cx.entity().downgrade();
        let on_link: OnLink = std::rc::Rc::new(move |url, cx| {
            let _ = weak.update(cx, |v, cx| v.open_link(url, cx));
        });
        // Each code block's index in document order, for its highlights.
        let code_ix = Arc::new(code_starts(&doc));
        let body = if doc.blocks.is_empty() {
            let msg = if self.parsed == u64::MAX { "" } else { "Nothing to preview" };
            div().size_full().p(px(24.)).text_color(Theme::text_muted()).child(msg).into_any_element()
        } else {
            list(self.list.clone(), move |ix, _, _| {
                let Some(b) = doc.blocks.get(ix) else { return div().into_any_element() };
                let _s = crate::stall::span("markdown.block");
                let mut r = Render { images: &images, code: &code, code_ix: code_ix[ix], on_link: on_link.clone(), block: ix, seq: 0 };
                div().w_full().px(px(28.)).pb(px(12.)).when(ix == 0, |d| d.pt(px(18.))).child(r.block(b, 0)).into_any_element()
            })
            .size_full()
            .into_any_element()
        };
        div()
            .id("md-preview")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .bg(Theme::editor_bg())
            .font_family(ui_font())
            .text_size(ui_px(14.))
            .line_height(gpui::relative(1.5))
            .text_color(Theme::text())
            .child(body)
            .child(crate::scrollbar::scrollbar(crate::scrollbar::Source::list_state(&self.list), self.bar.clone()))
            .into_any_element()
    }
}

/// The first line shown at the top of the editor.
fn top_line(e: &Editor) -> usize {
    let row = (e.scroll_top() / crate::editor::line_height()).max(0.) as usize;
    e.line_of_row(row)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A fence's language as Brisk's highlighting knows it.
fn fence_lang(lang: &str) -> Option<FenceLang> {
    let l = lang.to_ascii_lowercase();
    let ext = match l.as_str() {
        "python" | "py" | "python3" | "pycon" | "ipython" => "py",
        "json" | "jsonc" | "json5" => "json",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "markdown" | "md" => "md",
        "html" | "xml" | "jinja" | "django" | "htm" | "svg" => "html",
        "css" | "scss" => "css",
        "js" | "javascript" | "jsx" | "mjs" => "js",
        "ts" | "typescript" => "ts",
        "tsx" => "tsx",
        "sh" | "bash" | "shell" | "zsh" | "console" | "shell-session" => "sh",
        "sql" => return Some(FenceLang::Sql),
        "http" | "rest" => return Some(FenceLang::Http),
        _ => return None,
    };
    brisk_syntax::Lang::from_path(Path::new(&format!("x.{ext}"))).map(FenceLang::Tree)
}

enum FenceLang {
    Tree(brisk_syntax::Lang),
    Sql,
    Http,
}

thread_local! {
    // A parser and its highlight query per language, kept on each background thread: building
    // a query takes a moment, and the preview is rebuilt after every pause in typing.
    static TREES: std::cell::RefCell<std::collections::HashMap<brisk_syntax::Lang, brisk_syntax::SyntaxTree>> = Default::default();
}

/// The highlights of every code block, in document order (empty for unknown languages).
fn highlight_code(doc: &Document) -> CodeSpans {
    let mut out = Vec::new();
    let mut stack: Vec<&Block> = doc.blocks.iter().rev().collect();
    while let Some(b) = stack.pop() {
        match &b.kind {
            BlockKind::Code { lang, text } => {
                let spans = match fence_lang(lang) {
                    _ if text.len() > 256 * 1024 => Vec::new(),
                    Some(FenceLang::Tree(l)) => TREES.with_borrow_mut(|t| {
                        let tree = t.entry(l).or_insert_with(|| brisk_syntax::SyntaxTree::new(l));
                        tree.parse(text);
                        tree.highlights(text, 0..text.len())
                    }),
                    Some(FenceLang::Sql) => brisk_syntax::highlight_sql(text, 0..text.len()),
                    Some(FenceLang::Http) => brisk_http::highlight::highlight(text, 0..text.len()),
                    None => Vec::new(),
                };
                out.push(spans.into_iter().map(|s| (s.range, s.kind)).collect());
            }
            BlockKind::Quote(bs) => stack.extend(bs.iter().rev()),
            BlockKind::List { items, .. } => stack.extend(items.iter().rev().flat_map(|i| i.blocks.iter().rev())),
            _ => {}
        }
    }
    out
}

/// For each top-level block, the index of its first code block in document order.
fn code_starts(doc: &Document) -> Vec<usize> {
    let mut n = 0;
    doc.blocks
        .iter()
        .map(|b| {
            let at = n;
            let mut stack = vec![b];
            while let Some(b) = stack.pop() {
                match &b.kind {
                    BlockKind::Code { .. } => n += 1,
                    BlockKind::Quote(bs) => stack.extend(bs.iter()),
                    BlockKind::List { items, .. } => stack.extend(items.iter().flat_map(|i| i.blocks.iter())),
                    _ => {}
                }
            }
            at
        })
        .collect()
}

/// Styled ranges made non-overlapping (GPUI wants sorted, disjoint runs): every boundary
/// splits, and the styles over a piece are merged.
/// Disjoint styled runs, and the links with their targets.
type Flat = (Vec<(Range<usize>, HighlightStyle)>, Vec<(Range<usize>, String)>);

fn flatten(spans: &[(Range<usize>, Style)]) -> Flat {
    let mut cuts: Vec<usize> = spans.iter().flat_map(|(r, _)| [r.start, r.end]).collect();
    cuts.sort_unstable();
    cuts.dedup();
    let mut out = Vec::new();
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let mut st = HighlightStyle::default();
        let mut any = false;
        for (r, s) in spans {
            if r.start <= a && b <= r.end {
                any = true;
                st = st.highlight(style_of(s));
            }
        }
        if any {
            out.push((a..b, st));
        }
    }
    let links = spans
        .iter()
        .filter_map(|(r, s)| match s {
            Style::Link(u) => Some((r.clone(), u.clone())),
            _ => None,
        })
        .collect();
    (out, links)
}

fn style_of(s: &Style) -> HighlightStyle {
    match s {
        Style::Bold => HighlightStyle { font_weight: Some(FontWeight::BOLD), ..Default::default() },
        Style::Italic => HighlightStyle { font_style: Some(FontStyle::Italic), ..Default::default() },
        Style::Code => HighlightStyle { color: Some(Theme::syntax(Highlight::String)), background_color: Some(Theme::hover_row()), ..Default::default() },
        Style::Strike => HighlightStyle { strikethrough: Some(StrikethroughStyle { thickness: px(1.), color: None }), ..Default::default() },
        Style::Link(_) => HighlightStyle {
            color: Some(Theme::accent()),
            underline: Some(UnderlineStyle { thickness: px(1.), color: Some(Theme::accent()), wavy: false }),
            ..Default::default()
        },
    }
}

/// Draws one top-level block and what is inside it.
struct Render<'a> {
    images: &'a Images,
    code: &'a CodeSpans,
    /// The next code block's index in document order.
    code_ix: usize,
    on_link: OnLink,
    block: usize,
    /// Numbers the clickable texts inside the block.
    seq: usize,
}

impl Render<'_> {
    fn id(&mut self) -> ElementId {
        self.seq += 1;
        ElementId::NamedInteger(SharedString::from(format!("md-{}", self.block)), self.seq as u64)
    }

    fn rich(&mut self, r: &Rich) -> AnyElement {
        let (hl, links) = flatten(&r.spans);
        let styled = StyledText::new(SharedString::from(r.text.clone())).with_highlights(hl);
        if links.is_empty() {
            return styled.into_any_element();
        }
        let ranges = links.iter().map(|(r, _)| r.clone()).collect::<Vec<_>>();
        let urls = links.into_iter().map(|(_, u)| u).collect::<Vec<_>>();
        let on_link = self.on_link.clone();
        InteractiveText::new(self.id(), styled).on_click(ranges, move |i, _, cx| on_link(&urls[i], cx)).into_any_element()
    }

    fn image(&mut self, im: &brisk_markdown::Image) -> AnyElement {
        let alt: SharedString = if im.alt.is_empty() { "image".into() } else { im.alt.clone().into() };
        let placeholder = {
            let alt = alt.clone();
            move || {
                div()
                    .px(px(6.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(Theme::divider())
                    .text_size(ui_px(12.))
                    .text_color(Theme::text_muted())
                    .child(format!("▣ {alt}"))
                    .into_any_element()
            }
        };
        // Remote images (badges) show their alt text: GPUI has no HTTP client here. Local
        // ones were found with the parse (`image_files`).
        let el = match self.images.get(im.src.trim()) {
            Some(p) => img(p.clone()).max_w_full().with_fallback(placeholder).into_any_element(),
            None => placeholder(),
        };
        match &im.link {
            Some(url) => {
                let (on_link, url) = (self.on_link.clone(), url.clone());
                div().id(self.id()).cursor_pointer().child(el).on_click(move |_, _, cx| on_link(&url, cx)).into_any_element()
            }
            None => el,
        }
    }

    fn pieces(&mut self, pieces: &[Piece]) -> AnyElement {
        // Images only (a row of badges): side by side.
        if pieces.iter().all(|p| matches!(p, Piece::Image(_))) {
            return div()
                .flex()
                .flex_wrap()
                .gap(px(4.))
                .items_center()
                .children(pieces.iter().map(|p| match p {
                    Piece::Image(i) => self.image(i),
                    Piece::Text(_) => div().into_any_element(),
                }))
                .into_any_element();
        }
        if let [Piece::Text(r)] = pieces {
            return div().w_full().child(self.rich(r)).into_any_element();
        }
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .children(pieces.iter().map(|p| match p {
                Piece::Text(r) => div().w_full().child(self.rich(r)).into_any_element(),
                Piece::Image(i) => self.image(i),
            }))
            .into_any_element()
    }

    fn block(&mut self, b: &Block, depth: usize) -> AnyElement {
        match &b.kind {
            BlockKind::Heading { level, text, .. } => {
                let size = match level {
                    1 => 26.,
                    2 => 21.,
                    3 => 17.5,
                    4 => 15.5,
                    5 => 14.,
                    _ => 13.,
                };
                div()
                    .w_full()
                    .pt(px(if *level <= 2 { 10. } else { 6. }))
                    .pb(px(if *level <= 2 { 6. } else { 0. }))
                    .when(*level <= 2, |d| d.border_b_1().border_color(Theme::divider()))
                    .text_size(ui_px(size))
                    .line_height(gpui::relative(1.25))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(*level >= 6, |d| d.text_color(Theme::text_muted()))
                    .child(self.rich(text))
                    .into_any_element()
            }
            BlockKind::Paragraph(p) => self.pieces(p),
            BlockKind::Rule => div().w_full().my(px(6.)).h(px(2.)).bg(Theme::divider()).into_any_element(),
            BlockKind::Code { text, .. } => {
                let spans = self.code.get(self.code_ix).cloned().unwrap_or_default();
                self.code_ix += 1;
                let hl = spans.into_iter().map(|(r, k)| (r, HighlightStyle { color: Some(Theme::syntax(k)), ..Default::default() })).collect::<Vec<_>>();
                let id = self.id();
                div()
                    .id(id)
                    .w_full()
                    .overflow_x_scroll()
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(6.))
                    .bg(Theme::panel_alt())
                    .font_family(mono_font())
                    .text_size(ui_px(13.))
                    .line_height(gpui::relative(1.4))
                    .whitespace_nowrap()
                    .child(StyledText::new(SharedString::from(text.clone())).with_highlights(hl))
                    .into_any_element()
            }
            BlockKind::Quote(blocks) => div()
                .w_full()
                .pl(px(12.))
                .border_l_4()
                .border_color(Theme::divider())
                .text_color(Theme::text_muted())
                .flex()
                .flex_col()
                .gap(px(8.))
                .children(blocks.iter().map(|b| self.block(b, depth + 1)).collect::<Vec<_>>())
                .into_any_element(),
            BlockKind::List { start, items } => {
                let bullet = ["•", "◦", "▪"][depth.min(2)];
                let mut rows = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    let marker = match (item.task, start) {
                        (Some(done), _) => div()
                            .mt(px(4.))
                            .size(ui_px(13.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(3.))
                            .border_1()
                            .border_color(if done { Theme::accent() } else { Theme::text_dim() })
                            .when(done, |d| d.bg(Theme::accent()).child(crate::icons::ui_icon("check", 10., gpui::white())))
                            .into_any_element(),
                        (None, Some(n)) => div().child(format!("{}.", n + i as u64)).into_any_element(),
                        (None, None) => div().child(bullet).into_any_element(),
                    };
                    let body: Vec<AnyElement> = item.blocks.iter().map(|b| self.block(b, depth + 1)).collect();
                    rows.push(
                        div()
                            .w_full()
                            .flex()
                            .gap(px(6.))
                            .child(div().flex_none().min_w(px(18.)).flex().justify_end().text_color(Theme::text_muted()).child(marker))
                            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(4.)).children(body)),
                    );
                }
                div().w_full().flex().flex_col().gap(px(2.)).children(rows).into_any_element()
            }
            BlockKind::Table { aligns, head, rows } => {
                let cols = head.len().max(rows.iter().map(Vec::len).max().unwrap_or(0));
                let cell = |r: &mut Self, c: Option<&Rich>, col: usize, header: bool| {
                    let a = aligns.get(col).copied().unwrap_or(Align::None);
                    div()
                        .flex_1()
                        .min_w_0()
                        .px(px(8.))
                        .py(px(3.))
                        .flex()
                        .when(a == Align::Center, |d| d.justify_center())
                        .when(a == Align::Right, |d| d.justify_end())
                        .when(col > 0, |d| d.border_l_1().border_color(Theme::divider()))
                        .when(header, |d| d.font_weight(FontWeight::SEMIBOLD))
                        .child(match c {
                            Some(c) => r.rich(c),
                            None => div().into_any_element(),
                        })
                };
                let mut table = div().w_full().flex().flex_col().border_1().border_color(Theme::divider()).rounded(px(4.));
                let mut hrow = div().w_full().flex().bg(Theme::panel_alt());
                for c in 0..cols {
                    hrow = hrow.child(cell(self, head.get(c), c, true));
                }
                table = table.child(hrow);
                for row in rows {
                    let mut r = div().w_full().flex().border_t_1().border_color(Theme::divider());
                    for c in 0..cols {
                        r = r.child(cell(self, row.get(c), c, false));
                    }
                    table = table.child(r);
                }
                table.into_any_element()
            }
        }
    }
}

impl gpui::Focusable for MarkdownView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl gpui::Render for MarkdownView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(ed) = self.editor.upgrade() else { return div().into_any_element() };
        if self.mode == Mode::Split {
            self.follow_editor(cx);
        }
        let buttons = div()
            .absolute()
            .top(px(6.))
            .right(px(18.))
            .flex()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(6.))
            .bg(Theme::panel())
            .border_1()
            .border_color(Theme::divider())
            .child(self.mode_button(Mode::Editor, "align-justify", "Editor Only", cx))
            .child(self.mode_button(Mode::Split, "columns-2", "Editor and Preview", cx))
            .child(self.mode_button(Mode::Preview, "eye", "Preview Only", cx));
        let content = match self.mode {
            Mode::Editor => ed.into_any_element(),
            Mode::Preview => self.render_preview(cx),
            Mode::Split => div()
                .size_full()
                .flex()
                .child(div().flex_1().min_w_0().h_full().child(ed))
                .child(div().w(px(1.)).h_full().bg(Theme::divider()))
                .child(div().flex_1().min_w_0().h_full().child(self.render_preview(cx)))
                .into_any_element(),
        };
        div().relative().size_full().child(content).child(buttons).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flatten_splits_overlaps() {
        let spans = vec![(0..10, Style::Link("u".into())), (2..5, Style::Bold)];
        let (hl, links) = flatten(&spans);
        assert_eq!(hl.iter().map(|(r, _)| r.clone()).collect::<Vec<_>>(), [0..2, 2..5, 5..10]);
        assert_eq!(hl[1].1.font_weight, Some(FontWeight::BOLD));
        assert!(hl[1].1.underline.is_some());
        assert_eq!(links, [(0..10, "u".to_string())]);
    }

    #[test]
    fn decode_and_fences() {
        assert_eq!(percent_decode("my%20file.md"), "my file.md");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
        assert!(matches!(fence_lang("Python"), Some(FenceLang::Tree(brisk_syntax::Lang::Python))));
        assert!(matches!(fence_lang("http"), Some(FenceLang::Http)));
        assert!(fence_lang("brainfuck").is_none());
    }

    #[test]
    fn code_block_order() {
        let d = brisk_markdown::parse("```py\na\n```\n\n- x\n  ```js\n  b\n  ```\n\n> ```sql\n> select c\n> ```\n\ntext\n");
        assert_eq!(code_starts(&d), [0, 1, 2, 3]);
        let spans = highlight_code(&d);
        assert_eq!(spans.len(), 3);
        assert!(!spans[2].is_empty(), "sql is highlighted");
    }

    /// Images are looked up with the parse: local files that exist; never a network share
    /// (looking at one hands the host the user's NTLM hash) or a URL.
    #[test]
    fn only_local_images_are_looked_up() {
        let dir = std::env::temp_dir().join(format!("brisk-md-img-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        std::fs::write(dir.join("docs/logo.png"), b"png").unwrap();
        let md = "![a](docs/logo.png) ![b](docs/missing.png) ![c](\\\\\\\\host\\\\share\\\\c.png) ![d](//host/share/d.png) ![e](https://x/e.png)\n\n\
                  <p>\n<img src=\"&#92;&#92;host&#92;share&#92;f.png\">\n<img src=\"file://host/share/g.png\">\n</p>\n";
        let doc = brisk_markdown::parse(md);
        assert_eq!(doc.images().len(), 7, "{:?}", doc.images());
        let found = image_files(&doc, &dir);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found.get("docs/logo.png"), Some(&dir.join("docs/logo.png")));
        assert_eq!(local_file(&dir, r"\\host\share\a.md"), None);
        assert_eq!(local_file(&dir, "README.md"), Some(dir.join("README.md")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
