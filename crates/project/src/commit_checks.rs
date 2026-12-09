//! The Commit window's Before Commit options (PyCharm's commit options gear), kept per
//! project in `.litebrisk-ide/commit.json`.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CommitChecks {
    pub reformat: bool,
    pub optimize_imports: bool,
    /// ruff check on the files being committed.
    pub analyze: bool,
    pub run_tests: bool,
    /// The run configuration Run Tests starts; kept while Run Tests is off.
    pub test_config: Option<String>,
}

impl CommitChecks {
    pub fn file(root: &Path) -> PathBuf {
        root.join(".litebrisk-ide").join("commit.json")
    }

    /// The saved options, or all off. A file that does not parse is kept as `.bak`.
    pub fn load(root: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(Self::file(root)) else { return Self::default() };
        serde_json::from_str(&text).unwrap_or_else(|_| {
            let _ = std::fs::copy(Self::file(root), Self::file(root).with_extension("json.bak"));
            Self::default()
        })
    }

    /// Write the options (through a temporary file, so a crash never leaves half of one).
    pub fn save(&self, root: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(root.join(".litebrisk-ide"))?;
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)? + "\n";
        let tmp = Self::file(root).with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, Self::file(root))
    }

    /// Whether a commit has anything to do before it runs.
    pub fn any(&self) -> bool {
        self.reformat || self.optimize_imports || self.analyze || self.tests().is_some()
    }

    /// The configuration to run before committing, when Run Tests is on and one is chosen.
    pub fn tests(&self) -> Option<&str> {
        self.test_config.as_deref().filter(|_| self.run_tests)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_broken_file() {
        let d = std::env::temp_dir().join(format!("litebrisk-commit-checks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(CommitChecks::load(&d), CommitChecks::default());
        assert!(!CommitChecks::default().any());
        let c = CommitChecks { analyze: true, test_config: Some("tests".into()), ..Default::default() };
        assert_eq!(c.tests(), None, "a chosen configuration does not run while Run Tests is off");
        c.save(&d).unwrap();
        assert_eq!(CommitChecks::load(&d), c);
        let c = CommitChecks { run_tests: true, ..c };
        assert_eq!(c.tests(), Some("tests"));
        // Unknown keys are ignored, missing ones are off.
        std::fs::write(CommitChecks::file(&d), r#"{"reformat": true, "later": 1}"#).unwrap();
        assert_eq!(CommitChecks::load(&d), CommitChecks { reformat: true, ..Default::default() });
        std::fs::write(CommitChecks::file(&d), "{broken").unwrap();
        assert_eq!(CommitChecks::load(&d), CommitChecks::default());
        assert!(CommitChecks::file(&d).with_extension("json.bak").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
