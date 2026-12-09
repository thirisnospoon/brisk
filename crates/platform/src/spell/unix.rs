//! No system spell checker is used outside Windows yet.

pub fn misspelled(words: &[String]) -> Vec<bool> {
    vec![false; words.len()]
}

pub fn suggestions(_word: &str, _max: usize) -> Vec<String> {
    Vec::new()
}

pub fn available() -> bool {
    false
}
