//! Where an unresolved name can be imported from, as PyCharm's "Import this name": the
//! modules of the project and of the installed packages that define it at their top level,
//! the project's first.

use crate::symbols::SymbolIndex;

/// Where an import comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    Project,
    /// An installed package (site-packages).
    Package,
}

/// The module a file of site-packages is imported as: `pkg/sub/mod.py` is `pkg.sub.mod`,
/// `pkg/__init__.pyi` is `pkg`. None for a file that cannot be imported by name (a folder
/// like `foo-1.0` or a name with a dash).
pub fn module_of(rel: &str) -> Option<String> {
    let stem = rel.strip_suffix(".pyi").or_else(|| rel.strip_suffix(".py"))?;
    let stem = stem.strip_suffix("/__init__").unwrap_or(stem);
    let parts: Vec<&str> = stem.split('/').collect();
    let ident = |p: &&str| !p.is_empty() && !p.starts_with(|c: char| c.is_ascii_digit()) && p.chars().all(|c| c == '_' || c.is_alphanumeric());
    (parts.iter().all(ident) && stem != "__init__").then(|| parts.join("."))
}

/// The files of `index` (ids) that define `name` at their top level.
pub fn defining_files(index: &SymbolIndex, name: &str) -> Vec<u32> {
    let mut files: Vec<u32> =
        (0..index.len() as u32).filter(|&i| index.name(i) == name).filter(|&i| index.get(i).container.is_empty()).map(|i| index.get(i).file).collect();
    files.sort_unstable();
    files.dedup();
    files
}

/// The order the candidates are offered in: the project's modules, then the packages'; in
/// each, public modules before those with a `_private` part, modules outside tests before
/// those in them, shallower before deeper, then by name. A package module that is also a
/// project module is offered once, as the project's.
pub fn rank(project: &[String], packages: &[String]) -> Vec<(String, Origin)> {
    let key = |m: &String| {
        let parts: Vec<&str> = m.split('.').collect();
        let private = parts.iter().any(|p| p.starts_with('_'));
        let test = parts.iter().any(|p| matches!(*p, "test" | "tests" | "testing") || p.starts_with("test_"));
        (private, test, parts.len(), m.clone())
    };
    let mut out: Vec<(String, Origin)> = Vec::new();
    for (list, origin) in [(project, Origin::Project), (packages, Origin::Package)] {
        let mut v: Vec<&String> = list.iter().collect();
        v.sort_by_key(|m| key(m));
        v.dedup();
        for m in v {
            if !out.iter().any(|(o, _)| o == m) {
                out.push((m.clone(), origin));
            }
        }
    }
    out
}

/// The top-level modules of the standard library (Python 3.14's `sys.stdlib_module_names`).
const STDLIB: &str = concat!(
    "__future__ _abc _aix_support _android_support _apple_support _ast _ast_unparse _asyncio _bisect ",
    "_blake2 _bz2 _codecs _codecs_cn _codecs_hk _codecs_iso2022 _codecs_jp _codecs_kr _codecs_tw ",
    "_collections _collections_abc _colorize _compat_pickle _contextvars _csv _ctypes _curses ",
    "_curses_panel _datetime _dbm _decimal _elementtree _frozen_importlib _frozen_importlib_external ",
    "_functools _gdbm _hashlib _heapq _hmac _imp _interpchannels _interpqueues _interpreters _io ",
    "_ios_support _json _locale _lsprof _lzma _markupbase _md5 _multibytecodec _multiprocessing ",
    "_opcode _opcode_metadata _operator _osx_support _overlapped _pickle _posixshmem _posixsubprocess ",
    "_py_abc _py_warnings _pydatetime _pydecimal _pyio _pylong _pyrepl _queue _random ",
    "_remote_debugging _scproxy _sha1 _sha2 _sha3 _signal _sitebuiltins _socket _sqlite3 _sre _ssl ",
    "_stat _statistics _string _strptime _struct _suggestions _symtable _sysconfig _thread ",
    "_threading_local _tkinter _tokenize _tracemalloc _types _typing _uuid _warnings _weakref ",
    "_weakrefset _winapi _wmi _zoneinfo _zstd abc annotationlib antigravity argparse array ast ",
    "asyncio atexit base64 bdb binascii bisect builtins bz2 cProfile calendar cmath cmd code codecs ",
    "codeop collections colorsys compileall compression concurrent configparser contextlib ",
    "contextvars copy copyreg csv ctypes curses dataclasses datetime dbm decimal difflib dis doctest ",
    "email encodings ensurepip enum errno faulthandler fcntl filecmp fileinput fnmatch fractions ",
    "ftplib functools gc genericpath getopt getpass gettext glob graphlib grp gzip hashlib heapq hmac ",
    "html http idlelib imaplib importlib inspect io ipaddress itertools json keyword linecache locale ",
    "logging lzma mailbox marshal math mimetypes mmap modulefinder msvcrt multiprocessing netrc nt ",
    "ntpath nturl2path numbers opcode operator optparse os pathlib pdb pickle pickletools pkgutil ",
    "platform plistlib poplib posix posixpath pprint profile pstats pty pwd py_compile pyclbr pydoc ",
    "pydoc_data pyexpat queue quopri random re readline reprlib resource rlcompleter runpy sched ",
    "secrets select selectors shelve shlex shutil signal site smtplib socket socketserver sqlite3 ",
    "sre_compile sre_constants sre_parse ssl stat statistics string stringprep struct subprocess ",
    "symtable sys sysconfig syslog tabnanny tarfile tempfile termios textwrap this threading time ",
    "timeit tkinter token tokenize tomllib trace traceback tracemalloc tty turtle turtledemo types ",
    "typing unicodedata unittest urllib uuid venv warnings wave weakref webbrowser winreg winsound ",
    "wsgiref xml xmlrpc zipapp zipfile zipimport zlib zoneinfo ",
);

/// The section an import belongs to, in the order isort and PyCharm put them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Section {
    Future,
    Stdlib,
    ThirdParty,
    Project,
    Relative,
}

fn section(module: &str, project: &dyn Fn(&str) -> bool) -> Section {
    let top = module.split('.').next().unwrap_or(module);
    if module.starts_with('.') {
        Section::Relative
    } else if top == "__future__" {
        Section::Future
    } else if project(top) {
        Section::Project
    } else if STDLIB.split_ascii_whitespace().any(|m| m == top) {
        Section::Stdlib
    } else {
        Section::ThirdParty
    }
}

/// An import statement of the block at the top of a module.
struct Stmt {
    start: usize,
    end: usize,
    section: Section,
    key: (bool, String),
}

/// The module an `import` / `from` line names, and whether it is a `from` import.
fn imported(line: &str) -> Option<(bool, String)> {
    let (from, rest) = match line.strip_prefix("from ") {
        Some(r) => (true, r),
        None => (false, line.strip_prefix("import ")?),
    };
    let m: String = rest.trim_start().chars().take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '.').collect();
    (!m.is_empty()).then_some((from, m))
}

/// Where the import statement `line` goes in `text`, as an insertion: in its section of the
/// import block at the top (standard library, installed packages, the project's modules for
/// which `project` says yes, relative imports), sorted in it (`import x` before `from x`,
/// then by module); a section the file does not have yet gets blank lines around it. Without
/// imports, after the module's docstring and leading comments.
pub fn place(text: &str, line: &str, project: &dyn Fn(&str) -> bool) -> (std::ops::Range<usize>, String) {
    let lines: Vec<(usize, &str)> = text
        .split_inclusive('\n')
        .scan(0, |at, l| {
            let s = *at;
            *at += l.len();
            Some((s, l))
        })
        .collect();
    let mut i = 0;
    let mut head_end = 0;
    // Comments (a shebang, an encoding) and the docstring.
    while i < lines.len() && (lines[i].1.trim().is_empty() || lines[i].1.starts_with('#')) {
        i += 1;
    }
    let t = lines.get(i).map_or("", |l| l.1.trim_start_matches(['r', 'R', 'u', 'U']));
    if let Some(q) = ["\"\"\"", "\'\'\'"].into_iter().find(|q| t.starts_with(q)) {
        let closed_here = t[3..].contains(q);
        if !closed_here {
            i += 1;
            while i < lines.len() && !lines[i].1.contains(q) {
                i += 1;
            }
        }
        i += 1;
        head_end = lines.get(i).map_or(text.len(), |l| l.0);
    } else if i > 0 {
        head_end = lines.get(i).map_or(text.len(), |l| l.0);
    }
    let mut stmts: Vec<Stmt> = Vec::new();
    while i < lines.len() {
        let (start, l) = lines[i];
        if l.trim().is_empty() || l.starts_with('#') {
            i += 1;
            continue;
        }
        let Some(key) = imported(l) else { break };
        // A parenthesized or continued statement runs to its last line.
        let mut j = i;
        let open = l.contains('(') && !l.contains(')');
        while j + 1 < lines.len() && ((open && !lines[j].1.contains(')')) || lines[j].1.trim_end().ends_with('\\')) {
            j += 1;
        }
        let end = lines[j].0 + lines[j].1.len();
        stmts.push(Stmt { start, end, section: section(&key.1, project), key: (key.0, key.1.to_lowercase()) });
        i = j + 1;
    }
    let Some((from, module)) = imported(line) else { return (head_end..head_end, format!("{line}\n")) };
    let sec = section(&module, project);
    let key = (from, module.to_lowercase());
    // A last line without a newline gets one first.
    let nl = |at: usize| if at > 0 && at == text.len() && !text.ends_with('\n') { "\n" } else { "" };
    if stmts.is_empty() {
        let rest = &text[head_end..];
        let tail = if rest.trim().is_empty() || rest.starts_with('\n') { "" } else { "\n" };
        return (head_end..head_end, format!("{}{line}\n{tail}", nl(head_end)));
    }
    let same: Vec<&Stmt> = stmts.iter().filter(|s| s.section == sec).collect();
    if let Some(last) = same.last() {
        if let Some(after) = same.iter().find(|s| s.key > key) {
            return (after.start..after.start, format!("{line}\n"));
        }
        return (last.end..last.end, format!("{}{line}\n", nl(last.end)));
    }
    match stmts.iter().rev().find(|s| s.section < sec) {
        Some(prev) => (prev.end..prev.end, format!("{}\n{line}\n", nl(prev.end))),
        None => {
            let next = &stmts[0];
            (next.start..next.start, format!("{line}\n\n"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn modules_of_package_files() {
        assert_eq!(module_of("requests/sessions.py").as_deref(), Some("requests.sessions"));
        assert_eq!(module_of("requests/__init__.py").as_deref(), Some("requests"));
        assert_eq!(module_of("six.py").as_deref(), Some("six"));
        assert_eq!(module_of("numpy/core/__init__.pyi").as_deref(), Some("numpy.core"));
        assert_eq!(module_of("foo-1.0/bar.py"), None);
        assert_eq!(module_of("pkg/1bad.py"), None);
        assert_eq!(module_of("__init__.py"), None);
        assert_eq!(module_of("README.txt"), None);
    }

    #[test]
    fn project_first_then_public_shallow_packages() {
        let project = s(&["app.models", "app._compat", "app.tests.factories", "app.api.v1.models"]);
        let packages = s(&["django.db.models", "django.db.models.base", "_pytest.compat", "django.test.utils", "app.models", "attr"]);
        let got: Vec<(String, Origin)> = rank(&project, &packages);
        let names: Vec<&str> = got.iter().map(|(m, _)| m.as_str()).collect();
        assert_eq!(
            names,
            [
                "app.models",
                "app.api.v1.models",
                "app.tests.factories",
                "app._compat",
                "attr",
                "django.db.models",
                "django.db.models.base",
                "django.test.utils",
                "_pytest.compat"
            ]
        );
        assert!(got[..4].iter().all(|(_, o)| *o == Origin::Project));
        assert!(got[4..].iter().all(|(_, o)| *o == Origin::Package));
    }

    #[test]
    fn duplicates_once() {
        assert_eq!(rank(&s(&["a.b", "a.b"]), &s(&["c", "c"])), vec![("a.b".to_string(), Origin::Project), ("c".to_string(), Origin::Package)]);
        assert!(rank(&[], &[]).is_empty());
    }

    fn placed(text: &str, line: &str) -> String {
        let project = |m: &str| m == "app";
        let (r, ins) = place(text, line, &project);
        format!("{}{ins}{}", &text[..r.start], &text[r.end..])
    }

    #[test]
    fn imports_go_to_their_section() {
        let t = "\"\"\"Entry point.\"\"\"\nimport os\nfrom pathlib import Path\n\na = 1\n";
        let one = placed(t, "from fakehttp.client import HttpClient");
        assert_eq!(one, "\"\"\"Entry point.\"\"\"\nimport os\nfrom pathlib import Path\n\nfrom fakehttp.client import HttpClient\n\na = 1\n");
        let two = placed(&one, "from app.models import Account");
        assert_eq!(two, "\"\"\"Entry point.\"\"\"\nimport os\nfrom pathlib import Path\n\nfrom fakehttp.client import HttpClient\n\nfrom app.models import Account\n\na = 1\n");
        // The other order gives the same file.
        let other = placed(&placed(t, "from app.models import Account"), "from fakehttp.client import HttpClient");
        assert_eq!(other, two);
        // Sorted within the section: `import` before `from`, then by module.
        assert_eq!(placed(t, "import json"), "\"\"\"Entry point.\"\"\"\nimport json\nimport os\nfrom pathlib import Path\n\na = 1\n");
        assert_eq!(
            placed(t, "from collections import OrderedDict"),
            "\"\"\"Entry point.\"\"\"\nimport os\nfrom collections import OrderedDict\nfrom pathlib import Path\n\na = 1\n"
        );
        assert_eq!(placed(t, "from typing import Any"), "\"\"\"Entry point.\"\"\"\nimport os\nfrom pathlib import Path\nfrom typing import Any\n\na = 1\n");
        // A section before every one the file has.
        assert_eq!(placed("import requests\n\nx = 1\n", "import os"), "import os\n\nimport requests\n\nx = 1\n");
        assert_eq!(placed("import os\n", "from __future__ import annotations"), "from __future__ import annotations\n\nimport os\n");
        assert_eq!(placed("import os\nfrom . import util\n", "from app import db"), "import os\n\nfrom app import db\nfrom . import util\n");
    }

    #[test]
    fn files_without_imports_and_odd_blocks() {
        assert_eq!(placed("", "import os"), "import os\n");
        assert_eq!(placed("print(1)\n", "import os"), "import os\n\nprint(1)\n");
        assert_eq!(placed("\"\"\"Doc.\"\"\"\n\nprint(1)\n", "import os"), "\"\"\"Doc.\"\"\"\nimport os\n\nprint(1)\n");
        assert_eq!(
            placed("#!/usr/bin/env python\n\"\"\"Doc\nmore.\n\"\"\"\nx = 1\n", "import os"),
            "#!/usr/bin/env python\n\"\"\"Doc\nmore.\n\"\"\"\nimport os\n\nx = 1\n"
        );
        // A parenthesized import is one statement; no newline at the end of the file.
        let t = "from os.path import (\n    join,\n    split,\n)\nimport zlib";
        assert_eq!(placed(t, "import requests"), "from os.path import (\n    join,\n    split,\n)\nimport zlib\n\nimport requests\n");
        assert_eq!(placed(t, "import abc"), "import abc\nfrom os.path import (\n    join,\n    split,\n)\nimport zlib");
        // Code after the imports ends the block: an import below it is not looked at.
        assert_eq!(placed("import os\nx = 1\nimport sys\n", "import json"), "import json\nimport os\nx = 1\nimport sys\n");
    }
}
