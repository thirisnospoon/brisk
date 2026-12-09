//! The release maintainer's tool for the signed update manifest (see `brisk_update::manifest`
//! and docs/building.md).
//!
//! ```text
//! cargo run -p brisk-update --example update-sign -- keygen <key file>
//! cargo run -p brisk-update --example update-sign -- pubkey <key file>
//! cargo run -p brisk-update --example update-sign -- sign <key file> <zip> <version>
//! cargo run -p brisk-update --example update-sign -- verify <zip> [<public key>]
//! ```
//!
//! A key file is the 32-byte ed25519 seed as 64 hex digits on one line. It is the secret:
//! keep it out of the repository, in a password manager or a GitHub secret.

use brisk_update::manifest;
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "usage: update-sign <command>

commands:
  keygen <key file>                  write a new secret key (the file must not exist) and print
                                     its public key, the line for UPDATE_PUBLIC_KEYS
  pubkey <key file>                  print the public key of a key file
  sign <key file> <zip> <version>    write <zip>.sig.json, the signed manifest of the release
  verify <zip> [<public key>]        check <zip> against <zip>.sig.json as an update would, with
                                     the keys built into brisk-update or the one given";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let res = match args.as_slice() {
        ["keygen", file] => keygen(Path::new(file)),
        ["pubkey", file] => manifest::read_key_file(Path::new(file)).and_then(|s| manifest::public_key_of(&s)).map(|k| println!("{k}")),
        ["sign", file, zip, version] => sign(Path::new(file), Path::new(zip), version),
        ["verify", zip] => verify(Path::new(zip), None),
        ["verify", zip, key] => verify(Path::new(zip), Some(key)),
        ["-h" | "--help" | "help"] => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("update-sign: {e}");
            ExitCode::FAILURE
        }
    }
}

fn keygen(file: &Path) -> Result<(), String> {
    let seed = manifest::new_seed()?;
    let public = manifest::public_key_of(&seed)?;
    // create_new: never overwrite a key, the only copy of which may be this file.
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(file).map_err(|e| format!("cannot create {}: {e}", file.display()))?;
    f.write_all(manifest::key_file_text(&seed).as_bytes()).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    println!("Wrote the secret key to {}. Keep it out of the repository.", file.display());
    println!("Public key: {public}");
    println!("In crates/brisk-update/src/lib.rs: pub const UPDATE_PUBLIC_KEYS: &[&str] = &[\"{public}\"];");
    Ok(())
}

fn sign(file: &Path, zip: &Path, version: &str) -> Result<(), String> {
    let seed = manifest::read_key_file(file)?;
    let public = manifest::public_key_of(&seed)?;
    let key = manifest::public_key(&public).ok_or("not an ed25519 key")?;
    let out = manifest::sign_zip(&seed, zip, version)?;
    // Read back as an update reads it.
    let m = manifest::verify_zip(zip, &[key])?;
    println!("Wrote {} ({} files, version {}), signed with {public}", out.display(), m.files.len(), m.version);
    if !brisk_update::UPDATE_PUBLIC_KEYS.iter().any(|k| manifest::public_key(k) == Some(key)) {
        eprintln!("warning: this key is not in UPDATE_PUBLIC_KEYS of this source tree, so a Brisk built from it will not install this release in place");
    }
    Ok(())
}

fn verify(zip: &Path, key: Option<&str>) -> Result<(), String> {
    let keys = match key {
        Some(k) => vec![manifest::public_key(k).ok_or_else(|| format!("{k} is not a public key (64 hex digits)"))?],
        None => brisk_update::UPDATE_PUBLIC_KEYS.iter().filter_map(|k| manifest::public_key(k)).collect(),
    };
    let m = manifest::verify_zip(zip, &keys)?;
    println!("OK: {} is Brisk {} for {}, {} files, as signed", zip.display(), m.version, m.platform, m.files.len());
    Ok(())
}
