//! The calling thread's stack as return addresses, and the function and line at an address:
//! for diagnostics (the soak smoke lists where memory that stays was allocated). Capturing is
//! cheap and allocates nothing; naming reads the program's debug symbols and is slow.

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod sys;

/// Fills `out` with the return addresses of the calling thread, innermost first, and returns
/// how many it wrote (0 where this is not supported).
pub fn capture(out: &mut [usize]) -> usize {
    sys::capture(out)
}

/// "function (file:line)" for a code address, when symbols are found.
pub fn name(addr: usize) -> Option<String> {
    sys::name(addr)
}

#[cfg(test)]
mod tests {
    #[inline(never)]
    fn here(out: &mut [usize]) -> usize {
        super::capture(out)
    }

    #[test]
    #[cfg(windows)]
    fn names_this_test() {
        let mut st = [0usize; 16];
        let n = here(&mut st);
        assert!(n > 2);
        let names: Vec<String> = st[..n].iter().map(|&a| super::name(a).unwrap_or_else(|| format!("{a:#x} err {}", std::io::Error::last_os_error()))).collect();
        assert!(names.iter().any(|n| n.contains("names_this_test")), "{names:#?}");
    }
}
