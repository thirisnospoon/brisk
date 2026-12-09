//! `cargo xtask <task>` (the alias is in `.cargo/config.toml`): Litebrisk IDE's release tasks, in Rust
//! so that they run wherever Cargo does.
//!
//! - `package-portable [--no-build]`: `dist/litebrisk-ide-<version>-windows-x64.zip` (see `package.rs`).
//! - `budget [options]`: size, startup and memory of the release build against its limits
//!   (see `budget.rs`, or `cargo xtask budget --help`).
//! - `package-setup [--no-build]`: `dist/litebrisk-ide-<version>-setup.exe`, the installer with the
//!   zip inside (see `setup.rs`).
//!
//! `scripts\package-portable.ps1` and `scripts\budget.ps1` are wrappers that call these.

mod budget;
mod package;
mod setup;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "usage: cargo xtask <task>

tasks:
  package-portable [--no-build]   build dist/litebrisk-ide-<version>-windows-x64.zip
  package-setup [--no-build]      build dist/litebrisk-ide-<version>-setup.exe (the zip too)
  budget [options]                check size, startup and memory (--help for the options)";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("package-portable") => package::run(&args[1..]),
        Some("package-setup") => setup::run(&args[1..]),
        Some("budget") => budget::run(&args[1..]),
        Some("-h" | "--help" | "help") => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// The repository root: the folder above `xtask/`.
fn root() -> PathBuf {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    here.parent().unwrap_or(here).to_path_buf()
}

/// `cargo <args>` in the repository root, with its output on the console.
fn cargo(args: &[&str]) -> Result<(), String> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = std::process::Command::new(cargo).args(args).current_dir(root()).status().map_err(|e| format!("cannot run cargo: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("cargo {} failed", args.join(" ")))
    }
}

/// Signs `file` with the command in `LITEBRISK_IDE_SIGN`, where `{file}` stands for the path; with
/// no `LITEBRISK_IDE_SIGN` the release stays unsigned. For example, with signtool and a certificate
/// in the store: `signtool sign /fd sha256 /tr http://time.certum.pl /td sha256 /a {file}`.
///
/// This Authenticode signature is for Windows (SmartScreen, "Verified publisher"); the in-app
/// update trusts the signed manifest of [`sign_update`] instead.
fn sign(file: &Path) -> Result<(), String> {
    let Ok(template) = std::env::var("LITEBRISK_IDE_SIGN") else {
        eprintln!("warning: LITEBRISK_IDE_SIGN is not set, {} stays unsigned", file.display());
        return Ok(());
    };
    let line = template.replace("{file}", &format!("\"{}\"", file.display()));
    let status = platform::process::command("cmd").arg("/C").arg(&line).status().map_err(|e| format!("cannot run the signing command: {e}"))?;
    if status.success() {
        println!("Signed {}", file.display());
        Ok(())
    } else {
        Err(format!("signing {} failed", file.display()))
    }
}

/// Writes `<zip>.sig.json`, the signed update manifest of `zip` (see
/// `update::manifest`), with the ed25519 key in the file named by
/// `LITEBRISK_IDE_UPDATE_KEY_FILE`. Without it the zip gets no manifest (with a warning), so local
/// builds still work; installed copies then refuse to update to it in place.
fn sign_update(zip: &Path, version: &str) -> Result<(), String> {
    let manifest = update::manifest::path_for(zip);
    // A manifest of an earlier build of the same version would not match this zip.
    let _ = std::fs::remove_file(&manifest);
    let Some(key) = std::env::var_os("LITEBRISK_IDE_UPDATE_KEY_FILE").filter(|k| !k.is_empty()) else {
        eprintln!("warning: LITEBRISK_IDE_UPDATE_KEY_FILE is not set, so {} gets no signed update manifest", zip.display());
        return Ok(());
    };
    let seed = update::manifest::read_key_file(Path::new(&key))?;
    let out = update::manifest::sign_zip(&seed, zip, version)?;
    let public = update::manifest::public_key_of(&seed)?;
    let key = update::manifest::public_key(&public).ok_or("not an ed25519 key")?;
    update::manifest::verify_zip(zip, &[key])?;
    println!("Signed update manifest {} (public key {public})", out.display());
    if !update::UPDATE_PUBLIC_KEYS.iter().any(|k| update::manifest::public_key(k) == Some(key)) {
        eprintln!(
            "warning: the key in LITEBRISK_IDE_UPDATE_KEY_FILE is not in UPDATE_PUBLIC_KEYS, so this Litebrisk IDE will not install the release in place"
        );
    }
    Ok(())
}

/// `bytes` in MB with one decimal, rounded half to even like PowerShell's `[math]::Round`.
fn mb(bytes: f64) -> f64 {
    (bytes / (1024.0 * 1024.0) * 10.0).round_ties_even() / 10.0
}

#[cfg(test)]
mod tests {
    #[test]
    fn megabytes_with_one_decimal() {
        assert_eq!(super::mb(39_023_187.0), 37.2);
        assert_eq!(super::mb(0.0), 0.0);
        assert_eq!(super::mb(1024.0 * 1024.0 * 26.0), 26.0);
    }
}
