//! Everything that differs between operating systems, behind one API per concern
//! (docs/architecture.md, `platform`). Each module keeps its Windows code in a
//! `windows` submodule selected by one `#[cfg]` on the `mod` line, or, where the difference
//! is a value rather than an API (a venv layout), in plain code tested on every OS. Callers
//! never need a `cfg` of their own.

pub mod clock;
pub mod dirs;
pub mod fonts;
pub mod fs;
pub mod install;
pub mod instance;
pub mod jsonrpc;
pub mod process;
pub mod python;
pub mod screen;
pub mod secrets;
pub mod shell;
pub mod spell;
pub mod stack;
pub mod thread;
pub mod trust;

/// Tests that need a tool on this machine (python, ty, ruff, debugpy, pytest, tsc) call this
/// when it is missing and return. By default they then pass, so `cargo test` works on any
/// machine; CI lists the tools it installs in `LITEBRISK_IDE_REQUIRE_TOOLS` (comma-separated, or
/// `all`), and a listed tool that is missing fails the test instead of skipping it.
pub fn skip_test(tool: &str, test: &str) {
    let required = std::env::var("LITEBRISK_IDE_REQUIRE_TOOLS").unwrap_or_default();
    if required.split(',').map(str::trim).any(|t| t == tool || t == "all") {
        panic!("{test}: {tool} is missing, and LITEBRISK_IDE_REQUIRE_TOOLS requires it");
    }
    eprintln!("SKIPPED {test}: {tool} not found");
}
