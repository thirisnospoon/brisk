# Testing

Litebrisk IDE has two kinds of tests: unit tests in each crate, and smoke tests that drive the real application through environment variables.

## Unit tests

```sh
cargo test --workspace --no-fail-fast
```

Tests against live servers are skipped by default:

```sh
# ty: without LITEBRISK_IDE_TEST_TY the test takes ty from PATH, or is skipped
LITEBRISK_IDE_TEST_TY=/path/to/ty cargo test -p lsp

# Biome: the real_biome test runs only with LITEBRISK_IDE_BIOME set
LITEBRISK_IDE_BIOME=/path/to/biome cargo test -p lsp real_biome

# PostgreSQL and MySQL: ignored tests, run them explicitly
LITEBRISK_IDE_TEST_PG_URL=postgresql://postgres:pw@127.0.0.1:5432/postgres \
LITEBRISK_IDE_TEST_MYSQL_URL=mysql://root:pw@127.0.0.1:3306/shop \
cargo test -p db -- --ignored

# Git log load time: status, refs, git log, layout; then the commit-graph is written if it
# is missing or stale and the load is timed again. It writes into the repository: use a copy.
LITEBRISK_IDE_LOG_BENCH=/path/to/a/copy/of/a/big/repo cargo test --release -p git log_bench -- --ignored --nocapture
```

## Smoke tests

A smoke test starts Litebrisk IDE on a project folder, performs a scripted sequence of actions, prints what it observes to stderr, and quits.

Smokes and the `LITEBRISK_IDE_OPEN_*` helpers are compiled only with the `smoke` feature; the release exe has none of them. Build the smoke exe with the `smoke` profile. It is the release build without LTO, so a rebuild after a change takes about a minute, and it lands in `target\smoke`, beside the release exe instead of over it:

```powershell
cargo build --profile smoke -p litebrisk-ide --features smoke
```

To run a smoke, set the variable and pass the project folder as the argument:

```powershell
$env:APPDATA = "$env:TEMP\litebrisk-smoke-appdata"
$env:LITEBRISK_IDE_SMOKE_SCOPE = "1"
target\smoke\litebrisk-ide.exe C:\tmp\empty-folder
```

- Point `APPDATA` at a temporary folder. Several smokes change settings, local history or run configurations; under a smoke the settings folder is `%APPDATA%\Litebrisk IDE` instead of `%USERPROFILE%\Litebrisk IDE`, so a fresh `APPDATA` keeps your own settings out of the result. `LITEBRISK_IDE_CONFIG_DIR` names the settings folder directly, in any build.
- Many smokes write their own files into the folder. Those marked "empty folder" expect one; those marked "copy of the project" should run on a copy of `examples/demo_project` (or another project), not on the original.
- Output lines usually start with the smoke's name, e.g. `smoke-ansi: …`. Most smokes only report; you read the output. Smokes that check results themselves exit with code 1 on failure, as noted below.
- Smokes never touch the network. Under any `LITEBRISK_IDE_SMOKE_*` variable pip gets `PIP_NO_INDEX=1` unless `PIP_INDEX_URL` is set, the PyPI name index is read only from a `file://` URL, and no browser is opened.
- Smokes that use real Windows mouse messages say so below; they need Windows.
- Smokes run in the background. On Windows the window is nearly transparent (alpha 1 of 255), behind all other windows, click-through, without focus or a taskbar button, so nothing flashes on the screen. It still draws real frames, and `PrintWindow` captures it as usual (`scripts\ui-shot.ps1`). `LITEBRISK_IDE_SMOKE_VISIBLE=1` opens it normally, to watch a smoke or look at a hold.

Arguments:

- `1` runs the smoke.
- A path (`<file>`, `<file.py>`) names the file the smoke opens.
- `=hold` (or a named phase such as `=menu`) runs up to a given point and leaves the window open in that state, usually for screenshots. Some smokes take the hold as a separate `*_HOLD` variable.

## Startup helpers

These are not smokes. They open something at startup, for screenshots and measurements. Like smokes, they run in the background unless `LITEBRISK_IDE_SMOKE_VISIBLE=1` is set.

- `LITEBRISK_IDE_OPEN_FILE=<file>` opens the file.
- `LITEBRISK_IDE_OPEN_SETTINGS=1` opens the Settings dialog.
- `LITEBRISK_IDE_OPEN_STRUCTURE=<line>`, together with `LITEBRISK_IDE_OPEN_FILE`, opens the Structure tool window with the caret on that line.
- `LITEBRISK_IDE_OPEN_TERMINAL=1` opens the terminal.
- `LITEBRISK_IDE_TY=<ty.exe>` sets the ty executable explicitly.
- `LITEBRISK_IDE_PYPI_INDEX=<url or file>` sets the index for package name suggestions in Python Packages.
- `LITEBRISK_IDE_DESIGN=islands|classic` overrides the UI style setting (it can be combined with a palette, e.g. `islands,graphite`).

## Budget probe

Used by `scripts\budget.ps1` (see [building.md](building.md)).

- `LITEBRISK_IDE_BUDGET=<report.json>` records named startup moments and when the first window frame was drawn, then, after a period of idle, the working set, and exits. The report is rewritten at each stage so the script can follow it.
- `LITEBRISK_IDE_BUDGET_STARTUP_ONLY=1` exits right after the first frame.
- `LITEBRISK_IDE_BUDGET_IDLE_MS=<ms>` sets the idle period before the working set is measured (default 5000).
- `LITEBRISK_IDE_BUDGET_HOLD=<ms>` keeps the process alive after the measurement so the script can sample child processes (default 1500).

## Editor

### `LITEBRISK_IDE_SMOKE_EDIT=<file.py>`

Folder: a copy of the project, with the folder of the file as the root (`examples/demo_project/app`).

Checks Find / Replace, scrolling, mouse drag, the context menu and file operations in the Project tree (a deleted file goes to the Recycle Bin).

### `LITEBRISK_IDE_SMOKE_EDIT2=1`

Creates `stage2.py`, `messy.py`, `onsave.py`, `third.py` and `moves.py` in the project. Checks bracket and occurrence highlighting, folding, Reformat Code and Optimize Imports, Actions on Save (the file is saved as typed, then ruff's result is saved from the background, waited for up to 5 s), Code Cleanup, Move Statement, Unwrap/Remove, `Ctrl+W` inside brackets, method navigation, File Structure, bookmarks, extend selection, caret cloning, Paste from History, tabs and split editors.

### `LITEBRISK_IDE_SMOKE_W7=1`

Folder: empty, with `APPDATA` in a temporary folder. Writes `a.py` and `sub/b.py`.

Checks, in order:

- Local History: revisions on save, Put Label, a deleted file in the folder history and its restore with `Ctrl+Enter`.
- Copy and paste of lines with several carets, Column Selection Mode (`Alt+Shift+Insert` and `Shift+Arrow`), Replace with In Selection (on by itself for a multi-line selection), Preserve case and regex groups.
- A scratch file (`Ctrl+Alt+Shift+Insert`, the Scratches and Consoles node in the tree), New → Python Package (`pkg.sub` gives two `__init__.py`) and a Python File from the template `<config>/fileTemplates/Python Script.py` (`${NAME}`, `${PROJECT_NAME}`, `${DATE}`, `${TIME}`, `${USER}`).
- Typing: `"""` and `Enter` (docstring), `else:` (dedents to `if`), `Enter` inside a call and inside a string, pasting a block into a class with the indent of the paste position.
- Join Lines (`Ctrl+Shift+J`): `if x:` + `y = 1` → `if x: y = 1`, `('abc'` + `'def')` → `('abcdef')`, a line ending in `\`, two carets.
- `Ctrl+/` on an empty line (`# ` and the caret after it), `Ctrl+Shift+/` in Python (does nothing, as in PyCharm), the right margin (120 or `max_line_length` from `.editorconfig`).
- Back / Forward, Recent Locations (`Ctrl+Shift+E`, pressed again for changed locations only), Last Edit Location (`Ctrl+Shift+Backspace`), Go to Line:Column `3:5`.
- Soft wraps (View → Active Editor → Soft-Wrap, default patterns from Settings → Editor → General → Soft Wraps): `a.py` is not wrapped, `notes.md` with long lines wraps to the window width. `End` / `Home` stop at the visual row edge first, then the logical line. `↑` / `↓` and `Shift+↓` move by visual rows, a click lands on the right visual row, `Ctrl+End` scrolls to the caret on a wrapped line, the action turns wrapping off. Sticky class and method headers show inside a method of a wrapped `wrapsticky.py`.
- Mouse (through the same handlers): double click selects a word, double click and drag extends by words, triple click and drag by lines, `Alt+Shift+Click` adds a caret and removes it on a second click, `Alt+Drag` selects a block.

`LITEBRISK_IDE_SMOKE_W7_HOLD=1` turns wrapping back on with a multi-line selection and stays open.

### `LITEBRISK_IDE_SMOKE_SCOPE=1`

Folder: empty. Writes `scope.py`.

Checks imports folded on open, Collapse All / Expand All, usage highlighting at the caret (absent after 100 ms, present after 500 ms), Find Usages and Rename without ty (this file only; a local parameter renamed in place by typing) and the message for a module-level name. With ty available the same steps go through ty.

`LITEBRISK_IDE_SMOKE_SCOPE_HOLD=1` leaves the window open.

### `LITEBRISK_IDE_SMOKE_TEMPLATES=1`

Writes `tpl.py`, `tpl.toml`, `tpl.yaml`, `tpl.json`, `tpl.css`. With real key presses, checks live templates on `Tab`, `Ctrl+J`, Surround With, `Ctrl+/` and `Ctrl+Shift+/`.

### `LITEBRISK_IDE_SMOKE_DISK=1`

Folder: a copy of the project.

Checks reload from disk, the conflict with unsaved edits, a new file appearing in the tree, closing the tab of a deleted file, saving in an ANSI encoding, and a binary file.

### `LITEBRISK_IDE_SMOKE_BIG=<file.py>`

Opens a large file, waits 6 s, puts the caret in the middle and types a line character by character. Prints the median and maximum key handling time and time to the next frame, the number of problems, the number of lines with inlay hints, and whether folding markers are up to date.

### `LITEBRISK_IDE_SMOKE_MOTION=1`

Folder: empty. Writes `motion.py`.

Checks smooth wheel scrolling, `Page Down` / `Page Up` (the caret stays on the same screen row), `Ctrl+End` / `Ctrl+Home`, Go to Line, arrow keys at the edge, smooth scrolling turned off, the caret fade, how many frames one second of idle costs, and smooth caret movement. `=hold` leaves the window open.

### `LITEBRISK_IDE_SMOKE_STICKY=1`

Writes `sticky.py`. Checks sticky headers inside a method, on the `def` line, pushing out, at the start of the file, a click on the class header, and the setting turned off. `=hold` leaves the window open with the hovered line highlighted.

### `LITEBRISK_IDE_SMOKE_WHITESPACE=1`

Writes `ws.py` and `tabs.mk`. Turns on Show Whitespaces through the action, as Find Action does, and checks the per-line cache, that another editor is not affected, and the default from Settings. `=hold` for a screenshot.

### `LITEBRISK_IDE_SMOKE_PALETTE=1`

Writes `palette.py`. Prints the number of search matches, the block indent guide and the caret marks. `=hold` leaves a three-line selection, search matches and the guide of the caret's block on screen. `=caret` leaves the caret at a bracket with its match highlighted.

## Mouse and scrollbars

These send real Windows mouse messages.

### `LITEBRISK_IDE_SMOKE_MOUSE=1`

Folder: empty. Writes a 400-line `mouse.py`.

Checks the scrollbar (hover on and off the thumb, a click on the track scrolls a page, dragging the thumb) and middle-button autoscroll (a 3 px move does not scroll, 100 px scrolls with the anchor icon, scrolling stops after release). Then a middle click without movement on `target()` goes to its declaration.

`LITEBRISK_IDE_SMOKE_MOUSE_HOLD=hover|drag|middle` stops in that state.

### `LITEBRISK_IDE_SMOKE_GUTTER=1`

Folder: empty. Writes `gutter.py`.

Checks the mouse cursor over the editor gutter: a hand over a line number (with the faint preview of a breakpoint), over a breakpoint (with a tooltip showing the line and condition), over a run mark and a fold marker; an arrow over the rest of the gutter; an I-beam over text.

`LITEBRISK_IDE_SMOKE_GUTTER_HOLD=preview|tip` stops on the breakpoint preview or the tooltip.

### `LITEBRISK_IDE_SMOKE_BARS=1`

Folder: a folder with a couple of hundred files. Writes `out.py`, which prints 500 lines.

Checks the scrollbars of the Project tree and the Run console: hover, a click on the track, dragging the thumb and releasing. The tree selection does not change. In Run, a click above the thumb stops following output and dragging to the bottom resumes it.

`LITEBRISK_IDE_SMOKE_BARS_HOLD=tree|run` stops with the thumb being dragged.

### `LITEBRISK_IDE_SMOKE_UI=1`

Clicks the Search Everywhere tabs and outside the popup, prints the classes and symbols found and the project menu, then clicks the project widget.

### `LITEBRISK_IDE_SMOKE_ACTIONS=1`

Folder: empty. Writes `a.py` and `b.py`.

Checks keys and menu entries that go through the keymap: `Enter` and `F4` on a file in the Project view open it, `Shift+F6`, `F5`, `F6` and `Delete` there start Rename, Copy, Move and Delete (not on the project root), `Alt+Insert` with no row selected and File → New… show the New menu, Copy Path (`Ctrl+Shift+C`) in the editor puts the file's path on the clipboard, Reload All from Disk (`Ctrl+Alt+Y`) picks up an outside edit before the disk poll does, and Tools lists Python Console and Python Packages. Then a right click below the last row of the Project view (a real Windows mouse message) opens the project root's menu, with the shortcuts from the keymap. Exits with code 1 on a failure.

## Navigation and search

### `LITEBRISK_IDE_SMOKE_FIND=<text>`

Searches the project for the text, prints the time to stderr (debug build) and opens the Find tool window.

## Code insight

### `LITEBRISK_IDE_SMOKE_LINT=<file.py>`

Opens the file, prints ruff's problems, presses `F2` and `Alt+Enter`, applies the first fix and checks the project, then folds and unfolds the file rows of Problems › Project. Does not exit by itself.

### `LITEBRISK_IDE_SMOKE_LSP=<main.py>`

Folder: a project with `pkg/util.py` containing `def add(a: int, b: int) -> int` and a `main.py` whose fourth line is `print(add(3, 4))`.

Checks ty: diagnostics, `Ctrl+B` and Back / Forward, `Ctrl+Q`, completion after `pkg.util.`, Parameter Info, `Alt+F7`, and renaming `add` to `plus`.

### `LITEBRISK_IDE_SMOKE_INTEL=1`

Folder: a copy of the project. Needs ty. Writes `intel.py`, `smokepkg/` (renamed to `smokelib/` during the run) and `uses_util.py`.

Checks `Alt+Enter` → Import and its undo, Optimize Imports, auto-import in completion (typing `OrderedD` character by character) and its one-step undo, the documentation of the selected item, and `Ctrl+Q` on `defaultdict` (no leftover Markdown escapes). Then renames a module and the package folder (`smokepkg` → `smokelib`), with imports updated inside and outside the package, and checks with ty that a file still using the old package name gets an import error and the updated files do not. At the end it checks the Find Usages tree (groups, files, collapsing with `←`) and inlay hints in `hints.py`.

`LITEBRISK_IDE_SMOKE_INTEL_HOLD` stays open in a given state:

- `1`: `Ctrl+Q` on `defaultdict`.
- `dumps`: `Ctrl+Q` on `json.dumps`.
- `list`: the completion list with its documentation.
- `usages`: the Find Usages tree for `add`.
- `inlay`: the end of the run, with inlay hints.

### `LITEBRISK_IDE_SMOKE_AUTOIMPORT=1`

Folder: empty, with a virtual environment in `.venv` (`python -m venv --without-pip .venv`). Writes `app/models.py`, a package `fakehttp` (with its `.dist-info`) in site-packages and `main.py` that uses `Account` and `HttpClient` without importing them.

Checks `Alt+Enter` on both names: an import from the project for `Account`, the package's public module before its `_private` one for `HttpClient`. Applies both and checks where they go: after `import os` / `from pathlib import Path`, the package and the project each in a group of their own. `=popup` stops with the popup for `HttpClient` open, for screenshots at 1093x614.

### `LITEBRISK_IDE_SMOKE_COMPLETE=1`

Folder: empty. Writes `comp.py`.

Types `co`, `re`, `order.` and `val` + `Enter` character by character and prints the completion lists. Checks postfix `.if`, `.par`, `.print`, the `ifn` and `tryexcept` templates on `Tab`, the `Ctrl+J` list, `Ctrl+P` and Quick Definition (`Ctrl+Shift+I`). Then Extract Variable (`Ctrl+Alt+V`) with the "Multiple occurrences found" popup, replacing both occurrences and renaming by typing, and Surround With (`Ctrl+Alt+T`) → try / except on two lines. Finally it middle-clicks `compute_total` with a real mouse message and prints where the caret went.

With `LITEBRISK_IDE_TY` pointing at a file that does not exist, and no ty in the interpreter or on `PATH`, it checks the behaviour without ty (file words, keywords, the notification). Otherwise it runs with ty.

`LITEBRISK_IDE_SMOKE_COMPLETE_HOLD=quickdef` stays open with Quick Definition shown.

### `LITEBRISK_IDE_SMOKE_STRIPE=1`

Writes `stripe.py`. Needs ruff. Prints the error stripe marks, the search marks, how many times the marks were rebuilt during 1.5 s of idle (expected 0), the tooltip over an error mark and a TODO mark, and where a click on a mark leads. `=hold` leaves the tooltip on screen.

### `LITEBRISK_IDE_SMOKE_MAP=1`

On an empty folder. Turns the scrollbar's map mode on (not saved) and writes `map.py` (3,000 lines). Checks the map's width, that a comment line has the comment colour and a string line the string colour, that a key re-lexes one line without summing the map again, that an open `"""` turns the lines after it into a string and undo puts them back, that a press low on the map scrolls down and a drag up scrolls back, and the hover preview. Then writes `big.py` (1,000,000 lines) and measures how long the map takes to be ready, to update after a key and after Enter, and to paint. Fails when a paint takes 1 ms or more or an update after a key takes 2 ms or more. `=small` skips the big file; `=hold` stops on the small file with the preview shown (for ui-shot).

### `LITEBRISK_IDE_SMOKE_SQUIGGLE=1`

Writes `squiggle.py`. Needs ruff. Prints which columns of each line get a wavy underline (a multi-line `RUF023` starts at the first non-blank character of each line) and adds a struck-through `deprecated` the way ty reports it. `=hold` for screenshots.

## Run

### `LITEBRISK_IDE_SMOKE_RUN=<file.py>`

Runs the file as `Ctrl+Shift+F10` does, prints the interpreter and the Run window output, and follows the first traceback link. For a test file it prints the test tree and opens the source of the first failed test.

`LITEBRISK_IDE_SMOKE_RERUN_FAILED=1`, together with it, also reruns the failed tests.

### `LITEBRISK_IDE_SMOKE_RUNCFG=1`

Opens Run/Debug Configurations, enters a module configuration, copies it as pytest, reorders, checks the empty-name error, saves and rereads `.litebrisk-ide/run.json`, then checks that `Esc` discards edits.

### `LITEBRISK_IDE_SMOKE_RUNWIN=1`

Folder: empty. Writes `ask.py` (with `input()`), `main.py`, `sleep.py` and `w1.py` to `w5.py`.

Checks input in the Run console, saving before a run, the five-tab limit, `Ctrl+F5`, Soft-Wrap, Scroll to End, Clear All, and saving a temporary configuration.

`LITEBRISK_IDE_SMOKE_RUNWIN_HOLD=1` leaves the window open.

### `LITEBRISK_IDE_SMOKE_RUNANYTHING=1`

Folder: empty. Writes `hello.py`, `test_ra.py` and a configuration `Hello cfg`.

Opens Run Anything with double `Ctrl` and runs `python hello.py a "b c"`, `pytest -q test_ra.py`, `pip --version`, `echo litebrisk-%OS%` and `Hello cfg`, checking each tab's output and the history, and that `Ctrl, Ctrl+↑` does not open Run Anything. `=hold` leaves the list open.

### `LITEBRISK_IDE_SMOKE_ENVFILE=1`

Folder: empty. Writes `show_env.py` and `.env`.

Enters a configuration with Environment `B=explicit` and `.env` in Paths to .env files and runs it (expected output `A=from-file B=explicit C=from-file-x`). Checks the debugger's launch environment, and that a missing `.env` stops the launch with a message.

### `LITEBRISK_IDE_SMOKE_COMPOUND=1`

Folder: empty. Writes `server.py`, `client.py` and their configurations.

Creates a Compound `Both` in the dialog, checks that an unknown name is rejected, runs it (two Run tabs) and checks the message when debugging it.

### `LITEBRISK_IDE_SMOKE_BEFORE=1`

Folder: empty. Writes `prep.py`, `app.py`, `bad.py` and their configurations.

Checks that `app` starts after `prep` and the command (it sees their files), that Rerun runs Before launch again, that `bad` with a failing command does not start, and that a Compound in Before launch is rejected.

### `LITEBRISK_IDE_SMOKE_RUNTPL=1`

Folder: empty. Writes `show.py` and `sub/`.

Sets working directory `sub` and `TPL=1` in the Python template and saves. Checks a new configuration from `+` (uses the template), a new pytest configuration (does not), and a temporary one from `Ctrl+Shift+F10` (output `cwd sub TPL 1`). `=dialog` leaves the template open.

### `LITEBRISK_IDE_SMOKE_PYCON=1`

Folder: empty. Writes `con.py` and `tty.py`.

Checks the `>>>` prompt after a script run with Run with Python Console (`x + 1` → `42`, `exit()`), and `tty.py` through pipes and with Emulate terminal: `isatty False` / `True`, a progress line, and exit code 3 from a process that exits immediately.

### `LITEBRISK_IDE_SMOKE_MULTI=1`

Folder: empty. Writes `srv.py`.

Checks Show in Services, the Stop and Rerun / Cancel question on a second run, two parallel tabs with Allow multiple instances, console focus, and Don't show. `=dialog` leaves the dialog with these fields open.

### `LITEBRISK_IDE_SMOKE_NODE=1`

Folder: empty. Needs Node.js and npm on PATH. Writes `package.json` with the scripts `hello` and `greet`, `hello.js` and `greet.ts`.

Checks the ▶ marks on the script lines, that a script runs through npm with the configuration's variable, that `greet.ts` runs with node, that both configurations are saved, that Debug on an npm configuration shows that it is not available, that Go to Class and Go to Symbol find `UserRepo`, `makeRepo` and `UserRepo.save` from `repo.ts`, that `Ctrl+B` in `main.ts` goes from `'./repo'` to `repo.ts` and from the imported `makeRepo` to its declaration, and that typing `import z from './` lists `repo` and `greet` without extensions. In `index.html` it types `<section class="a">` and checks the closing tag, that typing in the opening tag's name renames the closing one and Backspace renames it back, and that `ul>li.item$*2` and `Tab` expand to a list. In `style.css` it checks the swatch on the `color: #ff0000` line, and that typing `backgr` lists `background-color` and `background-color: rebecc` lists `rebeccapurple`.

### `LITEBRISK_IDE_SMOKE_TS=1`

Folder: empty. Needs `LITEBRISK_IDE_TSC` set to TypeScript 7's native `tsc` (the `lib/tsc.exe` of the `@typescript/typescript-<platform>` npm package). Writes `tsconfig.json`, `user.ts` and `main.ts`.

Checks that the TypeScript server starts, that the type error in `u.greet('x')` shows in the editor, that typing `u.` lists `greet`, that `Ctrl+B` on `User` goes to `user.ts`, and that Quick Documentation on `greet` shows its signature.

The `lsp` test `real_typescript` runs against the same server when `LITEBRISK_IDE_TEST_TSC` is set, with a line holding an emoji to check the UTF-16 position conversion.

### `LITEBRISK_IDE_SMOKE_PROBE=ts` / `LITEBRISK_IDE_SMOKE_PROBE=stage1`

Folder: empty. A broad probe of the JS / TS / HTML / CSS features: `ts` needs `LITEBRISK_IDE_TSC` and covers the server (diagnostics while typing, completion, auto-import, Ctrl+B, Find Usages, Rename across files, Parameter Info, Quick Documentation, positions after emoji); `stage1` runs without TypeScript (point `APPDATA` at an empty folder so a downloaded server is not found) and covers Litebrisk IDE's own support (paths, tags, Emmet, colour swatches, CSS completion, local Find Usages and Rename). Every scenario logs `ok` or `FAIL` and the probe goes on; it exits 1 if any failed.

### `LITEBRISK_IDE_SMOKE_REFORMAT=1`

Folder: empty. Writes minified JSON, CSS, HTML, SQL and TOML plus a broken JSON file, runs Reformat Code on each and checks the result, that a second run changes nothing, and that the broken file stays as it is. With `LITEBRISK_IDE_TSC` set, also formats `m.ts` through TypeScript's server.

### `LITEBRISK_IDE_SMOKE_PICKER=1`

Folder: empty. Writes `picker/alpha/.git`, `picker/beta` and `picker/.hidden`.

Checks the folder browser of Open… and New Project…: the listing (the hidden folder left out, `alpha` marked as a project), the places, that Down and Right step into `alpha` and Backspace comes back with it selected, that Ctrl+H shows `.hidden`, and that New Project creates the typed folder and asks This Window / New Window. With `LITEBRISK_IDE_TOUR_SYNC=<dir>` it asks for screenshots the way the tour does.

### `LITEBRISK_IDE_SMOKE_UPDATE=1`

Folder: any. The exe must run from a copy of a portable install (a `portable` file next to it), and `LITEBRISK_IDE_UPDATE_FEED` must point at a release JSON (`file:///…/feed.json`, GitHub's `/releases/latest` format) whose `.zip` asset is a `file://` URL with its `"digest": "sha256:<hex>"`, next to a `<zip name>.sig.json` asset (also `file://`) signed for a version newer than the build's. Make a test key and the manifest with `cargo run -p update --example update-sign -- keygen <key file>` and `... sign <key file> <zip> <version>`, and set `LITEBRISK_IDE_UPDATE_TEST_KEY` to the printed public key: the update refuses a zip without a matching digest and a signed manifest (docs/building.md, "Signed update manifest"). Only debug builds and the smoke build (the `smoke` feature turns on `update/test-feed`) read `LITEBRISK_IDE_UPDATE_FEED` and `LITEBRISK_IDE_UPDATE_TEST_KEY`; a release build ignores them. Without the feed the smoke never reaches the network: the check stays off under smokes.

Checks the update flow end to end: the startup check shows the balloon for the newer version, the dialog parses the release notes, Update downloads the zip, swaps its files into the install folder and reaches Restart Now, and the running `litebrisk-ide.exe` was renamed to `litebrisk-ide.exe.litebrisk-ide-old`. `=balloon`, `=dialog` and `=ready` stop at those points, for screenshots. Exits with code 1 on a failure.

`cargo test -p update -- --ignored` asks the real GitHub for the latest release and the one of the running version.

### `LITEBRISK_IDE_SMOKE_PIN=1`

Folder: empty. Writes `a.py` and `big.py`.

Pins the `a` tab with a real click, checks that a second run opens a second tab and that Rerun in the pinned tab stays in it. Then prints 150,000 lines and checks that the last 20,000 remain. `=hold` leaves the window open.

### `LITEBRISK_IDE_SMOKE_SPACE=1`

Folder: empty.

Types `12 34` with real key presses (posted WM_KEYDOWN, WM_CHAR and WM_KEYUP) into the Search Everywhere field and into a Terminal shell, and checks that the space arrives in both. gpui on Windows gives Space no text, so views that read keys themselves used to drop it. Only digits are typed: letters would follow the active keyboard layout.

### `LITEBRISK_IDE_SMOKE_SERVICES=1`

Folder: empty. Writes `long.py`, `quick.py` and `fail.py`.

Runs the three scripts, opens Services (`Alt+8`), checks the statuses and `↑`, then with real mouse clicks presses Stop on `long` and Rerun on `fail` (a second run of `fail` is expected). `=hold` leaves the window open.

### `LITEBRISK_IDE_SMOKE_MDPREVIEW=1`

Folder: empty. Writes `README.md` with every kind of Markdown block, and `notes.md`.

Opens `README.md` and checks: Editor and Preview is the default, the preview has the expected blocks and has painted them, `#install` scrolls to its heading, typing a paragraph at the end shows it in the preview after the pause, the preview takes under 5 ms of any frame while typing and whole frames stay under 60 ms at p95 (printed with the parse time and the slowest frames' parts), and switching to Preview is saved in `.litebrisk-ide/markdown-preview.json`. Then it opens `long.md`, one soft-wrapped 15,000-character line, types at its end and checks the same 60 ms bound. Markdown from 4 KB is parsed off the UI thread, and a wrapped line is shaped row by row, so a keystroke reshapes only the row it changes. On a quiet machine both phases run at 5-15 ms p95; the bound leaves room for a busy one.

### `LITEBRISK_IDE_SMOKE_FILEOPEN=1`

Folder: empty. Writes a 40×20 `pic.png` and a `pack.zip` of two files.

Checks: the picture opens in an image tab (no editor tab) that reads its size as 40 × 20; opening the archive adds no tab and offers Extract to “pack”, Open in System App and Cancel; Extract makes `pack/` with both files and the Project tree shows it; a second Extract would go to `pack (2)`. `=image` or `=archive` stays open on that step for `scripts/ui-shot.ps1`. PDF and office files are not opened here (that would start their system app); `file_open` unit tests cover which kind a file is.

### `LITEBRISK_IDE_SMOKE_NOTEBOOK=1`

Folder: empty. Writes `demo.ipynb` (a Markdown cell and three code cells) and `broken.ipynb`.

Checks: the notebook opens in a notebook tab with four cells; typing goes into the cell with the caret and selects it; a new line makes the cell one line taller; Save All writes the edit in Jupyter's format and leaves nothing unsaved; `broken.ipynb` shows its error and is not written. With `LITEBRISK_IDE_SMOKE_NB_PYTHON` set to an interpreter that has ipykernel (and matplotlib for the picture), it also runs the cells: Shift+Enter selects the next cell, Run All gives `hello`, `42` and a picture, the counts follow the run order and the outputs are saved. Without it the run is skipped and said so. `=view` stays open after the run for `scripts/ui-shot.ps1`.

`cargo test -p notebook` runs cells in a real kernel when `LITEBRISK_IDE_TEST_IPYKERNEL` names an interpreter with ipykernel (or `python` on PATH has it): variables between cells, an error stopping the queue, Interrupt, a matplotlib picture and Restart.

### `LITEBRISK_IDE_SMOKE_HTTPCLIENT=1`

Folder: empty. No network needed: starts its own HTTP server on `127.0.0.1` (a `std::net::TcpListener` on a free port). Writes `api.http` and `http-client.env.json`.

Checks the ▶ marks, that a request with `{{host}}` and no environment is refused with the variable named, that picking the `dev` environment is saved, that ▶ on a JSON POST gives a 200 row in Services with the substituted URL and header and a pretty-printed body, that Cancel stops a request the server holds for 10 s within 3 s, and that the three responses are saved in `.litebrisk-ide/http-responses`.

### `LITEBRISK_IDE_SMOKE_CONSOLEFIND=1`

Folder: empty. Writes `out.py`.

Checks `Ctrl+F` in the Run console: the counter, `Enter` / `Shift+Enter` / `F3`, `Alt+C`, Filter and a click on a line, a match beyond the right edge with Soft-Wrap off, a match split by wrapping with Soft-Wrap on, and `Esc`. `=hold` leaves the search open.

### `LITEBRISK_IDE_SMOKE_ANSI=1`

Checks 256-colour and truecolor output, OSC 8 hyperlinks and `x.py:N:M` links in Run output.

### `LITEBRISK_IDE_SMOKE_WEB=1`

Folder: empty. Needs fastapi, uvicorn and flask.

Checks app detection in the dialog, runs `api/main.py` as FastAPI and `webapp.py` as Flask on ports 18765 and 18766, checks the HTTP response at the address printed in the output and opening the link. Then runs `site/manage.py` as Django server on port 18767 and Django tests with the label `polls`, against a stub `django` package the smoke writes next to it (Django itself is not needed). Stops the servers at the end. `=dialog` leaves the dialog open, `=dialog-add` the template list.

### `LITEBRISK_IDE_SMOKE_TOUR=1`

Not a check: opens the main windows and popups one by one (editor, Search Everywhere, Settings, Commit, Git log, Run, the Python tool windows, Run Configurations, Find in Files, Debug, the light theme) and prints `tour: <n> <name>` for each, for UI review screenshots. With `LITEBRISK_IDE_TOUR_SYNC=<dir>` it writes `<n>.ready` there and waits for `<n>.done` (up to 15 s) before the next step, so a screenshot script can keep up. Run it on a git copy of `examples/demo_project` with `app/main.py`.

### `LITEBRISK_IDE_SMOKE_KEYMAP=1`

Settings folder: a scratch `APPDATA` (the smoke writes `keymap.json` and a fake PyCharm settings folder there). Ty is not needed.

Filters Keymap by `ctrl+d`, opens Add Keyboard Shortcut for Delete Line, presses `Ctrl+D` and `Enter` through `on_key_down`, and checks the conflict with Duplicate Line, the saved `keymap.json` and that `Ctrl+D` now deletes a line in the editor. Then imports a PyCharm keymap (one known action, one unknown) and checks `Ctrl+Alt+F`, and ends with Reset All. `=hold` stops with the shortcut box open, for a screenshot.

### `LITEBRISK_IDE_SMOKE_MARKS=1`

Folder: empty. Needs ty.

Writes `backend/app/__init__.py` and `main.py` with `import app`. Checks that ty reports the import as not found, marks `backend` as a sources root, checks that ty now resolves it (the type error in `main.py` is reported instead) and that running `main.py` prints `hello 42`. Then marks `data` excluded and checks the tree, the file index and `.litebrisk-ide/structure.json`.

### `LITEBRISK_IDE_SMOKE_SSH=<host>`

Folder: empty. Needs a host reachable with `ssh <host>` without a password, with Python 3.

Makes the host's first Python the project interpreter, runs `app.py` (it imports `pkg/util.py` and raises), checks the output and that the first traceback link opens the local `app.py`, edits it and runs again (one file uploaded), debugs it with a breakpoint on its `print` line (the stop must be in the local `app.py`), then removes `~/litebrisk-projects/<folder>` on the host. A container works as the host too: `LITEBRISK_IDE_SMOKE_SSH=docker:<container>@<engine host>` (for example a dev container Litebrisk IDE brought up), which checks running and debugging inside it. `cargo test -p run ssh -- --ignored` with `LITEBRISK_IDE_SSH_TEST_HOST=<host>` checks the upload and a run without the UI.

### `LITEBRISK_IDE_SMOKE_WEBNAV=1`

Folder: empty. Writes a small Django project (`mysite`, app `polls` with templates).

Checks `Ctrl+B` on a template name in a view (expected `detail.html`), `Ctrl+Click` on `{% extends 'base.html' %}` (`base.html`) and on `{% url 'polls:detail' %}` (`urls.py:8`), Go to Related from `detail.html` to its view (`views.py:9`) and back, the Endpoints list (`/polls/`, `/polls/<int:pk>/`) and `Enter` on an endpoint (`views.py:8`, `def detail`). `=hold` leaves the window open.

### `LITEBRISK_IDE_SMOKE_COVERAGE=1`

Folder: empty. Writes `calc.py` and `test_calc.py`.

Runs the script and pytest with coverage and checks the percentages in the Coverage window, the gutter marks, `Enter` navigation, marks disappearing after an edit, and clearing. `=hold` leaves the window open. `=offer` shows the offer to install coverage.py (needs an interpreter without it).

### `LITEBRISK_IDE_SMOKE_PROFILE=1`

Folder: empty. Writes `prof.py`.

Profiles it, prints the top of the table by Own Time, sorts by Call Count and Name with real clicks, and opens `fib` with `Enter` (expected `prof.py`, line 10). `=hold` leaves the Profiler window open.

### `LITEBRISK_IDE_SMOKE_LATENCY=1`

Prints the time from `Shift+F10` to process start and to the first line of output. `=pytest` does the same for a pytest run.

### `LITEBRISK_IDE_SMOKE_FLOOD=1`

Floods output for 4 s while typing in the editor and prints UI thread stalls, key handling time and the number of redraws. `=pty` uses Emulate terminal. `=find` does the same with the console search open and also prints the search time over 20,000 lines.

## Testing

### `LITEBRISK_IDE_SMOKE_RUNMARKS=1`

Folder: empty. Writes `app.py` with a `__main__` block and `test_calc.py`.

Opens the Run / Debug menu by clicking the gutter run marks, runs the script and a test class, checks the pass / fail marks, and checks that a click on a line number sets a breakpoint instead of opening the menu. `=menu` stops on the menu, `=hold` leaves the window open.

### `LITEBRISK_IDE_SMOKE_TESTVIEW=1`

Checks the test tree toggles, sorting, Rerun Failed Tests First, history and export. `=shot` leaves the window open.

### `LITEBRISK_IDE_SMOKE_TESTRUNNERS=1`

Checks the run button on a parameter set (in the tree and in the gutter menu), Default test runner = Unittests, and a doctest run.

## Debug

### `LITEBRISK_IDE_SMOKE_DEBUG=<file.py>`

Folder: a copy of `examples/debug_demo`, file `dbg_main.py`.

Sets a breakpoint, starts debugging and checks:

- the stack, variables, Set Value and Copy Value;
- Watches (add, edit, remove, re-evaluation after a step, persistence);
- evaluation, and `Tab` completion in the console (`items.co` → `copy` / `count`);
- `F7` / `Shift+F8` / `F8` (after `Shift+F8`, `↩ add()` in Locals), a conditional breakpoint, Run to Cursor, finishing the session;
- Pause and Rerun on an infinite loop, Stop while debugpy is starting;
- stopping on an exception, with the header and traceback links; inline values;
- stopping in a worker thread and switching to MainThread (`dbg_threads.py`);
- Smart Step Into the outer call of `a(b(3))` (`dbg_smart.py`);
- a breakpoint on class `ValueError`: a caught `KeyError` does not stop, a caught `ValueError` does (`dbg_exc_class.py`);
- Jump to Cursor backwards inside a function, and the refusal to jump out of it (`dbg_jump.py`);
- Attach to Process on a running `dbg_attach_target.py`: a breakpoint in its loop, the process survives Stop, Rerun attaches again, and after the process exits a message is shown;
- the Breakpoints window: a disabled breakpoint does not stop, On raised catches a caught exception, conditions, removal;
- debugging pytest (one test and the whole file, stopping in a test, result `passed`).

### `LITEBRISK_IDE_SMOKE_BROWSER_DEBUG=<url>|<file>|<text>`

Debugging a page in Chrome or Edge (a JavaScript Debug configuration). Folder: a small site served on `url` (for example `python -m http.server 8765` in a folder with `index.html`, `dist/app.js` with an inline source map and `src/app.ts`); `file` is the original file and `text` a piece of the line to stop on.

Sets the breakpoint, debugs `url` and prints the frames (at the original file and line), the variables, a watch, then steps once, resumes and stops. With `LITEBRISK_IDE_SMOKE_BROWSER_DEBUG_HOLD=1` it stays paused for a screenshot.

`cargo test -p dap browser_session -- --ignored` checks the same without the UI: it serves such a site itself, starts the browser found on the machine and checks the stop in the TypeScript file, a local variable, an evaluation and a step.

### `LITEBRISK_IDE_SMOKE_JSTEST=1`

Vitest in the app. Folder: a package with Vitest in `node_modules` and two files:

- `src/math.ts`: `add(a, b)` (its second line is `const sum = a + b`) and `mul(a, b)`;
- `src/math.test.ts`: `describe('math')` with `it('adds')` (prints a line), `it('multiplies')` (fails), `it.each(...)('add(%i, %i) = %i')` with two cases, then a top-level `test.skip('later')`, on lines 4, 5, 10, 14 and 19.

Checks the gutter marks of the test file, runs the file (summary "Tests failed: 1, passed: 3, ignored: 1 of 5 tests"), the jump to the failed test's line, the gutter results, Rerun Failed Tests (only the failed test runs), then debugs `adds` with a breakpoint in `math.ts` (the stop, its locals) and resumes until the session ends with the runner's summary in the Debug console. `=tree` stays after the first run, `=debug` stays paused, for screenshots.

The reporters themselves are checked without a runner by `cargo test -p run jstest`: Node runs each reporter with fake Vitest (current and 1.x / 2.x hooks) and Jest objects, and the events it writes are read into the test tree (skipped when node is not on PATH).

### `LITEBRISK_IDE_SMOKE_DEBUGPY_OFFER=1`

Starts debugging with an interpreter that has no debugpy, from an exe with no bundled copy (`lib\debugpy` next to it or `vendor\debugpy-lib` above it), and checks the offer to install debugpy, then presses Install; pip runs offline, so the check is that its error is shown. Prints `SKIP` when debugpy is found. `=offer` leaves the offer open.

### `LITEBRISK_IDE_SMOKE_DEBUG_HOLD=1`

Stays at the first stop, adds a watch, and prints every state change to stderr (`smoke-hold: …`). `scripts\debug-mouse-smoke.ps1` starts Litebrisk IDE this way and drives its window with real Windows mouse messages (line numbers, right click on a breakpoint, variable rows, toolbar buttons, hover, drag, keys with modifiers), capturing the window with `PrintWindow`.

### `LITEBRISK_IDE_SMOKE_DATAVIEW=1`

Self-contained. Creates a venv with pandas and numpy (and debugpy, if the build has no bundled copy) in `%TEMP%\litebrisk-smoke-dataview`, or in `LITEBRISK_IDE_SMOKE_DATAVIEW_DIR`, and reuses it on later runs. Writes `frames.py` there and debugs it with that interpreter. Without Python, network access or wheels it prints `SKIP` and exits with 0. Any failed check prints `FAIL` and exits with 1.

`LITEBRISK_IDE_SMOKE_DATAVIEW=<file.py>` uses the project interpreter instead, with the project path as the argument.

Stops on the line marked `# BREAK`, opens View as DataFrame, sorts, filters, formats, scrolls a 1M-row frame to the middle, opens View as Array, and checks Copy Value of a long string, Copy as Expression, Add to Watches, View Value, and table reloads after steps.

- `LITEBRISK_IDE_SMOKE_DATAVIEW_DIR=<folder>`: where the venv and `frames.py` live.
- `LITEBRISK_IDE_SMOKE_DATAVIEW_HOLD=1`: stays on the table.

## Python console and packages

### `LITEBRISK_IDE_SMOKE_PYCONSOLE=1`

Opens Python Console and enters an expression, a multi-line function, a loop with `Shift+Enter`, an error, `input()`, and an infinite loop interrupted with `Ctrl+C`. Browses history, then restarts and stops the console. `=hold` leaves the window open.

### `LITEBRISK_IDE_SMOKE_PYPROJ=uv` / `LITEBRISK_IDE_SMOKE_PYPROJ=poetry`

Folder: empty. Needs uv or Poetry on `PATH`. Writes `pyproject.toml` and local wheels in `wheels/`, and keeps uv offline (`UV_NO_INDEX`, `UV_FIND_LINKS`) and Poetry's environments in a `<folder>-poetry-cache` folder next to it.

uv: syncs the environment from Add Interpreter, adds and removes `litebriskdemo` through Python Packages (checking `pyproject.toml`), checks that an unrelated edit of `pyproject.toml` offers nothing and a new dependency offers a sync, and runs it from the balloon. Poetry: `poetry install` creates an environment outside the project, which becomes the project interpreter and which Python Packages recognizes as the project's.

### `LITEBRISK_IDE_SMOKE_PACKAGES=1`

Folder: empty. Creates `.venv` with the first Python it finds and local wheels in `wheels/`; does not use the network.

Shows the list, presses `Down` in the filter field and checks that the selection stays, installs `litebriskdemo==1.0` before the packaging tool is detected (the operation waits in the queue), filters, and uninstalls the package through the confirmation. `=hold` stops on the confirmation.

### `LITEBRISK_IDE_SMOKE_PKGQUEUE=1`

Folder: empty. Creates its own `.venv` with litebriskdemo 1.0, local wheels and a local index.

Checks outdated detection, name suggestions, queued install and upgrade, the working set before, during and after suggestions, and the search time over a PyPI-sized name list (944,000 names).

### `LITEBRISK_IDE_SMOKE_VENV=1`

Folder: no venv, with a `requirements.txt`. Offline: set `PIP_NO_INDEX=1` and `PIP_FIND_LINKS=<folder with the litebriskdemo-1.0 wheel>`.

Chooses Add Interpreter… and the first base Python, waits for `.venv`, checks the project interpreter and the offer to install requirements, then clicks Install requirements with a real mouse click. When the offer is shown again it clicks Not now. `=hold` stops on the offer.

### `LITEBRISK_IDE_SMOKE_TERMVENV=1`

Folder: no interpreter set in `.litebrisk-ide/run.json`. `.venv` is created with the first base Python if missing.

Opens Terminal and checks the `(.venv) PS` prompt, `sys.executable` and `VIRTUAL_ENV`. Then switches the interpreter to the system one and checks that a new tab is not activated. `=hold` leaves the terminal open.

## Version control

### `LITEBRISK_IDE_SMOKE_GIT=<file>`

Opens the file, the Commit and Git windows, a diff and the branches popup.

### `LITEBRISK_IDE_SMOKE_VCS=1`

Folder: empty only. Creates a repository in it and commits.

Checks the diff viewer (side by side and unified, live while the file changes) and the merge window, then Annotate and Annotate Previous Revision, a change marker's popup, a commit that leaves one diff block out, and a commit's menu in the Git log.

`LITEBRISK_IDE_SMOKE_VCS_HOLD=diff|unified|merge|merged|annotate|previous|popup|partial|log` stops at that phase.

It prints a `smoke-vcs: …` line per check, `smoke-vcs: FAIL …` for a failed one and `smoke-vcs: done` at the end, then quits (with a hold the window stays open). On a folder that is already a repository it prints why and quits without changing anything.

### `LITEBRISK_IDE_SMOKE_COMMIT=1`

Folder: empty only. Creates a repository in it and commits.

Checks partial commit and the Before Commit checks. A file with three changes gets its third change and one added line of its second change left out in its diff; another changed file has more, unsaved edits. With Reformat code and Analyze code on, the analysis finds the unused import and asks, and Commit Anyway commits. `git show HEAD` must hold only the chosen changes, the working tree all of them, and the unsaved file must be committed reformatted. Then Run tests with a configuration that exits with code 1 must ask before committing, and Cancel must leave `HEAD` as it was. Without ruff in the project interpreter, the analysis and reformat steps are skipped and the line says so.

`LITEBRISK_IDE_SMOKE_COMMIT_HOLD=diff` stops with the partly chosen diff and the commit options shown; `ask` stops at the analysis' question in the Commit window (needs ruff).

It prints a `smoke-commit: …` line per check, `smoke-commit: FAIL …` for a failed one and `smoke-commit: done` at the end, then quits. On a folder that is already a repository it prints why and quits without changing anything.

### `LITEBRISK_IDE_SMOKE_GITX=1`

Folder: empty only. Creates a repository in it and commits.

Checks Annotate with Git Blame, Conflicts and Merge after a conflicting `git merge`, Stash / Unstash (a file's diff, Apply, and Drop with its confirmation: `Esc` cancels only the question, `Enter` drops), Show History for a file and a selection, Git log filters (including real clicks on the Branch and User filters), Compare with Branch, Show Diff with Working Tree, Rollback of one of two files, Push to a bare repository next to the folder (`<folder>-origin.git`), Fetch and Update Project from a second clone, Merge into Current, Cherry-Pick and Undo Commit with a draft in the Commit window (the draft stays; Undo Commit adds the commit's message after it), Delete and Force Delete of branches. Steps that finish in the background are waited for (up to 5 s each); a step that never finishes prints `FAIL timed out …`.

`LITEBRISK_IDE_SMOKE_GITX_HOLD=annotate|merge|stash|history|log|logmenu|push` stops at that phase.

### `LITEBRISK_IDE_SMOKE_REBASE=1`

Folder: empty only. Creates a repository with four commits (`c1`..`c4`).

Opens Interactively Rebase from Here… on `c2` and drives it with keys: `S` on `c3` (the message editor shows both messages, a new one is typed after `Tab`), `R` on `c4` with a new message, `Alt+↑` / `Alt+↓`, then `Ctrl+Enter`. Checks the log (`c4, reworded`, `c2 and c3`, `c1`) and that the squashed commit has both files. Then rebases from the root with `E` on `c1`: while stopped, the branch label reads "Rebasing main 1/3" and VCS Operations starts with Continue Rebase, Skip Commit and Abort Rebase; Continue Rebase finishes it. Exits with 1 on a failure. `=hold` leaves the dialog open with the squash and reword set up.

### `LITEBRISK_IDE_SMOKE_CLONE=1`

Folder: empty. Makes `src repo` and a bare copy `bare repo.git` in it, opens Get from Version Control…, sets the parent directory to `clones`, types the bare repository's path as the URL, checks that Directory becomes `clones\bare repo`, clones, and checks the files and the This Window / New Window question. Cloning again into the same folder must be refused. Exits with 1 on a failure. No network: the GitHub list is not loaded under a smoke. `=hold` leaves the dialog open with the URL typed.

## Database

### `LITEBRISK_IDE_SMOKE_DB=<sql>`

Runs the SQL in the console of the first data source, prints the result and opens the data of the first table. Then folds and unfolds the first data source with real Windows mouse clicks on its arrow. `examples/demo_project` has a SQLite data source `shop.db` (see [building.md](building.md)).

### `LITEBRISK_IDE_SMOKE_DB_MORE=1` (with `LITEBRISK_IDE_SMOKE_DB`)

Folder: `examples/demo_project` with a fresh `data/shop.db` (`cargo run -p db --example make_demo`). Writes `ddl/…/main.orders.sql` in the config folder and changes rows of `orders` and `customers`.

After the `LITEBRISK_IDE_SMOKE_DB` steps: the keys, foreign keys, indexes and triggers of `orders` in the tree; Jump to DDL; the data tab's three pages (500, 500, 200 rows), a sort by `total` descending and a WHERE filter; an edit of a cell, a new row and a deleted row, the SQL preview and the submit, then a failing submit that changes nothing; and an error in the second statement of the console, with its line and column and the caret on it. Prints `smoke-db: ok …` or `smoke-db: FAIL …` per check. `=tree` and `=grid` stop after the tree or the grid, for screenshots.

### Live servers

`cargo test -p db -- --ignored` runs `postgres_live`, `postgres_live_tree_and_edits` and `mysql_live` against the servers in `LITEBRISK_IDE_TEST_PG_URL` and `LITEBRISK_IDE_TEST_MYSQL_URL` (they skip when unset). They create and drop their own schema or tables. For PostgreSQL in a container on dev-server, reached through an SSH tunnel (Git Bash):

```sh
ssh dev-server 'docker run -d --name litebrisk-pg-test --label litebrisk.test=1 -e POSTGRES_PASSWORD=litebrisk -p 127.0.0.1:55432:5432 postgres:16-alpine'
ssh -N -L 55432:127.0.0.1:55432 dev-server &
LITEBRISK_IDE_TEST_PG_URL=postgresql://postgres:litebrisk@127.0.0.1:55432/postgres cargo test -p db -- --ignored postgres_live
kill %1; ssh dev-server 'docker rm -f litebrisk-pg-test'
```

## Settings, history and TODO

### `LITEBRISK_IDE_SMOKE_SETTINGS=1`

Checks the Settings dialog (live preview, `Esc`, OK and saving), font zoom (kept after an edit and Cancel), `.editorconfig` (creates and deletes it in the project root, writes `ec_smoke/ec.py` and `tabs.mk`) and Local History, then restores default settings.

### `LITEBRISK_IDE_SMOKE_SETTINGS_HOLD=1`

Leaves the Settings dialog open.

### `LITEBRISK_IDE_SMOKE_TODO=1`

Folder: empty. Writes `app.py`, `pkg/`, `notes.md` and an ignored `build/`.

Checks the TODO list, adding a TODO and saving, `Enter` navigation and collapsing. `=hold` leaves the window open.

## Memory

### `LITEBRISK_IDE_SMOKE_MEMBUDGET=1`

Folder: a copy of the project. Writes `mb_flood.py` and `mb_tabs/`.

Runs a script that prints 200,000 lines, opens and closes 50 tabs, runs Find in Files, and prints the working set, private bytes and the number of live child processes. Exits with code 1 if the working set is over budget (250 MB by default, `=<MB>` sets another). `=hold` leaves the window open.

Between opening and closing the tabs, background tabs drop their syntax trees, as idle tabs do after a few minutes. The line before the tab totals shows how much that frees.

### `LITEBRISK_IDE_SMOKE_SOAK=1`

Folder: a copy of the project. Writes `soak/` and makes the folder a Git repository if it is not one.

A long session in a loop, to find leaks: 10 minutes by default, `=<minutes>` sets another length. Each cycle opens 20 files, edits and undoes each, and closes them, runs a short script, opens a Terminal tab and closes it, runs Find in Files, opens and closes Search Everywhere, and reloads Git. After each cycle it prints private bytes, working set, handles, threads, GDI and USER objects, child processes and live editors. At the end it prints the growth per cycle (the first 3 cycles are warm-up and do not count) and the child processes still alive. It always exits with 0: read the numbers.

`LITEBRISK_IDE_SMOKE_SOAK_STEPS=files,run,terminal,find,search,git` runs only the listed steps, to find which one grows. With all steps a cycle takes about 6 s. Caches fill for the first few minutes, so the slope over the second half (least squares) is the line that tells a leak. "heap" is what Rust code holds, counted by the allocator; the rest of private memory is mostly GPU and font buffers, which swing by a few MB. A clean 30-minute run grows by 0 handles and 0 editors per cycle, with a heap slope near 0.

`LITEBRISK_IDE_SMOKE_SOAK_SITES=1` also samples allocations from halfway on and, at the end, lists where the ones still alive were made, biggest first. For function names and lines, build with debug info in a separate target folder, so the usual smoke build is kept: `CARGO_TARGET_DIR=target-dbg CARGO_PROFILE_SMOKE_DEBUG=line-tables-only CARGO_PROFILE_SMOKE_STRIP=none cargo build --profile smoke -p litebrisk-ide --features smoke`.

### `LITEBRISK_IDE_SMOKE_PULLS=1`

Folder: a Git repository whose `origin` is a GitHub repository with open pull requests, for example `git init` plus `git remote add origin https://github.com/cli/cli.git` (no commits needed), on a branch that is not pushed. `gh` has to be signed in; with a fresh `APPDATA`, set `GH_CONFIG_DIR` to the real `%APPDATA%\GitHub CLI`.

Opens Git › View Pull Requests and waits for the list and the first pull request with its diff. It goes through the tabs, checks that `Down` selects the next pull request, then opens Create Pull Request…, which has to say the branch is not pushed and fill in the default branch as the base. Nothing is created. Exits with code 1 on a failure. `=hold` leaves the window open; `LITEBRISK_IDE_SMOKE_PULLS_TAB=overview|files|checks` closes the form and shows that tab, for screenshots. `LITEBRISK_IDE_SMOKE_PULLS_WRITE=comment,line,review,merge` then opens the write bar for each step and takes it up to its question, never sending: a comment, a pending comment on the first added line, a Request changes review that carries it, and the merge bar (the last one stays open with `=hold`).

The live test `cargo test -p git -- --ignored live_writes` does send. It writes only to the repository named by `LITEBRISK_IDE_PR_TEST_REPO` (`owner/name`, a scratch one), on its pull request `LITEBRISK_IDE_PR_TEST_PR`: a comment, a line comment and a reply, resolve and unresolve, and a review. It never merges. Without `LITEBRISK_IDE_PR_TEST_REPO` it sends nothing.

### `LITEBRISK_IDE_SMOKE_SEQCONV=1|hold`

Writes `tools.txt` with three lines in the project and puts three carets in it. Insert Sequence: the default 1, 2, 3, then the live preview with start 8 and width 2, hex FE with step 10, a bad step (the preview is taken back and the Step field is flagged), `Esc`, `Enter`, and one undo that removes it all. Then Base64, URL, Python escape and an invalid JSON minify on two selections, Copy MD5 of both, the Alt+Enter list on a selection and a bad Base64 decode that changes nothing. Prints `ok` or `FAIL` for each. `=hold` leaves the Insert Sequence popup open, for screenshots.

### `LITEBRISK_IDE_SMOKE_TEXTTOOLS=1|report`

On an empty folder. Writes a 1,000,000-line file and runs every Edit › Lines operation through its action, timing each from the request to the edit and checking that one Undo restores the text. Then Replace All with a million matches (time and one-step undo), the regex case escapes (`\U$1\E`, `\u${name}`), the inline replace preview, Extended mode (`\t`) and a Replace Set. Prints `smoke-texttools:` lines; exits with code 1 when a check fails, a Lines operation takes over 600 ms or Replace All over 1 s. `=report` only prints.

### `LITEBRISK_IDE_SMOKE_TYPING=1|report`

Folder: empty. Set `LITEBRISK_IDE_TSC` for the TypeScript part.

Writes a 5,000-line Python file and a 3,000-line TypeScript file and runs Find in Files (its results stay in the Find window). In each file, once its language server has checked it, it types a line of code as real key presses, about 16 a second. Each key is timed from the moment it is posted to the paint of the first frame that shows it, split into the input queue, the wait for the frame, the frame itself and the wait for the next display refresh (from DWM's timing). It also prints at which refresh after the key the change is on screen, frames over 30 ms with their slowest parts, and the slowest parts per frame. Exits with code 1 when the key-to-frame p95 is over 16 ms or a key or a frame took over 50 ms; `=report` only prints. `LITEBRISK_IDE_PAINT_ON_TICK=1` turns off painting right after a key, to compare with GPUI's own scheduling.

### `LITEBRISK_IDE_SMOKE_PROJMEM=<file>;<file>`

Folder: a copy of a real, medium-sized project. Set `LITEBRISK_IDE_TSC` when a file is TS / JS.

Opens the files (paths relative to the project), so their language servers start: ty for Python, TypeScript for TS / JS. It waits until the servers are ready, gives them 15 s to check the project, then samples the working set of Litebrisk IDE and every process it started for 30 s. It prints the peak and each server's memory. Exits with code 1 above the budget: 400 MB by default (the target in [goals.md](goals.md)); `LITEBRISK_IDE_SMOKE_PROJMEM_MB` sets another.

### `LITEBRISK_IDE_SMOKE_VISION=1|hold`

Folder: a copy of `examples/demo_project`. Opens `app/models.py` and checks the Code Vision lines ("10 usages", "1 usage", "no usages" …) above its classes, functions and methods (at the top, then at the end of the file, since only the definitions on screen are counted), the rows they take (one each, the label's row maps to the line under it, the caret stays at 1:1), a click on the label of `save` (the caret on the name, then Find Usages), a new use of `save` saved in `app/main.py` (the count goes up), a use typed into the file itself plus a new function (counted at once), a folded class (its methods' labels hidden), Soft-Wrap turned on (the same rows) and the setting turned off (no labels, no extra rows). Exits with code 1 on a failure. `=hold` leaves the labels on screen, for screenshots.

### `LITEBRISK_IDE_SMOKE_AUTOTEST=1|hold`

Folder: empty, with a Python interpreter. Writes `test_auto.py`, runs it as a unittest configuration, turns Toggle Auto-test on for its tab and saves a change that breaks the test: no run starts before the delay, then a run starts by itself and fails. With Auto-test off again a save starts nothing. Exits with code 1 on a failure. `=hold` stays open with Auto-test on, for screenshots.

### `LITEBRISK_IDE_SMOKE_SETTINGSZIP=1|export|import`

Folder: empty; set `APPDATA` to an empty temporary folder. Writes settings, a keymap, a file template and a dictionary, opens Export Settings… (checks the parts offered) and writes the zip. Then changes the settings, deletes the keymap and the templates, imports the zip and checks that everything is back, that the replaced `settings.json` was kept as `settings.json.bak` and that the dialog asks for a restart for the dictionary. Exits with code 1 on a failure. `=export` / `=import` leave that dialog open, for screenshots.

### `LITEBRISK_IDE_SMOKE_ZEN=1|df|zen`

Folder: empty. Opens a file with the Project and Problems windows open, enters Distraction Free Mode, then Zen Mode, then leaves it, checking each time what is hidden and that the text is centered (equal space on both sides of the right-margin-wide text). After leaving, the layout and the text position are as before. Exits with code 1 on a failure. `=df` / `=zen` stay in that mode, for screenshots. The smoke does not make the window full screen.
