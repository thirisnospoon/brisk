//! Frontend language servers that come with the project: Vue's (Volar) and ESLint's. Litebrisk IDE
//! downloads neither; each runs only when the project has it in `node_modules` (and Node is
//! on `PATH`), starts with the first file that needs it and is stopped like the others by
//! [`crate::manager`] (keys [`VOLAR`] and [`ESLINT`]).
//!
//! - Volar: `@vue/language-server`, with the project's TypeScript (`typescript/lib`) and
//!   `hybridMode` off, so it answers for the script part of `.vue` files too (Volar 2).
//! - ESLint: `vscode-eslint-language-server` from `vscode-langservers-extracted`, in projects
//!   with an ESLint configuration; it uses the project's own `eslint` package.

use crate::Server;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// [`crate::manager::Manager`] keys.
pub const VOLAR: &str = "volar";
pub const ESLINT: &str = "eslint";

/// `node` on `PATH`.
pub fn node() -> Option<PathBuf> {
    let exe = if cfg!(windows) { "node.exe" } else { "node" };
    std::env::var_os("PATH").and_then(|path| std::env::split_paths(&path).map(|d| d.join(exe)).find(|p| p.is_file()))
}

/// A file under the project's `node_modules` (in the root or a folder above it).
fn in_modules(root: &Path, rel: &str) -> Option<PathBuf> {
    if platform::trust::restricted() {
        return None;
    }
    root.ancestors().map(|d| d.join("node_modules").join(rel)).find(|p| p.is_file())
}

pub fn is_vue(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("vue"))
}

/// Volar's script in the project.
pub fn volar(root: &Path) -> Option<PathBuf> {
    in_modules(root, "@vue/language-server/bin/vue-language-server.js")
}

pub fn start_volar(node: &Path, script: &Path, root: &Path) -> Result<Server, String> {
    let tsdk = in_modules(root, "typescript/lib/typescript.js").and_then(|p| p.parent().map(Path::to_path_buf));
    let init = json!({
        "typescript": { "tsdk": tsdk.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default() },
        "vue": { "hybridMode": false },
    });
    let script = script.to_string_lossy();
    Server::launch_with("Vue", node, &[&script, "--stdio"], root, &[], Value::Null, init)
}

/// The files ESLint checks.
pub fn eslint_supports(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    matches!(ext.as_str(), "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" | "vue") && !name.ends_with(".min.js")
}

/// The project has an ESLint configuration (flat or legacy, or `eslintConfig` in
/// `package.json`).
pub fn eslint_configured(root: &Path) -> bool {
    const NAMES: &[&str] = &[
        "eslint.config.js",
        "eslint.config.mjs",
        "eslint.config.cjs",
        "eslint.config.ts",
        "eslint.config.mts",
        "eslint.config.cts",
        ".eslintrc",
        ".eslintrc.js",
        ".eslintrc.cjs",
        ".eslintrc.json",
        ".eslintrc.yaml",
        ".eslintrc.yml",
    ];
    NAMES.iter().any(|n| root.join(n).is_file()) || std::fs::read_to_string(root.join("package.json")).is_ok_and(|t| t.contains("\"eslintConfig\""))
}

/// ESLint's server script in the project, when the project also has `eslint` and a
/// configuration.
pub fn eslint(root: &Path) -> Option<PathBuf> {
    if !eslint_configured(root) || in_modules(root, "eslint/package.json").is_none() {
        return None;
    }
    in_modules(root, "vscode-langservers-extracted/lib/eslint-language-server/eslintServer.js")
}

/// The settings vscode-eslint's server asks for (it has no defaults of its own).
pub fn eslint_settings(root: &Path) -> Value {
    json!({
        "validate": "on",
        "packageManager": "npm",
        "useESLintClass": false,
        "codeActionOnSave": { "enable": false, "mode": "all" },
        "format": false,
        "quiet": false,
        "onIgnoredFiles": "off",
        "options": {},
        "rulesCustomizations": [],
        "run": "onType",
        "problems": { "shortenToSingleLine": false },
        "nodePath": null,
        "workingDirectory": { "mode": "location" },
        "workspaceFolder": { "uri": crate::path_to_uri(root), "name": "project" },
        "codeAction": {
            "disableRuleComment": { "enable": true, "location": "separateLine", "commentStyle": "line" },
            "showDocumentation": { "enable": false }
        }
    })
}

pub fn start_eslint(node: &Path, script: &Path, root: &Path) -> Result<Server, String> {
    let script = script.to_string_lossy();
    Server::launch("ESLint", node, &[&script, "--stdio"], root, &[], eslint_settings(root))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_servers() {
        let dir = std::env::temp_dir().join(format!("litebrisk-web-lsp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let make = |rel: &str| {
            let p = dir.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "").unwrap();
        };
        make("app/src/App.vue");
        assert!(volar(&dir.join("app")).is_none());
        assert!(eslint(&dir.join("app")).is_none());
        // node_modules one folder up (a workspace) counts.
        make("node_modules/@vue/language-server/bin/vue-language-server.js");
        assert!(volar(&dir.join("app")).is_some());
        make("node_modules/vscode-langservers-extracted/lib/eslint-language-server/eslintServer.js");
        make("node_modules/eslint/package.json");
        assert!(eslint(&dir.join("app")).is_none(), "no configuration");
        make("app/eslint.config.js");
        assert!(eslint(&dir.join("app")).is_some());
        assert!(eslint_supports(Path::new("a/App.vue")) && !eslint_supports(Path::new("a/b.min.js")) && !eslint_supports(Path::new("a/b.css")));
        assert!(is_vue(Path::new("x/App.VUE")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
