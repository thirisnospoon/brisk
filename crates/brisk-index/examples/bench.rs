//! `cargo run --release -p brisk-index --example bench -- <project folder> [query…]`
//!
//! Times what opening a project costs with and without the saved index: walking the folder,
//! building the symbol index from nothing, saving it, reading it back, building it again
//! from the saved one (nothing changed), and a few queries over it. The index goes to a
//! temporary folder that is removed at the end. Then the same for the trigram index of Find
//! in Files, with queries timed against the full scan.

use brisk_index::SymbolIndex;
use brisk_project::FileList;
use std::time::Instant;

fn ms(t: Instant) -> String {
    format!("{:.1} ms", t.elapsed().as_secs_f64() * 1000.)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let root = std::path::PathBuf::from(args.next().expect("a project folder"));
    let queries: Vec<String> = {
        let q: Vec<String> = args.collect();
        if q.is_empty() {
            ["get", "Request", "parse_args", "xyzzy"].map(String::from).to_vec()
        } else {
            q
        }
    };
    let cache = std::env::temp_dir().join(format!("brisk-index-bench-{}", std::process::id()));
    let base = brisk_index::cache_file(&cache, &root, "symbols");

    let t = Instant::now();
    let list = FileList::scan(&root);
    println!("walk:             {} ({} files)", ms(t), list.files.len());

    let t = Instant::now();
    let idx = SymbolIndex::build(&list, None);
    println!("cold build:       {} ({} symbols)", ms(t), idx.len());

    let t = Instant::now();
    idx.save(&base).unwrap();
    println!("save:             {} ({:.1} MB)", ms(t), idx.size() as f64 / 1e6);
    drop(idx);

    let t = Instant::now();
    let back = SymbolIndex::load(&base).expect("the saved index loads");
    println!("load (reopen):    {} ({} symbols, {} files)", ms(t), back.len(), back.file_count());

    let t = Instant::now();
    let files = back.file_list(&root);
    println!("file list from it {}", ms(t));
    drop(files);

    let t = Instant::now();
    let again = SymbolIndex::build(&list, Some(&back));
    println!("rebuild, no edits {} (stat of every file, nothing parsed)", ms(t));
    assert_eq!(again.len(), back.len());

    // A save: the file is named, nothing else is looked at.
    let one: std::collections::HashSet<String> = list.files.iter().filter(|f| f.ends_with(".py")).take(1).cloned().collect();
    let t = Instant::now();
    let up = SymbolIndex::update(&list, &back, &one);
    println!("update, one saved {} ({one:?})", ms(t));
    assert_eq!(up.len(), back.len());

    for q in &queries {
        let ql = q.to_lowercase();
        let t = Instant::now();
        let qb = ql.as_bytes();
        // As Search Everywhere compares: in place, ignoring ASCII case.
        let hits = (0..back.len() as u32).filter(|&i| back.name(i).as_bytes().windows(qb.len()).any(|w| w.eq_ignore_ascii_case(qb))).count();
        println!("query {q:<12} {} ({hits} names contain it)", ms(t));
    }
    if std::env::var_os("BRISK_BENCH_SLOW").is_some() {
        // The files that take longest to index on their own.
        let mut times: Vec<(f64, String)> = list
            .files
            .iter()
            .filter(|f| f.ends_with(".py"))
            .map(|f| {
                let one = FileList { root: root.clone(), files: vec![f.clone()] };
                let t = Instant::now();
                let _ = SymbolIndex::build(&one, None);
                (t.elapsed().as_secs_f64() * 1000., f.clone())
            })
            .collect();
        times.sort_by(|a, b| b.0.total_cmp(&a.0));
        let total: f64 = times.iter().map(|t| t.0).sum();
        println!("one by one: {total:.0} ms in all");
        for (t, f) in times.iter().take(8) {
            println!("  {t:8.1} ms  {f}");
        }
    }
    trigrams(&root, &list, &cache);
    let _ = std::fs::remove_dir_all(&cache);
}

/// The trigram index: build, save, reload, rebuild, and Find in Files queries with and
/// without it (the same matches, checked).
fn trigrams(root: &std::path::Path, list: &FileList, cache: &std::path::Path) {
    use brisk_index::TrigramIndex;
    use brisk_search::{Options, Query};
    use std::sync::atomic::AtomicBool;
    let base = brisk_index::cache_file(cache, root, "trigrams");
    let t = Instant::now();
    let idx = TrigramIndex::build(list, None);
    println!("trigrams: cold build {} ({} files)", ms(t), idx.file_count());
    let t = Instant::now();
    idx.save(&base).unwrap();
    println!("trigrams: save       {} ({:.1} MB)", ms(t), idx.size() as f64 / 1e6);
    drop(idx);
    let t = Instant::now();
    let idx = TrigramIndex::load(&base).expect("the saved index loads");
    println!("trigrams: load       {}", ms(t));
    let t = Instant::now();
    let again = TrigramIndex::build(list, Some(&idx));
    println!("trigrams: rebuild, no edits {}", ms(t));
    assert!(again.same_content(&idx));
    let one: std::collections::HashSet<String> = list.files.iter().filter(|f| f.ends_with(".py")).take(1).cloned().collect();
    let t = Instant::now();
    let up = TrigramIndex::update(list, &idx, &one);
    println!("trigrams: update, one saved {}", ms(t));
    assert!(up.same_content(&idx));
    let cases: [(&str, bool); 6] = [
        ("def parse_args", false),
        ("HTTPConnection", false),
        ("xyzzy_not_there", false),
        (r"class \w+Error\(", true),
        ("import (json|pickle)", true),
        (r"\d+\.\d+", true),
    ];
    for (q, regex) in cases {
        let o = Options { query: q.into(), regex, ..Default::default() };
        let query = Query::new(&o).unwrap();
        let no = AtomicBool::new(false);
        let t = Instant::now();
        let full = brisk_search::search(&list.root, &list.files, &query, usize::MAX, &no);
        let scan = ms(t);
        let t = Instant::now();
        let plan = brisk_index::plan(&o);
        let narrowed = idx.candidates(&plan, |_| false).map(|c| {
            let sub: Vec<String> = c.iter().map(|&i| list.files[i].clone()).collect();
            let mut r = brisk_search::search(&list.root, &sub, &query, usize::MAX, &no);
            r.matches.iter_mut().for_each(|m| m.file = c[m.file]);
            (r, c.len())
        });
        match narrowed {
            Some((r, n)) => {
                assert_eq!(r.matches, full.matches, "{q}");
                println!("find {q:<22} scan {scan:>10}  indexed {:>10} ({n} files read, {} matches)", ms(t), full.matches.len());
            }
            None => println!("find {q:<22} scan {scan:>10}  not narrowed ({} matches)", full.matches.len()),
        }
    }
}
