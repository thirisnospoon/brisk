//! What an editor keeps besides its text, and dropping it while nobody looks at the file.
//!
//! The text itself (the buffer, its undo history) always stays. Derived data is rebuilt on
//! the next draw or request: the tree-sitter tree with its copy of the parsed text, cached
//! highlights, the text snapshot handed to background jobs, run marks and scope caches.
//! `workspace/memory_ui.rs` decides when (see [`Budget`]).

use super::Editor;
use std::time::{Duration, Instant};

/// When the derived data of editors goes.
#[derive(Clone, Copy, Debug)]
pub struct Budget {
    /// Derived data of an editor not drawn for this long is dropped.
    pub idle: Duration,
    /// Above this many bytes of derived data in all editors, the least recently drawn ones
    /// drop theirs (editors drawn in the last few seconds, the visible ones, always keep it).
    pub bytes: usize,
}

impl Default for Budget {
    fn default() -> Self {
        let env = |k: &str| std::env::var(k).ok().and_then(|v| v.trim().parse::<u64>().ok());
        Budget {
            idle: Duration::from_secs(env("LITEBRISK_IDE_UNLOAD_IDLE_SECS").unwrap_or(5 * 60)),
            bytes: env("LITEBRISK_IDE_SYNTAX_BUDGET_MB").map_or(48 << 20, |m| (m as usize) << 20),
        }
    }
}

/// Editors drawn this recently are on screen (or just were): theirs is never dropped.
pub const VISIBLE: Duration = Duration::from_secs(5);

impl Editor {
    /// The editor was drawn (its derived data is in use).
    pub(crate) fn mark_drawn(&mut self) {
        self.drawn = Instant::now();
    }

    pub(crate) fn drawn_ago(&self) -> Duration {
        self.drawn.elapsed()
    }

    /// About how many bytes of derived data the editor keeps (0 once unloaded).
    pub(crate) fn derived_bytes(&self) -> usize {
        let syntax = self.syntax.as_ref().map_or(0, |s| s.retained_bytes());
        let snapshot = if self.text_cache.0 != u64::MAX { self.text_cache.1.len() } else { 0 };
        syntax + snapshot + self.run_cache.1.capacity() * std::mem::size_of::<super::run_marks::RunMark>()
    }

    /// Drops the derived data (see the module doc); returns about how many bytes went.
    pub(crate) fn unload_derived(&mut self) -> usize {
        let mut freed = self.derived_bytes();
        if let Some(s) = self.syntax.as_mut() {
            if s.is_loaded() {
                s.unload();
            }
        }
        // Parsed again, from scratch, on the next draw or request.
        self.parsed_version = u64::MAX;
        self.text_cache = (u64::MAX, std::sync::Arc::from(""));
        self.run_cache = (u64::MAX, Vec::new());
        self.scope_cache = Default::default();
        if freed == 0 {
            freed = 1;
        }
        freed
    }

    /// Whether there is derived data to drop.
    pub(crate) fn has_derived(&self) -> bool {
        self.syntax.as_ref().is_some_and(|s| s.is_loaded()) || self.text_cache.0 != u64::MAX
    }
}

#[cfg(test)]
mod tests {
    use super::Budget;

    #[test]
    fn budget_defaults() {
        let b = Budget::default();
        if std::env::var_os("LITEBRISK_IDE_UNLOAD_IDLE_SECS").is_none() {
            assert_eq!(b.idle.as_secs(), 300);
        }
        assert!(b.bytes > 0);
    }
}
