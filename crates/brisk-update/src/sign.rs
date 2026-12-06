//! Authenticode: who signed an exe, as Windows checks it (`WinVerifyTrust`, the check behind
//! "Verified publisher"). An update is held to the running exe's signature: when the running
//! brisk.exe is signed, the new one must carry a valid signature of the same publisher.

use std::path::Path;

/// The signature of an exe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signature {
    /// No Authenticode signature at all.
    Unsigned,
    /// A valid signature that chains to a trusted root; the signer's name.
    Signed(String),
    /// A signature that Windows rejects (a changed file, an untrusted or revoked
    /// certificate): the error code.
    Invalid(i32),
}

#[cfg(windows)]
pub fn signature(file: &Path) -> Signature {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{TRUST_E_NOSIGNATURE, TRUST_E_PROVIDER_UNKNOWN, TRUST_E_SUBJECT_FORM_UNKNOWN};
    use windows_sys::Win32::Security::Cryptography::{CertGetNameStringW, CERT_NAME_SIMPLE_DISPLAY_TYPE};
    use windows_sys::Win32::Security::WinTrust::{
        WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData, WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0,
        WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    };

    let wide: Vec<u16> = file.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: wide.as_ptr(),
        hFile: std::ptr::null_mut(),
        pgKnownSubject: std::ptr::null_mut(),
    };
    // SAFETY: zeroed is a valid WINTRUST_DATA (pointers null, flags 0); the fields that
    // matter are set below.
    let mut data: WINTRUST_DATA = unsafe { std::mem::zeroed() };
    data.cbStruct = std::mem::size_of::<WINTRUST_DATA>() as u32;
    data.dwUIChoice = WTD_UI_NONE;
    // No network round trip for revocation: the check runs on a background thread, but
    // must not hang on a CRL server.
    data.fdwRevocationChecks = WTD_REVOKE_NONE;
    data.dwProvFlags = WTD_CACHE_ONLY_URL_RETRIEVAL;
    data.dwUnionChoice = WTD_CHOICE_FILE;
    data.Anonymous = WINTRUST_DATA_0 { pFile: &mut info };
    data.dwStateAction = WTD_STATEACTION_VERIFY;
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: `data` and `info` outlive both calls; the state is closed below.
    let status = unsafe { WinVerifyTrust(std::ptr::null_mut(), &mut action, &mut data as *mut WINTRUST_DATA as *mut _) };
    let result = match status {
        0 => {
            let mut name = String::new();
            // SAFETY: the provider data belongs to the open state; every pointer is checked.
            unsafe {
                let prov = WTHelperProvDataFromStateData(data.hWVTStateData);
                let sgnr = if prov.is_null() { std::ptr::null_mut() } else { WTHelperGetProvSignerFromChain(prov, 0, 0, 0) };
                if !sgnr.is_null() && (*sgnr).csCertChain > 0 && !(*sgnr).pasCertChain.is_null() {
                    let cert = (*(*sgnr).pasCertChain).pCert;
                    if !cert.is_null() {
                        let mut buf = [0u16; 512];
                        let n = CertGetNameStringW(cert, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, std::ptr::null(), buf.as_mut_ptr(), buf.len() as u32);
                        if n > 1 {
                            name = String::from_utf16_lossy(&buf[..n as usize - 1]);
                        }
                    }
                }
            }
            if name.is_empty() {
                Signature::Invalid(0)
            } else {
                Signature::Signed(name)
            }
        }
        s if s == TRUST_E_NOSIGNATURE || s == TRUST_E_SUBJECT_FORM_UNKNOWN || s == TRUST_E_PROVIDER_UNKNOWN => Signature::Unsigned,
        s => Signature::Invalid(s),
    };
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    // SAFETY: closes the state the first call opened.
    unsafe { WinVerifyTrust(std::ptr::null_mut(), &mut action, &mut data as *mut WINTRUST_DATA as *mut _) };
    result
}

#[cfg(not(windows))]
pub fn signature(_file: &Path) -> Signature {
    Signature::Unsigned
}

/// Whether `new` may replace `running`: anything may replace an unsigned build (a
/// development or self-built exe has no publisher to hold the update to); a signed one
/// only by a valid signature of the same signer.
pub fn check(running: &Signature, new: &Signature) -> Result<(), String> {
    match (running, new) {
        (Signature::Signed(a), Signature::Signed(b)) if a == b => Ok(()),
        (Signature::Signed(a), Signature::Signed(b)) => Err(format!("the update is signed by \"{b}\", not by \"{a}\"")),
        (Signature::Signed(a), Signature::Unsigned) => Err(format!("the update is not signed (this Brisk is signed by \"{a}\")")),
        (Signature::Signed(_), Signature::Invalid(code)) => Err(format!("the update's signature is not valid (0x{:08X})", *code as u32)),
        (_, _) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules() {
        let me = Signature::Signed("Brisk".into());
        assert!(check(&me, &Signature::Signed("Brisk".into())).is_ok());
        assert!(check(&me, &Signature::Signed("Someone".into())).is_err());
        assert!(check(&me, &Signature::Unsigned).is_err());
        assert!(check(&me, &Signature::Invalid(-1)).is_err());
        assert!(check(&Signature::Unsigned, &Signature::Unsigned).is_ok());
        assert!(check(&Signature::Unsigned, &Signature::Signed("Brisk".into())).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn windows_files() {
        // A text file has no signature; notepad.exe is signed by Microsoft (through its
        // catalog on some systems, which this check does not read: then it is unsigned).
        let d = std::env::temp_dir().join(format!("brisk-sign-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("brisk.exe");
        std::fs::write(&f, b"MZ not really").unwrap();
        assert_eq!(signature(&f), Signature::Unsigned);
        // Git for Windows' exes carry their own signature: a copy with one byte changed
        // is rejected.
        let git = std::path::Path::new(r"C:\Program Files\Git\cmd\git.exe");
        if git.is_file() {
            let Signature::Signed(who) = signature(git) else { panic!("git.exe: {:?}", signature(git)) };
            let mut bytes = std::fs::read(git).unwrap();
            let mid = bytes.len() / 2;
            bytes[mid] ^= 0xff;
            let changed = d.join("git.exe");
            std::fs::write(&changed, bytes).unwrap();
            let s = signature(&changed);
            assert!(matches!(s, Signature::Invalid(_)), "{s:?}");
            assert!(check(&Signature::Signed(who), &s).is_err());
        }
        let _ = std::fs::remove_dir_all(&d);
        let root = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
        match signature(&root.join("explorer.exe")) {
            Signature::Signed(name) => assert!(name.contains("Microsoft"), "{name}"),
            Signature::Unsigned => {}
            Signature::Invalid(code) => panic!("explorer.exe: 0x{:08X}", code as u32),
        }
    }
}
