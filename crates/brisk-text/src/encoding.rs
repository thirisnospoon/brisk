//! Reading and writing files in their own encoding, as PyCharm does: UTF-8 (with or without a
//! BOM), UTF-16 with a BOM, and the system's legacy code page (e.g. windows-1251) for files that
//! are not valid UTF-8. Binary files are detected and not opened as text.

pub use encoding_rs;
use encoding_rs::{Encoding, UTF_16BE, UTF_16LE, UTF_8};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextEncoding {
    pub encoding: &'static Encoding,
    /// Write a byte order mark (the file had one).
    pub bom: bool,
}

impl Default for TextEncoding {
    fn default() -> Self {
        Self { encoding: UTF_8, bom: false }
    }
}

impl TextEncoding {
    /// Status bar label: "UTF-8", "UTF-8 BOM", "windows-1251", "UTF-16LE".
    pub fn label(&self) -> String {
        let name = self.encoding.name();
        if self.bom && self.encoding == UTF_8 {
            "UTF-8 BOM".into()
        } else {
            name.into()
        }
    }
}

#[derive(Debug)]
pub enum Decoded {
    /// `lossy`: some bytes were not valid in `encoding` and became U+FFFD; saving the text
    /// would replace them for good.
    Text { text: String, encoding: TextEncoding, lossy: bool },
    /// NUL bytes or other signs of a binary file.
    Binary,
}

/// The legacy (ANSI) code page of this machine: windows-1251 on Russian Windows.
pub fn system_legacy() -> &'static Encoding {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetACP() -> u32;
        }
        let cp = unsafe { GetACP() };
        let label = match cp {
            874 => "windows-874".to_string(),
            932 => "shift_jis".into(),
            936 => "gbk".into(),
            949 => "euc-kr".into(),
            950 => "big5".into(),
            1250..=1258 => format!("windows-{cp}"),
            _ => "windows-1252".into(),
        };
        Encoding::for_label(label.as_bytes()).unwrap_or(encoding_rs::WINDOWS_1252)
    }
    #[cfg(not(windows))]
    {
        encoding_rs::WINDOWS_1252
    }
}

/// Whether bytes that are not valid UTF-8 are still mostly UTF-8: UTF-8 text with a few stray
/// bytes. Legacy code pages form a valid multi-byte sequence now and then by accident (in
/// windows-1251 `Т` followed by `»` is `һ`), but then the invalid sequences around it far
/// outnumber it: every letter of the legacy text is one. The legacy code page is taken only
/// when it clearly wins, at more than two invalid sequences per valid character; otherwise
/// the file is UTF-8 with stray bytes, opened read-only (a wrong legacy guess would open
/// every UTF-8 character as editable mojibake, and saving would keep it).
fn mostly_utf8(bytes: &[u8]) -> bool {
    let (mut valid, mut invalid) = (0usize, 0usize);
    for c in bytes.utf8_chunks() {
        valid += c.valid().chars().filter(|ch| !ch.is_ascii()).count();
        invalid += usize::from(!c.invalid().is_empty());
    }
    valid > 0 && 2 * valid >= invalid
}

fn looks_binary(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(8192)];
    head.contains(&0)
}

/// Decode file bytes. `legacy` is the fallback for non-UTF-8 files (see [`system_legacy`]).
pub fn decode(bytes: &[u8], legacy: &'static Encoding) -> Decoded {
    if let Some((enc, bom_len)) = Encoding::for_bom(bytes) {
        let (text, lossy) = enc.decode_without_bom_handling(&bytes[bom_len..]);
        return Decoded::Text { text: text.into_owned(), encoding: TextEncoding { encoding: enc, bom: true }, lossy };
    }
    if looks_binary(bytes) {
        return Decoded::Binary;
    }
    match std::str::from_utf8(bytes) {
        Ok(t) => Decoded::Text { text: t.to_string(), encoding: TextEncoding::default(), lossy: false },
        // UTF-8 with a few stray bytes (valid multi-byte characters elsewhere): read as the
        // legacy code page it would turn every one of those characters into mojibake.
        Err(_) if mostly_utf8(bytes) => Decoded::Text { text: String::from_utf8_lossy(bytes).into_owned(), encoding: TextEncoding::default(), lossy: true },
        Err(_) => {
            let (text, lossy) = legacy.decode_without_bom_handling(bytes);
            Decoded::Text { text: text.into_owned(), encoding: TextEncoding { encoding: legacy, bom: false }, lossy }
        }
    }
}

/// Encode text for saving. Err: some characters do not exist in that encoding (the caller can
/// switch the file to UTF-8).
pub fn encode(text: &str, e: TextEncoding) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(text.len() + 3);
    if e.encoding == UTF_16LE || e.encoding == UTF_16BE {
        // encoding_rs encodes to UTF-8 for UTF-16 targets; do it by hand.
        out.extend_from_slice(if e.encoding == UTF_16LE { &[0xFF, 0xFE] } else { &[0xFE, 0xFF] });
        for u in text.encode_utf16() {
            out.extend_from_slice(&if e.encoding == UTF_16LE { u.to_le_bytes() } else { u.to_be_bytes() });
        }
        return Ok(out);
    }
    if e.encoding == UTF_8 {
        if e.bom {
            out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
        }
        out.extend_from_slice(text.as_bytes());
        return Ok(out);
    }
    let (bytes, _, had_errors) = e.encoding.encode(text);
    if had_errors {
        let bad = text.chars().find(|c| {
            let mut b = [0u8; 4];
            e.encoding.encode(c.encode_utf8(&mut b)).2
        });
        return Err(format!("'{}' cannot be saved in {}", bad.unwrap_or('?'), e.encoding.name()));
    }
    out.extend_from_slice(&bytes);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(d: Decoded) -> (String, TextEncoding) {
        match d {
            Decoded::Text { text, encoding, .. } => (text, encoding),
            Decoded::Binary => panic!("binary"),
        }
    }

    #[test]
    fn undecodable_bytes_are_flagged() {
        let lossy = |d: Decoded| matches!(d, Decoded::Text { lossy: true, .. });
        // UTF-8 Cyrillic with one stray byte: UTF-8 (not cp1252 mojibake), flagged.
        let mut b = "# \u{43f}\u{440}\u{438}\u{432}\u{435}\u{442}\n".as_bytes().to_vec();
        b.push(0xE9);
        let d = decode(&b, encoding_rs::WINDOWS_1252);
        assert!(matches!(&d, Decoded::Text { encoding, .. } if encoding.encoding == UTF_8));
        assert!(lossy(d));
        // UTF-8 with BOM and a stray byte; UTF-16LE with a lone surrogate.
        assert!(lossy(decode(&[0xEF, 0xBB, 0xBF, b'a', 0xE9], encoding_rs::WINDOWS_1252)));
        assert!(lossy(decode(&[0xFF, 0xFE, b'a', 0, 0x00, 0xD8], encoding_rs::WINDOWS_1252)));
        // A genuine cp1251 file is not lossy.
        assert!(!lossy(decode(&[0xEF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2], encoding_rs::WINDOWS_1251)));
    }

    #[test]
    fn utf8_with_one_stray_latin1_byte_is_lossy_utf8() {
        // One em dash and one stray 0xE9: not editable cp1252 mojibake (`â€”`).
        let mut b = "# caf".as_bytes().to_vec();
        b.push(0xE9);
        b.extend_from_slice("\nx = 1  # a \u{2014} b\n".as_bytes());
        match decode(&b, encoding_rs::WINDOWS_1252) {
            Decoded::Text { text, encoding, lossy } => {
                assert_eq!(encoding.encoding, UTF_8);
                assert!(lossy);
                assert!(text.contains('\u{2014}'));
            }
            Decoded::Binary => panic!("binary"),
        }
    }

    #[test]
    fn cp1251_with_an_accidental_utf8_sequence_is_cp1251() {
        // `Т»` (0xD2 0xBB) is also valid UTF-8 (`һ`); the file is still windows-1251.
        for src in ["print(\"«ТЕСТ»\")\n", "# Ёлка №1 «Т»\n"] {
            let (bytes, _, _) = encoding_rs::WINDOWS_1251.encode(src);
            match decode(&bytes, encoding_rs::WINDOWS_1251) {
                Decoded::Text { text, encoding, lossy } => {
                    assert_eq!(text, src);
                    assert_eq!(encoding.encoding, encoding_rs::WINDOWS_1251);
                    assert!(!lossy);
                }
                Decoded::Binary => panic!("binary"),
            }
        }
    }

    #[test]
    fn utf8_plain_and_bom_round_trip() {
        let (t, e) = text(decode("привет".as_bytes(), encoding_rs::WINDOWS_1251));
        assert_eq!((t.as_str(), e.label().as_str()), ("привет", "UTF-8"));
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice("x = 1\n".as_bytes());
        let (t, e) = text(decode(&bom, encoding_rs::WINDOWS_1251));
        assert_eq!(t, "x = 1\n");
        assert_eq!(e.label(), "UTF-8 BOM");
        assert_eq!(encode(&t, e).unwrap(), bom);
    }

    #[test]
    fn legacy_cp1251_round_trip() {
        let (bytes, _, _) = encoding_rs::WINDOWS_1251.encode("# комментарий\n");
        let (t, e) = text(decode(&bytes, encoding_rs::WINDOWS_1251));
        assert_eq!(t, "# комментарий\n");
        assert_eq!(e.label(), "windows-1251");
        assert_eq!(encode(&t, e).unwrap(), bytes.into_owned());
        assert!(encode("emoji 🙂", e).unwrap_err().contains("🙂"));
    }

    #[test]
    fn utf16_with_bom_and_binary() {
        let mut b = vec![0xFF, 0xFE];
        for u in "a=ё".encode_utf16() {
            b.extend_from_slice(&u.to_le_bytes());
        }
        let (t, e) = text(decode(&b, encoding_rs::WINDOWS_1251));
        assert_eq!(t, "a=ё");
        assert_eq!(e.label(), "UTF-16LE");
        assert_eq!(encode(&t, e).unwrap(), b);
        assert!(matches!(decode(&[0x50, 0x4b, 0x03, 0x04, 0, 0, 1], encoding_rs::WINDOWS_1251), Decoded::Binary));
    }
}
