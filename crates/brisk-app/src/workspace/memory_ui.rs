//! Memory discipline across the window's editors: every half minute, editors that were not
//! drawn for a while drop their derived data (tree-sitter trees and the copies around them,
//! see `editor/memory.rs`), and when what the rest keep exceeds the budget, the least
//! recently drawn ones drop theirs too. Visible editors always keep it.

use super::Workspace;
use crate::editor::memory::{Budget, VISIBLE};
use gpui::{Context, Window};
use std::time::Duration;

/// How often the editors are looked at.
const EVERY: Duration = Duration::from_secs(30);

impl Workspace {
    pub(super) fn start_memory_trim(&self, window: &mut Window, cx: &mut Context<Self>) {
        let bg = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| loop {
            bg.timer(EVERY).await;
            if this.update(cx, |this, cx| this.trim_editors(Budget::default(), cx)).is_err() {
                break;
            }
        })
        .detach();
    }

    /// One trim; returns (editors unloaded, bytes freed, bytes kept).
    pub(super) fn trim_editors(&mut self, budget: Budget, cx: &mut Context<Self>) -> (usize, usize, usize) {
        // (drawn ago, bytes, editor), oldest first.
        let mut eds: Vec<_> = self
            .editors()
            .map(|e| {
                let r = e.read(cx);
                (r.drawn_ago(), r.derived_bytes(), e.clone())
            })
            .filter(|(_, bytes, e)| *bytes > 0 && e.read(cx).has_derived())
            .collect();
        eds.sort_by_key(|e| std::cmp::Reverse(e.0));
        let mut kept: usize = eds.iter().map(|e| e.1).sum();
        let (mut count, mut freed) = (0, 0);
        for (ago, bytes, ed) in eds {
            if ago < VISIBLE {
                continue;
            }
            if ago >= budget.idle || kept > budget.bytes {
                ed.update(cx, |e, _| e.unload_derived());
                kept -= bytes;
                freed += bytes;
                count += 1;
            }
        }
        (count, freed, kept)
    }
}
