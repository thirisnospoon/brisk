//! Paint right after a key instead of on the next vsync tick.
//!
//! GPUI on Windows draws from `WM_PAINT`, which a "VSyncProvider" thread requests once per
//! refresh, right after `DwmFlush` returns. A key handled in the middle of a refresh interval
//! therefore waits on average half an interval (up to a whole one) before its frame is even
//! drawn, and its frame then reaches the screen at the next composition. Invalidating the
//! window when a key arrives makes Windows send `WM_PAINT` as soon as the key's message is
//! handled: GPUI draws the frame then (only if something changed) and presents it, so it
//! catches the next composition. `LITEBRISK_IDE_PAINT_ON_TICK=1` turns this off, for measuring.

use gpui::Window;

/// Asks for a paint as soon as the current input message is handled.
pub fn request(window: &Window) {
    if !enabled() {
        return;
    }
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        #[link(name = "user32")]
        unsafe extern "system" {
            fn InvalidateRect(hwnd: isize, rect: *const std::ffi::c_void, erase: i32) -> i32;
        }
        if let Ok(h) = HasWindowHandle::window_handle(window) {
            if let RawWindowHandle::Win32(w) = h.as_raw() {
                // SAFETY: the handle is this live window's; a null rect invalidates it all.
                unsafe { InvalidateRect(w.hwnd.get(), std::ptr::null(), 0) };
            }
        }
    }
    #[cfg(not(windows))]
    let _ = window;
}

fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LITEBRISK_IDE_PAINT_ON_TICK").is_none())
}

/// Time to the next display refresh and the refresh period, in ms (DWM's timing), for
/// measuring when a frame presented now can be on screen.
#[cfg(feature = "smoke")]
pub fn next_vblank() -> Option<(f32, f32)> {
    #[cfg(windows)]
    {
        #[repr(C, packed(1))]
        struct TimingInfo {
            size: u32,
            rate_refresh: [u32; 2],
            qpc_refresh_period: u64,
            rate_compose: [u32; 2],
            qpc_vblank: u64,
            rest: [u8; 256],
        }
        #[link(name = "dwmapi")]
        unsafe extern "system" {
            fn DwmGetCompositionTimingInfo(hwnd: isize, info: *mut TimingInfo) -> i32;
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn QueryPerformanceCounter(c: *mut i64) -> i32;
            fn QueryPerformanceFrequency(f: *mut i64) -> i32;
        }
        let mut t = TimingInfo { size: 292, rate_refresh: [0; 2], qpc_refresh_period: 0, rate_compose: [0; 2], qpc_vblank: 0, rest: [0; 256] };
        let (mut now, mut freq) = (0i64, 0i64);
        // SAFETY: plain out-parameters of the right size (`cbSize` = 292, the packed struct).
        let ok = unsafe { DwmGetCompositionTimingInfo(0, &mut t) >= 0 && QueryPerformanceCounter(&mut now) != 0 && QueryPerformanceFrequency(&mut freq) != 0 };
        let (period, vblank) = (t.qpc_refresh_period as i64, t.qpc_vblank as i64);
        if !ok || period <= 0 || freq <= 0 {
            return None;
        }
        let since = (now - vblank).rem_euclid(period);
        let ms = |q: i64| q as f32 * 1000.0 / freq as f32;
        Some((ms(period - since), ms(period)))
    }
    #[cfg(not(windows))]
    None
}
