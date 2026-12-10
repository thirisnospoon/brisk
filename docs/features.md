# Features

This page lists what works today. Litebrisk IDE follows PyCharm's layout, keymap and behaviour, so action names and shortcuts below are PyCharm's unless noted.

## Interface

### Layout

- The window layout follows PyCharm's New UI: a toolbar with the project, the Git branch (read from `.git/HEAD`) and the run configuration; tool window stripes on the left and right; a status bar with `Ln:Col`, line separator (LF/CRLF), encoding, indent, language and interpreter.
- On Windows the toolbar is also the title bar: its empty space drags the window (double click maximizes) and it ends with the minimize, maximize and close buttons.
- Popups, menus and toasts fade in and rise the last few pixels (120 to 200 ms); modal dialogs also dim the window behind them. A tool window slides the last 14 px in from its edge while the editor takes its new size at once. Nothing waits for an animation: keys go to the new window from the first frame. Settings → Appearance → Animations turns them off.
- Status bar messages fade out after about 6 s. A click on the message area opens Recent Messages, the last messages with how long ago they came. The language is not repeated when it is just "Python".
- The project root in Project shows its folder next to the name, shortened (`~\…\work`); the full path is in the tooltip.
- Tool windows resize by dragging their edge. In Islands the gap between a tool window and the editor is the splitter, in Classic it is a line. The width of the left and right tool windows and the height of each bottom one are saved per project.
- All tool window headers have the same height, with the title on the left and 24 px buttons on the right.
- The active editor tab is underlined. The close button on inactive tabs shows on hover.
- Popups close on a click outside them, and that click does not reach the element underneath. The data source dialog is modal: an outside click does not close it, `Esc` does.
- Keyboard focus looks the same everywhere: a 2 px accent ring that follows the element's corner radius (inputs, buttons, toggles, checkboxes). In Settings, `Tab` / `Shift+Tab` move focus, `Space` presses the focused element, `Enter` is OK (or Cancel when Cancel has focus).
- Shortcuts also work with the Russian keyboard layout.
- View → Appearance → Enter Distraction Free Mode / Enter Zen Mode (also in Find Action as Toggle Distraction Free Mode / Toggle Zen Mode). Distraction Free hides the tool windows, their stripes and the editor tabs, and draws the code centered at the right margin's width without line numbers and gutter icons. Zen also hides the toolbar and the status bar and makes the window full screen. The same menu item (now Exit …) brings back the layout from before. The mode is not kept after a restart. Tool windows opened by shortcut while a mode is on still show; breakpoints and other gutter marks are not drawn and the gutter takes no clicks.
- File → Manage IDE Settings → Export Settings… writes a zip with the parts you tick: Settings (`settings.json`), Keymap, File templates, Replace sets, Spelling dictionary. Only parts that exist are offered. Recent projects, window layout, per-project files (`.litebrisk-ide`, data sources) and passwords are never exported.
- Import Settings… asks for the zip, lists the parts it holds and applies the ones you tick. A file it replaces is kept next to it with `.bak` added. Settings and the keymap apply at once; the dictionary after a restart, which the dialog offers. Both the installed and the portable layout (`data` folder) use their own settings folder. Zips from elsewhere: entries that are not one of these parts, or that point outside the folder, are ignored; files over 16 MB are refused.

### UI style: Islands and Classic

- Settings → Appearance → UI style switches between Classic and Islands. The change applies immediately and is saved in `settings.json`.
- Islands: tool windows and the editor are rounded islands (radius 8, gap 6 px) on a slightly darker frame. Tabs are pills. Each group of a split editor has its own island. The file path is shown as breadcrumbs in the editor island header. Active stripe buttons are pills. Popups, menus and dialogs have radius 10 and a soft shadow.
- `LITEBRISK_IDE_DESIGN=islands` or `LITEBRISK_IDE_DESIGN=classic` overrides the setting. It can be combined with a palette, e.g. `islands,graphite`.

### Scaling

- Settings → Appearance → UI font size (11 to 16, default 13). Row heights, tabs, headers, the status bar, inputs and icons scale with it.
- View → Zoom IDE: `Ctrl+Alt+=` / `Ctrl+Alt+-` / `Ctrl+Alt+0` (also `Ctrl+Alt+Shift+=` / `-` / `0`), in 10 % steps. The zoom is saved.
- The editor font has its own size and is not affected by either.

### Icons

- Icons are SVG files embedded in the executable (`crates/litebrisk-ide/assets/icons`, about 13 KB). General-purpose icons come from [Lucide](https://lucide.dev) (ISC license). Tool window, Run / Debug toolbar, file type and folder icons are Litebrisk IDE's own, drawn in a matching line style. `LICENSE-lucide.txt` in the same folder lists which is which.
- Sizes: 16 px in toolbars and tool window stripes, 12 to 14 px in the gutter. Breakpoint circles and gutter icons snap to the physical pixel grid, so their edges stay sharp at any Windows scale.
- File type icons (16 px): Python, stubs, Jupyter, JSON, TOML, YAML, ini / cfg / `.env`, Markdown, text, requirements, Rust, JS / TS, HTML, CSS / SCSS, SQL, shell / bat / PowerShell, XML, CSV, lock files, `.gitignore` / `.dockerignore`, Dockerfile, images, archives. Folders: plain, sources (`src`), tests (`tests`), excluded (`.venv`, `node_modules`, `__pycache__`, `build`, `dist` and similar). The same icons are used in Project, tabs, Commit, Log, Find, Recent Files, Search Everywhere and breadcrumbs.
- Tool window and Run / Debug toolbar icons use the same line style (24×24 grid, stroke 1.6) and scale with the UI.
- Differences from PyCharm: icons and graphics are Litebrisk IDE's own, not JetBrains'. Layout, shortcuts and behaviour are the same.

### Projects

- Clicking the project name in the toolbar opens a menu with New Project…, Open… (pick a folder, then This Window or New Window) and recent projects (they open in a new window).
- Open… and New Project… show a folder browser: places on the left (Home, Desktop, Documents, Downloads, the drives, recent projects), the folder's subfolders on the right (projects marked), an editable path above them. Arrows move, `→` or a double click steps into a folder, `←` / `Backspace` goes up, `Ctrl+H` shows hidden folders, `Enter` opens the selected folder (or the one shown). New Project adds a Name field and creates that folder in the selected one.
- Started without an argument, Litebrisk IDE opens the last project.

### Updates

- Once a day Litebrisk IDE asks GitHub for the latest release, in the background (one small request; a window left open for days checks too). A newer one shows a balloon with What's New and Update, once per version; the dialog has the version, the release date, the download size and the release notes.
- While a newer version is out, the title bar shows its number next to Search Everywhere; a click opens the dialog. During an update it shows the download progress, then Restart. Litebrisk IDE remembers the last answer, so the sign is there from the start, without asking GitHub again.
- Update downloads the zip and swaps the new files into the portable install while Litebrisk IDE runs, then offers Restart Now. Only a release signed with Litebrisk IDE's own update key is installed this way: the signed manifest must match the version (newer than the running one), the zip and every file in it. A release that cannot be verified gets Download instead, which opens the release page. One window at a time installs; another one is told so. The running files are renamed aside and removed at the next start; your `data` folder and other files next to `litebrisk-ide.exe` stay. If a file cannot be replaced, the ones already replaced are put back.
- Skip This Version hides the balloon until a later release. Settings › Updates turns the daily check off.
- Help › Check for Updates asks at once; Help › What's New in Litebrisk IDE shows the notes of the version you run.
- A build from source (no `portable` file next to the exe) gets Download, which opens the release page.
- No account and no data is sent: one request to `api.github.com`, through the `curl` that ships with Windows.

## Editor

### Display

- Syntax highlighting by tree-sitter, computed only for the visible range: Python, JSON, TOML, YAML, Markdown, HTML, CSS, JavaScript, TypeScript / TSX, shell. SQL uses its own lexer.
- Line numbers, indent guides, multiple carets, IME input.
- The default dark colour scheme is Litebrisk IDE's own, kept close to what PyCharm users are used to so that code reads the same at a glance: keywords orange, strings green, numbers cyan, comments grey, function declarations blue, decorators olive, `self` purple. Calls, attributes and class names use the plain text colour.
- Indent guides follow blocks: continuation lines inside brackets get no guides of their own, guides do not break on empty lines, and the guide of the block with the caret is brighter.
- The selection is drawn as one shape with rounded (3 px) outer corners. Search matches, occurrences of the name under the caret and matching brackets are small rounded boxes inset 1 px from the line edges. All edges are aligned to screen pixels.
- The caret is 2 px wide, pixel-aligned, and blinks with a fade.
- A tab character is drawn up to the next tab stop (every 4 columns), so tab-indented code lines up.
- Show Whitespaces (View → Active Editor; default in Settings → Editor → Appearance → Show whitespaces): a dot in the middle of each space and an arrow across each tab, pixel-aligned. It applies to the active editor.
- Sticky lines (Settings → Editor → General → Show sticky lines): up to three enclosing `class` / `def` headers stay pinned above the text and get pushed up when their block ends. Clicking a header jumps to it.
- Soft wraps: View → Active Editor → Soft-Wrap. On by default for `*.md; *.txt; *.rst; *.adoc` (Settings → Editor → General → Soft Wraps). `End` / `Home` go to the edge of the visual row first, then of the logical line. Arrow keys move by visual rows.
- Right margin at column 120, or at `max_line_length` from `.editorconfig`.
- Usages above definitions (Code Vision): a grey "3 usages" / "1 usage" / "no usages" line above each top-level function and class of a Python file and each method of a top-level class (above its decorators). A click puts the caret on the name and runs Find Usages (ty). Settings → Editor → Appearance → Code Vision turns it off.
  - The count is a word match, not ty: the file's own text as typed, plus the other Python files of the project as saved on disk. It skips comments, strings and the definition itself. Functions and classes count every use of the name; methods count only `.name` (attribute access), so a method called through a variable of another class with the same method name is counted too, and a plain call to a function of the same name is not.
  - Counting runs in the background a quarter second after the text stops changing. The other files are read only where the Find in Files index says the name occurs; without the index, every Python file is read, up to 3,000 (more: no label). Results from other files are kept until a file of the project is saved.
  - No labels in test files (`test_*.py`, `*_test.py`): tests are run, not called.
  - Limits: no labels in files over 20,000 lines, for names starting and ending with `__`, nested functions or classes inside functions, and in diffs. Definitions with the same name in one file share a count. Text inside f-string fields and unsaved changes in other open files are not counted.
  - The label takes a row of its own, so it never moves the caret or the text inside its line; folded blocks hide their labels.

### Scrolling and mouse

- Smooth scrolling as in PyCharm (Settings → Editor → General → Enable smooth scrolling): the mouse wheel, `Page Up` / `Page Down`, `Ctrl+Home` / `Ctrl+End`, Go to Line and Find Next animate over 120 to 150 ms. Shifts of one or two lines are immediate, touchpads scroll 1:1.
- `Page Up` / `Page Down` move the text by a page and keep the caret on the same screen row, as in PyCharm.
- Caret blinking and Smooth caret movement (off by default, as in PyCharm) are separate settings.
- Horizontal scrolling with `Shift+Wheel` or a touchpad.
- Scrollbars widen and lighten on hover and drag. A click on the track next to the thumb scrolls one page in that direction. The vertical scrollbar of the editor is also the error stripe (see Code insight).
- The same scrollbars are used in Project, the test tree, Find in Files (window and popup), the Run and Terminal consoles, and Python Console.
- Middle-button autoscroll, as in Windows and PyCharm: press the middle button and move the mouse more than 6 px, and the text scrolls in that direction on both axes, faster the further the mouse is from the anchor. Release to stop. A middle click without movement is Go to Declaration.
- Mouse selection: drag with autoscroll at the edges, double click selects a word (drag to extend by words), triple click selects a line (drag to extend by lines), `Alt+Drag` selects a column, `Alt+Shift+Click` adds a caret (again on the same spot removes it).
- Right click opens the context menu: Context Actions, Go to Declaration, Find Usages, Rename, Cut / Copy / Paste, Find, Replace, Comment, Run, Copy Path, Show in Explorer.

### Find and Replace in a file

- `Ctrl+F` Find and `Ctrl+R` Replace, with Match Case / Words / Regex (`Alt+C` / `Alt+W` / `Alt+X`).
- `Enter` / `Shift+Enter` / `F3` / `Shift+F3` move between matches. A counter shows the position ("3/18"). Matches are highlighted in the text and on the scrollbar.
- Replace, Replace All (`Ctrl+Alt+Enter`), `$1` groups in regex mode, Preserve case. In Selection turns on by itself for a multi-line selection. Regex errors are shown in the field.
- Regex replacements also take `${name}` groups, `\U` / `\L` (upper / lower case until `\E`), `\u` / `\l` (the next character only) and `\n`, `\t`, as in Notepad++: `(\w+) (\w+)` → `\U$1\E $2` turns `hello world` into `HELLO world`.
- Extended mode (the `\n` toggle, `Alt+N`), as in Notepad++: without regex, `\n`, `\r`, `\t`, `\0`, `\\` and `\xNN` in Find and Replace mean those characters, so lines can be joined or split without writing a regex.
- While the Replace row is open, each match in view shows what it will become, in a small chip after it. The number of matches stands next to Replace All. Replace All on more than 2,000 matches is applied as one edit, so a million matches are replaced in under a second and one Undo takes them back.
- Replace Sets: the Sets menu in the find bar saves the current find / replace pair as a new set (Save Pair as New Set), adds it to an existing one (Add Pair to Set), or runs a set: its pairs run in order, as one undo step. Sets are kept in `replace_sets.json` in the config folder for all projects; Edit Replace Sets… opens the file.

### Editing

- `Ctrl+D` Duplicate Line, `Ctrl+Y` Delete Line, `Ctrl+/` Comment with Line Comment, `Alt+Shift+↑/↓` Move Line, `Ctrl+Shift+J` Join Lines, `Ctrl+Shift+U` Toggle Case, `Alt+J` / `Ctrl+Alt+Shift+J` select next / all occurrences, `Shift+Enter` and `Ctrl+Alt+Enter` start a new line below / above, `Tab` / `Shift+Tab` indent, smart `Home`, `Ctrl+Backspace`.
- `Ctrl+Shift+Enter` Complete Current Statement: in Python it closes the line's open string and brackets, adds the `:` of a block statement (`def area(self` → `def area(self):`, `else` → `else:`) and starts the next line, indented after the `:`. In other files it starts a new line. One undo step.
- Join Lines understands Python: `if x:` + `y = 1` becomes `if x: y = 1`, adjacent string literals merge (`('abc'` + `'def')` → `('abcdef')`), and lines ending in a `\` continuation join too. It works with several carets.
- `Ctrl+/` adds `#` in Python, TOML and YAML, `//` in JSON and JS. In CSS, HTML and Markdown each line is wrapped in `/* */` or `<!-- -->`. `Ctrl+Shift+/` puts a block comment around the selection. On an empty line `Ctrl+/` inserts `# ` and puts the caret after it.
- Auto-closing brackets and quotes, smart `Enter` (indent after `:`), smart `Backspace` through indentation. Typing `"""` and `Enter` opens a docstring (in a function: a stub with `:param x:` lines and `:return:` when the function returns a value), `else:` dedents to its `if`, `Enter` inside a call or a string continues it correctly. A pasted block is re-indented to the paste position.
- Copy or cut without a selection takes the whole line. Pasting a whole line inserts it above the current one.
- Copy and paste work per caret with multiple carets. Column Selection Mode: `Alt+Shift+Insert`, then `Shift+Arrow`.
- `Ctrl, Ctrl+↑/↓` (hold the second `Ctrl`) clones the caret up or down.
- Edit › Lines (also in the editor's context menu and Find Action): Sort Lines ascending, descending, ignoring case, as numbers or by length; Remove Duplicate Lines (keeping the first, in order, or sorted); Remove Empty Lines; Trim Trailing Whitespace; Reverse Lines; Shuffle Lines; and Keep / Delete Lines Matching Find (the find bar's query with its options). They work on the lines of each selection that spans two lines or more, otherwise on the whole file. A large file is processed in the background and the result lands as one undo step; a million lines take a few hundred milliseconds.
- Edit › Insert Sequence…: numbers at every caret (a column selection, Alt+click or Alt+J carets), in a small popup at the top right with Start, Step and Width (zero padding) and Decimal or Hex (`Alt+H`). The carets show the numbers while you type; `↑` / `↓` step the field's value, `Tab` moves between fields, `Enter` keeps them as one undo step and `Esc` takes them back. A negative number keeps its sign before the zeros (`-05`).
- Edit › Convert Selection…, also in `Alt+Enter` on a selection: Base64 encode and decode (standard or URL-safe, padding optional), URL encode and decode (`%XX`, `+` as a space), JSON pretty print (4 spaces, key order kept) and minify, escape and unescape a Python or JSON string, and Copy MD5 / Copy SHA-256 (hex, one line per selection, to the clipboard). Each runs on every selection and is one undo step; the result stays selected. If one selection cannot be converted (bad Base64, invalid JSON with its line and column), a short message says why and nothing changes.
- `Ctrl+W` / `Ctrl+Shift+W` extend / shrink the selection along the syntax tree: word, expression, bracket contents, brackets, call, block, file.
- `Ctrl+Shift+V` Paste from History: the last 30 copied or pasted fragments, with a filter.
- Undo / redo with typing grouped into steps, up to 1000 steps per file.
- Brace matching at the caret. After the caret rests for 300 ms, other usages of the name under it are highlighted, with marks on the right edge. In Python this respects scopes and does not need ty.
- Code folding: markers in the gutter for classes, functions, blocks, multi-line brackets and import groups (other languages fold by syntax or indentation). `Ctrl+-` / `Ctrl+=` collapse / expand, `Ctrl+Shift+-` / `Ctrl+Shift+=` collapse / expand all. Folds move with edits. When a Python file opens, the first import group is folded to its first line, as in PyCharm.

### Files, saving and encodings

- Files are saved automatically when you switch tabs, leave the window or close it. `Ctrl+S` is Save All. Save errors are reported. A tab with unsaved changes is marked `•` and does not close until the changes are written.
- Files open in their own encoding (UTF-8, UTF-8 with BOM, UTF-16 with BOM, the system ANSI code page such as windows-1251) and are saved in it. If a character does not fit the encoding, the file is saved as UTF-8 with a notification. The encoding is shown in the status bar.
- Binary files and files over 20 MB are not opened as text.
- Pictures (PNG, JPEG, GIF, WebP, BMP, ICO, TIFF) open in an image tab: fitted to the tab and never enlarged, a click shows 100% and back, and a line under the picture gives its size in pixels, the format and the file size. SVG opens as text.
- PDF, Word, Excel, PowerPoint and OpenDocument files, signed containers (`.asice`), audio and video open in the app the system has for them, as in PyCharm.
- An archive (`.zip`, `.whl`, `.jar`, `.tar`, `.tar.gz`, `.tgz`, `.tar.bz2`, `.tar.xz`, `.7z`, `.rar`) offers Extract to a new folder next to it (`name`, or `name (2)` when that is taken), Open in System App, or Cancel. Extraction runs in the background, then the Project tree shows the folder. Zip files are read by Litebrisk IDE itself; the others by the system's `tar` (on Windows 10 and later, its built-in bsdtar). Entries that would land outside the folder are refused.
- Changes made on disk (terminal, Git, scripts) are picked up about every 1.5 s. An open file without edits is reloaded (`Ctrl+Z` undoes the reload). With unsaved edits, a banner offers Reload from Disk or Keep Mine, and autosave does not overwrite the file. A file deleted on disk closes its tab, or shows a Save Again banner if it has edits. New and deleted files appear in expanded folders of the Project tree.

### Tabs and splits

- `Alt+←/→` switch tabs, `Ctrl+F4` or the middle button close one. Tabs can be dragged.
- The tab context menu has Close, Close Others, Close All, Close Tabs to the Left / Right. Reopen Closed Tab restores the last closed tab.
- Split Right, Split Down, Move to Opposite Group, Unsplit and switching between groups are available through Find Action. An empty group closes itself.
- Settings → Editor Tabs: tab limit (default 10; the least recently used unpinned tab without edits closes first) and Show tabs in: One row / Multiple rows. When tabs do not fit, a `▾` button lists all tabs of the group with a filter. The active tab is scrolled into view.

### Large files

- After an edit, the syntax tree is reparsed only around the change, so highlighting keeps up in a 50,000-line file.
- In files over 20,000 lines, full reparses, usage highlighting and run marks are computed on a background thread. Until a reparse finishes, the previous highlighting is kept and shifted with the text. The first parse when opening such a file also runs in the background.
- In files over 20,000 lines, inlay hints are off, the longest-line width updates at most once a second, and completion without ty takes words from the 2,000 lines around the caret. A notification says so when the file opens.
- A key press is drawn right away instead of on the next display refresh tick, so typed text usually reaches the screen at the next refresh.
- In files over 2,000 lines, the reparse after an edit runs on a background thread. Until it lands, the previous highlighting is kept and shifted with the text.
- In files from 2,000 lines, folding regions are recomputed in the background 300 ms after the last edit instead of every frame. Fold commands always use fresh regions.
- The outline behind the breadcrumbs, sticky lines and Structure is recomputed in the background after an edit; until then the previous one is shown, shifted by the lines added or removed.
- Lines over 4 KB (a SQL dump's `INSERT`, minified JavaScript) are highlighted and drawn only in the part that is on screen, plus 200 columns on each side. Scrolling a SQL dump with 700 KB lines stays under 10 ms a frame.
- SQL highlighting starts from the nearest known token start before the screen (one every 64 KB, kept until an edit above it), not from the top of the file.

### Markdown preview

- A `.md` or `.markdown` tab has three views, switched with the buttons in its top-right corner: Editor, Editor and Preview (the default), and Preview. The choice is kept per file in `.litebrisk-ide/markdown-preview.json`, and the last one picked is used for files opened later.
- The preview shows headings, paragraphs with bold, italic, inline code and strikethrough, nested and numbered lists, task lists, block quotes, tables, horizontal rules, footnote text, and fenced code highlighted like the editor (Python, JavaScript, TypeScript, Rust, SQL, JSON and the other languages Litebrisk IDE knows). `<img>` and `<a>` in HTML blocks are shown; other HTML tags are dropped.
- Links: `http(s)://` and `mailto:` open in the browser, a relative link to a project file opens it in Litebrisk IDE (with `file.md#section`, at that heading), and `#section` scrolls the preview to the heading (anchors as on GitHub).
- Local PNG, JPEG, GIF, WebP and SVG images are drawn, relative to the file. Remote images and images that cannot be read show their alt text in a frame.
- The preview follows typing: it is rebuilt on a background thread 120 ms after typing stops (400 ms for files over 200 KB). In Editor and Preview it scrolls with the editor, to the block at the editor's top line. It uses the Dark or Light theme of the IDE.
- Nothing of this is loaded until a Markdown file is opened.
- Limitations: scrolling is synced one way (editor to preview). Table columns share the width equally. No math, Mermaid diagrams or front matter, and no remote images.

### Jupyter notebooks

- A `.ipynb` file opens in a notebook tab: Markdown cells rendered, code cells as editors that grow with their text, each with its `[n]:` count and its outputs under it. Outputs show text, errors (traceback without colors), PNG, JPEG and SVG pictures and Markdown; HTML-only output has Open in Browser. Each text output has a Copy button. Long text is cut at 1,000 lines.
- Cells run in a Jupyter kernel of the project interpreter, started with the first run, in the notebook's folder, with the project root and source roots on `PYTHONPATH`. The interpreter needs `ipykernel`; without it the notebook says so and offers Install ipykernel. Litebrisk IDE talks to the kernel through a small Python bridge (`jupyter_client`), so the download carries no ZeroMQ library.
- `Shift+Enter` runs the cell and moves to the next one (adding a code cell after the last), `Ctrl+Enter` runs it in place. `Up` on a cell's first line and `Down` on its last move between cells. `Esc` in a Markdown cell shows it rendered; a double click edits it again.
- Toolbar: Run All, Interrupt, Restart, Clear All Outputs, add a code or Markdown cell below the selected one, and the kernel's state. The selected cell has Code / Markdown, Move Up, Move Down and Delete.
- A failing cell stops the cells queued after it, as in Jupyter. `input()` is not supported.
- Saved with the other files, in Jupyter's own format (sorted keys, one-space indent, text as lists of lines): a notebook Jupyter wrote and Litebrisk IDE did not change is written back byte for byte. Metadata, attachments and fields Litebrisk IDE does not know are kept. A file that is not a notebook shows why and is never written.
- Restricted mode: cells do not run until the project is trusted. A remote (SSH) interpreter is not used for notebooks.
- Limitations: no widgets, interactive plots, completion inside cells, debugging of cells, or reloading a notebook changed on disk while it is open.

### Compare files

- Select two files in the Project view (`Ctrl+click` or `Shift+click`) and press `Ctrl+D`, or use Compare Files in the right-click menu: the side-by-side diff opens, the first file on the left (read-only) and the second on the right, editable and saved like any open file.
- With one file selected, `Ctrl+D` (Compare With…) asks for the other file with a file search.
- Compare with Clipboard (editor right-click menu, Find Action): the clipboard text against the selection, or against the whole file when nothing is selected (then the right side is editable).
- Limitations: binary files and files over 20 MB are not compared. No folder comparison yet.

## Navigation and search

- Project (`Alt+1`): lazy tree with folders first. `__pycache__` and `.git` are hidden. Marked excluded (and left out of Go to File, Find in Files and the index): `.venv`, `node_modules`, `.tox`, `.next` and `.nuxt` anywhere; `venv` and `env` when they are a Python environment (`pyvenv.cfg` or `conda-meta` inside); `build`, `dist` and `target` in the project root or next to `pyproject.toml`, `setup.py`, `setup.cfg`, `package.json` or `Cargo.toml`. Arrow keys navigate, `Enter` or `F4` opens.
- File operations in Project: `Alt+Insert` New File, Python File, Python Package, Directory (a path like `pkg/mod` creates the folders; Python Package `pkg.sub` creates two `__init__.py`), `Shift+F6` Rename, `F5` Copy, `F6` Move, `Delete` moves to the Recycle Bin after confirmation. The right-click menu has the same items plus Copy Path and Open In → Explorer / Terminal (a terminal tab started in that folder). On a folder it also has Find in Directory… (Find in Files limited to the folder; the In Project chip widens it again) and, for a test folder (marked as Test Sources Root or named `test…`), Run Tests in '<folder>'. Open tabs follow renames and moves.
- Mark Directory as (right click on a folder): Sources Root, Test Sources Root, Excluded, and Unmark. Source and test roots go on ty's import path (`extra-paths`) and on `PYTHONPATH` of runs, tests and SSH runs, so `backend/app` can be imported as `app`. Excluded folders are shown in the excluded colour, like `.venv`, and are left out of Go to File, Search Everywhere, Find in Files, the symbol index, TODO and ty. The marks are saved in `.litebrisk-ide/structure.json`; the first time, they are read from PyCharm's `.idea/*.iml` if the project has one.
- New Python files use the template `<config>/fileTemplates/Python Script.py` with `${NAME}`, `${PROJECT_NAME}`, `${DATE}`, `${TIME}`, `${USER}`.
- Scratch files: `Ctrl+Alt+Shift+Insert`. They show under Scratches and Consoles in the Project tree.
- Structure (`Alt+7`): classes, functions and methods of the current file. The element containing the caret is highlighted and scrolled into view as the caret moves (like Autoscroll from Source).
- Search Everywhere (`Shift Shift`) with tabs All / Classes / Files / Symbols / Actions. Switch tabs with a click, `Tab` or by repeating the shortcut.
- `Ctrl+N` Go to Class, `Ctrl+Shift+N` Go to File, `Ctrl+Alt+Shift+N` Go to Symbol, `Ctrl+Shift+A` Find Action, `Ctrl+E` Recent Files, `Ctrl+G` Go to Line (accepts `line:column`).
- Find Action matches a whole word or the start of words (`sf` finds Show Files, not every title with an s and an f), and an action reachable from several menus is listed once.
- Files are indexed in the background, respecting `.gitignore`, with fuzzy matching. Classes and functions of all `.py` files, and of JS / TS files (classes, interfaces, enums, functions, methods, `const f = () => …` and top-level constants; minified bundles and `.d.ts` are skipped), are indexed by tree-sitter in the background and updated after each save. The index is saved in Litebrisk IDE's cache folder, so on the next open Search Everywhere finds symbols at once, before the project has been walked; then only files with a different size or modification time are parsed again. The classes, functions and methods of the project interpreter's packages (its site-packages) follow the project's own in the Classes and Symbols tabs, with the package name on the right. Their index is built once per environment, kept in the same cache folder and shared by every project that uses the environment; after an install or upgrade it is rebuilt from the previous one, parsing only what changed. Structure, breadcrumbs and sticky lines use the same outline. This does not need ty or a TypeScript server.
- Names match by prefix and by word starts: `fbp` finds `find_by_prefix`, `UR` finds `UserRepository`, `Repo.ad` finds member `ad…` of class `Repo…`. Go to Symbol also lists module-level variables and constants (`MAX_RETRIES`).
- `Ctrl+F12` File Structure (with a filter), `Alt+↑/↓` previous / next method.
- `Ctrl+Shift+T` Go to Test: from `shapes.py` to `test_shapes.py` or `shapes_test.py` (the one closest in the tree first) and back, landing on `test_area` from `area`, `TestShape` from `Shape` and the other way round. When there is no test, Create New Test… writes `test_shapes.py` into the project's `tests` folder (or next to the module) with an import and a failing test for the function or class at the caret: pytest style, or a `TestCase` when the default test runner is Unittests.
- `Ctrl+Alt+←/→` Back / Forward. `Ctrl+Shift+E` Recent Locations (press again for changed locations only). `Ctrl+Shift+Backspace` Last Edit Location.
- Bookmarks: `F11` toggles a bookmark, `Ctrl+F11` adds one with a mnemonic (digit or letter), `Ctrl+<digit>` jumps to it, `Shift+F11` and the Bookmarks tool window (`Alt+2`) list them. Bookmarks move with edits and persist between sessions.

### Find in Files

- `Ctrl+Shift+F` Find in Files and `Ctrl+Shift+R` Replace in Files.
- Searches as you type, on all cores, in project files excluding `.gitignore`d and excluded folders. A new search cancels the previous one.
- Match Case (`Alt+C`), Words (`Alt+W`), Regex (`Alt+X`), File mask (`Alt+M`, e.g. `*.py, !test_*`).
- Text selected in the editor is used as the query.
- A result list with highlighted matches and a preview with context. `↑/↓` move, `Enter` opens the file with the match selected.
- `Ctrl+Enter` moves the results to the Find tool window (`Alt+3`), grouped by file with line numbers.
- Replace All (`Alt+A`) asks for confirmation with a second press. `$1` works in regex mode. In open files the replacement can be undone with `Ctrl+Z`.
- A trigram index (saved in Litebrisk IDE's cache folder, not in the project) tells which files can contain the query, and only those are read. It is updated in the background when the project opens, when files appear or go away and when Find in Files opens, rereading only files with a different size or modification time; files saved or open in Litebrisk IDE are always read. Queries it cannot narrow (shorter than three characters, or a regex such as `\w+` or `a.*b`) are searched by reading every file. The results are the same either way.

### TODO

- The TODO tool window lists `TODO` and `FIXME` comments in all text files of the project (case-insensitive, whole word; in `.txt`, `.md` and `.rst` any line counts), respecting `.gitignore`, grouped by file.
- Click or `Enter` jumps to the line with the word selected. `←/→` or a click on the file collapses or expands it.
- The list refreshes when the window opens, with the refresh button, and for each saved file.

## Code insight (ty and ruff)

### Inspections (ruff)

- Works like the Ruff plugin for PyCharm. Open Python files are checked as you type (0.3 s after you pause; unsaved text goes to ruff through stdin), with the project's settings from `pyproject.toml` or `ruff.toml`.
- Errors (syntax, unknown name) get a red wavy underline, other problems a yellow one. Unused imports and variables are shown as grey text. Deprecated names (reported by ty) are struck through.
- The wavy line runs only under code: on multi-line problems it starts at the first non-blank character of each line. It is one screen pixel thick and pixel-aligned at 100, 125 and 150 % scale.
- A widget in the top-right corner of the editor shows counts ("✗ 1 ⚠ 3"). Clicking it opens Problems.
- Error stripe on the vertical scrollbar: errors, warnings (unused code as weak warnings), `TODO` / `FIXME`, search matches, changed lines, and the caret line. Clicking a mark moves the caret there. Hovering shows what is there, most important first, up to four lines.
- Map mode of the vertical scrollbar, as in Visual Studio (Settings › Editor › General › Scrollbar: Bar or Map, and for the map Narrow, Medium or Wide: 44, 64 or 96 px).
  - The scrollbar becomes a miniature of the file: each line is a bar from its indent to its last character, in the average of its syntax colours. The part in view is shaded.
  - The error stripe stays on top: changed lines along the map's left edge, the other marks in a column on its right edge, and the caret line across it. A click in that column goes to the mark, as in Bar mode.
  - A click elsewhere on the map scrolls that point to the middle of the view; a drag moves the view with the pointer. Hovering shows a preview of the code there: nine lines with numbers and syntax colours.
  - In a narrow editor the map takes at most an eighth of its width (not less than 36 px). At 1093x614 with the Project window open it is about 60 px.
  - Speed: the map never shapes text. A small lexer reduces each line to its indent, its length and one colour, and keeps the state of multi-line strings and comments. An edit re-lexes the lines it touched (and the lines after it while a string or comment it opened or closed changes them), and only the pixel rows those lines fall in are summed again. A long file (over 20,000 lines) is lexed on a background thread when it opens, and its pixel rows are summed again there when the line count changes. On a file of 1,000,000 lines: ready about 0.35 s after it opens, under 0.1 ms to update after a key, under 0.5 ms to paint.
  - Differences from Visual Studio: the colours come from a lexer, not the full highlighting, so a few constructs (an f-string's braces, a call) show in the colour of the text around them. The preview is text, not a scaled picture of the editor.
- Hovering a problem shows its message. `F2` / `Shift+F2` go to the next / previous problem (errors first). The problem at the caret is described in the status bar.
- `Alt+Enter` offers ruff's fix for the problem (unsafe fixes are marked), fix all problems of that code in the file (e.g. `F401`), fix all auto-fixable problems in the file, and Suppress for line (`# noqa: CODE`). All of these undo with `Ctrl+Z`.
- Problems (`Alt+6`): the File tab shows the current file, the Project tab runs ruff and ty's type check over the whole project, grouped by file (refreshed with the refresh button and after saves).
- Code → Inspect Code... checks the whole project into Problems → Project. Right-click a folder or file in the Project view → Inspect Code... checks only that; the tab then reads "Project: name". ruff and ty run once, side by side, in the background.
- ruff is looked up next to the project interpreter, then next to other detected Pythons, then on `PATH`, then the bundled copy (`lib\ruff.exe` next to `litebrisk-ide.exe`, or `vendor\tools` in a development build). If none is found, Litebrisk IDE suggests `pip install ruff`.

### Formatting

- `Ctrl+Alt+L` Reformat Code (`ruff format`; with a selection, only the selected lines).
- `Ctrl+Alt+L` on other files formats the whole file, as PyCharm does. The order: Biome when the project uses it (`biome.json` or Biome in `node_modules`) for JS, TS, JSON, CSS and GraphQL; the project's own Prettier (from `node_modules`, with its config) for JS, TS, JSON, CSS, HTML, Vue, YAML and Markdown; Biome everywhere when Settings turns it on; TypeScript's language server for JS and TS; Litebrisk IDE's built-in formatters for JSON / JSONC, CSS / SCSS / Less, HTML, XML / SVG, SQL and TOML. A file that does not parse is left as it is and the status bar says why. Reformat on Save covers these files too (except JS and TS with neither Biome nor Prettier).
- `Ctrl+Alt+O` Optimize Imports (ruff `F401` and `I001`): removes unused imports and sorts them with the isort profile PyCharm uses. `from __future__` comes first, then standard library, third-party, project and relative imports as separate groups; `from x import a` and `from x import b` are merged. Lines with `# noqa` and imports inside `try` are left alone. Reports what it did, e.g. "Removed 2 unused imports; imports sorted" or "Imports are already optimized".
- With focus in the Project tree, `Ctrl+Alt+O` and `Ctrl+Alt+L` work on the selected file or folder (recursively). Open files change in their editors, closed ones on disk; ruff runs in the background and the status bar reports e.g. "Optimized imports in 2 of 2 file(s)".
- Code → Code Cleanup applies all safe ruff fixes in the file.
- Actions on Save (Settings → Tools → Actions on Save): Reformat code and Optimize imports run on changed `.py` files when saving (`Ctrl+S` and autosave), imports first. A file ruff cannot parse is saved as is. Both are off by default.
- Each of these is one undo step.

### Type checking and navigation (ty)

- Litebrisk IDE runs ty (Astral's language server, `ty server`) in the background after interpreters are detected, and restarts it when the interpreter changes. ty is looked up the same way as ruff, including the bundled `lib\ty.exe`. If it is not found anywhere, a notification "Code insight is off: ty not found" suggests `pip install ty`, once.
- Language servers (ty, TypeScript, Biome) stop when nothing has asked them anything for a while (ty 30 minutes, TypeScript 15, Biome 10) or when one uses more memory than its cap (1.5 GB for ty and TypeScript, 512 MB for Biome); the next file or feature that needs one starts it again and sends it the open files. `LITEBRISK_IDE_LSP_IDLE_SECS` and `LITEBRISK_IDE_LSP_MEMORY_MB` change both for every server.
- Files open in tabs that have not been on screen for 5 minutes drop their syntax trees (the text and its undo history stay); so do the least recently viewed ones when the trees of all tabs together pass 48 MB. Switching back parses the file again. `LITEBRISK_IDE_UNLOAD_IDLE_SECS` and `LITEBRISK_IDE_SYNTAX_BUDGET_MB` change the two limits.
- ty's type errors are shown together with ruff's problems (underlines, the widget, `F2`, Problems → File). Findings that duplicate ruff's are dropped. `Alt+Enter` → Suppress for line writes `# ty: ignore[rule]`.
- `Ctrl+B`, `Ctrl+Click` or a middle click: Go to Declaration (in another file or a library). On a declaration it shows usages, like Go to Declaration or Usages. `Ctrl+Shift+B` Go to Type Declaration.
- `Ctrl+Alt+B` Go to Implementation: the subclasses of a class, the overrides of a method. One goes straight there; several open Choose Implementation (`Square.area  shapes.py:6`).
- `Ctrl+U` Go to Super Method: in a method, the method it overrides, looked up through the base classes; in a class, its base classes.
- `Ctrl+H` Type Hierarchy and `Ctrl+Alt+H` Call Hierarchy, in a popup: the base classes and the subclasses of the class at the caret, as trees; the callers of the function at the caret (three levels) and what it calls. `Enter` opens the selected one. Subclasses come from ty's implementations of the class, not from its subtypes request, which goes through every module of the environment and leaves ty some 170 MB larger.
- `Ctrl+Q` Quick Documentation, also shown when the mouse rests on a name for 0.5 s. ty's Markdown is rendered as in PyCharm: signatures and examples highlighted as Python, inline code, bold, italics and clickable links. The top line links to the definition (`pkg.util:3`); clicking it opens the file there.
- `Ctrl+Shift+P` Type Info (View → Type Info): the type of the name at the caret from ty, such as the variable's type, `(a: int) -> str` for a function or `type[C]` for a class, in a popup and in the status bar.
- `Ctrl+Shift+I` Quick Definition: the source of the definition (a function or class with decorators and body, up to 40 lines; for a variable, its assignment) in a popup with file and line.
- `Alt+F7` Find Usages, as a tree in the Find tool window: groups Import statements, Value write and Usages in code, then files, then lines. The definition itself is not listed.
- Inlay hints from ty: the inferred type after a name (`x: list[int] = f(1)`) and the parameter name before an argument (`f(a=1)`). Hints that add nothing are hidden: `Any`, types ty only half knows (`set[Unknown]`), types already visible on the right (literals, list / dict / tuple displays, constructor calls, `= int`), type aliases. Types over 40 characters are shortened, with the full type in a tooltip. Hints are drawn in italics on a quiet background. Hints are not part of the text: the caret, selection and clicks skip them. Turn them off with Settings → Editor → Show inlay hints.
- Type hints without typing them. Type `:` after a variable that has a value (`total = 0`) and its type appears in grey (`total: int = 0`); Tab writes it. Quick Documentation of such a variable has an Add type hint button. Both offer only simple types: the builtins, `None`, and builtin containers of them (`list[int]`, `dict[str, float]`, `int | None`); literal types are widened (`Literal[0]` is `int`). Builtin types in annotations are highlighted like builtins elsewhere.
- Positions are sent to ty in characters (UTF-32), so Cyrillic and emoji do not shift columns.

### Completion

- Opens by itself on the first letter of a word and after a dot. `Ctrl+Space` opens it manually. `↑/↓`, `Enter`, `Tab` (replaces the rest of the word), `Esc`.
- Filters by prefix and by camel humps (`gcw` → `getcwd`). Functions get `()` with the caret inside. Names already available in the file rank above auto-imports of equal match quality.
- Auto-import: names from modules not yet imported are offered with the module on the right (`OrderedDict  collections`). `Enter` inserts the name and the import, one `Ctrl+Z` removes both.
- The selected item shows its documentation on the right. Kind markers: `c` class, `f` function, `m` method, `v` variable or value, `p` field or property, `▣` module, `k` keyword.
- `Ctrl+P` Parameter Info opens after `(` and updates after `,`, with the active parameter highlighted (by position or by `key=`). Overloaded functions show one line per overload; the ones that match the call are not dimmed. A function without parameters shows `<no parameters>`.
- Postfix completion after `expr.`: `if`, `not`, `for`, `print`, `return`, `par`. For example `x > 1.if` → `if x > 1:`, `items.for` → `for item in items:`, `f(x).par` → `(f(x))`. Works without ty.
- `Alt+Enter` on an unknown name offers Import (`Import 'collections.defaultdict'`, best module first) and Qualify (`Qualify as 'pkg.util.add'`) from ty, next to ruff's fixes. The import is merged into an existing `from … import` or added as a new line in its group (standard library, installed packages, the project, relative imports, as Optimize Imports sorts them), in one undo step. The first import search in a large environment can take a couple of seconds ("Looking for imports…" in the status bar).

### Intentions (`Alt+Enter`)

Next to ruff's fixes, `Alt+Enter` offers PyCharm's intentions. Without ty only the purely syntactic ones are available. Each is one undo step.

- Import `'pkg.mod.name'` from the symbol indexes, when ty did not already offer the same import: the project's modules first, then the installed packages' (with the package on the right); in each, public modules before `_private` ones, modules outside tests first, shallower first.
- Create function `'name'` on a call to an unknown name: `def name(arg, …): pass` before the current top-level statement, with PEP 8 blank lines. For a capitalized name, Create class `'Name'` comes first: a class whose `__init__` takes the arguments and stores them.
- Create parameter `'x'` for an unknown name inside a function: `x=None` is added to its parameters (before `*args` and keyword-only ones), so existing calls keep working.
- Create attribute `'x'` for an unknown `self.x` in a method: `self.x = None` at the end of `__init__`, which is written if the class has none.
- Install package `'name'` on an import ty cannot resolve. The package name is the import's, or the known distribution for common ones (`cv2` → `opencv-python`, `PIL` → `Pillow`, `yaml` → `PyYAML` and others). It goes through the Python Packages queue (into `pyproject.toml` for a uv or Poetry project), and ty sees the package as soon as it is installed.
- Add type hint for variable `'x'` (the type from ty's inlay hint).
- Specify return type using annotation: the type from ty, or, when ty cannot infer it, the union of the types of the `return` statements (`X | None`).
- Convert to f-string literal for `'…'.format(…)` and `'…' % (…)`. Not offered when an argument cannot go inside the braces before Python 3.12.
- Invert 'if' condition for an `if` with an `else` (`==` ↔ `!=`, `in` ↔ `not in`, `not x` → `x`).
- Split into 2 'if' statements for `if a and b`, and Merge nested 'if's for an `if` directly inside another without an `else`.

### Requirements files

- In `requirements.txt` (and `requirements-*.txt`, `constraints.txt`), a requirement that the project interpreter does not have is underlined: "Package requirement 'x' is not satisfied". Litebrisk IDE reads the interpreter's `site-packages` folder for this; no Python is started.
- `Alt+Enter` there offers Install requirement `'x'` and, when several are missing, Install all missing requirements.
- Only missing packages are reported, not version mismatches. Interpreters whose `site-packages` folder Litebrisk IDE cannot find (conda, Linux system Pythons) are not checked.

### Spelling

- Words in comments, strings and docstrings (and in whole Markdown, `.txt` and `.rst` files) are checked with the system's spell checker, in English and the Windows display language, so Litebrisk IDE ships no dictionary. A typo gets a green wavy underline. It is not counted as a problem and `F2` skips it.
- Code is never checked, and neither are words that look like code (`snake_case`, `camelCase`, `ALL_CAPS`, paths, URLs, words with digits) or words the file also uses as names.
- `Alt+Enter` on a typo offers the checker's suggestions (Typo: Change to '…') and Save to dictionary, which adds the word to `dictionary.txt` in the settings folder for every project.
- Requirements files are not spell-checked.
- Settings → Editor › Natural Languages → Check spelling turns it off. On Linux and macOS nothing is checked yet.

### Without ty

Litebrisk IDE stays usable while ty is missing or still starting (its first answers can take seconds):

- Completion uses words from the open file (nearest to the caret first), Python keywords and builtins. After a dot it offers names that follow a dot elsewhere in the file. ty's answer replaces the list when it arrives.
- Parameter Info takes the signature from a `def` in the same file (for a class, `__init__` without `self`) or from a table of builtins (`print`, `open`, `range`, `sorted` and others).
- `Ctrl+B`, `Ctrl+Click` and middle click find a `def`, `class` or the first assignment in the same file. Quick Definition also uses the same file.
- Find Usages searches the same file using the syntax tree and scopes: a local `x` in one function is not mixed with `x` in another, and `obj.x` and `f(x=…)` are not counted. The window is marked "file only, without ty".

## JavaScript, TypeScript, HTML and CSS

Two layers. Litebrisk IDE's own support works in every project, without Node or a TypeScript server: tree-sitter and the file system. On top of it, TypeScript 7's native language server adds type-aware code insight to `.ts`, `.tsx`, `.js`, `.jsx`, `.mjs`, `.cjs`, `.mts` and `.cts` files.

### TypeScript language server

- Litebrisk IDE starts it with the first JS or TS file you open, not with the project. It uses the project's own TypeScript 7 (the native `@typescript/typescript-<platform>` package in `node_modules`). Without one, a balloon offers to download TypeScript 7 for this platform from the npm registry (about 10 MB, kept in Litebrisk IDE's settings folder under `tools/typescript`). Not Now keeps Litebrisk IDE's own support and does not ask again in this window. Node.js is not needed.
- What it gives, the same way ty does for Python: type errors as you type (in the editor and the Problems tool window), completion by type after `.` and as you type a name, `Ctrl+B` / `Ctrl+Click` to the declaration (also into `node_modules` and `.d.ts` files), `Ctrl+Shift+B` to the type, `Ctrl+Q` and hover documentation, parameter info, Find Usages and `Shift+F6` Rename across files.
- While it runs, `Ctrl+B` in JS and TS uses it; the text-based navigation below stays for HTML and CSS and for when it is not running. Path completion in imports stays Litebrisk IDE's own.
- Memory: about 60 MB for a small project; it grows with the project and its type definitions.
- Vue files and ESLint get their own servers from the project's `node_modules` (Volar and ESLint, below). Not yet: Svelte and Angular files.

### Biome

- Biome lints JS, TS, JSX, JSON, CSS and GraphQL files in projects that use it: a `biome.json` / `biome.jsonc` in the project root, or `@biomejs/biome` in `node_modules`. Settings → Languages & Frameworks → JavaScript → Biome → "Use Biome without biome.json" turns it on in every project, with Biome's recommended rules. Off by default. Minified files and `package-lock.json` are skipped.
- Biome is looked up in the project's `node_modules`, then on `PATH`, then in Litebrisk IDE's settings folder (`tools/biome`). Without one, a balloon offers to download it for this platform from the npm registry (about 38 MB).
- The server (`biome lsp-proxy`) starts with the first such file, not with the project, and takes about 20 MB. Its problems are shown with the others: underlines, the widget, `F2`, Problems → File.
- `Alt+Enter` offers Biome's quick fixes for the problem, "Biome: fix all safe problems in file" and its suppressions (for the line, for the file). Each is one undo step.
- Code → Code Cleanup applies all safe fixes; `Ctrl+Alt+O` sorts the imports (Biome's organize imports). Reformat uses Biome as listed under Formatting.

### Litebrisk IDE's own support

- Structure, breadcrumbs, sticky lines, Go to Class and Go to Symbol cover JS and TS (see Navigation).
- `Ctrl+B` / `Ctrl+Click` on a path in `import`, `export … from`, `require()`, `import()`, an HTML `src` / `href` or a CSS `@import` / `url()` opens the file. Paths resolve as Node and bundlers do: the usual extensions (`./util.js` finds `util.ts`), `index` files, `compilerOptions.paths` and `baseUrl` of `tsconfig.json` / `jsconfig.json` (comments allowed), `@/` for `src/`, packages in `node_modules` by their `package.json` (`types`, `module`, `main`, `exports`). `/x` looks in the project root, `public` and `static`.
- `Ctrl+B` on an imported name opens its module at the export (`export default` for a default import). On any other name it goes to its declaration in the file (`function`, `class`, `const` / `let` / `var` above the caret), else to the project's symbols of that name.
- Without the TypeScript server, `Alt+F7` lists a name's usages in the file and `Shift+F6` on a local variable or parameter selects all its uses in the function (multiple carets), from the file's scopes: `let` / `const` / `var`, parameters, `catch`, `for`, imports, with shadowing in nested functions respected.
- Typing a path in those places (after a quote or `/`), or `Ctrl+Space` there, lists the folder's entries: folders first, JS / TS modules without their extension in imports. A bare name in an import lists the packages in `node_modules`.
- In HTML, Vue, Svelte, JSX, TSX and XML files, typing `>` at the end of an opening tag adds its closing tag after the caret (not for void elements such as `<br>`, `<img>`, or for `<x />`; in JSX not for type arguments like `Array<string>` or a generic arrow `<T,>(…)`; a fragment `<>` gets `</>`). Typing `</` completes the innermost open tag.
- Editing a tag's name (typing or deleting in it) renames its paired tag as you go.
- `Tab` after an Emmet abbreviation expands it: tags, `.class`, `#id`, `[attr=value]`, `{text}`, `*3` with `$` numbering, `>` for children, `+` for siblings, `^` to climb. A tag-less `.card` is a `div`; `a`, `img`, `input`, `link` and a few others get their usual attributes. The caret goes to the first empty attribute or element. In JSX and TSX `class` becomes `className`, and only abbreviations with an operator expand (a bare `div` stays code).
- In CSS, SCSS and Less files the gutter shows a swatch of the first colour on each line: `#rgb` / `#rrggbb` (with alpha too), `rgb()` / `rgba()`, `hsl()` / `hsla()` and named colours. Variables (`var(--x)`, `$x`) are not resolved.
- Inside a rule, typing a property name lists the common properties (accepting one adds `: `), and after the colon the property's keyword values; colour properties also list the named colours. `Ctrl+Space` opens the same list. The table is built in, about 140 properties, so newer or rare ones are not offered.
- Classes, ids and CSS variables are followed between markup and stylesheets: `class` / `className` / `id` values in HTML, Vue, Svelte, Astro, JSX and TSX (also `className={"…"}`, template literals and the strings in `clsx()`, `cn()`, `classnames()`, `cva()` and `twMerge()` calls), selectors and `--name:` declarations in CSS, SCSS, Less and `<style>` blocks, `var(--name)` anywhere, and Tailwind's `@apply`.
- `Ctrl+B` / `Ctrl+Click` on a class, id or variable where it is used goes to its definition (several: listed in the Find tool window); on a selector it lists the usages, as PyCharm does. `Alt+F7` lists the usages across the project.
- Typing in a `class` / `className` value lists the project's classes (with the file that defines them), in an `id` value its ids; after `var(` the custom properties. `Ctrl+Space` opens the same lists.

### Tailwind CSS

- Litebrisk IDE sees Tailwind in a project by a `tailwind.config.js` (or `.cjs`, `.mjs`, `.ts`), a stylesheet with `@import "tailwindcss"` or `@tailwind`, or `tailwindcss` in `package.json`. No Node process runs.
- Typing in a `class` / `className` value (and the class helper calls above) or after `@apply` lists Tailwind's utilities after the project's own classes, and the variants (`hover:`, `md:`, `dark:` …). The panel beside the list shows the CSS the selected class makes. After a variant (`md:`) the list starts again.
- Hovering a class, or `Ctrl+Q` on it, shows its CSS rule, also with variants (`md:hover:bg-sky-500` inside its `@media`), negative values (`-mt-2`), arbitrary values (`p-[3px]`, `bg-[#123]`), any spacing multiple in Tailwind 4 (`p-13`) and opacity modifiers (`bg-sky-500/50`).
- The theme is the project's: Tailwind's defaults from its installed package (`node_modules/tailwindcss/theme.css` for Tailwind 4, `colors.js` for Tailwind 3), then `theme` / `theme.extend` of the config (colours, spacing, font sizes, radii, screens, fonts, shadows) and the `@theme { --color-brand: … }` blocks of its stylesheets. Without the package, Litebrisk IDE's built-in copy of the default theme is used (Tailwind 3's colour values).
- Not yet: class names built from strings at run time, plugins' utilities (`@tailwindcss/forms`, `typography`) and colour swatches in the list.

### Vue and ESLint language servers

- In a project that has them in `node_modules`, Litebrisk IDE runs Vue's language server (`@vue/language-server`, Volar 2) for `.vue` files and ESLint's (`vscode-langservers-extracted`, with the project's `eslint` and an ESLint configuration) for JS, TS and Vue files. Node has to be on `PATH`. Litebrisk IDE downloads neither.
- Volar gives the problems as you type, completion, documentation (`Ctrl+Q`) and Go to Declaration in `.vue` files, with the project's TypeScript. ESLint adds its problems to the editor and the Problems tool window.
- Each starts with the first file that needs it and stops after 10 minutes without use or above 1 GB of memory, like Litebrisk IDE's other language servers; it starts again when needed.


## Refactoring

- `Shift+F6` Rename. A local variable or parameter is renamed in place, with or without ty: all its occurrences in the function are selected and change together as you type (`Esc` to finish). Other names need ty and open a popup with the new name: `Enter` renames in all files, Preview... shows the changes in the Find tool window (Import statements, Usages in code, Usages in comments and strings) with Do Refactor and Cancel. The Search in comments and strings check box (remembered) adds whole-word matches in comments and string literals. Open files change in the editor, closed files on disk. `Ctrl+Z` in any of the changed files, while none of them has been edited since, undoes the rename in all of them.
- `Shift+F6` on the name of a project module (`import greeter`) offers Rename module 'greeter' and its usages, which renames the file (or package folder) and updates imports. Unlike PyCharm, `Ctrl+Z` does not move the file back afterwards; rename it again to restore the old name.
- Renaming or moving a module or package in Project (`Shift+F6`, `F6` on a `.py` file or folder) updates imports in other files through ty's `willRenameFiles`. The status bar shows how many references were updated. When ty offers no edits (ty 0.0.104 does this for any folder rename and for moving a module to another folder), Litebrisk IDE updates `from …` / `import …` lines and `pkg.mod.attr` references itself.
- Litebrisk IDE notifies ty about new and deleted `.py` files (ty does not watch the disk), so imports of just-created modules resolve right away.
- `Ctrl+Alt+V` Extract Variable: the selected expression moves into a variable on the line above. Without a selection, an Expressions popup lets you pick one of the expressions around the caret, innermost first. The name is derived from the expression (`get_total(x)` → `total`, `order.price` → `price`) and is selected in all places for editing. If the same expression occurs again in the function, a "Multiple occurrences found" popup offers to replace this one or all.
- `Ctrl+Alt+C` Extract Constant: the same, but into a module-level `UPPER_CASE` constant placed after the docstring and imports.
- `Ctrl+Alt+M` Extract Method: the selected lines (or expression) become a function `extracted` after the current one, or a method when they use `self` / `cls`. Free variables become parameters, variables read after the block are returned, and `await` makes the function `async`. The name is selected in both places for editing; one undo step. A block with `yield`, a `break` / `continue` outside its loop, or a `return` in the middle is refused with a message in the status bar.
- `Ctrl+Alt+N` Inline: a variable assigned once is substituted into all its uses (parenthesized where needed) and removed. A function whose body is a single `return` (plus an optional docstring) is inlined into calls with its arguments; the Inline Function popup offers all calls and removing the function, or, on a call, only this one.
- `Ctrl+Alt+P` Introduce Parameter: the selected expression (or one picked from the Expressions popup) becomes a new parameter of the function with the expression as its default, placed before `*args` and keyword-only parameters; the name is then renamed in place as you type. An expression that uses the function's locals is refused.
- `Ctrl+Alt+F` Introduce Field: in a method, the expression becomes `self.name`, set at the end of `__init__` (which is created after the class docstring when missing). When the expression uses the method's locals, it is set in the current method above the statement.
- `Ctrl+F6` Change Signature: a popup with the function's parameter list to edit as text (`b, a, scale=1`). Parameters can be reordered, removed and added; a new parameter needs a default. Every call ty finds is rewritten: arguments follow their parameters, by position while possible and by keyword after that; arguments of removed parameters are dropped. Calls with `*args` / `**kwargs` are left as they are and listed in the status bar.
- `Alt+Delete` Safe Delete on a function or class: with no usages outside its own body it is deleted with its blank lines; otherwise a popup offers View usages (the Find tool window) and Delete anyway. In the Project view `Alt+Delete` deletes the file.
- `F6` Move in the editor, on a top-level function or class: type the target module's path in the project (`geo/shapes.py`; a missing file and its folders are created). The code moves with the imports it needs (and an import of the source's own names it uses). The source imports it back when it still uses it, and `from source import name` in other modules is changed to the new module. Relative imports and `import source` + `source.name` are not rewritten; the status bar names those files.
- `Ctrl+Alt+Shift+T` Refactor This: a popup with the refactorings above and their shortcuts.
- `Ctrl+Shift+↑/↓` Move Statement: in Python a whole statement (a function with its decorators, an `if` with its `else`, a multi-line call) swaps with its neighbour in the same block. At the edge of a block nothing happens. In other files lines move.
- `Ctrl+Shift+Delete` Unwrap/Remove: for the statements around the caret, innermost first: Unwrap `if`, Unwrap `else`, Remove `else` / `elif` / `except` (not the only `except` of a `try`), and the same for `for`, `while`, `with`, `try`. The body is dedented to the statement's level.
- Limitations: Extract Method does not handle blocks with several exits; Inline works only for single-assignment variables and single-`return` functions; Change Signature does not rename parameters (use `Shift+F6` on the parameter).

## Templates and code generation

- Live templates for Python: type an abbreviation at the start of a line and press `Tab`. Available: `main` / `ifmain` (`if __name__ == "__main__":`), `def`, `class`, `for`, `iter`, `while`, `try` / `tryexcept`, `ifn` (`if name is None:`), `ifnn` (`is not None`), `with`, `prop`, `super`. Indentation follows the file's settings.
- Template fields (name, parameters, body) are visited with `Tab` and `Shift+Tab`. The current field is selected for replacement. After the last field the caret goes to `$END$`. `Esc` or `Enter` finishes.
- `Ctrl+J` lists templates, or expands the abbreviation before the caret.
- `Ctrl+Alt+T` Surround With for the selected lines (or the caret line), in PyCharm's order and numbering 1 to 7: if, if / else, while, try / except, try / finally, for, with, then def and region...endregion Comments. The condition is selected. One undo step.
- `Alt+Insert` Generate inside a Python class: Override Methods..., Implement Methods..., `__init__` from class fields (`x: int`, `y: int = 0`; fields without defaults first), `__repr__` and `__eq__` from class fields and `self.x` in `__init__`, Property `'x'` (getter and setter for `self._x`). Methods that already exist are not offered. The new member goes after the method at the caret, otherwise at the end of the class (replacing a lone `pass`).
- `Ctrl+O` Override Methods... / `Ctrl+I` Implement Methods...: methods of base classes (nearest first, then `object`), or only abstract ones (`@abstractmethod`). Base classes come from ty, including library classes; without ty from the same file, its `from … import` lines and the project index. The body is `return super().m(a, key=key)` as in PyCharm, or `pass` for abstract methods. One method at a time.
- Limitations: template fields are single-line (a newline in a field finishes the template). Optimize Imports and ruff fixes are Python only.

## Run

### Interpreter

- The status bar shows the project interpreter ("Python 3.12 (myproject)"). Click it to choose: the project's `.venv` / `venv` / `env` (found at once from `pyvenv.cfg`), `$VIRTUAL_ENV`, conda, `py -0p`, `python` on `PATH` (found in the background). Each row says what it is (system, conda, project venv, venv) and where, with a shortened path; the full path is in the tooltip. The choice is saved.
- Add Interpreter… in the same list: pick a base Python (system or conda) and Litebrisk IDE creates `.venv` in the project (`venv` if `.venv` exists) with `python -m venv`, in the background, with progress in the status bar. The new environment becomes the project interpreter and ty restarts.
- If the project has `requirements.txt` or `[project].dependencies` in `pyproject.toml`, Litebrisk IDE offers Install requirements (`pip install -r requirements.txt` or the pyproject dependencies), with a Not now button. The result is shown in the status bar and a notification.

### SSH interpreters

- Add SSH Interpreter… in the interpreter list: pick a host from `~/.ssh/config` or type `user@host` / `user@host:port`, then one of the Pythons Litebrisk IDE finds there (`python3`, `python3.x`, `~/.venv`, conda, pyenv). The system `ssh` is used (Windows OpenSSH, or the one from Git for Windows) with keys or the ssh agent; passwords are not supported.
- The project goes to `~/litebrisk-projects/<project>` on the host. Before each run Litebrisk IDE uploads what changed since the last upload (by size and time, files under 50 MB, the same files the project tree shows) and removes deleted ones.
- Runs of scripts, modules, pytest/unittest, Django, FastAPI and Flask go through `ssh` with the configuration's parameters and environment, `PYTHONPATH` set to the project folder. Stop ends the remote process: it sends Ctrl+C first, as in a terminal, and ends the connection if the process is still running 3 s later; Stop again ends it at once. A web server's port is forwarded to the same port on this machine, so the printed address opens.
- Paths in the output are mapped back: a traceback line on the host opens the local file.
- Debug runs on the host: the debugpy that ships with Litebrisk IDE is uploaded there once (to `~/.litebrisk-ide/helpers`), its adapter talks to Litebrisk IDE over the `ssh` connection, and breakpoints, the stack and console links use the local files. Nothing has to be installed on the host and no port is opened.
- Run with Coverage runs coverage.py on the host and shows the report on the local files. coverage must be installed for that interpreter; if it is not, Litebrisk IDE says what to run there.
- Code insight: ty runs on this machine with the host's Python version and Linux as the platform. The `.py` / `.pyi` sources of the host's installed packages are copied once to `%LOCALAPPDATA%\Litebrisk IDE\remote-libs` (gzipped on the way, about 10 MB for a typical system Python) and are copied again only after packages change there. Inspect Code uses the same copy.
- The Python Console runs on the host, in the uploaded project folder, so it imports the project's modules there. Stop interrupts the running command as locally.
- Python Packages lists what the host's interpreter has installed (no pip needed for the list). Install, Uninstall and Upgrade run that interpreter's pip on the host; a system Python without pip, or one marked as externally managed, says so.
- Tests (pytest, unittest, doctest) show the live test tree as locally: Litebrisk IDE's small reporting runner is uploaded once to `~/.litebrisk-ide/helpers`, writes its progress to a file on the host, and a second `ssh` connection brings it back. Tests and tracebacks point at the local files.
- Profile runs cProfile on the host and shows the report here; the project's functions open the local files.

### Docker interpreters

- Add Docker Interpreter… in the interpreter list: pick a running container (from the Docker engines in Services, including ones on other machines over ssh), then one of the Pythons found in it. Saved in `run.json` as `docker://<container>@<host>/<python>`, or `docker://<container>/<python>` for this machine's engine.
- It works like an SSH interpreter, with `docker exec` in place of the ssh session: the project is uploaded into the container (`~/litebrisk-projects/<project>` there), and runs, tests, debugging, coverage, profiling, the Python Console and Python Packages happen inside it. For an engine on another machine it is `ssh host docker exec …`; for this machine's engine, the `docker` CLI.
- Stop ends the process in the container too (`docker exec` alone would leave it running).
- The project's own containers are at the top of the list: each `devcontainer.json` (`.devcontainer/devcontainer.json`, `.devcontainer.json`, `.devcontainer/<name>/devcontainer.json`) as Dev Container: <name>, and each service of its Compose file (`compose.yaml`, `docker-compose.yml`, …) as Compose: <service>. Picking one brings it up on that engine, then lists its Pythons. For an engine on another machine the project is uploaded to `~/litebrisk-projects/<project>` there first, so builds and bind mounts see it.
- A dev container is built from `build` (`dockerfile`, `context`, `args`, `target`) or taken from `image`, started as `litebrisk-dev-<project>` with the project mounted at `workspaceFolder` (default `/workspaces/<project>`), `containerEnv` and `runArgs`, kept running (`overrideCommand`), and `onCreateCommand`, `updateContentCommand` and `postCreateCommand` run once in it; `postStartCommand` runs each time it starts. With `dockerComposeFile` and `service`, the service is started with `docker compose up` (and `runServices`). Next time the same container is started again; after `devcontainer.json` changes it is recreated. Rebuild Dev Container: <name>, at the bottom of the list, builds the image again (with Docker's cache) and makes a new container; for a Compose-based one it runs `docker compose up --build --force-recreate`. The interpreter's project folder is the mounted one. Comments and trailing commas in `devcontainer.json` are fine. `postAttachCommand` runs each time Litebrisk IDE connects to it.
- Features (`"features"`) are installed on top of the image in a build of their own, one layer per Feature, as the Dev Containers CLI does: a Feature from a registry (`ghcr.io/devcontainers/features/node:1`) is downloaded with curl where the engine runs (with the login `docker login` stored there, from `config.json` or its credential helper, when the registry asks for one), a local one (`./my-feature`) is copied from next to `devcontainer.json`. Options reach its `install.sh` as variables (defaults from its `devcontainer-feature.json`), and its `containerEnv` goes into the image. Each installs after the Features its `dependsOn` and `installsAfter` name (a `dependsOn` Feature that the file does not list is added); otherwise they go in the order of `overrideFeatureInstallOrder`, then of the file. A Compose-based dev container gets them too: its service's image is built, the Features go on top, and the service runs that image. The image with the Features is kept and used again until the base image or the `features` change, or until Rebuild.
- `forwardPorts` (numbers) are open on `localhost` here while Litebrisk IDE runs, even for a server that listens only on the container's own `127.0.0.1`: a small relay in the container passes them on, published on `127.0.0.1` for this machine's engine and through an `ssh -L` tunnel for an engine on another machine.
- A Compose service is started with `docker compose up -d <service>` (project name: the folder's name) and stays up; stop it in Services or with `docker compose down`.
- A container you started yourself also works; it keeps running between runs.
- A Django, FastAPI or Flask server in a container on another machine is forwarded to the same port here, so the printed address opens, even though the server listens only inside the container (a small relay next to it opens the port to the ssh tunnel). For this machine's engine, publish the port from the container.

### uv and Poetry projects

- A project uses uv when it has `uv.lock` or a `[tool.uv]` table, and Poetry when it has `poetry.lock` or `[tool.poetry]`. uv and Poetry are looked up next to the project interpreter, on `PATH`, and in the folders of their official installers (`%USERPROFILE%\.local\bin`, `%APPDATA%\Python\Scripts`, `%APPDATA%\pypoetry`).
- Add Interpreter… starts with uv sync (creates or updates `.venv` from `pyproject.toml` and `uv.lock`) or poetry install (creates or updates the Poetry environment, running `poetry lock` first when the lock file is older than `pyproject.toml`). The environment becomes the project interpreter. Tools → Sync Python Environment does the same at any time.
- A Poetry environment that lives in Poetry's cache, outside the project, is found through `poetry env info` and shown as "Python 3.12 Poetry (myproject)".
- In Python Packages, when the interpreter is the project's own environment, Install, Uninstall and Upgrade go through the project manager, as in PyCharm: `uv add` / `uv remove` / `uv sync --upgrade-package`, or `poetry add` / `poetry remove` / `poetry update`. `pyproject.toml` and the lock file change with the environment. A development dependency (`[dependency-groups] dev`, `[tool.poetry.group.dev.dependencies]`) is removed from its own group. The toolbar shows "uv · pyproject.toml" or "Poetry · pyproject.toml".
- After `pyproject.toml` is saved with changed dependencies while the lock file is older, a balloon offers to lock and sync (uv sync, or poetry lock and install). Edits that do not affect the lock file, such as `[tool.ruff]` or the description, do not trigger it.

### Running

- `Ctrl+Shift+F10` runs the current file (or the one selected in Project). It creates a temporary configuration named after the file, as PyCharm does, and keeps the last 5. If the file already has a configuration, that one is used.
- `Shift+F10` runs the selected configuration. Current File means the file in the editor. The toolbar widget selects a configuration, `Alt+Shift+F10` selects and runs one. A selected temporary configuration has Save '…' Configuration, which makes it permanent.
- The environment matches PyCharm: `PYTHONUNBUFFERED=1`, `PYTHONIOENCODING=UTF-8`, the project root on `PYTHONPATH`, the venv first on `PATH`. All unsaved files are saved before a run.
- Run Anything (double `Ctrl`, Run → Run Anything, Find Action): `python x.py …`, `python -m mod …`, `pytest …` and `pip …` run with the project interpreter (pytest with a test tree). A configuration name runs that configuration. Anything else (`git status`, `echo %OS%`) runs in a shell with the project environment activated, as in Terminal. Each command gets its own Run tab, and Rerun repeats it. The first item shows the typed command and how it will run, then history and configurations. The project history (last 30) is in `.litebrisk-ide/run-anything.txt`. `Ctrl`, then `Ctrl+↑/↓` still clones the caret.

### Run configurations

- Kinds: script, module (`-m`), pytest, Unittests, Doctests, Compound, FastAPI, Flask, Django server, Django tests.
- Fields: target, parameters, interpreter options, working directory, environment variables, paths to `.env` files, interpreter (empty means the project interpreter), `-k` for pytest.
- Stored in `.litebrisk-ide/run.json`. On first open they are imported from PyCharm (`.idea/runConfigurations/*.xml`, `.run/*.run.xml` and `.idea/workspace.xml`): Python, pytest, Compound, FastAPI (`file` → `module:app`, `additionalOptions` → parameters), Flask Server (path or module plus `application`, `flaskDebug` → `FLASK_DEBUG=1`), Django Server (`host` / `port`, `runNoReload` → `--noreload`, extra options) and Django tests (`TARGET`, `OPTIONS`; `manage.py` from `PYCHARM_DJANGO_MANAGE_MODULE` or found in the project).
- Store as project file (the Project file checkbox): the configuration is also written to `.run/<name>.run.xml` in PyCharm's format, for committing to Git. Litebrisk IDE writes the file on save and deletes it when the box is cleared or the configuration is renamed or deleted. Files in `.run` take precedence over `run.json`, so a file changed or deleted by a teammate (after `git pull`) shows up in the list immediately. Files for other configuration types (JavaScript and so on) are left alone.
- Run/Debug Configurations dialog (Run → Edit Configurations…, the toolbar widget, `Alt+Shift+F10`, Find Action). The list is on the left: `+` or `Alt+Insert` opens Add New Configuration with templates, plus copy, remove and reorder buttons. The form is on the right, with the resulting command line below it. Environment is entered as `KEY=VALUE;KEY2=VALUE2`.
- Dialog keys: `Tab` / `↑↓` move between fields, `Alt+↑↓` between configurations, `Alt+Shift+↑↓` reorder, `Alt+Insert` add, `Ctrl+D` copy, `Alt+Delete` remove, `Enter` OK (saves `.litebrisk-ide/run.json`), `Esc` cancel. An empty or duplicate name or an empty script cannot be saved.
- `.env` files (Paths to .env files, separated by `;`, relative to the project, `$PROJECT_DIR$/…` or absolute; imported from PyCharm's `ENV_FILES`). Parsed like python-dotenv: `#` comments, `export`, single-quoted (literal) and double-quoted (`\n`, `\"`) values, multi-line values, `${VAR}` and `${VAR:-default}`. Applied for run and debug. The Environment field overrides them, and a later file overrides an earlier one. If a file is missing, the run does not start and the message names the file.
- Compound: a list of other configurations separated by `;`. Run starts them all at once, each in its own Run tab. Nested compounds expand, repeats and cycles are skipped, an unknown name cannot be saved. Imported from PyCharm (`CompoundRunConfigurationType`).
- Before launch (fields Before launch, run and Before launch, command): other configurations run first, one after another, each in its own tab, then a shell command (`cmd /C` on Windows) in the configuration's working directory and environment, so `pip` is the one from its venv. A non-zero exit code or Stop cancels the launch with a message. Applies to Run, Debug, Run with Coverage, Profile and Rerun. A Compound, the configuration itself or an unknown name cannot be saved. Imported from PyCharm's `RunConfigurationTask`.
- Configuration templates (Edit Configuration Templates, the gear above the list or the link below it): Python and pytest templates with interpreter options, working directory, environment, `.env` files, interpreter, When started, Multiple instances, and for Python also Python Console and Terminal. New configurations from `+` and temporary ones from `Ctrl+Shift+F10` start from the template of their kind (their own environment variables win). Existing configurations are not changed. Stored in `.litebrisk-ide/run.json` under `templates` (non-empty ones only). Imported from `default="true"` configurations in `workspace.xml`.
- When started: Show Run window (the default; the caret stays in the editor), Focus Run window, Show in Services, Don't show. Imported from `activateToolWindowBeforeRun` / `focusToolWindowBeforeRun`.
- Allow multiple instances (Multiple instances): without it, running a configuration that is still running asks Stop and Rerun (`Enter`) or Cancel (`Esc`). With it, a second tab opens next to the first. Imported from `allowRunningInParallel` (`singleton="false"` in older files).
- Run with Python Console (the Python Console checkbox, for scripts and modules; imported from `SHOW_COMMAND_LINE`): runs with `python -i`, so a `>>>` prompt with the script's variables stays in the Run window after it ends.
- Emulate terminal in output console (the Terminal checkbox; imported from `EMULATE_TERMINAL`): the process gets a pseudo-terminal (ConPTY) instead of pipes, so `isatty()` is true and colours, `\r` progress lines and `getpass` work. To keep ConPTY from dropping the last output of a process that exits quickly, the program runs as a child of an interpreter that waits for it, gives the console 0.3 s and exits with its code.

### Web frameworks

- FastAPI and Flask: the target is `module:app`. Litebrisk IDE runs `python -m uvicorn main:app …` (with `--factory` for a `create_app()` factory) or `python -m flask --app app run …`. Parameters are uvicorn or `flask run` options. The working directory defaults to the project root.
- A new configuration gets the first `app = FastAPI(...)` / `app = Flask(...)` (or `create_app` factory) found in the project. `Ctrl+Shift+F10` on a file with such an app and no `__main__` block creates a temporary "FastAPI (main)" or "Flask (app)" configuration.
- Django: the target is the path to `manage.py`. Litebrisk IDE runs `python manage.py runserver …` or `python manage.py test …`. Parameters are the address (`127.0.0.1:8001`) and runserver options, or test labels (`polls -v 2`). The working directory defaults to the folder of `manage.py`.
- `manage.py` is found automatically (up to three levels deep, skipping venvs and service folders, only files that mention django). The settings module it sets is added to the configuration's environment as `DJANGO_SETTINGS_MODULE=mysite.settings`, as PyCharm's Django settings do. `Ctrl+Shift+F10` on such a `manage.py` creates a temporary "Django server" configuration.
- If uvicorn, flask or Django is not installed in the venv, Litebrisk IDE shows a message instead of starting.
- `http://…` addresses in Run output are links that open in the browser (`0.0.0.0` is opened as `127.0.0.1`).

### Django, FastAPI and Flask code

- `Ctrl+B` or `Ctrl+Click` on a template name opens the template: `render(request, "polls/detail.html")`, `template_name = "..."`, `TemplateResponse`, `render_template`, and in templates `{% extends %}`, `{% include %}`, `{% import %}`, `{% from %}`. Templates are looked up in every `templates` folder of the project and in folders given as `Jinja2Templates(directory=...)` or `template_folder=`. When two folders have the file, the Find window lists both.
- On a URL name it opens the route: `reverse("polls:detail")`, `reverse_lazy`, `redirect("polls:index")`, `resolve_url`, `url_for("read_item")` and `{% url 'polls:detail' q.id %}`. Django namespaces come from `app_name` and `include(..., namespace=...)`; a name without the namespace also matches. Flask blueprint endpoints are `blueprint.function`.
- On `include("polls.urls")` it opens the URLconf; on `{% static 'css/site.css' %}` or `url_for('static', filename=...)` the file in a `static` folder.
- Go to Related Symbol (`Ctrl+Alt+Home`): in a template, the views that render it and the templates that extend or include it; in a view function or class, the templates it uses.
- Endpoints tool window (its stripe button appears in projects with routes; also Find Action → Endpoints): every route with its methods (ANY for Django), full path and name. Django routes follow `ROOT_URLCONF` and `include()`, FastAPI routes `APIRouter(prefix=...)` and `include_router(..., prefix=...)`, Flask routes `Blueprint(url_prefix=...)` and `register_blueprint`. `Enter` or a click opens the view. The list is rebuilt after a Python file or template is saved, or with ↻.
- Django and Jinja2 tags in `.html`, `.jinja` and `.j2` files are highlighted: `{% %}` and `{{ }}` with the tag name, strings, numbers and `|filters`, and `{# #}` comments.
- Limitations: routes are read from the source, not by importing the project, so URL patterns built in loops or by third-party routers (Django REST Framework's `DefaultRouter`) are not listed. No completion of template, URL or static names yet, and no code insight for template variables.

### npm and Node.js

- Compose files (`compose.yaml`, `docker-compose.yml`, `compose.prod.yaml`, …) show ▶ on `services:` (Up All Services) and on each service (Up 'web'), and a Dockerfile (`Dockerfile`, `Dockerfile.dev`, `app.dockerfile`) on its first `FROM` (Build Image). The menu lists the Docker engines from Services; the command (`docker compose -p <project> up -d [service]`, `docker build -t <project>[-<suffix>]:latest` with the Dockerfile's folder as context) runs in a Run tab, after the project is uploaded to `~/litebrisk-projects/<project>` for an engine on another machine.
- `package.json` shows ▶ next to each script. Run starts it through the project's package manager: pnpm, yarn or bun when `packageManager` or a lock file (`pnpm-lock.yaml`, `yarn.lock`, `bun.lock`, `package-lock.json`) says so, else npm. The tool is taken from PATH; Package manager in the configuration overrides it.
- `Ctrl+Shift+F10` on a `.js`, `.mjs`, `.cjs` or `.ts` file runs it with node. TypeScript runs through the project's `tsx` when `node_modules/.bin` has it, else with node's own type stripping (Node 22.18 and later).
- npm and Node.js configurations take arguments, the working directory (default: the `package.json` or script folder), environment variables, `.env` files, Before launch steps and Node options. The nearest `node_modules/.bin` folders go on PATH, and `FORCE_COLOR=1` keeps colours in the Run window.
- With Store as project file they are written in WebStorm's format (`js.build_tools.npm`, `NodeJSConfigurationType`). Debug, coverage and profiling are Python only for now and say so.
- Nothing from Node ships with Litebrisk IDE: without Node.js installed, the run says where to get it.

### Run tool window

- Run (`Alt+4`) has one tab per run. The first line is the command as typed by hand (`python app/main.py --x`; Copy command line gives the full one), the last is "Process finished with exit code N in 0.36 s" with a green ✓ or red ✗. stderr is red. Input for `input()` is typed directly in the window (in green) and sent on `Enter`.
- At most five tabs: a new run closes the oldest finished tab. Running and pinned tabs are kept. Running the same configuration again reuses its tab.
- Pin Tab: a pinned tab is not replaced by the next run of the same configuration, which opens a new tab instead. Rerun from a pinned tab reruns in it.
- Toggle Auto-test (toolbar, on test runs: pytest, unittest, doctest, Vitest, Jest): while it is on, saving any file of the project runs the tab's tests again about 1 s after the last save. A run still going is stopped and started over. The button stays highlighted while it is on. It belongs to the tab: closing the tab ends it, and it is not kept after a restart. Saves made by a Rerun do not start a second run.
- Toolbar: `Ctrl+F5` Rerun, `Ctrl+F2` Stop (stops the whole process tree), Soft-Wrap, Scroll to End (scrolling up turns it off, scrolling to the bottom turns it on), Clear All, Copy command line, Open in Terminal. Soft-Wrap and Scroll to End are saved per configuration in `.litebrisk-ide/run-console.json`.
- Open in Terminal opens a new project terminal tab and runs the same command there: change to the working directory, set the configuration's environment variables (`$env:K='V'`; `PATH` and the venv come from the terminal itself), then the interpreter with its arguments, all quoted for PowerShell (POSIX shell on Linux and macOS).
- Stop ends the tab with "Process terminated" rather than the exit code Windows reports for a killed process.
- Traceback links (`File "…", line N`), `file.py:N` and `file.py:N:M` are clickable and open the file at that line and column.
- ANSI colours: 16 colours, 256-colour palette (`38;5;N`) and truecolor (`38;2;R;G;B`). OSC 8 hyperlinks (written by rich, pytest and others) are underlined: `file://…` opens in the editor (with `#L12`, at line 12), others in the browser.
- Search in output (`Ctrl+F` in the Run console): all matches highlighted, the current one brighter, a counter ("3/12"). `Enter` / `Shift+Enter` (or `F3` / `Shift+F3`, `↓` / `↑`) move between matches, scrolling to them (horizontally too when Soft-Wrap is off). `Alt+C` Match Case. Filter shows only matching lines (clicking a line shows the full output at that line). `Esc` closes. A single-line selection becomes the query. A match split by Soft-Wrap is found and highlighted on both parts. The search updates as output arrives (at most every 300 ms during a flood). Clicking in the console returns input to the process.
- Each tab keeps the last 20,000 lines of output.
- Heavy output (a `for` loop printing tens of thousands of lines a second) does not freeze the window: the console redraws at most once a frame and the parser yields every 32 KB, so typing in the editor stays responsive. "Process finished" arrives after all output.
- As in PyCharm without Emulate terminal, the process runs through pipes: no output is lost on exit and stdout and stderr lines are not mixed internally (ordering between the two streams can occasionally differ, as in PyCharm).

### Services

- Services (`Alt+8`), like PyCharm's Run Dashboard. The tree on the left has a "Run · N running" node with all Run tabs (status, name, "running" or "exit code N · 1.2 s", pytest totals) and Rerun and Stop buttons on each row, and a Database node with database consoles. The right side shows the selected run's console (the whole Run panel) or query results.
- `↑↓` select, `Delete` stops, `Esc` returns to the editor. Rerun from Services stays in Services.

### HTTP Client

- `.http` and `.rest` files are highlighted: methods, URLs, headers, bodies (JSON keys, strings and numbers), `###` separators, `#` and `//` comments, `{{variables}}` and `# @name` tags.
- Each request has ▶ in the gutter, which sends it at once; `Ctrl+Shift+F10` sends the request at the caret. Requests are separated by `###`. Run All Requests in the bar above the editor (also Find Action) sends them one after another.
- Variables: `@name = value` lines in the file (for the requests below them), and environments from `http-client.env.json` and `http-client.private.env.json` next to the file, in PyCharm's format (a `$shared` environment applies to all). The environment is picked in the bar above the editor and kept per file in `.litebrisk-ide/http-client.json`. The menu also opens or creates the environment files. `{{$uuid}}`, `{{$timestamp}}`, `{{$isoTimestamp}}` and `{{$randomInt}}` are generated. A request with a variable that has no value is not sent, and the response row names the variable.
- Bodies can be written inline or read from a file with `< ./body.json`. `# @no-redirect`, `# @timeout 5` and `# @connection-timeout 2` (seconds) work as in PyCharm. Redirects are followed (up to 10), gzip and deflate are decoded.
- Requests are sent on a background thread. Each one gets a row under HTTP Client in Services with its status and time; the right side shows the status line, time, size and the request, a Body tab (JSON pretty-printed and highlighted, HTML, XML and text as they are) and a Headers tab with the response and request headers, plus Copy, Rerun and, while it waits, Cancel. `Delete` on the row cancels too.
- The last 50 responses are saved in `.litebrisk-ide/http-responses` of the project and listed again after a restart.
- Endpoints: right-click a route → Generate HTTP Request appends a request for it to `requests.http` in the project root (path parameters become `{{variables}}`) and opens it there.
- Nothing of this is loaded until an `.http` file is opened.
- Limitations: HTTP/1.1 only (no HTTP/2), no proxy settings, no cookie jar between requests, and response handler scripts (`> {% %}`) and `>>` output redirects are ignored. Bodies over 64 MB are cut, and saved responses keep at most 4 MB of body. No WebSocket or gRPC requests.

### Docker

- Services has a Docker node for each engine Litebrisk IDE can reach without starting anything: `DOCKER_HOST`, Docker Desktop's or Podman's pipe when it is already running, a Unix socket on Linux, and engines on other machines over SSH (`ssh://host`, the same as `docker -H ssh://host`). Litebrisk IDE talks the Engine API itself, so no `docker` CLI is needed on this machine; for SSH the host needs `docker` and the user must be allowed to use it.
- Add one with `+` on the Docker group (Add Docker Connection): the local engines found, the hosts from `~/.ssh/config`, or a typed `ssh://user@host`. Saved in `docker.json` in Litebrisk IDE's settings folder; Remove Connection on the engine forgets it.
- The engine node shows its version, system, CPUs, memory and counts. Under it: containers (running first, with image and compose project) and an Images group.
- A container shows its log (live, starting from the last 1000 lines), image, short id, ports and Compose project. Toolbar: Start, Stop, Restart, Terminal (a shell inside the container in a Terminal tab: `docker exec -it … bash`, falling back to `sh`), Inspect (the full JSON; again for the log), and Remove (stopped containers, after a confirmation).
- An image shows its tags, id, size and age, and can be removed.
- Lists refresh every 10 seconds while Services is open, and at once after an action.

### Coverage and profiling

- Run with Coverage (Run → Run with Coverage, Find Action): the selected configuration or current file (script, module, pytest) runs under `coverage run`, with data in `.litebrisk-ide/coverage.data`. If coverage.py is not installed, a notification offers to install it.
- The Coverage tool window lists project files with the percentage of covered lines and a bar, with the total on top. `Enter` or double click opens the file at the first uncovered line. Rerun and clear buttons.
- In the editor, executed lines get a green bar in the gutter and missed lines a red one. Marks in a file disappear once it is edited.
- Profile (Run → Profile, Find Action): runs under cProfile (`.litebrisk-ide/profile.pstats`), then opens the Profiler tool window with a table of functions: Name (`function (file:line)`, builtins in grey), Call Count (`total/primitive` for recursion), Own Time and Time in milliseconds. Click a header to sort, click again to reverse (default is Own Time, descending). Double click or `Enter` opens the function in the editor.

### Plots

- `plt.show()` in a script you run or debug puts its matplotlib figures into the Plots tool window (right side, under Database) instead of opening windows, as PyCharm's "Show plots in tool window". The window opens on the newest plot; the others are thumbnails below it.
- Arrows or the ‹ › buttons switch plots, `Delete` removes one, `Ctrl+C` copies it as an image. Buttons on top: Save As (PNG), Copy, Delete, Delete All.
- How: Litebrisk IDE sets `MPLBACKEND=module://litebrisk_mpl` and puts a small backend module last on `PYTHONPATH`. Its `show()` saves the figures as PNG files into a temporary folder and closes them. Litebrisk IDE reads the folder once a second while a run or debug session is alive, and once after it ends; a run that does not use matplotlib costs nothing.
- A configuration that sets its own `MPLBACKEND` keeps it. Settings → Tools → Python Plots → Show plots in tool window turns it off. Plots from the Python Console, and interactive figures (zoom, pan), are not supported. The plots of the last session are gone when the project is opened again.

## Debug

- Uses debugpy from the project interpreter, or the bundled copy if the interpreter has none (`lib\debugpy` in the portable build, `vendor\debugpy-lib` for a source build, see [building.md](building.md)). Nothing needs to be installed in the project.
- `Shift+F9` debugs the selected configuration, `Ctrl+Shift+F9` the current file. A test file, folder or single test (caret inside `test_…`, target `file::test`) is debugged through `python -m pytest`, and breakpoints in tests work. Configurations are shared with Run.
- `F8` Step Over, `F7` Step Into, `Shift+F8` Step Out, `F9` Resume, `Alt+F9` Run to Cursor, `Ctrl+F2` Stop. `Alt+Shift+F8` Force Step Over and `Ctrl+Alt+F9` Force Run to Cursor ignore breakpoints until the next stop. `Alt+Shift+F7` Step Into My Code is the same as `F7`: debugpy runs with justMyCode, so stepping never enters library code (and breakpoints in library files do not stop). The Debug toolbar also has Rerun Debug Session and Pause Program. Stop works while debugpy is still starting.
- When stopped, the line is highlighted and the Debug tool window (`Alt+5`) shows frames (click to switch) and variables, with lists, dicts and objects expandable.
- Threads: with more than one thread, a Thread selector appears above Frames (MainThread, Worker, …). The selected thread shows its own stack and variables, and steps and Resume apply to it.
- Inline values: while stopped, the lines of the current function from `def` to the stop line show `name: value` for the variables they use, in grey italics.
- Return values: after Step Over or Step Out, the top of Locals shows what the call returned, e.g. `↩ add() = 12`.
- `Shift+F7` Smart Step Into: if the line has several calls (`a(b(3))`), a popup lists them (from debugpy's `stepInTargets`) and steps into the chosen one. With a single call it steps in directly.
- Jump to Cursor (Set Next Statement): from the editor context menu or Find Action, or by dragging the execution arrow in the gutter. Execution moves to the caret line without running the lines in between. Only within the current function (debugpy `gotoTargets` / `goto`); otherwise a message is shown and the program stays put.
- Attach to Process… (`Ctrl+Alt+F5` or Find Action): lists running Python processes (pid, script or `-m module`, command line; debugpy's own processes hidden). `Enter` or click attaches (`debugpy --pid` through the adapter, also on Windows). Stop detaches and leaves the process running. Rerun attaches to the same process while it is alive, otherwise asks for another.
- Hover over a variable (or `obj.attr`) while stopped to see its value, e.g. `items = {list} [1, 2, 3, 4]`, with the first 30 elements. If it is not a value (a module, an unknown name), normal documentation is shown.
- Watches, above the variables: `Insert` or + Watch adds an expression, `F2` or double click edits, `Delete` removes. Add to Watches (Find Action) takes the selection or the word at the caret. Watches are evaluated at every stop in the selected frame and saved per project.
- `F2` or double click on a variable is Set Value. `Ctrl+C` is Copy Value (the full value, not the truncated repr). Arrow keys move through the tree, `→` / `←` expand and collapse.
- Variable context menu: View as DataFrame / View as Array, Set Value…, Copy Value, Copy as Expression (e.g. `df['a'][0]`, from debugpy), View Value (the full value in an editor tab, for long strings), Add to Watches / Remove Watch.
- View as DataFrame / View as Array, for pandas DataFrame and Series and numpy arrays: the table opens in a tab. Column headers show the dtype on hover. Click a header to sort ascending, descending or not at all. Filter takes a pandas expression (`price > 2 and city == 'Kyiv'`, evaluated like `df.eval`) or, for arrays, an expression in `x` (`x[:, 0] > 3`). Format takes e.g. `%.3f` for floats. `Ctrl+C` copies the selected row. Rows load in pages of 200 through debugpy's evaluate, so a million-row frame opens in about 0.1 s and sorts in about 0.3 s. Open tables reload at every stop and are marked stale after Resume and at the end of the session. Arrays with more than two dimensions are shown as 2-D.
- On an uncaught exception the debugger stops, the Debugger tab shows a red Exception header with the type and message, and the traceback is printed in Console.
- `Alt+F8` Evaluate Expression: the Console tab has a `>>>` prompt. `↑/↓` browse history, which persists between sessions. `Tab` completes from debugpy in the selected frame (one match is inserted, several open a list that narrows as you type). The expression is prefilled from the selection or the word at the caret. Console also shows program output, with clickable `File "x.py", line N` and `x.py:N` links as in Run.

### Breakpoints

- `Ctrl+F8` or a click on a line number toggles a breakpoint. Right click on a breakpoint sets a condition (`i == 3`), or turns what was typed into a log message (Log instead of stopping); conditional breakpoints are drawn with a hole.
- Logpoints: a breakpoint with a log message prints it to the Debug console and does not stop, `{expr}` replaced by its value (`i={i}`). It is drawn amber.
- Hit count: `5` stops on the 5th hit only, `>= 5` from the 5th on, `% 5` on every 5th.
- `Ctrl+Shift+F8` (or the breakpoint button on the Debug toolbar) opens Breakpoints: all breakpoints with an enabled checkbox (a disabled one stays as a grey ring and does not stop), the condition, hit count and log message editable in place (`Tab` moves between them), `Delete` to remove, `Enter` or double click to go to the line.
- Python Exception Breakpoints in the same window: On raised exceptions (stop even on caught exceptions) and On uncaught exceptions, saved per project.
- + Exception (or `Insert`) adds a breakpoint on an exception class: a builtin like `ValueError` or a full importable name like `mypkg.errors.MyError` (subclasses included), with On raise (even if caught) and On termination (uncaught).
- Mute Breakpoints (Debug toolbar) silences all breakpoints, including exception breakpoints: they turn grey and are not sent to debugpy. Click again to restore.
- Breakpoints move with edits and persist between sessions. A hollow circle means the debugger cannot stop on that line.
- Limitations: debugpy cannot find an exception class declared in the script being run. Compound configurations cannot be debugged; the message suggests debugging the configurations one by one.

### Debugging in the browser

- A JavaScript Debug configuration (Run > Edit Configurations > + JavaScript Debug) debugs a page in Chrome or Edge, as PyCharm's does: URL is the page (usually the dev server's, `http://localhost:5173`), Browser is empty for Chrome, else Edge, or the path of another Chromium browser. Run and Debug both start it. The dev server is started separately, by hand or as the configuration's Before launch step.
- The browser starts with its own temporary profile (removed afterwards), next to the one you use, with its DevTools port open to Litebrisk IDE only. Nothing is downloaded.
- Breakpoints set in the editor work in the original files: Vite's and webpack's source maps (inline or as `.map` files) take them to the code the browser runs, also for code that runs while the page loads. Files the server serves as they are (`/src/main.js`) need no map.
- When stopped, the Debug window shows the frames at their original files and lines, the scopes (Locals, Closure, Block, Globals) with objects and arrays expandable, and Evaluate and Watches run in the selected frame. `F8`, `F7`, `Shift+F8`, `F9` and Pause work as for Python; conditional breakpoints too. The exception breakpoints pause on uncaught exceptions, or on every one when raised exceptions are on.
- `console.log` and errors from the page appear in the Debug console. Closing the browser ends the session; Stop closes the browser.
- Not yet: attaching to a browser that is already running, debugging a Node.js program outside its tests (Vitest and Jest tests can be debugged, see below) and Set Value.

## Testing

### pytest

- `Ctrl+Shift+F10` in a test file (`test_*.py`, `*_test.py`) runs pytest: with the caret in a test, only that test ("pytest for test_x.TestA.test_b"); in a `Test…` class, the class; otherwise the whole file ("pytest in test_x.py"). On a folder in Project, all tests in it ("pytest in tests").
- Run marks in the gutter of Python files, in their own column right of the line numbers, separate from breakpoints: `if __name__ == "__main__":`, `def main` (when there is no `__main__` block), and in test files `test*` functions, `Test*` classes and their `test*` methods. A click opens Run '…' / Debug '…' for the script or for pytest on that node (`file::Class::test`).
- After a test run, the mark shows the result: a green check for passed, a red cross for failed (a class shows its worst test; parametrized variants count as one test). The menu of a parametrized test then lists each parameter set ("Run ✓ test_x[1]", "Run ✗ test_x[2]").
- pytest configurations (target, `-k`, parameters) are stored in `.litebrisk-ide/run.json` and imported from PyCharm (`py.test`, target as path or module name).
- The Run tab is split into a test tree on the left (module → class → test, with status and time, updated during the run) and the console on the right. A summary line: "Tests failed: 1, passed: 3, ignored: 1 of 5 tests – 6 ms".
- A selected test shows its captured output and error, with clickable `file.py:N` links. The root shows the full pytest output.
- When the run ends, the first failed test is selected. Double click, `Enter` or `F4` opens the test source. `←/→` collapse and expand.
- Parametrized tests (`@pytest.mark.parametrize`): the tree has a `test_x` node with parameter sets `[1]`, `[a-b]` and so on below it. The selected or hovered node has a run button; it and `Ctrl+Shift+F10` in the tree run that node (test, parameter set, class or file) as a temporary configuration.
- Rerun Failed Tests reruns only the failed ones.
- Toolbar above the tree: Show Passed and Show Ignored (hide passed / skipped), Sort by Duration (slowest first), Rerun Failed Tests First (the next run starts with the tests that failed last time; the plugin changes the order, the set of tests stays the same).
- Test History: the last 10 runs of each configuration (`.litebrisk-ide/test-history`). Selecting one opens the saved tree and output in a pinned tab.
- Export Test Results: an HTML report (summary, tree with status and time, errors and output of failed tests) in `.litebrisk-ide/test-results/<name>.html`, opened in the browser.
- Fixtures: `Ctrl+B` on a test's parameter (or on a name in `@pytest.mark.usefixtures("…")`) goes to the fixture, in the test file or the nearest `conftest.py` above it. On a fixture's name, `Ctrl+B` or `Alt+F7` lists the tests and fixtures that ask for it: in its own file, or under the folder of its `conftest.py`. Completion in a test's parameter list offers the fixtures it can use, then pytest's built-in ones. Fixtures from plugins are not known.
- The command is a plain `python -m pytest …`. Progress is reported by a small plugin loaded through `PYTEST_PLUGINS`; nothing is written into the project. If pytest is missing from the venv, Litebrisk IDE says so before running.

### unittest and doctest

- Configuration kinds Unittests (`python -m unittest`; a folder means `discover`, a file, class or test uses dotted names) and Doctests (`python -m doctest`; `file.py::name` runs one example).
- The test tree, gutter results, Rerun Failed and history work as for pytest. Progress is reported by Litebrisk IDE's own runner; the command shown in the header is the usual one. `subTest`, `setUpClass` errors and modules that fail to import show up in the tree.
- Imported from PyCharm (`tests` / `Unittests` and `tests` / `Doctests`).
- Default test runner (in Edit Configuration Templates): what `Ctrl+Shift+F10` and gutter marks use. Autodetect (pytest if installed in the interpreter, otherwise unittest), pytest or Unittests. Stored in `.litebrisk-ide/run.json` as `testRunner`, imported from `PROJECT_TEST_RUNNER` in the `.iml` file.

### Vitest and Jest

- JavaScript and TypeScript tests run with the project's own Vitest or Jest, as PyCharm's Vitest and Jest configurations do. The runner comes from the package the test file is in (or a workspace root above it): a `vitest.config.*` or `jest.config.*`, a `vitest` / `jest` dependency, the `jest` key of `package.json` or a script that calls one; otherwise one installed in its `node_modules`. Vitest wins when a package has both. Nothing is downloaded: without the package in `node_modules`, Litebrisk IDE says to run `npm install`.
- Test files are `*.test.*` and `*.spec.*` (`.js`, `.jsx`, `.ts`, `.tsx`, `.mjs`, `.cjs`, `.mts`, `.cts`) and JS / TS files in a `__tests__` folder.
- Run marks in the gutter on `describe`, `test` and `it` blocks (with `.only`, `.skip`, `.each`, `.concurrent` and the like), nested as the blocks are. A click opens Run / Debug for that block; the block's name goes to the runner's `-t`, with `.each` placeholders (`%i`, `$a`) matching any case. After a run the marks show the results, as for pytest.
- `Ctrl+Shift+F10` in a test file runs the block at the caret, or the whole file outside any block; on a test file in Project, the file.
- Configuration kinds Vitest and Jest (Run > Edit Configurations): Tests is a folder, a file or `file::describe::test` (empty: everything), with the runner's options, node options, working directory (default: the folder of the package that has the runner), environment and the node interpreter (default: node on PATH). The command runs the runner's script with node: `node node_modules/vitest/vitest.mjs run …`, `node node_modules/jest/bin/jest.js …`. Saved as WebStorm's `JavaScriptTestRunnerVitest` / `JavaScriptTestRunnerJest` when stored as a project file.
- Results go to the same test tree as pytest's: file → describe → test, with status and time, the failure (message, diff and a stack with clickable `file:line` links) and, for Vitest, each test's console output. Double click, `Enter` or `F4` opens the test's line. Rerun Failed Tests, Show Passed / Ignored, Sort by Duration, the Test History and Export Test Results work as for pytest. Tests that `-t` leaves out are not listed.
- Progress comes from a small reporter Litebrisk IDE adds next to the runner's default one (`--reporter` for Vitest 1 to 5, `--reporters` for Jest 27 and later); nothing is written into the project.
- Debug runs the tests under the Node.js inspector and uses the same Debug window as browser debugging: breakpoints in test files and in the code they test (TypeScript through the runner's source maps), frames, variables, Evaluate, Watches and stepping. Jest runs in one process (`--runInBand`); Vitest opens the inspector in its test worker (`--inspect-brk`, one file at a time). The runner's output goes to the Debug console, and the session ends when the tests are done.

## Python console and packages

- Python Console (Tools → Python Console) is a REPL in the project interpreter. `Enter` runs a complete statement. For an incomplete one (`def f():`, `for …:`) it adds an indented line, and an empty line ends the block. `Shift+Enter` inserts a new line. `↑/↓` on the first / last line browse history.
- The value of the last expression is printed. Executed commands in the history are highlighted as Python. Tracebacks do not include the console's own frames. `input()` asks in the same field.
- Variables are listed on the right (`name = {type: len} value`) and refresh after each command.
- `Ctrl+C` or Stop while a command runs interrupts it (KeyboardInterrupt, also in `time.sleep()` and `input()`); the session and its variables stay. If the command does not stop within 1.5 s, the process is killed. Stop with no command running ends the console, Rerun restarts it, Clear clears the output.
- Project files named like standard library modules (`types.py`) do not break the console.
- Python Packages lists the packages of the project interpreter with versions (`pip list`, or `uv pip` if the environment has no pip), with a name filter.
- Install takes a name and an optional version (`2.31` becomes `==2.31`, `>=2,<3` is used as is). `Enter` in the field also installs. Uninstall (or `Delete` in the list) asks for confirmation.
- pip runs in the background. Operations are queued and run one at a time. A package row shows a spinner and "Installing…", "Uninstalling…", "Upgrading…" or "Queued", and a package being installed is shown above the list. The result goes to the status bar and a notification, then the list reloads.
- Upgrade: after the list loads, `pip list --outdated` runs in the background. Outdated packages show "1.0 → 1.2" and an Upgrade button (on the hovered or selected row, and in the toolbar).
- PyPI suggestions: while typing a package name, matching PyPI names appear below (exact match first, then prefix, then substring). The name list (about a million names) is downloaded by the project interpreter from PyPI's Simple API on first use and cached for a day (`pypi-names-v2.txt` in the settings folder). It is not kept in memory: each query reads the file in 1 MB chunks in the background, and a stale query is cancelled by a newer one. `LITEBRISK_IDE_PYPI_INDEX` sets a different index or file.

## Version control (Git)

- Git is used through the installed `git`, so credential helpers, hooks and LFS work. All calls run in the background.
- The status is read again after saves, file operations, Git operations, changes in expanded folders of the Project view and on returning to the window. Calls within 200 ms make one `git status`. While another application is in front, nothing is read; returning reads it once.
- Gutter change marks against `HEAD` (added, modified, deleted), including unsaved text. A click on a mark opens a popup with the lines as they are in `HEAD` (changed words marked) and Previous / Next Change, Rollback Lines, Show Diff and Copy. `Ctrl+Alt+Z` with the caret in a change rolls back just those lines.
- File colours by status in the tree and on tabs: modified blue, new green, unversioned red.
- Commit (`Alt+0`, `Ctrl+K`): Changes and Unversioned Files with checkboxes, the message, Amend, Commit (`Ctrl+Enter`) and Commit and Push (`Ctrl+Alt+K`: commit, then the Push dialog). Exactly the checked files are committed. `↑/↓`, `Space`, `F4`, `Ctrl+D` or double click shows the diff. Create Git Repository… appears if the project is not under Git yet.
- Partial commit: in the diff of a modified or new file, each change block has a checkbox in the strip between the two sides. An unchecked block stays out of the commit, and the file's checkbox shows `−`. With the pointer over the strip, every line of a block gets its own small checkbox (removed lines on the left, added lines on the right), so a block can go in only in part; a partly chosen block shows `−` and keeps its line boxes visible. The file is committed as `HEAD` plus the chosen changes, through a temporary index: the working tree keeps every change, other staged files stay staged, and what was left out shows up as a local change afterwards. Open files are saved first, and a file that cannot be saved stops the commit. Commit, Commit and Push and Amend all work this way. Clicking the file's checkbox makes it whole again.
  - Limitations: a deleted or renamed file is committed whole (its diff has no checkboxes); a binary file is always committed whole; a file that is not UTF-8 can only be committed whole or not at all. Choices are tied to the text of each change: editing a change in the diff resets its choice, and if the file was changed elsewhere after choosing, the commit stops and asks to check the diff again.
- Before Commit checks: the gear next to Amend shows the options, kept per project in `.litebrisk-ide/commit.json`. Reformat code (`ruff format`) and Optimize imports (as `Ctrl+Alt+O`) change the committed Python files before the commit, open ones in their editors (one undo step each). Analyze code runs `ruff check` on the committed Python files; if it finds problems, the Commit window says how many and offers Review (the commit is cancelled and the problems go to the Problems window's Project tab), Commit Anyway and Cancel. Run tests starts the chosen run configuration in the Run window and waits for it: a non-zero exit, failed tests or Stop ask the same way (Review shows the Run window). The checks run in the background one after another, the Commit window shows which one is running, and Cancel stops waiting. Without ruff, the ruff checks are skipped with a notification.
  - Limitations: Reformat code and Optimize imports skip partly committed files, since changing them would change what was chosen. Cancel does not stop a test run that already started. Compound and JavaScript Debug configurations cannot be chosen for Run tests.
- Diff (`Ctrl+D`): side by side in a separate tab. `F7` / `Shift+F7` next / previous difference, `F4` jumps to the source.
- Git log (`Alt+9`): branches (click goes to the commit, double click checks out), commit graph (the checked-out commit is a ring), branch and tag labels (a branch and its remote twin on the same commit share one, "origin & main"; more than two fold into "+N"; the tooltip has the full names), commit details with the file list and a diff on double click. Right click on a commit: Copy Revision Number, Cherry-Pick, Checkout Revision, Reset Current Branch to Here… (Soft, Mixed, Hard, Keep), Revert Commit, Undo Commit (the last commit). Right click on a file of a commit: Show Diff, Show Diff with Working Tree, Open.
- Large repositories: when the log has 2,000 commits or more and the repository's commit-graph (`.git/objects/info/commit-graph` or `commit-graphs/`) is missing or does not include a branch tip, Litebrisk IDE writes it once per session in the background (`git commit-graph write --reachable --split --changed-paths`, as `git maintenance` does). git reads it for parents and commit times instead of parsing each commit, and the changed-path Bloom filters speed up the Paths filter. On a 200,000-commit repository the log opens in 0.36 s instead of 1.1 s, and a Paths filter takes 2 s instead of 5 s. The first write takes about 8 s there. Later writes add a layer for new commits only. `git config core.commitGraph false` turns it off.
- Git log filters in the header: text (message, case-insensitive, or hash prefix; the log rebuilds after 250 ms, `Enter` moves to the list, `Esc` clears), Branch and User. A reset button clears all. The graph is built from the filtered list.
- Branches (`` Ctrl+Shift+` `` or click the branch in the toolbar): search, `Enter` checks out (a remote branch gets a tracking branch), New Branch…. `→` on a branch (or right click in Git log) opens its actions: Checkout, Merge into Current (a conflict opens Conflicts), Show in Log (filters the log by that branch), Delete. A merged branch is deleted at once, an unmerged one only after confirming Force Delete, which shows how many commits will be lost. The current branch cannot be deleted.
- Push (`Ctrl+Shift+K`): the Push Commits dialog lists outgoing commits of the current branch and the files of the selected one (double click for the diff). `Enter` pushes. A branch without an upstream is published and the upstream is set. Without a remote, Litebrisk IDE explains how to add one.
- Update Project (`Ctrl+T`, pull with merge) reports how many commits and files arrived. Fetch (in VCS Operations) reports how many incoming commits the upstream has.
- Rollback (`Ctrl+Alt+Z`, with confirmation). In the Commit window it rolls back the checked files, or the selected one if none is checked.
- VCS Operations popup: `` Alt+` ``. Items are grouped as in PyCharm and numbered; `1`–`9` run an item at once.
- Compare with Branch… (VCS Operations, or Git: Compare with Branch… in a file's context menu): the file in the chosen branch against the local version, including unsaved edits. Compare with Local in Show History compares the selected commit with the local version.
- Annotate with Git Blame (VCS Operations or right click on the gutter): author and date for each line, shaded lighter for older changes. The tooltip shows hash, author and message, and a click opens that commit's diff. Unsaved lines have no annotation. The column is recomputed after save, commit and checkout.
- Conflicts opens by itself when a merge, pull or rebase stops on conflicts (or via Resolve Conflicts in VCS Operations): Accept Yours, Accept Theirs and Merge…. Merge… is a three-pane dialog (yours, result, theirs) with non-conflicting changes already merged. `»` and `«` take a side (again to append the other side), `×` keeps the base, `↑/↓` and `F7` move between changes, `Alt+→` / `Alt+←`, `Ctrl+Enter` Apply (writes the file and runs `git add`).
- Interactively Rebase from Here… (right click on a commit in the Git log): the commits from that one to `HEAD`, oldest at the top, as in PyCharm. Each gets an action: Pick, Reword, Edit, Squash, Fixup or Drop (the toolbar buttons, or `P`, `R`, `E`, `S`, `F`, `D` / `Delete`). `Alt+↑/↓` or ↑ Up / ↓ Down reorder them. Reword, and a commit with Squash rows under it, show a message editor below the list (`Tab` goes there and back): Squash starts with the messages combined, Fixup keeps the first one. Start Rebasing (`Ctrl+Enter`) runs `git rebase -i` with the prepared list; git needs no editor. A range that contains merge commits is refused. Pushed commits are marked and the dialog warns that the branch will need a force push. With uncommitted changes the button reads Stash and Rebase: they are stashed before and put back after (`--autostash`).
- While a rebase is stopped (conflicts, an Edit, a failed step) the branch widget reads "Rebasing main 2/5", and VCS Operations starts with Continue Rebase, Skip Commit and Abort Rebase (also in the Git menu). Conflicts opens by itself; after the last file is resolved, the notification says to continue. An Edit stop leaves the repository mid-rebase: amend the commit (Amend in the Commit window), then Continue Rebase. New messages are applied by `exec git commit --amend` lines in the rebase's todo list, so `git rebase --continue` in a terminal works too.
- Get from Version Control… (File menu, Find Action, or the link on the empty editor area): a URL and a directory. The directory follows the URL (`<folder>\<repository name>`) until you type one; the folder defaults to where the recent projects are, and Browse… picks another with Litebrisk IDE's folder picker. If the GitHub CLI is signed in (`gh auth login`), your repositories (`gh repo list`, up to 200) are listed with a filter: a click puts the URL in, a double click clones. `git clone --progress` runs in the background with its phase and percentage, and Cancel stops it and removes the half-made folder. A folder that exists and is not empty is refused before git starts. Authentication errors say to sign in first; the credential manager may show its own window. After the clone, Litebrisk IDE asks This Window / New Window.
- Limitations of these two: the rebase does not keep merge commits (no `--rebase-merges`), and lines such as `update-ref` that git may add to the todo list are left out. The GitHub list shows only repositories of your own account, not of organizations.
- Stash Changes…: a message and Include untracked files (`Alt+U`). Open files are saved first. Unstash Changes…: the stash list with Apply, Pop and Drop (`Enter`, `Shift+Enter`, `Delete`) and the files of the selected stash; clicking a file shows its diff against the commit the stash was made on. A conflict on apply opens Conflicts.
- Show History (VCS Operations, or Git: Show History in the context menu of a file in the tree or editor): the file's commits, following renames, with the selected commit's patch on the right. `Enter`, `Ctrl+D` or double click opens the full diff. With a selection in the editor, Show History for Selection lists only the commits that changed those lines (`git log -L`).
- Success and error notifications. After operations, open files are reloaded from disk; unsaved edits are left alone.

### GitHub pull requests

- Pull Requests tool window, as in PyCharm. Open it from Git › View Pull Requests, View › Tool Windows, or the stripe button (shown when a remote is on github.com). It works through the GitHub CLI (`gh`), so `gh auth login` is the only sign-in and Litebrisk IDE stores no token. Without `gh`, the window says how to install it. `LITEBRISK_IDE_GH` points to another `gh`.
- The list on the left shows Open, Merged, Closed or All (the 100 most recently updated). Each row has the number, title, author and last update. `↑/↓` move through it, `Esc` returns to the editor, and ↻ reads it again.
- On the right is the selected pull request. Its header has the state, the review decision and the branches. Checkout puts its branch in the working tree (`gh pr checkout`), and ↗ opens it on GitHub. It has three tabs:
  - Overview: the description, then the conversation (comments and reviews with their verdicts) in time order, then the review comment threads with their file and line.
  - Files: changed files with `+`/`−` counts. The selected file's diff has review comments under the lines they are on; outdated ones come at the end.
  - Checks: failed first, then running, passed and skipped. A click opens the check's page.
- New Pull Request (`+` in the header, or Git › Create Pull Request…) comes from the current branch. The title and description come from the last commit and the base is the default branch; Draft is optional. `Ctrl+Enter` creates the pull request and `Esc` cancels. If the branch is not pushed, has unpushed commits or is the base itself, the form says so and stays disabled.
- Writing, all through `gh`. Comment, Review and Merge sit at the right end of the tab row, and they open a bar at the bottom of the right side. Every write is first shown there as a question ("Post this comment on #7?", "Squash and merge #7 and delete its branch?") and goes to GitHub only after Send. `Ctrl+Enter` asks the question and then sends; `Esc` goes back one step. If gh fails, its error (with GitHub's reason, e.g. "Validation Failed (HTTP 422) · could not be resolved") stays in the bar in red.
  - Comment: a comment in the conversation.
  - Click a line in the Files diff to comment on it. Add single comment posts it now. Add to review keeps it as a pending comment, shown under the line in the warning colour, until the review is submitted.
  - Click a review comment (in the diff, or a thread in Overview) to reply in its thread, or to resolve or unresolve it. Resolved threads are marked in Overview.
  - Review: Comment, Approve or Request changes, with a summary. Submit sends the pending line comments with it; Discard pending drops them. Pending comments live only in this window until they are sent.
  - Merge: the header shows the merge state ("Ready to merge", conflicts, failing checks, a required review, behind the base, blocked by protection rules), and the bar lists all of it. The bar offers only the methods the repository allows (merge commit, squash, rebase), plus Delete branch, which follows the repository's setting. Conflicts, a draft and protection rules disable Merge.

## Database

- A Database tool window like PyCharm Professional and DataGrip. Open it with the button on the right stripe or Find Action → Database.
- PostgreSQL, MySQL / MariaDB and SQLite, with native Rust / C drivers.
- Data Source dialog (`Alt+Insert` new, `Shift+Enter` or `Ctrl+Alt+Shift+S` properties): Name, Driver, Host, Port, User, Password, Database, SSL mode (disable / prefer / require), Save password Forever / Never, Test Connection (`Alt+T`). Pasting a URL such as `postgresql://user:pass@host:5432/db?sslmode=require` or `jdbc:…` into Host fills the form.
- Data sources are stored in the project's `.litebrisk-ide/dataSources.json`, without passwords. On first open they are imported from PyCharm's `.idea/dataSources.xml`.
- A project without data sources gets one from its `.env`: the first of `DATABASE_URL`, `SQLALCHEMY_DATABASE_URI`, `POSTGRES_URL` or `DB_URL` in `.env`, `.env.local`, `.env.development`, `.env.dev` or `.flaskenv`. SQLAlchemy URLs work (`postgresql+psycopg2://…`, `sqlite:///app.db`). Nothing is written for it, neither `.litebrisk-ide/dataSources.json` nor the password store, until it is saved in the data source dialog; until then its password is kept in memory and it is found in `.env` again on each open. A toast says where the data source came from. URLs with `${…}` references are skipped.
- Passwords are stored in `%USERPROFILE%\Litebrisk IDE\credentials.json` (`data\credentials.json` next to the exe in the portable build), encrypted with DPAPI for the current Windows user. On Linux and macOS the file has mode 0600.
- Tree: data source → schemas → tables and views → columns with types, PK and NOT NULL. Connects on expand. `Ctrl+F5` refreshes, `Ctrl+F2` disconnects, `Delete` twice removes a data source.
- Under each table: keys (primary and unique, with their columns), foreign keys (`(customer_id) → customers(id)`), indexes (columns or expressions, unique) and triggers (`after insert`). They load the first time the table is expanded, and again after a refresh or DDL.
- Jump to DDL (`Ctrl+B` on a table or view): its `CREATE` statement with its indexes and triggers in an editor tab. SQLite and MySQL give the server's own text; for PostgreSQL it is put together from the catalog. The file is regenerated each time and edits to it are not applied.
- Console (`Ctrl+Shift+F10`): an SQL file with highlighting. `Ctrl+Enter` runs the selection or the statement at the caret. Results appear in Services (`Alt+8`): a table, `<null>` for nulls, "N rows retrieved … in X ms". Server errors are shown with their code. `Ctrl+F2` or Stop cancels the query. After DDL the tree refreshes itself.
- An error with a position (PostgreSQL, and SQLite syntax errors) says its line and column in the console file and puts the caret there, also for the second statement of a selection.
- Edit Data (`F4` or double click on a table): the table's data in a tab. Arrows, `PgUp` / `PgDn`, `Home` / `End` move between cells, `Ctrl+F5` reloads.
- Pages: results come a page at a time, 500 rows by default. ◀ ▶ in the grid's header move between pages ("501–1000"), and the size next to them steps through 100, 500, 1000, 5000 and 20000. The size is a setting (`db_page_size` in settings.json) for all grids.
- Sort and filter, in Edit Data and in console results: a click on a column header sorts ascending, again descending, a third time not at all. The WHERE field above the grid filters the rows (`status = 'paid' and total < 10`), on `Enter` or when typing pauses. Both run on the server: a table as `SELECT * FROM t WHERE … ORDER BY …`, a console's result as `SELECT * FROM (statement) litebrisk_q WHERE … ORDER BY …`.
- Editing, in Edit Data of a table with a primary key: `Enter`, `F2` or a double click edits a cell (`Enter` keeps the value, `Tab` moves to the next cell, `Esc` cancels), `Alt+Insert` adds a row (cells left alone get their default), `Ctrl+Y` deletes the selected rows (again: undeletes), `Ctrl+Alt+N` sets NULL. Changed cells, new rows and deleted rows are colored until you submit.
- Submit (`Ctrl+Enter` or the Submit button) first shows the SQL it will run: UPDATEs and DELETEs by primary key, then INSERTs. `Ctrl+Enter` again runs them in one transaction. If any statement fails, or an UPDATE or DELETE finds no row (someone changed it meanwhile), everything is rolled back and the changes stay in the grid. Revert (`Ctrl+Alt+Z`) drops them. Values are sent as quoted literals, which the server converts to the column's type. Views, console results and tables without a primary key are read-only, and the grid says why.
- Selection and copy: `Shift` with arrows or a click selects a range. `Ctrl+C` copies one value, or a range as tab-separated values that paste into a spreadsheet.
- Export (⤓ in the grid's header): all rows of the result, not just the page, as CSV (with a header row), JSON (an array of objects; values are text or null) or SQL INSERTs into the table (`result` for a console's query). Copy page as TSV copies the loaded rows with a header row.
- Differences from PyCharm: no JDBC and no JVM. Changing a page, sort or filter drops unsubmitted edits without asking. Editing needs a primary key (PyCharm also edits by all columns or by SQLite's rowid). Export always writes text values (no typed JSON numbers) and has no settings for quoting or separators.

## Terminal

- Terminal (`Alt+F12`). The shell starts the first time the window opens: PowerShell through ConPTY on Windows, `$SHELL` on Linux. The ▾ next to `+` opens a tab with another shell found on the machine: PowerShell 7, Command Prompt, Git Bash. Tabs are named after their shell. A middle click closes a Terminal or Run tab.
- It starts in the project root with the project interpreter's environment activated. For a venv (wherever it is), its folder goes first on `PATH` and `VIRTUAL_ENV` and `VIRTUAL_ENV_PROMPT` are set. For conda, the environment folders go on `PATH` and `CONDA_PREFIX` and `CONDA_DEFAULT_ENV` are set. In PowerShell the prompt starts with `(.venv)`, as after `activate`. Until the interpreter is detected, `.venv` / `venv` in the project root is used. A system interpreter activates nothing. Changing the interpreter applies to new tabs.
- Tabs Local, Local (2), …: `Ctrl+Shift+T` new, `Ctrl+F4` close, `Alt+←/→` switch, or the `+` button. A tab closes when its shell exits.
- Override IDE shortcuts: keys go to the shell, except tool window shortcuts (`Alt+<digit>`, `Alt+F12`), `Ctrl+Shift+A`, `Shift+F10` and similar.
- `Esc` returns to the editor. In vim, less, htop and similar programs `Esc` goes to the program.
- `Ctrl+C` copies when there is a selection and interrupts otherwise. `Ctrl+V` and `Shift+Insert` paste (bracketed paste).
- Mouse selection, double click selects a word, triple click a line. The wheel scrolls 10,000 lines of history, or sends arrow keys in full-screen programs.
- 256 colours and truecolor, bold, italic, underline, wide characters.

## Local History

- Find Action → Show Local History.
- A copy of the file is stored on every save, when a file opens with new content, after an external change and before a rollback. Put Label adds a named revision. A folder's history includes deleted files, which can be restored.
- Kept for 5 days, up to 200 revisions per file, in `%APPDATA%/Litebrisk IDE/LocalHistory`.
- The list shows each revision's age and "+N −M vs now". `Enter` compares with the current text, `Ctrl+Enter` reverts (undo with `Ctrl+Z`).

## Settings

- Settings (`Ctrl+Alt+S`): Dark / Light theme, editor font (from installed monospace fonts such as JetBrains Mono, Cascadia, Consolas, Fira Code), size and line spacing, Show inlay hints (Editor → Appearance, on by default), Actions on Save (Reformat code, Optimize imports; off by default), and the appearance, editor and tab settings described above.
- Changes preview immediately. OK saves, `Esc` or Cancel reverts.
- Keymap (main menu → Keymap…, or Find Action → Keymap): every action with its shortcuts, filtered by name, group or shortcut (type `ctrl+d` to see what uses it). Changed actions are marked. `Enter` on an action: Add Keyboard Shortcut…, Remove `<shortcut>`, Reset to Default. Add Keyboard Shortcut opens a box that records up to two keystrokes (`Ctrl+K, Ctrl+C`); it lists the actions that already use them, and `Enter` takes the shortcut away from them, as PyCharm's Remove does. `Esc` cancels. Double Shift stays as it is.
- Import PyCharm Keymap (in the same list): the active custom keymap of the newest PyCharm in `%APPDATA%\JetBrains` (and the custom keymaps it is based on). PyCharm action ids are mapped to Litebrisk IDE's; actions Litebrisk IDE does not have and numpad keys are skipped and counted. A keymap based on Eclipse, VS Code or another built-in keymap brings only its own changes, on top of PyCharm's default. Reset All Shortcuts goes back to PyCharm's defaults.
- Changes are saved in `keymap.json` in the settings folder and apply to all open windows at once.
- Stored in `%APPDATA%/Litebrisk IDE/settings.json` (in the `data` folder for the portable build, see [building.md](building.md)).
- `Alt+Shift+.` / `Alt+Shift+,` or `Ctrl+Wheel` change the font size in all editors until restart. Reset Font Size and Switch Light / Dark Theme are in Find Action.
- `.editorconfig`: `indent_style`, `indent_size`, `tab_width`, `end_of_line`, `trim_trailing_whitespace` (except on the caret line), `insert_final_newline`, `max_line_length` (right margin). Files are looked up the folder tree until `root = true`. Glob sections support `*`, `**`, `{a,b}`, `[abc]`, `{1..3}`.
- Without `.editorconfig`, the indent is detected from the file (tabs, 2, 4 or 8 spaces). The status bar shows the actual indent ("2 spaces", "Tab").
