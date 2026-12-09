//! The editor and the file on disk: reading and saving in the file's own encoding, noticing
//! changes made by other programs (the terminal, git, a script), and never overwriting them
//! silently. Unmodified editors reload quietly (undoable); modified ones show a banner.

use super::Editor;
use crate::theme::Theme;
use brisk_text::encoding::{self, Decoded, TextEncoding};
use gpui::prelude::*;
use gpui::{div, px, Context};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

/// What we last saw on disk: modification time and size.
pub type Stamp = Option<(SystemTime, u64)>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Conflict {
    /// Changed on disk while the editor has unsaved edits.
    Changed,
    /// Deleted on disk while the editor has unsaved edits.
    Deleted,
    /// Changed on disk, and the new contents cannot be read as text (too large, binary, locked
    /// by another program). The editor keeps the text it had and does not save over the file.
    /// `at` is the version that failed. The poll reads it again at `next_try`, waiting longer
    /// after each failure (`tries`): a lock is often gone a moment later, while a database
    /// file being written should not be re-read on every poll.
    Unreadable { at: Stamp, reason: String, tries: u32, next_try: Instant },
    /// Save Again (or Keep Mine) failed with this error.
    SaveFailed(String),
}

/// What a disk check does once it knows the file's current stamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Same,
    /// Gone, nothing unsaved: the tab can close.
    Close,
    /// Gone under unsaved edits.
    ConflictDeleted,
    /// Changed under unsaved edits.
    ConflictChanged,
    /// Read the file again.
    Reload,
    /// Read again the version that could not be read last time.
    Retry,
}

/// How long to wait before reading a file that could not be read again: 2 s, doubling after
/// each failure, at most a minute.
fn retry_delay(tries: u32) -> Duration {
    Duration::from_secs(2u64 << tries.min(5)).min(Duration::from_secs(60))
}

/// The conflict for a failed read of version `at`; failures of the same version wait longer.
fn unreadable(prev: Option<&Conflict>, at: Stamp, reason: String, clock: Instant) -> Conflict {
    let tries = match prev {
        Some(Conflict::Unreadable { at: a, tries, .. }) if *a == at => tries + 1,
        _ => 0,
    };
    Conflict::Unreadable { at, reason, tries, next_try: clock + retry_delay(tries) }
}

/// The stamp to compare with: the poll's, unless it differs from the one the editor knows.
/// The poll stats files off the UI thread, so a save or reload made meanwhile makes its stamp
/// stale; `stat` looks again (one metadata call, only when something seems to have changed).
fn current_stamp(polled: Stamp, known: Stamp, stat: impl FnOnce() -> Stamp) -> Stamp {
    if polled == known {
        polled
    } else {
        stat()
    }
}

fn step(now: Stamp, known: Stamp, dirty: bool, read_only: bool, conflict: Option<&Conflict>, clock: Instant) -> Step {
    if now == known {
        return Step::Same;
    }
    // The version that could not be read last time: read again when its wait is over.
    if let Some(Conflict::Unreadable { at, next_try, .. }) = conflict {
        if *at == now {
            return if clock < *next_try { Step::Same } else { Step::Retry };
        }
    }
    match (now, dirty) {
        (None, false) => Step::Close,
        // Read-only text cannot be saved, so there is nothing to keep.
        (None, true) if read_only => Step::Close,
        (None, true) => Step::ConflictDeleted,
        // Binary, too large or undecodable: not read again on every change (a database file
        // being written would be re-read each poll). The banner's Retry reads it.
        (Some(_), _) if read_only => Step::Same,
        (Some(_), false) => Step::Reload,
        (Some(_), true) => Step::ConflictChanged,
    }
}

/// The line ending to save with after reading `raw` from disk: `.editorconfig`'s, else the
/// one the file uses now (another program may have converted it), else the current one.
fn line_ending_after_reload(raw: &str, editorconfig_crlf: Option<bool>, current: brisk_text::LineEnding) -> brisk_text::LineEnding {
    match editorconfig_crlf {
        Some(true) => brisk_text::LineEnding::CrLf,
        Some(false) => brisk_text::LineEnding::Lf,
        None if raw.contains('\n') => brisk_text::detect_line_ending(raw),
        None => current,
    }
}

/// Result of a periodic check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskCheck {
    Same,
    /// Reloaded quietly (no local edits).
    Reloaded,
    /// The file is gone and there was nothing unsaved: the tab can close.
    Deleted,
    /// A banner is shown (changed or deleted under unsaved edits).
    Conflict,
}

/// Larger files are not opened as text (PyCharm's limit is similar).
pub const MAX_TEXT_BYTES: u64 = 20 * 1024 * 1024;

pub fn stamp(p: &Path) -> Stamp {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// Read a file: (text with LF line ends left as they are, encoding, error to show read-only).
pub fn load(p: &Path) -> (String, TextEncoding, Option<String>) {
    if let Ok(m) = std::fs::metadata(p) {
        if m.len() > MAX_TEXT_BYTES {
            let mb = m.len() as f64 / 1_048_576.0;
            return (String::new(), TextEncoding::default(), Some(format!("File too large to open as text ({mb:.1} MB)")));
        }
    }
    match std::fs::read(p) {
        Ok(bytes) => match encoding::decode(&bytes, encoding::system_legacy()) {
            // Read-only, so a save cannot turn those bytes into U+FFFD for good.
            Decoded::Text { text, encoding, lossy: true } => {
                (text, encoding, Some(format!("Contains bytes that are not valid {}: opened read-only so saving cannot change them", encoding.label())))
            }
            Decoded::Text { text, encoding, lossy: false } => (text, encoding, None),
            Decoded::Binary => (String::new(), TextEncoding::default(), Some("Binary file: not shown as text".into())),
        },
        Err(e) => (String::new(), TextEncoding::default(), Some(e.to_string())),
    }
}

pub use brisk_platform::fs::write_atomic;

impl Editor {
    pub fn encoding_label(&self) -> String {
        self.encoding.label()
    }

    /// Write to disk if modified, in the file's encoding. A file changed or deleted on disk
    /// meanwhile is not overwritten: the banner asks first.
    pub fn save(&mut self) -> std::io::Result<bool> {
        if !self.buffer.is_dirty() || self.read_error.is_some() || self.disk_conflict.is_some() {
            return Ok(false);
        }
        let Some(p) = self.path.clone() else { return Ok(false) };
        let now = stamp(&p);
        if self.disk_stamp.is_some() && now != self.disk_stamp {
            self.disk_conflict = Some(if now.is_none() { Conflict::Deleted } else { Conflict::Changed });
            return Ok(false);
        }
        // .editorconfig: trailing whitespace (not on the caret line) and the final newline.
        if self.editorconfig.trim_trailing_whitespace.is_some() || self.editorconfig.insert_final_newline.is_some() {
            let old = self.buffer.text();
            let fixed = self.editorconfig.fix_on_save(&old, Some(self.caret_line_col().0));
            if fixed != old {
                self.replace_all_quiet(&fixed);
            }
        }
        let text = self.buffer.text_for_save();
        let bytes = match encoding::encode(&text, self.encoding) {
            Ok(b) => b,
            Err(e) => {
                // A character the legacy encoding lacks: keep the text, switch the file to UTF-8.
                self.encoding_note = Some(format!("{e}; saved as UTF-8"));
                self.encoding = TextEncoding::default();
                encoding::encode(&text, self.encoding).map_err(std::io::Error::other)?
            }
        };
        write_atomic(&p, &bytes)?;
        brisk_history::record_later(p.clone(), self.buffer.text(), brisk_history::Label::Saved);
        self.buffer.mark_saved();
        self.disk_stamp = stamp(&p);
        // The crash copy of the unsaved text is older than the file now.
        crate::recovery::forget(&p);
        Ok(true)
    }

    /// Replace the buffer with the file's current contents (one undoable step, unless the tab
    /// could not be read before and shows a placeholder); true when the
    /// text changed. When the file cannot be read as text now, an editable buffer is left
    /// alone under a [`Conflict::Unreadable`] banner, and a read-only one (`read_error`) takes
    /// whatever was read with the new reason.
    fn load_from_disk(&mut self) -> bool {
        let Some(p) = self.path.clone() else { return false };
        // Before reading: a write between the two is then seen by the next check.
        let at = stamp(&p);
        let (raw, enc, err) = load(&p);
        if let Some(reason) = err.clone().filter(|_| self.read_error.is_none()) {
            self.disk_conflict = Some(unreadable(self.disk_conflict.as_ref(), at, reason, Instant::now()));
            return false;
        }
        // The text of a tab that could not be read is a placeholder ("" or U+FFFD text), not
        // a version of the file: Undo must not bring it back (autosave would write it).
        let placeholder = self.read_error.is_some();
        self.read_error = err;
        self.encoding = enc;
        self.disk_stamp = at;
        self.disk_conflict = None;
        self.buffer.line_ending = line_ending_after_reload(&raw, self.editorconfig.crlf, self.buffer.line_ending);
        let text = raw.replace("\r\n", "\n");
        if self.read_error.is_none() {
            brisk_history::record_later(p.clone(), text.clone(), brisk_history::Label::External);
        }
        if text == self.buffer.text() {
            self.buffer.mark_saved();
            return false;
        }
        if placeholder {
            self.buffer.reset_text(&text);
            return true;
        }
        // Edits only the changed lines: the caret, breakpoints and bookmarks follow their text.
        self.buffer.set_text(&text);
        self.buffer.mark_saved();
        true
    }

    /// The read-only banner's Retry: read the file again (it may have been locked by another
    /// program, or not downloaded yet, when the tab opened).
    pub fn retry_read(&mut self, cx: &mut Context<Self>) {
        self.load_from_disk();
        cx.notify();
    }

    /// Pick up changes made outside the editor. Unsaved edits always win (a banner asks).
    pub fn reload_from_disk(&mut self) -> bool {
        matches!(self.disk_check(), DiskCheck::Reloaded)
    }

    /// Compare with the disk and react; cheap (one metadata call) when nothing changed.
    pub fn disk_check(&mut self) -> DiskCheck {
        let Some(p) = self.path.clone() else { return DiskCheck::Same };
        self.disk_check_at(stamp(&p))
    }

    /// `disk_check` with the file's stamp taken already (off the UI thread by the disk poll).
    pub fn disk_check_at(&mut self, now: Stamp) -> DiskCheck {
        let Some(p) = self.path.clone() else { return DiskCheck::Same };
        let now = current_stamp(now, self.disk_stamp, || stamp(&p));
        let dirty = self.buffer.is_dirty();
        match step(now, self.disk_stamp, dirty, self.read_error.is_some(), self.disk_conflict.as_ref(), Instant::now()) {
            Step::Same => DiskCheck::Same,
            // Unsaved edits: the file is not loaded over them. Readable now, it is an ordinary
            // change on disk (Reload or Keep Mine); still unreadable, the next try waits longer.
            Step::Retry if dirty => {
                let at = stamp(&p);
                match load(&p).2 {
                    Some(reason) => {
                        self.disk_conflict = Some(unreadable(self.disk_conflict.as_ref(), at, reason, Instant::now()));
                        DiskCheck::Same
                    }
                    None => {
                        self.disk_conflict = Some(Conflict::Changed);
                        DiskCheck::Conflict
                    }
                }
            }
            Step::Retry => {
                self.load_from_disk();
                match self.disk_conflict {
                    Some(Conflict::Unreadable { .. }) => DiskCheck::Same,
                    // The banner goes: the editor shows the file again.
                    _ => DiskCheck::Reloaded,
                }
            }
            Step::Close => DiskCheck::Deleted,
            Step::ConflictDeleted => {
                self.disk_conflict = Some(Conflict::Deleted);
                DiskCheck::Conflict
            }
            Step::ConflictChanged => {
                if self.disk_conflict != Some(Conflict::Changed) {
                    self.disk_conflict = Some(Conflict::Changed);
                    return DiskCheck::Conflict;
                }
                DiskCheck::Same
            }
            Step::Reload => {
                let changed = self.load_from_disk();
                if matches!(self.disk_conflict, Some(Conflict::Unreadable { .. })) {
                    DiskCheck::Conflict
                } else if changed {
                    DiskCheck::Reloaded
                } else {
                    DiskCheck::Same
                }
            }
        }
    }

    /// Banner buttons: take the disk version, or keep the editor's (saved over the file next).
    pub fn resolve_conflict(&mut self, take_disk: bool, cx: &mut Context<Self>) {
        let Some(p) = self.path.clone() else { return };
        if take_disk && p.exists() {
            // When it still cannot be read, the banner says why.
            self.load_from_disk();
        } else {
            self.disk_conflict = None;
            self.disk_stamp = stamp(&p);
            if let Err(e) = self.save() {
                // E.g. the file's folder was deleted too: the banner stays, with the reason,
                // and Discard is the way out.
                self.disk_conflict = Some(Conflict::SaveFailed(e.to_string()));
            }
        }
        cx.notify();
    }

    /// `save` for closing the tab or the window: a write error also puts up the banner, whose
    /// Save Again and Discard let the user decide instead of being stuck.
    pub fn save_for_close(&mut self) -> std::io::Result<bool> {
        let r = self.save();
        if let Err(e) = &r {
            self.disk_conflict = Some(Conflict::SaveFailed(e.to_string()));
        }
        r
    }

    /// The banner's Discard: drop the unsaved edits that cannot be written, so the tab and the
    /// window can close. The text goes back to the file's when there is one (an undoable
    /// step); with the file gone it stays on screen, no longer counted as unsaved.
    pub fn discard_unsaved(&mut self, cx: &mut Context<Self>) {
        let exists = self.path.as_deref().is_some_and(Path::exists);
        if !(exists && self.load_from_disk()) {
            self.buffer.mark_saved();
            if !matches!(self.disk_conflict, Some(Conflict::Unreadable { .. })) {
                self.disk_conflict = None;
            }
        }
        cx.notify();
    }

    /// What the banner asks the user to choose, for a message about a tab that cannot close.
    pub fn conflict_hint(&self) -> Option<&'static str> {
        Some(match self.disk_conflict.as_ref()? {
            Conflict::Changed | Conflict::Unreadable { .. } => "it changed on disk: choose Reload or Keep Mine first",
            Conflict::Deleted => "it was deleted on disk: choose Save Again or Discard first",
            Conflict::SaveFailed(_) => "it cannot be saved: choose Save Again or Discard first",
        })
    }

    pub(super) fn render_disk_banner(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        /// What a banner button does.
        #[derive(Clone, Copy)]
        enum Act {
            TakeDisk,
            KeepMine,
            Retry,
            Discard,
        }
        let (msg, buttons): (String, Vec<(&'static str, &'static str, Act)>) = match (&self.disk_conflict, &self.read_error) {
            (Some(Conflict::Changed), _) => (
                "The file was changed on disk, and this editor has unsaved changes.".into(),
                vec![("disk-reload", "Reload from Disk", Act::TakeDisk), ("disk-keep", "Keep Mine", Act::KeepMine)],
            ),
            (Some(Conflict::Deleted), _) => (
                "The file was deleted on disk. Your text is still here.".into(),
                vec![("disk-keep", "Save Again", Act::KeepMine), ("disk-discard", "Discard", Act::Discard)],
            ),
            (Some(Conflict::SaveFailed(err)), _) => (
                format!("Cannot save the file: {err}. Your text is still here."),
                vec![("disk-keep", "Save Again", Act::KeepMine), ("disk-discard", "Discard", Act::Discard)],
            ),
            (Some(Conflict::Unreadable { reason, .. }), _) => (
                format!("The file was changed on disk and cannot be shown: {reason}. This editor keeps the previous text."),
                vec![("disk-reload", "Retry", Act::TakeDisk), ("disk-keep", "Keep Mine", Act::KeepMine)],
            ),
            (None, Some(err)) => (format!("Read-only: {err}"), vec![("disk-retry", "Retry", Act::Retry)]),
            (None, None) => return None,
        };
        let button = |id: &'static str, label: &'static str, act: Act, cx: &mut Context<Self>| {
            div()
                .id(id)
                .px(px(10.))
                .h(px(24.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .border_1()
                .border_color(Theme::divider())
                .cursor_pointer()
                .hover(|s| s.bg(Theme::hover_row()))
                .on_click(cx.listener(move |this, _, _, cx| match act {
                    Act::TakeDisk => this.resolve_conflict(true, cx),
                    Act::KeepMine => this.resolve_conflict(false, cx),
                    Act::Retry => this.retry_read(cx),
                    Act::Discard => this.discard_unsaved(cx),
                }))
                .child(label)
        };
        let buttons: Vec<_> = buttons.into_iter().map(|(id, label, act)| button(id, label, act, cx)).collect();
        Some(
            div()
                .id("disk-banner")
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .py(px(6.))
                .bg(Theme::warning_bg())
                .border_b_1()
                .border_color(Theme::divider())
                .text_size(px(13.))
                .text_color(Theme::text())
                .cursor(gpui::CursorStyle::Arrow)
                .child(crate::icons::icon("triangle-alert", 14., Theme::warning()))
                .child(div().flex_1().child(msg))
                .children(buttons)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brisk_text::LineEnding;

    fn t0() -> Instant {
        // One fixed instant per test run, so `next_try` comparisons are exact.
        static T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *T0.get_or_init(Instant::now)
    }

    fn at(secs: u64, len: u64) -> Stamp {
        Some((SystemTime::UNIX_EPOCH + Duration::from_secs(secs), len))
    }

    #[test]
    fn a_stale_poll_stamp_is_checked_again() {
        // The poll read the stamp before a save; the editor knows the newer one.
        let (old, saved) = (at(1, 10), at(2, 12));
        assert_eq!(current_stamp(old, saved, || saved), saved);
        assert_eq!(step(current_stamp(old, saved, || saved), saved, true, false, None, t0()), Step::Same);
        // A file briefly missing to the poll (replaced through a temporary file) is not closed.
        assert_eq!(step(current_stamp(None, saved, || saved), saved, false, false, None, t0()), Step::Same);
        // Equal stamps need no second look.
        assert_eq!(current_stamp(saved, saved, || panic!("no stat")), saved);
    }

    #[test]
    fn steps() {
        let (known, newer) = (at(1, 10), at(2, 10));
        assert_eq!(step(newer, known, false, false, None, t0()), Step::Reload);
        assert_eq!(step(newer, known, true, false, None, t0()), Step::ConflictChanged);
        assert_eq!(step(None, known, false, false, None, t0()), Step::Close);
        assert_eq!(step(None, known, true, false, None, t0()), Step::ConflictDeleted);
        // A read-only tab (binary, too large, locked when opened) waits for Retry, and closes
        // when the file is deleted.
        assert_eq!(step(newer, known, false, true, None, t0()), Step::Same);
        assert_eq!(step(None, known, true, true, None, t0()), Step::Close);
        // The version that failed to load is not read again on every poll, only when its wait
        // is over (then also under unsaved edits); a newer version is read at once.
        let failed = unreadable(None, newer, "locked".into(), t0());
        assert_eq!(step(newer, known, false, false, Some(&failed), t0()), Step::Same);
        assert_eq!(step(newer, known, false, false, Some(&failed), t0() + Duration::from_secs(2)), Step::Retry);
        assert_eq!(step(newer, known, true, false, Some(&failed), t0() + Duration::from_secs(2)), Step::Retry);
        assert_eq!(step(at(3, 10), known, false, false, Some(&failed), t0()), Step::Reload);
    }

    #[test]
    fn an_unreadable_version_is_tried_again_later_and_later() {
        let v = at(2, 10);
        let first = unreadable(None, v, "locked".into(), t0());
        let Conflict::Unreadable { tries: 0, next_try, .. } = first else { panic!("{first:?}") };
        assert_eq!(next_try, t0() + Duration::from_secs(2));
        // The same version failing again waits longer, up to a minute.
        let mut c = first;
        for _ in 0..10 {
            c = unreadable(Some(&c), v, "locked".into(), t0());
        }
        let Conflict::Unreadable { tries: 10, next_try, .. } = c else { panic!("{c:?}") };
        assert_eq!(next_try, t0() + Duration::from_secs(60));
        // Another version starts over.
        let other = unreadable(Some(&c), at(3, 10), "locked".into(), t0());
        assert!(matches!(other, Conflict::Unreadable { tries: 0, .. }));
        assert_eq!(retry_delay(1), Duration::from_secs(4));
    }

    #[test]
    fn reload_takes_the_files_new_line_ending() {
        // dos2unix run on a CRLF file: the next save writes LF.
        assert_eq!(line_ending_after_reload("a\nb\n", None, LineEnding::CrLf), LineEnding::Lf);
        assert_eq!(line_ending_after_reload("a\r\nb\r\n", None, LineEnding::Lf), LineEnding::CrLf);
        // No line break to tell: unchanged. `.editorconfig` wins.
        assert_eq!(line_ending_after_reload("a", None, LineEnding::CrLf), LineEnding::CrLf);
        assert_eq!(line_ending_after_reload("a\nb\n", Some(true), LineEnding::CrLf), LineEnding::CrLf);
        assert_eq!(line_ending_after_reload("a\r\n", Some(false), LineEnding::CrLf), LineEnding::Lf);
    }
}
