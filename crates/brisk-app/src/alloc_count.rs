//! Smoke builds only: the global allocator counts live heap bytes and blocks, so the soak
//! smoke can tell heap growth from other private memory (driver buffers, the allocator's own
//! fragmentation). On request it also samples allocations with their backtraces: those made
//! after [`start_sites`] and still alive at [`report_sites`] are grouped by call site.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use std::sync::Mutex;

pub struct Counting;

/// Set at startup by the soak smoke; other runs pay one relaxed load per call.
static COUNTING: AtomicBool = AtomicBool::new(false);
static BYTES: AtomicIsize = AtomicIsize::new(0);
static BLOCKS: AtomicIsize = AtomicIsize::new(0);
static SAMPLING: AtomicBool = AtomicBool::new(false);
static TICK: AtomicUsize = AtomicUsize::new(0);
/// One allocation in this many is sampled.
const EVERY: usize = 97;

const DEPTH: usize = 24;
type Stack = [usize; DEPTH];
type Sites = HashMap<usize, (usize, Stack)>;
static SAMPLED: Mutex<Option<Sites>> = Mutex::new(None);

thread_local! {
    /// Inside the sampler (a backtrace or the map allocates): not sampled again.
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

fn hook(f: impl FnOnce()) {
    let free = BUSY.try_with(|b| !b.replace(true)).unwrap_or(false);
    if free {
        f();
        let _ = BUSY.try_with(|b| b.set(false));
    }
}

fn on_alloc(ptr: *mut u8, size: usize) {
    if !COUNTING.load(Ordering::Relaxed) {
        return;
    }
    BYTES.fetch_add(size as isize, Ordering::Relaxed);
    BLOCKS.fetch_add(1, Ordering::Relaxed);
    if SAMPLING.load(Ordering::Relaxed) && !ptr.is_null() && TICK.fetch_add(1, Ordering::Relaxed).is_multiple_of(EVERY) {
        hook(|| {
            let mut st = [0usize; DEPTH];
            brisk_platform::stack::capture(&mut st);
            if let Some(m) = SAMPLED.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                m.insert(ptr as usize, (size, st));
            }
        });
    }
}

fn on_dealloc(ptr: *mut u8, size: usize) {
    if !COUNTING.load(Ordering::Relaxed) {
        return;
    }
    BYTES.fetch_sub(size as isize, Ordering::Relaxed);
    BLOCKS.fetch_sub(1, Ordering::Relaxed);
    if SAMPLING.load(Ordering::Relaxed) {
        hook(|| {
            if let Some(m) = SAMPLED.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                m.remove(&(ptr as usize));
            }
        });
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        on_alloc(p, layout.size());
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(layout) };
        on_alloc(p, layout.size());
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        on_dealloc(ptr, layout.size());
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            on_dealloc(ptr, layout.size());
            on_alloc(p, new_size);
        }
        p
    }
}

/// Count from now on (blocks from before are not in the totals: compare differences).
pub fn start() {
    COUNTING.store(true, Ordering::Relaxed);
}

/// Live heap bytes and blocks since [`start`].
pub fn live() -> (isize, isize) {
    (BYTES.load(Ordering::Relaxed), BLOCKS.load(Ordering::Relaxed))
}

/// From now on, sample allocations with their backtraces.
pub fn start_sites() {
    hook(|| *SAMPLED.lock().unwrap_or_else(|e| e.into_inner()) = Some(HashMap::new()));
    SAMPLING.store(true, Ordering::Relaxed);
}

/// The sampled allocations still alive, grouped by the first frames in Brisk's or GPUI's code
/// (the allocator's and std's own frames left out), biggest first: bytes and blocks (scaled
/// back up by the sampling rate) and the frames.
pub fn report_sites(top: usize) -> Vec<String> {
    SAMPLING.store(false, Ordering::Relaxed);
    let Some(m) = SAMPLED.lock().unwrap_or_else(|e| e.into_inner()).take() else { return Vec::new() };
    // Exact stacks first (cheap), then names for the biggest of them only.
    let mut stacks: HashMap<Stack, (usize, usize)> = HashMap::new();
    for (_, (size, st)) in m {
        let g = stacks.entry(st).or_default();
        g.0 += size * EVERY;
        g.1 += EVERY;
    }
    let mut stacks: Vec<_> = stacks.into_iter().collect();
    stacks.sort_by_key(|a| std::cmp::Reverse(a.1 .0));
    let mut names: HashMap<usize, String> = HashMap::new();
    let mut groups: HashMap<String, (usize, usize)> = HashMap::new();
    for (st, (bytes, n)) in stacks.into_iter().take(300) {
        let frames: Vec<String> = st
            .iter()
            .filter(|&&a| a != 0)
            .map(|&a| names.entry(a).or_insert_with(|| brisk_platform::stack::name(a).unwrap_or_else(|| format!("{a:#x}"))).clone())
            .filter(|f| !["alloc_count", "alloc::", "core::", "std::", "__rust", "hashbrown::", "RtlCapture", "stack::"].iter().any(|x| f.contains(x)))
            .take(6)
            .collect();
        let g = groups.entry(frames.join(" <- ")).or_default();
        g.0 += bytes;
        g.1 += n;
    }
    let mut v: Vec<_> = groups.into_iter().collect();
    v.sort_by_key(|a| std::cmp::Reverse(a.1 .0));
    v.into_iter().take(top).map(|(k, (bytes, n))| format!("{:8.1} KB {n:6} blocks  {k}", bytes as f64 / 1024.0)).collect()
}
