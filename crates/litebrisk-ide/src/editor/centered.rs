//! The editor in Distraction Free and Zen modes (workspace/zen_ui.rs): no line numbers or
//! gutter icons, and the text centered at the right margin's width. A process-wide switch, so
//! editors opened while a mode is on follow it too.

use super::{Editor, RIGHT_MARGIN};
use gpui::{px, Pixels};
use std::sync::atomic::{AtomicBool, Ordering};

static DISTRACTION_FREE: AtomicBool = AtomicBool::new(false);

pub fn set_distraction_free(on: bool) {
    DISTRACTION_FREE.store(on, Ordering::Relaxed);
}

impl Editor {
    /// This editor is drawn centered, without a gutter: a file editor while a mode is on.
    pub(super) fn centered(&self) -> bool {
        DISTRACTION_FREE.load(Ordering::Relaxed) && self.show_gutter && !self.is_field && !self.diff_bg && self.path.is_some()
    }

    /// Line numbers, markers and gutter icons are drawn (and take clicks).
    pub(super) fn gutter_shown(&self) -> bool {
        self.show_gutter && !self.centered()
    }

    /// Width left of the text: the gutter, or when centered, half of what the text at the right
    /// margin's width leaves free.
    pub(super) fn gutter_width(&self, char_w: Pixels, width: Pixels) -> Pixels {
        if self.centered() {
            let text = char_w * self.right_margin.unwrap_or(RIGHT_MARGIN) as f32;
            return ((width - px(self.bar_w()) - text) / 2. - px(8.)).max(px(0.));
        }
        if !self.show_gutter {
            return px(0.);
        }
        let digits = self.buffer.len_lines().to_string().len().max(3);
        char_w * digits as f32 + px(46.) + self.annotation_width(char_w) + self.run_slot()
    }

    /// Smokes: (text start from the editor's left, the right margin's width, the editor's width).
    #[cfg(feature = "smoke")]
    pub fn text_area_for_smoke(&self) -> (f32, f32, f32) {
        let Some(l) = self.layout.as_ref() else { return (0., 0., 0.) };
        let margin = f32::from(l.char_w) * self.right_margin.unwrap_or(RIGHT_MARGIN) as f32;
        (f32::from(l.text_left - l.bounds.left()), margin, f32::from(l.bounds.size.width) - self.bar_w())
    }
}
