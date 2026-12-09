//! Main-thread stall watchdog (debug builds, `LITEBRISK_IDE_WATCHDOG=1`, and `LITEBRISK_IDE_SMOKE_HANG`).
//!
//! The UI thread bumps a heartbeat every [`TICK`]; a watcher thread notices when the heartbeat
//! stops for longer than [`REPORT`] and, once it moves again, logs the stall to stderr with
//! the last [`note`] (the action or phase the UI thread was in when it stopped). Off by
//! default in release builds: the tick would wake an idle editor 20 times a second.

use std::borrow::Cow;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(50);
/// Stalls shorter than this are not logged (a 4K repaint or a font cache fill can take ~100 ms).
pub const REPORT: Duration = Duration::from_millis(200);

static NOTE: Mutex<Cow<'static, str>> = Mutex::new(Cow::Borrowed("startup"));
static HEARTBEAT_MS: AtomicU64 = AtomicU64::new(0);
static MAX_MS: AtomicU64 = AtomicU64::new(0);
static MAX_NOTE: Mutex<String> = Mutex::new(String::new());
static ORIGIN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

fn now_ms() -> u64 {
    ORIGIN.get_or_init(Instant::now).elapsed().as_millis() as u64
}

pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        cfg!(debug_assertions) || std::env::var_os("LITEBRISK_IDE_WATCHDOG").is_some() || crate::smoke::on("LITEBRISK_IDE_SMOKE_HANG") || frames_enabled()
    })
}

/// Frame timing for `LITEBRISK_IDE_SMOKE_SCROLL`: the CPU time of each window frame, from the start of
/// the Workspace render (the root view renders on every frame) to the paint of a probe
/// element placed last in the tree. Nothing is recorded, and no probe is added, otherwise.
pub fn frames_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        crate::smoke::on("LITEBRISK_IDE_SMOKE_SCROLL")
            || crate::smoke::on("LITEBRISK_IDE_SMOKE_OPEN")
            || crate::smoke::on("LITEBRISK_IDE_SMOKE_TYPING")
            || crate::smoke::on("LITEBRISK_IDE_SMOKE_MDPREVIEW")
    })
}

/// The next frame is timed from `t` (an action before the render, e.g. opening a file), not
/// from the start of its Workspace render.
#[cfg(feature = "smoke")]
pub fn pin_frame_start(t: Instant) {
    if let Ok(mut s) = FRAME_START.lock() {
        *s = Some(t);
        PINNED.store(true, Ordering::Relaxed);
    }
}

static PINNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

static FRAME_START: Mutex<Option<Instant>> = Mutex::new(None);
static FRAMES: Mutex<Vec<f32>> = Mutex::new(Vec::new());

pub fn frame_begin() {
    if frames_enabled() {
        if let Ok(mut r) = RENDER_BEGIN.lock() {
            *r = Some(Instant::now());
        }
        if let Ok(mut f) = FRAME_SPANS.lock() {
            f.clear();
        }
    }
    if frames_enabled() && !PINNED.load(Ordering::Relaxed) {
        if let Ok(mut s) = FRAME_START.lock() {
            *s = Some(Instant::now());
        }
    }
}

/// Key-to-frame timing for `LITEBRISK_IDE_SMOKE_TYPING`: when a key was sent and the buffer version
/// before it; an editor drawing a newer version marks the frame, whose probe paint records
/// the time since the key.
static KEY: Mutex<Option<(Instant, u64)>> = Mutex::new(None);
static KEY_SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static KEYS: Mutex<Vec<f32>> = Mutex::new(Vec::new());
/// When the editor got the key, and when the frame that showed it began to render.
static KEY_HANDLED: Mutex<Option<Instant>> = Mutex::new(None);
static RENDER_BEGIN: Mutex<Option<Instant>> = Mutex::new(None);
/// Per key: (posted -> handled, handled -> frame start, frame start -> painted, painted ->
/// next vblank, refresh period), ms.
static KEY_PARTS: Mutex<Vec<[f32; 5]>> = Mutex::new(Vec::new());
/// The spans of the frame being drawn, and frames over [`SLOW_FRAME_MS`] with theirs.
static FRAME_SPANS: Mutex<Vec<(&'static str, f32)>> = Mutex::new(Vec::new());
static SLOW: Mutex<Vec<(f32, String)>> = Mutex::new(Vec::new());
const SLOW_FRAME_MS: f32 = 30.0;

/// A key is about to be sent to an editor whose buffer is at `version`.
#[cfg(feature = "smoke")]
pub fn key_sent(t: Instant, version: u64) {
    if let Ok(mut k) = KEY.lock() {
        *k = Some((t, version));
    }
    KEY_SHOWN.store(false, Ordering::Relaxed);
    if let Ok(mut h) = KEY_HANDLED.lock() {
        *h = None;
    }
}

/// The editor is handling typed text (the first call after [`key_sent`] counts).
pub fn key_handled() {
    if frames_enabled() && KEY.lock().ok().is_some_and(|k| k.is_some()) {
        if let Ok(mut h) = KEY_HANDLED.lock() {
            h.get_or_insert_with(Instant::now);
        }
    }
}

/// Per key (posted -> handled, handled -> frame start, frame start -> painted, painted -> next
/// vblank, refresh period), ms.
#[cfg(feature = "smoke")]
pub fn take_key_parts() -> Vec<[f32; 5]> {
    KEY_PARTS.lock().map(|mut f| std::mem::take(&mut *f)).unwrap_or_default()
}

/// Frames over 30 ms since the last call: (ms, their biggest spans).
#[cfg(feature = "smoke")]
pub fn take_slow() -> Vec<(f32, String)> {
    SLOW.lock().map(|mut f| std::mem::take(&mut *f)).unwrap_or_default()
}

/// An editor is being drawn at `version` (cheap when no smoke is timing frames).
pub fn editor_drawn(version: u64) {
    if frames_enabled() && KEY.lock().ok().and_then(|k| *k).is_some_and(|(_, v)| version > v) {
        KEY_SHOWN.store(true, Ordering::Relaxed);
    }
}

/// Key-to-frame times (ms) recorded since the last call.
#[cfg(feature = "smoke")]
pub fn take_keys() -> Vec<f32> {
    KEYS.lock().map(|mut f| std::mem::take(&mut *f)).unwrap_or_default()
}

/// The probe: an empty canvas whose paint closes the frame started by [`frame_begin`].
pub fn frame_probe() -> Option<gpui::AnyElement> {
    use gpui::{IntoElement, Styled};
    frames_enabled().then(|| {
        gpui::canvas(
            |_, _, _| (),
            |_, _, _, _| {
                PINNED.store(false, Ordering::Relaxed);
                let render = RENDER_BEGIN.lock().ok().and_then(|r| *r);
                if let Some(r) = render {
                    let ms = r.elapsed().as_secs_f32() * 1000.0;
                    if ms > SLOW_FRAME_MS {
                        let mut parts = FRAME_SPANS.lock().map(|f| f.clone()).unwrap_or_default();
                        parts.sort_by(|a, b| b.1.total_cmp(&a.1));
                        let top: Vec<String> = parts.iter().take(5).map(|(n, ms)| format!("{n} {ms:.1}")).collect();
                        if let Ok(mut s) = SLOW.lock() {
                            s.push((ms, top.join(", ")));
                        }
                    }
                }
                if KEY_SHOWN.swap(false, Ordering::Relaxed) {
                    if let Some((t, _)) = KEY.lock().ok().and_then(|mut k| k.take()) {
                        let ms = |a: Instant, b: Instant| b.saturating_duration_since(a).as_secs_f32() * 1000.0;
                        let now = Instant::now();
                        if let Ok(mut f) = KEYS.lock() {
                            f.push(ms(t, now));
                        }
                        let handled = KEY_HANDLED.lock().ok().and_then(|mut h| h.take()).unwrap_or(t);
                        let render = render.unwrap_or(handled);
                        if let Ok(mut p) = KEY_PARTS.lock() {
                            #[cfg(feature = "smoke")]
                            let (vblank, period) = crate::paint_now::next_vblank().unwrap_or((0.0, 0.0));
                            #[cfg(not(feature = "smoke"))]
                            let (vblank, period) = (0.0, 0.0);
                            p.push([ms(t, handled), ms(handled, render), ms(render, now), vblank, period]);
                        }
                    }
                }
                if let Some(t) = FRAME_START.lock().ok().and_then(|mut s| s.take()) {
                    if let Ok(mut f) = FRAMES.lock() {
                        f.push(t.elapsed().as_secs_f32() * 1000.0);
                    }
                }
            },
        )
        .absolute()
        .size_0()
        .into_any_element()
    })
}

/// Frame times (ms) recorded since the last call.
#[cfg(feature = "smoke")]
pub fn take_frames() -> Vec<f32> {
    FRAMES.lock().map(|mut f| std::mem::take(&mut *f)).unwrap_or_default()
}

/// Time spent in named parts of a frame, for the frame-timing smokes (a no-op otherwise):
/// `let _s = stall::span("editor.reparse");` adds the time until the guard drops.
pub struct Span(&'static str, Option<Instant>);

pub fn span(name: &'static str) -> Span {
    Span(name, frames_enabled().then(Instant::now))
}

/// name -> (total ms, calls, max ms)
static SPANS: Mutex<Vec<(&'static str, f32, u32, f32)>> = Mutex::new(Vec::new());

impl Drop for Span {
    fn drop(&mut self) {
        let Some(t) = self.1 else { return };
        let ms = t.elapsed().as_secs_f32() * 1000.0;
        if let Ok(mut f) = FRAME_SPANS.lock() {
            match f.iter_mut().find(|e| e.0 == self.0) {
                Some(e) => e.1 += ms,
                None => f.push((self.0, ms)),
            }
        }
        if let Ok(mut v) = SPANS.lock() {
            match v.iter_mut().find(|e| e.0 == self.0) {
                Some(e) => {
                    e.1 += ms;
                    e.2 += 1;
                    e.3 = e.3.max(ms);
                }
                None => v.push((self.0, ms, 1, ms)),
            }
        }
    }
}

/// The spans since the last call, the most time first.
#[cfg(feature = "smoke")]
pub fn take_spans() -> Vec<(&'static str, f32, u32, f32)> {
    let mut v = SPANS.lock().map(|mut f| std::mem::take(&mut *f)).unwrap_or_default();
    v.sort_by(|a, b| b.1.total_cmp(&a.1));
    v
}

/// What the UI thread is about to do. Cheap; call it before anything that might be slow.
pub fn note(what: impl Into<Cow<'static, str>>) {
    if let Ok(mut n) = NOTE.lock() {
        *n = what.into();
    }
}

/// Longest stall since the last [`reset`], with its note.
#[cfg(feature = "smoke")]
pub fn worst() -> (u64, String) {
    (MAX_MS.load(Ordering::Relaxed), MAX_NOTE.lock().map(|s| s.clone()).unwrap_or_default())
}

#[cfg(feature = "smoke")]
pub fn reset() {
    MAX_MS.store(0, Ordering::Relaxed);
    if let Ok(mut s) = MAX_NOTE.lock() {
        s.clear();
    }
}

pub fn start(cx: &mut gpui::App) {
    if !enabled() {
        return;
    }
    HEARTBEAT_MS.store(now_ms(), Ordering::Relaxed);
    let bg = cx.background_executor().clone();
    cx.spawn(async move |_| loop {
        bg.timer(TICK).await;
        HEARTBEAT_MS.store(now_ms(), Ordering::Relaxed);
    })
    .detach();
    let _ = std::thread::Builder::new().name("stall-watchdog".into()).spawn(|| {
        let mut seen = HEARTBEAT_MS.load(Ordering::Relaxed);
        let mut stalled_on: Option<String> = None;
        loop {
            std::thread::sleep(Duration::from_millis(20));
            let hb = HEARTBEAT_MS.load(Ordering::Relaxed);
            let now = now_ms();
            if hb == seen {
                // Capture the note while the thread is still stuck in it.
                if stalled_on.is_none() && now.saturating_sub(hb) > REPORT.as_millis() as u64 {
                    stalled_on = Some(NOTE.lock().map(|n| n.to_string()).unwrap_or_default());
                }
                continue;
            }
            let gap = hb.saturating_sub(seen).saturating_sub(TICK.as_millis() as u64);
            seen = hb;
            if let Some(what) = stalled_on.take() {
                if gap > REPORT.as_millis() as u64 {
                    eprintln!("stall: main thread blocked {gap} ms during '{what}'");
                    if gap > MAX_MS.load(Ordering::Relaxed) {
                        MAX_MS.store(gap, Ordering::Relaxed);
                        if let Ok(mut s) = MAX_NOTE.lock() {
                            *s = what;
                        }
                    }
                }
            }
        }
    });
}
