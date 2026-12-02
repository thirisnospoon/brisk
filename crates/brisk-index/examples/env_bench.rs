//! `cargo run --release -p brisk-index --example env_bench -- <site-packages folder>`
//!
//! Times the index of an environment's packages: the first build, reading it back (as every
//! other project with the same environment does), and the fingerprint check that tells
//! whether anything was installed since. The index goes to a temporary folder.

use std::time::Instant;

fn ms(t: Instant) -> String {
    format!("{:.1} ms", t.elapsed().as_secs_f64() * 1000.)
}

fn main() {
    let site = std::path::PathBuf::from(std::env::args().nth(1).expect("a site-packages folder"));
    let cache = std::env::temp_dir().join(format!("brisk-env-bench-{}", std::process::id()));
    let t = Instant::now();
    let fp = brisk_index::env::fingerprint(&site);
    println!("fingerprint:  {} ({} distributions, {fp:016x})", ms(t), brisk_index::env::installed(&site).len());
    let t = Instant::now();
    let e = brisk_index::env::load_or_build(&cache, &site).expect("a folder");
    println!("first build:  {} ({} files, {} symbols, {:.1} MB)", ms(t), e.files.files.len(), e.index.len(), e.index.size() as f64 / 1e6);
    drop(e);
    let t = Instant::now();
    let e = brisk_index::env::load_or_build(&cache, &site).expect("a folder");
    println!("read back:    {} (mapped: {})", ms(t), e.index.is_mapped());
    drop(e);
    let _ = std::fs::remove_dir_all(&cache);
}
