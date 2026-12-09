//! Spell checking with the system's own checker, so Litebrisk IDE ships no dictionary: Windows'
//! spell checking API (in English and the user's language). Elsewhere nothing is checked yet.
//! The checker lives on one thread of its own, started with the first question.

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod sys;

/// For each word, whether every checker flags it (an English comment, a Russian one: a word
/// either language knows is fine). All false when there is no checker.
pub fn misspelled(words: &[String]) -> Vec<bool> {
    if words.is_empty() {
        return Vec::new();
    }
    sys::misspelled(words)
}

/// Up to `max` replacements for a misspelled word, best first.
pub fn suggestions(word: &str, max: usize) -> Vec<String> {
    sys::suggestions(word, max)
}

/// Whether this system has a spell checker Litebrisk IDE can use.
pub fn available() -> bool {
    sys::available()
}
