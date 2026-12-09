use std::sync::{Mutex, Once};
use windows_sys::Win32::System::Diagnostics::Debug::{
    RtlCaptureStackBackTrace, SymFromAddrW, SymGetLineFromAddrW64, SymInitializeW, SymRefreshModuleList, SymSetOptions, IMAGEHLP_LINEW64, SYMBOL_INFOW,
    SYMOPT_DEFERRED_LOADS, SYMOPT_LOAD_LINES, SYMOPT_UNDNAME,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

pub fn capture(out: &mut [usize]) -> usize {
    let n = out.len().min(62) as u32;
    unsafe { RtlCaptureStackBackTrace(0, n, out.as_mut_ptr().cast(), std::ptr::null_mut()) as usize }
}

/// DbgHelp is single-threaded.
static DBGHELP: Mutex<()> = Mutex::new(());
static INIT: Once = Once::new();

pub fn name(addr: usize) -> Option<String> {
    let _g = DBGHELP.lock().unwrap_or_else(|e| e.into_inner());
    let process = unsafe { GetCurrentProcess() };
    INIT.call_once(|| unsafe {
        SymSetOptions(SYMOPT_UNDNAME | SYMOPT_DEFERRED_LOADS | SYMOPT_LOAD_LINES);
        // The program's folder: where Cargo leaves its .pdb.
        let dir: Vec<u16> = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|d| d.as_os_str().to_string_lossy().into_owned()))
            .unwrap_or_default()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        if SymInitializeW(process, dir.as_ptr(), 1) == 0 {
            eprintln!("stack: SymInitializeW failed: {}", std::io::Error::last_os_error());
        }
        if SymRefreshModuleList(process) == 0 {
            eprintln!("stack: SymRefreshModuleList failed: {}", std::io::Error::last_os_error());
        }
    });
    const MAX: usize = 512;
    // SYMBOL_INFOW followed by room for the name.
    let mut buf = vec![0u64; (std::mem::size_of::<SYMBOL_INFOW>() + MAX * 2) / 8 + 1];
    let info = buf.as_mut_ptr() as *mut SYMBOL_INFOW;
    unsafe {
        (*info).SizeOfStruct = std::mem::size_of::<SYMBOL_INFOW>() as u32;
        (*info).MaxNameLen = MAX as u32;
        let mut disp = 0u64;
        if SymFromAddrW(process, addr as u64, &mut disp, info) == 0 {
            return None;
        }
        let len = ((*info).NameLen as usize).min(MAX);
        let name = String::from_utf16_lossy(std::slice::from_raw_parts((*info).Name.as_ptr(), len));
        let mut line: IMAGEHLP_LINEW64 = std::mem::zeroed();
        line.SizeOfStruct = std::mem::size_of::<IMAGEHLP_LINEW64>() as u32;
        let mut ldisp = 0u32;
        if SymGetLineFromAddrW64(process, addr as u64, &mut ldisp, &mut line) != 0 && !line.FileName.is_null() {
            let mut n = 0;
            while *line.FileName.add(n) != 0 {
                n += 1;
            }
            let file = String::from_utf16_lossy(std::slice::from_raw_parts(line.FileName, n));
            let short = file.rsplit(['\\', '/']).take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("/");
            return Some(format!("{name} ({short}:{})", line.LineNumber));
        }
        Some(name)
    }
}
