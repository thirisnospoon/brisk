//! Windows' spell checking API (`ISpellCheckerFactory`, Windows 8 and later), called through
//! its COM vtables. The provider loads into the process on the first question; one thread
//! owns the checkers and answers the others through a channel.

use std::ffi::c_void;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, OnceLock};
use windows_sys::core::{GUID, HRESULT};
use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
use windows_sys::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};

const CLSID_FACTORY: GUID = GUID::from_u128(0x7ab36653_1796_484b_bdfa_e74f1db7c1dc);
const IID_FACTORY: GUID = GUID::from_u128(0x8e018a9d_2415_4677_bf08_794ea61f94bb);

type Raw = *mut c_void;
type Hr = HRESULT;

#[repr(C)]
struct Unknown {
    _qi: usize,
    _add_ref: usize,
    release: unsafe extern "system" fn(Raw) -> u32,
}

#[repr(C)]
struct FactoryVtbl {
    base: Unknown,
    _languages: usize,
    is_supported: unsafe extern "system" fn(Raw, *const u16, *mut i32) -> Hr,
    create: unsafe extern "system" fn(Raw, *const u16, *mut Raw) -> Hr,
}

#[repr(C)]
struct CheckerVtbl {
    base: Unknown,
    _language_tag: usize,
    check: unsafe extern "system" fn(Raw, *const u16, *mut Raw) -> Hr,
    suggest: unsafe extern "system" fn(Raw, *const u16, *mut Raw) -> Hr,
}

#[repr(C)]
struct EnumErrorsVtbl {
    base: Unknown,
    next: unsafe extern "system" fn(Raw, *mut Raw) -> Hr,
}

#[repr(C)]
struct ErrorVtbl {
    base: Unknown,
    start: unsafe extern "system" fn(Raw, *mut u32) -> Hr,
    length: unsafe extern "system" fn(Raw, *mut u32) -> Hr,
    action: unsafe extern "system" fn(Raw, *mut i32) -> Hr,
}

#[repr(C)]
struct EnumStringVtbl {
    base: Unknown,
    next: unsafe extern "system" fn(Raw, u32, *mut *mut u16, *mut u32) -> Hr,
}

/// A COM pointer released on drop.
struct Com(Raw);

impl Com {
    unsafe fn vtbl<T>(&self) -> &T {
        &**(self.0 as *const *const T)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { (self.vtbl::<Unknown>().release)(self.0) };
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

enum Req {
    Check(Vec<String>, Sender<Vec<bool>>),
    Suggest(String, usize, Sender<Vec<String>>),
}

struct Checkers(Vec<Com>);

impl Checkers {
    fn open() -> Option<Self> {
        unsafe {
            CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32);
            let mut f: Raw = std::ptr::null_mut();
            if CoCreateInstance(&CLSID_FACTORY, std::ptr::null_mut(), CLSCTX_INPROC_SERVER, &IID_FACTORY, &mut f) < 0 || f.is_null() {
                return None;
            }
            let factory = Com(f);
            let mut langs = vec!["en-US".to_string()];
            let mut buf = [0u16; 85];
            let n = GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32);
            if n > 1 {
                let user = String::from_utf16_lossy(&buf[..n as usize - 1]);
                if !user.eq_ignore_ascii_case("en-US") {
                    langs.push(user);
                }
            }
            let fv = factory.vtbl::<FactoryVtbl>();
            let mut out = Vec::new();
            for l in langs {
                let w = wide(&l);
                let mut ok = 0i32;
                if (fv.is_supported)(factory.0, w.as_ptr(), &mut ok) < 0 || ok == 0 {
                    continue;
                }
                let mut c: Raw = std::ptr::null_mut();
                if (fv.create)(factory.0, w.as_ptr(), &mut c) >= 0 && !c.is_null() {
                    out.push(Com(c));
                }
            }
            (!out.is_empty()).then_some(Checkers(out))
        }
    }

    /// The UTF-16 ranges a checker flags in `text` (repeated words are not typos here).
    fn flagged(c: &Com, text: &[u16]) -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        unsafe {
            let mut e: Raw = std::ptr::null_mut();
            if (c.vtbl::<CheckerVtbl>().check)(c.0, text.as_ptr(), &mut e) < 0 || e.is_null() {
                return out;
            }
            let errors = Com(e);
            loop {
                let mut err: Raw = std::ptr::null_mut();
                // S_OK with an error; S_FALSE (1) at the end.
                if (errors.vtbl::<EnumErrorsVtbl>().next)(errors.0, &mut err) != 0 || err.is_null() {
                    break;
                }
                let err = Com(err);
                let v = err.vtbl::<ErrorVtbl>();
                let (mut s, mut n, mut a) = (0u32, 0u32, 0i32);
                (v.start)(err.0, &mut s);
                (v.length)(err.0, &mut n);
                (v.action)(err.0, &mut a);
                // CORRECTIVE_ACTION: 1 get suggestions, 2 replace, 3 delete (a repeated word).
                if a == 1 || a == 2 {
                    out.push((s, n));
                }
            }
        }
        out
    }

    fn check(&self, words: &[String]) -> Vec<bool> {
        // One call per checker for the whole batch: the words joined by spaces.
        let mut text: Vec<u16> = Vec::new();
        let mut starts = Vec::with_capacity(words.len());
        for w in words {
            starts.push(text.len() as u32);
            text.extend(w.encode_utf16());
            text.push(u16::from(b' '));
        }
        text.push(0);
        let mut bad = vec![true; words.len()];
        for c in &self.0 {
            let flagged = Self::flagged(c, &text);
            for (i, b) in bad.iter_mut().enumerate() {
                if *b && !flagged.iter().any(|&(s, _)| s == starts[i]) {
                    *b = false;
                }
            }
        }
        bad
    }

    fn suggest(&self, word: &str, max: usize) -> Vec<String> {
        let w = wide(word);
        let mut out: Vec<String> = Vec::new();
        for c in &self.0 {
            unsafe {
                let mut e: Raw = std::ptr::null_mut();
                if (c.vtbl::<CheckerVtbl>().suggest)(c.0, w.as_ptr(), &mut e) < 0 || e.is_null() {
                    continue;
                }
                let list = Com(e);
                while out.len() < max {
                    let mut s: *mut u16 = std::ptr::null_mut();
                    let mut got = 0u32;
                    if (list.vtbl::<EnumStringVtbl>().next)(list.0, 1, &mut s, &mut got) != 0 || got == 0 || s.is_null() {
                        break;
                    }
                    let len = (0..).take_while(|&i| *s.add(i) != 0).count();
                    let text = String::from_utf16_lossy(std::slice::from_raw_parts(s, len));
                    CoTaskMemFree(s as *const c_void);
                    if !out.contains(&text) {
                        out.push(text);
                    }
                }
            }
        }
        out
    }
}

fn sender() -> Option<Sender<Req>> {
    static TX: OnceLock<Mutex<Option<Sender<Req>>>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = channel::<Req>();
        let started = std::thread::Builder::new().name("litebrisk-spell".into()).spawn(move || {
            let checkers = Checkers::open();
            for req in rx {
                match req {
                    Req::Check(words, reply) => {
                        let _ = reply.send(checkers.as_ref().map(|c| c.check(&words)).unwrap_or_else(|| vec![false; words.len()]));
                    }
                    Req::Suggest(word, max, reply) => {
                        let _ = reply.send(checkers.as_ref().map(|c| c.suggest(&word, max)).unwrap_or_default());
                    }
                }
            }
        });
        Mutex::new(started.ok().map(|_| tx))
    });
    tx.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn misspelled(words: &[String]) -> Vec<bool> {
    let (tx, rx) = channel();
    if sender().is_some_and(|s| s.send(Req::Check(words.to_vec(), tx)).is_ok()) {
        if let Ok(v) = rx.recv() {
            return v;
        }
    }
    vec![false; words.len()]
}

pub fn suggestions(word: &str, max: usize) -> Vec<String> {
    let (tx, rx) = channel();
    if sender().is_some_and(|s| s.send(Req::Suggest(word.to_string(), max, tx)).is_ok()) {
        return rx.recv().unwrap_or_default();
    }
    Vec::new()
}

pub fn available() -> bool {
    misspelled(&["zzqxv".to_string()]).first().copied().unwrap_or(false)
}

#[cfg(test)]
mod tests {
    #[test]
    fn checks_and_suggests() {
        if !super::available() {
            eprintln!("no spell checker on this system: skipped");
            return;
        }
        let words: Vec<String> = ["the", "teh", "function", "recieve"].iter().map(|s| s.to_string()).collect();
        assert_eq!(super::misspelled(&words), vec![false, true, false, true]);
        assert!(super::suggestions("recieve", 5).iter().any(|s| s == "receive"));
    }
}
