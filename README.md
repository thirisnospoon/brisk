<p align="center">
  <img src="docs/images/litebrisk-ide-logo.png" width="96" height="96" alt="Litebrisk IDE logo">
</p>

<h1 align="center">Litebrisk IDE: a lightweight, open-source PyCharm alternative</h1>

<p align="center">
  A fast, native Python IDE written in Rust, for developers who like the PyCharm workflow
  but not the sound of their laptop fan.
</p>

<p align="center">
  <a href="https://github.com/thirisnospoon/litebrisk-ide/releases/latest"><img src="https://img.shields.io/github/v/release/thirisnospoon/litebrisk-ide?include_prereleases&label=release" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-blue" alt="Platform: Windows 10/11 x64">
  <img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-green" alt="License: MIT or Apache-2.0">
</p>

<p align="center">
  <b><a href="https://github.com/thirisnospoon/litebrisk-ide/releases/latest">Download for Windows</a></b>
  · <a href="docs/features.md">Features</a>
  · <a href="#frequently-asked-questions">FAQ</a>
  · <a href="docs/building.md">Build from source</a>
</p>

Litebrisk IDE is a free, open-source Python IDE. It keeps PyCharm's window layout, default
keymap and action names, so your habits carry over, and it is written from scratch
in Rust on [GPUI](https://www.gpui.rs/), the GPU-rendered UI framework behind the Zed
editor. The IDE is a single 25 MB executable, opens a project in under half a second,
and the IDE process itself uses about 70 MB of memory while idle (the language servers run as
separate processes; [details](#performance-and-memory-usage)). Probably less than the
browser tab you are reading this in.

> [!WARNING]
> **Litebrisk IDE is in early development (version 0.7.x) and still raw.** Expect bugs, missing
> features and rough edges. Only Windows builds exist. Settings and file formats may
> change between versions. The full list of gaps is in
> [What it does not do (yet)](#what-it-does-not-do-yet).
> Bug reports are very welcome: [open an issue](https://github.com/thirisnospoon/litebrisk-ide/issues).
> It is raw. Not "rare steak" raw anymore, more "medium rare, ask the chef" raw.

Raw, but already useful: you can write, run, test and debug real Python in it, and the
JavaScript and TypeScript next to it. The best
time to try it is now, while your bug report still changes the plan instead of landing in
a backlog of 4,000 issues. Star the repository so you do not lose it, or click **Watch →
Custom → Releases** to hear when a new version is out.

![Litebrisk IDE lightweight Python IDE with the project tree, a Python file open in the editor, inlay hints and the PyCharm-style toolbar](docs/images/litebrisk-ide.png)

## Why Litebrisk IDE?

Full IDEs are great at Python. They also bring a JVM or a browser engine, hundreds of
megabytes of memory before you open a file, and background indexing you can hear from the
next room through the laptop fan. Lightweight editors start instantly, and then you spend
an evening assembling twelve extensions and learning new shortcuts.

Litebrisk IDE aims at the middle:

- **Native and small.** Compiled Rust, no JVM, no Electron. One executable plus the
  Python tools it drives; an installer if you want Start menu entries, a portable zip
  if you do not.
- **Familiar.** PyCharm's layout, keymap (Ctrl+B, Shift+F6, Alt+Enter, double Shift
  and the rest), run configurations and tool windows. It can import your existing
  `.idea` run configurations and data sources.
- **Python first.** Completion, navigation, inspections, refactoring, the debugger,
  test runners and the package manager are built in and work out of the box. The web
  side of a Python project (JS, TS, Vue, HTML, CSS) gets real code insight too.
- **Measured.** Size, startup time and memory are checked against fixed limits before
  every release (see below), and leaks with a long-session soak test. If the IDE gets
  fatter, we notice before you do.

Litebrisk IDE is an independent project and is not a copy of PyCharm's code. It reproduces
behaviour and shortcuts; the code, icons and artwork are its own.

## Performance and memory usage

Measured with `cargo xtask budget` on 0.7.3 (release build), Windows 11 Pro,
AMD Ryzen 7 7735HS, 28 GB RAM, opening the bundled `examples\demo_project`. Every
launch uses a fresh settings folder. Numbers are working sets unless noted.

| Metric | 0.7.3 | Limit checked before each release |
|---|---|---|
| `litebrisk-ide.exe` size | 27.4 MB | 27 MB |
| Portable zip (with ty, ruff, debugpy) | 39.5 MB | 40 MB |
| Startup, process start to first frame with the project open | 0.26 s | 0.4 s |
| IDE process, idle, 5 s after start | 66 MB (78 MB private) | 110 MB |
| IDE process after opening and closing 50 tabs | 96 MB | 200 MB |
| ty language server, peak during that session (separate process) | 94 MB | not checked |
| ruff, peak during that session (separate process) | 10 MB | not checked |
| Medium project with ty and TypeScript's server, everything together | about 300 MB | 400 MB |
| Typing in a 5,000-line file with the language servers busy, key to frame (p95) | about 8 ms | 16 ms |

What these numbers do and do not say:

- The IDE process and its helpers are reported separately. ty (types, completion,
  navigation), ruff (inspections, formatting) and TypeScript's server run as child
  processes. Their memory grows with the size of your project; most figures above are
  for a small project. Language servers stop when idle and start again when needed.
- `litebrisk-ide.exe` is 0.4 MB over its own limit in this release: the signed-update check,
  archive extraction and the audit fixes added to it. Trimming it back is next.
- Of the 0.26 s to the first frame, most is GPUI bringing up the window and the GPU
  (`app_run`, about 115 ms). Yes, we are that petty about milliseconds.
- A key is drawn right after it is handled instead of on the next refresh tick, so it
  reaches the screen at the next refresh.
- A 10-minute session of opening files, running, searching and Git shows no growth in
  handles or threads, and memory settles after the caches fill.
- Litebrisk IDE has not been benchmarked against other IDEs here. If you compare, measure on
  your own machine and project.

We wanted a splash screen like PyCharm's: a nice logo, a progress bar, time to make tea.
Sadly, Litebrisk IDE opens a project in under half a second, and the splash would not get its
first frame on screen. We are not slowing the IDE down to show it.

## Features

The full list, including the places where Litebrisk IDE deliberately differs from PyCharm, is in
[docs/features.md](docs/features.md). In short:

**Editing**
- Multiple carets and column selection, Extend Selection (Ctrl+W), smart Enter and
  paste, Join Lines, folding, sticky lines, soft wraps, spell check.
- Notepad++-style text tools, made fast:
  - Edit › Lines: sort (also as numbers, by length, ignoring case), remove duplicate or
    empty lines, trim, reverse, shuffle, keep or delete the lines matching Find. A
    million lines in a few hundred milliseconds, one undo step.
  - Insert Sequence across carets (start, step, zero padding, decimal or hex, previewed
    live) and Convert Selection (Base64, URL, JSON pretty and minify, Python and JSON
    string escapes, MD5 and SHA-256).
  - Replace with `\U` / `\L` / `\u` case changes and named groups, an Extended mode
    (`\n`, `\t` without regex), a live preview of each replacement, and saved Replace
    Sets that run several replacements as one.
- Find and Replace with regex groups and Preserve case; matches on the scrollbar.
- A map-mode scrollbar as in Visual Studio: a miniature of the file with the error
  stripe on top, click or drag to scroll, a preview of the code on hover. It stays under
  a millisecond a frame on a file of a million lines.
- Live templates and postfix completion, Local History, scratch files.
- Markdown preview beside the editor (or instead of it), with highlighted code blocks,
  tables, local images and links that open project files.
- Compare any two files, or a file with the clipboard, in the side-by-side diff.
- Pictures open in a tab of their own; PDF and office documents in their system app; an
  archive offers to extract itself next to the original.
- Jupyter notebooks: code and Markdown cells with their outputs (text, errors, plots), run
  in a kernel of the project interpreter with Shift+Enter or Run All.
- Distraction Free and Zen modes; export and import of settings as one zip.
- Typing stays smooth in big files while language servers are busy: outline, reparse
  and folding of large files run in the background. Very long lines, such as those in a
  SQL dump, are drawn only where they are on screen, so scrolling stays smooth.

**Code insight** (through [ty](https://github.com/astral-sh/ty) and [ruff](https://github.com/astral-sh/ruff))
- Completion with auto-import, Go to Declaration (Ctrl+B), Go to Type Declaration,
  Find Usages, Quick Documentation, Parameter Info, inlay type hints, and a usages
  count above each function, class and method.
- Inspections with Alt+Enter quick fixes, Optimize Imports, Reformat Code (also on save).
- Alt+Enter on an unresolved name imports it from the project or an installed package,
  into its isort group.

**JavaScript, TypeScript and the web**
- JS and TS through TypeScript's own language server: completion, navigation, Find
  Usages, Rename, problems as you type. Biome and ESLint for linting, Volar for Vue,
  when the project has them.
- CSS classes, ids and variables across markup and styles, Tailwind class completion
  and hover.
- Vitest and Jest in the test tree; npm scripts in the gutter; debugging of pages in
  Chrome or Edge and of Node through the DevTools protocol, with source maps.

**Navigation and refactoring**
- Search Everywhere (double Shift) from an index saved on disk, so it answers as the
  project opens, including the classes and functions of installed packages. Go to
  File / Class / Symbol, File Structure, Recent Files and Locations, bookmarks.
- Find in Files narrowed by a trigram index, so large projects search fast.
- Rename (in place, or project-wide with a preview), Extract Variable / Constant /
  Method, Inline, Generate (`__init__`, `__repr__`, `__eq__`, properties),
  Override / Implement Methods, Move Statement, Surround With.

**Running and debugging**
- Run configurations for scripts, modules, pytest, unittest, FastAPI, Flask and Django,
  compatible with PyCharm's `.idea/runConfigurations`; gutter run marks.
- Python debugger (debugpy): breakpoints with conditions, exception breakpoints,
  stepping, Smart Step Into, Evaluate, Watches, inline values, Attach to Process,
  View as DataFrame.

**Remote and containers**
- SSH interpreters and Docker interpreters: runs, tests, debugging, coverage, the
  Python Console and Packages happen on the host or in the container.
- Dev containers (`devcontainer.json`, also Compose-based) with Features, forwarded
  ports and lifecycle commands. Docker in Services: containers, images, logs, Compose,
  local engines and engines over SSH, without Docker Desktop's CLI.

**Testing**
- Test tree with rerun of failed tests and test history, coverage, the cProfile profiler.
- Auto-test: a test run starts again by itself when you save.
- An HTTP client for `.http` files in PyCharm's format, with environments, and requests
  generated from the Endpoints window.

**Git and GitHub**
- Commit with partial commits by change or by line, checks before commit (reformat,
  optimize imports, ruff, tests), diff, three-way merge, annotate (blame), log with
  graph and filters, interactive rebase, branches, stash, push and pull, cherry-pick,
  reset, revert, and clone (Get from Version Control, with your GitHub repositories).
  Git runs through your own `git`, so credentials, hooks and LFS work as usual. The log
  stays fast on repositories with hundreds of thousands of commits.
- Pull Requests window through the GitHub CLI: list, conversation, files with review
  comments, checks, checkout, and new pull requests. Comment, review a diff line by line
  (single comments or a pending review), reply, resolve threads, approve or request
  changes, and merge (merge, squash or rebase) with the conflicts, failing checks and
  missing reviews shown first. Every write asks before it is sent.

**Database**
- Database window for PostgreSQL, MySQL / MariaDB and SQLite: data sources (imported
  from PyCharm's `.idea`, or found as `DATABASE_URL` in `.env`), a schema tree with keys,
  foreign keys, indexes and triggers, Jump to DDL, and an SQL console that puts the caret
  on an error.
- Results and Edit Data page through any number of rows, sort by a column header and
  filter with a WHERE field. Edit cells, add and delete rows, check the SQL, then submit
  it as one transaction or revert. Export as CSV, JSON or SQL INSERTs, copy as TSV.

**Python environments and tools**
- Interpreter selection, venv, uv and Poetry projects, Python Packages window, Python
  Console, terminal, TODO, Problems, Endpoints for Django, FastAPI and Flask.

### What it does not do (yet)

- Full code insight covers Python, JavaScript, TypeScript and Vue. JSON, TOML, YAML,
  HTML and CSS get highlighting and some navigation, other languages highlighting only.
- No plugins and no WSL interpreters. Notebooks cover running cells and their outputs, not
  widgets, interactive plots or debugging a cell.
- Windows only. GPUI runs on macOS and Linux, and Litebrisk IDE's OS-specific code sits behind
  one interface per concern, but the Linux build is not released yet.
- Far fewer features than PyCharm overall. It covers everyday editing, running,
  debugging, testing and Git for a Python project, not everything a full IDE does.

If you need plugins, Jupyter widgets and macOS today, PyCharm is right there, and we will
not be offended. Much.

## Litebrisk IDE, PyCharm and VS Code compared

A factual comparison of how the three are built and what they cover. It is not a
benchmark.

| | Litebrisk IDE | PyCharm | VS Code |
|---|---|---|---|
| Built with | Rust, native GPU-rendered UI (GPUI) | Java / Kotlin on the IntelliJ Platform (JVM) | TypeScript on Electron (Chromium, Node.js) |
| Python support | Built in; JS, TS and Vue through their own servers | Built in | Through extensions (Python, Pylance, debugger) |
| Keymap | PyCharm's default keymap | PyCharm | Its own; keymap extensions exist |
| Debugger, refactoring, Git, test runners | Yes, basic to solid | Yes, extensive | Yes, through extensions |
| Database, Docker, pull requests | Yes, basic | Yes (Professional) | Through extensions |
| Plugins | No | Large marketplace | Large marketplace |
| Remote development | SSH and Docker interpreters, dev containers | Yes | Yes |
| Platforms | Windows 10/11 x64 | Windows, macOS, Linux | Windows, macOS, Linux |
| License | MIT OR Apache-2.0 | Proprietary; free core features, paid Pro | Code - OSS is MIT; Microsoft's builds are proprietary |
| Maturity | Early (0.7.x) | Mature | Mature |

## Download and installation

**Requirements:** Windows 10 or 11, 64-bit. A Python interpreter on the machine to run
and debug code (Litebrisk IDE does not bundle Python itself).

The [latest release](https://github.com/thirisnospoon/litebrisk-ide/releases/latest) has two
downloads, the same Litebrisk IDE in both:

- **`litebrisk-ide-<version>-setup.exe`** installs Litebrisk IDE for your account, with no
  administrator rights: Start menu, "Open Folder in Litebrisk IDE" in Explorer, "Open with" for
  code files and the `litebrisk-ide` command (and `brisk`, its old name) in terminals, each of which you can turn off.
  Settings go to `%USERPROFILE%\Litebrisk IDE`.
- **`litebrisk-ide-<version>-windows-x64.zip`** is the portable version: unpack it anywhere and
  run `litebrisk-ide.exe`. Settings stay in a `data` folder next to the executable, so the
  folder can be moved or carried on a USB stick.

Both contain [ty](https://github.com/astral-sh/ty),
[ruff](https://github.com/astral-sh/ruff) and
[debugpy](https://github.com/microsoft/debugpy). Litebrisk IDE updates itself from GitHub
Releases (Help › Check for Updates).

**Coming from Brisk?** Litebrisk IDE is the new name of Brisk. Brisk does not update
to it: install Litebrisk IDE anew and uninstall Brisk. On the first start, settings are copied
from `%APPDATA%\Brisk` to `%USERPROFILE%\Litebrisk IDE`, and each project's `.brisk` folder
to `.litebrisk-ide`.

Windows SmartScreen will warn you about an unsigned executable from the internet. It is
right to be suspicious; we are just not paying for a code-signing certificate yet. Choose
"More info" → "Run anyway", or build from source and trust only yourself.

### Building from source

You need a stable Rust toolchain (MSVC on Windows) and PowerShell.

```powershell
git clone https://github.com/thirisnospoon/litebrisk-ide
cd litebrisk-ide
powershell -ExecutionPolicy Bypass -File scripts\fetch-tools.ps1     # ty and ruff into vendor\tools
powershell -ExecutionPolicy Bypass -File scripts\fetch-debugpy.ps1   # debugpy for the debugger
cargo run --release -p litebrisk-ide -- examples\demo_project
```

`scripts\package-portable.ps1` builds the release zip, and `cargo xtask package-setup`
builds both the zip and the installer. See
[docs/building.md](docs/building.md) for details and [docs/testing.md](docs/testing.md)
for the unit and UI smoke tests.

## Who is Litebrisk IDE for?

- Python developers who know PyCharm's shortcuts and want them in a lighter tool.
- People on laptops or machines with limited memory who need a low-memory Python IDE,
  or who keep several projects and other heavy apps open at once.
- Developers who prefer native desktop applications to Electron or JVM ones.
- Anyone who wants a free, open-source, portable Python IDE they can unpack and run.

If you need plugins, macOS or Linux, it is not there yet (Linux is next).

## Architecture and technology

The UI is one GPUI crate; everything else is a plain Rust library that can be tested
without a window. Language intelligence comes from proven external tools rather than
being re-implemented: [ty](https://github.com/astral-sh/ty) and TypeScript's server
over the Language Server Protocol, [ruff](https://github.com/astral-sh/ruff) for
linting and formatting, [debugpy](https://github.com/microsoft/debugpy) over the Debug
Adapter Protocol, and [tree-sitter](https://tree-sitter.github.io/) for highlighting and
structure. Language servers start when a file needs them and stop when idle or above a
memory cap. Child processes live in one Windows Job Object, so nothing outlives the IDE.

| Crate | Purpose |
|---|---|
| `litebrisk-ide` | Window, editor, tool windows, dialogs |
| `text` | Rope buffer, undo, encodings, smart editing |
| `syntax` | tree-sitter parsing, highlighting, folding, outline, intentions |
| `lsp` | Language server client and manager: ty, TypeScript, Biome, Volar, ESLint |
| `lint` | ruff integration |
| `format` | Reformat Code for files without a formatter in the project |
| `dap` | Debug Adapter Protocol client for debugpy, and a DevTools protocol adapter for browsers and Node |
| `settings` | User settings and `settings.json` |
| `run` | Run configurations (including `.idea` import), test runners, SSH and Docker interpreters, dev containers |
| `git` | Git through the `git` CLI, the commit-graph reader, GitHub pull requests through `gh` |
| `project` | Project tree and the fuzzy file index behind Go to File |
| `index` | Persistent indexes: symbols of the project and of installed packages, trigrams for Find in Files |
| `search` | Find / Replace in Files |
| `web` | Django, FastAPI and Flask routes; CSS and Tailwind awareness |
| `terminal` | ConPTY plus `alacritty_terminal` for VT emulation |
| `docker` | Docker Engine API client for Services and container interpreters |
| `db` | Database access (SQLite, PostgreSQL, MySQL) |
| `history` | Local History: file revisions and labels |
| `keymap` | Actions and the PyCharm keymap |
| `platform` | The OS-specific parts behind one API per concern: processes, Job Object, trash, secrets, thread priority |
| `update` | Updates from GitHub Releases: check, download, swap in the new files |
| `setup` | The Windows installer |
| `vm` | Groundwork for a Linux VM that runs containers without Docker Desktop (experimental, not used yet) |

Design notes are in [docs/architecture.md](docs/architecture.md).

## Frequently asked questions

**What is Litebrisk IDE?**
A lightweight, open-source Python IDE for Windows, written in Rust. It follows
PyCharm's layout, keymap and behaviour.

**Is Litebrisk IDE a free and open-source PyCharm alternative?**
Yes. It is free and licensed under MIT OR Apache-2.0. It is an alternative for
everyday Python work, not a full replacement for PyCharm (see the next answers).

**Is Litebrisk IDE lighter than PyCharm? How much RAM does it use?**
The IDE process uses about 70 MB while idle. With a medium project open and both ty and
TypeScript's server running, Litebrisk IDE and all its helpers together use about 300 MB. We
have not published side-by-side measurements with other IDEs; see
[Performance and memory usage](#performance-and-memory-usage).

**Is Litebrisk IDE written in Rust? Does it use Electron?**
It is written in Rust on GPUI and draws its UI on the GPU. There is no Electron,
browser engine or JVM.

**Does Litebrisk IDE support Python debugging?**
Yes, through debugpy: breakpoints, conditions, exception breakpoints, stepping,
Evaluate, Watches and Attach to Process.

**Does Litebrisk IDE support code completion and refactoring?**
Yes. Completion and navigation come from ty; Rename, Extract, Inline, Generate and
other refactorings are built in.

**Can Litebrisk IDE run on low-end computers?**
It is meant to be a fast Python IDE that is light on memory and CPU, but it has only
been tested on modern hardware so far. Reports from older machines are welcome; we
promise to read them faster than the old machine boots.

**Which operating systems does Litebrisk IDE support?**
Windows 10 and 11, 64-bit. A Linux build is in the works; macOS is not started.

**Can Litebrisk IDE replace PyCharm for everyday Python development?**
For everyday editing, running, debugging, testing and Git on a Python project, it is
worth a try today. Start with a side project, not the production hotfix at 2 a.m.

**What are the differences between Litebrisk IDE and VS Code?**
VS Code is a general-purpose editor on Electron that gets Python support from
extensions. Litebrisk IDE is a native, Python-only IDE with PyCharm's workflow built in, and
far less mature.

## Roadmap

- **Released:** everything in [docs/features.md](docs/features.md) that is in the
  latest release.
- **New in 0.7.4:** Brisk is now Litebrisk IDE, with a new logo; Jupyter notebooks;
  smooth scrolling through very long lines, such as those of a SQL dump.
- **New in 0.7.3:** partial commit by line and checks before commit; interactive
  rebase; Get from Version Control; Markdown preview; an HTTP client for `.http` files;
  Compare Files and Compare with Clipboard; usages counts above definitions; Auto-test;
  export and import of settings; Distraction Free and Zen modes; pictures, PDF, office
  files and archives open from the Project tree; faster typing in Markdown files.
- **New in 0.7.1:** a faster start: 0.19 s to the first frame instead of 0.28 s.
- **New in 0.7.0:** Notepad++-style text tools (Edit › Lines, Insert Sequence, Convert
  Selection, case changes, Extended mode and Replace Sets in Replace); a map-mode
  scrollbar as in Visual Studio; the Database window pages, sorts, filters, edits rows
  and exports; pull request comments, reviews and merge; a key reaches the screen in
  about 8 ms; a memory leak in long sessions fixed.
- **New in 0.6.0:** Search Everywhere from a saved index (also installed packages),
  Find in Files on a trigram index, imports with Alt+Enter, a Pull Requests window,
  a faster Git log, debugging in Chrome and Edge, Vitest and Jest, Vue and ESLint, CSS
  and Tailwind, smooth typing in big files, and fixes for two leaks in long sessions.
- **New in 0.5.x:** Docker in Services, Docker interpreters and dev containers with
  Features; JavaScript and TypeScript code insight; Biome; the installer.
- **New in 0.4.1:** updates from inside the app: a balloon when a new version is out, its
  release notes, and Update and Restart (Help › Check for Updates).
- **New in 0.4.0:** Litebrisk IDE's own folder picker for Open and New Project; darker consoles;
  a round of speed and memory work (the heavy session from 152 to 85 MB, the exe from
  26 to 22 MB).
- **New in 0.3.0:** uv and Poetry projects; Django, FastAPI and Flask navigation with an
  Endpoints window; SSH interpreters; Mark Directory as; a configurable keymap with
  PyCharm keymap import; animations and a round of interface polish.
- **In progress:** the Linux build.
- **Planned:** WSL interpreters; a local PostgreSQL with one click; Docker containers
  without Docker Desktop or WSL ([design](docs/design/containers.md)).
- **Idea:** LitebriskAPI, a FastAPI application generated from a visual model of entities
  and relations, which stays editable visually and by hand: an API in two clicks, three
  if you read the dialog ([design](docs/design/litebriskapi.md)).
- **Not started:** a macOS build, plugins.

## Contributing

Issues and pull requests are welcome.

- Bugs and feature requests: [GitHub issues](https://github.com/thirisnospoon/litebrisk-ide/issues).
  For a bug, include the Litebrisk IDE version, Windows version and steps to reproduce.
- Code: build with the steps above, run `cargo test --workspace`, and see
  [docs/testing.md](docs/testing.md) for the UI smoke tests. Keep changes inside the
  size and memory budget (`scripts\budget.ps1`).
- Code, comments and docs are in English. Bug reports may be emotional, as long as they
  include steps to reproduce.

## Relationship to JetBrains

Litebrisk IDE is an independent project and is not affiliated with, endorsed by or sponsored
by JetBrains. PyCharm is a trademark of JetBrains s.r.o. Litebrisk IDE reproduces PyCharm's
behaviour and shortcuts so that habits carry over; the code, icons and artwork are
its own.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.

Bundled third-party components keep their own licenses: Lucide icons (ISC),
ty and ruff (MIT), debugpy (MIT), and the Rust crates compiled into `litebrisk-ide.exe`.
Their full texts are in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt), which
`scripts\third-party-notices.ps1` regenerates and the release zip includes.
