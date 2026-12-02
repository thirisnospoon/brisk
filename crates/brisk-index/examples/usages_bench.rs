//! `cargo run --release -p brisk-index --example usages_bench -- <ty.exe> <project> <file> <name>`
//! (e.g. Python's `Lib` as the project and `test/support/__init__.py captured_stdout`)
//!
//! How long ty takes for Find Usages (and the references a Rename starts from) of the
//! function `name` defined in `file` (relative to the project): the first request, when ty
//! has to check the project first, and a second one. This decides whether Brisk needs a
//! usages index of its own.

use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [ty, root, file, name] = &a[..] else { panic!("ty.exe, project, file, name") };
    let (ty, root) = (PathBuf::from(ty), PathBuf::from(root));
    let path = root.join(file);
    let text = std::fs::read_to_string(&path).expect("the file");
    let line = text.lines().position(|l| l.trim_start().starts_with(&format!("def {name}("))).expect("the definition");
    let col = text.lines().nth(line).and_then(|l| l.find(name.as_str())).unwrap_or(0);
    let at = brisk_lint::Pos { line, col };
    let t = Instant::now();
    let server = brisk_lsp::Ty::start(&ty, &root, None, serde_json::Value::Null).expect("ty starts");
    server.did_open(&path, 1, &text);
    println!("start:            {:.0} ms", t.elapsed().as_secs_f64() * 1000.);
    for run in ["first", "second", "third"] {
        let t = Instant::now();
        let refs = futures::executor::block_on(server.references(&path, at)).expect("references");
        let files: std::collections::HashSet<_> = refs.iter().map(|r| r.path.clone()).collect();
        println!("references {run:<6} {:.0} ms ({} usages in {} files)", t.elapsed().as_secs_f64() * 1000., refs.len(), files.len());
    }
    let t = Instant::now();
    let edits = futures::executor::block_on(server.rename(&path, at, &format!("{name}_renamed"))).expect("rename");
    println!("rename edits      {:.0} ms ({} files)", t.elapsed().as_secs_f64() * 1000., edits.len());
}
