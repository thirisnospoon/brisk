//! The priority of Litebrisk IDE's own threads.

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod sys;

/// Puts the calling thread in background mode for the rest of its life: work that may take
/// long (indexing installed packages) then waits for the editor and for other programs, for
/// the processor and for the disk. Call it on a thread of its own, never on a shared one.
pub fn background() {
    sys::background()
}
