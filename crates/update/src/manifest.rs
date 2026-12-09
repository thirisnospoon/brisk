//! The signed update manifest: what a release's zip and every file in it must be, signed
//! with an ed25519 key whose public half is compiled into Litebrisk IDE.
//!
//! A release publishes `<zip name>.sig.json` ([`SUFFIX`]) next to its zip. The file is JSON:
//!
//! ```json
//! { "signed": "<the body, as a string>", "key": "<public key, hex>", "signature": "<hex>" }
//! ```
//!
//! The ed25519 signature covers exactly the bytes of [`CONTEXT`] followed by the UTF-8 bytes
//! of `signed`. The verifier checks those bytes before it parses anything in them, so no
//! canonical JSON is needed: what was signed is the string itself. `key` only says which key
//! signed it; the verifier tries each key it trusts. The body, once verified, is JSON:
//!
//! ```json
//! { "format": 1, "product": "litebrisk-ide", "version": "0.7.3", "platform": "windows-x64",
//!   "zip": { "name": "litebrisk-ide-0.7.3-windows-x64.zip", "size": 39224176, "sha256": "<hex>" },
//!   "files": [ { "path": "litebrisk-ide-0.7.3-windows-x64/litebrisk-ide.exe", "size": 25000000, "sha256": "<hex>" } ] }
//! ```
//!
//! `files` lists every file of the zip as `tar` unpacks it, with `/` between folders; the
//! update installs only when the unpacked files are exactly these, with these hashes.
//!
//! A key file (for the release maintainer, never in the repository) is the 32-byte ed25519
//! seed as 64 hex digits on one line; `update-sign keygen` writes one.

use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};
use std::path::{Path, PathBuf};

/// The name ending of the manifest asset: `litebrisk-ide-0.7.3-windows-x64.zip.sig.json`.
pub const SUFFIX: &str = ".sig.json";
/// What the signed bytes start with, so that a signature made with the key for something
/// else can never pass as a manifest's.
pub const CONTEXT: &[u8] = b"litebrisk-ide-update-manifest-v1\n";
/// The body's `format`.
const FORMAT: u64 = 1;
/// The body's `product`.
pub const PRODUCT: &str = "litebrisk-ide";
/// A manifest is a few hundred kB at most (debugpy has some hundreds of files).
pub const MAX_BYTES: u64 = 8 * 1024 * 1024;

/// One file of the package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    /// Relative to the folder the zip is unpacked into, `/` between folders.
    pub path: String,
    pub size: u64,
    /// Lowercase hex.
    pub sha256: String,
}

/// A manifest whose signature was verified (from [`Manifest::verify`]) or that is about to
/// be signed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    /// `0.7.3`, without a `v`.
    pub version: String,
    /// `windows-x64`.
    pub platform: String,
    pub zip_name: String,
    pub zip_size: u64,
    pub zip_sha256: String,
    pub files: Vec<FileEntry>,
}

/// `bytes` as lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Hex digits (either case) as bytes.
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// A public key written as 64 hex digits; `None` for anything else (a placeholder).
pub fn public_key(text: &str) -> Option<[u8; 32]> {
    unhex(text)?.try_into().ok()
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The SHA-256 of a file, lowercase hex.
pub fn sha256_file(p: &Path) -> Result<String, String> {
    use sha2::Digest;
    let mut f = std::fs::File::open(p).map_err(|e| format!("cannot read {}: {e}", p.display()))?;
    let mut h = sha2::Sha256::new();
    std::io::copy(&mut f, &mut h).map_err(|e| format!("cannot read {}: {e}", p.display()))?;
    Ok(hex(&h.finalize()))
}

/// Random bytes from the system.
pub(crate) fn random<const N: usize>() -> Result<[u8; N], String> {
    use ring::rand::SecureRandom;
    let mut b = [0u8; N];
    ring::rand::SystemRandom::new().fill(&mut b).map_err(|_| "the system gave no random bytes".to_string())?;
    Ok(b)
}

/// A new secret key: the 32-byte seed.
pub fn new_seed() -> Result<[u8; 32], String> {
    random()
}

fn keypair(seed: &[u8; 32]) -> Result<Ed25519KeyPair, String> {
    Ed25519KeyPair::from_seed_unchecked(seed).map_err(|_| "not an ed25519 key".to_string())
}

/// The public key of `seed`, as 64 hex digits (what goes into `UPDATE_PUBLIC_KEYS`).
pub fn public_key_of(seed: &[u8; 32]) -> Result<String, String> {
    Ok(hex(keypair(seed)?.public_key().as_ref()))
}

/// The text of a key file: the seed as hex, one line.
pub fn key_file_text(seed: &[u8; 32]) -> String {
    format!("{}\n", hex(seed))
}

/// Reads a key file: 64 hex digits, surrounding whitespace ignored.
pub fn read_key_file(p: &Path) -> Result<[u8; 32], String> {
    let text = std::fs::read_to_string(p).map_err(|e| format!("cannot read the key file {}: {e}", p.display()))?;
    unhex(&text).and_then(|b| b.try_into().ok()).ok_or_else(|| format!("{} is not a key file (64 hex digits, the ed25519 seed)", p.display()))
}

/// Whether `p` is a relative path of plain names separated by `/`.
fn safe_path(p: &str) -> bool {
    !p.is_empty() && p.split('/').all(crate::safe_name)
}

impl Manifest {
    fn body(&self) -> String {
        let files: Vec<serde_json::Value> = self.files.iter().map(|f| serde_json::json!({ "path": f.path, "size": f.size, "sha256": f.sha256 })).collect();
        serde_json::json!({
            "format": FORMAT,
            "product": PRODUCT,
            "version": self.version,
            "platform": self.platform,
            "zip": { "name": self.zip_name, "size": self.zip_size, "sha256": self.zip_sha256 },
            "files": files,
        })
        .to_string()
    }

    /// The manifest file, signed with `seed`.
    pub fn sign(&self, seed: &[u8; 32]) -> Result<String, String> {
        let pair = keypair(seed)?;
        let body = self.body();
        let mut msg = CONTEXT.to_vec();
        msg.extend_from_slice(body.as_bytes());
        let sig = pair.sign(&msg);
        let v = serde_json::json!({ "signed": body, "key": hex(pair.public_key().as_ref()), "signature": hex(sig.as_ref()) });
        Ok(serde_json::to_string_pretty(&v).unwrap_or_default() + "\n")
    }

    /// The manifest in `file`, if its signature verifies with one of `keys`. Nothing in the
    /// body is read before that.
    pub fn verify(file: &[u8], keys: &[[u8; 32]]) -> Result<Manifest, String> {
        if keys.is_empty() {
            return Err("this Litebrisk IDE has no key to verify updates with".into());
        }
        let v: serde_json::Value = serde_json::from_slice(file).map_err(|_| "the signed manifest is not valid JSON".to_string())?;
        let (Some(body), Some(sig)) = (v.get("signed").and_then(|x| x.as_str()), v.get("signature").and_then(|x| x.as_str()).and_then(unhex)) else {
            return Err("the signed manifest has no signature".into());
        };
        let mut msg = CONTEXT.to_vec();
        msg.extend_from_slice(body.as_bytes());
        if !keys.iter().any(|k| UnparsedPublicKey::new(&ED25519, k).verify(&msg, &sig).is_ok()) {
            return Err("the manifest's signature does not verify with this Litebrisk IDE's update key".into());
        }
        Self::parse_body(body)
    }

    fn parse_body(body: &str) -> Result<Manifest, String> {
        let bad = |what: &str| format!("the signed manifest has a bad {what}");
        let v: serde_json::Value = serde_json::from_str(body).map_err(|_| bad("body"))?;
        if v.get("format").and_then(|x| x.as_u64()) != Some(FORMAT) {
            return Err("the signed manifest is of a format this Litebrisk IDE does not know".into());
        }
        if v.get("product").and_then(|x| x.as_str()) != Some(PRODUCT) {
            return Err("the signed manifest is not for Litebrisk IDE".into());
        }
        let s = |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
        let version = s(&v, "version").filter(|x| !x.is_empty()).ok_or_else(|| bad("version"))?;
        let platform = s(&v, "platform").filter(|x| !x.is_empty()).ok_or_else(|| bad("platform"))?;
        let zip = v.get("zip").ok_or_else(|| bad("zip"))?;
        let zip_name = s(zip, "name").filter(|n| crate::safe_name(n)).ok_or_else(|| bad("zip name"))?;
        let zip_size = zip.get("size").and_then(|x| x.as_u64()).ok_or_else(|| bad("zip size"))?;
        let zip_sha256 = s(zip, "sha256").filter(|h| is_sha256(h)).ok_or_else(|| bad("zip checksum"))?;
        let mut files = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for f in v.get("files").and_then(|x| x.as_array()).ok_or_else(|| bad("file list"))? {
            let path = s(f, "path").filter(|p| safe_path(p)).ok_or_else(|| bad("file path"))?;
            let size = f.get("size").and_then(|x| x.as_u64()).ok_or_else(|| bad("file size"))?;
            let sha256 = s(f, "sha256").filter(|h| is_sha256(h)).ok_or_else(|| bad("file checksum"))?;
            if !seen.insert(path.clone()) {
                return Err(bad("file list (a file twice)"));
            }
            files.push(FileEntry { path, size, sha256 });
        }
        if files.is_empty() {
            return Err(bad("file list (no files)"));
        }
        Ok(Manifest { version, platform, zip_name, zip_size, zip_sha256, files })
    }
}

/// Every entry under `root`: regular files as (`a/b.txt`, full path). A link or anything
/// else that is neither a file nor a folder is an error.
pub fn tree(root: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((d, prefix)) = stack.pop() {
        for e in std::fs::read_dir(&d).map_err(|e| format!("cannot read {}: {e}", d.display()))? {
            let e = e.map_err(|e| format!("cannot read {}: {e}", d.display()))?;
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = format!("{prefix}{name}");
            let t = std::fs::symlink_metadata(e.path()).map_err(|e| format!("cannot read {rel}: {e}"))?.file_type();
            if t.is_dir() && !t.is_symlink() {
                stack.push((e.path(), format!("{rel}/")));
            } else if t.is_file() && !t.is_symlink() {
                out.push((rel, e.path()));
            } else {
                return Err(format!("{rel} is not a plain file"));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Whether the files under `root` are exactly `files`, with their sizes and hashes.
pub fn check_tree(root: &Path, files: &[FileEntry]) -> Result<(), String> {
    let want: std::collections::BTreeMap<&str, &FileEntry> = files.iter().map(|f| (f.path.as_str(), f)).collect();
    let found = tree(root)?;
    for (rel, path) in &found {
        let Some(f) = want.get(rel.as_str()) else {
            return Err(format!("{rel} is not in the signed manifest"));
        };
        let size = std::fs::metadata(path).map_err(|e| format!("cannot read {rel}: {e}"))?.len();
        if size != f.size || sha256_file(path)? != f.sha256 {
            return Err(format!("{rel} does not match the signed manifest"));
        }
    }
    let found: std::collections::BTreeSet<&str> = found.iter().map(|(r, _)| r.as_str()).collect();
    if let Some(missing) = files.iter().find(|f| !found.contains(f.path.as_str())) {
        return Err(format!("{} is missing from the update", missing.path));
    }
    Ok(())
}

/// The manifest of `zip` (`litebrisk-ide-<version>-<platform>.zip`), its file list read by
/// unpacking it the way the update does. Windows (where `tar` reads zips).
pub fn of_zip(zip: &Path, version: &str) -> Result<Manifest, String> {
    let version = version.trim().trim_start_matches(['v', 'V']).to_string();
    let zip_name =
        zip.file_name().and_then(|n| n.to_str()).filter(|n| crate::safe_name(n)).ok_or_else(|| format!("{} has no plain file name", zip.display()))?;
    let platform = zip_name
        .strip_prefix(&format!("litebrisk-ide-{version}-"))
        .and_then(|r| r.strip_suffix(".zip"))
        .filter(|p| !p.is_empty())
        .ok_or_else(|| format!("{zip_name} is not named litebrisk-ide-{version}-<platform>.zip"))?
        .to_string();
    let tmp = std::env::temp_dir().join(format!("litebrisk-update-sign-{}-{}", std::process::id(), hex(&random::<8>()?)));
    std::fs::create_dir_all(&tmp).map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
    let res = (|| {
        crate::unpack(zip, &tmp)?;
        let mut files = Vec::new();
        for (path, full) in tree(&tmp)? {
            let size = std::fs::metadata(&full).map_err(|e| format!("cannot read {path}: {e}"))?.len();
            files.push(FileEntry { path, size, sha256: sha256_file(&full)? });
        }
        if files.is_empty() {
            return Err(format!("{zip_name} is empty"));
        }
        let zip_size = std::fs::metadata(zip).map_err(|e| format!("cannot read {}: {e}", zip.display()))?.len();
        Ok(Manifest { version, platform, zip_name: zip_name.to_string(), zip_size, zip_sha256: sha256_file(zip)?, files })
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    res
}

/// Where the manifest of `zip` goes: `<zip>.sig.json` next to it.
pub fn path_for(zip: &Path) -> PathBuf {
    let mut s = zip.as_os_str().to_os_string();
    s.push(SUFFIX);
    PathBuf::from(s)
}

/// Signs `zip` as the release of `version` with the key `seed` and writes `<zip>.sig.json`.
/// Returns its path.
pub fn sign_zip(seed: &[u8; 32], zip: &Path, version: &str) -> Result<PathBuf, String> {
    let text = of_zip(zip, version)?.sign(seed)?;
    let out = path_for(zip);
    std::fs::write(&out, text).map_err(|e| format!("cannot write {}: {e}", out.display()))?;
    Ok(out)
}

/// Checks `zip` against `<zip>.sig.json` as an update would: the signature with one of
/// `keys`, the zip's checksum, and every file in it. For the maintainer, before uploading.
pub fn verify_zip(zip: &Path, keys: &[[u8; 32]]) -> Result<Manifest, String> {
    let sig = path_for(zip);
    let bytes = std::fs::read(&sig).map_err(|e| format!("cannot read {}: {e}", sig.display()))?;
    let m = Manifest::verify(&bytes, keys)?;
    let name = zip.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if m.zip_name != name {
        return Err(format!("the manifest is for {}, not {name}", m.zip_name));
    }
    let size = std::fs::metadata(zip).map_err(|e| format!("cannot read {}: {e}", zip.display()))?.len();
    if size != m.zip_size || sha256_file(zip)? != m.zip_sha256 {
        return Err(format!("{name} does not match the signed manifest"));
    }
    let tmp = std::env::temp_dir().join(format!("litebrisk-update-verify-{}-{}", std::process::id(), hex(&random::<8>()?)));
    std::fs::create_dir_all(&tmp).map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
    let res = crate::unpack(zip, &tmp).and_then(|_| check_tree(&tmp, &m.files));
    let _ = std::fs::remove_dir_all(&tmp);
    res.map(|_| m)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const SEED: [u8; 32] = [7; 32];
    const OTHER: [u8; 32] = [9; 32];

    pub(crate) fn key(seed: &[u8; 32]) -> [u8; 32] {
        public_key(&public_key_of(seed).unwrap()).unwrap()
    }

    fn sample() -> Manifest {
        Manifest {
            version: "9.9.9".into(),
            platform: "windows-x64".into(),
            zip_name: "litebrisk-ide-9.9.9-windows-x64.zip".into(),
            zip_size: 10,
            zip_sha256: "ab".repeat(32),
            files: vec![FileEntry { path: "litebrisk-ide-9.9.9-windows-x64/litebrisk-ide.exe".into(), size: 7, sha256: "cd".repeat(32) }],
        }
    }

    #[test]
    fn a_signature_verifies() {
        let file = sample().sign(&SEED).unwrap();
        assert_eq!(Manifest::verify(file.as_bytes(), &[key(&SEED)]).unwrap(), sample());
        // Any of several keys (a rotation) will do.
        assert_eq!(Manifest::verify(file.as_bytes(), &[key(&OTHER), key(&SEED)]).unwrap(), sample());
    }

    #[test]
    fn a_wrong_key_or_no_key_fails() {
        let file = sample().sign(&SEED).unwrap();
        assert!(Manifest::verify(file.as_bytes(), &[key(&OTHER)]).unwrap_err().contains("does not verify"));
        assert!(Manifest::verify(file.as_bytes(), &[]).unwrap_err().contains("no key"));
    }

    #[test]
    fn a_tampered_manifest_fails() {
        let file = sample().sign(&SEED).unwrap();
        let k = [key(&SEED)];
        // The body changed: another version, another checksum.
        for (from, to) in [("9.9.9", "9.9.8"), (&"cd".repeat(32)[..], &"ce".repeat(32)[..])] {
            let changed = file.replacen(from, to, 1);
            assert_ne!(changed, file);
            assert!(Manifest::verify(changed.as_bytes(), &k).is_err(), "{from} -> {to}");
        }
        // The signature changed, or is gone.
        let v: serde_json::Value = serde_json::from_str(&file).unwrap();
        let sig = v["signature"].as_str().unwrap();
        let flipped = format!("{}{}", if sig.starts_with('0') { "1" } else { "0" }, &sig[1..]);
        assert!(Manifest::verify(file.replace(sig, &flipped).as_bytes(), &k).is_err());
        assert!(Manifest::verify(br#"{"signed": "{}"}"#, &k).unwrap_err().contains("no signature"));
        assert!(Manifest::verify(b"not json", &k).is_err());
        // A body signed without the context prefix is not a manifest signature.
        let pair = keypair(&SEED).unwrap();
        let body = sample().body();
        let bare = serde_json::json!({ "signed": body, "signature": hex(pair.sign(body.as_bytes()).as_ref()) }).to_string();
        assert!(Manifest::verify(bare.as_bytes(), &k).is_err());
    }

    #[test]
    fn a_signed_but_malformed_body_fails() {
        let k = [key(&SEED)];
        for f in [
            Manifest { files: vec![], ..sample() },
            Manifest { zip_name: "../x.zip".into(), ..sample() },
            Manifest { zip_sha256: "AB".repeat(32), ..sample() },
            Manifest { files: vec![FileEntry { path: "a/../../x".into(), size: 1, sha256: "cd".repeat(32) }], ..sample() },
        ] {
            let file = f.sign(&SEED).unwrap();
            assert!(Manifest::verify(file.as_bytes(), &k).unwrap_err().contains("bad"), "{f:?}");
        }
    }

    #[test]
    fn keys_and_key_files() {
        assert_eq!(public_key("placeholder"), None);
        assert_eq!(public_key(&"0".repeat(63)), None);
        assert_eq!(unhex("0aFf"), Some(vec![10, 255]));
        let d = std::env::temp_dir().join(format!("litebrisk-update-keyfile-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let seed = new_seed().unwrap();
        assert_ne!(seed, new_seed().unwrap());
        std::fs::write(d.join("k"), key_file_text(&seed)).unwrap();
        assert_eq!(read_key_file(&d.join("k")).unwrap(), seed);
        std::fs::write(d.join("bad"), "not a key").unwrap();
        assert!(read_key_file(&d.join("bad")).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_unpacked_files_must_be_exactly_the_manifest() {
        let d = std::env::temp_dir().join(format!("litebrisk-update-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("Litebrisk IDE/lib")).unwrap();
        std::fs::write(d.join("Litebrisk IDE/litebrisk-ide.exe"), "exe").unwrap();
        std::fs::write(d.join("Litebrisk IDE/lib/ty.exe"), "ty").unwrap();
        let entry = |p: &str| {
            let full = d.join(p);
            FileEntry { path: p.into(), size: std::fs::metadata(&full).unwrap().len(), sha256: sha256_file(&full).unwrap() }
        };
        let files = vec![entry("Litebrisk IDE/litebrisk-ide.exe"), entry("Litebrisk IDE/lib/ty.exe")];
        check_tree(&d, &files).unwrap();
        // An inner file changed, with the same size.
        std::fs::write(d.join("Litebrisk IDE/lib/ty.exe"), "tY").unwrap();
        assert!(check_tree(&d, &files).unwrap_err().contains("lib/ty.exe does not match"));
        std::fs::write(d.join("Litebrisk IDE/lib/ty.exe"), "ty").unwrap();
        // A file that is not in the manifest.
        std::fs::write(d.join("Litebrisk IDE/lib/extra.dll"), "x").unwrap();
        assert!(check_tree(&d, &files).unwrap_err().contains("extra.dll is not in the signed manifest"));
        std::fs::remove_file(d.join("Litebrisk IDE/lib/extra.dll")).unwrap();
        // A file of the manifest that is not there.
        std::fs::remove_file(d.join("Litebrisk IDE/lib/ty.exe")).unwrap();
        assert!(check_tree(&d, &files).unwrap_err().contains("missing"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A zip made with `tar`, as the release's: `<d>/litebrisk-ide-<version>-windows-x64.zip` holding
    /// `files` under its top folder.
    #[cfg(windows)]
    pub(crate) fn make_zip(d: &Path, version: &str, files: &[(&str, &str)]) -> PathBuf {
        let top = format!("litebrisk-ide-{version}-windows-x64");
        let src = d.join("src");
        let _ = std::fs::remove_dir_all(&src);
        for (p, text) in files {
            let p = src.join(&top).join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let zip = d.join(format!("{top}.zip"));
        let _ = std::fs::remove_file(&zip);
        let st = std::process::Command::new(crate::system_tool("tar")).current_dir(&src).args(["-a", "-c", "-f"]).arg(&zip).arg(&top).status().unwrap();
        assert!(st.success());
        zip
    }

    #[cfg(windows)]
    #[test]
    fn sign_and_verify_a_zip() {
        let d = std::env::temp_dir().join(format!("litebrisk-update-signzip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let zip = make_zip(&d, "9.9.9", &[("litebrisk-ide.exe", "new exe"), ("lib/ty.exe", "new ty")]);
        assert!(sign_zip(&SEED, &zip, "8.0.0").unwrap_err().contains("is not named"));
        let sig = sign_zip(&SEED, &zip, "v9.9.9").unwrap();
        assert_eq!(sig.file_name().unwrap(), "litebrisk-ide-9.9.9-windows-x64.zip.sig.json");
        let m = verify_zip(&zip, &[key(&SEED)]).unwrap();
        assert_eq!((m.version.as_str(), m.platform.as_str()), ("9.9.9", "windows-x64"));
        let paths: Vec<&str> = m.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["litebrisk-ide-9.9.9-windows-x64/lib/ty.exe", "litebrisk-ide-9.9.9-windows-x64/litebrisk-ide.exe"]);
        assert!(verify_zip(&zip, &[key(&OTHER)]).is_err());
        // Another zip under the same name.
        make_zip(&d, "9.9.9", &[("litebrisk-ide.exe", "evil exe"), ("lib/ty.exe", "new ty")]);
        assert!(verify_zip(&zip, &[key(&SEED)]).unwrap_err().contains("does not match"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
