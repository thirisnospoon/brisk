//! Where parsing one file spends its time: `cargo run --release -p brisk-index --example parse_time -- <file.py>`.
use brisk_syntax::{Lang, SyntaxTree};
use std::time::Instant;
fn main() {
    let p = std::path::PathBuf::from(std::env::args().nth(1).unwrap());
    let text = std::fs::read_to_string(&p).unwrap();
    for _ in 0..3 {
        let t = Instant::now();
        let tree = SyntaxTree::new(Lang::Python);
        let t1 = t.elapsed();
        let mut tree = tree;
        tree.parse(&text);
        println!("new {t1:?}, parse {:?}", t.elapsed() - t1);
    }
    let mut tree = SyntaxTree::new(Lang::Python);
    tree.parse(&text);
    let t = Instant::now();
    let o = tree.outline(&text);
    println!("outline {:?} ({})", t.elapsed(), o.len());
    let t = Instant::now();
    let v = tree.module_variables(&text);
    println!("vars    {:?} ({})", t.elapsed(), v.len());
}
