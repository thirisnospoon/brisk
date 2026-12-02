//! The local time zone.

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod sys;

/// Seconds to add to UTC for the local time now (daylight saving included).
pub fn local_offset_secs() -> i64 {
    sys::local_offset_secs()
}
